//! Security-rule gates that observe the wire, not the type system (Workstream D).
//!
//! Rules whose coverage was structural where it needed to be observational:
//!
//! * **Rule 11 — kind-445 nonce.** The label half of Rule 11 is a repo guard
//!   (`check_no_exporter_label_override.sh`); the nonce half had nothing. Here
//!   the nonces of a same-epoch burst are read back off the built events —
//!   across a session restart, because a nonce source can be distinct within one
//!   process and identical across launches. The same sample carries Rule 2 (a
//!   fresh ephemeral author key per message).
//! * **Rule 3 — kind-444 welcome stays UNSIGNED.** Asserted on the RAW decrypted
//!   rumor JSON: `nostr::UnsignedEvent` has no `sig` field at all, so peeling
//!   into one silently drops a stray signature and says nothing about the bytes
//!   that were wrapped.
//! * **Rule 5 — exporter retention.** The negative edge (an epoch-N ciphertext
//!   is dead at N+6) is
//!   `mls_e2e_security_tests::p3b_old_epoch_ciphertext_is_undecryptable_after_retention_window`.
//!   Here are the positive edge (it still decrypts at N+5) and the two constants
//!   that place that edge, which until now lived only in comments.
//! * **Rule 12 — the live plane's intake cap.** The catch-up sweep's half of
//!   Rule 12 (the paged FETCH bound) is `catchup_sweep_e2e`. The LIVE plane's
//!   half is the bounded receive→ingest queue, and it had nothing: not the cap's
//!   existence, and — the direction the rule is written about — not what
//!   overflowing it costs. The receive path can lose a delivery in one further
//!   way, above that queue: the pool's notification broadcast can overrun, and
//!   what it then reports is a bare count, with no event left to hold a cursor
//!   at. Both losses are gated here, on the cursor.
//! * **Rule 13 — publish-before-apply, read as a ROUTING rule.** A location may
//!   take the one-shot bounded fan-out because the next tick supersedes it; a
//!   commit may not, because a commit that is neither confirmed nor rolled back
//!   forks the group. Nothing in the type system stops the two paths from
//!   meeting, so the separation is asserted on the source.
//!
//! # Known limits of the source gates
//!
//! The gates that read source read TEXT, in the three trees a product build
//! compiles (`scanned_sources`). Three spellings pass them that should not,
//! each left because closing it means parsing Rust rather than matching it;
//! a change that uses one is a change to these gates:
//!
//! * an entry called through a renamed import (`use … as …`): a caller is
//!   found by the entry's own name alone;
//! * a method of the runtime itself, called through the two guards of a hold:
//!   its name is banned or listed here only where it stages, sends or
//!   resolves something today;
//! * a call written inside a macro of the crate's own: `callers` names the
//!   function around a line, not what the line expands to.
//!
//! The reader itself fails loudly rather than hide code: a test module it
//! cannot see the end of stops the gate that asked (`production_text`).

mod cargo_graph;
mod helpers;

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use haven_core::circle::CircleManager;
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::nostr::mls::{app_message_past_epoch_limit, DEFAULT_MAX_PAST_EPOCHS};
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::config::WORKER_QUEUE_CAP;
use haven_core::relay::live_sync::supervisor::{intake_queue, run_receiver, RawSignal};
use haven_core::relay::live_sync::{group_cursor_stream, EngineProcessor, EventBus, PlaneKind};
use haven_core::relay::scripted_relay::ScriptedRelay;
use nostr::nips::nip44;
use nostr::prelude::{
    Event, EventBuilder, Keys, Kind, PublicKey, RelayMessage, RelayUrl, SubscriptionId, Tag,
    Timestamp,
};
use nostr_sdk::prelude::ClientNotification;
use serde_json::Value;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{broadcast, mpsc, watch};

use helpers::drive::{epoch, group_messages, sealed_by, takes_in};
use helpers::signals::signed_at;
use helpers::{cleanup_dir, setup_two_party_group, unique_temp_dir, CircleMember};

/// A kind-445 `content` is `base64(nonce || ciphertext)` with a 12-byte
/// ChaCha20-Poly1305 nonce (MIP-04 / `transport-nostr-peeler`); the 16-byte AEAD
/// tag puts a floor of 28 decoded bytes under any well-formed event.
const NONCE_LEN: usize = 12;
const MIN_445_CONTENT_LEN: usize = NONCE_LEN + 16;

/// Enough sends per burst that a repeat would show, few enough that they all
/// stay inside ONE epoch — the fixed `group_event_key` Rule 11 forbids a repeat
/// under. Two bursts are taken, either side of a session restart.
const NONCE_SAMPLE: u8 = 32;

/// Whether the sample arrives in strictly increasing or strictly decreasing
/// order. Arrays compare lexicographically, i.e. as big-endian integers.
fn is_monotonic(nonces: &[[u8; NONCE_LEN]]) -> bool {
    nonces.windows(2).all(|w| w[0] < w[1]) || nonces.windows(2).all(|w| w[0] > w[1])
}

/// Sends [`NONCE_SAMPLE`] location 445s and appends each one's nonce to
/// `nonces`, checking Rule 2's fresh-ephemeral-author property on the same
/// sample (`authors` accumulates across bursts, so a restart may not reuse one
/// either).
async fn collect_nonce_burst(
    sender: &CircleMember,
    group: &GroupId,
    nonces: &mut Vec<[u8; NONCE_LEN]>,
    authors: &mut HashSet<String>,
) {
    let identity: PublicKey = sender.keys.public_key();
    for i in 0..NONCE_SAMPLE {
        let event = sealed_by(sender, group, f64::from(i)).await;

        // Rule 2 rides on the same sample: one fresh ephemeral author per 445.
        assert!(
            authors.insert(event.pubkey.to_hex()),
            "every kind-445 must carry a FRESH ephemeral author key (Rule 2)"
        );
        assert_ne!(
            event.pubkey, identity,
            "the Nostr identity key must never author a kind-445 (Rule 2)"
        );

        let decoded = BASE64
            .decode(&event.content)
            .expect("445 content is base64(nonce || ciphertext)");
        assert!(
            decoded.len() >= MIN_445_CONTENT_LEN,
            "a kind-445 must carry at least a {NONCE_LEN}-byte nonce and a 16-byte AEAD tag, \
             got {} bytes",
            decoded.len()
        );
        nonces.push(
            decoded[..NONCE_LEN]
                .try_into()
                .expect("the leading nonce bytes"),
        );
    }
}

// ============================================================================
// Rule 11 — kind-445 nonce is CSPRNG-random and never repeats under one epoch
// ============================================================================

#[tokio::test]
async fn rule11_kind_445_nonces_never_repeat_under_one_epoch_key() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let (alice, group) = (g.alice, g.group_id);
    let start_epoch = epoch(&alice, &group);

    let mut nonces: Vec<[u8; NONCE_LEN]> = Vec::new();
    let mut ephemeral_authors: HashSet<String> = HashSet::new();
    collect_nonce_burst(&alice, &group, &mut nonces, &mut ephemeral_authors).await;

    assert_eq!(
        epoch(&alice, &group),
        start_epoch,
        "the whole sample must sit in ONE epoch, or two nonces could repeat under \
         DIFFERENT group_event_keys and the gate below would prove nothing"
    );

    // The sample crosses a PROCESS-lifetime boundary, because the dangerous
    // mutation survives every within-run check: a nonce source that is distinct
    // per run but deterministic across restarts — a `SmallRng::seed_from_u64`
    // with a fixed seed, or a counter behind a per-process-random prefix —
    // repeats its whole sequence on the next launch, and the app restarting
    // does NOT advance the epoch, so that repeat lands under the SAME
    // group_event_key. Rule 11's total break, invisible to a one-session gate.
    let alice = alice.reopen();
    collect_nonce_burst(&alice, &group, &mut nonces, &mut ephemeral_authors).await;

    assert_eq!(
        epoch(&alice, &group),
        start_epoch,
        "restarting the app must not advance the epoch — that is exactly why a \
         nonce source that repeats across restarts repeats under ONE key"
    );

    // What was sampled is what a relay was sent.
    let on_the_wire: HashSet<String> = group_messages(&relay)
        .iter()
        .map(|event| event.pubkey.to_hex())
        .collect();
    assert_eq!(
        on_the_wire, ephemeral_authors,
        "the sample is not the kind-445 events the circle's relay was sent"
    );

    // The UNION of both bursts: a nonce drawn before the restart must not come
    // back after it.
    let distinct: HashSet<[u8; NONCE_LEN]> = nonces.iter().copied().collect();
    assert_eq!(
        distinct.len(),
        nonces.len(),
        "a kind-445 nonce MUST NEVER repeat under a fixed epoch group_event_key (Rule 11)"
    );

    // A fixed-prefix + counter nonce is distinct too, and it leaks the send count
    // and collides across a re-derived prefix. Reject any byte position that never
    // varies: for a CSPRNG that costs p ≈ 256^-63 of a false failure.
    for pos in 0..NONCE_LEN {
        assert!(
            nonces.iter().any(|n| n[pos] != nonces[0][pos]),
            "nonce byte {pos} is identical across all {} sends — that is a fixed prefix, \
             not a CSPRNG draw (Rule 11)",
            nonces.len()
        );
    }
    // ...and reject the counter itself: 64 CSPRNG draws landing in order is 1/64!.
    assert!(
        !is_monotonic(&nonces),
        "the nonces arrive in monotonic order — that is a counter, not a CSPRNG draw (Rule 11)"
    );

    // Deliberately NOT asserted: byte-level uniformity. At this sample size no
    // distribution test can distinguish a CSPRNG from a biased source, so it would
    // buy flakiness and no power.
}

// ============================================================================
// Rule 3 — the kind-444 welcome rumor reaches the recipient UNSIGNED
// ============================================================================

#[tokio::test]
async fn rule3_welcome_rumor_json_carries_no_signature() {
    let g = setup_two_party_group(&["wss://circle.example.com"]).await;
    let bob_secret = g.bob.keys.secret_key();
    let wrap = &g.bob_welcome_gift_wrap;
    assert_eq!(wrap.kind, Kind::GiftWrap, "the welcome ships in a 1059");

    // Peeled by hand rather than through `unwrap_welcome`: that returns an
    // `UnsignedEvent`, whose serde shape has no `sig` field, so it would drop a
    // signature the sender really put on the wire and report Rule 3 as held.
    let seal_json = nip44::decrypt(bob_secret, &wrap.pubkey, &wrap.content)
        .expect("decrypt the 1059 outer layer");
    let seal = Event::from_json(&seal_json).expect("the outer layer holds a seal event");
    assert_eq!(seal.kind, Kind::Seal, "layer 2 is the kind-13 seal");
    seal.verify()
        .expect("the SEAL is signed — Rule 3 constrains the rumor inside it, not this layer");

    let rumor_json =
        nip44::decrypt(bob_secret, &seal.pubkey, &seal.content).expect("decrypt the seal");
    let rumor: Value = serde_json::from_str(&rumor_json).expect("the rumor is JSON");
    let fields = rumor.as_object().expect("the rumor is a JSON object");
    assert_eq!(
        fields.get("kind").and_then(Value::as_u64),
        Some(444),
        "the innermost rumor is the kind-444 welcome"
    );
    assert!(
        !fields.contains_key("sig"),
        "the kind-444 welcome rumor MUST reach the recipient UNSIGNED (Rule 3 / MIP-02): \
         a signed welcome is republishable by anyone who receives it"
    );
}

// ============================================================================
// Rule 5 — exporter-secret retention: the constants, and the positive edge
// ============================================================================

/// Pins the two numbers Rule 5's "5 past epochs" claim rests on, in BOTH
/// directions: widening keeps stale exporter secrets alive, narrowing silently
/// drops legitimate offline backlog.
#[test]
fn rule5_retention_constants_are_pinned() {
    assert_eq!(
        app_message_past_epoch_limit(),
        5,
        "the engine's accept window for a past-epoch application message is Rule 5's bound"
    );
    assert_eq!(
        DEFAULT_MAX_PAST_EPOCHS, 5,
        "the engine retains exactly 5 past epochs' exporter secrets (Rule 5)"
    );
    // The two must agree: a policy that accepts a message older than the epochs
    // whose keys still exist accepts a message it can never decrypt.
    assert_eq!(
        u64::try_from(DEFAULT_MAX_PAST_EPOCHS).expect("retention window fits a u64"),
        app_message_past_epoch_limit(),
        "the accept window must not outrun the exporter secrets that back it"
    );
}

/// The positive edge of the window whose negative edge (N+6) is
/// `mls_e2e_security_tests::p3b_old_epoch_ciphertext_is_undecryptable_after_retention_window`.
/// Without it, retention passing its gate would be indistinguishable from
/// retention of zero epochs.
#[tokio::test]
async fn rule5_epoch_n_ciphertext_still_decrypts_at_the_window_edge() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let n = epoch(&g.alice, &g.group_id);

    let location = LocationMessage::new(51.5074, -0.1278);
    let (held, _, _) = g
        .alice
        .circle
        .seal_location_for_test(&g.group_id, &location)
        .await
        .expect("alice seals a location");
    let sealed = group_messages(&relay).len();

    // Driven off the pinned bound, so raising the limit past what the engine
    // keeps keys for fails HERE rather than shipping as a silent drop.
    let window = app_message_past_epoch_limit();
    for step in 0..window {
        let moved = g
            .alice
            .circle
            .update_circle_relays_driven(
                &g.group_id,
                &[
                    relay.url().to_owned(),
                    format!("wss://epoch-{step}.example.com"),
                ],
            )
            .await
            .expect("alice moves the circle's relays");
        assert!(
            moved.status == EvolutionStatus::Confirmed,
            "premise: the relay took the change, so the circle's epoch moved on",
        );
    }
    let commits = group_messages(&relay).split_off(sealed);
    assert_eq!(
        u64::try_from(commits.len()).expect("a small count"),
        window,
        "premise: each change is one commit the circle's relay was sent"
    );
    // One at a time, each served through its convergence window, as a receive
    // plane does.
    for commit in &commits {
        let _ = takes_in(&g.bob, &g.group_id, std::slice::from_ref(commit)).await;
    }
    assert_eq!(
        epoch(&g.bob, &g.group_id),
        n + window,
        "bob's tip must sit exactly at the far edge of the retention window"
    );

    let recovered = takes_in(&g.bob, &g.group_id, std::slice::from_ref(&held))
        .await
        .into_iter()
        .find_map(|result| match result {
            LocationMessageResult::Location { content, .. } => Some(content),
            _ => None,
        })
        .expect("a ciphertext exactly at the edge of the retention window must still decrypt");
    assert_eq!(
        recovered,
        location.to_string().expect("serialize location"),
        "the recovered location must be the one sealed {window} epochs ago, byte for byte"
    );
}

// ============================================================================
// Rule 12 — the live plane's convergence-buffer intake cap
// ============================================================================

/// An event of `kind` carrying `#h = group_hex`, stamped at `created_at_secs`.
///
/// Never ingested by anything here: the receiver forwards or drops an event on
/// its envelope alone, so opaque content is what an intake-cap gate needs.
fn h_tagged(kind: Kind, group_hex: &str, created_at_secs: i64) -> Event {
    signed_at(
        EventBuilder::new(kind, "opaque-ciphertext").tag(Tag::custom("h", [group_hex])),
        &Keys::generate(),
        Timestamp::from(
            u64::try_from(created_at_secs).expect("a backlog timestamp is non-negative"),
        ),
    )
}

/// One `kind:445` routed at `group_hex` — a circle's genuine backlog.
fn backlog_445(group_hex: &str, created_at_secs: i64) -> Event {
    h_tagged(Kind::Custom(445), group_hex, created_at_secs)
}

/// Delivers `events` to the REAL [`run_receiver`] over a `notif_cap`-slot
/// notification broadcast and an intake queue of `queue_cap`, and returns how
/// many reached the far side.
///
/// Every notification is published BEFORE the receiver task is spawned, which is
/// what makes a `notif_cap` below `events.len()` a deterministic broadcast LAG
/// rather than a race: tokio overwrites the oldest values and reports `Lagged`
/// on the receiver's first `recv`. Completion is signalled by CLOSING the
/// notification channel, not by a sleep: tokio hands a broadcast receiver every
/// value still buffered before it reports `Closed`, so a joined receiver task
/// has provably seen everything that survived. The far side is never drained
/// while the receiver runs, which is what makes a `queue_cap` smaller than the
/// surviving count overflow deterministically.
async fn deliver_through_receiver(
    processor: Arc<EngineProcessor>,
    notif_cap: usize,
    queue_cap: usize,
    events: &[Event],
) -> usize {
    let (btx, brx) = broadcast::channel::<ClientNotification>(notif_cap);
    let (tx, mut rx) = mpsc::channel::<RawSignal>(queue_cap);
    let (_cancel_tx, cancel_rx) = watch::channel(false);

    for event in events {
        assert!(
            btx.send(ClientNotification::Message {
                relay_url: RelayUrl::parse("wss://relay.example").expect("relay url"),
                message: Box::new(RelayMessage::Event {
                    subscription_id: std::borrow::Cow::Owned(SubscriptionId::new("s_group_0")),
                    event: std::borrow::Cow::Owned(event.clone()),
                }),
            })
            .is_ok(),
            "the receiver built above holds a live subscription"
        );
    }
    // As the pool hands them on (`client.notifications().with_gaps()`): a lag is
    // a gap, and a closed channel the stream's end.
    let notifications = futures::stream::unfold(brx, |mut brx| async move {
        match brx.recv().await {
            Ok(notification) => Some((Ok(notification), brx)),
            Err(broadcast::error::RecvError::Lagged(skipped)) => Some((Err(skipped), brx)),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    });
    let handle = tokio::spawn(run_receiver(
        notifications,
        PlaneKind::Group,
        tx,
        processor,
        Arc::new(AtomicBool::new(false)),
        // The wedged flag: irrelevant here (this harness keeps its worker end
        // alive), and asserted where it matters in
        // `supervisor::a_dead_worker_raises_the_wedged_flag_and_surfaces_a_status`.
        Arc::new(AtomicBool::new(false)),
        cancel_rx,
    ));
    drop(btx);
    handle.await.expect("the receiver task must join cleanly");

    rx.close();
    let mut delivered = 0;
    while rx.recv().await.is_some() {
        delivered += 1;
    }
    delivered
}

/// The widening/removing direction: the live plane's ingest must be BOUNDED.
///
/// Pins the cap both ways and then proves it is real rather than decorative — a
/// queue built the way production builds it refuses the `cap + 1`-th signal with
/// nothing draining it. Removing the bound is caught by construction instead:
/// an unbounded channel cannot satisfy [`intake_queue`]'s signature, so this
/// test stops compiling rather than passing.
///
/// The number itself is a resident-memory choice, not a protocol constant, so
/// what each direction costs is worth stating: widening it holds more
/// undecrypted events in RAM on a background wake, and narrowing it makes the
/// throttle below engage on ordinary bursts, paying a whole window's re-fetch
/// each time. A tuning pass (M11) must move this pin deliberately.
#[test]
fn rule12_live_intake_cap_is_pinned_and_really_bounds_the_queue() {
    assert_eq!(
        WORKER_QUEUE_CAP, 8192,
        "the live plane's Rule-12 intake cap must stay pinned in BOTH directions"
    );

    let eose = || RawSignal::EndOfStoredEvents {
        relay_url: RelayUrl::parse("wss://relay.example").expect("relay url"),
        subscription_id: SubscriptionId::new("s_group_0"),
        pool: PlaneKind::Group,
    };
    let (tx, _rx) = intake_queue();
    for slot in 0..WORKER_QUEUE_CAP {
        assert!(
            tx.try_send(eose()).is_ok(),
            "the intake queue must accept its full advertised capacity; slot {slot} was refused"
        );
    }
    assert!(
        matches!(tx.try_send(eose()), Err(TrySendError::Full(_))),
        "the receive path's ingest MUST be bounded: an undrained queue accepted more than \
         WORKER_QUEUE_CAP signals, so a relay could make one REQ's replay unbounded in memory"
    );
}

/// The half Rule 12 cares most about: hitting the cap must THROTTLE, never
/// discard.
///
/// A dropped delivery reaches no worker and therefore no engine, so nothing else
/// in the pipeline records it. If it left no trace, this generation's `EOSE`
/// would advance the persisted cursor to the REQ's own open time straight over
/// it — and the catch-up sweep re-derives its floor from that SAME per-circle
/// cursor, only `GROUP_RESUBSCRIBE_BUFFER_SECS` (60 s) below it. An event
/// dropped out of a backlog replay, which is the only thing that overflows this
/// queue, would then be re-requested by no plane at all: silently discarded
/// offline backlog, permanently and across restarts.
///
/// So the assertion is on the cursor, not on a counter: the drop must pull the
/// advance back onto the OLDEST dropped event. The control arm — a roomy queue,
/// nothing dropped, cursor at the window's open time — is what stops this
/// passing on a cursor that simply never moves.
#[tokio::test]
async fn rule12_an_intake_drop_holds_the_cursor_instead_of_discarding_backlog() {
    let dir = unique_temp_dir("rule12_intake");
    let circle = Arc::new(
        CircleManager::new_unencrypted(&dir, &Keys::generate()).expect("open a circle manager"),
    );
    let processor = Arc::new(EngineProcessor::new(
        Arc::clone(&circle),
        EventBus::with_capacity(16),
    ));
    // A local reading in the recent past. `note_end_of_stored_events` caps its
    // advance at the wall clock, so a window that opened BEFORE `now` keeps that
    // cap inert however long the test takes — no timing race.
    let opened_at = haven_core::util::unix_now_secs() - 10;

    // ── Control: a queue with room drops nothing, so the EOSE advances to the
    //    REQ's own open time.
    let quiet = hex::encode([0x11u8; 32]);
    processor.note_subscription_opened(&quiet, opened_at);
    let delivered = deliver_through_receiver(
        Arc::clone(&processor),
        64,
        8,
        &[backlog_445(&quiet, opened_at - 100)],
    )
    .await;
    assert_eq!(delivered, 1, "a queue with room must forward, not drop");
    assert!(processor.note_end_of_stored_events(&quiet));
    assert_eq!(
        circle
            .read_sync_cursor(&group_cursor_stream(&quiet))
            .expect("read the quiet circle's cursor"),
        Some(opened_at * 1000),
        "with nothing dropped the advance is the window's own open time — the baseline the \
         gate below has to differ from"
    );

    // ── The rule: overflow the cap with an hours-old backlog replay.
    let flooded = hex::encode([0x22u8; 32]);
    processor.note_subscription_opened(&flooded, opened_at);
    let oldest = opened_at - 7_200;
    let delivered = deliver_through_receiver(
        Arc::clone(&processor),
        64,
        1,
        &[
            backlog_445(&flooded, opened_at - 100), // takes the single slot
            backlog_445(&flooded, opened_at - 3_600), // dropped
            // Dropped LAST and the oldest, so a hold-back that keeps whichever
            // drop it saw FIRST fails here rather than passing by arrival order.
            backlog_445(&flooded, oldest),
        ],
    )
    .await;
    assert_eq!(
        delivered, 1,
        "precondition: a cap-1 queue must have dropped two of the three deliveries, or the \
         assertion below is about nothing"
    );
    assert!(processor.note_end_of_stored_events(&flooded));
    assert_eq!(
        circle
            .read_sync_cursor(&group_cursor_stream(&flooded))
            .expect("read the flooded circle's cursor"),
        Some(oldest * 1000),
        "an event the intake cap dropped MUST hold its circle's cursor at itself (Rule 12): \
         advancing over it discards legitimate offline backlog that no plane ever re-requests"
    );

    cleanup_dir(&dir);
}

/// The BURST form of the same rule: a backlog bigger than the intake cap holds
/// the cursor ACROSS a pause.
///
/// A background burst downloads into the same bounded queue, and the pause that
/// follows it is the one moment the engine deliberately stops ingesting. The two
/// have to compose: an event the cap dropped must still bound the advance the
/// NEXT burst's `EOSE` issues, or a device that pauses every 72-168 s loses a
/// slice of every over-cap replay it ever takes — permanently, because the
/// catch-up sweep re-derives its floor from the same per-circle cursor.
///
/// What the pause contributes is `note_delivery_gap`, which SUPPRESSES the open
/// generation's advance and KEEPS its hold-back. A `forget_*` there drops the
/// hold-back with the anchor, and the next burst's advance sails over the
/// dropped events: this test is red for that mutation, at the cursor.
#[tokio::test]
async fn a_burst_backlog_larger_than_the_intake_cap_holds_the_cursor() {
    let dir = unique_temp_dir("rule12_burst_backlog");
    let circle = Arc::new(
        CircleManager::new_unencrypted(&dir, &Keys::generate()).expect("open a circle manager"),
    );
    let processor = Arc::new(EngineProcessor::new(
        Arc::clone(&circle),
        EventBus::with_capacity(16),
    ));
    let opened_at = haven_core::util::unix_now_secs() - 10;
    let group = hex::encode([0x44u8; 32]);

    // ── The burst downloads an over-cap replay. The queue keeps one and drops
    //    the rest; the oldest drop is what must bound every later advance.
    processor.note_subscription_opened(&group, opened_at);
    let oldest = opened_at - 7_200;
    let delivered = deliver_through_receiver(
        Arc::clone(&processor),
        64,
        1,
        &[
            backlog_445(&group, opened_at - 50),
            backlog_445(&group, opened_at - 1_800),
            backlog_445(&group, oldest),
        ],
    )
    .await;
    assert_eq!(
        delivered, 1,
        "precondition: a cap-1 queue must drop two of the three, or this test is about \
         nothing"
    );

    // ── The pause: suppress, never forget.
    processor.note_delivery_gap();

    // ── The next burst re-issues the REQ at a FRESH open time and its relay
    //    EOSEs. That advance must stop at the dropped event, not at the new
    //    REQ's open time.
    let next_open = haven_core::util::unix_now_secs();
    processor.note_subscription_opened(&group, next_open);
    assert!(
        processor.note_end_of_stored_events(&group),
        "the next burst's EOSE must be redeemable — otherwise nothing is being bounded"
    );

    assert_eq!(
        circle
            .read_sync_cursor(&group_cursor_stream(&group))
            .expect("read the circle's cursor"),
        Some(oldest * 1000),
        "an event the intake cap dropped must hold its circle's cursor at itself ACROSS \
         a pause (Rule 12). Advancing to the next burst's open time ({}) discards \
         legitimate offline backlog that no plane ever re-requests",
        next_open * 1000
    );

    cleanup_dir(&dir);
}

/// The pause's whole body in the order it runs: `pause_subscriptions`, with
/// the body of the `pause_locked` it delegates to spliced in where it calls it.
fn pause_body(session: &str) -> String {
    with_pause_locked(
        session,
        fn_body(session, "pub async fn pause_subscriptions(")
            .expect("session.rs must define pause_subscriptions"),
    )
}

/// `body` in the order it runs: the body of `pause_locked` spliced in where
/// it calls it.
fn with_pause_locked(session: &str, body: &str) -> String {
    let Some(call) = body.find("self.pause_locked(") else {
        return body.to_owned();
    };
    let locked = fn_body(session, "async fn pause_locked(")
        .expect("a caller delegates to a pause_locked session.rs must define");
    format!("{}{locked}{}", &body[..call], &body[call..])
}

/// The body of `fn <name>` in `src`, brace-balanced, or `None`.
fn fn_body<'a>(src: &'a str, signature: &str) -> Option<&'a str> {
    let start = src.find(signature)?;
    let open = start + src[start..].find('{')?;
    let mut depth = 0usize;
    for (offset, ch) in src[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&src[open..=open + offset]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Rule 13, structurally: the radio is never cut with a publish outstanding.
///
/// Two counts hold it. The live plane counts each hold it makes on its gauge,
/// from before the hold reads the lifecycle until its calls have answered, and
/// awaits that gauge at zero with NO cap immediately before every radio cut.
/// The pool the session's sends ride counts each call for itself, and closes
/// only at zero: a hold of another plane is covered by that count alone. A
/// time-based cap on either would cut a commit between SEND and OK: the relay
/// may already have stored and served it, and the circle is held on a commit
/// nobody can say is lost.
///
/// There are TWO cuts, not one: the pause, and the failure exit of a burst open
/// that had already connected. Both go through `terminate_all_relays`, so this
/// pins the ordering at every call of it rather than at the one the pause makes
/// — a second cut added without its drain is exactly the kind of thing that is
/// silent when broken.
///
/// What is counted is the calls, and never the passes around them: a pass's
/// local work has no bound of its own, and the pause waits holding the
/// lifecycle lock every other entry needs. So the cover is pinned where it has
/// to hold — at the one call site of each kind, each pinned as the only one,
/// so a new way to a relay shows here first.
///
/// The behavioural proof, over a real relay withholding a real OK, is
/// `live_sync_burst_e2e::pause_never_disconnects_while_an_auto_commit_awaits_its_ok`.
/// This is the SOURCE-level half: the facts that make it work are asserted
/// where a reviewer would otherwise have to notice them, because each is silent
/// when broken.
#[test]
fn rule13_a_burst_never_pauses_with_a_pending_publish_outstanding() {
    let session = production("haven-core/src/relay/live_sync/session.rs");

    let pause = pause_body(&session);

    let resume = with_pause_locked(
        &session,
        fn_body(&session, "async fn resume_burst").expect("session.rs must define resume_burst"),
    );
    for (name, body) in [
        ("pause_subscriptions", pause.as_str()),
        ("resume_burst", resume.as_str()),
    ] {
        let gauge = body
            .find("wait_publishes_drained")
            .unwrap_or_else(|| panic!("{name} must await the in-flight publish gauge"));
        let cut = body
            .find("terminate_all_relays")
            .unwrap_or_else(|| panic!("{name} must cut the radio — that is what it is for"));
        assert!(
            gauge < cut,
            "in {name} the in-flight publish gauge MUST be awaited BEFORE the radio is \
             cut: a disconnect while a commit is between SEND and OK loses the answer, and \
             the relay may already have served the commit (Rule 13)"
        );
        assert!(
            !body.contains("client.disconnect()"),
            "{name} must cut the radio through `terminate_all_relays`, never a bare \
             `client.disconnect()`. One `disconnect` does not reliably stop a relay's \
             connection task: it fires the termination permit BEFORE storing \
             `Terminated`, so a preempted caller leaves the task armed on the crate's \
             retry schedule and it re-opens a socket mid-gap"
        );
        let pool = body
            .find("close_drive_pool")
            .unwrap_or_else(|| panic!("{name} must close the pool the session's sends ride"));
        assert!(
            gauge < pool && cut < pool && body.matches("close_drive_pool").count() == 1,
            "in {name} the send pool must be closed once, after the in-flight gauge has \
             drained and after the engine's own radio is cut"
        );
        // The wait nearest above the cut is the one that covers it: nothing
        // that could start a publish may sit between them.
        let nearest = body[..cut]
            .rfind("wait_publishes_drained")
            .expect("found above");
        for starts_a_publish in ["register_and_subscribe", ".connect()", "drive_burst_open"] {
            assert!(
                !body[nearest..cut].contains(starts_a_publish),
                "in {name} `{starts_a_publish}` sits between the gauge wait and the radio cut",
            );
        }
    }

    assert_one_disconnect_closes_the_drive_pool(&session);

    let terminate = fn_body(&session, "async fn terminate_all_relays")
        .expect("session.rs must define terminate_all_relays");
    for timer in ["sleep(", "timeout(", "Duration"] {
        assert!(
            !terminate.contains(timer),
            "the radio cut must hold no timer; it now uses `{timer}`. It runs \
             immediately after the UNCAPPED Rule-13 gauge wait, so a clock here would \
             be the engine choosing to delay a pause the caller has already paid an \
             unbounded wait for. Its bound is a ROUND COUNT, and each round yields"
        );
    }

    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::shipped());

    let processor = production("haven-core/src/relay/live_sync/processor.rs");
    assert_eq!(
        squash(
            fn_body(&processor, "pub async fn wait_publishes_drained")
                .expect("processor.rs must define wait_publishes_drained")
        ),
        "{self.in_flight.drained().await;}",
        "the in-flight publish wait must stay UNCAPPED (Rule 13): its bound is each \
         counted call's own deadline, never a clock this engine chose"
    );
}

/// The sources Rule 13's call-by-call cover is read from.
struct LiveCalls {
    transport: String,
    pool: String,
    processor: String,
    session: String,
    supervisor: String,
    /// Every other file of the live plane, so a route added there is seen.
    rest: String,
}

impl LiveCalls {
    /// As shipped.
    fn shipped() -> Self {
        let named = ["processor.rs", "session.rs", "supervisor.rs"];
        let live = repo_root().join("haven-core/src/relay/live_sync");
        let rest = scanned_sources()
            .iter()
            .filter(|path| path.starts_with(&live))
            .filter(|path| {
                path.parent() != Some(live.as_path())
                    || !named.iter().any(|name| path.ends_with(name))
            })
            .map(|path| production_source(path))
            .collect();
        Self {
            transport: production("haven-core/src/relay/runtime_transport.rs"),
            pool: production("haven-core/src/relay/send_pool.rs"),
            processor: production("haven-core/src/relay/live_sync/processor.rs"),
            session: production("haven-core/src/relay/live_sync/session.rs"),
            supervisor: production("haven-core/src/relay/live_sync/supervisor.rs"),
            rest,
        }
    }

    /// As shipped, with `from` replaced by `to` once in the file `pick`
    /// chooses: a mutation arm. `from` must be there, or the arm proves
    /// nothing.
    fn mutated(pick: fn(&mut Self) -> &mut String, from: &str, to: &str) -> Self {
        let mut calls = Self::shipped();
        let file = pick(&mut calls);
        assert!(
            file.contains(from),
            "the mutation no longer applies: {from}"
        );
        *file = file.replacen(from, to, 1);
        calls
    }
}

/// Rule 13's cover, call by call: each way the live plane reaches a relay is
/// the only one of its kind, and is counted on the gauge the pause waits on
/// before it can begin, reading the lifecycle after its count.
#[allow(clippy::too_many_lines)]
fn assert_every_live_relay_call_is_counted_before_it_can_begin(calls: &LiveCalls) {
    // The session's sends reach a relay at one call site, whatever is sent: a
    // second added beside it is not counted by the pool.
    let transport = squash(&calls.transport);
    assert_eq!(
        (
            transport.matches("write_event(").count(),
            transport.matches("self.attempt(").count(),
            transport.matches(".send_msg(").count() + transport.matches(".send_event(").count(),
        ),
        (1, 1, 0),
        "a second call site sends something to a relay; the pool does not count it, and \
         can close its socket between SEND and OK",
    );
    let send = squash(
        fn_body(&calls.transport, "pub(crate) async fn send(").expect("the transport's one send"),
    );
    let counted = send
        .find("let_attempt=self.pool.attempt().await;")
        .expect("a send must be counted by the pool, for as long as it lasts");
    assert!(
        send.find("ifself.gate.mode().is_none(){returnAnswer::NotSent(Unsent::Held);}")
            .zip(send.find("self.attempt("))
            .is_some_and(|(read, call)| counted < read && read < call)
            && !send.contains("drop(_attempt)"),
        "a send reads its hold, or is made, before the pool counts it",
    );
    assert!(
        squash(fn_body(&calls.transport, "async fn attempt(").expect("the attempt"))
            .contains("write_event("),
        "the one write to a relay is no longer the counted attempt's",
    );

    // The pool closes only when no send is counted, and no send begins while
    // it closes.
    let pool = squash(&calls.pool);
    assert_eq!(
        (
            squash(fn_body(&calls.pool, "pub fn begin_close(").expect("begin_close")).as_str(),
            pool.matches("close_pool(").count(),
            pool.matches("drop_publish_target(").count(),
            pool.matches("usage.closing|=").count(),
        ),
        (
            "{self.usage.send_if_modified(|usage|{\
             letbegins=usage.attempts==0&&!usage.closing&&wanted(usage);\
             usage.closing|=begins;begins}).then(||Closing(Arc::clone(self)))}",
            1,
            2,
            1,
        ),
        "the send pool can be closed with a call out, or closed from a second place",
    );
    // Both drops are `drop_relay`'s, under its one `begin_close`; the second
    // is the relay's mapped address, which only a test build has.
    let drop_relay = squash(fn_body(&calls.pool, "async fn drop_relay(").expect("drop_relay"));
    assert!(
        drop_relay.matches("drop_publish_target(").count() == 2
            && drop_relay.starts_with(
                "{letSome(_closing)=self.begin_close(|_|true)else{\
                 returnself.close_when_idle(CloseUntil::Closed).await;};"
            )
            && drop_relay.contains(
                "#[cfg(any(test,feature=\"test-utils\"))]\
                 ifletOk(Some(relay))=self.client.relay(&self.dialled(url)).await{\
                 drop_publish_target(&self.client,&relay).await;}\
                 ifletOk(Some(relay))=self.client.relay(url).await{\
                 drop_publish_target(&self.client,&relay).await;}"
            ),
        "a relay is dropped from the send pool outside `drop_relay`'s one close, or a \
         shipped build drops one at a mapped address",
    );
    assert!(
        squash(fn_body(&calls.pool, "pub async fn attempt(").expect("the count")).contains(
            "letbegun=self.usage.send_if_modified(|usage|{\
             usage.attempts+=usize::from(!usage.closing);!usage.closing});\
             ifbegun{returnAttempt{"
        ) && squash(fn_body(&calls.pool, "fn close_if_owed(").expect("close_if_owed")).starts_with(
            "{letSome(closing)=self.begin_close(|usage|usage.stands||usage.once)else{return;};"
        ) && squash(fn_body(&calls.pool, "async fn drop_relay(").expect("drop_relay"))
            .starts_with("{letSome(_closing)=self.begin_close(|_|true)else{"),
        "a send begins while the pool closes, or the pool closes without asking the count",
    );

    // Every hold the live plane makes is counted inside the hold's own
    // question, which the session asks once it has the runtime: before the
    // lifecycle is read, so a pause that found the gauge at zero has already
    // ended the lifecycle the hold would read.
    let live = [
        &calls.processor,
        &calls.session,
        &calls.supervisor,
        &calls.rest,
    ]
    .map(|file| squash(file));
    let processor = &live[0];
    for hold in [
        ".receive_with(||{sending=Some(self.in_flight.count());\
         Some(ifmode==DriveMode::Full&&self.lifecycle.get().receives()==DriveMode::Full\
         {HoldGate::Mode(mode)}else{self.finishing()},)})",
        ".drive_with(||{sending=Some(self.in_flight.count());leash.stands()})",
        ".receive_with(||{sending=Some(self.in_flight.count());\
         leash.stands().then(||self.finishing())})",
        ".drive_background_with(sends,||{sending=Some(self.in_flight.count());leash.stands()})",
    ] {
        assert_eq!(
            processor.matches(hold).count(),
            1,
            "a hold of the live plane is not counted before it reads its lifecycle: {hold}",
        );
    }
    // A hold that may not begin a change only finishes, or, in a burst given a
    // token, sends under that token's receive-only terms.
    assert!(
        squash(fn_body(&calls.processor, "fn finishing(").expect("finishing"))
            == "{self.burst_token().map_or(HoldGate::Mode(DriveMode::FinishOnly),|epoch|{\
                BackgroundSends::receive_only(epoch).into()})}"
            && squash(
                fn_body(
                    &production("haven-core/src/relay/runtime_transport.rs"),
                    "pub const fn receive_only("
                )
                .expect("receive_only")
            ) == "{Self{permitted:false,window:None,epoch,}}",
        "a hold of the live plane that may not send is given more than the finishing mode \
         or its burst's receive-only token",
    );
    let holds = |spelling: &str| {
        live.iter()
            .map(|file| file.matches(spelling).count())
            .sum::<usize>()
    };
    assert_eq!(
        (
            holds(".receive_with("),
            holds(".drive_with("),
            holds(".drive_background_with("),
            [
                ".receive(",
                ".try_receive(",
                ".drive()",
                ".drive_background(",
                "plane_hold(",
            ]
            .map(holds)
            .iter()
            .sum::<usize>(),
        ),
        (2, 1, 1, 0),
        "the live plane makes a hold beside its four counted ones",
    );
    // The count is given back only once the hold's calls have answered.
    for (at, _) in processor.match_indices("self.hold(") {
        let after = &processor[at..];
        assert!(
            processor[..at].ends_with("letOk((sending,mutrx,owed))=")
                || processor[..at].ends_with("letOk((sending,mutrx,mutowed))="),
            "a hold of the live plane lets go of its count where it is made",
        );
        assert!(
            after.find("self.release(rx);").is_some_and(|released| after
                .find("drop(sending);")
                .is_none_or(|given_back| released < given_back)),
            "a hold's count is given back before its answer: a pause must wait for the \
             call, and only for the call",
        );
    }
    // A drive counts step by step — a circle's advance, a maintenance pass —
    // and asks its leash after each count.
    let circles =
        squash(fn_body(&calls.processor, "async fn drive_circles(").expect("drive_circles"));
    let drive =
        squash(fn_body(&calls.processor, "pub(super) async fn drive_due(").expect("drive_due"));
    let maintenance = squash(
        fn_body(
            &calls.processor,
            "pub(super) async fn burst_maintenance(&self, permitted: bool, epoch: u64)",
        )
        .expect("burst_maintenance"),
    );
    assert!(
        circles.contains(
            "letsending=self.in_flight.count();\
             if!leash.stands()||host.gate().cut_short(){break;}\
             ifretry_parked{rx.retry_parked_pass(&group);}\
             ifletOk(Ok(effects))=state.advance("
        ) && circles
            .find(".advance(")
            .zip(circles.find("drop(sending);"))
            .is_some_and(|(call, given_back)| call < given_back)
            && processor.matches(".advance(").count() == 2,
        "a drive's advance of a circle is made before it is counted, on a leash that ended, \
         or somewhere new",
    );
    assert!(
        drive.contains(
            "letsending=self.in_flight.count();ifleash.mode()==DriveMode::Full\
             &&host.gate().mode()==Some(DriveMode::Full)\
             &&self.circle.may_run_maintenance(&mutdrive){\
             ifletOk(effects)=drive.run_maintenance(state).await{"
        ) && maintenance
            .find("self.background_hold(sends,&leash).await;")
            .zip(maintenance.find(".run_maintenance("))
            .zip(maintenance.find("drop(sending);"))
            .is_some_and(|((held, run), given_back)| held < run && run < given_back)
            && processor.matches(".run_maintenance(").count() == 2,
        "a maintenance pass is made before it is counted, or somewhere new",
    );
    // A location is sent for its caller, never by a plane.
    assert_eq!(
        [".seal_location", "send_location", "SendIntent::"]
            .map(holds)
            .iter()
            .sum::<usize>(),
        0,
        "the live plane sends a location, or builds an intent, of its own",
    );

    assert_a_negentropy_pass_is_counted_for_its_relay_work_alone(calls, &live);
}

/// A NIP-77 pass is counted for its relay work alone — its dial, sessions
/// and fetches — only in the stretch of lifecycle it began in, and nothing
/// else of the live plane (`live`, squashed) starts one.
fn assert_a_negentropy_pass_is_counted_for_its_relay_work_alone(
    calls: &LiveCalls,
    live: &[String],
) {
    let reconcile =
        squash(fn_body(&calls.session, "async fn reconcile_live(").expect("reconcile_live"));
    let began = reconcile
        .find("letbegan=processor.stretch();")
        .expect("its stretch");
    let lifecycle = reconcile
        .find("processor.still_serves(serves)")
        .expect("its lifecycle read");
    let routes = reconcile
        .find("negentropy::begin_pass(")
        .expect("its reads");
    let counted = reconcile
        .find("letSome(_in_flight)=processor.negentropy_in_flight(serves,began)else{return;};")
        .expect("its relay work counted, in its own stretch");
    let dialled = reconcile
        .find("negentropy::run_pass(")
        .expect("its relay work");
    assert!(
        began < lifecycle && routes < counted && counted < dialled,
        "a NIP-77 pass reaches a relay before it is counted, or is counted outside the \
         stretch it began in",
    );
    assert_eq!(
        squash(fn_body(&calls.processor, "fn negentropy_in_flight(").expect("its gate")),
        "{letcounted=self.in_flight.count();\
         (self.lifecycle.changes()==began&&self.still_serves(serves)).then_some(counted)}",
        "a NIP-77 pass's count no longer comes before its reads of the lifecycle",
    );
    assert_eq!(
        live.iter()
            .map(|file| file.matches("run_pass(").count())
            .sum::<usize>(),
        1,
        "the live plane runs a NIP-77 pass other than through reconcile_live",
    );
}

#[test]
#[should_panic(expected = "the live plane sends a location")]
fn the_relay_call_cover_refuses_a_live_location_send() {
    let calls = LiveCalls::shipped();
    let calls = LiveCalls {
        rest: format!(
            "{}\nfn f(p: &P) {{ p.seal_location(rx, g, b, e); }}",
            calls.rest
        ),
        ..calls
    };
    assert_every_live_relay_call_is_counted_before_it_can_begin(&calls);
}

#[test]
#[should_panic(expected = "a second call site sends")]
fn the_relay_call_cover_refuses_a_second_fanout_call() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.transport,
        "fn read_ok(",
        "async fn uncounted(r: &Relay) { write_event(r, e, b).await; }\nfn read_ok(",
    ));
}

#[test]
#[should_panic(expected = "a send must be counted by the pool")]
fn the_relay_call_cover_refuses_a_fanout_call_counted_nowhere() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.transport,
        "let _attempt = self.pool.attempt().await;",
        "",
    ));
}

#[test]
#[should_panic(expected = "a send must be counted by the pool")]
fn the_relay_call_cover_refuses_a_send_whose_count_ends_where_it_is_made() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.transport,
        "let _attempt = self.pool.attempt().await;",
        "let _ = self.pool.attempt().await;",
    ));
}

#[test]
#[should_panic(expected = "given back before its answer")]
fn the_relay_call_cover_refuses_a_count_given_back_before_the_answer() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.processor,
        "self.release(rx);",
        "drop(sending);\n        self.release(rx);",
    ));
}

/// What has no record — a `KeyPackage`, a deletion — rides the same counted
/// send.
#[test]
#[should_panic(expected = "a second call site sends")]
fn the_relay_call_cover_refuses_a_recordless_publish_counted_nowhere() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.transport,
        "self.send(endpoint, event, CHANGE_BUDGET, None).await",
        "self.attempt(&url, event, CHANGE_BUDGET, None).await",
    ));
}

#[test]
#[should_panic(expected = "is not counted before it reads its lifecycle")]
fn the_relay_call_cover_refuses_a_drive_on_a_leash_that_counts_nothing() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.processor,
        "                .drive_with(|| {\n                    sending = Some(self.in_flight.count());\n",
        "                .drive_with(|| {\n",
    ));
}

#[test]
#[should_panic(expected = "is made before it is counted, on a leash that ended")]
fn the_relay_call_cover_refuses_a_circles_advance_counted_nowhere() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.processor,
        "            let sending = self.in_flight.count();\n            if !leash.stands()",
        "            if !leash.stands()",
    ));
}

#[test]
#[should_panic(expected = "can be closed with a call out")]
fn the_relay_call_cover_refuses_a_pool_closed_with_a_call_out() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.pool,
        "usage.attempts == 0 && ",
        "",
    ));
}

#[test]
#[should_panic(expected = "makes a hold beside its four counted ones")]
fn the_relay_call_cover_refuses_a_hold_made_beside_the_counted_ones() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.session,
        "    async fn reopen_drive_pool(&self) {",
        "    async fn uncounted(&self) { let _ = self.circle.host().drive().await; }\n    async fn reopen_drive_pool(&self) {",
    ));
}

#[test]
#[should_panic(expected = "counted outside the stretch it began in")]
fn the_relay_call_cover_refuses_a_negentropy_pass_counted_before_its_reads() {
    let calls = LiveCalls::mutated(
        |calls| &mut calls.session,
        "    let began = processor.stretch();",
        "    let began = processor.stretch();\n    let Some(_in_flight) = processor.negentropy_in_flight(serves, began) else {\n        return;\n    };",
    );
    assert_every_live_relay_call_is_counted_before_it_can_begin(&calls);
}

#[test]
#[should_panic(expected = "no longer comes before its reads of the lifecycle")]
fn the_relay_call_cover_refuses_a_negentropy_count_outside_its_stretch() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.processor,
        "(self.lifecycle.changes() == began && self.still_serves(serves))",
        "self.still_serves(serves)",
    ));
}

#[test]
#[should_panic(expected = "other than through reconcile_live")]
fn the_relay_call_cover_refuses_a_second_negentropy_pass() {
    assert_every_live_relay_call_is_counted_before_it_can_begin(&LiveCalls::mutated(
        |calls| &mut calls.supervisor,
        "async fn ingest_group_event(",
        "async fn uncounted() { negentropy::run_pass(a, b, c, d).await; }\nasync fn ingest_group_event(",
    ));
}

/// Rule 14: pausing and re-opening a burst opens no second session.
///
/// One `AccountDeviceSession` per MLS database, across every isolate and
/// process. A burst model is where that could quietly break: rebuilding the core
/// per burst — instead of pausing and resuming ONE core — would re-run the
/// construction site every ~2 minutes and, worse, rotate the per-session sub-id
/// salt on every publish tick (a fresh relay-visible fingerprint, which PSI-2
/// declares intentional to avoid).
///
/// The construction site is already pinned to one place by
/// `check_mls_session_single_owner.sh`; what this adds is that the BURST path
/// contains no second one, and that the pause/burst methods live on the SAME
/// core rather than building one.
#[test]
fn rule14_pause_and_burst_open_no_second_session() {
    let session = production("haven-core/src/relay/live_sync/session.rs");

    for (name, text) in [
        ("pause_subscriptions", pause_body(&session)),
        (
            "resume_burst",
            fn_body(&session, "async fn resume_burst")
                .expect("session.rs must define resume_burst")
                .to_owned(),
        ),
        (
            "reconnect_after_network_change",
            fn_body(&session, "pub async fn reconnect_after_network_change(")
                .expect("session.rs must define reconnect_after_network_change")
                .to_owned(),
        ),
    ] {
        for forbidden in [
            "new_local",
            "AccountDeviceSession",
            "AccountDeviceRuntime",
            "SessionHost::",
            "CircleManager::new",
            "reopen_if_outrun",
        ] {
            assert!(
                !text.contains(forbidden),
                "{name} mentions `{forbidden}`: the burst must pause and re-open the ONE \
                 core it already has. Rebuilding a core per burst re-runs the Rule-14 \
                 session construction on every publish tick and rotates the sub-id salt \
                 with it"
            );
        }
    }
}

/// OD4-c, structurally: what keeps a change of the engine's own — a departed
/// member's eviction first among them — out of a background burst whose
/// caller was not permitted to send.
///
/// A burst's radio is on for seconds and its circles' locations wait behind
/// any commit still unanswered, so a commit begun there is the one most likely
/// to be left between SEND and OK. Five facts hold it back, and each is
/// invisible when broken — a burst would simply commit, and no test of another
/// plane would say so:
///
/// 1. the lifecycle answers a receive and a drive outside the foreground with
///    the mode that begins no change (`Lifecycle::receives`, `drives`), and
///    every hold of the live plane asks it (the cover above);
/// 2. a background hold is `Full` only while its caller permits sends, in the
///    background spell the permission was read in, with room left in the window
///    for one whole first send — and the bridge makes no permission of its
///    own: it hands on what its caller read, and holds a call that names none
///    to a token under which no hold sends;
/// 3. in any other hold the transport is asked before a commit no relay was
///    ever sent, and declines the engine's own: the runtime undoes it on that
///    proof, and the engine makes it again later;
/// 4. the lifecycle comes from the session's typed `BurstKind`, set before
///    any REQ the open issues, so no event is taken in under the previous
///    open's lifecycle;
/// 5. what a receive took in is driven by a drive it asks for, never sent
///    beside it.
///
/// The behavioural proofs are in `live_plane_drive_e2e`
/// (`a_started_session_and_a_burst_make_nothing_of_a_departure`) and
/// `live_sync_burst_e2e`.
#[test]
#[allow(clippy::too_many_lines)]
fn od4c_a_background_burst_makes_a_change_only_while_its_caller_permits_sends() {
    let lifecycle = production("haven-core/src/relay/live_sync/drive.rs");
    for (signature, body) in [
        (
            "pub const fn receives(self) -> DriveMode",
            "{matchself{Self::Foreground=>DriveMode::Full,\
             Self::Launched|Self::Burst|Self::Background=>DriveMode::FinishOnly,}}",
        ),
        (
            "pub const fn drives(self) -> Option<DriveMode>",
            "{matchself{Self::Foreground=>Some(DriveMode::Full),\
             Self::Launched|Self::Burst=>Some(DriveMode::FinishOnly),Self::Background=>None,}}",
        ),
    ] {
        assert_eq!(
            squash(fn_body(&lifecycle, signature).expect("drive.rs defines the lifecycle")),
            body,
            "a lifecycle other than the foreground's begins a change: {signature}",
        );
    }

    let transport = production("haven-core/src/relay/runtime_transport.rs");
    for (signature, body) in [
        (
            "pub fn mode(&self) -> Option<DriveMode>",
            "{matchself.state(){FULL=>Some(DriveMode::Full),\
             FINISH_ONLY=>Some(DriveMode::FinishOnly),\
             BACKGROUND=>Some(ifself.background_may_send(){DriveMode::Full}\
             else{DriveMode::FinishOnly}),_=>None,}}",
        ),
        (
            "fn background_may_send(",
            "{letSome(window)=*locked(&self.background)else{returnfalse;};\
             window.permitted&&window.epoch==self.latch.epoch()\
             &&window.ends_at.is_none_or(|ends_at|{\
             ends_at.saturating_sub(self.uptime.elapsed())>=FIRST_SEND_ROOM})}",
        ),
        (
            "pub fn end(&self)",
            "{self.0.fetch_add(1,Ordering::SeqCst);}",
        ),
        (
            "pub fn open_for_pass(",
            "{(self.mode()==Some(DriveMode::Full)).then(||{\
             self.maintenance.store(true,Ordering::SeqCst);PassPermit(Arc::clone(self))})}",
        ),
    ] {
        assert_eq!(
            squash(fn_body(&transport, signature).expect("the transport's gate")),
            body,
            "a background hold begins a change its caller did not permit, or past its \
             spell: {signature}",
        );
    }
    let barred = squash(fn_body(&transport, "fn barred(").expect("the transport's bar"));
    for held in [
        "Class::Location{..}=>mode.is_none().then_some(Unsent::Declined),",
        "Some(Unsent::Expired)}else{(!full).then_some(Unsent::Held)}}",
        "letresend=mode==Some(DriveMode::FinishOnly)\
         &&matches!(self.rows.fanout(id),Ok(Some(row))ifwas_answered(&row));\
         (self.gate.cut_short()||(!full&&!resend)).then_some(Unsent::Held)",
        "letcleared=self.gate.cleared(id);letheld=(!full&&cleared.is_none())\
         ||(self.gate.cut_short()&&cleared!=Some(LetGo::Admitted))\
         ||(request.message.payload.len()>COMMIT_SIZE_FLOOR&&cleared.is_none());\
         held.then_some(Unsent::Held)",
    ] {
        assert!(
            barred.contains(held),
            "a hold that may not begin a change sends one: {held}",
        );
    }
    let refusal = squash(fn_body(&transport, "fn refusal_at(").expect("refusal_at"));
    let full = refusal
        .find(
            "ifself.gate.mode()==Some(DriveMode::Full){\
             self.gate.clear(id,LetGo::Admitted);returnNone;}",
        )
        .expect("only a full hold admits a commit no relay was sent");
    assert!(
        refusal[full..].ends_with(
            "ifself.gate.cleared(id).is_some(){returnNone;}matchself.rows.fanout(id){\
             Ok(Some(row))ifcommit_was_sent(&row)=>{self.gate.clear(id,LetGo::Resend);None}\
             Ok(Some(row))ifheld_unsent(&row)=>kept_back(Unsent::Held),\
             Ok(_)=>declined(),Err(_)=>kept_back(Unsent::Held),}}"
        ) && refusal.contains("letdeclined=||kept_back(Unsent::Declined);")
            && transport.matches("LetGo::Admitted").count() == 2,
        "the engine's own commit is no longer declined unsent in a hold that may not begin it",
    );

    // The bridge makes no permission of its own: a background call's is what
    // its caller read, handed on as it is, and a call that names none is held
    // to the token of no end, under which no hold sends.
    let bridge = production("haven/rust_builder/src/api.rs");
    for (signature, body) in [
        (
            "impl From<BackgroundSendsFfi> for BackgroundSends",
            "{fnfrom(sends:BackgroundSendsFfi)->Self{Self{permitted:sends.permitted,\
             window:sends.window_ms.map(std::time::Duration::from_millis),\
             epoch:sends.epoch,}}}",
        ),
        (
            "fn sends_token(",
            "{(!foreground).then(||{background.filter(|sends|sends.permitted)\
             .map_or(NO_SENDS,|sends|sends.epoch)})}",
        ),
        (
            "fn drive_hold(",
            "{ifforeground{DriveHold::Foreground}else{DriveHold::Background(\
             background.map_or(BackgroundSends{permitted:false,window:None,\
             epoch:NO_SENDS,},Into::into,))}}",
        ),
    ] {
        assert_eq!(
            squash(fn_body(&bridge, signature).expect("the bridge's background sends")),
            body,
            "the bridge permits a background send its caller did not: {signature}",
        );
    }
    assert!(
        bridge.contains("const NO_SENDS: u64 = u64::MAX;"),
        "the token of no end is one a latch can reach",
    );
    assert_eq!(
        callers("BackgroundSends {"),
        [
            "haven-core/src/circle/manager.rs: drive_background",
            "haven-core/src/circle/manager.rs: seal_location_driven",
            "haven-core/src/nostr/mls/host.rs: drive_background_with",
            "haven-core/src/relay/catchup.rs: drive_owed",
            "haven-core/src/relay/live_sync/processor.rs: burst_maintenance",
            "haven-core/src/relay/live_sync/processor.rs: drive_burst_open",
            "haven-core/src/relay/live_sync/session.rs: open_background_burst_within",
            // Its own declaration, and the one that only receives.
            "haven-core/src/relay/runtime_transport.rs",
            "haven-core/src/relay/runtime_transport.rs",
            // The bridge's: its conversion, and the one that permits nothing.
            "haven/rust_builder/src/api.rs",
            "haven/rust_builder/src/api.rs: drive_hold",
        ],
        "a background permission is made somewhere new",
    );
    // A send of a location is held to its caller's token whatever its mode.
    assert!(
        squash(
            fn_body(
                &production("haven-core/src/circle/manager.rs"),
                "pub async fn seal_location_driven("
            )
            .expect("seal_location_driven")
        )
        .ends_with(
            ".receive(BackgroundSends{permitted:mode==DriveMode::Full,window:None,\
             epoch:sends_epoch,}).await.map_err(|_|CircleError::EngineHeld)?;\
             self.follow_routing_in(&*rx,group)?;\
             letsealed=self.publishing().seal_location(&mutrx,group,payload,sends_epoch).await;\
             drop(rx);sealed}"
        ),
        "a location's hold is taken outside its caller's token",
    );
    assert_the_bridge_hands_on_its_callers_permission(&bridge);
    assert_the_lists_and_a_bursts_maintenance_keep_to_the_permission(&bridge);
    assert_a_token_cuts_the_hold_it_was_given();

    let processor = production("haven-core/src/relay/live_sync/processor.rs");
    assert!(
        squash(fn_body(&processor, "async fn take_in(").expect("take_in")).starts_with(
            "{ifself.driver.is_some()\
             &&!(effects.fanout.is_empty()&&effects.unresolved_publishes.is_empty())\
             {self.request_drive();}self.take_in_events("
        ),
        "what a receive leaves to send is no longer left to a drive",
    );
    // A burst's end cuts every wake a drive of it begins, and is written by the
    // live plane alone: at the open, before the lifecycle, and at every way out
    // of a burst.
    assert_eq!(
        (
            callers("set_burst_end("),
            callers("self.enter("),
            callers("self.lifecycle.set("),
            squash(fn_body(&processor, "fn enter(").expect("enter")).as_str(),
        ),
        (
            vec![
                "haven-core/src/relay/live_sync/processor.rs: enter".to_owned(),
                "haven-core/src/relay/live_sync/session.rs: enter_burst".to_owned(),
            ],
            vec![
                "haven-core/src/relay/live_sync/processor.rs: leave_foreground".to_owned(),
                "haven-core/src/relay/live_sync/processor.rs: note_launched".to_owned(),
                "haven-core/src/relay/live_sync/processor.rs: set_background_burst".to_owned(),
            ],
            vec!["haven-core/src/relay/live_sync/processor.rs: enter".to_owned()],
            "{iflifecycle!=Lifecycle::Burst{self.set_burst_end(None);}\
             self.lifecycle.set(lifecycle);}",
        ),
        "a burst's end, or the lifecycle, is written from somewhere new",
    );

    let session = production("haven-core/src/relay/live_sync/session.rs");
    let resume =
        fn_body(&session, "async fn resume_burst").expect("session.rs must define resume_burst");
    let enter = fn_body(&session, "fn enter_burst(").expect("session.rs must define enter_burst");
    let set = resume
        .find("self.enter_burst(kind, ends, sends.map(|sends| sends.epoch))?;")
        .expect("resume_burst must set the receive-side lifecycle");
    assert_eq!(
        squash(enter),
        "{self.processor.set_burst_end(ends);letentered=matchkind{\
         BurstKind::Background=>{self.processor.set_burst_token(token);\
         self.processor.set_background_burst(true);true}\
         BurstKind::Foreground{heard}=>self.processor.enter_foreground(heard),};\
         ifself.shutdown.load(Ordering::Acquire){self.repause();\
         returnErr(LiveSyncError::NoSession);}\
         if!entered{self.repause();returnErr(LiveSyncError::NotForeground);}Ok(())}",
        "the lifecycle must be derived from the open's own typed BurstKind — the \
         same value the inbox fold reads — so the two cannot drift apart; and a stop \
         that overtook the write must find its pause put back at it"
    );
    let subscribe = resume
        .find("register_and_subscribe")
        .expect("resume_burst must issue the REQs");
    assert!(
        set < subscribe,
        "the lifecycle must be set BEFORE the REQs this open issues, or an event \
         delivered by this open is resolved under the PREVIOUS open's policy"
    );
    // The one drive an open makes before its lifecycle is written runs only on
    // a permission, and its own leash never begins a change by itself.
    assert!(
        squash(&resume[..set]).contains(
            "ifletSome(sends)=sends.filter(|sends|sends.permitted){\
             self.processor.drive_burst_open(true,sends.epoch,ends).await;}"
        ) && callers("drive_burst_open(")
            == ["haven-core/src/relay/live_sync/session.rs: resume_burst"]
            && squash(
                fn_body(&session, "pub async fn open_background_burst_within(")
                    .expect("open_background_burst_within")
            )
            .contains(
                "Some(BackgroundSends{permitted:sends_permitted,window:None,\
                 epoch:sends_epoch,}),"
            ),
        "a burst's opening drive runs without the permission it is opened with",
    );
    let start_in = squash(fn_body(&session, "async fn start_in(").expect("start_in"));
    let start = fn_body(&session, "pub async fn start(").expect("session.rs must define start");
    assert!(
        !start.contains("serve_the_foreground")
            && !start_in.contains("serve_the_foreground")
            && start_in.starts_with(
                "{let_lifecycle=self.lifecycle.lock().await;\
                 ifself.shutdown.load(Ordering::Acquire){returnErr(LiveSyncError::NoSession);}\
                 ifburst{self.enter_burst(BurstKind::Background,ends,\
                 self.processor.burst_token())?;}"
            ),
        "`start` serves its session as the foreground's: it cannot tell a foreground \
         launch from a background wake that cold-launched the process"
    );
}

/// A fanout is the only way a commit leaves the device (Security Rule 13).
///
/// Every commit, proposal, Welcome and location is sent by MDK's runtime from
/// the durable record it writes first, through the one transport it is given.
/// No type in Haven resolves a commit beside it: neither the circle manager,
/// nor the live plane, nor the bridge, which hands Dart no staged commit. The
/// plain publish entries refuse what the runtime owns: the relay layer an
/// event that has a record, the bridge every kind 445 and every kind 1059, and
/// the transport's own recordless answer both kinds. The behavioural proofs
/// are `fanout_driver_e2e::nothing_but_the_driver_sends_an_event_that_has_a_fanout_row`,
/// `nostr/mls/host.rs`
/// `an_event_with_a_fanout_row_is_refused_to_every_other_sender_while_the_row_stands`
/// and the bridge's `a_group_message_is_refused_before_any_relay_is_asked_and_nothing_else_is`.
#[test]
#[allow(clippy::too_many_lines)]
fn a_fanout_is_the_only_way_a_commit_leaves_the_device() {
    for gone in [
        "haven-core/src/relay/auto_commit.rs",
        "haven-core/src/nostr/mls/manager.rs",
    ] {
        assert!(
            !repo_root().join(gone).exists(),
            "{gone} is back: a second owner of a commit's sending",
        );
    }
    for source in [
        "haven-core/src/circle/manager.rs",
        "haven-core/src/nostr/mls/host.rs",
        "haven-core/src/relay/fanout.rs",
        "haven/rust_builder/src/api.rs",
    ] {
        let text = production(source);
        for gone in [
            "fn confirm_published(",
            "fn publish_failed(",
            "fn publish_failed_on_receive(",
            "fn finalize_relay_update(",
            "fn owe_removal_publish(",
            "fn redeem_removal_deferrals(",
            "fn owed_removal_commits(",
            "fn orphaned_removal_deferrals(",
            "fn decrypt_location_collecting_commits(",
            "fn publish_location_event(",
            "CommitToPublish",
            "PendingStateRefFfi",
        ] {
            assert!(
                !text.contains(gone),
                "{source} has `{gone}`: a second way for a commit to be resolved",
            );
        }
    }
    let storage = production("haven-core/src/circle/storage.rs");
    assert!(
        storage.matches("deferred_removal_commits").count() == 1
            && storage.contains("DROP TABLE IF EXISTS deferred_removal_commits;"),
        "the removal-deferral table is named for anything but its drop",
    );

    // One client writes an event that has a record; every other write of an
    // event sits behind the refusal of one.
    assert_eq!(
        (
            callers("write_event("),
            callers("send_event("),
            callers("send_event_to("),
            callers("send_msg"),
        ),
        (
            vec![
                "haven-core/src/relay/manager.rs: offer_event_to".to_owned(),
                "haven-core/src/relay/manager.rs: send_to_one".to_owned(),
                "haven-core/src/relay/runtime_transport.rs: attempt".to_owned(),
            ],
            vec![
                "haven-core/src/relay/manager.rs: publish_event_background".to_owned(),
                "haven-core/src/relay/manager.rs: try_publish_once".to_owned(),
            ],
            vec![],
            // A frame of any verb: one `EVENT`, and the `CLOSE` a fetch ends with.
            vec![
                "haven-core/src/relay/manager.rs: read_one_relays_answer".to_owned(),
                "haven-core/src/relay/manager.rs: write_event".to_owned(),
            ],
        ),
        "an event is written to a relay from somewhere new",
    );
    let relays = production("haven-core/src/relay/manager.rs");
    assert_eq!(
        squash(fn_body(&relays, "fn refuse_fanout_owned(").expect("refuse_fanout_owned")),
        "{ifcrate::nostr::mls::owns_event(&event.id,event.kind){\
         returnErr(RelayError::FanoutOwned);}Ok(())}",
    );
    for (entry, event) in [
        ("pub async fn publish_event(", "event"),
        ("pub fn publish_event_background(", "&event"),
        ("pub async fn publish_profile_event(", "event"),
        ("pub async fn offer_profile_event(", "event"),
        ("pub async fn offer_event_to(", "event"),
    ] {
        assert!(
            squash(fn_body(&relays, entry).unwrap_or_else(|| panic!("{entry}")))
                .starts_with(&format!("{{Self::refuse_fanout_owned({event})?;")),
            "`{entry}` does not refuse an event the runtime owns first",
        );
    }
    // The senders under those entries take the event from nowhere else.
    for (sender, from) in [
        ("try_publish_once(", vec!["publish_event"]),
        ("offer_harvest(", vec!["offer_profile_event"]),
        (
            "try_publish_once_harvesting(",
            vec!["publish_profile_event"],
        ),
        (
            "send_to_one(",
            vec!["offer_harvest", "try_publish_once_harvesting"],
        ),
    ] {
        assert_eq!(
            callers(sender),
            from.iter()
                .map(|caller| format!("haven-core/src/relay/manager.rs: {caller}"))
                .collect::<Vec<_>>(),
            "`{sender}` is reached past the refusal of an event the runtime owns",
        );
    }
    let host = production("haven-core/src/nostr/mls/host.rs");
    let owns = squash(fn_body(&host, "pub fn owns_event(").expect("host.rs defines owns_event"));
    assert!(
        owns.starts_with("{ifkind!=Kind::MlsGroupMessage&&kind!=Kind::GiftWrap{returnfalse;}")
            && owns.ends_with(
                "left||live.iter().any(|(_,store)|recorded_sends(store)\
                 .map_or(true,|sends|sends.contains(&message)))}"
            ),
        "a store that cannot say an event has no record no longer owns it",
    );
    assert_eq!(
        squash(fn_body(&host, "fn recorded_sends(").expect("recorded_sends")),
        "{letrows=store.list_outbound_fanouts()?;\
         letwelcomes=store.list_transport_fanouts()?;\
         Ok(rows.iter().map(|row|row.message_id().clone())\
         .chain(welcomes.into_iter().map(|record|record.id)).collect())}",
        "a group message's or a Welcome's record is no longer read, or a failed read passes",
    );
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    assert!(
        squash(fn_body(&transport, "async fn answer_of(").expect("the recordless answer"))
            .starts_with(
                "{ifmatches!(event.kind,Kind::MlsGroupMessage|Kind::GiftWrap)\
                 {returnAnswer::NotSent(Unsent::Barred);}"
            ),
        "the transport sends a kind 445 or a kind 1059 that has no record",
    );

    let bridge = production("haven/rust_builder/src/api.rs");
    let publish = squash(
        fn_body(&bridge, "pub async fn publish_event(").expect("the bridge defines publish_event"),
    );
    let sent = publish
        .find(".publish_event(&event,&relays)")
        .expect("the bridge's plain publish sends through the relay layer");
    for refused in [
        "ifevent.kind.as_u16()==haven_core::nostr::KIND_GROUP_MESSAGE\
         {returnErr(refused(PublishRefusalFfi::GroupMessage));}",
        "ifevent.kind==nostr::prelude::Kind::GiftWrap\
         {returnErr(refused(PublishRefusalFfi::GiftWrap));}",
    ] {
        assert!(
            publish.find(refused).is_some_and(|at| at < sent),
            "the bridge's plain publish sends before it refuses: {refused}",
        );
    }

    assert_a_change_ends_only_where_no_relay_can_hold_it();
    assert_no_change_is_resolved_outside_the_runtime();
    assert_the_circle_read_reports_the_engines_durable_verdict();

    // The sweep every wake runs receives under its caller's token in holds
    // that begin nothing, and what it owes is sent by its one drive, on the
    // permission its caller read.
    let catchup = production("haven-core/src/relay/catchup.rs");
    let sweep = squash(
        fn_body(&catchup, "pub async fn run_catchup_in_background(")
            .expect("catchup.rs defines the wake sweep"),
    );
    assert!(
        sweep.contains(
            "letplane=Plane::new(relay_mgr,BackgroundSends::receive_only(sends.epoch),\
             sweep_deadline(max_duration_secs),);"
        ) && sweep
            .contains("letowed=drive_owed(host,state,sends,entered,may_maintain,&mutout).await;")
            && sweep.matches("sends").count() == 2
            && callers("run_catchup_in_background(")
                == ["haven/rust_builder/src/api.rs: run_catchup_all_circles"],
        "the wake sweep receives in a hold that may begin a change, or sends beside its drive",
    );
}

/// Where a change may end without being applied: MDK's runtime rolls it back
/// when no target can hold it, on the class Haven's transport gives each
/// answer. What is pinned is that class — an attempt that may have written a
/// frame is possibly exposed, whatever it came back with — and that a
/// removal's refusal is made final by `auth-required:` alone.
fn assert_a_change_ends_only_where_no_relay_can_hold_it() {
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    let failure = squash(fn_body(&transport, "fn failure_of(").expect("failure_of"));
    for class in [
        "matchanswer{Answer::Accepted{..}=>returnNone,",
        "Answer::Refused{category,..}=>(ifcategory==RateLimited{RetryableUnavailable}\
         else{TerminalRejected},",
        "Answer::Unclear{..}|Answer::Unanswered=>{\
         (PossiblyExposed,UNANSWERED,None,None,false)}",
        "Answer::NotSent(Unsent::Unreachable|Unsent::Early|Unsent::Abandoned)=>{\
         (RetryableUnavailable,NOT_SENT,None,None,true)}",
        "Answer::NotSent(Unsent::Held)=>(RetryableUnavailable,HELD,None,None,true),",
    ] {
        assert!(
            failure.contains(class),
            "an answer changed the class a change is ended by: {class}",
        );
    }
    let attempt = squash(fn_body(&transport, "async fn attempt(").expect("attempt"));
    let written = attempt
        .find("write_event(&relay,event.0,budget.answer)")
        .expect("the attempt writes the event");
    assert!(
        !attempt[written..].contains("NotSent")
            && attempt[written..].contains(
                "Written::Answered(accepted,message)=>read_ok(accepted,&message),\
                 Written::Unconfirmed=>Answer::Unanswered,\
                 Written::Unanswered=>{relay.shutdown();Answer::Unanswered}},\
                 ()=met=>Answer::Unanswered,"
            ),
        "an attempt that may have written a frame is reported as one that sent nothing",
    );
    let request = squash(fn_body(&transport, "async fn send_request(").expect("send_request"));
    assert!(
        request.contains(
            "letends_it=|f:&TransportEndpointFailure|{\
             f.kind==TransportEndpointFailureKind::TerminalRejected\
             &&f.rejection_category!=Some(TransportEndpointRejectionCategory::AuthRequired)};\
             ifcommit&&failed.iter().any(ends_it)&&self.removes_a_member(&request.message.id)\
             {forfailurein&mutfailed{ifends_it(failure){\
             failure.kind=TransportEndpointFailureKind::PossiblyExposed;}}}"
        ),
        "a refusal other than `auth-required:` ends a removal the user asked for",
    );
    assert!(
        squash(fn_body(&transport, "fn removes_a_member(").expect("removes_a_member"))
            .starts_with("{letOk(Some(row))=self.rows.fanout(id)else{returntrue;};"),
        "a commit whose record cannot be read is not judged a removal",
    );
}

/// The calls that resolve a commit, or send one, outside the runtime's own
/// drive: each has its one place, and what may begin there was sent nowhere.
fn assert_no_change_is_resolved_outside_the_runtime() {
    for (call, from) in [
        (
            "confirm_commit_without_publish_with_audit_context(",
            "host.rs: abandon_staged_removal",
        ),
        (
            "rollback_prepared_session_commit(",
            "host.rs: abandon_staged_removal",
        ),
        (
            "publish_session_effects(",
            "host.rs: abandon_staged_removal",
        ),
        (
            "publish_prepared_session_effects_with_audit_context(",
            "host.rs: publish_prepared",
        ),
    ] {
        assert_eq!(
            callers(call),
            [format!("haven-core/src/nostr/mls/{from}")],
            "`{call}` is reached from somewhere new",
        );
    }
    for never in [
        ".confirm_published(",
        ".publish_failed(",
        ".merge_pending_commit(",
        ".clear_pending_commit(",
    ] {
        let sites: Vec<_> = callers(never)
            .into_iter()
            .filter(|site| site != "haven-core/src/nostr/mls/host.rs: abandon_staged_removal")
            .collect();
        assert!(sites.is_empty(), "a commit is resolved by hand: {sites:?}");
    }
    // The one commit staged past the runtime's drive is never sent: it stages a
    // self-update in the place of a removal, and undoes it in the same hold.
    let host = production("haven-core/src/nostr/mls/host.rs");
    let abandon = squash(fn_body(&host, "async fn abandon_staged_removal(").expect("the abandon"));
    assert!(
        abandon.contains("SendIntent::SelfUpdate{group_id:group.clone(),}")
            && abandon.contains("Ok(PreparedSessionSend::Commit(commit))=>{")
            && !abandon.contains("publish_prepared")
            && !abandon.contains("run_due_maintenance"),
        "the abandon sends the commit it stages",
    );
    // A record is removed only by the open's sweep, the replaced copy's end,
    // the drop of what holds no commit and the retirement of a proposal made
    // for an epoch its circle has left.
    assert_eq!(
        callers("delete_outbound_fanout("),
        [
            "haven-core/src/nostr/mls/changes.rs: drop",
            "haven-core/src/nostr/mls/changes.rs: sweep_location_rows",
            "haven-core/src/nostr/mls/host.rs: retire_stale_proposals",
            "haven-core/src/nostr/mls/open.rs: drop_unstaged_records",
            "haven-core/src/nostr/mls/open.rs: sweep_stale_fanouts",
            "haven-core/src/nostr/mls/open.rs: sweep_stale_fanouts",
            "haven-core/src/nostr/mls/receive.rs: end_replaced_copy",
        ],
        "a durable record is removed from somewhere new",
    );
}

/// Nothing shipped code sends goes out on a connection that proved who sent
/// it (owner-directed 2026-12-19): a relay's `auth-required:` ends the event
/// for that relay. An answered challenge would bind the user's identity to
/// the traffic of their circles, so the one client the runtime's transport is
/// handed is built with nothing to answer one, and the connections that can
/// answer are the account's own inbox reads.
#[test]
fn nothing_shipped_code_sends_goes_out_on_a_connection_that_authenticated() {
    let why = "a relay connection that can answer a challenge is made somewhere new: decide \
               whether anything is sent on it";
    // The engine's client is a parameter of the open; every open of the
    // product hands it the publish client of the manager's own pool.
    assert_callers(
        "verified_client(",
        &[
            "relay/live_sync/session.rs: build_engine_client",
            "relay/manager.rs: new",
        ],
        why,
    );
    assert_callers(
        "identity_client(",
        &[
            "relay/identity.rs: with_identity_relay",
            "relay/live_sync/session.rs: build_inbox_client",
        ],
        why,
    );
    assert_callers(
        "with_identity_relay(",
        &["relay/manager.rs: read_own_inbox_per_relay"],
        why,
    );
    let verified = production("haven-core/src/relay/verified.rs");
    assert_body(
        &verified,
        "pub fn verified_client(",
        "{ build(None, opts, monitor) }",
        "the client everything is sent on can answer a relay's challenge",
    );
    assert_body(
        &verified,
        "fn build(",
        "{ let mut builder = Client::builder().admit_policy(VerifiedEvents {
            answers_auth: authenticator.is_some(), });
            builder.authenticator = authenticator; builder.monitor = monitor;
            if let Some(size) = opts.notification_channel_size {
                builder.notification_channel_size = size; }
            builder.build() }",
        "a client answers a challenge its constructor gave it no authenticator for",
    );
    // `build` is private to its file; the use in it is `builder.build()`.
    assert_eq!(
        callers("build(")
            .iter()
            .filter_map(|site| site.strip_prefix("haven-core/src/relay/verified.rs: "))
            .collect::<Vec<_>>(),
        ["build", "identity_client", "verified_client"],
        "{why}",
    );
    assert_body(
        &production("haven-core/src/relay/manager.rs"),
        "const fn publish_client(",
        "{ &self.client }",
        "what is sent on is not the client `verified_client` built",
    );
    // What sends names nothing that could answer.
    for file in [
        "haven-core/src/relay/runtime_transport.rs",
        "haven-core/src/relay/send_pool.rs",
        "haven-core/src/relay/fanout.rs",
        "haven-core/src/nostr/mls/open.rs",
    ] {
        let source = production(file);
        for named in [
            "Nip42",
            "identity_client",
            "with_identity_relay",
            "uthenticator",
        ] {
            assert!(
                !source.contains(named),
                "{file} names `{named}`: what a circle is sent would be answered for as the user",
            );
        }
    }
}

/// The open gives no change back its sending but a removal, and a stored
/// record is driven only through the holds named here: the live plane's, the
/// bridge's `*_driven` entries, and the catch-up sweep.
///
/// A change left with no record was never sent, so nobody else can know of
/// it. The open tells the user it is undone, and never sends it by itself;
/// only an admin's own removal is asked again, because the engine lets that
/// circle do nothing else until it is. And a record is sent again only by
/// whoever holds the session to drive.
///
/// Whoever widens what the open repairs, or adds a way to drive, rewrites
/// this gate in that change: it fails on any change to which changes the open
/// asks again, and on any hold other than those named here. They are pinned
/// by structure, not by a name scan a rename could pass:
///
/// * every call that takes the session, by the function that makes it: a hold
///   is the only way to anything that advances, sends or resolves;
/// * in the live plane, that a drive asks its leash first, in the hold's own
///   question;
/// * who runs that drive (the session's drive task, and nothing else), and
///   who may ask for one;
/// * that the lifecycle answers yes for the foreground alone, that nothing
///   enters it but on its caller's claim (`Claim::Foreground`, which the
///   bridge makes from one `foreground` flag and nothing else names), and
///   that a pause and a stop leave it;
/// * that the sweep the bridge calls drives in the mode that begins no
///   change.
#[test]
fn the_live_planes_foreground_is_the_one_product_driver_and_the_open_repairs_a_removal_only() {
    assert_the_open_asks_again_a_removal_only();
    assert_every_hold_of_the_session_is_named();
    assert_the_live_planes_drive_asks_its_leash_first();
    assert_the_lifecycle_answers_for_the_foreground_alone();
    assert_the_foreground_is_entered_on_a_claim_alone();
    assert_an_open_and_a_start_enter_only_what_they_were_given();
    assert_the_drive_task_and_its_timer();
    the_drivers_public_surface_is_pinned();
    every_driver_is_given_its_mode_by_name();
    assert_the_bridge_and_the_sweep_drive_through_their_named_entries();
    assert_the_refetch_and_the_stored_drive_keep_to_the_callers_word();
}

/// Asserts that the body of the function `signature` opens is `body`,
/// whitespace aside.
fn assert_body(source: &str, signature: &str, body: &str, why: &str) {
    assert_eq!(
        squash(fn_body(source, signature).unwrap_or_else(|| panic!("`{signature}` is gone"))),
        squash(body),
        "{why} (`{signature}`)",
    );
}

/// Asserts who uses `token`: `file: function`, once per use, the
/// `haven-core/src/` every core file is under left out.
fn assert_callers(token: &str, expected: &[&str], why: &str) {
    let found: Vec<String> = callers(token)
        .into_iter()
        .map(|site| site.trim_start_matches("haven-core/src/").to_owned())
        .collect();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    let mut found: Vec<&str> = found.iter().map(String::as_str).collect();
    found.sort_unstable();
    assert_eq!(found, expected, "{why} (`{token}`)");
}

fn assert_the_open_asks_again_a_removal_only() {
    let open = production("haven-core/src/nostr/mls/open.rs");
    // What is told undone, and never made again by the open: every change
    // left with no record but a removal at the circle's own epoch.
    assert!(
        squash(fn_body(&open, "fn recordless_change(").expect("recordless_change")).ends_with(
            "Ok(store.own_commit_intent(&origin)?.is_some_and(|intent|{\
             source!=group.epoch.0||!matches!(intent.intent,SendIntent::RemoveMembers{..})}))}"
        ) && squash(fn_body(&open, "fn note_recordless_changes(").expect("the open's note"))
            .contains(
                "matchrecordless_change(cx.store,&group_id){Ok(true)=>{\
                 cx.notes.note(&group_id,ChangeNote::ChangeUndone);}"
            )
            && squash(fn_body(&open, "fn cleared_commit(").expect("cleared_commit")).ends_with(
                "Ok(source==group.epoch.0&&!store.own_commit_intent(&newest)?\
                 .is_some_and(|intent|matches!(intent.intent,SendIntent::RemoveMembers{..})))}"
            ),
        "the open no longer tells a removal apart from every other change left unsent",
    );
    assert_callers(
        "PendingStateRef::new(",
        &[],
        "a change found with no record is given one: only the runtime writes a change's record",
    );
    assert_callers(
        "put_outbound_fanout(",
        &[
            "nostr/mls/open.rs: sweep_stale_fanouts",
            "relay/fanout.rs: owe_now",
            "relay/live_sync/processor.rs: wake_retained_sends",
        ],
        "a stored record is rewritten somewhere new",
    );
    assert!(
        squash(fn_body(&open, "fn sweep_stale_fanouts(").expect("the open's sweep")).contains(
            "ifstate==Some(MessageState::Processed)\
             &&confirmed.mark_mls_confirmed().unwrap_or(false)\
             {cx.store.put_outbound_fanout(&confirmed)?;"
        ),
        "the open rewrites a record other than one whose commit was applied",
    );

    // What is asked again by itself is a removal, and nothing else.
    let host = production("haven-core/src/nostr/mls/host.rs");
    let owed = squash(fn_body(&host, "fn removals_to_ask(").expect("removals_to_ask"));
    assert!(
        owed.contains(".filter(|intent|matches!(intent.intent,SendIntent::RemoveMembers{..}))")
            && owed.contains(
                "letunsent=matchowed_removal(&*self.rt,&self.host.store,&group){\
                 Ok(Some(unsent))=>unsent,Ok(None)=>continue,"
            )
            && owed.contains(
                "Some(kept)if!unsent.members.iter().any(|member|kept.contains(member))=>{}\
                 Some(_)=>continue,"
            )
            && owed.contains(
                "asks.push(SendIntent::RemoveMembers{group_id:group,members:unsent.members,});"
            )
            && owed.matches("asks.push(").count() == 1
            && owed.matches("SendIntent::").count() == 2,
        "a change other than a removal left unsent is asked again with no user asking, or \
         one the user let go of is",
    );
    let ask_again = squash(fn_body(&host, "async fn ask_again(").expect("ask_again"));
    assert!(
        ask_again.starts_with("{letOk((asks,later))=self.0.removals_to_ask()else{returnfalse;};")
            && ask_again
                .contains("foraskinasks{matchsuper::changes::ask(self,host,ask,true).await{")
            && ask_again.matches("ask(self").count() == 1,
        "the hold asks again something other than the removals left unsent",
    );
    for (call, from) in [
        (
            "changes::ask(",
            &["nostr/mls/host.rs: ask_again"] as &[&str],
        ),
        (" ask(d, host", &["nostr/mls/changes.rs: change"]),
        (" change(d, ", &["relay/fanout.rs: make_as"]),
        (
            ".send_host_change(",
            &["nostr/mls/changes.rs: ask", "relay/fanout.rs: ask_to_leave"],
        ),
        (".ask_again()", &["nostr/mls/host.rs: asked_again"]),
        (
            ".asked_again(",
            &[
                "nostr/mls/host.rs: receive_with",
                "nostr/mls/host.rs: drive_background_with",
            ],
        ),
    ] {
        assert_callers(
            call,
            from,
            "a change is asked of the engine from somewhere new",
        );
    }
}

/// Everything that takes the session: a `Receive` or a `Drive` is the only
/// way to advance a circle, to send, or to resolve a change, and these are the
/// calls that make one.
#[allow(clippy::too_many_lines)]
fn assert_every_hold_of_the_session_is_named() {
    let circle = "circle/manager.rs";
    let live = "relay/live_sync/processor.rs";
    let sites = |file: &str, fns: &[&str]| -> Vec<String> {
        fns.iter().map(|name| format!("{file}: {name}")).collect()
    };
    let expected: [(&str, Vec<String>); 11] = [
        // A full hold: it may begin a change.
        (
            ".drive()",
            [
                sites(circle, &["full_hold"]),
                sites("relay/catchup.rs", &["run_catchup_in_foreground"]),
                sites(
                    "relay/fanout.rs",
                    &[
                        "route_welcomes",
                        "route_welcomes",
                        "reinvite",
                        "reinvite",
                        "reinvite_one",
                    ],
                ),
            ]
            .concat(),
        ),
        (
            ".full_hold()",
            sites(
                circle,
                &[
                    "create_with",
                    "add_with",
                    "remove_members_driven",
                    "update_circle_relays_driven",
                    "admin_handoff_driven",
                    "self_demote_driven",
                    "leave_circle_driven",
                    "resume_leave_driven",
                    "sweep_orphaned_groups",
                    // The parked pass it tries again first, whose outcome is
                    // followed between the two, then the repair it judges.
                    "repair_epoch_rotation",
                    "repair_epoch_rotation",
                    "drive_foreground",
                    "maintain_key_package",
                ],
            ),
        ),
        (
            ".drive_with(",
            [
                sites("nostr/mls/host.rs", &["drive"]),
                sites(live, &["drive_due"]),
            ]
            .concat(),
        ),
        // A background hold: full only on its caller's permission.
        (
            ".drive_background(",
            [
                sites(circle, &["resume_leave_driven", "drive_background"]),
                sites("relay/catchup.rs", &["drive_owed"]),
            ]
            .concat(),
        ),
        (
            ".drive_background_with(",
            [
                sites("nostr/mls/host.rs", &["drive_background"]),
                sites(live, &["background_hold"]),
            ]
            .concat(),
        ),
        // A receive hold, in the mode its caller names.
        (
            ".receive(",
            [
                sites(
                    circle,
                    &[
                        "retry_quarantined_circle",
                        "circle_recovery",
                        "accept_invitation",
                        "finishing_hold",
                        "persist_for_routing",
                        "seal_location_driven",
                    ],
                ),
                sites("relay/negentropy.rs", &["ordered"]),
                sites("relay/retick.rs", &["plane_hold"]),
            ]
            .concat(),
        ),
        (
            ".receive_with(",
            [
                sites("nostr/mls/host.rs", &["receive", "drive_with"]),
                sites(live, &["hold", "drive_due"]),
            ]
            .concat(),
        ),
        (
            "plane_hold(",
            [
                sites(circle, &["hand_over_kept_input", "recover_if_owed"]),
                sites("relay/catchup.rs", &["hold"]),
                sites("relay/fanout.rs", &["poll_one"]),
            ]
            .concat(),
        ),
        (".try_receive(", Vec::new()),
        // The runtime itself is locked in the host alone: for a hold, for its
        // own reads, and to be opened again.
        (
            "self.runtime.lock()",
            sites(
                "nostr/mls/host.rs",
                &["locked", "receive_with", "reading", "reopen_if_outrun"],
            ),
        ),
        ("Receive {", sites("nostr/mls/host.rs", &["hold"])),
    ];
    for (call, from) in &expected {
        let from: Vec<&str> = from.iter().map(String::as_str).collect();
        assert_callers(
            call,
            &from,
            "the session is held from somewhere new: the hold's mode, and who may ask for \
             it, are this gate's to name",
        );
    }
}

fn assert_the_live_planes_drive_asks_its_leash_first() {
    let processor = production("haven-core/src/relay/live_sync/processor.rs");
    let drive = squash(
        fn_body(&processor, "pub(super) async fn drive_due(")
            .expect("processor.rs defines drive_due"),
    );
    // The leash is built first and the pass begins on its word alone: the
    // lifecycle read apart from it could say yes to a pass whose leash then
    // read finish-only and, the foreground returning, full again.
    assert!(
        drive.starts_with(
            "{letSome(driver)=&self.driverelse{return;};let_pass=self.pass_under_way();\
             letleash=Leash::over(&self.lifecycle,self.halt.clone());if!leash.runs(){return;}"
        ) && drive.matches("letleash=").count() == 1
            && !drive.contains("self.lifecycle.get()"),
        "the live plane's drive does something before it has asked its leash, is not \
         counted as a pass before it reads the lifecycle, or reads the lifecycle apart \
         from it",
    );
    // The pass's budget, which a burst's measured end only narrows.
    assert!(
        drive.contains("letdeadline_ms=self.wake_deadline_ms(clock);")
            && drive.matches("deadline_ms=").count() == 1
            && drive
                .matches(
                    "letretry=self.parked_retry_owed.swap(false,Ordering::SeqCst);\
                     let(advanced,cut)=self\
                     .drive_circles(&mutdrive,&leash,clock,deadline_ms,retry,&mutowed)",
                )
                .count()
                == 1
            && drive
                .matches("drive_circles(&mutrx,&leash,clock,deadline_ms,false,&mutowed)")
                .count()
                == 1
            && drive.matches("leash.mode()").count() == 2
            && drive.contains(
                "=ifleash.mode()==DriveMode::Full{self.circle.recover_open_outputs().await;\
                 letOk(mutdrive)=host.drive_with("
            )
            && drive
                .find("}else{letOk(mutrx)=host.receive_with(")
                .is_some_and(|finishing| !drive[finishing..].contains("run_maintenance")),
        "a pass that only finishes takes a full hold or a maintenance pass, or reads its \
         mode again to widen",
    );
    // One leash per pass of the plane's, taken where the pass begins.
    assert_callers(
        "Leash::",
        &[
            "relay/live_sync/processor.rs: drive_due",
            "relay/live_sync/processor.rs: drive_burst_open",
            "relay/live_sync/processor.rs: burst_maintenance",
        ],
        "a pass of the live plane runs on no leash of its own",
    );
    assert_callers(
        "self.hold(",
        &[
            "nostr/mls/host.rs: receive_with",
            "nostr/mls/host.rs: try_receive",
            "relay/catchup.rs: order",
            "relay/live_sync/processor.rs: process_group_event",
            "relay/live_sync/processor.rs: drain_convergence",
            "relay/live_sync/processor.rs: drain_convergence",
            "relay/live_sync/processor.rs: wake_retained_sends",
            "relay/live_sync/processor.rs: order_stored",
        ],
        "a plane receives somewhere new",
    );
    // The come-back after an open is the one place a mode is given that the
    // lifecycle's own answer is not: the mode that only finishes, in any
    // lifecycle.
    assert_body(
        &processor,
        "pub(super) async fn come_back_if_owed(&self)",
        "{ if self.come_back_owed.swap(false, Ordering::SeqCst) {
            self.drain_open_advance_as(DriveMode::FinishOnly).await; } }",
        "the come-back after an open is made in a mode that may begin a change",
    );
}

/// The full mode for the foreground alone, in both questions. A burst and a
/// session only started receive and drive in the mode that only finishes; a
/// pause receives what is still in flight in it and drives nothing.
#[allow(clippy::too_many_lines)]
fn assert_the_lifecycle_answers_for_the_foreground_alone() {
    let lifecycle = production("haven-core/src/relay/live_sync/drive.rs");
    let processor = production("haven-core/src/relay/live_sync/processor.rs");
    // Everything that reads the lifecycle, or writes it: a writer whose arms
    // were swapped would put a burst in the foreground under every other pin.
    for (source, signature, body) in [
        (
            &lifecycle,
            "pub const fn receives(self)",
            "{ match self { Self::Foreground => DriveMode::Full,
                Self::Launched | Self::Burst | Self::Background => DriveMode::FinishOnly, } }",
        ),
        (
            &lifecycle,
            "pub const fn drives(self)",
            "{ match self { Self::Foreground => Some(DriveMode::Full),
                Self::Launched | Self::Burst => Some(DriveMode::FinishOnly),
                Self::Background => None, } }",
        ),
        (
            &lifecycle,
            "pub(super) const fn new()",
            "{ Self { state: AtomicU8::new(Lifecycle::Launched as u8),
                changes: AtomicU64::new(0), } }",
        ),
        (
            &lifecycle,
            "pub(super) fn get(&self)",
            "{ match self.state.load(Ordering::SeqCst) {
                x if x == Lifecycle::Foreground as u8 => Lifecycle::Foreground,
                x if x == Lifecycle::Burst as u8 => Lifecycle::Burst,
                x if x == Lifecycle::Background as u8 => Lifecycle::Background,
                _ => Lifecycle::Launched, } }",
        ),
        (
            &lifecycle,
            "pub(super) fn prove_foreground(&self)",
            "{ self.change(Lifecycle::Launched, Lifecycle::Foreground) }",
        ),
        // The foreground is ended in place only for a session that is in it:
        // a burst and a pause keep their own lifecycle.
        (
            &lifecycle,
            "pub(super) fn end_foreground(&self)",
            "{ self.change(Lifecycle::Foreground, Lifecycle::Launched); }",
        ),
        (
            &lifecycle,
            "fn change(&self, from: Lifecycle, to: Lifecycle)",
            "{ let changed = self.state.compare_exchange(from as u8, to as u8,
                Ordering::SeqCst, Ordering::SeqCst).is_ok();
                if changed { self.changes.fetch_add(1, Ordering::SeqCst); } changed }",
        ),
        // Every change counts, whichever way: a pass belongs to the stretch
        // it began in, so a burst paused, a started session claimed and a
        // foreground ended each end the passes begun before them.
        (
            &lifecycle,
            "pub(super) fn set(&self, lifecycle: Lifecycle)",
            "{ let was = self.state.swap(lifecycle as u8, Ordering::SeqCst);
                if was != lifecycle as u8 { self.changes.fetch_add(1, Ordering::SeqCst); } }",
        ),
        (
            &lifecycle,
            "pub(super) fn changes(&self)",
            "{ self.changes.load(Ordering::SeqCst) }",
        ),
        // A leash is taken in the mode its lifecycle drives in and belongs to
        // that stretch of it: it reads full only if it began full and nothing
        // has changed since, so it can narrow and never widen, and one taken
        // in a burst or a started session never reads full at all.
        (
            &lifecycle,
            "pub(super) fn over(",
            "{ let changes = lifecycle.changes();
                let began = lifecycle.get().drives().map(|mode| (mode, changes));
                Self { lifecycle, halt, began, } }",
        ),
        (
            &lifecycle,
            "pub(super) fn opening(",
            "{ let began = Some((DriveMode::FinishOnly, lifecycle.changes()));
                Self { lifecycle, halt, began, } }",
        ),
        (
            &lifecycle,
            "pub(super) const fn runs(&self) -> bool",
            "{ self.began.is_some() }",
        ),
        (
            &lifecycle,
            "fn stands(&self) -> bool",
            "{ self.began.is_some_and(|(_, at)| at == self.lifecycle.changes())
                && !self.halt.as_ref().is_some_and(|halt| *halt.borrow()) }",
        ),
        (
            &lifecycle,
            "fn mode(&self) -> DriveMode",
            "{ match self.began {
                Some((DriveMode::Full, at)) if at == self.lifecycle.changes() => DriveMode::Full,
                _ => DriveMode::FinishOnly, } }",
        ),
        (
            &processor,
            "fn enter(&self, lifecycle: Lifecycle)",
            "{ if lifecycle != Lifecycle::Burst { self.set_burst_end(None); }
                self.lifecycle.set(lifecycle); }",
        ),
        (
            &processor,
            "pub(super) fn note_launched(&self)",
            "{ self.enter(Lifecycle::Launched); }",
        ),
        // A claim enters the foreground only if the app has not left since
        // the claim was heard, and only then is the session let go of the
        // token it was held to.
        (
            &processor,
            "pub(super) fn prove_foreground(&self, heard: u64)",
            "{ let mut front = self.front();
                let proven = front.departures == heard && self.lifecycle.prove_foreground();
                if proven { front.token = None; } proven }",
        ),
        (
            &processor,
            "pub(super) fn enter_foreground(&self, heard: u64)",
            "{ let mut front = self.front(); let in_front = front.departures == heard;
                if in_front { front.token = None; self.set_background_burst(false); }
                in_front }",
        ),
        // A caller that says the app has left holds the session to its token
        // and ends the foreground; a burst, and the pause after it, keep the
        // token the burst was opened with or the one of no end.
        (
            &processor,
            "pub(super) fn leave_front(&self, epoch: u64)",
            "{ let mut front = self.front(); front.departures += 1;
                let of_a_burst = matches!(self.lifecycle.get(),
                    Lifecycle::Burst | Lifecycle::Background);
                front.token = Some(if of_a_burst && front.token != Some(epoch) { u64::MAX }
                    else { epoch });
                self.lifecycle.end_foreground(); }",
        ),
        (
            &processor,
            "pub(super) fn set_burst_token(&self, token: Option<u64>)",
            "{ self.front().token = token; }",
        ),
        (
            &processor,
            "pub(super) fn burst_token(&self)",
            "{ self.front().token }",
        ),
        (
            &processor,
            "pub(super) fn departures(&self)",
            "{ self.front().departures }",
        ),
        (
            &processor,
            "fn front(&self)",
            "{ self.front.lock().unwrap_or_else(PoisonError::into_inner) }",
        ),
        (
            &processor,
            "struct Front",
            "{ token: Option<u64>, departures: u64, }",
        ),
        (
            &processor,
            "pub(super) fn leave_foreground(&self)",
            "{ self.enter(Lifecycle::Background);
                self.forget_what_only_the_foreground_does(); }",
        ),
        (
            &processor,
            "pub(super) fn set_background_burst(&self, background: bool)",
            "{ self.enter(if background { Lifecycle::Burst } else { Lifecycle::Foreground });
                if background { self.forget_what_only_the_foreground_does(); } }",
        ),
    ] {
        assert_body(
            source,
            signature,
            body,
            "the session's lifecycle is read or written differently: a background lifecycle \
             that begins a change is a change to this gate, the manifest and the reviews, \
             not to one line",
        );
    }
    assert_eq!(
        (
            squash(&lifecycle).matches("self.state.").count(),
            squash(&lifecycle).matches("began").count(),
        ),
        (3, 8),
        "the lifecycle's state, or what a leash began in, is read or written past the \
         functions pinned here",
    );
    // The token and the count of departures are written in the functions
    // pinned above and nowhere else.
    let squashed = squash(&processor);
    assert_eq!(
        [
            "front.departures+=1",
            "front.token=",
            "self.front()",
            "self.front.lock()",
            "self.lifecycle.prove_foreground()",
            "self.lifecycle.end_foreground()",
            "self.change(",
        ]
        .map(|written| squashed.matches(written).count()
            + squash(&lifecycle).matches(written).count()),
        [1, 3, 6, 1, 1, 1, 2],
        "what the session is held to outside the foreground is written somewhere new",
    );
    // The writers, and the drive, are the SESSION's: each can put a processor
    // in the foreground, or drive one, with no claim, so none is callable from
    // outside `live_sync` in a shipped build, and each is called where this
    // gate names and nowhere else. The one way in from outside is the test
    // seam, which no shipped build has.
    let session = "relay/live_sync/session.rs";
    for (writer, declared, called) in [
        (
            "note_launched",
            "pub(super) fn note_launched(&self)",
            &["session.rs: begin_started"] as &[&str],
        ),
        (
            "prove_foreground",
            "pub(super) fn prove_foreground(&self, heard: u64)",
            &["processor.rs: prove_foreground", "session.rs: take_claim"],
        ),
        (
            "leave_foreground",
            "pub(super) fn leave_foreground(&self)",
            &[
                "session.rs: stop_within",
                "session.rs: repause",
                "session.rs: pause_locked",
            ],
        ),
        (
            "set_background_burst",
            "pub(super) fn set_background_burst(&self, background: bool)",
            &["processor.rs: enter_foreground", "session.rs: enter_burst"],
        ),
        // A drive is asked for by what a receive left to send, by a network's
        // return in a lifecycle that drives on a timer, by a pass that was cut
        // short or had a change taken, by a start, an open, a claim, a health
        // tick, and by each way a circle's coverage completes, which is when
        // an eviction left due may first be made.
        (
            "request_drive",
            "pub(super) fn request_drive(&self)",
            &[
                "processor.rs: take_in",
                "processor.rs: network_back",
                "processor.rs: drive_due",
                "session.rs: cover",
                "session.rs: start_in",
                "session.rs: begin_started",
                "session.rs: serve_the_foreground",
                "session.rs: resume_burst",
                "session.rs: maintain_subscription_health",
                "session.rs: release_silent_relays",
                "supervisor.rs: anchor_end_of_stored_events",
            ],
        ),
        (
            "drive_due",
            "pub(super) async fn drive_due(&self)",
            &["session.rs: drive_once"],
        ),
    ] {
        assert!(
            processor.contains(declared)
                && processor.matches(&format!("fn {writer}(")).count() == 2,
            "`{writer}` is callable from outside the live-sync module, or declared \
             somewhere but on the processor and its test seam",
        );
        let called: Vec<String> = called
            .iter()
            .map(|site| format!("relay/live_sync/{site}"))
            .collect();
        assert_callers(
            &format!(".{writer}("),
            &called.iter().map(String::as_str).collect::<Vec<_>>(),
            "a writer of the session's lifecycle, or its drive, is called from somewhere \
             this gate does not name",
        );
    }
    // What holds the session outside the foreground is written by the session
    // alone, for its caller, and the bridge is the one that says the app has
    // left.
    for (token, called) in [
        (
            ".leave_front(",
            &[
                "relay/live_sync/session.rs: leave_front",
                "haven/rust_builder/src/api.rs: leave_front",
                "haven/rust_builder/src/api.rs: session_to_pause",
                "haven/rust_builder/src/api.rs: start_session_as",
            ] as &[&str],
        ),
        (
            ".enter_foreground(",
            &["relay/live_sync/session.rs: enter_burst"],
        ),
        (
            ".set_burst_token(",
            &["relay/live_sync/session.rs: enter_burst"],
        ),
        (
            ".burst_token()",
            &[
                "relay/live_sync/processor.rs: finishing",
                "relay/live_sync/session.rs: start_in",
            ],
        ),
        (
            ".departures()",
            &[
                "relay/live_sync/session.rs: hear",
                "relay/live_sync/session.rs: still_asked",
            ],
        ),
    ] {
        assert_callers(
            token,
            called,
            "what holds the session outside the foreground is read or written from \
             somewhere this gate does not name",
        );
    }
    let seam = processor
        .find("pub const fn for_test(&self) -> SessionsPart<'_>")
        .expect("the processor's test seam");
    assert!(
        processor[..seam]
            .trim_end()
            .ends_with("#[cfg(any(test, feature = \"test-utils\"))]\n    #[must_use]")
            && processor.matches("SessionsPart(self)").count() == 1
            && processor
                .matches("#[cfg(any(test, feature = \"test-utils\"))]\nimpl SessionsPart<'_>")
                .count()
                == 1,
        "the session's part of the processor is handed out in a shipped build",
    );
    // The foreground kind is made in one place, from a claim and the count of
    // departures read as the claim is heard; every other use reads it.
    assert_callers(
        "BurstKind::Foreground",
        &[
            &format!("{session}: hear"),
            &format!("{session}: take_claim"),
            &format!("{session}: still_asked"),
            &format!("{session}: enter_burst"),
            &format!("{session}: resume_burst"),
            &format!("{session}: issues_inbox"),
        ],
        "the foreground kind of a burst is named somewhere new",
    );
    assert_eq!(
        squash(&production("haven-core/src/relay/live_sync/session.rs"))
            .matches("BurstKind::Foreground{heard:")
            .count(),
        1,
        "the foreground kind of a burst is made somewhere but where a claim is heard",
    );
}

/// The foreground is entered on a caller's claim and on nothing else: by a
/// session that was only started, by the health tick, and by a foreground
/// open, each behind `Claim::Foreground`.
#[allow(clippy::too_many_lines)]
fn assert_the_foreground_is_entered_on_a_claim_alone() {
    let core = production("haven-core/src/relay/live_sync/session.rs");
    for (signature, body, why) in [
        (
            "fn take_claim(",
            "{ matches!(claimed, Some(BurstKind::Foreground { heard })
                if !self.shutdown.load(Ordering::Acquire)
                    && self.processor.prove_foreground(heard)) }",
            "a claim is taken without the claim, or behind a stop",
        ),
        // Nothing in it waits: it runs under the lifecycle lock, which a pause
        // and a stop take first.
        (
            "fn serve_the_foreground(",
            "{ self.processor.owe_negentropy(); self.processor.owe_parked_retry();
                self.processor.request_drive(); }",
            "a session that has become the foreground's is not served as one, or it \
             publishes under the lifecycle lock",
        ),
        (
            "pub async fn claim_foreground(",
            "{ let claimed = self.hear(claim); let _lifecycle = self.lifecycle.lock().await;
                if self.take_claim(claimed) { self.serve_the_foreground(); } }",
            "a claim is taken outside the lifecycle lock, or heard only once it is held: \
             the app may leave while the entry waits for it",
        ),
        // A claim is heard with the count of departures read at that moment,
        // so one the app has left since enters nothing.
        (
            "fn hear(",
            "{ (claim == Claim::Foreground).then(|| BurstKind::Foreground {
                heard: self.processor.departures(), }) }",
            "the foreground kind of an open is made without a claim",
        ),
        (
            "pub fn leave_front(",
            "{ self.processor.leave_front(epoch); }",
            "the session is told the app has left by something other than its caller's token",
        ),
        (
            "fn still_asked(",
            "{ match kind { BurstKind::Foreground { heard }
                    if self.processor.departures() != heard => {
                        Err(LiveSyncError::NotForeground) }
                _ => Ok(()), } }",
            "a foreground open goes on for an app that has left since it was asked",
        ),
        (
            "pub async fn resume_after_background(",
            "{ let Some(kind) = self.hear(claim) else {
                    return Err(LiveSyncError::NotForeground); };
                let lifecycle = self.lifecycle.lock().await;
                self.resume_burst(&lifecycle, kind, INBOX_BURSTS_PER_REQ, None, None).await }",
            "the foreground re-anchor is made for a caller that claimed nothing, or touches \
             the session before it has refused one",
        ),
        // Refused before the lock for a caller that claims nothing; then ONE
        // acquisition covers the read of the pause, the pause a live session
        // needs before its sockets may be rebuilt, and the foreground open —
        // so nothing slips between them — and the network is said to be back
        // only once that open has succeeded.
        (
            "pub async fn reconnect_after_network_change(",
            "{ let Some(kind) = self.hear(claim) else {
                    return Err(LiveSyncError::NotForeground); };
                let lifecycle = self.lifecycle.lock().await;
                self.still_asked(kind)?;
                log::info!(\"[live_sync] the network changed: re-dialling every live socket\");
                if !self.paused.load(Ordering::Acquire) { self.pause_locked(&lifecycle).await?; }
                self.circle.host().send_pool().close_when_idle(CloseUntil::Closed).await;
                self.resume_burst(&lifecycle, kind, INBOX_BURSTS_PER_REQ, None, None).await?;
                self.repair.note_network_back(); Ok(()) }",
            "the network change is made for a caller that claimed nothing, touches the \
             session before it has refused one, re-dials without a pause or over a send \
             pool still open, lets go of the lock between its pause and its open, or says \
             the network is back before the open succeeded",
        ),
    ] {
        assert_body(&core, signature, body, why);
    }
    let session = |sites: &[&str]| -> Vec<String> {
        sites
            .iter()
            .map(|site| format!("relay/live_sync/session.rs: {site}"))
            .collect()
    };
    for (call, from) in [
        (
            ".take_claim(",
            session(&["claim_foreground", "maintain_subscription_health"]),
        ),
        (
            ".serve_the_foreground(",
            session(&[
                "claim_foreground",
                "resume_burst",
                "maintain_subscription_health",
            ]),
        ),
        (".owe_negentropy(", session(&["serve_the_foreground"])),
        (".owe_parked_retry(", session(&["serve_the_foreground"])),
        (
            ".hear(",
            session(&[
                "claim_foreground",
                "resume_after_background",
                "reconnect_after_network_change",
                "maintain_subscription_health",
            ]),
        ),
        (
            ".still_asked(",
            session(&["reconnect_after_network_change", "resume_burst"]),
        ),
        (
            ".resume_burst(",
            session(&[
                "resume_after_background",
                "reconnect_after_network_change",
                "open_background_burst",
                "open_background_burst_within",
                "maintain_subscription_health",
            ]),
        ),
        // Every other reading of a claim compares one: the only place that
        // makes one is the bridge's, from its caller's flag.
        (
            "Claim::Foreground",
            [
                vec!["haven/rust_builder/src/api.rs: foreground_claim".to_owned()],
                session(&["hear"]),
            ]
            .concat(),
        ),
    ] {
        assert_callers(
            call,
            &from.iter().map(String::as_str).collect::<Vec<_>>(),
            "the foreground is claimed, entered or served somewhere this gate does not name",
        );
    }

    let health = squash(
        fn_body(&core, "pub async fn maintain_subscription_health(")
            .expect("session.rs defines maintain_subscription_health"),
    );
    assert!(
        health.contains(
            "ifself.take_claim(claimed){self.serve_the_foreground();}\
             elseifclaimed.is_some(){self.processor.request_drive();}drop(lifecycle);"
        ),
        "the health tick enters the foreground, or asks for a drive, without its \
         caller's claim",
    );
    assert!(
        health.contains(
            "matchclaimed{Some(kind)=>{self.resume_burst(&lifecycle,kind,\
             INBOX_BURSTS_PER_REQ,None,None).await?;HealthAction::Resubscribed}\
             None=>HealthAction::AwaitingForeground,}"
        ),
        "the health tick's whole-session repair is made without its caller's claim, or \
         reports a health it did not find",
    );
    // The health tick moves a circle onto its routing only for a caller that
    // claims the foreground, under the acquisition that has read the pause,
    // never ahead of its probe.
    let paused =
        "ifself.paused.load(Ordering::Acquire){returnOk(SubscriptionHealthOutcome::paused());}";
    let locked = health
        .find(&format!(
            "letlifecycle=self.lifecycle.lock().await;{paused}"
        ))
        .expect("the health tick reads the pause again under the lock");
    let follow = "ifclaimed.is_some(){self.repair_plane().follow_routing_locked().await;}";
    assert!(
        health.matches(follow).count() == 1
            && health
                .find(follow)
                .is_some_and(|followed| locked < followed)
            && health
                .find("self.take_claim(claimed)")
                .is_some_and(|claimed| locked < claimed)
            // Heard once, before the lock: an app that left while the tick
            // waited for it enters nothing.
            && health.matches("self.hear(claim)").count() == 1
            && health
                .find("letclaimed=self.hear(claim);")
                .is_some_and(|heard| heard < locked)
            && health.matches("self.lifecycle.lock().await").count() == 1
            && !health.contains("self.follow_routing()"),
        "the health tick claims the foreground, or follows the routing, for a paused \
         session, for a caller that claims nothing, or outside the lock a pause takes",
    );
}

/// The opens, the start, the pause and the stop: each leaves the lifecycle it
/// was given, set where the next event will read it.
#[allow(clippy::too_many_lines)]
fn assert_an_open_and_a_start_enter_only_what_they_were_given() {
    let core = production("haven-core/src/relay/live_sync/session.rs");
    for (signature, body, why) in [
        // The burst opens: the old one gives no budget; the one that carries
        // the caller's measured budget measures it from the call and sets it
        // as the burst is entered, under the lock — a pause holding the lock
        // first writes a lifecycle that would clear it.
        (
            "pub async fn open_background_burst(",
            "{ let lifecycle = self.lifecycle.lock().await;
                self.resume_burst(&lifecycle, BurstKind::Background, INBOX_BURSTS_PER_REQ,
                    None, None,).await }",
            "a background open is made other than as a burst",
        ),
        (
            "pub async fn open_background_burst_within(",
            "{ let ends = self.processor.burst_end(Some(budget_ms));
                let lifecycle = self.lifecycle.lock().await;
                self.resume_burst(&lifecycle, BurstKind::Background, INBOX_BURSTS_PER_REQ,
                    ends, Some(BackgroundSends { permitted: sends_permitted, window: None,
                        epoch: sends_epoch, }),).await }",
            "a background open is made other than as a burst, or with another burst's budget",
        ),
        (
            "pub async fn start(",
            "{ self.start_in(circles, inbox_relays, false, None).await }",
            "`start` is given a lifecycle",
        ),
        (
            "pub async fn start_into_burst(",
            "{ let ends = self.processor.burst_end(budget_ms);
                self.start_in(circles, inbox_relays, true, ends).await }",
            "a start into a burst enters something else",
        ),
        (
            "fn begin_started(",
            "{ self.processor.note_launched(); self.processor.request_drive(); }",
            "a session only started is more than started",
        ),
        // `stop` is its bounded body, and nothing else.
        (
            "pub async fn stop(",
            "{ self.stop_within(Self::STOP_LOCK_BUDGET).await }",
            "a stop does something its bounded body does not",
        ),
    ] {
        assert_body(&core, signature, body, why);
    }
    let resume =
        squash(fn_body(&core, "async fn resume_burst(").expect("session.rs defines resume_burst"));
    // An open is served as the foreground's only when its kind is the
    // foreground's; a background burst's open asks for its drive, which the
    // leash holds to the mode that only finishes.
    assert!(
        resume.ends_with(
            "ifmatches!(kind,BurstKind::Foreground{..}){self.serve_the_foreground();}\
             else{self.processor.request_drive();}Ok(())}"
        ) && resume.starts_with("{self.still_asked(kind)?;"),
        "a foreground open is not served as one, a background one is, or an open touches \
         the session for an app that has left since it was asked",
    );
    let start = squash(fn_body(&core, "async fn start_in(").expect("session.rs defines start_in"));
    // The come-back an open owes is owed before its first REQ: the worker
    // takes it at the open's first relay EOSE, which can beat the subscribe.
    let order = |body: &str, first: &str, then: &str| {
        body.find(first)
            .zip(body.find(then))
            .is_some_and(|(first, then)| first < then)
    };
    assert!(
        order(
            &start,
            "ifburst{self.processor.owe_come_back();}",
            ".register_and_subscribe("
        ) && order(
            &resume,
            "self.processor.owe_come_back();",
            ".register_and_subscribe("
        ),
        "an open owes its come-back after its REQs went out: a relay's EOSE that comes \
         first finds none owed, and the circle is not come back for",
    );
    assert_callers(
        ".owe_come_back(",
        &[
            "relay/live_sync/session.rs: start_in",
            "relay/live_sync/session.rs: resume_burst",
        ],
        "a come-back is owed somewhere new",
    );
    assert!(
        start.ends_with(
            "ifburst{self.processor.request_drive();}\
             elseif!self.shutdown.load(Ordering::Acquire){self.begin_started();}Ok(())}"
        )
            // A start into a burst is in the burst from before its first socket.
            && order(
                &start,
                "ifburst{self.enter_burst(BurstKind::Background,ends,\
                 self.processor.burst_token())?;}",
                "self.dial_both().await;",
            )
            && core.matches("self.begin_started()").count() == 1
            && !start.contains("set_background_burst")
            && !start.contains("prove_foreground")
            && !start.contains("serve_the_foreground")
            && !start.contains("laim"),
        "`start` enters the foreground, is served as one or takes a claim: it takes \
         seconds, cannot tell a foreground launch from a background wake that \
         cold-launched the process, and leaves a session only started — whose one \
         drive only finishes — and never behind a stop that has just ended it",
    );
    let pause = squash(&pause_body(&core));
    assert!(
        order(
            &pause,
            "self.processor.leave_foreground();",
            "self.processor.wait_publishes_drained().await;",
        ) && order(
            &pause,
            "self.terminate_all_relays().await;",
            "self.close_drive_pool().await;",
        ),
        "a pause must end the foreground before it waits for the drive under way, and \
         close the drive's pool only after that wait",
    );
    let stop =
        squash(fn_body(&core, "async fn stop_within(").expect("session.rs defines stop_within"));
    assert!(
        order(
            &stop,
            "self.processor.leave_foreground();",
            "self.cancel_tx.send_replace(true);",
        ) && order(
            &stop,
            "self.cancel_tx.send_replace(true);",
            "self.circle.host().gate().stop_sends();",
        ),
        "a stop must end the foreground before it cancels the drive under way, and close \
         the gate after it",
    );
}

/// The drive runs on the session's one drive task, which wakes on a request
/// and on the last drive's own hint alone.
fn assert_the_drive_task_and_its_timer() {
    let session = "relay/live_sync/session.rs";
    assert_callers(
        "drive_once(",
        &[&format!("{session}: run_drive")],
        "a drive is run from somewhere other than the session's one drive task",
    );
    assert_callers(
        "run_drive(",
        &[&format!("{session}: spawn_supervisor")],
        "a second drive task runs beside the session's",
    );
    let core = production("haven-core/src/relay/live_sync/session.rs");
    let run = squash(fn_body(&core, "async fn run_drive(").expect("session.rs defines run_drive"));
    assert!(
        run.contains(
            "()=processor.drive_requested()=>{}()=processor.drive_due_again()=>{}}\
             Box::pin(drive_once(&processor)).await;"
        ),
        "the drive task no longer wakes on a request and on its own hint alone",
    );
    // In the foreground and inside a burst, which a pause ends: a session only
    // started runs the one drive its start asks for, and a timer there would
    // be a standing contact with a relay from a process nobody may be looking
    // at.
    let processor = production("haven-core/src/relay/live_sync/processor.rs");
    let timer = squash(
        fn_body(&processor, "pub async fn drive_due_again(")
            .expect("processor.rs defines drive_due_again"),
    );
    let drive = squash(
        fn_body(&processor, "pub(super) async fn drive_due(")
            .expect("processor.rs defines drive_due"),
    );
    assert!(
        timer.contains(
            "(Some(driver),Some(at_ms))ifmatches!(self.lifecycle.get(),\
             Lifecycle::Foreground|Lifecycle::Burst)=>"
        ) && drive.contains(
            "letwait_ms=retry_after_ms.filter(|wait|*wait>0)\
             .or_else(||still_owed.then_some(0)).map(|wait|wait.max(DRIVE_TIMER_FLOOR_MS));"
        ) && drive.contains("letcopy_ms=copy_wait_ms.map(|wait|wait.max(COPY_TIMER_FLOOR_MS));")
            && processor.matches("drive_due_at_ms:").count() == 2,
        "the drive timer arms in a session only started or in a pause, or below its floor",
    );
}

/// The bridge makes no background permission and raises none: every entry
/// hands on the one its caller gave, from its first statement.
fn assert_the_bridge_hands_on_its_callers_permission(bridge: &str) {
    assert_eq!(
        callers("BackgroundSendsFfi {"),
        // Its declaration and its `Debug`: the bridge makes none.
        [
            "haven/rust_builder/src/api.rs",
            "haven/rust_builder/src/api.rs"
        ],
        "the bridge makes a background permission of its own",
    );
    for (signature, body) in [
        (
            "pub async fn run_catchup_all_circles(",
            "{letoutcome=haven_core::relay::catchup::run_catchup_in_background(&circle.inner,\
             &self.inner,max_duration_secs,sends.into(),).await;\
             Ok(CatchupResultFfi::from(outcome))}",
        ),
        (
            "pub async fn resume_leave_driven(",
            "{letgroup=GroupId::from_slice(&mls_group_id);\
             lethold=drive_hold(foreground,background);\
             letcarried=circle.inner.resume_leave_driven(&group,drive_now_ms(),hold);\
             letintent_stands=||leave_intent_stands(circle,&group);\
             letmutoutcome=LeaveOutcomeFfi::answer_standing(carried.await,intent_stands)?;\
             outcome.change_newly_accepted=newly_accepted(circle,outcome.clock_rejected);\
             Ok(outcome)}",
        ),
        (
            "pub async fn seal_location_driven(",
            "{letgroup=GroupId::from_slice(&mls_group_id);\
             letsealed=circle.inner.seal_location_driven(&group,&location.inner,\
             drive_mode(foreground),sends_epoch,);\
             letmutoutcome=SealOutcomeFfi::answer(sealed.await)?;\
             outcome.change_newly_accepted=newly_accepted(circle,outcome.clock_rejected);\
             Ok(outcome)}",
        ),
        (
            "pub async fn ingest_driven(",
            "{letevent=serde_json::from_str(&event_json).ok()\
             .and_then(haven_core::relay::VerifiedEvent::verify)\
             .ok_or_else(||\"Invalidevent\".to_string())?;\
             letgate=sends_token(foreground,background)\
             .map_or(HoldGate::Mode(DriveMode::Full),|epoch|{\
             BackgroundSends::receive_only(epoch).into()});\
             letingested=circle.inner.ingest_polled(gate,&event);\
             letmutoutcome=IngestOutcomeFfi::answer(ingested.await)?;\
             outcome.change_newly_accepted=newly_accepted(circle,outcome.clock_rejected);\
             Ok(outcome)}",
        ),
        (
            "pub async fn run_refused_refetch(",
            "{usehaven_core::relay::catchup;let(circle,relays)=(&circle.inner,&self.inner);\
             letoutcome=matchsends_token(foreground,background){\
             None=>catchup::run_refused_refetch(circle,relays,max_duration_secs).await,\
             Some(epoch)=>{catchup::run_refused_refetch_in_background(\
             circle,relays,max_duration_secs,epoch).await}};\
             Ok(CatchupResultFfi::from(outcome))}",
        ),
        // A burst's opening and its maintenance are given the word of the
        // caller that read the permission, and nothing else.
        (
            "pub async fn run_burst_maintenance(",
            "{ifletSome(core)=live_session_core()?{\
             core.run_burst_maintenance(sends_permitted,sends_epoch).await;}Ok(())}",
        ),
        (
            "pub async fn open_background_burst_within(",
            "{letSome(core)=live_session_core()?else{returnOk(BurstOpenFfi::NoSession);};\
             BurstOpenFfi::answer(core.open_background_burst_within(\
             budget_ms,sends_permitted,sends_epoch).await,)}",
        ),
    ] {
        assert_eq!(
            squash(fn_body(bridge, signature).expect("a bridge entry")),
            body,
            "`{signature}` hands on something other than its caller's word",
        );
    }
    // A permission is never raised in place either.
    for (name, source) in shipped_sources() {
        assert!(
            !squash(source)
                .replace(".permitted==", "")
                .contains(".permitted="),
            "{name} writes a background permission",
        );
    }
}

/// The account's own lists, away from the foreground, are published only
/// while the caller's permission stands, with room left for one whole send
/// (the one widening is the inbox read the user asked for in front), and a
/// burst's maintenance runs only on its caller's word.
fn assert_the_lists_and_a_bursts_maintenance_keep_to_the_permission(bridge: &str) {
    let lists =
        squash(fn_body(bridge, "pub async fn maintain_relay_list(").expect("maintain_relay_list"));
    assert!(
        lists.starts_with(
            "{letasked=std::time::Instant::now();lethold=drive_hold(foreground,background);\
             letmay_send=move||matchhold{DriveHold::Foreground=>true,\
             DriveHold::Background(sends)=>{sends.permitted\
             &&sends.epoch==sends_latch().epoch()\
             &&sends.window.is_none_or(|window|{\
             window.saturating_sub(asked.elapsed())>=FIRST_SEND_ROOM})}};"
        ),
        "the account's lists are published on something other than their caller's permission",
    );
    let pass = squash(fn_body(bridge, "async fn relay_list_pass(").expect("relay_list_pass"));
    assert_eq!(
        (
            pass.matches("letmay_send=&||read_inbox||may_send();")
                .count(),
            pass.matches("may_send").count(),
        ),
        (1, 4),
        "a relay-list pass widens what it may send",
    );
    let category = squash(
        fn_body(bridge, "async fn maintain_relay_list_category(")
            .expect("maintain_relay_list_category"),
    );
    assert!(
        category.contains(
            "RelayListSnapshot,};if!may_send(){returnRelayListCategoryOutcome::no_publish(\
             RelayListAction::AwaitingForeground);}letown_pk="
        ) && category.matches("if!may_send(){").count() == 2,
        "a relay list is read or published before its pass is asked whether it may send",
    );
    // The latch is read where a permission is made or ended, never by an
    // entry that was handed its caller's token.
    assert_callers(
        "sends_latch(",
        &[
            "haven/rust_builder/src/api.rs: new",
            "haven/rust_builder/src/api.rs: background_sends_epoch",
            "haven/rust_builder/src/api.rs: end_background_sends",
            "haven/rust_builder/src/api.rs: maintain_relay_list",
            "haven/rust_builder/src/api.rs: start_session",
        ],
        "the bridge reads the latch where it was handed its caller's token",
    );
    // The session's own: maintenance runs only on that word.
    let session = production("haven-core/src/relay/live_sync/session.rs");
    assert_body(
        &session,
        "pub async fn run_burst_maintenance(",
        "{ if sends_permitted {
            let _ran = self.processor.burst_maintenance(true, sends_epoch).await; } }",
        "a burst's maintenance runs for a caller that was not permitted to send",
    );
    assert_callers(
        ".burst_maintenance(",
        &["relay/live_sync/session.rs: run_burst_maintenance"],
        "a burst's maintenance is reached beside the entry that asks its caller's word",
    );
}

/// What makes a token cut a hold: the transport's own reading of the latch,
/// the three values a background hold stores, and the host's one match.
fn assert_a_token_cuts_the_hold_it_was_given() {
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    for (signature, body) in [
        (
            "pub fn cut_short(",
            "{ self.state() == BACKGROUND && locked(&self.background)
                .is_none_or(|window| window.epoch != self.latch.epoch()) }",
        ),
        (
            "pub fn ended_since(",
            "{ self.latch.epoch() != sends_epoch }",
        ),
        (
            "pub fn set_background(",
            "{ *locked(&self.background) = Some(Window { permitted: sends.permitted,
                epoch: sends.epoch, ends_at: sends.window.map(|window|
                self.uptime.elapsed().saturating_add(window)), });
                self.begin(BACKGROUND); }",
        ),
    ] {
        assert_body(
            &transport,
            signature,
            body,
            "a hold outlives the token it was given",
        );
    }
    assert!(
        squash(
            fn_body(
                &production("haven-core/src/nostr/mls/host.rs"),
                "fn hold<'a>("
            )
            .expect("the host's hold")
        )
        .contains(
            "matchgate{HoldGate::Mode(mode)=>self.gate.set(mode),\
             HoldGate::Background(sends)=>self.gate.set_background(sends),}"
        ),
        "a hold is given something other than the gate it was asked with",
    );
}

/// The bridge drives stored records through its `*_driven` entries, on the
/// word its caller gave, and through the wake's sweep, whose receive holds
/// begin nothing and whose one drive sends only what its caller's permission
/// allows: nothing in it can tell a background wake from the foreground.
fn assert_the_bridge_and_the_sweep_drive_through_their_named_entries() {
    let bridge = "haven/rust_builder/src/api.rs";
    let circle = "circle/manager.rs";
    for (entry, from) in [
        (".resume(", format!("{circle}: resume_in")),
        (".ingest_for_poll(", format!("{circle}: ingest_polled")),
        (".seal_location(", format!("{circle}: seal_location_driven")),
        (".ingest_polled(", format!("{bridge}: ingest_driven")),
        (".drive_foreground(", format!("{bridge}: resume_driven")),
        ("::drive_background(", format!("{bridge}: resume_driven")),
        (
            ".repair_epoch_rotation(",
            format!("{bridge}: repair_rotation_driven"),
        ),
        (
            "run_catchup_in_background(",
            format!("{bridge}: run_catchup_all_circles"),
        ),
        (
            "::run_refused_refetch(",
            format!("{bridge}: run_refused_refetch"),
        ),
        (
            "::run_refused_refetch_in_background(",
            format!("{bridge}: run_refused_refetch"),
        ),
    ] {
        assert_callers(
            entry,
            &[from.as_str()],
            "an entry that drives is reached beside the one caller that gives it its mode",
        );
    }
    // The poll's one ingest beside its answer: the poll's own entry, which
    // hands on the mode it was given, and the test build's settling ingest,
    // which can only finish.
    assert_callers(
        ".poll_one(",
        &[
            "relay/fanout.rs: ingest_for_poll",
            "test_seams/mod.rs: ingest_and_settle_for_test",
        ],
        "the poll's ingest is reached beside the entry that gives it its mode",
    );
    // The sweep that begins a change is the foreground's, and no product code
    // calls it.
    assert_callers(
        "run_catchup_in_foreground",
        &[],
        "the sweep that drives in full is reached from a shipped entry",
    );
    for (name, source) in shipped_sources() {
        let text = squash(source);
        for hidden in [
            "ascatchup",
            "catchup::*",
            "fanoutas",
            "fanout::*",
            "host::*",
        ] {
            assert!(
                !text.contains(hidden),
                "{name} names `{hidden}`: a module that drives, under another name",
            );
        }
    }
    let sweep = production("haven-core/src/relay/catchup.rs");
    let unattended = squash(
        fn_body(&sweep, "pub async fn run_catchup_in_background(")
            .expect("catchup.rs defines the wake's sweep"),
    );
    assert!(
        unattended
            .contains("letplane=Plane::new(relay_mgr,BackgroundSends::receive_only(sends.epoch),")
            && unattended.contains("drive_owed(host,state,sends,entered,may_maintain,&mutout)"),
        "the sweep every wake runs receives in a hold that can begin a change, or drives \
         on something other than its caller's permission",
    );
    for driven in [
        "DriveMode::Full",
        ".drive()",
        ".drive_with(",
        "drive_circles(",
    ] {
        assert!(
            !unattended.contains(driven),
            "the sweep every wake runs names `{driven}`: nothing in it can tell a \
             background wake from the foreground",
        );
    }
    assert_callers(
        "Plane::new(",
        &[
            "relay/catchup.rs: run_catchup_in_background",
            "relay/catchup.rs: run_catchup_in_foreground",
            "relay/catchup.rs: refetch_plane",
            "relay/catchup.rs: run_refused_refetch_in_background",
        ],
        "the catch-up plane is given a mode somewhere new",
    );
}

/// The refetch begins no change, in front of the user or away, and the
/// bridge drives what is stored in full only on its caller's word.
fn assert_the_refetch_and_the_stored_drive_keep_to_the_callers_word() {
    let bridge = "haven/rust_builder/src/api.rs";
    let sweep = production("haven-core/src/relay/catchup.rs");
    // The bridge's drive of what is stored: in full only on its caller's word
    // that the app is in front, else on what that caller says the background
    // may send.
    assert!(
        squash(fn_body(&production(bridge), "pub async fn resume_driven(").expect("resume_driven"))
            .starts_with(
                "{letmutdriven=matchdrive_hold(foreground,background){\
             DriveHold::Foreground=>{ResumeOutcomeFfi::answer(\
             circle.inner.drive_foreground(drive_now_ms()).await)}\
             DriveHold::Background(sends)=>ResumeOutcomeFfi::answer(\
             CoreCircleManager::drive_background(&circle.inner,sends).await,),};"
            ),
        "the bridge drives in full for a caller that did not say the app is in front",
    );
    // The refetch begins no change in front of the user either; away from it
    // its holds are held to the caller's token as well.
    for (signature, body) in [
        (
            "fn refetch_plane(",
            "{ Plane::new(relay_mgr, DriveMode::FinishOnly, deadline) }",
        ),
        (
            "pub async fn run_refused_refetch(",
            "{ let plane = refetch_plane(relay_mgr, sweep_deadline(max_duration_secs));
                refused_refetch(circle_mgr, &plane).await }",
        ),
        (
            "pub async fn run_refused_refetch_in_background(",
            "{ let plane = Plane::new(relay_mgr, BackgroundSends::receive_only(sends_epoch),
                    sweep_deadline(max_duration_secs),);
                refused_refetch(circle_mgr, &plane).await }",
        ),
    ] {
        assert_body(
            &sweep,
            signature,
            body,
            "the refetch receives in a mode that can begin a change",
        );
    }
    assert!(
        squash(
            fn_body(&production(bridge), "pub async fn run_refused_refetch(")
                .expect("the bridge's refetch")
        )
        .contains(
            "letoutcome=matchsends_token(foreground,background){\
             None=>catchup::run_refused_refetch(circle,relays,max_duration_secs).await,\
             Some(epoch)=>{catchup::run_refused_refetch_in_background(\
             circle,relays,max_duration_secs,epoch).await}};"
        ),
        "the bridge's refetch is held to something other than its caller's token",
    );
}

/// The foreground is a claim the app makes, and one thing makes it on this
/// side of the bridge: `foreground_claim`, from the `foreground` flag of the
/// FFI entry it was called by. So `Claim::Foreground` is named by that one
/// function, by the one place the session hears it (`hear`), and by the soak
/// rig, which stands in for an app whose lifecycle reads `resumed` — and by
/// nothing else, in any tree. A core entry that enters the foreground has one
/// caller in the bridge, which hands it that function's answer and whose
/// whole body is pinned: a flag re-assigned on the way would otherwise read
/// the same. A START is not one of them: it takes seconds, and carries no
/// claim at all.
#[test]
#[allow(clippy::too_many_lines)]
fn the_foreground_is_claimed_through_the_bridge_alone() {
    let mut claims: Vec<(String, usize)> = Vec::new();
    let mut entries: Vec<(String, String)> = Vec::new();
    for file in scanned_sources() {
        let name = repo_path(&file);
        let text = squash(&production_source(&file));
        let count = text.matches("Claim::Foreground").count();
        if count > 0 {
            claims.push((name.clone(), count));
        }
        if name.ends_with("relay/live_sync/session.rs") {
            continue;
        }
        for entry in [
            ".resume_after_background(",
            ".reconnect_after_network_change(",
            ".maintain_subscription_health(",
            ".claim_foreground(",
        ] {
            for (at, _) in text.match_indices(entry) {
                let argument: String = text[at + entry.len()..]
                    .chars()
                    .take_while(|c| *c != ')')
                    .collect();
                entries.push((name.clone(), format!("{entry}{argument})")));
            }
        }
    }
    assert_eq!(
        claims,
        [
            ("haven/rust_builder/src/api.rs", 1),
            ("haven-core/src/relay/live_sync/session.rs", 1),
            ("tooling/soak/src/rig/device.rs", 2),
            ("tooling/soak/src/scenarios/s03_lost_commit.rs", 1),
            ("tooling/soak/src/scenarios/s17_closed_prefixes.rs", 1),
            ("tooling/soak/src/scenarios/s25_silent_relays.rs", 1),
        ]
        .map(|(file, count)| (file.to_owned(), count)),
        "the foreground claim is named somewhere new: only the bridge may make it, from \
         its caller's flag",
    );
    assert_eq!(
        entries,
        [
            (
                "haven/rust_builder/src/api.rs",
                ".resume_after_background(foreground_claim(foreground)",
            ),
            (
                "haven/rust_builder/src/api.rs",
                ".reconnect_after_network_change(foreground_claim(foreground)",
            ),
            (
                "haven/rust_builder/src/api.rs",
                ".maintain_subscription_health(foreground_claim(foreground)",
            ),
            (
                "haven/rust_builder/src/api.rs",
                ".claim_foreground(foreground_claim(foreground)",
            ),
            (
                "tooling/soak/src/rig/device.rs",
                ".resume_after_background(Claim::Foreground)",
            ),
            // A started engine claims the foreground as the app's does once
            // it is in front of its user (the rig drives as the bridge does).
            (
                "tooling/soak/src/rig/device.rs",
                ".claim_foreground(Claim::Foreground)",
            ),
            (
                "tooling/soak/src/scenarios/s03_lost_commit.rs",
                ".maintain_subscription_health(Claim::Foreground)",
            ),
            (
                "tooling/soak/src/scenarios/s17_closed_prefixes.rs",
                ".maintain_subscription_health(Claim::Foreground)",
            ),
            (
                "tooling/soak/src/scenarios/s25_silent_relays.rs",
                ".maintain_subscription_health(Claim::Foreground)",
            ),
        ]
        .map(|(file, call)| (file.to_owned(), call.to_owned())),
        "an entry that can put a session in the foreground has a caller this gate does \
         not name, or one that does not hand it the bridge's claim",
    );
    let bridge_source = production("haven/rust_builder/src/api.rs");
    let bridge = squash(&bridge_source);
    assert_eq!(
        (
            squash(
                fn_body(&bridge_source, "const fn foreground_claim(").expect("foreground_claim")
            ),
            bridge.matches("foreground_claim(").count(),
            bridge.matches("foreground_claim(foreground)").count(),
            bridge
                .matches(".start(&circles,&inbox_relays).await")
                .count(),
            bridge.matches(".start(").count(),
        ),
        (
            "{ifforeground{Claim::Foreground}else{Claim::Nothing}}".to_owned(),
            5,
            4,
            1,
            1,
        ),
        "the bridge makes the foreground claim from something other than its caller's \
         flag, or starts a session with a claim",
    );
    let entry = |signature: &str| {
        let at = bridge_source
            .find(signature)
            .unwrap_or_else(|| panic!("the bridge no longer declares `{signature}`"));
        squash(&enclosing_fn(&bridge_source, at))
    };
    assert!(
        !entry("async fn start_session_as(").contains("foreground")
            && !entry("async fn start_session_as(").contains("Claim")
            && !entry("pub async fn start_session(").contains("Claim")
            && !entry("pub async fn start_session_into_burst(").contains("Claim"),
        "a session start carries a claim again: it is read seconds before the start acts \
         on it, and a pause in between never reaches the core",
    );
    // A start's `foreground` flag chooses the token the new session is held
    // to, and nothing else: the session is told it is not in front before it
    // is installed, and only a claim puts it there.
    for (signature, whole) in [
        (
            "pub async fn start_session(",
            "pubasyncfnstart_session(&self,groups:Vec<FfiGroupSpec>,inbox_relays:Vec<String>,\
             foreground:bool,background:Option<BackgroundSendsFfi>,)->Result<(),String>{\
             lettoken=sends_token(foreground,background)\
             .unwrap_or_else(||sends_latch().epoch());\
             self.start_session_as(groups,inbox_relays,token,None).await}",
        ),
        (
            "pub async fn start_session_into_burst(",
            "pubasyncfnstart_session_into_burst(&self,groups:Vec<FfiGroupSpec>,\
             inbox_relays:Vec<String>,budget_ms:u64,sends_permitted:bool,sends_epoch:u64,)\
             ->Result<(),String>{lettoken=ifsends_permitted{sends_epoch}else{NO_SENDS};\
             self.start_session_as(groups,inbox_relays,token,Some(budget_ms)).await}",
        ),
        (
            "fn session_to_pause(",
            "fnsession_to_pause(foreground:bool,background:Option<BackgroundSendsFfi>,)\
             ->Result<Option<Arc<LiveSyncCore>>,String>{letcore=live_session_core()?;\
             iflet(Some(core),Some(epoch))=(&core,sends_token(foreground,background)){\
             core.leave_front(epoch);}Ok(core)}",
        ),
        (
            "pub async fn pause_subscriptions(",
            "pubasyncfnpause_subscriptions(&self,foreground:bool,\
             background:Option<BackgroundSendsFfi>,)->Result<(),String>{\
             letSome(core)=session_to_pause(foreground,background)?else{\
             returnErr(\"noactivelive-syncsession\".to_string());};\
             core.pause_subscriptions().await.map_err(|e|e.to_string())}",
        ),
        (
            "pub async fn settle_before_pause(",
            "pubasyncfnsettle_before_pause(&self,foreground:bool,\
             background:Option<BackgroundSendsFfi>,)->Result<(),String>{\
             letSome(core)=session_to_pause(foreground,background)?else{\
             returnErr(\"noactivelive-syncsession\".to_string());};\
             core.settle_before_pause().await;Ok(())}",
        ),
        (
            "pub fn leave_front(&self)",
            "pubfnleave_front(&self){letsession=SESSION.read()\
             .unwrap_or_else(std::sync::PoisonError::into_inner);\
             ifletSome(core)=session.as_ref(){core.leave_front(NO_SENDS);}}",
        ),
    ] {
        assert_eq!(
            entry(signature),
            squash(whole),
            "`{signature}` holds its session to something other than its caller's token",
        );
    }
    let started = entry("async fn start_session_as(");
    assert!(
        started
            .find("core.leave_front(token);")
            .zip(started.find("*guard=Some(Arc::clone(&core));"))
            .is_some_and(|(held, installed)| held < installed)
            && bridge.matches("core.leave_front(").count() == 3
            && bridge.matches("session_to_pause(").count() == 3,
        "a session is installed before it is held to its caller's token, or is held to \
         one somewhere new",
    );
    // Each of the four, WHOLE: the flag is the entry's own parameter, handed
    // on once and never assigned on the way.
    for (signature, whole) in [
        (
            "pub async fn reconnect_after_network_change(&self, foreground: bool)",
            "pubasyncfnreconnect_after_network_change(&self,foreground:bool)->Result<(),String>{\
             letcore=SESSION.read().map_err(|_|\"sessionlockpoisoned\".to_string())?\
             .as_ref().map(Arc::clone);matchcore{Some(core)=>core\
             .reconnect_after_network_change(foreground_claim(foreground)).await\
             .map_err(|e|e.to_string()),None=>Err(\"noactivelive-syncsession\"\
             .to_string()),}}",
        ),
        (
            "pub async fn resume_after_background(&self, foreground: bool)",
            "pubasyncfnresume_after_background(&self,foreground:bool)->Result<(),String>{\
             letcore=SESSION.read().map_err(|_|\"sessionlockpoisoned\".to_string())?\
             .as_ref().map(Arc::clone);matchcore{Some(core)=>core\
             .resume_after_background(foreground_claim(foreground)).await\
             .map_err(|e|e.to_string()),None=>Err(\"noactivelive-syncsession\"\
             .to_string()),}}",
        ),
        (
            "pub async fn claim_foreground(&self, foreground: bool)",
            "pubasyncfnclaim_foreground(&self,foreground:bool)->Result<(),String>{\
             letSome(core)=live_session_core()?else{returnErr(\"noactivelive-syncsession\"\
             .to_string());};core.claim_foreground(foreground_claim(foreground)).await;\
             Ok(())}",
        ),
        (
            "pub async fn maintain_subscription_health(",
            "pubasyncfnmaintain_subscription_health(foreground:bool,)->\
             Result<SubscriptionHealthOutcomeFfi,String>{letSome(core)=live_session_core()?\
             else{returnOk(haven_core::relay::live_sync::SubscriptionHealthOutcome::\
             engine_off().into());};letoutcome=core\
             .maintain_subscription_health(foreground_claim(foreground)).await\
             .map_err(|e|e.to_string())?;Ok(outcome.into())}",
        ),
    ] {
        assert_eq!(
            entry(signature),
            squash(whole),
            "`{signature}` is no longer exactly its caller's `foreground` flag handed to \
             the core once",
        );
    }
}

/// Everything `relay/fanout.rs` declares that code outside it can reach, in
/// the order it declares it: a wrapper added there — a function that takes a
/// hold of its own and resumes what is stored, say — is named by no import
/// and by no banned word anywhere else, and shows here.
#[allow(clippy::too_many_lines)]
fn the_drivers_public_surface_is_pinned() {
    let driver = production("haven-core/src/relay/fanout.rs");
    let mut surface: Vec<String> = Vec::new();
    for line in driver.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("pub") else {
            if line.starts_with("impl") {
                surface.push(line.trim_end_matches('{').trim().to_owned());
            }
            continue;
        };
        // `(crate)`, `(super)`, or nothing: a wider door is a change here too.
        let (seen_by, rest) = rest.split_at(rest.find(' ').unwrap_or(rest.len()));
        // A field is not an item: only what declares one is kept.
        let words: Vec<&str> = rest
            .split_whitespace()
            .skip_while(|word| matches!(*word, "async" | "unsafe"))
            .collect();
        let item = match words.as_slice() {
            ["const", "fn", name, ..] => Some(("fn", name)),
            [kind @ ("fn" | "struct" | "enum" | "trait" | "const" | "static" | "type" | "mod"
            | "use"), name, ..] => Some((*kind, name)),
            _ => None,
        };
        if let Some((kind, name)) = item {
            let name: String = name
                .chars()
                .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | ':'))
                .collect();
            surface.push(format!("{kind}{seen_by} {}", name.trim_end_matches(':')));
        }
    }
    assert_eq!(
        surface,
        [
            "use crate::relay::runtime_transport::DriveMode",
            "trait ModeSource",
            "impl ModeSource for DriveMode",
            "struct InFlight",
            "impl InFlight",
            "fn(crate) count",
            "fn(crate) now",
            "fn(crate) drained",
            "struct Counted",
            "impl Drop for Counted<'_>",
            // Clocks and budgets: no drive of their own.
            "trait FanoutClock",
            "struct WallClock",
            "impl FanoutClock for WallClock",
            "struct BurstEnd",
            "impl BurstEnd",
            "fn(crate) after",
            "fn(crate) on",
            "const LOCATION_SEND_MS",
            "const FOLD_BUDGET_MS",
            "const ROW_BUDGET_MS",
            "const RESUME_BUDGET_MS",
            "const BUSY_RETRY_MS",
            "const LEAVE_BOUND_MS",
            "enum SendHeld",
            "enum RecoveryCause",
            "struct RecoveryFacts",
            "fn worst_recovery",
            "enum EvolutionStatus",
            "impl From<Made> for EvolutionStatus",
            "struct EvolutionOutcome",
            "impl std::fmt::Debug for EvolutionOutcome",
            "struct CreateOutcome",
            "enum WelcomeState",
            "enum LeaveStatus",
            "struct LeaveOutcome",
            "enum LocationPublish",
            "enum LocationSeal",
            "impl std::fmt::Debug for LocationSeal",
            "struct SealOutcome",
            "impl std::fmt::Debug for SealOutcome",
            "struct ResumeOutcome",
            "enum ReinviteResult",
            "struct Reinvite",
            "type RecordRelays",
            "type MemberFound",
            "trait ReinviteLookup",
            "const ROUTE_LOOKUPS_PER_CALL",
            "trait InboxLookup",
            "struct PollOutcome",
            "struct RowsUnread",
            "trait CircleRows",
            "struct RoutingClaim",
            "impl Drop for LeaveRoute<'_>",
            "fn(crate) reroute",
            "fn(crate) reroute_named",
            "fn(crate) route_at_open",
            "impl Pass",
            "struct Publishing",
            "fn welcome_states",
            "impl Publishing<'_>",
            // One circle's advance, in the full hold its caller took.
            "fn(crate) settle",
            "fn send_held",
            "fn circle_recovery",
            "fn remove_members",
            "fn add_members",
            "fn update_relays",
            "fn admin_handoff",
            "fn self_demote",
            "fn hand_over_and_leave",
            "fn create_circle",
            "fn leave",
            "fn resume_leave",
            "fn(crate) over",
            "fn(crate) end_here",
            "fn(crate) leave_unsent",
            "fn resume",
            "fn withdraw_unwanted_welcomes",
            "fn(crate) may_run_maintenance",
            "fn route_welcomes",
            "fn reinvite",
            "fn ingest_for_poll",
            "fn(crate) poll_one",
            "fn seal_location",
            "fn(crate) admin_policy_payload_for_test",
            "fn(crate) queue_admin_policy_intent_for_test",
            "fn(crate) queued_admin_policy_payloads_for_test",
        ],
        "what `relay/fanout.rs` declares for the rest of the crate has changed: a new way \
         to a drive is added here before anything can call it",
    );
}

/// Every hold is taken in a mode somebody named. The full mode is written out
/// where it is chosen, the bridge chooses it from its caller's one flag, and
/// nothing hands a mode on under another name — no `Default`, no new source of
/// one — but the hold's own gate (`HoldGate`), which carries a named mode or a
/// background caller's token, and whose two sources, and every place that
/// spells one, are listed here.
#[allow(clippy::too_many_lines)]
fn every_driver_is_given_its_mode_by_name() {
    assert_callers(
        "DriveMode::Full",
        &[
            // Chosen: from the caller's flag, for the foreground's own sweep,
            // for a full hold, and by the lifecycle.
            "haven/rust_builder/src/api.rs: drive_mode",
            "haven/rust_builder/src/api.rs: ingest_driven",
            "nostr/mls/host.rs: drive_with",
            // Compared: whether the hold may begin a change.
            "circle/manager.rs: seal_location_driven",
            "nostr/mls/host.rs: is_full",
            "relay/catchup.rs: run_catchup_in_foreground",
            "relay/catchup.rs: drive_circles",
            "relay/catchup.rs: drive_circles",
            "relay/fanout.rs: reroute",
            "relay/fanout.rs: send_held",
            "relay/fanout.rs: held_before_seal",
            "relay/fanout.rs: may_change",
            "relay/fanout.rs: hand_over_and_leave",
            "relay/fanout.rs: create_circle",
            "relay/fanout.rs: leave",
            "relay/fanout.rs: resume_leave",
            "relay/fanout.rs: ask_to_leave",
            "relay/fanout.rs: resume",
            "relay/fanout.rs: advance_due",
            "relay/live_sync/drive.rs: receives",
            "relay/live_sync/drive.rs: drives",
            "relay/live_sync/drive.rs: mode",
            "relay/live_sync/drive.rs: mode",
            "relay/live_sync/processor.rs: process_group_event",
            "relay/live_sync/processor.rs: hold",
            "relay/live_sync/processor.rs: hold",
            "relay/live_sync/processor.rs: drive_due",
            "relay/live_sync/processor.rs: drive_due",
            "relay/live_sync/processor.rs: drive_due",
            "relay/live_sync/processor.rs: drive_burst_open",
            "relay/live_sync/processor.rs: burst_maintenance",
            "relay/retick.rs: next_receive_retick",
            "relay/runtime_transport.rs: set",
            "relay/runtime_transport.rs: mode",
            "relay/runtime_transport.rs: mode",
            "relay/runtime_transport.rs: open_for_pass",
            "relay/runtime_transport.rs: key_packages_may_publish",
            "relay/runtime_transport.rs: is_leave_commit",
            "relay/runtime_transport.rs: barred",
            "relay/runtime_transport.rs: refusal_at",
        ],
        "the full mode is named somewhere new: it is for a caller whose claim that the app \
         is `resumed` stands",
    );
    // A hold's gate carries a mode somebody named, or a background caller's
    // token: it is made from one of the two and from nothing else, and only a
    // named full mode reads as full.
    let host = production("haven-core/src/nostr/mls/host.rs");
    for (signature, body) in [
        (
            "pub const fn is_full(self) -> bool",
            "{ matches!(self, Self::Mode(DriveMode::Full)) }",
        ),
        (
            "impl From<DriveMode> for HoldGate",
            "{ fn from(mode: DriveMode) -> Self { Self::Mode(mode) } }",
        ),
        (
            "impl From<BackgroundSends> for HoldGate",
            "{ fn from(sends: BackgroundSends) -> Self { Self::Background(sends) } }",
        ),
    ] {
        assert_body(
            &host,
            signature,
            body,
            "a hold's gate is made from something other than a named mode or a caller's token",
        );
    }
    for (token, called) in [
        (
            "HoldGate::Mode(",
            &[
                "haven/rust_builder/src/api.rs: ingest_driven",
                "nostr/mls/host.rs: try_receive",
                "nostr/mls/host.rs: hold",
                "relay/live_sync/processor.rs: finishing",
                "relay/live_sync/processor.rs: hold",
            ] as &[&str],
        ),
        (
            "HoldGate::Background(",
            &[
                "nostr/mls/host.rs: drive_background_with",
                "nostr/mls/host.rs: hold",
            ],
        ),
        ("for HoldGate", &["nostr/mls/host.rs", "nostr/mls/host.rs"]),
        // Read: whether an ingest may observe what it took in as a full hold.
        (
            ".is_full()",
            &[
                "relay/catchup.rs: ingest_judged",
                "relay/fanout.rs: poll_one",
            ],
        ),
    ] {
        assert_callers(
            token,
            called,
            "a hold's gate is made, or read, somewhere new",
        );
    }
    let bridge = production("haven/rust_builder/src/api.rs");
    // A poll's hold is full only in front of the user; away from it the hold
    // only receives, under the token its caller was given.
    assert!(
        squash(fn_body(&bridge, "pub async fn ingest_driven(").expect("ingest_driven")).contains(
            "letgate=sends_token(foreground,background)\
             .map_or(HoldGate::Mode(DriveMode::Full),|epoch|{\
             BackgroundSends::receive_only(epoch).into()});\
             letingested=circle.inner.ingest_polled(gate,&event);"
        ),
        "a poll's hold is full for a caller that did not say the app is in front",
    );
    assert_body(
        &bridge,
        "const fn drive_mode(foreground: bool) -> DriveMode",
        "{ if foreground { DriveMode::Full } else { DriveMode::FinishOnly } }",
        "the bridge's mode is something other than its caller's word",
    );
    // The bridge's own spelling of a mode is that function's, handed the
    // entry's own parameter each time.
    let flat = squash(&bridge);
    assert_eq!(
        (
            flat.matches("drive_mode(").count(),
            flat.matches("drive_mode(foreground)").count(),
            flat.matches("DriveMode::").count(),
            flat.matches("DriveHold::Foreground").count(),
            flat.matches("ifforeground{DriveHold::Foreground}else{DriveHold::Background(")
                .count(),
            // Made once and matched twice, each on `drive_hold`'s answer for
            // the entry's own two parameters; the token likewise.
            flat.matches("drive_hold(").count(),
            flat.matches("drive_hold(foreground,background)").count(),
            flat.matches("HoldGate::").count(),
            flat.matches("sends_token(").count(),
            flat.matches("sends_token(foreground,background)").count(),
        ),
        (3, 2, 3, 3, 1, 4, 3, 1, 5, 4),
        "the bridge takes a mode from something other than its caller's word",
    );
    // Who answers for a mode that can change under a pass: the live plane's
    // leash, and the plain mode itself.
    let mut sources = Vec::new();
    for (name, source) in shipped_sources() {
        let text = squash(source);
        assert!(
            !text.contains("DefaultforDriveMode")
                && !text.contains("DefaultforPublishing")
                && !text.contains("DefaultforHoldGate"),
            "{name} gives a hold a mode nobody named",
        );
        for (at, _) in text.match_indices("ModeSourcefor") {
            let on: String = text[at..].chars().take_while(|c| *c != '{').collect();
            sources.push(format!("{name}: {on}"));
        }
    }
    assert_eq!(
        sources,
        [
            "haven-core/src/relay/fanout.rs: ModeSourceforDriveMode",
            "haven-core/src/relay/live_sync/drive.rs: ModeSourceforLeash<'_>",
        ],
        "something new can answer for a hold's mode",
    );
    // What drives over a hold is built in one place, over the manager's own
    // session and receive state; the recovery read builds one to ask, never to
    // drive, and the test build's settling ingest builds one over the same
    // manager for its one poll, which can only finish.
    assert_callers(
        "Publishing {",
        &[
            "circle/manager.rs: circle_recovery",
            "circle/manager.rs: publishing",
            "test_seams/mod.rs: ingest_and_settle_for_test",
        ],
        "a driver is built somewhere new",
    );
    assert!(
        squash(
            fn_body(
                &production("haven-core/src/test_seams/mod.rs"),
                "pub async fn ingest_and_settle_for_test(",
            )
            .expect("the settling ingest"),
        )
        .contains(
            "Publishing{host:self.host(),state:self.receive_state(),circles:self,}\
             .poll_one(DriveMode::FinishOnly,&event,step).await?;"
        ),
        "the settling ingest drives over another manager's state, or in a mode that can \
         begin a change",
    );
    let recovery = squash(
        fn_body(
            &production("haven-core/src/circle/manager.rs"),
            "pub async fn circle_recovery(",
        )
        .expect("the recovery read"),
    );
    for drives in [".resume(", ".advance(", ".run_maintenance(", ".drive()"] {
        assert!(
            !recovery.contains(drives),
            "the recovery read reaches `{drives}`: it is a read",
        );
    }
}

/// Every product caller of an entry that makes the engine record a send, by
/// file and function.
///
/// A record nothing drives is the hazard: its change is restored as pending
/// at every open, its circle's sends wait and its inbound traffic is held
/// unread. So an entry that can record one may be called only from a path
/// that also drives what is stored — the send-side entries over a full hold,
/// the sweep, the live plane — and a new caller shows here before it ships.
/// Each takes the hold it records in, so what is listed is who asks, and
/// `assert_every_hold_of_the_session_is_named` lists who may hold.
#[test]
#[allow(clippy::too_many_lines)]
fn every_caller_of_a_staging_entry_is_a_path_that_drives() {
    let why = "an entry that records a send has a caller this gate does not name: a record \
               nothing drives holds its circle's sends and its inbound traffic";
    for (entry, from) in [
        // A change asked for.
        (
            ".send_host_change(",
            &["nostr/mls/changes.rs: ask", "relay/fanout.rs: ask_to_leave"] as &[&str],
        ),
        ("prepare_create_group(", &["relay/fanout.rs: create_circle"]),
        (".publish_prepared(", &["relay/fanout.rs: create_circle"]),
        (
            ".schedule_manual_self_update(",
            &["circle/manager.rs: repair_epoch_rotation"],
        ),
        // What an advance makes: a departed member's eviction, a change the
        // engine queued, and every stored send that is due.
        (
            ".advance(",
            &[
                "nostr/mls/receive.rs: advance_once",
                "relay/catchup.rs: drain_convergence",
                "relay/catchup.rs: drive_circles",
                "relay/fanout.rs: advance",
                "relay/fanout.rs: settle",
                "relay/fanout.rs: make_as",
                "relay/fanout.rs: advance_leave",
                "relay/fanout.rs: resume",
                "relay/fanout.rs: reissue",
                "relay/fanout.rs: poll_one",
                "relay/fanout.rs: seal_location",
                "relay/live_sync/processor.rs: drain_convergence",
                "relay/live_sync/processor.rs: drive_circles",
            ],
        ),
        (".settle(", &["circle/manager.rs: repair_epoch_rotation"]),
        // What maintenance makes: the self-update a joiner owes, a key
        // package's replacement.
        (
            ".run_maintenance(",
            &[
                "circle/manager.rs: maintain_key_package",
                "relay/catchup.rs: drive_circles",
                "relay/live_sync/processor.rs: drive_due",
                "relay/live_sync/processor.rs: burst_maintenance",
            ],
        ),
        (".run_due_maintenance(", &["relay/fanout.rs: resume"]),
        (
            ".run_due_maintenance_holding(",
            &[
                // The runtime's own call, under the hold's.
                "nostr/mls/host.rs: run_due_maintenance_holding",
                "nostr/mls/maintenance.rs: run_spaced",
            ],
        ),
        // A location's record, which its own send ends.
        (".sealing(", &["nostr/mls/changes.rs: send_location_read"]),
        (
            "send_location_read(",
            &[
                "nostr/mls/changes.rs: send_location",
                "relay/fanout.rs: seal_location",
            ],
        ),
    ] {
        assert_callers(entry, from, why);
    }
    // What Repair's advance records is sent in its own full hold, and what a
    // relay is still owed after it is the live session's drive to send.
    let circle = production("haven-core/src/circle/manager.rs");
    assert!(
        squash(fn_body(&circle, "pub async fn repair_epoch_rotation(").expect("Repair")).contains(
            "letmutd=self.full_hold().await?;ifd.retry_parked_pass(group){\
             letreplayed=self.publishing().settle(&mutd,group).await;drop(d);\
             self.wake_for_what_is_owed();"
        ),
        "Repair advances a circle outside its full hold, or leaves what that recorded to \
         nobody",
    );
    // An entry taken as a value, or called by its path (`Type::entry(…)`), is
    // a call the lists above cannot follow.
    for (name, source) in shipped_sources() {
        let text = squash(source);
        for entry in [
            "send_host_change",
            "publish_prepared",
            "schedule_manual_self_update",
            "advance",
            "run_maintenance",
            "run_due_maintenance",
            "run_due_maintenance_holding",
            "sealing",
            "drive",
            "drive_with",
            "drive_background",
            "drive_background_with",
            "receive",
            "receive_with",
        ] {
            for path in ["Drive::", "Receive::", "SessionHost::", "ReceiveState::"] {
                assert!(
                    !text.contains(&format!("{path}{entry}")),
                    "{name} names `{path}{entry}` by its path: its caller cannot be pinned",
                );
            }
        }
    }
    // The sends under the two guards: a receive hold's own is a location's
    // alone, and everything else is the drive's.
    let host = production("haven-core/src/nostr/mls/host.rs");
    let admits = squash(fn_body(&host, "fn admits(").expect("Drive::admits"));
    assert!(
        admits.starts_with(
            "{ifmatches!(intent,SendIntent::AppMessage{..}){returnErr(NotMade::Location);}"
        ) && admits.contains(
            "Ok(None)=>Ok(()),Ok(Some(unsent))ifasks_again(intent,&unsent.members)=>Ok(()),\
             _=>Err(NotMade::RemovalUnsent),"
        ) && squash(fn_body(&host, "pub async fn send_host_change(").expect("send_host_change"))
            .contains("self.admits(&intent)"),
        "a location is sent as a change, or a change is asked for over a removal left unsent",
    );
}

/// The sweep and the live plane record what they make and send none of it
/// beside the runtime, so one commit or proposal never leaves the device
/// twice over.
///
/// Neither plane holds anything that could publish: the sweep's relay client
/// only fetches, and the live plane's driver is the circle manager's session,
/// whose transport is the one way out. By behaviour, in `catchup_sweep_e2e`
/// and `live_plane_drive_e2e`; the publish client refuses an event the runtime
/// owns first, in `relay::manager`'s own
/// `every_method_that_publishes_a_callers_event_refuses_a_fanout_owned_one_first`.
#[test]
fn a_commit_or_proposal_a_sweep_records_is_sent_by_the_driver_alone() {
    // Everything that publishes an event of its caller's, wherever it is.
    assert_callers(
        ".publish_event(",
        &["haven/rust_builder/src/api.rs: publish_event"],
        "a plane publishes an event itself",
    );
    assert_callers(
        ".publish_event_background(",
        &[],
        "a plane publishes an event itself",
    );
    let planes = shipped_sources().iter().filter(|(name, _)| {
        name.contains("/relay/live_sync/")
            || [
                "relay/catchup.rs",
                "relay/retick.rs",
                "relay/negentropy.rs",
                "relay/fanout.rs",
            ]
            .iter()
            .any(|plane| name.ends_with(plane))
    });
    let mut read = 0;
    for (name, source) in planes {
        read += 1;
        for sender in [
            "publish_event",
            "offer_event_to(",
            "offer_profile_event(",
            "publish_profile_event(",
            "write_event(",
            ".send_event",
            ".send_msg",
            "ClientMessage::event(",
            ".confirm_published(",
            ".publish_failed(",
        ] {
            assert!(
                !source.contains(sender),
                "{name} reaches `{sender}`: what a plane records is the runtime's alone \
                 to send",
            );
        }
    }
    assert!(read > 8, "the planes this gate reads have moved");

    // One transport, over the publish client of the session's own manager.
    assert_callers(
        "runtime_transport(",
        &["nostr/mls/open.rs: open_host"],
        "a second transport is built",
    );
    assert_callers(
        ".publish_client()",
        &["circle/manager.rs: new"],
        "the publish client is handed out somewhere new",
    );
    // The live plane's driver is that manager's session, and the pool it
    // closes for a gap is the one that session sends on.
    let session = production("haven-core/src/relay/live_sync/session.rs");
    assert_body(
        &session,
        "pub fn new_local(",
        "{ let drive_pool = circle.drive_pool(); let driver = LiveDriver::of(&circle);
            Self::assemble(circle, driver, Some(drive_pool)) }",
        "the live plane drives over something other than its circle manager's session",
    );
}

/// The send pool is closed with ONE `disconnect`, which stops a relay's
/// connection task reliably only when that task has no retry schedule.
fn assert_one_disconnect_closes_the_drive_pool(session: &str) {
    let relays = production("haven-core/src/relay/manager.rs");
    assert_body(
        session,
        "async fn close_drive_pool(",
        "{ if self.drive_pool.is_some() {
            self.circle.host().send_pool().close_when_idle(CloseUntil::Reopened).await; } }",
        "a pause closes the pool the session's sends ride past its own count",
    );
    assert_callers(
        "close_pool(",
        &[
            "relay/manager.rs: shutdown",
            "relay/send_pool.rs: close_if_owed",
        ],
        "a send pool is closed from somewhere new",
    );
    assert_body(
        &relays,
        "async fn close_pool(",
        "{ client.disconnect().await; let _ = client.remove_all_relays().force().await; }",
        "closing the pool is one `disconnect`, then drops every relay: a relay object a \
         `disconnect` found without a connection task ends its next dial",
    );
    assert!(
        fn_body(&relays, "fn publish_relay_options")
            .expect("manager.rs must define publish_relay_options")
            .contains(".reconnect(false)"),
        "a publish relay must be registered with reconnection off: the pool is closed with \
         one `disconnect`, which leaves a reconnecting relay's task armed on the crate's \
         retry schedule, so it would re-open a socket inside a background gap",
    );
}

/// A change of a group the user asked for that cannot be made now is queued,
/// and never unsaid (Security Rule 13, invariant 3). The engine keeps the
/// queue, a later full hold makes it, and no plane drops it without telling
/// its circle.
///
/// Pinned: a change is asked for only over a hold that may begin one, by the
/// one road that keeps what it was asked before it asks; what the engine
/// answers crosses to the app as a typed outcome that has a `Queued`; a full
/// hold's resume counts a circle with a queue as due, and the live plane's
/// drive starts from every live circle but those the user left; and each
/// deletion from the queue comes after the note that tells it. That the drive
/// then advances each of them is `live_sync::processor`'s
/// `a_drive_begins_no_circle_once_its_lifecycle_has_ended_or_its_deadline_has_come`.
#[test]
#[allow(clippy::too_many_lines)]
fn no_product_path_leaves_a_group_change_queued() {
    // A change's one road: the send-side entries, each through `make`.
    for (call, from) in [
        (
            ".make(",
            &[
                "relay/fanout.rs: remove_members",
                "relay/fanout.rs: add_members",
                "relay/fanout.rs: update_relays",
                "relay/fanout.rs: admin_handoff",
                "relay/fanout.rs: self_demote",
            ] as &[&str],
        ),
        (
            "make_as(",
            &["relay/fanout.rs: make", "relay/fanout.rs: hand_over"],
        ),
        (" change(d, ", &["relay/fanout.rs: make_as"]),
        (
            ".may_change(",
            &[
                "relay/fanout.rs: make_as",
                "relay/fanout.rs: hand_over_and_leave",
            ],
        ),
        (
            ".remove_members(",
            &["circle/manager.rs: remove_members_driven"],
        ),
        (".add_members(", &["circle/manager.rs: add_with"]),
        (
            ".update_relays(",
            &["circle/manager.rs: update_circle_relays_driven"],
        ),
        (
            ".admin_handoff(",
            &["circle/manager.rs: admin_handoff_driven"],
        ),
        (".self_demote(", &["circle/manager.rs: self_demote_driven"]),
        (".create_circle(", &["circle/manager.rs: create_with"]),
    ] {
        assert_callers(
            call,
            from,
            "a change of a group is asked for on a road whose answer this gate does not \
             follow to the app",
        );
    }
    // Who builds an intent that can change a group.
    for (intent, from) in [
        ("SendIntent::Invite {", vec!["relay/fanout.rs: add_members"]),
        (
            "SendIntent::UpdateAppComponents {",
            vec![
                "relay/fanout.rs: admin_change",
                "relay/fanout.rs: update_relays",
            ],
        ),
        (
            "SendIntent::RemoveMembers {",
            vec![
                "nostr/mls/host.rs: removals_to_ask",
                "relay/fanout.rs: remove_members",
            ],
        ),
        ("SendIntent::Leave {", vec!["relay/fanout.rs: ask_to_leave"]),
        (
            "SendIntent::StepDownAndLeave {",
            vec!["relay/fanout.rs: ask_to_leave"],
        ),
        ("SendIntent::UpdateGroupData {", vec![]),
        ("SendIntent::Disband {", vec![]),
        ("SendIntent::EnableDisbanding {", vec![]),
    ] {
        assert_eq!(
            built(intent),
            from.iter()
                .map(|site| format!("haven-core/src/{site}"))
                .collect::<Vec<_>>(),
            "`{intent} …}}` is built somewhere new",
        );
    }
    let fanout = production("haven-core/src/relay/fanout.rs");
    let refused = "ifself.host.gate().mode()!=Some(DriveMode::Full)\
                   {returnErr(CircleError::ForegroundOnly);}";
    assert!(
        squash(fn_body(&fanout, "fn may_change(").expect("may_change"))
            .starts_with(&format!("{{{refused}")),
        "a change is asked for over a hold that may not begin one",
    );
    let made = squash(fn_body(&fanout, "async fn make_as(").expect("make_as"));
    assert!(
        made.find("self.may_change(d,group,for_leave)?;")
            .zip(made.find("change(d,self.host,intent).await"))
            .is_some_and(|(asked, made)| asked < made)
            && made.contains("status:made.into(),"),
        "a change is made before it is asked whether it may be, or its outcome is dropped",
    );
    for signature in ["async fn ask_to_leave(", "pub async fn create_circle("] {
        let body = squash(fn_body(&fanout, signature).unwrap_or_else(|| panic!("{signature}")));
        let call = [".send_host_change(", ".prepare_create_group("]
            .iter()
            .find_map(|call| body.find(call))
            .expect("the engine call");
        assert!(
            body.find(refused).is_some_and(|asked| asked < call),
            "`{signature}` asks the engine over a hold that may not begin a change",
        );
    }

    // What was asked is kept before the engine is asked, or it is not asked.
    let changes = production("haven-core/src/nostr/mls/changes.rs");
    let ask = squash(fn_body(&changes, "pub(super) async fn ask(").expect("ask"));
    let kept = ask
        .find(
            "letkept=notes.set_removes_nobody(&group,removes.is_empty())\
             &&notes.keep_asked_change(&group,&unstaged(),&removes);\
             if!kept{notes.forget_asked_change(&group,&unstaged());\
             returnErr(ChangeError::Unkept);}",
        )
        .expect("what a change asks is kept, or the change is not asked for");
    assert!(
        ask.find("d.send_host_change(")
            .is_some_and(|sent| kept < sent),
        "the engine is asked for a change before what it asks is kept",
    );

    // The answer crosses typed, `Queued` among the arms.
    assert!(
        squash(&fanout).contains(
            "implFrom<Made>forEvolutionStatus{fnfrom(made:Made)->Self{matchmade{\
             Made::Confirmed=>Self::Confirmed,Made::RolledBack=>Self::RolledBack,\
             Made::Unresolved=>Self::Unresolved,Made::Queued=>Self::Queued,\
             Made::AlreadySo=>Self::AlreadySo,}}}"
        ),
        "a queued change is answered as something else",
    );
    let bridge = production("haven/rust_builder/src/api.rs");
    let flat = squash(&bridge);
    assert!(
        flat.contains("S::Queued=>Self::Queued,"),
        "the bridge does not tell the app a change is queued",
    );
    // The bridge asks for each change once, through the entry its caller's
    // word opens.
    for (entry, core) in [
        ("create_circle_driven", "create_circle_driven("),
        ("add_members_driven", "add_members_driven("),
        ("remove_members_driven", "remove_members_driven("),
        (
            "update_circle_relays_driven",
            "update_circle_relays_driven(",
        ),
        ("admin_handoff_driven", "admin_handoff_driven("),
        ("self_demote_driven", "self_demote_driven("),
        ("repair_rotation_driven", "repair_epoch_rotation("),
    ] {
        let body = squash(
            fn_body(&bridge, &format!("pub async fn {entry}("))
                .unwrap_or_else(|| panic!("the bridge declares {entry}")),
        );
        assert!(
            body.matches("in_front(foreground,").count() == 1
                && body.matches(&format!(".{core}")).count() == 1,
            "`{entry}` asks for a change its caller did not make from the foreground, or \
             asks twice",
        );
        assert_eq!(
            flat.matches(&format!(".{core}")).count(),
            1,
            "`{core}…)` is reached beside its one `*_driven` entry",
        );
    }
    assert_body(
        &bridge,
        "async fn in_front<T>(",
        "{ if foreground { change.await } else { Err(CoreCircleError::ForegroundOnly) } }",
        "a change is made for a caller that is not in the foreground",
    );

    // The queue is made by the next full hold: a resume counts a circle that
    // has one as due, and the live plane's drive starts from every circle but
    // those the user left.
    assert!(
        squash(fn_body(&fanout, "pub async fn resume(").expect("resume")).contains(
            "letdue=was_owed||parked||self.advance_due(d,group);\
             owed.retain(|other|other!=group);if!due{continue;}"
        ),
        "a full resume passes over a circle whose change is queued",
    );
    assert_body(
        &fanout,
        "fn advance_due(",
        "{ Self::retry_after_ms(d, group) == Some(0)
            || d.local(Some(group), |rt| rt.leave_redrive_owed(group)).unwrap_or(false)
            || (self.host.gate().mode() == Some(DriveMode::Full)
                && d.local(Some(group), |rt| rt.has_queued_outbound_intents(group))
                    .unwrap_or(false)) }",
        "a full resume does not count a circle whose change is queued as due",
    );
    let live = production("haven-core/src/relay/live_sync/processor.rs");
    let drive = squash(fn_body(&live, "async fn drive_circles(").expect("drive_circles"));
    assert!(
        drive.contains("letgroups=rx.driven_group_ids().unwrap_or_default();")
            && drive.contains("forgroupingroups{"),
        "the live plane's drive passes over a circle whose change may be queued",
    );
    assert_body(
        &production("haven-core/src/nostr/mls/host.rs"),
        "fn driven_group_ids(",
        "{ let left = self.host.notes.left_groups()?;
            let mut live = self.live_group_ids().ok()?;
            live.retain(|group| !left.contains(group));
            Some(live) }",
        "a drive passes over a circle the user did not leave",
    );

    // Nothing leaves the queue untold.
    assert_callers(
        "delete_queued_outbound_intent(",
        &[
            // Input no session could ever settle, retired with its circle.
            "circle/manager.rs: retire_unresolvable_inputs",
            // A location's, which is no change of a group.
            "nostr/mls/changes.rs: sweep_location_rows",
            "nostr/mls/changes.rs: drop_queued_changes",
            "nostr/mls/changes.rs: take_back_reissued",
            "nostr/mls/changes.rs: settle_refused_drains",
            // The self-update an abandoned removal is undone with.
            "nostr/mls/host.rs: abandon_staged_removal",
            // The leave a proposal for an epoch its circle has left was made
            // from: MDK keeps the request, and proposes it again.
            "nostr/mls/host.rs: retire_stale_proposals",
        ],
        "a queued change is deleted somewhere new",
    );
    // That retirement takes a standalone proposal of this circle's alone, made
    // for an epoch earlier than the one the circle has settled at: never a
    // commit's record, a location's, or anything while a commit is pending.
    // The intent goes first, and a record whose intent could not go is kept.
    let host = production("haven-core/src/nostr/mls/host.rs");
    assert_body(
        &host,
        "fn retire_stale_proposals(",
        "{ if !matches!(self.rt.epoch_state(group), Some(EpochState::Stable { .. })) { return; }
            let store = &self.host.store;
            let retire = |row: &OutboundFanout, live: EpochId| -> StorageResult<()> {
                if row.mls_state() != FanoutMlsState::NotApplicable
                    || row.application_message().is_some() { return Ok(()); }
                match self.host.stored_proposal(row.message_id())? {
                    Some((of, made_for)) if of == *group && made_for < live => {}
                    _ => return Ok(()),
                }
                if let Some(intent) = row.queued_intent_id() {
                    match store.delete_queued_outbound_intent(intent) {
                        Ok(()) | Err(StorageError::NotFound) => {}
                        Err(error) => return Err(error),
                    }
                }
                store.delete_outbound_fanout(row.message_id())
            };
            let kept = store.get_group(group).and_then(|record| {
                let rows = store.list_outbound_fanouts_for_group(group)?;
                Ok(rows.iter().filter(|row| retire(row, record.epoch).is_err()).count())
            });
            if !matches!(kept, Ok(0)) {
                log::warn!(\"[Host] a proposal's record could not be read or deleted\");
            } }",
        "the retirement of a proposal's record takes something else, or at another time",
    );
    assert_callers(
        "retire_stale_proposals(",
        &["nostr/mls/host.rs: advance"],
        "a proposal's record is retired from somewhere new",
    );
    assert_callers(
        "stored_proposal(",
        &["nostr/mls/host.rs: retire_stale_proposals"],
        "a proposal is read in any state from somewhere new",
    );
    assert!(
        squash(fn_body(&host, "pub(super) async fn advance(").expect("advance")).contains(
            "returnErr(NotMade::RemovalUnsent);}self.retire_stale_proposals(group);\
             self.in_flight=true;letadvanced=Box::pin(self.rt\
             .advance_convergence_with_publication_progress_and_yield("
        ),
        "a proposal's record is retired elsewhere than just before the runtime's advance",
    );
    assert_body(
        &changes,
        "const fn changes_group(",
        "{ matches!(intent, SendIntent::Invite { .. } | SendIntent::RemoveMembers { .. }
            | SendIntent::UpdateAppComponents { .. } | SendIntent::UpdateGroupData { .. }
            | SendIntent::EnableDisbanding { .. } | SendIntent::Disband { .. }) }",
        "an intent that changes a group is no longer told when it is dropped",
    );
    let sweep = squash(fn_body(&changes, "pub(super) fn sweep_location_rows(").expect("sweep"));
    assert!(
        sweep.contains(
            "ifmatches!(queued.intent,SendIntent::AppMessage{..}){\
             store.delete_queued_outbound_intent(&queued.id)?;}"
        ) && sweep.matches("delete_queued_outbound_intent(").count() == 1,
        "every open drops a queued change with the queued locations",
    );
    let dropped =
        squash(fn_body(&changes, "pub(super) fn drop_queued_changes(").expect("the drop"));
    // A removal is said as one, and everybody it names is kept beside the
    // note — what holds the circle's sends away from the foreground while one
    // of them is still listed: both written before the change is deleted.
    assert!(
        dropped.contains(
            "letdropped=ifnamed.is_empty(){ChangeNote::QueuedChangeDropped}\
             else{ChangeNote::QueuedRemovalDropped};"
        ) && dropped
            .find(
                "lettold=(named.is_empty()||notes.keep_removal_targets(&group_id,named,epoch,\
                 asks_spent(queued.reissue_attempts),))&&notes.note(&group_id,dropped);\
                 if!told{returnErr(StorageError::Backend(UNNOTED.to_owned()));}",
            )
            .zip(dropped.find("store.delete_queued_outbound_intent("))
            .is_some_and(|(told, deleted)| told < deleted),
        "a queued change is dropped before its circle is told, a removal is not said as \
         one, or its circle can be sealed for with its targets still listed",
    );
    // That drop is the upgrade's alone: a change queued by this version stays.
    let open = production("haven-core/src/nostr/mls/open.rs");
    let steps = squash(fn_body(&open, "fn production() -> Self").expect("the open's passes"));
    let (every, once) = steps
        .split_once("once:vec![")
        .expect("the open's passes are its every-open ones, then the upgrade's");
    assert!(
        !every.contains("drop_queued_changes")
            && once.starts_with("Box::new(|cx|changes::drop_queued_changes(cx.store,cx.notes)),")
            && callers("drop_queued_changes(").len() == 1,
        "an ordinary open drops the changes the user queued",
    );
    let refused =
        squash(fn_body(&changes, "fn settle_refused_drains(").expect("settle_refused_drains"));
    assert!(
        refused.contains(
            "Hold::Held=>true,\
             Hold::NobodyListed=>notes.note(&group,ChangeNote::QueuedChangeDropped),\
             Hold::Unwritten=>false,},\
             _=>notes.note(&group,ChangeNote::QueuedChangeDropped),};\
             ifheld_or_told&&store.delete_queued_outbound_intent(&intent).is_ok()"
        ),
        "a queued change a relay refused is dropped untold",
    );
    let taken_back =
        squash(fn_body(&changes, "fn take_back_reissued(").expect("take_back_reissued"));
    let reissue =
        squash(fn_body(&changes, "fn stop_removal_reissue(").expect("stop_removal_reissue"));
    assert!(
        taken_back
            .find("ifhold(rx,host,group,&named)==Hold::Unwritten{returnfalse;}")
            .zip(taken_back.find("store.delete_queued_outbound_intent("))
            .is_some_and(|(held, deleted)| held < deleted)
            && reissue.starts_with("{if!take_back_reissued(rx,host,group){return;}")
            && reissue.contains("notes.note(group,ChangeNote::ChangeWithdrawn);"),
        "a removal the engine queued again is taken back before its circle is held, or \
         with nobody told",
    );
    assert_callers(
        "take_back_reissued(",
        &[
            "nostr/mls/changes.rs: stop_removal_reissue",
            "nostr/mls/changes.rs: settle_owed_holds",
        ],
        "a removal the engine queued again is taken back from somewhere new",
    );
}

/// Who BUILDS the intent `spelling` opens: a use that is not a pattern, which
/// ends in `..`, names every field.
fn built(spelling: &str) -> Vec<String> {
    let mut found = Vec::new();
    for site in callers(spelling) {
        let (file, function) = site.split_once(": ").unwrap_or((site.as_str(), ""));
        let source = production(file);
        let builds = source.match_indices(spelling).any(|(at, _)| {
            enclosing_fn(&source, at)
                .lines()
                .next()
                .and_then(declares_fn)
                == Some(function)
                && !block_after(&source[at..], spelling).contains("..")
        });
        if builds && !found.contains(&site) {
            found.push(site);
        }
    }
    found
}

/// (i)'s half: the user is told a circle MDK halted, on every read and after
/// every restart, from MDK's persisted verdict — never from an in-memory set
/// a one-shot announcement filled, which a rejoin could not clear and a
/// restart forgot.
fn assert_the_circle_read_reports_the_engines_durable_verdict() {
    let manager = production("haven-core/src/circle/manager.rs");
    let reads = production("haven-core/src/nostr/mls/reads.rs");
    // The list and the single read are one read, under one view of the
    // session's circles.
    assert!(
        squash(fn_body(&manager, "pub fn get_circles(").expect("get_circles")).contains(
            "self.host.read_groups(|groups|{listed.iter().map(|(circle,_)|{\
             letgroup=&circle.mls_group_id;letengine_state=engine_state_of(groups,group);"
        ) && squash(fn_body(&manager, "pub fn get_circle(").expect("get_circle"))
            .contains("letengine_state=self.engine_state(mls_group_id);"),
        "a circle's read does not carry MDK's durable unrecoverable verdict",
    );
    assert_body(
        &manager,
        "pub(crate) fn engine_state(",
        "{ self.host.read_groups(|groups| engine_state_of(groups, mls_group_id)) }",
        "the single read is not the one the list makes",
    );
    assert!(
        squash(fn_body(&manager, "fn engine_state_of(").expect("engine_state_of")).contains(
            "elseifgroups.unrecoverable(group)==Some(true){CircleEngineState::Unrecoverable}"
        ),
        "a halted circle is read as something else",
    );
    assert_body(
        &reads,
        "pub fn unrecoverable(",
        "{ self.live(group).and_then(|view| view.record.as_ref())
            .map(|record| record.unrecoverable) }",
        "the verdict is not MDK's persisted flag",
    );
    for (name, source) in shipped_sources() {
        for kept in ["unrecoverable_groups", "report_unrecoverable_circles"] {
            assert!(
                !source.contains(kept),
                "{name}: a product path keeps, or repeats on the bus, a verdict the circle \
                 read already carries",
            );
        }
    }
}

/// Every wake a drive runs in is cut at the end of the background burst it
/// runs in, so nothing begins that the OS would cut.
///
/// The live plane's own drives take their deadline from the burst's measured
/// end; a hold that waited for the session gives its window only what is left
/// of it; and a location or a maintenance pass begun in a background spell ends
/// with it.
#[test]
fn every_wake_a_drive_runs_in_is_cut_at_the_burst_end() {
    let processor = production("haven-core/src/relay/live_sync/processor.rs");
    assert_body(
        &processor,
        "fn wake_deadline_ms(",
        "{ let deadline = clock.now_ms().saturating_add(RESUME_BUDGET_MS);
            self.burst_end.lock().unwrap_or_else(PoisonError::into_inner)
                .map_or(deadline, |ends| deadline.min(ends.on(clock))) }",
        "the live plane's drive is not cut at its burst end",
    );
    let opening = squash(
        fn_body(&processor, "pub(super) async fn drive_burst_open(").expect("drive_burst_open"),
    );
    let maintenance = squash(
        fn_body(
            &processor,
            "pub(super) async fn burst_maintenance(&self, permitted: bool, epoch: u64)",
        )
        .expect("burst_maintenance"),
    );
    assert!(
        opening.contains(
            "letbudget_ms=now_ms.saturating_add(RESUME_BUDGET_MS);\
             letdeadline_ms=ends.map_or(budget_ms,|ends|ends.on(clock).min(budget_ms));"
        ) && opening.contains(
            "window:ends.map(|ends|Duration::from_millis(ends.on(clock).saturating_sub(now_ms))),"
        ) && maintenance.contains(
            "window:ends.map(|ends|Duration::from_millis(\
             ends.on(clock).saturating_sub(clock.now_ms()))),"
        ),
        "a burst's opening drive, or its maintenance, is not cut at the burst's end",
    );
    assert_callers(
        "wake_deadline_ms(",
        &[
            "relay/live_sync/processor.rs: wake_left",
            "relay/live_sync/processor.rs: drive_due",
        ],
        "a wake takes its deadline somewhere new",
    );
    // Each circle of a drive is asked for against that deadline.
    assert!(
        squash(fn_body(&processor, "async fn drive_circles(").expect("drive_circles")).contains(
            "forgroupingroups{ifclock.now_ms()>=deadline_ms{cut=!advanced.is_empty();break;}"
        ),
        "a drive begins a circle past its burst's end",
    );
    // A window is spent by the wait for the session, at each of its holds.
    let host = production("haven-core/src/nostr/mls/host.rs");
    let circle = production("haven-core/src/circle/manager.rs");
    let sweep = production("haven-core/src/relay/catchup.rs");
    for (source, signature, spent) in [
        (
            &host,
            "pub async fn drive_background_with(",
            "letwaited=self.host.uptime.elapsed().saturating_sub(self.asked);\
             letsends=BackgroundSends{\
             window:sends.window.map(|window|window.saturating_sub(waited)),..sends};",
        ),
        (
            &circle,
            "pub async fn drive_background(",
            "letspent=self.host.uptime().saturating_sub(asked);\
             letsends=BackgroundSends{\
             window:sends.window.map(|window|window.saturating_sub(spent)),..sends};",
        ),
        (
            &sweep,
            "async fn drive_owed(",
            "letends_at=sends.window.map(|window|entered.saturating_add(window));\
             letsends=BackgroundSends{\
             window:ends_at.map(|end|end.saturating_sub(host.uptime())),..sends};",
        ),
    ] {
        assert!(
            squash(fn_body(source, signature).unwrap_or_else(|| panic!("{signature}")))
                .contains(spent),
            "`{signature}` gives a hold the whole window after waiting for it",
        );
    }
    // A location sealed in a background spell is not sent once it has ended,
    // and nothing is once the engine stopped.
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    assert!(
        squash(fn_body(&transport, "async fn attempt(").expect("attempt")).contains(
            "ifself.gate.mode().is_none(){returnAnswer::NotSent(Unsent::Held);}\
             ifquorum.is_some_and(|send|self.gate.ended_since(send.sends_epoch)){\
             returnAnswer::NotSent(Unsent::Declined);}letwritten=write_event("
        ),
        "a location is written after the spell it was sealed in has ended",
    );
}

/// The other direction of the same hold-back: only an event this plane would
/// actually have INGESTED may hold a cursor.
///
/// The drop is recorded before any routing, so the screen has to be made here or
/// it does not exist. A `kind:1059` carrying a stray `#h` is the reachable case:
/// the inbox REQ filters on kind and `#p` alone, so a fully conformant relay
/// delivers a wrap addressed to this account whatever `#h` its author put on it,
/// and a circle's `#h` is its PUBLIC `nostr_group_id`. Holding on that would let
/// an event the worker discards unread stall a circle it names — the shape
/// P0-5's `RejectedBeforeAuth` arm exists to refuse. A dropped wrap loses
/// nothing: the inbox stream re-requests a multi-day window on every REQ (96 h
/// on a re-anchor, 7 d on a cold start).
#[tokio::test]
async fn rule12_an_intake_drop_of_a_foreign_kind_holds_no_circle() {
    let dir = unique_temp_dir("rule12_stray_h");
    let circle = Arc::new(
        CircleManager::new_unencrypted(&dir, &Keys::generate()).expect("open a circle manager"),
    );
    let processor = Arc::new(EngineProcessor::new(
        Arc::clone(&circle),
        EventBus::with_capacity(16),
    ));
    let opened_at = haven_core::util::unix_now_secs() - 10;

    let target = hex::encode([0x33u8; 32]);
    processor.note_subscription_opened(&target, opened_at);
    let delivered = deliver_through_receiver(
        Arc::clone(&processor),
        64,
        1,
        &[
            h_tagged(Kind::GiftWrap, &target, opened_at - 100), // takes the single slot
            h_tagged(Kind::GiftWrap, &target, opened_at - 7_200), // dropped
        ],
    )
    .await;
    assert_eq!(
        delivered, 1,
        "precondition: a cap-1 queue must have dropped the second delivery, or the assertion \
         below is about nothing"
    );
    assert!(processor.note_end_of_stored_events(&target));
    assert_eq!(
        circle
            .read_sync_cursor(&group_cursor_stream(&target))
            .expect("read the target circle's cursor"),
        Some(opened_at * 1000),
        "a dropped event of a kind the group plane never ingests MUST NOT hold that circle's \
         cursor: anyone who reads a circle's public `#h` could otherwise stall it with traffic \
         the worker would have discarded unread"
    );

    cleanup_dir(&dir);
}

/// The COARSE half of the same rule: a loss the receive path cannot attribute to
/// any event must still not cost the backlog.
///
/// The pool hands the receiver its notifications over a broadcast, and a
/// broadcast that overruns reports a COUNT — no event, so no `created_at` to
/// hold a cursor at and no `#h` to hold it for. The per-event hold-back above is
/// unreachable here, and with nothing in its place every open generation's
/// `EOSE` advances its circle's cursor straight over events this process never
/// saw: the Rule-12 loss again, one layer up, and just as permanent (the
/// catch-up sweep re-derives its floor from the same per-circle cursor).
///
/// So the receiver suppresses the pending advance of EVERY generation open at
/// that moment, and the arms below are what "as wide as the ignorance" has to
/// mean: the circle that WAS delivered to does not advance; a co-multiplexed
/// circle
/// that nothing was delivered on does not advance either (the skip is not
/// attributable, so a rule narrowed to the circles named by surviving events
/// would advance that one over a skipped commit); the inbox does not advance
/// (one notification stream carries both planes). The control run — the same
/// deliveries over a broadcast with room, nothing skipped — still advances all
/// three, which is what stops this passing on cursors that simply never move.
/// The final arm requires the NEXT REQ to advance again: the suppression is a
/// stall scoped to the generations it hit, not a wedge someone can hold open.
#[tokio::test]
async fn rule12_a_delivery_gap_suppresses_every_open_generation() {
    let dir = unique_temp_dir("rule12_delivery_gap");
    let circle = Arc::new(
        CircleManager::new_unencrypted(&dir, &Keys::generate()).expect("open a circle manager"),
    );
    let processor = Arc::new(EngineProcessor::new(
        Arc::clone(&circle),
        EventBus::with_capacity(16),
    ));
    // A local reading in the recent past, so the advance's clamp at the wall
    // clock stays inert however long the test takes — no timing race.
    let opened_at = haven_core::util::unix_now_secs() - 10;
    let delivered_to = hex::encode([0x44u8; 32]);
    let co_multiplexed = hex::encode([0x55u8; 32]);
    let replay: Vec<Event> = (1..=6)
        .map(|i| backlog_445(&delivered_to, opened_at - i * 600))
        .collect();
    let group_cursor = |circle_hex: &str| {
        circle
            .read_sync_cursor(&group_cursor_stream(circle_hex))
            .expect("read a circle's cursor")
    };
    let inbox_cursor = || {
        circle
            .read_sync_cursor(haven_core::relay::cursor::STREAM_INBOX_1059)
            .expect("read the inbox cursor")
    };

    // ── Control: the same replay over a broadcast with room for it. Nothing is
    //    skipped, so every open generation redeems its EOSE.
    processor.note_subscription_opened(&delivered_to, opened_at);
    processor.note_subscription_opened(&co_multiplexed, opened_at);
    processor.note_inbox_subscription_opened(opened_at);
    let delivered = deliver_through_receiver(Arc::clone(&processor), 64, 64, &replay).await;
    assert_eq!(
        delivered,
        replay.len(),
        "precondition: a broadcast with room must skip nothing, or the control arm is not a \
         control"
    );
    assert!(processor.note_end_of_stored_events(&delivered_to));
    assert!(processor.note_end_of_stored_events(&co_multiplexed));
    assert!(processor.note_inbox_end_of_stored_events());
    assert_eq!(group_cursor(&delivered_to), Some(opened_at * 1000));
    assert_eq!(group_cursor(&co_multiplexed), Some(opened_at * 1000));
    assert_eq!(
        inbox_cursor(),
        Some(opened_at * 1000),
        "with nothing skipped every generation advances to its REQ's own open time — the \
         baseline the gate below has to differ from"
    );

    // ── The rule: the SAME replay over a 2-slot broadcast, published before the
    //    receiver is polled, so four deliveries are skipped and all the receiver
    //    ever learns is a count.
    let resumed_at = opened_at + 5;
    processor.note_subscription_opened(&delivered_to, resumed_at);
    processor.note_subscription_opened(&co_multiplexed, resumed_at);
    processor.note_inbox_subscription_opened(resumed_at);
    let delivered = deliver_through_receiver(Arc::clone(&processor), 2, 64, &replay).await;
    assert_eq!(
        delivered, 2,
        "precondition: a 2-slot broadcast must have skipped four of the six deliveries \
         outright, or there is no unattributable loss to assert about"
    );

    assert!(
        !processor.note_end_of_stored_events(&delivered_to),
        "an EOSE whose generation was open across a delivery skip MUST NOT advance a cursor \
         (Rule 12): the skipped events carry no timestamp anything can hold at, so advancing \
         discards them from every future REQ"
    );
    assert!(
        !processor.note_end_of_stored_events(&co_multiplexed),
        "a skip is attributable to NO circle, so a co-multiplexed circle nothing was delivered \
         on must be suppressed too — it is exactly the circle whose skipped commit nothing \
         else would ever re-request"
    );
    assert!(
        !processor.note_inbox_end_of_stored_events(),
        "one notification stream carries both planes, so a skip on it can have swallowed a \
         gift wrap: the inbox generation must be suppressed with the group ones"
    );
    assert_eq!(
        group_cursor(&delivered_to),
        Some(opened_at * 1000),
        "a suppressed generation must leave the cursor exactly where the last honest advance \
         put it — never forward over the skip, and never backward either"
    );
    assert_eq!(group_cursor(&co_multiplexed), Some(opened_at * 1000));
    assert_eq!(inbox_cursor(), Some(opened_at * 1000));

    // ── And the stall is bounded to those generations: the next REQ re-arms, so
    //    a party that could sustain a skip buys a repeated re-fetch of a window
    //    we already hold, never a cursor frozen for the session.
    processor.note_subscription_opened(&delivered_to, resumed_at);
    processor.note_inbox_subscription_opened(resumed_at);
    assert!(processor.note_end_of_stored_events(&delivered_to));
    assert!(processor.note_inbox_end_of_stored_events());
    assert_eq!(group_cursor(&delivered_to), Some(resumed_at * 1000));
    assert_eq!(inbox_cursor(), Some(resumed_at * 1000));

    cleanup_dir(&dir);
}

// ---------------------------------------------------------------------------
// Rule 13 — publish-before-apply, read as a ROUTING rule.
// ---------------------------------------------------------------------------

/// `text` with its whitespace removed, so a pin does not depend on where
/// rustfmt broke a line.
fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// [`production_source`] of the file at `path` in the repository.
fn production(path: &str) -> String {
    production_source(&repo_root().join(path))
}

/// Every use of `token` in the core and the bridge a shipped build compiles,
/// as `file: function`, once per use, sorted.
///
/// A list of who may do something is only as good as its reading, so a use
/// outside any function is named by its file alone, and never dropped. A
/// function built for tests alone is left out, and so is the token's own
/// definition.
fn callers(token: &str) -> Vec<String> {
    callers_in(token, shipped_sources())
}

/// [`callers`] in `sources`, each a [`production_text`] and its name.
fn callers_in(token: &str, sources: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, source) in sources {
        let lines: Vec<&str> = source.lines().collect();
        for (at, _) in source.match_indices(token) {
            let line = source[..at].matches('\n').count();
            if declares_fn(lines[line])
                .is_some_and(|name| token.trim_start_matches('.').trim_end_matches('(') == name)
            {
                continue;
            }
            let indent = |line: &str| line.len() - line.trim_start().len();
            let header = (0..=line).rev().find(|i| {
                declares_fn(lines[*i]).is_some()
                    && (*i == line || indent(lines[*i]) < indent(lines[line]))
                    && !lines[*i..line]
                        .contains(&format!("{}}}", " ".repeat(indent(lines[*i]))).as_str())
            });
            match header {
                Some(header) if built_for_tests(&lines, header) => {}
                Some(header) => found.push(format!(
                    "{name}: {}",
                    declares_fn(lines[header]).expect("matched above"),
                )),
                None => found.push(name.clone()),
            }
        }
    }
    found.sort();
    found
}

/// The core's and the bridge's [`production_source`]s by name, read once.
fn shipped_sources() -> &'static [(String, String)] {
    static READ: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    READ.get_or_init(|| {
        scanned_sources()
            .iter()
            .filter(|file| !file.starts_with(repo_root().join("tooling")))
            .map(|file| (repo_path(file), production_source(file)))
            .collect()
    })
}

/// `file` as it is named from the repository's root.
fn repo_path(file: &std::path::Path) -> String {
    file.strip_prefix(repo_root())
        .expect("a scanned file sits inside the repository")
        .to_string_lossy()
        .replace('\\', "/")
}

/// The name of the function `line` declares.
fn declares_fn(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let at = if rest.starts_with("fn ") {
        0
    } else {
        rest.find(" fn ").map(|at| at + 1)?
    };
    let qualifiers = rest[..at]
        .split_whitespace()
        .all(|word| word.starts_with("pub") || matches!(word, "async" | "const" | "unsafe"));
    let name = &rest[at + "fn ".len()..];
    let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    (qualifiers && end > 0).then(|| &name[..end])
}

/// Whether the function declared at `lines[header]`, or an `impl`, trait or
/// module around it, is built for tests alone: `#[cfg(test)]` or the
/// `test-utils` gate among the attributes directly above it.
///
/// Those two conditions and no other: a build with `test-utils` and without
/// debug assertions does not compile, while code under
/// `any(test, debug_assertions)` is in every debug build of the app, so it is
/// read as shipped.
fn built_for_tests(lines: &[&str], header: usize) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let gated = |at: usize| {
        lines[..at]
            .iter()
            .rev()
            .take_while(|line| {
                let line = line.trim();
                !line.ends_with(['}', ';', '{', ',']) || line.starts_with("reason")
            })
            .any(|line| {
                let line = line.trim_start();
                line.starts_with("#[cfg(test)]")
                    || line.starts_with("#[cfg(any(test, feature = \"test-utils\"))]")
            })
    };
    // A block that opened above and has not closed.
    let around = |at: usize| {
        let line = lines[at].trim();
        let opens = ["impl", "trait ", "unsafe impl", "mod "]
            .iter()
            .any(|block| unqualified(line).starts_with(block));
        opens
            && !line.ends_with([';', '}'])
            && indent(lines[at]) < indent(lines[header])
            && !lines[at + 1..header]
                .iter()
                .any(|line| indent(line) == indent(lines[at]) && line.trim_start().starts_with('}'))
    };
    gated(header) || (0..header).any(|at| around(at) && gated(at))
}

/// `line` without the visibility it opens with.
fn unqualified(line: &str) -> &str {
    match line.split_once(' ') {
        Some((word, rest)) if word.starts_with("pub") => rest,
        _ => line,
    }
}

/// The Rust sources the driver gates read: the core, the bridge, and the
/// soak rig, without the files that are a `#[cfg(test)]` module whole.
fn scanned_sources() -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for tree in [
        "haven-core/src",
        "haven/rust_builder/src",
        "tooling/soak/src",
    ] {
        sources_under(&repo_root().join(tree), "rs", &mut files);
    }
    let tests: Vec<_> = files.iter().flat_map(|file| test_files_of(file)).collect();
    files.retain(|file| !file.to_string_lossy().contains("frb_generated") && !tests.contains(file));
    files.sort();
    files
}

/// The files `file` declares as test modules: a `mod name;` whose attributes
/// hold `#[cfg(test)]`.
fn test_files_of(file: &std::path::Path) -> Vec<std::path::PathBuf> {
    let source = std::fs::read_to_string(file).expect("read a scanned source");
    let stem = file.file_stem().and_then(|stem| stem.to_str());
    let dir = file.parent().expect("a source has a directory");
    let dir = match stem {
        Some("lib" | "main" | "mod") | None => dir.to_path_buf(),
        Some(stem) => dir.join(stem),
    };
    let mut found = Vec::new();
    let (mut gated, mut path) = (false, None);
    for line in source.lines().map(str::trim) {
        if line.starts_with("#[cfg(test)]") {
            gated = true;
        } else if let Some(named) = line.strip_prefix("#[path = \"") {
            path = named.strip_suffix("\"]").map(str::to_owned);
        } else if !line.starts_with("#[") && !line.starts_with("//") {
            let module = line
                .strip_suffix(';')
                .and_then(|line| line.rsplit_once("mod "))
                .map(|(_, name)| name);
            if let (true, Some(module)) = (gated, module) {
                found.push(path.map_or_else(
                    || dir.join(format!("{module}.rs")),
                    |path| file.with_file_name(path),
                ));
            }
            (gated, path) = (false, None);
        }
    }
    found
}

/// The repository root, one level above this crate.
fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("haven-core sits inside the repository")
        .to_path_buf()
}

/// `path`'s production source: everything outside its `#[cfg(test)]` modules,
/// with comment lines removed so a gate matches CODE and never the prose
/// describing it.
///
/// What is cut is each test MODULE, to its closing brace, and nothing else: not
/// from the first `#[cfg(test)]` item on — several files gate a test-only
/// static or clock override far above their test module (`api.rs:1048`) — and
/// not from the first test module on either: the bridge's live-sync entries sit
/// BELOW its first one. Either cut would hide shipped code from a gate —
/// silently, which is the failure mode a gate must not have.
fn production_source(path: &std::path::Path) -> String {
    let src =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    production_text(&src, &path.display().to_string())
}

/// [`production_source`] of `src`, named `name` in a finding.
///
/// A skip that does not end where the test module does would hide whatever
/// follows — shipped code — from every gate, silently. So it fails loudly
/// instead: while a module is skipped, a line indented no deeper than the
/// module's own header that is not its closing brace means the closer was not
/// recognised (`} // tests`), or that the "module" was never one (a
/// `#[cfg(test)]` and a `mod x {` inside a block comment or a string); and a
/// skip still open at the end of the file means the same.
fn production_text(src: &str, name: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut previous_gated = false;
    // The line that closes the test module being skipped, the header's
    // indentation and its line. Reading goes on after the closer: the bridge
    // has shipped code below its first test module, and a scan that stopped
    // there read none of it.
    let mut skipped: Option<(String, usize, usize)> = None;
    for (index, line) in src.lines().enumerate() {
        let trimmed = line.trim_start();
        let depth = line.len() - trimmed.len();
        if let Some((closer, header_depth, _)) = &skipped {
            if line == closer {
                skipped = None;
            } else {
                assert!(
                    trimmed.is_empty() || depth > *header_depth,
                    "{name}:{}: inside a skipped test module, a line no deeper than the \
                     module's header is not its closing brace: the skip would run on over \
                     whatever follows",
                    index + 1,
                );
            }
            out.push('\n');
            continue;
        }
        let module = ["mod ", "pub mod ", "pub(crate) mod ", "pub(super) mod "];
        if previous_gated
            && trimmed.ends_with('{')
            && module.iter().any(|module| trimmed.starts_with(module))
        {
            // Its attributes go with it: one left standing would gate whatever
            // ships directly below the module.
            let attributes = out
                .lines()
                .rev()
                .take_while(|line| line.trim_start().starts_with("#["));
            let (lines, length) = attributes.fold((0, 0), |(lines, length), line| {
                (lines + 1, length + line.len() + 1)
            });
            out.truncate(out.len() - length);
            out.push_str(&"\n".repeat(lines));
            skipped = Some((format!("{}}}", &line[..depth]), depth, index + 1));
            previous_gated = false;
            out.push('\n');
            continue;
        }
        // Another attribute between the two leaves the module gated.
        previous_gated =
            trimmed.starts_with("#[cfg(test)]") || (previous_gated && trimmed.starts_with("#["));
        // Keep the line (blanked) rather than dropping it, so the brace and
        // indentation shape the slicers rely on is unchanged.
        if trimmed.starts_with("//") {
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if let Some((_, _, opened)) = skipped {
        panic!("{name}:{opened}: a skipped test module is not closed before the end of the file");
    }
    out
}

#[test]
fn the_gate_reader_skips_a_test_module_and_reads_on_behind_it() {
    let read = production_text(
        "fn shipped() {}\n#[cfg(test)]\nmod tests {\n    fn hidden() {}\n\n}\nfn also_shipped() {}\n",
        "case",
    );
    assert!(read.contains("fn shipped()") && read.contains("fn also_shipped()"));
    assert!(!read.contains("hidden"));
}

#[test]
fn the_gate_reader_skips_a_test_module_however_it_is_declared() {
    let read = production_text(
        "#[cfg(test)]\n#[allow(clippy::all)]\npub(crate) mod tests {\n    fn hidden() {}\n}\n\
         #[cfg(test)]\nstatic CLOCK: u8 = 0;\nmod shipped {\n    fn read() {}\n}\n",
        "case",
    );
    assert!(!read.contains("hidden"));
    assert!(read.contains("static CLOCK") && read.contains("fn read()"));
}

/// A caller list that leaves shipped code out says nothing about it, so what
/// follows a skipped module must be read, whatever the module's shape.
#[test]
fn the_gate_reader_counts_shipped_code_directly_below_a_skipped_test_module() {
    let seen = |above: &str, below: &str| {
        let source = format!("{above}pub fn shipped() {{\n    act(1);\n}}\n{below}");
        callers_in(
            "act(",
            &[("case".to_owned(), production_text(&source, "case"))],
        )
    };
    let module = "#[cfg(test)]\nmod tests {\n    fn hidden() {\n        act(2);\n    }\n}\n";
    for above in [
        module,
        "#[cfg(test)]\n#[allow(clippy::all)]\nmod tests {\n    fn hidden() {}\n}\n\n",
        "#[allow(clippy::all)]\n#[cfg(test)]\npub mod tests {\n    fn hidden() {}\n}\n",
        "#[cfg(any(test, feature = \"test-utils\"))]\n#[cfg(test)]\nmod tests {\n}\n",
    ] {
        for below in ["", module] {
            assert_eq!(
                seen(above, below),
                ["case: shipped"],
                "shipped code below a test module is not read:\n{above}",
            );
        }
    }
    // Control: a function under the attribute itself is left out.
    assert_eq!(
        seen("#[cfg(test)]\n", ""),
        [] as [&str; 0],
        "a function built for tests alone is read as shipped",
    );
}

/// What is left out of a caller list is what no build of the app holds.
#[test]
fn the_gate_reader_leaves_out_only_what_is_built_for_tests_alone() {
    let seen = |source: &str| {
        callers_in(
            "act(",
            &[("case".to_owned(), production_text(source, "case"))],
        )
    };
    let gated = "#[cfg(any(test, feature = \"test-utils\"))]\n";
    let method = "    fn run(&self) {\n        act(1);\n    }\n}\n";
    for source in [
        format!("{gated}fn run() {{\n    act(1);\n}}\n"),
        format!("#[cfg(test)]\nimpl Seam {{\n{method}"),
        format!("{gated}pub trait Seam {{\n{method}"),
        format!("{gated}pub(crate) mod seam {{\n    fn run() {{\n        act(1);\n    }}\n}}\n"),
    ] {
        assert!(seen(&source).is_empty(), "read as shipped:\n{source}");
    }
    let closed = "#[cfg(test)]\nimpl Seam {\n    fn seen(&self) {}\n}\n\n";
    for source in [
        // In every debug build of the app.
        "#[cfg(any(test, debug_assertions))]\nfn run() {\n    act(1);\n}\n".to_owned(),
        "#[cfg(debug_assertions)]\nfn run() {\n    act(1);\n}\n".to_owned(),
        "#[cfg(any(test, target_os = \"ios\"))]\nfn run() {\n    act(1);\n}\n".to_owned(),
        // Below a block that has closed.
        format!("{closed}pub trait Ends {{\n{method}"),
        format!("{closed}impl Ends {{\n{method}"),
        format!("#[cfg(test)]\nimpl Seam for Ends {{}}\npub trait Ends {{\n{method}"),
    ] {
        assert_eq!(seen(&source), ["case: run"], "not read:\n{source}");
    }
}

#[test]
#[should_panic(expected = "is not its closing brace")]
fn the_gate_reader_refuses_a_test_module_closed_with_a_trailing_comment() {
    let _ = production_text(
        "#[cfg(test)]\nmod tests {\n    fn hidden() {}\n} // tests\npub fn shipped() {}\n}\n",
        "case",
    );
}

#[test]
#[should_panic(expected = "is not its closing brace")]
fn the_gate_reader_refuses_a_test_module_that_is_only_text() {
    let _ = production_text(
        "/*\n#[cfg(test)]\nmod tests {\n*/\npub fn shipped() {}\nfn other() {\n}\n",
        "case",
    );
}

#[test]
#[should_panic(expected = "is not closed before the end of the file")]
fn the_gate_reader_refuses_a_test_module_left_open_at_the_end_of_the_file() {
    let _ = production_text(
        "fn shipped() {}\n#[cfg(test)]\nmod tests {\n    fn hidden() {}\n",
        "case",
    );
}

/// The `{ … }` block introduced by `header`, brace-matched.
fn block_after(src: &str, header: &str) -> String {
    let start = src
        .find(header)
        .unwrap_or_else(|| panic!("`{header}` is gone; the gate below no longer reads anything"));
    let mut depth = 0usize;
    let mut end = None;
    for (offset, ch) in src[start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(start + offset + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    src[start..end.expect("an impl block that never closes would not compile")].to_string()
}

/// The body of the Rust `fn` enclosing the byte offset `at`.
///
/// Reads rustfmt's shape — a `fn` line and the `}` at the same indentation —
/// which `cargo fmt --check` enforces in CI, so no brace counting can be
/// confused by a `{}` inside a format string.
fn enclosing_fn(src: &str, at: usize) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let line_of = src[..at].matches('\n').count();
    let (header, indent) = (0..=line_of)
        .rev()
        .find_map(|i| {
            let line = lines[i];
            let trimmed = line.trim_start();
            let is_fn = trimmed.starts_with("fn ")
                || trimmed.starts_with("async fn ")
                || trimmed.starts_with("pub fn ")
                || trimmed.starts_with("pub async fn ")
                || trimmed.starts_with("pub(crate) fn ")
                || trimmed.starts_with("pub(crate) async fn ");
            is_fn.then(|| (i, line.len() - trimmed.len()))
        })
        .unwrap_or_else(|| panic!("no enclosing fn above line {}", line_of + 1));
    let closer = format!("{}}}", " ".repeat(indent));
    let end = (header..lines.len())
        .find(|i| lines[*i] == closer)
        .unwrap_or(lines.len() - 1);
    lines[header..=end].join("\n")
}

/// Every `.rs` / `.dart` file under `dir`, recursively.
fn sources_under(dir: &std::path::Path, extension: &str, out: &mut Vec<std::path::PathBuf>) {
    for entry in
        std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
    {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            sources_under(&path, extension, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(extension) {
            out.push(path);
        }
    }
}

/// How many Welcomes a change sent, and how many it carries, are exact counts
/// of the people invited (Security Rule 15). They are handed to the app as
/// numbers and reach nothing that renders text: in the core and the bridge no
/// formatting call — a log line, a formatted string, a panic, a `Debug`
/// field, a `to_string` — names either one. The hand-written `Debug`s of the
/// outcomes that carry them are pinned beside the driver
/// (`an_outcomes_debug_redacts_everything_but_where_the_change_stands`), and
/// no type that carries one derives `Debug`.
#[test]
fn the_counts_of_welcomes_sent_and_carried_reach_no_log_and_no_string() {
    const COUNTS: [&str; 2] = ["welcomes_sent", "welcomes_total"];
    const RENDERERS: [&str; 15] = [
        "log::trace!(",
        "log::debug!(",
        "log::info!(",
        "log::warn!(",
        "log::error!(",
        "format!(",
        "format_args!(",
        "write!(",
        "writeln!(",
        "print!(",
        "println!(",
        "eprintln!(",
        "panic!(",
        ".field(",
        ".expect(",
    ];
    let root = repo_root();
    let mut files = Vec::new();
    for dir in ["haven-core/src", "haven/rust_builder/src"] {
        sources_under(&root.join(dir), "rs", &mut files);
    }
    let mut carriers = 0;
    for path in files {
        let src = production_source(&path);
        if !COUNTS.iter().any(|count| src.contains(count)) {
            continue;
        }
        carriers += 1;
        for renderer in RENDERERS {
            for (at, _) in src.match_indices(renderer) {
                let arguments = parenthesised(&src[at + renderer.len() - 1..]);
                assert!(
                    !COUNTS.iter().any(|count| arguments.contains(count)),
                    "{}: `{renderer}…)` renders a count of Welcomes",
                    path.display()
                );
            }
        }
        for count in COUNTS {
            assert!(
                !src.contains(&format!("{count}.to_string()")),
                "{}: a count of Welcomes is turned into a string",
                path.display()
            );
        }
        // A type that carries one never derives `Debug`.
        for (at, _) in src.match_indices("#[derive(") {
            let derive = &src[at..at + src[at..].find(']').expect("a derive closes")];
            let item = block_after(&src[at..], "{");
            assert!(
                !(derive.contains("Debug") && COUNTS.iter().any(|count| item.contains(count))),
                "{}: a type carrying a count of Welcomes derives `Debug`",
                path.display()
            );
        }
    }
    assert!(
        carriers > 0,
        "nothing names the counts any more; this gate reads nothing"
    );
}

/// The `( … )` group `src` opens with, parenthesis-matched.
fn parenthesised(src: &str) -> &str {
    let mut depth = 0usize;
    for (offset, ch) in src.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &src[..=offset];
                }
            }
            _ => {}
        }
    }
    src
}

/// (a) + (b): a commit has the runtime's record, and the one transport under
/// it (`a_fanout_is_the_only_way_a_commit_leaves_the_device`). That transport
/// paces a commit by each relay's answer, asks again for as long as the
/// record stands, and calls a send accepted on a relay's `OK` alone; and
/// nothing gives a commit a location's one attempt.
fn assert_commit_publishers_keep_the_ladder() {
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    let answers = squash(fn_body(&transport, "async fn answers(").expect("answers"));
    assert!(
        answers.contains(
            "TransportPublishTarget::Inbox{..}=>Class::Welcome,\
             TransportPublishTarget::Group{..}ifcommit=>Class::Commit,\
             TransportPublishTarget::Group{..}=>{event.tags.expiration()\
             .map_or(Class::Proposal,|expires|Class::Location{expires_at:expires.as_secs(),})}"
        ) && answers.contains(
            "TransportPublishTarget::Group{transport_group_id,..},Class::Location{..},)\
             =>(self.location,self.gate.location_for(transport_group_id)),\
             _=>(self.change,None),"
        ),
        "a commit, a proposal or a Welcome is given a location's one attempt",
    );
    for (class, asked) in [("publish(", "false"), ("publish_commit(", "true")] {
        assert_body(
            &transport,
            &format!("async fn {class}"),
            &format!("{{ self.send_request(request, {asked}).await }}"),
            "the runtime's commit is no longer told from what it sends else",
        );
    }
    let assembled = squash(fn_body(&transport, "fn assemble(").expect("assemble"));
    assert!(
        assembled.contains("change:CHANGE_BUDGET,location:LOCATION_BUDGET,"),
        "the transport's two budgets are not the two the rules are written in",
    );
    // Paced: what a relay answered decides when the same event is offered to
    // it again, and only an acceptance ends the wait.
    let send = squash(fn_body(&transport, "pub(crate) async fn send(").expect("OneRelay::send"));
    assert!(
        send.contains(
            "ifletSome(unsent)=self.too_soon(&url,event.0.id,budget){\
             returnAnswer::NotSent(unsent);}\
             letanswer=self.attempt(&url,event,budget,quorum).await;\
             self.remember(&url,event.0.id,answer,budget.paced);answer"
        ) && squash(fn_body(&transport, "fn too_soon(").expect("too_soon"))
            .starts_with("{ifbudget.paced{returnself.waits_until(url,id).map(|_|Unsent::Early);}"),
        "a commit is offered to a relay before that relay's wait is over",
    );
    let remember = squash(fn_body(&transport, "fn remember(").expect("remember"));
    for (answer, wait) in [
        (
            "Answer::NotSent(Unsent::Unreachable)=>{state.dial_failed=Some(now);\
             Backoff::Unreachable}",
            "an unreachable relay",
        ),
        (
            "Answer::Refused{category:TransportEndpointRejectionCategory::RateLimited,..}\
             =>Backoff::RateLimited,",
            "a rate-limited one",
        ),
        (
            "Answer::Unanswered|Answer::Unclear{..}|Answer::Refused{..}=>{Backoff::Ambiguous}",
            "one that proved nothing, or refused",
        ),
    ] {
        assert!(
            remember.contains(answer),
            "{wait} no longer has its own wait"
        );
    }
    // "Acked" means a relay returned OK, never merely that the event was
    // sent (Rule 13).
    assert_eq!(
        callers("Answer::Accepted {")
            .into_iter()
            .filter(|site| site.ends_with(": read_ok"))
            .count(),
        1,
        "an acceptance is no longer read off a relay's `OK`",
    );
    let flat = squash(&transport);
    // Every other use matches an answer; none makes one.
    assert_eq!(
        flat.matches("returnAnswer::Accepted").count(),
        1,
        "something but a relay's `OK` is called an acceptance",
    );
    assert!(
        !flat.contains("=>Answer::Accepted") && !flat.contains("elseAnswer::Accepted"),
        "something but a relay's `OK` is called an acceptance",
    );
    assert!(
        squash(fn_body(&transport, "fn read_ok(").expect("read_ok")).starts_with(
            "{letprefix=MachineReadablePrefix::parse(message);\
             letduplicate=prefix==Some(MachineReadablePrefix::Duplicate);\
             ifaccepted||duplicate{returnAnswer::Accepted{duplicate};}"
        ),
        "a refusal is read as an acceptance",
    );
    let request = squash(fn_body(&transport, "async fn send_request(").expect("send_request"));
    assert!(
        request
            .contains("ifaccepted.is_empty(){returnErr(TransportAdapterError::PublishEndpoints(")
            && request.contains("None=>accepted.push(TransportEndpointReceipt{"),
        "a send no relay acknowledged is reported to the runtime as made",
    );
}

/// (c), Rust half: no FUNCTION sends a location and makes or resolves a
/// change.
///
/// Function-scoped rather than file-scoped because `api.rs`, the manager and
/// the driver legitimately hold both planes, and those files are exactly
/// where a convenient shortcut between them would be written.
fn assert_no_rust_function_publishes_a_location_and_a_commit() {
    let mut reached: Vec<String> = Vec::new();
    for location_send in [
        ".location_send(",
        "send_location_read(",
        "seal_location(",
        "seal_location_driven(",
        "publish_location_driven(",
        "SendIntent::AppMessage {",
    ] {
        for (name, source) in shipped_sources() {
            for (at, _) in source.match_indices(location_send) {
                let body = enclosing_fn(source, at);
                // The two functions whose match arms name every intent.
                let header = body.lines().next().and_then(declares_fn);
                for word in [
                    "PendingStateRef",
                    "confirm_published",
                    "confirm_commit",
                    "publish_failed",
                    "rollback_prepared",
                    ".send_host_change(",
                    "prepare_create_group(",
                    ".publish_prepared(",
                ] {
                    assert!(
                        !body.contains(word) || header == Some("abandon_staged_removal"),
                        "{name} sends a location from a function that also handles `{word}`: a \
                         change given one bounded attempt is exactly the Rule 13 fork:\n{body}",
                    );
                }
                reached.push(format!("{name}: {}", header.unwrap_or_default()));
            }
        }
    }
    for scope in [
        "haven-core/src/nostr/mls/changes.rs: send_location_read",
        "haven-core/src/relay/fanout.rs: seal_location",
        "haven-core/src/circle/manager.rs: seal_location_driven",
        "haven/rust_builder/src/api.rs: seal_location_driven",
    ] {
        assert!(
            reached.iter().any(|site| site == scope),
            "`{scope}` sends a location and has to be in scope, or this gate reads nothing: \
             {reached:?}",
        );
    }
}

/// (c), Dart half: no app Dart file resolves a staged commit at all — the
/// driver does, in Rust — and the two planes that send a location are found
/// by their call to the driver's one send.
///
/// The generated bindings are excluded: they DECLARE every FFI method and so
/// name both planes by construction, and they hold no call sites.
///
/// # Both spellings of "resolve a staged commit"
///
/// Dart reaches the resolution two ways: straight through the FFI
/// (`CircleManagerFfi.confirmPublished` / `.publishFailed`) and through
/// `CircleService.confirmPendingCommit` / `.failPendingCommit`, the interface
/// the foreground poll planes hold because they own no Rust-side relay handle.
/// Both pairs are listed: listing one would leave the other free.
fn assert_no_dart_file_publishes_a_location_and_a_commit(root: &std::path::Path) {
    let mut sources = Vec::new();
    sources_under(&root.join("haven/lib/src"), "dart", &mut sources);
    sources.retain(|path| {
        !path
            .to_string_lossy()
            .replace('\\', "/")
            .contains("/lib/src/rust/")
    });
    assert!(
        sources.len() > 50,
        "the Dart scan found almost nothing, so it proves nothing: {}",
        sources.len(),
    );

    // Since the ladder went (W9o-1b) no app Dart resolves a staged commit at
    // all: every commit is confirmed or rolled back in Rust, by the driver,
    // on a relay's acknowledgement (Security Rule 13). So the words are
    // absent from every file, not only from the ones that send a location.
    let mut publishers: Vec<String> = Vec::new();
    for path in &sources {
        let src = std::fs::read_to_string(path).expect("read dart source");
        for word in [
            concat!("confirm", "Published("),
            concat!("publish", "Failed("),
            concat!("confirm", "PendingCommit("),
            concat!("fail", "PendingCommit("),
        ] {
            assert!(
                !src.contains(word),
                "{} resolves a staged commit (`{word}`) in Dart: the driver confirms or \
                 rolls back every commit in Rust, on a relay's acknowledgement",
                path.display(),
            );
        }
        if [
            concat!("publishSealed", "Location("),
            concat!(".publish", "Location("),
        ]
        .iter()
        .any(|send| src.contains(send))
        {
            publishers.push(path.display().to_string().replace('\\', "/"));
        }
    }

    // Anti-vacuity, on the files the loop actually READ: the two planes that
    // send a location through the driver's one send — the foreground's
    // service and the Android service — are found by their call, so a rename
    // that hides them fails here instead of leaving the scan reading nothing.
    for expected in [
        "services/location_sharing_service.dart",
        "services/background_location_task.dart",
    ] {
        assert!(
            publishers.iter().any(|f| f.ends_with(expected)),
            "{expected} no longer reaches the driver's location send, so this gate read \
             nothing there. Either the send moved (point this at its new home) or it was \
             renamed: {publishers:?}",
        );
    }
}

/// A location publish takes the one-shot fan-out; a COMMIT keeps its retries.
///
/// The two paths differ in what a miss costs. A location that no relay acked is
/// superseded by the next tick within 168 s, so one bounded attempt is the
/// whole budget. A commit that is neither confirmed nor rolled back leaves the
/// group at an epoch its peers never received — Rule 13 — so its fanout
/// record keeps each relay's retry schedule AND the confirm/rollback decision
/// on a real OK-ack.
///
/// Nothing in the type system keeps them apart: one transport sends both. So
/// the predicates that DO keep them apart are asserted on the source, where a
/// reviewer would otherwise have to notice them.
///
/// A location has a durable record too, and it is not a retry: the record
/// ends with the one send it is for, whatever that send was answered, and a
/// record a process's death leaves is deleted unsent.
#[test]
fn rule13_commits_keep_the_retry_ladder_and_locations_do_not() {
    assert_commit_publishers_keep_the_ladder();
    assert_no_rust_function_publishes_a_location_and_a_commit();
    assert_no_dart_file_publishes_a_location_and_a_commit(&repo_root());
    assert_a_completed_location_send_is_never_made_again();
}

/// (d): a location's record ends with its send.
///
/// What keeps it a single send is pinned here: the transport makes ONE
/// attempt a relay; the send's own guard deletes the record on every way out
/// of it, whatever was answered; no change's road carries a location; and a
/// record a dead process left is deleted by the next open.
fn assert_a_completed_location_send_is_never_made_again() {
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    // One attempt: `attempt` has no loop, and is reached from one place, once
    // a send.
    let attempt = fn_body(&transport, "async fn attempt(").expect("attempt");
    let send = fn_body(&transport, "pub(crate) async fn send(").expect("OneRelay::send");
    for (name, body) in [("attempt", attempt), ("send", send)] {
        for repeat in ["loop {", "while ", "for "] {
            assert!(
                !body.contains(repeat),
                "`{name}` offers a relay one event more than once",
            );
        }
    }
    assert!(
        squash(&transport).matches(".attempt(&url").count() == 1
            && send.matches(".attempt(&url").count() == 1
            && squash(attempt).matches("write_event(").count() == 1
            && squash(&transport)
                .matches("self.relay.send(endpoint,checked,budget,quorum)")
                .count()
                == 1,
        "a location's transport makes more than one attempt a relay",
    );
    // A location only one road carries, over its own permit.
    let changes = production("haven-core/src/nostr/mls/changes.rs");
    assert_callers(
        ".location_send(",
        &["nostr/mls/changes.rs: send_location_read"],
        "a location is let out from somewhere new",
    );
    assert_eq!(
        built("SendIntent::AppMessage {"),
        ["haven-core/src/nostr/mls/changes.rs: send_location_read"],
        "a location's intent is built somewhere new",
    );
    let sending = squash(
        fn_body(&changes, "pub async fn send_location_read(").expect("the record's own send"),
    );
    let guarded = sending
        .find("let_rows=LocationRows{store:host.store(),group,};")
        .expect("a location's record outlives its send");
    let made = sending
        .find("rt.send(SendIntent::AppMessage{")
        .expect("the send");
    assert!(
        guarded < made
            && sending.matches("rt.send(").count() == 1
            && !sending.contains("drop(_rows)")
            && !sending.contains("forget("),
        "a location's own send no longer ends its record on every way out: a send that \
         returned could be made again",
    );
    assert!(
        squash(block_after(&changes, "impl Drop for LocationRows<'_> {").as_str()).contains(
            "forrowinrows.iter().filter(|row|row.application_message().is_some()){\
             ifself.store.delete_outbound_fanout(row.message_id()).is_err(){"
        ),
        "a location's record is kept when its send ends",
    );
    // What a dead process left: deleted before the open's session sends, a
    // record and a queued one alike.
    assert_body(
        &changes,
        "pub(super) fn sweep_location_rows(",
        "{ for group in store.list_groups()? {
            for queued in store.list_queued_outbound_intents(&group)? {
                if matches!(queued.intent, SendIntent::AppMessage { .. }) {
                    store.delete_queued_outbound_intent(&queued.id)?; } } }
          for row in store.list_outbound_fanouts()? {
            if row.application_message().is_some() {
                store.delete_outbound_fanout(row.message_id())?; } }
          Ok(()) }",
        "an open keeps a location record another process began: a fix could be sent again, \
         after its user stopped sharing",
    );
    let open = production("haven-core/src/nostr/mls/open.rs");
    assert!(
        squash(fn_body(&open, "fn production() -> Self").expect("the open's passes"))
            .contains("every_open:vec![Box::new(|cx|changes::sweep_location_rows(cx.store)),"),
        "the sweep of location records is no longer every open's first step",
    );
}

/// The runtime that sends for a session, `marmot-session/src/runtime.rs`. Its
/// figures are private to it.
fn mdk_host_source() -> String {
    mdk_source("marmot-session/src/runtime.rs")
}

/// A file of MDK's, by its path under the crates directory of the checkout
/// cargo resolved the MDK crates this one links from.
fn mdk_source(file: &str) -> String {
    let metadata = cargo_graph::host_metadata();
    let manifest = metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|package| package["name"] == "transport-nostr-adapter")
        .and_then(|package| package["manifest_path"].as_str())
        .expect("the adapter is in the graph");
    let crates = std::path::Path::new(manifest)
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the MDK crates directory");
    std::fs::read_to_string(crates.join(file)).expect("read MDK's source")
}

/// The states MDK refuses a join in, which it names only in strings: what
/// `awaits_own_change` reads ("try again once your own change is through") and
/// what it must not (the quarantine that lasts until the next open). A plain
/// accept, which carries no consent, errs as `ActiveMember` for a staged commit
/// alone: five other sites are behind a consent, and the last stores the offer
/// first, which the ingest answers with a typed state instead.
#[test]
fn mdks_join_refusals_name_the_states_haven_reads() {
    let join = squash(&mdk_source("cgka-engine/src/group_lifecycle.rs"));
    let ingest = squash(&mdk_source("cgka-engine/src/message_processor/ingest.rs"));
    let states = squash(&mdk_source("traits/src/engine_state.rs"));
    let refused = "returnErr(rejoin_confirmation_required());";

    for guard in [
        "ifSha256::digest(group.epoch_authenticator().as_slice()).as_slice()!=local_state_token{",
        "ifold.pending_commit().is_some(){",
        "Err(StorageError::NotFound)ifconsent.is_some()=>{",
        "iftrusted_removal&&consent.is_some(){",
        "ifexpected_group!=&group_id||expected_token!=token{",
        "ifconsent.is_some()&&(!copy_is_member||group.unrecoverable){",
        "local_state_token,)),reinit_deferred:None,});",
    ] {
        assert!(join.contains(&format!("{guard}{refused}")), "{guard}");
    }
    assert_eq!(
        join.matches(refused).count(),
        7,
        "MDK asks for a rejoin's confirmation somewhere new"
    );
    assert!(ingest.contains(
        ".is_some_and(|rejoin|content_id.offered_by(rejoin))}){\
         Ok(IngestOutcome::LocalState{state:LocalIngestState::RejoinConfirmationRequired,})"
    ));
    assert!(join.contains(
        "fnrejoin_confirmation_required()->EngineError{EngineError::InvalidTransition(\
         cgka_traits::engine_state::InvalidTransition{from:\"ActiveMember\",to:\"JoinWelcome\","
    ));
    assert!(join.contains(
        "state.is_resolving_local_publish(){returnErr(EngineError::InvalidTransition(\
         cgka_traits::engine_state::InvalidTransition{from:state.name(),to:\"JoinWelcome\","
    ));
    assert!(join.contains("from:\"RewindRestoreFailed\",to:\"JoinWelcome\","));
    assert_eq!(
        join.matches("to:\"JoinWelcome\"").count(),
        3,
        "MDK refuses a join in a state Haven has not read"
    );
    assert!(states.contains("matches!(self,EpochState::PendingPublish(_)|EpochState::Merging(_))"));
    assert!(states.contains("EpochState::PendingPublish(_)=>\"PendingPublish\","));
    assert!(states.contains("EpochState::Merging(_)=>\"Merging\","));
    // And those are the ones Haven reads: the two a change of this device's is
    // in, `ActiveMember` for the one that is staged, and no quarantine.
    assert_body(
        &production("haven-core/src/nostr/mls/receive.rs"),
        "pub fn awaits_own_change(",
        "{ matches!(error, EngineError::InvalidTransition(refused)
            if refused.to == \"JoinWelcome\"
            && matches!(refused.from, \"ActiveMember\" | \"PendingPublish\" | \"Merging\")) }",
        "Haven reads other states of a refused join than MDK names",
    );
}

/// Three things of MDK's that Haven's handling of what the engine parks,
/// refuses and errs on rests on, each re-read at a bump.
///
/// The filtered read: Haven finds what a circle has parked raw with
/// `list_messages_in_states` (`hand_back_parked_input`), and counts on the
/// state filter being in SQL — without it each look decodes every row of the
/// circle's history — and on rows coming in insert order, the order they
/// arrived in. The streaming read is the same statement, stopped when its
/// visitor says so.
///
/// The admission rule: every commit at or above the circle's epoch enters
/// convergence before anything else is done with it. It is why the engine's
/// second mint of a leave (`ingest.rs`, beside the commit it applies there)
/// is not reached from a relay's delivery.
///
/// The record-then-err order: the engine stores an opened message's row and
/// its processed id, and asks `OpenMLS` to process it, in ONE transaction
/// that a refusal by `OpenMLS` does not roll back, so an error from there — a
/// generation further ahead than the forward distance, here a thousand —
/// leaves the engine holding its own record of the event. Haven ends its copy
/// on exactly that.
#[test]
fn mdks_visitor_admission_rule_and_record_before_processing_are_what_haven_counts_on() {
    let store = squash(&mdk_source(
        "storage-sqlite/src/protocol/storage/messages.rs",
    ));
    let read = |name: &str| -> String {
        let from = store
            .find(&format!("fn{name}("))
            .unwrap_or_else(|| panic!("MDK's SQLite store no longer has `{name}`"));
        let rest = &store[from..];
        rest[..rest[1..].find("fn").map_or(rest.len(), |next| next + 1)].to_owned()
    };
    let statement = read("state_filtered_message_sql");
    let visit = read("visit_messages_in_states");
    assert!(
        statement.contains("WHEREgroup_id=?1ANDstateIN({})ANDepoch>=?2)ORDERBYinsert_order\"")
            && read("list_messages_in_states")
                .contains("letsql=state_filtered_message_sql(states);")
            && visit.contains("letsql=state_filtered_message_sql(states);")
            && visit.contains("forrowinrows{if!visitor(decode_message_columns(")
            && visit.contains("{break;}"),
        "MDK's filtered read no longer filters by state in SQL, answers in insert order, or \
         stops when its visitor says so: re-read `hand_back_parked_input`",
    );
    assert!(
        squash(&mdk_source("traits/src/storage.rs")).contains(
            "fnvisit_messages_in_states(&self,group_id:&GroupId,states:&[MessageState],\
             at_or_after_epoch:EpochId,visitor:&mutdynFnMut(MessageRecord)->bool,)\
             ->StorageResult<()>"
        ),
        "the streaming read's signature changed",
    );

    let ingest = squash(&mdk_source("cgka-engine/src/message_processor/ingest.rs"));
    assert!(
        ingest.contains(
            "letcommit_should_enter_convergence=ifmsg_content_type==ContentType::Commit{\
             ifbelow_this_copys_history.is_some(){false}\
             elseifmsg_epoch>=current_epoch{true}else{"
        ) && ingest.contains(
            "ifcommit_should_enter_convergence{returnreported(\
             self.buffer_openmls_message_into_convergence("
        ),
        "MDK no longer sends every commit at or above the circle's epoch into convergence \
         first: re-read whether an ingest can now mint a leave for a relay's delivery",
    );
    let unit = ingest
        .find("letprocessed=matchself.storage.with_transaction(|storage|{")
        .expect("MDK no longer processes an opened message in one transaction");
    let recorded = ingest[unit..]
        .find("self.persist_openmls_wire_message_with_processed_transport_id_at(")
        .expect("the row and its processed id are no longer written in that transaction");
    let processed = ingest[unit + recorded..]
        .find(
            "letprocessed=matchmls_group.process_message(&provider,proto){Ok(processed)=>processed,",
        )
        .expect("the message is no longer processed after its record is written");
    let after = &ingest[unit + recorded + processed..];
    assert!(
        after
            .find("Err(error)=>returnOk(Err(error)),};")
            .is_some_and(|kept| kept < 400)
            && after.contains(
                "self.update_stored_message_state_reported_at(&msg.id,\
                 MessageState::Retryable,current_epoch,)?;\
                 returnErr(EngineError::Backend(format!("
            ),
        "MDK no longer records an opened message before it processes it, or no longer \
         answers an unclassified processing failure with an error over a kept record",
    );
    assert!(
        squash(&mdk_source("cgka-engine/src/wire_format.rs"))
            .contains("pubconstDEFAULT_MAXIMUM_FORWARD_DISTANCE:u32=1_000;"),
        "MDK's forward distance changed: the recipe a test errs the engine with changes too",
    );
}

/// What Haven's proposal read leaves out is what MDK never leaves a proposal
/// still to be committed in. `pending_proposal_in_window` holds a circle's
/// epoch repair back for a proposal it finds `Created` or `Retryable`, and
/// passes over a `Processed` one, because MDK marks a proposal `Processed`
/// only where a commit consumes it: a convergence pass accepts only what its
/// selected branch consumed, written in the transaction that applies that
/// branch, and the confirm of this device's own commit marks what it consumed
/// inside the transaction that merges it and writes the new epoch.
#[test]
fn mdk_marks_a_proposal_processed_only_where_a_commit_consumes_it() {
    let canonical = squash(&mdk_source("cgka-engine/src/canonicalization.rs"));
    assert!(
        canonical.matches("result.accepted_proposals.push(").count() == 1
            && canonical.contains(
                "}elseifcontext.selected_consumed_proposal_ids.contains(&message.message_id)\
                 {result.accepted_proposals.push(message.message_id.clone());}"
            ),
        "MDK's convergence now accepts a proposal its selected branch did not consume: \
         re-read `pending_proposal_in_window`",
    );
    let projection = mdk_source("cgka-engine/src/openmls_projection.rs");
    let apply = squash(
        fn_body(
            &projection,
            "fn apply_openmls_canonicalization_result_inner<S: StorageProvider>(",
        )
        .expect("MDK applies a pass in `apply_openmls_canonicalization_result_inner`"),
    );
    let replay = squash(
        fn_body(
            &projection,
            "fn process_openmls_messages_inner<S: StorageProvider>(",
        )
        .expect("MDK replays a pass in `process_openmls_messages_inner`"),
    );
    assert!(
        squash(&projection)
            .matches("persist_openmls_canonicalization_dispositions(storage,")
            .count()
            == 1
            && apply.matches("storage.with_transaction(|storage|{").count() == 1
            && apply
                .find("storage.with_transaction(|storage|{")
                .zip(apply.find("letoutput=process_openmls_messages_inner(storage,group_id,"))
                .is_some_and(|(unit, replayed)| unit < replayed)
            && apply
                .contains(")?;persist_openmls_canonicalization_dispositions(storage,result)?;Ok(")
            && replay.contains(
                "update_group_record_from_replay(storage,group_id,&output,&self_removed_slots,\
                 sibling_context,ReplayedRecord::Final,)?;"
            ),
        "MDK no longer writes a pass's dispositions with the group record they move",
    );
    let publish = squash(&mdk_source("cgka-engine/src/publish.rs"));
    let consumed = publish
        .find("crate::openmls_projection::mark_consumed_proposal_records_processed(")
        .expect("MDK's confirm no longer marks what its commit consumed");
    let begun = publish[..consumed]
        .rfind(".with_transaction(")
        .expect("the confirm no longer runs in one transaction");
    let written = publish[consumed..]
        .find("storage.put_group_with_roster(&g,")
        .expect("the confirm no longer writes the group record");
    let confirm = &publish[begun..consumed + written];
    assert!(
        publish
            .matches("mark_consumed_proposal_records_processed(")
            .count()
            == 1
            && confirm.matches(".with_transaction(").count() == 1
            && confirm.contains(".merge_pending_commit(&tx_provider)")
            && confirm.contains("g.epoch=EpochId(mls_group.epoch().as_u64());"),
        "MDK no longer marks what its own commit consumed in the transaction that merges it \
         and writes the new epoch",
    );
    let read = squash(
        fn_body(
            &production("haven-core/src/circle/manager.rs"),
            "fn pending_proposal_in_window(",
        )
        .expect("the repair's proposal read"),
    );
    assert!(
        read.contains(
            "if!matches!(stored.state,MessageState::Created|MessageState::Retryable){continue;}"
        ),
        "Haven's proposal read passes over another state than the one pinned here",
    );
}

/// What Haven tells the user as a change of a circle when it is dropped
/// (`changes_group`) is what MDK holds a circle's next convergence pass for:
/// a change of the group that needs an admin's authority. MDK's further kinds
/// belong to features Haven never uses, and no product code builds one; a
/// bump that adds a kind fails here, where it can be read and decided.
#[test]
fn a_change_of_a_circle_is_to_haven_what_it_is_to_mdk() {
    let kinds = |body: &str| -> Vec<String> {
        squash(body)
            .split("SendIntent::")
            .skip(1)
            .map(|rest| rest.split('{').next().unwrap_or_default().to_owned())
            .collect()
    };
    let mdk = mdk_source("cgka-engine/src/message_processor/mod.rs");
    let reserved = fn_body(&mdk, "pub(crate) fn is_fair_scheduled_intent(")
        .expect("`is_fair_scheduled_intent` is gone")
        .split_once("=> true,")
        .expect("the kinds MDK holds a pass for come first")
        .0;
    let reserved = kinds(reserved);
    let changes = production("haven-core/src/nostr/mls/changes.rs");
    let havens =
        kinds(fn_body(&changes, "const fn changes_group(").expect("`changes_group` is gone"));
    let unused = [
        "RecoverMembers",
        "ReplaceDeviceEntry",
        "ReplaceAccountEntry",
        "EnableAccountDevices",
        "LinkDevice",
        "UnlinkDevice",
        "RecordRemovedSlot",
        "ImportDeviceGroupRejections",
        "MarkDeviceGroupMoved",
    ];
    let mut known: Vec<&str> = havens.iter().map(String::as_str).chain(unused).collect();
    known.sort_unstable();
    let mut listed: Vec<&str> = reserved.iter().map(String::as_str).collect();
    listed.sort_unstable();
    assert_eq!(
        listed, known,
        "MDK holds a circle's next pass for other kinds of change than Haven tells its user",
    );
    for kind in unused
        .into_iter()
        .chain(["AddOwnAccountDevices", "RemoveOwnAccountDevices"])
    {
        assert_callers(
            &format!("SendIntent::{kind}"),
            // The group each intent is of: a match, which builds none.
            &["nostr/mls/host.rs: intent_group"],
            "a change is asked for that is dropped without a word",
        );
    }
}

/// The figures Security Rule 13's sending rules are written in. Changing one
/// changes what a relay is sent and how long a commit can hold a circle: it
/// is a decision, made here in the open, never a tweak beside the code.
/// Once a leave has ended, nothing is made for its circle and nothing is
/// sent to its relays, whether its MLS state is gone or kept for an
/// invitation held unanswered (tracker `T-LEAVE-FANOUT`). Every site that
/// could advance, change or send for a circle asks Haven's list of left
/// circles first, and a list that cannot be read counts every circle as left.
#[test]
fn nothing_is_made_or_sent_for_a_circle_the_user_left() {
    assert_callers(
        ".driven_group_ids(",
        &[
            "relay/catchup.rs: drive_circles",
            "relay/fanout.rs: resume",
            "relay/live_sync/processor.rs: drive_circles",
        ],
        "a drive walks the circles from somewhere new",
    );
    assert_callers(
        ".live_group_ids(",
        &[
            "circle/manager.rs: rejoin_offers",
            "nostr/mls/host.rs: driven_group_ids",
            "nostr/mls/host.rs: holding",
            "nostr/mls/host.rs: read_views",
            "nostr/mls/maintenance.rs: run_due_maintenance",
            "nostr/mls/maintenance.rs: run_maintenance",
            "nostr/mls/maintenance.rs: wait_ms",
            "nostr/mls/receive.rs: seed_stall_from_retained",
            "relay/fanout.rs: reroute_named",
            "relay/fanout.rs: route_standing",
        ],
        "every live circle, those the user left included, is listed somewhere new",
    );
    let notes = production("haven-core/src/nostr/mls/commit_notes.rs");
    assert_body(
        &notes,
        "fn left(",
        "{ self.left_groups().is_none_or(|left| left.contains(group)) }",
        "a list of left circles that cannot be read no longer counts every circle as left",
    );
    let host = production("haven-core/src/nostr/mls/host.rs");
    assert_body(
        &host,
        "fn left(",
        "{ self.host.notes.left(group) }",
        "a hold asks something else whether the user left a circle",
    );
    assert!(
        squash(fn_body(&host, "pub(super) async fn advance(").expect("advance"))
            .starts_with("{self.touch(Some(group));ifself.left(group){returnErr(NotMade::Left);}"),
        "a circle the user left is advanced",
    );
    assert!(
        squash(fn_body(&host, "fn admits(").expect("admits")).contains(
            "ifself.0.left(intent_group(intent)){returnErr(NotMade::Left);}matchowed_removal("
        ),
        "a change is made for a circle the user left",
    );
    assert!(
        squash(fn_body(&host, "fn removals_to_ask(").expect("removals_to_ask")).contains(
            "forgroupingroups{matchself.host.notes.left_groups(){\
             Some(left)if!left.contains(&group)=>{}Some(_)=>continue,\
             None=>{later=true;continue;}}"
        ),
        "a removal is asked again for a circle the user left, or given up unread",
    );
    let upkeep = production("haven-core/src/nostr/mls/maintenance.rs");
    let held = squash(fn_body(&upkeep, "fn held(").expect("held"));
    assert!(
        held.starts_with("{letSome(left)=self.notes().left_groups()else{returngroups.to_vec();};")
            && held.contains(".filter(|group|left.contains(group)||!caught_up.contains(*group))"),
        "a pass authors a self-update for a circle the user left",
    );
    let fanout = production("haven-core/src/relay/fanout.rs");
    assert!(
        squash(fn_body(&fanout, "pub async fn reinvite(").expect("reinvite"))
            .contains("!d.left(&record.group_id)&&!self.collided_now("),
        "an invitation is made again for a circle the user left",
    );
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    assert!(
        squash(fn_body(&transport, "fn barred(").expect("barred")).contains(
            "ifmatches!(&request.target,TransportPublishTarget::Group{group_id,..}\
             ifself.notes.left(group_id)){returnSome(matchclass{\
             Class::Location{..}=>Unsent::Declined,_=>Unsent::Held,});}matchclass{"
        ),
        "something is sent to the relays of a circle the user left",
    );
}

#[test]
fn rule13_fanout_constants_are_pinned() {
    use haven_core::relay::fanout::{
        BUSY_RETRY_MS, FOLD_BUDGET_MS, LEAVE_BOUND_MS, LOCATION_SEND_MS, RESUME_BUDGET_MS,
        ROW_BUDGET_MS,
    };
    let transport = production("haven-core/src/relay/runtime_transport.rs");
    let flat = squash(&transport);
    for (declaration, rule) in [
        (
            "constAMBIGUOUS_RETRY_BASE:Duration=Duration::from_secs(30);",
            "a relay whose answer proved nothing is asked again after 30 s, doubling",
        ),
        (
            "constRETRY_MAX:Duration=Duration::from_hours(1);",
            "no relay waits longer than an hour for its next attempt",
        ),
        (
            "constUNAVAILABLE_RETRY:Duration=Duration::from_secs(5);",
            "a relay that could not be reached is asked again after 5 s",
        ),
        (
            "constUNAVAILABLE_PROMPT_CALLS:u32=3;",
            "... three times, then as an ambiguous one",
        ),
        (
            "constRATE_LIMITED_RETRY_BASE:Duration=Duration::from_mins(1);",
            "a relay that said \"not now\" waits a minute, doubling",
        ),
        (
            "constRATE_LIMITED_JITTER_DIVISOR:u32=4;",
            "... stretched by up to a quarter",
        ),
        (
            "constREFUSED_COMMIT_BASE:Duration=Duration::from_mins(1);",
            "a commit refused for authentication holds its circle's next one a minute, doubling",
        ),
        (
            "constWELCOME_LIFE_SECS:u64=95*3_600;",
            "a Welcome is never sent once 95 hours have passed since its wrap was dated",
        ),
        (
            "constCHANGE_BUDGET:Budget=Budget{dial:CONNECTION_TIMEOUT,\
             answer:Duration::from_secs(10),grace:Duration::ZERO,paced:true,};",
            "one attempt of a commit is the connect and ten seconds",
        ),
        (
            "constLOCATION_BUDGET:Budget=Budget{dial:CONNECTION_TIMEOUT,\
             answer:LOCATION_ACK_WINDOW,grace:Duration::from_secs(1),paced:false,};",
            "a location's one attempt is the connect and its `OK` window, and is never paced",
        ),
        (
            "constFIRST_SEND_ROOM:Duration=\
             CHANGE_BUDGET.dial.saturating_add(CHANGE_BUDGET.answer);",
            "nothing is sent first with less of a wake left than its longest attempt",
        ),
    ] {
        assert!(
            flat.contains(declaration),
            "`{declaration}` is no longer declared: {rule}"
        );
    }
    assert!(
        production("haven-core/src/relay/manager.rs")
            .contains("pub const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);"),
        "a relay's connect is no longer given five seconds",
    );
    // A location's one send: the connect and the window.
    assert_eq!(LOCATION_SEND_MS, 10_000);
    // A call waits five seconds before it asks again for an engine another
    // caller holds.
    assert_eq!(BUSY_RETRY_MS, 5_000);
    // A wake begins no more than it can end: one attempt and six settle
    // windows, and two of those for a whole pass.
    assert_eq!(FOLD_BUDGET_MS, 6 * 1_000);
    assert_eq!(ROW_BUDGET_MS, 15_000 + FOLD_BUDGET_MS);
    assert_eq!(RESUME_BUDGET_MS, 2 * ROW_BUDGET_MS);
    // A leave no relay took ends on this device alone after a day.
    assert_eq!(LEAVE_BOUND_MS, 24 * 60 * 60 * 1_000);

    // How many acknowledgements end a send, the count MDK freezes into its
    // record: a change is confirmed on the first, and a location is asked of
    // every relay of its circle.
    assert_eq!(
        squash(
            fn_body(
                &transport,
                "fn required_acks(&self, target: &TransportPublishTarget)"
            )
            .expect("the routing policy answers `required_acks`")
        ),
        "{matchtarget{TransportPublishTarget::Group{transport_group_id,endpoints,..}\
         ifself.relay.gate.location_for(transport_group_id).is_some()=>endpoints.len(),_=>1,}}",
        "a commit's record no longer freezes one acknowledgement, or a location's every relay",
    );
}

/// The figures of MDK's sending rules Haven copied by value, or states its
/// own promises in, are still MDK's. A bump that moves one fails here, where
/// the difference can be read and decided, instead of leaving Haven pacing by
/// a number nobody chose.
#[test]
fn mdk_fanout_pacing_constants_have_not_drifted() {
    let source = mdk_host_source();
    for declaration in [
        // Haven's own waits, `AMBIGUOUS_RETRY_BASE`, `RETRY_MAX` and
        // `UNAVAILABLE_RETRY` (`rule13_fanout_constants_are_pinned`).
        "const FROZEN_FANOUT_AMBIGUOUS_RETRY_BASE_MS: u64 = 30 * 1_000;",
        "const FROZEN_FANOUT_AMBIGUOUS_RETRY_MAX_MS: u64 = 60 * 60 * 1_000;",
        "const FROZEN_FANOUT_UNAVAILABLE_RETRY_BASE_MS: u64 = 5 * 1_000;",
        "const FROZEN_FANOUT_UNAVAILABLE_RETRY_MAX_MS: u64 = 60 * 60 * 1_000;",
        // What Rule 13 promises of the runtime: a confirmed commit is offered
        // to the circle's other relays for a day, and a commit no relay holds
        // is given up ten minutes after its first attempt at the earliest.
        "const TRANSPORT_FANOUT_RETENTION_SECS: u64 = 24 * 60 * 60;",
        "const FROZEN_FANOUT_SECONDARY_RETENTION_MS: u64 = TRANSPORT_FANOUT_RETENTION_SECS * 1_000;",
        "const PENDING_COMMIT_READ_BACK_AFTER_MS: u64 = 10 * 60 * 1_000;",
    ] {
        assert!(
            source.contains(declaration),
            "MDK's runtime no longer declares `{declaration}`",
        );
    }
    // A failed confirm is asked again only on a transient error, four
    // attempts in all, on both ways to one.
    for confirm in [
        "async fn confirm_published_retrying(",
        "async fn confirm_published_fanout_retrying(",
    ] {
        let body = fn_body(&source, confirm).unwrap_or_else(|| panic!("`{confirm}` is gone"));
        assert!(
            body.contains("const MAX_CONFIRM_ATTEMPTS: u32 = 4;")
                && body.contains(
                    "Err(e) if e.is_transient() && attempt + 1 < MAX_CONFIRM_ATTEMPTS =>"
                ),
            "MDK's `{confirm}` no longer retries a confirm on a transient error alone, four \
             times in all",
        );
    }
}

/// The largest commit Haven sends to a relay whose limit it does not know is
/// MDK's own floor, mirrored by value because Haven does not depend on the
/// crate that declares it.
#[test]
fn havens_commit_floor_is_mdks() {
    assert!(
        mdk_source("transport-nostr/src/known_limits.rs")
            .contains("pub const COMMIT_SIZE_FLOOR_BYTES: usize = 128 * 1024;"),
        "MDK's commit floor moved: read it, then move `COMMIT_SIZE_FLOOR`",
    );
    assert!(
        production("haven-core/src/relay/runtime_transport.rs")
            .contains("pub(crate) const COMMIT_SIZE_FLOOR: usize = 128 * 1024;"),
        "Haven's commit floor is no longer MDK's",
    );
}

/// Haven classes a relay's `auth-required:` as its final refusal; MDK's own
/// relay client, which Haven does not compile in, classes it as retryable.
/// The day it stops, the rule Haven keeps beside MDK's can go.
#[test]
fn mdks_anonymous_auth_required_is_still_retryable() {
    assert!(
        squash(&mdk_source("transport-nostr-adapter/src/sdk_client.rs")).contains(
            "TransportEndpointRejectionCategory::RateLimited\
             |TransportEndpointRejectionCategory::AuthRequired=>{\
             TransportEndpointFailureKind::RetryableUnavailable}"
        ),
        "MDK no longer classes an anonymous `auth-required:` as retryable: re-read tracker \
         T-AUTH-TERMINAL",
    );
    assert!(
        squash(
            fn_body(
                &production("haven-core/src/relay/runtime_transport.rs"),
                "fn failure_of(",
            )
            .expect("fn failure_of")
        )
        .contains(
            "Answer::Refused{category,..}=>(ifcategory==RateLimited{RetryableUnavailable}\
             else{TerminalRejected},"
        ),
        "a relay's refusal, `auth-required:` included, is no longer final to Haven",
    );
}
