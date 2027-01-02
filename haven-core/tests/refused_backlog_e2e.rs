//! A device far behind its circle, with no room left for what it cannot yet
//! open, still catches up (Security Rule 12): what the engine refused is owed
//! its refetch — by id, or past the ledger's cap as a range of the circle's
//! history — for as long as it takes, and every new epoch asks for it again.
//! Nobody outside the circle can keep a genuine event from being fetched,
//! however many of their own they have had refused.
//!
//! Real MDK engines over `SQLCipher` stores and an in-process relay. Nothing
//! in a ledger is written by a test: every owed id is one the engine itself
//! gave up. It keeps an event it cannot open for
//! `MAX_DEFERRED_PEEL_ATTEMPTS` epochs of its circle, then deletes it and
//! announces its id; so a commit that arrives more epochs early than that is
//! given up before its turn comes, and only the ledger says it is missing.

mod catchup_world;
mod helpers;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use catchup_world::{circle_of, resolve, took_in, Admits, OnlyLoopback, SeededRelay, AMPLE_SECS};
use cgka_engine::message_processor::MAX_DEFERRED_PEEL_ATTEMPTS;
use haven_core::nostr::mls::storage::{
    set_new_stored_message_fault_naming_for_test, set_stored_message_write_fault_for_test,
};
use haven_core::nostr::mls::types::{GroupId, SendIntent};
use haven_core::nostr::mls::{max_rewind_commits, MAX_REFUSED_IDS_PER_GROUP};
use haven_core::relay::catchup::{
    run_refused_refetch, CATCHUP_MAX_EVENTS_PER_PAGE, REFETCH_REQS_PER_SWEEP,
};
use haven_core::relay::RelayManager;
use helpers::drive::{epoch, ngid, reads, sealed_by};
use helpers::stranded::{fill_the_deferral_store, mls_db, state_of, unopenable_at};
use helpers::{CircleFixture, CircleMember};
use nostr::prelude::{
    Event, EventBuilder, EventId, FinalizeEvent as _, Keys, Kind, Tag, Timestamp,
};

/// Past the longest wait an id or a range can have earned.
const A_DAY: Duration = Duration::from_hours(24);

/// Counts the filters a relay is asked: those that name ids, and the rest.
#[derive(Clone, Default)]
struct Asked {
    by_id: Arc<AtomicUsize>,
    other: Arc<AtomicUsize>,
}

impl Asked {
    fn by_id(&self) -> usize {
        self.by_id.load(Ordering::SeqCst)
    }

    fn other(&self) -> usize {
        self.other.load(Ordering::SeqCst)
    }
}

/// An event addressed as `group`'s commits are, by a key of its own: what the
/// envelopes nothing opens are made like, so none of them expires.
fn like(member: &CircleMember, group: &GroupId) -> Event {
    EventBuilder::new(Kind::MlsGroupMessage, "")
        .tag(Tag::parse(["h", &hex::encode(ngid(member, group))]).expect("a tag"))
        .finalize(&Keys::generate())
        .expect("sign")
}

/// The commit `member` makes, as the circle's relay — which then holds
/// nothing else — was sent it.
async fn commits(member: &CircleMember, group: &GroupId, relay: &SeededRelay) -> Event {
    relay.hold_only(&[]).await;
    let before = epoch(member, group);
    let mut drive = member.host().drive().await.expect("a hold");
    let made = drive
        .send_host_change(SendIntent::SelfUpdate {
            group_id: group.clone(),
        })
        .await;
    drop(drive);
    assert!(matches!(made, Ok(Ok(_))), "the member commits");
    resolve(member, group).await;
    let mut sent = relay.group_messages().await;
    assert!(
        sent.len() == 1 && epoch(member, group) == before + 1,
        "premise: the relay took the one commit"
    );
    sent.remove(0)
}

/// Hands `member` `event` outside any plane, and has it do what follows.
async fn takes(member: &CircleMember, group: &GroupId, event: &Event) {
    let _ = member
        .circle
        .ingest_for_test(event)
        .await
        .expect("the ingest runs");
    resolve(member, group).await;
}

/// A device far behind its circle, whose engine gave up every event it was
/// handed early.
struct Behind {
    device: CircleMember,
    peer: CircleMember,
    group: GroupId,
    /// Holds nothing until the test seeds it.
    relay: SeededRelay,
    asked: Asked,
    /// The commit the device needs next, which it was never handed.
    next: Event,
    /// The commits after it, oldest first, which the engine gave up.
    given_up: Vec<Event>,
    /// An outsider's events the engine gave up before those.
    flood: Vec<Event>,
    _loopback: OnlyLoopback,
}

impl Behind {
    /// `ahead` commits past the one the device needs next, given up after
    /// `flood` events of somebody outside the circle.
    async fn by(ahead: usize, flood: usize) -> Self {
        let asked = Asked::default();
        let told = asked.clone();
        let relay = SeededRelay::judging(move |query| {
            let counter = if query.ids.is_some() {
                &told.by_id
            } else {
                &told.other
            };
            counter.fetch_add(1, Ordering::SeqCst);
            Admits::Serve
        })
        .await;
        // The device founded the circle: MDK announces nothing it gives up
        // that may be older than the Welcome a copy came by.
        let CircleFixture { members, group } = circle_of(
            vec![CircleMember::new(), CircleMember::new()],
            &[&relay.url],
        )
        .await;
        let [device, peer] =
            <[CircleMember; 2]>::try_from(members).unwrap_or_else(|_| panic!("two members"));

        let near = usize::try_from(MAX_DEFERRED_PEEL_ATTEMPTS).expect("small");
        let mut made = Vec::new();
        for _ in 0..=near + ahead {
            made.push(commits(&peer, &group, &relay).await);
        }
        relay.hold_only(&[]).await;
        // A second below every commit: more than a page of it in a commit's
        // own second is another test's.
        let below = Timestamp::from(made[0].created_at.as_secs() - 1);
        let given_up = made.split_off(near + 1);
        let next = made.remove(near);

        // What is owed as history is owed up to the instant the engine gave
        // it up: a minute on, so all a test dates now stands inside it.
        device.clocks.advance(Duration::from_secs(60));
        let like = like(&device, &group);
        let flood: Vec<Event> = (0..flood)
            .map(|index| unopenable_at(&like, u32::try_from(index).expect("small"), below))
            .collect();
        for event in flood.iter().chain(given_up.iter().rev()) {
            let _ = device
                .circle
                .ingest_for_test(event)
                .await
                .expect("the ingest runs");
        }
        let start = epoch(&device, &group);
        for commit in &made {
            takes(&device, &group, commit).await;
        }
        assert_eq!(
            epoch(&device, &group),
            start + u64::from(MAX_DEFERRED_PEEL_ATTEMPTS),
            "premise: every commit before the next is applied"
        );
        let behind = Self {
            device,
            peer,
            group,
            relay,
            asked,
            next,
            given_up,
            flood,
            _loopback: OnlyLoopback,
        };
        let owes = behind.owes();
        let given_up = || behind.flood.iter().chain(&behind.given_up);
        assert!(
            given_up().all(|event| state_of(&behind.device, event).is_none())
                && owes.len() == given_up().count().min(MAX_REFUSED_IDS_PER_GROUP),
            "premise: the engine gave up every event it was handed early, and announced each"
        );
        behind
    }

    /// As [`Self::by`], with the ledger full of an outsider's ids: what the
    /// engine gave up after them is owed as part of the circle's history
    /// alone.
    async fn past_the_cap(ahead: usize) -> Self {
        let behind = Self::by(ahead, MAX_REFUSED_IDS_PER_GROUP + 1).await;
        let owes = behind.owes();
        assert!(
            behind
                .given_up
                .iter()
                .all(|commit| !owes.contains(&commit.id))
                && behind.owes_its_history(),
            "premise: the ledger is full, and what came after is owed only as part of the \
             circle's history",
        );
        behind
    }

    /// Leaves the device's engine no room for the smallest envelope more.
    async fn leave_no_room(&self) {
        let like = like(&self.device, &self.group);
        fill_the_deferral_store(&self.device, &self.group, &like).await;
        // What is left is less than one large envelope: each halving takes at
        // least half of it.
        let mut bytes = 512 * 1024;
        while bytes >= 64 {
            let envelope = EventBuilder::new(
                like.kind,
                base64::engine::general_purpose::STANDARD.encode(vec![0x5a_u8; bytes]),
            )
            .tags(like.tags.iter().cloned())
            .finalize(&Keys::generate())
            .expect("sign");
            takes(&self.device, &self.group, &envelope).await;
            bytes /= 2;
        }
        let commit = self.given_up.last().expect("a commit of a later epoch");
        takes(&self.device, &self.group, commit).await;
        assert!(
            state_of(&self.device, commit).is_none(),
            "premise: the engine has no room for a commit it cannot open yet"
        );
    }

    fn at(&self) -> u64 {
        epoch(&self.device, &self.group)
    }

    fn tip(&self) -> u64 {
        epoch(&self.peer, &self.group)
    }

    /// Every id the device owes a refetch of, whatever wait it is serving.
    fn owes(&self) -> std::collections::HashSet<EventId> {
        self.device
            .circle
            .receive_state()
            .refused_owes(&self.group)
            .into_iter()
            .collect()
    }

    fn owes_its_history(&self) -> bool {
        self.device
            .circle
            .receive_state()
            .refused_range(&self.group)
            .is_some()
    }

    /// The refetch the live plane asks the app for, and what it leaves the
    /// engine to do.
    async fn refetches(&self) {
        let _ = run_refused_refetch(&self.device.circle, &RelayManager::new(), AMPLE_SECS).await;
        resolve(&self.device, &self.group).await;
    }

    /// The commit the device needs next arrives the ordinary way.
    async fn next_arrives(&self) {
        let before = self.at();
        takes(&self.device, &self.group, &self.next).await;
        assert_eq!(self.at(), before + 1, "premise: the next commit is applied");
    }

    /// Refetches a day apart until the device stands where its circle does:
    /// each must bring it at least an epoch nearer.
    async fn refetched_to_the_tip(&self, within: usize) {
        for _ in 0..within {
            let before = self.at();
            if before == self.tip() {
                break;
            }
            self.device.clocks.advance(A_DAY);
            self.refetches().await;
            assert!(
                self.at() > before,
                "a refetch brought the device no nearer its circle's epoch: what it needs is \
                 owed by nothing",
            );
        }
        assert_eq!(
            self.at(),
            self.tip(),
            "the device did not reach its circle's epoch"
        );
    }
}

/// A device that is more commits behind its circle than the engine rewinds,
/// with no room left for anything it cannot open, reaches the circle's
/// epoch — and on the way no commit it still needs stops being owed.
///
/// Each commit it needs arrived more epochs early than the engine keeps an
/// event for, so it is on record only as an id owed its refetch — FIRST
/// refused at the epoch the device stood on then. An id that ended once its
/// circle had moved some number of epochs past that would be exactly the
/// commit the device needs next, deleted as it reaches it: it would stop
/// there for good and go on sealing for an epoch the rest have left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_far_behind_with_no_room_reaches_its_circles_epoch_and_no_owed_commit_ends_on_the_way(
) {
    let ahead = usize::try_from(max_rewind_commits()).expect("a small number") + 2;
    let behind = Behind::by(ahead, 0).await;
    behind.leave_no_room().await;
    behind.relay.seed(&behind.given_up).await;
    behind.next_arrives().await;
    let first = behind.at();
    let needed = |at: u64| &behind.given_up[usize::try_from(at - first).expect("small")..];
    let owes = behind.owes();
    assert!(
        needed(first).len() == ahead && needed(first).iter().all(|c| owes.contains(&c.id)),
        "premise: every commit the device still needs is owed its refetch by id",
    );

    for _ in 0..ahead {
        let before = behind.at();
        if before == behind.tip() {
            break;
        }
        // Whatever wait the last sweep earned an id is over.
        behind.device.clocks.advance(A_DAY);
        let asked = behind.asked.by_id();
        behind.refetches().await;
        assert!(
            behind.at() > before,
            "a sweep that asked for the commits the device still needs brought it no nearer \
             its circle's epoch",
        );
        assert!(
            behind.asked.by_id() - asked <= REFETCH_REQS_PER_SWEEP,
            "a sweep asked a relay for refused ids more often than its share",
        );
        let owes = behind.owes();
        for commit in needed(behind.at()) {
            // Or the engine's: an id is discharged once the engine holds its
            // event.
            assert!(
                owes.contains(&commit.id)
                    || took_in(&behind.device, &behind.group, &commit.id).await,
                "a commit the device has not reached yet is neither owed its refetch nor held \
                 by the engine: it was ended by how far the circle had moved since it was \
                 first refused",
            );
        }
    }
    assert_eq!(
        behind.at(),
        behind.tip(),
        "the device did not reach its circle's epoch"
    );

    // A commit the engine held when its refetch was answered, and applied
    // after, is discharged by the next sweep that asks for it.
    behind.device.clocks.advance(A_DAY);
    behind.refetches().await;
    let owes = behind.owes();
    assert!(
        behind.given_up.iter().all(|c| !owes.contains(&c.id)),
        "a commit the device applied is still owed its refetch",
    );
    let sealed = sealed_by(&behind.device, &behind.group, 12.0).await;
    assert!(
        reads(&behind.peer, &sealed).await,
        "the circle cannot read what the device seals once it has caught up",
    );
}

/// Somebody outside the circle who has had more events refused than the
/// ledger holds ids for cannot keep a member's commit from being fetched.
///
/// The outsider needs the circle's routing tag and nothing else. The ledger
/// is full of their ids, and the member's commit is on record only as part
/// of the range of history the circle owes. The relay goes on serving the
/// outsider's events, so every request by id comes back with nothing the
/// engine has room for.
///
/// One sweep after the device reaches the epoch that commit leaves has
/// fetched it: the range is asked for on its own account, whatever became
/// of the ids, and the newest of a circle's history is the first page of it.
/// The engine, served its deadlines and handed nothing more, then applies
/// it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outsiders_refused_flood_cannot_keep_a_members_commit_from_being_fetched() {
    let behind = Behind::past_the_cap(1).await;
    behind.leave_no_room().await;
    behind.relay.seed(&behind.flood).await;
    behind.relay.seed(&behind.given_up).await;
    behind.next_arrives().await;

    let (by_id, other) = (behind.asked.by_id(), behind.asked.other());
    let _ = run_refused_refetch(&behind.device.circle, &RelayManager::new(), AMPLE_SECS).await;
    assert!(
        behind.asked.by_id() - by_id == REFETCH_REQS_PER_SWEEP && behind.asked.other() > other,
        "the sweep after a new epoch did not ask for its whole share of ids and then for the \
         circle's history: an outsider's ids stood between the circle and its own commit",
    );
    // What that one sweep fetched is all the engine is given: it is served
    // its deadlines, and no relay is asked again.
    let (by_id, other) = (behind.asked.by_id(), behind.asked.other());
    resolve(&behind.device, &behind.group).await;
    assert_eq!(
        behind.at(),
        behind.tip(),
        "a member's commit, refused and on record only as history, was not fetched by the \
         first sweep after the epoch it follows was reached",
    );
    assert!(
        behind.asked.by_id() == by_id && behind.asked.other() == other,
        "premise: serving the engine's deadlines asked a relay for nothing",
    );
}

/// A range pass ends only what the engine took (Security Rule 12).
///
/// Past the ledger's cap a refused event is on record as part of the range
/// alone, and the engine announces nothing when it refuses one at ingest.
/// Here two commits of a peer are owed that way, the device is a commit
/// short of opening either and has no room to keep them: a refetch brings
/// both back, every relay answers in full, and the engine refuses both
/// again. A pass that ended the range on the relays' word would leave the
/// two commits owed by nothing, below the cursor — the device would stop an
/// epoch behind its circle for good and go on sealing there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commit_the_engine_refuses_again_inside_a_range_pass_stays_owed() {
    let behind = Behind::past_the_cap(2).await;
    behind.leave_no_room().await;
    behind.relay.seed(&behind.given_up).await;

    // One refetch before the commit they follow has arrived.
    let (at, other) = (behind.at(), behind.asked.other());
    behind.refetches().await;
    assert!(
        behind.asked.other() > other
            && behind.at() == at
            && behind
                .given_up
                .iter()
                .all(|commit| state_of(&behind.device, commit).is_none()),
        "premise: the range was asked for, and the engine could open and keep neither commit",
    );
    assert!(
        behind.owes_its_history(),
        "a range pass every relay answered in full ended the range, though the engine had \
         taken nothing of two commits it brought back: they are owed by nothing",
    );

    // The commit before them arrives the ordinary way; the range brings the
    // other two.
    behind.next_arrives().await;
    behind.refetched_to_the_tip(2).await;
}

/// The same, when the engine was never asked: the ingest of what the pass
/// brought back errs with nothing of it recorded, so the event it carried
/// goes nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_range_pass_whose_ingest_erred_ends_nothing() {
    let behind = Behind::past_the_cap(1).await;
    behind.relay.seed(&behind.given_up).await;
    behind.next_arrives().await;
    let commit = &behind.given_up[0];
    let (db, key) = mls_db(behind.device.dir.path());
    let fault = |armed| {
        set_new_stored_message_fault_naming_for_test(&db, &key, commit.id.as_bytes(), armed)
            .expect("the fault is set");
    };

    fault(true);
    assert!(
        behind.device.circle.ingest_for_test(commit).await.is_err(),
        "premise: the engine errs on the commit"
    );
    let (at, other) = (behind.at(), behind.asked.other());
    behind.refetches().await;
    fault(false);
    assert!(
        behind.asked.other() > other
            && behind.at() == at
            && !took_in(&behind.device, &behind.group, &commit.id).await,
        "premise: the range was asked for, and nothing of the commit was recorded",
    );
    assert!(
        behind.owes_its_history(),
        "a range pass ended the range over a commit the engine took nothing of",
    );

    behind.refetched_to_the_tip(1).await;
}

/// A second fuller than a relay's page cannot pin the walk of a circle's
/// history above a genuine event (Security Rule 12).
///
/// Anyone who reads a circle's public routing tag can date a page's worth
/// of events in one second just above a member's commit — whose
/// `created_at` the relay shows them. No `until` reaches past that page:
/// NIP-01's grain is a second. A walk that stopped there would never fetch
/// the commit owed below it, and the device would go on sealing for an
/// epoch the member may have removed somebody from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pile_up_dated_in_one_second_cannot_keep_a_commit_below_it_from_being_fetched() {
    let behind = Behind::past_the_cap(1).await;
    let commit = &behind.given_up[0];
    let above = Timestamp::from(commit.created_at.as_secs() + 1);
    let like = like(&behind.device, &behind.group);
    let pile: Vec<Event> = (0..=CATCHUP_MAX_EVENTS_PER_PAGE)
        .map(|index| {
            let index = 1_000_000 + u32::try_from(index).expect("small");
            unopenable_at(&like, index, above)
        })
        .collect();
    behind.relay.seed(&pile).await;
    behind.relay.seed(std::slice::from_ref(commit)).await;
    let ceiling = behind
        .device
        .circle
        .receive_state()
        .refused_range(&behind.group)
        .expect("a range is owed")
        .until_secs;
    assert!(
        u64::try_from(ceiling).expect("a date") > above.as_secs(),
        "premise: the pile-up stands inside the walk",
    );
    behind.next_arrives().await;

    for _ in 0..3 {
        behind.device.clocks.advance(A_DAY);
        behind.refetches().await;
    }
    assert_eq!(
        behind.at(),
        behind.tip(),
        "a page of events dated in one second above a member's commit kept the walk of the \
         circle's history from ever reaching it",
    );
}

/// An event the engine recorded and then erred on is the engine's: a range
/// pass that brought it back is not owed again for it. A member can mint one
/// such message and date it anywhere; a walk that counted it as owed would
/// re-walk the circle's whole history once a wait, for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_the_engine_recorded_and_then_erred_on_keeps_no_range_owed() {
    let behind = Behind::past_the_cap(0).await;
    behind.next_arrives().await;
    assert_eq!(behind.at(), behind.tip(), "premise: nobody is ahead");
    // Sealed for the epoch both stand on, the inner message naming the one
    // before: the engine records it, then judges it, and it is writing the
    // judgement that fails.
    let mint = async || {
        let fix = sealed_by(&behind.peer, &behind.group, 0.75).await;
        behind
            .peer
            .circle
            .forge_future_epoch_for_test(&behind.group, &fix, behind.at() - 1)
            .await
            .expect("the member mints it")
    };
    let (handed, fetched) = (mint().await, mint().await);
    behind.relay.hold_only(std::slice::from_ref(&fetched)).await;
    let (db, key) = mls_db(behind.device.dir.path());

    let other = behind.asked.other();
    set_stored_message_write_fault_for_test(&db, &key, true).expect("armed");
    assert!(
        behind.device.circle.ingest_for_test(&handed).await.is_err()
            && took_in(&behind.device, &behind.group, &handed.id).await,
        "premise: the engine records such a message, then errs on it"
    );
    behind.refetches().await;
    assert!(
        behind.asked.other() > other && took_in(&behind.device, &behind.group, &fetched.id).await,
        "premise: the range pass brought the message back, and the engine recorded it",
    );
    set_stored_message_write_fault_for_test(&db, &key, false).expect("disarmed");
    assert!(
        !behind.owes_its_history(),
        "a range pass every relay answered in full kept the range owed for an event the \
         engine had recorded",
    );
}
