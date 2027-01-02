//! Sync-cursor integrity against UNAUTHENTICATED input, in BOTH receive planes.
//!
//! # What these gates pin
//!
//! A circle's `nostr_group_id` is the `#h` tag of every one of its `kind:445`s,
//! so it is public to any relay observer. Anyone who has seen one can re-wrap
//! that ciphertext into a fresh event, signed by a throwaway key, carrying a
//! `created_at` of their choosing. Such an event opens its outer AEAD (same
//! ciphertext, same exporter secret) and authenticates the genuine inner MLS
//! message, so the engine returns a clean verdict: **no receive-side check
//! binds the outer envelope's `created_at` to the inner message the engine
//! authenticates**, for any outcome.
//!
//! The persisted per-circle cursor decides where every later REQ starts
//! (`since_for_stream`), so a cursor one event could move would strand every
//! legitimate event below it, across restarts. A stranded location merely ages
//! out; a stranded COMMIT breaks the epoch chain.
//!
//! So neither plane derives an advance from an event. Each anchors on a LOCAL
//! clock reading taken when its observation window opened — the catch-up
//! fetch's open time, the live subscription's REQ time — and only ever redeems
//! that anchor once the window is known complete (`EOSE` in the live plane, a
//! non-truncated fetch from a reachable relay in the catch-up plane). Event
//! timestamps enter in one direction only: an event that could not be APPLIED
//! holds the anchor at or below itself.
//!
//! The NIP-40 `expiration` tag is no screen either (receivers must not judge
//! validity by it, Marmot `transports/nostr.md:190-192`): an expired re-wrap
//! reaches the engine exactly like an unexpired one, and the gates below say
//! so.
//!
//! So every gate below comes in a matched pair:
//!
//! * a forgery — expired or not — moves NO cursor, whatever the engine made of
//!   it; and
//! * the plane still advances on its own trusted signal, so the first half is
//!   the anchor refusing to take a remote number and not a cursor that never
//!   advances at all.
//!
//! # The hold-back side, and where the classification boundary sits
//!
//! Hold-backs are the one place a remote `created_at` still enters, so they get
//! the same treatment from the other direction. An envelope the PURE PRE-ENGINE
//! parse cannot read (a second `#h` tag is enough, and a NIP-01 `#h` filter
//! matches such an event on either value) is a pre-authentication rejection: it
//! neither advances the cursor nor holds it, because it can be minted for free,
//! in bulk, by anyone who has seen the circle's public routing id. Content the
//! engine itself proves invalid (not base64) is its terminal verdict and holds
//! nothing either. A hard ENGINE-side failure — the engine took the message and
//! a storage write failed mid-ingest — still holds, because something on the
//! authenticated path is genuinely unresolved there. All three are gated below,
//! in both planes; the accepted cost of skipping the first class is recorded at
//! [`GroupProcessOutcome::RejectedBeforeAuth`].
//!
//! # Why the catch-up plane's expired case is NOT end-to-end here
//!
//! nostr-sdk's pool drops an expired event a relay still serves before any
//! subscriber sees it (`docs/MDK_UPSTREAM_TRACKER.md` T-NIP40-POOL), and the
//! in-process relay's own store refuses to keep one. The live plane's expired
//! cases therefore hand the event to the processor directly, and the catch-up
//! plane's `ingest_one` classification and cursor arithmetic are unit-tested in
//! `src/relay/catchup.rs`; the end-to-end sweep gates below cover everything a
//! conformant relay CAN deliver — including the un-expired re-wrap.

mod catchup_world;
mod helpers;

use std::sync::Arc;

use catchup_world::{circle_of, dated, sweep_over, OnlyLoopback, SeededRelay};
use haven_core::nostr::mls::event_to_transport_message;
use haven_core::nostr::mls::storage::set_stored_message_write_fault_for_test;
use haven_core::nostr::mls::types::{GroupId, MessageState};
use haven_core::relay::live_sync::planes::group::group_filter;
use haven_core::relay::live_sync::{
    group_cursor_stream, EngineProcessor, EventBus, GroupProcessOutcome,
};
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::RelayManager;
use haven_core::util::unix_now_secs as now_secs;
use helpers::drive::{epoch, ngid, sealed_by, stage_relays};
use helpers::stranded::{mls_db, state_of, unopenable_at};
use helpers::{CircleFixture, CircleMember};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Tag, Timestamp};

// ============================================================================
// Fixture
// ============================================================================

/// Alice (admin) + Bob as real co-members, each with their own MLS store. Both
/// members' convergence windows end by themselves, as a device's do.
struct TwoMemberCircle {
    alice: CircleMember,
    bob: CircleMember,
    group: GroupId,
    nostr_group_id: [u8; 32],
    _loopback: OnlyLoopback,
}

impl TwoMemberCircle {
    async fn on(relay: &str) -> Self {
        let CircleFixture { members, group } = circle_of(
            vec![CircleMember::running(), CircleMember::running()],
            &[relay],
        )
        .await;
        let [alice, bob] =
            <[CircleMember; 2]>::try_from(members).unwrap_or_else(|_| panic!("two members"));
        Self {
            nostr_group_id: ngid(&alice, &group),
            alice,
            bob,
            group,
            _loopback: OnlyLoopback,
        }
    }

    /// The circle's PUBLIC routing id — the `#h` of every one of its kind-445s,
    /// and the key both planes anchor cursors by.
    fn group_hex(&self) -> String {
        hex::encode(self.nostr_group_id)
    }

    fn cursor_stream(&self) -> String {
        group_cursor_stream(&self.group_hex())
    }

    fn alice_cursor(&self) -> Option<i64> {
        self.alice
            .circle
            .read_sync_cursor(&self.cursor_stream())
            .expect("cursor read")
    }

    /// Plants a known cursor value so a later read distinguishes "held" from
    /// "never written" — a `None`-vs-`None` assertion would pass even if the
    /// advance had been deleted outright.
    fn seed_alice_cursor(&self, ms: i64) {
        self.alice
            .circle
            .advance_sync_cursor(&self.cursor_stream(), ms)
            .expect("seed cursor");
        assert_eq!(
            self.alice_cursor(),
            Some(ms),
            "precondition: the seed must be readable back"
        );
    }

    /// The live plane's processor over Alice's session, and no connection.
    fn alice_processor(&self) -> EngineProcessor {
        EngineProcessor::new(Arc::clone(&self.alice.circle), EventBus::new())
    }

    /// Arms or disarms a storage write failure inside Alice's engine: while
    /// armed, an ingest the engine has taken fails with a hard error.
    fn alice_write_fault(&self, armed: bool) {
        let (db, key) = mls_db(self.alice.dir.path());
        set_stored_message_write_fault_for_test(&db, &key, armed).expect("set the write fault");
    }

    /// A genuine, MLS-authenticated `kind:445` location from Bob — the event
    /// anyone may OBSERVE on the relay.
    async fn bob_location(&self, lat: f64) -> Event {
        sealed_by(&self.bob, &self.group, lat).await
    }
}

/// A circle for the live plane's tests, which hand the processor its events:
/// its one relay keeps what the members send.
async fn live_circle() -> (ScriptedRelay, TwoMemberCircle) {
    let relay = ScriptedRelay::start();
    let fx = TwoMemberCircle::on(relay.url()).await;
    (relay, fx)
}

/// A circle on a relay whose store the test writes, and the pool Alice sweeps
/// it over.
async fn swept_circle() -> (SeededRelay, TwoMemberCircle, RelayManager) {
    let relay = SeededRelay::run().await;
    let fx = TwoMemberCircle::on(&relay.url).await;
    (relay, fx, RelayManager::new())
}

// ============================================================================
// The forgery
// ============================================================================

/// [`dated`] with an `expiration` an hour past: an OBSERVED genuine `kind:445`
/// re-wrapped under a throwaway key with a `created_at` of anyone's choosing.
///
/// The outer ciphertext is copied verbatim off the relay, the `#h` routing tag
/// is the circle's public `nostr_group_id`, and the signing key is a fresh key
/// belonging to nobody: whoever does it is not a member and holds no MLS
/// secret. The expiration is far beyond any plausible clock-skew grace, so no
/// test here encodes the exact grace constant.
fn expired(observed: &Event, created_at_secs: i64) -> Event {
    let mut tags: Vec<Tag> = observed
        .tags
        .iter()
        .filter(|tag| {
            tag.as_slice()
                .first()
                .is_none_or(|name| name != "expiration")
        })
        .cloned()
        .collect();
    tags.push(Tag::expiration(stamp(now_secs() - 3600)));
    EventBuilder::new(observed.kind, observed.content.clone())
        .tags(tags)
        .custom_created_at(stamp(created_at_secs))
        .finalize(&Keys::generate())
        .expect("re-sign the observed ciphertext")
}

/// A `kind:445` routed at the circle's public `#h` that carries a SECOND `h`
/// tag, dated `created_at_secs`.
///
/// The cheapest reachable unparseable envelope, and a real wire shape rather
/// than a synthetic one: a NIP-01 `#h` filter matches an event on ANY of its
/// `h` values, so a conformant relay delivers this to a device subscribed on
/// the first one — while the pure pre-engine transport parse refuses it
/// ("exactly one h tag") before the engine, the signature, or any key material
/// is involved. Minting it needs nothing but the circle's public routing id.
fn malformed_445(h: &str, created_at_secs: i64) -> Event {
    EventBuilder::new(Kind::MlsGroupMessage, "b3BhcXVl")
        .tags(vec![
            Tag::parse(["h", h]).unwrap(),
            Tag::parse(["h", &hex::encode([0x11u8; 32])]).unwrap(),
        ])
        .custom_created_at(stamp(created_at_secs))
        .finalize(&Keys::generate())
        .expect("sign a malformed 445")
}

/// A `kind:445` whose ENVELOPE is well formed but whose `content` is not
/// base64 — so the pre-engine parse succeeds and the ENGINE judges it:
/// terminally, since no later context can make such bytes valid.
fn undecodable_445(h: &str, created_at_secs: i64) -> Event {
    EventBuilder::new(Kind::MlsGroupMessage, "!!!!not-base64!!!!")
        .tags(vec![Tag::parse(["h", h]).unwrap()])
        .custom_created_at(stamp(created_at_secs))
        .finalize(&Keys::generate())
        .expect("sign an engine-unprocessable 445")
}

fn stamp(secs: i64) -> Timestamp {
    Timestamp::from(u64::try_from(secs).expect("a date after 1970"))
}

fn secs_of(event: &Event) -> i64 {
    i64::try_from(event.created_at.as_secs()).unwrap()
}

// ============================================================================
// Live-sync plane (EngineProcessor)
// ============================================================================

/// A forged 445 whose `expiration` has passed reaches the engine like any other
/// re-wrap, and moves the persisted cursor NOWHERE.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_forged_expired_445_does_not_move_the_cursor() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();
    // A live REQ generation, so this circle CAN advance — otherwise every
    // assertion below would hold vacuously.
    processor.note_subscription_opened(&fx.group_hex(), now_secs());

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);

    let observed = fx.bob_location(52.370_216).await;
    // The attacker dates the forgery at "now": every genuine event that arrived
    // while this device was offline sits BELOW it, and would be buried.
    let forged = expired(&observed, now_secs());

    let outcome = processor
        .process_group_event(&forged, &fx.nostr_group_id)
        .await;

    assert_eq!(
        outcome,
        GroupProcessOutcome::Applied,
        "the expiration tag is not a screen: the re-wrapped ciphertext is a \
         member's own, seen here for the first time, so the engine applies it"
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "an unauthenticated envelope must not move the cursor one millisecond"
    );
}

/// THE OTHER HALF: the byte-identical re-wrap MINUS the `expiration` tag reaches
/// the engine, opens under the real exporter secret, authenticates as a genuine
/// inner MLS message — and must STILL move no cursor.
///
/// The engine's verdict is honest and says nothing at all about the outer
/// `created_at` the sender chose; only the subscription's own EOSE anchor may
/// move the cursor.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_the_same_forgery_without_the_expiration_tag_moves_no_cursor() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();
    processor.note_subscription_opened(&fx.group_hex(), now_secs());

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);

    let observed = fx.bob_location(52.370_216).await;
    // Dated at "now", far above the seeded floor: every genuine event that
    // arrived while the device was offline sits below it.
    let unexpired = dated(&observed, stamp(now_secs()));

    let outcome = processor
        .process_group_event(&unexpired, &fx.nostr_group_id)
        .await;

    assert!(
        matches!(
            outcome,
            GroupProcessOutcome::Applied | GroupProcessOutcome::Stale
        ),
        "precondition: this forgery really does reach the engine and get a clean \
         verdict ({outcome:?}) — that is what makes the cursor assertion below \
         the interesting one",
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "an engine verdict is not evidence about the OUTER created_at: nothing \
         binds the two, so no delivered event may advance the cursor",
    );
}

/// The OTHER direction a forgery could attack: an expired forgery must not HOLD
/// the cursor back either.
///
/// Hold-backs exist for events that were delivered but not applied, and they are
/// deliberately allowed to take a remote `created_at` — lowering the advance is
/// safe. An expired re-wrap of a member's ciphertext is applied, so there is
/// nothing to come back for. If it held, one forged 445 dated far in the past
/// would pin the circle's cursor for the whole subscription generation — the
/// same denial the advance-side fix exists to prevent, bought from the other
/// end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_forged_expired_445_cannot_hold_the_cursor_back_either() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    let observed = fx.bob_location(1.0).await;
    // Expired AND dated well below the anchor, so a hold-back would be visible.
    let forged = expired(&observed, now_secs() - 5400);
    assert_eq!(
        processor
            .process_group_event(&forged, &fx.nostr_group_id)
            .await,
        GroupProcessOutcome::Applied,
        "precondition: the expired forgery reached the engine and was applied"
    );

    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(opened_at * 1000),
        "the expired event must contribute nothing in EITHER direction — the \
         generation still redeems its full anchor",
    );
}

/// A member can stamp a past `expiration` on a genuine commit, and every
/// conformant peer applies it: receivers must not judge validity by the tag
/// (Marmot `transports/nostr.md:190-192`), and a device that dropped it would
/// stall one epoch behind its circle. Handed to the live plane's processor
/// directly, because nostr-sdk's pool drops an expired event before any
/// subscriber sees it (`docs/MDK_UPSTREAM_TRACKER.md` T-NIP40-POOL); the
/// processor is where Haven's own judgement is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commit_with_forged_expiration_is_still_applied() {
    let (relay, fx) = live_circle().await;
    let second = ScriptedRelay::start();
    let before = epoch(&fx.bob, &fx.group);
    let commit = fx
        .alice
        .circle
        .update_relays_for_test(
            &fx.group,
            &[relay.url().to_string(), second.url().to_string()],
        )
        .await
        .expect("alice makes a relay-list commit");
    let forged = expired(&commit, now_secs());

    let processor = EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new());
    assert_eq!(
        processor
            .process_group_event(&forged, &fx.nostr_group_id)
            .await,
        GroupProcessOutcome::Applied
    );
    assert_eq!(
        (epoch(&fx.bob, &fx.group), epoch(&fx.alice, &fx.group)),
        (before + 1, before + 1),
        "bob converges on the commit"
    );
}

/// The anti-vacuity control for both gates above: the plane DOES advance, on the
/// signal it actually trusts — the relay's end-of-stored-events for the open
/// REQ, redeemed against the LOCAL instant that REQ was issued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_eose_advances_the_cursor_to_the_req_open_time() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);

    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);
    assert!(
        processor.note_end_of_stored_events(&fx.group_hex()),
        "EOSE on an open generation must be redeemed"
    );

    assert_eq!(
        fx.alice_cursor(),
        Some(opened_at * 1000),
        "the advance is the REQ's own open time — a local clock reading no relay \
         or event author can influence",
    );
}

/// A genuine, MLS-authenticated peer location is applied — and still does not
/// move the cursor by itself. The advance is the EOSE anchor's alone.
///
/// "The engine applied it" is a statement about the INNER message, and the
/// cursor is a statement about the OUTER timeline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_genuine_peer_location_is_applied_but_does_not_move_the_cursor() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    let loc_event = fx.bob_location(52.370_216).await;
    assert_eq!(
        processor
            .process_group_event(&loc_event, &fx.nostr_group_id)
            .await,
        GroupProcessOutcome::Applied,
        "precondition: the engine really applied it"
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "even a genuine application message moves no cursor on its own"
    );

    // ...and the generation's own EOSE still advances normally afterwards, so
    // this is a redirection of the signal, not its removal.
    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(fx.alice_cursor(), Some(opened_at * 1000));
}

/// A genuine engine `Buffered` HOLDS the generation's advance at itself, so the
/// un-applied message is re-requested.
///
/// Produced the way the engine actually produces one — Alice stages a commit and
/// does not confirm it, so her group sits in the publish-before-apply transition
/// and inbound traffic is buffered rather than applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_buffered_message_holds_the_cursor_below_itself() {
    let (relay, fx) = live_circle().await;
    let second = ScriptedRelay::start();
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    // Stage a commit no relay answers for, so it stays pending (Rule 13).
    let _pending = stage_relays(&fx.alice, &fx.group, &relay, &[relay.url(), second.url()]).await;

    // The buffered event is dated an HOUR below the REQ open time (only the
    // outer envelope is re-wrapped; the ciphertext, and so the engine's verdict,
    // is untouched). Without that separation the hold-back and the raw anchor
    // would land in the same second and the assertion below would hold whether
    // or not the hold-back existed at all.
    let observed = fx.bob_location(48.85).await;
    let buffered_secs = now_secs() - 3600;
    let loc_event = dated(&observed, stamp(buffered_secs));
    let outcome = processor
        .process_group_event(&loc_event, &fx.nostr_group_id)
        .await;

    assert_eq!(
        outcome,
        GroupProcessOutcome::Buffered,
        "precondition: this must really be the engine buffering — otherwise the \
         cursor assertion below proves nothing"
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "a buffered message must not advance the cursor on delivery"
    );

    // The generation's EOSE is now capped at the buffered event, never at the
    // REQ open time, so the next REQ comes back for it.
    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(buffered_secs * 1000),
        "the un-applied event must cap the advance at itself, not let the anchor \
         redeem its full {opened_at} s",
    );
}

/// THE CLASSIFICATION BOUNDARY, live plane: a hard ENGINE-side ingest failure
/// still holds its generation back, and must never be reclassified as a
/// pre-authentication rejection.
///
/// The event is a genuine co-member location — well formed, validly signed,
/// authenticated by the engine — whose ingest a storage write failure aborts.
/// Something at this position has therefore been *looked at by the
/// authenticated path* and left unresolved, so the conservative reading is the
/// only safe one: hold, and re-request at the cost of a wider window.
///
/// Widening the `Malformed` screen to swallow this class is what the whole
/// design forbids: it would turn every engine-side failure into a SKIP, which
/// is the primitive the cursor contract exists to deny.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_an_engine_side_failure_holds_the_cursor_below_itself() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    // Dated an hour below the anchor so the hold-back is unmistakable.
    let failed_secs = now_secs() - 3600;
    let observed = fx.bob_location(48.85).await;
    let genuine = dated(&observed, stamp(failed_secs));
    assert!(
        event_to_transport_message(&genuine).is_ok(),
        "precondition: the ENVELOPE parses, so what follows is the engine \
         failing, not a pre-auth screen firing"
    );

    fx.alice_write_fault(true);
    let outcome = processor
        .process_group_event(&genuine, &fx.nostr_group_id)
        .await;
    fx.alice_write_fault(false);
    assert_eq!(
        outcome,
        GroupProcessOutcome::Unprocessable,
        "an engine-side ingest failure must stay `Unprocessable`, never be \
         reclassified as a pre-authentication rejection"
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "an unprocessable event advances nothing on delivery"
    );

    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(failed_secs * 1000),
        "and it caps the generation's anchor at itself rather than letting it \
         redeem its full {opened_at} s",
    );
}

/// Content the engine proves invalid is its TERMINAL verdict: it neither
/// advances the cursor on delivery nor holds the generation back.
///
/// Non-base64 content is `Ignored { InvalidEncoding }` — no later
/// epoch, snapshot or repair can make those bytes valid, so holding for a
/// redelivery would only let anyone who has seen the circle's routing id pin
/// its cursor with bytes they minted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_an_undecodable_445_is_the_engines_terminal_verdict_and_holds_nothing() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    let minted_secs = now_secs() - 3600;
    let junk = undecodable_445(&fx.group_hex(), minted_secs);
    assert!(
        event_to_transport_message(&junk).is_ok(),
        "precondition: the envelope parses, so the verdict below is the engine's"
    );
    assert_eq!(
        processor
            .process_group_event(&junk, &fx.nostr_group_id)
            .await,
        GroupProcessOutcome::Stale,
        "the engine judged it, terminally"
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "it moves no cursor on delivery"
    );

    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(opened_at * 1000),
        "and it holds nothing: the anchor redeems its full open time"
    );
}

/// THE RESIDUAL STALL LEVER: an envelope the pre-engine parse cannot
/// read moves the cursor NOWHERE — and, unlike an engine-side failure, holds it
/// nowhere either.
///
/// Minting one costs an attacker nothing but the circle's public `#h`, and it
/// needs no observed ciphertext at all (contrast [`expired`]) — so if this held,
/// one event dated far in the past would pin the circle's cursor for the whole
/// subscription generation, and a trickle of them would pin it indefinitely.
///
/// The accepted cost of skipping: a genuine peer emitting an unparseable commit
/// is stepped over rather than stalled on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_malformed_445_neither_advances_the_cursor_nor_holds_it() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    // Dated an hour BELOW the anchor, so a hold-back would be plainly visible in
    // the post-EOSE cursor.
    let minted_secs = now_secs() - 3600;
    let malformed = malformed_445(&fx.group_hex(), minted_secs);
    assert!(
        event_to_transport_message(&malformed).is_err(),
        "precondition: this envelope must really fail the PRE-ENGINE parse — \
         otherwise this test is just re-asserting the engine boundary"
    );

    assert_eq!(
        processor
            .process_group_event(&malformed, &fx.nostr_group_id)
            .await,
        GroupProcessOutcome::RejectedBeforeAuth,
        "an unparseable envelope is a pre-authentication rejection: it was \
         SIGNED that way, and nothing here has been authenticated"
    );
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "it must not move the cursor one millisecond"
    );

    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(opened_at * 1000),
        "and it must not hold the generation back either — the anchor still \
         redeems its full open time",
    );
}

/// Legitimate progress is untouched by the screen above: an inbound event that
/// really is un-applied still holds, in the SAME generation that also saw a
/// malformed one.
///
/// Without this pairing, `livesync_a_malformed_445_neither_advances_the_cursor_nor_holds_it`
/// would pass just as well if hold-backs had been disabled outright.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_malformed_445_does_not_disarm_a_real_hold_back() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    // The malformed one is the OLDER of the two, so if it could hold, it would
    // win the `min` and be visible in the final cursor.
    let malformed_secs = now_secs() - 5400;
    let engine_fail_secs = now_secs() - 3600;
    assert_eq!(
        processor
            .process_group_event(
                &malformed_445(&fx.group_hex(), malformed_secs),
                &fx.nostr_group_id,
            )
            .await,
        GroupProcessOutcome::RejectedBeforeAuth,
    );
    let observed = fx.bob_location(48.85).await;
    let genuine = dated(&observed, stamp(engine_fail_secs));
    fx.alice_write_fault(true);
    let outcome = processor
        .process_group_event(&genuine, &fx.nostr_group_id)
        .await;
    fx.alice_write_fault(false);
    assert_eq!(outcome, GroupProcessOutcome::Unprocessable);
    // And one after it: nothing a stranger sends lifts a hold that stands.
    assert_eq!(
        processor
            .process_group_event(
                &malformed_445(&fx.group_hex(), now_secs() - 60),
                &fx.nostr_group_id,
            )
            .await,
        GroupProcessOutcome::RejectedBeforeAuth,
    );

    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(engine_fail_secs * 1000),
        "the genuine hold-back must still cap the generation — and at ITS \
         timestamp, not at the older malformed event's",
    );
}

/// The window anchor may not push the cursor past the local clock either.
///
/// A relay accepts a `created_at` up to ~`now + 900 s`, and a co-member whose
/// clock runs fast needs no relay's cooperation at all. A cursor parked in the
/// future is not merely cosmetic: `since_for_stream` caps the derived REQ floor
/// at `now`, so for the whole duration of the skew every fetch floor sits at
/// `now` and catch-up degrades to "only what is published after each fetch".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_a_future_dated_event_cannot_push_the_cursor_past_now() {
    let (_relay, fx) = live_circle().await;
    let processor = fx.alice_processor();

    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);
    let opened_at = now_secs();
    processor.note_subscription_opened(&fx.group_hex(), opened_at);

    let observed = fx.bob_location(1.0).await;
    // Inside a spec-conformant relay's forward tolerance, so this is reachable
    // without a malicious relay at all.
    let future = now_secs() + 900;
    let event = dated(&observed, stamp(future));

    let outcome = processor
        .process_group_event(&event, &fx.nostr_group_id)
        .await;
    assert!(
        matches!(
            outcome,
            GroupProcessOutcome::Applied | GroupProcessOutcome::Stale
        ),
        "precondition: the engine authenticates this one ({outcome:?})",
    );
    assert!(processor.note_end_of_stored_events(&fx.group_hex()));

    let after = now_secs();
    let cursor = fx.alice_cursor().expect("the cursor advanced");
    assert!(
        cursor <= after * 1000,
        "the cursor must be clamped to the local clock; got {cursor} ms for an \
         event dated {future} s"
    );
    // The exact value, not a band. The live plane's anchor is the REQ open time
    // captured at `note_subscription_opened`, so that — and only that — is what
    // this generation's EOSE may redeem, however long the MLS work above took
    // and whatever timestamp the event carried. A lower bound read off the clock
    // any later than `opened_at` would be asserting an advance PAST the window's
    // own open time, which is precisely the unsound claim this module refuses:
    // events published in the interval were never requested, so nothing has
    // earned the right to declare them delivered.
    assert_eq!(
        cursor,
        opened_at * 1000,
        "the advance must land ON the window's open time — not reset to zero, and \
         not redeem the event's future timestamp",
    );
    assert!(
        cursor < future * 1000,
        "anti-vacuity: the cursor must sit strictly BELOW the forged future \
         timestamp ({future} s), which is the parked-in-the-future state that \
         pins every subsequent REQ floor at now; got {cursor} ms",
    );
    assert!(
        cursor > floor,
        "anti-vacuity: the generation really did advance off the seeded floor, so \
         the equality above is a live advance and not a no-op",
    );
}

/// The persistence half: the held floor must still be there after the member's
/// stores are opened again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn livesync_the_held_cursor_survives_a_restart() {
    let (_relay, fx) = live_circle().await;
    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);

    let observed = fx.bob_location(9.0).await;
    let forged = expired(&observed, now_secs());
    let processor = fx.alice_processor();
    processor.note_subscription_opened(&fx.group_hex(), now_secs());
    assert_eq!(
        processor
            .process_group_event(&forged, &fx.nostr_group_id)
            .await,
        GroupProcessOutcome::Applied,
        "precondition: the expired forgery reached the engine and was applied"
    );

    drop(processor);
    let stream = fx.cursor_stream();
    let reopened = fx.alice.reopen();
    assert_eq!(
        reopened
            .circle
            .read_sync_cursor(&stream)
            .expect("cursor read"),
        Some(floor),
        "the floor no event moved is what persists"
    );
}

// ============================================================================
// Catch-up plane (the background sweep), over an in-process relay
// ============================================================================

/// The sweep's advance — the control every "must not advance" gate is measured
/// against, driven through the real fetch + ingest + cursor write.
///
/// It lands on the FETCH WINDOW's open time, not on the applied event: the sweep
/// asked the relay for everything since its floor and got it, so what it has
/// earned the right to claim is that local instant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_a_completed_window_advances_to_its_own_open_time() {
    let (relay, fx, relay_mgr) = swept_circle().await;
    fx.seed_alice_cursor((now_secs() - 7200) * 1000);

    // Older than the sweep that fetches it, as a backlog is: only then are the
    // two candidate advance values, the event's date and the window's own open
    // time, different ones.
    let loc_event = dated(&fx.bob_location(52.370_216).await, stamp(now_secs() - 60));
    relay.hold_only(std::slice::from_ref(&loc_event)).await;

    let before = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;
    let after = now_secs();

    assert_eq!(out.circles_swept, 1);
    assert_eq!(out.events_applied, 1);
    assert_eq!(
        out.events_rejected_pre_auth, 0,
        "a live event must not trip the receiver-side screen"
    );
    let cursor = fx.alice_cursor().expect("the sweep advanced the cursor");
    assert!(
        cursor >= before * 1000 && cursor <= after * 1000,
        "the advance must be the window's own open time (between {before} s and \
         {after} s); got {cursor} ms",
    );
    assert!(
        cursor > secs_of(&loc_event) * 1000,
        "and it is strictly ABOVE the applied event's created_at, which is what \
         proves the advance is not being read off the event",
    );
}

/// End to end through the real sweep: an un-expired re-wrap dated far in the
/// future cannot drag the cursor past the window's open time.
///
/// # Why this asserts that the forgery is not even INGESTED
///
/// Every page — the first included — is bounded above by the window's own open
/// time, so a future-dated event is outside the request band entirely. The
/// cursor arithmetic caps the advance as well, and
/// `livesync_a_future_dated_event_cannot_push_the_cursor_past_now` drives THAT
/// end to end on the plane where a future-dated event is still deliverable (a
/// live subscription has no `until`). What this asserts, therefore, is the
/// stronger catch-up statement: the forged timestamp reaches neither the engine
/// nor the cursor.
///
/// The bound costs a genuinely fast-clocked peer a DELAY and never a loss: the
/// event stays on the relay, and the first sweep whose open time reaches its
/// timestamp fetches it, because the cursor this sweep writes always sits below
/// it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_a_rewrapped_forgery_cannot_drag_the_cursor_forward() {
    let (relay, fx, relay_mgr) = swept_circle().await;
    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);

    // The control: a genuine, in-band peer location. Without it, "the forgery
    // contributed nothing" would pass just as well for a sweep that fetched
    // nothing at all.
    let genuine = dated(&fx.bob_location(1.0).await, stamp(now_secs() - 60));
    // A DIFFERENT observed location, re-wrapped and dated forward. Its inner
    // message is one the engine has never seen (the relay does not hold the
    // original), so were it ever fetched it would apply, sort LAST, and
    // overwrite the peer row below — which is what makes that row a witness.
    // A relay accepts `created_at` up to roughly `now + 900 s`, so this needs no
    // malicious relay at all — and a peer with a fast clock reaches it by
    // accident.
    let future = now_secs() + 900;
    let forged = dated(&fx.bob_location(3.0).await, stamp(future));
    relay.hold_only(&[genuine.clone(), forged.clone()]).await;

    let before = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;
    let after = now_secs();

    // Anti-vacuity, both halves: the forgery IS on the relay, and it IS above
    // the REQ's own lower bound — so the only thing that kept it out of the
    // window is the window's ceiling, not a failed publish or a `since` floor.
    let served: Vec<_> = relay_mgr
        .fetch_events_per_relay(
            group_filter(&[fx.group_hex()], 0),
            std::slice::from_ref(&relay.url),
        )
        .await
        .expect("relay read-back")
        .iter()
        .flat_map(|fo| fo.events.iter().map(|e| e.id))
        .collect();
    assert!(
        served.contains(&forged.id) && served.contains(&genuine.id),
        "precondition: the relay must really be serving both events"
    );
    assert!(
        secs_of(&forged) * 1000 > floor,
        "precondition: the forgery sits ABOVE the seeded cursor floor, so the \
         REQ's `since` cannot be what excluded it"
    );

    assert_eq!(
        out.events_applied, 1,
        "exactly one of the two reached the engine"
    );
    assert_eq!(out.events_deferred, 0);
    assert_eq!(
        out.events_rejected_pre_auth, 0,
        "and the forgery was excluded by the REQUEST, not screened after \
         arriving — a screened event would be tallied here"
    );
    let rows = fx
        .alice
        .circle
        .snapshot_last_known_for_circle(&fx.nostr_group_id, now_secs())
        .expect("snapshot");
    assert_eq!(rows.len(), 1);
    assert!(
        (rows[0].latitude - 1.0).abs() < 1e-9,
        "the applied one was the GENUINE event: the forgery's coordinates would \
         have overwritten this row, since its forward date sorts it last"
    );

    let cursor = fx.alice_cursor().expect("the cursor advanced");
    assert!(
        cursor <= after * 1000,
        "the forged created_at ({future} s) must not appear in the cursor; got \
         {cursor} ms",
    );
    assert!(
        cursor >= before * 1000,
        "and the window's own advance must still happen (not a reset to zero, \
         and not the frozen cursor a future-dated flood would otherwise buy); \
         got {cursor} ms",
    );
}

/// The availability direction: a window whose events are ALL undecryptable must
/// still advance.
///
/// The sweep fetched the whole window, so it is caught up to the open time
/// whatever the engine made of the contents. Holding there instead would freeze
/// the cursor of any client temporarily unable to decrypt and grow its window
/// until the pager could not finish it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_a_window_of_only_undecryptable_events_still_advances() {
    let (relay, fx, relay_mgr) = swept_circle().await;
    fx.seed_alice_cursor((now_secs() - 7200) * 1000);

    // Addressed and tagged as a location of the circle's is, but ciphertext no
    // key of its opens.
    let junk = unopenable_at(&fx.bob_location(1.0).await, 0, stamp(now_secs() - 60));
    // And one the engine judges for good instead of keeping.
    let judged = undecodable_445(&fx.group_hex(), now_secs() - 120);
    assert!(
        event_to_transport_message(&judged).is_ok(),
        "precondition: the envelope parses, so the verdict is the engine's"
    );
    relay.hold_only(&[junk.clone(), judged]).await;

    let before = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert!(
        state_of(&fx.alice, &junk) == Some(MessageState::PeelDeferred),
        "precondition: the sweep handed the engine the junk, which it kept unopened"
    );
    assert_eq!(
        out.events_applied, 2,
        "precondition: the engine answered for both events the relay held, the kept and the judged"
    );
    assert_eq!(
        out.events_deferred, 0,
        "an engine verdict is not a deferral"
    );
    let cursor = fx.alice_cursor().expect("the cursor advanced");
    assert!(
        cursor >= before * 1000,
        "an all-undecryptable window must not wedge the cursor; got {cursor} ms",
    );
}

/// THE RESIDUAL STALL LEVER, catch-up plane: a fetched envelope the pre-engine
/// parse cannot read neither advances the sweep's cursor nor holds it.
///
/// Driven end to end through the real sweep, because the property lives in the
/// classification the sweep performs and not in the arithmetic: a relay really
/// serves this event (its `#h` genuinely matches the filter — that is why the
/// shape is reachable at all), the sweep really fetches and screens it, and the
/// window still redeems its full open time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_a_malformed_445_neither_advances_the_cursor_nor_holds_it() {
    let (relay, fx, relay_mgr) = swept_circle().await;
    fx.seed_alice_cursor((now_secs() - 7200) * 1000);

    // An hour below the window's open time: were it able to hold, the advance
    // would visibly stop there instead of reaching "now".
    let minted_secs = now_secs() - 3600;
    relay
        .hold_only(&[malformed_445(&fx.group_hex(), minted_secs)])
        .await;

    let before = now_secs();
    let out = sweep_over(&fx.alice, &relay_mgr).await;

    assert_eq!(
        out.events_rejected_pre_auth, 1,
        "precondition: the sweep really fetched it and really screened it before \
         authentication — otherwise the cursor assertion below proves nothing"
    );
    assert_eq!(
        out.events_deferred, 0,
        "a pre-auth rejection is not a deferral: there is no un-applied message \
         to come back for"
    );
    let cursor = fx.alice_cursor().expect("the cursor advanced");
    assert!(
        cursor >= before * 1000,
        "the window must still redeem its own open time; a cursor pinned at \
         {minted_secs} s would be the stall this screen removes (got {cursor} ms)",
    );
}

/// THE CLASSIFICATION BOUNDARY, catch-up plane: an ENGINE-side ingest failure
/// still holds the sweep's cursor at itself.
///
/// The counterpart of the gate above, over a genuine co-member location whose
/// ingest a storage write failure aborts. If the pre-engine screen ever widened
/// to cover engine failures, this cursor would jump to the window's open time
/// and the un-applied event would be stranded below every future REQ floor. On
/// a relay that speaks NIP-77 the reconciliation asks for the event once more,
/// and its covering the whole window claims nothing past the failure either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_an_engine_side_failure_holds_the_cursor_at_itself() {
    for (relay, asked) in [
        (SeededRelay::run().await.without_negentropy().await, 1),
        (SeededRelay::run().await, 2),
    ] {
        let fx = TwoMemberCircle::on(&relay.url).await;
        fx.seed_alice_cursor((now_secs() - 7200) * 1000);

        let failed_secs = now_secs() - 3600;
        let genuine = dated(&fx.bob_location(48.85).await, stamp(failed_secs));
        assert!(
            event_to_transport_message(&genuine).is_ok(),
            "precondition: the envelope parses, so the failure below is the engine's"
        );
        relay.hold_only(std::slice::from_ref(&genuine)).await;

        fx.alice_write_fault(true);
        let out = sweep_over(&fx.alice, &RelayManager::new()).await;
        fx.alice_write_fault(false);

        assert_eq!(
            out.events_deferred, asked,
            "an engine-side hard failure is a deferral each time it is asked, \
             never a pre-auth rejection"
        );
        assert_eq!(out.events_rejected_pre_auth, 0);
        assert_eq!(
            fx.alice_cursor(),
            Some(failed_secs * 1000),
            "the sweep must stop at the un-applied event so the next sweep's \
             `since` comes back for it",
        );
    }
}

/// A relay that could not be reached must hold the cursor: an empty window from
/// nowhere is not the same claim as an empty window from a relay.
///
/// This is the gate that stops the window-open anchor from waving through an
/// outage — the one case where "no events" carries no information at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_an_unreachable_relay_holds_the_cursor() {
    // Port 1 refuses immediately: no network, no connect-timeout hang, and a
    // loopback relay through the debug-only opt-in, so it exercises the fetch
    // path.
    let fx = TwoMemberCircle::on("ws://127.0.0.1:1").await;
    let floor = (now_secs() - 7200) * 1000;
    fx.seed_alice_cursor(floor);

    let out = sweep_over(&fx.alice, &RelayManager::new()).await;

    assert_eq!(out.circles_swept, 1, "the circle was attempted");
    assert!(out.relay_errors >= 1, "the non-responder is tallied");
    assert_eq!(
        fx.alice_cursor(),
        Some(floor),
        "nothing was reached, so nothing may be claimed as caught up",
    );
}

/// A peer's location waits at the relay its circle has since left: the
/// catch-up sweep asks that relay too for a day from when this device
/// recorded the change, so the location is fetched where it was sent; past the
/// day that relay is swept no longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_sweeps_a_relay_the_circle_left_for_a_day_and_no_longer() {
    for (what, past_the_day, applied) in [("within the day", false, 1), ("past the day", true, 0)] {
        let (old, fx, relay_mgr) = swept_circle().await;
        let new = SeededRelay::run().await;
        fx.seed_alice_cursor((now_secs() - 7200) * 1000);
        let location = fx.bob_location(52.370_216).await;
        assert!(
            old.group_messages().await == [location],
            "premise: bob's location reached the relay the circle is on, alone"
        );
        fx.alice
            .circle
            .update_relays_for_test(&fx.group, std::slice::from_ref(&new.url))
            .await
            .expect("alice moves the circle");
        if past_the_day {
            fx.alice
                .circle
                .date_prior_routing_for_test(&fx.group, now_secs() - 86_401);
        }
        let out = sweep_over(&fx.alice, &relay_mgr).await;
        assert_eq!(
            out.events_applied, applied,
            "{what}: the relay the circle left was swept wrongly",
        );
    }
}
