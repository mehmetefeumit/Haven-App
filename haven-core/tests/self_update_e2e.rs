//! The self-update: the epoch-rotation repair any member may make, and the
//! one post-join self-update MDK records at every Welcome join, made by a
//! full drive after catch-up — and never by a wake that may not send, a timer
//! or elapsed time.
//!
//! Members drive their own circle API over a loopback relay, on clocks that
//! stand where the test put them; "a kill" is the manager dropped and the
//! same stores opened again. What was made is counted at the relay.

mod helpers;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use cgka_traits::maintenance::{
    GroupMaintenanceStatus, MaintenancePhase, MaintenanceTrigger, MonotonicClock, WallClock,
};
use cgka_traits::OutboundFanoutStorage as _;
use haven_core::circle::{CircleManager, RelayType, CIRCLES_DB_FILENAME};
use haven_core::nostr::mls::types::GroupId;
use haven_core::nostr::mls::{ChangeNote, CommitNotes as _};
use haven_core::relay::catchup::{run_catchup_in_background, run_catchup_in_foreground};
use haven_core::relay::fanout::ResumeOutcome;
use haven_core::relay::runtime_transport::{BackgroundSends, DriveMode, SendsLatch};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{set_discovery_relays_for_test, RelayManager};
use haven_core::util::unix_now_secs;
use helpers::drive::{
    epoch, finishes, group_messages, has_fix, records_of, roster, sealed_by, settle, staged,
    takes_in, MemberClocks, HOUR_MS, MINUTE_MS, SECOND_MS,
};
use helpers::{setup_circle_of, CircleFixture, CircleMember, ClosedMember};
use nostr::prelude::{Event, Keys};

/// MDK's grace after the end of stored events, and its quiet window.
const GRACE_MS: u64 = 15 * SECOND_MS;
const QUIET_MS: u64 = MINUTE_MS;
/// The largest jitter MDK draws before a post-join self-update.
const JITTER_MAX_MS: u64 = 30 * SECOND_MS;
/// The gap between two circles' self-updates is drawn from this range.
const GAP_MS: std::ops::RangeInclusive<u64> = 2 * SECOND_MS..=30 * SECOND_MS;
/// The first wait a refused self-update earns; each refusal after it doubles
/// it.
const REFUSED_WAIT_MS: u64 = MINUTE_MS;
/// More full drives than it takes to go through every wait of one
/// self-update, each [`A_WAIT_MS`] after the last.
const DRIVES: usize = 8;
const A_WAIT_MS: u64 = 3 * MINUTE_MS;

/// The process's discovery plane, a loopback relay: whatever a drive looks up,
/// it asks nobody else.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

/// A member's wall and uptime, which stand still between two steps, and what
/// ends its background sends.
struct StillClock {
    latch: Arc<SendsLatch>,
    origin_ms: u64,
    passed_ms: AtomicU64,
}

impl StillClock {
    fn step(&self, ms: u64) {
        self.passed_ms.fetch_add(ms, Ordering::SeqCst);
    }

    fn passed(&self) -> u64 {
        self.passed_ms.load(Ordering::SeqCst)
    }
}

impl WallClock for StillClock {
    fn now(&self) -> cgka_traits::Timestamp {
        cgka_traits::Timestamp(self.now_ms() / SECOND_MS)
    }

    fn now_ms(&self) -> u64 {
        self.origin_ms + self.passed()
    }
}

impl MonotonicClock for StillClock {
    fn elapsed(&self) -> Duration {
        Duration::from_millis(self.passed())
    }
}

/// A member, and the clock its session reads.
struct Member {
    at: CircleMember,
    clock: Arc<StillClock>,
}

impl Member {
    fn new() -> Self {
        let clock = Arc::new(StillClock {
            latch: Arc::default(),
            // A whole second, so a wait in seconds ends on the one it names.
            origin_ms: u64::try_from(unix_now_secs()).expect("after 1970") * SECOND_MS,
            passed_ms: AtomicU64::new(0),
        });
        let closed = ClosedMember {
            keys: Keys::generate(),
            dir: tempfile::TempDir::new().expect("temp dir"),
            clocks: MemberClocks::held(),
        };
        Self::over(closed, clock)
    }

    /// Starts a process over a member's stores, on `clock`.
    fn over(closed: ClosedMember, clock: Arc<StillClock>) -> Self {
        LazyLock::force(&DISCOVERY);
        let ClosedMember { keys, dir, clocks } = closed;
        let mut options = clocks.options();
        options.wall = Arc::clone(&clock) as Arc<dyn WallClock>;
        options.uptime = Arc::clone(&clock) as Arc<dyn MonotonicClock>;
        let circle = CircleManager::new_on_clocks_for_test(
            dir.path(),
            &keys,
            Arc::new(RelayManager::new()),
            Arc::clone(&clock.latch),
            options,
        )
        .expect("the member's stores open");
        let at = CircleMember {
            circle: Arc::new(circle),
            keys,
            dir,
            clocks,
        };
        Self { at, clock }
    }

    /// The same member after a kill.
    fn reopen(self) -> Self {
        Self::over(self.at.closed(), self.clock)
    }

    /// The full drive of an app in front, `after_ms` after the last.
    async fn drives(&self, after_ms: u64) -> ResumeOutcome {
        self.clock.step(after_ms);
        let drive = self
            .at
            .circle
            .drive_foreground(self.clock.now_ms())
            .await
            .expect("a hold");
        assert!(!drive.resumed.errored, "a call of the drive failed");
        drive.resumed
    }

    async fn resume(&self, after_ms: u64) {
        let _ = self.drives(after_ms).await;
    }

    /// The pass a plane of the app in front makes.
    async fn plane_passes(&self) {
        let host = self.at.host();
        let mut plane = host.drive().await.expect("a hold");
        let ran = plane.run_maintenance(self.at.circle.receive_state()).await;
        drop(plane);
        assert!(ran.is_ok(), "the plane's pass runs");
    }

    /// The circle is caught up in this session, and a plane has made the pass
    /// that follows: MDK's windows run from here.
    async fn caught_up(&self, group: &GroupId) {
        self.at.host().mark_caught_up(group);
        self.plane_passes().await;
    }

    /// Full drives, past every wait of one, until `relay` was sent one more
    /// commit than it holds: the self-update made. No drive sends two.
    async fn makes_one(&self, relay: &ScriptedRelay) -> Event {
        let before = commits_on(relay).len();
        for _ in 0..DRIVES {
            self.resume(A_WAIT_MS).await;
            if commits_on(relay).len() > before {
                break;
            }
        }
        let made = commits_on(relay).split_off(before);
        assert_eq!(made.len(), 1, "one self-update is made");
        made.into_iter().next().expect("the self-update")
    }

    /// Full drives past every wait of a self-update make none.
    async fn makes_none(&self, relay: &ScriptedRelay) {
        let before = commits_on(relay).len();
        for _ in 0..DRIVES {
            self.resume(A_WAIT_MS).await;
        }
        assert_eq!(commits_on(relay).len(), before, "another self-update");
    }

    /// What MDK keeps of the circle's maintenance.
    async fn status(&self, group: &GroupId) -> GroupMaintenanceStatus {
        self.at
            .host()
            .receive(DriveMode::FinishOnly)
            .await
            .expect("a hold")
            .local(Some(group), |rt| rt.maintenance_status(group))
            .unwrap_or_else(|_| panic!("the circle's maintenance is read"))
    }

    /// The phases of the circle's post-join obligations.
    async fn post_join(&self, group: &GroupId) -> Vec<MaintenancePhase> {
        self.status(group)
            .await
            .obligations
            .into_iter()
            .filter(|owed| owed.trigger == MaintenanceTrigger::PostJoin)
            .map(|owed| owed.phase)
            .collect()
    }

    /// The user's repair, asked for when a day and more has passed since the
    /// stamps the circle's rows keep on the system's clock.
    async fn asks_for_a_repair(&self, group: &GroupId) {
        let later = u64::try_from(unix_now_secs()).expect("after 1970") + 25 * 60 * 60;
        let asked = self
            .at
            .circle
            .repair_epoch_rotation(group, later)
            .await
            .expect("the repair is judged");
        assert!(
            matches!(asked, haven_core::circle::RepairOutcome::Scheduled),
            "premise: the repair is scheduled"
        );
    }
}

/// The commits and proposals `relay` holds: the group messages that carry no
/// expiration, which every location does.
fn commits_on(relay: &ScriptedRelay) -> Vec<Event> {
    group_messages(relay)
        .into_iter()
        .filter(|event| {
            event.tags.iter().all(|tag| {
                tag.as_slice()
                    .first()
                    .is_none_or(|name| name != "expiration")
            })
        })
        .collect()
}

/// A circle of `size` members on `relay`, the first its admin.
async fn circle(size: usize, relay: &ScriptedRelay) -> (Vec<Member>, GroupId) {
    let (clocks, circles): (Vec<_>, Vec<_>) = (0..size)
        .map(|_| Member::new())
        .map(|member| (member.clock, member.at))
        .unzip();
    let CircleFixture { members, group } = setup_circle_of(circles, &[relay.url()]).await;
    let members = members
        .into_iter()
        .zip(clocks)
        .map(|(at, clock)| Member { at, clock })
        .collect();
    (members, group)
}

/// A circle of two on `relay`: its admin, and the joiner.
async fn pair(relay: &ScriptedRelay) -> (Member, Member, GroupId) {
    let (mut members, group) = circle(2, relay).await;
    let joiner = members.pop().expect("the joiner");
    (members.pop().expect("the admin"), joiner, group)
}

/// `admin` removes `gone`, and its commit.
async fn removes(admin: &Member, gone: &Member, group: &GroupId, relay: &ScriptedRelay) -> Event {
    let before = commits_on(relay).len();
    let _ = admin
        .at
        .circle
        .remove_members_driven(group, &[gone.at.pubkey_hex()])
        .await
        .expect("the removal is asked for");
    let mut sent = commits_on(relay).split_off(before);
    assert_eq!(sent.len(), 1, "premise: the removal is one commit");
    sent.pop().expect("the removal")
}

/// Whether each of the two reads what the other seals at its epoch.
async fn read_each_other(one: &Member, other: &Member, group: &GroupId) {
    for (sender, reader, latitude) in [(one, other, 1.5), (other, one, 2.5)] {
        let fix = sealed_by(&sender.at, group, latitude).await;
        let read = reader
            .at
            .circle
            .ingest_for_test(&fix)
            .await
            .expect("the location is taken in");
        assert!(
            has_fix(&read, &sender.at, latitude),
            "one of the circle does not read the other"
        );
    }
}

// ── The one self-update after a join ─────────────────────────────────────────

/// B joins. Full drives before catch-up make nothing; after it and MDK's
/// windows, exactly one self-update is sent and confirmed on the relay's
/// acknowledgement, and it completes what the join owed. A applies it, both
/// read each other, and no later drive makes another.
#[tokio::test(flavor = "multi_thread")]
async fn a_join_is_followed_by_exactly_one_self_update() {
    let relay = ScriptedRelay::start();
    let (admin, b, group) = pair(&relay).await;
    assert_eq!(
        b.post_join(&group).await,
        [MaintenancePhase::CatchUp],
        "premise: MDK recorded what the join owes"
    );
    assert!(
        admin.post_join(&group).await.is_empty(),
        "premise: the founder owes none"
    );

    b.plane_passes().await;
    b.makes_none(&relay).await;
    b.plane_passes().await;
    assert!(
        commits_on(&relay).is_empty() && staged(&b.at, &group).await.is_none(),
        "a self-update before catch-up"
    );
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::CatchUp]);

    b.caught_up(&group).await;
    let (before, leaf) = (epoch(&b.at, &group), b.leaf_rotated_at(&group).await);
    let made = b.makes_one(&relay).await;
    settle(&b.at, &group).await;
    assert_eq!(epoch(&b.at, &group), before + 1);
    assert!(staged(&b.at, &group).await.is_none(), "it is confirmed");
    assert!(
        b.leaf_rotated_at(&group).await > leaf,
        "it did not rotate the leaf the joiner came in with"
    );
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);

    takes_in(&admin.at, &group, &[made]).await;
    assert_eq!(epoch(&admin.at, &group), before + 1);
    read_each_other(&admin, &b, &group).await;
    b.makes_none(&relay).await;
}

/// Not before the 15 s grace after the end of stored events and the 60 s
/// quiet window after it, which an epoch change starts again, and no later
/// than the largest jitter allows. Each drive names when to come back, and
/// coming back at those instants alone is enough: nothing else makes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_join_self_update_waits_out_grace_quiet_and_jitter_without_a_timer() {
    let relay = ScriptedRelay::start();
    let (members, group) = circle(3, &relay).await;
    let [admin, b, gone] = members.as_slice() else {
        panic!("three members");
    };
    let removal = removes(admin, gone, &group, &relay).await;
    let others = commits_on(&relay).len();
    b.caught_up(&group).await;
    b.resume(0).await;
    let caught_up = b.clock.passed();
    for _ in 0..74 {
        b.resume(SECOND_MS).await;
    }
    assert_eq!(
        commits_on(&relay).len(),
        others,
        "made before the grace and the quiet window had both passed"
    );

    // The epoch change a second before the quiet window would have ended.
    takes_in(&b.at, &group, &[removal]).await;
    let changed = b.clock.passed();
    assert_eq!(changed, caught_up + GRACE_MS + QUIET_MS - SECOND_MS);
    let mut wait = 0;
    for _ in 0..DRIVES {
        let drive = b.drives(wait).await;
        if commits_on(&relay).len() > others {
            break;
        }
        wait = drive
            .maintenance_after_ms
            .expect("a drive that made nothing yet names when to come back");
    }

    assert_eq!(commits_on(&relay).len(), others + 1, "never made");
    let made = b.clock.passed();
    assert!(
        made >= changed + QUIET_MS,
        "within a minute of the epoch change"
    );
    assert!(
        made <= changed + GRACE_MS + QUIET_MS + JITTER_MAX_MS + 2 * SECOND_MS,
        "long after its windows had passed"
    );
}

/// B's post-join self-update is confirmed, then the admin's removal made at
/// the same epoch arrives: privileged, it wins, and takes B's back. What the
/// join owes is owed again, and B makes a fresh one. In a second circle a
/// repair B asked for first is the self-update owed, and none follows it.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_post_join_self_update_is_made_again_and_a_repair_satisfies_it() {
    let relay = ScriptedRelay::start();
    let (members, group) = circle(3, &relay).await;
    let [admin, b, gone] = members.as_slice() else {
        panic!("three members");
    };
    b.caught_up(&group).await;
    let lost = b.makes_one(&relay).await;
    settle(&b.at, &group).await;
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);

    let removal = removes(admin, gone, &group, &relay).await;
    takes_in(&b.at, &group, &[removal]).await;
    assert!(
        roster(&b.at, &group) == roster(&admin.at, &group),
        "premise: the removal won"
    );
    b.caught_up(&group).await;
    let again = b.makes_one(&relay).await;
    assert!(again.id != lost.id, "the one taken back was sent again");
    settle(&b.at, &group).await;
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
    takes_in(&admin.at, &group, &[again]).await;
    read_each_other(admin, b, &group).await;

    let relay = ScriptedRelay::start();
    let (_admin, c, group) = pair(&relay).await;
    c.asks_for_a_repair(&group).await;
    c.caught_up(&group).await;
    c.makes_one(&relay).await;
    c.makes_none(&relay).await;
    assert_eq!(c.post_join(&group).await, [MaintenancePhase::Complete]);
}

/// B is removed before its self-update is due: it is owed no more, and
/// nothing is made.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_joiner_never_self_updates() {
    let relay = ScriptedRelay::start();
    let (admin, b, group) = pair(&relay).await;
    let removal = removes(&admin, &b, &group, &relay).await;
    takes_in(&b.at, &group, &[removal]).await;
    b.caught_up(&group).await;

    b.makes_none(&relay).await;

    assert!(staged(&b.at, &group).await.is_none());
}

// ── A kill ───────────────────────────────────────────────────────────────────

/// Ends `member`'s process, leaving its staged commit with no record of its
/// sending, as a kill between the engine's write of it and the record does.
async fn killed_before_the_record(member: Member, group: &GroupId) -> ClosedMemberOn {
    let records = records_of(&member.at, group).await;
    assert_eq!(records.len(), 1, "premise: the staged commit has a record");
    let closed = member.at.closed();
    let store = store_of(&closed);
    for record in &records {
        store
            .delete_outbound_fanout(record.message_id())
            .expect("the record is taken out");
    }
    drop(store);
    ClosedMemberOn {
        closed,
        clock: member.clock,
    }
}

/// The MLS store of a member whose process ended.
fn store_of(closed: &ClosedMember) -> storage_sqlite::SqliteAccountStorage {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = helpers::stranded::mls_db(closed.dir.path());
    storage_sqlite::SqliteAccountStorage::open_encrypted_with_options(
        db,
        &key,
        haven_core::nostr::mls::StorageConfig::test_storage_options(),
    )
    .expect("the store opens")
}

/// Makes the stores an earlier version's: none of this one's sessions ever
/// opened them.
fn of_an_earlier_version(closed: &ClosedMember) {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let circles = rusqlite::Connection::open(closed.dir.path().join(CIRCLES_DB_FILENAME))
        .expect("the circle store opens");
    let unmarked = circles
        .execute(
            "DELETE FROM user_settings WHERE key = 'mdk_v024_upgraded'",
            [],
        )
        .expect("the mark is taken out");
    assert_eq!(unmarked, 1, "premise: this version had opened them");
}

/// A member whose process ended, and its clock.
struct ClosedMemberOn {
    closed: ClosedMember,
    clock: Arc<StillClock>,
}

impl ClosedMemberOn {
    fn opened(self) -> Member {
        Member::over(self.closed, self.clock)
    }
}

/// B's self-update, sent on a connection the relay closed unanswered: staged,
/// and pending.
async fn stages_one_unanswered(b: &Member, relay: &ScriptedRelay, group: &GroupId) -> Event {
    let sent: Arc<Mutex<Option<Event>>> = Arc::default();
    relay.on_publish({
        let sent = Arc::clone(&sent);
        move |event| {
            *sent.lock().expect("the event") = Some(event.clone());
            Verdict::HangUp
        }
    });
    for _ in 0..DRIVES {
        b.resume(A_WAIT_MS).await;
        if sent.lock().expect("the event").is_some() {
            break;
        }
    }
    relay.on_publish(|_| Verdict::Keep);
    assert!(
        staged(&b.at, group).await.is_some(),
        "premise: the self-update is pending"
    );
    let event = sent.lock().expect("the event").take();
    event.expect("premise: it was sent")
}

/// A self-update a kill left staged with no record in an earlier version —
/// the engine wrote its durable evolution, the process died before the record
/// of its sending — is cleared at the upgrade's open: nothing pending, nothing
/// handed out to be sent, and the user told nothing, because nobody asked for
/// it. It is still owed, and the next caught-up drives make a fresh one.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_update_a_kill_left_without_its_record_is_cleared_at_the_open_and_made_again() {
    let relay = ScriptedRelay::start();
    let (admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    let (before, leaf) = (epoch(&b.at, &group), b.leaf_rotated_at(&group).await);
    let killed = stages_one_unanswered(&b, &relay, &group).await;
    assert_eq!(
        b.unfinished_evolutions(&group).await,
        1,
        "premise: the engine keeps the self-update it staged"
    );
    let closed = killed_before_the_record(b, &group).await;
    of_an_earlier_version(&closed.closed);
    let offers = relay.offers();

    // The open's clear, under in-process log capture: it names nothing.
    let mut reopened = None;
    let lines = helpers::capture_haven_log(async {
        reopened = Some(closed.opened());
    })
    .await;
    let b = reopened.expect("the member reopened");
    helpers::assert_some_line_from(&lines, "haven_core");
    helpers::assert_no_needles(
        &helpers::haven_core_lines(&lines),
        &[
            hex::encode(group.as_slice()).as_str(),
            hex::encode(helpers::drive::ngid(&b.at, &group)).as_str(),
            b.at.pubkey_hex().as_str(),
            killed.id.to_hex().as_str(),
            relay.url(),
        ],
    );
    assert!(
        staged(&b.at, &group).await.is_none(),
        "nothing is left pending"
    );
    assert_eq!(
        b.unfinished_evolutions(&group).await,
        0,
        "no self-update survives the open without its record"
    );
    b.makes_none(&relay).await;
    assert_eq!(relay.offers(), offers, "something restored was sent");
    assert_eq!(epoch(&b.at, &group), before);
    assert_eq!(b.leaf_rotated_at(&group).await, leaf);
    assert!(
        !b.told(&group).contains(&ChangeNote::ChangeUndone),
        "nobody asked for it, so nobody is told it was undone"
    );

    b.caught_up(&group).await;
    let commit = b.makes_one(&relay).await;
    settle(&b.at, &group).await;
    assert!(commit.id != killed.id, "the cleared one was sent");
    assert!(b.leaf_rotated_at(&group).await > leaf);
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
    assert!(!b.told(&group).contains(&ChangeNote::ChangeUndone));
    takes_in(&admin.at, &group, &[commit]).await;
    read_each_other(&admin, &b, &group).await;
}

/// The same kill inside a repair the user asked an earlier version for, whose
/// mark still stands: the user is told it was undone, and the mark ends with
/// the open.
#[tokio::test(flavor = "multi_thread")]
async fn a_repair_a_kill_left_without_its_record_is_told_undone_at_the_open() {
    let relay = ScriptedRelay::start();
    let (_admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    stages_one_unanswered(&b, &relay, &group).await;
    let closed = killed_before_the_record(b, &group).await;
    of_an_earlier_version(&closed.closed);
    let notes = closed.closed.balky_notes();
    assert!(notes.kept.mark_repair(&group, true), "premise: marked");
    drop(notes);

    let b = closed.opened();
    b.resume(0).await;

    assert!(staged(&b.at, &group).await.is_none());
    assert_eq!(b.unfinished_evolutions(&group).await, 0);
    assert!(
        b.told(&group).contains(&ChangeNote::ChangeUndone),
        "the user asked for the repair, so they are told it was undone"
    );
    let closed = b.at.closed();
    assert_eq!(
        closed.balky_notes().kept.repair_marked(&group),
        Some(false),
        "the mark outlived the open"
    );
}

/// The same kill in this version: the engine kept the commit it staged, so it
/// is not given up. The same bytes are sent again, once, and complete what
/// the join owed.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_update_a_kill_left_without_its_record_is_sent_again_unchanged() {
    let relay = ScriptedRelay::start();
    let (admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    let killed = stages_one_unanswered(&b, &relay, &group).await;

    let b = killed_before_the_record(b, &group).await.opened();
    b.caught_up(&group).await;
    let sent = b.makes_up_to_one(&relay).await;
    assert!(
        sent.as_json() == killed.as_json(),
        "another commit was made beside the one the engine kept"
    );
    settle(&b.at, &group).await;
    assert_eq!(b.unfinished_evolutions(&group).await, 0);
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
    b.makes_none(&relay).await;
    assert!(!b.told(&group).contains(&ChangeNote::ChangeUndone));
    takes_in(&admin.at, &group, &[sent]).await;
    read_each_other(&admin, &b, &group).await;
}

/// (a) The self-update is staged and no relay answers; after a restart the
/// same bytes are sent again, the acknowledgement completes what the join
/// owed, and no second is made.
/// (b) The circle holds a commit of B's own when the self-update falls due:
/// none is made beside it, before and after a restart, and what is then sent
/// is that commit again.
#[tokio::test(flavor = "multi_thread")]
async fn a_join_during_pending_publish_still_self_updates_after_restart() {
    let relay = ScriptedRelay::start();
    let (admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    let sent = stages_one_unanswered(&b, &relay, &group).await;
    assert!(
        b.post_join(&group).await != [MaintenancePhase::Complete],
        "premise: no relay acknowledged it"
    );

    let b = b.reopen();
    b.resume(HOUR_MS).await;
    let resent = commits_on(&relay);
    assert!(
        resent.len() == 1 && resent[0].as_json() == sent.as_json(),
        "the same bytes are sent again, and nothing else"
    );
    settle(&b.at, &group).await;
    b.resume(SECOND_MS).await;
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
    b.caught_up(&group).await;
    b.makes_none(&relay).await;
    takes_in(&admin.at, &group, &resent).await;
    read_each_other(&admin, &b, &group).await;

    let relay = ScriptedRelay::start();
    let (members, group) = circle(2, &relay).await;
    let (clocks, circles): (Vec<_>, Vec<_>) = members
        .into_iter()
        .map(|member| (member.clock, member.at))
        .unzip();
    let fx = CircleFixture {
        members: circles,
        group: group.clone(),
    };
    helpers::stranded::co_admin(&fx, &relay).await;
    let mut members = fx.members;
    let b = Member {
        at: members.pop().expect("the joiner"),
        clock: Arc::clone(&clocks[1]),
    };
    let other = ScriptedRelay::start();
    helpers::drive::stage_relays(&b.at, &group, &relay, &[relay.url(), other.url()]).await;
    relay.on_publish(|_| Verdict::HangUp);
    let own = records_of(&b.at, &group).await;
    b.caught_up(&group).await;
    for _ in 0..DRIVES {
        b.resume(A_WAIT_MS).await;
    }
    let b = b.reopen();
    b.caught_up(&group).await;
    for _ in 0..DRIVES {
        b.resume(A_WAIT_MS).await;
    }
    let held = records_of(&b.at, &group).await;
    assert!(
        own.len() == 1 && held.len() == 1 && own[0].message_id() == held[0].message_id(),
        "a self-update was made beside the commit the circle already holds"
    );

    relay.on_publish(|_| Verdict::Keep);
    b.clock.step(HOUR_MS);
    let confirmed = b.makes_one(&relay).await;
    assert!(
        confirmed.id.as_bytes() == own[0].message_id().as_slice(),
        "what was sent is not the pending commit, alone"
    );
    assert!(staged(&b.at, &group).await.is_none(), "it is confirmed");
}

// ── Refused ──────────────────────────────────────────────────────────────────

/// Has `relay` refuse every commit as a device whose clock is wrong is, and
/// answers when `clock` read each.
fn refuses_noting(relay: &ScriptedRelay, clock: &Arc<StillClock>) -> Arc<Mutex<Vec<u64>>> {
    let made: Arc<Mutex<Vec<u64>>> = Arc::default();
    relay.on_publish({
        let (made, clock) = (Arc::clone(&made), Arc::clone(clock));
        move |_| {
            made.lock().expect("the offers").push(clock.passed());
            Verdict::Refuse("invalid: created_at too far from now".to_owned())
        }
    });
    made
}

/// A post-join self-update the circle's relay refuses is made again only
/// after the wait its refusal earned, doubling from a minute, however often
/// the app drives; each drive inside a wait asks to come back. Once the relay
/// takes one, nothing more is made.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_post_join_self_update_is_made_again_only_after_a_doubling_wait() {
    let relay = ScriptedRelay::start();
    let (_admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    let made = refuses_noting(&relay, &b.clock);

    let mut asked_back = true;
    while b.clock.passed() < HOUR_MS {
        let drive = b.drives(5 * SECOND_MS).await;
        asked_back &= drive.maintenance_after_ms.is_some() || drive.retry_after_ms.is_some();
    }

    let made = made.lock().expect("the offers").clone();
    assert!(
        (2..=7).contains(&made.len()),
        "an hour of refusals made {} self-updates, not a doubling few",
        made.len()
    );
    for (k, pair) in made.windows(2).enumerate() {
        assert!(
            pair[1] - pair[0] >= REFUSED_WAIT_MS << k,
            "self-update {} came before the wait its refusal earned",
            k + 2
        );
    }
    assert!(asked_back, "a drive inside a wait did not ask to come back");

    relay.on_publish(|_| Verdict::Keep);
    // Past the longest wait there is.
    b.resume(HOUR_MS).await;
    b.makes_up_to_one(&relay).await;
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
    b.makes_none(&relay).await;
}

/// While a refused post-join self-update waits out its refusal's wait, the
/// circle's recovery read says nothing holds it: no eviction is owed, so it
/// is not a departure due, and its locations go out.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_self_updates_wait_is_not_read_as_a_departure_due() {
    let relay = ScriptedRelay::start();
    let (_admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    let made = refuses_noting(&relay, &b.clock);
    for _ in 0..DRIVES {
        b.resume(A_WAIT_MS).await;
        if !made.lock().expect("the offers").is_empty() {
            break;
        }
    }
    assert_eq!(
        made.lock().expect("the offers").len(),
        1,
        "premise: the self-update was refused"
    );
    b.clock.step(SECOND_MS);
    for foreground in [true, false] {
        assert!(
            b.at.circle
                .circle_recovery_for_test(&group, foreground)
                .await
                .expect("the recovery read")
                .is_none(),
            "a refused self-update's wait was read as holding the circle"
        );
    }
    relay.on_publish(|_| Verdict::Keep);
    sealed_by(&b.at, &group, 1.0).await;
}

// ── Never by a wake, a queue or time ─────────────────────────────────────────

/// Over 48 hours no wake makes a self-update for a caught-up joiner whose
/// windows have long passed: not one that only finishes, nor a background
/// drive or catch-up where sharing may not resume by itself. One that may
/// send as the app in front does makes it, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_join_self_update_is_never_made_outside_a_full_drive() {
    let relay = ScriptedRelay::start();
    let (_admin, b, group) = pair(&relay).await;
    let relays = RelayManager::new();
    let sends = |permitted| BackgroundSends {
        permitted,
        window: None,
        epoch: b.clock.latch.epoch(),
    };
    b.caught_up(&group).await;
    for hour in 1..=48 {
        b.clock.step(HOUR_MS);
        let _ = finishes(&b.at).await;
        let wake = b.at.circle.drive_background(sends(false)).await;
        assert!(wake.is_ok(), "a hold");
        if hour % 6 == 0 {
            let _ = run_catchup_in_background(&b.at.circle, &relays, 20, sends(false)).await;
            b.at.host().mark_caught_up(&group);
        }
    }
    assert!(
        commits_on(&relay).is_empty(),
        "a wake that may not send made a self-update"
    );
    assert!(staged(&b.at, &group).await.is_none(), "nor staged one");

    for _ in 0..DRIVES {
        b.clock.step(A_WAIT_MS);
        let wake = b.at.circle.drive_background(sends(true)).await;
        assert!(wake.is_ok(), "a hold");
    }
    assert_eq!(commits_on(&relay).len(), 1, "one self-update is made");
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
}

/// An outsider floods the circle with envelopes nobody can open while B's
/// self-update is due, and a commit gives each of them another try: however
/// the engine orders that work, one self-update is made in all.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_update_due_during_a_flood_is_made_once() {
    let relay = ScriptedRelay::start();
    let (members, group) = circle(3, &relay).await;
    let [admin, b, gone] = members.as_slice() else {
        panic!("three members");
    };
    let like = sealed_by(&admin.at, &group, 1.0).await;
    b.caught_up(&group).await;
    b.resume(0).await;
    helpers::stranded::fill_the_deferral_store(&b.at, &group, &like).await;
    let removal = removes(admin, gone, &group, &relay).await;
    b.at.circle
        .ingest_for_test(&removal)
        .await
        .expect("the removal is taken in");
    b.at.clocks.pass_the_window();

    let made = b.makes_one(&relay).await;
    b.makes_none(&relay).await;

    settle(&b.at, &group).await;
    assert_eq!(b.post_join(&group).await, [MaintenancePhase::Complete]);
    assert_eq!(b.unfinished_evolutions(&group).await, 0);
    takes_in(&admin.at, &group, &[made]).await;
    read_each_other(admin, b, &group).await;
}

/// A device in two circles owes two post-join self-updates: one drive makes
/// one, and the other is made at least a gap drawn from 2 to 30 s later on
/// the clock that makes them, so the two commits never share a second
/// (`INV-R-PER-CIRCLE-PUBLISH-DECORRELATED`).
#[tokio::test(flavor = "multi_thread")]
async fn the_upgrade_burst_makes_one_self_update_a_resume_and_spaces_the_next() {
    let (first, second) = (ScriptedRelay::start(), ScriptedRelay::start());
    let (founder, b) = (CircleMember::new(), Member::new());
    let groups = [
        helpers::found_circle(&founder, &[&b.at], &[first.url()]).await,
        helpers::found_circle(&founder, &[&b.at], &[second.url()]).await,
    ];
    for group in &groups {
        b.caught_up(group).await;
    }
    let made = || (commits_on(&first).len(), commits_on(&second).len());
    for _ in 0..DRIVES {
        b.resume(A_WAIT_MS).await;
        if made() != (0, 0) {
            break;
        }
    }
    assert!(
        matches!(made(), (1, 0) | (0, 1)),
        "one drive makes one circle's self-update"
    );

    b.resume(GAP_MS.start() - 1).await;
    let (one, other) = made();
    assert_eq!(one + other, 1, "inside the gap");
    b.makes_one(if one == 0 { &first } else { &second }).await;
    assert_eq!(made(), (1, 1), "the other circle's, once the gap is over");
    for group in &groups {
        settle(&b.at, group).await;
        assert_eq!(b.post_join(group).await, [MaintenancePhase::Complete]);
    }
}

/// How often the 30-day test ticks, in hours. Every wake kind still runs
/// every day.
const TICK_HOURS: u64 = 4;

/// No wake and no amount of elapsed time ever authors a self-update. Founder
/// A and joiner B, 30 days. B's one post-join self-update is made at day 0;
/// from then on, through fixes of both, full and finish-only drives, a
/// foreground catch-up sweep every six hours or so, a `KeyPackage` tick daily
/// and a flood of envelopes nobody can open, B's commits and its epoch stay
/// exactly as they were, no obligation but the joiner's post-join ever
/// exists, and no circle is enrolled in periodic rotation. A user's repair at
/// day 30 adds exactly one.
#[tokio::test(flavor = "multi_thread")]
async fn no_wake_or_elapsed_time_ever_authors_a_self_update() {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    let (admin, b, group) = pair(&relay).await;
    b.at.circle
        .add_user_relay(relay.url(), RelayType::KeyPackage)
        .expect("an own relay");
    let relays = RelayManager::new();
    b.caught_up(&group).await;
    let post_join = b.makes_one(&relay).await;
    settle(&b.at, &group).await;
    takes_in(&admin.at, &group, &[post_join]).await;
    let settled = epoch(&b.at, &group);
    assert_eq!(epoch(&admin.at, &group), settled, "premise");
    admin.clock.step(b.clock.passed() - admin.clock.passed());

    let per_day = 24 / TICK_HOURS;
    for tick in 1..=30 * per_day {
        for member in [&admin, &b] {
            member.clock.step(TICK_HOURS * HOUR_MS);
        }
        let latitude = f64::from(u32::try_from(tick).expect("ticks")) * 0.001;
        let from_admin = sealed_by(&admin.at, &group, latitude).await;
        let read =
            b.at.circle
                .ingest_for_test(&from_admin)
                .await
                .expect("read");
        assert!(has_fix(&read, &admin.at, latitude), "tick {tick}");
        sealed_by(&b.at, &group, latitude).await;
        b.caught_up(&group).await;
        b.resume(0).await;
        let _ = finishes(&b.at).await;
        if tick % 2 == 0 {
            let _ = run_catchup_in_foreground(&b.at.circle, &relays, 20).await;
        }
        if tick % per_day == 0 {
            b.at.circle
                .maintain_key_package()
                .await
                .expect("the daily KeyPackage tick");
        }
        if tick == 10 * per_day {
            for index in 0..64 {
                let flood = helpers::stranded::unopenable(&from_admin, index);
                let _ = b.at.circle.ingest_for_test(&flood).await;
            }
        }
    }

    assert_eq!(commits_on(&relay).len(), 1, "a wake or time made a commit");
    assert_eq!(epoch(&b.at, &group), settled, "the epoch moved");
    for (member, owed) in [(&admin, 0), (&b, 1)] {
        let status = member.status(&group).await;
        assert_eq!(status.obligations.len(), owed);
        assert!(
            status.obligations.iter().all(|owed| {
                owed.trigger == MaintenanceTrigger::PostJoin
                    && owed.phase == MaintenancePhase::Complete
            }),
            "an obligation other than the joiner's post-join"
        );
        assert!(
            status.state.is_some_and(
                |state| !state.periodic_enrolled && state.next_periodic_rotation_at.is_none()
            ),
            "a circle was enrolled in periodic rotation"
        );
    }

    b.asks_for_a_repair(&group).await;
    b.makes_one(&relay).await;
}

// ── The repair ───────────────────────────────────────────────────────────────

/// Two members repair at one epoch and take each other's commit in: both
/// settle on one epoch and one roster and read each other. Neither repairs
/// again on its own, and asked again at once both are declined.
#[tokio::test(flavor = "multi_thread")]
async fn two_members_repairing_at_once_converge_on_one_branch() {
    let relay = ScriptedRelay::start();
    let (admin, b, group) = pair(&relay).await;
    b.caught_up(&group).await;
    let post_join = b.makes_one(&relay).await;
    settle(&b.at, &group).await;
    takes_in(&admin.at, &group, &[post_join]).await;
    let start = epoch(&admin.at, &group);
    assert_eq!(epoch(&b.at, &group), start, "premise");

    let mut repairs = Vec::new();
    for member in [&admin, &b] {
        member.caught_up(&group).await;
        member.asks_for_a_repair(&group).await;
        repairs.push(member.makes_one(&relay).await);
    }
    takes_in(&admin.at, &group, &repairs[1..]).await;
    takes_in(&b.at, &group, &repairs[..1]).await;
    for member in [&admin, &b] {
        settle(&member.at, &group).await;
    }

    assert_eq!(epoch(&admin.at, &group), start + 1);
    assert_eq!(epoch(&b.at, &group), start + 1, "one branch, one epoch");
    assert!(
        roster(&admin.at, &group) == roster(&b.at, &group),
        "the two hold different rosters"
    );
    read_each_other(&admin, &b, &group).await;

    // Asked again at the device's real time, as the app asks: the epoch
    // change both just applied holds it.
    let now = u64::try_from(unix_now_secs()).expect("after 1970");
    for (who, member) in [("admin", &admin), ("joiner", &b)] {
        let asked = member
            .at
            .circle
            .repair_epoch_rotation(&group, now)
            .await
            .expect("the repair is judged");
        assert!(
            matches!(asked, haven_core::circle::RepairOutcome::Skipped(_)),
            "{who}'s repair is made again at once"
        );
    }
}

impl Member {
    /// When MDK last saw this device's leaf in the circle rotate.
    async fn leaf_rotated_at(&self, group: &GroupId) -> Option<cgka_traits::Timestamp> {
        self.status(group)
            .await
            .state
            .and_then(|state| state.last_own_leaf_rotation_at)
    }

    /// How many commits of its own the engine keeps as staged and not ended.
    async fn unfinished_evolutions(&self, group: &GroupId) -> usize {
        use cgka_traits::maintenance::GroupEvolutionPhase as Phase;
        self.status(group)
            .await
            .evolutions
            .iter()
            .filter(|kept| {
                matches!(
                    kept.phase,
                    Phase::Preparing | Phase::Prepared | Phase::Attempting
                )
            })
            .count()
    }

    fn told(&self, group: &GroupId) -> Vec<ChangeNote> {
        self.at.circle.change_notice(group).notes
    }

    /// Drives on until the relay that takes commits again holds the one owed.
    async fn makes_up_to_one(&self, relay: &ScriptedRelay) -> Event {
        for _ in 0..DRIVES {
            if !commits_on(relay).is_empty() {
                break;
            }
            self.resume(A_WAIT_MS).await;
        }
        let mut held = commits_on(relay);
        assert_eq!(held.len(), 1, "one self-update is made");
        held.pop().expect("the self-update")
    }
}
