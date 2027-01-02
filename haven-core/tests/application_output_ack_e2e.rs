//! A decrypted application output is acknowledged once Haven has it.
//!
//! MDK keeps every `MessageReceived` (the decrypted inner event) and
//! `GroupJoined` in its durable pending-output table until the host
//! acknowledges it, and hands every unacknowledged one out again at the next
//! session open (`MessageStorage::list_pending_application_events`). A host
//! that never acknowledges keeps every decrypted location it ever received at
//! rest, and is handed each one again on every launch.

mod helpers;

use std::path::Path;
use std::sync::Arc;

use haven_core::circle::{Circle, CircleConfig, MembershipStatus, CIRCLES_DB_FILENAME};
use haven_core::nostr::mls::storage::{set_engine_write_fault_for_test, EngineWrite};
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::catchup::run_catchup_in_background;
use haven_core::relay::fanout::{LeaveStatus, LEAVE_BOUND_MS};
use haven_core::relay::live_sync::{EngineProcessor, EventBus};
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::RelayManager;
use helpers::drive::{finishes, has_fix, ngid, sealed_by, stored_fix, SECOND_MS};
use helpers::removals::store;
use helpers::stranded::mls_db;
use helpers::{
    assert_no_needles, capture_haven_log, invitable, joins, setup_two_party_group, CircleMember,
};
use nostr::prelude::Event;

const FIX: f64 = 48.85;

/// The ids, in hex, of the outputs `member`'s runtime holds unacknowledged,
/// read beside the live session.
fn owed_output_ids(member: &CircleMember) -> Vec<String> {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let mls = rusqlite::Connection::open(db).expect("the MLS store opens");
    mls.pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| mls.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    let mut rows = mls
        .prepare("SELECT message_id FROM pending_application_events")
        .expect("the outputs are read");
    let ids = rows
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .expect("the outputs are read")
        .map(|id| hex::encode(id.expect("an output's id")))
        .collect();
    ids
}

/// How many outputs `member`'s runtime holds unacknowledged.
fn owed_outputs(member: &CircleMember) -> usize {
    owed_output_ids(member).len()
}

/// Every acknowledgement `member` makes fails (`on`), or succeeds again.
fn acknowledgements_fail(member: &CircleMember, on: bool) {
    let (db, key) = mls_db(member.dir.path());
    set_engine_write_fault_for_test(&db, &key, EngineWrite::AcknowledgeOutputs, on)
        .expect("the ack fault is set");
}

/// Forgets every position `member` keeps: what is there afterwards was handed
/// to Haven since.
fn forget_positions(member: &CircleMember) {
    let forgotten = store(member)
        .execute("DELETE FROM last_known_locations", [])
        .expect("the positions are deleted");
    assert!(forgotten == 1, "premise: the fix had been stored");
}

/// The first receive plane of `member`'s session, asking its circles' relays.
async fn sweeps(member: &CircleMember) {
    let sends = BackgroundSends {
        permitted: false,
        window: None,
        epoch: 0,
    };
    let _ = run_catchup_in_background(&member.circle, &RelayManager::new(), 5, sends).await;
}

/// Alice's circle with Bob joined, and one location Bob sent into it.
struct Fixture {
    alice: CircleMember,
    bob: CircleMember,
    group: GroupId,
    location: Event,
    relay: ScriptedRelay,
}

async fn bob_sends_into_alices_circle() -> Fixture {
    let relay = ScriptedRelay::start();
    let pair = setup_two_party_group(&[relay.url()]).await;
    assert_eq!(
        owed_outputs(&pair.bob),
        0,
        "joining leaves no output waiting for redelivery"
    );
    Fixture {
        location: sealed_by(&pair.bob, &pair.group_id, FIX).await,
        alice: pair.alice,
        bob: pair.bob,
        group: pair.group_id,
        relay,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_received_location_is_acknowledged_and_never_redelivered_after_a_reopen() {
    let fx = bob_sends_into_alices_circle().await;
    let delivered = fx
        .alice
        .circle
        .ingest_for_test(&fx.location)
        .await
        .expect("alice reads");
    assert!(
        has_fix(&delivered, &fx.bob, FIX),
        "precondition: the fix arrived"
    );
    assert_eq!(
        owed_outputs(&fx.alice),
        0,
        "the decrypted fix may not stay at rest once Haven has it"
    );

    forget_positions(&fx.alice);
    let alice = fx.alice.reopen();
    alice.circle.recover_owed_outputs().await;
    let replayed = finishes(&alice).await.replayed;
    assert!(
        replayed.is_empty() && !stored_fix(&alice, &fx.group, &fx.bob, FIX),
        "a reopen must not hand the same fix back again"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_acknowledgement_says_so_without_an_identifier_and_costs_only_a_redelivery() {
    let fx = bob_sends_into_alices_circle().await;
    acknowledgements_fail(&fx.alice, true);
    let circle = Arc::clone(&fx.alice.circle);
    let location = fx.location.clone();
    let lines = Box::pin(capture_haven_log(async move {
        let delivered = circle
            .ingest_for_test(&location)
            .await
            .expect("alice reads");
        assert!(!delivered.is_empty(), "the fix still reaches Haven");
    }))
    .await;
    acknowledgements_fail(&fx.alice, false);

    let warning = lines
        .iter()
        .find(|line| {
            line.message
                .contains("application outputs not acknowledged")
        })
        .expect("a failed acknowledgement must be reported, not swallowed");
    let owed = owed_output_ids(&fx.alice);
    assert!(
        owed.len() == 1,
        "premise: the output is still held for redelivery"
    );
    assert_no_needles(
        std::slice::from_ref(warning),
        &[
            &owed[0],
            &hex::encode(fx.group.as_slice()),
            &hex::encode(ngid(&fx.alice, &fx.group)),
            &fx.alice.pubkey_hex(),
            &fx.bob.pubkey_hex(),
            &fx.location.id.to_hex(),
            fx.relay.url(),
            "127.0.0.1",
            "Fixture",
            "48.85",
        ],
    );
    forget_positions(&fx.alice);
    let alice = fx.alice.reopen();
    alice.circle.recover_owed_outputs().await;
    assert!(
        stored_fix(&alice, &fx.group, &fx.bob, FIX),
        "the unacknowledged fix comes back at the next open, so nothing is lost"
    );
    assert_eq!(
        owed_outputs(&alice),
        0,
        "and the redelivery is acknowledged in its turn"
    );
}

/// Arms an abort on inserts into one table of `member`'s circle store: the
/// unencrypted test store is a plain `SQLite` file.
fn fail_circle_inserts(member: &CircleMember, table: &str) {
    store(member)
        .execute_batch(&format!(
            "CREATE TRIGGER test_insert_fault BEFORE INSERT ON {table}
             BEGIN SELECT RAISE(ABORT, 'injected'); END;"
        ))
        .expect("arm the insert fault");
}

fn clear_circle_insert_fault(dir: &Path) {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    rusqlite::Connection::open(dir.join(CIRCLES_DB_FILENAME))
        .expect("open the circle store")
        .execute_batch("DROP TRIGGER test_insert_fault")
        .expect("disarm the insert fault");
}

/// A location whose row did not commit is not acknowledged: the engine hands it
/// back at the next open instead of losing it to a kill between the two.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_location_whose_row_does_not_commit_is_handed_back_after_a_reopen() {
    let fx = bob_sends_into_alices_circle().await;
    fail_circle_inserts(&fx.alice, "last_known_locations");

    let _ = fx.alice.circle.ingest_for_test(&fx.location).await;
    assert!(
        owed_outputs(&fx.alice) == 1 && !stored_fix(&fx.alice, &fx.group, &fx.bob, FIX),
        "an output Haven could not record stays owed"
    );

    let closed = fx.alice.closed();
    clear_circle_insert_fault(closed.dir.path());
    let alice = closed.opened();
    alice.circle.recover_owed_outputs().await;
    assert!(
        stored_fix(&alice, &fx.group, &fx.bob, FIX),
        "the next open hands the fix back"
    );
}

/// The recovered circle is the one the user accepted: an Accepted membership,
/// and the routing the founder chose — read from the engine's group, never
/// from the transport.
fn assert_recovered_as_founded(reopened: &CircleMember, group: &GroupId, founded: &Circle) {
    let recovered = reopened
        .circle
        .get_circle(group)
        .expect("the circle store is read")
        .expect("the circle the engine joined is the user's circle");
    assert!(
        recovered.membership.status == MembershipStatus::Accepted,
        "the recovered circle is not an accepted one"
    );
    assert!(
        recovered.circle.nostr_group_id == founded.nostr_group_id
            && recovered.circle.relays == founded.relays,
        "the recovered circle does not carry the routing its founder chose"
    );
}

/// Bob, and a circle someone else founded with Bob's public `KeyPackage`, with
/// the gift-wrapped Welcome to it.
struct Invited {
    bob: CircleMember,
    founder: CircleMember,
    /// The circle as its founder recorded it: the routing a recovered circle
    /// must carry.
    founded: Circle,
    welcome: Event,
    relay: ScriptedRelay,
}

/// A circle `founder` founds on `relay` with `invitee`, and the Welcome to it.
async fn founds_with(
    founder: &CircleMember,
    invitee: &CircleMember,
    relay: &ScriptedRelay,
) -> (Circle, Event) {
    let packages = vec![invitable(invitee).await];
    let mut created = founder
        .circle
        .create_circle(
            &founder.keys,
            packages,
            &CircleConfig::new("Lure").with_relays([relay.url().to_owned()]),
        )
        .await
        .expect("create");
    (created.circle, created.welcome_events.remove(0).event)
}

async fn a_group_founded_with_bob() -> Invited {
    let relay = ScriptedRelay::start();
    let (founder, bob) = (CircleMember::new(), CircleMember::new());
    let (circle, welcome) = founds_with(&founder, &bob, &relay).await;
    Invited {
        bob,
        founder,
        founded: circle,
        welcome,
        relay,
    }
}

impl Invited {
    fn group(&self) -> &GroupId {
        &self.founded.mls_group_id
    }
}

/// Whether `member`'s engine holds `group`.
fn holds(member: &CircleMember, group: &GroupId) -> bool {
    member
        .host()
        .read_groups(|groups| groups.find_group(group).is_some())
}

/// Whether `member` has a circle row for `group`.
fn has_circle(member: &CircleMember, group: &GroupId) -> bool {
    member
        .circle
        .get_circle(group)
        .expect("the circle store is read")
        .is_some()
}

/// Bob is invited, and his accept dies before the circle row commits: the
/// engine has joined, Haven has no circle. He is handed back in his next
/// process, where the row can be written again.
async fn bob_accepts_and_the_circle_row_fails() -> Invited {
    let mut fx = a_group_founded_with_bob().await;
    fx.bob
        .circle
        .process_gift_wrapped_invitation(&fx.bob.keys, &fx.welcome)
        .await
        .expect("welcome");
    fail_circle_inserts(&fx.bob, "circles");

    assert!(
        fx.bob
            .circle
            .accept_invitation(&fx.welcome.id)
            .await
            .is_err(),
        "precondition: the circle row cannot be written"
    );
    assert_eq!(
        owed_outputs(&fx.bob),
        1,
        "the join stays owed until Haven has recorded the circle"
    );
    let closed = fx.bob.closed();
    clear_circle_insert_fault(closed.dir.path());
    fx.bob = closed.opened();
    assert!(
        holds(&fx.bob, &fx.founded.mls_group_id) && !has_circle(&fx.bob, &fx.founded.mls_group_id),
        "precondition: joined, and no circle yet"
    );
    fx
}

/// The join is recovered at the next open: the first receive pass records the
/// circle MDK handed back, and only then acknowledges it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_join_is_recorded_by_the_next_session_and_then_acknowledged() {
    let fx = bob_accepts_and_the_circle_row_fails().await;

    sweeps(&fx.bob).await;

    assert_recovered_as_founded(&fx.bob, fx.group(), &fx.founded);
    assert_eq!(
        owed_outputs(&fx.bob),
        0,
        "and the join, recorded, is acknowledged"
    );
}

/// The live plane's first pass recovers it just the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_planes_first_pass_records_an_interrupted_join() {
    let fx = bob_accepts_and_the_circle_row_fails().await;

    EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new())
        .drain_open_advance()
        .await;

    assert_recovered_as_founded(&fx.bob, fx.group(), &fx.founded);
    assert_eq!(
        owed_outputs(&fx.bob),
        0,
        "and the join, recorded, is acknowledged"
    );
}

/// Accepting the same invitation again, after the reopen, records the circle
/// instead of telling the user to ask for a new invite.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepting_an_interrupted_join_again_records_its_circle() {
    let fx = bob_accepts_and_the_circle_row_fails().await;
    fx.bob
        .circle
        .process_gift_wrapped_invitation(&fx.bob.keys, &fx.welcome)
        .await
        .expect("the invitation is offered again");

    let accepted = fx.bob.circle.accept_invitation(&fx.welcome.id).await;

    assert!(
        accepted.is_ok(),
        "a repeat of a join this device holds is not a dead invitation"
    );
    assert_recovered_as_founded(&fx.bob, fx.group(), &fx.founded);
    assert_eq!(
        owed_outputs(&fx.bob),
        0,
        "and the join, recorded, is acknowledged"
    );
}

/// The engine joins any Welcome it is handed. A join that stands with no
/// consent of the user's recorded — here the consent is taken out from under
/// it — is handed back at the next open like any join, and the next session
/// acknowledges it and keeps it hidden: no circle, so nothing is ever sent to
/// it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_join_nobody_accepted_is_acknowledged_and_kept_hidden() {
    let fx = a_group_founded_with_bob().await;
    fx.bob
        .circle
        .process_gift_wrapped_invitation(&fx.bob.keys, &fx.welcome)
        .await
        .expect("welcome");
    fx.bob
        .circle
        .accept_and_die_for_test(&fx.welcome.id)
        .await
        .expect("the engine joins what it is handed");
    assert!(
        store(&fx.bob)
            .execute("DELETE FROM accept_intents", [])
            .expect("the consent is taken out")
            == 1,
        "precondition: the only consent is gone"
    );

    let bob = fx.bob.reopen();
    let group = &fx.founded.mls_group_id;
    assert!(holds(&bob, group), "precondition: the engine joined");
    assert_eq!(
        owed_outputs(&bob),
        1,
        "anti-vacuity: the reopened session is handed the join"
    );
    sweeps(&bob).await;

    assert!(
        !has_circle(&bob, group),
        "a join nobody accepted is never a circle"
    );
    assert_eq!(
        owed_outputs(&bob),
        0,
        "and it is acknowledged, not handed back for ever"
    );
}

/// A circle the user left stays gone when its join is handed back again: the
/// accept intent was spent when the circle was first recorded. A leave's end
/// forgets the group — and the join MDK still owed with it — unless an
/// invitation from one of its members is held unanswered, which keeps the
/// group for that invitation; that is the case where the join can still be
/// handed back, so Bob holds one from the founder when he leaves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_left_circle_whose_join_is_handed_back_stays_gone() {
    let fx = a_group_founded_with_bob().await;
    let (_, another) = founds_with(&fx.founder, &fx.bob, &fx.relay).await;
    acknowledgements_fail(&fx.bob, true);
    joins(&fx.bob, &fx.welcome).await;
    assert!(
        has_circle(&fx.bob, fx.group()),
        "precondition: bob accepted"
    );
    fx.bob
        .circle
        .process_gift_wrapped_invitation(&fx.bob.keys, &another)
        .await
        .expect("the founder's other invitation is held");
    let now_ms = u64::try_from(haven_core::util::unix_now_secs()).expect("after 1970") * SECOND_MS;
    for (at, status) in [
        (now_ms, LeaveStatus::Proposed),
        (now_ms + LEAVE_BOUND_MS, LeaveStatus::Completed),
    ] {
        let left = fx
            .bob
            .circle
            .leave_circle_driven(fx.group(), at)
            .await
            .expect("bob leaves");
        assert_eq!(left.status, status, "precondition: bob leaves");
    }
    acknowledgements_fail(&fx.bob, false);
    assert!(
        holds(&fx.bob, fx.group()),
        "precondition: the held invitation keeps the left group unforgotten"
    );
    assert_eq!(
        owed_outputs(&fx.bob),
        1,
        "precondition: the join's acknowledgement was lost"
    );

    let bob = fx.bob.reopen();
    sweeps(&bob).await;

    assert!(
        !has_circle(&bob, &fx.founded.mls_group_id),
        "the circle the user left does not come back"
    );
    assert_eq!(owed_outputs(&bob), 0, "and its join is acknowledged");
}

/// Nothing of `welcome` reached `bob`: no group, no circle, nothing owed.
fn assert_joined_nothing(bob: &CircleMember, group: &GroupId) {
    assert!(
        !holds(bob, group) && !has_circle(bob, group),
        "a Welcome a receive plane was handed was joined"
    );
    assert_eq!(owed_outputs(bob), 0, "and left an output owed");
}

/// The poll and background planes hand every fetched event to
/// `CircleManager::ingest_polled`. A Welcome handed there — whatever relay
/// served it — is refused before the engine sees it: Bob joins nothing, gains
/// no circle, owes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_handed_to_the_poll_plane_joins_nothing() {
    let fx = a_group_founded_with_bob().await;

    let outcome = fx
        .bob
        .circle
        .ingest_for_test(&fx.welcome)
        .await
        .expect("a refused event is no ingest failure");

    assert!(outcome.is_empty(), "a Welcome was handed on as an output");
    assert_joined_nothing(&fx.bob, fx.group());
    // Anti-vacuity: accepted as an invitation, the same Welcome joins.
    joins(&fx.bob, &fx.welcome).await;
    assert!(holds(&fx.bob, fx.group()), "the Welcome was a live one");
}

/// The live plane, which also carries iOS background bursts, refuses a Welcome
/// a relay delivers on a circle's subscription just the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_delivered_on_the_live_plane_joins_nothing() {
    let fx = a_group_founded_with_bob().await;

    let _ = EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new())
        .process_group_event(&fx.welcome, &[7u8; 32])
        .await;

    assert_joined_nothing(&fx.bob, fx.group());
    joins(&fx.bob, &fx.welcome).await;
    assert!(holds(&fx.bob, fx.group()), "the Welcome was a live one");
}
