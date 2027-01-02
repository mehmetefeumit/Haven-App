//! What reaches a circle's relays while they refuse its changes, driven
//! through the live plane's own calls. The session's and the engine's clocks
//! move only when a test moves them.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use cgka_engine::ManualConvergenceClock;
use cgka_traits::app_event::{MarmotAppEvent, MARMOT_APP_EVENT_KIND_CHAT};
use cgka_traits::convergence_pass::{
    ConvergencePassPhase, ConvergencePassRetry, ConvergencePassStep, DurableConvergencePass,
};
use cgka_traits::engine::SendIntent;
use cgka_traits::storage::{
    ConvergencePassStorage as _, DisbandRequest, DisbandRequestStatus, DisbandRequestStorage as _,
};
use cgka_traits::{
    FanoutAcknowledgement, OutboundFanout, OutboundFanoutStorage as _, SystemWallClock, Timestamp,
    TransportEndpoint, TransportPublishTarget, WallClock,
};
use marmot_session::MonotonicClock;
use nostr::prelude::{
    Event, EventBuilder, EventId, FinalizeEvent as _, Keys, Kind, RelayUrl, SubscriptionId, Tag,
};

use super::supervisor::flush_stored;
use super::{
    CircleSpec, EngineProcessor, EventBus, LiveDriver, LiveSyncCore, LiveSyncEvent, StopOutcome,
};
use crate::circle::{
    CircleConfig, CircleManager, DriveHold, MemberKeyPackage, RelayType, RepairOutcome,
};
use crate::nostr::mls::host_tests::{
    a_peer_commit, found, found_at, row_for, takes_in, Beside, Clocks, Party, CIRCLE,
};
use crate::nostr::mls::storage::set_new_stored_message_fault_for_test;
use crate::nostr::mls::types::{EpochId, GroupId, KeyPackage, ProtocolProfile};
use crate::nostr::mls::{
    accept_welcome, ready_to_publish, send_location, ChangeNote, StorageConfig,
};
use crate::relay::fanout::{
    EvolutionStatus, FanoutClock, LeaveStatus, LocationPublish, LocationSeal, Publishing, SendHeld,
};
use crate::relay::maintenance::build_kp_maintenance_events;
use crate::relay::retick::{departure_wait_ms, next_receive_retick, MAX_CONVERGENCE_RETICKS};
use crate::relay::runtime_transport::{CircleRoute, DriveMode};
use crate::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};
use crate::relay::verified::VerifiedEvent;

const LOCATION_TICK: Duration = Duration::from_mins(2);
const HEALTH_TICKS_EVERY: u32 = 7;
const TICKS_AN_HOUR: u32 = 30;

/// Every clock of a circle's devices, moved together.
struct Time {
    began_ms: u64,
    passed_ms: AtomicU64,
    convergence: Arc<ManualConvergenceClock>,
}

impl Time {
    fn new() -> Arc<Self> {
        let began_ms = SystemWallClock.now_ms();
        Arc::new(Self {
            began_ms,
            passed_ms: AtomicU64::new(0),
            convergence: Arc::new(ManualConvergenceClock::new(0, began_ms)),
        })
    }

    fn pass(&self, by: Duration) {
        let by = u64::try_from(by.as_millis()).expect("a short wait");
        self.passed_ms.fetch_add(by, Ordering::SeqCst);
        self.convergence.advance_ms(by);
    }

    fn party(self: &Arc<Self>) -> Party {
        let clocks = Clocks {
            wall: self.clone(),
            uptime: self.clone(),
            convergence: Some(self.convergence.clone()),
            ..Clocks::default()
        };
        Party::open_beside(clocks, Beside::default())
    }
}

impl WallClock for Time {
    fn now(&self) -> Timestamp {
        Timestamp(WallClock::now_ms(self) / 1_000)
    }

    fn now_ms(&self) -> u64 {
        self.began_ms + self.passed_ms.load(Ordering::SeqCst)
    }
}

impl MonotonicClock for Time {
    fn elapsed(&self) -> Duration {
        Duration::from_millis(self.passed_ms.load(Ordering::SeqCst))
    }
}

impl FanoutClock for Time {
    fn now_ms(&self) -> u64 {
        WallClock::now_ms(self)
    }
}

/// A relay of the circle's, and what it was offered of it.
struct Watched {
    relay: ScriptedRelay,
    changes: Arc<Mutex<Vec<EventId>>>,
    locations: Arc<Mutex<usize>>,
    refuses_locations: Arc<AtomicBool>,
}

impl Watched {
    fn new() -> Self {
        Self {
            relay: ScriptedRelay::start(),
            changes: Arc::default(),
            locations: Arc::default(),
            refuses_locations: Arc::default(),
        }
    }

    /// Answers each change of the circle with `answer`, and takes the rest but
    /// a location it is told to refuse.
    fn answers(&self, answer: Answer) {
        let (changes, locations) = (Arc::clone(&self.changes), Arc::clone(&self.locations));
        let refuses_locations = Arc::clone(&self.refuses_locations);
        let before = self.changes().len();
        self.relay.on_publish(move |event| {
            if event.kind != Kind::MlsGroupMessage {
                return Verdict::Keep;
            }
            // Only a location expires.
            if event.tags.expiration().is_some() {
                *locations.lock().unwrap_or_else(PoisonError::into_inner) += 1;
                if refuses_locations.load(Ordering::SeqCst) {
                    return Verdict::Refuse("blocked: not here".to_owned());
                }
                return Verdict::Keep;
            }
            let mut changes = changes.lock().unwrap_or_else(PoisonError::into_inner);
            changes.push(event.id);
            let first = changes.len() == before + 1;
            drop(changes);
            match answer {
                Answer::TakesOne if first => Verdict::Keep,
                Answer::Takes => Verdict::Keep,
                Answer::Refuses(text) => Verdict::Refuse(text.to_owned()),
                Answer::Silent | Answer::TakesOne => Verdict::HangUp,
            }
        });
    }

    fn changes(&self) -> Vec<EventId> {
        self.changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn locations(&self) -> usize {
        *self
            .locations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a relay says to a change.
#[derive(Clone, Copy)]
enum Answer {
    Takes,
    Refuses(&'static str),
    /// Takes the frame and never answers for it.
    Silent,
    /// Takes one change, and never answers for those after it.
    TakesOne,
}

/// What a device takes in while its circle's changes are refused.
#[derive(Clone, Copy)]
enum Driven {
    /// Nothing, in front of the user.
    Idle,
    /// A peer's location every so many seconds.
    Peers(usize),
    /// An event it cannot open every so many seconds.
    Unread(usize),
    /// Nothing, in background bursts that may send.
    Bursts,
}

/// Seven changes a relay in the first hour and two in each later one: what a
/// wait of a minute, doubling to an hour, allows.
fn paced(offered: &[[usize; 2]]) -> bool {
    offered
        .iter()
        .enumerate()
        .all(|(hour, relays)| relays.iter().all(|n| *n <= if hour == 0 { 7 } else { 2 }))
}

const REFUSALS: [Answer; 2] = [
    Answer::Refuses("blocked: not here"),
    Answer::Refuses("auth-required: members only"),
];

fn endpoints(relays: &[&ScriptedRelay]) -> Vec<TransportEndpoint> {
    relays
        .iter()
        .map(|relay| TransportEndpoint(relay.url().to_owned()))
        .collect()
}

fn route(party: &Party, group: &GroupId, relays: &[&ScriptedRelay]) {
    party.host.routing().set_circle(
        CIRCLE.to_vec(),
        Some(CircleRoute {
            group: group.clone(),
            relays: endpoints(relays),
            retained_since: None,
        }),
    );
}

async fn key_package(party: &Party, inbox: &ScriptedRelay) -> KeyPackage {
    let published_to = ScriptedRelay::start();
    party
        .host
        .routing()
        .set_own(endpoints(&[inbox]), endpoints(&[&published_to]));
    let mut drive = party.host.drive().await.expect("a hold");
    let _pass = ready_to_publish(&drive);
    let minted = drive
        .publish_fresh_key_package()
        .await
        .unwrap_or_else(|_| panic!("a KeyPackage is minted"));
    let published_in = drive
        .key_package_maintenance_status()
        .ok()
        .flatten()
        .and_then(|status| status.authored_event_id)
        .expect("the event the KeyPackage was published in");
    drop(drive);
    KeyPackage::with_source_event_id(minted.bytes, published_in)
        .with_protocol_profile(ProtocolProfile::Current)
}

/// A circle on two relays, of three unless a test asks for more, seen from
/// one device of it.
struct Device {
    time: Arc<Time>,
    me: Party,
    leaver: Party,
    /// The circle's third member.
    peer: Party,
    /// Every member past the third; each leaves when a test says so.
    more: Vec<Party>,
    manager: Arc<CircleManager>,
    processor: EngineProcessor,
    bus: EventBus,
    relays: [Watched; 2],
    group: GroupId,
}

impl Device {
    /// The device that founded the circle, or one invited to it.
    async fn new(founder: bool) -> Self {
        Self::found(founder, 2, false).await
    }

    /// The founder's device of a circle with `others` more members, the one
    /// who stays the last a sole admin's leave would choose.
    async fn whose_leavers_come_first(others: usize) -> Self {
        Self::found(true, others, true).await
    }

    /// A sole admin's leave hands the circle to the smallest key: the peer's,
    /// or with `leavers_first` everyone's before the peer's.
    async fn found(founder: bool, others: usize, leavers_first: bool) -> Self {
        let time = Time::new();
        let me = time.party();
        let mut others: Vec<Party> = (0..others).map(|_| time.party()).collect();
        others.sort_by_key(|party| party.keys.public_key());
        let peer = others.remove(if leavers_first { others.len() - 1 } else { 0 });
        let leaver = others.remove(0);
        let more = others;
        let relays = [Watched::new(), Watched::new()];
        let circles = [&relays[0].relay, &relays[1].relay];
        let inbox = ScriptedRelay::start();
        let (head, second) = if founder { (&me, &peer) } else { (&peer, &me) };
        let mut invitees = vec![second, &leaver];
        invitees.extend(&more);
        let mut invited = Vec::new();
        for member in &invitees {
            invited.push(key_package(member, &inbox).await);
            head.host
                .routing()
                .set_inbox(member.id(), endpoints(&[&inbox]));
        }
        let group = found(head, &circles, invited).await;
        let manager = Arc::new(CircleManager::over_host_for_test(
            Arc::clone(&me.host),
            &me.keys,
        ));
        for member in invitees {
            let mut rx = member
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            for wrap in inbox.published() {
                // Each opens only its own.
                let wrap = VerifiedEvent::from_pool(wrap);
                let _ = accept_welcome(&mut rx, &member.host, manager.receive_state(), &wrap).await;
            }
            assert!(rx.members(&group).is_ok(), "premise: a member never joined");
            drop(rx);
            route(member, &group, &circles);
        }
        let driver = LiveDriver {
            clock: time.clone(),
        };
        let bus = EventBus::new();
        let processor = EngineProcessor::with_driver(Arc::clone(&manager), bus.clone(), driver);
        Self {
            time,
            me,
            leaver,
            peer,
            more,
            manager,
            processor,
            bus,
            relays,
            group,
        }
    }

    /// The founder's device, once the circle's third member is an admin too.
    async fn with_a_co_admin() -> Self {
        let device = Self::new(true).await;
        device.relays_answer(Answer::Takes);
        let successor = device.peer.keys.public_key().to_bytes();
        let mut drive = device.me.host.drive().await.expect("a hold");
        let made = device
            .publishing()
            .admin_handoff(&mut drive, &device.group, successor)
            .await
            .unwrap_or_else(|_| panic!("the hand-over is asked"));
        drop(drive);
        assert!(made.status == EvolutionStatus::Confirmed, "premise");
        // The second relay's copy may still be owed.
        device.time.pass(Duration::from_mins(5));
        device.processor.set_background_burst(false);
        device.processor.drive_due().await;
        assert!(
            device.changes().iter().all(|taken| !taken.is_empty()),
            "premise"
        );
        device
    }

    fn relays_answer(&self, answer: Answer) {
        for relay in &self.relays {
            relay.answers(answer);
        }
    }

    fn changes(&self) -> [Vec<EventId>; 2] {
        [self.relays[0].changes(), self.relays[1].changes()]
    }

    fn publishing(&self) -> Publishing<'_> {
        Publishing {
            host: &self.me.host,
            state: self.manager.receive_state(),
            circles: &*self.manager,
        }
    }

    /// Takes in the leave of the circle's third member, whose removal this
    /// device then owes, and passes the engine's wait before it is made.
    async fn owes_an_eviction(&self) {
        self.takes_in_the_leave_of(&self.leaver).await;
        self.time.pass(Duration::from_secs(3));
    }

    /// How long until MDK has the removal of a member who left due; `None`
    /// when it has none scheduled.
    async fn removal_falls_due_in(&self) -> Option<Duration> {
        removal_falls_due_in(&self.me, &self.group).await
    }

    /// Whether a drive could make the removal MDK has scheduled.
    async fn a_drive_could_make_the_removal(&self) -> bool {
        let host = &self.me.host;
        let mut rx = host.receive(DriveMode::Full).await.expect("a hold");
        departure_wait_ms(&mut rx, host, &self.group).is_some()
    }

    async fn takes_in_the_leave_of(&self, member: &Party) {
        let leave = self.the_leave_of(member).await;
        let _ = self.processor.process_group_event(&leave, &CIRCLE).await;
    }

    /// `member`'s leave, as a relay keeps it.
    async fn the_leave_of(&self, member: &Party) -> Event {
        // To a relay of its own: the circle's are offered this device's
        // changes alone, whenever a second relay's copy would land.
        let leavers = ScriptedRelay::start();
        route(member, &self.group, &[&leavers]);
        let mut drive = member.host.drive().await.expect("a hold");
        let left = drive
            .send(SendIntent::Leave {
                group_id: self.group.clone(),
            })
            .await;
        assert!(matches!(left, Ok(Ok(_))), "the member leaves");
        drop(drive);
        leavers.published().remove(0)
    }

    /// Takes in an event of the circle's that this device cannot open.
    async fn takes_in_an_unread_event(&self) {
        let event = self.an_unread_event();
        let _ = self.processor.process_group_event(&event, &CIRCLE).await;
    }

    /// An event of the circle's that this device cannot open.
    fn an_unread_event(&self) -> Event {
        EventBuilder::new(Kind::MlsGroupMessage, STANDARD.encode([7; 600]))
            .tags(vec![Tag::custom("h", [hex::encode(CIRCLE)])])
            .custom_created_at(nostr::prelude::Timestamp::from(self.time.now().0))
            .finalize(&Keys::generate())
            .expect("signs")
    }

    /// A location of `author`'s.
    fn fix(&self, author: &Party) -> Vec<u8> {
        MarmotAppEvent::new(
            author.hex(),
            self.time.now().0,
            MARMOT_APP_EVENT_KIND_CHAT,
            vec![],
            "a fix".to_owned(),
        )
        .encode()
        .expect("a payload")
    }

    /// One location tick in a hold of `mode`: what held it, if anything did.
    async fn locate(&self, mode: DriveMode) -> SendHeld {
        match self.seals(mode).await {
            LocationSeal::Deferred(held) => held,
            LocationSeal::Sealed { .. } => SendHeld::Nothing,
            LocationSeal::Stopped => panic!("nothing ended the sends"),
        }
    }

    /// The relay at `index` is heard to take a location, which ends every wait
    /// Haven keeps for it. The other refuses that location: once one relay has
    /// taken it, Haven listens to the rest for a second and no longer.
    async fn hears_a_location_taken_by(&self, index: usize) {
        let refuses = &self.relays[1 - index].refuses_locations;
        refuses.store(true, Ordering::SeqCst);
        let taken = matches!(
            self.seals(DriveMode::Full).await,
            LocationSeal::Sealed {
                publish: LocationPublish::Accepted,
                ..
            }
        );
        refuses.store(false, Ordering::SeqCst);
        assert!(taken, "premise: the relay took a location");
    }

    /// One location tick in a hold of `mode`: what became of its location.
    async fn seals(&self, mode: DriveMode) -> LocationSeal {
        let mut rx = self.me.host.receive(mode).await.expect("a hold");
        let outcome = self
            .publishing()
            .seal_location(&mut rx, &self.group, self.fix(&self.me), 0)
            .await
            .unwrap_or_else(|_| panic!("the seal is asked"));
        drop(rx);
        outcome.seal
    }

    /// The drives asked for, as the session's drive task makes them, to a
    /// bound no refused change comes near.
    async fn drives(&self) {
        for _ in 0..16 {
            if !self.processor.for_test().drive_was_requested() {
                return;
            }
            self.processor.drive_due().await;
        }
    }

    /// The drive task's wakes until `within` has passed: a drive for each
    /// request at once, and one when the last drive's own timer fires.
    /// Panics past `most` drives.
    async fn drives_within(&self, within: Duration, most: usize) -> usize {
        let parts = self.processor.for_test();
        let ends = self.time.elapsed() + within;
        let mut drives = 0;
        loop {
            if !parts.drive_was_requested() {
                let Some(wait) = parts.drive_due_in() else {
                    break;
                };
                if self.time.elapsed() + wait > ends {
                    break;
                }
                self.time.pass(wait);
            }
            self.processor.drive_due().await;
            drives += 1;
            assert!(drives <= most, "more drives than the schedule has due");
        }
        drives
    }

    /// Time on by `minutes`, driven as `how` says, a location every two minutes
    /// and the app's resume every fifteen: the changes each relay was offered
    /// in each hour.
    async fn offered_by_hour(&self, how: Driven, minutes: usize) -> Vec<[usize; 2]> {
        const STEP: Duration = Duration::from_secs(10);
        self.processor.set_background_burst(false);
        let mut offered = vec![[0; 2]; minutes.div_ceil(60)];
        for step in 0..minutes * 6 {
            let before = self.changes().map(|changes| changes.len());
            let every = |secs: usize| step % (secs / 10) == 0;
            match how {
                Driven::Unread(secs) if every(secs) => self.takes_in_an_unread_event().await,
                Driven::Peers(secs) if every(secs) => self.takes_in_a_peers_location().await,
                _ => {}
            }
            if every(120) {
                if matches!(how, Driven::Bursts) {
                    self.burst(true).await;
                } else {
                    self.locate(DriveMode::Full).await;
                }
            }
            if every(900) && !matches!(how, Driven::Bursts) {
                self.processor.request_drive();
                let mut drive = self.me.host.drive().await.expect("a hold");
                let _ = self.publishing().resume(&mut drive).await;
            }
            self.drives().await;
            for (relay, changes) in self.changes().iter().enumerate() {
                offered[step / 360][relay] += changes.len() - before[relay];
            }
            self.time.pass(STEP);
        }
        offered
    }

    /// Takes in a location a peer sealed.
    async fn takes_in_a_peers_location(&self) {
        let relay = ScriptedRelay::start();
        route(&self.peer, &self.group, &[&relay]);
        let mut rx = self
            .peer
            .host
            .receive(DriveMode::Full)
            .await
            .expect("a hold");
        let fix = self.fix(&self.peer);
        let sent = send_location(&mut rx, &self.peer.host, CIRCLE, &self.group, fix).await;
        assert!(matches!(sent, Ok(Ok(_))), "the peer's location is sealed");
        drop(rx);
        let event = relay.published().remove(0);
        let _ = self.processor.process_group_event(&event, &CIRCLE).await;
    }

    /// A self-update no user asked for, of `group`.
    async fn updates_itself(&self, group: &GroupId) {
        let mut drive = self.me.host.drive().await.expect("a hold");
        let asked = drive
            .send(SendIntent::SelfUpdate {
                group_id: group.clone(),
            })
            .await;
        drop(drive);
        assert!(matches!(asked, Ok(Ok(_))), "the self-update is asked");
    }

    /// Removes the third member as the user asks for it.
    async fn removes_a_member(&self) -> EvolutionStatus {
        let mut drive = self.me.host.drive().await.expect("a hold");
        self.publishing()
            .remove_members(&mut drive, &self.group, vec![self.leaver.id()])
            .await
            .unwrap_or_else(|_| panic!("the removal is asked"))
            .status
    }

    /// The user presses Leave.
    async fn leaves(&self) -> LeaveStatus {
        let now = WallClock::now_ms(&*self.time);
        self.manager.keep_circle_for_test(&self.group, CIRCLE);
        self.manager
            .leave_circle_driven(&self.group, now)
            .await
            .unwrap_or_else(|_| panic!("the press was answered as an error"))
            .status
    }

    /// The app's own drive, which carries on every leave.
    async fn drives_in_front(&self) {
        let now = WallClock::now_ms(&*self.time);
        let drive = self.manager.drive_foreground(now).await;
        assert!(drive.is_ok(), "driven");
    }

    async fn admins(&self) -> Vec<[u8; 32]> {
        let drive = self.me.host.drive().await.expect("a hold");
        drive.admin_pubkeys(&self.group).expect("the admins")
    }

    /// The leave the user asked for, carried on in a hold that may send.
    async fn carries_its_leave_on(&self) -> LeaveStatus {
        let now = WallClock::now_ms(&*self.time);
        self.manager
            .resume_leave_driven(&self.group, now, DriveHold::Foreground)
            .await
            .unwrap_or_else(|_| panic!("the leave is carried on"))
            .status
    }

    /// The leave carried on: again while MDK owes it a step no refusal holds
    /// back, as an advance its own time budget ends leaves one on a slow
    /// machine.
    async fn carries_its_leave_on_to_a_step(&self) -> LeaveStatus {
        let mut status = self.carries_its_leave_on().await;
        for _ in 1..MAX_CONVERGENCE_RETICKS {
            if status != LeaveStatus::Pending {
                break;
            }
            let mut drive = self.me.host.drive().await.expect("a hold");
            let owed = drive.local(None, |rt| rt.leave_redrive_owed(&self.group));
            drop(drive);
            let waits = self.me.host.gate().commit_wait(&self.group).is_some();
            if !owed.expect("read") || waits {
                break;
            }
            status = self.carries_its_leave_on().await;
        }
        status
    }

    /// Whether the third member still lists this device, once it has taken in
    /// what the circle's relays keep and made the removal it then owes.
    async fn the_peer_still_lists_me(&self) -> bool {
        let peer = &self.peer;
        let manager = Arc::new(CircleManager::over_host_for_test(
            Arc::clone(&peer.host),
            &peer.keys,
        ));
        let driver = LiveDriver {
            clock: self.time.clone(),
        };
        let processor = EngineProcessor::with_driver(manager, EventBus::new(), driver);
        processor.set_background_burst(false);
        for event in self.relays[0].relay.published() {
            let _ = processor.process_group_event(&event, &CIRCLE).await;
        }
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            self.time.pass(Duration::from_secs(5));
            processor.drive_due().await;
        }
        let rx = peer
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        rx.members(&self.group)
            .is_ok_and(|members| members.iter().any(|member| member.id == self.me.id()))
    }

    /// A change of the user's MDK keeps queued behind the eviction of the
    /// member who left, which every relay has refused for an hour.
    async fn queues_a_change_behind_a_refused_eviction(&self) {
        self.owes_an_eviction().await;
        self.relays_answer(REFUSALS[0]);
        let _ = self.offered_by_hour(Driven::Idle, 60).await;
        self.time.pass(Duration::from_secs(3));
        let mut drive = self.me.host.drive().await.expect("a hold");
        let asked = drive
            .send_host_change(SendIntent::SelfUpdate {
                group_id: self.group.clone(),
            })
            .await;
        drop(drive);
        assert!(matches!(asked, Ok(Ok(_))), "premise: asked");
        assert!(self.holds_a_queued_change().await, "premise: queued");
    }

    /// What Haven reads of when the one change still owed a copy is sent again
    /// is what MDK answers for the circle.
    async fn reads_mdks_schedule(&self) -> Duration {
        let mut drive = self.me.host.drive().await.expect("a hold");
        let (rows, due) = drive.local(None, |rt| {
            let rows = rt.outbound_fanouts_for_group(&self.group);
            (rows, rt.outbound_fanout_retry_delay_ms(&self.group))
        });
        drop(drive);
        let rows = rows.expect("the rows");
        let [row] = rows.as_slice() else {
            panic!("premise: one change is owed");
        };
        let now = WallClock::now_ms(&*self.time);
        let read = self.me.host.routing().resend_wait_ms(row, now);
        assert_eq!(due.expect("the schedule"), Some(read));
        Duration::from_millis(read)
    }

    /// Whether the relay at `endpoint` was tried with the one change owed it
    /// and is left alone for now, read beside the hold that sends it.
    fn waits_to_send_again_to(&self, endpoint: &TransportEndpoint) -> bool {
        let rows = self.me.host.store().list_outbound_fanouts();
        let Some(mut row) = rows.expect("the rows").pop() else {
            return false;
        };
        for index in row.outstanding_target_indexes() {
            if row.target_endpoint(index) != Some(endpoint) {
                row.acknowledge_target(index, FanoutAcknowledgement::Echo)
                    .expect("a target of the row");
            }
        }
        let now = WallClock::now_ms(&*self.time);
        self.me.host.routing().resend_wait_ms(&row, now) > 0
    }

    async fn holds_a_queued_change(&self) -> bool {
        let mut drive = self.me.host.drive().await.expect("a hold");
        drive
            .local(None, |rt| rt.has_queued_outbound_intents(&self.group))
            .expect("the queue is read")
    }

    /// The leave of a circle whose third member takes this device's place, as
    /// the app asks it and carries it on.
    async fn hands_over_and_leaves(&self) {
        let now = WallClock::now_ms(&*self.time);
        let successor = self.peer.keys.public_key().to_bytes();
        let mut drive = self.me.host.drive().await.expect("a hold");
        let left = self
            .publishing()
            .hand_over_and_leave(&mut drive, &self.group, successor, now)
            .await;
        drop(drive);
        assert!(left.is_ok(), "the leave is asked");
    }

    /// Whether a change of the circle has been sent and no relay has taken it.
    async fn waits_for_a_relay(&self) -> bool {
        let drive = self.me.host.drive().await.expect("a hold");
        !matches!(drive.pending_commit(&self.group), Ok(None))
    }

    /// Whether the member who left is still listed.
    async fn still_lists_the_leaver(&self) -> bool {
        let rx = self
            .me
            .host
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold");
        let listed = rx
            .members(&self.group)
            .is_ok_and(|members| members.iter().any(|member| member.id == self.leaver.id()));
        drop(rx);
        listed
    }

    /// One background burst: its opening drive when it may send, the drives
    /// asked for, its location and its maintenance.
    async fn burst(&self, permitted: bool) {
        let epoch = self.me.latch.epoch();
        let ends = self.processor.burst_end(Some(30_000));
        if permitted {
            self.processor.drive_burst_open(true, epoch, ends).await;
        }
        self.processor.set_background_burst(true);
        self.processor.set_burst_end(ends);
        self.processor.request_drive();
        self.drives().await;
        self.locate(DriveMode::FinishOnly).await;
        if permitted {
            self.processor.burst_maintenance(true, epoch).await;
        }
        self.processor.leave_foreground();
    }
}

/// An hour of background bursts that may not send makes no change to a
/// circle, asks no relay of it anything and shares no location with it while
/// the removal of a member who left is owed; the first burst that may send
/// makes that removal.
#[tokio::test]
async fn an_hour_of_bursts_that_may_not_send_leaves_a_circles_relays_alone() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(Answer::Takes);
    let before = device.relays.each_ref().map(|r| r.relay.offers());
    for _ in 0..TICKS_AN_HOUR {
        device.burst(false).await;
        device.time.pass(LOCATION_TICK);
    }
    assert!(
        device.relays.each_ref().map(|r| r.relay.offers()) == before,
        "a burst that may not send sent something"
    );
    assert!(device.still_lists_the_leaver().await);

    device.burst(true).await;
    assert!(
        device.relays.iter().any(|r| !r.changes().is_empty()),
        "control: a burst that may send makes the removal"
    );
    assert!(!device.still_lists_the_leaver().await);
}

/// While every relay refuses the removal of a member who left, that member
/// can still open what is sealed for the circle: an hour in front of the user
/// seals no location for it.
#[tokio::test]
async fn no_location_is_sealed_in_the_hour_a_leavers_removal_is_refused() {
    for answer in REFUSALS {
        let device = Device::new(true).await;
        device.owes_an_eviction().await;
        device.relays_answer(answer);
        device.processor.set_background_burst(false);
        for tick in 1..=TICKS_AN_HOUR {
            device.time.pass(LOCATION_TICK);
            assert_eq!(device.locate(DriveMode::Full).await, SendHeld::DepartureDue);
            if tick % HEALTH_TICKS_EVERY == 0 {
                device.processor.request_drive();
            }
            device.drives().await;
        }
        assert!(
            device.changes().iter().all(|sent| !sent.is_empty()),
            "premise: each relay was offered the removal"
        );
        assert!(device.still_lists_the_leaver().await, "premise");
        assert!(
            device.relays.iter().all(|r| r.locations() == 0),
            "a location left for a circle its leaver can still read"
        );

        // Taken at last, the removal ends the hold.
        device.relays_answer(Answer::Takes);
        device.time.pass(Duration::from_hours(2));
        device.locate(DriveMode::Full).await;
        assert!(!device.still_lists_the_leaver().await);
    }
}

/// Each relay was offered exactly one more change than `before`, a new one.
fn each_was_offered_one_more(device: &Device, before: &[Vec<EventId>; 2]) {
    for (now, before) in device.changes().iter().zip(before) {
        assert!(now.len() == before.len() + 1, "a relay was not asked once");
        assert!(now.last().is_some_and(|last| !before.contains(last)));
    }
}

/// One change more than `before` was offered: to both relays or, when MDK
/// gave the second send up once the first relay had taken it, to one.
fn one_more_was_offered(device: &Device, before: &[Vec<EventId>; 2]) {
    let mut made = device.changes().concat();
    made.retain(|id| !before.concat().contains(id));
    made.sort_unstable();
    made.dedup();
    assert!(made.len() == 1, "not one change was made");
}

/// Each relay was offered exactly one more change than `before`: the last one
/// again.
fn each_was_offered_it_again(device: &Device, before: &[Vec<EventId>; 2]) {
    for (now, before) in device.changes().iter().zip(before) {
        assert!(now.len() == before.len() + 1, "a relay was not asked once");
        assert!(now.last() == before.last(), "another change was sent");
    }
}

/// An invite the user asks for is offered to every relay at once, in the wait
/// that follows a refused removal the engine made by itself.
#[tokio::test]
async fn an_invite_waits_for_no_relay_that_refused_the_engines_own_change() {
    for answer in REFUSALS {
        let device = Device::new(true).await;
        device.owes_an_eviction().await;
        device.relays_answer(answer);
        device.locate(DriveMode::Full).await;
        let before = device.changes();
        assert!(before.iter().all(|b| b.len() == 1), "premise: refused");

        let (invitee, inbox) = (device.time.party(), ScriptedRelay::start());
        let package = key_package(&invitee, &inbox).await;
        let named = vec![(invitee.id(), package, endpoints(&[&inbox]))];
        let mut drive = device.me.host.drive().await.expect("a hold");
        let made = device
            .publishing()
            .add_members(&mut drive, &device.group, named)
            .await
            .unwrap_or_else(|_| panic!("the invite is asked"));
        drop(drive);
        each_was_offered_one_more(&device, &before);
        assert_eq!(made.status, EvolutionStatus::RolledBack);
        assert!(
            inbox.published().is_empty(),
            "a Welcome of an undone invite"
        );
    }
}

/// A refusal of a change the user asked for begins no wait: the next change
/// the engine makes by itself is offered at once.
#[tokio::test]
async fn a_refused_invite_holds_back_no_change_the_engine_makes() {
    let device = Device::new(true).await;
    device.relays_answer(REFUSALS[0]);
    let (invitee, inbox) = (device.time.party(), ScriptedRelay::start());
    let package = key_package(&invitee, &inbox).await;
    let named = vec![(invitee.id(), package, endpoints(&[&inbox]))];
    let mut drive = device.me.host.drive().await.expect("a hold");
    let made = device
        .publishing()
        .add_members(&mut drive, &device.group, named)
        .await
        .unwrap_or_else(|_| panic!("the invite is asked"));
    drop(drive);
    assert_eq!(made.status, EvolutionStatus::RolledBack, "premise");

    let before = device.changes();
    device.updates_itself(&device.group).await;
    each_was_offered_one_more(&device, &before);
}

/// A leave the user asks for is offered to every relay at once, in the wait
/// that follows a refused self-update of a device that has just joined.
#[tokio::test]
async fn a_leave_waits_for_no_relay_that_refused_a_joiners_self_update() {
    for answer in REFUSALS {
        let device = Device::new(false).await;
        device.relays_answer(answer);
        device.me.host.mark_caught_up(&device.group);
        device.processor.set_background_burst(false);
        for _ in 0..TICKS_AN_HOUR {
            if !device.relays[0].changes().is_empty() {
                break;
            }
            device.time.pass(LOCATION_TICK);
            device.processor.drive_due().await;
        }
        let before = device.changes();
        assert!(before.iter().all(|b| b.len() == 1), "premise: refused");

        let mut drive = device.me.host.drive().await.expect("a hold");
        let left = device
            .publishing()
            .leave(&mut drive, &device.group, WallClock::now_ms(&*device.time))
            .await
            .unwrap_or_else(|_| panic!("the leave is asked"));
        drop(drive);
        each_was_offered_one_more(&device, &before);
        assert_eq!(left.status, LeaveStatus::Pending);
    }
}

/// An admin's leave is offered to every relay at once: the step-down it
/// begins with waits neither for the wait after a refusal nor for a relay
/// that asked for authentication, though the engine makes it by itself.
#[tokio::test]
async fn an_admins_leave_waits_for_no_relay_that_refused_the_engines_own_change() {
    for answer in REFUSALS {
        let device = Device::with_a_co_admin().await;
        device.relays_answer(answer);
        let before = device.changes();
        device.updates_itself(&device.group).await;
        each_was_offered_one_more(&device, &before);
        device.time.pass(Duration::from_secs(5));
        let before = device.changes();

        let waits = || device.me.host.gate().commit_wait(&device.group).is_some();
        assert!(waits(), "premise: the refusal began a wait");
        device.leaves().await;
        assert!(!waits(), "the press did not end the wait");
        // MDK steps down once the circle has settled, in a later hold: one
        // that may not send undoes it, unoffered.
        device.time.pass(Duration::from_secs(5));
        device.burst(false).await;
        assert!(device.changes() == before, "premise: nothing was offered");
        device.time.pass(Duration::from_secs(5));
        assert_eq!(device.carries_its_leave_on().await, LeaveStatus::Pending);
        each_was_offered_one_more(&device, &before);

        // Made again, it waits, until the user presses again.
        let before = device.changes();
        device.time.pass(Duration::from_secs(5));
        device.carries_its_leave_on().await;
        assert!(device.changes() == before, "it was not paced");
        device.leaves().await;
        device.time.pass(Duration::from_secs(5));
        device.carries_its_leave_on().await;
        each_was_offered_one_more(&device, &before);
    }
}

/// So is the leave of a circle's only admin, once the hand-over it needs is
/// taken, whether or not the engine owed a removal before it: a relay that
/// asked for authentication meanwhile is offered the step-down too.
#[tokio::test]
async fn a_sole_admins_leave_reaches_a_relay_that_refused_its_hand_over() {
    for owes_a_removal in [false, true] {
        let device = Device::new(true).await;
        // Both refuse, since MDK stops asking one once the other has taken it.
        device.relays[0].answers(REFUSALS[0]);
        device.relays[1].answers(REFUSALS[1]);
        device.updates_itself(&device.group).await;
        let before = device.changes();
        assert!(!before[1].is_empty(), "premise: refused");
        if owes_a_removal {
            device.owes_an_eviction().await;
        }

        device.relays[0].answers(Answer::Takes);
        device.leaves().await;
        let taken = device.relays[0].changes().len();
        let made = 1 + usize::from(owes_a_removal);
        assert!(taken == before[0].len() + made, "premise: handed over");

        device.relays[0].answers(REFUSALS[0]);
        device.time.pass(Duration::from_secs(5));
        device.carries_its_leave_on().await;
        let [asked, walled] = device.changes();
        let step_down = asked.get(taken).expect("the step-down was made");
        assert!(walled.contains(step_down), "a relay was not asked");
    }
}

/// The circle's only admin leaves while members who left before are still to
/// be removed, which relays refused and now take: the press removes them, is
/// never answered as an error, and hands the circle to the member who stays.
#[tokio::test]
async fn a_sole_admins_leave_hands_the_circle_to_a_member_who_stays() {
    for (refusal, leavers) in [(REFUSALS[0], 1), (REFUSALS[1], 1), (REFUSALS[0], 2)] {
        for hand_over_taken in [true, false] {
            let device = Device::whose_leavers_come_first(1 + leavers).await;
            for member in &device.more {
                device.takes_in_the_leave_of(member).await;
            }
            device.owes_an_eviction().await;
            device.relays_answer(refusal);
            let _ = device.offered_by_hour(Driven::Idle, 60).await;
            if hand_over_taken {
                device.relays_answer(Answer::Takes);
            } else {
                device.relays[0].answers(Answer::TakesOne);
                device.relays[1].answers(Answer::Silent);
            }
            device.time.pass(Duration::from_secs(5));
            assert!(device.still_lists_the_leaver().await, "premise");

            let pressed = device.leaves().await;
            assert!(!device.still_lists_the_leaver().await, "premise: removed");
            let stays = device.peer.keys.public_key();
            if hand_over_taken {
                // MDK may have the request to leave out by now, or not yet.
                assert_ne!(pressed, LeaveStatus::Completed);
                assert!(device.admins().await.contains(&stays.to_bytes()));
            } else {
                assert_eq!(pressed, LeaveStatus::Pending);
                let kept = device.manager.kept_successor_for_test(&device.group);
                assert!(kept == Some(stays), "the leave names another successor");
            }

            device.relays_answer(Answer::Takes);
            for _ in 0..12 {
                device.time.pass(Duration::from_secs(10));
                device.drives_in_front().await;
            }
            assert_eq!(device.carries_its_leave_on().await, LeaveStatus::Proposed);
            assert!(
                device.admins().await == [stays.to_bytes()],
                "not handed over"
            );
            device.time.pass(Duration::from_hours(24));
            assert_eq!(device.carries_its_leave_on().await, LeaveStatus::Completed);
        }
    }
}

/// With no other member left to hand the circle to, once those removals are
/// made, the same press ends the leave.
#[tokio::test]
async fn a_sole_admins_leave_ends_at_once_when_every_other_member_has_left() {
    let device = Device::new(true).await;
    device.takes_in_the_leave_of(&device.peer).await;
    device.owes_an_eviction().await;
    device.relays_answer(REFUSALS[0]);
    let _ = device.offered_by_hour(Driven::Idle, 60).await;
    device.relays_answer(Answer::Takes);
    device.time.pass(Duration::from_secs(5));
    assert!(device.still_lists_the_leaver().await, "premise");
    assert_eq!(device.leaves().await, LeaveStatus::Completed);
    assert!(!device.me.host.gate().marks_leave(&device.group));
}

/// The member a leave was to hand the circle to leaves while it waits: what
/// carries it on, the app's own call or a drive, makes that removal and hands
/// the circle to a member who stays.
#[tokio::test]
async fn a_leave_carried_on_hands_the_circle_to_a_member_who_stays() {
    for by_a_drive in [false, true] {
        let device = Device::whose_leavers_come_first(2).await;
        device.relays_answer(REFUSALS[0]);
        assert_eq!(device.leaves().await, LeaveStatus::Pending);
        let kept = device.manager.kept_successor_for_test(&device.group);
        assert!(kept == Some(device.leaver.keys.public_key()), "premise");
        device.owes_an_eviction().await;
        assert!(device.still_lists_the_leaver().await, "premise");
        device.relays_answer(Answer::Takes);
        device.time.pass(Duration::from_mins(2));

        if by_a_drive {
            device.drives_in_front().await;
        } else {
            let _ = device.carries_its_leave_on().await;
        }
        assert!(!device.still_lists_the_leaver().await, "premise: removed");
        let stays = device.peer.keys.public_key().to_bytes();
        assert!(device.admins().await.contains(&stays), "not handed over");
    }
}

/// While every relay refuses an admin's leave, each is offered it at most
/// seven times in the first hour and twice in each later one. At its bound the
/// leave asks every relay once more before it ends here, and one that takes it
/// then has the others see the member gone.
#[tokio::test]
async fn an_admins_refused_leave_is_paced_and_asks_every_relay_at_its_bound() {
    for refusal in REFUSALS {
        for at_the_bound in [Answer::Takes, refusal] {
            let device = Device::with_a_co_admin().await;
            device.relays_answer(refusal);
            let mut before = device.changes();
            device.leaves().await;
            for hour in 0..24 {
                // The last quarter of an hour is the bound's.
                let (tries, apart) = match hour {
                    0 => (30, 2),
                    23 => (3, 15),
                    _ => (4, 15),
                };
                for _ in 0..tries {
                    device.time.pass(Duration::from_mins(apart));
                    let status = device.carries_its_leave_on_to_a_step().await;
                    assert_eq!(status, LeaveStatus::Pending);
                }
                for (now, before) in device.changes().iter().zip(&before) {
                    let offered = now.len() - before.len();
                    assert!((1..=if hour == 0 { 7 } else { 2 }).contains(&offered));
                }
                before = device.changes();
            }

            device.relays_answer(at_the_bound);
            device.time.pass(Duration::from_mins(15));
            let ended = device.carries_its_leave_on_to_a_step().await;
            assert_eq!(ended, LeaveStatus::Completed);
            if matches!(at_the_bound, Answer::Takes) {
                assert!(!device.the_peer_still_lists_me().await);
            } else {
                each_was_offered_one_more(&device, &before);
            }
        }
    }
}

/// A change the user makes, or a leave, ends the wait an earlier refusal
/// began: once the relays take changes again, what MDK queued behind the
/// removal of a member who left goes out with it, not at the wait's end.
#[tokio::test]
async fn a_press_lets_out_a_change_queued_behind_a_refused_removal() {
    for leaving in [false, true] {
        let device = Device::new(true).await;
        device.queues_a_change_behind_a_refused_eviction().await;
        device.relays_answer(Answer::Takes);
        // Each time the removal is due again, before what is queued.
        device.time.pass(Duration::from_secs(3));
        device.processor.drive_due().await;
        assert!(device.holds_a_queued_change().await, "premise: it waits");
        device.time.pass(Duration::from_secs(3));

        if leaving {
            device.leaves().await;
        } else {
            let successor = device.peer.keys.public_key().to_bytes();
            let mut drive = device.me.host.drive().await.expect("a hold");
            let made = device
                .publishing()
                .admin_handoff(&mut drive, &device.group, successor)
                .await;
            drop(drive);
            assert!(made.is_ok(), "the change is asked");
        }
        for _ in 0..3 {
            device.time.pass(Duration::from_secs(5));
            device.processor.drive_due().await;
        }
        assert!(!device.still_lists_the_leaver().await);
        assert!(!device.holds_a_queued_change().await, "it still waits");
    }
}

/// So does the last try of a leave whose hand-over waits behind that change.
#[tokio::test]
async fn a_leave_at_its_bound_lets_out_what_its_hand_over_waits_behind() {
    let device = Device::new(true).await;
    device.queues_a_change_behind_a_refused_eviction().await;
    device.hands_over_and_leaves().await;
    for _ in 0..23 {
        device.time.pass(Duration::from_mins(61));
        device.hands_over_and_leaves().await;
    }
    device.relays_answer(Answer::Takes);
    device.time.pass(Duration::from_mins(40));
    assert!(
        device.me.host.gate().commit_wait(&device.group).is_some(),
        "premise: a wait runs"
    );
    assert!(device.holds_a_queued_change().await, "premise");
    device.hands_over_and_leaves().await;
    assert!(!device.still_lists_the_leaver().await);
}

/// While a relay leaves a change unanswered, the live plane drives when the
/// record's schedule has that relay due, not again as each drive ends: an
/// hour holds as many drives as sends, whether or not another relay took it.
#[tokio::test]
async fn an_unanswered_change_is_driven_when_its_relay_is_due_and_not_between() {
    for (second, made) in [
        (Answer::Silent, EvolutionStatus::Unresolved),
        (Answer::Takes, EvolutionStatus::Confirmed),
    ] {
        let device = Device::new(true).await;
        device.relays[0].answers(Answer::Silent);
        device.relays[1].answers(second);
        device.processor.set_background_burst(false);
        assert!(device.removes_a_member().await == made, "premise");

        device.processor.request_drive();
        let drives = device.drives_within(Duration::from_hours(1), 8).await;
        let sent = device.relays[0].changes().len();
        assert!(sent >= 6, "the unanswered relay is still asked");
        assert!(drives <= sent + 1, "a drive with no relay due");
    }
}

/// What a relay says to have a device send more slowly.
const SLOWER: Answer = Answer::Refuses("rate-limited: slow down");

/// A change its relays ask to be sent more slowly is driven when the first of
/// their waits ends, not in between: an hour holds no more drives than sends.
/// Taken at last, it is applied at the end of a wait with no other wake.
#[tokio::test]
async fn a_change_a_relay_asks_to_slow_down_is_driven_as_each_wait_ends() {
    let device = Device::new(true).await;
    device.relays_answer(SLOWER);
    device.processor.set_background_burst(false);
    assert!(
        device.removes_a_member().await == EvolutionStatus::Unresolved,
        "premise"
    );
    device.processor.request_drive();
    let drives = device.drives_within(Duration::from_hours(1), 14).await;
    let sent: usize = device.changes().iter().map(Vec::len).sum();
    assert!(device.changes().iter().all(|c| c.len() >= 5), "still tried");
    assert!(drives <= sent, "a drive with no relay due");

    device.relays_answer(Answer::Takes);
    device.drives_within(Duration::from_hours(1), 4).await;
    assert!(!device.waits_for_a_relay().await, "it was forgotten");
}

/// A relay that asks for a slower pace delays no other: a change its circle's
/// other relay left unanswered, or another circle's, is sent again when that
/// relay is due.
#[tokio::test]
async fn a_relay_that_asks_to_slow_down_delays_no_other_relay_or_circle() {
    let device = Device::new(true).await;
    let other = Watched::new();
    let second = found_at(&device.me, [0x5e; 32], &[&other.relay], vec![]).await;
    device.relays[0].answers(SLOWER);
    device.relays[1].answers(Answer::Silent);
    device.processor.set_background_burst(false);
    device.updates_itself(&device.group).await;
    device.processor.request_drive();
    device.drives_within(Duration::from_secs(35), 4).await;
    assert!(device.relays[0].changes().len() == 1, "premise: it waits");
    assert!(
        device.relays[1].changes().len() == 2,
        "the other relay waits"
    );

    device.time.pass(Duration::from_hours(2));
    device.relays_answer(SLOWER);
    device.processor.drive_due().await;
    other.answers(Answer::Silent);
    device.updates_itself(&second).await;
    let before = device.changes();
    device.processor.request_drive();
    device.drives_within(Duration::from_secs(35), 4).await;
    assert!(device.changes() == before, "premise: it waits");
    assert!(other.changes().len() == 2, "the other circle waits");
}

/// The copy one relay is still owed of a change another took is sent when it is
/// due, and hurries no drive while the relays have asked for the change behind
/// it more slowly; nor once MDK alone still keeps that relay waiting.
#[tokio::test]
async fn a_change_still_owed_a_copy_hurries_no_drive_of_the_one_behind_it() {
    for past_havens_wait in [false, true] {
        let device = Device::new(true).await;
        device.processor.set_background_burst(false);
        device.relays[0].answers(Answer::Takes);
        device.relays[1].answers(Answer::Silent);
        device.updates_itself(&device.group).await;
        device.processor.request_drive();
        // The first relay's answer may have ended the send to the second.
        device.drives_within(Duration::from_mins(2), 8).await;
        let mut copy_due = None;
        if past_havens_wait {
            for _ in 0..12 {
                device.drives_within(Duration::from_mins(15), 8).await;
                copy_due = Some(device.reads_mdks_schedule().await);
            }
            device.hears_a_location_taken_by(1).await;
            // The removal's waits are spread by its event id, a random one, and
            // a drive that ends just before the copy is due comes back for it
            // up to five seconds late. Begun now, the removal is sent at most
            // 525 s and then at least 900 s on, never beside the copy.
            let ahead = Duration::from_secs(700);
            let left = copy_due.and_then(|due| due.checked_sub(ahead));
            device.time.pass(left.expect("premise: MDK waits longer"));
            copy_due = Some(ahead);
        }
        device.relays_answer(SLOWER);
        let copy = device.relays[0].changes()[0];
        let copies = || {
            let sent = device.relays[1].changes();
            sent.iter().filter(|id| **id == copy).count()
        };
        let before = copies();
        assert!(
            device.removes_a_member().await == EvolutionStatus::Unresolved,
            "premise"
        );
        device.processor.request_drive();
        let sends = device.relays[0].changes().len();
        let mut first = 0;
        if let Some(due) = copy_due {
            // By then each relay is left alone longer for the change behind it.
            first += device.drives_within(due + Duration::from_secs(1), 40).await;
            assert!(copies() > before, "the copy owed was not sent when due");
        }
        first += device.drives_within(Duration::from_hours(1), 40).await;
        assert!(copies() > before, "the copy owed was never sent again");
        let later = device.drives_within(Duration::from_hours(2), 40).await;
        assert!(first <= 16 && later <= 8, "{first} then {later} drives");
        let sends = device.relays[0].changes().len() - sends;
        assert!((6..=10).contains(&sends), "{sends} sends");
    }
}

/// A drive that ends just before a copy is due comes back for it five seconds
/// later, no sooner and no later (the processor's `DRIVE_TIMER_FLOOR_MS`, a
/// promise of `SECURITY.md`), and the copy is sent once.
#[tokio::test]
async fn a_copy_due_just_after_a_drive_is_sent_five_seconds_after_it() {
    const FLOOR: Duration = Duration::from_secs(5);
    let device = Device::new(true).await;
    device.processor.set_background_burst(false);
    device.relays[0].answers(Answer::Takes);
    device.relays[1].answers(Answer::Silent);
    device.updates_itself(&device.group).await;
    device.processor.request_drive();
    // The first relay's answer may have ended the send to the second.
    device.drives_within(Duration::from_mins(2), 8).await;
    let parts = device.processor.for_test();
    let due = parts.drive_due_in().expect("premise: a copy is owed");
    let early = due.checked_sub(Duration::from_secs(2));
    device.time.pass(early.expect("premise: it is not due yet"));
    let before = device.changes().map(|sent| sent.len());

    device.processor.request_drive();
    device.drives_within(Duration::ZERO, 1).await;
    let sent = device.changes().map(|sent| sent.len());
    assert!(sent == before, "a copy was sent before it was due");
    assert_eq!(parts.drive_due_in(), Some(FLOOR));

    device.drives_within(FLOOR, 1).await;
    let sent = device.changes().map(|sent| sent.len());
    assert!(sent == [before[0], before[1] + 1], "not sent exactly once");
}

/// A relay that cannot be reached is owed the copy of a change another took on
/// MDK's schedule for one, from five seconds to an hour and no longer.
#[tokio::test]
async fn a_copy_owed_to_a_relay_that_cannot_be_reached_is_read_as_mdk_sends_it() {
    const HOUR: Duration = Duration::from_hours(1);
    let device = Device::new(true).await;
    // Bound and never listening: nobody else gets the port, and every dial of
    // it is refused.
    let unreachable = tokio::net::TcpSocket::new_v4().expect("a socket");
    unreachable
        .bind(([127, 0, 0, 1], 0).into())
        .expect("a loopback port");
    let port = unreachable.local_addr().expect("its address").port();
    let unreachable = TransportEndpoint(format!("ws://127.0.0.1:{port}"));
    let mut relays = endpoints(&[&device.relays[0].relay]);
    relays.push(unreachable.clone());
    device.me.host.routing().set_circle(
        CIRCLE.to_vec(),
        Some(CircleRoute {
            group: device.group.clone(),
            relays,
            retained_since: None,
        }),
    );
    device.processor.set_background_burst(false);
    // The first relay answers once the dial of the other was refused: MDK
    // gives up a send under way as soon as one relay has taken the change.
    let (answer, held) = tokio::sync::watch::channel(false);
    device.relays[0]
        .relay
        .on_publish(move |_| Verdict::HoldThen(held.clone(), Box::new(Verdict::Keep)));
    let refused = async {
        while !device.waits_to_send_again_to(&unreachable) {
            tokio::task::yield_now().await;
        }
        answer.send_replace(true);
    };
    tokio::join!(device.updates_itself(&device.group), refused);
    device.processor.request_drive();

    let mut waits = Vec::new();
    for _ in 0..16 {
        let due = waits.last().copied().unwrap_or_default();
        device.drives_within(due + Duration::from_secs(1), 2).await;
        waits.push(device.reads_mdks_schedule().await);
    }

    assert!(
        waits[0] < Duration::from_secs(10),
        "premise: a prompt first"
    );
    assert!(waits.iter().all(|wait| *wait <= HOUR));
    let longest = waits
        .iter()
        .filter(|w| **w > Duration::from_mins(58))
        .count();
    assert!(longest >= 2, "premise: never past the longest wait");
}

/// An event the session was about to take in as it was stopped, behind a hold
/// that outlasted the stop's own work, sends no change that is due again: the
/// stop waits for no relay.
#[tokio::test]
async fn an_event_taken_in_behind_a_stop_sends_no_change_again() {
    let device = Device::new(true).await;
    device.relays_answer(Answer::Silent);
    assert!(
        device.removes_a_member().await == EvolutionStatus::Unresolved,
        "premise"
    );
    let (arrive, arrives) = tokio::sync::watch::channel(false);
    let event = Frame::Event(device.an_unread_event());
    device.relays[0]
        .relay
        .answer(|_| true, vec![Frame::Eose, Frame::Hold(arrives), event]);
    let driver = LiveDriver {
        clock: device.time.clone(),
    };
    let core = LiveSyncCore::new_local_with_driver_for_test(Arc::clone(&device.manager), driver);
    let circle = CircleSpec {
        group_id_hex: hex::encode(CIRCLE),
        relays: device
            .relays
            .iter()
            .map(|relay| relay.relay.url().to_owned())
            .collect(),
    };
    let urls = circle.relays.clone();
    device.manager.keep_circle_for_test(&device.group, CIRCLE);
    core.start(&[circle], &[]).await.expect("it starts");
    // What the first end of stored events has the session do is done before it
    // takes in the second: then it waits for the event alone.
    let settled = |url: &String| {
        RelayUrl::parse(url).is_ok_and(|relay| core.endpoint_settled_for_test(&relay))
    };
    core.settles_until_for_test(|| urls.iter().all(settled))
        .await;

    let busy = device.me.host.receive(DriveMode::FinishOnly).await;
    let offers = || device.relays.each_ref().map(|relay| relay.relay.offers());
    for relay in &device.relays {
        relay.relay.on_publish(|_| Verdict::KeepSilently);
    }
    let before = offers();
    device.time.pass(Duration::from_mins(5));
    arrive.send_replace(true);
    while core.group_events_taken_in_for_test().is_empty() {
        tokio::task::yield_now().await;
    }
    let stop = core.stop();
    futures::pin_mut!(stop);
    // The stop lets go of the lifecycle as it begins to wait for its tasks.
    tokio::select! {
        biased;
        _ = &mut stop => panic!("premise: the event was not waiting"),
        lifecycle = core.hold_lifecycle_for_test() => drop(lifecycle),
    }
    // The stop's wait for its tasks runs only while none of them has anything
    // to do: a slow machine does not end it.
    tokio::time::pause();
    drop(busy.expect("a hold"));

    let stopped = stop.await;

    assert!(offers() == before, "a change was sent again");
    assert_eq!(stopped, StopOutcome::Drained, "it waited for a relay");
}

/// A relay that takes another circle's change is sent the one it had asked to
/// have more slowly at once, not when its circle's other relay is due.
#[tokio::test]
async fn a_relay_that_takes_a_change_again_is_sent_the_one_that_waited() {
    let device = Device::new(true).await;
    let relays = [&device.relays[1].relay];
    let second = found_at(&device.me, [0x5e; 32], &relays, vec![]).await;
    device.relays_answer(SLOWER);
    device.processor.set_background_burst(false);
    assert!(
        device.removes_a_member().await == EvolutionStatus::Unresolved,
        "premise"
    );
    device.relays[1].answers(Answer::Takes);
    device.updates_itself(&second).await;
    assert!(device.waits_for_a_relay().await, "premise");
    device.processor.request_drive();
    device.drives_within(Duration::from_secs(10), 4).await;
    assert!(!device.waits_for_a_relay().await, "it still waits");
}

/// A commit the device makes while it takes an event in is driven again at
/// once, and one a relay then acknowledges is followed by the Welcome it
/// owes with no wake but the schedule's.
#[tokio::test]
async fn a_send_owed_after_a_receive_or_an_acknowledgement_is_still_made() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(Answer::Silent);
    device.processor.set_background_burst(false);
    let _ = device.processor.for_test().drive_was_requested();
    device.takes_in_an_unread_event().await;
    assert!(
        device.relays.iter().all(|r| r.changes().len() == 1),
        "premise: the removal was made and sent as the event was taken in"
    );
    assert!(
        device.processor.for_test().drive_was_requested(),
        "nothing drives what the receive left owed"
    );

    let device = Device::new(true).await;
    device.relays_answer(Answer::Silent);
    device.processor.set_background_burst(false);
    let (invitee, inbox) = (device.time.party(), ScriptedRelay::start());
    let package = key_package(&invitee, &inbox).await;
    let named = vec![(invitee.id(), package, endpoints(&[&inbox]))];
    let mut drive = device.me.host.drive().await.expect("a hold");
    let made = device
        .publishing()
        .add_members(&mut drive, &device.group, named)
        .await
        .unwrap_or_else(|_| panic!("the invite is asked"));
    drop(drive);
    assert!(made.status == EvolutionStatus::Unresolved, "premise");
    assert!(inbox.published().is_empty(), "premise");
    device.relays_answer(Answer::Takes);
    device.processor.request_drive();
    device.drives_within(Duration::from_mins(2), 8).await;
    assert!(inbox.published().len() == 1, "the Welcome never left");
}

/// A drive one circle's relays used the whole time of goes on to the others
/// at once: a circle waits for no other's schedule.
#[tokio::test]
async fn a_drive_that_ran_out_of_time_goes_on_to_the_circles_it_did_not_reach() {
    let device = Device::new(true).await;
    let other = Watched::new();
    let second = found_at(&device.me, [0x5e; 32], &[&other.relay], vec![]).await;
    device.relays_answer(Answer::Silent);
    other.answers(Answer::Silent);
    let mut drive = device.me.host.drive().await.expect("a hold");
    for group_id in [device.group.clone(), second] {
        let sent = drive.send(SendIntent::SelfUpdate { group_id }).await;
        assert!(matches!(sent, Ok(Ok(_))), "premise: a change is made");
    }
    drop(drive);
    device.time.pass(Duration::from_mins(5));

    // Each send takes all the time a drive has.
    for relay in [&device.relays[0], &other] {
        let (time, changes) = (Arc::clone(&device.time), Arc::clone(&relay.changes));
        relay.relay.on_publish(move |event| {
            time.pass(Duration::from_mins(2));
            changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event.id);
            Verdict::HangUp
        });
    }
    device.processor.set_background_burst(false);
    let _ = device.processor.for_test().drive_was_requested();
    device.processor.drive_due().await;
    let sent = || device.relays[0].changes().len() + other.changes().len();
    assert!(sent() == 3, "premise: one circle's change was sent again");
    assert!(
        device.processor.for_test().drive_was_requested(),
        "the other circle waits for this one's schedule"
    );
    device.processor.drive_due().await;
    assert!(sent() == 4, "the other circle's change was not sent");
}

/// So does one whose sends were all settled, taken or refused: it did not
/// reach every circle, whatever became of what it sent.
#[tokio::test]
async fn a_drive_that_ran_out_of_time_on_settled_sends_goes_on_too() {
    for taken in [true, false] {
        let device = Device::new(true).await;
        let circles = [Watched::new(), Watched::new()];
        for (routing, circle) in [[0x5e; 32], [0x5f; 32]].into_iter().zip(&circles) {
            let group_id = found_at(&device.me, routing, &[&circle.relay], vec![]).await;
            // Made in a hold that may not send, for the next that may.
            let mut drive = device.me.host.drive().await.expect("a hold");
            device.me.host.gate().set(DriveMode::FinishOnly);
            let asked = drive
                .send_host_change(SendIntent::SelfUpdate { group_id })
                .await;
            drop(drive);
            assert!(matches!(asked, Ok(Ok(_))), "premise: asked");
        }
        device.time.pass(Duration::from_mins(5));
        for circle in &circles {
            let (time, changes) = (Arc::clone(&device.time), Arc::clone(&circle.changes));
            circle.relay.on_publish(move |event| {
                time.pass(Duration::from_mins(2));
                changes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(event.id);
                if taken {
                    Verdict::Keep
                } else {
                    Verdict::Refuse("blocked: not here".to_owned())
                }
            });
        }
        device.processor.set_background_burst(false);
        let _ = device.processor.for_test().drive_was_requested();
        device.processor.drive_due().await;
        let sent = || circles[0].changes().len() + circles[1].changes().len();
        assert!(sent() == 1, "premise: one circle's change was sent");
        assert!(
            device.processor.for_test().drive_was_requested(),
            "the other circle waits for an unrelated wake"
        );
        device.processor.drive_due().await;
        assert!(sent() == 2, "the other circle's change was not sent");
    }
}

/// A drive begun once its burst's time has run out reaches no circle, and asks
/// for no other to do the same.
#[tokio::test]
async fn a_drive_past_its_bursts_end_asks_for_no_other() {
    let device = Device::new(true).await;
    device.processor.set_background_burst(true);
    let ends = device.processor.burst_end(Some(30_000));
    device.processor.set_burst_end(ends);
    device.time.pass(Duration::from_secs(31));
    let _ = device.processor.for_test().drive_was_requested();
    device.processor.drive_due().await;
    assert!(!device.processor.for_test().drive_was_requested());
}

/// A drive in which a relay took a change asks for the next, which makes what
/// was queued behind it; once nothing is queued no more is asked.
#[tokio::test]
async fn changes_queued_behind_one_another_are_made_with_no_other_wake() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(Answer::Takes);
    device.processor.set_background_burst(false);
    let peer = device.peer.id();
    let group_id = device.group.clone();
    let mut drive = device.me.host.drive().await.expect("a hold");
    for intent in [
        SendIntent::RemoveMembers {
            group_id: group_id.clone(),
            members: vec![peer.clone()],
        },
        SendIntent::SelfUpdate { group_id },
    ] {
        let asked = drive.send_host_change(intent).await;
        assert!(matches!(asked, Ok(Ok(_))), "premise: asked");
    }
    drop(drive);
    assert!(device.holds_a_queued_change().await, "premise: queued");
    let _ = device.processor.for_test().drive_was_requested();
    device.time.pass(Duration::from_secs(5));
    device.processor.drive_due().await;
    device.drives().await;
    assert!(!device.holds_a_queued_change().await, "one still waits");
    assert!(!device.processor.for_test().drive_was_requested());
}

/// A drive that only held a removal back, or whose change every relay
/// refused, asks for no other: it would do the same again.
#[tokio::test]
async fn a_drive_that_sent_nothing_asks_for_no_other() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(REFUSALS[0]);
    device.processor.set_background_burst(false);
    let _ = device.processor.for_test().drive_was_requested();
    device.processor.drive_due().await;
    let refused = device.changes();
    assert!(refused.iter().all(|c| c.len() == 1), "premise: refused");
    assert!(!device.processor.for_test().drive_was_requested());

    device.time.pass(Duration::from_secs(5));
    device.processor.drive_due().await;
    assert!(device.changes() == refused, "premise: held back");
    assert!(!device.processor.for_test().drive_was_requested());
    assert!(device.processor.for_test().drive_due_in().is_none());
}

/// While every relay refuses the removal of a member who left, each is
/// offered it at most seven times in the first hour and twice in each later
/// one, whatever the device takes in meanwhile, in front and in bursts.
async fn a_refused_removal_is_paced(how: Driven, minutes: usize) {
    for answer in REFUSALS {
        let device = Device::new(true).await;
        device.owes_an_eviction().await;
        device.relays_answer(answer);
        let offered = device.offered_by_hour(how, minutes).await;
        assert!(paced(&offered), "a refused removal was offered too often");
        assert!(
            offered[0].iter().all(|n| *n >= 5),
            "the removal is still tried"
        );
        assert!(device.still_lists_the_leaver().await, "premise");
    }
}

#[tokio::test]
async fn a_refused_removal_is_paced_while_nothing_arrives() {
    a_refused_removal_is_paced(Driven::Idle, 180).await;
}

#[tokio::test]
async fn a_refused_removal_is_paced_while_peers_share() {
    a_refused_removal_is_paced(Driven::Peers(60), 180).await;
}

#[tokio::test]
async fn a_refused_removal_is_paced_while_unread_events_arrive() {
    a_refused_removal_is_paced(Driven::Unread(60), 120).await;
}

#[tokio::test]
async fn a_refused_removal_is_paced_while_unread_events_arrive_often() {
    a_refused_removal_is_paced(Driven::Unread(10), 20).await;
}

#[tokio::test]
async fn a_refused_removal_is_paced_in_background_bursts() {
    a_refused_removal_is_paced(Driven::Bursts, 180).await;
}

/// No receive waits for a removal the wait would not let out, and none wakes
/// the session for it: reading on, it keeps pace with what arrives. Once the
/// wait has ended, a drive could make it.
#[tokio::test]
async fn a_receive_waits_for_no_removal_the_wait_holds_back() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(REFUSALS[0]);
    device.locate(DriveMode::Full).await;
    assert!(
        device.changes().iter().all(|offered| offered.len() == 1),
        "premise: refused"
    );
    device.processor.set_background_burst(false);
    for (wait, may_be_made) in [(0, false), (3, false), (60, true)] {
        device.time.pass(Duration::from_secs(wait));
        assert!(
            device.a_drive_could_make_the_removal().await == may_be_made,
            "after {wait} s more"
        );
        if !may_be_made {
            device.processor.drive_due().await;
            let parts = device.processor.for_test();
            assert!(parts.drive_due_in().is_none(), "woken inside the wait");
            device.takes_in_an_unread_event().await;
            assert!(!parts.drive_was_requested(), "asked for inside the wait");
        }
    }
}

/// The wait is one circle's: a change of another circle on the same relays is
/// offered while the first one's removal waits.
#[tokio::test]
async fn a_circles_wait_after_a_refusal_holds_no_other_circle() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    let relays = [&device.relays[0].relay, &device.relays[1].relay];
    let other = found_at(&device.me, [0x5e; 32], &relays, vec![]).await;
    device.relays_answer(REFUSALS[0]);
    device.locate(DriveMode::Full).await;
    let before = device.changes();
    assert!(before.iter().all(|b| b.len() == 1), "premise: refused");

    device.updates_itself(&other).await;
    each_was_offered_one_more(&device, &before);
    let before = device.changes();
    device.time.pass(Duration::from_secs(30));
    device.locate(DriveMode::Full).await;
    assert!(
        device.changes() == before,
        "control: the first circle waits"
    );
}

/// A live drive whose owed change the relays blame on the clock says so on the
/// bus, one they refuse otherwise or never answer says nothing, and the one
/// that sees it taken says that, once.
#[tokio::test]
async fn a_live_drive_says_when_a_relay_takes_the_change_it_owed() {
    let device = Device::new(true).await;
    device.processor.set_background_burst(false);
    let mut bus = device.bus.subscribe();
    let mut heard = || {
        let mut heard = Vec::new();
        while let Ok(event) = bus.try_recv() {
            match event {
                LiveSyncEvent::ClockRejected { .. } => heard.push("clock"),
                LiveSyncEvent::ChangeNewlyAccepted => heard.push("taken"),
                _ => {}
            }
        }
        heard
    };
    device.owes_an_eviction().await;
    let _ = heard();

    for (answer, said) in [
        (REFUSALS[0], &[][..]),
        (
            Answer::Refuses("invalid: event creation date is in the future"),
            &["clock"][..],
        ),
        (Answer::Silent, &[][..]),
        (Answer::Takes, &["taken"][..]),
    ] {
        device.relays_answer(answer);
        // Past every wait after a refusal.
        device.time.pass(Duration::from_hours(2));
        let before = device.changes();
        device.processor.drive_due().await;
        assert!(device.changes() != before, "premise: it was offered");
        assert_eq!(heard(), said);
    }
    // A relay whose answer was late is offered the change again, and its
    // acknowledgement is one more to tell. MDK offers a confirmed change for a
    // day (`TRANSPORT_FANOUT_RETENTION_SECS`, private to it).
    let turn = Duration::from_hours(2);
    let turns = Duration::from_hours(24).as_secs() / turn.as_secs() + 1;
    let mut offered = true;
    for _ in 0..turns {
        device.time.pass(turn);
        let before = device.changes();
        device.processor.drive_due().await;
        offered = device.changes() != before;
        let told = heard();
        if !offered {
            assert!(told.is_empty(), "told again with nothing owed");
            break;
        }
    }
    assert!(!offered, "a change was still offered after its day");
}

/// An acknowledgement ends the wait whatever length it had: the next refusal
/// begins again at one minute.
#[tokio::test]
async fn an_acknowledged_change_begins_the_wait_after_a_refusal_anew() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(REFUSALS[0]);
    let _ = device.offered_by_hour(Driven::Idle, 60).await;
    device.relays_answer(Answer::Takes);
    device.time.pass(Duration::from_hours(1));
    device.locate(DriveMode::Full).await;
    assert!(!device.still_lists_the_leaver().await, "premise: taken");

    device.relays_answer(REFUSALS[0]);
    let group = device.group.clone();
    for (wait, offered) in [(0, true), (59, false), (2, true), (61, false), (60, true)] {
        device.time.pass(Duration::from_secs(wait));
        let before = device.changes();
        device.updates_itself(&group).await;
        if offered {
            each_was_offered_one_more(&device, &before);
        } else {
            assert!(device.changes() == before, "offered inside the wait");
        }
    }
}

/// A repair the user asks for ends the wait an earlier refusal began: the
/// circle's self-update is offered at the next pass, not at the wait's end.
#[tokio::test]
async fn a_repair_the_user_asks_for_does_not_wait_for_an_earlier_refusal() {
    let device = Device::new(false).await;
    device.manager.keep_circle_for_test(&device.group, CIRCLE);
    device.relays_answer(REFUSALS[0]);
    device.me.host.mark_caught_up(&device.group);
    let _ = device.offered_by_hour(Driven::Idle, 60).await;
    for _ in 0..60 {
        if device.me.host.gate().commit_wait(&device.group).is_some() {
            break;
        }
        device.time.pass(Duration::from_mins(1));
        device.processor.drive_due().await;
    }
    let before = device.changes();
    assert!(before.iter().all(|b| !b.is_empty()), "premise: refused");
    device.time.pass(Duration::from_secs(20));
    device.processor.drive_due().await;
    assert!(device.changes() == before, "premise: it waits");

    let asked = device
        .manager
        .repair_epoch_rotation(&device.group, device.time.now().0 + 86_400)
        .await;
    assert!(matches!(asked, Ok(RepairOutcome::Scheduled)), "premise");
    device.time.pass(Duration::from_secs(20));
    device.processor.drive_due().await;
    each_was_offered_one_more(&device, &before);
}

/// While every relay refuses the repair the user asked for, each is offered
/// it at most seven times in the first hour and twice in each later one, and no
/// pass is due for it before its wait ends. Asked for again, it is offered at
/// once.
#[tokio::test]
async fn a_refused_repair_is_paced_until_the_user_asks_again() {
    for answer in REFUSALS {
        let device = Device::new(true).await;
        device.manager.keep_circle_for_test(&device.group, CIRCLE);
        device.me.host.mark_caught_up(&device.group);
        device.relays_answer(answer);
        let now = || device.time.now().0 + 86_400;
        let asked = device.manager.repair_epoch_rotation(&device.group, now());
        assert!(
            matches!(asked.await, Ok(RepairOutcome::Scheduled)),
            "premise"
        );
        let offered = device.offered_by_hour(Driven::Bursts, 180).await;
        assert!(paced(&offered), "a refused repair was offered too often");
        assert!(offered[0].iter().all(|n| *n >= 5), "it is still tried");

        let before = device.changes();
        device.burst(true).await;
        assert!(device.changes() == before, "premise: it waits");
        let host = &device.me.host;
        let ends = host.gate().commit_wait(&device.group).expect("premise");
        let next = host.maintenance_wait_ms(device.manager.receive_state());
        assert!(
            next.await.map(Duration::from_millis)
                >= Some(ends.saturating_sub(device.time.elapsed())),
            "a pass makes it before the wait ends"
        );
        // Else one that asked for authentication may still be left alone.
        for relay in 0..2 {
            device.hears_a_location_taken_by(relay).await;
        }
        assert!(device.changes() == before, "premise: it waits still");
        let asked = device.manager.repair_epoch_rotation(&device.group, now());
        assert!(
            matches!(asked.await, Ok(RepairOutcome::Scheduled)),
            "premise"
        );
        device.time.pass(LOCATION_TICK);
        device.burst(true).await;
        each_was_offered_one_more(&device, &before);
    }
}

/// While every relay refuses the self-update a device owes for joining, each
/// is offered it at most seven times in the hour that follows the first and
/// twice in each later one, however often a pass runs, in front and in
/// bursts; and the runtime's own schedule names the end of each wait.
#[tokio::test]
async fn a_joiners_refused_self_update_is_paced() {
    for (answer, burst) in [
        (REFUSALS[0], false),
        (REFUSALS[1], false),
        (REFUSALS[0], true),
        (REFUSALS[1], true),
    ] {
        let device = Device::new(false).await;
        device.relays_answer(answer);
        device.me.host.mark_caught_up(&device.group);
        device.processor.set_background_burst(false);
        let mut offered = vec![[0; 2]; 3];
        let mut first = None;
        loop {
            let before = device.changes().map(|changes| changes.len());
            if burst {
                device.burst(true).await;
            } else {
                device.processor.drive_due().await;
            }
            let now = device.time.elapsed();
            let after = device.changes().map(|changes| changes.len());
            if after != before {
                let state = device.manager.receive_state();
                let wait = device.me.host.maintenance_wait_ms(state).await;
                assert!(
                    wait.is_some_and(|wait| (45_000..=3_600_000).contains(&wait)),
                    "nothing wakes a pass when the wait ends"
                );
            }
            if first.is_none() && after == [0, 0] {
                assert!(now < Duration::from_hours(2), "premise: it is owed");
                device.time.pass(Duration::from_mins(1));
                continue;
            }
            let first = *first.get_or_insert(now);
            let hour = usize::try_from(now.saturating_sub(first).as_secs() / 3_600).expect("small");
            if hour == offered.len() {
                break;
            }
            for relay in 0..2 {
                offered[hour][relay] += after[relay] - before[relay];
            }
            device
                .time
                .pass(Duration::from_mins(if burst { 2 } else { 1 }));
        }
        assert!(
            paced(&offered),
            "a refused self-update was offered too often"
        );
        assert!(offered[0].iter().all(|n| *n >= 5), "it is still tried");
    }
}

/// The inbox relays of someone this device invites: the first takes their
/// Welcome, and says so only once the second was sent it.
struct Inboxes {
    first: ScriptedRelay,
    second: ScriptedRelay,
    /// Whether the second relay takes what it is sent; till then it is silent
    /// once, then hangs up each time.
    second_takes: Arc<AtomicBool>,
}

impl Inboxes {
    fn new() -> Self {
        let (first, second) = (ScriptedRelay::start(), ScriptedRelay::start());
        let (reached, was_reached) = tokio::sync::watch::channel(false);
        first.on_publish(move |_| Verdict::HoldThen(was_reached.clone(), Box::new(Verdict::Keep)));
        let second_takes = Arc::new(AtomicBool::new(false));
        let takes = Arc::clone(&second_takes);
        second.on_publish(move |_| {
            let asked_before = reached.send_replace(true);
            match (takes.load(Ordering::SeqCst), asked_before) {
                (true, _) => Verdict::Keep,
                (false, false) => Verdict::Frames(Vec::new()),
                (false, true) => Verdict::HangUp,
            }
        });
        Self {
            first,
            second,
            second_takes,
        }
    }
}

/// The founder's device, or one invited to the circle, in front of its user
/// with nothing of its own left to do.
async fn in_front_with_nothing_due(founder: bool) -> Device {
    in_front(founder, true).await
}

/// [`in_front_with_nothing_due`], its own `KeyPackage` published, or with own
/// relays and no slot to publish one in.
async fn in_front(founder: bool, published: bool) -> Device {
    let device = Device::new(founder).await;
    device.manager.keep_circle_for_test(&device.group, CIRCLE);
    device.me.host.mark_caught_up(&device.group);
    device.relays_answer(Answer::Takes);
    let own = ScriptedRelay::start();
    if published {
        let _own = key_package(&device.me, &own).await;
    } else {
        let routing = device.me.host.routing();
        routing.set_own(endpoints(&[&own]), endpoints(&[&own]));
    }
    device.processor.set_background_burst(false);
    device.processor.drive_due().await;
    device.drives().await;
    let parts = device.processor.for_test();
    assert_eq!(parts.drive_due_in(), None, "premise: nothing is due");
    device
}

/// A founder's device in front of its user, with nothing of its own left to
/// do, that has just invited someone on `inboxes` to its circle, or
/// `founding` a new one.
async fn has_invited(inboxes: &Inboxes, founding: bool) -> Device {
    let device = in_front_with_nothing_due(true).await;
    invites(&device, inboxes, founding).await;
    device
}

/// Invites someone on `inboxes` to a circle of the device's own, or `founding`
/// a new one.
async fn invites(device: &Device, inboxes: &Inboxes, founding: bool) {
    let guest = device.time.party();
    let packages = ["wss://packages.example.com".to_owned()];
    let minted = build_kp_maintenance_events(&guest.host, &guest.keys, &packages, None, None);
    let guest = vec![MemberKeyPackage {
        key_package_event: minted.await.expect("a KeyPackage").event,
        inbox_relays: [&inboxes.first, &inboxes.second]
            .map(|r| r.url().to_owned())
            .to_vec(),
        nip65_relays: vec![],
        nip65_write_relays: vec![],
    }];
    // One relay, so that the invite's own commit leaves no copy to send.
    let config = CircleConfig::new("Other").with_relays([device.relays[0].relay.url()]);
    let manager = &device.manager;
    let create = |members: Vec<MemberKeyPackage>| async move {
        let made = manager.create_circle_driven(&members, &config).await;
        made.unwrap_or_else(|_| panic!("founded"))
    };
    let sent = if founding {
        create(guest).await.outcome.welcomes_sent
    } else {
        let group = create(vec![]).await.circle.mls_group_id;
        let made = manager.add_members_driven(&group, &guest).await;
        made.unwrap_or_else(|_| panic!("invited")).welcomes_sent
    };
    assert_eq!(sent, 1, "premise: one relay took it");
    assert_eq!(inboxes.second.offers(), 1, "premise: the other was silent");
}

/// An invitation one inbox relay of its invitee took and another did not is
/// sent to that other, byte for byte, by what the session does by itself: the
/// drive it wakes for at the time MDK names, or a minute after the invite where
/// that is later. The relay that took it is not asked again, and once both have
/// it nothing wakes the session any more.
#[tokio::test]
async fn an_invitation_reaches_the_inbox_relay_that_missed_it_with_no_other_wake() {
    const FLOOR: Duration = Duration::from_mins(1);
    for founding in [false, true] {
        let inboxes = Inboxes::new();
        let device = has_invited(&inboxes, founding).await;
        inboxes.second_takes.store(true, Ordering::SeqCst);

        device.drives_within(Duration::ZERO, 2).await;
        let parts = device.processor.for_test();
        let named = parts.drive_due_in().expect("nothing wakes the session");
        let mdks = device
            .me
            .host
            .maintenance_wait_ms(device.manager.receive_state());
        let mdks = Duration::from_millis(mdks.await.expect("MDK owes a copy"));
        assert!(mdks <= Duration::from_secs(30), "premise: MDK's first wait");
        assert_eq!(named, mdks.max(FLOOR));
        assert_eq!(inboxes.second.offers(), 1, "premise: not before it is due");

        device.drives_within(FLOOR, 2).await;

        let kept = inboxes.second.published();
        assert!(matches!(kept[..], [_]), "the second relay has no copy");
        assert_eq!(kept, inboxes.first.published());
        assert_eq!(inboxes.first.offers(), 1, "asked again");
        assert_eq!(parts.drive_due_in(), None, "woken for nothing");
    }
}

/// An inbox relay that never takes the invitation is asked as seldom as MDK
/// asks it, and the drives made for it stay few, whether or not the device
/// has a slot to publish a `KeyPackage` in.
#[tokio::test]
async fn an_inbox_relay_that_never_takes_an_invitation_wakes_the_session_seldom() {
    for published in [true, false] {
        asked_seldom(published).await;
    }
}

async fn asked_seldom(published: bool) {
    let inboxes = Inboxes::new();
    let device = in_front(true, published).await;
    let slot = device.me.host.key_package_state().await.expect("read").slot;
    assert_eq!(slot.is_some(), published, "premise");
    invites(&device, &inboxes, false).await;
    let mut hours = Vec::new();
    for _ in 0..3 {
        let before = inboxes.second.offers();
        let drives = device.drives_within(Duration::from_hours(1), 60).await;
        hours.push((drives, inboxes.second.offers() - before));
        let left = Duration::from_hours(u64::try_from(hours.len()).expect("small"));
        device.time.pass(left.saturating_sub(device.time.elapsed()));
    }
    // Most drives are the ten-minute checks MDK's one time counts too.
    assert!(hours[0].0 <= 20 && hours[0].1 >= 5, "it is still asked");
    assert!(hours[1..].iter().all(|(drives, _)| *drives <= 14));
    assert!(hours[1..].iter().all(|(_, asked)| *asked <= 2));
    assert_eq!(inboxes.first.offers(), 1, "asked again");
}

/// An invitation whose sending was cut before an inbox relay answered for it
/// is still owed there.
#[tokio::test]
async fn an_invitation_cut_while_it_is_sent_is_still_owed() {
    let device = in_front_with_nothing_due(true).await;
    let inbox = ScriptedRelay::start();
    let (reached, mut was_reached) = tokio::sync::watch::channel(false);
    let (_answers, answered) = tokio::sync::watch::channel(false);
    inbox.on_publish(move |_| {
        reached.send_replace(true);
        Verdict::HoldThen(answered.clone(), Box::new(Verdict::Keep))
    });
    let guest = device.time.party();
    let named = vec![(
        guest.id(),
        key_package(&guest, &inbox).await,
        endpoints(&[&inbox]),
    )];
    let mut drive = device.me.host.drive().await.expect("a hold");
    let publishing = device.publishing();
    {
        let made = publishing.add_members(&mut drive, &device.group, named);
        tokio::pin!(made);
        tokio::select! {
            _ = &mut made => panic!("premise: the invite ended"),
            _ = was_reached.wait_for(|reached| *reached) => {}
        }
    }
    drop(drive);

    assert!(device.manager.owes_invitation_copy());
}

/// With a removal and an invitation's copy both owed, the session wakes for
/// whichever is due first.
#[tokio::test]
async fn a_change_and_an_invitations_copy_owed_together_each_wake_the_session() {
    const REMOVALS_WAIT: Duration = Duration::from_secs(30);
    const COPYS_FLOOR: Duration = Duration::from_mins(1);
    let inboxes = Inboxes::new();
    let device = has_invited(&inboxes, true).await;
    device.relays_answer(Answer::Silent);
    let removed = device.removes_a_member().await;
    assert!(removed == EvolutionStatus::Unresolved, "premise");
    device.processor.request_drive();
    device.drives_within(Duration::ZERO, 2).await;
    let offered = device.changes();
    device.drives_within(REMOVALS_WAIT, 2).await;
    each_was_offered_it_again(&device, &offered);

    // Offered in vain for ten minutes, the removal waits longer than a copy.
    device.drives_within(Duration::from_mins(10), 20).await;
    let inboxes = Inboxes::new();
    invites(&device, &inboxes, true).await;
    let offered = device.changes();
    device.drives_within(COPYS_FLOOR, 3).await;
    assert_eq!(inboxes.second.offers(), 2, "the copy was not sent");
    assert!(device.changes() == offered, "premise: the removal waits");
}

/// A removal no relay answers is offered to each again when the wait its
/// outcome names ends, and not before, by the session's own wakes alone; once a
/// relay takes it, the circle's locations are shared again.
#[tokio::test]
async fn a_removal_no_relay_answers_is_made_with_no_other_wake() {
    let device = in_front_with_nothing_due(true).await;
    device.relays_answer(Answer::Silent);
    let named = [device.leaver.keys.public_key().to_hex()];
    let made = device.manager.remove_members_driven(&device.group, &named);
    let made = made.await.unwrap_or_else(|_| panic!("asked"));
    assert!(made.status == EvolutionStatus::Unresolved, "premise");
    let wait = Duration::from_millis(made.retry_after_ms.expect("premise: a wait"));
    let offered = device.changes();

    device.drives_within(Duration::ZERO, 2).await;
    assert!(device.changes() == offered, "sent before its time");
    let due = device.processor.for_test().drive_due_in();
    assert_eq!(due, Some(wait), "nothing wakes the session");
    let held = device.locate(DriveMode::Full).await;
    assert!(held != SendHeld::Nothing, "premise: locations are held");

    device.drives_within(wait, 2).await;
    each_was_offered_it_again(&device, &offered);

    device.relays_answer(Answer::Takes);
    let wait = device.processor.for_test().drive_due_in();
    let wait = wait.expect("nothing wakes the session again");
    device.drives_within(wait, 2).await;
    assert_eq!(device.locate(DriveMode::Full).await, SendHeld::Nothing);
    assert!(!device.still_lists_the_leaver().await);
}

/// A leave no relay answers is sent again when the wait its outcome names
/// ends, and not before, by the session's own wakes alone, pressed or carried
/// on.
#[tokio::test]
async fn a_leave_no_relay_answers_is_sent_with_no_other_wake() {
    for carried_on in [false, true] {
        let device = in_front_with_nothing_due(false).await;
        device.relays_answer(Answer::Silent);
        let now = || WallClock::now_ms(&*device.time);
        let (manager, group) = (&device.manager, &device.group);
        let pressed = manager.leave_circle_driven(group, now()).await;
        let left = if carried_on {
            // The press's own wake is spent.
            assert!(device.processor.for_test().drive_was_requested(), "premise");
            manager
                .resume_leave_driven(group, now(), DriveHold::Foreground)
                .await
        } else {
            pressed
        };
        let left = left.unwrap_or_else(|_| panic!("the leave is asked"));
        assert_eq!(left.status, LeaveStatus::Pending, "premise");
        let wait = Duration::from_millis(left.retry_after_ms.expect("premise: a wait"));
        let offered = device.changes();

        device.drives_within(Duration::ZERO, 2).await;
        assert!(device.changes() == offered, "sent before its time");
        let due = device.processor.for_test().drive_due_in();
        assert_eq!(due, Some(wait), "nothing wakes the session");

        device.relays_answer(Answer::Takes);
        device.drives_within(wait, 2).await;
        assert!(device.changes() != offered, "it was not sent again");
        assert_eq!(device.carries_its_leave_on().await, LeaveStatus::Proposed);
    }
}

/// Once the session is paused, a removal no relay answered wakes nothing and
/// is sent to no relay, however long the pause.
#[tokio::test]
async fn a_paused_session_sends_no_removal_again() {
    let device = in_front_with_nothing_due(true).await;
    device.relays_answer(Answer::Silent);
    let named = [device.leaver.keys.public_key().to_hex()];
    let made = device.manager.remove_members_driven(&device.group, &named);
    let made = made.await.unwrap_or_else(|_| panic!("asked"));
    assert!(made.retry_after_ms.is_some(), "premise: a wait");
    let offered = device.changes();

    device.processor.leave_foreground();
    for _ in 0..2 {
        device.drives_within(Duration::from_hours(1), 1).await;
        assert_eq!(device.processor.for_test().drive_due_in(), None);
        device.time.pass(Duration::from_hours(1));
        // Whatever else asks for a drive while it is paused.
        device.processor.request_drive();
    }
    assert!(device.changes() == offered, "a paused session sent it");
}

/// What the app's own drive, or its `KeyPackage` tick, finds still owed to a
/// relay wakes the session as the change itself does.
#[tokio::test]
async fn what_the_apps_own_calls_leave_owed_wakes_the_session() {
    for ticked in [false, true] {
        let device = in_front_with_nothing_due(true).await;
        let own = ScriptedRelay::start();
        device
            .manager
            .add_user_relay(own.url(), RelayType::KeyPackage)
            .expect("an own relay");
        device.relays_answer(Answer::Silent);
        let removed = device.removes_a_member().await;
        assert!(removed == EvolutionStatus::Unresolved, "premise");
        device.drives().await;
        let parts = device.processor.for_test();
        assert_eq!(parts.drive_due_in(), None, "premise: nothing woke it");

        if ticked {
            let ticked = device.manager.maintain_key_package().await;
            assert!(ticked.is_ok(), "premise: ticked");
        } else {
            device.drives_in_front().await;
        }

        device.drives().await;
        assert!(parts.drive_due_in().is_some(), "nothing wakes the session");
    }
}

/// The least the session waits before a drive it wakes for itself.
const FLOOR: Duration = Duration::from_secs(5);

/// A member's leave taken in front of the user holds no receive back, and is
/// committed by the session's own timed drive: one commit, and the circle's
/// locations are shared again.
#[tokio::test]
async fn a_departure_taken_in_front_is_committed_by_the_sessions_own_timed_drive() {
    let device = in_front_with_nothing_due(true).await;
    let before = device.changes();
    let parts = device.processor.for_test();

    device.takes_in_the_leave_of(&device.leaver).await;
    let left = device.removal_falls_due_in().await.expect("premise");
    device.drives_within(Duration::ZERO, 1).await;
    assert!(
        parts.drive_due_in() == Some(FLOOR + left),
        "the session does not wake itself for the removal"
    );
    assert!(device.changes() == before, "made before its time");
    assert!(
        device.processor.convergence_reticks() == 0,
        "the receive waited for the removal"
    );

    device.drives_within(FLOOR + left, 2).await;
    one_more_was_offered(&device, &before);
    assert!(!device.still_lists_the_leaver().await);
    assert_eq!(device.locate(DriveMode::Full).await, SendHeld::Nothing);
}

/// A leave taken in while the session's timer is armed for an invitation's
/// copy, due long after, is committed as soon as with the timer free.
#[tokio::test]
async fn a_departure_waits_for_no_copy_the_session_wakes_for_later() {
    let inboxes = Inboxes::new();
    let device = has_invited(&inboxes, true).await;
    device.drives_within(Duration::ZERO, 2).await;
    let before = device.changes();
    let parts = device.processor.for_test();
    assert!(
        parts.drive_due_in() >= Some(Duration::from_mins(1)),
        "premise: armed for the copy"
    );

    device.takes_in_the_leave_of(&device.leaver).await;
    let left = device.removal_falls_due_in().await.expect("premise");
    assert!(
        parts.drive_was_requested(),
        "the removal waits for the copy's instant"
    );
    device.processor.drive_due().await;
    assert!(
        parts.drive_due_in() == Some(FLOOR + left),
        "armed for later"
    );

    device.drives_within(FLOOR + left, 2).await;
    one_more_was_offered(&device, &before);
    assert!(!device.still_lists_the_leaver().await);
}

/// A clock that moves on each time the session reads it.
struct Ticking(Arc<Time>);

impl FanoutClock for Ticking {
    fn now_ms(&self) -> u64 {
        self.0.pass(Duration::from_millis(5));
        WallClock::now_ms(&*self.0)
    }
}

/// Once a drive has armed the session for a removal, no event taken in before
/// it is due asks for another, however long that drive took to end.
#[tokio::test]
async fn a_session_armed_for_a_departure_is_asked_for_no_other_drive() {
    let device = in_front_with_nothing_due(true).await;
    let driver = LiveDriver {
        clock: Arc::new(Ticking(device.time.clone())),
    };
    let manager = Arc::clone(&device.manager);
    let processor = EngineProcessor::with_driver(manager, EventBus::new(), driver);
    processor.set_background_burst(false);
    let parts = processor.for_test();
    let leave = device.the_leave_of(&device.leaver).await;
    let _ = processor.process_group_event(&leave, &CIRCLE).await;
    assert!(parts.drive_was_requested(), "premise: asked once");
    processor.drive_due().await;

    for _ in 0..2 {
        let event = device.an_unread_event();
        let _ = processor.process_group_event(&event, &CIRCLE).await;
        assert!(
            device.removal_falls_due_in().await > Some(Duration::ZERO),
            "premise: not yet due"
        );
        assert!(!parts.drive_was_requested(), "it is asked again");
    }
}

/// A receive in front advances a circle once over a removal that is not yet
/// due, whether the circle may make it then or waits after a refusal.
#[tokio::test]
async fn a_receive_in_front_advances_once_over_a_removal_not_yet_due() {
    let device = in_front_with_nothing_due(true).await;
    device.takes_in_the_leave_of(&device.leaver).await;
    assert!(
        device.removal_falls_due_in().await > Some(Duration::ZERO),
        "premise"
    );
    assert!(
        device.processor.convergence_reticks() == 0,
        "it was advanced again"
    );
    assert!(
        device.processor.for_test().drive_was_requested(),
        "nobody is asked to make the removal"
    );

    device.relays_answer(REFUSALS[0]);
    device.time.pass(Duration::from_secs(3));
    device.processor.drive_due().await;
    assert!(
        device.me.host.gate().commit_wait(&device.group).is_some()
            && device.removal_falls_due_in().await > Some(Duration::ZERO),
        "premise: refused, and scheduled again"
    );
    device.takes_in_an_unread_event().await;
    assert!(
        device.processor.convergence_reticks() == 0,
        "it was advanced again inside the wait"
    );
}

/// A circle left with nothing but a removal not yet due is not advanced again
/// by the receive that took the leave in; one with a change queued is.
#[tokio::test]
async fn a_receive_in_front_still_advances_a_circle_with_a_change_queued() {
    let device = Device::new(true).await;
    device.owes_an_eviction().await;
    device.relays_answer(REFUSALS[0]);
    device.processor.set_background_burst(false);
    device.processor.drive_due().await;
    assert!(
        device.removal_falls_due_in().await > Some(Duration::ZERO),
        "premise: refused, and scheduled again"
    );
    let host = &device.me.host;
    let comes_back = || async {
        let mut rx = host.receive(DriveMode::Full).await.expect("a hold");
        let named = vec![device.group.clone()];
        let (owing, _) = next_receive_retick(&mut rx, host, &[], named);
        owing.contains(&device.group)
    };
    assert!(!comes_back().await, "it would be advanced for nothing");

    // Due again, it is the advance's first choice, held back by the wait.
    device.time.pass(Duration::from_secs(3));
    let mut drive = host.drive().await.expect("a hold");
    let asked = drive
        .send_host_change(SendIntent::SelfUpdate {
            group_id: device.group.clone(),
        })
        .await;
    drop(drive);
    assert!(matches!(asked, Ok(Ok(_))), "premise: asked");
    assert!(device.holds_a_queued_change().await, "premise: queued");
    assert!(
        device.removal_falls_due_in().await > Some(Duration::ZERO),
        "premise: still not due"
    );
    assert!(comes_back().await, "the queued change is left waiting");
}

/// The leaves of two members are made one commit, whether one stored replay
/// brought both or the second came once the session had armed itself for the
/// first: then it asks for a drive of its own only where MDK draws it due
/// before the first.
#[tokio::test]
async fn two_departures_are_committed_together() {
    for together in [true, false] {
        let device = Device::whose_leavers_come_first(3).await;
        device.relays_answer(Answer::Takes);
        let driver = LiveDriver {
            clock: device.time.clone(),
        };
        let bus = EventBus::new();
        let manager = Arc::clone(&device.manager);
        let processor = Arc::new(EngineProcessor::with_driver(manager, bus, driver));
        processor.set_background_burst(false);
        let parts = processor.for_test();
        let mut leaves = Vec::new();
        for member in [&device.leaver, &device.more[0]] {
            leaves.push(device.the_leave_of(member).await);
        }
        let last = leaves.pop().expect("two leaves");
        let req = SubscriptionId::new("a req");
        let first = leaves.pop().expect("two leaves");
        let mut stored = processor.stored.lock().await;
        stored.hold(&req, CIRCLE.to_vec(), first, None);
        if together {
            stored.hold(&req, CIRCLE.to_vec(), last.clone(), None);
        }
        drop(stored);
        flush_stored(&processor, None).await;
        assert!(parts.drive_was_requested(), "nobody is asked to make it");
        processor.drive_due().await;
        if !together {
            let armed = parts.drive_due_in().expect("the session wakes itself");
            let _ = processor.process_group_event(&last, &CIRCLE).await;
            let left = device.removal_falls_due_in().await.expect("premise");
            let asked = parts.drive_was_requested();
            assert!(asked == (FLOOR + left < armed), "asked for nothing");
            if asked {
                processor.drive_due().await;
            }
        }

        let wait = parts.drive_due_in().expect("the session wakes itself");
        device.time.pass(wait);
        processor.drive_due().await;

        one_more_was_offered(&device, &[vec![], vec![]]);
        let host = &device.me.host;
        let rx = host.receive(DriveMode::FinishOnly).await.expect("a hold");
        let members = rx.members(&device.group).expect("the members");
        drop(rx);
        for gone in [&device.leaver, &device.more[0]] {
            assert!(
                members.iter().all(|member| member.id != gone.id()),
                "a member who left is still listed"
            );
        }
    }
}

/// Two members in front wake as far apart as MDK draws their delays, so they
/// do not both commit the removal by rule.
#[tokio::test]
async fn members_in_front_wake_for_a_departure_as_far_apart_as_mdk_draws_them() {
    let device = in_front_with_nothing_due(true).await;
    let manager = Arc::new(CircleManager::over_host_for_test(
        Arc::clone(&device.peer.host),
        &device.peer.keys,
    ));
    let driver = LiveDriver {
        clock: device.time.clone(),
    };
    let peers = EngineProcessor::with_driver(manager, EventBus::new(), driver);
    peers.set_background_burst(false);
    let leave = device.the_leave_of(&device.leaver).await;

    let mut wakes = Vec::new();
    for (party, processor) in [(&device.me, &device.processor), (&device.peer, &peers)] {
        let _ = processor.process_group_event(&leave, &CIRCLE).await;
        processor.drive_due().await;
        let due = removal_falls_due_in(party, &device.group).await;
        wakes.push((
            due.expect("premise"),
            processor.for_test().drive_due_in().expect("it is armed"),
        ));
    }
    assert!(
        wakes[0].0.abs_diff(wakes[1].0) == wakes[0].1.abs_diff(wakes[1].1),
        "the spread MDK draws is lost"
    );
}

/// A leave taken in by a session only started, or in a background burst,
/// wakes the session for nothing: neither may begin a commit by itself.
#[tokio::test]
async fn a_departure_taken_in_out_of_front_wakes_nothing() {
    for burst in [false, true] {
        let device = in_front_with_nothing_due(true).await;
        let before = device.changes();
        let parts = device.processor.for_test();
        device.processor.leave_foreground();
        if burst {
            device.processor.set_background_burst(true);
        } else {
            device.processor.note_launched();
        }
        device.takes_in_the_leave_of(&device.leaver).await;
        assert!(!parts.drive_was_requested(), "a drive is asked for");
        device.processor.drive_due().await;
        assert!(parts.drive_due_in().is_none(), "the session is armed");
        device.time.pass(Duration::from_mins(1));
        device.takes_in_an_unread_event().await;
        device.drives().await;
        assert!(device.changes() == before, "the removal was sent");
        assert!(device.still_lists_the_leaver().await, "premise");
    }
}

/// A pause drops the instant the session armed for a removal, and a sleep
/// already under way to it: nothing wakes, and no relay is offered a commit.
#[tokio::test]
async fn a_pause_drops_the_wake_armed_for_a_departure() {
    let device = in_front_with_nothing_due(true).await;
    let before = device.changes();
    let parts = device.processor.for_test();
    for paused in [true, false] {
        if paused {
            device.takes_in_the_leave_of(&device.leaver).await;
        } else {
            device.processor.set_background_burst(false);
        }
        device.processor.drive_due().await;
        let wait = parts.drive_due_in().expect("premise: armed");

        tokio::time::pause();
        let mut sleep = Box::pin(device.processor.drive_due_again());
        assert!(
            futures::poll!(sleep.as_mut()).is_pending(),
            "premise: asleep"
        );
        if paused {
            device.processor.leave_foreground();
            assert!(parts.drive_due_in().is_none(), "the instant is kept");
        }
        tokio::time::advance(wait + Duration::from_secs(1)).await;
        assert!(
            futures::poll!(sleep.as_mut()).is_pending() == paused,
            "it wakes only while the session is in front"
        );
        drop(sleep);
        tokio::time::resume();
        if paused {
            device.drives_within(Duration::from_hours(1), 1).await;
            assert!(device.changes() == before, "a paused session sent it");
        }
    }
}

/// A drive the pause finds under way arms nothing behind it.
#[tokio::test]
async fn a_drive_a_pause_overtakes_leaves_nothing_armed() {
    for paused in [true, false] {
        let device = in_front_with_nothing_due(true).await;
        device.owes_an_eviction().await;
        let (answer, held) = tokio::sync::watch::channel(false);
        for relay in &device.relays {
            let held = held.clone();
            relay
                .relay
                .on_publish(move |_| Verdict::HoldThen(held.clone(), Box::new(Verdict::HangUp)));
        }
        let offers = || device.relays.iter().map(|relay| relay.relay.offers());
        let before: usize = offers().sum();
        let overtakes = async {
            while offers().sum::<usize>() == before {
                tokio::task::yield_now().await;
            }
            if paused {
                device.processor.leave_foreground();
            }
            answer.send_replace(true);
        };
        tokio::join!(device.processor.drive_due(), overtakes);
        assert!(
            device.processor.for_test().drive_due_in().is_none() == paused,
            "armed behind the pause, or the premise fails"
        );
    }
}

/// A removal MDK can make but no relay may be sent — each has just demanded
/// authentication — or that it cannot make, is tried once by the session's own
/// timer for each thing that wakes the session from outside, and then wakes it
/// for nothing.
#[tokio::test]
async fn a_removal_that_cannot_be_made_wakes_the_session_twice_and_no_more() {
    let key = StorageConfig::test_sqlcipher_key().expect("the test key");
    for unstageable in [false, true] {
        let device = in_front_with_nothing_due(true).await;
        let relays = [&device.relays[0].relay, &device.relays[1].relay];
        let other = found_at(&device.me, [0x5e; 32], &relays, vec![]).await;
        if !unstageable {
            device.relays_answer(REFUSALS[1]);
            device.updates_itself(&other).await;
        }
        let parts = device.processor.for_test();
        let _ = parts.drive_was_requested();
        let offers = || device.relays.each_ref().map(|relay| relay.relay.offers());
        let before = offers();

        device.takes_in_the_leave_of(&device.leaver).await;
        let seen = device.an_unread_event();
        let _ = device.processor.process_group_event(&seen, &CIRCLE).await;
        if unstageable {
            // What MDK stores of a commit it makes fails.
            set_new_stored_message_fault_for_test(&device.me.db_path(), &key, true)
                .expect("the fault is set");
        }
        for outside in 0..2 {
            if outside > 0 {
                device.time.pass(Duration::from_secs(3));
                if unstageable {
                    device.processor.request_drive();
                } else {
                    device.takes_in_an_unread_event().await;
                }
            }
            // Short of the first re-test of a relay that demanded it.
            device.drives_within(Duration::from_secs(8), 2).await;
            assert!(parts.drive_due_in().is_none(), "it wakes itself again");
            assert!(
                device.drives_within(Duration::from_hours(1), 0).await == 0,
                "a drive is made for nothing"
            );
        }
        if unstageable {
            // A receive that advances the circle meanwhile tries it too.
            let _ = device.processor.process_group_event(&seen, &CIRCLE).await;
            assert!(!parts.drive_was_requested(), "it asks for a try that fails");
        }
        assert!(offers() == before, "a relay was sent it");
        assert!(
            device.removal_falls_due_in().await.is_some(),
            "premise: still to be made"
        );
    }
}

/// The wake for a removal waits while the circle would not make it: its
/// routing collides, a send holds up what follows, a pass is open or parked,
/// or input waits to be resolved. A copy owed to a second relay holds up
/// nothing, and once this device leaves too there is none to make.
#[tokio::test]
async fn no_wake_is_armed_for_a_removal_the_circle_would_not_make() {
    let device = in_front_with_nothing_due(false).await;
    device.takes_in_the_leave_of(&device.leaver).await;
    assert!(device.a_drive_could_make_the_removal().await, "premise");
    let group = &device.group;
    let store = device.me.host.store();

    let notes = device.me.host.notes();
    notes.note(group, ChangeNote::RoutingCollision);
    assert!(!device.a_drive_could_make_the_removal().await, "collided");
    notes.clear(group, ChangeNote::RoutingCollision);
    assert!(device.a_drive_could_make_the_removal().await);

    let mut sent = a_sent_row(&device);
    store.put_outbound_fanout(&sent).expect("stored");
    assert!(
        !device.a_drive_could_make_the_removal().await,
        "a send no relay has taken holds it up"
    );
    for step in [
        OutboundFanout::mark_attempt_started,
        OutboundFanout::mark_target_accepted,
    ] {
        assert!(matches!(step(&mut sent, 0), Ok(true)), "premise");
        store.put_outbound_fanout(&sent).expect("stored");
    }
    assert!(
        device.a_drive_could_make_the_removal().await,
        "a second relay's copy holds it up"
    );
    store
        .delete_outbound_fanout(&sent.request().message.id)
        .expect("deleted");

    let parked = ConvergencePassRetry {
        failed_attempts: 9,
        failed_step: ConvergencePassStep::Select,
        next_attempt_monotonic_ms: 0,
        next_attempt_wall_ms: 0,
        parked_at_wall_ms: Some(1),
    };
    for (phase, retry, free) in [
        (ConvergencePassPhase::Collecting, None, false),
        (ConvergencePassPhase::Frozen, Some(parked), false),
        (ConvergencePassPhase::Completed, None, true),
    ] {
        let pass = a_pass(group, phase, retry);
        store.put_convergence_pass(&pass).expect("stored");
        assert!(
            device.a_drive_could_make_the_removal().await == free,
            "a pass of another phase holds it up, or this one does not"
        );
    }

    let peers = ScriptedRelay::start();
    route(&device.peer, group, &[&peers]);
    let commit = a_peer_commit(&device.peer, &peers, group).await;
    takes_in(&device.me, group, &[commit]).await;
    store
        .put_convergence_pass(&a_pass(group, ConvergencePassPhase::Completed, None))
        .expect("stored");
    assert!(
        device.removal_falls_due_in().await.is_some(),
        "premise: still scheduled"
    );
    assert!(
        !device.a_drive_could_make_the_removal().await,
        "unresolved input holds it up"
    );
}

/// This device's own leave ends the removals it owed: others make them.
#[tokio::test]
async fn a_device_that_leaves_too_wakes_for_no_removal() {
    let device = in_front_with_nothing_due(false).await;
    device.takes_in_the_leave_of(&device.leaver).await;
    assert!(device.a_drive_could_make_the_removal().await, "premise");
    assert!(device.leaves().await == LeaveStatus::Proposed, "premise");
    assert!(!device.a_drive_could_make_the_removal().await);
}

/// A disband the user asked for is made by the next advance, ahead of the
/// removal, which it ends.
#[tokio::test]
async fn a_disband_asked_for_wakes_for_no_removal() {
    let device = in_front_with_nothing_due(true).await;
    device.takes_in_the_leave_of(&device.leaver).await;
    let asked = DisbandRequest {
        group_id: device.group.clone(),
        requested_at_ms: 1,
        status: DisbandRequestStatus::Pending,
        last_prepared_epoch: None,
    };
    let store = device.me.host.store();
    store.put_disband_request(&asked).expect("stored");
    let before = device.changes();

    device.processor.drive_due().await;
    one_more_was_offered(&device, &before);
    assert!(!device.a_drive_could_make_the_removal().await);
}

/// The first drive of a session opened over a removal still to be made arms
/// the session for it.
#[tokio::test]
async fn a_session_opened_over_a_departure_arms_itself_for_it() {
    let device = Device::new(true).await;
    device.takes_in_the_leave_of(&device.leaver).await;
    let Device {
        time,
        me,
        manager,
        processor,
        relays,
        group,
        ..
    } = device;
    drop((processor, manager));
    let clocks = Clocks {
        wall: time.clone(),
        uptime: time.clone(),
        convergence: Some(time.convergence.clone()),
        ..Clocks::default()
    };
    let me = me.closed().opened_with(clocks);
    route(&me, &group, &[&relays[0].relay, &relays[1].relay]);
    let manager = Arc::new(CircleManager::over_host_for_test(
        Arc::clone(&me.host),
        &me.keys,
    ));
    let driver = LiveDriver {
        clock: time.clone(),
    };
    let processor = EngineProcessor::with_driver(manager, EventBus::new(), driver);
    processor.set_background_burst(false);
    let left = removal_falls_due_in(&me, &group).await.expect("premise");
    assert!(left > Duration::ZERO, "premise: not yet due");

    processor.drive_due().await;

    assert!(
        processor.for_test().drive_due_in() == Some(FLOOR + left),
        "the session does not wake itself for the removal"
    );
}

/// How long until MDK has `party`'s removal of a member who left `group` due;
/// `None` when it has none scheduled.
async fn removal_falls_due_in(party: &Party, group: &GroupId) -> Option<Duration> {
    let mut drive = party.host.drive().await.expect("a hold");
    drive
        .local(None, |rt| {
            rt.scheduled_self_remove_auto_commit_delay_ms(group)
        })
        .expect("the schedule is read")
        .map(Duration::from_millis)
}

/// A send of the circle's that is no commit, owed to both its relays.
fn a_sent_row(device: &Device) -> OutboundFanout {
    let commit = row_for(&device.group, [0x77; 32], 1);
    let mut request = commit.request().clone();
    let relays = [&device.relays[0].relay, &device.relays[1].relay];
    let TransportPublishTarget::Group { endpoints: to, .. } = &mut request.target else {
        panic!("a circle's send");
    };
    *to = endpoints(&relays);
    OutboundFanout::stage(request, None, Some(device.group.clone()), 1)
        .unwrap_or_else(|_| panic!("a record is staged"))
}

fn a_pass(
    group: &GroupId,
    phase: ConvergencePassPhase,
    retry: Option<ConvergencePassRetry>,
) -> DurableConvergencePass {
    DurableConvergencePass {
        group_id: group.clone(),
        generation: 1,
        phase,
        base_epoch: EpochId(1),
        clock_instance_id: 1,
        opened_monotonic_ms: 0,
        quiescence_deadline_monotonic_ms: 0,
        absolute_deadline_monotonic_ms: 0,
        opened_wall_ms: 0,
        quiescence_deadline_wall_ms: 0,
        absolute_deadline_wall_ms: 0,
        members: Vec::new(),
        frozen_at_wall_ms: None,
        cutoff_cause: None,
        fairness_slot_available: false,
        retry,
    }
}
