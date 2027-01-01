//! A commit's record across the end of a process, and what every open settles
//! before anything can be sent (Security Rules 13 and 14).
//!
//! A test ends a process by dropping a call half way, by ending it inside
//! MDK's own staging, or by closing the member, and opens the same stores
//! again. Every relay is a loopback one whose answers the test scripts; time
//! passes on the members' injected clocks.

mod helpers;

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use cgka_traits::maintenance::WallClock;
use cgka_traits::{
    MemberId, MessageId, OutboundFanout, OutboundFanoutStorage, OutboundIntentStorage,
    QueuedOutboundIntent,
};
use futures::FutureExt;
use haven_core::circle::{CircleConfig, CircleManager, MemberKeyPackage, CIRCLES_DB_FILENAME};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    own_commit_intents_for_test, set_engine_write_fault_for_test, EngineWrite, StorageConfig,
};
use haven_core::nostr::mls::types::{GroupId, MessageState, SendIntent};
use haven_core::nostr::mls::{owns_event, ChangeNote, CommitNotes, SessionHeld};
use haven_core::relay::fanout::{EvolutionStatus, LocationSeal, SendHeld};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{set_discovery_relays_for_test, RelayError, RelayManager};
use nostr::prelude::Event;
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::watch;

use helpers::drive::{
    epoch, finishes, group_messages, has_fix, reads, records_of, roster, sealed_by, settle,
    stage_relays, staged, stored_fix, takes_in, MemberClocks, HOUR_MS, MINUTE_MS, SECOND_MS,
};
use helpers::removals::held;
use helpers::stranded::{co_admin, mls_db, parks, split, state_of};
use helpers::{
    assert_no_needles, capture_haven_log, create_key_package_event, found_circle, haven_core_lines,
    setup_circle, CircleFixture, CircleMember, ClosedMember,
};

const LATITUDE: f64 = 7.0;
const MINUTES_5: u64 = 5 * MINUTE_MS;

// ── Support ──────────────────────────────────────────────────────────────────

/// The process's discovery plane, a loopback relay: whatever a drive looks up,
/// it asks nobody else.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

async fn circle_on(size: usize, relays: &[&ScriptedRelay]) -> CircleFixture {
    let ways: Vec<&str> = relays.iter().map(|relay| relay.url()).collect();
    circle_at(size, &ways).await
}

async fn circle_at(size: usize, ways: &[&str]) -> CircleFixture {
    LazyLock::force(&DISCOVERY);
    setup_circle(size, ways).await
}

fn refuses(relay: &ScriptedRelay, words: &'static str) {
    relay.on_publish(move |_| Verdict::Refuse(words.to_owned()));
}

/// `relay` answers nothing until the process that asked has ended, and tells
/// the test each time it is handed an event.
struct Unanswered {
    never: watch::Sender<bool>,
    arrivals: tokio::sync::mpsc::UnboundedReceiver<Event>,
}

impl Unanswered {
    fn on(relay: &ScriptedRelay, then: fn() -> Verdict) -> Self {
        let (never, waiting) = watch::channel(false);
        let (arrived, arrivals) = tokio::sync::mpsc::unbounded_channel();
        relay.on_publish(move |event| {
            let _ = arrived.send(event.clone());
            Verdict::HoldThen(waiting.clone(), Box::new(then()))
        });
        Self { never, arrivals }
    }

    /// Runs `call` until the relay holds what it sent, unanswered.
    async fn reached_by<T>(&mut self, call: &mut (impl Future<Output = T> + Unpin)) -> Event {
        tokio::select! {
            biased;
            _ = call => panic!("the call ended before its relay answered"),
            event = self.arrivals.recv() => event.expect("the relay runs"),
        }
    }

    fn answer(&self) {
        let _ = self.never.send(true);
    }
}

/// `by` passes, and the app comes to the front.
async fn later(member: &CircleMember, by_ms: u64) {
    member.clocks.advance(Duration::from_millis(by_ms));
    let drive = member.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the drive was refused");
}

async fn removal(member: &CircleMember, group: &GroupId, of: &CircleMember) -> EvolutionStatus {
    member
        .circle
        .remove_members_driven(group, &[of.pubkey_hex()])
        .await
        .expect("the removal is asked for")
        .status
}

fn relays_of(member: &CircleMember, group: &GroupId) -> Vec<String> {
    let mut relays = member
        .host()
        .read_groups(|groups| groups.group_routing(group))
        .expect("the routing is read")
        .1;
    relays.sort_unstable();
    relays
}

async fn nothing_is_left(member: &CircleMember, group: &GroupId) -> bool {
    staged(member, group).await.is_none() && records_of(member, group).await.is_empty()
}

fn told(member: &CircleMember, group: &GroupId) -> Vec<ChangeNote> {
    member.circle.change_notice(group).notes
}

/// What holds the location `member` asks to send now, or `None` when it was
/// sealed and sent.
async fn seal_held(member: &CircleMember, group: &GroupId) -> Option<SendHeld> {
    let fix = LocationMessage::new(51.5, -0.12);
    let sealed = member
        .circle
        .seal_location_driven(group, &fix, DriveMode::FinishOnly, 0)
        .await
        .expect("the send runs");
    match sealed.seal {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

/// The way to a relay: shut, every dial meets a closed socket, so nothing a
/// member sends can have been read.
struct Door {
    way: String,
    open: Arc<AtomicBool>,
    /// The dials that met it shut.
    shut_out: Arc<AtomicUsize>,
}

impl Door {
    async fn to(relay: &ScriptedRelay) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let behind = relay.url().trim_start_matches("ws://").to_owned();
        let open = Arc::new(AtomicBool::new(true));
        let opened = Arc::clone(&open);
        let shut_out = Arc::new(AtomicUsize::new(0));
        let met_shut = Arc::clone(&shut_out);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !opened.load(Ordering::Acquire) {
                    met_shut.fetch_add(1, Ordering::AcqRel);
                    continue;
                }
                let behind = behind.clone();
                tokio::spawn(async move {
                    if let Ok(mut relay) = tokio::net::TcpStream::connect(behind).await {
                        let _ = tokio::io::copy_bidirectional(&mut caller, &mut relay).await;
                    }
                });
            }
        });
        Self {
            way: format!("ws://127.0.0.1:{port}"),
            open,
            shut_out,
        }
    }

    fn stands_open(&self, open: bool) {
        self.open.store(open, Ordering::Release);
    }
}

// ── A process that ends inside MDK's staging ─────────────────────────────────

/// A member's clocks, until armed; armed, it ends the process's work the
/// first time the time is read once an own-commit intent has been committed
/// beyond those there at the arming: after the staging, before the record.
struct KillAfterIntent {
    clocks: Arc<MemberClocks>,
    armed: Mutex<Option<(PathBuf, usize)>>,
    killed: AtomicBool,
}

impl KillAfterIntent {
    fn check(&self) {
        let mut armed = self.armed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((db, there)) = armed.as_ref() else {
            return;
        };
        let key = StorageConfig::test_sqlcipher_key().expect("the test key");
        if own_commit_intents_for_test(db, &key).is_ok_and(|now| now > *there) {
            *armed = None;
            drop(armed);
            self.killed.store(true, Ordering::Release);
            panic!("the process is killed");
        }
    }
}

impl WallClock for KillAfterIntent {
    fn now(&self) -> cgka_traits::Timestamp {
        self.check();
        self.clocks.now()
    }

    fn now_ms(&self) -> u64 {
        self.check();
        self.clocks.now_ms()
    }
}

/// `member`'s process ends in `change`, after MDK staged its commit and
/// before the commit's record. Its stores are handed back.
async fn killed_in(member: CircleMember, change: SendIntent) -> ClosedMember {
    let ClosedMember { keys, dir, clocks } = member.closed();
    let clock = Arc::new(KillAfterIntent {
        clocks: Arc::clone(&clocks),
        armed: Mutex::default(),
        killed: AtomicBool::new(false),
    });
    let mut options = clocks.options();
    options.wall = Arc::clone(&clock) as Arc<dyn WallClock>;
    let circle = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        Arc::default(),
        options,
    )
    .expect("the member's stores open");

    let (db, key) = mls_db(dir.path());
    let there = own_commit_intents_for_test(&db, &key).expect("counted");
    *clock.armed.lock().expect("the arming") = Some((db, there));
    let mut drive = circle.host().drive().await.expect("a hold");
    let ended = AssertUnwindSafe(drive.send_host_change(change))
        .catch_unwind()
        .await;
    drop(drive);
    assert!(
        ended.is_err() && clock.killed.load(Ordering::Acquire),
        "premise: the process ended between the staging and the record"
    );
    drop(circle);
    ClosedMember { keys, dir, clocks }
}

fn removes(group: &GroupId, member: &CircleMember) -> SendIntent {
    SendIntent::RemoveMembers {
        group_id: group.clone(),
        members: vec![MemberId::new(member.keys.public_key().to_bytes())],
    }
}

// ── A store an earlier release left ──────────────────────────────────────────

/// `member`'s stores as an earlier release may leave them for the first open
/// after an update: `records` and queued `changes` stored beside what is
/// there, and the mark that the update's open has run gone.
fn before_the_update(
    member: ClosedMember,
    records: &[OutboundFanout],
    changes: &[(&GroupId, SendIntent)],
) -> ClosedMember {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let store = SqliteAccountStorage::open_encrypted(&db, &key).expect("the MLS store opens");
    for record in records {
        store
            .put_outbound_fanout(record)
            .expect("a record is stored");
    }
    for ((group, intent), id) in changes.iter().zip(1_u8..) {
        store
            .put_queued_outbound_intent(&QueuedOutboundIntent {
                id: MessageId::new(vec![id; 32]),
                group_id: (*group).clone(),
                intent: intent.clone(),
                created_at_ms: 1,
                reissue_attempts: 0,
            })
            .expect("a change is queued");
    }
    drop(store);
    let circles = rusqlite::Connection::open(member.dir.path().join(CIRCLES_DB_FILENAME))
        .expect("the circle store opens");
    let cleared = circles
        .execute(
            "DELETE FROM user_settings WHERE key = 'mdk_v024_upgraded'",
            [],
        )
        .expect("the mark is cleared");
    assert_eq!(cleared, 1, "premise: the first open left its mark");
    member
}

/// How many changes `member`'s engine holds queued for `group`.
fn queued(dir: &std::path::Path, group: &GroupId) -> usize {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(dir);
    SqliteAccountStorage::open_encrypted(&db, &key)
        .expect("the MLS store opens")
        .list_queued_outbound_intents(group)
        .expect("the queue is read")
        .len()
}

// ── The process ends with a commit under way ─────────────────────────────────

/// The process dies after the commit was handed to its relays and before any
/// answer was stored. The next finds it still staged under the same record,
/// no refusal undoes it, the bytes sent again are the same, and the relay
/// that stored it applies it.
#[tokio::test(flavor = "multi_thread")]
async fn a_hard_kill_after_send_restores_pending_publish_and_retries_the_same_bytes() {
    let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = circle_on(3, &[&one, &two]).await;
    let (admin, others, group) = split(fx);
    let before = epoch(&admin, &group);
    let mut held_by = [
        Unanswered::on(&one, || Verdict::HangUp),
        Unanswered::on(&two, || Verdict::HangUp),
    ];
    let first = {
        let mut asking = Box::pin(removal(&admin, &group, &others[1]));
        let first = held_by[0].reached_by(&mut asking).await;
        assert!(
            held_by[1].reached_by(&mut asking).await == first,
            "another event was sent"
        );
        first
    };

    for relay in [&one, &two] {
        refuses(relay, "auth-required: who is this");
    }
    for unanswered in &held_by {
        unanswered.answer();
    }
    let again = [one.offers(), two.offers()];
    let mut reopened = None;
    let lines = capture_haven_log(async { reopened = Some(admin.reopen()) }).await;
    let admin = reopened.expect("reopened");
    assert_no_needles(
        &haven_core_lines(&lines),
        &[
            &hex::encode(group.as_slice()),
            &admin.pubkey_hex(),
            &first.id.to_hex(),
            one.url().trim_start_matches("ws://"),
        ],
    );
    for wait in [MINUTES_5, HOUR_MS] {
        later(&admin, wait).await;
        let standing = staged(&admin, &group).await.expect(
            "a commit a dead process may have delivered was rolled back, or did \
             not survive the process that staged it",
        );
        assert_eq!(standing.message_id.as_slice(), first.id.as_bytes());
        assert_eq!(state_of(&admin, &first), Some(MessageState::Sent));
        assert_eq!(epoch(&admin, &group), before);
    }
    assert!(
        one.offers() > again[0] && two.offers() > again[1],
        "premise: each relay refused it since",
    );

    one.on_publish(|_| Verdict::KeepSaying("duplicate: already have it".to_owned()));
    later(&admin, 2 * HOUR_MS).await;
    assert!(
        group_messages(&one).last() == Some(&first),
        "what was sent after the restart is not the recorded event, byte for byte",
    );
    assert_eq!(epoch(&admin, &group), before + 1);
    assert_eq!(roster(&admin, &group).len(), 2);
}

/// Two admins commit from one epoch; the second's relay stored its commit,
/// the acknowledgement never arrived and that device died. Opened again it
/// still holds the commit, sends the same bytes and applies it on the relay's
/// answer — so once each has the other's commit both settle on one branch,
/// whichever of the two keys is the lower.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_between_relay_ack_and_local_confirm_converges_on_one_branch() {
    for restarted_is_lower in [true, false] {
        let relay = ScriptedRelay::start();
        let branches = [ScriptedRelay::start(), ScriptedRelay::start()];
        let fx = circle_on(2, &[&relay]).await;
        co_admin(&fx, &relay).await;
        let (mut first, mut others, group) = split(fx);
        let mut second = others.remove(0);
        if (second.keys.public_key().to_bytes() < first.keys.public_key().to_bytes())
            != restarted_is_lower
        {
            std::mem::swap(&mut first, &mut second);
        }
        let moved = |branch: usize| [relay.url().to_owned(), branches[branch].url().to_owned()];

        let made = first
            .circle
            .update_circle_relays_driven(&group, &moved(0))
            .await
            .expect("the change is asked for");
        assert_eq!(made.status, EvolutionStatus::Confirmed);
        let first_commit = group_messages(&relay).pop().expect("the first commit");

        let mut unanswered = Unanswered::on(&relay, || Verdict::Keep);
        let second_commit = {
            let asked = moved(1);
            let mut asking = Box::pin(second.circle.update_circle_relays_driven(&group, &asked));
            unanswered.reached_by(&mut asking).await
        };
        let second = second.reopen();
        assert!(
            staged(&second, &group).await.is_some() && seal_held(&second, &group).await.is_some(),
            "after the kill the commit is no longer staged, or the circle's sends are open",
        );

        // The relay answers the same bytes: it already holds them.
        unanswered.answer();
        relay.on_publish(|_| Verdict::KeepSaying("duplicate: already have it".to_owned()));
        later(&second, MINUTES_5).await;
        assert!(nothing_is_left(&second, &group).await, "it was not applied");
        let mut asked = moved(1);
        asked.sort_unstable();
        assert!(relays_of(&second, &group) == asked, "nor its change");
        assert!(
            group_messages(&relay).last() == Some(&second_commit),
            "what the restarted device sent is not the event its relay holds",
        );

        // Each now receives the other's commit, as both are on the relay.
        for (member, commit) in [(&second, &first_commit), (&first, &second_commit)] {
            let _ = takes_in(member, &group, std::slice::from_ref(commit)).await;
            let _ = settle(member, &group).await;
        }
        let row = format!("restarted key lower: {restarted_is_lower}");
        assert_eq!(epoch(&first, &group), epoch(&second, &group), "{row}");
        assert!(
            relays_of(&first, &group) == relays_of(&second, &group),
            "the two devices kept two different commits ({row})",
        );
        let (from_first, from_second) = (
            sealed_by(&first, &group, LATITUDE).await,
            sealed_by(&second, &group, LATITUDE).await,
        );
        assert!(
            reads(&second, &from_first).await && reads(&first, &from_second).await,
            "one epoch, two branches ({row})",
        );
    }
}

/// A second circle of `admin`'s own, alone in it, on `relay`.
async fn solo_circle(admin: &CircleMember, way: &str) -> GroupId {
    admin
        .circle
        .create_circle(
            &admin.keys,
            Vec::new(),
            &CircleConfig::new("Solo").with_relays(vec![way.to_owned()]),
        )
        .await
        .expect("the circle is created")
        .circle
        .mls_group_id
}

/// The reference a reopened session restores for a staged commit is never
/// given to another: a commit staged afterwards in a second circle is its
/// own, and each circle's is applied by its own acknowledgement.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_pending_ref_never_collides_with_a_new_one() {
    let (one, two, moved) = (
        ScriptedRelay::start(),
        ScriptedRelay::start(),
        ScriptedRelay::start(),
    );
    let fx = circle_on(2, &[&one]).await;
    let (admin, _others, group) = split(fx);
    let elsewhere = solo_circle(&admin, two.url()).await;
    stage_relays(&admin, &group, &one, &[moved.url()]).await;
    let admin = admin.reopen();
    let restored = staged(&admin, &group).await.expect("restored");

    stage_relays(&admin, &elsewhere, &two, &[moved.url()]).await;
    let (kept, fresh) = (
        records_of(&admin, &group).await[0].pending_ref(),
        records_of(&admin, &elsewhere).await[0].pending_ref(),
    );
    assert!(kept.is_some() && fresh.is_some(), "premise: both pending");
    assert!(
        fresh != kept,
        "a new commit was given the reference a restored one holds",
    );
    let still = staged(&admin, &group).await.expect("still staged");
    assert!(
        still.message_id == restored.message_id,
        "the restored commit was replaced"
    );

    // Only the second circle's relay answers, then the first's.
    one.on_publish(|_| Verdict::HangUp);
    later(&admin, MINUTES_5).await;
    assert!(staged(&admin, &elsewhere).await.is_none());
    assert!(staged(&admin, &group).await.is_some(), "the other's answer");
    one.on_publish(|_| Verdict::Keep);
    later(&admin, HOUR_MS).await;
    for circle in [&group, &elsewhere] {
        assert!(nothing_is_left(&admin, circle).await);
        assert!(
            relays_of(&admin, circle) == [moved.url()],
            "the circle did not move"
        );
    }
}

// ── One session, one sender ──────────────────────────────────────────────────

/// A second isolate is a second thread of the same process. It cannot open
/// the store while the first holds it, and a call through the manager they
/// share waits for the drive under way: the relay is called once.
#[tokio::test(flavor = "multi_thread")]
async fn two_isolates_never_drive_one_fanout_concurrently() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, &[&relay]).await;
    let admin = fx.admin();
    let mut unanswered = Unanswered::on(&relay, || Verdict::Keep);
    let mut first = Box::pin(removal(admin, &fx.group, &fx.members[1]));
    let commit = unanswered.reached_by(&mut first).await;
    let sent = relay.offers();

    let (circle, dir, keys, clocks) = (
        Arc::clone(&admin.circle),
        admin.dir.path().to_path_buf(),
        admin.keys.clone(),
        Arc::clone(&admin.clocks),
    );
    let (waits, waiting) = tokio::sync::oneshot::channel();
    let isolate = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the isolate's runtime");
        runtime.block_on(async move {
            let second = CircleManager::new_on_clocks_for_test(
                &dir,
                &keys,
                Arc::new(RelayManager::new()),
                Arc::default(),
                clocks.options(),
            );
            let mut wake = Box::pin(circle.drive_foreground(0));
            let waited = futures::poll!(wake.as_mut()).is_pending();
            waits.send((second.is_ok(), waited)).expect("the test runs");
            wake.await.expect("a hold")
        })
    });
    let (second_session, waited) = waiting.await.expect("the isolate ran");
    assert!(!second_session, "a second session opened on a held store");
    assert!(
        waited,
        "the second isolate's wake did not wait for the drive"
    );
    assert_eq!(relay.offers(), sent, "the second isolate sent something");

    unanswered.answer();
    // The transport's wait for an answer is in real time, so what this call
    // ends as rests on the machine; that the commit is applied does not.
    let _ = first.await;
    isolate.join().expect("the isolate ends");
    later(admin, MINUTES_5).await;
    assert!(nothing_is_left(admin, &fx.group).await);
    assert_eq!(roster(admin, &fx.group).len(), 1, "it was not applied");
    assert!(
        group_messages(&relay).iter().all(|event| *event == commit),
        "two events were sent",
    );
}

/// A reclaim drops the references it holds; a drive under way holds one of
/// its own. Until that drive has ended the store cannot be opened again, and
/// the session that then opens it resumes the very record.
#[tokio::test(flavor = "multi_thread")]
async fn a_reclaim_during_a_drive_is_refused_and_the_reopen_resumes_the_same_row() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let mut unanswered = Unanswered::on(&relay, || Verdict::HangUp);
    let CircleMember {
        circle,
        keys,
        dir,
        clocks,
    } = admin;
    let (driving, named, driven_group) =
        (Arc::clone(&circle), [others[0].pubkey_hex()], group.clone());
    // Run only while the test awaits it, so nothing below ends it.
    let mut drive = Box::pin(async move {
        let made = driving.remove_members_driven(&driven_group, &named).await;
        made.expect("the removal is asked for").status
    });
    let first = unanswered.reached_by(&mut drive).await;

    // The reclaim: every reference but the drive's own is dropped.
    drop(circle);
    let again = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        Arc::default(),
        clocks.options(),
    );
    assert!(
        again.is_err(),
        "the store was opened a second time while a drive still held the first session",
    );

    unanswered.answer();
    assert_eq!(drive.await, EvolutionStatus::Unresolved);
    let admin = ClosedMember { keys, dir, clocks }.opened();
    let resumed = records_of(&admin, &group).await;
    assert!(
        resumed.len() == 1 && resumed[0].message_id().as_slice() == first.id.as_bytes(),
        "the reopened session does not hold the record the drive left",
    );
    relay.on_publish(|_| Verdict::Keep);
    later(&admin, MINUTES_5).await;
    assert!(group_messages(&relay).last() == Some(&first), "other bytes");
    assert_eq!(roster(&admin, &group).len(), 1);
}

// ── What the open settles ────────────────────────────────────────────────────

/// A recorded event is refused by every other sender from the moment a
/// session opens its store, before anything has asked that session for
/// anything.
#[tokio::test(flavor = "multi_thread")]
async fn the_fanout_registry_is_rebuilt_before_anything_can_publish() {
    let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = circle_on(2, &[&relay]).await;
    let (admin, _others, group) = split(fx);
    stage_relays(&admin, &group, &relay, &[moved.url()]).await;
    let left = records_of(&admin, &group).await;
    later(&admin, MINUTES_5).await;
    let event = group_messages(&relay).pop().expect("the commit");
    let member = before_the_update(admin.closed(), &left, &[]);
    assert!(
        !owns_event(&event.id, event.kind),
        "premise: this process knows of no record of it",
    );

    // The bare session, as the first thing a process does.
    let session = member
        .session_over(&member.balky_notes())
        .expect("the store opens");
    let (offers, relays) = (relay.offers(), RelayManager::new());
    assert!(owns_event(&event.id, event.kind));
    assert!(
        matches!(
            relays
                .publish_event(&event, &[relay.url().to_owned()])
                .await,
            Err(RelayError::FanoutOwned)
        ) && relays.get_relay_status().await.is_empty(),
        "after a restart the record's event was no longer the runtime's alone",
    );
    assert_eq!(relay.offers(), offers);
    drop(session);
}

/// A relay change whose process died between the engine's staging and its
/// record's write never left the device: nothing sends a commit without a
/// record. The open undoes it and tells its circle, no convergence pass
/// applies it on this device alone, and the circle stays in step with its
/// peer (`docs/MDK_UPSTREAM_TRACKER.md` T-KILL-WINDOW, T-ROLLBACK-RESURRECT).
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_cleared_at_open_is_retired_and_never_merged() {
    let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = circle_on(2, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let before = epoch(&admin, &group);
    let sent = relay.offers();
    let routed = moves_to(&admin, &group, &moved);
    let mut admin = killed_in(admin, routed).await.opened();

    for _ in 0..2 {
        assert!(
            told(&admin, &group) == [ChangeNote::ChangeUndone],
            "a circle whose interrupted change was undone was not told so",
        );
        assert!(
            nothing_is_left(&admin, &group).await,
            "a commit with no record was kept staged, or given one, at the open",
        );
        for _ in 0..3 {
            let _ = settle(&admin, &group).await;
            later(&admin, HOUR_MS).await;
        }
        assert_eq!(
            epoch(&admin, &group),
            before,
            "a commit no relay was ever sent was applied on this device alone",
        );
        assert!(
            relays_of(&admin, &group) == [relay.url()],
            "the change was kept"
        );
        admin = admin.reopen();
    }
    assert_eq!(relay.offers(), sent, "the undone commit was sent");
    assert_eq!(moved.offers(), 0);
    let sealed = sealed_by(&admin, &group, LATITUDE).await;
    assert!(
        reads(&others[0], &sealed).await,
        "what this device seals after the open, its peer cannot read",
    );
}

/// The change that moves `group` onto `relay`, as the engine is asked for it.
fn moves_to(member: &CircleMember, group: &GroupId, relay: &ScriptedRelay) -> SendIntent {
    use cgka_traits::app_components::{
        encode_nostr_routing_v1, AppComponentData, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
    };
    let id = helpers::drive::ngid(member, group);
    let routing = NostrRoutingV1::new(id, vec![relay.url().to_owned()]).expect("a routing");
    SendIntent::UpdateAppComponents {
        group_id: group.clone(),
        updates: vec![AppComponentData {
            component_id: NOSTR_ROUTING_COMPONENT_ID,
            data: encode_nostr_routing_v1(&routing).expect("encodes"),
        }],
    }
}

/// The circle is told at the open itself: a process that ends before it
/// asked the engine for anything has told its circle all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_the_open_clears_is_noted_before_anything_is_collected_from_the_engine() {
    let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = circle_on(2, &[&relay]).await;
    let (admin, _others, group) = split(fx);
    let routed = moves_to(&admin, &group, &moved);
    let member = killed_in(admin, routed).await;

    // A process that opens the store, asks for nothing and ends.
    let notes = member.balky_notes();
    assert!(notes.kept.peek(&group).is_empty(), "premise: not told yet");
    drop(member.session_over(&notes).expect("the store opens"));
    assert!(
        notes.kept.peek(&group) == [ChangeNote::ChangeUndone],
        "a circle whose interrupted change the open undid is told only once \
         something has asked the engine",
    );
    drop(notes);
    assert_eq!(told(&member.opened(), &group), [ChangeNote::ChangeUndone]);
}

/// A call dropped while it waits for one circle's relay loses nothing of the
/// circle it had finished with: that circle's commit is applied, and the
/// peer's location that waited behind it is kept, and handed on no second
/// time. The other circle's commit stays pending and the next hold ends it.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_dropped_call_had_taken_from_the_engine_is_kept_and_handed_on_once() {
    let (one, two, moved) = (
        ScriptedRelay::start(),
        ScriptedRelay::start(),
        ScriptedRelay::start(),
    );
    let fx = circle_on(2, &[&one]).await;
    let (admin, peer) = (fx.admin(), &fx.members[1]);
    let elsewhere = found_circle(admin, &[peer], &[two.url()]).await;
    // A drive takes the circles in the order of their ids.
    let mut circles = [(fx.group.clone(), &one), (elsewhere, &two)];
    circles.sort_unstable_by(|(a, _), (b, _)| a.as_slice().cmp(b.as_slice()));
    let [(first, its_relay), (second, others_relay)] = &circles;
    let before = [epoch(admin, first), epoch(admin, second)];
    stage_relays(admin, first, its_relay, &[moved.url()]).await;
    stage_relays(admin, second, others_relay, &[moved.url()]).await;
    let sealed = sealed_by(peer, first, LATITUDE).await;
    assert!(parks(admin, &sealed).await, "premise: held unread");
    assert!(!stored_fix(admin, first, peer, LATITUDE), "premise");

    let mut unanswered = Unanswered::on(others_relay, || Verdict::Keep);
    admin.clocks.advance(Duration::from_millis(MINUTES_5));
    {
        let mut drive = Box::pin(admin.circle.drive_foreground(0));
        let _ = unanswered.reached_by(&mut drive).await;
        // Dropped here.
    }
    assert_eq!(epoch(admin, first), before[0] + 1, "premise: applied");
    assert_eq!(epoch(admin, second), before[1], "it was applied unanswered");
    assert!(stored_fix(admin, first, peer, LATITUDE), "the fix was lost");

    unanswered.answer();
    others_relay.on_publish(|_| Verdict::Keep);
    admin.clocks.advance(Duration::from_millis(MINUTES_5));
    let next = admin.circle.drive_foreground(0).await.expect("a hold");
    assert!(
        !has_fix(&next.resumed.replayed, peer, LATITUDE),
        "it was handed on a second time",
    );
    assert_eq!(epoch(admin, second), before[1] + 1);
    for (circle, _) in &circles {
        assert!(nothing_is_left(admin, circle).await);
    }
}

/// A rollback an earlier release stored and did not finish is finished by the
/// open: its record goes, the circle is told, until it acknowledges it, and
/// no convergence pass ever applies the undone commit.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_between_fanout_rollback_and_retirement_still_retires_on_reopen() {
    let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
    let door = Door::to(&relay).await;
    let fx = circle_at(2, &[&door.way]).await;
    let (admin, _others, group) = split(fx);
    let before = epoch(&admin, &group);
    let (rolled_back, commit) = a_rollback(&admin, &group, (&relay, &door), &moved).await;
    let member = before_the_update(admin.closed(), &[rolled_back], &[]);

    let mut opened = None;
    let lines = capture_haven_log(async { opened = Some(member.opened()) }).await;
    let admin = opened.expect("opened");
    assert_no_needles(
        &haven_core_lines(&lines),
        &[&hex::encode(group.as_slice()), &commit.id.to_hex()],
    );
    assert!(nothing_is_left(&admin, &group).await, "its record was kept");
    assert!(!owns_event(&commit.id, commit.kind));
    assert!(
        told(&admin, &group) == [ChangeNote::ChangeUndone],
        "the circle was not told"
    );
    let sent = relay.offers();
    relay.on_publish(|_| Verdict::Keep);
    for _ in 0..3 {
        let _ = settle(&admin, &group).await;
        later(&admin, HOUR_MS).await;
    }
    assert_eq!(
        epoch(&admin, &group),
        before,
        "a commit every relay refused was applied after the restart",
    );
    assert!(
        relays_of(&admin, &group) == [door.way.clone()],
        "the undone change took effect"
    );
    assert_eq!(relay.offers(), sent, "the undone commit was sent again");

    // Read and not acknowledged, the note outlives the process.
    let admin = admin.reopen();
    let notice = admin.circle.change_notice(&group);
    assert!(
        notice.notes == [ChangeNote::ChangeUndone],
        "the note did not outlive the process"
    );
    let answered = admin.circle.acknowledge_change_notice(&group, &notice);
    assert!(answered.await.expect("the notice is answered"));
    assert!(told(&admin, &group).is_empty());
}

/// `admin`'s relay change that no relay was reached for and its one relay,
/// behind `door`, then refused for good: undone, and the record of it as an
/// earlier release left one, marked rolled back.
async fn a_rollback(
    admin: &CircleMember,
    group: &GroupId,
    (relay, door): (&ScriptedRelay, &Door),
    moved: &ScriptedRelay,
) -> (OutboundFanout, Event) {
    door.stands_open(false);
    let made = admin
        .circle
        .update_circle_relays_driven(group, &[moved.url().to_owned()])
        .await
        .expect("the change is asked for");
    assert_eq!(made.status, EvolutionStatus::Unresolved);
    let mut record = records_of(admin, group).await.remove(0);

    let (told_of, mut commits) = tokio::sync::mpsc::unbounded_channel();
    relay.on_publish(move |event| {
        let _ = told_of.send(event.clone());
        Verdict::Refuse("blocked: not here".to_owned())
    });
    door.stands_open(true);
    later(admin, MINUTES_5).await;
    let commit = commits.recv().await.expect("one call");
    assert!(nothing_is_left(admin, group).await, "premise: undone");
    let notice = admin.circle.change_notice(group);
    let _ = admin
        .circle
        .acknowledge_change_notice(group, &notice)
        .await
        .expect("the notice is answered");
    assert!(record.mark_mls_rolled_back().expect("a pending record"));
    (record, commit)
}

/// When the open cannot do its work over the store it hands the session to
/// nothing, says so by a kind alone, and the recorded events stay the
/// runtime's alone; the open after it, over a store that answers, finishes.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_settlement_before_the_open_is_reported_and_the_rows_stay_owned() {
    let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
    let door = Door::to(&relay).await;
    let fx = circle_at(2, &[&door.way]).await;
    let (admin, _others, group) = split(fx);
    let (rolled_back, commit) = a_rollback(&admin, &group, (&relay, &door), &moved).await;
    let member = before_the_update(admin.closed(), &[rolled_back], &[]);
    let (db, key) = mls_db(member.dir.path());

    set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutDelete, true).expect("arm");
    let mut opened = None;
    let lines = capture_haven_log(async { opened = Some(member.opened()) }).await;
    let admin = opened.expect("the open itself does not fail");
    assert!(
        lines.iter().any(|line| line
            .message
            .contains("[Open] the pass over the session's store is unfinished")),
        "a settlement that failed is reported",
    );
    assert_no_needles(
        &haven_core_lines(&lines),
        &[&hex::encode(group.as_slice()), &commit.id.to_hex()],
    );
    assert!(
        admin.host().session_held().is_some()
            && admin.host().receive(DriveMode::FinishOnly).await.is_err()
            && admin.circle.drive_foreground(0).await.is_err(),
        "the engine was handed to a call before the open's work was done",
    );
    assert!(
        owns_event(&commit.id, commit.kind),
        "a record the open could not settle left its event free to be sent",
    );
    set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutDelete, false).expect("disarm");

    let admin = admin.reopen();
    assert_eq!(admin.host().session_held(), None);
    assert!(nothing_is_left(&admin, &group).await);
}

// ── A removal a kill left staged with no record ──────────────────────────────

/// A circle's mark for "its recorded commit removes nobody" is of one commit.
/// The removal asked again after a kill does not inherit the one the change
/// before it left: no refusal and no number of days undoes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_given_its_record_at_the_open_does_not_inherit_its_circles_mark() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(3, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let made = admin
        .circle
        .admin_handoff_driven(&group, &others[0].keys.public_key())
        .await
        .expect("the change is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed);

    let named = removes(&group, &others[1]);
    let admin = killed_in(admin, named).await.opened();
    refuses(&relay, "blocked: not here");
    let _ = finishes(&admin).await;
    let asked = staged(&admin, &group).await.expect("asked for again");
    let sent = relay.offers();
    for wait in [MINUTES_5, 24 * HOUR_MS, 48 * HOUR_MS] {
        later(&admin, wait).await;
        assert!(
            staged(&admin, &group)
                .await
                .is_some_and(|commit| commit.message_id == asked.message_id),
            "a removal was undone on a refusal that proves nothing about it",
        );
    }
    assert!(relay.offers() > sent, "premise: it was refused since");
    relay.on_publish(|_| Verdict::Keep);
    later(&admin, HOUR_MS).await;
    assert_eq!(roster(&admin, &group).len(), 2);
}

/// A removal sent, its acknowledgement lost, resumed by the next process:
/// a peer applies the very event the relay holds, and what the resumed device
/// seals afterwards the remaining member reads and the removed one, who read
/// the circle before, does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_removed_by_a_resumed_removal_can_no_longer_read() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(3, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let (peer, removed) = (&others[0], &others[1]);
    let read = sealed_by(&admin, &group, LATITUDE).await;
    assert!(
        reads(removed, &read).await,
        "premise: the member about to be removed reads the circle",
    );
    relay.on_publish(|_| Verdict::HangUp);
    assert_eq!(
        removal(&admin, &group, removed).await,
        EvolutionStatus::Unresolved
    );
    relay.on_publish(|_| Verdict::Keep);
    let admin = admin.reopen();
    later(&admin, HOUR_MS).await;
    assert!(nothing_is_left(&admin, &group).await, "it was not resumed");
    let commit = group_messages(&relay).pop().expect("sent again");

    let _ = takes_in(peer, &group, std::slice::from_ref(&commit)).await;
    assert_eq!(roster(peer, &group).len(), 2);
    let after = sealed_by(&admin, &group, LATITUDE).await;
    assert!(
        reads(peer, &after).await,
        "a remaining member cannot read the resumed device",
    );
    // Tried before the removed member's own copy knows of the removal, and
    // after.
    assert!(!reads(removed, &after).await, "a removed member reads on");
    let handed = takes_in(removed, &group, &[commit]).await;
    assert!(
        !has_fix(&handed, &admin, LATITUDE) && !reads(removed, &after).await,
        "a member removed by a resumed removal still reads the circle",
    );
}

// ── One schedule per relay ───────────────────────────────────────────────────

/// Three circles owe one relay a commit each. Each commit is tried once at
/// once, whatever the relay's record; after that the relay is asked on one
/// schedule, not on three: by the end of any hour it was asked no more often
/// than one failing relay is, whoever waits for it, each call comes no later
/// than its bound, and it is never given up. Once it answers, one drive sends
/// and applies every circle's commit.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_is_called_on_one_schedule_however_many_rows_owe_it() {
    LazyLock::force(&DISCOVERY);
    // The seconds by which each retry has come. They bound the product's
    // schedule at this pin from above, so a quicker one passes. Observed:
    // unreachable 6, 37, 99, 222, 464, 961, 1922, 3843, 7446, 11049;
    // silent 121, 363, 845, 3726, 5647, 9249, 12852;
    // rate-limited 258, 841, 2042, 4144, 7747, 11350, where each wait is up to
    // a quarter longer by the event's id, which its bounds allow in full.
    let unreachable: &[u64] = &[30, 60, 130, 300, 560, 1_100, 2_150, 4_200, 7_900, 11_600];
    let silent: &[u64] = &[150, 420, 960, 3_960, 6_000, 9_700, 13_400];
    let rate_limited: &[u64] = &[330, 990, 2_280, 4_800, 8_500, 12_200];
    for (fails, first_hour, first_retry_ms, latest) in [
        (Fails::Unreachable, 10, 5 * SECOND_MS, unreachable),
        (Fails::Silent, 7, 120 * SECOND_MS, silent),
        (Fails::RateLimited, 6, 240 * SECOND_MS, rate_limited),
    ] {
        let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
        let door = Door::to(&relay).await;
        let admin = CircleMember::new();
        let mut circles = Vec::new();
        for _ in 0..3 {
            circles.push(solo_circle(&admin, &door.way).await);
        }
        door.stands_open(fails != Fails::Unreachable);
        relay.on_publish(move |_| match fails {
            Fails::RateLimited => Verdict::Refuse("rate-limited: slow down".to_owned()),
            _ => Verdict::HangUp,
        });
        let asked = || relay.offers() + door.shut_out.load(Ordering::Acquire);
        let before = asked();
        let started = admin.clocks.now_ms();
        for circle in &circles {
            let made = admin
                .circle
                .update_circle_relays_driven(circle, &[moved.url().to_owned()])
                .await
                .expect("the change is asked for");
            assert_eq!(made.status, EvolutionStatus::Unresolved);
        }
        assert_eq!(asked() - before, circles.len(), "one try each");

        // `calls` on the member's clock, which also runs in real time;
        // `stepped` counts the steps alone, so how long a drive took moves no
        // "no later than" bound.
        let (mut calls, mut stepped, mut stepped_ms) = (Vec::new(), Vec::new(), 0);
        loop {
            let at = admin.clocks.now_ms() - started;
            if at >= 4 * HOUR_MS {
                break;
            }
            let (step, sent) = (
                match at {
                    at if at < 10 * MINUTE_MS => 5 * SECOND_MS,
                    _ => MINUTE_MS,
                },
                asked(),
            );
            later(&admin, step).await;
            stepped_ms += step;
            let (at, new) = (admin.clocks.now_ms() - started, asked() - sent);
            calls.extend(std::iter::repeat_n(at, new));
            stepped.extend(std::iter::repeat_n(stepped_ms, new));
        }
        assert!(calls[0] >= first_retry_ms, "{fails:?}: {} ms", calls[0]);
        for hours in 1..=4 {
            let by_then = calls.iter().filter(|at| **at < hours * HOUR_MS).count();
            let most = usize::try_from(hours).expect("few") - 1 + first_hour;
            assert!(
                circles.len() + by_then <= most,
                "{fails:?}: {by_then} retries by the end of hour {hours}",
            );
        }
        for (nth, by) in latest.iter().enumerate() {
            assert!(
                stepped.get(nth).is_some_and(|at| *at <= by * SECOND_MS),
                "{fails:?}: retry {} had not come after {by} s",
                nth + 1,
            );
        }
        assert!(
            calls.last().is_some_and(|at| *at >= 3 * HOUR_MS),
            "{fails:?}: it was given up",
        );

        door.stands_open(true);
        relay.on_publish(|_| Verdict::Keep);
        later(&admin, 2 * HOUR_MS).await;
        for circle in &circles {
            assert!(nothing_is_left(&admin, circle).await, "{fails:?}: starved");
            assert!(
                relays_of(&admin, circle) == [moved.url()],
                "the circle did not move"
            );
        }
    }
}

/// How a relay fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fails {
    Unreachable,
    Silent,
    RateLimited,
}

// ── The changes an earlier release left queued ───────────────────────────────

const DROPPED: [ChangeNote; 2] = [
    ChangeNote::QueuedChangeDropped,
    ChangeNote::QueuedRemovalDropped,
];

/// A change an earlier release left queued is never made, and its circle is
/// told so before it is taken out. An open whose sweep then fails made that
/// true all the same: no call is handed the engine, so nothing makes the
/// change that is still queued, and the removal a kill left staged is not
/// lost. The next open, with the store writable, takes the change out, says
/// nothing more, and the removal is made.
#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_that_fails_at_the_open_loses_no_removal_and_leaves_no_false_note() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(4, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let named = removes(&group, &others[2]);
    let left = removes(&group, &others[1]);
    let member = killed_in(admin, named).await;
    let member = before_the_update(member, &[], &[(&group, left)]);
    let (db, key) = mls_db(member.dir.path());

    set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, true).expect("arm");
    let admin = member.opened();
    assert_eq!(
        admin.host().session_held(),
        Some(SessionHeld::PassUnfinished)
    );
    assert!(admin.circle.drive_foreground(0).await.is_err());
    assert_eq!(told(&admin, &group), [ChangeNote::QueuedRemovalDropped]);
    let member = admin.closed();
    set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, false)
        .expect("disarm");
    assert_eq!(
        queued(member.dir.path(), &group),
        1,
        "premise: still queued"
    );

    let admin = member.opened();
    assert_eq!(told(&admin, &group), [ChangeNote::QueuedRemovalDropped]);
    later(&admin, HOUR_MS).await;
    let members = roster(&admin, &group);
    assert!(
        members.len() == 3 && !members.contains(&others[2].pubkey_hex()),
        "the removal the kill left staged was not made",
    );
    assert!(members.contains(&others[1].pubkey_hex()));
    assert!(held(&admin) == [others[1].pubkey_hex()], "whom it was for");
    assert_eq!(queued(admin.closed().dir.path(), &group), 0);
}

/// A note an earlier open wrote, truthfully, for a change it did drop stands
/// when a later one, over notes it cannot read, drops nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_that_cannot_read_the_notes_takes_back_none_an_earlier_open_may_have_written() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let left = removes(&group, &others[0]);
    let member = before_the_update(admin.closed(), &[], &[(&group, left)]);
    let notes = member.balky_notes();
    assert!(notes.kept.note(&group, ChangeNote::QueuedChangeDropped));
    let (db, key) = mls_db(member.dir.path());

    notes.unreadable.store(true, Ordering::SeqCst);
    set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, true).expect("arm");
    drop(member.session_over(&notes).expect("the store opens"));
    set_engine_write_fault_for_test(&db, &key, EngineWrite::QueuedIntentDelete, false)
        .expect("disarm");
    assert_eq!(queued(member.dir.path(), &group), 1, "premise: not dropped");
    assert!(
        notes
            .kept
            .peek(&group)
            .contains(&ChangeNote::QueuedChangeDropped),
        "a sweep that dropped nothing took back what an earlier open had said",
    );
}

/// The queued copy of a removal whose own commit is pending is that commit's
/// twin: it goes without a word, and the commit stands.
#[tokio::test(flavor = "multi_thread")]
async fn a_queued_removal_whose_commit_is_pending_at_the_open_is_not_told_as_dropped() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(3, &[&relay]).await;
    let (admin, others, group) = split(fx);
    relay.on_publish(|_| Verdict::HangUp);
    assert_eq!(
        removal(&admin, &group, &others[1]).await,
        EvolutionStatus::Unresolved
    );
    let pending = staged(&admin, &group).await.expect("staged").message_id;
    let twin = removes(&group, &others[1]);
    let member = before_the_update(admin.closed(), &[], &[(&group, twin)]);
    let notes = member.balky_notes();
    drop(member.session_over(&notes).expect("the store opens"));
    assert_eq!(queued(member.dir.path(), &group), 0, "the twin was kept");
    drop(notes);

    let admin = member.opened();
    let notes = told(&admin, &group);
    assert!(
        !DROPPED.iter().any(|note| notes.contains(note)),
        "a removal that is being made was told to its circle as dropped",
    );
    let standing = staged(&admin, &group).await.expect("it stands");
    assert!(
        standing.message_id == pending,
        "another commit took its place"
    );
    relay.on_publish(|_| Verdict::Keep);
    later(&admin, HOUR_MS).await;
    assert_eq!(roster(&admin, &group).len(), 2);
}

/// The queued copy of a removal already made is a new removal once its member
/// has been invited back: it is told as set aside, and the circle is held for
/// the member it names.
#[tokio::test(flavor = "multi_thread")]
async fn a_queued_removal_of_a_member_invited_back_is_told_and_held_not_dropped() {
    let (relay, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = circle_on(3, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let member = &others[1];
    assert_eq!(
        removal(&admin, &group, member).await,
        EvolutionStatus::Confirmed
    );
    let inboxes = vec![inbox.url().to_owned()];
    let back = MemberKeyPackage {
        key_package_event: create_key_package_event(member.host(), &member.keys, &inboxes).await,
        inbox_relays: inboxes,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    };
    let made = admin
        .circle
        .add_members_driven(&group, &[back])
        .await
        .expect("the invite is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed);
    assert_eq!(roster(&admin, &group).len(), 3, "premise: invited back");

    let asked = removes(&group, member);
    let admin = before_the_update(admin.closed(), &[], &[(&group, asked)]).opened();
    assert!(told(&admin, &group).contains(&ChangeNote::QueuedRemovalDropped));
    assert!(held(&admin) == [member.pubkey_hex()], "whom it holds for");
    assert_eq!(
        seal_held(&admin, &group).await,
        Some(SendHeld::RemovalUnmade),
        "it shares with a member the user asked to remove",
    );
    assert_eq!(queued(admin.closed().dir.path(), &group), 0);
}

/// A session that cannot keep a note drops no queued change: the note would
/// be the only other trace of what the user asked for.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_nowhere_to_keep_a_note_retires_no_queued_change_at_its_open() {
    let relay = ScriptedRelay::start();
    let fx = circle_on(2, &[&relay]).await;
    let (admin, others, group) = split(fx);
    let left = removes(&group, &others[0]);
    let member = before_the_update(admin.closed(), &[], &[(&group, left)]);
    let notes = member.balky_notes();

    notes.refusing.store(true, Ordering::SeqCst);
    let session = member.session_over(&notes).expect("the store opens");
    assert!(session.receive(DriveMode::FinishOnly).await.is_err());
    drop(session);
    assert_eq!(
        queued(member.dir.path(), &group),
        1,
        "a queued change was dropped with no note of it kept",
    );
    assert!(notes.kept.peek(&group).is_empty());

    notes.refusing.store(false, Ordering::SeqCst);
    drop(member.session_over(&notes).expect("the store opens"));
    assert_eq!(queued(member.dir.path(), &group), 0);
    assert!(
        notes.kept.peek(&group) == [ChangeNote::QueuedRemovalDropped],
        "the note was taken back"
    );
}
