//! Per-circle sync-cursor integration tests over an in-process relay.
//!
//! # What these used to assert, and why that premise was a defect
//!
//! The Dark Matter port (DM-5a) re-expressed this file's surviving invariants
//! over the observable CURSOR, on the premise that "a delivered `kind:445`
//! advances the per-circle cursor to its `created_at`" — which the DM engine
//! made true for undecryptable and unknown-group events too, since it reports
//! them as `Ok(Stale)` rather than an error.
//!
//! That premise is the vulnerability. A `kind:445`'s outer envelope is signed by
//! a throwaway ephemeral key, its `#h` routing tag is the circle's PUBLIC
//! `nostr_group_id`, and no receive-side check binds its `created_at` to the
//! inner MLS message the engine authenticates. Anyone who has observed one of a
//! circle's events can therefore hand this device any cursor value it likes —
//! and `since_for_stream` derives every subsequent REQ floor from that cursor,
//! so everything below it is stranded permanently and across restarts. A
//! stranded location merely ages out; a stranded COMMIT breaks the epoch chain.
//!
//! # What they assert now
//!
//! The live plane advances a cursor on exactly one signal: the relay's
//! end-of-stored-events for an open REQ, redeemed against the LOCAL clock
//! reading taken when that REQ was issued (`live_sync::anchor`). Delivered events
//! never advance it, whatever the engine makes of them.
//!
//! - **`delivered_445_never_sets_the_cursor_but_eose_does`** — a 445 delivered
//!   with an old `created_at` must NOT drag the cursor onto that timestamp; the
//!   cursor lands on the subscription's own open time instead. The advanced
//!   cursor then PERSISTS across a fresh session and never regresses (the
//!   restart coverage this file has always carried: the original defect's damage
//!   was durable, so the fix has to be too).
//! - **R4 bucket `since` = MIN** — with two circles multiplexed on ONE `#h` REQ,
//!   a BUSY circle's high cursor must NOT raise the shared bucket floor past a
//!   QUIET co-multiplexed circle's older event. Proven by the quiet circle's
//!   event being DELIVERED (a decrypted location on the bus), because the cursor
//!   is no longer a delivery oracle: it moves on EOSE whether or not anything was
//!   routed, so a cursor-based assertion would now pass vacuously. The pure
//!   arithmetic is additionally unit-tested in `session.rs`
//!   (`remove_reissue_since_is_min_remaining_*`).

use std::sync::Arc;
use std::time::Duration;

use haven_core::circle::{CircleConfig, CircleManager, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::relay::live_sync::{
    group_cursor_stream, CircleSpec, LiveSyncCore, LiveSyncEvent, StopOutcome,
};
use haven_core::relay::maintenance::build_kp_maintenance_events;
use nostr::prelude::{Event, EventBuilder, EventId, Keys, Kind, SingleLetterTag, Tag, Timestamp};
use nostr::{Alphabet, TagKind, TagStandard};
use nostr_sdk::local_relay::MockRelay;
use nostr_sdk::prelude::Client;
use tempfile::TempDir;

/// Scales the DELIVERY budgets in this file — the two waits whose expiry FAILS
/// a test.
///
/// **This is not what fixed this file's flake, and it must not be credited with
/// it.** The cursor wait below used to expire while the cursor never moved at
/// all, which looks exactly like a budget that is too small; it was not.
/// Measured against a 120 s budget under saturating load the advance still never
/// arrived, because the wait was for a SECOND advance that a spent anchor
/// generation never issues — see [`wait_cursor_at_least`]. A bigger number would
/// only have made the same failure slower.
///
/// What the scale is for is the ordinary slowness of an instrumented build,
/// where every basic block carries a counter update. A delivery budget bounds
/// how long an arrival may take and fails on expiry, so a larger one can only
/// remove a false negative — an arrival that never comes exhausts any budget —
/// and it costs nothing when the arrival comes, because each wait returns on its
/// condition.
///
/// The file's one fixed sleep is deliberately NOT scaled: it is not a budget.
/// It exists only to put whole seconds between two candidate timestamps, and
/// its own precondition `assert!` fails loudly if it ever stops doing so. The
/// "nothing moved" checks wait on the worker instead of a window of wall
/// clock, which a late move would outlast.
///
/// Set by the coverage workflow and `scripts/ci/check_coverage.sh`. Absent or
/// unparsable means 1, so an ordinary `cargo test` keeps today's timings.
fn wait_scale() -> u32 {
    std::env::var("HAVEN_TEST_WAIT_SCALE")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|s| *s >= 1)
        .unwrap_or(1)
}

/// `base`, scaled for instrumented runs.
fn wait_budget(base: Duration) -> Duration {
    base * wait_scale()
}

/// Publishes an undecryptable `kind:445` carrying `#h = h_value` at
/// `created_at_secs` via a fresh publisher, and returns its id.
async fn publish_kind445_at(url: &str, h_value: &str, created_at_secs: u64) -> EventId {
    let event = EventBuilder::new(Kind::Custom(445), "opaque-ciphertext")
        .tags([Tag::custom(
            TagKind::SingleLetter(SingleLetterTag::lowercase(Alphabet::H)),
            [h_value.to_string()],
        )])
        .custom_created_at(Timestamp::from(created_at_secs))
        .sign_with_keys(&Keys::generate())
        .unwrap();
    publish(url, &event).await;
    event.id
}

/// Waits (bounded) until `engine`'s serial worker has finished with `id`: until
/// an event published after it has been taken in. Whatever its ingest did to a
/// cursor is done by then; a window of wall clock would pass if it came late.
async fn worker_done_with(
    engine: &LiveSyncCore,
    url: &str,
    h_value: &str,
    id: EventId,
    created_at_secs: u64,
) {
    assert!(
        taken_in(engine, id).await,
        "premise: the event reaches the worker"
    );
    let sentinel = publish_kind445_at(url, h_value, created_at_secs).await;
    assert!(
        taken_in(engine, sentinel).await,
        "premise: the event published after it reaches the worker"
    );
}

/// Waits (bounded) until `engine` has taken in its REQ's EOSE from `url`, which
/// comes after every event the REQ replayed: what the replay could do to a
/// cursor is done by then.
async fn answered_to_its_end(engine: &LiveSyncCore, url: &str) {
    let relay_url = nostr::prelude::RelayUrl::parse(url).expect("a relay url");
    tokio::time::timeout(
        wait_budget(Duration::from_secs(10)),
        engine.settles_until_for_test(|| engine.endpoint_settled_for_test(&relay_url)),
    )
    .await
    .expect("premise: the session's REQ is answered to its end");
}

/// Waits (bounded) until `engine`'s worker has taken `id` in.
async fn taken_in(engine: &LiveSyncCore, id: EventId) -> bool {
    let deadline = tokio::time::Instant::now() + wait_budget(Duration::from_secs(10));
    while tokio::time::Instant::now() < deadline {
        if engine.group_events_taken_in_for_test().contains(&id) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

async fn publish(url: &str, event: &Event) {
    let publisher = Client::builder().build();
    publisher.add_relay(url).await.unwrap();
    publisher.connect().await;
    publisher.send_event(event).await.expect("publish");
}

/// Polls `manager`'s `key` cursor until it reaches `target_ms` (or the budget
/// elapses). Returns the final cursor value.
///
/// # Why a fixed target, and not "above the value we just read"
///
/// The obvious baseline — sample the cursor, then wait for it to grow — is a
/// race this file lost. A cursor can only be sampled AFTER `start` returns,
/// because nothing before it has written one; by then the session's REQ is open,
/// and on an in-process relay its `EOSE` regularly anchors the cursor BEFORE the
/// sample is taken. The sampled "cold seed" is then the advance itself, and
/// waiting for a value strictly above it waits for a SECOND advance that a spent
/// generation never issues (`anchor::CircleAnchor::eose_consumed`): one
/// generation advances at most once, and nothing here re-issues the REQ. That
/// wait burns its whole budget and fails whatever the budget is — held open for
/// 120 s under load, the advance still never came — so it presented as a flake
/// that "passes in isolation", the sample winning the race on an idle machine
/// and losing it on a loaded one.
///
/// The value the `EOSE` justifies is knowable before the session exists (the
/// REQ's local open time), so waiting for THAT is independent of when anything
/// is sampled: it is true exactly once the anchor has fired, and false while the
/// cursor sits on its cold seed (24 h back) or on a replayed event's
/// `created_at`.
async fn wait_cursor_at_least(
    manager: &CircleManager,
    key: &str,
    target_ms: i64,
    budget: Duration,
) -> Option<i64> {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        let cur = manager.read_sync_cursor(key).ok().flatten();
        if cur.is_some_and(|c| c >= target_ms) || tokio::time::Instant::now() >= deadline {
            return cur;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn now_secs() -> i64 {
    i64::try_from(Timestamp::now().as_secs()).unwrap()
}

/// A delivered 445 must NOT move the cursor; the cursor advances on the
/// subscription's EOSE, to the REQ's local open time — and that advanced value
/// survives a session restart without regressing.
///
/// # How each half discriminates
///
/// Two events are used, because "the cursor did not follow the event" is only
/// observable when the two candidate values are far apart:
///
/// * a STORED event dated an hour in the past, replayed at subscribe time. The
///   old per-event rule set the cursor to `now − 3600`; the anchor sets it to
///   the REQ's open time, an hour higher.
/// * a LIVE event published several seconds AFTER the EOSE anchor has been
///   redeemed. The old rule pushed the cursor forward again, to `now`; the
///   anchor is spent for this generation, so the cursor must not move at all.
///   The deliberate settle before publishing is what puts whole seconds between
///   the two candidate values — without it both rules land on the same second
///   and the assertion would pass either way.
///
/// The complementary assertion — that the cursor moves at all, on EOSE — is what
/// fails if the anchor were removed rather than redirected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delivered_445_never_sets_the_cursor_but_eose_does() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay");
    let url = relay.url().await.to_string();

    let dir = TempDir::new().unwrap();
    let circle = Arc::new(
        CircleManager::new_unencrypted(dir.path(), &nostr::prelude::Keys::generate()).unwrap(),
    );
    // A session lists the ids of circles its manager holds.
    circle.keep_circle_row_for_test([0x8A; 32]);
    let group_hex = hex::encode([0x8Au8; 32]);
    let cursor_key = group_cursor_stream(&group_hex);
    let spec = CircleSpec {
        group_id_hex: group_hex.clone(),
        relays: vec![url.clone()],
    };

    // The event the relay will replay as stored history, dated an hour ago.
    let planted_secs = now_secs() - 3600;
    publish_kind445_at(&url, &group_hex, u64::try_from(planted_secs).unwrap()).await;

    // --- Session 1: the REQ opens, the stored event is delivered, EOSE lands. ---
    // Sampled BEFORE the session: the only cursor reading this test can take
    // that the session cannot already have written (see `wait_cursor_at_least`).
    // It is what makes every value below attributable to session 1.
    assert_eq!(
        circle.read_sync_cursor(&cursor_key).unwrap(),
        None,
        "precondition: this circle has never synced, so its cursor is unset"
    );
    let opened_at = now_secs();
    let engine1 = LiveSyncCore::new_local(
        Arc::clone(&circle),
        Arc::new(haven_core::relay::RelayManager::new()),
    );
    engine1
        .start(std::slice::from_ref(&spec), &[])
        .await
        .expect("start session 1");

    assert!(
        circle.read_sync_cursor(&cursor_key).unwrap().is_some(),
        "start seeds the per-circle group cursor"
    );

    let advanced = wait_cursor_at_least(
        &circle,
        &cursor_key,
        opened_at * 1000,
        wait_budget(Duration::from_secs(10)),
    )
    .await
    .expect("the cursor is seeded, so it always reads back");
    // One assertion carries both claims, because the second implies the first:
    // the cold seed is 24 h below the REQ's open time and the replayed event an
    // hour below it, so a cursor at or above the open time is necessarily one
    // the EOSE moved — which is what keeps the invariant below non-vacuous.
    assert!(
        advanced >= opened_at * 1000,
        "the subscription's EOSE must advance the cursor onto the REQ's own \
         local open time ({opened_at} s) — off its cold seed (otherwise the \
         assertions below hold vacuously), and never onto the replayed event's \
         remotely-chosen created_at ({planted_secs} s). Got {advanced} ms.",
    );

    // --- THE INVARIANT, live. Let whole seconds pass so a per-event advance
    // would be unmistakable, then deliver a 445 dated `now`. The generation's
    // anchor is already spent, so nothing may move. ---
    tokio::time::sleep(Duration::from_secs(3)).await;
    let live_secs = now_secs();
    assert!(
        live_secs * 1000 > advanced,
        "precondition: the live event must be dated strictly above the anchored \
         cursor, or a per-event advance would be invisible here"
    );
    let live_at = u64::try_from(live_secs).unwrap();
    let live = publish_kind445_at(&url, &group_hex, live_at).await;
    worker_done_with(&engine1, &url, &group_hex, live, live_at).await;
    assert_eq!(
        circle.read_sync_cursor(&cursor_key).unwrap(),
        Some(advanced),
        "a delivered event must move the cursor NOWHERE: its outer created_at \
         ({live_secs} s) is signed by a throwaway key and bound to nothing the \
         engine authenticates, so it is not evidence of anything",
    );

    // Rule 14 (single live session per MLS DB): session 2 below re-opens on the
    // SAME `Arc<CircleManager>`, so this stop must have JOINED session 1's
    // supervisor tasks first. A discarded `TimedOut` here would silently mean two
    // live sessions over one store — the exact divergence the guard exists to
    // prevent — and the restart assertions below would be reading a cursor two
    // engines were writing.
    assert_ne!(
        engine1.stop().await,
        StopOutcome::TimedOut,
        "session 1 must be fully drained before session 2 opens the same store"
    );

    // --- The persistence half. The poisoned cursor used to survive restarts, so
    // the corrected one has to as well. ---
    let after_stop = circle.read_sync_cursor(&cursor_key).unwrap();
    assert_eq!(
        after_stop,
        Some(advanced),
        "the anchored cursor must persist across a session teardown"
    );

    let engine2 = LiveSyncCore::new_local(
        Arc::clone(&circle),
        Arc::new(haven_core::relay::RelayManager::new()),
    );
    engine2
        .start(std::slice::from_ref(&spec), &[])
        .await
        .expect("start session 2");
    answered_to_its_end(&engine2, &url).await;
    let after_restart = circle.read_sync_cursor(&cursor_key).unwrap().unwrap();
    assert!(
        after_restart >= advanced,
        "a restart must never regress the persisted cursor: {after_restart} ms \
         < {advanced} ms"
    );
    assert!(
        after_restart >= opened_at * 1000,
        "and the replayed event must not drag it back down to its created_at"
    );
    // Teardown only: every assertion above has already run, and the drain itself
    // is pinned by the mid-test `assert_ne!` above and by `join_tasks_*` in
    // `session.rs`.
    let _ = engine2.stop().await;
}

// ============================================================================
// R4: the multiplexed bucket floor is MIN(per-circle cursors)
// ============================================================================

/// Builds a real two-member circle whose admin is `alice` — so a location Bob
/// encrypts for it decrypts on Alice's side and surfaces on the live-sync bus.
async fn build_real_circle(
    alice: &Arc<CircleManager>,
    alice_keys: &Keys,
    relays: &[String],
) -> (
    Arc<CircleManager>,
    Keys,
    haven_core::nostr::mls::types::GroupId,
    [u8; 32],
    TempDir,
) {
    let bob_dir = TempDir::new().unwrap();
    let bob_keys = Keys::generate();
    let bob = Arc::new(CircleManager::new_unencrypted(bob_dir.path(), &bob_keys).unwrap());
    let kp_event = build_kp_maintenance_events(
        bob.session(),
        &bob_keys,
        &["wss://kp.example.com".to_string()],
        None,
        None,
    )
    .await
    .expect("bob key package")
    .event;
    let member = MemberKeyPackage {
        key_package_event: kp_event,
        inbox_relays: vec!["wss://inbox.example.com".to_string()],
        nip65_relays: vec![],
        nip65_write_relays: vec![],
    };

    let config = CircleConfig::new("Multiplex Circle").with_relays(relays.to_vec());
    let result = alice
        .create_circle(alice_keys, vec![member], &config)
        .await
        .expect("create circle");
    // As the app's driven create leaves it: the founding Welcomes sent from
    // their records and acknowledged, so no later drive sends them.
    let _ = alice.land_staged_for_test().await;
    let mls_group_id = result.circle.mls_group_id.clone();
    let nostr_group_id = result.circle.nostr_group_id;

    let welcome = result
        .welcome_events
        .iter()
        .find(|w| w.recipient_pubkey == bob_keys.public_key().to_hex())
        .expect("welcome for bob");
    bob.process_gift_wrapped_invitation(&bob_keys, &welcome.event)
        .await
        .expect("bob processes the welcome");
    bob.accept_invitation(&welcome.event.id)
        .await
        .expect("bob joins");

    (bob, bob_keys, mls_group_id, nostr_group_id, bob_dir)
}

/// Re-wraps an already-encrypted `kind:445` under a fresh key at
/// `created_at_secs`, KEEPING its NIP-40 `expiration` so it is still live.
///
/// Only the outer envelope changes: the ciphertext, and therefore the inner MLS
/// message, is untouched and still authenticates. This is how the test backdates
/// a genuine event without touching the engine.
fn backdate(observed: &Event, created_at_secs: i64) -> Event {
    EventBuilder::new(observed.kind, observed.content.clone())
        .tags(observed.tags.iter().cloned().collect::<Vec<Tag>>())
        .custom_created_at(Timestamp::from(u64::try_from(created_at_secs).unwrap()))
        .sign_with_keys(&Keys::generate())
        .expect("re-sign the observed ciphertext")
}

/// R4 (per-circle cursor multiplex gap): two circles on ONE relay share a single
/// multiplexed `#h` REQ. A BUSY circle (A) whose cursor is far ahead must NOT
/// raise the bucket floor past a QUIET circle (B) whose older event has not been
/// seen — because the bucket REQ `since` is the MINIMUM across the bucket's
/// per-circle cursors.
///
/// # Why the oracle is the bus and no longer the cursor
///
/// B's cursor now advances on the bucket's EOSE regardless of whether anything
/// was routed, so "B's cursor moved" would be true even if B's event had been
/// filtered out by a floor anchored on A — the assertion would pass for the
/// wrong reason. So B is a REAL circle and its event is a real location: the
/// decrypted `LiveSyncEvent::Location` on the bus can only appear if the relay
/// actually returned an event dated an hour before A's cursor.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_circle_high_cursor_does_not_bury_a_quiet_co_multiplexed_circle() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay");
    let url = relay.url().await.to_string();

    let dir = TempDir::new().unwrap();
    let alice_keys = Keys::generate();
    let alice = Arc::new(CircleManager::new_unencrypted(dir.path(), &alice_keys).unwrap());

    // B is a REAL circle Alice administers; A is a synthetic co-multiplexed one
    // whose only role is to hold a high cursor.
    let (bob, bob_keys, mls_group_id, ngid_b, _bob_dir) =
        build_real_circle(&alice, &alice_keys, std::slice::from_ref(&url)).await;
    let hex_a = hex::encode([0xA1u8; 32]); // the BUSY circle
    let hex_b = hex::encode(ngid_b); // the QUIET circle
    let key_a = group_cursor_stream(&hex_a);
    // Same relay set ⇒ ONE multiplexed bucket/REQ covering both circles.
    let specs = [
        CircleSpec {
            group_id_hex: hex_a.clone(),
            relays: vec![url.clone()],
        },
        CircleSpec {
            group_id_hex: hex_b.clone(),
            relays: vec![url.clone()],
        },
    ];

    // Circle A is BUSY: its cursor sits at ~now, far ahead of B's cold seed
    // (now − 24h). If the bucket floor followed A, B's older event would be
    // filtered out by the relay and never delivered.
    let now = now_secs();
    let now_ms = now * 1000;
    alice.advance_sync_cursor(&key_a, now_ms).unwrap();

    // B's event: a genuine location from Bob, re-wrapped so the OUTER envelope
    // is dated an hour ago — below A's cursor, above B's seed.
    let observed = bob
        .seal_location_for_test(&mls_group_id, &LocationMessage::new(48.85, 2.35))
        .await
        .expect("bob encrypts a location")
        .0;
    assert!(
        observed
            .tags
            .iter()
            .any(|t| matches!(t.as_standardized(), Some(TagStandard::Expiration(_)))),
        "precondition: the location carries a NIP-40 expiration, so the backdated \
         re-wrap below must keep it: one recomputed from the backdated created_at \
         would be long past, and the relay and the relay pool both drop that"
    );
    let backdated = backdate(&observed, now - 3600);
    publish(&url, &backdated).await;

    let engine = LiveSyncCore::new_local(
        Arc::clone(&alice),
        Arc::new(haven_core::relay::RelayManager::new()),
    );
    let mut bus = engine.bus().subscribe();
    engine.start(&specs, &[]).await.expect("start session");

    // The oracle: B's backdated location is decrypted and routed. Only reachable
    // if the multiplexed REQ went back to MIN (B's low seed).
    let mut delivered = false;
    let deadline = tokio::time::Instant::now() + wait_budget(Duration::from_secs(15));
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(1), bus.recv()).await {
            Ok(Ok(LiveSyncEvent::Location {
                nostr_group_id,
                sender_pubkey,
                ..
            })) => {
                if nostr_group_id == ngid_b.to_vec()
                    && sender_pubkey == bob_keys.public_key().to_hex()
                {
                    delivered = true;
                    break;
                }
            }
            Ok(Ok(_)) | Err(_) => {}
            Ok(Err(_)) => break,
        }
    }
    assert!(
        delivered,
        "B's older event must be fetched (bucket since = MIN = B's low seed), \
         not buried by A's high cursor"
    );

    // A's cursor was never regressed by the multiplexed re-anchor. (It MAY move
    // forward, on the bucket's own EOSE — that is the anchor working, not a
    // disturbance.)
    assert!(
        alice.read_sync_cursor(&key_a).unwrap().unwrap() >= now_ms,
        "the busy circle's own cursor must never be dragged backwards by the \
         MIN-anchored bucket"
    );

    let _ = engine.stop().await;
}
