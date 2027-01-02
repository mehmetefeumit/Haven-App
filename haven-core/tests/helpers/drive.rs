//! The members of a circle driven through the circle API: their clocks, what
//! they seal, take in and stage, and what a loopback relay was sent of it.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cgka_engine::{ConvergenceClock, ConvergenceTime};
use cgka_traits::maintenance::{MonotonicClock, SystemWallClock, WallClock};
use cgka_traits::transport_adapter::OutboundFanout;
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult, SendIntent};
use haven_core::nostr::mls::{SessionHost, TestOpenOptions};
use haven_core::relay::fanout::{EvolutionStatus, ResumeOutcome};
use haven_core::relay::runtime_transport::{BackgroundSends, DriveMode};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use marmot_session::PendingCommit;
use nostr::prelude::{Event, Kind};

use super::{CircleFixture, CircleMember};

pub const SECOND_MS: u64 = 1_000;
pub const MINUTE_MS: u64 = 60 * SECOND_MS;
pub const HOUR_MS: u64 = 60 * MINUTE_MS;

/// More than MDK's convergence quiescence and less than any wait of a relay's.
const PAST_THE_WINDOW: Duration = Duration::from_secs(10);

/// The clocks a member's session reads: real time, plus an offset the test
/// steps where it would have slept.
///
/// The rule every step keeps: the wall and the uptime always run, and move
/// together through the one call [`Self::advance`]. MDK's own retry wait is
/// on the wall and Haven's is on the uptime, so a step of one alone passes
/// half a wait and proves nothing; and an instant held by hand would date
/// events apart from the relays' and the peers' time.
///
/// Only MDK's convergence window is held, unless built
/// [`running`](Self::running): it measures quiet, dates nothing, and a test
/// of what happens inside it would race a window that ran.
pub struct MemberClocks {
    started: Instant,
    started_wall_ms: u64,
    window_runs: bool,
    ahead_ms: AtomicU64,
    window_ms: AtomicU64,
}

impl MemberClocks {
    /// Clocks whose convergence window ends only when the test steps it.
    pub fn held() -> Arc<Self> {
        Self::new(false)
    }

    /// Clocks whose convergence window also ends by itself, as a device's
    /// does.
    pub fn running() -> Arc<Self> {
        Self::new(true)
    }

    fn new(window_runs: bool) -> Arc<Self> {
        Arc::new(Self {
            started: Instant::now(),
            started_wall_ms: SystemWallClock.now_ms(),
            window_runs,
            ahead_ms: AtomicU64::new(0),
            window_ms: AtomicU64::new(0),
        })
    }

    /// `by` passes on all three: a relay's retry wait, a maintenance
    /// spacing, an expiry. The other members' clocks do not follow: step
    /// theirs too where they are to read what this one dates.
    ///
    /// Nor do these stamps of the circle's rows, which stay on the system
    /// clock: a peer's last arrival ([`arrived_at`]), the last epoch change,
    /// and the instant a confirmed repair charges its 24 hours from. Compare
    /// them, and ask `repair_epoch_rotation` again, by the system's time.
    pub fn advance(&self, by: Duration) {
        self.ahead_ms.fetch_add(millis(by), Ordering::SeqCst);
    }

    /// MDK's convergence window ends, and nothing else moves.
    pub fn pass_the_window(&self) {
        self.step_the_window(PAST_THE_WINDOW);
    }

    /// `by` passes on MDK's convergence clock, and nothing else moves: for a
    /// deadline MDK announced on it.
    pub fn step_the_window(&self, by: Duration) {
        self.window_ms.fetch_add(millis(by), Ordering::SeqCst);
    }

    /// These clocks as an opener takes them.
    pub fn options(self: &Arc<Self>) -> TestOpenOptions {
        let mut options = TestOpenOptions::default();
        options.wall = Arc::clone(self) as Arc<dyn WallClock>;
        options.uptime = Arc::clone(self) as Arc<dyn MonotonicClock>;
        options.convergence = Some(Arc::clone(self) as Arc<dyn ConvergenceClock>);
        options
    }

    fn ahead_ms(&self) -> u64 {
        self.ahead_ms.load(Ordering::SeqCst)
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).expect("a test's wait fits")
}

impl WallClock for MemberClocks {
    fn now(&self) -> cgka_traits::Timestamp {
        cgka_traits::Timestamp(self.now_ms() / SECOND_MS)
    }

    fn now_ms(&self) -> u64 {
        SystemWallClock.now_ms() + self.ahead_ms()
    }
}

impl MonotonicClock for MemberClocks {
    fn elapsed(&self) -> Duration {
        self.started.elapsed() + Duration::from_millis(self.ahead_ms())
    }
}

impl ConvergenceClock for MemberClocks {
    fn now(&self) -> ConvergenceTime {
        let ran = if self.window_runs {
            millis(self.started.elapsed())
        } else {
            0
        };
        let monotonic_ms = ran + self.ahead_ms() + self.window_ms.load(Ordering::SeqCst);
        ConvergenceTime {
            monotonic_ms,
            wall_ms: self.started_wall_ms + monotonic_ms,
        }
    }
}

// ── What a member and a relay hold ───────────────────────────────────────────

pub fn ngid(member: &CircleMember, group: &GroupId) -> [u8; 32] {
    member
        .circle
        .get_circle(group)
        .expect("the circle store is read")
        .expect("the circle exists")
        .circle
        .nostr_group_id
}

pub fn roster(member: &CircleMember, group: &GroupId) -> Vec<String> {
    member
        .host()
        .read_groups(|groups| groups.member_pubkeys(group))
        .expect("roster")
}

pub fn epoch(member: &CircleMember, group: &GroupId) -> u64 {
    member
        .host()
        .read_groups(|groups| groups.epoch(group))
        .expect("epoch")
}

pub fn disbanded(member: &CircleMember, group: &GroupId) -> bool {
    member.host().read_groups(|groups| groups.disbanded(group))
}

/// The records of what `member` still owes a relay for `group`.
pub async fn records_of(member: &CircleMember, group: &GroupId) -> Vec<OutboundFanout> {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(None, |rt| rt.outbound_fanouts_for_group(group))
        .unwrap_or_else(|_| panic!("the records are read"))
}

/// The commit of its own `member` has staged for `group` and not resolved.
/// `None` also after one was staged and undone: [`super::stranded::newest_commit_row`]
/// tells that from nothing staged.
pub async fn staged(member: &CircleMember, group: &GroupId) -> Option<PendingCommit> {
    member
        .host()
        .reading()
        .await
        .expect("the session reads")
        .pending_commit(group)
        .unwrap_or_else(|_| panic!("the circle is read"))
}

/// The group messages `relay` holds, in the order it was sent them.
pub fn group_messages(relay: &ScriptedRelay) -> Vec<Event> {
    of_kind(relay, Kind::MlsGroupMessage)
}

/// The gift wraps `relay` holds, in the order it was sent them.
pub fn gift_wraps(relay: &ScriptedRelay) -> Vec<Event> {
    of_kind(relay, Kind::GiftWrap)
}

fn of_kind(relay: &ScriptedRelay, kind: Kind) -> Vec<Event> {
    relay
        .published()
        .into_iter()
        .filter(|event| event.kind == kind)
        .collect()
}

/// Whether `results` carry a location `sender` sealed at `latitude`.
pub fn has_fix(results: &[LocationMessageResult], sender: &CircleMember, latitude: f64) -> bool {
    results.iter().any(|result| {
        matches!(
            result,
            LocationMessageResult::Location { sender_pubkey, content, .. }
                if *sender_pubkey == sender.pubkey_hex() && is_at(content, latitude)
        )
    })
}

/// Whether the location JSON `content` is at `latitude`.
pub fn is_at(content: &str, latitude: f64) -> bool {
    LocationMessage::from_string(content)
        .is_ok_and(|location| (location.latitude - latitude).abs() < 1e-9)
}

/// Whether `member`'s last-known store holds a fix `sender` sealed at
/// `latitude`. Asked at the system's time, so stepping the member's clocks
/// expires no fix here: for that, give `snapshot_last_known_for_circle` the
/// member's own time.
pub fn stored_fix(
    member: &CircleMember,
    group: &GroupId,
    sender: &CircleMember,
    latitude: f64,
) -> bool {
    member
        .circle
        .snapshot_last_known_for_circle(&ngid(member, group), haven_core::util::unix_now_secs())
        .expect("the store is read")
        .iter()
        .any(|row| {
            row.sender_pubkey == sender.pubkey_hex() && (row.latitude - latitude).abs() < 1e-9
        })
}

/// When `member`'s circle last had a peer's event arrive, on the system
/// clock: a step of the member's clocks does not show in it.
pub fn arrived_at(member: &CircleMember, group: &GroupId) -> Option<i64> {
    member
        .circle
        .circle_health(&ngid(member, group))
        .expect("the stamp is read")
        .last_peer_event_at_ms
}

// ── What a member does ───────────────────────────────────────────────────────

/// A location `sender` seals at the epoch it stands on, and sends to the
/// circle's relays, as the app in front does.
pub async fn sealed_by(sender: &CircleMember, group: &GroupId, latitude: f64) -> Event {
    sender
        .circle
        .seal_location_for_test(group, &LocationMessage::new(latitude, 2.0))
        .await
        .expect("the member seals a location")
        .0
}

/// Whether taking `event` in once, passing no wait, handed `reader` a
/// location. An ingest that fails answers `false`, and a location kept
/// earlier that the same call opens answers `true`: to prove that this one
/// was read, look for its place with [`has_fix`].
pub async fn reads(reader: &CircleMember, event: &Event) -> bool {
    reader
        .circle
        .ingest_for_test(event)
        .await
        .is_ok_and(|results| {
            results
                .iter()
                .any(|result| matches!(result, LocationMessageResult::Location { .. }))
        })
}

/// `member`'s convergence window ends and `group` is advanced by the drive a
/// wake with no permission to send makes, which stages nothing. What the
/// drive handed on.
///
/// One pass, and it makes the advance itself. A test of a plane that must
/// make that advance ends the window alone
/// ([`MemberClocks::pass_the_window`], which is what replaces a sleep up to a
/// deadline the engine announced), or this will have done the work under
/// test. A commit that is still a candidate needs a second pass
/// ([`disband`]).
pub async fn settle(member: &CircleMember, group: &GroupId) -> Vec<LocationMessageResult> {
    member.clocks.pass_the_window();
    member
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(group));
    let resumed = finishes(member).await;
    assert!(!resumed.errored, "the circle's advance was refused");
    resumed.replayed
}

/// The drive of a wake that may send nothing new.
pub async fn finishes(member: &CircleMember) -> ResumeOutcome {
    member
        .circle
        .drive_background(BackgroundSends {
            permitted: false,
            window: None,
            epoch: 0,
        })
        .await
        .expect("a hold")
}

/// `member` is handed `events` in the order given, as a receive plane that
/// only finishes takes them, then [`settle`]s. What all of it handed on.
pub async fn takes_in(
    member: &CircleMember,
    group: &GroupId,
    events: &[Event],
) -> Vec<LocationMessageResult> {
    let mut handed = Vec::new();
    for event in events {
        handed.extend(
            member
                .circle
                .ingest_for_test(event)
                .await
                .expect("the event is taken in"),
        );
    }
    handed.extend(settle(member, group).await);
    handed
}

/// `fx`'s member `leaver` proposes its leave.
pub async fn leave_of(fx: &CircleFixture, leaver: usize) -> Event {
    fx.members[leaver]
        .circle
        .propose_leave(&fx.group)
        .await
        .expect("the member proposes its leave")
        .expect("a first leave in this epoch proposes")
}

/// Has `admin` take `leave` in and its wait pass, until the eviction of the
/// member who left is due and not made: nothing is staged, recorded or sent.
pub async fn make_a_departure_due(admin: &CircleMember, group: &GroupId, leave: &Event) {
    let _ = admin
        .circle
        .ingest_for_test(leave)
        .await
        .expect("the leave is ingested");
    let wait = eviction_due_in(admin, group)
        .await
        .expect("premise: the leave schedules an eviction");
    admin.clocks.step_the_window(Duration::from_millis(wait));
    assert!(
        eviction_due_in(admin, group).await == Some(0)
            && staged(admin, group).await.is_none()
            && records_of(admin, group).await.is_empty(),
        "premise: the eviction is due and nothing was made of it",
    );
}

/// How long until `member` may commit the eviction of a member who left
/// `group`, in milliseconds; `None` when none is owed.
pub async fn eviction_due_in(member: &CircleMember, group: &GroupId) -> Option<u64> {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(Some(group), |rt| {
            rt.scheduled_self_remove_auto_commit_delay_ms(group)
        })
        .unwrap_or_else(|_| panic!("the schedule is read"))
}

/// Moves `group` onto `relays`, by a commit `relay` — the circle's one — is
/// sent and never answers for: it stays `member`'s pending commit. `relay`
/// keeps later events again once this returns, so a resend confirms; the
/// relay is due one only once its retry wait has passed
/// ([`MemberClocks::advance`]).
pub async fn stage_relays(
    member: &CircleMember,
    group: &GroupId,
    relay: &ScriptedRelay,
    relays: &[&str],
) -> PendingCommit {
    relay.on_publish(|_| Verdict::HangUp);
    let asked: Vec<String> = relays.iter().map(ToString::to_string).collect();
    let made = member
        .circle
        .update_circle_relays_driven(group, &asked)
        .await
        .expect("the change is asked for");
    relay.on_publish(|_| Verdict::Keep);
    assert!(
        made.status == EvolutionStatus::Unresolved,
        "premise: no relay answered for the commit"
    );
    staged(member, group)
        .await
        .expect("premise: the commit is pending")
}

/// `admin` disbands `group`, whose one relay is `relay`: the commit the
/// engine makes of the request, confirmed on `relay`'s acknowledgement, and
/// the advance that settles it. The commit is handed back, for the other
/// members to [`take_in_disband`].
pub async fn disband(admin: &CircleMember, group: &GroupId, relay: &ScriptedRelay) -> Event {
    let before = group_messages(relay).len();
    let mut drive = admin.host().drive().await.expect("a hold");
    let asked = drive
        .send_host_change(SendIntent::Disband {
            group_id: group.clone(),
        })
        .await;
    assert!(matches!(asked, Ok(Ok(_))), "the disband is asked for");
    let made = admin
        .circle
        .receive_state()
        .advance(&mut drive, admin.host(), group, Duration::from_secs(5))
        .await;
    assert!(matches!(made, Ok(Ok(_))), "the advance runs");
    drop(drive);
    let sent = group_messages(relay).split_off(before);
    assert!(sent.len() == 1, "the disband is one commit");
    // The commit is a candidate until a convergence pass of its own selects
    // it: the first pass opens that one, the second closes it.
    for _ in 0..2 {
        let _ = settle(admin, group).await;
    }
    assert!(disbanded(admin, group), "the circle was not disbanded");
    sent.into_iter().next().expect("one commit")
}

/// Has `member` take in the disband `commit` and settle it.
pub async fn take_in_disband(member: &CircleMember, group: &GroupId, commit: &Event) {
    let _ = takes_in(member, group, std::slice::from_ref(commit)).await;
    assert!(
        disbanded(member, group),
        "the member did not settle the disband"
    );
}

/// Makes `call` while the session's lock is held elsewhere, runs `land` once
/// the call waits for it, and gives the call the lock: a pause, an opt-out or
/// a change of mode that lands while a pass waits for the engine.
///
/// # Panics
///
/// When the call ends without waiting for the lock. The call's first wait
/// must be the one for the session: another would pass for it.
pub async fn lands_while_waiting<T>(
    host: &SessionHost,
    call: impl Future<Output = T>,
    land: impl FnOnce(),
) -> T {
    let mut call = Box::pin(call);
    let lock = host.locked().await;
    assert!(
        futures::poll!(call.as_mut()).is_pending(),
        "the call did not wait for the session"
    );
    land();
    drop(lock);
    call.await
}
