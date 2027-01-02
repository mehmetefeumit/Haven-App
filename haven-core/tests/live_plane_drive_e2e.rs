//! The live plane over MDK's runtime, through a session's whole life
//! (Security Rule 13).
//!
//! While a session is in the foreground — a caller has claimed that the
//! app's lifecycle reads `resumed` — its receive plane takes events in, and
//! its drive makes what the circles owe: each commit is recorded before a
//! byte of it can leave, sent through the session's own transport and applied
//! on a relay's acknowledgement. A session that has only been started and a
//! background burst make no commit of their own: they only finish what was
//! sent before. A pause touches no stored record.
//!
//! Real MDK engines over `SQLCipher` stores and loopback relays whose answers
//! each test scripts; "a kill" is the manager dropped and the same stores
//! opened again. Time passes on the members' injected clocks.

mod helpers;

use std::future::Future;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use cgka_traits::maintenance::WallClock;
use cgka_traits::{
    FanoutMlsState, FanoutTargetStatus, MessageState, OutboundFanout, OutboundFanoutStorage,
    OutboundIntentStorage,
};
use futures::FutureExt as _;
use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    set_engine_write_fault_for_test, set_fanout_read_fault_for_test,
    set_new_stored_message_fault_for_test, EngineWrite, LiveSessionGuard,
};
use haven_core::nostr::mls::types::GroupId;
use haven_core::nostr::mls::{ChangeNote, HoldGate};
use haven_core::relay::catchup::run_catchup_in_background;
use haven_core::relay::clock_skew::DeviceClockComplaint;
use haven_core::relay::fanout::{
    EvolutionStatus, FanoutClock, LeaveStatus, LocationSeal, PollOutcome, SendHeld,
    RESUME_BUDGET_MS,
};
use haven_core::relay::live_sync::{
    group_cursor_stream, CircleSpec, Claim, EngineProcessor, EventBus, GroupProcessOutcome,
    HealthAction, Lifecycle, LiveDriver, LiveSyncCore, LiveSyncEvent, StopOutcome,
    NETWORK_BACK_FLOOR_MS,
};
use haven_core::relay::retick::MAX_CONVERGENCE_RETICKS;
use haven_core::relay::runtime_transport::{BackgroundSends, DriveMode, FIRST_SEND_ROOM};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{set_discovery_relays_for_test, RelayError, RelayManager, VerifiedEvent};
use helpers::drive::{
    arrived_at, epoch, eviction_due_in, gift_wraps, is_at, lands_while_waiting, leave_of,
    make_a_departure_due, ngid, reads, records_of, roster, sealed_by, settle, staged, stored_fix,
    takes_in, MemberClocks, HOUR_MS, MINUTE_MS, SECOND_MS,
};
use helpers::removals::{held, store};
use helpers::signals::within;
use helpers::stranded::{co_admin, mls_db, split, state_of};
use helpers::{
    assert_no_needles, capture_haven_log, create_key_package_event, found_circle, haven_core_lines,
    joins, setup_circle_of, CircleFixture, CircleMember, ClosedMember, LogLine,
};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind};
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::watch;

// ── The relays ───────────────────────────────────────────────────────────────

/// What a relay does with a commit or a proposal; a location it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// `OK true`.
    Accepted,
    /// `OK false`, final, and before the relay looked at the event.
    AuthRequired,
    /// Read, and never answered: the connection ends.
    Silent,
    /// No connection comes about.
    Unreachable,
}

/// A loopback relay behind a door: shut, every dial meets a closed socket.
/// It tells every group message it was handed, whatever it answered.
struct Relay {
    behind: ScriptedRelay,
    way: String,
    open: watch::Sender<bool>,
    handed: Arc<Mutex<Vec<Event>>>,
    /// The dials that met the door shut.
    shut_out: Arc<AtomicUsize>,
}

impl Relay {
    async fn start(answer: Answer) -> Self {
        let relay = ScriptedRelay::start();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let behind = relay.url().trim_start_matches("ws://").to_owned();
        let (open, opened) = watch::channel(true);
        let shut_out = Arc::new(AtomicUsize::new(0));
        let met_shut = Arc::clone(&shut_out);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !*opened.borrow() {
                    met_shut.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
                let (behind, mut opened) = (behind.clone(), opened.clone());
                tokio::spawn(async move {
                    let Ok(mut relay) = tokio::net::TcpStream::connect(behind).await else {
                        return;
                    };
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut caller, &mut relay) => {}
                        _ = opened.wait_for(|open| !open) => {}
                    }
                });
            }
        });
        let relay = Self {
            behind: relay,
            way: format!("ws://127.0.0.1:{port}"),
            open,
            handed: Arc::default(),
            shut_out,
        };
        relay.answers(answer);
        relay
    }

    fn answers(&self, answer: Answer) {
        let _ = self.open.send(answer != Answer::Unreachable);
        self.decides(move |_| match answer {
            Answer::Accepted => Verdict::Keep,
            Answer::AuthRequired => Verdict::Refuse("auth-required: who is this".to_owned()),
            Answer::Silent | Answer::Unreachable => Verdict::HangUp,
        });
    }

    /// Answers every commit and every proposal with `verdict`.
    fn decides(&self, verdict: impl Fn(&Event) -> Verdict + Send + Sync + 'static) {
        let handed = Arc::clone(&self.handed);
        self.behind.on_publish(move |event| {
            if event.kind != Kind::MlsGroupMessage {
                return Verdict::Keep;
            }
            handed.lock().expect("the record").push(event.clone());
            if is_a_change(event) {
                verdict(event)
            } else {
                Verdict::Keep
            }
        });
    }

    /// The commits and proposals it was handed since this was last asked.
    fn changes(&self) -> Vec<Event> {
        let mut taken = std::mem::take(&mut *self.handed.lock().expect("the record"));
        taken.retain(is_a_change);
        taken
    }

    /// The group messages it was handed since this was last asked.
    fn taken(&self) -> Vec<Event> {
        std::mem::take(&mut *self.handed.lock().expect("the record"))
    }

    /// How often it was dialled in vain.
    fn shut_out(&self) -> usize {
        self.shut_out.load(Ordering::SeqCst)
    }
}

/// Whether `event` is a commit or a proposal: `h` and no other tag.
fn is_a_change(event: &Event) -> bool {
    event
        .tags
        .iter()
        .map(|tag| tag.kind().to_string())
        .eq(["h".to_owned()])
}

/// A relay that withholds its answer to every change until told, and says
/// when it was handed one.
struct Unanswered {
    answer: watch::Sender<bool>,
    arrivals: tokio::sync::mpsc::UnboundedReceiver<Event>,
}

impl Unanswered {
    fn on(relay: &Relay, then: fn() -> Verdict) -> Self {
        let _ = relay.open.send(true);
        let (answer, waiting) = watch::channel(false);
        let (arrived, arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.decides(move |event| {
            let _ = arrived.send(event.clone());
            Verdict::HoldThen(waiting.clone(), Box::new(then()))
        });
        Self { answer, arrivals }
    }

    /// Runs `call` until the relay holds what it sent, unanswered.
    async fn reached_by<T>(&mut self, call: &mut (impl Future<Output = T> + Unpin)) -> Event {
        tokio::select! {
            biased;
            _ = call => panic!("the call ended before its relay answered"),
            event = self.arrivals.recv() => event.expect("the relay runs"),
        }
    }

    /// The change a call running elsewhere handed the relay.
    async fn handed(&mut self) -> Event {
        within("a change at its relay", self.arrivals.recv())
            .await
            .expect("the relay runs")
    }

    fn answers(&self) {
        let _ = self.answer.send(true);
    }
}

/// The process's discovery plane, a loopback relay: whatever a drive looks up,
/// it asks nobody else.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

/// A circle of `members`, the first its admin, on `relays`.
async fn circle_of(members: Vec<CircleMember>, relays: &[&Relay]) -> CircleFixture {
    LazyLock::force(&DISCOVERY);
    let ways: Vec<&str> = relays.iter().map(|relay| relay.way.as_str()).collect();
    let fx = setup_circle_of(members, &ways).await;
    for relay in relays {
        let _ = relay.taken();
    }
    fx
}

/// A circle of `size` on `relays`.
async fn circle_on(size: usize, relays: &[&Relay]) -> CircleFixture {
    circle_of((0..size).map(|_| CircleMember::new()).collect(), relays).await
}

// ── The plane ────────────────────────────────────────────────────────────────

/// A member's wall clock as the live plane's drive reads it.
struct Wall(Arc<MemberClocks>);

impl FanoutClock for Wall {
    fn now_ms(&self) -> u64 {
        WallClock::now_ms(&*self.0)
    }
}

/// The time on `member`'s own wall clock.
fn now_ms(member: &CircleMember) -> u64 {
    WallClock::now_ms(&*member.clocks)
}

/// One device's live plane: a processor over its circle manager, its drive
/// on the member's clocks, and the bus for the test to read.
struct Plane {
    processor: EngineProcessor,
    bus: tokio::sync::broadcast::Receiver<LiveSyncEvent>,
}

impl Plane {
    fn over(member: &CircleMember) -> Self {
        Self::on_clock(member, Arc::new(Wall(Arc::clone(&member.clocks))))
    }

    fn on_clock(member: &CircleMember, clock: Arc<dyn FanoutClock>) -> Self {
        let bus = EventBus::new();
        let rx = bus.subscribe();
        let processor =
            EngineProcessor::with_driver(Arc::clone(&member.circle), bus, LiveDriver { clock });
        Self { processor, bus: rx }
    }

    /// As [`Self::over`], in the foreground.
    fn in_front(member: &CircleMember) -> Self {
        let plane = Self::over(member);
        plane.processor.for_test().set_background_burst(false);
        plane
    }

    /// Puts the session where `lifecycle` says.
    fn enters(&self, lifecycle: Lifecycle) {
        let sessions = self.processor.for_test();
        match lifecycle {
            Lifecycle::Launched => sessions.note_launched(),
            Lifecycle::Burst => sessions.set_background_burst(true),
            Lifecycle::Foreground => sessions.set_background_burst(false),
            Lifecycle::Background => sessions.leave_foreground(),
        }
        assert_eq!(self.processor.lifecycle(), lifecycle);
    }

    async fn drives(&self) {
        self.processor.for_test().drive_due().await;
    }

    /// `by_ms` passes on `member`'s clocks, and the plane drives.
    async fn drives_after(&self, member: &CircleMember, by_ms: u64) {
        member.clocks.advance(Duration::from_millis(by_ms));
        self.drives().await;
    }

    /// Takes `event` in, and drains the advance each pass hands back unfinished
    /// until `done`: the engine settles in slices of real time, so one pass may
    /// not see the end of it on a slow machine.
    ///
    /// # Panics
    ///
    /// When `done` is not so once the plane has nothing left to drain.
    async fn takes_until(
        &self,
        member: &CircleMember,
        group: &GroupId,
        event: &Event,
        done: impl Fn() -> bool + Sync,
    ) {
        let id = ngid(member, group);
        let _ = self.processor.process_group_event(event, &id).await;
        for _ in 0..MAX_CONVERGENCE_RETICKS {
            if done() {
                return;
            }
            self.processor.drain_open_advance().await;
        }
        assert!(done(), "the plane never settled what it took in");
    }

    /// The locations the bus has carried since it was last read, as
    /// `(sender, content)`.
    fn locations(&mut self) -> Vec<(String, String)> {
        let mut seen = Vec::new();
        while let Ok(event) = self.bus.try_recv() {
            if let LiveSyncEvent::Location {
                sender_pubkey,
                content,
                ..
            } = event
            {
                seen.push((sender_pubkey, content));
            }
        }
        seen
    }
}

/// How many of `seen` are the fix `sender` sealed at `latitude`.
fn fixes_of(seen: &[(String, String)], sender: &CircleMember, latitude: f64) -> usize {
    seen.iter()
        .filter(|(who, content)| *who == sender.pubkey_hex() && is_at(content, latitude))
        .count()
}

// ── What a member's store holds ──────────────────────────────────────────────

/// `member`'s MLS store on a connection of its own: what it holds while a
/// call has the session.
fn beside(member: &CircleMember) -> SqliteAccountStorage {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    SqliteAccountStorage::open_encrypted(&db, &key).expect("the MLS store opens")
}

/// The records `member`'s store holds, whoever has the session.
fn stored_records(member: &CircleMember) -> Vec<OutboundFanout> {
    beside(member)
        .list_outbound_fanouts()
        .expect("the records are read")
}

/// How many changes `member`'s engine holds queued for `group`.
fn queued(member: &CircleMember, group: &GroupId) -> usize {
    beside(member)
        .list_queued_outbound_intents(group)
        .expect("the queue is read")
        .len()
}

/// Whether `record` is `event`'s.
fn is_of(record: &OutboundFanout, event: &Event) -> bool {
    record.message_id().as_slice() == event.id.as_bytes()
}

/// Whether `record`'s commit is staged, neither applied nor undone.
fn is_pending(record: &OutboundFanout) -> bool {
    matches!(record.mls_state(), FanoutMlsState::Pending(_))
}

/// Whether the one commit `member` has staged for `group`, and its one
/// record, are `event`'s: pending, neither applied nor undone.
async fn awaits(member: &CircleMember, group: &GroupId, event: &Event) -> bool {
    let records = records_of(member, group).await;
    records.len() == 1
        && is_of(&records[0], event)
        && is_pending(&records[0])
        && staged(member, group)
            .await
            .is_some_and(|commit| commit.message_id.as_slice() == event.id.as_bytes())
}

/// Nothing of a commit is left: none is staged, and no record holds one.
async fn nothing_is_left(member: &CircleMember, group: &GroupId) -> bool {
    staged(member, group).await.is_none() && records_of(member, group).await.is_empty()
}

fn told(member: &CircleMember, group: &GroupId) -> Vec<ChangeNote> {
    member.circle.change_notice(group).notes
}

/// What holds the location `member` asks to send now, or `None` when it was
/// sealed and sent.
async fn seal_held(member: &CircleMember, group: &GroupId, mode: DriveMode) -> Option<SendHeld> {
    let sealed = member
        .circle
        .seal_location_driven(group, &LocationMessage::new(51.5, -0.12), mode, 0)
        .await
        .expect("the send runs");
    match sealed.seal {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

/// Whether `member` has stamped `group` as one a peer's message was opened
/// in: what the rotation repair reads to leave a live circle alone. When a
/// peer's position last arrived is stamped apart from it: for a fix the bus
/// carries, by the bus's reader; for one a call of the device's own replayed,
/// by that call ([`arrived_at`]).
fn heard_from_a_peer(member: &CircleMember, group: &GroupId) -> bool {
    store(member)
        .query_row(
            "SELECT COUNT(*) FROM circle_health
             WHERE nostr_group_id = ?1 AND last_inbound_event_at_ms IS NOT NULL",
            [ngid(member, group).as_slice()],
            |row| row.get::<_, i64>(0),
        )
        .expect("the stamp is read")
        > 0
}

// ── A member who left ────────────────────────────────────────────────────────

/// What a member seals, for a test of what becomes of it.
const LATITUDE: f64 = 48.25;

/// A three-member circle on `relays` whose second member has left, the
/// admin's plane in the foreground: the eviction is due and not made. With
/// the leave it will commit — and the control every "the removal removes"
/// assertion needs: the member who asked to leave still reads the circle.
async fn a_departure_due(relays: &[&Relay]) -> (CircleFixture, Plane, Event) {
    // The plane waits the engine's own deadlines out in place.
    let members = vec![
        CircleMember::running(),
        CircleMember::new(),
        CircleMember::new(),
    ];
    let fx = circle_of(members, relays).await;
    let before = sealed_by(&fx.members[2], &fx.group, 0.5).await;
    let leave = leave_of(&fx, 1).await;
    assert!(
        reads(&fx.members[1], &before).await,
        "control: the member who leaves reads the circle until it is out",
    );
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;
    let plane = Plane::in_front(fx.admin());
    assert_eq!(
        plane.processor.drive_retry_after_ms(),
        None,
        "premise: nothing is owed a relay",
    );
    for relay in relays {
        let _ = relay.taken();
    }
    (fx, plane, leave)
}

/// A circle whose admin owes its relays the eviction of a member who left.
struct Awaiting {
    fx: CircleFixture,
    plane: Plane,
    /// The leave the eviction commits.
    leave: Event,
    /// The eviction, as its relays were sent it.
    eviction: Event,
    /// The admin's clock before the drive that sent it.
    sent_from: u64,
}

/// [`a_departure_due`], and the foreground's drive has recorded the eviction
/// and sent it once to each of `relays`, which read it and never answered.
/// Each goes on so until the test has it answer.
async fn an_eviction_awaiting(relays: &[&Relay]) -> Awaiting {
    let (fx, plane, leave) = a_departure_due(relays).await;
    for relay in relays {
        relay.answers(Answer::Silent);
    }
    let sent_from = now_ms(fx.admin());
    plane.drives().await;
    let mut eviction = None;
    for relay in relays {
        let [sent] = <[Event; 1]>::try_from(relay.taken())
            .unwrap_or_else(|_| panic!("premise: each relay was sent the eviction once"));
        let first = eviction.get_or_insert_with(|| sent.clone());
        assert!(*first == sent, "premise: one commit was made");
    }
    let eviction = eviction.expect("a relay");
    assert!(
        awaits(fx.admin(), &fx.group, &eviction).await,
        "premise: the eviction is recorded and no relay has answered for it",
    );
    Awaiting {
        fx,
        plane,
        leave,
        eviction,
        sent_from,
    }
}

impl Awaiting {
    fn admin(&self) -> &CircleMember {
        self.fx.admin()
    }

    /// The eviction stands: recorded and staged, neither applied nor undone.
    async fn stands(&self) -> bool {
        awaits(self.admin(), &self.fx.group, &self.eviction).await
    }

    /// The eviction was applied. The circle's roster leaves the member out
    /// while its eviction is only staged, and lists it again once it is undone.
    async fn is_applied(&self) -> bool {
        staged(self.admin(), &self.fx.group).await.is_none()
            && !roster(self.admin(), &self.fx.group).contains(&self.fx.members[1].pubkey_hex())
    }
}

/// The removal removes: the remaining member applies `eviction` and reads
/// what the admin seals afterwards; the member who left does not.
async fn assert_the_eviction_removed(fx: &CircleFixture, leave: &Event, eviction: &Event) {
    let (witness, leaver) = (&fx.members[2], &fx.members[1]);
    let _ = takes_in(witness, &fx.group, &[leave.clone(), eviction.clone()]).await;
    let after = sealed_by(fx.admin(), &fx.group, 9.5).await;
    assert!(
        !reads(leaver, &after).await,
        "the member who left reads what is sealed after its eviction",
    );
    assert!(
        reads(witness, &after).await,
        "the remaining member does not read what is sealed after the eviction",
    );
}

// ── Staging and driving ──────────────────────────────────────────────────────

/// In the foreground the eviction of a member who left is made by the drive:
/// its durable record stands before a relay holds a byte of it, it is sent
/// once, and applied on the relay's acknowledgement and not before. Taking
/// the leave in sends nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_owed_after_a_departure_is_recorded_in_the_foreground_and_sent_by_the_drive() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let (admin, leaver) = (fx.admin(), fx.members[1].pubkey_hex());
    let leave = leave_of(&fx, 1).await;
    let _ = relay.taken();
    let plane = Plane::in_front(admin);
    let _ = plane
        .processor
        .process_group_event(&leave, &ngid(admin, &fx.group))
        .await;
    let wait = eviction_due_in(admin, &fx.group).await.expect("owed");
    admin.clocks.step_the_window(Duration::from_millis(wait));
    assert!(
        relay.taken().is_empty() && stored_records(admin).is_empty(),
        "taking a leave in made or sent something",
    );

    let mut unanswered = Unanswered::on(&relay, || Verdict::Keep);
    let mut drive = Box::pin(plane.drives());
    let eviction = unanswered.reached_by(&mut drive).await;
    let records = stored_records(admin);
    assert!(
        records.len() == 1 && is_of(&records[0], &eviction) && is_pending(&records[0]),
        "a relay holds the eviction with no record of it, or it was applied unanswered",
    );
    unanswered.answers();
    drive.await;

    assert!(
        relay.taken() == [eviction.clone()],
        "the eviction was not sent once to its relay",
    );
    assert!(
        !roster(admin, &fx.group).contains(&leaver),
        "an acknowledged eviction was not applied",
    );
    assert!(
        nothing_is_left(admin, &fx.group).await,
        "one relay, one acknowledgement: the record has ended",
    );
    assert_the_eviction_removed(&fx, &leave, &eviction).await;
}

/// A processor with no driver of its own makes the eviction its circle owes
/// at the advance its open drains, under a record like any other. It calls no
/// relay again for it, however long it has been due, and the next plane that
/// drives sends exactly those bytes.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_plane_with_no_transport_stages_and_leaves_the_row_for_the_next_plane() {
    let relay = Relay::start(Answer::Silent).await;
    let (fx, plane, leave) = a_departure_due(&[&relay]).await;
    drop(plane);
    let admin = fx.admin();
    let undriven = EngineProcessor::new(Arc::clone(&admin.circle), EventBus::new());
    undriven.for_test().set_background_burst(false);
    admin
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&fx.group));
    undriven.drain_open_advance().await;
    let [eviction] = <[Event; 1]>::try_from(relay.taken())
        .unwrap_or_else(|_| panic!("the eviction was not made once"));
    assert!(awaits(admin, &fx.group, &eviction).await, "nor recorded");

    let before = records_of(admin, &fx.group).await;
    relay.answers(Answer::Accepted);
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    undriven.for_test().drive_due().await;
    assert!(
        relay.taken().is_empty() && records_of(admin, &fx.group).await == before,
        "a processor with no driver drove a stored record",
    );

    Plane::in_front(admin).drives().await;
    assert!(
        relay.taken() == [eviction.clone()],
        "the next plane did not send the recorded bytes once",
    );
    assert!(nothing_is_left(admin, &fx.group).await);
    assert_the_eviction_removed(&fx, &leave, &eviction).await;
}

/// What a session that has only been started and a background burst make
/// of a departure: nothing at all. The eviction comes due and stays owed —
/// nothing left staged, nothing recorded and no relay asked — and the session
/// goes on receiving. The foreground that follows makes it, with nothing
/// arriving.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_session_and_a_burst_make_nothing_of_a_departure() {
    for lifecycle in [Lifecycle::Launched, Lifecycle::Burst] {
        let relay = Relay::start(Answer::Accepted).await;
        let (fx, plane, leave) = a_departure_due(&[&relay]).await;
        let (admin, witness) = (fx.admin(), &fx.members[2]);
        let id = ngid(admin, &fx.group);
        plane.enters(lifecycle);
        for latitude in [3.0, 3.01, 3.02] {
            let fix = sealed_by(witness, &fx.group, latitude).await;
            assert_eq!(
                plane.processor.process_group_event(&fix, &id).await,
                GroupProcessOutcome::Applied,
                "{lifecycle:?}: the session stopped receiving while an eviction was due",
            );
            plane.drives().await;
        }
        let owed = eviction_due_in(admin, &fx.group).await;
        assert!(
            owed.is_some()
                && nothing_is_left(admin, &fx.group).await
                && roster(admin, &fx.group).len() == 3,
            "{lifecycle:?}: the eviction of a member who left was staged or recorded",
        );
        assert!(
            relay.changes().is_empty(),
            "{lifecycle:?}: something was sent for a departure",
        );

        plane.enters(Lifecycle::Foreground);
        admin
            .clocks
            .step_the_window(Duration::from_millis(owed.unwrap_or_default()));
        plane.drives().await;
        let sent = relay.changes();
        assert!(
            sent.len() == 1
                && nothing_is_left(admin, &fx.group).await
                && !roster(admin, &fx.group).contains(&fx.members[1].pubkey_hex()),
            "{lifecycle:?}: the next foreground's drive did not make the eviction left due",
        );
        assert_the_eviction_removed(&fx, &leave, &sent[0]).await;
    }
}

/// A record stored, sent before and due, met by each lifecycle that is not
/// the foreground. A session only started and a background burst finish it:
/// the same bytes go to each relay that is due, and the commit one of them
/// acknowledges is applied. A session that has left the foreground and is in
/// no burst drives nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_sent_before_and_due_is_finished_by_a_started_session_and_by_a_burst() {
    for lifecycle in [Lifecycle::Launched, Lifecycle::Burst, Lifecycle::Background] {
        let (one, two) = (
            Relay::start(Answer::Silent).await,
            Relay::start(Answer::Silent).await,
        );
        let mut owed = an_eviction_awaiting(&[&one, &two]).await;
        let group = owed.fx.group.clone();
        // A peer's fix arrives behind the pending eviction and waits unread.
        let waiting = sealed_by(&owed.fx.members[2], &group, LATITUDE).await;
        let id = ngid(owed.admin(), &group);
        assert_eq!(
            owed.plane
                .processor
                .process_group_event(&waiting, &id)
                .await,
            GroupProcessOutcome::Buffered,
            "premise: held unread behind the pending commit",
        );
        let _ = owed.plane.locations();
        let before = records_of(owed.admin(), &group).await;
        assert!(!heard_from_a_peer(owed.admin(), &group), "premise");
        let _ = (one.taken(), two.taken());

        owed.plane.enters(lifecycle);
        one.answers(Answer::Accepted);
        owed.plane.drives_after(owed.admin(), HOUR_MS).await;
        let (first, second) = (one.taken(), two.taken());
        if lifecycle == Lifecycle::Background {
            assert!(
                first.is_empty()
                    && second.is_empty()
                    && records_of(owed.admin(), &group).await == before
                    && owed.stands().await,
                "a session in no burst and out of the foreground drove a stored record",
            );
            continue;
        }
        assert!(
            first == [owed.eviction.clone()]
                && second.iter().all(|event| *event == owed.eviction)
                && second.len() <= 1,
            "the relays that were due were not each sent the same bytes once",
        );
        assert!(
            owed.is_applied().await,
            "an acknowledged eviction was not applied by a drive that only finishes",
        );
        // What waited behind the commit is replayed by that confirm and
        // reaches the store, the circle's stamp and the bus.
        let seen = owed.plane.locations();
        let witness = &owed.fx.members[2];
        assert!(
            fixes_of(&seen, witness, LATITUDE) == 1
                && stored_fix(owed.admin(), &group, witness, LATITUDE)
                && heard_from_a_peer(owed.admin(), &group),
            "a fix replayed by a finish-only confirm did not reach the store, its circle's \
             stamp and the bus",
        );
        // The relay still owed is offered the applied commit's own bytes and
        // nothing else, until it takes them.
        two.answers(Answer::Accepted);
        owed.plane.drives_after(owed.admin(), 2 * HOUR_MS).await;
        assert!(
            two.taken() == [owed.eviction.clone()] && one.taken().is_empty(),
            "the relay still owed the applied commit was not offered it once more",
        );
        assert!(nothing_is_left(owed.admin(), &group).await);
    }
}

// ── What a drive hands back ──────────────────────────────────────────────────

/// A peer's fix that waited behind the pending eviction is replayed by the
/// confirm and reaches the same three places an ingested fix does: the
/// last-known store, the circle's stamp of when a peer was last heard, and
/// the bus.
#[tokio::test(flavor = "multi_thread")]
async fn a_fix_replayed_inside_a_live_plane_confirm_reaches_store_liveness_and_the_bus() {
    let relay = Relay::start(Answer::Silent).await;
    let mut owed = an_eviction_awaiting(&[&relay]).await;
    let group = owed.fx.group.clone();
    let _ = owed.plane.locations();
    assert!(!heard_from_a_peer(owed.admin(), &group), "premise");

    // Sealed at the epoch the eviction leaves, while the eviction is pending:
    // the engine holds it unread.
    let waiting = sealed_by(&owed.fx.members[2], &group, LATITUDE).await;
    let id = ngid(owed.admin(), &group);
    let outcome = owed
        .plane
        .processor
        .process_group_event(&waiting, &id)
        .await;
    assert_eq!(outcome, GroupProcessOutcome::Buffered);
    assert!(
        owed.plane.locations().is_empty()
            && !stored_fix(owed.admin(), &group, &owed.fx.members[2], LATITUDE),
        "a held fix reached the bus or the store",
    );

    relay.answers(Answer::Accepted);
    owed.plane.drives_after(owed.admin(), HOUR_MS).await;
    assert!(owed.is_applied().await, "premise: the eviction confirmed");
    let seen = owed.plane.locations();
    let witness = &owed.fx.members[2];
    assert!(
        seen.len() == 1 && fixes_of(&seen, witness, LATITUDE) == 1,
        "the replayed fix did not reach the bus once",
    );
    assert!(
        stored_fix(owed.admin(), &group, witness, LATITUDE),
        "the replayed fix is not in the last-known store",
    );
    assert!(
        heard_from_a_peer(owed.admin(), &group),
        "the replayed fix did not stamp its circle as one a peer was heard in",
    );
}

/// The same fix, replayed by the confirm of a call the app makes of the
/// circle itself: no plane hands it on, so that call stores it and stamps when
/// a peer's position last arrived in the circle.
#[tokio::test(flavor = "multi_thread")]
async fn a_fix_replayed_inside_a_calls_own_confirm_is_stored_and_stamps_its_arrival() {
    let relay = Relay::start(Answer::Silent).await;
    let owed = an_eviction_awaiting(&[&relay]).await;
    let (admin, group) = (owed.admin(), &owed.fx.group);
    let witness = &owed.fx.members[2];
    let waiting = sealed_by(witness, group, LATITUDE).await;
    assert_eq!(
        owed.plane
            .processor
            .process_group_event(&waiting, &ngid(admin, group))
            .await,
        GroupProcessOutcome::Buffered,
        "premise: held unread behind the pending commit",
    );
    assert!(
        arrived_at(admin, group).is_none() && !stored_fix(admin, group, witness, LATITUDE),
        "premise: nothing of a peer's has arrived",
    );

    relay.answers(Answer::Accepted);
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let driven = admin.circle.drive_foreground(now_ms(admin)).await;
    assert!(
        driven.is_ok() && owed.is_applied().await,
        "premise: the eviction confirmed",
    );
    assert!(
        stored_fix(admin, group, witness, LATITUDE),
        "the replayed fix is not in the last-known store",
    );
    assert!(
        arrived_at(admin, group).is_some(),
        "the replayed fix did not stamp when a peer's position last arrived",
    );
}

/// A relay that never answers leaves the eviction recorded and awaiting:
/// never applied and never rolled back. The drive says when the relay is next
/// due and keeps that for whoever schedules; a drive before then calls
/// nobody, and the one at it sends the same bytes.
#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_drive_leaves_the_record_awaiting_and_says_when_it_is_next_due() {
    let relay = Relay::start(Answer::Accepted).await;
    let owed = an_eviction_awaiting(&[&relay]).await;
    let due = owed
        .plane
        .processor
        .drive_retry_after_ms()
        .expect("an unanswered relay is due again");
    assert!(due > 20 * SECOND_MS, "premise: a wait to fit two drives in");

    // Asked again at once, and again half the wait before the relay is due.
    for passes in [0, due / 2] {
        owed.plane.drives_after(owed.admin(), passes).await;
        assert!(
            relay.taken().is_empty(),
            "a relay that is not due was called",
        );
        assert!(owed.stands().await);
    }
    let left = owed
        .plane
        .processor
        .drive_retry_after_ms()
        .expect("still owed");
    assert!(
        left <= due - due / 2,
        "the hint was put off by a drive that called nobody",
    );
    owed.plane.drives_after(owed.admin(), left).await;
    assert!(
        relay.taken() == [owed.eviction.clone()] && owed.stands().await,
        "the relay was not sent the same bytes when it was due",
    );
}

// ── A change the user queued ─────────────────────────────────────────────────

/// What Bob asks for while his circle settles a peer's commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    /// Everybody but Alice and himself removed.
    Removal,
    /// The circle moved off its second relay, which removes nobody.
    Relays,
}

/// A circle of Alice, Bob, a bystander and others, Alice and Bob its admins.
/// Bob asked for a change while a commit of Alice's was settling, so the
/// engine queued it, and has since applied that commit in a hold that may
/// send nothing of its own: caught up, and his change still queued.
struct Queued {
    alice: CircleMember,
    bob: CircleMember,
    /// The member Alice's commit made an admin: no change here names them.
    bystander: CircleMember,
    others: Vec<CircleMember>,
    group: GroupId,
    /// The circle's relays.
    relay: Relay,
    spare: Relay,
}

/// The one commit `relays` were handed since they were last asked.
fn the_commit(relays: [&Relay; 2]) -> Event {
    let mut sent = relays[0].changes();
    sent.extend(relays[1].changes());
    assert!(
        !sent.is_empty() && sent.iter().all(|event| *event == sent[0]),
        "premise: one commit was sent",
    );
    sent.remove(0)
}

/// `by` moves `group` onto `relays`.
async fn moves(by: &CircleMember, group: &GroupId, relays: &[&Relay]) {
    let ways: Vec<String> = relays.iter().map(|relay| relay.way.clone()).collect();
    let made = by.circle.update_circle_relays_driven(group, &ways).await;
    assert!(
        made.is_ok_and(|made| made.status == EvolutionStatus::Confirmed),
        "premise: the circle was moved",
    );
}

/// `named` other members beside Alice, Bob and the bystander.
async fn a_change_left_queued(named: usize, asked: Asked) -> Queued {
    let (relay, spare) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(3 + named, &[&relay]).await;
    co_admin(&fx, &relay.behind).await;
    let (alice, mut others, group) = split(fx);
    let bob = others.remove(0);
    let bystander = others.remove(0);
    let peers = || others.iter().chain([&bystander]);
    let _ = (relay.taken(), spare.taken());

    // The circle is moved onto both relays, and Bob's foreground has seen it.
    moves(&alice, &group, &[&relay, &spare]).await;
    let moved = the_commit([&relay, &spare]);
    for peer in peers().chain([&bob]) {
        let _ = takes_in(peer, &group, std::slice::from_ref(&moved)).await;
    }
    let driven = bob.circle.drive_foreground(now_ms(&bob)).await;
    assert!(driven.is_ok(), "premise: Bob's app drove in front");
    assert_eq!(
        seal_held(&bob, &group, DriveMode::FinishOnly).await,
        None,
        "premise: nothing holds the circle yet",
    );
    let _ = (relay.taken(), spare.taken());

    let heir = bystander.keys.public_key();
    let raised = alice.circle.admin_handoff_driven(&group, &heir).await;
    assert!(raised.is_ok_and(|raised| raised.status == EvolutionStatus::Confirmed));
    let raised = the_commit([&relay, &spare]);
    for peer in peers() {
        let _ = takes_in(peer, &group, std::slice::from_ref(&raised)).await;
    }
    let _ = bob
        .circle
        .ingest_for_test(&raised)
        .await
        .expect("the commit is taken in");
    let made = match asked {
        Asked::Removal => {
            let named: Vec<String> = others.iter().map(CircleMember::pubkey_hex).collect();
            bob.circle.remove_members_driven(&group, &named).await
        }
        Asked::Relays => {
            let ways = [relay.way.clone()];
            bob.circle.update_circle_relays_driven(&group, &ways).await
        }
    };
    assert!(
        made.is_ok_and(|made| made.status == EvolutionStatus::Queued),
        "premise: the change is queued",
    );
    let _ = settle(&bob, &group).await;
    assert!(
        epoch(&bob, &group) == epoch(&alice, &group)
            && queued(&bob, &group) == 1
            && nothing_is_left(&bob, &group).await,
        "premise: caught up, and the change still queued",
    );
    let _ = (relay.taken(), spare.taken());
    Queued {
        alice,
        bob,
        bystander,
        others,
        group,
        relay,
        spare,
    }
}

impl Queued {
    /// Bob's process starts again on clocks whose convergence window ends by
    /// itself: his live plane waits the engine's own deadlines out in place.
    fn on_a_running_window(self) -> Self {
        let ClosedMember { keys, dir, .. } = self.bob.closed();
        let bob = ClosedMember {
            keys,
            dir,
            clocks: MemberClocks::running(),
        }
        .opened();
        assert!(queued(&bob, &self.group) == 1, "premise: still queued");
        Self { bob, ..self }
    }

    /// A peer's commit that removes nobody, which everybody but Bob takes in:
    /// the bystander is an admin no longer.
    async fn another_commit(&self) -> Event {
        self.forget();
        let made = self.bystander.circle.self_demote_driven(&self.group).await;
        assert!(made.is_ok_and(|made| made.status == EvolutionStatus::Confirmed));
        let commit = the_commit([&self.relay, &self.spare]);
        for peer in self.others.iter().chain([&self.alice]) {
            let _ = takes_in(peer, &self.group, std::slice::from_ref(&commit)).await;
        }
        self.forget();
        commit
    }

    /// Alice removes `member`; the commit, as the relay was sent it.
    async fn alice_removes(&self, member: &CircleMember) -> Event {
        self.forget();
        let made = self
            .alice
            .circle
            .remove_members_driven(&self.group, &[member.pubkey_hex()])
            .await
            .expect("the removal is asked for");
        assert!(
            made.status == EvolutionStatus::Confirmed,
            "premise: the other admin removed the member"
        );
        let commit = the_commit([&self.relay, &self.spare]);
        self.forget();
        commit
    }

    /// Both relays answer every change so from here on.
    fn relays_answer(&self, answer: Answer) {
        self.relay.answers(answer);
        self.spare.answers(answer);
    }

    fn forget(&self) {
        let _ = (self.relay.taken(), self.spare.taken());
    }

    /// The commits and proposals the circle's relays were handed.
    fn sent(&self) -> Vec<Event> {
        let mut sent = self.relay.changes();
        sent.extend(self.spare.changes());
        sent
    }

    /// Whether Bob still lists every one of the others.
    fn lists_the_others(&self) -> bool {
        let roster = roster(&self.bob, &self.group);
        self.others
            .iter()
            .all(|other| roster.contains(&other.pubkey_hex()))
    }

    fn named(&self) -> Vec<String> {
        let mut named: Vec<String> = self.others.iter().map(CircleMember::pubkey_hex).collect();
        named.sort();
        named
    }

    /// What a log line of this circle may not hold.
    fn needles(&self) -> Vec<String> {
        let mut needles = self.named();
        needles.extend([
            self.bob.pubkey_hex(),
            self.alice.pubkey_hex(),
            self.bystander.pubkey_hex(),
            hex::encode(self.group.as_slice()),
            hex::encode(ngid(&self.bob, &self.group)),
            self.relay.way.trim_start_matches("ws://").to_owned(),
            self.spare.way.trim_start_matches("ws://").to_owned(),
        ]);
        needles
    }

    fn names_nobody(&self, lines: &[LogLine]) {
        let lines = haven_core_lines(lines);
        assert!(!lines.is_empty(), "premise: the capture is not vacuous");
        let needles = self.needles();
        let needles: Vec<&str> = needles.iter().map(String::as_str).collect();
        assert_no_needles(&lines, &needles);
    }

    /// Bob's removal is set aside: made by his foreground, and refused by
    /// every relay before it was looked at. His circle is told, and held for
    /// whom it named.
    async fn set_aside(&self, plane: &Plane) {
        self.relays_answer(Answer::AuthRequired);
        self.forget();
        plane.enters(Lifecycle::Foreground);
        plane.drives().await;
        assert!(
            !self.sent().is_empty()
                && queued(&self.bob, &self.group) == 0
                && nothing_is_left(&self.bob, &self.group).await
                && self.lists_the_others(),
            "premise: every relay's refusal undid the removal",
        );
        self.relays_answer(Answer::Accepted);
        self.assert_held_for(&self.named()).await;
    }

    /// Whether Bob's circle is told that his removal was not made, and shares
    /// nothing in any mode while `named` are in it.
    async fn assert_held_for(&self, named: &[String]) {
        assert!(
            held(&self.bob) == named,
            "who the removal named is not kept with its note",
        );
        assert!(
            told(&self.bob, &self.group).contains(&ChangeNote::QueuedRemovalDropped),
            "the user is not told that the removal was not made",
        );
        for mode in [DriveMode::FinishOnly, DriveMode::Full] {
            assert_eq!(
                seal_held(&self.bob, &self.group, mode).await,
                Some(SendHeld::RemovalUnmade),
                "{mode:?}: a location was sealed for a member the user asked to remove",
            );
        }
    }

    /// Whether Bob shares with the circle again and is told nothing more.
    async fn assert_let_go(&self) {
        assert!(
            held(&self.bob).is_empty()
                && !told(&self.bob, &self.group).contains(&ChangeNote::QueuedRemovalDropped),
            "a member no longer in the circle still holds it, or the user is still to be \
             told to ask again",
        );
        assert_eq!(
            seal_held(&self.bob, &self.group, DriveMode::FinishOnly).await,
            None,
            "the hold outlived whom the removal named",
        );
    }
}

/// A change the user queued is given its attempt by the foreground's own
/// drive, with no event arriving in its circle: the engine releases the
/// removal, it is recorded and sent in the same pass. A session that is not
/// known to be in the foreground, and a burst, leave it queued.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_queued_in_a_quiet_circle_is_given_its_attempt_by_a_foreground_drive() {
    let fx = a_change_left_queued(1, Asked::Removal).await;
    let plane = Plane::over(&fx.bob);
    for lifecycle in [Lifecycle::Launched, Lifecycle::Burst] {
        plane.enters(lifecycle);
        plane.drives().await;
        assert!(
            queued(&fx.bob, &fx.group) == 1 && fx.sent().is_empty() && fx.lists_the_others(),
            "{lifecycle:?}: drained the user's queue",
        );
    }

    plane.enters(Lifecycle::Foreground);
    plane.drives().await;
    assert_eq!(
        queued(&fx.bob, &fx.group),
        0,
        "the queued removal was left standing in the foreground",
    );
    let sent = fx.sent();
    assert!(
        !sent.is_empty() && sent.iter().all(|event| *event == sent[0]),
        "the released removal was not sent in the same pass, as one commit",
    );
    assert!(
        staged(&fx.bob, &fx.group).await.is_none() && !fx.lists_the_others(),
        "the removal the user asked for was not made",
    );
}

/// A commit the engine released from its queue is a pending commit like any
/// other: while no relay can be reached it stands, however long, a removal
/// and a change that removes nobody alike. The same bytes are then sent, and
/// an acknowledgement applies them.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_released_from_the_queue_is_never_undone_for_want_of_a_relay() {
    for asked in [Asked::Relays, Asked::Removal] {
        let fx = a_change_left_queued(1, asked).await;
        fx.relays_answer(Answer::Unreachable);
        let plane = Plane::in_front(&fx.bob);
        plane.drives().await;
        let released = staged(&fx.bob, &fx.group).await.expect("released");
        assert!(
            fx.relay.shut_out() + fx.spare.shut_out() > 0 && fx.sent().is_empty(),
            "{asked:?}: premise: released, and no relay reached",
        );
        for wait in [HOUR_MS, 25 * HOUR_MS, 48 * HOUR_MS] {
            plane.drives_after(&fx.bob, wait).await;
            assert!(
                staged(&fx.bob, &fx.group)
                    .await
                    .is_some_and(|commit| commit.message_id == released.message_id)
                    && records_of(&fx.bob, &fx.group).await.len() == 1
                    && told(&fx.bob, &fx.group).is_empty(),
                "{asked:?}: a commit released from the queue was undone for want of a relay",
            );
        }

        fx.relays_answer(Answer::Accepted);
        plane.drives_after(&fx.bob, 2 * HOUR_MS).await;
        let sent = fx.sent();
        assert!(
            !sent.is_empty()
                && sent
                    .iter()
                    .all(|event| event.id.as_bytes() == released.message_id.as_slice()),
            "{asked:?}: what was sent is not the commit that was released",
        );
        assert!(staged(&fx.bob, &fx.group).await.is_none() && queued(&fx.bob, &fx.group) == 0);
        assert_eq!(fx.lists_the_others(), asked == Asked::Relays);
    }
}

/// An event that arrives behind a queued change is itself answered with the
/// attempt, in the foreground: the peer's commit settles, the advance that
/// settles it releases the removal, and the removal is recorded and sent with
/// no drive having run.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_arriving_behind_a_queued_change_is_answered_with_its_attempt_in_the_foreground() {
    let fx = a_change_left_queued(1, Asked::Removal)
        .await
        .on_a_running_window();
    let next = fx.another_commit().await;
    let plane = Plane::in_front(&fx.bob);

    plane
        .takes_until(&fx.bob, &fx.group, &next, || {
            queued(&fx.bob, &fx.group) == 0
        })
        .await;
    assert!(
        staged(&fx.bob, &fx.group).await.is_none() && !fx.lists_the_others(),
        "an event arrived behind the queued removal and it was not made",
    );
    let sent = fx.sent();
    assert!(
        !sent.is_empty() && sent.iter().all(|event| *event == sent[0]),
        "the released removal is not one commit",
    );
    assert!(
        epoch(&fx.bob, &fx.group) == epoch(&fx.alice, &fx.group) + 1,
        "the peer's commit was not applied ahead of it",
    );
}

/// In a background burst an event that arrives behind a queued change does
/// not have the change made — a burst makes no commit — and is not held
/// behind it either: the peer's commit is applied, and the change waits,
/// queued, for a foreground. Nothing is left staged, recorded or sent, and
/// nothing is told.
///
/// The change here is a REMOVAL, and the member it names can still read: no
/// location is sealed for the circle while it waits. The foreground then
/// makes it, and here every relay refuses it unread. That is told as a
/// removal not made, durably and without naming anybody in a log, and from
/// then on nothing is sealed for the circle by any call, in any lifecycle,
/// with a live plane or without. It ends when the user has been shown what
/// happened, and the names kept for it — in the circle store, and nowhere
/// else — end with it.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_arriving_behind_a_queued_change_in_a_burst_is_applied_and_the_change_waits() {
    let fx = a_change_left_queued(1, Asked::Removal)
        .await
        .on_a_running_window();
    let next = fx.another_commit().await;
    let plane = Plane::over(&fx.bob);
    plane.enters(Lifecycle::Burst);
    let peers = epoch(&fx.alice, &fx.group);

    let lines = capture_haven_log(async {
        plane
            .takes_until(&fx.bob, &fx.group, &next, || {
                epoch(&fx.bob, &fx.group) == peers
            })
            .await;
        plane.drives().await;
    })
    .await;
    assert!(
        queued(&fx.bob, &fx.group) == 1
            && fx.lists_the_others()
            && nothing_is_left(&fx.bob, &fx.group).await
            && fx.sent().is_empty()
            && told(&fx.bob, &fx.group).is_empty(),
        "a burst made the queued change, dropped it, left something of it, or sent something",
    );
    assert_eq!(
        seal_held(&fx.bob, &fx.group, DriveMode::FinishOnly).await,
        Some(SendHeld::StoredInput),
        "a location was sealed from the background for the member a queued removal names",
    );

    // The foreground makes it, and every relay refuses it unread.
    let mut lines = lines;
    lines.extend(capture_haven_log(async { fx.set_aside(&plane).await }).await);
    fx.names_nobody(&lines);

    // A later foreground drive ends nothing, nor does a burst: the member
    // still reads. Nor the absence of any live plane, as in the process that
    // shares in the background on Android.
    plane.drives_after(&fx.bob, HOUR_MS).await;
    fx.assert_held_for(&fx.named()).await;
    plane.enters(Lifecycle::Burst);
    plane.drives_after(&fx.bob, HOUR_MS).await;
    fx.assert_held_for(&fx.named()).await;
    drop(plane);
    fx.assert_held_for(&fx.named()).await;
    assert!(fx.sent().is_empty(), "the removal was sent again unasked");

    // The user is shown what happened: the note ends, and with it the hold
    // and the names kept for it.
    let lines = capture_haven_log(async {
        let _ = seal_held(&fx.bob, &fx.group, DriveMode::FinishOnly).await;
        let shown = fx.bob.circle.change_notice(&fx.group);
        assert!(shown.notes.contains(&ChangeNote::QueuedRemovalDropped));
        let kept = fx.bob.circle.acknowledge_change_notice(&fx.group, &shown);
        assert!(kept.await.expect("the notice is answered"));
    })
    .await;
    let needles = fx.needles();
    let needles: Vec<&str> = needles.iter().map(String::as_str).collect();
    assert_no_needles(&haven_core_lines(&lines), &needles);
    fx.assert_let_go().await;
}

/// The same hold ends, by itself, when nobody the removal named is in the
/// circle any more: another admin removes the member, this device applies
/// that — in a burst — and its next background send is sealed. The user is
/// then told nothing more: what they asked for is so, and no removal has to
/// be asked for again.
#[tokio::test(flavor = "multi_thread")]
async fn the_hold_a_removal_set_aside_raised_ends_when_its_member_is_no_longer_listed() {
    let fx = a_change_left_queued(1, Asked::Removal)
        .await
        .on_a_running_window();
    let plane = Plane::over(&fx.bob);
    fx.set_aside(&plane).await;
    plane.enters(Lifecycle::Burst);

    let removal = fx.alice_removes(&fx.others[0]).await;
    plane
        .takes_until(&fx.bob, &fx.group, &removal, || !fx.lists_the_others())
        .await;
    fx.assert_let_go().await;
}

/// A removal that named two members holds while either is still listed: the
/// one who has left stops holding, and the other goes on holding the circle's
/// sends until they are gone too.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_that_named_two_holds_until_both_are_gone() {
    let fx = a_change_left_queued(2, Asked::Removal)
        .await
        .on_a_running_window();
    let plane = Plane::over(&fx.bob);
    fx.set_aside(&plane).await;
    plane.enters(Lifecycle::Burst);

    for (gone, stays) in [(0, Some(1)), (1, None)] {
        let member = &fx.others[gone];
        let removal = fx.alice_removes(member).await;
        plane
            .takes_until(&fx.bob, &fx.group, &removal, || {
                !roster(&fx.bob, &fx.group).contains(&member.pubkey_hex())
            })
            .await;
        match stays {
            Some(stays) => {
                let stays = fx.others[stays].pubkey_hex();
                assert!(
                    roster(&fx.bob, &fx.group).contains(&stays),
                    "premise: the other member is still listed",
                );
                fx.assert_held_for(&[stays]).await;
            }
            None => fx.assert_let_go().await,
        }
    }
}

/// A member this device's own UNAPPLIED removal names is still in the circle:
/// a commit that every relay then refuses is undone. The hold stands through
/// both, and nobody it named is forgotten.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_staged_and_not_applied_ends_no_hold_and_forgets_nobody() {
    let fx = a_change_left_queued(1, Asked::Removal).await;
    let plane = Plane::over(&fx.bob);
    fx.set_aside(&plane).await;

    // The admin asks again from the foreground, and no relay can be reached.
    fx.relays_answer(Answer::Unreachable);
    let again = fx
        .bob
        .circle
        .remove_members_driven(&fx.group, &fx.named())
        .await
        .expect("the removal is asked for again");
    assert!(
        again.status == EvolutionStatus::Unresolved
            && staged(&fx.bob, &fx.group).await.is_some()
            && fx.sent().is_empty(),
        "premise: the removal is staged, and no relay has it",
    );
    plane.enters(Lifecycle::Burst);
    for mode in [DriveMode::FinishOnly, DriveMode::Full] {
        assert_eq!(
            seal_held(&fx.bob, &fx.group, mode).await,
            Some(SendHeld::AwaitingRelays),
        );
    }
    assert!(
        held(&fx.bob) == fx.named()
            && told(&fx.bob, &fx.group).contains(&ChangeNote::QueuedRemovalDropped),
        "a member a staged, unapplied removal names was forgotten: the hold would not come \
         back if the removal were undone",
    );

    // Every relay then refuses it: undone, and the member is still there.
    fx.relays_answer(Answer::AuthRequired);
    plane.enters(Lifecycle::Foreground);
    plane.drives_after(&fx.bob, HOUR_MS).await;
    assert!(
        !fx.sent().is_empty() && nothing_is_left(&fx.bob, &fx.group).await && fx.lists_the_others(),
        "premise: every relay's refusal undid the removal",
    );
    fx.relays_answer(Answer::Accepted);
    plane.enters(Lifecycle::Burst);
    fx.assert_held_for(&fx.named()).await;
}

/// The same when a peer's location is waiting behind that commit as well.
/// Neither hides the other from a burst: the commit is applied, and the
/// location sealed at the epoch it leads to is read, with the change still
/// queued and nothing of it made.
#[tokio::test(flavor = "multi_thread")]
async fn a_location_waiting_behind_a_held_commit_does_not_hide_the_reservation_from_a_burst() {
    let fx = a_change_left_queued(1, Asked::Removal).await;
    let next = fx.another_commit().await;
    let behind = sealed_by(&fx.alice, &fx.group, 7.125).await;
    let before = epoch(&fx.bob, &fx.group);
    // Taken in with the window held open: the commit is a candidate, and the
    // location sealed at the epoch it leads to waits behind it.
    for event in [&next, &behind] {
        let handed = fx.bob.circle.ingest_for_test(event).await;
        assert!(handed.expect("the event is ingested").is_empty());
    }
    assert!(
        epoch(&fx.bob, &fx.group) == before && queued(&fx.bob, &fx.group) == 1,
        "premise: both wait, behind a change that is still queued",
    );
    let fx = fx.on_a_running_window();

    let mut plane = Plane::over(&fx.bob);
    plane.enters(Lifecycle::Burst);
    let later = sealed_by(&fx.alice, &fx.group, 8.125).await;
    fx.forget();
    let peers = epoch(&fx.alice, &fx.group);
    // Heard on the bus: fixes dated in one second share the last-known row.
    let heard = Mutex::new((plane.bus.resubscribe(), 0));
    plane
        .takes_until(&fx.bob, &fx.group, &later, || {
            let mut heard = heard.lock().expect("no test panicked with it");
            while let Ok(event) = heard.0.try_recv() {
                heard.1 += usize::from(matches!(event, LiveSyncEvent::Location { .. }));
            }
            epoch(&fx.bob, &fx.group) == peers && heard.1 >= 2
        })
        .await;
    plane.drives().await;
    let carried = plane.locations();
    assert!(
        fixes_of(&carried, &fx.alice, 7.125) == 1 && fixes_of(&carried, &fx.alice, 8.125) == 1,
        "what waited behind the commit was not delivered once it was applied",
    );
    assert!(
        queued(&fx.bob, &fx.group) == 1
            && nothing_is_left(&fx.bob, &fx.group).await
            && fx.sent().is_empty(),
        "a burst made the queued change, or dropped it",
    );
}

// ── The re-staging wait ──────────────────────────────────────────────────────

/// The wait a refused eviction earned holds on every hold of the claimed
/// plane that can stage it again. After every relay's refusal undid the
/// eviction, the engine arms it again; inside the wait neither the plane's
/// receive nor a drive makes it: nothing left staged, nothing recorded, no
/// relay called. When the wait is over the next drive makes it.
///
/// The price, said where it is paid: while the wait runs this device shares
/// nothing to that circle.
#[tokio::test(flavor = "multi_thread")]
async fn an_eviction_every_relay_refused_is_not_staged_again_inside_its_wait() {
    let relay = Relay::start(Answer::AuthRequired).await;
    let (fx, plane, leave) = a_departure_due(&[&relay]).await;
    let (admin, witness) = (fx.admin(), &fx.members[2]);
    let leaver = fx.members[1].pubkey_hex();
    plane.drives().await;
    assert_eq!(relay.changes().len(), 1, "premise: sent once and refused");
    assert!(
        nothing_is_left(admin, &fx.group).await && roster(admin, &fx.group).contains(&leaver),
        "premise: every relay's refusal undid the eviction",
    );
    relay.answers(Answer::Accepted);

    let id = ngid(admin, &fx.group);
    for latitude in [7.5, 8.5] {
        let owed = eviction_due_in(admin, &fx.group).await.expect("armed");
        admin.clocks.step_the_window(Duration::from_millis(owed));
        let location = sealed_by(witness, &fx.group, latitude).await;
        assert_eq!(
            plane.processor.process_group_event(&location, &id).await,
            GroupProcessOutcome::Applied,
            "premise: the claimed plane took the receive in",
        );
        plane.drives_after(admin, 15 * SECOND_MS).await;
        assert!(
            nothing_is_left(admin, &fx.group).await && relay.changes().is_empty(),
            "a receive or a drive inside the wait staged, recorded or sent the eviction",
        );
        assert_eq!(
            seal_held(admin, &fx.group, DriveMode::Full).await,
            Some(SendHeld::DepartureDue),
            "a location was sealed for a member who left",
        );
    }

    // The wait is over.
    plane.drives_after(admin, 90 * SECOND_MS).await;
    let sent = relay.changes();
    assert!(
        sent.len() == 1 && !roster(admin, &fx.group).contains(&leaver),
        "the eviction was held past its wait",
    );
    assert_the_eviction_removed(&fx, &leave, &sent[0]).await;
}

// ── A commit a hold could neither record nor roll back ───────────────────────

/// `member`'s MLS store on a raw connection, to make one of its writes fail.
fn raw_store(member: &CircleMember) -> rusqlite::Connection {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
}

/// Makes, or ends making, every rollback of an eviction fail with nothing
/// rewound: the engine empties the proposals an eviction was staged from in
/// the transaction that undoes it, and that delete aborts.
fn undoing_an_eviction_fails(member: &CircleMember, fails: bool) {
    let sql = if fails {
        "CREATE TRIGGER test_proposals_stay BEFORE DELETE ON openmls_values
         WHEN hex(OLD.label) = hex('ProposalQueueRefs')
         BEGIN SELECT RAISE(ABORT, 'injected write fault'); END;"
    } else {
        "DROP TRIGGER test_proposals_stay;"
    };
    raw_store(member)
        .execute_batch(sql)
        .expect("the fault is set");
}

/// Makes, or ends making, every write of `member`'s of `what` fail.
fn fails_to_write(member: &CircleMember, what: EngineWrite, fails: bool) {
    let (db, key) = mls_db(member.dir.path());
    set_engine_write_fault_for_test(&db, &key, what, fails).expect("the fault is set");
}

/// What of `fx` no log line may hold, with `more`.
fn needles_of(fx: &CircleFixture, relays: &[&Relay], more: &[&Event]) -> Vec<String> {
    let mut needles: Vec<String> = fx.members.iter().map(CircleMember::pubkey_hex).collect();
    needles.extend([
        hex::encode(fx.group.as_slice()),
        hex::encode(ngid(fx.admin(), &fx.group)),
    ]);
    needles.extend(
        relays
            .iter()
            .map(|relay| relay.way.trim_start_matches("ws://").to_owned()),
    );
    needles.extend(more.iter().map(|event| event.id.to_hex()));
    needles
}

fn says_nobody(lines: &[LogLine], needles: &[String]) {
    let needles: Vec<&str> = needles.iter().map(String::as_str).collect();
    assert_no_needles(&haven_core_lines(lines), &needles);
}

/// A circle whose admin's engine staged the eviction of a member who left and
/// could neither record it nor undo it.
async fn an_eviction_neither_recorded_nor_undone(relay: &Relay) -> (CircleFixture, Plane, Event) {
    let (fx, plane, leave) = a_departure_due(&[relay]).await;
    let admin = fx.admin();
    fails_to_write(admin, EngineWrite::FanoutPut, true);
    undoing_an_eviction_fails(admin, true);
    plane.drives().await;
    fails_to_write(admin, EngineWrite::FanoutPut, false);
    assert!(
        records_of(admin, &fx.group).await.is_empty() && relay.changes().is_empty(),
        "a commit with no record was sent",
    );
    assert!(
        !roster(admin, &fx.group).contains(&fx.members[1].pubkey_hex()),
        "premise: staged, with no record, and its rollback refused",
    );
    (fx, plane, leave)
}

/// An eviction the live plane staged whose record could not be written and
/// whose rollback failed too is owed to NOBODY: nothing sends a commit without
/// a record (Security Rule 13.1), so no relay is handed it however often the
/// plane drives.
#[tokio::test(flavor = "multi_thread")]
async fn an_eviction_neither_recorded_nor_undone_is_owed_to_nobody() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, plane, _leave) = an_eviction_neither_recorded_nor_undone(&relay).await;
    let admin = fx.admin();
    for _ in 0..2 {
        plane.drives_after(admin, HOUR_MS).await;
        assert!(
            relay.changes().is_empty() && records_of(admin, &fx.group).await.is_empty(),
            "a commit with no record was published",
        );
    }
}

/// The eviction the other remaining member of `fx` makes of `leave`.
async fn the_peers_eviction(fx: &CircleFixture, leave: &Event, relay: &Relay) -> Event {
    let stayer = &fx.members[2];
    make_a_departure_due(stayer, &fx.group, leave).await;
    Plane::in_front(stayer).drives().await;
    let [theirs] = <[Event; 1]>::try_from(relay.changes())
        .unwrap_or_else(|_| panic!("premise: the peer makes its eviction once"));
    assert!(nothing_is_left(stayer, &fx.group).await, "premise: applied");
    theirs
}

/// The admin of `fx` takes `theirs` in through `plane` and stands where the
/// peer does: on one epoch, sharing again, with nothing of its own sent.
async fn is_healed_by(fx: &CircleFixture, plane: &Plane, theirs: &Event, relay: &Relay) {
    let (admin, stayer) = (fx.admin(), &fx.members[2]);
    plane
        .takes_until(admin, &fx.group, theirs, || {
            epoch(admin, &fx.group) == epoch(stayer, &fx.group)
        })
        .await;
    assert!(
        !roster(admin, &fx.group).contains(&fx.members[1].pubkey_hex())
            && relay.changes().is_empty(),
        "the member who left is still there, or a second eviction was sent",
    );
    assert_eq!(
        seal_held(admin, &fx.group, DriveMode::FinishOnly).await,
        None,
        "the peer's eviction did not heal the circle",
    );
    let after = sealed_by(admin, &fx.group, 9.5).await;
    assert!(
        !reads(&fx.members[1], &after).await && reads(stayer, &after).await,
        "the circle does not read as its two remaining members' alone",
    );
}

/// A rollback that errors AFTER its rewind landed is read from the state,
/// not from the call: the commit is gone, so nothing is kept as "still
/// staged", nothing is left to send, and its circle is not told a change
/// could not be recorded. What the failed call had not taken in yet is not
/// lost: a later hold does.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_that_errors_after_its_rewind_landed_is_read_as_rolled_back() {
    let relay = Relay::start(Answer::Unreachable).await;
    let (fx, mut plane, leave) = a_departure_due(&[&relay]).await;
    let (admin, witness) = (fx.admin(), &fx.members[2]);
    relay.answers(Answer::Unreachable);
    plane.drives().await;
    assert!(
        staged(admin, &fx.group).await.is_some() && relay.taken().is_empty(),
        "premise: recorded, and no relay was sent it",
    );
    let waiting = sealed_by(witness, &fx.group, LATITUDE).await;
    let id = ngid(admin, &fx.group);
    assert_eq!(
        plane.processor.process_group_event(&waiting, &id).await,
        GroupProcessOutcome::Buffered,
        "premise: held unread behind the pending commit",
    );
    let _ = plane.locations();

    // Every relay refuses it, and the replay that follows the rewind fails.
    relay.answers(Answer::AuthRequired);
    let (db, key) = mls_db(admin.dir.path());
    set_new_stored_message_fault_for_test(&db, &key, true).expect("arm");
    let lines = capture_haven_log(Box::pin(plane.drives_after(admin, HOUR_MS))).await;
    set_new_stored_message_fault_for_test(&db, &key, false).expect("disarm");
    assert_eq!(relay.changes().len(), 1, "premise: sent once and refused");
    assert!(
        fixes_of(&plane.locations(), witness, LATITUDE) == 0
            && !stored_fix(admin, &fx.group, witness, LATITUDE),
        "premise: the replay failed",
    );
    assert!(
        !haven_core_lines(&lines).is_empty(),
        "premise: the capture is not vacuous",
    );
    says_nobody(&lines, &needles_of(&fx, &[&relay], &[&waiting, &leave]));

    assert!(
        staged(admin, &fx.group).await.is_none()
            && !records_of(admin, &fx.group).await.iter().any(is_pending)
            && roster(admin, &fx.group).contains(&fx.members[1].pubkey_hex()),
        "a commit that was rolled back was kept as staged, or as one to send",
    );
    plane.drives_after(admin, SECOND_MS).await;
    assert!(
        stored_fix(admin, &fx.group, witness, LATITUDE)
            && fixes_of(&plane.locations(), witness, LATITUDE) == 1,
        "what waited behind the commit was lost with the call that failed",
    );
    assert_eq!(
        seal_held(admin, &fx.group, DriveMode::FinishOnly).await,
        Some(SendHeld::DepartureDue),
        "a commit that was rolled back was said to be staged with no record",
    );
}

// ── A proposal no record could be written for ────────────────────────────────

/// The engine proposes this device's leave again when its circle's epoch
/// moves. A proposal leaves the device under a record or not at all: when its
/// record cannot be written, nothing of it is sent, by the ingest, by any
/// later drive or by a background burst, and the circle goes on being left —
/// nothing is sealed for it. The leave is proposed again when the epoch next
/// moves, once and for the epoch the circle then stands at: a proposal for an
/// epoch that has passed is never what is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_leave_proposed_again_with_no_record_never_leaves_and_is_proposed_at_the_next_epoch() {
    let (relay, spare) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let members = vec![
        CircleMember::new(),
        CircleMember::running(),
        CircleMember::new(),
    ];
    let fx = circle_of(members, &[&relay]).await;
    let (admin, leaver) = (fx.admin(), &fx.members[1]);
    let asked = leaver
        .circle
        .leave_circle_driven(&fx.group, now_ms(leaver))
        .await
        .expect("the member asks to leave");
    assert_eq!(asked.status, LeaveStatus::Proposed, "premise");
    let superseded = the_commit([&relay, &spare]);
    // The admin commits without having seen that proposal, which supersedes
    // it: the leaver's engine proposes the leave again for the new epoch.
    moves(admin, &fx.group, &[&relay, &spare]).await;
    let moved = the_commit([&relay, &spare]);

    let plane = Plane::in_front(leaver);
    fails_to_write(leaver, EngineWrite::FanoutPut, true);
    plane
        .takes_until(leaver, &fx.group, &moved, || {
            epoch(leaver, &fx.group) == epoch(admin, &fx.group)
        })
        .await;
    plane.drives().await;
    fails_to_write(leaver, EngineWrite::FanoutPut, false);
    let sent = || {
        let mut sent = relay.changes();
        sent.extend(spare.changes());
        sent.retain(|event| *event != superseded);
        sent
    };
    for lifecycle in [Lifecycle::Foreground, Lifecycle::Burst] {
        plane.enters(lifecycle);
        plane.drives_after(leaver, MINUTE_MS).await;
        assert!(
            sent().is_empty() && records_of(leaver, &fx.group).await.is_empty(),
            "{lifecycle:?}: a proposal with no record left the device",
        );
        assert_eq!(
            seal_held(leaver, &fx.group, DriveMode::Full).await,
            Some(SendHeld::Leaving),
            "{lifecycle:?}: a location was sealed for a circle being left",
        );
    }

    plane.enters(Lifecycle::Foreground);
    moves(admin, &fx.group, &[&relay]).await;
    let moved = the_commit([&relay, &spare]);
    plane
        .takes_until(leaver, &fx.group, &moved, || {
            epoch(leaver, &fx.group) == epoch(admin, &fx.group)
        })
        .await;
    let mut proposed = sent();
    proposed.retain(|event| *event != moved);
    assert!(
        !proposed.is_empty() && proposed.iter().all(|event| *event == proposed[0]),
        "the leave was not proposed once at the next epoch",
    );
    // It is the leave itself: the admin's engine makes the eviction from it.
    assert_eq!(eviction_due_in(admin, &fx.group).await, None, "premise");
    let _ = admin.circle.ingest_for_test(&proposed[0]).await;
    assert!(
        eviction_due_in(admin, &fx.group).await.is_some(),
        "what was proposed is not a leave the circle can commit",
    );

    plane.drives_after(leaver, MINUTE_MS).await;
    assert!(
        sent().iter().all(|event| *event == proposed[0]),
        "a leave already proposed was proposed again",
    );
}

// ── The engine's own refusal ─────────────────────────────────────────────────

/// A three-member circle on `relay` whose admin's engine is held: a record
/// its open must retire first cannot be deleted, until
/// [`EngineWrite::FanoutDelete`] is let succeed again.
async fn a_held_engine(relay: &Relay) -> CircleFixture {
    let mut fx = circle_on(3, &[relay]).await;
    // A location's send ends with its process, its record left behind: the
    // next open takes that record out first.
    let (reached, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
    let (_never, silent) = watch::channel(false);
    relay.behind.on_publish(move |_| {
        let _ = reached.send(());
        Verdict::HoldThen(silent.clone(), Box::new(Verdict::HangUp))
    });
    let left = {
        let at = LocationMessage::new(1.5, 2.5);
        let admin = fx.admin();
        let mut call = Box::pin(admin.circle.seal_location_driven(
            &fx.group,
            &at,
            DriveMode::Full,
            0,
        ));
        tokio::select! {
            biased;
            _ = &mut call => panic!("premise: the send ended unanswered"),
            reached = arrivals.recv() => reached.expect("the relay runs"),
        }
        stored_records(admin)
    };
    relay.answers(Answer::Accepted);
    let admin = fx.members.remove(0);
    assert!(
        left.len() == 1 && left[0].application_message().is_some(),
        "premise: the location's record",
    );
    // A call that is only dropped takes its record with it; a kill does not.
    beside(&admin)
        .put_outbound_fanout(&left[0])
        .expect("the record is put back");
    fails_to_write(&admin, EngineWrite::FanoutDelete, true);
    let admin = admin.reopen();
    assert!(
        admin.host().session_held().is_some(),
        "premise: the engine is held",
    );
    fx.members.insert(0, admin);
    fx
}

/// An event arrives on the live plane while the engine is held: what the open
/// does over the store could not be finished, and no engine call is made
/// until it is. Nothing about the event was decided, so it is not reported
/// as one the engine could not take, nothing is published or failed for it,
/// and what is logged names nothing: it is held, and the same event is
/// applied once the engine is handed over again.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_arriving_while_the_engine_is_held_is_held_and_applied_once_it_is_not() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = a_held_engine(&relay).await;
    let admin = fx.admin();

    let mut plane = Plane::in_front(admin);
    let id = ngid(&fx.members[2], &fx.group);
    let inbound = sealed_by(&fx.members[2], &fx.group, LATITUDE).await;
    let _ = relay.taken();
    let lines = capture_haven_log(Box::pin(async {
        assert_eq!(
            plane.processor.process_group_event(&inbound, &id).await,
            GroupProcessOutcome::Held,
        );
        plane.drives().await;
    }))
    .await;
    assert!(
        plane.bus.try_recv().is_err(),
        "an event the engine was never asked about was reported on the bus",
    );
    assert!(
        relay.taken().is_empty(),
        "something was sent while the engine was held",
    );

    fails_to_write(admin, EngineWrite::FanoutDelete, false);
    assert!(
        !haven_core_lines(&lines).is_empty(),
        "premise: the capture is not vacuous",
    );
    says_nobody(&lines, &needles_of(&fx, &[&relay], &[&inbound]));
    assert_eq!(
        plane.processor.process_group_event(&inbound, &id).await,
        GroupProcessOutcome::Applied,
        "the held event was not applied once the engine could be called",
    );
    let seen = plane.locations();
    assert!(
        seen.len() == 1 && fixes_of(&seen, &fx.members[2], LATITUDE) == 1,
        "the held location did not reach the bus once it was applied",
    );
}

/// `event` as its sender would have sent it a minute earlier: the same
/// ciphertext and tags under a fresh key.
fn a_minute_earlier(event: &Event) -> Event {
    EventBuilder::new(event.kind, event.content.clone())
        .tags(event.tags.clone())
        .custom_created_at(event.created_at - 60)
        .finalize(&Keys::generate())
        .expect("a locally built event signs")
}

/// An event the held engine was never asked about is not recorded as seen
/// (Security Rule 12): the end of its REQ's stored events moves the circle's
/// cursor no further than that event, so the next REQ asks for it again, and
/// the copy that brings is applied. With nothing held back, that REQ's end
/// then moves the cursor on.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_that_met_a_held_engine_holds_its_circles_cursor_until_it_is_fetched_again() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = a_held_engine(&relay).await;
    let admin = fx.admin();
    let plane = Plane::in_front(admin);
    let id = ngid(admin, &fx.group);
    let circle = hex::encode(id);
    let stream = group_cursor_stream(&circle);
    let cursor_secs = || {
        admin
            .circle
            .read_sync_cursor(&stream)
            .expect("the cursor is read")
            .map(|ms| ms / 1_000)
    };
    let inbound = a_minute_earlier(&sealed_by(&fx.members[2], &fx.group, LATITUDE).await);
    let sent = i64::try_from(inbound.created_at.as_secs()).expect("a date");
    let opened = haven_core::util::unix_now_secs();
    assert!(sent < opened, "premise: sent before the REQ was opened");

    plane.processor.note_subscription_opened(&circle, opened);
    assert_eq!(
        plane.processor.process_group_event(&inbound, &id).await,
        GroupProcessOutcome::Held,
        "premise: the engine is held",
    );
    assert!(plane.processor.note_end_of_stored_events(&circle));
    assert!(
        cursor_secs() == Some(sent),
        "the cursor passed an event the engine was never asked about",
    );

    fails_to_write(admin, EngineWrite::FanoutDelete, false);
    plane.processor.note_subscription_opened(&circle, opened);
    let refetched = plane.processor.process_group_event(&inbound, &id).await;
    assert_eq!(
        refetched,
        GroupProcessOutcome::Applied,
        "the event fetched again was not applied",
    );
    assert!(plane.processor.note_end_of_stored_events(&circle));
    assert!(
        cursor_secs() == Some(opened),
        "the cursor still waits for an event that has been applied",
    );
}

// ── Every path that can meet a circle holding a pending record ──────────────
//
// A circle can hold a recorded commit a relay may hold, and each path that
// can meet one is run here against it. None may roll it back, apply it with
// no acknowledgement, or stage another beside it; one that may not begin a
// send may still send its relay the same bytes again when it is due.

/// The sweep every background wake runs, allowed no first send, over a circle
/// awaiting its relay: it fetches, the engine holds what it fetched behind
/// the pending commit, and the sweep resolves nothing and stages nothing. A
/// relay that is not due is not called; one that is is sent the same bytes.
#[tokio::test(flavor = "multi_thread")]
async fn the_legacy_sweep_leaves_a_recorded_commit_as_it_found_it() {
    let relay = Relay::start(Answer::Silent).await;
    let owed = an_eviction_awaiting(&[&relay]).await;
    let (admin, group) = (owed.admin(), &owed.fx.group);
    relay.behind.serve_kept();
    let waiting = sealed_by(&owed.fx.members[2], group, LATITUDE).await;
    assert!(
        relay.behind.published().contains(&waiting),
        "premise: a peer's location is on the relay",
    );
    let before = records_of(admin, group).await;
    let _ = relay.taken();
    let relay_mgr = RelayManager::new();

    for (wait, calls) in [(0, 0), (HOUR_MS, 1)] {
        admin.clocks.advance(Duration::from_millis(wait));
        let sends = BackgroundSends::receive_only(0);
        let out = run_catchup_in_background(&admin.circle, &relay_mgr, 60, sends).await;
        assert!(
            out.circles_swept == 1 && !out.deadline_hit && out.relay_errors == 0,
            "premise: the circle was swept",
        );
        assert!(
            state_of(admin, &waiting) == Some(MessageState::Retryable)
                && !stored_fix(admin, group, &owed.fx.members[2], LATITUDE),
            "premise: fetched, and held unread behind the pending commit",
        );
        let sent = relay.taken();
        assert!(
            sent.len() == calls && sent.iter().all(|event| *event == owed.eviction),
            "the sweep sent something but the same bytes to a relay that was due",
        );
        assert!(
            owed.stands().await && told(admin, group).is_empty(),
            "the sweep resolved or replaced a commit no relay has acknowledged",
        );
        if calls == 0 {
            assert!(
                records_of(admin, group).await == before,
                "the sweep changed a record nothing was due for",
            );
        }
    }
}

/// A background burst of the live plane over a circle awaiting its relay.
/// What the burst ingests is held unread behind the pending commit, and
/// nothing is staged again; a drive asked for in the burst before the relay
/// is due makes no call, and one asked for when it is due sends that relay
/// the same bytes once and — unanswered again — resolves nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_burst_leaves_a_recorded_commit_as_it_found_it() {
    let relay = Relay::start(Answer::Silent).await;
    let owed = an_eviction_awaiting(&[&relay]).await;
    let (admin, group) = (owed.admin(), &owed.fx.group);
    let before = records_of(admin, group).await;

    owed.plane.enters(Lifecycle::Burst);
    let waiting = sealed_by(&owed.fx.members[2], group, LATITUDE).await;
    let id = ngid(admin, group);
    assert_eq!(
        owed.plane
            .processor
            .process_group_event(&waiting, &id)
            .await,
        GroupProcessOutcome::Buffered,
    );
    assert!(
        relay.changes().is_empty(),
        "a burst that took an event in called for its record",
    );
    owed.plane.drives().await;
    assert!(
        relay.taken().is_empty() && records_of(admin, group).await == before && owed.stands().await,
        "a burst changed a record, or called for it, before its relay was due",
    );

    owed.plane.drives_after(admin, HOUR_MS).await;
    assert!(
        relay.taken() == [owed.eviction.clone()],
        "a burst did not send the relay that was due the same bytes once",
    );
    assert!(
        owed.stands().await && told(admin, group).is_empty(),
        "a burst resolved or replaced a commit no relay has acknowledged",
    );
}

/// What a location send does for a circle awaiting its relay — the question a
/// background publish tick asks every couple of minutes while the app is not
/// `resumed`. Each attempt is answered with the typed deferral, awaiting
/// relays. Nothing is sealed or queued, so nothing stale is banked; the
/// record is untouched; no relay is called; and what is logged names nothing.
/// The circle does not share until a drive resolves its record: then the next
/// send is sealed.
#[tokio::test(flavor = "multi_thread")]
async fn a_location_send_for_a_circle_awaiting_its_relay_is_deferred_typed_and_touches_nothing() {
    let relay = Relay::start(Answer::Silent).await;
    let owed = an_eviction_awaiting(&[&relay]).await;
    let (admin, group) = (owed.admin(), &owed.fx.group);
    let before = records_of(admin, group).await;
    owed.plane.enters(Lifecycle::Burst);

    let lines = capture_haven_log(Box::pin(async {
        for mode in [
            DriveMode::FinishOnly,
            DriveMode::FinishOnly,
            DriveMode::Full,
        ] {
            assert_eq!(
                seal_held(admin, group, mode).await,
                Some(SendHeld::AwaitingRelays),
                "{mode:?}: a send for a circle awaiting its relay was not the typed deferral",
            );
        }
    }))
    .await;
    assert!(
        relay.taken().is_empty() && records_of(admin, group).await == before,
        "a location send called a relay, or changed the record",
    );
    assert!(owed.stands().await);
    assert_eq!(
        queued(admin, group),
        0,
        "the deferred fix was left queued, to be sealed stale later",
    );
    says_nobody(&lines, &needles_of(&owed.fx, &[&relay], &[&owed.eviction]));

    relay.answers(Answer::Accepted);
    owed.plane.drives_after(admin, HOUR_MS).await;
    assert!(owed.is_applied().await, "premise: acknowledged");
    assert_eq!(seal_held(admin, group, DriveMode::FinishOnly).await, None);
}

// ── The foreground ends without notice ───────────────────────────────────────

/// A second circle of `admin`'s own, alone in it, on `relay`.
async fn solo_circle(admin: &CircleMember, relay: &Relay) -> GroupId {
    admin
        .circle
        .create_circle(
            &admin.keys,
            Vec::new(),
            &CircleConfig::new("Solo").with_relays(vec![relay.way.clone()]),
        )
        .await
        .expect("the circle is created")
        .circle
        .mls_group_id
}

/// The foreground ends while a drive's call is on its way. The call is not
/// cut and nothing is rolled back because of the transition: the pause that
/// follows waits for the pass on the same count it waits on for any publish,
/// and the pass takes no further relay — a second record that was due is not
/// begun, and nothing is stored for it. The answer that was on its way is
/// recorded as what it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_drive_under_way_when_the_foreground_ends_is_waited_for_and_begins_no_further_call() {
    let (one, two) = (
        Relay::start(Answer::Unreachable).await,
        Relay::start(Answer::Accepted).await,
    );
    let (fx, plane, _leave) = a_departure_due(&[&one]).await;
    let admin = fx.admin();
    // A second circle of the admin's, with a commit of its own.
    let solo = solo_circle(admin, &two).await;
    one.answers(Answer::Unreachable);
    two.answers(Answer::Unreachable);
    plane.drives().await;
    let ways = [one.way.clone(), two.way.clone()];
    let moved = admin.circle.update_circle_relays_driven(&solo, &ways).await;
    assert!(moved.is_ok_and(|moved| moved.status == EvolutionStatus::Unresolved));
    let _ = (one.taken(), two.taken());
    let circles = [&fx.group, &solo];
    let mut before = Vec::new();
    for circle in circles {
        let record = <[OutboundFanout; 1]>::try_from(records_of(admin, circle).await);
        before.extend(record.unwrap_or_else(|_| panic!("premise: a record for each circle")));
    }

    let (mut first, mut second) = (
        Unanswered::on(&one, || Verdict::HangUp),
        Unanswered::on(&two, || Verdict::HangUp),
    );
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let mut pass = Box::pin(plane.drives());
    // Whichever circle the pass takes first.
    let on_its_way = tokio::select! {
        biased;
        () = &mut pass => panic!("the drive finished while its call was unanswered"),
        sent = first.arrivals.recv() => sent,
        sent = second.arrivals.recv() => sent,
    }
    .expect("the relays run");
    assert!(plane.processor.in_flight_publishes() > 0);

    // The app goes to the background: a pause begins.
    plane.processor.for_test().leave_foreground();
    let mut drained = Box::pin(plane.processor.wait_publishes_drained());
    assert!(
        futures::poll!(&mut drained).is_pending(),
        "a pause did not wait for the drive under way",
    );

    // The relay never answers this call; the pass ends at its own pace.
    first.answers();
    second.answers();
    tokio::join!(pass, drained);

    let sent: Vec<Event> = one.changes().into_iter().chain(two.changes()).collect();
    assert!(
        sent == [on_its_way.clone()],
        "a pass that outlived the foreground began another call",
    );
    for (circle, before) in circles.into_iter().zip(before) {
        let after = records_of(admin, circle).await;
        assert!(
            after.len() == 1
                && is_pending(&after[0])
                && after[0].message_id() == before.message_id()
                && staged(admin, circle).await.is_some(),
            "a commit was rolled back or applied with no answer",
        );
        if is_of(&before, &on_its_way) {
            assert!(after[0].possible_exposure(), "the call was not kept");
        } else {
            assert!(
                after[0] == before,
                "a record that was not begun before the foreground ended has an attempt stored",
            );
        }
    }
}

/// A session stopped while a drive's call is on its way: the call is given
/// up at once rather than waited out, and recorded as what it is — an attempt
/// that never returned, possibly exposed. Nothing is rolled back, and the
/// next process sends the same bytes.
#[tokio::test(flavor = "multi_thread")]
async fn a_drive_under_way_at_a_stop_gives_its_relay_up_and_keeps_the_attempt_as_possibly_exposed()
{
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, plane, _leave) = a_departure_due(&[&relay]).await;
    drop(plane);
    let (admin, _others, group) = split(fx);
    let (halt, halted) = watch::channel(false);
    let mut plane = Plane::over(&admin);
    plane.processor.set_halt_signal(halted);
    plane.enters(Lifecycle::Foreground);

    // The relay never answers, and the test never has it do so.
    let mut held = Unanswered::on(&relay, || Verdict::HangUp);
    let mut pass = Box::pin(plane.drives());
    let eviction = held.reached_by(&mut pass).await;
    // The stop: the foreground ends and the session's cancel is raised.
    plane.processor.for_test().leave_foreground();
    halt.send_replace(true);
    within("the pass of a stopped session", pass).await;

    let record = records_of(&admin, &group).await;
    assert!(
        record.len() == 1
            && record[0].target_statuses() == [FanoutTargetStatus::PossiblyExposed]
            && record[0].target_attempt_count(0) == 1
            && awaits(&admin, &group, &eviction).await,
        "a call given up at a stop was not kept as possibly exposed",
    );
    assert!(relay.taken() == [eviction.clone()], "it was called again");

    drop(plane);
    let admin = admin.reopen();
    relay.answers(Answer::Accepted);
    Plane::in_front(&admin).drives_after(&admin, HOUR_MS).await;
    assert!(
        relay.taken() == [eviction] && nothing_is_left(&admin, &group).await,
        "the next process did not finish it with the same bytes",
    );
}

// ── Kills, at each durable write of the live plane ───────────────────────────

/// A kill after the record was written and before any relay was reached: the
/// next process finds the commit restored under its record. The first
/// foreground drive sends the same bytes, and the relay's acknowledgement
/// applies it. A session that has only been started begins nothing: it undoes
/// the commit no relay was ever sent, with the departure still owed, and the
/// foreground makes the eviction.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_after_staging_an_owed_removal_publishes_it_from_the_next_foreground_drive() {
    for started_first in [false, true] {
        let relay = Relay::start(Answer::Unreachable).await;
        let (mut fx, plane, leave) = a_departure_due(&[&relay]).await;
        relay.answers(Answer::Unreachable);
        plane.drives().await;
        let before = staged(fx.admin(), &fx.group).await.expect("staged");
        assert!(
            records_of(fx.admin(), &fx.group).await.len() == 1 && relay.taken().is_empty(),
            "premise: recorded, and never sent",
        );
        drop(plane);
        let admin = fx.members.remove(0).reopen();
        fx.members.insert(0, admin);
        let admin = fx.admin();
        let leaver = fx.members[1].pubkey_hex();

        let records = records_of(admin, &fx.group).await;
        assert!(
            records.len() == 1
                && is_pending(&records[0])
                && records[0].message_id() == &before.message_id
                && staged(admin, &fx.group)
                    .await
                    .is_some_and(|found| found.message_id == before.message_id),
            "the commit was not restored under its record",
        );
        relay.answers(Answer::Accepted);
        let plane = Plane::over(admin);
        if started_first {
            plane.enters(Lifecycle::Launched);
            plane.drives_after(admin, HOUR_MS).await;
            assert!(
                relay.taken().is_empty(),
                "a session that was only started made a stored commit's first send",
            );
            assert!(
                nothing_is_left(admin, &fx.group).await
                    && roster(admin, &fx.group).contains(&leaver),
                "a commit no relay was sent was kept, or applied, by a session only started",
            );
        }

        plane.enters(Lifecycle::Foreground);
        plane.drives_after(admin, HOUR_MS).await;
        if let Some(owed) = eviction_due_in(admin, &fx.group).await {
            admin.clocks.step_the_window(Duration::from_millis(owed));
            plane.drives().await;
        }
        let sent = relay.taken();
        assert!(
            sent.len() == 1
                && nothing_is_left(admin, &fx.group).await
                && !roster(admin, &fx.group).contains(&leaver),
            "the foreground did not finish the eviction, once",
        );
        assert!(
            started_first || sent[0].id.as_bytes() == before.message_id.as_slice(),
            "the foreground finished a recorded commit with other bytes",
        );
        assert_the_eviction_removed(&fx, &leave, &sent[0]).await;
    }
}

/// A kill while the call was on its way, the attempt stored as begun: the
/// next process keeps it as possibly exposed, asks the relay once more at once
/// with the same bytes — the waits are this process's own — and from then on
/// keeps to the relay's wait. A relay that now refuses
/// every attempt does not have it rolled back: a commit a relay may hold
/// stands until one acknowledges it.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_during_the_first_call_is_recorded_possibly_exposed_and_sent_again_on_schedule() {
    let relay = Relay::start(Answer::Accepted).await;
    let (mut fx, plane, _leave) = a_departure_due(&[&relay]).await;
    let mut held = Unanswered::on(&relay, || Verdict::HangUp);
    let (eviction, begun) = {
        let mut pass = Box::pin(plane.drives());
        let eviction = held.reached_by(&mut pass).await;
        (eviction, stored_records(fx.admin()))
        // The process dies here: the pass is dropped where it stands.
    };
    assert!(
        begun.len() == 1
            && is_of(&begun[0], &eviction)
            && begun[0].target_statuses() == [FanoutTargetStatus::Attempting],
        "the attempt was not stored as begun before its bytes left",
    );
    drop(plane);
    // What a kill leaves: nothing of the dropped call ran after its send.
    let admin = fx.members.remove(0);
    beside(&admin)
        .put_outbound_fanout(&begun[0])
        .expect("the record as the kill left it");
    fx.members.insert(0, admin.reopen());
    let admin = fx.admin();

    let plane = Plane::in_front(admin);
    assert!(
        relay.taken() == [eviction.clone()],
        "the killed pass called its relay more than once, or the open called it",
    );
    relay.answers(Answer::AuthRequired);
    for (asked_again, at) in [(1, "at once"), (0, "inside the relay's wait")] {
        plane.drives_after(admin, SECOND_MS).await;
        assert!(
            relay.taken() == vec![eviction.clone(); asked_again],
            "a call that never returned was not made again {at} as it should be",
        );
        let recorded = records_of(admin, &fx.group).await;
        assert!(
            recorded.len() == 1
                && is_of(&recorded[0], &eviction)
                && is_pending(&recorded[0])
                && recorded[0].target_statuses() == [FanoutTargetStatus::PossiblyExposed],
            "a call that never returned was not kept as possibly exposed {at}",
        );
    }

    for _ in 0..2 {
        plane.drives_after(admin, HOUR_MS).await;
        assert!(
            relay.taken() == [eviction.clone()],
            "the relay was not sent the same bytes once when it was due",
        );
        assert!(
            awaits(admin, &fx.group, &eviction).await && told(admin, &fx.group).is_empty(),
            "a commit a relay may hold was rolled back on a later refusal",
        );
    }
    relay.answers(Answer::Accepted);
    plane.drives_after(admin, 2 * HOUR_MS).await;
    assert!(
        relay.taken() == [eviction] && nothing_is_left(admin, &fx.group).await,
        "an acknowledgement did not apply it",
    );
}

/// The id of the event of the newest commit `member`'s engine staged for
/// `group`, which it stores whether or not the commit has a record.
fn newest_commit_id(member: &CircleMember, group: &GroupId) -> Vec<u8> {
    // `OPENMLS_CONTENT_COMMIT` in `storage-sqlite`
    // (`protocol/storage/messages.rs`).
    const COMMIT: i64 = 1;
    raw_store(member)
        .query_row(
            "SELECT id FROM cgka_messages WHERE group_id = ?1 AND openmls_content = ?2
             ORDER BY insert_order DESC LIMIT 1",
            rusqlite::params![group.as_slice(), COMMIT],
            |row| row.get(0),
        )
        .expect("a commit is stored")
}

/// A kill between the engine's staging of an eviction and its record. The
/// next open gives the staged commit no record. Nothing leaves the next
/// process without its durable record, and the killed commit, which never had
/// one, is never sent, however long the foreground drives (Security Rule
/// 13.1). The other remaining member's eviction for the same departure, taken
/// in by the live plane like any event, heals the circle.
#[tokio::test(flavor = "multi_thread")]
async fn an_eviction_killed_between_its_staging_and_its_record_is_healed_through_the_live_plane() {
    for the_peer_evicts in [true, false] {
        let relay = Relay::start(Answer::Accepted).await;
        let (mut fx, plane, leave) = an_eviction_neither_recorded_nor_undone(&relay).await;
        drop(plane);
        undoing_an_eviction_fails(fx.admin(), false);
        let killed = newest_commit_id(fx.admin(), &fx.group);
        let admin = fx.members.remove(0).reopen();
        fx.members.insert(0, admin);
        let admin = fx.admin();
        assert!(
            nothing_is_left(admin, &fx.group).await,
            "the open gave a record to an eviction, or restored it as pending with none",
        );
        let plane = Plane::in_front(admin);
        if the_peer_evicts {
            let theirs = the_peers_eviction(&fx, &leave, &relay).await;
            is_healed_by(&fx, &plane, &theirs, &relay).await;
            continue;
        }

        // Unanswered, a commit keeps the record it was sent under.
        relay.answers(Answer::Silent);
        plane.drives_after(admin, HOUR_MS).await;
        let records = stored_records(admin);
        assert!(
            relay.changes().iter().all(|sent| {
                sent.id.as_bytes().as_slice() != killed
                    && records.iter().any(|record| is_of(record, sent))
            }),
            "the killed eviction was sent, or a commit with no record was",
        );
    }
}

/// A kill between the record's write and the retirement of the queue's copy,
/// for a change the user queued and the live plane released: the next drive
/// sends the recorded commit — the foreground's, or a background burst's,
/// which only finishes — and the change is not released a second time.
#[tokio::test(flavor = "multi_thread")]
async fn a_released_change_killed_before_its_queued_copy_is_retired_is_made_once() {
    for lifecycle in [Lifecycle::Foreground, Lifecycle::Burst] {
        let mut fx = a_change_left_queued(1, Asked::Removal).await;
        let plane = Plane::in_front(&fx.bob);
        fails_to_write(&fx.bob, EngineWrite::QueuedIntentDelete, true);
        // Released and recorded; the queue's copy could not be retired.
        fx.relays_answer(Answer::Silent);
        plane.drives().await;
        fails_to_write(&fx.bob, EngineWrite::QueuedIntentDelete, false);
        let released = fx.sent();
        assert!(
            !released.is_empty()
                && released.iter().all(|event| *event == released[0])
                && awaits(&fx.bob, &fx.group, &released[0]).await
                && queued(&fx.bob, &fx.group) == 1,
            "premise: recorded and sent, with the queue's copy left behind",
        );
        drop(plane);
        fx.bob = fx.bob.reopen();

        fx.relays_answer(Answer::Accepted);
        let plane = Plane::over(&fx.bob);
        plane.enters(lifecycle);
        plane.drives_after(&fx.bob, HOUR_MS).await;
        assert!(
            staged(&fx.bob, &fx.group).await.is_none() && !fx.lists_the_others(),
            "{lifecycle:?}: the recorded change was not finished",
        );
        // Further drives make nothing more of it, the foreground's included.
        plane.enters(Lifecycle::Foreground);
        for _ in 0..2 {
            plane.drives_after(&fx.bob, HOUR_MS).await;
        }
        assert!(
            fx.sent().iter().all(|event| *event == released[0])
                && queued(&fx.bob, &fx.group) == 0
                && nothing_is_left(&fx.bob, &fx.group).await
                && epoch(&fx.bob, &fx.group) == epoch(&fx.alice, &fx.group) + 1,
            "{lifecycle:?}: a change that was recorded, killed and confirmed was released again",
        );
        assert!(
            !told(&fx.bob, &fx.group).iter().any(|note| matches!(
                note,
                ChangeNote::QueuedChangeDropped | ChangeNote::QueuedRemovalDropped
            )),
            "{lifecycle:?}: a change that was made was told to its circle as dropped unmade",
        );
    }
}

// ── A relay's schedule, whatever wakes the live plane ────────────────────────

/// The calls a relay that answers nothing was given, each with the member's
/// clock before the drive that made it and after, and the minutes stepped by
/// then: the clock also runs in real time, which no "no later than" may count.
#[derive(Default)]
struct Calls(Vec<(u64, u64, u64)>);

impl Calls {
    /// The first call, made by the drive that began at `before`.
    fn since(member: &CircleMember, before: u64) -> Self {
        Self(vec![(before, now_ms(member), 0)])
    }

    /// One more, made by the drive that began at `before`.
    fn note(&mut self, member: &CircleMember, before: u64, minute: u64) {
        self.0.push((before, now_ms(member), minute));
    }

    /// The relay was called on its own schedule and no other: once at first,
    /// then after 30 seconds, doubling, an hour at most — none of its calls
    /// sooner, and each by the first drive of the minute it was due in, up to
    /// the `last` minute stepped to.
    fn are_a_silent_relays(&self, last: u64) {
        let waits = || (0..).map(|nth| ((30 * SECOND_MS) << nth).min(HOUR_MS));
        for (nth, (calls, wait)) in self.0.windows(2).zip(waits()).enumerate() {
            assert!(
                calls[1].1 - calls[0].0 >= wait,
                "call {} after the first was made inside the relay's wait",
                nth + 1,
            );
        }
        let mut due = 0;
        for (nth, wait) in (1..).zip(waits()) {
            due += wait.div_ceil(MINUTE_MS);
            if due > last {
                break;
            }
            assert!(
                self.0.get(nth).is_some_and(|call| call.2 <= due),
                "call {nth} after the first had not come by minute {due}",
            );
        }
    }
}

/// The most a relay that answers nothing is called by the live plane, hour
/// by hour, whatever wakes a drive and whichever lifecycle's drive finds the
/// relay due: an inbound storm, a drive after every event, and every minute a
/// background burst, a session only started and a foreground, each with a
/// drive of its own. The calls are the relay's own schedule and nothing else,
/// and no event and no transition is answered with a call of its own. A drive
/// in which nothing is due dials nothing at all. After its first send, which
/// only the foreground makes, the calls that fall due are made by bursts and
/// by started sessions as well: the schedule is the relay's, not the
/// caller's.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_relay_is_called_on_its_schedule_whatever_wakes_the_live_plane() {
    let relay = Relay::start(Answer::Accepted).await;
    let Awaiting {
        fx,
        plane,
        eviction,
        sent_from,
        ..
    } = an_eviction_awaiting(&[&relay]).await;
    let admin = fx.admin();
    let id = ngid(admin, &fx.group);
    let dials = relay.behind.connections() - 1;

    let mut calls = Calls::since(admin, sent_from);
    for minute in 1..=120_u64 {
        for member in &fx.members {
            member.clocks.advance(Duration::from_millis(MINUTE_MS));
        }
        // Each call is the burst's or the started session's in turn: whichever
        // drives first in its minute finds the relay due.
        let order = if calls.0.len() % 2 == 0 {
            [Lifecycle::Burst, Lifecycle::Launched, Lifecycle::Foreground]
        } else {
            [Lifecycle::Launched, Lifecycle::Burst, Lifecycle::Foreground]
        };
        for (turn, lifecycle) in order.into_iter().enumerate() {
            plane.enters(lifecycle);
            let before = now_ms(admin);
            plane.drives().await;
            for sent in relay.changes() {
                assert!(sent == eviction, "the relay was sent something else");
                assert_eq!(turn, 0, "a second drive of one minute called the relay");
                calls.note(admin, before, minute);
            }
        }
        if minute % 10 == 0 {
            for _ in 0..3 {
                let inbound = sealed_by(&fx.members[2], &fx.group, 5.5).await;
                let _ = plane.processor.process_group_event(&inbound, &id).await;
                assert_eq!(
                    relay.behind.connections() - dials,
                    calls.0.len(),
                    "an inbound event dialled a relay by itself",
                );
                plane.drives().await;
            }
            assert!(
                relay.changes().is_empty(),
                "a drive after an event called a relay that was not due",
            );
        }
    }
    calls.are_a_silent_relays(120);
    assert!(
        calls.0.len() > 2,
        "premise: a burst and a started session each called it"
    );
    assert_eq!(
        relay.behind.connections() - dials,
        calls.0.len(),
        "a relay was dialled for a drive in which it was not due",
    );
    assert!(
        awaits(admin, &fx.group, &eviction).await,
        "a commit a relay may hold was resolved without an answer",
    );
}

/// A clock of the driver's that moves on a millisecond more at every read, as
/// a slow device's does between two steps of a pass.
struct Ticking {
    wall: Wall,
    reads: AtomicU64,
}

impl FanoutClock for Ticking {
    fn now_ms(&self) -> u64 {
        self.wall.now_ms() + self.reads.fetch_add(1, Ordering::SeqCst)
    }
}

/// A burst's drive calls a relay that is due on a clock that moves: a burst
/// measured with the room of a whole resume still has it when the call is
/// begun, though time has passed between the two reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_bursts_drive_calls_a_due_relay_on_a_clock_that_moves() {
    let relay = Relay::start(Answer::Accepted).await;
    let Awaiting {
        fx,
        plane,
        eviction,
        ..
    } = an_eviction_awaiting(&[&relay]).await;
    drop(plane);
    let admin = fx.admin();
    let clock = Arc::new(Ticking {
        wall: Wall(Arc::clone(&admin.clocks)),
        reads: AtomicU64::new(0),
    });
    let plane = Plane::on_clock(admin, Arc::clone(&clock) as Arc<dyn FanoutClock>);

    relay.answers(Answer::Accepted);
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    plane.enters(Lifecycle::Burst);
    plane
        .processor
        .for_test()
        .set_burst_budget(Some(RESUME_BUDGET_MS));
    plane.drives().await;
    assert!(
        clock.reads.load(Ordering::SeqCst) > 1,
        "premise: the clock moved under the pass",
    );
    assert!(
        relay.changes() == [eviction]
            && nothing_is_left(admin, &fx.group).await
            && !roster(admin, &fx.group).contains(&fx.members[1].pubkey_hex()),
        "on a clock that moves a burst's drive did not call the relay that was due, or did \
         not confirm the commit it acknowledged",
    );
}

// ── One owner of a record, whichever driver finds it ─────────────────────────

/// A record staged by the live plane is one row of the session's store, and
/// whichever driver of the process finds it first has it: while the live
/// plane's call is on its way, the app's own drive of the same session waits
/// for it and sends nothing of its own, and no publish pool of the process
/// will send its event.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_the_live_plane_is_driving_is_sent_by_no_other_driver_or_pool() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, plane, leave) = a_departure_due(&[&relay]).await;
    let admin = fx.admin();
    let mut held = Unanswered::on(&relay, || Verdict::Keep);
    let mut pass = Box::pin(plane.drives());
    let eviction = held.reached_by(&mut pass).await;

    let begun = stored_records(admin);
    let mut second = Box::pin(admin.circle.drive_foreground(now_ms(admin)));
    assert!(
        futures::poll!(&mut second).is_pending(),
        "a second driver had the session under a call of the first",
    );
    let pool = RelayManager::new();
    assert!(
        matches!(
            pool.publish_event(&eviction, std::slice::from_ref(&relay.way))
                .await,
            Err(RelayError::FanoutOwned)
        ),
        "a publish pool sent an event a drive of this process had",
    );
    assert!(
        pool.get_relay_status().await.is_empty(),
        "a publish pool dialled for an event a drive of this process had",
    );
    assert!(
        stored_records(admin) == begun,
        "a second driver wrote over an attempt another drive of this process had begun",
    );

    held.answers();
    let ((), second) = tokio::join!(pass, second);
    assert!(second.is_ok(), "the second drive had its turn");
    assert!(
        relay.changes() == [eviction.clone()] && nothing_is_left(admin, &fx.group).await,
        "one record was sent by two drivers, or not resolved by the one that had it",
    );
    assert_the_eviction_removed(&fx, &leave, &eviction).await;
}

// ── The foreground ends under a pass ─────────────────────────────────────────

/// What an inviter fetches of `member`, whose inbox relay is `inbox`.
async fn invitable_at(member: &CircleMember, inbox: &ScriptedRelay) -> MemberKeyPackage {
    let inbox = vec![inbox.url().to_owned()];
    MemberKeyPackage {
        key_package_event: create_key_package_event(member.host(), &member.keys, &inbox).await,
        inbox_relays: inbox,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

/// A circle with an invite recorded on its admin's device and never sent: the
/// circle's relay could not be reached when it was made.
struct InviteUnsent {
    group: GroupId,
    relay: Relay,
    joiner: CircleMember,
    inbox: ScriptedRelay,
    record: OutboundFanout,
}

impl InviteUnsent {
    /// Made by `admin`, in a circle of its own with a relay of its own.
    async fn of(admin: &CircleMember) -> Self {
        LazyLock::force(&DISCOVERY);
        let relay = Relay::start(Answer::Accepted).await;
        let (joiner, inbox) = (CircleMember::new(), ScriptedRelay::start());
        let group = found_circle(admin, &[&CircleMember::new()], &[&relay.way]).await;
        relay.answers(Answer::Unreachable);
        let invited = admin
            .circle
            .add_members_driven(&group, &[invitable_at(&joiner, &inbox).await])
            .await
            .expect("the invite is accepted");
        let [record] = <[OutboundFanout; 1]>::try_from(records_of(admin, &group).await)
            .unwrap_or_else(|_| panic!("premise: one record"));
        assert!(
            invited.status == EvolutionStatus::Unresolved
                && relay.taken().is_empty()
                && inbox.offers() == 0,
            "premise: recorded, and no relay was sent any of it",
        );
        Self {
            group,
            relay,
            joiner,
            inbox,
            record,
        }
    }

    /// Whether neither its relay, since it was last asked, nor its inbox was
    /// sent anything of it.
    fn is_unsent(&self) -> bool {
        self.relay.changes().is_empty() && self.inbox.offers() == 0
    }

    /// Its change is made, and the one it invited joins on the one Welcome
    /// their inbox took, and reads the circle.
    async fn is_finished(&self, admin: &CircleMember) {
        assert!(
            nothing_is_left(admin, &self.group).await,
            "a change was not finished",
        );
        let [welcome] = <[Event; 1]>::try_from(gift_wraps(&self.inbox))
            .unwrap_or_else(|_| panic!("an invitee was not delivered their Welcome, once"));
        joins(&self.joiner, &welcome).await;
        let after = sealed_by(admin, &self.group, LATITUDE).await;
        assert!(
            reads(&self.joiner, &after).await,
            "the member who joined does not read the circle",
        );
    }
}

/// What the foreground does while a pass has its call out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Front {
    Stays,
    Ends,
    /// It ends, and is back before the relay answers.
    Returns,
}

/// The foreground ends while a full hold has a circle's commit on its way,
/// with another circle's change recorded, due and never sent. The call is let
/// end: the acknowledgement it brings is kept, and it makes its own first
/// send, the Welcome of the change it confirmed, once and only then. The pass
/// begins no other circle, which it does where the foreground stays. Until
/// the foreground is back no later hold sends anything: not a drive of the
/// session, nor a background hold that was not permitted to send. The next
/// foreground drive sends what was left, and everyone invited joins on one
/// Welcome.
///
/// The two circles are alike, so nothing here depends on which the pass takes
/// first.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_the_foreground_ends_under_sends_its_own_calls_welcome_and_begins_no_other_circle() {
    for front in [Front::Stays, Front::Ends, Front::Returns] {
        let admin = CircleMember::new();
        let invites = [
            InviteUnsent::of(&admin).await,
            InviteUnsent::of(&admin).await,
        ];
        if front == Front::Ends {
            // Sent, and not acknowledged, so that one stays owed while away.
            for invite in &invites {
                invite.inbox.on_publish(|_| Verdict::HangUp);
            }
        }
        let plane = Plane::in_front(&admin);
        let mut calls = invites
            .each_ref()
            .map(|invite| Unanswered::on(&invite.relay, || Verdict::Keep));
        admin.clocks.advance(Duration::from_millis(MINUTE_MS));
        let mut pass = Box::pin(plane.drives());
        let [one, two] = &mut calls;
        let (first, commit) = tokio::select! {
            biased;
            () = &mut pass => panic!("the drive finished while its call was unanswered"),
            sent = one.arrivals.recv() => (0, sent),
            sent = two.arrivals.recv() => (1, sent),
        };
        let commit = commit.expect("the relay runs");
        let (begun, other) = (&invites[first], &invites[1 - first]);
        assert!(
            begun.inbox.offers() == 0 && other.is_unsent(),
            "{front:?}: something was sent beside a commit no relay had acknowledged",
        );

        if front != Front::Stays {
            plane.processor.for_test().leave_foreground();
        }
        if front == Front::Returns {
            plane.enters(Lifecycle::Foreground);
        }
        for call in &calls {
            call.answers();
        }
        pass.await;
        assert!(
            begun.relay.changes() == [commit]
                && roster(&admin, &begun.group).contains(&begun.joiner.pubkey_hex()),
            "{front:?}: the acknowledgement of the call under way was lost",
        );
        assert!(
            begun.inbox.offers() == 1,
            "{front:?}: the call under way did not send the Welcome it released, once",
        );
        if front == Front::Stays {
            assert!(
                other.relay.changes().len() == 1 && other.inbox.offers() == 1,
                "control: a pass whose foreground stays sends the other circle's too",
            );
        } else {
            assert!(
                other.is_unsent()
                    && records_of(&admin, &other.group).await == [other.record.clone()],
                "{front:?}: a pass began another circle after its foreground had ended",
            );
        }

        if front == Front::Ends {
            plane.drives_after(&admin, HOUR_MS).await;
            admin.clocks.advance(Duration::from_millis(HOUR_MS));
            let driven = admin
                .circle
                .drive_background(BackgroundSends::receive_only(0))
                .await;
            assert!(driven.is_ok(), "premise: the background hold was had");
            assert!(
                other.is_unsent() && begun.relay.changes().is_empty() && begun.inbox.offers() == 1,
                "a hold begun after the foreground ended sent something",
            );
        }

        for invite in &invites {
            invite.inbox.on_publish(|_| Verdict::Keep);
        }
        plane.enters(Lifecycle::Foreground);
        plane.drives_after(&admin, HOUR_MS).await;
        assert!(
            begun.relay.changes().is_empty()
                && other.relay.changes().len() == usize::from(front != Front::Stays),
            "{front:?}: the next foreground did not send just what was left",
        );
        for invite in &invites {
            invite.is_finished(&admin).await;
        }
    }
}

/// A Welcome no relay has taken keeps its route across a foreground that
/// ends. An invite is applied and its Welcome not delivered, and a second
/// change of the circle awaits its relay. The next foreground pass calls the
/// relay for that change, and the foreground ends under the call. Nothing is
/// published after it, and the next foreground drive delivers the Welcome: a
/// route spent on a send that was never made would lock the invitee out.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_released_before_the_foreground_ended_keeps_its_route_for_the_next() {
    let (relay, other) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(2, &[&relay]).await;
    let (admin, joiner, inbox) = (fx.admin(), CircleMember::new(), ScriptedRelay::start());
    inbox.on_publish(|_| Verdict::HangUp);
    let invite = admin
        .circle
        .add_members_driven(&fx.group, &[invitable_at(&joiner, &inbox).await])
        .await
        .expect("the invite is accepted");
    relay.answers(Answer::Unreachable);
    other.answers(Answer::Unreachable);
    let second = admin
        .circle
        .update_circle_relays_driven(&fx.group, &[relay.way.clone(), other.way.clone()])
        .await
        .expect("the relay change is accepted");
    assert_eq!(
        (invite.status, invite.welcomes_sent, second.status),
        (EvolutionStatus::Confirmed, 0, EvolutionStatus::Unresolved),
        "premise: the invite applied with its Welcome owed, a second change awaiting",
    );
    let _ = (relay.taken(), other.taken());

    inbox.on_publish(|_| Verdict::Keep);
    let plane = Plane::in_front(admin);
    let mut held = Unanswered::on(&relay, || Verdict::HangUp);
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let mut pass = Box::pin(plane.drives());
    let _ = held.reached_by(&mut pass).await;
    let offered = inbox.offers();
    plane.processor.for_test().leave_foreground();
    held.answers();
    pass.await;
    assert_eq!(
        inbox.offers(),
        offered,
        "a Welcome was published after the foreground ended",
    );

    plane.enters(Lifecycle::Foreground);
    plane.drives_after(admin, HOUR_MS).await;
    let [welcome] = <[Event; 1]>::try_from(gift_wraps(&inbox)).unwrap_or_else(|_| {
        panic!(
            "the Welcome's route was spent by the pass that outlived \
                                    the foreground, or it was delivered twice"
        )
    });
    joins(&joiner, &welcome).await;
}

/// A background burst opens over a pass that has its call out. The pass rolls
/// nothing back while a relay may hold the commit, however old the change is
/// (Security Rule 13.3): left unanswered, the commit stands under its one
/// record, possibly exposed, its circle is told nothing, and the next
/// foreground drive sends the same bytes again and applies it on an
/// acknowledgement. Once the circle's every relay has given its final
/// refusal, none can hold it: it is rolled back, its circle is told, and
/// nothing of it is sent after.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_in_flight_when_a_burst_opens_rolls_nothing_back_while_a_relay_may_hold_it() {
    for (later_ms, refused) in [
        (6 * SECOND_MS, false),
        (25 * HOUR_MS, false),
        (6 * SECOND_MS, true),
    ] {
        let relay = Relay::start(Answer::Accepted).await;
        let (fx, before) = a_change_recorded_and_unsent(&relay).await;
        let admin = fx.admin();
        let plane = Plane::in_front(admin);
        let mut held = Unanswered::on(
            &relay,
            if refused {
                || Verdict::Refuse("auth-required: who is this".to_owned())
            } else {
                || Verdict::HangUp
            },
        );
        admin.clocks.advance(Duration::from_millis(later_ms));
        let mut pass = Box::pin(plane.drives());
        let commit = held.reached_by(&mut pass).await;
        assert!(is_of(&before, &commit), "premise: the change's own call");
        plane.enters(Lifecycle::Burst);
        let standing = stored_records(admin);
        assert!(
            standing.len() == 1 && is_of(&standing[0], &commit) && is_pending(&standing[0]),
            "a burst's open rolled back a commit its relay had not answered for",
        );
        held.answers();
        pass.await;

        if refused {
            assert!(
                nothing_is_left(admin, &fx.group).await && !told(admin, &fx.group).is_empty(),
                "a commit no relay can hold was kept, or its circle was not told",
            );
            assert!(
                relay.taken() == [commit],
                "the pass asked its relay again after the final refusal",
            );
            relay.answers(Answer::Accepted);
            plane.drives_after(admin, HOUR_MS).await;
            plane.enters(Lifecycle::Foreground);
            plane.drives_after(admin, HOUR_MS).await;
            assert!(
                relay.changes().is_empty(),
                "something of a rolled-back commit was sent",
            );
            continue;
        }
        let after = records_of(admin, &fx.group).await;
        assert!(
            awaits(admin, &fx.group, &commit).await
                && after[0].target_statuses() == [FanoutTargetStatus::PossiblyExposed]
                && told(admin, &fx.group).is_empty(),
            "a pass in flight when a burst opened rolled back a commit its relay may hold",
        );
        assert!(
            relay.taken() == [commit.clone()],
            "the pass asked a relay that did not answer it twice",
        );
        relay.answers(Answer::Accepted);
        plane.enters(Lifecycle::Foreground);
        plane.drives_after(admin, HOUR_MS).await;
        assert!(
            relay.changes() == [commit] && nothing_is_left(admin, &fx.group).await,
            "the next foreground did not finish the change with the same bytes",
        );
    }
}

/// A change its admin asked for, which removes nobody: recorded, and never
/// sent, because the circle's relay could not be reached. With its record.
async fn a_change_recorded_and_unsent(relay: &Relay) -> (CircleFixture, OutboundFanout) {
    let fx = circle_on(3, &[relay]).await;
    let admin = fx.admin();
    relay.answers(Answer::Unreachable);
    let asked = admin
        .circle
        .admin_handoff_driven(&fx.group, &fx.members[2].keys.public_key())
        .await
        .expect("the hand-over is accepted");
    let [record] = <[OutboundFanout; 1]>::try_from(records_of(admin, &fx.group).await)
        .unwrap_or_else(|_| panic!("premise: one record"));
    assert!(
        asked.status == EvolutionStatus::Unresolved
            && is_pending(&record)
            && relay.taken().is_empty(),
        "premise: recorded, and never sent",
    );
    (fx, record)
}

/// A change applied on one relay's word with two relays still owed, the
/// clock past their schedule: what the next foreground pass calls, as
/// retries. The two relays owed are the last two.
async fn a_change_owed_two_relays() -> (CircleFixture, [Relay; 3]) {
    let relays = [
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    ];
    let fx = circle_on(3, &relays.each_ref()).await;
    let admin = fx.admin();
    relays[1].answers(Answer::Unreachable);
    relays[2].answers(Answer::Unreachable);
    let applied = admin
        .circle
        .admin_handoff_driven(&fx.group, &fx.members[2].keys.public_key())
        .await
        .expect("the hand-over is accepted");
    assert_eq!(
        applied.status,
        EvolutionStatus::Confirmed,
        "premise: applied on one relay's word",
    );
    let recorded = records_of(admin, &fx.group).await;
    assert!(
        recorded.len() == 1 && recorded[0].outstanding_target_indexes().len() == 2,
        "premise: its record stays for the two relays still owed",
    );
    for relay in &relays {
        let _ = relay.taken();
    }
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    (fx, relays)
}

/// What a drive's two relays are asked for a change already applied, both
/// calls out and unanswered, and the change.
async fn both_called(
    pass: &mut (impl Future<Output = ()> + Unpin),
    [two, three]: [&Relay; 2],
) -> ([Unanswered; 2], Event) {
    let mut held = [two, three].map(|relay| Unanswered::on(relay, || Verdict::Keep));
    let commit = held[0].reached_by(pass).await;
    assert!(
        held[1].reached_by(pass).await == commit,
        "premise: both are asked for the one change",
    );
    (held, commit)
}

/// A pass that outlives the foreground keeps what its relays answered. A
/// change is applied on one relay's word with two still owed; the next
/// foreground pass calls them, the foreground ends under those calls, and
/// both then take the event. Neither is asked for it again by any later
/// drive, and nothing of it is left.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_that_outlived_the_foreground_keeps_what_its_relays_answered() {
    let (fx, relays) = a_change_owed_two_relays().await;
    let [one, two, three] = &relays;
    let admin = fx.admin();
    let plane = Plane::in_front(admin);
    let mut pass = Box::pin(plane.drives());
    let (held, commit) = both_called(&mut pass, [two, three]).await;
    plane.processor.for_test().leave_foreground();
    held.iter().for_each(Unanswered::answers);
    pass.await;
    for relay in [two, three] {
        assert!(relay.taken() == [commit.clone()], "premise: each took it");
    }

    plane.enters(Lifecycle::Foreground);
    plane.drives_after(admin, 2 * HOUR_MS).await;
    assert!(
        relays.iter().all(|relay| relay.changes().is_empty()) && one.shut_out() == 0,
        "a relay that had taken the change was asked again: its answer was not kept",
    );
    assert!(
        nothing_is_left(admin, &fx.group).await,
        "a change every relay has taken still has its record",
    );
}

/// The pause waits for a relay call between SEND and OK, and for nothing
/// after its pass: the call is counted from before it is made until the relay
/// answers, so a pause that lands under it keeps its socket, and the answer
/// is kept as what it was — taken, by both relays.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_waits_for_a_relay_call_between_send_and_ok() {
    let (fx, [_one, two, three]) = a_change_owed_two_relays().await;
    let admin = fx.admin();
    let plane = Plane::in_front(admin);
    let mut pass = Box::pin(plane.drives());
    let (held, commit) = both_called(&mut pass, [&two, &three]).await;
    assert_eq!(
        plane.processor.in_flight_publishes(),
        1,
        "a pass with its calls between SEND and OK was not counted",
    );
    plane.processor.for_test().leave_foreground();
    let mut drained = Box::pin(plane.processor.wait_publishes_drained());
    assert!(
        futures::poll!(&mut drained).is_pending(),
        "a pause would have closed the socket of a call between SEND and OK",
    );
    held.iter().for_each(Unanswered::answers);
    pass.await;
    assert!(futures::poll!(&mut drained).is_ready());
    for relay in [&two, &three] {
        assert!(relay.taken() == [commit.clone()], "premise: each took it");
    }
    assert!(
        records_of(admin, &fx.group)
            .await
            .iter()
            .all(|record| record.outstanding_target_indexes().is_empty()),
        "a call the pause waited for was not kept as taken",
    );
}

/// A pause that lands while a pass waits for the store waits for nothing, and
/// the pass then marks and calls nothing: a pass reads the lifecycle again once
/// it has the store, and before each circle. The record is a retry, which a
/// pass that outlived its foreground would otherwise send in the mode it
/// narrowed to; so this fails if neither admission is made.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_a_pause_overtakes_at_its_mark_is_never_begun() {
    let (fx, relays) = a_change_owed_two_relays().await;
    let admin = fx.admin();
    for relay in &relays {
        relay.answers(Answer::Accepted);
    }
    let before = records_of(admin, &fx.group).await;
    let dials = || -> Vec<usize> { relays.iter().map(|r| r.behind.connections()).collect() };
    let dialled = dials();
    let plane = Plane::in_front(admin);
    lands_while_waiting(admin.host(), plane.drives(), || {
        plane.processor.for_test().leave_foreground();
        assert!(
            plane
                .processor
                .wait_publishes_drained()
                .now_or_never()
                .is_some(),
            "a pause waited for a pass with no call begun",
        );
    })
    .await;
    assert!(
        dials() == dialled && relays.iter().all(|relay| relay.changes().is_empty()),
        "a pass the pause overtook at its mark called a relay",
    );
    assert!(
        records_of(admin, &fx.group).await == before,
        "a pass the pause overtook at its mark marked an attempt, or ended the record",
    );
    assert_eq!(plane.processor.in_flight_publishes(), 0);

    // The calls were due all along.
    plane.enters(Lifecycle::Foreground);
    plane.drives().await;
    assert!(
        relays[1].changes().len() == 1 && relays[2].changes().len() == 1,
        "control: the next foreground makes them",
    );
}

/// A settle waits for the pass a call belongs to, not only for the call: a
/// pass that has no call out, held on the store, keeps the settle waiting,
/// and the record its answers end is ended before the settle returns, so the
/// pause after it cannot end the pass's lifecycle under it.
#[tokio::test(flavor = "multi_thread")]
async fn a_settle_waits_for_the_fold_after_the_last_answer() {
    let (fx, [_one, two, three]) = a_change_owed_two_relays().await;
    let admin = fx.admin();
    let core = LiveSyncCore::new_local(Arc::clone(&admin.circle));
    core.processor().for_test().set_background_burst(false);
    let store = admin.host().locked().await;
    let mut pass = Box::pin(core.processor().for_test().drive_due());
    assert!(futures::poll!(&mut pass).is_pending());
    let mut settle = Box::pin(core.settle_before_pause());
    assert!(
        futures::poll!(&mut settle).is_pending()
            && core.in_flight_publishes() == 0
            && core.processor().passes_under_way() == 1,
        "a settle did not wait for a pass with no call out",
    );
    drop(store);

    let (held, _) = both_called(&mut pass, [&two, &three]).await;
    assert!(futures::poll!(&mut settle).is_pending());
    held.iter().for_each(Unanswered::answers);
    within("the end of the pass and of the settle", async {
        tokio::select! {
            biased;
            () = &mut settle => panic!("the settle returned before the pass it waits for"),
            () = &mut pass => {}
        }
        settle.await;
    })
    .await;
    assert!(
        records_of(admin, &fx.group).await.is_empty(),
        "the record every relay took was not ended before the settle returned",
    );
}

// ── What a poll makes of a queued change ─────────────────────────────────────

/// A fix of Alice's, as Bob's poll brings it in, in a hold through `gate`.
async fn polls(fx: &Queued, gate: impl Into<HoldGate> + Send, latitude: f64) -> PollOutcome {
    let fix = sealed_by(&fx.alice, &fx.group, latitude).await;
    fx.bob
        .circle
        .ingest_polled(gate, &VerifiedEvent::verify(fix).expect("its own event"))
        .await
        .expect("the polled fix is taken in")
}

/// A poll takes its event in and makes nothing of a queued change where it
/// may not: in a hold that only finishes, and in a permitted wake with less
/// than one attempt's room left. No relay is called, nothing is staged, and
/// the change keeps waiting. A wake with the room gives it its attempt.
#[tokio::test(flavor = "multi_thread")]
async fn a_poll_that_may_not_send_or_has_no_room_to_makes_nothing_of_a_queued_change() {
    let fx = a_change_left_queued(1, Asked::Removal).await;
    fx.forget();
    let wake = |room| BackgroundSends {
        permitted: true,
        window: Some(room),
        epoch: 0,
    };
    let _ = polls(
        &fx,
        wake(FIRST_SEND_ROOM.saturating_sub(Duration::from_millis(1))),
        10.0,
    )
    .await;
    assert!(
        stored_fix(&fx.bob, &fx.group, &fx.alice, 10.0),
        "a poll with no room to send lost its event",
    );
    let _ = polls(&fx, DriveMode::FinishOnly, 11.0).await;
    let driven = fx
        .bob
        .circle
        .drive_background(wake(
            FIRST_SEND_ROOM.saturating_sub(Duration::from_millis(1)),
        ))
        .await;
    assert!(driven.is_ok(), "the wake had its hold");
    assert!(
        queued(&fx.bob, &fx.group) == 1
            && fx.sent().is_empty()
            && fx.lists_the_others()
            && nothing_is_left(&fx.bob, &fx.group).await,
        "a poll that may not send, or a wake with no room to, made a queued change",
    );

    let driven = fx
        .bob
        .circle
        .drive_background(wake(4 * FIRST_SEND_ROOM))
        .await;
    assert!(driven.is_ok(), "the wake had its hold");
    assert!(
        queued(&fx.bob, &fx.group) == 0 && !fx.sent().is_empty() && !fx.lists_the_others(),
        "control: a wake with the room gives the queued change its attempt",
    );
}

// ── The burst's end ──────────────────────────────────────────────────────────

/// A background burst's measured end is that burst's alone: a burst's open
/// that measured one has it, and a foreground, a pause and a burst whose
/// opener measured nothing have none.
#[tokio::test(flavor = "multi_thread")]
async fn a_bursts_measured_end_ends_with_its_burst() {
    LazyLock::force(&DISCOVERY);
    let member = CircleMember::new();
    let plane = Plane::over(&member);
    let sessions = || plane.processor.for_test();
    for ends_it in [
        Lifecycle::Foreground,
        Lifecycle::Background,
        Lifecycle::Launched,
    ] {
        plane.enters(Lifecycle::Burst);
        assert!(
            !sessions().burst_is_bounded(),
            "a burst measured by nobody has an end"
        );
        sessions().set_burst_budget(Some(10 * SECOND_MS));
        assert!(sessions().burst_is_bounded());
        plane.enters(ends_it);
        assert!(
            !sessions().burst_is_bounded(),
            "{ends_it:?}: the burst's end outlived the burst",
        );
    }
}

/// An eviction its silent relay was sent once, due again now, with the relay
/// taking what it is sent from here on.
async fn an_eviction_due_again(relay: &Relay) -> Awaiting {
    let awaiting = an_eviction_awaiting(&[relay]).await;
    relay.answers(Answer::Accepted);
    awaiting
        .admin()
        .clocks
        .advance(Duration::from_millis(HOUR_MS));
    awaiting
}

/// A burst whose measured OS budget is spent begins no relay call: the due
/// relay is not called and the record stands as it was. The measured end goes
/// with its burst: the foreground after it calls the relay and confirms what
/// it acknowledges.
#[tokio::test(flavor = "multi_thread")]
async fn a_bursts_drive_begins_no_call_once_its_measured_budget_is_spent() {
    let relay = Relay::start(Answer::Accepted).await;
    let due = an_eviction_due_again(&relay).await;
    let (admin, plane, group) = (due.admin(), &due.plane, &due.fx.group);
    let before = records_of(admin, group).await;
    plane.enters(Lifecycle::Burst);
    plane.processor.for_test().set_burst_budget(Some(0));
    plane.drives().await;
    assert!(
        relay.changes().is_empty()
            && due.stands().await
            && records_of(admin, group).await == before,
        "a burst began a relay call with its measured budget spent",
    );

    plane.enters(Lifecycle::Foreground);
    plane.drives().await;
    assert!(
        relay.changes() == [due.eviction.clone()] && due.is_applied().await,
        "a burst's measured end held the foreground that followed it, or the due relay's \
         acknowledgement was not confirmed",
    );
}

/// A driver's wall clock a test sets back.
struct SetBack {
    wall: Wall,
    by_ms: AtomicU64,
}

impl FanoutClock for SetBack {
    fn now_ms(&self) -> u64 {
        self.wall.now_ms() - self.by_ms.load(Ordering::SeqCst)
    }
}

/// A burst's measured end is kept on the monotonic clock as well: a wall
/// clock set back during the burst — an NTP step on wake — gives its drive
/// no more room than the budget it was opened with. With that budget spent,
/// the due relay is not called though the clock now reads an hour earlier;
/// with room left, it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_bursts_measured_end_is_not_stretched_by_a_clock_set_back() {
    let relay = Relay::start(Answer::Accepted).await;
    let due = an_eviction_due_again(&relay).await;
    let admin = due.admin();
    let clock = Arc::new(SetBack {
        wall: Wall(Arc::clone(&admin.clocks)),
        by_ms: AtomicU64::new(0),
    });
    let plane = Plane::on_clock(admin, Arc::clone(&clock) as Arc<dyn FanoutClock>);
    plane.enters(Lifecycle::Burst);
    for (budget_ms, calls) in [(0, 0), (RESUME_BUDGET_MS, 1)] {
        plane.processor.for_test().set_burst_budget(Some(budget_ms));
        clock.by_ms.fetch_add(HOUR_MS, Ordering::SeqCst);
        plane.drives().await;
        assert_eq!(
            relay.changes().len(),
            calls,
            "a burst measured at {budget_ms} ms was stretched by a clock set back, or did \
             not call a relay it had the room for",
        );
    }
}

/// A network return — the live pool lost every relay and has one back —
/// asks for a drive of what a stored record still owes, at most once a minute
/// on the driver's clock, so a flapping network drives no more often than
/// that; and never in a lifecycle that does not drive on a timer.
#[tokio::test(flavor = "multi_thread")]
async fn a_network_return_asks_for_a_drive_at_once_and_at_most_once_a_minute() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, record) = a_change_recorded_and_unsent(&relay).await;
    let admin = fx.admin();
    let plane = Plane::in_front(admin);
    let sessions = || plane.processor.for_test();
    let _ = sessions().drive_was_requested();
    let asks_after = |step_ms: u64| {
        admin.clocks.advance(Duration::from_millis(step_ms));
        let plane = &plane;
        async move {
            plane.processor.for_test().network_back().await;
            plane.processor.for_test().drive_was_requested()
        }
    };
    assert!(asks_after(0).await, "a network return asked for no drive");
    assert!(
        !asks_after(0).await,
        "a second network return at once asked for a drive"
    );
    assert!(
        !asks_after(NETWORK_BACK_FLOOR_MS / 2).await,
        "a network return within the floor asked for a drive",
    );
    assert!(
        asks_after(NETWORK_BACK_FLOOR_MS / 2).await,
        "a network return a floor later asked for no drive",
    );
    sessions().leave_foreground();
    assert!(
        !asks_after(10 * NETWORK_BACK_FLOOR_MS).await,
        "a network return asked for a drive while paused",
    );

    // What it was for: the change, once its relay can be reached.
    relay.answers(Answer::Accepted);
    plane.enters(Lifecycle::Foreground);
    plane.drives().await;
    let sent = relay.changes();
    assert!(
        sent.len() == 1 && is_of(&record, &sent[0]) && nothing_is_left(admin, &fx.group).await,
        "the drive did not send the record it was for",
    );
}

// ── The drive's own timer ────────────────────────────────────────────────────

/// Whether the drive's own timer ends by itself `within` from now, on a
/// runtime of its own whose clock jumps to the next timer: none of the wait
/// is real, and one that ends nothing is seen to end nothing.
fn fires(plane: &Plane, within: Duration) -> bool {
    std::thread::scope(|threads| {
        let waited = threads.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .expect("a runtime")
                .block_on(async {
                    tokio::time::timeout(within, plane.processor.drive_due_again())
                        .await
                        .is_ok()
                })
        });
        waited.join().expect("the timer is waited for")
    })
}

/// Whether the drive of `plane` wakes itself once `after_ms` has passed on
/// its member's clocks: at once then, or not in a day.
fn wakes_itself(plane: &Plane, member: &CircleMember, after_ms: u64) -> bool {
    member.clocks.advance(Duration::from_millis(after_ms));
    let armed = plane.processor.for_test().drive_due_in().is_some();
    let bound = if armed { SECOND_MS } else { 24 * HOUR_MS };
    let woke = fires(plane, Duration::from_millis(bound));
    assert!(woke == armed, "the timer and what it was armed for differ");
    woke
}

/// After a call a relay never answered, nothing else wakes the plane — no
/// event, no tick. The drive task's own timer falls due when the relay's
/// schedule does, on the driver's clock, and the drive it wakes makes the
/// second call then and not before. It arms nothing with no hint, and
/// nothing once the foreground has ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_drive_left_waiting_on_a_silent_relay_wakes_itself_when_that_relay_is_due() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, plane, _leave) = a_departure_due(&[&relay]).await;
    let admin = fx.admin();
    relay.answers(Answer::Silent);
    // No hint yet: nothing to wake for.
    assert!(!wakes_itself(&plane, admin, 0));

    plane.drives().await;
    assert_eq!(relay.changes().len(), 1, "premise: the first call");
    let wait = plane
        .processor
        .drive_retry_after_ms()
        .expect("the relay is due again");
    assert!(
        wait > 25 * SECOND_MS && wait <= 30 * SECOND_MS,
        "the relay's first wait is half a minute",
    );
    let due_in = plane
        .processor
        .for_test()
        .drive_due_in()
        .expect("the timer is armed");
    assert!(
        due_in <= Duration::from_millis(wait) && !due_in.is_zero(),
        "the timer is not the relay's own wait",
    );
    plane.drives().await;
    assert!(
        relay.changes().is_empty(),
        "a relay was called before it was due"
    );
    assert!(
        !fires(&plane, Duration::from_millis(SECOND_MS)),
        "the drive woke itself before the relay was due",
    );
    assert!(wakes_itself(&plane, admin, wait));
    plane.drives().await;
    assert_eq!(
        relay.changes().len(),
        1,
        "the drive its own timer woke did not make the relay's second call",
    );

    // The foreground ends: the timer arms nothing, wherever the clock goes,
    // and nothing is left of it when the foreground returns — the open asks
    // for its own drive.
    assert!(plane.processor.drive_retry_after_ms().is_some(), "premise");
    plane.processor.for_test().leave_foreground();
    assert!(
        !wakes_itself(&plane, admin, HOUR_MS),
        "the drive timer fell due outside the foreground",
    );
    plane.enters(Lifecycle::Foreground);
    assert!(
        !wakes_itself(&plane, admin, 0),
        "a time left over from an earlier foreground woke the drive",
    );

    // Inside a background burst the timer is armed as in the foreground: a
    // burst's drive that left a relay waiting wakes itself for it.
    plane.enters(Lifecycle::Burst);
    plane.drives().await;
    assert_eq!(relay.changes().len(), 1, "premise: a burst's call");
    let wait = plane
        .processor
        .drive_retry_after_ms()
        .expect("premise: a burst's drive says when its relay is next due");
    assert!(
        wakes_itself(&plane, admin, wait),
        "a burst's drive did not wake itself when its relay fell due",
    );

    // A session only started runs the one drive its start asks for and wakes
    // itself for nothing: it is in a process nobody may be looking at, with no
    // burst to end it, and a timer there is a standing contact with a relay.
    plane.enters(Lifecycle::Launched);
    plane.drives_after(admin, HOUR_MS).await;
    assert!(
        relay.changes().len() == 1 && plane.processor.drive_retry_after_ms().is_some(),
        "premise: a started session's one drive called the relay that was due",
    );
    admin.clocks.advance(Duration::from_millis(24 * HOUR_MS));
    assert_eq!(
        plane.processor.for_test().drive_due_in(),
        Some(Duration::ZERO),
        "premise: what the drive was owed is past",
    );
    assert!(
        !fires(&plane, Duration::from_millis(24 * HOUR_MS)),
        "a session only started woke its own drive",
    );
}

/// A commit whose first call left nothing proven — the relay took it and
/// its `OK` never came — is confirmed in a live foreground with nothing else
/// waking the plane: no claim, no request, no resume. The drive task's own
/// timer falls due when the relay's schedule does, and that drive's
/// acknowledgement applies the commit and releases the circle's sends (Rule
/// 13.4).
#[tokio::test(flavor = "multi_thread")]
async fn a_swallowed_ok_evolution_confirms_in_a_live_sync_foreground_without_a_resume() {
    let relay = Relay::start(Answer::Accepted).await;
    let awaiting = an_eviction_awaiting(&[&relay]).await;
    let (admin, plane, group) = (awaiting.admin(), &awaiting.plane, &awaiting.fx.group);
    assert_eq!(
        seal_held(admin, group, DriveMode::FinishOnly).await,
        Some(SendHeld::AwaitingRelays),
        "premise: the circle's sends wait for the commit",
    );
    relay.answers(Answer::Accepted);
    let wait = plane
        .processor
        .drive_retry_after_ms()
        .expect("the drive says when the relay is next due");
    assert!(
        wakes_itself(plane, admin, wait),
        "nothing woke the live foreground when the relay fell due",
    );
    plane.drives().await;
    assert!(
        relay.changes() == [awaiting.eviction.clone()],
        "the due drive did not call the relay with the same bytes",
    );
    assert!(
        awaiting.is_applied().await,
        "the acknowledged removal was not applied"
    );
    assert_eq!(
        seal_held(admin, group, DriveMode::FinishOnly).await,
        None,
        "the circle's sends are still held after the commit was applied",
    );
    assert_the_eviction_removed(&awaiting.fx, &awaiting.leave, &awaiting.eviction).await;
}

/// The eviction `member`'s engine owes `group` falls due.
async fn falls_due(member: &CircleMember, group: &GroupId) {
    let owed = eviction_due_in(member, group)
        .await
        .expect("premise: the leave was taken in, and its eviction is owed");
    member.clocks.step_the_window(Duration::from_millis(owed));
}

/// A session only started stages nothing at its open. An eviction a
/// background plane left due is still due when the process starts again, and
/// the open-time advance runs before any REQ, in a process a start cannot tell
/// from a background cold launch. It settles what is stored and stages
/// nothing. The claim's drive then makes the eviction, under a record.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_only_started_stages_nothing_at_its_open_and_the_claims_drive_makes_what_is_due()
{
    let relay = Relay::start(Answer::Accepted).await;
    let (mut fx, plane, leave) = a_departure_due(&[&relay]).await;
    drop(plane);
    // The process ends, with the eviction due and unmade.
    let admin = fx.members.remove(0).reopen();
    fx.members.insert(0, admin);
    let admin = fx.admin();
    falls_due(admin, &fx.group).await;

    let plane = Plane::over(admin);
    assert_eq!(plane.processor.lifecycle(), Lifecycle::Launched);
    plane.processor.drain_open_advance().await;
    plane.drives().await;
    assert!(
        nothing_is_left(admin, &fx.group).await
            && relay.taken().is_empty()
            && roster(admin, &fx.group).contains(&fx.members[1].pubkey_hex()),
        "a session only started staged, published or owed an eviction at its open",
    );

    assert!(plane.processor.for_test().prove_foreground(), "the claim");
    falls_due(admin, &fx.group).await;
    plane.drives().await;
    let [eviction] = <[Event; 1]>::try_from(relay.changes())
        .unwrap_or_else(|_| panic!("the claim's drive did not make the eviction, once"));
    assert!(nothing_is_left(admin, &fx.group).await);
    assert_the_eviction_removed(&fx, &leave, &eviction).await;
}

/// A pause that lands while an event waits for the engine: the plane read
/// its lifecycle as the foreground's when the event arrived, and by the time
/// it has the engine the foreground has ended. What the event leaves owing
/// is then settled as a plane that makes no commit settles it: the eviction
/// that is due is not staged behind the pause. The foreground that
/// follows makes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_that_lands_while_an_event_waits_for_the_engine_stages_nothing() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(4, &[&relay]).await;
    let admin = fx.admin();
    let plane = Plane::in_front(admin);
    let leave = leave_of(&fx, 1).await;
    let arriving = leave_of(&fx, 2).await;
    let id = ngid(admin, &fx.group);
    // Taken in away: the eviction falls due, and the next event a foreground
    // takes in would make it.
    plane.enters(Lifecycle::Burst);
    let _ = plane.processor.process_group_event(&leave, &id).await;
    falls_due(admin, &fx.group).await;
    plane.enters(Lifecycle::Foreground);
    let _ = relay.taken();
    let _ = lands_while_waiting(
        admin.host(),
        plane.processor.process_group_event(&arriving, &id),
        || plane.processor.for_test().leave_foreground(),
    )
    .await;
    plane.processor.drain_open_advance().await;
    plane.drives().await;
    let leavers = [fx.members[1].pubkey_hex(), fx.members[2].pubkey_hex()];
    let listed = roster(admin, &fx.group);
    assert!(
        nothing_is_left(admin, &fx.group).await
            && relay.taken().is_empty()
            && leavers.iter().all(|leaver| listed.contains(leaver)),
        "an eviction was staged behind a pause, by a plane that read the foreground before \
         it had the engine",
    );

    plane.enters(Lifecycle::Foreground);
    falls_due(admin, &fx.group).await;
    plane.drives().await;
    let listed = roster(admin, &fx.group);
    assert!(
        relay.changes().len() == 1 && !leavers.iter().any(|leaver| listed.contains(leaver)),
        "control: the foreground that follows makes the eviction",
    );
}

/// A full drive of a claimed foreground that could not list the stored rows —
/// an error no circle can be named for — ends no circle's wait for a
/// foreground: any of them may own a row the drive never saw. The next drive
/// that lists them ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_drive_that_could_not_list_its_rows_ends_no_circles_wait_for_a_foreground() {
    let (relay, spare) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(2, &[&relay]).await;
    let (admin, member) = (fx.admin(), &fx.members[1]);
    moves(admin, &fx.group, &[&relay, &spare]).await;
    let moved = the_commit([&relay, &spare]);
    // Taken in away: the device may not yet be listening where the circle is.
    let _ = takes_in(member, &fx.group, &[moved]).await;
    let held_in_back = || seal_held(member, &fx.group, DriveMode::FinishOnly);
    assert_eq!(
        held_in_back().await,
        Some(SendHeld::AwaitsForeground),
        "premise: a change of relays finished away holds the circle",
    );

    let (db, key) = mls_db(member.dir.path());
    set_fanout_read_fault_for_test(&db, &key, true).expect("arm");
    let failed = member.circle.drive_foreground(now_ms(member)).await;
    Plane::in_front(member).drives().await;
    set_fanout_read_fault_for_test(&db, &key, false).expect("disarm");
    assert!(
        failed.is_ok_and(|driven| driven.resumed.errored),
        "premise: the drive ran, and could not list its rows",
    );
    assert_eq!(
        held_in_back().await,
        Some(SendHeld::AwaitsForeground),
        "a full drive that could not list its rows ended a circle's wait for a foreground",
    );
    assert!(member.circle.drive_foreground(now_ms(member)).await.is_ok());
    assert_eq!(
        held_in_back().await,
        None,
        "premise: a full drive of the claimed foreground ends the wait",
    );
}

/// A drive of the live plane's own whose every relay refuses the commit for
/// its timestamp puts the clock verdict on the bus: the plane has no caller
/// to answer, and the clock check reads the bus.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_drive_refused_for_the_clock_puts_the_verdict_on_the_bus() {
    let relay = Relay::start(Answer::Accepted).await;
    let (_fx, mut plane, _leave) = a_departure_due(&[&relay]).await;
    relay.decides(|_| Verdict::Refuse("invalid: event creation date is in the future".to_owned()));
    plane.drives().await;
    assert!(
        !relay.changes().is_empty(),
        "premise: the commit was offered and refused",
    );
    let mut verdicts = Vec::new();
    while let Ok(event) = plane.bus.try_recv() {
        if let LiveSyncEvent::ClockRejected { complaint } = event {
            verdicts.push(complaint);
        }
    }
    assert!(
        !verdicts.is_empty()
            && verdicts
                .iter()
                .all(|said| *said == DeviceClockComplaint::Ahead),
        "a live drive's clock refusal did not reach the bus",
    );
}
// ── Real sessions ────────────────────────────────────────────────────────────

/// The longest a session's own drive task is waited for.
const DRIVE_BOUND: Duration = Duration::from_secs(60);

/// What `member`'s session subscribes to: `group`, at the circle's `relay`.
fn spec_of(member: &CircleMember, group: &GroupId, relay: &Relay) -> CircleSpec {
    relay.behind.serve_kept();
    CircleSpec {
        group_id_hex: hex::encode(ngid(member, group)),
        relays: vec![relay.way.clone()],
    }
}

/// A real session over `member`, not started, its drives on the member's own
/// clocks.
fn a_session(member: &CircleMember) -> LiveSyncCore {
    LazyLock::force(&DISCOVERY);
    LiveSyncCore::new_local_with_driver_for_test(
        Arc::clone(&member.circle),
        LiveDriver {
            clock: Arc::new(Wall(Arc::clone(&member.clocks))),
        },
    )
}

/// As [`a_session`], started at `relay`, with the caller's `claim` made for
/// it once it has started, as the app does.
async fn session(
    member: &CircleMember,
    group: &GroupId,
    relay: &Relay,
    claim: Claim,
) -> LiveSyncCore {
    let core = a_session(member);
    core.start(&[spec_of(member, group, relay)], &[])
        .await
        .expect("the session starts");
    core.claim_foreground(claim).await;
    core
}

/// Waits until `done`, asked before the first drive of `core`'s own task
/// ends and after each that does.
async fn until<Fut: Future<Output = bool>>(core: &LiveSyncCore, done: impl Fn() -> Fut) {
    for ended in 1..=16 {
        if done().await {
            return;
        }
        if !core
            .processor()
            .for_test()
            .drives_ended(ended, DRIVE_BOUND)
            .await
        {
            break;
        }
    }
    assert!(
        done().await,
        "what the session's drives were waited for never came"
    );
}

/// `core` is stopped, and every task of it has joined.
async fn stops(core: LiveSyncCore) {
    assert_eq!(core.stop().await, StopOutcome::Drained);
}

/// A session its caller claims the foreground for once it has started is in
/// it from that claim, and the claim asks for the one drive that begins
/// there: a record stored and due — recorded by an earlier process, never
/// sent — is sent at once, with nothing else arriving.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_behind_a_start_drives_a_stored_due_record_at_once() {
    let relay = Relay::start(Answer::Accepted).await;
    let (mut fx, record) = a_change_recorded_and_unsent(&relay).await;
    let admin = fx.members.remove(0).reopen();
    fx.members.insert(0, admin);
    let admin = fx.admin();
    // Past the wait its first process's dial left: the record is due.
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    relay.answers(Answer::Accepted);

    let core = session(admin, &fx.group, &relay, Claim::Foreground).await;
    assert_eq!(core.processor().lifecycle(), Lifecycle::Foreground);
    until(&core, || nothing_is_left(admin, &fx.group)).await;
    let sent = relay.changes();
    assert!(
        sent.len() == 1 && is_of(&record, &sent[0]),
        "the stored record was not sent once",
    );
    let _ = takes_in(&fx.members[1], &fx.group, &sent).await;
    // What its REQs replay is taken in, or dropped, before anything is sealed.
    stops(core).await;
    let _ = settle(admin, &fx.group).await;
    let after = sealed_by(admin, &fx.group, LATITUDE).await;
    assert!(
        reads(&fx.members[1], &after).await,
        "what was sent is not the change its admin applied",
    );
}

/// What a claimed session surfaces is recorded as a durable fanout in the
/// hold that staged it and sent by its own drive task: the eviction of a
/// member who left is sent once and stands under one pending record while its
/// relay has not answered; once it is due again the same bytes are sent, and
/// it is applied on the acknowledgement.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_claimed_behind_its_start_records_what_it_stages_and_drives_it() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let admin = fx.admin();
    let core = session(admin, &fx.group, &relay, Claim::Foreground).await;
    until(&core, || async { admin.host().is_caught_up(&fx.group) }).await;
    relay.answers(Answer::Silent);
    let leave = leave_of(&fx, 1).await;
    let _ = core
        .processor()
        .process_group_event(&leave, &ngid(admin, &fx.group))
        .await;
    falls_due(admin, &fx.group).await;
    core.resume_after_background(Claim::Foreground)
        .await
        .expect("the re-anchor answers");
    until(&core, || async {
        !records_of(admin, &fx.group).await.is_empty()
    })
    .await;
    let [eviction] = <[Event; 1]>::try_from(relay.changes())
        .unwrap_or_else(|_| panic!("the session did not send what it recorded, once"));
    assert!(
        awaits(admin, &fx.group, &eviction).await,
        "the session sent an eviction that has no pending record",
    );

    relay.answers(Answer::Accepted);
    admin.clocks.advance(Duration::from_millis(MINUTE_MS));
    core.resume_after_background(Claim::Foreground)
        .await
        .expect("the re-anchor answers");
    until(&core, || nothing_is_left(admin, &fx.group)).await;
    assert!(
        relay.changes() == [eviction.clone()],
        "the eviction was not sent again once, as it was recorded",
    );
    // What its REQs replay is taken in, or dropped, before anything is sealed.
    stops(core).await;
    let _ = settle(admin, &fx.group).await;
    assert_the_eviction_removed(&fx, &leave, &eviction).await;
}

/// A session started by a caller that claims nothing is only started, and
/// no number of health ticks that claim nothing makes it more: a record
/// stored and never sent is sent by none of them, nor by a drive asked of
/// it directly — a first send is the foreground's, and no relay is dialled
/// for one. The first tick that carries the claim puts the session in the
/// foreground, and its drive sends the record.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_nobody_claimed_makes_no_first_send_however_many_ticks_arrive() {
    let relay = Relay::start(Answer::Accepted).await;
    let (mut fx, record) = a_change_recorded_and_unsent(&relay).await;
    let admin = fx.members.remove(0).reopen();
    fx.members.insert(0, admin);
    let admin = fx.admin();
    // Past the wait its first process's dial left: the record is due.
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    relay.answers(Answer::Accepted);
    let dials = relay.behind.connections();
    let only_started = Plane::over(admin);
    only_started.processor.for_test().note_launched();
    only_started.drives().await;
    assert!(
        relay.behind.connections() == dials,
        "a started session's drive dialled the relay of a first send",
    );
    drop(only_started);

    // The session's own REQ dials the circle's relay, so from here on what
    // tells is what the relay is handed.
    let core = session(admin, &fx.group, &relay, Claim::Nothing).await;
    assert!(
        core.processor()
            .for_test()
            .drives_ended(1, DRIVE_BOUND)
            .await
    );
    for _ in 0..5 {
        let tick = core
            .maintain_subscription_health(Claim::Nothing)
            .await
            .expect("the tick answers");
        assert_eq!(tick.action, HealthAction::Healthy);
        assert_eq!(
            core.processor().lifecycle(),
            Lifecycle::Launched,
            "a tick that claimed nothing put a started session in the foreground",
        );
        core.processor().for_test().drive_due().await;
    }
    assert!(
        relay.taken().is_empty(),
        "a session nobody claimed published",
    );
    let [kept] = <[OutboundFanout; 1]>::try_from(records_of(admin, &fx.group).await)
        .unwrap_or_else(|_| panic!("a session nobody claimed dropped the record or added one"));
    assert!(
        kept.message_id() == record.message_id()
            && is_pending(&kept)
            && kept.target_statuses() == record.target_statuses(),
        "a session nobody claimed resolved the record, or says a relay may have it",
    );

    core.maintain_subscription_health(Claim::Foreground)
        .await
        .expect("the tick answers");
    assert_eq!(core.processor().lifecycle(), Lifecycle::Foreground);
    until(&core, || nothing_is_left(admin, &fx.group)).await;
    let sent = relay.changes();
    assert!(
        sent.len() == 1 && is_of(&record, &sent[0]),
        "control: the record was the claimed session's to send all along",
    );
    stops(core).await;
}

/// What a launch costs when nothing is due, whatever it claims: the start
/// asks for one drive, that drive runs, and the circle's relay is not dialled,
/// nothing is published and nothing is left to wake for.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_with_nothing_due_runs_one_drive_that_takes_no_relay() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let admin = fx.admin();
    let dials = relay.behind.connections();
    for claimed in [false, true] {
        let plane = Plane::over(admin);
        plane.processor.for_test().note_launched();
        assert!(!claimed || plane.processor.for_test().prove_foreground());
        plane.drives().await;
        assert!(
            relay.behind.connections() == dials && nothing_is_left(admin, &fx.group).await,
            "a drive with nothing due dialled a relay, or left a record",
        );
    }

    // The sessions' own REQs dial the circle's relay, so from here on what
    // tells is what the relay is handed.
    for claim in [Claim::Nothing, Claim::Foreground] {
        let core = session(admin, &fx.group, &relay, claim).await;
        assert!(
            core.processor()
                .for_test()
                .drives_ended(1, DRIVE_BOUND)
                .await,
            "{claim:?}: a launch asked for no drive of what is stored",
        );
        core.processor().for_test().drive_due().await;
        assert!(
            relay.taken().is_empty() && records_of(admin, &fx.group).await.is_empty(),
            "{claim:?}: a launch with nothing due published, or left a record",
        );
        assert_eq!(
            core.processor().drive_retry_after_ms(),
            None,
            "{claim:?}: a drive with nothing due left a time to wake for",
        );
        stops(core).await;
    }
}

/// The most a relay that answers nothing is called when every visit to the
/// app is a session of its own — started, claimed for, driven once by that
/// claim, and ended — three visits a minute for two hours and five minutes.
/// The wait is the relay's, carried from one session to the next: the calls
/// are the relay's own schedule and nothing else, exactly those one unbroken
/// session makes, and the relay is dialled for none but those.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_relay_is_called_on_its_schedule_however_often_the_app_is_opened() {
    let relay = Relay::start(Answer::Accepted).await;
    let Awaiting {
        fx,
        plane,
        eviction,
        sent_from,
        ..
    } = an_eviction_awaiting(&[&relay]).await;
    drop(plane);
    let admin = fx.admin();
    let dials = relay.behind.connections() - 1;
    let mut calls = Calls::since(admin, sent_from);
    for minute in 1..125_u64 {
        admin.clocks.advance(Duration::from_millis(MINUTE_MS));
        for _ in 0..3 {
            // One visit's session, as a start and the claim behind it leave it.
            let visit = Plane::over(admin);
            visit.processor.for_test().note_launched();
            assert!(visit.processor.for_test().prove_foreground());
            let before = now_ms(admin);
            // The one drive a foreground start asks for.
            visit.drives().await;
            // The visit ends — a pause, or a stop — and nothing follows it.
            visit.processor.for_test().leave_foreground();
            visit.drives().await;
            for sent in relay.changes() {
                assert!(sent == eviction, "a retry was not the recorded commit");
                calls.note(admin, before, minute);
            }
        }
    }
    calls.are_a_silent_relays(124);
    assert_eq!(
        relay.behind.connections() - dials,
        calls.0.len(),
        "a relay was dialled for a visit in which it was not due",
    );
    assert!(awaits(admin, &fx.group, &eviction).await);
}

/// The same, with real sessions: each visit is a session started and claimed
/// for over the same stores, driven by that claim and once more in that
/// foreground, and stopped. Two visits in one minute make one call at most,
/// and a visit in a minute the relay is not due makes none.
#[tokio::test(flavor = "multi_thread")]
async fn real_sessions_started_one_after_another_keep_a_stored_records_schedule() {
    let relay = Relay::start(Answer::Accepted).await;
    let Awaiting {
        fx,
        plane,
        eviction,
        sent_from,
        ..
    } = an_eviction_awaiting(&[&relay]).await;
    drop(plane);
    let admin = fx.admin();
    let mut calls = Calls::since(admin, sent_from);
    for minute in 0..=8_u64 {
        for _ in 0..2 {
            let before = now_ms(admin);
            let core = a_session(admin);
            // No REQ, so the start and the claim are all that ask for a drive.
            core.start(&[], &[]).await.expect("the session starts");
            core.claim_foreground(Claim::Foreground).await;
            assert!(
                core.processor()
                    .for_test()
                    .drives_ended(1, DRIVE_BOUND)
                    .await,
                "a session started and claimed for drove nothing",
            );
            core.processor().for_test().drive_due().await;
            stops(core).await;
            for sent in relay.changes() {
                assert!(sent == eviction, "a retry was not the recorded commit");
                calls.note(admin, before, minute);
            }
        }
        admin.clocks.advance(Duration::from_millis(MINUTE_MS));
    }
    calls.are_a_silent_relays(8);
    assert!(awaits(admin, &fx.group, &eviction).await);
}

/// A stop is bounded, whoever will not let go: another caller holds the
/// session's lifecycle and never returns it, and a drive has its relay call
/// out. The call is given up and its attempt kept as possibly exposed, the
/// commit pending and never confirmed; the stop answers `Drained`, which says
/// every task of the session joined and nothing about the holder; a new
/// session over the same circle starts; and while the old core lives it keeps
/// the circle's manager, so a second MLS session over the same database is
/// refused (Security Rule 14).
#[tokio::test(flavor = "multi_thread")]
async fn a_bounded_stop_beside_a_wedged_holder_leaves_no_second_session_and_no_confirm() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, _) = a_change_recorded_and_unsent(&relay).await;
    let admin = fx.admin();
    let mut held = Unanswered::on(&relay, || Verdict::Keep);
    admin.clocks.advance(Duration::from_millis(MINUTE_MS));
    let old = session(admin, &fx.group, &relay, Claim::Foreground).await;
    let commit = held.handed().await;

    let wedged = old.hold_lifecycle_for_test().await;
    let stopped = within(
        "a stop beside a holder that would not give its lock up",
        old.stop_within_for_test(Duration::from_millis(200)),
    )
    .await;
    assert_eq!(stopped, StopOutcome::Drained, "every task joined");
    assert!(
        awaits(admin, &fx.group, &commit).await && relay.changes() == [commit.clone()],
        "the call under way at the stop was not given up and kept, or its commit moved",
    );
    held.answers();
    relay.answers(Answer::Accepted);
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    old.processor().for_test().drive_due().await;
    assert!(
        awaits(admin, &fx.group, &commit).await && relay.taken().is_empty(),
        "the stopped session's holder called a relay or confirmed a commit",
    );

    let new = session(admin, &fx.group, &relay, Claim::Nothing).await;
    assert_eq!(
        new.processor().lifecycle(),
        Lifecycle::Launched,
        "a new session did not start beside the wedged holder",
    );
    stops(new).await;

    let (db, _) = mls_db(admin.dir.path());
    assert!(
        LiveSessionGuard::acquire(&db).is_err(),
        "a second MLS session opened over a database a live manager holds",
    );
    let held_with_old = Arc::strong_count(&admin.circle);
    drop(wedged);
    drop(old);
    assert!(
        Arc::strong_count(&admin.circle) < held_with_old,
        "the stopped core did not hold the circle's manager while it lived",
    );
}

/// The session's burst open that carries its caller's measured OS budget
/// hands it to the burst's own drive: opened with nothing left of it, the
/// drive it asks for calls no relay; opened again with room, the due relay is
/// called and the commit it acknowledges confirmed.
#[tokio::test(flavor = "multi_thread")]
async fn a_burst_opened_within_a_measured_budget_hands_it_to_its_drive() {
    let relay = Relay::start(Answer::Accepted).await;
    let due = an_eviction_awaiting(&[&relay]).await;
    let (admin, group) = (due.admin(), &due.fx.group);
    relay.answers(Answer::Accepted);
    let core = a_session(admin);
    core.start(&[spec_of(admin, group, &relay)], &[])
        .await
        .expect("the session starts");
    assert!(
        core.processor()
            .for_test()
            .drives_ended(1, DRIVE_BOUND)
            .await
            && relay.changes().is_empty(),
        "premise: the start's drive, inside the relay's wait, called nothing",
    );
    core.pause_subscriptions()
        .await
        .expect("the session pauses");
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    core.open_background_burst_within(0, false, 0)
        .await
        .expect("the burst opens");
    assert!(
        core.processor()
            .for_test()
            .drives_ended(2, DRIVE_BOUND)
            .await,
        "premise: the burst drove",
    );
    core.processor().for_test().drive_due().await;
    assert!(
        relay.changes().is_empty() && due.stands().await,
        "a burst opened with nothing left of its budget called a relay",
    );
    core.pause_subscriptions()
        .await
        .expect("the session pauses");

    core.open_background_burst_within(RESUME_BUDGET_MS, false, 0)
        .await
        .expect("the burst opens");
    until(&core, || due.is_applied()).await;
    assert!(
        relay.changes() == [due.eviction.clone()],
        "a burst opened with room did not call the due relay, once",
    );
    stops(core).await;
}

/// A background wake that launched the process starts its session into a burst
/// with the OS budget its caller measured, and the session hands that budget
/// to its drive. Of a record an earlier process sent and left due: started
/// with nothing left of the budget, the new process calls no relay; started
/// with room, it calls the due relay and confirms the commit it acknowledges.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_processes_session_started_into_a_burst_hands_its_measured_budget_to_its_drive() {
    let relay = Relay::start(Answer::Accepted).await;
    let Awaiting {
        mut fx,
        plane,
        eviction,
        ..
    } = an_eviction_due_again(&relay).await;
    drop(plane);
    let admin = fx.members.remove(0).reopen();
    fx.members.insert(0, admin);
    let admin = fx.admin();
    let spec = [spec_of(admin, &fx.group, &relay)];
    let core = a_session(admin);
    core.start_into_burst(&spec, &[], Some(0))
        .await
        .expect("the session starts into a burst");
    assert!(
        core.processor()
            .for_test()
            .drives_ended(1, DRIVE_BOUND)
            .await,
        "premise: the burst drove",
    );
    core.processor().for_test().drive_due().await;
    assert!(
        relay.changes().is_empty() && awaits(admin, &fx.group, &eviction).await,
        "a session started into a burst with nothing left of its budget called a relay",
    );
    stops(core).await;

    let core = a_session(admin);
    core.start_into_burst(&spec, &[], Some(RESUME_BUDGET_MS))
        .await
        .expect("the session starts into a burst");
    until(&core, || nothing_is_left(admin, &fx.group)).await;
    assert!(
        relay.changes() == [eviction],
        "a session started into a burst with room did not call the due relay, once",
    );
    stops(core).await;
}
