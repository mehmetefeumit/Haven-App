//! The `test-utils` seams the Tier-1 soak rig drives, each proved against the
//! real engine.
//!
//! A seam is a promise made to a harness in another crate, so it carries the
//! same obligation as a production promise: a test that fails when it breaks.
//! Every test here drives a genuine session over a genuine `SQLCipher`
//! database — none of them plants a row to "reach" the state it asserts.
//!
//! Most are READ seams; three are not. `set_stored_message_write_fault_for_test`
//! MUTATES a live database so a harness can make a write the engine performs
//! mid-call fail, `CircleManager::forge_future_epoch_for_test` SEALS a crafted
//! event under the group key (a member's outbound power, not a reader's), and
//! a session's address map rewrites the addresses it dials and sends to. They
//! are marked, because "a harness can see state the product does not expose"
//! is not a true description of any of them.
//!
//! The eleven seams and what each is for:
//!
//! 1. `CircleManager::ingest_and_settle_for_test` — one ingest of one event
//!    that keeps production's pre-authentication screen and hands back the
//!    engine's own answer, so a classifier can match a variant instead of
//!    parsing redacted prose, and the advance after it.
//! 2. `CircleManager::stored_reads_for_test` / `stored_input_for_test` — a
//!    stored row's disposition, and the row a message is kept under, which is
//!    what tells a branch loss from an ordinary past-epoch drop.
//! 3. `LiveSyncCore::processor` — the engine processor a quiescence predicate
//!    must read, rather than a second one built over the same state.
//! 4. `CircleManager::circle_rotation_state` — the rotation stamps a harness
//!    must compute gate expectations FROM, because the write side stamps real
//!    time and a stepped policy clock cannot be substituted for them.
//! 5. `openmls_group_keys_for_test` / `delete_openmls_group_state_for_test` —
//!    the only honest way to induce hydration quarantine, which the engine sets
//!    at session open and offers no API to trigger.
//! 6. `set_stored_message_write_fault_for_test` — the WRITE seam: it installs a
//!    `BEFORE UPDATE` abort trigger on the engine's stored-message table, in a
//!    LIVE database, so an in-flight engine call fails on its own write. It
//!    changes what the engine does rather than revealing it, which is why it is
//!    armed and disarmed around one call and never left in place.
//! 7. `StoredReads::buffered_inputs` — a count of the engine's uncapped
//!    future-epoch buffer (Security Rule 12): the only instrument a flood
//!    scenario has to watch that buffer grow.
//! 8. `CircleManager::forge_future_epoch_for_test` — the OUTBOUND seam: it
//!    seals a kind-445 whose outer layer a co-member peels while its cleartext
//!    inner header names another epoch. A relay plane cannot mint this (it holds
//!    no group key); only a member can.
//! 9. The address map: `LiveSyncCore::new_local_with_relay_map_for_test` for
//!    what the live pools dial, `TestOpenOptions::relay_map` for what the
//!    session host sends. A rig that fronts one relay with a distinct address
//!    per device dials the device's address while storage names the shared one.
//!    The harness supplies `Fn(&str) -> String` and nothing wider, so the pool,
//!    the sockets and the one-acknowledgement rule cannot be substituted. Its
//!    socket-opening test lives in `test_utils_seams_sockets.rs`, apart from
//!    this file's process-wide log capture; its gate test is below.
//! 10. `processed_transport_id_count_for_test` — a count of the engine's
//!     processed-transport-id rows for one group: one per peeled wrapper, kept
//!     for the life of the group and never pruned (T-DEDUPE-GROWTH). The engine
//!     exposes no count, so a growth scenario has nothing else to read.
//! 11. `relay::dial_witness` — the relay-plane proof's, not the rig's: while a
//!     `DialWatch` is armed, the admission policy of every client
//!     `verified_client` builds records each relay URL the pool dials, and
//!     admits it exactly as the trait's default does. It is the one record of a
//!     dial to a relay outside a test's world. Its socket test lives in
//!     `test_utils_seams_sockets.rs`; its gate and body tests are below.
//!
//! # Rule 15 over this file
//!
//! `EngineError`, `IngestOutcome` and `CircleError` are MATCHED here, never
//! formatted. There is no `{:?}` of any `haven_core` / `cgka_*` / `nostr` /
//! `openmls` value anywhere below, and no assertion message that interpolates
//! an identifier or an instant.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use haven_core::circle::CircleConfig;
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    delete_openmls_group_state_for_test, openmls_group_keys_for_test,
    processed_transport_id_count_for_test, set_stored_message_write_fault_for_test,
    OpenMlsGroupKey,
};
use haven_core::nostr::mls::types::{
    DeferralLineage, GroupId, IngestOutcome, InputRejectionCategory, LocationMessageResult,
    PreAuthRejection, ScreenedIngest,
};
use haven_core::nostr::mls::StorageConfig;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::{group_cursor_stream, LiveSyncCore};
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::test_seams::{MessageState, OpenMlsContentKind, Settled, StoredReads};
use nostr::prelude::{
    Event, EventBuilder, EventId, FinalizeEvent as _, Keys, Kind, Tag, Timestamp,
};
use tempfile::TempDir;

mod helpers;
use helpers::drive::{epoch, group_messages, ngid, settle, takes_in};
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log_here, haven_core_lines, invitable,
    joins, CircleMember, LogLine,
};

/// Addresses a circle's relay list moves to. Each refuses a dial at once:
/// nothing here needs an answer from them.
const NEXT: [&str; 3] = ["ws://127.0.0.1:2", "ws://127.0.0.1:3", "ws://127.0.0.1:4"];

/// How many convergence passes a device is given to conclude what one ingest
/// left open: one is not promised to be enough, and a passing run needs fewer.
const PASSES: usize = 8;

// ── Fixture ──────────────────────────────────────────────────────────────────

/// The `SQLCipher` database `device`'s session keeps, for a seam that opens a
/// second handle.
fn db_of(device: &CircleMember) -> PathBuf {
    StorageConfig::new(device.dir.path()).database_path()
}

/// A genuine two-member circle built through the public API: create → welcome →
/// accept. Every row under test is one production really wrote.
struct Circle {
    alice: CircleMember,
    bob: CircleMember,
    mls_group_id: GroupId,
    nostr_group_id: [u8; 32],
    relay: ScriptedRelay,
}

async fn two_member_circle(name: &str) -> Circle {
    let relay = ScriptedRelay::start();
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    let result = alice
        .circle
        .create_circle(
            &alice.keys,
            vec![invitable(&bob).await],
            &CircleConfig::new(name).with_relays([relay.url().to_owned()]),
        )
        .await
        .expect("create a circle");
    joins(&bob, &result.welcome_events[0].event).await;
    let mls_group_id = result.circle.mls_group_id;
    Circle {
        nostr_group_id: ngid(&alice, &mls_group_id),
        alice,
        bob,
        mls_group_id,
        relay,
    }
}

/// Promotes Bob to admin so both devices may commit, leaving both on one epoch.
async fn make_co_admins(c: &Circle) {
    let before = group_messages(&c.relay).len();
    let made = c
        .alice
        .circle
        .admin_handoff_driven(&c.mls_group_id, &c.bob.keys.public_key())
        .await
        .expect("alice hands bob the admin bit");
    assert!(
        made.status == EvolutionStatus::Confirmed,
        "premise: the handoff is confirmed"
    );
    let handoff = group_messages(&c.relay).split_off(before);
    takes_in(&c.bob, &c.mls_group_id, &handoff).await;
    assert!(
        epoch(&c.alice, &c.mls_group_id) == epoch(&c.bob, &c.mls_group_id),
        "both devices must sit on one epoch before a same-epoch race means anything"
    );
}

/// A relay-list commit `device` makes and confirms, naming `next` beside the
/// circle's relay: what every co-member must apply.
async fn commit_relay_update(c: &Circle, device: &CircleMember, next: &str) -> Event {
    device
        .circle
        .update_relays_for_test(
            &c.mls_group_id,
            &[c.relay.url().to_owned(), next.to_owned()],
        )
        .await
        .expect("a relay-list commit")
}

/// A location `device` seals now.
async fn sealed(device: &CircleMember, group_id: &GroupId) -> Event {
    helpers::drive::sealed_by(device, group_id, 48.85).await
}

/// A kind-445 naming each of `routes` in an `h` tag of its own, signed by a
/// fresh key as any relay client could.
fn envelope(content: impl Into<String>, routes: &[[u8; 32]], expiration: Option<u64>) -> Event {
    let tags = routes
        .iter()
        .map(|route| Tag::parse(["h", &hex::encode(route)]).expect("a tag"))
        .chain(expiration.map(|at| Tag::expiration(Timestamp::from(at))));
    EventBuilder::new(Kind::MlsGroupMessage, content)
        .tags(tags)
        .finalize(&Keys::generate())
        .expect("sign")
}

/// A well-formed kind-445 routed at the circle whose content is valid base64 of
/// more than the minimum bytes but no seal any member holds the key of.
fn undecryptable(c: &Circle) -> Event {
    envelope("A".repeat(40), &[c.nostr_group_id], None)
}

/// One ingest of `event` by `device` through the typed seam, passing its
/// convergence window before the advance that follows.
async fn taken(device: &CircleMember, event: &Event) -> Settled {
    device
        .circle
        .ingest_and_settle_for_test(event, || device.clocks.pass_the_window())
        .await
        .unwrap_or_else(|_| panic!("the ingest erred"))
}

/// The engine's own answer to one ingest.
fn outcome_of(settled: &Settled) -> &IngestOutcome {
    let Some(ScreenedIngest::Ingested(effects)) = &settled.ingest else {
        panic!("a well-formed envelope passes the pre-authentication screen");
    };
    &effects.outcome
}

/// What `device`'s store holds of the circle, and under `ids`.
async fn reads_of(device: &CircleMember, group_id: &GroupId, ids: &[[u8; 32]]) -> StoredReads {
    device
        .circle
        .stored_reads_for_test(group_id, ids)
        .await
        .unwrap_or_else(|_| panic!("the store is read"))
}

fn locations(results: &[LocationMessageResult]) -> usize {
    results
        .iter()
        .filter(|result| matches!(result, LocationMessageResult::Location { .. }))
        .count()
}

fn has_location(results: &[LocationMessageResult]) -> bool {
    locations(results) > 0
}

/// Whether the circle's relay list on `device` names `relay`.
fn routes_by(device: &CircleMember, group_id: &GroupId, relay: &str) -> bool {
    let (_, relays) = device
        .host()
        .read_groups(|groups| groups.group_routing(group_id))
        .unwrap_or_else(|_| panic!("a live group has routing"));
    relays.iter().any(|named| named == relay)
}

/// The value-free shape of one ingest, so a test can assert which arm the engine
/// took without ever formatting an engine value.
#[derive(PartialEq, Eq, Debug)]
enum Arm {
    Applied,
    PastEpoch,
    Other,
}

/// Ingests `event` — a relay-list commit adding `commit_relay` — through the
/// typed seam ONCE, serves the convergence window MDK's pinned policy holds it
/// in, and reports which arm the engine took: `Applied` when the device now
/// routes by that commit, `PastEpoch` when it kept the branch it was on and
/// discarded this one.
///
/// One event, one ingest: the engine answers a second ingest of the same MLS
/// content as a duplicate, so a helper that ingested twice would classify the
/// second look and turn a branch loss into a duplicate. The arm is read off the
/// group's routing rather than the ingest outcome, because a commit is
/// `Buffered` on arrival and the branch is selected only when its convergence
/// pass closes.
async fn ingest_arm(
    device: &CircleMember,
    group_id: &GroupId,
    event: &Event,
    commit_relay: &str,
) -> Arm {
    let settled = taken(device, event).await;
    if !matches!(
        outcome_of(&settled),
        IngestOutcome::Processed | IngestOutcome::Buffered { .. }
    ) {
        return Arm::Other;
    }
    for _ in 0..PASSES {
        if routes_by(device, group_id, commit_relay) {
            return Arm::Applied;
        }
        let _ = settle(device, group_id).await;
    }
    Arm::PastEpoch
}

/// A same-epoch commit race between the two co-admins: each commits from one
/// epoch, then ingests the other's. The commits, and the arm each device took.
async fn race(c: &Circle) -> ([Event; 2], [Arm; 2]) {
    let by_alice = commit_relay_update(c, &c.alice, NEXT[0]).await;
    let by_bob = commit_relay_update(c, &c.bob, NEXT[1]).await;
    let arms = [
        ingest_arm(&c.alice, &c.mls_group_id, &by_bob, NEXT[1]).await,
        ingest_arm(&c.bob, &c.mls_group_id, &by_alice, NEXT[0]).await,
    ];
    ([by_alice, by_bob], arms)
}

/// The source of `path`, under this crate.
fn source_of(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
        .expect("read a module of this crate")
}

/// The attribute that keeps an item out of a shipped build.
const GATE: &str = "#[cfg(any(test, feature = \"test-utils\"))]";

/// Asserts the item `declaration` opens in `source` carries [`GATE`] as its OWN
/// attribute, not one belonging to an earlier item.
fn assert_gated(source: &str, declaration: &str) {
    let declared = source.find(declaration).expect("the seam is declared here");
    let gate = source[..declared]
        .rfind(GATE)
        .expect("and it carries a gate");
    assert!(
        !source[gate + GATE.len()..declared]
            .lines()
            .any(|line| !line.trim().is_empty()
                && !line.trim_start().starts_with("///")
                && !line.trim_start().starts_with("#[")),
        "the gate must be the seam's OWN attribute, not one belonging to an earlier item"
    );
}

/// Asserts `declaration` is an item of `test_seams`, a module that does not
/// exist without the feature, in a crate that does not build with the feature
/// and without debug assertions.
fn assert_gated_with_its_module(declaration: &str) {
    assert!(
        source_of("src/test_seams/mod.rs").contains(declaration),
        "the seam is declared in the gated module"
    );
    let root = source_of("src/lib.rs");
    assert!(
        root.contains(&format!("{GATE}\npub mod test_seams;")),
        "the gate must be the module's OWN attribute, not one belonging to an earlier item"
    );
    assert!(
        root.contains(
            "#[cfg(all(feature = \"test-utils\", not(debug_assertions)))]\ncompile_error!("
        ),
        "a release build with the feature must not compile"
    );
}

// ── Seam 1: the typed ingest keeps production's pre-authentication screen ────

/// The NIP-40 `expiration` tag is not a validity signal (Marmot
/// `transports/nostr.md:190-192`): a co-member's commit carrying a past
/// `expiration` is applied, while an envelope carrying two `#h` tags is still
/// refused before authentication.
#[tokio::test]
async fn typed_ingest_never_screens_on_expiration_and_keeps_the_malformed_screen() {
    let c = two_member_circle("typed expiry").await;
    let commit = commit_relay_update(&c, &c.alice, NEXT[0]).await;
    let expired = envelope(commit.content.clone(), &[c.nostr_group_id], Some(1));
    assert_eq!(
        ingest_arm(&c.bob, &c.mls_group_id, &expired, NEXT[0]).await,
        Arm::Applied,
        "an expired but member-sealed commit must reach the engine and apply"
    );
    assert!(
        epoch(&c.bob, &c.mls_group_id) == epoch(&c.alice, &c.mls_group_id),
        "both stand on one epoch"
    );

    let double_h = envelope(commit.content, &[c.nostr_group_id, [0x11; 32]], None);
    assert_malformed(&taken(&c.bob, &double_h).await);
}

#[tokio::test]
async fn typed_ingest_keeps_the_malformed_screen() {
    let c = two_member_circle("typed malformed").await;
    // No `h` tag at all: the pure pre-engine parse rejects it, and that is a
    // pre-authentication judgement, never an un-applied message.
    let unroutable = envelope("no routing tag", &[], None);
    assert_malformed(&taken(&c.bob, &unroutable).await);
}

fn assert_malformed(settled: &Settled) {
    assert!(
        matches!(
            settled.ingest,
            Some(ScreenedIngest::RejectedBeforeAuth(
                PreAuthRejection::Malformed
            ))
        ),
        "the typed seam must run production's pre-engine transport parse"
    );
}

#[tokio::test]
async fn typed_ingest_applies_a_real_group_event() {
    let c = two_member_circle("typed apply").await;
    let sent = sealed(&c.alice, &c.mls_group_id).await;
    let settled = taken(&c.bob, &sent).await;
    assert!(
        matches!(outcome_of(&settled), IngestOutcome::Processed) && has_location(&settled.replayed),
        "the seam is production's body, so it must APPLY what production applies"
    );
}

// ── Seam 1: a genuine same-epoch commit race ────────────────────────────────

/// The engine's fork resolution, walked through the typed seam with two REAL
/// commits — never a planted row.
///
/// Both co-admins commit from one epoch and each ingests the other's. The
/// ordering key is content-derived and the comparison symmetric, so the same
/// commit wins on both devices: one side applies the peer's branch and the other
/// keeps its own. WHICH side that is varies with the commits' own fresh
/// randomness, so "exactly one of each" is the invariant — naming a winner would
/// be a coin flip dressed up as an assertion.
#[tokio::test]
async fn a_same_epoch_race_costs_exactly_one_branch() {
    let c = two_member_circle("race").await;
    make_co_admins(&c).await;
    let (_, arms) = race(&c).await;
    assert_eq!(
        arms.iter().filter(|a| **a == Arm::PastEpoch).count(),
        1,
        "a same-epoch race must cost exactly one branch"
    );
    assert_eq!(
        arms.iter().filter(|a| **a == Arm::Applied).count(),
        1,
        "and the other device must APPLY the surviving branch, not drop it too"
    );

    // Convergence is the point of the resolution, so it is asserted as
    // behaviour: one epoch, and a location that really crosses.
    assert!(
        epoch(&c.alice, &c.mls_group_id) == epoch(&c.bob, &c.mls_group_id),
        "both devices must land on one epoch after the race resolves"
    );
    let sent = sealed(&c.alice, &c.mls_group_id).await;
    assert!(
        has_location(
            &c.bob
                .circle
                .ingest_for_test(&sent)
                .await
                .expect("bob ingests")
        ),
        "equal epoch NUMBERS are not convergence; a decrypt is"
    );
}

// ── Seam 2: the stored row ──────────────────────────────────────────────────

/// The row read is what tells a branch loss from every other disposition,
/// proved on the loser of a REAL same-epoch commit race — never on a planted
/// row.
///
/// # Why the row is not addressed by the event id
///
/// A device that opens a message keeps it under a CONTENT-derived id — SHA-256
/// over the peeled MLS bytes — and deliberately NOT under the transport event
/// id, so that one MLS message re-wrapped in a fresh kind-445 envelope collapses
/// to a single duplicate. So the row a peer's commit is kept under is named from
/// its author's own row (`StoredInput::received_id`); a classifier that guessed
/// the event id would quietly read no row, or the wrong one, and report a fork
/// that never happened.
#[tokio::test]
async fn the_probe_reports_the_branch_the_engine_discarded() {
    let c = two_member_circle("probe").await;
    make_co_admins(&c).await;
    let from = epoch(&c.alice, &c.mls_group_id);
    let by_alice = commit_relay_update(&c, &c.alice, NEXT[0]).await;
    let by_bob = commit_relay_update(&c, &c.bob, NEXT[1]).await;
    // Each commit under the id its receiver will keep it by, read while it is
    // the author's only commit from the epoch both were made at.
    let mut kept_under = Vec::new();
    for author in [&c.bob, &c.alice] {
        let stored = author
            .circle
            .stored_input_for_test(&c.mls_group_id, OpenMlsContentKind::Commit, from)
            .await
            .unwrap_or_else(|_| panic!("the author holds its own commit's row"));
        kept_under.push(stored.received_id());
        assert!(
            author
                .circle
                .stored_input_for_test(&c.mls_group_id, OpenMlsContentKind::Commit, from + 1)
                .await
                .is_err(),
            "the row carries the commit's own source epoch, and none later"
        );
    }

    let arms = [
        ingest_arm(&c.alice, &c.mls_group_id, &by_bob, NEXT[1]).await,
        ingest_arm(&c.bob, &c.mls_group_id, &by_alice, NEXT[0]).await,
    ];
    let mut losses = 0;
    for ((device, arm), id) in [(&c.alice, &arms[0]), (&c.bob, &arms[1])]
        .into_iter()
        .zip(&kept_under)
    {
        let read = reads_of(device, &c.mls_group_id, std::slice::from_ref(id)).await;
        let row = read.ids[0].row.as_ref().expect("the peer's commit is kept");
        if *arm == Arm::PastEpoch {
            losses += 1;
            assert!(
                row.state == MessageState::ConvergenceDeferred,
                "the device that kept its branch keeps the peer's commit as convergence \
                 input and never applied — which is what tells it from an ordinary \
                 past-epoch drop (`Failed`)"
            );
        } else {
            assert!(
                row.state == MessageState::Processed,
                "the device that APPLIED the surviving branch holds it applied"
            );
        }
        assert!(!row.raw, "an opened commit is no raw envelope");
        assert!(
            epoch(device, &c.mls_group_id) == from + 1,
            "both racing commits were made from the epoch below the surviving tip"
        );
    }
    assert_eq!(losses, 1, "a same-epoch race costs exactly one branch");

    let missing = reads_of(&c.alice, &c.mls_group_id, &[[0; 32]]).await;
    assert!(
        missing.ids[0].row.is_none() && !missing.ids[0].processed,
        "an id no row uses must read as absent, never as a default disposition"
    );
}

// ── Rule 15: forcing the fork path leaks no identifier ──────────────────────

/// The third-party crates that wrote one of `lines`.
fn third_parties(lines: &[LogLine]) -> BTreeSet<&str> {
    lines
        .iter()
        .filter_map(|line| line.target.split("::").next())
        .filter(|root| *root != "haven_core")
        .collect()
}

/// The whole fork scenario is run inside a log capture with every identifier it
/// holds planted as a needle, and no line this crate wrote carries any of them.
///
/// The needles are the values the engine holds while the fork resolves: the real
/// MLS group id, the public `nostr_group_id`, both members' pubkeys, both
/// commits' event ids, the circle's relay and the circle name. The engine's own
/// error prose, which can carry absolute epochs, must reach no line either.
///
/// # The third-party residual, named rather than hidden
///
/// `openmls` logs the ENTIRE MLS group context as hex on
/// `openmls::ciphersuite::kdf_label` at debug level — group id, group name and
/// relay URLs included. No change inside `haven-core` can silence it; the only
/// lever is the log filter installed in `rust_builder::api::init_app` (the
/// release log silencer). So the needle assertion narrows to this crate's own
/// lines, and the root-target assertion below bounds the residual: a NEW
/// dependency logging on the MLS fork path reddens this test and gets reviewed
/// rather than inherited. Making the commits opens a loopback socket; resolving
/// the fork opens none, so that part is captured apart.
#[tokio::test]
async fn fork_classification_leaks_no_identifier() {
    const CIRCLE_NAME: &str = "fork needle circle";
    let made: Mutex<Option<(Circle, [Event; 2])>> = Mutex::new(None);
    let mut lines = capture_haven_log_here(async {
        let c = two_member_circle(CIRCLE_NAME).await;
        make_co_admins(&c).await;
        let by_alice = commit_relay_update(&c, &c.alice, NEXT[0]).await;
        let by_bob = commit_relay_update(&c, &c.bob, NEXT[1]).await;
        *made.lock().unwrap() = Some((c, [by_alice, by_bob]));
    })
    .await;
    let (c, [by_alice, by_bob]) = made.into_inner().unwrap().expect("the commits were made");

    let branch_losses = Mutex::new(0);
    let fork = capture_haven_log_here(async {
        let arms = [
            ingest_arm(&c.alice, &c.mls_group_id, &by_bob, NEXT[1]).await,
            ingest_arm(&c.bob, &c.mls_group_id, &by_alice, NEXT[0]).await,
        ];
        *branch_losses.lock().unwrap() = arms.iter().filter(|a| **a == Arm::PastEpoch).count();
    })
    .await;
    assert_eq!(
        branch_losses.into_inner().unwrap(),
        1,
        "the capture must span a real branch loss, or its absences prove nothing"
    );
    assert!(
        third_parties(&fork) == BTreeSet::from(["openmls"]),
        "openmls is the one known third-party logger on this path and the release \
         log silencer is its only lever; a new one must be reviewed, not inherited"
    );

    lines.extend(fork);
    assert_some_line_from(&lines, "haven_core");
    let needles = [
        hex::encode(c.mls_group_id.as_slice()),
        hex::encode(c.nostr_group_id),
        c.alice.pubkey_hex(),
        c.bob.pubkey_hex(),
        by_alice.id.to_hex(),
        by_bob.id.to_hex(),
        c.relay.url().to_owned(),
        CIRCLE_NAME.to_owned(),
    ];
    let borrowed: Vec<&str> = needles.iter().map(String::as_str).collect();
    assert_no_needles(&haven_core_lines(&lines), &borrowed);

    // The absolute-epoch half. An epoch is a small decimal, so it cannot be a
    // needle without matching arbitrary prose; what CAN be asserted is that the
    // one thing on this path carrying one — the engine's own fork error text,
    // whose format is "forked epoch: last stable {…}, conflicting {…}" — reached
    // no line at all.
    for line in &lines {
        let text = line.message.to_lowercase();
        assert!(
            !text.contains("forked epoch")
                && !text.contains("last stable")
                && !text.contains("conflicting "),
            "the engine's fork error prose reached a log line, and it carries two \
             absolute epochs (Security Rule 15)"
        );
    }
}

// ── Seam 3: the processor accessor reaches the core's own engine ─────────────

#[tokio::test]
async fn the_processor_accessor_reaches_the_cores_own_processor() {
    let c = two_member_circle("processor").await;
    let group_hex = hex::encode(c.nostr_group_id);
    let stream = group_cursor_stream(&group_hex);
    let core = LiveSyncCore::new_local(Arc::clone(&c.alice.circle));

    assert!(
        core.processor().all_advances_consumed(),
        "a core with no open generation owes no advance"
    );
    core.processor()
        .note_subscription_opened(&group_hex, 1_700_000_000);
    assert!(
        !core.processor().all_advances_consumed(),
        "an open generation owes an advance — read back THROUGH the accessor, so a \
         fresh processor per call would have answered otherwise"
    );
    assert!(
        core.processor().note_end_of_stored_events(&group_hex),
        "the first EOSE of a generation issues its advance"
    );
    assert!(
        !core.processor().note_end_of_stored_events(&group_hex),
        "and the same generation advances exactly once"
    );
    assert!(
        c.alice
            .circle
            .read_sync_cursor(&stream)
            .expect("read the cursor")
            .is_some(),
        "the advance must land in the SAME CircleManager the core was built over"
    );
}

// ── Seam 4: the rotation stamps come back from the write side ───────────────

#[tokio::test]
async fn circle_rotation_state_reads_back_what_the_write_side_stamped() {
    let c = two_member_circle("rotation stamps").await;
    let stamps = || {
        c.bob
            .circle
            .circle_rotation_state(&c.nostr_group_id)
            .expect("read the stamps")
    };
    let before = stamps();
    assert!(
        before.last_epoch_change_seen_at_ms.is_none()
            && before.last_inbound_event_at_ms.is_none()
            && before.last_rotation_at_ms.is_none(),
        "a circle that has seen no inbound group event carries no evidence, and a \
         gate must read that as 'no evidence' rather than as 'just now'"
    );

    let commit = commit_relay_update(&c, &c.alice, NEXT[0]).await;
    // An hour ahead of the system clock: a stamp computed from the device's
    // stepped clock would land outside the bracket below.
    c.bob.clocks.advance(std::time::Duration::from_hours(1));
    // An applied commit names no author, so it stamps the epoch alone; a
    // co-member's message is what stamps an arrival.
    let floor_ms = haven_core::util::unix_now_millis();
    assert_eq!(
        ingest_arm(&c.bob, &c.mls_group_id, &commit, NEXT[0]).await,
        Arm::Applied,
        "premise: bob applies the commit"
    );
    let applied = stamps();
    let sent = sealed(&c.alice, &c.mls_group_id).await;
    assert!(
        has_location(&taken(&c.bob, &sent).await.replayed),
        "premise: bob reads the location"
    );
    let ceiling_ms = haven_core::util::unix_now_millis();

    let after = stamps();
    for stamp in [
        applied.last_epoch_change_seen_at_ms,
        after.last_inbound_event_at_ms,
    ] {
        let at = stamp.expect("an applied commit and a read message each stamp their instant");
        assert!(
            (floor_ms..=ceiling_ms).contains(&at),
            "the stamp must be the REAL instant the write side recorded, which is \
             exactly why a harness may never compute a gate expectation from its \
             own clock offset"
        );
    }
    assert!(
        after.last_rotation_at_ms.is_none(),
        "only a confirmed REPAIR rotation spends the rate limit; applying a peer's \
         commit must not"
    );
}

// ── Seam 5: inducing hydration quarantine ───────────────────────────────────

/// The engine sets hydration quarantine only at session open and exposes no way
/// to trigger it, so the only honest induction is to remove the `OpenMLS` state
/// one group hydrates from — on a CLOSED database — and reopen.
#[tokio::test]
async fn deleting_one_groups_openmls_state_quarantines_exactly_that_group() {
    let key = StorageConfig::test_sqlcipher_key().expect("the test key");
    let device = CircleMember::new();
    let db = db_of(&device);
    let keys_held = || openmls_group_keys_for_test(&db, &key).expect("read the openmls group keys");

    let healthy = create_circle(&device, "healthy").await;
    // Rule 14: only a CLOSED database may be opened by a second handle.
    let device = device.closed();
    let before = keys_held();

    let device = device.opened();
    let victim = create_circle(&device, "victim").await;
    let device = device.closed();
    let after = keys_held();

    // Key discovery by set difference: `openmls_values.group_key` is an opaque
    // serde encoding, so the victim is identified as the single key the second
    // circle added — never by decoding one.
    let added: Vec<OpenMlsGroupKey> = after
        .iter()
        .filter(|k| !before.contains(k))
        .cloned()
        .collect();
    assert_eq!(
        added.len(),
        1,
        "creating one circle must add exactly one OpenMLS group key; anything else \
         means the pinned engine's schema or key encoding moved and this injection \
         needs re-aiming — NOT that the invariant under test changed"
    );

    let removed = delete_openmls_group_state_for_test(&db, &key, &added[0])
        .expect("delete the victim's OpenMLS state");
    assert!(
        removed > 0,
        "a group key matching no row would make the reopen below vacuous"
    );

    let reopened = device.opened();
    let (victim_is, healthy_is) = reopened.host().read_groups(|groups| {
        let quarantined = groups.quarantined_group_ids();
        (
            quarantined.contains(&victim),
            quarantined.contains(&healthy),
        )
    });
    assert!(
        victim_is,
        "a group whose OpenMLS state will not load must be quarantined at open"
    );
    assert!(
        !healthy_is,
        "and a sibling group in the SAME database must not be"
    );
    reopened
        .circle
        .seal_location_for_test(&healthy, &LocationMessage::new(51.5, -0.12))
        .await
        .expect("the healthy sibling must still send after the reopen");
}

/// A one-invitee circle of `founder`'s, by its MLS group id. Its relay refuses
/// a dial at once.
async fn create_circle(founder: &CircleMember, name: &str) -> GroupId {
    let invitee = CircleMember::new();
    founder
        .circle
        .create_circle(
            &founder.keys,
            vec![invitable(&invitee).await],
            &CircleConfig::new(name).with_relays([NEXT[0].to_owned()]),
        )
        .await
        .expect("create a circle")
        .circle
        .mls_group_id
}

// ── Seam 6: the write fault ─────────────────────────────────────────────────

/// Whether `device`'s ingest of `event` failed, as a plane reads it, and
/// handed nothing on.
async fn ingest_fails(device: &CircleMember, event: &Event) -> bool {
    device
        .circle
        .ingest_and_settle_for_test(event, || ())
        .await
        .map_or(true, |settled| {
            settled.ingest.is_none() && !has_location(&settled.replayed)
        })
}

/// The one MUTATION seam: arming it makes the engine's own stored-message write
/// fail, and disarming it restores the call it broke.
///
/// Both directions are asserted, because a fault that could not be lifted would
/// make every later test in the same database a fiction, and a fault that never
/// bit would make the tests it exists for vacuous.
#[tokio::test]
async fn the_write_fault_breaks_exactly_one_engine_write_and_then_lets_go() {
    let c = two_member_circle("write fault").await;
    // ALICE's database, because the seam is only useful against a LIVE session:
    // the write it breaks is one the engine makes in the middle of a call.
    let (db, key) = (
        db_of(&c.alice),
        StorageConfig::test_sqlcipher_key().expect("the test key"),
    );

    let first = sealed(&c.bob, &c.mls_group_id).await;
    set_stored_message_write_fault_for_test(&db, &key, true).expect("arm the fault");
    assert!(
        ingest_fails(&c.alice, &first).await,
        "armed, the engine's own stored-message write must fail the ingest — the \
         seam is useless if the call it is aimed at still succeeds"
    );
    set_stored_message_write_fault_for_test(&db, &key, false).expect("disarm the fault");

    let second = sealed(&c.bob, &c.mls_group_id).await;
    let settled = taken(&c.alice, &second).await;
    assert!(
        matches!(outcome_of(&settled), IngestOutcome::Processed) && !settled.errored,
        "disarmed, the same call must succeed again: a fault that outlived its \
         own scope would make every later assertion in this database a fiction"
    );
}

/// A peer message whose ingest a storage fault aborted is not lost and not
/// doubled: its redelivery is processed once and delivers one location, and a
/// further one is a duplicate that delivers nothing.
///
/// MDK writes the wrapper's id, the ratchet step and the output in one
/// transaction, so a failed durable write leaves the id unrecorded. That
/// record is the observable read here, by its count and by id: an event it
/// names is answered as a duplicate for good, so a cursor held on the error
/// (Security Rule 12) brings the event back only while the record lacks it.
#[tokio::test]
async fn an_ingest_a_storage_fault_aborted_is_taken_in_when_redelivered() {
    let c = two_member_circle("faulted ingest").await;
    let (db, key) = (
        db_of(&c.alice),
        StorageConfig::test_sqlcipher_key().expect("the test key"),
    );
    let recorded = || {
        processed_transport_id_count_for_test(&db, &key, &c.mls_group_id)
            .expect("read the processed-id count")
    };
    let event = sealed(&c.bob, &c.mls_group_id).await;
    let id = [event.id.to_bytes()];
    let before = recorded();

    set_stored_message_write_fault_for_test(&db, &key, true).expect("arm the fault");
    let faulted = ingest_fails(&c.alice, &event).await;
    set_stored_message_write_fault_for_test(&db, &key, false).expect("disarm the fault");
    assert!(faulted, "precondition: the fault aborted the ingest");
    let held = reads_of(&c.alice, &c.mls_group_id, &id).await;
    assert!(
        recorded() == before && !held.ids[0].processed,
        "the aborted ingest was recorded as seen"
    );

    let redelivered = taken(&c.alice, &event).await;
    assert!(
        matches!(outcome_of(&redelivered), IngestOutcome::Processed) && !redelivered.errored,
        "the redelivery was not processed"
    );
    assert!(
        locations(&redelivered.replayed) == 1,
        "the redelivery did not deliver exactly one location"
    );
    let held = reads_of(&c.alice, &c.mls_group_id, &id).await;
    assert!(
        recorded() == before + 1 && held.ids[0].processed,
        "the redelivery was not recorded as seen exactly once"
    );

    let again = taken(&c.alice, &event).await;
    assert!(
        matches!(
            outcome_of(&again),
            IngestOutcome::Ignored {
                category: InputRejectionCategory::Duplicate,
                ..
            }
        ),
        "a delivery after the one that succeeded is not a duplicate"
    );
    assert!(
        locations(&again.replayed) == 0 && recorded() == before + 1,
        "a duplicate delivered a location, or was recorded"
    );
}

/// The seam does not exist without the feature that gates it.
///
/// Structural rather than behavioural, because a test cannot compile against a
/// symbol that is not there: what is asserted is that the declaration carries
/// the gate, in the same file the shipped build compiles. A mutation seam in a
/// shipped build is a lever on the user's MLS store.
#[test]
fn the_write_fault_is_gated_by_the_test_utils_feature() {
    assert_gated(
        &source_of("src/nostr/mls/storage.rs"),
        "pub fn set_stored_message_write_fault_for_test",
    );
}

/// A database the engine never wrote is refused, loudly, instead of reporting an
/// empty key set — which a caller would read as "this circle added no group" and
/// then quietly delete nothing.
#[tokio::test]
async fn the_injection_seam_refuses_a_database_the_engine_never_wrote() {
    let key = StorageConfig::test_sqlcipher_key().expect("the test key");

    // A real key, so the refusals below are about the DATABASE rather than about
    // a handle this test invented — which it could not: the type is opaque and
    // has no constructor outside its module.
    let device = CircleMember::new();
    create_circle(&device, "refusal").await;
    let db = db_of(&device);
    let _closed = device.closed();
    let group = openmls_group_keys_for_test(&db, &key)
        .expect("a real store answers")
        .into_iter()
        .next()
        .expect("a confirmed circle has OpenMLS state");

    let empty = TempDir::new().expect("temp dir");
    let no_schema = empty.path().join("session.sqlite");
    assert!(
        openmls_group_keys_for_test(&no_schema, &key).is_err(),
        "a store with no engine schema must be an error, never an empty answer"
    );
    assert!(
        delete_openmls_group_state_for_test(&no_schema, &key, &group).is_err(),
        "and a delete against it must not report success"
    );
}

// ── Seam 7: the convergence-buffer count ─────────────────────────────────────

/// How many future-epoch inputs `device` buffers for the circle.
async fn buffered(device: &CircleMember, group_id: &GroupId) -> usize {
    reads_of(device, group_id, &[]).await.buffered_inputs
}

/// The count starts at zero, grows by one when a co-member's future-header
/// forgery is buffered, and drains once the tip catches up to the forged epoch.
///
/// The forgery is minted through seam 8 (`forge_future_epoch_for_test`), which
/// is the only honest way to reach this store: it is the one wire shape that
/// grows the engine's uncapped convergence buffer, and a planted row would prove
/// nothing about whether the engine really buffers it.
#[tokio::test]
async fn the_convergence_count_grows_on_a_buffered_future_header_and_drains_at_the_tip() {
    let c = two_member_circle("conv buffer").await;
    let tip = epoch(&c.bob, &c.mls_group_id);
    assert_eq!(
        buffered(&c.bob, &c.mls_group_id).await,
        0,
        "a healthy circle buffers nothing"
    );

    let forged = forged(&c, tip + 3).await;
    assert!(
        matches!(
            outcome_of(&taken(&c.bob, &forged).await),
            IngestOutcome::Buffered { .. }
        ),
        "a future-epoch application message is buffered, never delivered or dropped"
    );
    assert_eq!(
        buffered(&c.bob, &c.mls_group_id).await,
        1,
        "the future-epoch row is in the convergence buffer this count exists to watch"
    );

    // The real chain arriving: three relay-list commits raise Bob's tip past the
    // forged row's epoch, and a row that is no longer FUTURE leaves the count.
    for relay in NEXT {
        let commit = commit_relay_update(&c, &c.alice, relay).await;
        assert_eq!(
            ingest_arm(&c.bob, &c.mls_group_id, &commit, relay).await,
            Arm::Applied,
            "bob applies the commit"
        );
    }
    assert!(
        epoch(&c.bob, &c.mls_group_id) >= tip + 3,
        "bob's tip must reach the forged row's epoch"
    );
    assert_eq!(
        buffered(&c.bob, &c.mls_group_id).await,
        0,
        "a row is no longer future once the tip catches up, so the count drains"
    );
}

/// A location of Alice's, sealed again with its inner header naming
/// `inner_epoch`.
async fn forged(c: &Circle, inner_epoch: u64) -> Event {
    let genuine = sealed(&c.alice, &c.mls_group_id).await;
    c.alice
        .circle
        .forge_future_epoch_for_test(&c.mls_group_id, &genuine, inner_epoch)
        .await
        .unwrap_or_else(|_| panic!("a co-member seals it"))
}

/// The negative half: an event the device cannot peel is retained in the CAPPED
/// `PeelDeferred` store, raw, so the convergence count stays at zero while that
/// other store fills.
///
/// Without this the count could silently be watching the wrong store, and a
/// bounded `PeelDeferred` curve would be reported as growth of the uncapped one.
#[tokio::test]
async fn an_unpeelable_event_fills_peel_deferred_and_leaves_the_convergence_count_zero() {
    let c = two_member_circle("peel deferred").await;
    let event = undecryptable(&c);
    let settled = taken(&c.bob, &event).await;
    assert!(
        matches!(
            outcome_of(&settled),
            IngestOutcome::TransportDeferred {
                lineage: DeferralLineage::Uncontested,
                ..
            }
        ),
        "an event the device cannot peel is retained, reported TransportDeferred \
         with no competing branch"
    );
    let read = reads_of(&c.bob, &c.mls_group_id, &[id_of(&event)]).await;
    assert!(
        read.ids[0]
            .row
            .as_ref()
            .is_some_and(|row| row.raw && row.state == MessageState::PeelDeferred),
        "premise: the other store holds it, raw"
    );
    assert_eq!(
        read.buffered_inputs, 0,
        "a PeelDeferred row is raw transport, not opened MLS bytes, so the count \
         never sees it — the count watches the uncapped buffer alone"
    );
}

fn id_of(event: &Event) -> [u8; 32] {
    EventId::to_bytes(event.id)
}

#[test]
fn convergence_buffer_len_is_gated_by_its_own_test_utils_attribute() {
    assert_gated_with_its_module("pub async fn stored_reads_for_test(");
}

// ── Seam 8: the outbound future-header seal ──────────────────────────────────

/// The seal is peelable by a co-member at the current epoch, and its buffering
/// turns on the FUTURE inner header alone: a seal at the current epoch is a
/// genuine message the engine applies.
///
/// The negative half is the proof the seam edits the epoch where the engine
/// reads it: if it did not, a current-epoch seal and a future one would behave
/// alike.
#[tokio::test]
async fn the_forge_seam_buffers_a_future_header_and_applies_a_current_one() {
    let c = two_member_circle("forge seam").await;
    let tip = epoch(&c.alice, &c.mls_group_id);

    let future = forged(&c, tip + 5).await;
    // The seal is application-shaped on the wire: kind 445 WITH a NIP-40
    // expiration, exactly as a real location — so a wire classifier that reads
    // the absence of an expiration as a commit classes it as an application
    // message.
    assert!(
        future.kind == Kind::MlsGroupMessage,
        "the seal is a kind-445"
    );
    assert!(
        future.tags.expiration().is_some(),
        "the seal must carry a NIP-40 expiration, or it reads as a commit on the wire"
    );
    assert!(
        matches!(
            outcome_of(&taken(&c.bob, &future).await),
            IngestOutcome::Buffered { .. }
        ),
        "the outer layer peeled (a co-member sealed it) and the future inner header buffered it"
    );

    let current = forged(&c, tip).await;
    let settled = taken(&c.bob, &current).await;
    assert!(
        matches!(outcome_of(&settled), IngestOutcome::Processed) && has_location(&settled.replayed),
        "a current-epoch seal is a real message the engine applies, not a buffered one"
    );
}

#[test]
fn forge_future_header_is_gated_by_its_own_test_utils_attribute() {
    assert_gated_with_its_module("pub async fn forge_future_epoch_for_test(");
}

// ── Seam 9: a session's address map (socket test: test_utils_seams_sockets.rs)

#[test]
fn new_local_with_relay_map_is_gated_by_its_own_test_utils_attribute() {
    let session = source_of("src/relay/live_sync/session.rs");
    assert_gated(&session, "pub fn new_local_with_relay_map_for_test(");
    // "Cannot substitute a transport" holds only while a map turns one address
    // into another and is private to the session: each is pinned in both halves.
    assert_gated(&session, "    dial: Option<DialMap>,");
    assert_gated(
        &session,
        "type DialMap = Arc<dyn Fn(&str) -> String + Send + Sync>;",
    );
    assert!(
        !session.contains("pub dial:") && !session.contains("pub(crate) dial:"),
        "the live plane's map stays private to the session module"
    );
    assert_gated_with_its_module("pub type RelayMap = Arc<dyn Fn(&str) -> String + Send + Sync>;");
    assert_gated(
        &source_of("src/nostr/mls/open.rs"),
        "pub struct TestOpenOptions {",
    );
}

// ── Seam 10: the processed-transport-id count ───────────────────────────────

/// One row per wrapper the engine peeled, and only then: a co-member's location
/// grows the count by exactly one, its redelivery by none, and an event the
/// device cannot peel by none.
#[tokio::test]
async fn the_processed_id_count_grows_once_per_peeled_wrapper_and_never_on_a_duplicate() {
    let c = two_member_circle("processed ids").await;
    let (db, key) = (
        db_of(&c.bob),
        StorageConfig::test_sqlcipher_key().expect("the test key"),
    );
    let count = || {
        processed_transport_id_count_for_test(&db, &key, &c.mls_group_id)
            .expect("read the processed-id count")
    };
    let before = count();

    let sent = sealed(&c.alice, &c.mls_group_id).await;
    assert!(matches!(
        outcome_of(&taken(&c.bob, &sent).await),
        IngestOutcome::Processed
    ));
    assert!(
        count() == before + 1,
        "a peeled wrapper is recorded exactly once"
    );

    assert!(matches!(
        outcome_of(&taken(&c.bob, &sent).await),
        IngestOutcome::Ignored { .. }
    ));
    assert!(count() == before + 1, "a duplicate records nothing");

    assert!(matches!(
        outcome_of(&taken(&c.bob, &undecryptable(&c)).await),
        IngestOutcome::TransportDeferred { .. }
    ));
    assert!(
        count() == before + 1,
        "a wrapper the device could not peel is not a processed one"
    );
}

/// A database the engine never wrote is an error, never a count of zero, which
/// a growth scenario would read as "nothing was peeled".
#[test]
fn the_processed_id_count_refuses_a_database_the_engine_never_wrote() {
    let empty = TempDir::new().expect("temp dir");
    let key = StorageConfig::test_sqlcipher_key().expect("the test key");
    assert!(processed_transport_id_count_for_test(
        &empty.path().join("session.sqlite"),
        &key,
        &GroupId::new(vec![7u8; 32]),
    )
    .is_err());
}

#[test]
fn the_processed_id_count_is_gated_by_its_own_test_utils_attribute() {
    assert_gated(
        &source_of("src/nostr/mls/storage.rs"),
        "pub fn processed_transport_id_count_for_test",
    );
}

// ── Seam 11: the dial witness (socket test: test_utils_seams_sockets.rs) ────

/// The policy's dial hook exists only with the feature, and is the trait's
/// default with a note before it: it admits every dial and refuses none, so
/// the witness can change what a test observes and never what a client does.
#[test]
fn the_dial_witness_is_gated_and_admits_exactly_as_the_default_does() {
    let source = source_of("src/relay/verified.rs");
    assert_gated(&source, "fn admit_connection<");
    let declaration = source.find("fn admit_connection<").expect("the hook");
    let open = declaration + source[declaration..].find('{').expect("a body");
    let close = open + source[open..].find("\n    }\n").expect("the body ends");
    let body: String = source[open + 1..close]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(body == "super::dial_witness::note(relay_url.as_str());Box::pin(asyncmove{Ok(AdmitStatus::Success)})", "the hook does more than note the dial and admit it");
    let module = source_of("src/relay/mod.rs");
    assert!(
        module.contains(&format!("{GATE}\npub mod dial_witness;")),
        "the witness module is gated by its own attribute"
    );
}
