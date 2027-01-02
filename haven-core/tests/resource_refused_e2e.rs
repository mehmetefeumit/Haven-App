//! Input the engine refused for a local resource bound is never recorded as
//! seen (Security Rule 12; Marmot `transports/nostr.md`, `resource_refused`).
//!
//! MDK retains an undecryptable `kind:445` for its own re-peel
//! (`TransportDeferred`), up to `MAX_PEEL_DEFERRED_BYTES_PER_GROUP` bytes and
//! `MAX_PEEL_DEFERRED_ROWS_PER_GROUP` rows per group (`cgka-engine`
//! `message_processor/mod.rs`). Past that it answers `ResourceRefused` and
//! keeps nothing (`left_object_unpersisted`), so the relay is the object's only
//! way back: the spec requires that its range is not treated as synchronised
//! and that it gets another delivery opportunity. These tests fill a group's
//! deferral store with envelopes nothing opens, and pin what each receive plane
//! does with the genuine message the engine then refuses.
//!
//! The genuine message is a location Bob sealed one epoch ahead of Alice: she
//! cannot open it until she has his commit, so the engine would defer it — and,
//! with the store full, refuses it instead.

mod catchup_world;
mod helpers;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use catchup_world::{
    circle_of, dated, resolve, sweep, sweep_over, Admits, OnlyLoopback, SeededRelay, AMPLE_SECS,
};
use cgka_engine::message_processor::{MAX_DEFERRED_PEEL_ATTEMPTS, MAX_FOREGROUND_DEFERRED_ROWS};
use cgka_traits::app_components::{
    encode_nostr_routing_v1, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::maintenance::{MonotonicClock, WallClock};
use haven_core::circle::{CircleManager, CircleStorage, CIRCLES_DB_FILENAME};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    slow_deferred_peel_writes_for_test, slow_deferred_peel_writes_left_for_test,
};
use haven_core::nostr::mls::types::{
    AppComponentData, GroupId, IngestOutcome, MessageState, ScreenedIngest, SendIntent,
};
use haven_core::nostr::mls::{
    reconciliation_inventory, RefusedRedeliveryLedger as _, MAX_REFUSED_IDS_PER_GROUP,
};
use haven_core::relay::catchup::{
    run_refused_refetch, CATCHUP_MAX_EVENTS_PER_PAGE, REFETCH_IDS_PER_REQ, REFETCH_REQS_PER_SWEEP,
};
use haven_core::relay::fanout::{
    DriveMode, EvolutionStatus, LocationSeal, SealOutcome, SendHeld, ROW_BUDGET_MS,
};
use haven_core::relay::live_sync::{
    group_cursor_stream, CircleSpec, Claim, EngineProcessor, EventBus, GroupProcessOutcome,
    LiveSyncCore, LiveSyncEvent, SyncStatusReason,
};
use haven_core::relay::negentropy::{set_pass_clock_for_test, NEG_PASS_SPACING_MS};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};
use haven_core::relay::{ReceiveOnlyOutcome, RelayManager, VerifiedEvent};
use haven_core::util::unix_now_secs as now_secs;
use helpers::drive::{
    epoch, has_fix, ngid, reads, sealed_by, stage_relays, staged, stored_fix, MemberClocks,
};
use helpers::signals::{until_location, within};
use helpers::stranded::{fill_the_deferral_store, mls_db, state_of, unopenable, unopenable_at};
use helpers::{CircleFixture, CircleMember};
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl, Tag, Timestamp,
};

/// Where Bob is in every location of his these tests seal.
const BOBS_LATITUDE: f64 = 52.37;

/// A loopback address nothing listens at: every dial of it is refused.
const DEAD: &str = "ws://127.0.0.1:1";

// ============================================================================
// Fixture
// ============================================================================

/// A wall and an uptime that stand still between two steps, so a wait in
/// seconds ends on the very second it names. In milliseconds.
struct StillClock {
    origin: u64,
    passed: AtomicU64,
    /// What passes at each look at the uptime: a device too slow to do
    /// anything inside a budget.
    a_look_costs: AtomicU64,
}

impl StillClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            origin: u64::try_from(now_secs()).expect("after 1970") * 1_000,
            passed: AtomicU64::new(0),
            a_look_costs: AtomicU64::new(0),
        })
    }

    /// Sets the clock `secs` after the instant it was made at.
    fn at(&self, secs: u64) {
        self.passed.store(secs * 1_000, Ordering::SeqCst);
    }

    fn secs(&self) -> i64 {
        i64::try_from(WallClock::now(self).0).expect("a date")
    }
}

impl WallClock for StillClock {
    fn now(&self) -> cgka_traits::Timestamp {
        cgka_traits::Timestamp(self.now_ms() / 1_000)
    }

    fn now_ms(&self) -> u64 {
        self.origin + self.passed.load(Ordering::SeqCst)
    }
}

impl MonotonicClock for StillClock {
    fn elapsed(&self) -> Duration {
        let cost = self.a_look_costs.load(Ordering::SeqCst);
        Duration::from_millis(self.passed.fetch_add(cost, Ordering::SeqCst) + cost)
    }
}

/// A member whose wall and uptime are `clock`. Its convergence window is ended
/// by the test.
fn member_on(clock: &Arc<StillClock>) -> CircleMember {
    let (keys, clocks) = (Keys::generate(), MemberClocks::held());
    let dir = tempfile::TempDir::new().expect("temp dir");
    let mut options = clocks.options();
    options.wall = Arc::clone(clock) as Arc<dyn WallClock>;
    options.uptime = Arc::clone(clock) as Arc<dyn MonotonicClock>;
    let circle = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        Arc::default(),
        options,
    )
    .expect("the member's stores open");
    CircleMember {
        circle: Arc::new(circle),
        keys,
        dir,
        clocks,
    }
}

/// Bob, the admin, and Alice, whose planes are under test.
struct TwoMemberCircle {
    alice: CircleMember,
    bob: CircleMember,
    group: GroupId,
    nostr_group_id: [u8; 32],
    _loopback: OnlyLoopback,
}

impl TwoMemberCircle {
    /// Alice's clocks run, and her convergence window ends by itself, as a
    /// device's does.
    async fn on(relays: &[&str]) -> Self {
        Self::of(CircleMember::running(), relays).await
    }

    /// Alice's wall and uptime are the clock handed back.
    async fn on_a_still_clock(relays: &[&str]) -> (Self, Arc<StillClock>) {
        let clock = StillClock::new();
        (Self::of(member_on(&clock), relays).await, clock)
    }

    /// [`Self::on`], with Alice the admin. MDK announces no retirement of an
    /// envelope that may be older than the Welcome its copy of a circle came
    /// by; a founder's copy came by none.
    async fn alice_founded(relays: &[&str]) -> Self {
        Self::founded_by(CircleMember::running(), relays).await
    }

    /// [`Self::on_a_still_clock`], with Alice the admin.
    async fn alice_founded_on_a_still_clock(relays: &[&str]) -> (Self, Arc<StillClock>) {
        let clock = StillClock::new();
        (Self::founded_by(member_on(&clock), relays).await, clock)
    }

    async fn of(alice: CircleMember, relays: &[&str]) -> Self {
        let ([bob, alice], group) = founded([CircleMember::new(), alice], relays).await;
        Self::with(alice, bob, group)
    }

    async fn founded_by(alice: CircleMember, relays: &[&str]) -> Self {
        let ([alice, bob], group) = founded([alice, CircleMember::new()], relays).await;
        Self::with(alice, bob, group)
    }

    fn with(alice: CircleMember, bob: CircleMember, group: GroupId) -> Self {
        Self {
            nostr_group_id: ngid(&alice, &group),
            alice,
            bob,
            group,
            _loopback: OnlyLoopback,
        }
    }

    fn group_hex(&self) -> String {
        hex::encode(self.nostr_group_id)
    }

    fn alice_cursor(&self) -> Option<i64> {
        self.alice
            .circle
            .read_sync_cursor(&group_cursor_stream(&self.group_hex()))
            .expect("cursor read")
    }

    fn bob_location_reached_alice(&self) -> bool {
        stored_fix(&self.alice, &self.group, &self.bob, BOBS_LATITUDE)
    }

    /// An event addressed as the circle's commits are: what the envelopes
    /// nothing opens are made like, so none of them expires.
    fn like(&self) -> Event {
        EventBuilder::new(Kind::MlsGroupMessage, "")
            .tag(Tag::parse(["h", &self.group_hex()]).expect("a tag"))
            .finalize(&Keys::generate())
            .expect("sign")
    }

    /// An envelope of the circle's nothing opens, dated now.
    fn junk(&self) -> Event {
        unopenable(&self.like(), 0)
    }

    /// Has Alice hold so much she cannot open that the engine has no room for
    /// the smallest envelope more, so the next object that needs deferring is
    /// refused.
    async fn fill_alice_deferral_store(&self) {
        let like = self.like();
        fill_the_deferral_store(&self.alice, &self.group, &like).await;
        // What is left is less than one large envelope: each halving takes at
        // least half of it.
        let mut bytes = 512 * 1024;
        while bytes > 64 {
            let content = vec![0x5a_u8; bytes];
            let envelope = EventBuilder::new(
                like.kind,
                base64::engine::general_purpose::STANDARD.encode(content),
            )
            .tags(like.tags.iter().cloned())
            .finalize(&Keys::generate())
            .expect("sign");
            let _ = self
                .alice
                .circle
                .ingest_for_test(&envelope)
                .await
                .expect("the ingest runs");
            bytes /= 2;
        }
        let smallest = self.junk();
        let _ = self
            .alice
            .circle
            .ingest_for_test(&smallest)
            .await
            .expect("the ingest runs");
        assert!(
            state_of(&self.alice, &smallest).is_none(),
            "premise: the engine has no room for the smallest envelope"
        );
    }

    /// A commit of Bob's, as the circle's relay holds it.
    async fn bob_commits(&self, relay: &SeededRelay) -> Event {
        let held = ids_of(&relay.group_messages().await);
        commits(&self.bob, &self.group).await;
        let mut sent = relay.group_messages().await;
        sent.retain(|event| !held.contains(&event.id));
        assert_eq!(sent.len(), 1, "premise: one commit was sent");
        sent.remove(0)
    }

    /// A location Bob seals one epoch ahead of Alice, and the commit that
    /// takes him there — which Alice does not have yet.
    async fn bob_location_one_epoch_ahead(&self, relay: &SeededRelay) -> (Event, Event) {
        let commit = self.bob_commits(relay).await;
        (self.bob_location().await, commit)
    }

    async fn bob_location(&self) -> Event {
        sealed_by(&self.bob, &self.group, BOBS_LATITUDE).await
    }

    /// Hands Alice Bob's commit and serves every deadline the engine announces
    /// until it is applied, so the refused location becomes one she can open.
    async fn alice_applies(&self, commit: &Event) {
        let before = epoch(&self.alice, &self.group);
        let _ = self
            .alice
            .circle
            .ingest_for_test(commit)
            .await
            .expect("alice ingests bob's commit");
        resolve(&self.alice, &self.group).await;
        assert_eq!(
            epoch(&self.alice, &self.group),
            before + 1,
            "precondition: alice is now at the epoch bob sealed the location in"
        );
    }

    /// What Alice's engine answers `event` with.
    async fn alice_is_answered(&self, event: &Event) -> (IngestOutcome, bool) {
        let Some(ScreenedIngest::Ingested(ingest)) = self
            .alice
            .circle
            .ingest_and_settle_for_test(event, || ())
            .await
            .expect("not an ingest failure")
            .ingest
        else {
            panic!("a well-formed envelope passes the pre-auth screen");
        };
        (ingest.outcome, ingest.left_object_unpersisted)
    }

    /// Has Alice owe another delivery of `ids`, written at `at_secs` where her
    /// receive planes write what the engine had no room for.
    fn alice_owes(&self, ids: &[EventId], at_secs: i64) {
        let store = CircleStorage::new(&self.alice.dir.path().join(CIRCLES_DB_FILENAME), None)
            .expect("the circle store opens");
        assert!(
            store.record(&self.group, ids, at_secs),
            "premise: the ids are owed"
        );
    }

    /// Those of the ids Alice owes whose wait is over.
    fn due(&self) -> Vec<EventId> {
        self.alice
            .circle
            .receive_state()
            .refused_redeliveries(&self.group, 16)
    }

    fn owes_a_range(&self) -> bool {
        self.alice
            .circle
            .receive_state()
            .refused_range(&self.group)
            .is_some()
    }

    /// The refetch the live plane asks the app for.
    async fn alice_refetches(&self, over: &RelayManager) {
        let _ = run_refused_refetch(&self.alice.circle, over, AMPLE_SECS).await;
    }
}

/// A new name for `group`: a commit that changes neither its members nor its
/// relays.
fn renamed(group: &GroupId, name: &str) -> SendIntent {
    SendIntent::UpdateGroupData {
        group_id: group.clone(),
        name: Some(name.to_owned()),
        description: None,
    }
}

/// `admin` renames the circle, and a relay takes the commit.
async fn commits(admin: &CircleMember, group: &GroupId) {
    let before = epoch(admin, group);
    let mut drive = admin.host().drive().await.expect("a hold");
    let made = drive
        .send_host_change(renamed(group, &format!("renamed {before}")))
        .await;
    drop(drive);
    assert!(matches!(made, Ok(Ok(_))), "the admin changes the circle");
    resolve(admin, group).await;
    assert_eq!(
        epoch(admin, group),
        before + 1,
        "premise: a relay took the commit"
    );
}

/// A circle of two on `relays`, the first its admin.
async fn founded(members: [CircleMember; 2], relays: &[&str]) -> ([CircleMember; 2], GroupId) {
    let CircleFixture { members, group } = circle_of(members.into(), relays).await;
    let members = <[CircleMember; 2]>::try_from(members).unwrap_or_else(|_| panic!("two members"));
    (members, group)
}

fn ids_of(events: &[Event]) -> HashSet<EventId> {
    events.iter().map(|event| event.id).collect()
}

fn secs_of(event: &Event) -> i64 {
    i64::try_from(event.created_at.as_secs()).expect("a date")
}

fn stamp(secs: i64) -> Timestamp {
    Timestamp::from(u64::try_from(secs).expect("a date after 1970"))
}

fn random_ids(count: usize) -> Vec<EventId> {
    (0..count)
        .map(|_| EventId::from_byte_array(rand::random()))
        .collect()
}

// ============================================================================
// What a relay is asked
// ============================================================================

/// One filter a relay was asked with.
struct Ask {
    /// The ids it named; `None` for a window or a range.
    ids: Option<Vec<EventId>>,
    limit: Option<usize>,
    /// Whether it named a routing id: the NIP-77 pass's ask by id does, the
    /// refused-object refetch's does not.
    routed: bool,
}

/// Every filter a relay was asked with, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Ask>>>);

impl Asked {
    /// A relay that tells this what it is asked.
    async fn told_by_a_relay(&self) -> SeededRelay {
        let asked = self.clone();
        SeededRelay::judging(move |query| {
            asked.note(query);
            Admits::Serve
        })
        .await
    }

    fn note(&self, query: &Filter) {
        self.0.lock().unwrap().push(Ask {
            ids: query.ids.as_ref().map(|ids| ids.iter().copied().collect()),
            limit: query.limit,
            routed: !query.generic_tags.is_empty(),
        });
    }

    fn times(&self, id: &EventId) -> usize {
        self.count(|ask| ask.ids.as_ref().is_some_and(|ids| ids.contains(id)))
    }

    fn contains(&self, id: &EventId) -> bool {
        self.times(id) > 0
    }

    /// Each by-id request of the refetch: how many ids it named, and its
    /// `limit`.
    fn requests(&self) -> Vec<(usize, Option<usize>)> {
        let asks = self.0.lock().unwrap();
        asks.iter()
            .filter(|ask| !ask.routed)
            .filter_map(|ask| Some((ask.ids.as_ref()?.len(), ask.limit)))
            .collect()
    }

    /// How many requests named no ids: windows and ranges.
    fn ranges(&self) -> usize {
        self.count(|ask| ask.ids.is_none())
    }

    fn count(&self, of: impl Fn(&Ask) -> bool) -> usize {
        self.0.lock().unwrap().iter().filter(|ask| of(ask)).count()
    }

    fn forget(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// Defers `junk` on Alice, then moves her epoch — by her own commits — until
/// the engine retires the row on its retry budget (`MAX_DEFERRED_PEEL_ATTEMPTS`)
/// and announces it, which owes its refetch: the id announced.
async fn retire_on_the_retry_budget(fx: &TwoMemberCircle, junk: &Event) -> EventId {
    let _ = fx
        .alice
        .circle
        .ingest_for_test(junk)
        .await
        .expect("the ingest runs");
    assert!(
        state_of(&fx.alice, junk) == Some(MessageState::PeelDeferred),
        "precondition: the engine keeps the envelope for its own re-peel"
    );
    for _ in 0..MAX_DEFERRED_PEEL_ATTEMPTS + 2 {
        commits(&fx.alice, &fx.group).await;
        if let Some(id) = announced(&fx.alice, &fx.group) {
            assert!(
                state_of(&fx.alice, junk).is_none(),
                "premise: the engine keeps nothing of what it announced"
            );
            return id;
        }
    }
    panic!("the deferred envelope was never retired on its retry budget");
}

/// The one id `member`'s engine announced it retired.
fn announced(member: &CircleMember, group: &GroupId) -> Option<EventId> {
    member
        .circle
        .receive_state()
        .refused_owes(group)
        .into_iter()
        .next()
}

// ============================================================================
// What a refusal leaves behind
// ============================================================================

/// The engine keeps no trace of a refused object, so an ingest that answers
/// `ResourceRefused` says so, and the same id is taken again once it can be
/// opened — never answered as already seen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn left_unpersisted_id_not_marked_seen() {
    let relay = SeededRelay::run().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    fx.fill_alice_deferral_store().await;
    let (location, commit) = fx.bob_location_one_epoch_ahead(&relay).await;

    let (refused, left_unpersisted) = fx.alice_is_answered(&location).await;
    assert!(
        matches!(refused, IngestOutcome::ResourceRefused { .. }),
        "premise: the engine has no room for the location"
    );
    assert!(
        left_unpersisted,
        "a refusal must say the engine kept nothing, or no plane would fetch it again"
    );

    fx.alice_applies(&commit).await;
    let (redelivered, _) = fx.alice_is_answered(&location).await;
    assert!(
        matches!(redelivered, IngestOutcome::Processed),
        "the redelivered id is ingested, never answered as a duplicate"
    );
    assert!(
        fx.bob_location_reached_alice(),
        "the redelivered location never reached the store"
    );
}

/// The driver's poll entry answers hold for a refused object too: a plane
/// that polls through it keeps its cursor at or below the event, and the
/// relay is asked for it again (Security Rule 12).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_poll_entry_holds_its_cursor_at_a_refused_445() {
    let relay = SeededRelay::run().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    fx.fill_alice_deferral_store().await;
    let (location, _commit) = fx.bob_location_one_epoch_ahead(&relay).await;
    let sent = relay.group_messages().await.len();

    let genuine = VerifiedEvent::verify(location).expect("bob's own event");
    let polled = fx
        .alice
        .circle
        .ingest_polled(DriveMode::Full, &genuine)
        .await
        .expect("the refused object is not an ingest failure");
    assert_eq!(
        polled.verdict,
        ReceiveOnlyOutcome::Deferred,
        "an object the engine refused and kept nothing of did not hold the poll's cursor",
    );
    assert!(
        polled.replayed.is_empty() && relay.group_messages().await.len() == sent,
        "a refused object handed something on, or had something sent"
    );
}

/// The live plane holds its cursor at a refused event, so the next REQ asks
/// the relay for it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resource_refused_445_holds_the_cursor() {
    let relay = SeededRelay::run().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    fx.fill_alice_deferral_store().await;
    let (location, _commit) = fx.bob_location_one_epoch_ahead(&relay).await;

    let processor = EngineProcessor::new(Arc::clone(&fx.alice.circle), EventBus::new());
    let floor = (now_secs() - 7200) * 1000;
    fx.alice
        .circle
        .advance_sync_cursor(&group_cursor_stream(&fx.group_hex()), floor)
        .expect("seed");
    processor.note_subscription_opened(&fx.group_hex(), now_secs());

    let refused_secs = now_secs() - 3600;
    let outcome = processor
        .process_group_event(&dated(&location, stamp(refused_secs)), &fx.nostr_group_id)
        .await;
    assert_eq!(outcome, GroupProcessOutcome::Refused);

    assert!(processor.note_end_of_stored_events(&fx.group_hex()));
    assert_eq!(
        fx.alice_cursor(),
        Some(refused_secs * 1000),
        "the EOSE may not carry the cursor past an event the engine kept nothing \
         of: its range is not synchronised (Rule 12)"
    );
}

/// The catch-up sweep holds its cursor at a refused event, and a later sweep
/// fetches the range again and applies it once it can be opened: by the pager
/// alone, on a relay that does not speak NIP-77, and with a pass beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_refused_range_refetched_after_capacity() {
    for reconciles in [false, true] {
        let mut relay = SeededRelay::run().await;
        if !reconciles {
            relay = relay.without_negentropy().await;
        }
        let fx = TwoMemberCircle::on(&[&relay.url]).await;
        fx.fill_alice_deferral_store().await;
        let (location, commit) = fx.bob_location_one_epoch_ahead(&relay).await;
        // An hour old: a cursor at the window's own open time is then past it,
        // whatever second the sweep runs in.
        let location = dated(&location, stamp(now_secs() - 3600));
        relay.hold_only(std::slice::from_ref(&location)).await;
        let relays = RelayManager::new();

        let _ = sweep_over(&fx.alice, &relays).await;
        assert!(
            !fx.bob_location_reached_alice(),
            "precondition: the first sweep's delivery was refused"
        );
        let held = fx.alice_cursor().expect("the sweep seeds the cursor");
        assert!(
            held <= secs_of(&location) * 1000,
            "the sweep may not carry the cursor past the refused event \
             (reconciles: {reconciles})"
        );

        fx.alice_applies(&commit).await;
        assert!(
            !fx.bob_location_reached_alice(),
            "precondition: the engine kept nothing of the refused event"
        );
        let _ = sweep_over(&fx.alice, &relays).await;
        assert!(
            fx.bob_location_reached_alice(),
            "the refused event gets another delivery and is applied \
             (reconciles: {reconciles})"
        );
    }
}

/// A redelivery the relay pool has already seen still reaches the engine.
///
/// The live plane's client dedupes relay messages by event id for the life of
/// the session, so a refused event the relay sends again — on the re-anchored
/// REQ that the held cursor produces — must not be dropped as a repeat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn haven_dedup_never_suppresses_refused_redelivery() {
    let relay = SeededRelay::run().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    fx.fill_alice_deferral_store().await;
    let (location, commit) = fx.bob_location_one_epoch_ahead(&relay).await;
    // An hour old: a cursor at the REQ's own open time is then past it,
    // whatever second the REQ goes out in.
    let location = dated(&location, stamp(now_secs() - 3600));
    relay.hold_only(std::slice::from_ref(&location)).await;

    let engine = LiveSyncCore::new_local(Arc::clone(&fx.alice.circle));
    let mut bus = engine.bus().subscribe();
    let spec = CircleSpec {
        group_id_hex: fx.group_hex(),
        relays: vec![relay.url.clone()],
    };
    engine
        .start(std::slice::from_ref(&spec), &[])
        .await
        .expect("start");
    let endpoint = RelayUrl::parse(&relay.url).expect("a relay url");
    within(
        "the first REQ's end of stored events",
        engine.settles_until_for_test(|| engine.endpoint_settled_for_test(&endpoint)),
    )
    .await;
    assert!(
        engine
            .processor()
            .group_events_taken_in_for_test()
            .contains(&location.id),
        "premise: the first REQ delivered the event"
    );
    assert!(!fx.bob_location_reached_alice(), "precondition: refused");
    assert!(
        fx.alice_cursor()
            .is_none_or(|ms| ms <= secs_of(&location) * 1000),
        "the live plane carried its cursor past an event the engine kept nothing of"
    );

    fx.alice_applies(&commit).await;
    engine
        .resume_after_background(Claim::Foreground)
        .await
        .expect("resume");

    // The relay pool had seen its id, but the engine kept nothing of it: the
    // redelivered event must reach the engine.
    let _ = until_location(&mut bus, &fx.bob, BOBS_LATITUDE).await;
    let _ = engine.stop().await;
}

// ============================================================================
// Announced refusals, refetched by id
// ============================================================================

/// A send's preflight tries at most `MAX_FOREGROUND_DEFERRED_ROWS` deferred
/// rows before the engine queues the change; a change asked for through the
/// circle is made all the same, so the epoch still moves until a deferred row
/// is retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_the_engine_queues_still_moves_the_epoch() {
    let relay = SeededRelay::run().await;
    let _loopback = OnlyLoopback;
    let ([alice, _bob], group) =
        founded([CircleMember::new(), CircleMember::new()], &[&relay.url]).await;
    let like = sealed_by(&alice, &group, 1.0).await;
    // One envelope more than a preflight tries.
    let junk: Vec<Event> = (0..=MAX_FOREGROUND_DEFERRED_ROWS)
        .map(|index| unopenable(&like, u32::try_from(index).expect("small")))
        .collect();
    for event in &junk {
        let _ = alice
            .circle
            .ingest_for_test(event)
            .await
            .expect("the ingest runs");
    }
    let lists = [
        vec![relay.url.clone(), DEAD.to_owned()],
        vec![relay.url.clone()],
    ];

    // Two bare sends, with no advance of the circle between them: the first
    // gives every row another try.
    let mut drive = alice.host().drive().await.expect("a hold");
    let first = drive.send_host_change(renamed(&group, "first")).await;
    let second = drive.send_host_change(renamed(&group, "second")).await;
    drop(drive);
    let (Ok(Ok(first)), Ok(Ok(second))) = (first, second) else {
        panic!("the engine refused a change");
    };
    assert!(
        first.queued.is_empty() && !second.queued.is_empty(),
        "premise: a preflight with more deferred rows than it tries queues the change",
    );

    let mut retired = None;
    for asked in 0..MAX_DEFERRED_PEEL_ATTEMPTS + 2 {
        let list = &lists[usize::try_from(asked % 2).expect("small")];
        let made = alice
            .circle
            .update_circle_relays_driven(&group, list)
            .await
            .expect("the change is asked for");
        assert!(
            made.status == EvolutionStatus::Confirmed,
            "a change behind deferred rows was not made"
        );
        resolve(&alice, &group).await;
        retired = announced(&alice, &group);
        if retired.is_some() {
            break;
        }
    }
    let retired = retired.expect("no deferred row was ever retired");
    assert!(
        junk.iter().any(|event| event.id == retired),
        "the row retired is one of the deferred envelopes",
    );
}

/// The id the engine announces a retired object under is the Nostr event id,
/// so a refetch by it asks the relay for exactly that event.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resource_refused_message_id_equals_the_nostr_event_id() {
    let relay = SeededRelay::run().await;
    let fx = TwoMemberCircle::alice_founded(&[&relay.url]).await;
    let junk = fx.junk();
    assert!(
        retire_on_the_retry_budget(&fx, &junk).await == junk.id,
        "the engine announced the retired object under another id"
    );
}

/// An object the engine retired after deferring it is asked for again, by id,
/// at the next catch-up sweep: the deferral let the cursor pass it, so no
/// window would ever bring it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transport_object_resource_refused_event_refetches_by_id() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let fx = TwoMemberCircle::alice_founded(&[&relay.url]).await;
    let junk = fx.junk();
    relay.seed(std::slice::from_ref(&junk)).await;
    retire_on_the_retry_budget(&fx, &junk).await;
    assert!(
        !asked.contains(&junk.id),
        "precondition: never asked for by id"
    );

    let _ = sweep(&fx.alice).await;
    assert!(
        asked.contains(&junk.id),
        "the sweep must ask its relays for the retired object by id"
    );

    let _ = sweep(&fx.alice).await;
    assert_eq!(
        asked.times(&junk.id),
        1,
        "one delivery opportunity per refusal"
    );
}

/// An object refused at the circle's old relays is asked for by id at those
/// relays after the circle's routing has moved: its traffic of an epoch
/// that can still be fetched is fetched where it was sent
/// (`app-components/nostr-routing-v1.md` 56-64), not only at the relays the
/// circle has now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_object_is_refetched_at_the_relays_the_circle_has_since_left() {
    let asked_old = Asked::default();
    let (old, new) = (asked_old.told_by_a_relay().await, SeededRelay::run().await);
    let fx = TwoMemberCircle::alice_founded(&[&old.url]).await;
    let junk = fx.junk();
    old.seed(std::slice::from_ref(&junk)).await;
    retire_on_the_retry_budget(&fx, &junk).await;
    fx.alice
        .circle
        .update_relays_for_test(&fx.group, std::slice::from_ref(&new.url))
        .await
        .expect("the circle's relays change");
    let row = fx.alice.circle.get_circle(&fx.group).expect("read");
    assert!(
        row.is_some_and(|row| row.circle.relays == [new.url.clone()]),
        "premise: alice's circle has left the old relay"
    );
    assert!(
        !asked_old.contains(&junk.id),
        "precondition: never asked for by id"
    );

    fx.alice_refetches(&RelayManager::new()).await;
    assert!(
        asked_old.contains(&junk.id),
        "an object refused at the relays the circle left was not asked for there",
    );
}

/// The refused id is recorded durably the moment the engine announces it, so
/// a process killed before the next sweep — or a wake whose deadline ran out —
/// still refetches it afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_id_survives_a_reopen_and_is_still_refetched() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let fx = TwoMemberCircle::alice_founded(&[&relay.url]).await;
    let junk = fx.junk();
    relay.seed(std::slice::from_ref(&junk)).await;
    retire_on_the_retry_budget(&fx, &junk).await;

    let TwoMemberCircle {
        alice, _loopback, ..
    } = fx;
    let reopened = alice.reopen();
    assert!(!asked.contains(&junk.id), "premise: not asked for yet");
    let _ = sweep(&reopened).await;
    assert_eq!(
        asked.times(&junk.id),
        1,
        "the refusal outlives the process that saw it"
    );
}

// ============================================================================
// When an owed id is asked for again
// ============================================================================

/// When the engine has no room for anything a request brought back, the
/// sweep still asks for the whole of its share: an id that has not had its
/// turn keeps it — it may be the one event the engine can open, among any
/// number it cannot. What waits is what was asked for: every id the sweep
/// named waits out the minute it earned, and so does an id asked for earlier
/// whose own wait would have ended sooner — nothing says the engine has room
/// for it either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_the_engine_has_no_room_for_costs_no_id_its_turn_and_makes_the_asked_wait() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    // One relay never answers, so an id the other does not hold is not
    // discharged either: only the refusal is left to decide.
    let (fx, clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url, DEAD]).await;
    let relays = RelayManager::new();
    fx.fill_alice_deferral_store().await;
    // Asked for first and found nowhere: it waits out its own minute.
    let earlier = random_ids(1);
    fx.alice_owes(&earlier, clock.secs());
    fx.alice_refetches(&relays).await;
    assert!(asked.contains(&earlier[0]), "premise: asked for");
    asked.forget();

    // Fifty seconds on: an owed object the relay holds and the engine has
    // no room for, and more owed ids behind it than one request names.
    let held = unopenable_at(&fx.like(), 1, stamp(now_secs() - 60));
    relay.seed(std::slice::from_ref(&held)).await;
    let mut owed = vec![held.id];
    owed.extend(random_ids(REFETCH_IDS_PER_REQ + 40));
    clock.at(50);
    fx.alice_owes(&owed, clock.secs());

    fx.alice_refetches(&relays).await;
    assert!(
        state_of(&fx.alice, &held).is_none(),
        "premise: the engine had no room for the object"
    );
    assert!(
        asked.contains(&held.id)
            && asked.requests().len() == REFETCH_REQS_PER_SWEEP
            && owed.iter().all(|id| asked.contains(id)),
        "after the engine had no room for what the first request brought back, the sweep \
         did not go on to ask for the rest of its share: an id lost its turn to a refusal \
         that was not its own",
    );
    asked.forget();
    for secs in [60, 109] {
        clock.at(secs);
        fx.alice_refetches(&relays).await;
        assert!(
            asked.requests().is_empty(),
            "an id asked for before a request the engine had no room for was asked for \
             again before the wait that request earned was over",
        );
    }
    clock.at(110);
    fx.alice_refetches(&relays).await;
    assert!(
        asked.contains(&held.id) && asked.contains(&earlier[0]),
        "the refetch did not resume when the wait was over: something was forgotten",
    );
}

/// Only the engine having NO ROOM for what a request brought back makes the
/// ids already asked for wait. An event it parked instead — a commit of this
/// device's own is pending, so everything of the circle is stored unopened —
/// is still owed and says nothing about room: the id asked for earlier is
/// asked for again when its own minute is over. Read as "refused wholesale",
/// any event behind a pending commit, or any error, would put every owed id
/// of the circle off for as long as one kept coming.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_the_engine_parks_is_not_one_it_had_no_room_for() {
    let relay = ScriptedRelay::start();
    let _loopback = OnlyLoopback;
    let clock = StillClock::new();
    let ([alice, bob], group) = founded(
        [member_on(&clock), CircleMember::new()],
        &[relay.url(), DEAD],
    )
    .await;
    let asked = Asked::default();
    let owes = |ids: &[EventId]| {
        for id in ids {
            assert!(
                alice
                    .circle
                    .receive_state()
                    .owe_refetch_for_test(&group, *id),
                "premise: the id is owed"
            );
        }
    };
    let relays = RelayManager::new();
    let refetch = || run_refused_refetch(&alice.circle, &relays, AMPLE_SECS);
    let note = asked.clone();
    relay.answer(
        move |filter| {
            note.note(filter);
            false
        },
        Vec::new(),
    );
    let earlier = random_ids(1);
    owes(&earlier);
    let _ = refetch().await;
    assert!(asked.contains(&earlier[0]), "premise: asked for");

    // A commit of Alice's own is pending: what her circle is sent is parked.
    let _ = stage_relays(&alice, &group, &relay, &[relay.url()]).await;
    let parked = sealed_by(&bob, &group, BOBS_LATITUDE).await;
    relay.on_publish(|_| Verdict::HangUp);
    let holds = parked.id;
    relay.answer(
        move |filter| filter.ids.as_ref().is_some_and(|ids| ids.contains(&holds)),
        vec![Frame::Event(parked.clone()), Frame::Eose],
    );
    clock.at(50);
    owes(&[parked.id]);
    let _ = refetch().await;
    assert!(
        staged(&alice, &group).await.is_some()
            && state_of(&alice, &parked) == Some(MessageState::Retryable)
            && alice
                .circle
                .receive_state()
                .refused_redeliveries(&group, 8)
                .is_empty()
            && alice
                .circle
                .receive_state()
                .refused_owes(&group)
                .contains(&parked.id),
        "premise: the event was fetched, parked, and is still owed behind its own wait",
    );

    asked.forget();
    clock.at(60);
    let _ = refetch().await;
    assert!(
        asked.contains(&earlier[0]),
        "an id asked for earlier waited for a request that brought back an event the engine \
         parked: a parked event was read as one the engine had no room for",
    );
}

/// A circle's history range is the same refetch by another filter, on a
/// schedule of its own. A pass that leaves the range unsettled — here one
/// relay of the circle never answers — is not made again at every wake: the
/// wait before the next doubles, as an id's does. And it waits for nothing
/// else: while the range is waiting the circle's ids are still asked for
/// when theirs are due, and a range that is due is asked for whatever its
/// ids are waiting for — past the cap an event is owed as part of the range
/// ONLY, so a range that waited on ids nothing can discharge would never
/// bring it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_range_is_asked_for_on_its_own_doubling_wait_whatever_its_ids_are_waiting_for() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    // One relay never answers, so nothing is discharged and the range is
    // never answered in full.
    let (fx, clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url, DEAD]).await;
    let relays = RelayManager::new();
    let share = REFETCH_IDS_PER_REQ * REFETCH_REQS_PER_SWEEP;
    fx.alice_owes(&random_ids(MAX_REFUSED_IDS_PER_GROUP + 1), clock.secs());
    assert!(
        fx.owes_a_range(),
        "premise: the circle owes its history as a range",
    );

    // Every owed id is asked for once, a sweep's share at a time; the
    // history beside them once, by the first of those sweeps alone.
    fx.alice_refetches(&relays).await;
    let by_range = asked.ranges();
    assert!(by_range > 0, "premise: the history was asked for");
    for _ in 1..MAX_REFUSED_IDS_PER_GROUP / share {
        fx.alice_refetches(&relays).await;
    }
    let by_id = asked.requests().len();
    assert!(
        by_id == MAX_REFUSED_IDS_PER_GROUP / REFETCH_IDS_PER_REQ && asked.ranges() == by_range,
        "a range a pass had just left unsettled was walked again by the next sweep",
    );

    // Now all of it waits: nothing is asked, by id or as a range.
    for _ in 0..3 {
        fx.alice_refetches(&relays).await;
    }
    assert!(
        (asked.requests().len(), asked.ranges()) == (by_id, by_range),
        "a circle whose owed ids and range were all waiting was asked for something",
    );
    assert!(
        fx.owes_a_range(),
        "the range a waiting circle owes was forgotten",
    );

    // A minute on, the range's first wait is over: it is asked for again —
    // and has then earned two minutes. The ids asked for with it at this
    // sweep have too; the rest were last asked for a minute ago.
    clock.at(60);
    fx.alice_refetches(&relays).await;
    assert!(
        asked.ranges() > by_range,
        "the range was not asked for again when its own wait was over",
    );
    let (by_id, by_range) = (asked.requests().len(), asked.ranges());
    // Two minutes in: ids are due and are asked for; the range is not.
    clock.at(120);
    fx.alice_refetches(&relays).await;
    assert!(
        asked.requests().len() > by_id && asked.ranges() == by_range,
        "the range was asked for with the circle's ids before its own wait was over, or the \
         ids waited for the range",
    );
    clock.at(180);
    fx.alice_refetches(&relays).await;
    assert!(
        asked.ranges() > by_range,
        "the range was not asked for when the wait it had earned was over",
    );
}

/// An id no relay produced is discharged only once EVERY relay asked has
/// answered without it: one relay's empty answer says nothing about a relay
/// that never answered. So it stays owed — and is asked for again only when
/// the wait it has earned is over, which doubles: of six sweeps over three
/// minutes, three ask for it, at the first, a minute later, and two minutes
/// after that. A relay is not asked for the same id at every sweep for ever,
/// and nothing is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_id_one_relay_never_answers_for_stays_owed_and_is_asked_for_on_a_doubling_wait() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let (fx, clock) = TwoMemberCircle::alice_founded_on_a_still_clock(&[&relay.url, DEAD]).await;
    // Never published: no relay holds it.
    let junk = fx.junk();
    retire_on_the_retry_budget(&fx, &junk).await;

    let mut asked_at = Vec::new();
    for secs in [0, 30, 60, 90, 120, 180] {
        clock.at(secs);
        let before = asked.times(&junk.id);
        let _ = sweep(&fx.alice).await;
        if asked.times(&junk.id) > before {
            asked_at.push(secs);
        }
    }
    assert_eq!(
        asked_at,
        [0, 60, 180],
        "the seconds at which a relay was asked for one refused id over six sweeps",
    );
    clock.at(180 + 239);
    assert!(
        fx.due().is_empty(),
        "premise: not due again before its third wait is over",
    );
    clock.at(180 + 240);
    assert!(
        fx.due() == [junk.id],
        "an id no sweep could discharge was forgotten",
    );
}

/// A refused event a relay comes to hold is fetched when the wait its id has
/// earned is over, not before, and is then discharged: delivered, it is not
/// asked for again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_event_a_relay_comes_to_hold_is_fetched_when_its_wait_is_over() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let (fx, clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url, DEAD]).await;
    let location = fx.bob_location().await;
    relay.hold_only(&[]).await;
    fx.alice_owes(&[location.id], clock.secs());
    let relays = RelayManager::new();

    fx.alice_refetches(&relays).await;
    assert_eq!(
        asked.times(&location.id),
        1,
        "premise: asked for, and found on no relay that answered",
    );
    relay.seed(std::slice::from_ref(&location)).await;

    clock.at(30);
    fx.alice_refetches(&relays).await;
    assert!(
        asked.times(&location.id) == 1 && !fx.bob_location_reached_alice(),
        "a refused id was asked for again before its wait was over",
    );
    clock.at(60);
    fx.alice_refetches(&relays).await;
    clock.at(3_600);
    assert!(
        asked.times(&location.id) == 2 && fx.due().is_empty() && fx.bob_location_reached_alice(),
        "a refused event its relay had come to hold was not fetched when its wait was over, \
         or was not discharged once delivered",
    );
    let _ = sweep(&fx.alice).await;
    assert_eq!(
        asked.times(&location.id),
        2,
        "a delivered event was asked for again",
    );
}

/// An id every relay of the circle answers without is gone: it is discharged,
/// and no relay is asked for it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_id_every_relay_answers_without_is_discharged() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let fx = TwoMemberCircle::alice_founded(&[&relay.url]).await;
    let junk = fx.junk();
    retire_on_the_retry_budget(&fx, &junk).await;

    let _ = sweep(&fx.alice).await;
    let _ = sweep(&fx.alice).await;
    assert_eq!(
        asked.times(&junk.id),
        1,
        "proven gone from every relay, it is not asked for again"
    );
    assert!(
        fx.alice
            .circle
            .receive_state()
            .refused_owes(&fx.group)
            .is_empty(),
        "an id every relay answered without is still owed"
    );
}

/// A relay's answer to a request by id is read for the ids asked alone: an
/// event it sends beside them that no request named is not taken in, and
/// proves nothing about the ids — one it did not send is discharged as absent
/// by that one request, not asked for again on the strength of the stray.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_by_id_is_read_for_the_asked_ids_alone() {
    let relay = ScriptedRelay::start();
    let fx = TwoMemberCircle::on(&[relay.url()]).await;
    let unasked = fx.bob_location().await;
    let by_id = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&by_id);
    relay.answer(
        move |filter| {
            let asks_by_id = filter.ids.is_some();
            if asks_by_id {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            asks_by_id
        },
        vec![Frame::Event(unasked.clone()), Frame::Eose],
    );
    fx.alice_owes(&random_ids(1), now_secs());

    fx.alice_refetches(&RelayManager::new()).await;

    assert_eq!(
        by_id.load(Ordering::SeqCst),
        1,
        "an id the relay answered without was asked for again because of an event nobody asked for",
    );
    assert!(
        fx.alice
            .circle
            .receive_state()
            .refused_owes(&fx.group)
            .is_empty(),
        "an id the only relay answered without was not discharged",
    );
    assert!(
        !fx.bob_location_reached_alice(),
        "an event no request named was taken in from an answer by id",
    );
    assert!(
        reads(&fx.alice, &unasked).await,
        "premise: alice reads the event when she is handed it"
    );
}

/// Absence is proved only by an answer that could have held the event.
///
/// A relay may clamp a REQ's `limit` below what matches it: it then sends a
/// subset of what it holds and its EOSE. An id left out of such an answer
/// is not gone — read as gone, an event the relay holds would stop being
/// owed with nobody having delivered it (Security Rule 12). It is asked for
/// again by itself, and only an answer that brings nothing ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_id_a_relay_left_out_beside_others_it_sent_is_asked_for_again_and_not_given_up() {
    let relay = ScriptedRelay::start();
    let fx = TwoMemberCircle::on(&[relay.url()]).await;
    let held: Vec<Event> = (0..3)
        .map(|index| unopenable_at(&fx.like(), index, stamp(now_secs() - 60)))
        .collect();
    let ids: Vec<EventId> = held.iter().map(|event| event.id).collect();
    // The relay holds all three and sends one a REQ: the first of those it
    // is asked for.
    let served = Arc::new(AtomicUsize::new(0));
    for (index, event) in held.iter().enumerate() {
        let (before, own) = (ids[..index].to_vec(), ids[index]);
        let served = Arc::clone(&served);
        relay.answer(
            move |filter| {
                let named = filter.ids.as_ref();
                let first = named.is_some_and(|named| {
                    named.contains(&own) && !before.iter().any(|id| named.contains(id))
                });
                if first {
                    served.fetch_add(1, Ordering::SeqCst);
                }
                first
            },
            vec![Frame::Event(event.clone()), Frame::Eose],
        );
    }
    fx.alice_owes(&ids, now_secs());
    let relays = RelayManager::new();

    fx.alice_refetches(&relays).await;
    assert_eq!(
        served.load(Ordering::SeqCst),
        REFETCH_REQS_PER_SWEEP,
        "premise: the sweep's share is two requests, each answered with one event",
    );
    // `assert!`, not `assert_eq!`: an id is never formatted (Security Rule 15).
    assert!(
        fx.due() == [ids[2]],
        "an id a relay left out of an answer that brought others was given up as gone, or \
         was not asked for again by itself and lost its turn",
    );

    fx.alice_refetches(&relays).await;
    assert!(
        served.load(Ordering::SeqCst) == 3 && fx.due().is_empty(),
        "the id left over was not asked for by the next sweep, or is still owed after the \
         relay sent its event",
    );
}

/// A backlog of refused ids bigger than one sweep's share is asked for in
/// REQs no bigger than a relay is asked to answer, each capped at what it
/// names, and the next sweep starts with the ids that waited longest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_backlog_is_asked_for_in_bounded_requests_oldest_first() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    // One relay never answers, so nothing is discharged and every id stays owed.
    let (fx, clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url, DEAD]).await;
    let share = REFETCH_IDS_PER_REQ * REFETCH_REQS_PER_SWEEP;
    let owed = random_ids(share + 88);
    fx.alice_owes(&owed, clock.secs());

    let _ = sweep(&fx.alice).await;
    let first = asked.requests();
    assert_eq!(
        first.len(),
        REFETCH_REQS_PER_SWEEP,
        "one sweep's share, no more"
    );
    for (ids, limit) in &first {
        assert!(
            *ids <= REFETCH_IDS_PER_REQ,
            "no REQ names more ids than a relay is asked to take"
        );
        assert_eq!(
            *limit,
            Some(*ids),
            "and none can be answered with more than it names"
        );
    }
    let never_asked: Vec<_> = owed
        .iter()
        .filter(|id| !asked.contains(id))
        .copied()
        .collect();
    assert_eq!(never_asked.len(), 88);

    // Every id is due: what goes first is what waited longest.
    clock.at(60);
    asked.forget();
    let _ = sweep(&fx.alice).await;
    assert!(
        never_asked.iter().all(|id| asked.contains(id)),
        "the ids the last sweep could not reach go first"
    );
}

// ============================================================================
// A new epoch asks at once
// ============================================================================

/// A circle that reaches a new epoch is asked for what it owes at once: on
/// the live plane, which holds no REQ of its own to ask with, by the status
/// the app answers with a refetch — and not when its circle owes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_epoch_on_the_live_plane_asks_for_what_its_circle_owes() {
    for owes in [true, false] {
        let relay = SeededRelay::run().await;
        let fx = TwoMemberCircle::on(&[&relay.url]).await;
        if owes {
            fx.alice_owes(&random_ids(1), now_secs());
        }
        let commit = fx.bob_commits(&relay).await;
        let bus = EventBus::new();
        let mut carried = bus.subscribe();
        let processor = EngineProcessor::new(Arc::clone(&fx.alice.circle), bus);
        let before = epoch(&fx.alice, &fx.group);
        let _ = processor
            .process_group_event(&commit, &fx.nostr_group_id)
            .await;
        assert_eq!(
            epoch(&fx.alice, &fx.group),
            before + 1,
            "premise: the plane applied the commit",
        );
        let mut asked = false;
        while let Ok(event) = carried.try_recv() {
            asked |= matches!(
                event,
                LiveSyncEvent::Status {
                    reason: SyncStatusReason::RefetchOwed
                }
            );
        }
        assert_eq!(
            asked, owes,
            "a circle that reached a new epoch was not asked for what it owes, or one that \
             owes nothing was",
        );
    }
}

/// A new epoch inside a sweep asks for the circle's owed ids there and then,
/// out of the sweep's own share: a relay is asked no more often than it
/// would have been, only sooner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_epoch_inside_a_sweep_costs_a_relay_no_request_beyond_the_sweeps_share() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    // One relay never answers, so nothing is discharged and every id stays owed.
    let fx = TwoMemberCircle::on(&[&relay.url, DEAD]).await;
    fx.alice_owes(
        &random_ids(REFETCH_IDS_PER_REQ * (REFETCH_REQS_PER_SWEEP + 1)),
        now_secs(),
    );
    let commit = fx.bob_commits(&relay).await;
    relay.hold_only(std::slice::from_ref(&commit)).await;
    let before = epoch(&fx.alice, &fx.group);

    let _ = sweep(&fx.alice).await;
    assert_eq!(
        epoch(&fx.alice, &fx.group),
        before + 1,
        "premise: the sweep's window brought the commit and the epoch moved in it",
    );
    assert_eq!(
        asked.requests().len(),
        REFETCH_REQS_PER_SWEEP,
        "a sweep in which the circle reached a new epoch asked a relay for refused ids more \
         often than its share",
    );
}

// ============================================================================
// Past the cap: the circle's history
// ============================================================================

/// Whether `query` is a sweep's ordinary window: one that starts somewhere.
fn is_a_window(query: &Filter) -> bool {
    query.since.is_some_and(|since| since.as_secs() > 0)
}

/// A relay that refuses every windowed query and serves the rest, and does
/// not speak NIP-77: its answer to the window never carries an object, so only
/// a refetch of the history from its start brings it back.
async fn a_relay_withholding_its_window() -> SeededRelay {
    SeededRelay::judging(|query| {
        if is_a_window(query) {
            Admits::Refuse
        } else {
            Admits::Serve
        }
    })
    .await
    .without_negentropy()
    .await
}

/// A refusal recorded while a range pass runs widens the range past what the
/// pass asked for, so the pass — however whole its answer — must not discharge
/// it: the redelivery that refusal is owed has not happened (Rule 12).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_recorded_during_a_range_pass_keeps_the_range_owed() {
    type Record = Box<dyn Fn() + Send + Sync>;
    let during: Arc<Mutex<Option<Record>>> = Arc::default();
    let fired = Arc::new(AtomicBool::new(false));
    let relay = {
        let (during, fired) = (Arc::clone(&during), Arc::clone(&fired));
        SeededRelay::judging(move |query| {
            if is_a_window(query) {
                return Admits::Refuse;
            }
            if query.ids.is_none() {
                let record = during.lock().unwrap().take();
                if let Some(record) = record {
                    record();
                    fired.store(true, Ordering::SeqCst);
                }
            }
            Admits::Serve
        })
        .await
        .without_negentropy()
        .await
    };
    let (fx, clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url]).await;
    fx.alice_owes(&random_ids(MAX_REFUSED_IDS_PER_GROUP + 1), clock.secs());
    let range = || fx.alice.circle.receive_state().refused_range(&fx.group);
    let read = range().expect("precondition: a range is owed");
    let record: Record = {
        let store = CircleStorage::new(&fx.alice.dir.path().join(CIRCLES_DB_FILENAME), None)
            .expect("the circle store opens");
        let (group, later) = (fx.group.clone(), clock.secs() + 1);
        // Enough to overflow the by-id ledger however much of it this
        // sweep's by-id refetch has already discharged.
        Box::new(move || {
            assert!(store.record(&group, &random_ids(MAX_REFUSED_IDS_PER_GROUP + 1), later));
        })
    };
    *during.lock().unwrap() = Some(record);

    fx.alice_refetches(&RelayManager::new()).await;

    assert!(
        fired.load(Ordering::SeqCst),
        "anti-vacuity: the refusal landed during the range pass"
    );
    let after = range().expect("the range stays owed for the later refusal");
    assert!(
        after.generation > read.generation && after.until_secs > read.until_secs,
        "and it is the widened range, not the one read"
    );

    // The pass that reads the widened range ends it.
    clock.at(60);
    fx.alice_refetches(&RelayManager::new()).await;
    assert!(
        !fx.owes_a_range(),
        "a range answered in full with nothing recorded meanwhile stays owed"
    );
}

/// What the live plane runs on `RefetchOwed`: the redelivery alone, only for a
/// circle that owes one. No window is swept, so a stranger's flood of refusals
/// cannot turn each into a full catch-up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refetch_request_runs_only_the_owed_redelivery() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    let relays = RelayManager::new();

    fx.alice_refetches(&relays).await;
    assert!(
        asked.requests().is_empty() && asked.ranges() == 0,
        "a circle that owes nothing is not asked anything"
    );

    let owed = random_ids(1);
    fx.alice_owes(&owed, now_secs());
    fx.alice_refetches(&relays).await;

    assert!(asked.contains(&owed[0]), "the owed id is asked for");
    assert_eq!(asked.ranges(), 0, "and no window is swept");
}

/// Refusals past the per-circle cap are owed as the circle's history instead:
/// a sweep walks the range down, brings back what the window never carried,
/// and discharges the range once every relay answered it in full.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_past_the_cap_are_redelivered_as_a_history_range() {
    let relay = a_relay_withholding_its_window().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    let _ = fx.bob_location().await;
    let _ = sweep(&fx.alice).await;
    assert!(
        !fx.bob_location_reached_alice(),
        "precondition: the sweep's own window never carried it"
    );

    fx.alice_owes(&random_ids(MAX_REFUSED_IDS_PER_GROUP + 1), now_secs());
    assert!(fx.owes_a_range(), "premise: the circle owes its history");
    let _ = sweep(&fx.alice).await;

    assert!(
        fx.bob_location_reached_alice(),
        "the history range brought back what the cursor had passed"
    );
    assert!(
        !fx.owes_a_range(),
        "answered in full, the range is discharged"
    );
}

/// A history range that reaches back across a rotation of the circle's
/// routing id by another client's admin is asked for under the prior id as
/// well: what was sent before the rotation was sent under it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_history_range_reaching_back_across_a_rotation_is_asked_under_the_prior_id() {
    let relay = a_relay_withholding_its_window().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    let location = fx.bob_location().await;

    // Straight on Bob's engine, as another client's admin would: Haven never
    // rotates a routing id itself.
    let rotated: [u8; 32] = rand::random();
    let routing = NostrRoutingV1::new(rotated, vec![relay.url.clone()]).expect("a routing state");
    relay.hold_only(&[]).await;
    let mut drive = fx.bob.host().drive().await.expect("a hold");
    let made = drive
        .send_host_change(SendIntent::UpdateAppComponents {
            group_id: fx.group.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data: encode_nostr_routing_v1(&routing).expect("the component encodes"),
            }],
        })
        .await;
    drop(drive);
    assert!(matches!(made, Ok(Ok(_))), "bob rotates the routing id");
    let rotation = relay.group_messages().await.remove(0);
    fx.alice_applies(&rotation).await;
    assert!(
        ngid(&fx.alice, &fx.group) == rotated,
        "premise: alice's circle follows the rotation"
    );
    relay.hold_only(std::slice::from_ref(&location)).await;

    let _ = sweep(&fx.alice).await;
    assert!(
        !fx.bob_location_reached_alice(),
        "precondition: the sweep's own window never carried it"
    );

    fx.alice_owes(&random_ids(MAX_REFUSED_IDS_PER_GROUP + 1), now_secs());
    let _ = sweep(&fx.alice).await;
    assert!(
        fx.bob_location_reached_alice(),
        "the history range did not bring back what was sent under the prior routing id",
    );
}

// ============================================================================
// A flood of envelopes and the user's own send (T-FOREGROUND-PEEL)
// ============================================================================

/// Whether rows Alice's engine could not open are still untried at her epoch.
async fn untried(fx: &TwoMemberCircle) -> bool {
    fx.alice
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(Some(&fx.group), |rt| {
            rt.deferred_peel_cutoff_delay_ms(&fx.group)
        })
        .unwrap_or_else(|_| panic!("the schedule is read"))
        == Some(0)
}

/// One advance of Alice's circle, and no more.
async fn advances_once(fx: &TwoMemberCircle) {
    let mut rx = fx
        .alice
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold");
    let advanced = fx
        .alice
        .circle
        .receive_state()
        .advance(&mut rx, fx.alice.host(), &fx.group, Duration::ZERO)
        .await;
    drop(rx);
    assert!(matches!(advanced, Ok(Ok(_))), "the advance runs");
}

/// Bob's commit has re-armed every row Alice could not open: applied by an
/// advance cut after one try, as a commit is on a device too slow for more.
async fn rearm(fx: &TwoMemberCircle, relay: &SeededRelay) {
    let commit = fx.bob_commits(relay).await;
    let before = epoch(&fx.alice, &fx.group);
    let _ = fx
        .alice
        .circle
        .ingest_for_test(&commit)
        .await
        .expect("alice takes the commit");
    let (db, key) = mls_db(fx.alice.dir.path());
    slow_deferred_peel_writes_for_test(&db, &key, 1).expect("arm");
    fx.alice.clocks.pass_the_window();
    for _ in 0..8 {
        if epoch(&fx.alice, &fx.group) > before {
            break;
        }
        advances_once(fx).await;
    }
    assert_eq!(
        epoch(&fx.alice, &fx.group),
        before + 1,
        "premise: bob's commit is applied"
    );
    assert!(
        untried(fx).await,
        "anti-vacuity: the flood is still untried when the user sends"
    );
}

/// More envelopes nothing opens than one advance and a send's own preflight
/// try, deferred on Alice.
async fn flood(fx: &TwoMemberCircle) {
    const ROWS: u32 = 200;
    let like = fx.like();
    for index in 0..ROWS {
        let envelope = unopenable(&like, index);
        let _ = fx
            .alice
            .circle
            .ingest_for_test(&envelope)
            .await
            .expect("the ingest runs");
    }
    resolve(&fx.alice, &fx.group).await;
}

/// Alice's own location, sealed as the app does in a hold of `mode`.
async fn alice_seals(fx: &TwoMemberCircle, mode: DriveMode) -> SealOutcome {
    fx.alice
        .circle
        .seal_location_driven(&fx.group, &LocationMessage::new(48.85, 2.35), mode, 0)
        .await
        .expect("the send runs")
}

/// A deferred-peel store a non-member filled to MDK's cap costs the user no
/// location on a device whose every advance is cut short: each row a commit
/// re-arms gets its try before the send, so the send's own preflight — four
/// rows a send, queuing the send when spent — finds nothing left to try
/// (`docs/MDK_UPSTREAM_TRACKER.md` T-FOREGROUND-PEEL).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_deferred_peel_store_never_defers_the_next_location_send() {
    // The foreground's send, and the background's, which makes no commit.
    for mode in [DriveMode::Full, DriveMode::FinishOnly] {
        let relay = SeededRelay::run().await;
        let (fx, _clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url]).await;
        flood(&fx).await;
        fx.fill_alice_deferral_store().await;
        rearm(&fx, &relay).await;
        // Advances cut after a row, as MDK's 500 ms budget cuts them on a
        // slow device: more of them than a drain sized at 64 rows an advance
        // would make.
        let (db, key) = mls_db(fx.alice.dir.path());
        slow_deferred_peel_writes_for_test(&db, &key, 6).expect("arm");

        let sent = alice_seals(&fx, mode).await.seal;
        assert!(
            matches!(sent, LocationSeal::Sealed { .. }),
            "the next location is sent, not deferred behind a stranger's flood \
             ({mode:?}: {sent:?})",
        );
        assert!(
            slow_deferred_peel_writes_left_for_test(&db, &key).expect("read") == 0,
            "anti-vacuity: the slow rows were tried ({mode:?})"
        );
    }
}

/// A send whose drain runs out of time begins no further advance: it is held
/// behind the stored input, with nothing sealed, published or lost, and the
/// next wake with room drains the flood and sends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_whose_drain_runs_out_is_held_and_the_next_wake_drains_on() {
    let relay = SeededRelay::run().await;
    let (fx, clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url]).await;
    flood(&fx).await;
    rearm(&fx, &relay).await;
    let sent = ids_of(&relay.group_messages().await);

    // Every look at the clock finds the whole of a send's time gone.
    clock.a_look_costs.store(ROW_BUDGET_MS, Ordering::SeqCst);
    let held = alice_seals(&fx, DriveMode::FinishOnly).await;
    clock.a_look_costs.store(0, Ordering::SeqCst);
    assert!(
        matches!(held.seal, LocationSeal::Deferred(SendHeld::StoredInput)),
        "a send with no room for the drain was not held behind the stored input: {:?}",
        held.seal,
    );
    assert!(
        untried(&fx).await,
        "the flood is no longer there for the next wake to drain",
    );
    assert!(
        ids_of(&relay.group_messages().await) == sent,
        "a held send had something published"
    );

    let made = alice_seals(&fx, DriveMode::FinishOnly).await.seal;
    let LocationSeal::Sealed {
        event: Some(event), ..
    } = made
    else {
        panic!("the next wake with room did not drain the flood and send: {made:?}");
    };
    let read = fx
        .bob
        .circle
        .ingest_for_test(&event)
        .await
        .expect("bob takes the location");
    assert!(
        has_fix(&read, &fx.alice, 48.85),
        "what the next wake sent is not alice's location"
    );
}

/// A drain stops at its budget: with none left it takes one advance and
/// leaves the rest of the flood to later passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spent_drain_budget_leaves_the_flood_to_later_passes() {
    let relay = SeededRelay::run().await;
    let (fx, _clock) = TwoMemberCircle::on_a_still_clock(&[&relay.url]).await;
    flood(&fx).await;
    rearm(&fx, &relay).await;

    advances_once(&fx).await;
    assert!(
        untried(&fx).await,
        "a spent budget drains no further than its first advance"
    );
    resolve(&fx.alice, &fx.group).await;
    assert!(!untried(&fx).await, "the later passes never drained it");
}

// ============================================================================
// The NIP-77 pass
// ============================================================================

/// An event the NIP-77 pass recovers and the engine has no room for is never
/// on record as held: the inventory lacks it, the sweep's cursor stays at or
/// below it, and the next pass asks for it again — its redelivery
/// (Security Rule 12). Once the refused ledger owes it by id, no pass asks
/// for it: the ledger's own doubling wait is in charge of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconciled_event_the_engine_refuses_is_owed_by_id_and_never_recorded() {
    let asked = Asked::default();
    let relay = asked.told_by_a_relay().await;
    let fx = TwoMemberCircle::on(&[&relay.url]).await;
    fx.fill_alice_deferral_store().await;
    let (location, _commit) = fx.bob_location_one_epoch_ahead(&relay).await;
    // A full page of junk in the second above it: no page of the pager
    // reaches it, and only the pass can.
    let location = dated(&location, stamp(now_secs() - 60));
    let above = stamp(secs_of(&location) + 1);
    let mut held = vec![location.clone()];
    held.extend((0..CATCHUP_MAX_EVENTS_PER_PAGE).map(|index| {
        EventBuilder::new(Kind::MlsGroupMessage, format!("cGlsZQ-{index}"))
            .tags(
                [fx.group_hex(), hex::encode([0x11_u8; 32])]
                    .map(|id| Tag::parse(["h", &id]).expect("a tag")),
            )
            .custom_created_at(above)
            .finalize(&Keys::generate())
            .expect("sign")
    }));
    relay.hold_only(&held).await;
    let state = fx.alice.circle.receive_state();
    let relays = RelayManager::new();
    let mut at = u64::try_from(now_secs()).expect("after 1970") * 1_000;
    let asked_by_the_pass = || {
        asked.count(|ask| {
            ask.routed
                && ask
                    .ids
                    .as_ref()
                    .is_some_and(|ids| ids.contains(&location.id))
        })
    };
    let mut pass = || {
        at += NEG_PASS_SPACING_MS + 1_000;
        set_pass_clock_for_test(state, at);
        sweep_over(&fx.alice, &relays)
    };

    let _ = pass().await;
    assert_eq!(
        asked_by_the_pass(),
        1,
        "premise: the pass asked for the event by id"
    );
    assert!(
        !fx.bob_location_reached_alice() && state_of(&fx.alice, &location).is_none(),
        "premise: the engine refused it"
    );
    let until = u64::try_from(now_secs()).expect("after 1970") + 1;
    let inventory = reconciliation_inventory(fx.alice.host(), &fx.nostr_group_id, until)
        .expect("the inventory is read");
    assert!(
        !inventory.contains(&location.id),
        "a refused event is on record as held"
    );
    assert!(
        fx.alice_cursor()
            .is_none_or(|ms| ms <= secs_of(&location) * 1000),
        "the cursor passed an event the engine kept nothing of"
    );

    let _ = pass().await;
    assert_eq!(
        asked_by_the_pass(),
        2,
        "nothing else owes it, so the next pass asks again"
    );

    fx.alice_owes(&[location.id], now_secs());
    let _ = pass().await;
    assert_eq!(
        asked_by_the_pass(),
        2,
        "a pass asked by id for what the refused ledger already owes"
    );
}
