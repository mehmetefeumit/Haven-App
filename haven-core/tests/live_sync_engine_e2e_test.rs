//! End-to-end integration test for the persistent live-sync engine over a real
//! in-process Nostr relay.
//!
//! Proves the full networking glue wires up: the engine `Client` CONNECTS to a
//! real relay, the supervisor RECEIVES a live `kind:445`, the worker ROUTES it
//! by its `#h` tag to the right circle context, the processor PROCESSES it, and
//! the decrypted location REACHES the fan-out bus.
//!
//! # Why the oracle is a decrypted location on the bus
//!
//! Nothing weaker proves a delivery. An undecryptable `kind:445` is no error to
//! the engine, so no status announces one; and a cursor moves when a relay ends
//! its stored events, whether or not a single event was routed
//! (`live_sync::anchor`).
//!
//! So these tests use real circles and real locations: a
//! `LiveSyncEvent::Location` carrying the expected `nostr_group_id` and sender
//! can only appear if the event traversed connect → subscribe → receive → route
//! → decrypt → emit.
//!
//! # Who sends what to which relay
//!
//! A member's seal is sent to its circle's relays as it is made. The device
//! whose engine is under test does that; its peer's sends all reach a sink
//! ([`sending_to`]), so an event of the peer's is on a relay the engine reads
//! only once the test publishes it there, and nowhere else.

mod helpers;

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use cgka_traits::app_components::{
    encode_nostr_routing_v1, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::WallClock as _;
use haven_core::circle::{CircleConfig, CircleManager};
use haven_core::nostr::mls::types::{AppComponentData, GroupId, GroupIdExt as _, SendIntent};
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::{
    group_cursor_stream, CircleSpec, Claim, HealthAction, Lifecycle, LiveSyncCore, LiveSyncError,
    LiveSyncEvent, StopOutcome, SyncStatusReason,
};
use haven_core::relay::recording_front::{RecordedFrame, RecordingFront};
use haven_core::relay::runtime_transport::{BackgroundSends, SendsLatch};
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::RelayManager;
use haven_core::test_seams::RelayMap;
use helpers::drive::{
    epoch, eviction_due_in, gift_wraps, group_messages, leave_of, make_a_departure_due, ngid,
    records_of, roster, sealed_by, settle, stage_relays, staged, takes_in, MemberClocks,
};
use helpers::signals::{until_location, within};
use helpers::{found_circle, invitable, joins, setup_circle_of, CircleFixture, CircleMember};
use nostr::prelude::{
    Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl, SingleLetterTag, Tag,
};
use nostr_sdk::local_relay::MockRelay;
use nostr_sdk::prelude::Client;
use tokio::sync::broadcast::Receiver;

/// A loopback port that refuses a dial at once.
const DEAD: &str = "ws://127.0.0.1:1";

/// A member whose every send reaches `sink` alone, whatever relays its circles
/// name.
fn sending_to(sink: &ScriptedRelay) -> CircleMember {
    let to = sink.url().to_owned();
    member_with(Arc::default(), Some(Arc::new(move |_: &str| to.clone())))
}

/// A member whose background sends `latch` ends, sending through `relay_map`.
fn member_with(latch: Arc<SendsLatch>, relay_map: Option<RelayMap>) -> CircleMember {
    let (keys, clocks) = (Keys::generate(), MemberClocks::held());
    let dir = tempfile::TempDir::new().expect("temp dir");
    let mut options = clocks.options();
    options.relay_map = relay_map;
    let circle = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        latch,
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

/// A real MLS circle: the device whose engine is under test, and the peer
/// whose events it receives.
struct RealCircle {
    device: CircleMember,
    peer: CircleMember,
    group: GroupId,
    nostr_group_id: [u8; 32],
    /// Where the peer's own sends end.
    sink: ScriptedRelay,
}

impl RealCircle {
    fn hex(&self) -> String {
        hex::encode(self.nostr_group_id)
    }

    fn spec(&self, url: &str) -> CircleSpec {
        listed(self.nostr_group_id, url)
    }

    /// A genuine, MLS-encrypted `kind:445` location of the peer's.
    async fn peer_location(&self, latitude: f64) -> Event {
        sealed_by(&self.peer, &self.group, latitude).await
    }

    fn engine(&self) -> LiveSyncCore {
        LiveSyncCore::new_local(Arc::clone(&self.device.circle))
    }

    /// An engine over the circle, started on `url` and answered there to the
    /// end of its stored events: an event published from here on reaches it
    /// live.
    async fn started(&self, url: &str) -> LiveSyncCore {
        let engine = self.engine();
        engine
            .start(&[self.spec(url)], &[])
            .await
            .expect("engine starts and subscribes");
        settled(&engine, url).await;
        engine
    }
}

/// A circle on `relay` the device administers.
async fn real_circle(relay: &str) -> RealCircle {
    let sink = ScriptedRelay::start();
    let (device, peer) = (CircleMember::new(), sending_to(&sink));
    let group = found_circle(&device, &[&peer], &[relay]).await;
    RealCircle {
        nostr_group_id: ngid(&device, &group),
        device,
        peer,
        group,
        sink,
    }
}

/// A circle on `relay` the peer administers, the device's convergence window
/// running as a live plane's does.
async fn circle_of_the_peers(relay: &str) -> RealCircle {
    let sink = ScriptedRelay::start();
    let (device, peer) = (CircleMember::running(), sending_to(&sink));
    let group = peer
        .circle
        .create_circle(
            &peer.keys,
            vec![invitable(&device).await],
            &CircleConfig::new("Engine E2E Circle").with_relays([relay.to_owned()]),
        )
        .await
        .expect("create circle")
        .circle
        .mls_group_id;
    let welcomes = gift_wraps(&sink);
    assert_eq!(welcomes.len(), 1, "premise: the peer sent one Welcome");
    joins(&device, &welcomes[0]).await;
    RealCircle {
        nostr_group_id: ngid(&peer, &group),
        device,
        peer,
        group,
        sink,
    }
}

fn listed(nostr_group_id: [u8; 32], url: &str) -> CircleSpec {
    CircleSpec {
        group_id_hex: hex::encode(nostr_group_id),
        relays: vec![url.to_string()],
    }
}

fn relay_url(url: &str) -> RelayUrl {
    RelayUrl::parse(url).expect("a relay url")
}

/// Publishes `event` to `url` from a publisher independent of the engine.
async fn publish(url: &str, event: &Event) {
    let publisher = Client::builder().build();
    publisher.add_relay(url).await.expect("a relay url");
    publisher.connect().await;
    let sent = publisher.send_event(event).await.expect("publish");
    assert!(!sent.success.is_empty(), "the relay did not take the event");
}

/// Waits until `engine`'s REQ on `url` is answered to its end. An event
/// published after that reaches the engine LIVE — the relay holds the
/// subscription and has finished its stored page — never as part of that page.
async fn settled(engine: &LiveSyncCore, url: &str) {
    let url = relay_url(url);
    within(
        "the end of the relay's stored events",
        engine.settles_until_for_test(|| engine.endpoint_settled_for_test(&url)),
    )
    .await;
}

/// Waits for the session's next follow to end after `seen`, failing rather
/// than hanging when none does: a follow that never comes is the defect.
async fn followed(engine: &LiveSyncCore, seen: u64) {
    within(
        "a follow of the session",
        engine.follows_ended_for_test(seen),
    )
    .await;
}

/// Everything `bus` says up to and including the location `sender` sealed at
/// `latitude`, which the engine must have read for `circle`.
async fn delivered(
    bus: &mut Receiver<LiveSyncEvent>,
    circle: [u8; 32],
    sender: &CircleMember,
    latitude: f64,
) -> Vec<LiveSyncEvent> {
    let said = until_location(bus, sender, latitude).await;
    assert!(
        matches!(
            said.last(),
            Some(LiveSyncEvent::Location { nostr_group_id, .. }) if nostr_group_id[..] == circle
        ),
        "the location was handed on for another circle"
    );
    said
}

/// Waits until `holds`, which has no signal of its own, and fails when it
/// never does.
async fn until<F: Future<Output = bool> + Send>(what: &str, holds: impl Fn() -> F + Send + Sync) {
    within(what, async {
        while !holds().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// The filters of every REQ among `frames`, each with the socket it came on.
fn asked(frames: &[RecordedFrame]) -> Vec<(usize, Filter)> {
    let mut filters = Vec::new();
    for frame in frames {
        let Ok(serde_json::Value::Array(parts)) = serde_json::from_str(&frame.text) else {
            continue;
        };
        if parts.first().and_then(serde_json::Value::as_str) == Some("REQ") {
            filters.extend(parts[2..].iter().map(|filter| {
                let filter = Filter::from_json(filter.to_string()).expect("a filter");
                (frame.conn, filter)
            }));
        }
    }
    filters
}

/// The device moves its circle to `to` on a relay's acknowledgement: the
/// commit, which no relay the engine reads has been sent.
async fn moved_by_the_device(fx: &RealCircle, to: &str) -> Event {
    fx.device
        .circle
        .update_relays_for_test(&fx.group, &[to.to_string()])
        .await
        .expect("the admin changes the circle's relays")
}

/// [`moved_by_the_device`], and the circle's peer applies it too.
async fn move_circle_to(fx: &RealCircle, to: &str) {
    let update = moved_by_the_device(fx, to).await;
    let _ = takes_in(&fx.peer, &fx.group, &[update]).await;
    assert!(
        epoch(&fx.peer, &fx.group) == epoch(&fx.device, &fx.group),
        "premise: the peer applies it"
    );
}

/// The peer rotates its circle's routing id to `to` on `relay`, straight on
/// its engine as another client's admin would — Haven never rotates one itself
/// — and applies it. The commit, sealed under the id it rotates away from.
async fn rotated_by_the_peer(fx: &RealCircle, to: [u8; 32], relay: &str) -> Event {
    let (before, sent) = (epoch(&fx.peer, &fx.group), group_messages(&fx.sink).len());
    let routing = NostrRoutingV1::new(to, vec![relay.to_owned()]).expect("a routing state");
    let mut drive = fx.peer.host().drive().await.expect("a hold");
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
    assert!(
        matches!(made, Ok(Ok(_))),
        "the admin rotates the routing id"
    );
    for _ in 0..8 {
        if epoch(&fx.peer, &fx.group) > before {
            break;
        }
        let _ = settle(&fx.peer, &fx.group).await;
    }
    assert!(
        epoch(&fx.peer, &fx.group) == before + 1,
        "premise: the admin applied its rotation"
    );
    let mut commits = group_messages(&fx.sink).split_off(sent);
    assert_eq!(commits.len(), 1, "premise: the rotation is one commit");
    commits.remove(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engine_receives_routes_and_processes_a_kind445_over_a_real_relay() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = real_circle(&url).await;
    let engine = fx.started(&url).await;
    let mut bus = engine.bus().subscribe();

    // A separate publisher sends the peer's real kind:445 for our circle, which
    // must traverse connect → subscribe → receive → route → decrypt → emit.
    publish(&url, &fx.peer_location(52.370_216).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 52.370_216).await;
    let _ = engine.stop().await;
}

/// A relay that restarts, closing the engine's socket, is dialled again and
/// asked the circle's REQ by the session alone — no resume, no network
/// change, no health tick — and a location published after the restart
/// arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_restart_is_recovered_by_the_session_alone() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let upstream = relay.url().await.to_string();
    let front = RecordingFront::start(&upstream);
    let fx = real_circle(front.url()).await;
    let engine = fx.started(front.url()).await;
    let mut bus = engine.bus().subscribe();
    assert_eq!(
        front.connections(),
        1,
        "premise: one socket carries the REQ"
    );

    front.sever();
    publish(&upstream, &fx.peer_location(52.370_216).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 52.370_216).await;
    assert_eq!(
        front.connections(),
        2,
        "the relay was not dialled again once"
    );
    let _ = engine.stop().await;
}

/// The committer of a change of a circle's relays listens where the circle
/// now lives: once its own change is applied, by the health tick a claimed
/// foreground makes at the latest, the circle's REQ is on the new relays (and
/// the old ones, for a day), and a location the peer sends to the new relay
/// alone is delivered. No line about it names a circle or a relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_committer_of_a_relay_change_listens_where_the_circle_now_lives() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let old = MockRelay::run().await.expect("mock relay starts");
    let old_url = old.url().await.to_string();
    let new = MockRelay::run().await.expect("second mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = real_circle(&old_url).await;
    let engine = fx.started(&old_url).await;
    let mut bus = engine.bus().subscribe();

    let lines = helpers::capture_haven_log(async {
        move_circle_to(&fx, &new_url).await;
        engine
            .maintain_subscription_health(Claim::Foreground)
            .await
            .expect("the tick runs");
        settled(&engine, &new_url).await;
    })
    .await;
    let core_lines = helpers::haven_core_lines(&lines);
    helpers::assert_some_line_from(&core_lines, "haven_core");
    helpers::assert_no_needles(&core_lines, &[&fx.hex(), &old_url, &new_url, "127.0.0.1"]);
    publish(&new_url, &fx.peer_location(52.37).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 52.37).await;
    let _ = engine.stop().await;
}

/// The receiver of a peer's change of a circle's relays listens where the
/// circle now lives too, by itself: the engine applies the admin's routing
/// commit off the old relay, the session moves the circle's REQ with no call
/// from the app, and what the admin sends to the new relay alone is
/// delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_receiver_of_a_peers_relay_change_listens_where_the_circle_now_lives() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let old = MockRelay::run().await.expect("mock relay starts");
    let old_url = old.url().await.to_string();
    let new = MockRelay::run().await.expect("second mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = circle_of_the_peers(&old_url).await;
    let engine = fx.started(&old_url).await;
    let mut bus = engine.bus().subscribe();
    let before = epoch(&fx.device, &fx.group);
    let sent = group_messages(&fx.sink).len();
    let made = fx
        .peer
        .circle
        .update_circle_relays_driven(&fx.group, std::slice::from_ref(&new_url))
        .await
        .expect("the admin changes the circle's relays, and applies it on its ack");
    assert_eq!(made.status, EvolutionStatus::Confirmed, "premise: applied");
    let update = group_messages(&fx.sink).split_off(sent);
    assert_eq!(update.len(), 1, "premise: the change is one commit");
    publish(&old_url, &update[0]).await;
    within("the engine's own advance onto the routing commit", async {
        while epoch(&fx.device, &fx.group) == before {
            while !matches!(
                bus.recv().await.expect("the bus stays open"),
                LiveSyncEvent::GroupUpdate { nostr_group_id, .. }
                    if nostr_group_id[..] == fx.nostr_group_id
            ) {}
        }
    })
    .await;

    publish(&new_url, &fx.peer_location(48.85).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 48.85).await;
    let _ = engine.stop().await;
}

/// The receiver of another client's rotation of a circle's routing id
/// listens under the new id by itself: the engine applies the admin's commit
/// off the prior id, the session subscribes the new id with no call from the
/// app, and what is sent under the new id alone is delivered. The prior id
/// keeps its REQ for a day — a fix sent under it is delivered — and past the
/// day the session closes it: a fix sent under it then is not, while one
/// sent under the new id right after it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_receiver_of_a_routing_rotation_listens_under_the_new_id_and_the_prior_for_a_day() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = circle_of_the_peers(&url).await;
    let within_the_day = fx.peer_location(11.111_111).await;
    let past_the_day = fx.peer_location(22.222_222).await;

    let engine = fx.started(&url).await;
    let mut bus = engine.bus().subscribe();
    let seen = engine.follows_for_test();
    let rotated: [u8; 32] = rand::random();
    publish(&url, &rotated_by_the_peer(&fx, rotated, &url).await).await;
    // The session follows the rotation by itself.
    until("the device's move to the new routing id", async || {
        ngid(&fx.device, &fx.group) == rotated
    })
    .await;
    followed(&engine, seen).await;

    publish(&url, &fx.peer_location(33.333_333).await).await;
    delivered(&mut bus, rotated, &fx.peer, 33.333_333).await;
    publish(&url, &within_the_day).await;
    delivered(&mut bus, rotated, &fx.peer, 11.111_111).await;

    fx.device
        .circle
        .date_prior_routing_for_test(&fx.group, haven_core::util::unix_now_secs() - 86_401);
    assert_eq!(
        engine.follow_routing().await.expect("followed"),
        1,
        "past the day the prior routing id's REQ was not closed",
    );
    // One socket, one relay: had the prior id's REQ stood, its fix — sent
    // first — would have arrived first.
    publish(&url, &past_the_day).await;
    publish(&url, &fx.peer_location(44.444_444).await).await;
    let said = delivered(&mut bus, rotated, &fx.peer, 44.444_444).await;
    assert!(
        !said.iter().any(
            |event| matches!(event, LiveSyncEvent::Location { content, .. }
                if helpers::drive::is_at(content, 22.222_222))
        ),
        "past the day a fix sent under the prior routing id was delivered",
    );
    let _ = engine.stop().await;
}

/// A circle this device holds is listened for under its current routing id
/// even when the app listed it under none of its ids — a stale id whose
/// prior routing has been pruned: a fix sent under the current id is
/// delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_circle_the_app_listed_under_a_stale_id_is_listened_for_under_its_own() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = circle_of_the_peers(&url).await;
    let engine = fx.engine();
    let mut bus = engine.bus().subscribe();
    engine
        .start(&[listed(rand::random(), &url)], &[])
        .await
        .expect("the session starts under an id no circle routes");
    publish(&url, &fx.peer_location(44.444_444).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 44.444_444).await;
    let _ = engine.stop().await;
}

/// A rotated circle the app starts the session with under its new id alone is
/// listened for under its prior id as well, from the start — a fix sent under
/// the prior id is delivered — and listed again when the app unlists it
/// inside its day; once the circle is left, the session lists none of its
/// ids.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_lists_a_rotated_circles_prior_id_and_a_leave_lists_none_of_its_ids() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let mut fx = circle_of_the_peers(&url).await;
    let presealed = fx.peer_location(55.555_555).await;
    let again = fx.peer_location(66.666_666).await;
    let rotated: [u8; 32] = rand::random();
    let rotation = rotated_by_the_peer(&fx, rotated, &url).await;
    let _ = takes_in(&fx.device, &fx.group, &[rotation]).await;
    assert!(
        ngid(&fx.device, &fx.group) == rotated,
        "premise: the device applies the rotation, and its row follows"
    );
    // The start is a process's first, as each Android return to the
    // foreground is: nothing the rotation woke is left to list the prior id.
    fx.device = fx.device.reopen();

    let engine = fx.engine();
    let mut bus = engine.bus().subscribe();
    engine
        .start(&[listed(rotated, &url)], &[])
        .await
        .expect("the session starts under the new id");
    publish(&url, &presealed).await;
    delivered(&mut bus, rotated, &fx.peer, 55.555_555).await;
    // The app takes the prior id out of what it lists: the session's follow
    // lists it again while it stands.
    let seen = engine.follows_for_test();
    engine
        .unsubscribe_circle(&fx.hex())
        .await
        .expect("the app unlists the prior id");
    followed(&engine, seen).await;
    publish(&url, &again).await;
    delivered(&mut bus, rotated, &fx.peer, 66.666_666).await;

    assert!(
        engine.pool_subscription_count().await > 0,
        "premise: the circle is listened for until it is left"
    );
    let leave = fx
        .device
        .circle
        .propose_leave(&fx.group)
        .await
        .expect("the device leaves")
        .expect("a first leave proposes");
    make_a_departure_due(&fx.peer, &fx.group, &leave).await;
    let sent = group_messages(&fx.sink).len();
    // A drive may end on the engine's own slice, the eviction put off again.
    for _ in 0..8 {
        let Some(wait) = eviction_due_in(&fx.peer, &fx.group).await else {
            break;
        };
        fx.peer.clocks.step_the_window(Duration::from_millis(wait));
        fx.peer
            .circle
            .drive_foreground(0)
            .await
            .expect("the admin's drive");
    }
    let eviction = group_messages(&fx.sink).split_off(sent);
    assert_eq!(eviction.len(), 1, "premise: the admin commits the leave");
    publish(&url, &eviction[0]).await;
    until("the device's removal", async || {
        fx.device
            .host()
            .read_groups(|groups| groups.removed(&fx.group))
    })
    .await;
    // The app's next drive ends the leave the admin committed.
    let now_ms = u64::try_from(haven_core::util::unix_now_millis()).expect("after the epoch");
    let drive = fx
        .device
        .circle
        .drive_foreground(now_ms)
        .await
        .expect("the app's drive");
    assert_eq!(drive.left.len(), 1, "premise: the circle is left");
    until("the end of the REQs of a circle left", async || {
        engine.pool_subscription_count().await == 0
    })
    .await;
    let _ = engine.stop().await;
}

/// A circle whose move fails — its new REQ is taken by no relay — stays LISTED
/// on the relays it wants, so the health repair issues its REQ there once
/// the relay answers; the other circle of the same follow is moved all the
/// same, a second follow moves nothing, and the line that says so names no
/// circle and no relay. Run with the failure on each circle in turn, so one
/// run's follow meets the failing circle before the other whatever order it
/// visits them in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_circle_whose_move_fails_stays_listed_and_the_health_repair_issues_it() {
    for fault_on_first in [true, false] {
        a_move_fails_on_one_of_two_circles(fault_on_first).await;
    }
}

/// The scenario, its failure on the first circle or on the second.
async fn a_move_fails_on_one_of_two_circles(fault_on_first: bool) {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let old = MockRelay::run().await.expect("mock relay starts");
    let old_url = old.url().await.to_string();
    let first_new = MockRelay::run().await.expect("second mock relay starts");
    let first_url = first_new.url().await.to_string();
    let second_new = MockRelay::run().await.expect("third mock relay starts");
    let second_url = second_new.url().await.to_string();
    let first = real_circle(&old_url).await;
    let second = {
        let sink = ScriptedRelay::start();
        let peer = sending_to(&sink);
        let group = found_circle(&first.device, &[&peer], &[&old_url]).await;
        (ngid(&first.device, &group), peer, group, sink)
    };
    let device = &first.device;
    let circles = [
        (first.nostr_group_id, &first.peer, &first.group, &first_url),
        (second.0, &second.1, &second.2, &second_url),
    ];
    let engine = first.engine();
    let mut bus = engine.bus().subscribe();
    engine
        .start(&circles.map(|(id, ..)| listed(id, &old_url)), &[])
        .await
        .expect("engine starts and subscribes");
    settled(&engine, &old_url).await;
    // Both rows move while the session's follow is held off, so the one
    // follow their moves wake takes up both circles in a single call. (A
    // start lists a circle where its row already lives, and moves nothing.)
    let held_off = engine.hold_lifecycle_for_test().await;
    for (_, peer, group, to) in circles {
        let update = device
            .circle
            .update_relays_for_test(group, std::slice::from_ref(to))
            .await
            .expect("the admin changes the circle's relays");
        let _ = takes_in(peer, group, &[update]).await;
    }
    let [stuck, moving] = if fault_on_first {
        circles
    } else {
        [circles[1], circles[0]]
    };
    engine.fail_next_subscribe_of_for_test(&hex::encode(stuck.0));
    let lines = helpers::capture_haven_log(async {
        let seen = engine.follows_for_test();
        drop(held_off);
        followed(&engine, seen).await;
    })
    .await;
    assert!(
        engine
            .relays_in_pool_for_test()
            .await
            .contains(&relay_url(moving.3)),
        "the other circle of the follow was not moved past the one whose move failed \
         (fault on the first: {fault_on_first})",
    );
    let core_lines = helpers::haven_core_lines(&lines);
    assert!(
        core_lines.iter().any(|line| line
            .message
            .contains("it stays listed for the health repair")),
        "a move that failed was not said",
    );
    helpers::assert_no_needles(
        &core_lines,
        &[
            &hex::encode(stuck.0),
            &hex::encode(moving.0),
            &old_url,
            &first_url,
            &second_url,
            "127.0.0.1",
        ],
    );
    assert_eq!(
        engine.follow_routing().await.expect("followed again"),
        0,
        "a circle whose move failed was not listed where it wants to be",
    );

    engine
        .maintain_subscription_health(Claim::Foreground)
        .await
        .expect("the tick runs");
    publish(stuck.3, &sealed_by(stuck.1, stuck.2, 10.0).await).await;
    delivered(&mut bus, stuck.0, stuck.1, 10.0).await;
    publish(moving.3, &sealed_by(moving.1, moving.2, 20.0).await).await;
    delivered(&mut bus, moving.0, moving.1, 20.0).await;
    let _ = engine.stop().await;
}

/// A relay a circle left keeps a standing REQ for a day from the routing
/// change's own record, and no longer: past the day — or on a clock that
/// reads earlier than the record — the circle's REQ is on its new relays
/// alone and the pool lets the old relay go, while the old relay is still
/// an address the circle's traffic is fetched at by id.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_a_circle_left_keeps_its_standing_req_for_a_day_and_no_longer() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let old = MockRelay::run().await.expect("mock relay starts");
    let old_url = old.url().await.to_string();
    let new = MockRelay::run().await.expect("second mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = real_circle(&old_url).await;
    let engine = fx.started(&old_url).await;
    let seen = engine.follows_for_test();
    moved_by_the_device(&fx, &new_url).await;
    let (old_relay, new_relay) = (relay_url(&old_url), relay_url(&new_url));
    // The session follows the change by itself.
    followed(&engine, seen).await;
    let pooled = engine.relays_in_pool_for_test().await;
    assert!(
        pooled.contains(&old_relay) && pooled.contains(&new_relay),
        "premise: within the day the circle listens at both",
    );
    let now = haven_core::util::unix_now_secs();
    for (what, written_at, moves) in [
        ("past the day", now - 86_401, 1),
        ("on a clock set back", now + 3_600, 0),
    ] {
        fx.device
            .circle
            .date_prior_routing_for_test(&fx.group, written_at);
        assert_eq!(
            engine.follow_routing().await.expect("followed"),
            moves,
            "{what}"
        );
        let pooled = engine.relays_in_pool_for_test().await;
        assert!(
            !pooled.contains(&old_relay) && pooled.contains(&new_relay),
            "{what}: the relay the circle left kept a standing REQ or a socket",
        );
        assert!(
            fx.device
                .circle
                .routing_addresses(&fx.group, std::slice::from_ref(&new_url))
                .contains(&old_url),
            "{what}: the relay the circle left is no longer an address its traffic is \
             fetched at",
        );
    }
    let _ = engine.stop().await;
}

/// A relay a circle left is let go when its day ends, with nothing asking:
/// the session wakes its follow at the first second the prior routing no
/// longer stands, the circle's REQ there ends and the socket to it closes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_a_circle_left_is_let_go_when_its_day_ends_with_nothing_asking() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let old = MockRelay::run().await.expect("mock relay starts");
    let front = RecordingFront::start(&old.url().await.to_string());
    let new = MockRelay::run().await.expect("second mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = real_circle(front.url()).await;
    let engine = fx.started(front.url()).await;
    let seen = engine.follows_for_test();
    moved_by_the_device(&fx, &new_url).await;
    followed(&engine, seen).await;
    let old_relay = relay_url(front.url());
    assert!(
        engine.relays_in_pool_for_test().await.contains(&old_relay),
        "premise: within the day the circle listens at the relay it left",
    );

    // The day ends five seconds from now. A follow woken now finds it still
    // standing, so only the timer it arms can end it.
    fx.device
        .circle
        .date_prior_routing_for_test(&fx.group, haven_core::util::unix_now_secs() - 86_395);
    let before = front.closed();
    let seen = engine.follows_for_test();
    fx.device.circle.wake_routing_follow_for_test();
    followed(&engine, seen).await;
    assert!(
        engine.relays_in_pool_for_test().await.contains(&old_relay),
        "premise: the follow woken inside the day kept the relay the circle left",
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(30), front.wait_closed(before + 1))
            .await
            .is_ok(),
        "the socket to a relay the circle left stayed open past its day",
    );
    assert!(
        !engine.relays_in_pool_for_test().await.contains(&old_relay),
        "the relay the circle left is still in the pool past its day",
    );
    let _ = engine.stop().await;
}

/// A burst opened with a measured budget keeps it when a pause had the
/// lifecycle lock first: the budget is set under the lock, so the lifecycle
/// the pause writes cannot clear it before the burst opens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bursts_measured_budget_survives_a_pause_that_had_the_lock_first() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = real_circle(&url).await;
    let engine = fx.started(&url).await;
    engine
        .pause_subscriptions()
        .await
        .expect("the session pauses");
    let pause = engine.hold_lifecycle_for_test().await;
    let (opened, ()) = tokio::join!(
        engine.open_background_burst_within(60_000, false, 0),
        async {
            // One yield: by the time this goes on, the open has been polled up to
            // the lock the pause holds, whichever of the two was polled first.
            tokio::task::yield_now().await;
            engine.processor().for_test().leave_foreground();
            drop(pause);
        }
    );
    opened.expect("the burst opens");
    assert!(
        engine.lifecycle() == Some(Lifecycle::Burst)
            && engine.processor().for_test().burst_is_bounded(),
        "a pause that had the lock first left the burst without its measured end",
    );
    let _ = engine.stop().await;
}

/// A burst open moves a circle the paused session did not hear move: here
/// the day of the relay it left ended while the session was paused, which
/// wakes nothing, and the open lists the circle on its new relay alone
/// before it issues anything — the relay it left gets no REQ and no socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_open_moves_a_circle_whose_routing_changed_while_paused() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let old = MockRelay::run().await.expect("mock relay starts");
    let old_url = old.url().await.to_string();
    let new = MockRelay::run().await.expect("second mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = real_circle(&old_url).await;
    let engine = fx.started(&old_url).await;
    let seen = engine.follows_for_test();
    moved_by_the_device(&fx, &new_url).await;
    followed(&engine, seen).await;
    let (old_relay, new_relay) = (relay_url(&old_url), relay_url(&new_url));
    assert!(
        engine.relays_in_pool_for_test().await.contains(&old_relay),
        "premise: within the day the circle listens at the relay it left",
    );
    engine
        .pause_subscriptions()
        .await
        .expect("the session pauses");
    fx.device
        .circle
        .date_prior_routing_for_test(&fx.group, haven_core::util::unix_now_secs() - 86_401);

    engine
        .open_background_burst()
        .await
        .expect("the burst opens");
    let pooled = engine.relays_in_pool_for_test().await;
    assert!(
        !pooled.contains(&old_relay) && pooled.contains(&new_relay),
        "the burst open issued the circle's REQ where it no longer lives",
    );
    let _ = engine.stop().await;
}

/// A stop whose lifecycle lock a holder will not give up — a start or a pause
/// wedged on a relay call — is bounded: past its budget it tears the session
/// down beside the holder, so a logout's stop returns and every REQ and socket
/// of the session is closed all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_whose_lock_is_held_tears_down_within_its_bound() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = real_circle(&url).await;
    let engine = fx.started(&url).await;
    assert!(
        engine.pool_subscription_count().await > 0
            && engine.lifecycle() == Some(Lifecycle::Launched),
        "premise: the session holds REQs, only started"
    );
    let wedged = engine.hold_lifecycle_for_test().await;
    let lines = helpers::capture_haven_log(async {
        let _ = within(
            "the end of a stop whose lock its holder would not give up",
            engine.stop_within_for_test(Duration::from_millis(200)),
        )
        .await;
    })
    .await;
    let core_lines = helpers::haven_core_lines(&lines);
    assert!(
        core_lines
            .iter()
            .any(|line| line.message.contains("tearing down beside its holder")),
        "a stop that tore down beside its holder did not say so",
    );
    helpers::assert_no_needles(
        &core_lines,
        &[&fx.hex(), &url, "127.0.0.1", &fx.device.pubkey_hex()],
    );
    assert!(
        engine.pool_subscription_count().await == 0 && engine.lifecycle().is_none(),
        "a stop that could not have the lock left the session's REQs open, or the session \
         read as running",
    );
    drop(wedged);
}

/// A stop bounded beside a wedged holder ends the foreground at once, not when
/// the session's processor is dropped: from its return the session is out of
/// the foreground with no task left to drive it, and a claim that was waiting
/// behind the holder puts nothing back once the holder lets go.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_beside_a_wedged_holder_leaves_no_foreground_standing() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = real_circle(&url).await;
    let engine = fx.started(&url).await;
    engine
        .maintain_subscription_health(Claim::Foreground)
        .await
        .expect("the tick runs");
    assert!(
        engine.lifecycle() == Some(Lifecycle::Foreground),
        "premise: a claimed foreground stands behind the session",
    );
    let wedged = engine.hold_lifecycle_for_test().await;
    let mut waiting = std::pin::pin!(engine.claim_foreground(Claim::Foreground));
    assert!(
        futures::poll!(waiting.as_mut()).is_pending(),
        "premise: a claim waits behind the holder"
    );
    let stopped = within(
        "the end of the bounded stop",
        engine.stop_within_for_test(Duration::from_millis(200)),
    )
    .await;
    assert!(
        stopped == StopOutcome::Drained
            && engine.lifecycle().is_none()
            && engine.processor().lifecycle() == Lifecycle::Background,
        "a stop beside a wedged holder left the foreground standing",
    );
    drop(wedged);
    waiting.await;
    assert!(
        engine.lifecycle().is_none() && engine.processor().lifecycle() == Lifecycle::Background,
        "a claim the stop overtook put the foreground back",
    );
}

/// How often work that is still due is driven again: one call may end before
/// the work does, MDK's convergence being held to a budget of real time.
const TURNS: usize = 8;

/// A circle whose admin's session has stopped, in the foreground, beside a
/// holder of its lock, sends ended after it, and which owes an eviction.
struct Stopped {
    fx: CircleFixture,
    relay: ScriptedRelay,
    latch: Arc<SendsLatch>,
    /// A token read before sends ended, with permission.
    ended: BackgroundSends,
    from: u64,
    offered: usize,
}

impl Stopped {
    async fn owing_an_eviction() -> Self {
        let (relay, latch) = (ScriptedRelay::start(), Arc::new(SendsLatch::default()));
        let members = vec![
            member_with(Arc::clone(&latch), None),
            CircleMember::new(),
            CircleMember::new(),
        ];
        let fx = setup_circle_of(members, &[relay.url()]).await;
        let ended = Self::allowed(&latch);
        let (from, offered) = (epoch(fx.admin(), &fx.group), relay.offers());
        let stopped = Self {
            fx,
            relay,
            latch,
            ended,
            from,
            offered,
        };
        let engine = stopped.session().await;
        engine.claim_foreground(Claim::Foreground).await;
        assert!(
            engine.lifecycle() == Some(Lifecycle::Foreground),
            "premise: a foreground stands before the stop"
        );
        let wedged = engine.hold_lifecycle_for_test().await;
        let outcome = within(
            "the end of the bounded stop",
            engine.stop_within_for_test(Duration::from_millis(200)),
        )
        .await;
        assert!(outcome == StopOutcome::Drained, "premise: it is stopped");
        drop(wedged);
        stopped.latch.end();
        let leave = leave_of(&stopped.fx, 2).await;
        make_a_departure_due(stopped.fx.admin(), &stopped.fx.group, &leave).await;
        stopped
    }

    /// A permitted token read now.
    fn allowed(latch: &SendsLatch) -> BackgroundSends {
        BackgroundSends {
            permitted: true,
            window: None,
            epoch: latch.epoch(),
        }
    }

    /// A session of the admin's, started and answered by the relay.
    async fn session(&self) -> LiveSyncCore {
        let admin = self.fx.admin();
        let engine = LiveSyncCore::new_local(Arc::clone(&admin.circle));
        if self.latch.epoch() > self.ended.epoch {
            engine.leave_front(self.ended.epoch);
        }
        engine
            .start(
                &[listed(ngid(admin, &self.fx.group), self.relay.url())],
                &[],
            )
            .await
            .expect("engine starts");
        settled(&engine, self.relay.url()).await;
        engine
    }

    /// Makes the eviction due, and has the next drive look: a hold that may
    /// not send undoes what the engine makes in it, and the engine then puts
    /// the eviction off again.
    async fn due_now(&self) -> bool {
        let (admin, group) = (self.fx.admin(), &self.fx.group);
        if let Some(wait) = eviction_due_in(admin, group).await {
            admin.clocks.step_the_window(Duration::from_millis(wait));
        }
        admin
            .circle
            .receive_state()
            .owe_advance(std::slice::from_ref(group));
        eviction_due_in(admin, group).await == Some(0)
    }

    async fn driven(&self, sends: BackgroundSends) {
        let _ = self
            .fx
            .admin()
            .circle
            .drive_background(sends)
            .await
            .expect("the drive is made");
    }

    /// Whether the eviction has still to be made.
    fn unmade(&self) -> bool {
        epoch(self.fx.admin(), &self.fx.group) == self.from
    }

    /// Nothing was sent or made, and the eviction is still owed.
    async fn untouched(&self) -> bool {
        let (admin, group) = (self.fx.admin(), &self.fx.group);
        self.relay.offers() == self.offered
            && epoch(admin, group) == self.from
            && roster(admin, group).len() == 3
            && staged(admin, group).await.is_none()
            && records_of(admin, group).await.is_empty()
            && eviction_due_in(admin, group).await.is_some()
    }

    /// The eviction was made once, and the relay has it.
    fn evicted(&self) -> bool {
        let (admin, group) = (self.fx.admin(), &self.fx.group);
        epoch(admin, group) == self.from + 1
            && roster(admin, group).len() == 2
            && group_messages(&self.relay).len() == 1
    }
}

/// After a stop, what commits is decided by each call's own word alone. With
/// an eviction due, a call given no word, one not permitted, and one whose
/// token was read before sends ended each send nothing and make no commit;
/// then a permitted token read since makes that same eviction and sends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_stop_a_call_commits_only_on_its_callers_own_word() {
    let stopped = Stopped::owing_an_eviction().await;
    for (what, sends) in [
        // What the bridge makes of a call given neither word.
        ("no word", BackgroundSends::receive_only(u64::MAX)),
        (
            "no permission",
            BackgroundSends::receive_only(stopped.latch.epoch()),
        ),
        ("a token from before the end of sends", stopped.ended),
    ] {
        // Asked more than once: one call may end before it reaches the work.
        for _ in 0..TURNS {
            assert!(stopped.due_now().await, "premise: the eviction is due");
            stopped.driven(sends).await;
        }
        assert!(
            stopped.untouched().await,
            "{what}: a call after the stop sent, committed, or lost what is owed"
        );
    }
    for _ in 0..TURNS {
        if !stopped.unmade() {
            break;
        }
        let _ = stopped.due_now().await;
        stopped.driven(Stopped::allowed(&stopped.latch)).await;
    }
    assert!(
        stopped.evicted(),
        "a permitted token read after the stop did not make and send the eviction"
    );
}

/// A session started after a stop is no word either: until the foreground is
/// claimed it sends nothing and makes no commit, though an eviction is due;
/// the claim makes that eviction and sends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_stop_a_session_commits_only_once_the_foreground_is_claimed() {
    let stopped = Stopped::owing_an_eviction().await;
    assert!(stopped.due_now().await, "premise: the eviction is due");
    let engine = stopped.session().await;
    let processor = engine.processor();
    let drives = processor.for_test();
    assert!(
        drives.drives_ended(1, Duration::from_mins(1)).await,
        "the started session never drove"
    );
    // Asked more than once: one drive may end before it reaches the work.
    let mut asked = 1;
    for _ in 0..TURNS {
        let _ = stopped.due_now().await;
        while drives.drives_ended(asked + 1, Duration::ZERO).await {
            asked += 1;
        }
        drives.request_drive();
        assert!(
            drives.drives_ended(asked + 1, Duration::from_mins(1)).await,
            "the started session did not drive again"
        );
    }
    assert!(
        stopped.untouched().await,
        "a session started after the stop, unclaimed, sent or committed"
    );

    engine.claim_foreground(Claim::Foreground).await;
    let mut ended = 1;
    for _ in 0..TURNS {
        if !stopped.unmade() {
            break;
        }
        let _ = stopped.due_now().await;
        // Only a drive that ends from here on answers this request.
        while drives.drives_ended(ended + 1, Duration::ZERO).await {
            ended += 1;
        }
        drives.request_drive();
        assert!(
            drives.drives_ended(ended + 1, Duration::from_mins(1)).await,
            "the claimed session never drove"
        );
    }
    assert!(
        stopped.evicted(),
        "a claim made after the stop did not make and send the eviction"
    );
    let _ = engine.stop().await;
}

/// A leave is the user's word for its own circle, including what that circle
/// already owes, and for no other. After a stop, with an eviction due in two
/// circles, the press of Leave makes the eviction of the circle it leaves;
/// the other circle's is still owed, and its relay is sent nothing. So for
/// the circle's only admin and for a member who is none; MDK has an admin
/// beside others leave that eviction to them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leave_settles_what_its_own_circle_owes_and_nothing_elses() {
    let other = Stopped::owing_an_eviction().await;
    let leaver = other.fx.admin();
    for (who, steps_down) in [
        ("the only admin", false),
        ("a member who is no admin", true),
    ] {
        let relay = ScriptedRelay::start();
        let (stays, departing) = (CircleMember::new(), CircleMember::new());
        let own = found_circle(leaver, &[&stays, &departing], &[relay.url()]).await;
        if steps_down {
            let successor = stays.keys.public_key();
            for made in [
                leaver.circle.admin_handoff_driven(&own, &successor).await,
                leaver.circle.self_demote_driven(&own).await,
            ] {
                assert!(
                    made.is_ok_and(|made| made.status == EvolutionStatus::Confirmed),
                    "premise: the leaver handed the circle over"
                );
            }
        }
        for change in group_messages(&relay) {
            let _ = takes_in(&departing, &own, &[change]).await;
        }
        let departure = departing
            .circle
            .propose_leave(&own)
            .await
            .expect("the member proposes its leave")
            .expect("a first leave");
        make_a_departure_due(leaver, &own, &departure).await;
        assert!(
            other.due_now().await && other.untouched().await,
            "premise: both circles owe an eviction that is due"
        );

        let (departed, sent) = (departing.pubkey_hex(), group_messages(&relay).len());
        for _ in 0..TURNS {
            if !roster(leaver, &own).contains(&departed) {
                break;
            }
            let pressed = leaver
                .circle
                .leave_circle_driven(&own, leaver.clocks.now_ms())
                .await;
            assert!(pressed.is_ok(), "{who}: the leave was refused");
        }
        assert!(
            !roster(leaver, &own).contains(&departed) && group_messages(&relay).len() > sent,
            "{who}: the leave did not make the eviction its own circle owed"
        );
        assert!(
            other.untouched().await,
            "{who}: the leave reached what another circle owes"
        );
    }
}

/// Two circles sharing one relay set are served by a SINGLE multiplexed `#h`
/// REQ on ONE socket: the relay is asked once, with one filter naming both
/// circles, both deliver, and an `#h` the engine did not subscribe to is in no
/// filter the relay was sent, so the relay never serves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engine_multiplexes_two_circles_and_drops_unsubscribed_h() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    // Only the engine reads through the front: what is asked there, it asked.
    let front = RecordingFront::start(&url);
    let fx = real_circle(front.url()).await;
    let sink = ScriptedRelay::start();
    let other = sending_to(&sink);
    let other_group = found_circle(&fx.device, &[&other], &[front.url()]).await;
    let other_id = ngid(&fx.device, &other_group);

    let engine = fx.engine();
    let mut bus = engine.bus().subscribe();
    engine
        .start(&[fx.spec(front.url()), listed(other_id, front.url())], &[])
        .await
        .expect("start");
    settled(&engine, front.url()).await;

    // A 445 for a circle the engine never subscribed to; must be filtered out.
    let unsubscribed = EventBuilder::new(Kind::MlsGroupMessage, "opaque-ciphertext")
        .tags([Tag::parse(["h", &hex::encode([0xCC_u8; 32])]).expect("a tag")])
        .finalize(&Keys::generate())
        .expect("sign");
    publish(&url, &unsubscribed).await;
    publish(&url, &fx.peer_location(1.0).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 1.0).await;
    publish(&url, &sealed_by(&other, &other_group, 3.0).await).await;
    delivered(&mut bus, other_id, &other, 3.0).await;
    assert!(
        !engine
            .group_events_taken_in_for_test()
            .contains(&unsubscribed.id),
        "the relay served an #h the engine did not subscribe to"
    );

    // A filter that names no kind, or names 445, can be answered with a group
    // event — whether or not it names a circle.
    let group_reqs: Vec<(usize, Filter)> = asked(&front.frames())
        .into_iter()
        .filter(|(_, filter)| {
            filter
                .kinds
                .as_ref()
                .is_none_or(|kinds| kinds.contains(&Kind::MlsGroupMessage))
        })
        .collect();
    assert_eq!(
        group_reqs.len(),
        1,
        "two circles on one relay set are ONE filter in ONE REQ, so on one socket, and \
         none beside it, with or without an #h"
    );
    // Compared before the assertion so that a failure prints no circle id.
    let names_both_and_no_other = group_reqs[0]
        .1
        .generic_tags
        .get(&SingleLetterTag::LOWERCASE_H)
        == Some(&BTreeSet::from([fx.hex(), hex::encode(other_id)]));
    assert!(
        names_both_and_no_other,
        "the one REQ names both circles and no other: the unsubscribed #h is \
         excluded at the relay, by the filter"
    );
    let _ = engine.stop().await;
}

/// `resume_after_background` re-anchors the subscriptions: it asks for the
/// circle again and a relay answers that REQ to its end, it emits
/// `BackgroundResumed`, AND a `kind:445` published after that answer is
/// delivered live.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn engine_resume_after_background_re_anchors_and_still_delivers() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let front = RecordingFront::start(&url);
    let fx = real_circle(front.url()).await;
    let engine = fx.started(front.url()).await;
    let asks = |frames: &[RecordedFrame]| {
        asked(frames)
            .iter()
            .filter(|(_, filter)| {
                filter
                    .generic_tags
                    .get(&SingleLetterTag::LOWERCASE_H)
                    .is_some_and(|ids| ids.contains(&fx.hex()))
            })
            .count()
    };
    let started = asks(&front.frames());
    assert_eq!(started, 1, "premise: the start asked for the circle once");

    // Subscribe BEFORE resume so we observe the BackgroundResumed status.
    let mut bus = engine.bus().subscribe();
    engine
        .resume_after_background(Claim::Foreground)
        .await
        .expect("resume re-anchors the subscriptions");
    within(
        "the resume's own REQ for the circle",
        front.wait_for(|frames| asks(frames) > started),
    )
    .await;
    settled(&engine, front.url()).await;
    within("the BackgroundResumed status", async {
        while !matches!(
            bus.recv().await.expect("the bus stays open"),
            LiveSyncEvent::Status {
                reason: SyncStatusReason::BackgroundResumed
            }
        ) {}
    })
    .await;

    // Post-resume delivery: an event published after resume still arrives.
    publish(&url, &fx.peer_location(9.0).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 9.0).await;
    let _ = engine.stop().await;
}

/// What the tests above wait for is not met by a start alone: with a relay that
/// never answers, no endpoint settles, and the cursor is the start's seed,
/// below the instant the REQ was issued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_no_relay_has_answered_is_not_an_established_subscription() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let id = [0x33_u8; 32];
    let device = CircleMember::new();
    // A session lists the ids of circles its manager holds.
    device.circle.keep_circle_row_for_test(id);
    let engine = LiveSyncCore::new_local(Arc::clone(&device.circle));
    let opened_ms = haven_core::util::unix_now_secs() * 1_000;
    engine
        .start(&[listed(id, DEAD)], &[])
        .await
        .expect("start tolerates a down relay (subscribe queues on it)");

    let seeded = device
        .circle
        .read_sync_cursor(&group_cursor_stream(&hex::encode(id)))
        .expect("the cursor reads")
        .expect("the start lays the circle's cursor seed");
    assert!(
        seeded < opened_ms && !engine.endpoint_settled_for_test(&relay_url(DEAD)),
        "a start no relay has answered must not read as an established subscription"
    );
    let _ = engine.stop().await;
}

/// M8-4: over a live relay, a health tick reports `Healthy` (relays present,
/// none dropped) — the "relays present" case the unit test's empty pool can't
/// reach.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscription_health_reports_healthy_over_a_connected_relay() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let id = [0x11_u8; 32];
    let device = CircleMember::new();
    // A session lists the ids of circles its manager holds.
    device.circle.keep_circle_row_for_test(id);
    let engine = LiveSyncCore::new_local(Arc::clone(&device.circle));
    engine.start(&[listed(id, &url)], &[]).await.expect("start");
    settled(&engine, &url).await;
    let health = engine.relay_health().await;
    assert!(
        (health.total, health.connected, health.disconnected) == (1, 1, 0),
        "the live relay must reach Connected"
    );

    let outcome = engine
        .maintain_subscription_health(Claim::Foreground)
        .await
        .expect("the tick runs");
    assert_eq!(outcome.action, HealthAction::Healthy);
    assert_eq!(outcome.relays_total, 1);
    assert_eq!(outcome.relays_disconnected, 0);
    let _ = engine.stop().await;
}

/// A relay that is down does not re-anchor the session (P2, owner-decided):
/// with one live relay and one refused loopback port in a circle's list, a
/// claimed health tick finds the session healthy — the session
/// dials the dropped relay again alone, on its own schedule — and the
/// dropped relay, left out of the circle's coverage, owes the circle its
/// history from the `since` it was asked (Security Rule 12).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_is_down_does_not_reanchor_the_session_and_owes_its_floor() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let id = [0x22_u8; 32];
    let hex = hex::encode(id);
    let device = CircleMember::new();
    // A session lists the ids of circles its manager holds.
    device.circle.keep_circle_row_for_test(id);
    let engine = LiveSyncCore::new_local(Arc::clone(&device.circle));
    engine
        .start(
            &[CircleSpec {
                group_id_hex: hex.clone(),
                relays: vec![url.clone(), DEAD.to_owned()],
            }],
            &[],
        )
        .await
        .expect("start tolerates a down relay (subscribe queues on it)");
    until("the refused relay's end", async || {
        let health = engine.relay_health().await;
        health.total == 2 && health.disconnected == 1
    })
    .await;
    // The live relay alone vouches for the circle: its cursor advances and
    // the circle is caught up, the down relay holding neither.
    // The kept row's MLS id is its routing id (`keep_circle_row_for_test`).
    let routed = GroupId::from_slice(&id);
    until("the circle's advance and caught-up mark", async || {
        device
            .circle
            .read_sync_cursor(&group_cursor_stream(&hex))
            .expect("the cursor reads")
            .is_some()
            && device.host().is_caught_up(&routed)
    })
    .await;
    let mut bus = engine.bus().subscribe();

    let outcome = engine
        .maintain_subscription_health(Claim::Foreground)
        .await
        .expect("the tick runs");
    assert_eq!(
        outcome.action,
        HealthAction::Healthy,
        "a relay that is down re-anchored the whole session"
    );
    assert!(outcome.relays_disconnected >= 1);
    while let Ok(event) = bus.try_recv() {
        assert!(
            !matches!(
                event,
                LiveSyncEvent::Status {
                    reason: SyncStatusReason::BackgroundResumed
                }
            ),
            "the tick announced a re-anchor"
        );
    }
    assert!(
        device
            .circle
            .relay_floor_for_test(&hex, relay_url(DEAD).as_str())
            .is_some(),
        "the relay left out of the circle's coverage owes it no floor"
    );
    let _ = engine.stop().await;
}

/// A background wake that finds no session starts one directly into a burst: the session reads as in a burst — the lifecycle that
/// makes no commit — not as only started, and its inbox REQ keeps the
/// start's lookback: with no
/// inbox cursor the cold-start week, so an invitation sent before this device
/// ever heard an inbox EOSE is not skipped, and with one the re-anchor's four
/// days.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_started_into_a_burst_reads_as_one_and_keeps_the_starts_inbox_lookback() {
    use haven_core::relay::cursor::STREAM_INBOX_1059;

    let _ = haven_core::relay::allow_ws_loopback_for_test();
    for has_cursor in [false, true] {
        let relay = MockRelay::run().await.expect("mock relay starts");
        let front = RecordingFront::start(&relay.url().await.to_string());
        let fx = real_circle(front.url()).await;
        let now = haven_core::util::unix_now_secs();
        if has_cursor {
            fx.device
                .circle
                .advance_sync_cursor(STREAM_INBOX_1059, now * 1000)
                .expect("the inbox cursor is written");
        }
        let engine = fx.engine();
        engine
            .start_into_burst(&[fx.spec(front.url())], &[front.url().to_owned()], None)
            .await
            .expect("the session starts into a burst");
        // The start reads its own clock somewhere in between, and a slow
        // start crosses a second boundary.
        let started = haven_core::util::unix_now_secs();
        assert_eq!(
            engine.lifecycle(),
            Some(Lifecycle::Burst),
            "a session started into a burst is not in one (cursor: {has_cursor})",
        );
        let inbox_since = |frames: &[RecordedFrame]| {
            asked(frames)
                .into_iter()
                .find(|(_, filter)| {
                    filter
                        .kinds
                        .as_ref()
                        .is_some_and(|kinds| kinds.contains(&Kind::GiftWrap))
                })
                .and_then(|(_, filter)| filter.since)
                .and_then(|since| i64::try_from(since.as_secs()).ok())
        };
        within(
            "the burst's REQ for the inbox",
            front.wait_for(|frames| inbox_since(frames).is_some()),
        )
        .await;
        let since = inbox_since(&front.frames()).expect("the burst asked for the inbox");
        if has_cursor {
            assert!(
                since == now - 345_600,
                "with an inbox cursor the start did not ask from the re-anchor's four days",
            );
        } else {
            assert!(
                since <= started - 604_800,
                "with no inbox cursor the start skipped the cold-start week",
            );
            assert!(
                since >= now - 604_800,
                "with no inbox cursor the start replayed more than the cold-start week",
            );
        }
        let _ = engine.stop().await;
    }
}

/// An own change of a circle's relays that the LIVE session's drive confirms,
/// in a claimed foreground and with no health tick, moves the session's REQ
/// by itself: a location the peer sends to the new relay alone is delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_own_relay_change_the_live_drive_confirms_is_followed_with_no_health_tick() {
    let old = ScriptedRelay::start();
    let new = MockRelay::run().await.expect("mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = real_circle(old.url()).await;
    let engine = fx.started(old.url()).await;
    let mut bus = engine.bus().subscribe();
    engine.claim_foreground(Claim::Foreground).await;

    // Asked for by a bridge call whose send no relay answered: the session's
    // own drive is what sends it again and confirms it.
    let (before, seen) = (epoch(&fx.device, &fx.group), engine.follows_for_test());
    let _pending = stage_relays(&fx.device, &fx.group, &old, &[&new_url]).await;
    assert!(
        epoch(&fx.device, &fx.group) == before,
        "premise: the bridge call confirmed nothing"
    );
    fx.device.clocks.advance(Duration::from_mins(5));
    engine.processor().for_test().request_drive();
    followed(&engine, seen).await;
    assert!(
        epoch(&fx.device, &fx.group) == before + 1
            && fx
                .device
                .circle
                .get_circle(&fx.group)
                .expect("read")
                .is_some_and(|c| c.circle.relays == [new_url.clone()]),
        "premise: the live drive confirmed the change and the row moved"
    );

    publish(&new_url, &fx.peer_location(52.37).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 52.37).await;
    let _ = engine.stop().await;
}

/// An own change of a circle's relays a bridge `*_driven` entry confirms, in
/// a claimed foreground and with no health tick, moves the session's REQ by
/// itself: a location the peer sends to the new relay alone is delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_own_relay_change_a_bridge_entry_confirms_is_followed_with_no_health_tick() {
    let old = ScriptedRelay::start();
    let new = MockRelay::run().await.expect("mock relay starts");
    let new_url = new.url().await.to_string();
    let fx = real_circle(old.url()).await;
    let engine = fx.started(old.url()).await;
    let mut bus = engine.bus().subscribe();
    engine.claim_foreground(Claim::Foreground).await;

    let seen = engine.follows_for_test();
    let outcome = fx
        .device
        .circle
        .update_circle_relays_driven(&fx.group, std::slice::from_ref(&new_url))
        .await
        .expect("the change is driven");
    assert_eq!(
        outcome.status,
        EvolutionStatus::Confirmed,
        "premise: confirmed"
    );
    followed(&engine, seen).await;

    publish(&new_url, &fx.peer_location(52.37).await).await;
    delivered(&mut bus, fx.nostr_group_id, &fx.peer, 52.37).await;
    let _ = engine.stop().await;
}

/// A burst opened with its measured budget on a session that has stopped
/// answers "no session", the typed refusal the bridge hands Dart, and opens
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_open_on_a_stopped_session_answers_no_session() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = MockRelay::run().await.expect("mock relay starts");
    let url = relay.url().await.to_string();
    let fx = real_circle(&url).await;
    let engine = fx.started(&url).await;
    let _ = engine.stop().await;
    assert!(
        matches!(
            engine.open_background_burst_within(30_000, false, 0).await,
            Err(LiveSyncError::NoSession)
        ) && engine.pool_subscription_count().await == 0,
        "a stopped session's burst open did not answer no session, or opened something",
    );
}
