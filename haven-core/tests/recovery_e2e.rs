//! What a circle that is not sharing tells the user: MDK's durable
//! `unrecoverable` read on every circle read and after every restart, the
//! epoch-stall detector that walks a circle's own history when it fell
//! behind and names it `Stalled` only on relays' confirmed verdicts, and the
//! one standing recovery read, worst cause first.
//!
//! Every relay is a loopback one, and time passes on the members' injected
//! clocks, the detector's among them.

mod catchup_world;
mod helpers;

use std::time::Duration;

use catchup_world::{circle_of, dated, resolve, SeededRelay, AMPLE_SECS};
use cgka_traits::maintenance::WallClock as _;
use haven_core::circle::{
    set_location_relays_for_test, CircleEngineState, CircleError, CircleStorage,
    CIRCLES_DB_FILENAME,
};
use haven_core::circle::{RepairOutcome, SkipReason};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    delete_openmls_group_state_for_test, openmls_group_keys_for_test,
    set_group_unrecoverable_for_test,
};
use haven_core::nostr::mls::types::GroupId;
use haven_core::nostr::mls::{
    ingest, ChangeNote, CommitNotes as _, CommitStanding, EngineRecovery,
};
use haven_core::relay::catchup::run_catchup_in_foreground;
use haven_core::relay::fanout::{EvolutionStatus, LeaveStatus, LocationSeal, RecoveryCause};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{CatchupOutcome, RelayManager, VerifiedEvent};
use nostr::prelude::{
    Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl, Tag, Timestamp,
};

use helpers::drive::{
    disband, epoch, group_messages, has_fix, ngid, roster, sealed_by, settle, stage_relays,
    take_in_disband, takes_in, HOUR_MS, MINUTE_MS, SECOND_MS,
};
use helpers::stranded::{mls_db, split};
use helpers::{found_circle, invitable, joins, CircleFixture, CircleMember};

const DAY_SECS: u64 = 24 * 60 * 60;

/// Asserts, when dropped, that this binary has dialled nothing but plaintext
/// relays on `127.0.0.1`: each is one a test started, or the refusing inbox of
/// [`invitable`](helpers::invitable).
struct NoOtherDial;

impl NoOtherDial {
    /// From here on every relay list this crate falls back to is a loopback
    /// one, and every dial is noted: proved once, on a relay of its own.
    async fn armed() -> Self {
        static PROVED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
        PROVED
            .get_or_init(|| async {
                let watch = catchup_world::world();
                set_location_relays_for_test(vec!["ws://127.0.0.1:1".to_owned()])
                    .expect("the location pool");
                let relay = ScriptedRelay::start();
                relay.serve_kept();
                let _ = RelayManager::new()
                    .fetch_events(Filter::new().limit(1), &[relay.url().to_owned()], None)
                    .await;
                let dialled = RelayUrl::parse(relay.url()).is_ok_and(|own| {
                    let dials = watch.dials();
                    dials
                        .iter()
                        .any(|dial| RelayUrl::parse(dial).is_ok_and(|dial| dial == own))
                });
                assert!(dialled, "premise: the watch notes a dial");
            })
            .await;
        Self
    }
}

impl Drop for NoOtherDial {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let only_ours = catchup_world::world().dials().iter().all(|dial| {
            RelayUrl::parse(dial).is_ok_and(|url| {
                url.scheme().as_str() == "ws"
                    && url
                        .host()
                        .is_some_and(|host| host.to_string() == "127.0.0.1")
            })
        });
        assert!(only_ours, "a relay no test started was dialled");
    }
}

/// A circle of `size` on `relay`, in this binary's world.
async fn circle_on(size: usize, relay: &str) -> CircleFixture {
    circle_of((0..size).map(|_| CircleMember::new()).collect(), &[relay]).await
}

fn engine_state(member: &CircleMember, group: &GroupId) -> CircleEngineState {
    member
        .circle
        .get_circle(group)
        .expect("read")
        .expect("the circle")
        .engine_state
}

async fn recovery(
    member: &CircleMember,
    group: &GroupId,
    foreground: bool,
) -> Option<RecoveryCause> {
    member
        .circle
        .circle_recovery_for_test(group, foreground)
        .await
        .expect("the recovery read")
}

fn stalled(member: &CircleMember, group: &GroupId) -> bool {
    member.circle.receive_state().stalled(group)
}

fn arms(member: &CircleMember) -> usize {
    member.circle.receive_state().stall_arms_for_test()
}

/// The time `member`'s clocks read, in Unix seconds.
fn now_of(member: &CircleMember) -> u64 {
    member.clocks.now().0
}

/// A day and an hour past the device's real clock, in Unix seconds: past
/// every repair gate a fresh circle stamps in real time.
fn past_every_repair_gate() -> u64 {
    u64::try_from(haven_core::util::unix_now_secs()).expect("clock") + DAY_SECS + 60 * 60
}

/// A circle MDK halted reads `Unrecoverable` on every read — the list, the
/// circle, the recovery read in and out of the foreground — with no bus event
/// needed, and still after another restart. The repair calls it terminal, and
/// no member is listed for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unrecoverable_circle_reads_unrecoverable_on_every_read_and_after_a_restart() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (_admin, mut others, group) = split(circle_on(2, relay.url()).await);
    let mut member = others.remove(0).halted(&group);
    for restart in [false, true] {
        if restart {
            member = member.reopen();
        }
        let listed = member.circle.get_circles().expect("the list");
        let row = listed
            .iter()
            .find(|circle| circle.circle.mls_group_id == group)
            .expect("the circle is listed");
        assert_eq!(row.engine_state, CircleEngineState::Unrecoverable);
        assert!(row.members.is_empty(), "a halted circle lists no members");
        assert_eq!(
            engine_state(&member, &group),
            CircleEngineState::Unrecoverable
        );
        for foreground in [true, false] {
            for read in 0..2 {
                assert_eq!(
                    recovery(&member, &group, foreground).await,
                    Some(RecoveryCause::Unrecoverable),
                    "read {read} (foreground: {foreground}, restart: {restart})"
                );
            }
        }
        assert!(matches!(
            member
                .circle
                .repair_epoch_rotation(&group, past_every_repair_gate())
                .await
                .expect("the repair's answer"),
            RepairOutcome::Skipped(SkipReason::EpochUnrecoverable)
        ));
    }
}

/// A circle that failed to load reads `Quarantined` — its recovery too — and
/// never fails the list the other circles are read in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quarantined_circle_reads_quarantined_and_never_fails_the_list() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, relay.url()).await;
    let (founder, mut others, kept) = split(fx);
    let member = others.remove(0).closed();
    let (db, key) = mls_db(member.dir.path());
    let before = openmls_group_keys_for_test(&db, &key).expect("the group keys");
    let member = member.opened();
    let lost = found_circle(&founder, &[&member], &[relay.url()]).await;
    let member = member.closed();
    let quarantined = openmls_group_keys_for_test(&db, &key)
        .expect("the group keys")
        .into_iter()
        .find(|group| !before.contains(group))
        .expect("the second circle's state");
    delete_openmls_group_state_for_test(&db, &key, &quarantined).expect("the state is lost");
    let member = member.opened();

    let listed = member
        .circle
        .get_circles()
        .expect("one bad circle fails no list");
    let state = |group: &GroupId| {
        listed
            .iter()
            .find(|circle| &circle.circle.mls_group_id == group)
            .map(|circle| circle.engine_state)
    };
    assert_eq!(state(&lost), Some(CircleEngineState::Quarantined));
    assert_eq!(state(&kept), Some(CircleEngineState::Live));
    assert_eq!(
        recovery(&member, &lost, true).await,
        Some(RecoveryCause::Quarantined),
        "a quarantined circle's recovery reads its quarantine, never an error"
    );
    assert_eq!(recovery(&member, &kept, true).await, None);
}

/// Each real source of a held circle reaches the recovery read as its own
/// cause: a disband, a leave, a routing collision, a change awaiting its
/// relays — and nothing at all for a healthy circle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn circle_recovery_reads_each_real_cause() {
    let _dials = NoOtherDial::armed().await;
    // Healthy.
    let relay = ScriptedRelay::start();
    let fx = circle_on(3, relay.url()).await;
    assert_eq!(recovery(fx.admin(), &fx.group, true).await, None);
    assert_eq!(recovery(&fx.members[1], &fx.group, false).await, None);

    // Awaiting relays: the admin's removal sent and never acknowledged.
    relay.on_publish(|_| Verdict::HangUp);
    let asked = fx
        .admin()
        .circle
        .remove_members_driven(&fx.group, &[fx.members[2].pubkey_hex()])
        .await
        .expect("the removal is staged and sent");
    assert_eq!(asked.status, EvolutionStatus::Unresolved, "premise");
    assert_eq!(
        recovery(fx.admin(), &fx.group, true).await,
        Some(RecoveryCause::AwaitingRelays)
    );

    // Leaving, on a relay that answers nothing either.
    let pressed = fx.members[1]
        .circle
        .leave_circle_driven(&fx.group, 0)
        .await
        .expect("the member leaves");
    assert_ne!(pressed.status, LeaveStatus::Completed, "premise");
    assert_eq!(
        recovery(&fx.members[1], &fx.group, true).await,
        Some(RecoveryCause::Leaving)
    );

    // A routing collision.
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, relay.url()).await;
    let member = &fx.members[1];
    let notes = CircleStorage::new(&member.dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("the circle store opens");
    assert!(
        notes.note(&fx.group, ChangeNote::RoutingCollision),
        "premise: the collision is noted"
    );
    assert_eq!(
        recovery(member, &fx.group, true).await,
        Some(RecoveryCause::RoutingCollision)
    );

    // Disbanded.
    let commit = disband(fx.admin(), &fx.group, &relay).await;
    take_in_disband(member, &fx.group, &commit).await;
    assert_eq!(
        recovery(member, &fx.group, true).await,
        Some(RecoveryCause::Disbanded),
        "a disband is worse than the collision noted before it"
    );
}

/// `admin` removes `member` from `group`, `relay` acknowledging the commit,
/// and `member` takes it in.
async fn removed_by(
    admin: &CircleMember,
    group: &GroupId,
    member: &CircleMember,
    relay: &ScriptedRelay,
) {
    relay.on_publish(|_| Verdict::Keep);
    let removal = admin
        .circle
        .remove_members_driven(group, &[member.pubkey_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(
        removal.status,
        EvolutionStatus::Confirmed,
        "premise: the removal is applied"
    );
    let commit = group_messages(relay)
        .pop()
        .expect("premise: the commit was sent");
    let _ = takes_in(member, group, &[commit]).await;
    assert!(
        member.host().read_groups(|groups| groups.removed(group)),
        "premise: the device knows it was removed"
    );
}

/// Whether a location asked of `member` for `group` now is sealed.
async fn seals(member: &CircleMember, group: &GroupId) -> bool {
    let fix = LocationMessage::new(48.85, 2.35);
    let sealed = member
        .circle
        .seal_location_driven(group, &fix, DriveMode::Full, 0)
        .await;
    matches!(sealed, Ok(outcome) if matches!(outcome.seal, LocationSeal::Sealed { .. }))
}

/// A circle an admin removed this device from, with no leave asked for,
/// reads `Removed` — in and out of the foreground, and after a restart:
/// MDK's durable record, read each time — and nothing is sealed for it.
/// Invited back, nothing holds the circle, and it is shared with again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_this_device_was_removed_from_reads_removed_until_it_is_invited_back() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(circle_on(2, relay.url()).await);
    let mut member = others.remove(0);
    assert!(
        seals(&member, &group).await,
        "premise: a member's location is sealed"
    );
    removed_by(&admin, &group, &member, &relay).await;
    let offers = relay.offers();
    for restart in [false, true] {
        if restart {
            member = member.reopen();
        }
        for foreground in [true, false] {
            assert_eq!(
                recovery(&member, &group, foreground).await,
                Some(RecoveryCause::Removed),
                "foreground: {foreground}, restart: {restart}"
            );
        }
        assert!(
            !seals(&member, &group).await,
            "a location was sealed for a circle this device is out of"
        );
        assert_eq!(
            engine_state(&member, &group),
            CircleEngineState::Removed,
            "the circle read must keep it out of every send (restart: {restart})"
        );
        let listed = member.circle.get_circles().expect("the list");
        assert_eq!(
            listed
                .iter()
                .find(|c| c.circle.mls_group_id == group)
                .expect("the circle is listed")
                .engine_state,
            CircleEngineState::Removed,
            "the list and the single read disagree (restart: {restart})"
        );
    }
    assert!(relay.offers() == offers, "a removed device sent something");

    let (_commit, welcomes) = admin
        .circle
        .add_members_for_test(&group, &[invitable(&member).await])
        .await
        .expect("the admin invites the device back");
    joins(&member, &welcomes[0]).await;
    for foreground in [true, false] {
        assert_eq!(
            recovery(&member, &group, foreground).await,
            None,
            "a device invited back still reads removed (foreground: {foreground})"
        );
    }
    assert!(
        seals(&member, &group).await,
        "the circle this device was invited back to cannot be shared with"
    );
    assert_eq!(
        engine_state(&member, &group),
        CircleEngineState::Live,
        "a device invited back is still kept out of every send"
    );
}

/// A foreground's catch-up sweep of `member`'s circles.
async fn sweeps(member: &CircleMember, relays: &RelayManager) -> CatchupOutcome {
    run_catchup_in_foreground(&member.circle, relays, AMPLE_SECS).await
}

/// A removed copy is still followed: MDK keeps what arrives for it for a
/// re-join to replay, so a sweep must still read the circle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_this_device_was_removed_from_is_still_swept() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    let (admin, mut others, group) = split(circle_on(2, relay.url()).await);
    let member = others.remove(0);
    removed_by(&admin, &group, &member, &relay).await;
    assert_eq!(
        engine_state(&member, &group),
        CircleEngineState::Removed,
        "premise: the circle reads removed"
    );
    let swept = sweeps(&member, &RelayManager::new()).await;
    assert_eq!(
        swept.circles_swept, 1,
        "a removed copy left out of the sweep can never learn it was kept"
    );
}

/// `Group.removed` is a roster diff, so the removal that carries out this
/// device's own leave marks its copy exactly as an eviction does. With the
/// leave asked for, the circle reads as the leave it is, never as a removal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_after_this_device_asked_to_leave_reads_leaving_not_removed() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(circle_on(2, relay.url()).await);
    let member = others.remove(0);
    relay.on_publish(|_| Verdict::HangUp);
    let pressed = member
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the leave is accepted");
    assert_ne!(pressed.status, LeaveStatus::Completed, "premise");
    removed_by(&admin, &group, &member, &relay).await;
    for foreground in [true, false] {
        assert_eq!(
            recovery(&member, &group, foreground).await,
            Some(RecoveryCause::Leaving),
            "foreground: {foreground}"
        );
    }
}

/// What the removed state tells the user to do: leaving a circle this device
/// was removed from ends at once, on this device alone — nothing is sent,
/// and the circle is gone from it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_a_circle_this_device_was_removed_from_ends_at_once_and_sends_nothing() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(circle_on(2, relay.url()).await);
    let member = others.remove(0);
    removed_by(&admin, &group, &member, &relay).await;
    let offers = relay.offers();
    let left = member
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the leave runs");
    assert_eq!(left.status, LeaveStatus::Completed);
    assert!(
        member.circle.get_circle(&group).expect("read").is_none(),
        "the circle outlived its leave"
    );
    assert!(
        relay.offers() == offers,
        "the leave of a circle this device was removed from sent something"
    );
}

/// A kind-445 for the circle routed by `routing` that nobody can decrypt:
/// its public `h` tag on random bytes, signed by a throwaway key, at
/// `created_at_secs`.
fn undecryptable(routing: &[u8; 32], created_at_secs: u64) -> Event {
    use rand::RngCore as _;
    let mut bytes = [0u8; 96];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    EventBuilder::new(
        Kind::MlsGroupMessage,
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes),
    )
    .tag(Tag::parse(["h".to_owned(), hex::encode(routing)]).expect("the circle's tag"))
    .custom_created_at(Timestamp::from(created_at_secs))
    .finalize(&Keys::generate())
    .expect("a forged envelope")
}

/// `member` takes `event` in as a claimed foreground's receive does.
async fn take_in(member: &CircleMember, event: &Event) {
    let _ = member
        .circle
        .ingest_staging_for_test(event)
        .await
        .expect("the ingest runs");
}

/// `by_ms` passes for every member of `fx`.
fn passes(fx: &CircleFixture, by_ms: u64) {
    for member in &fx.members {
        member.clocks.advance(Duration::from_millis(by_ms));
    }
}

/// The commits and proposals `relay` holds: an `h` tag and no other, where a
/// location carries its expiration too.
async fn commits_on(relay: &SeededRelay) -> Vec<Event> {
    let mut held = relay.group_messages().await;
    held.retain(|event| event.tags.len() == 1);
    held
}

/// More full drives than it takes to go through every wait of one
/// self-update, each this long after the last.
const DRIVES: usize = 8;
const A_WAIT_MS: u64 = 3 * MINUTE_MS;

/// Each joiner of `fx` makes the self-update its join owes, and every other
/// member takes it in: no later drive makes one from the epoch a test leaves
/// its member at.
async fn settles_every_join(fx: &CircleFixture, relay: &SeededRelay) {
    for (joiner, member) in fx.members.iter().enumerate().skip(1) {
        relay.hold_only(&[]).await;
        member.host().mark_caught_up(&fx.group);
        // The pass a plane of the app in front makes once the circle is caught
        // up: MDK's windows run from here.
        let mut plane = member.host().drive().await.expect("a hold");
        let ran = plane.run_maintenance(member.circle.receive_state()).await;
        drop(plane);
        assert!(ran.is_ok(), "the plane's pass runs");
        for _ in 0..DRIVES {
            passes(fx, A_WAIT_MS);
            let drive = member.circle.drive_foreground(0).await.expect("a hold");
            assert!(!drive.resumed.errored, "the drive was refused");
            if !commits_on(relay).await.is_empty() {
                break;
            }
        }
        let made = commits_on(relay).await;
        assert_eq!(made.len(), 1, "premise: the join's one self-update is made");
        let _ = settle(member, &fx.group).await;
        for (other, peer) in fx.members.iter().enumerate() {
            if other != joiner {
                let _ = takes_in(peer, &fx.group, &made).await;
            }
        }
    }
    relay.hold_only(&[]).await;
}

/// A circle of three: B misses the admin's removal of C (`missed`, never
/// handed to B, and held by no relay).
struct Behind {
    relay: SeededRelay,
    relays: RelayManager,
    fx: CircleFixture,
    missed: Event,
}

impl Behind {
    async fn start() -> Self {
        let relay = SeededRelay::run().await;
        let fx = circle_on(3, &relay.url).await;
        settles_every_join(&fx, &relay).await;
        assert!(
            fx.members
                .iter()
                .all(|member| epoch(member, &fx.group) == epoch(fx.admin(), &fx.group)),
            "premise: the three stand on one epoch"
        );
        let removed = fx
            .admin()
            .circle
            .remove_members_driven(&fx.group, &[fx.members[2].pubkey_hex()])
            .await
            .expect("the admin removes C");
        assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
        let missed = commits_on(&relay).await.pop().expect("the removal");
        relay.hold_only(&[]).await;
        Self {
            relay,
            relays: RelayManager::new(),
            fx,
            missed,
        }
    }

    fn b(&self) -> &CircleMember {
        &self.fx.members[1]
    }

    /// B's process ends, and another starts over its stores.
    fn restarts_b(&mut self) {
        let b = self.fx.members.remove(1).reopen();
        self.fx.members.insert(1, b);
    }

    /// `count` fixes the admin seals at the epoch B does not stand on, each
    /// read by nobody yet; the relay keeps none of them.
    async fn fixes(&self, count: u32) -> Vec<Event> {
        let mut fixes = Vec::new();
        for latitude in 0..count {
            fixes.push(sealed_by(self.fx.admin(), &self.fx.group, f64::from(latitude)).await);
        }
        self.relay.hold_only(&[]).await;
        fixes
    }

    /// B is sent eight fixes it cannot open, and walks the circle's history
    /// three times, an hour apart and each re-armed by one more unreadable
    /// envelope, on a relay that answers in full with nothing.
    async fn stalls_b(&self) {
        let (b, group) = (self.b(), &self.fx.group);
        for fix in &self.fixes(8).await {
            take_in(b, fix).await;
        }
        for walk in 1..=3_usize {
            if walk > 1 {
                passes(&self.fx, HOUR_MS);
                take_in(b, &undecryptable(&ngid(b, group), now_of(b))).await;
            }
            assert_eq!(arms(b), walk, "one arm per walk");
            assert!(!stalled(b, group), "stalled before walk {walk}");
            let _ = sweeps(b, &self.relays).await;
        }
        assert!(
            stalled(b, group),
            "three relay-confirmed fruitless walks name the circle stalled"
        );
    }
}

/// B, behind by one commit, is sent eight fixes it cannot open: the detector
/// arms, the circle owes a walk of its own history, and the next foreground
/// sweep walks it down to the circle's start — where the commit, served late
/// under a timestamp three days old that no forward sweep reaches, is found.
/// B applies it, reads the next fix, and nothing holds the circle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_that_missed_a_commit_backfills_its_history_and_catches_up() {
    let _dials = NoOtherDial::armed().await;
    let behind = Behind::start().await;
    let (fx, b) = (&behind.fx, behind.b());
    let owes = || b.circle.receive_state().owes_refetch(&fx.group);
    let before = epoch(b, &fx.group);
    for fix in &behind.fixes(8).await {
        take_in(b, fix).await;
    }
    let old = Timestamp::from(now_of(b) - 3 * DAY_SECS);
    behind.relay.seed(&[dated(&behind.missed, old)]).await;
    assert_eq!(arms(b), 1, "eight unreadable fixes arm one walk");
    assert!(owes(), "the arm owes the circle a walk of its history");

    let _ = sweeps(b, &behind.relays).await;
    assert!(
        !owes(),
        "the walk ran to the circle's start and settled the range"
    );
    // The commit applies once the engine's convergence window has passed.
    resolve(b, &fx.group).await;
    assert!(
        epoch(b, &fx.group) > before
            && roster(b, &fx.group).len() == roster(fx.admin(), &fx.group).len(),
        "the walk brought back the commit B missed"
    );
    let fix = sealed_by(fx.admin(), &fx.group, 9.0).await;
    let read = b.circle.ingest_for_test(&fix).await.expect("ingest");
    assert!(has_fix(&read, fx.admin(), 9.0), "B reads the circle again");
    assert!(!stalled(b, &fx.group));
    assert_eq!(recovery(b, &fx.group, true).await, None);
}

/// No relay holds the commit B missed. Three walks of the circle's history,
/// an hour apart, each re-armed by the next unreadable envelope and each
/// answered in full with nothing that moves B, name the circle `Stalled` — on
/// the relays' verdict, never on a count of arms.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stall_whose_history_walks_come_back_empty_three_times_is_named_stalled() {
    let _dials = NoOtherDial::armed().await;
    let behind = Behind::start().await;
    behind.stalls_b().await;
    assert_eq!(
        recovery(behind.b(), &behind.fx.group, true).await,
        Some(RecoveryCause::Stalled)
    );
    assert_eq!(arms(behind.b()), 3, "one arm per walk");
}

/// The stall survives a restart (its evidence row), and a join ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stall_survives_a_restart_and_a_join_ends_it() {
    let _dials = NoOtherDial::armed().await;
    let mut behind = Behind::start().await;
    behind.stalls_b().await;
    behind.restarts_b();
    let (admin, b, group) = (behind.fx.admin(), behind.b(), &behind.fx.group);
    assert!(stalled(b, group), "a restart erased the relays' verdicts");
    assert_eq!(recovery(b, group, true).await, Some(RecoveryCause::Stalled));

    // The admin adds B again: the Welcome replaces the copy B still holds.
    let removed = admin
        .circle
        .remove_members_driven(group, &[b.pubkey_hex()])
        .await
        .expect("the admin removes B");
    assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
    let (_commit, welcomes) = admin
        .circle
        .add_members_for_test(group, &[invitable(b).await])
        .await
        .expect("the admin adds B again");
    let welcome = &welcomes[0];
    b.circle
        .process_gift_wrapped_invitation(&b.keys, welcome)
        .await
        .expect("the invitation is held");
    assert!(
        matches!(
            b.circle.accept_invitation(&welcome.id).await,
            Err(CircleError::RejoinConfirmationRequired)
        ),
        "premise: B still holds its copy"
    );
    let offers = b
        .circle
        .rejoin_offers_for_invitation(&welcome.id)
        .await
        .expect("the offer");
    b.circle
        .confirm_group_rejoin(&welcome.id, &offers[0].local_state_token)
        .await
        .expect("the consent joins");
    // The join is announced in the next batch.
    let _ = settle(b, group).await;
    assert!(!stalled(b, group), "a join did not end the stall");
    assert_eq!(recovery(b, group, true).await, None);
}

/// A stall that ended does not come back with a restart: B, named stalled,
/// is handed the commit it missed and moves past the epoch it stalled at;
/// reopened, it reads neither stalled nor any recovery cause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stall_that_ended_stays_ended_after_a_restart() {
    let _dials = NoOtherDial::armed().await;
    let mut behind = Behind::start().await;
    behind.stalls_b().await;
    let group = behind.fx.group.clone();
    let before = epoch(behind.b(), &group);

    // The commit B missed turns up, and applies once the engine's own
    // convergence window has passed.
    take_in(behind.b(), &behind.missed).await;
    resolve(behind.b(), &group).await;
    assert!(
        epoch(behind.b(), &group) > before && !stalled(behind.b(), &group),
        "premise: B moved past the epoch it stalled at, and the stall ended"
    );

    behind.restarts_b();
    assert!(
        !stalled(behind.b(), &group),
        "a stall that ended came back with a restart"
    );
    assert_eq!(recovery(behind.b(), &group, true).await, None);
}

/// What `member`'s engine reports of `group` beside the one cause read.
fn facts(member: &CircleMember, group: &GroupId) -> EngineRecovery {
    member
        .host()
        .read_groups(|groups| groups.recovery(group))
        .expect("the circle is held")
}

/// Notes, in `member`'s circle store, that another circle holds `group`'s
/// routing id too.
fn note_collision(member: &CircleMember, group: &GroupId) -> CircleStorage {
    let notes = CircleStorage::new(&member.dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("the circle store opens");
    assert!(
        notes.note(group, ChangeNote::RoutingCollision),
        "premise: the collision is noted"
    );
    notes
}

/// A circle several causes hold at once reads the worst of them, the one
/// whose remedy the user needs first, while the milder ones still hold: a
/// copy the engine set aside or halted for good, then a shared routing id or
/// the leave, then the stall.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_several_causes_hold_reads_the_worst_of_them() {
    let _dials = NoOtherDial::armed().await;
    let mut behind = Behind::start().await;
    behind.stalls_b().await;
    let b = behind.fx.members.remove(1);
    let group = behind.fx.group.clone();
    assert_eq!(
        recovery(&b, &group, true).await,
        Some(RecoveryCause::Stalled)
    );

    let notes = note_collision(&b, &group);
    assert!(stalled(&b, &group), "premise: the stall stands");
    assert_eq!(
        recovery(&b, &group, true).await,
        Some(RecoveryCause::RoutingCollision),
        "a shared routing id is read before a stall"
    );
    notes.clear(&group, ChangeNote::RoutingCollision);

    let _ = b
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("B asks to leave");
    assert!(stalled(&b, &group), "premise: the stall stands");
    assert_eq!(
        recovery(&b, &group, true).await,
        Some(RecoveryCause::Leaving),
        "a leave is read before a stall"
    );
    let _ = note_collision(&b, &group);

    let b = b.halted(&group);
    let held = facts(&b, &group);
    assert!(
        held.unrecoverable
            && held.leaving
            && stalled(&b, &group)
            && notes.stands(&group, ChangeNote::RoutingCollision) == Some(true),
        "premise: the milder causes stand",
    );
    assert_eq!(
        recovery(&b, &group, true).await,
        Some(RecoveryCause::Unrecoverable),
        "a halt is read before a shared routing id"
    );

    // Set aside instead: the engine no longer answers for the rest.
    let b = b.closed();
    let (db, key) = mls_db(b.dir.path());
    set_group_unrecoverable_for_test(&db, &key, &group, false).expect("the halt is taken back");
    for state in openmls_group_keys_for_test(&db, &key).expect("the group keys") {
        delete_openmls_group_state_for_test(&db, &key, &state).expect("the state is lost");
    }
    let b = b.opened();
    assert!(
        stalled(&b, &group) && notes.stands(&group, ChangeNote::RoutingCollision) == Some(true),
        "premise: the milder causes stand",
    );
    assert_eq!(
        recovery(&b, &group, true).await,
        Some(RecoveryCause::Quarantined),
        "a quarantine is read before a shared routing id"
    );
}

/// Being out of a circle is read before whatever else holds the copy: a
/// removal before a halt and a shared routing id, a disband before the leave
/// asked for, a shared routing id and a halt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_this_device_is_out_of_reads_that_before_any_other_cause() {
    let _dials = NoOtherDial::armed().await;
    for disbanded in [false, true] {
        let relay = ScriptedRelay::start();
        let (admin, mut others, group) = split(circle_on(2, relay.url()).await);
        let member = others.remove(0);
        let cause = if disbanded {
            relay.on_publish(|_| Verdict::HangUp);
            let _ = member
                .circle
                .leave_circle_driven(&group, 0)
                .await
                .expect("the member asks to leave");
            relay.on_publish(|_| Verdict::Keep);
            let commit = disband(&admin, &group, &relay).await;
            take_in_disband(&member, &group, &commit).await;
            RecoveryCause::Disbanded
        } else {
            removed_by(&admin, &group, &member, &relay).await;
            RecoveryCause::Removed
        };
        let notes = note_collision(&member, &group);
        assert_eq!(
            recovery(&member, &group, true).await,
            Some(cause),
            "beside a shared routing id"
        );

        let member = member.halted(&group);
        let held = facts(&member, &group);
        assert!(
            held.unrecoverable && notes.stands(&group, ChangeNote::RoutingCollision) == Some(true),
            "premise: the milder causes stand (disbanded: {disbanded})",
        );
        for foreground in [true, false] {
            assert_eq!(
                recovery(&member, &group, foreground).await,
                Some(cause),
                "beside a halt, foreground: {foreground}"
            );
        }
    }
}

/// What holds a circle's sends is read from the one whose remedy differs: a
/// circle whose one relay takes events only from a client that authenticates
/// reads that while its change waits for the relay, and reads the leave once
/// that is asked for too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_wants_authentication_is_read_before_the_change_awaiting_it() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let fx = circle_on(3, relay.url()).await;
    let (admin, group) = (fx.admin(), &fx.group);
    let _ = stage_relays(admin, group, &relay, &[relay.url(), "ws://127.0.0.1:1"]).await;
    assert_eq!(
        recovery(admin, group, true).await,
        Some(RecoveryCause::AwaitingRelays)
    );

    relay.on_publish(|_| Verdict::Refuse("auth-required: members only".to_owned()));
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let _ = admin.circle.drive_foreground(HOUR_MS).await;
    assert!(
        facts(admin, group).commit == CommitStanding::Recorded,
        "premise: the change still waits",
    );
    assert_eq!(
        recovery(admin, group, true).await,
        Some(RecoveryCause::RelaysRequireAuth),
        "a wanted authentication is read before the change awaiting it"
    );

    let _ = admin
        .circle
        .leave_circle_driven(group, 0)
        .await
        .expect("the admin asks to leave");
    // The relay has answered nothing else since: the milder cause stands.
    assert_eq!(
        recovery(admin, group, true).await,
        Some(RecoveryCause::Leaving),
        "a leave is read before a wanted authentication"
    );
}

/// An outsider floods the circle with unreadable envelopes, one a second for
/// six simulated hours, while a peer's fix arrives every 72 s and a
/// foreground sweep runs every hour, its relay answering in full: at most one
/// walk of the circle's history an hour, and the circle never reads
/// `Stalled` — the live peer's messages end each run's evidence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_of_minted_envelopes_walks_history_at_most_hourly_and_a_live_peer_keeps_the_circle_unstalled(
) {
    const HOURS: u64 = 6;
    /// The envelopes between two fixes, one a second, handed to the engine in
    /// one hold as a sweep hands it a page.
    const BETWEEN_FIXES: u64 = 72;
    let _dials = NoOtherDial::armed().await;
    let relay = SeededRelay::run().await;
    let fx = circle_on(2, &relay.url).await;
    settles_every_join(&fx, &relay).await;
    let (admin, b) = (fx.admin(), &fx.members[1]);
    let relays = RelayManager::new();
    let id = ngid(b, &fx.group);
    for round in 0..HOURS * 3_600 / BETWEEN_FIXES {
        let mut rx = b.host().receive(DriveMode::Full).await.expect("a hold");
        for _ in 0..BETWEEN_FIXES {
            passes(&fx, SECOND_MS);
            let minted = undecryptable(&id, now_of(b));
            let minted = VerifiedEvent::verify(minted).expect("it is signed");
            let taken = ingest(
                &mut rx,
                b.host(),
                b.circle.receive_state(),
                &minted,
                cgka_traits::TransportDeliveryPlane::Group,
                true,
            )
            .await;
            assert!(taken.is_ok(), "the ingest runs");
            assert!(!stalled(b, &fx.group), "stalled in round {round}");
        }
        drop(rx);
        let fix = sealed_by(admin, &fx.group, 1.0).await;
        let read = b
            .circle
            .ingest_staging_for_test(&fix)
            .await
            .expect("the ingest runs");
        assert!(has_fix(&read, admin, 1.0), "premise: the peer is heard");
        if round % (3_600 / BETWEEN_FIXES) == 25 {
            let _ = sweeps(b, &relays).await;
        }
        assert!(!stalled(b, &fx.group), "stalled in round {round}");
    }
    assert!(
        arms(b) <= usize::try_from(HOURS + 1).expect("hours"),
        "a flood armed more than one walk an hour"
    );
    assert!(arms(b) > 0, "premise: the flood armed walks");
    assert_ne!(
        recovery(b, &fx.group, true).await,
        Some(RecoveryCause::Stalled),
        "a flood with a live peer names the circle stalled"
    );
}

/// Traffic older than this copy's Welcome is the group's history, not
/// evidence the device fell behind: however much of it arrives, nothing arms.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn traffic_older_than_the_join_is_no_stall_evidence() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, relay.url()).await;
    let b = &fx.members[1];
    let id = ngid(b, &fx.group);
    for _ in 0..16 {
        take_in(b, &undecryptable(&id, now_of(b) - 7 * DAY_SECS)).await;
    }
    assert_eq!(arms(b), 0);
    // Control: the same envelopes arm, dated now — past the margin MDK keeps
    // after the Welcome for clocks that differ.
    passes(&fx, HOUR_MS);
    for _ in 0..8 {
        take_in(b, &undecryptable(&id, now_of(b))).await;
    }
    assert_eq!(arms(b), 1);
}

/// Security Rule 15: the detector's arm, the walk and the report write no
/// group id, event id, pubkey or relay to any log sink.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stall_detection_writes_no_identifier_to_any_sink() {
    let _dials = NoOtherDial::armed().await;
    let behind = Behind::start().await;
    let (b, group) = (behind.b(), &behind.fx.group);
    let id = ngid(b, group);
    let planted: Vec<Event> = (0..8).map(|_| undecryptable(&id, now_of(b))).collect();
    let lines = Box::pin(helpers::capture_haven_log(async {
        for envelope in &planted {
            take_in(b, envelope).await;
        }
        for walk in 1..=3_usize {
            if walk > 1 {
                passes(&behind.fx, HOUR_MS);
                take_in(b, &undecryptable(&id, now_of(b))).await;
            }
            let _ = sweeps(b, &behind.relays).await;
        }
    }))
    .await;
    assert!(stalled(b, group), "premise: the report was reached");
    let needles = [
        hex::encode(group.as_slice()),
        hex::encode(id),
        planted[0].id.to_hex(),
        planted[0].pubkey.to_hex(),
        b.pubkey_hex(),
        behind.fx.admin().pubkey_hex(),
        behind.relay.url.trim_start_matches("ws://").to_owned(),
    ];
    helpers::assert_no_needles(
        &helpers::haven_core_lines(&lines),
        &needles.each_ref().map(String::as_str),
    );
}
