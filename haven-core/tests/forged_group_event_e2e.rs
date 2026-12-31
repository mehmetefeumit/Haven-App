//! A relay that holds no key cannot make a device lose a group message, a
//! commit or an invitation by forging a copy of it.
//!
//! A kind-445 a relay rewrites is not readable and not believed — the MLS layer
//! sees to that. What a forgery could do instead is take the genuine event's
//! place: every id-keyed memory between the socket and the group state (the
//! pager's seen set, the engine's seen set and its stored deferred row, the
//! refused-object ledger) records a verdict under an id, and a forgery's verdict
//! filed there would make the genuine event read as a repeat (Security Rule 12).
//! So Haven verifies each relay event itself, before any of them
//! (`relay::verified`). The catch-up sweep, the refused-object redelivery and
//! both live planes are driven here against real MLS circles.
//!
//! No test waits on time: a sweep ends on its relays' `EOSE`, a live plane is
//! read after the engine's own backlog settle.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cgka_traits::maintenance::{SystemWallClock, WallClock};
use haven_core::circle::{
    default_relays, set_default_relays_for_test, CircleConfig, CircleManager, CircleStorage,
    CIRCLES_DB_FILENAME,
};
use haven_core::nostr::mls::types::GroupId;
use haven_core::nostr::mls::{
    RefusedRedeliveryLedger as _, REFETCH_SPACING_BASE_SECS, REFETCH_SPACING_CAP_SECS,
};
use haven_core::profile::{profile_relay_pool_default, set_profile_relays_for_test};
use haven_core::relay::catchup::{run_catchup_in_background, run_refused_refetch};
use haven_core::relay::live_sync::{BacklogOutcome, CircleSpec, LiveSyncCore, LiveSyncEvent};
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::{
    discovery_relays, normalize_relay_url, set_discovery_relays_for_test, RelayManager,
};
use nostr::prelude::{Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, Tag, Timestamp};
use tokio::sync::broadcast::error::TryRecvError;

mod helpers;
use helpers::drive::{epoch, is_at, ngid, sealed_by, stored_fix, MemberClocks};
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log, haven_core_lines, invitable,
    joins, CircleMember,
};

const LATITUDE: f64 = 52.370_216;

/// Alice (admin) and Bob, real co-members with a store each, in a circle whose
/// relay list is the test's.
struct Circle {
    alice: CircleMember,
    bob: CircleMember,
    group: GroupId,
}

/// Alice creates the circle and invites Bob: the circle, and the gift wrap Bob
/// has yet to open.
async fn invite(alice: CircleMember, relays: &[String]) -> (Circle, Event) {
    // His convergence window ends by itself: a sweep waits it out in place.
    let bob = CircleMember::running();
    let created = alice
        .circle
        .create_circle(
            &alice.keys,
            vec![invitable(&bob).await],
            &CircleConfig::new("Forged Event Circle").with_relays(relays.to_vec()),
        )
        .await
        .expect("create the circle");
    let circle = Circle {
        alice,
        bob,
        group: created.circle.mls_group_id,
    };
    (circle, created.welcome_events[0].event.clone())
}

async fn circle_on(relays: &[String]) -> Circle {
    circle_of(CircleMember::running(), relays).await
}

async fn circle_of(alice: CircleMember, relays: &[String]) -> Circle {
    let (circle, gift_wrap) = invite(alice, relays).await;
    joins(&circle.bob, &gift_wrap).await;
    circle
}

impl Circle {
    /// The relay Bob's sweep reads first: the first of his stored list.
    fn bobs_first_relay(&self) -> String {
        let circles = self
            .bob
            .circle
            .get_visible_circles()
            .expect("bob's circles");
        circles[0].circle.relays[0].clone()
    }

    fn epoch(&self, member: &CircleMember) -> u64 {
        epoch(member, &self.group)
    }

    /// One confirmed admin commit from Alice (Rule 13), as a relay stores it:
    /// it adds a relay of this process, which holds nothing, to `relays`.
    async fn alice_commits(&self, relays: &[String]) -> Event {
        let mut relays = relays.to_vec();
        relays.push(hermetic()[0].url().to_owned());
        self.alice
            .circle
            .update_relays_for_test(&self.group, &relays)
            .await
            .expect("alice makes a relay-list commit")
    }

    /// One catch-up sweep of Bob's, as a background wake runs it.
    async fn bob_sweeps(&self, relay_mgr: &RelayManager) {
        let sends = BackgroundSends {
            permitted: false,
            window: None,
            epoch: 0,
        };
        let _ = run_catchup_in_background(&self.bob.circle, relay_mgr, 60, sends).await;
    }

    fn spec(&self, relay: &ScriptedRelay) -> CircleSpec {
        CircleSpec {
            group_id_hex: hex::encode(ngid(&self.alice, &self.group)),
            relays: vec![relay.url().to_owned()],
        }
    }
}

/// `genuine` under its own id and signature with other content: the id no
/// longer matches the fields.
fn other_content(genuine: &Event) -> Event {
    let mut forged = genuine.clone();
    forged.content.push('A');
    forged
}

/// `genuine` under its own id with another signature: the id still matches,
/// so only a signature check tells it apart.
fn other_signature(genuine: &Event) -> Event {
    let mut forged = genuine.clone();
    forged.sig = EventBuilder::new(Kind::TextNote, "another event")
        .finalize(&Keys::generate())
        .expect("a locally built event signs")
        .sig;
    forged
}

type Forge = fn(&Event) -> Event;

const SHAPES: [(&str, Forge); 2] = [("content", other_content), ("signature", other_signature)];

fn asks_for_kind(kind: Kind) -> impl Fn(&Filter) -> bool + Send + Sync + 'static {
    move |filter| filter.kinds.as_ref().is_some_and(|k| k.contains(&kind))
}

fn frames(unasked: Option<&Event>, answer: Vec<Event>) -> Vec<Frame> {
    unasked
        .cloned()
        .map(Frame::Unasked)
        .into_iter()
        .chain(answer.into_iter().map(Frame::Event))
        .chain(std::iter::once(Frame::Eose))
        .collect()
}

/// A hostile relay and an honest one, the hostile one listed first. A circle
/// keeps its relay list sorted, so which of two relays is asked — and read —
/// first is a fact about their addresses.
fn hostile_listed_before_honest() -> (ScriptedRelay, ScriptedRelay, Vec<String>) {
    let (a, b) = (ScriptedRelay::start(), ScriptedRelay::start());
    let (hostile, honest) = if a.url() < b.url() { (a, b) } else { (b, a) };
    let relays = vec![hostile.url().to_owned(), honest.url().to_owned()];
    (hostile, honest, relays)
}

/// A relay that hangs up on every connection before the handshake. Its port
/// stays bound for the life of the test, so no other relay of this process can
/// come to answer on it.
async fn relay_that_never_answers() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a port");
    let url = format!("ws://{}", listener.local_addr().expect("local address"));
    tokio::spawn(async move {
        while let Ok((connection, _)) = listener.accept().await {
            drop(connection);
        }
    });
    url
}

/// Points the discovery plane, the profile pool and the account seed of this
/// binary at relays of its own that hold nothing. No test here means to reach
/// any of them; every test starts here so that a path which did would find a
/// relay of this process and never a production host.
fn hermetic() -> &'static [ScriptedRelay; 3] {
    static PLANES: OnceLock<[ScriptedRelay; 3]> = OnceLock::new();
    PLANES.get_or_init(|| {
        let relays = [
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        ];
        let urls: Vec<String> = relays
            .iter()
            .filter_map(|relay| normalize_relay_url(relay.url()))
            .collect();
        assert_eq!(urls.len(), 3, "a loopback url did not normalize");
        set_default_relays_for_test(urls[..1].to_vec()).expect("install the account seed");
        set_discovery_relays_for_test(urls[..1].to_vec()).expect("install the discovery plane");
        set_profile_relays_for_test(urls).expect("install the profile pool");
        relays
    })
}

/// The three relay lists this crate falls back to are production hosts unless
/// a test overrides them. `hermetic` overrides all three, and this is what
/// says so when one is dropped.
#[test]
fn every_fallback_relay_list_of_this_binary_is_a_relay_of_its_own() {
    hermetic();
    for fallback in [
        default_relays(),
        discovery_relays(),
        profile_relay_pool_default(),
    ] {
        assert!(!fallback.is_empty(), "a fallback list read as empty");
        for relay in fallback {
            assert!(
                relay.starts_with("ws://127.0.0.1:"),
                "a production relay is reachable from a test of this binary"
            );
        }
    }
}

// ── The catch-up sweep ──────────────────────────────────────────────────────

/// The hostile relay is listed first, so its copy of the commit is the one the
/// sweep reads first, and the honest relay's genuine copy arrives as a repeat
/// of that id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_copy_of_a_commit_does_not_cost_the_commit() {
    hermetic();
    let mut lost = Vec::new();
    for (shape, forge) in SHAPES {
        let (hostile, honest, relays) = hostile_listed_before_honest();
        let fx = circle_on(&relays).await;
        let before = fx.epoch(&fx.bob);

        let commit = fx.alice_commits(&relays).await;
        hostile.answer(
            asks_for_kind(Kind::Custom(445)),
            frames(Some(&commit), vec![forge(&commit)]),
        );
        honest.answer(asks_for_kind(Kind::Custom(445)), frames(None, vec![commit]));

        assert!(
            fx.bobs_first_relay() == hostile.url(),
            "precondition: the sweep reads the hostile relay first"
        );
        fx.bob_sweeps(&RelayManager::new()).await;
        if fx.epoch(&fx.bob) != before + 1 {
            lost.push(shape);
        }
    }
    assert!(
        lost.is_empty(),
        "a forgery from the first-listed relay cost the device the commit, in \
         these shapes: {lost:?}"
    );
}

/// The durable form. A location sent one epoch ahead is kept by the engine
/// until its commit arrives. A relay that replays the location under another
/// signature needs no prime — the honest delivery was the prime — and were the
/// forgery's rejection filed against the kept row, the location would never be
/// read: not when its commit arrives, and not when it is served again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_copy_of_a_held_location_does_not_cost_it_when_its_commit_arrives() {
    hermetic();
    let (hostile, honest, relays) = hostile_listed_before_honest();
    let fx = circle_on(&relays).await;
    let relay_mgr = RelayManager::new();
    let group_events = || asks_for_kind(Kind::Custom(445));
    let delivered = || {
        fx.bob
            .circle
            .snapshot_last_known_for_circle(
                &ngid(&fx.bob, &fx.group),
                haven_core::util::unix_now_secs(),
            )
            .expect("bob's stored peer locations")
    };

    let commit = fx.alice_commits(&relays).await;
    let location = sealed_by(&fx.alice, &fx.group, LATITUDE).await;

    // The location alone: Bob is an epoch behind and can only keep it.
    honest.answer(group_events(), frames(None, vec![location.clone()]));
    fx.bob_sweeps(&relay_mgr).await;
    assert!(delivered().is_empty(), "precondition: the location is held");

    // The forged copy, from the relay listed first.
    hostile.answer(
        group_events(),
        frames(None, vec![other_signature(&location)]),
    );
    assert!(
        fx.bobs_first_relay() == hostile.url(),
        "precondition: the sweep reads the hostile relay first"
    );
    fx.bob_sweeps(&relay_mgr).await;

    // The commit at last, and the location served once more beside it.
    honest.answer(group_events(), frames(None, vec![location, commit]));
    fx.bob_sweeps(&relay_mgr).await;

    assert!(
        delivered().len() == 1 && stored_fix(&fx.bob, &fx.group, &fx.alice, LATITUDE),
        "the held location was never delivered: a forged copy of it was filed \
         against the row the engine kept"
    );
}

// ── The refused-object redelivery ───────────────────────────────────────────

/// An object the engine refused for a local bound is owed another delivery
/// until it arrives or every relay has said it holds none. A forged answer is
/// neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_answer_does_not_discharge_a_refused_object() {
    hermetic();
    let hostile = ScriptedRelay::start();
    let fx = circle_on(&[hostile.url().to_owned(), relay_that_never_answers().await]).await;
    let relay_mgr = RelayManager::new();
    let owed = EventBuilder::new(Kind::Custom(445), "b3BhcXVl")
        .tag(Tag::parse(["h", &hex::encode(ngid(&fx.bob, &fx.group))]).expect("an h tag"))
        .finalize(&Keys::generate())
        .expect("a locally built event signs");
    // The ledger Bob's receive planes keep, written as the engine's refusal
    // of a delivered event writes it.
    let ledger = CircleStorage::new(&fx.bob.dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("bob's circle store opens");
    assert!(ledger.record(&fx.group, &[owed.id], haven_core::util::unix_now_secs()));
    let still_owed = || {
        fx.bob
            .circle
            .receive_state()
            .refused_redeliveries(&fx.group, 8)
            .contains(&owed.id)
    };
    let asked_by_id = {
        let id = owed.id;
        move |filter: &Filter| filter.ids.as_ref().is_some_and(|ids| ids.contains(&id))
    };
    assert!(still_owed(), "premise: the refused object is owed");

    hostile.answer(asked_by_id, frames(Some(&owed), vec![other_content(&owed)]));
    let _ = run_refused_refetch(&fx.bob.circle, &relay_mgr, 20).await;
    assert!(
        !still_owed(),
        "premise: an id just asked for is not asked for again at once"
    );
    // An id a sweep could not discharge is asked for again only after a wait,
    // so "still owed" is read once that wait is over.
    let wait = Duration::from_secs(REFETCH_SPACING_BASE_SECS.unsigned_abs());
    fx.bob.clocks.advance(wait);
    assert!(
        still_owed(),
        "a forged answer discharged an object one relay never answered for"
    );

    // The object itself does discharge it, so "still owed" above is the
    // forgery's doing and not a ledger that never lets go.
    hostile.answer(asked_by_id, frames(None, vec![owed.clone()]));
    let _ = run_refused_refetch(&fx.bob.circle, &relay_mgr, 20).await;
    // Read past the longest wait there is: gone, not waiting.
    let longest = Duration::from_secs(REFETCH_SPACING_CAP_SECS.unsigned_abs());
    fx.bob.clocks.advance(2 * longest);
    assert!(!still_owed(), "the redelivered object was not taken");
}

// ── The live group plane ────────────────────────────────────────────────────

/// Every decrypted location on `bus` so far, as `(sender, content)`.
fn locations(bus: &mut tokio::sync::broadcast::Receiver<LiveSyncEvent>) -> Vec<(String, String)> {
    let mut seen = Vec::new();
    loop {
        match bus.try_recv() {
            Ok(LiveSyncEvent::Location {
                sender_pubkey,
                content,
                ..
            }) => seen.push((sender_pubkey, content)),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return seen,
        }
    }
}

/// Alice's engine reads `answer` as the stored replay of its group REQ, and
/// what reached the bus by the time that replay settled.
async fn live_locations(
    fx: &Circle,
    relay: &ScriptedRelay,
    answer: Vec<Frame>,
) -> Vec<(String, String)> {
    relay.answer(asks_for_kind(Kind::Custom(445)), answer);
    let engine = LiveSyncCore::new_local(Arc::clone(&fx.alice.circle));
    let mut bus = engine.bus().subscribe();
    engine
        .start(&[fx.spec(relay)], &[])
        .await
        .expect("the engine starts");
    assert_eq!(engine.wait_backlog_settled().await, BacklogOutcome::Settled);
    let seen = locations(&mut bus);
    let _ = engine.stop().await;
    seen
}

/// The prime, the forgery, then the genuine location — and the genuine one
/// first. Either way the bus carries the genuine location once and nothing
/// else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_group_plane_delivers_the_genuine_location_beside_a_forgery_of_it() {
    hermetic();
    let mut wrong = Vec::new();
    for (shape, forge) in SHAPES {
        for forgery_first in [true, false] {
            let relay = ScriptedRelay::start();
            let fx = circle_on(&[relay.url().to_owned()]).await;
            let genuine = sealed_by(&fx.bob, &fx.group, LATITUDE).await;
            let answer = if forgery_first {
                frames(Some(&genuine), vec![forge(&genuine), genuine.clone()])
            } else {
                frames(None, vec![genuine.clone(), forge(&genuine)])
            };

            let seen = live_locations(&fx, &relay, answer).await;
            let genuine_once =
                seen.len() == 1 && seen[0].0 == fx.bob.pubkey_hex() && is_at(&seen[0].1, LATITUDE);
            if !genuine_once {
                wrong.push((shape, forgery_first));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "the live plane did not deliver exactly the genuine location, once, for \
         these (forgery, sent first): {wrong:?}"
    );
}

/// Rule 15 over the live plane: a forgery is dropped without a word. The
/// needles are everything the relay chose — the forged content, the event id,
/// the signing key, its own address.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forgery_on_the_live_plane_leaves_nothing_in_a_log() {
    hermetic();
    let relay = ScriptedRelay::start();
    let fx = circle_on(&[relay.url().to_owned()]).await;
    let genuine = sealed_by(&fx.bob, &fx.group, LATITUDE).await;
    let mut forged = genuine.clone();
    forged.content = "canary-forged-content".to_owned();

    let answer = frames(Some(&genuine), vec![forged.clone(), genuine.clone()]);
    let lines = capture_haven_log(async {
        let seen = live_locations(&fx, &relay, answer).await;
        assert_eq!(
            seen.len(),
            1,
            "the scenario ran: the genuine location arrived"
        );
    })
    .await;

    // Haven's own lines: a dependency's are kept out of every sink by target
    // (`haven/rust_builder`'s logger), and the relay in this process logs too.
    let ours = haven_core_lines(&lines);
    assert_some_line_from(&ours, "haven_core::relay::live_sync");
    assert_no_needles(
        &ours,
        &[
            &forged.content,
            &forged.id.to_hex(),
            &forged.pubkey.to_hex(),
            &forged.sig.to_string(),
            relay.url().trim_start_matches("ws://"),
        ],
    );
}

// ── The live inbox plane ────────────────────────────────────────────────────

/// The inbox plane hands every gift wrap it receives to the app, which
/// de-duplicates by id: a forged wrap under a genuine id, delivered first,
/// would be the copy the app keeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_inbox_plane_delivers_only_the_genuine_gift_wrap() {
    hermetic();
    let relay = ScriptedRelay::start();
    let member = CircleMember::new();
    let genuine = EventBuilder::new(Kind::GiftWrap, "b3BhcXVl")
        .tag(Tag::public_key(member.keys.public_key()))
        .finalize(&Keys::generate())
        .expect("a locally built event signs");
    relay.answer(
        asks_for_kind(Kind::GiftWrap),
        frames(
            Some(&genuine),
            vec![other_content(&genuine), genuine.clone()],
        ),
    );

    let engine = LiveSyncCore::new_local(Arc::clone(&member.circle));
    let mut bus = engine.bus().subscribe();
    engine
        .start(&[], &[relay.url().to_owned()])
        .await
        .expect("the engine starts");
    assert_eq!(engine.wait_backlog_settled().await, BacklogOutcome::Settled);
    let mut welcomes = Vec::new();
    loop {
        match bus.try_recv() {
            Ok(LiveSyncEvent::Welcome { gift_wrap_json }) => welcomes.push(gift_wrap_json),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    let _ = engine.stop().await;

    assert!(
        welcomes == [genuine.as_json()],
        "the inbox plane handed on something other than the genuine gift wrap, once"
    );
}

// ── Rule 3 ──────────────────────────────────────────────────────────────────

/// A Welcome is an unsigned kind-444 rumor inside a seal inside a gift wrap,
/// and only the wrap is ever a relay event. The check is on relay events and
/// nowhere else, so a real invitation still arrives through both reads of the
/// verifying client, previews, and is accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invitation_with_its_unsigned_welcome_still_arrives_and_is_accepted() {
    hermetic();
    let inbox = ScriptedRelay::start();
    let (fx, gift_wrap) = invite(CircleMember::new(), &[inbox.url().to_owned()]).await;
    inbox.answer(
        asks_for_kind(Kind::GiftWrap),
        frames(None, vec![gift_wrap.clone()]),
    );
    let relays = [inbox.url().to_owned()];
    let addressed_to_bob = Filter::new()
        .kind(Kind::GiftWrap)
        .pubkey(fx.bob.keys.public_key());

    let manager = RelayManager::new();
    let pooled = manager
        .fetch_events(addressed_to_bob.clone(), &relays, None)
        .await
        .expect("the pooled fetch runs");
    let per_relay = manager
        .fetch_events_per_relay(addressed_to_bob, &relays)
        .await
        .expect("the per-relay read runs");
    assert!(
        pooled == [gift_wrap.clone()] && per_relay[0].events == [gift_wrap],
        "the gift wrap did not arrive through both reads"
    );

    joins(&fx.bob, &pooled[0]).await;
    assert_eq!(fx.epoch(&fx.bob), fx.epoch(&fx.alice));
}

/// A member whose device's clock is two seconds slow, so what it sends is dated
/// before what a relay is given now.
fn member_with_a_slow_clock() -> CircleMember {
    struct Slow;
    impl WallClock for Slow {
        fn now(&self) -> cgka_traits::Timestamp {
            cgka_traits::Timestamp(self.now_ms() / 1_000)
        }

        fn now_ms(&self) -> u64 {
            SystemWallClock.now_ms() - 2_000
        }
    }
    let keys = Keys::generate();
    let dir = tempfile::TempDir::new().expect("temp dir");
    let clocks = MemberClocks::held();
    let mut options = clocks.options();
    options.wall = Arc::new(Slow);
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

/// The NIP-77 pass asks each relay by id for a commit the pager cannot reach.
/// The relay listed first answers with a forged copy under the commit's id,
/// after the pool has already verified that id once: the forgery is dropped
/// before any id-keyed memory (Security Rule 16), and the genuine copy is the
/// one applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_copy_served_to_a_reconciliation_fetch_never_reaches_the_engine() {
    use helpers::neg_wire::{Dir, NegPolicy, NegWire};
    use nostr_sdk::local_relay::MockRelay;

    hermetic();
    let mut backing = Vec::new();
    let mut wires = Vec::new();
    for _ in 0..2 {
        let relay = MockRelay::run().await.expect("relay");
        let url = relay.url().await.to_string();
        wires.push(NegWire::in_front_of(&url, NegPolicy::Forward).await);
        backing.push(relay);
    }
    // The forger is the relay Bob's routing lists first.
    wires.sort_by(|a, b| a.url.cmp(&b.url));
    let [forger, honest] = &wires[..] else {
        panic!("two relays were started")
    };
    let urls = [forger.url.clone(), honest.url.clone()];
    let circle = circle_of(member_with_a_slow_clock(), &urls).await;
    let commit = circle.alice_commits(&urls).await;
    let routing = hex::encode(ngid(&circle.bob, &circle.group));
    // A full page newer than the commit, in one second no pager can split.
    let above = commit.created_at.as_secs() + 1;
    let pile: Vec<Event> = (0..500)
        .map(|i| {
            EventBuilder::new(Kind::Custom(445), format!("cGlsZQ-{i}"))
                .tags(vec![
                    Tag::parse(["h", &routing]).unwrap(),
                    Tag::parse(["h", &hex::encode([0x11u8; 32])]).unwrap(),
                ])
                .custom_created_at(Timestamp::from(above))
                .finalize(&Keys::generate())
                .unwrap()
        })
        .collect();
    assert!(
        above <= Timestamp::now().as_secs(),
        "premise: the sweep's window reaches the pile"
    );
    for relay in &backing {
        for event in std::iter::once(&commit).chain(&pile) {
            assert!(relay.add_event(event.clone()).await.is_ok(), "seed");
        }
    }
    // The pool has verified and seen the genuine copy once.
    let relay_mgr = RelayManager::new();
    let seen = relay_mgr
        .fetch_events_per_relay(
            Filter::new().id(commit.id),
            std::slice::from_ref(&honest.url),
        )
        .await
        .expect("the pool reads the genuine copy");
    assert_eq!(
        seen[0].events.len(),
        1,
        "premise: the pool saw the genuine copy"
    );
    forger.forge(&[commit.id.to_hex()]);
    let before = circle.epoch(&circle.bob);

    circle.bob_sweeps(&relay_mgr).await;

    assert!(
        forger
            .frames_of(Dir::ToClient, "EVENT")
            .iter()
            .any(|frame| frame.text.contains("Zm9yZ2Vk")),
        "premise: the forger served its copy"
    );
    assert_eq!(
        circle.epoch(&circle.bob),
        before + 1,
        "the forged copy took the commit's place"
    );
}
