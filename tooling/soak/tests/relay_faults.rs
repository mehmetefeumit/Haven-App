//! Every fault in the catalogue, proven on the wire.
//!
//! Each case has a positive control — the fault observably changes what a real
//! `nostr_sdk::Client` sees — and a negative one: healing puts the pass-through
//! back. A fault asserted only by "the rig was asked for it" would make every
//! liveness bound derived from it a fiction, and a heal asserted only by "the
//! flag is clear" would make every recovery scenario vacuous.
//!
//! The client here is the real SDK against the real plane, and the assertions
//! are about frames. Haven's own de-duplication is NOT in the picture: the
//! pool's 35 000-id tracker sits between these frames and any Haven code, which
//! is exactly why a wire-level proof is the thing to have.

use std::time::Duration;

use haven_core::location::LocationMessage;
use haven_core::relay::fanout::{LocationPublish, LocationSeal};
use haven_core::relay::live_sync::Claim;
use haven_core::test_seams::SILENT_RESEND_BASE;
use haven_soak::nemesis::generator::{Generator, FAULT_PALETTE, WRITE_FAULTS};
use haven_soak::nemesis::types::{ByteCap, ClosedPrefix, DropClass, Fault, Op, RigCount, Schedule};
use haven_soak::oracle::{bounds, Recovery};
use haven_soak::profiles::{ProfileName, ProfileSpec, WorldShape};
use haven_soak::relay::{
    mint, planes_for, EndpointId, Forgery, Ledger, NativeClosed, NegFrame, SimRelay, NEG_REFUSAL,
    OVERSIZE_PREFIX, RELAY_DEFAULT_REPLAY_CAP,
};
use haven_soak::rig::circle::{build_circle, publish_witnessed};
use haven_soak::rig::{
    install_process_globals, poll_until, CapturedLine, Change, CircleTag, DeviceTag, EventTag,
    LogDrain, Planes, PublishVerdict, RelayPlane, RelayTag, RigError, Roster, SimDevice, SimWorld,
};
use haven_soak::timeline::Timeline;
use nostr::prelude::{
    ClientMessage, Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind,
    RelayMessage, RelayUrl, SubscriptionId, Tag, Timestamp,
};
use nostr_sdk::prelude::{
    Client, ClientNotification, NotificationStream, RelayStatus, StreamExt as _,
};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::mpsc;

/// A loopback relay that has not answered inside this is not slow but broken.
/// Every absence window in this file is the same bound, and the positive
/// control that shares the test is what proves the window is long enough.
const WIRE_BOUND: Duration = Duration::from_secs(5);
/// How often a ledger predicate is re-read.
const POLL_EVERY: Duration = Duration::from_millis(5);
/// The text a `Notice` fault carries. Harness-authored, like every string this
/// crate puts on a wire.
const NOTICE_TEXT: &str = "the harness is holding this relay";

/// A world here captures no logs: the case is about frames.
struct NoDrain;

impl LogDrain for NoDrain {
    fn drain_since(&self, _from: u64) -> Vec<CapturedLine> {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// The world each case builds
// ---------------------------------------------------------------------------

async fn plane() -> SimRelay {
    SimRelay::start(RelayTag::new(0))
        .await
        .expect("a plane starts")
}

/// One location plane and the account plane a world's inboxes ride.
async fn planes(location: usize) -> Planes<SimRelay> {
    planes_for(&WorldShape {
        members: 2,
        circles: 1,
        relays: location,
        account_relays: 1,
        profile_relays: 0,
    })
    .await
    .expect("the planes start")
}

/// A client given no authenticator: an NIP-42 exchange would add frames the case
/// did not ask for, and one of them authenticates against the very knob the
/// byte-fidelity control is measuring.
async fn connected_client(plane: &SimRelay) -> Client {
    let client = Client::builder().build(); // test witness
    client
        .add_relay(plane.url())
        .await
        .expect("the client takes the plane's address");
    client.connect().and_wait(WIRE_BOUND).await;
    client
}

fn an_event(text: &str) -> Event {
    EventBuilder::new(Kind::TextNote, text)
        .finalize(&Keys::generate())
        .expect("a note signs")
}

fn an_event_at(text: &str, seconds_ago: u64) -> Event {
    EventBuilder::new(Kind::TextNote, text)
        .custom_created_at(Timestamp::from(Timestamp::now().as_secs() - seconds_ago))
        .finalize(&Keys::generate())
        .expect("a note signs")
}

/// A note by `keys`, dated so the relay's own page order is deterministic.
fn a_note_by(keys: &Keys, text: &str, seconds_ago: u64) -> Event {
    EventBuilder::new(Kind::TextNote, text)
        .custom_created_at(Timestamp::from(Timestamp::now().as_secs() - seconds_ago))
        .finalize(keys)
        .expect("a note signs")
}

/// A kind-445 APPLICATION message: the NIP-40 `expiration` the engine stamps
/// on one is what tells it from a commit on the wire.
fn an_application_445() -> Event {
    EventBuilder::new(Kind::Custom(445), "a location's ciphertext")
        .tag(Tag::expiration(Timestamp::from(
            Timestamp::now().as_secs() + 228,
        )))
        .finalize(&Keys::generate())
        .expect("a 445 signs")
}

/// A routing id standing in for a circle's public `#h`. No world here holds
/// one, and a forgery needs nothing else to be mintable — which is the point
/// every injection case is making.
const A_CIRCLES_ROUTING_ID: [u8; 32] = [0x3b; 32];

/// The same event with one byte of its signature turned over.
///
/// The relay's OWN refusal path: the relay verifies before it
/// saves, so this is refused with a machine-readable `invalid:` of its own
/// composition — which is what a forged refusal is compared against.
fn corrupt_the_signature_of(event: &Event) -> Event {
    let mut json: serde_json::Value =
        serde_json::from_str(&event.as_json()).expect("an event is JSON");
    let signature = json["sig"].as_str().expect("an event carries a sig");
    let mut bytes = signature.to_owned();
    // The last hex digit, moved: still 64 bytes of hex, still a well-formed
    // envelope, and no longer a signature over this event.
    let last = bytes.pop().expect("a signature is not empty");
    bytes.push(if last == '0' { '1' } else { '0' });
    json["sig"] = serde_json::Value::String(bytes);
    Event::from_json(json.to_string()).expect("the envelope still parses")
}

/// A kind-445 COMMIT: the same kind, no expiration — group history has to
/// outlive any TTL.
fn a_commit_445() -> Event {
    EventBuilder::new(Kind::Custom(445), "a commit's ciphertext")
        .finalize(&Keys::generate())
        .expect("a 445 signs")
}

async fn publish(client: &Client, plane: &SimRelay, event: &Event) {
    publish_on(client, plane.url(), event).await;
}

/// Publishes through the one endpoint `client` dialled, canonical or a
/// device's own.
async fn publish_on(client: &Client, url: &str, event: &Event) {
    client
        .send_msg(ClientMessage::event(event.clone()))
        .to([url])
        .await
        .expect("the event goes out");
}

fn socket_of(plane: &SimRelay) -> String {
    plane.url().trim_start_matches("ws://").to_string()
}

// ---------------------------------------------------------------------------
// Bounded reads. Never a sleep: every wait below ends the moment its condition
// holds, and reports what it waited for when it does not.
// ---------------------------------------------------------------------------

/// Polls `read` until it reaches `wanted`, returning what it last read.
async fn reaching(bound: Duration, wanted: usize, read: impl Fn() -> usize + Send + Sync) -> usize {
    let read = &read;
    let _ = poll_until(bound, POLL_EVERY, || async move { Ok(read() >= wanted) })
        .await
        .expect("a ledger read cannot fail");
    read()
}

async fn stored_within(plane: &SimRelay, event_id: &EventId, bound: Duration) -> bool {
    let event_id = *event_id;
    poll_until(bound, POLL_EVERY, || async move {
        plane.stored(&event_id).await
    })
    .await
    .expect("the store reads")
    .is_some()
}

async fn acked_within(plane: &SimRelay, event_id: &EventId, bound: Duration) -> bool {
    let event_id = *event_id;
    poll_until(bound, POLL_EVERY, || async move {
        Ok(plane.witnessed_ok(&event_id))
    })
    .await
    .expect("the ledger reads")
    .is_some()
}

/// Where a case reads the relay messages its client was handed.
trait Frames {
    /// The next message, or `None` once the stream ended.
    async fn next_message(&mut self) -> Option<RelayMessage<'static>>;
}

impl Frames for NotificationStream<ClientNotification> {
    async fn next_message(&mut self) -> Option<RelayMessage<'static>> {
        while let Some(notification) = self.next().await {
            if let ClientNotification::Message { message, .. } = notification {
                return Some(*message);
            }
        }
        None
    }
}

/// Messages a case queued itself.
impl Frames for mpsc::UnboundedReceiver<RelayMessage<'static>> {
    async fn next_message(&mut self) -> Option<RelayMessage<'static>> {
        self.recv().await
    }
}

/// The first relay message `accept` takes, inside `bound`.
async fn message_within(
    notifications: &mut impl Frames,
    bound: Duration,
    accept: impl Fn(&RelayMessage<'static>) -> bool + Send + Sync,
) -> Option<RelayMessage<'static>> {
    tokio::time::timeout(bound, async {
        while let Some(message) = notifications.next_message().await {
            if accept(&message) {
                return Some(message);
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

/// The events delivered for `subscription`, in arrival order, up to its `EOSE`,
/// named by the plane's own handles.
///
/// Handles rather than ids deliberately: an assertion's operands are values the
/// test transcript can render, and that transcript is one of the run's own
/// scanned sinks — an event id is an event id whether it reached it from the
/// subject or from an assertion about the subject.
async fn page_within(
    notifications: &mut impl Frames,
    bound: Duration,
    subscription: &SubscriptionId,
    ledger: &Ledger,
) -> Vec<EventTag> {
    let mut page = Vec::new();
    let _ = tokio::time::timeout(bound, async {
        while let Some(message) = notifications.next_message().await {
            match message {
                RelayMessage::Event {
                    subscription_id,
                    event,
                } if subscription_id.as_ref() == subscription => page.push(event.id),
                RelayMessage::EndOfStoredEvents {
                    subscription_id, ..
                } if subscription_id.as_ref() == subscription => return,
                _ => {}
            }
        }
    })
    .await;
    page.into_iter()
        .map(|id| {
            ledger
                .tag_of(&id)
                .expect("the ledger names every event it delivered")
        })
        .collect()
}

/// Both subscriptions' pages from ONE notification stream, up to each one's own
/// `EOSE`.
///
/// One pass, because two sequential readers would let the first consume frames
/// belonging to the second — and because the interleaving this exists to
/// observe is exactly two pages arriving down one socket at once.
async fn two_pages(
    notifications: &mut impl Frames,
    bound: Duration,
    first: &SubscriptionId,
    second: &SubscriptionId,
    ledger: &Ledger,
) -> (Vec<EventTag>, Vec<EventTag>) {
    let mut pages: (Vec<EventId>, Vec<EventId>) = (Vec::new(), Vec::new());
    let mut ended = (false, false);
    let _ = tokio::time::timeout(bound, async {
        while let Some(message) = notifications.next_message().await {
            match message {
                RelayMessage::Event {
                    subscription_id,
                    event,
                } => {
                    if subscription_id.as_ref() == first {
                        pages.0.push(event.id);
                    } else if subscription_id.as_ref() == second {
                        pages.1.push(event.id);
                    }
                }
                RelayMessage::EndOfStoredEvents {
                    subscription_id, ..
                } => {
                    if subscription_id.as_ref() == first {
                        ended.0 = true;
                    } else if subscription_id.as_ref() == second {
                        ended.1 = true;
                    }
                    if ended.0 && ended.1 {
                        return;
                    }
                }
                _ => {}
            }
        }
    })
    .await;
    let named = |ids: Vec<EventId>| -> Vec<EventTag> {
        ids.into_iter()
            .map(|id| {
                ledger
                    .tag_of(&id)
                    .expect("the ledger names every event it delivered")
            })
            .collect()
    };
    (named(pages.0), named(pages.1))
}

/// Whether `own`'s `EOSE` and one naming another subscription both arrive
/// inside `bound`: `(own, another)`.
///
/// One pass, as [`two_pages`] is: `Fault::EoseForAnotherSubscription` promises
/// no order between the two frames, and a reader waiting for one of them
/// discards the other when it comes first.
async fn both_eoses_within(
    notifications: &mut impl Frames,
    bound: Duration,
    own: &SubscriptionId,
) -> (bool, bool) {
    let mut seen = (false, false);
    let _ = tokio::time::timeout(bound, async {
        while let Some(message) = notifications.next_message().await {
            let RelayMessage::EndOfStoredEvents {
                subscription_id, ..
            } = message
            else {
                continue;
            };
            if subscription_id.as_ref() == own {
                seen.0 = true;
            } else {
                seen.1 = true;
            }
            if seen.0 && seen.1 {
                return;
            }
        }
    })
    .await;
    seen
}

/// An `EOSE` for `subscription`, as the pool hands one to a listener.
fn an_eose_for(subscription: &str) -> RelayMessage<'static> {
    RelayMessage::eose(SubscriptionId::new(subscription))
}

#[tokio::test]
async fn both_eoses_are_read_whichever_arrives_first() {
    let mine = SubscriptionId::new("mine");
    for order in [["mine", "another"], ["another", "mine"]] {
        let (frames, mut notifications) = mpsc::unbounded_channel();
        for subscription in order {
            frames
                .send(an_eose_for(subscription))
                .expect("a listener holds the stream");
        }
        assert!(
            both_eoses_within(&mut notifications, WIRE_BOUND, &mine).await == (true, true),
            "both frames are on the stream: neither order may cost one of them"
        );
    }
}

#[tokio::test]
async fn an_eose_that_never_came_is_not_reported() {
    let mine = SubscriptionId::new("mine");
    for (only, wanted) in [("mine", (true, false)), ("another", (false, true))] {
        let (frames, mut notifications) = mpsc::unbounded_channel();
        frames
            .send(an_eose_for(only))
            .expect("a listener holds the stream");
        // Closed, so the read ends on the stream rather than on the bound.
        drop(frames);
        assert!(
            both_eoses_within(&mut notifications, WIRE_BOUND, &mine).await == wanted,
            "one frame arrived, and the read must say which"
        );
    }
}

// ---------------------------------------------------------------------------
// The healthy plane, which is every other case's control
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_healthy_plane_carries_the_relays_acknowledgement_to_the_client() {
    let plane = plane().await;
    let client = connected_client(&plane).await;

    let event = an_event("the baseline");
    publish(&client, &plane, &event).await;

    assert!(
        acked_within(&plane, &event.id, WIRE_BOUND).await,
        "a healthy plane must carry the relay's OK to the client"
    );
    assert!(
        plane.stored(&event.id).await.expect("the store reads"),
        "an acknowledged event must be in the store the ack came from"
    );
    assert!(
        plane.ledger().published(&event.id) == 1,
        "the ledger must have seen the publish it acked"
    );
}

/// The most probes the background schedule of `spec` has one device publish
/// through one session: per probe round a device sends at most one pair per
/// circle, the teardown round has it send to every other device in every
/// circle, and each send into a fault is one more.
fn busiest_scheduled_session(spec: &ProfileSpec) -> usize {
    let schedule = Generator::new(spec.clone(), 0).schedule(&spec.world);
    let count = |wanted: fn(&Op) -> bool| {
        schedule
            .ops()
            .iter()
            .filter(|scheduled| wanted(&scheduled.op))
            .count()
    };
    let probes = count(|op| *op == Op::Probe);
    let sends = count(|op| matches!(op, Op::Send { .. }));
    spec.world.circles * (probes + spec.world.members - 1) + sends
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_session_publishing_back_to_back_is_never_throttled_by_the_plane() {
    // The relay builder's default allowance (60 a minute, refilled only after
    // a whole second's gap) once refused the rig's own teardown probe in a
    // weekly world: a refusal no schedule asked for. Ten times the busiest
    // session any profile's schedule prices, for the arms' own traffic, which
    // no schedule prices, sent with no gap at all on one session.
    let busiest = ProfileName::ALL
        .into_iter()
        .map(|name| busiest_scheduled_session(&ProfileSpec::embedded(name).expect("a profile")))
        .max()
        .expect("a profile");
    let plane = plane().await;
    let client = connected_client(&plane).await;
    let events: Vec<Event> = (0..10 * busiest)
        .map(|n| an_event(&format!("back to back {n}")))
        .collect();
    for event in &events {
        publish(&client, &plane, event).await;
    }

    let acked = || {
        events
            .iter()
            .filter(|event| plane.witnessed_ok(&event.id))
            .count()
    };
    let _ = poll_until(WIRE_BOUND, POLL_EVERY, || async {
        Ok(acked() == events.len())
    })
    .await
    .expect("the ledger reads");
    assert!(
        events
            .iter()
            .all(|event| plane.ledger().refusal(&event.id).is_none()),
        "a plane refused the rig's own back-to-back publishes: a relay limit the \
         schedule did not ask for turns a harness rate into a finding \
         (relay::RELAY_EVENTS_PER_SESSION_MINUTE)"
    );
    assert!(
        acked() == events.len(),
        "every back-to-back publish on one session must be acknowledged"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_is_acknowledged_under_every_scheduled_fault_but_a_write_fault() {
    // The split the schedule places its location sends by: a send into any
    // other palette fault would meet nothing.
    for fault in FAULT_PALETTE {
        let mut plane = plane().await;
        let client = connected_client(&plane).await;
        plane.apply(fault).await.expect("the fault applies");
        let event = an_event("a write into a standing fault");
        // A downed plane refuses the send itself; the ledger is the answer.
        let _ = client
            .send_msg(ClientMessage::event(event.clone()))
            .to([plane.url()])
            .await;
        let acked = acked_within(&plane, &event.id, WIRE_BOUND).await;
        assert!(
            // log-scan-ok: renders the fault class's fixed name (`Fault::label`, a `&'static str` per variant), never a value
            acked != WRITE_FAULTS.contains(&fault),
            "{}: a write fault must keep the acknowledgement from the publisher, \
             and every other scheduled fault must leave it alone",
            fault.label()
        );
    }
}

// ---------------------------------------------------------------------------
// SwallowOk — the Rule-13 fault
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swallowed_ok_leaves_the_event_stored_and_the_client_none_the_wiser() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    plane
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");

    let event = an_event("stored, never acked");
    publish(&client, &plane, &event).await;

    assert!(
        stored_within(&plane, &event.id, WIRE_BOUND).await,
        "the relay must really hold the event: a fault that lost it would be an outage, not a swallowed ack"
    );
    assert!(
        !acked_within(&plane, &event.id, WIRE_BOUND).await,
        "the acknowledgement must never reach the client"
    );

    // The stored half, proven the way an oracle proves it: a second connection
    // asks the relay for the event and gets it.
    let reader = connected_client(&plane).await;
    let mut frames = reader.notifications();
    let read_back = a_fresh_page(
        &reader,
        &mut frames,
        "read-back",
        Filter::new().id(event.id),
    )
    .await;
    assert!(
        read_back == vec![event.id],
        "the relay must serve back the event whose ack it swallowed"
    );

    // Negative control: healing restores the acknowledgement path.
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let healed = an_event("acked again");
    publish(&client, &plane, &healed).await;
    assert!(
        acked_within(&plane, &healed.id, WIRE_BOUND).await,
        "a healed plane must acknowledge again, or the fault proved nothing"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_that_needs_an_ack_cannot_get_one_out_of_a_swallowing_plane() {
    // The S-F1 invariant, from the caller's side: `witnessed_ok` is the only
    // predicate the rig has for Rule 13, so if it can never hold under this
    // fault, `confirm_published` is unreachable and a caller must roll back.
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    plane
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");

    let staged: Vec<Event> = (0..3).map(|n| an_event(&format!("staged {n}"))).collect();
    for event in &staged {
        publish(&client, &plane, event).await;
    }
    for event in &staged {
        assert!(
            stored_within(&plane, &event.id, WIRE_BOUND).await,
            "the relay must hold every staged event"
        );
    }
    assert!(
        staged.iter().all(|event| !plane.witnessed_ok(&event.id)),
        "no staged event may be confirmable while the plane swallows acks"
    );

    plane.apply(Fault::Heal).await.expect("the heal applies");
    let confirmable = an_event("confirmable");
    publish(&client, &plane, &confirmable).await;
    assert!(
        acked_within(&plane, &confirmable.id, WIRE_BOUND).await,
        "the same predicate must hold once the plane is healthy, or it is not a predicate"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_location_is_sent_once_and_a_commit_until_it_is_acknowledged() {
    // The rig measures O1 on what the product sends, so how often has to be the
    // product's: a location goes to a relay ONCE (it is superseded by the next
    // tick, so a second send is a stale position), and an unacknowledged
    // commit goes again, the same event, when its wait is over (Security Rule
    // 13). With the acknowledgement withheld neither ever ends, and the frames
    // the plane counted are what tells them apart.
    let mut world = engine_world(2).await;
    let sender = DeviceTag::new(0);
    let group = world.circles()[0].mls_group_id().clone();
    world.relays_mut()[0]
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");

    let sent = world
        .send_fix_unheld(
            sender,
            &group,
            &LocationMessage::new(2.0, 3.0),
            auto_commit_bound(),
        )
        .await
        .expect("the send answers");
    let LocationSeal::Sealed {
        event: Some(location),
        publish,
        ..
    } = sent.seal
    else {
        panic!("the location is sealed");
    };
    assert!(
        publish != LocationPublish::Accepted,
        "the plane acknowledged a send it was told to swallow"
    );
    world.step_clocks(SILENT_RESEND_BASE * 2);
    let _ = world.resume(sender).await.expect("a drive runs");
    assert!(
        world.relays()[0].ledger().published(&location.id) == 1,
        "a location went out more than once: every O1 measurement would then \
         be of a send the product does not make"
    );

    let changed = world
        .change(
            sender,
            Change::AdminHandoff {
                group: &group,
                successor: &world.devices()[1].keys.public_key(),
            },
        )
        .await
        .expect("the change is made");
    assert!(
        changed.verdict == PublishVerdict::Unresolved,
        "the plane acknowledged a commit it was told to swallow"
    );
    let commit = changed.commit.expect("a commit was sent");
    assert!(
        world.relays()[0].ledger().published(&commit.id) == 1,
        "premise: the change's own call sent it once"
    );
    world.step_clocks(SILENT_RESEND_BASE * 2);
    let _ = world.resume(sender).await.expect("a drive runs");
    assert!(
        world.relays()[0].ledger().published(&commit.id) == 2,
        "an unacknowledged commit goes again, the same event, once its wait is \
         over: nothing else ever settles it"
    );
    world.teardown().await.expect("teardown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_plain_publish_entry_retries_an_unacknowledged_event() {
    // The entry a relay list or a profile goes down: `withheld_publish_ladder`
    // prices it, so its retries have to be there.
    install_process_globals().expect("the ws:// loopback opt-in installs");
    let mut plane = plane().await;
    plane
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");
    let device = SimDevice::open(DeviceTag::new(0), &[plane.url().to_string()])
        .expect("a device opens its store");
    let note = an_event("down the plain entry");
    assert!(
        publish_witnessed(&device, std::slice::from_ref(&note), |_| Ok(vec![&plane]))
            .await
            .expect("the witness reads")
            .is_none(),
        "the plane acknowledged a publish it was told to swallow, so the ladder did not run out"
    );
    assert!(
        plane.ledger().published(&note.id) > 1,
        "the plain entry sends an unacknowledged event again"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_under_swallowed_ok_is_reported_unacked() {
    // Rig invariant R13, against the real proxy rather than against a double
    // that models the fault: a create whose welcome the relay STORED but never
    // acknowledged is reported unacknowledged and joins nobody, and the two
    // halves of that sentence are read from two different places — the rig's
    // verdict, and the plane's own store and ledger. (A founding create is
    // canonical, so there is no staged state to roll back.)
    install_process_globals().expect("the ws:// loopback opt-in installs");
    let mut plane = plane().await;
    plane
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");

    let urls = vec![plane.url().to_string()];
    let devices = vec![
        SimDevice::open(DeviceTag::new(0), &urls).expect("the admin opens its store"),
        SimDevice::open(DeviceTag::new(1), &urls).expect("the invitee opens its store"),
    ];
    let outcome = build_circle(CircleTag::new(0), &devices, &urls).await;

    assert!(
        matches!(outcome, Err(RigError::WelcomeNeverAcked)),
        "a welcome nobody acknowledged must not be reported delivered"
    );
    assert!(
        devices[0]
            .manager()
            .expect("the admin's manager")
            .get_visible_circles()
            .expect("the admin's circles read")
            .len()
            == 1,
        "a founding create is canonical: an unacknowledged welcome leaves the \
         circle on the admin's device, it does not roll it back"
    );

    // The other half, which is what makes this the SwallowOk case rather than
    // an outage: the relay really has the welcomes, and the client was never
    // told so.
    let published = plane.ledger().published_ids();
    assert!(
        !published.is_empty(),
        "no welcome ever reached the relay, so nothing here is about a swallowed ack"
    );
    for event_id in &published {
        assert!(
            plane.stored(event_id).await.expect("the store reads"),
            "the relay did not keep a welcome it was sent: that is an outage, not a swallowed ack"
        );
        assert!(
            !plane.witnessed_ok(event_id),
            "an acknowledgement reached the client, so the create had every right to confirm"
        );
    }

    // And the invitee never joined: a create that was rolled back leaves no
    // peer holding a group the admin does not have.
    assert!(
        devices[1]
            .manager()
            .expect("the invitee's manager")
            .get_circles()
            .expect("the invitee's circles read")
            .is_empty(),
        "the invitee joined a circle whose create was rolled back"
    );
}

// ---------------------------------------------------------------------------
// The plane record — every client frame, before anything parses it (O7)
// ---------------------------------------------------------------------------

/// A raw WebSocket connection: what no SDK sends — a `COUNT`, a frame that is
/// not JSON, a binary frame — written as a client writes it.
struct RawClient(TcpStream);

impl RawClient {
    async fn dial(url: &str) -> Self {
        use tokio::io::AsyncWriteExt;
        let addr = url.trim_start_matches("ws://");
        let mut stream = TcpStream::connect(addr)
            .await
            .expect("the endpoint accepts");
        let head = format!(
            "GET / HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(head.as_bytes())
            .await
            .expect("the upgrade goes out");
        let mut seen = Vec::new();
        let mut byte = [0_u8; 1];
        while !seen.ends_with(b"\r\n\r\n") {
            stream
                .read_exact(&mut byte)
                .await
                .expect("the upgrade answers");
            seen.push(byte[0]);
        }
        Self(stream)
    }

    /// One masked frame of `opcode` (a zero mask: the bytes are the payload).
    async fn send(&mut self, opcode: u8, payload: &[u8]) {
        use tokio::io::AsyncWriteExt;
        let mut frame = vec![0x80 | opcode];
        let len = u16::try_from(payload.len()).expect("a raw test frame fits a 16-bit length");
        if len < 0x7e {
            frame.push(0x80 | u8::try_from(len).expect("a short length fits a byte"));
        } else {
            frame.push(0x80 | 0x7e);
            frame.extend(len.to_be_bytes());
        }
        frame.extend([0_u8; 4]);
        frame.extend(payload);
        self.0.write_all(&frame).await.expect("the frame goes out");
    }

    async fn text(&mut self, text: &str) {
        self.send(0x1, text.as_bytes()).await;
    }
}

/// The record's frames that came on `endpoint`, as text.
fn recorded_on(plane: &SimRelay, endpoint: EndpointId) -> Vec<String> {
    plane
        .ledger()
        .plane_record()
        .frames
        .into_iter()
        .filter(|frame| frame.endpoint == endpoint)
        .map(|frame| frame.text)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ledger_records_every_client_frame_with_its_endpoint() {
    let device = DeviceTag::new(0);
    let mut plane = provisioned_plane(&[device]).await;
    plane
        .provision_aliases(device, 2)
        .await
        .expect("the alias endpoints bind");

    let event = EventBuilder::new(Kind::Custom(445), "ciphertext")
        .tags([Tag::parse(["h", &"ab".repeat(32)]).expect("an h tag")])
        .finalize(&Keys::generate())
        .expect("a 445 signs");
    let mut raw = RawClient::dial(plane.url()).await;
    raw.text(&ClientMessage::event(event.clone()).as_json())
        .await;
    for since in [10, 20] {
        raw.text(&format!(
            r##"["REQ","s1",{{"kinds":[445],"#h":["aa"],"since":{since}}}]"##
        ))
        .await;
    }
    raw.text(r##"["NEG-OPEN","n1",{"kinds":[445],"#h":["aa"],"since":1,"until":2,"limit":9},"6100000200"]"##)
        .await;
    raw.text(r#"["CLOSE","s1"]"#).await;
    raw.text(r#"["COUNT","c1",{"kinds":[1]}]"#).await;
    raw.text("this is not a frame").await;
    raw.send(0x9, b"ping").await;
    raw.send(0x2, &[0xde, 0xad]).await;
    let mut own = RawClient::dial(plane.url_for(device)).await;
    own.text(r##"["REQ","s2",{"kinds":[1059],"#p":["bb"]}]"##)
        .await;
    let alias = plane.alias_urls_for(device)[1].clone();
    let mut aliased = RawClient::dial(&alias).await;
    aliased
        .text(r##"["REQ","s3",{"kinds":[445],"#h":["cc"]}]"##)
        .await;

    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 9, || ledger.plane_record().frames.len()).await == 9,
        "seven distinct frames on the canonical endpoint (the re-issue folded, the \
         ping not a frame) and one on each device endpoint"
    );
    let canonical = recorded_on(&plane, EndpointId::Canonical);
    assert!(
        canonical.len() == 7
            && canonical[0].starts_with(r#"["EVENT",{"#)
            && !canonical[0].contains("ciphertext")
            && canonical[0].contains(&event.id.to_hex())
            && canonical[1] == r##"["REQ","s1",{"#h":["aa"],"kinds":[445],"since":0}]"##
            && canonical[2].starts_with(r#"["NEG-OPEN","n1",{"#)
            && canonical[2].contains(r#""until":0"#)
            && canonical[3] == r#"["CLOSE","s1"]"#
            && canonical[4] == r#"["COUNT","c1",{"kinds":[1]}]"#
            && canonical[5] == "this is not a frame"
            && canonical[6].is_empty(),
        "every data frame in arrival order, the event without its content, the filters \
         without their window, the unparsable and the binary kept as frames"
    );
    assert!(
        recorded_on(&plane, EndpointId::Own(device)).len() == 1
            && recorded_on(&plane, EndpointId::Alias(device, 1)).len() == 1
            && recorded_on(&plane, EndpointId::Alias(device, 0)).is_empty(),
        "each frame under the endpoint it crossed, an alias by its slot"
    );
    let events = ledger.plane_record().events;
    assert!(
        events == vec![(event.id.to_hex(), 445, Some("ab".repeat(32)))],
        "an event sent is indexed by its kind and its #h"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_req_is_recorded_as_sent() {
    let mut plane = plane().await;
    plane
        .apply(Fault::Closed(ClosedPrefix::Blocked))
        .await
        .expect("the fault applies");
    let client = connected_client(&plane).await;
    client
        .subscribe(Filter::new().kind(Kind::Metadata))
        .with_id(SubscriptionId::new("refused"))
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.closed_messages().len()).await == 1,
        "premise: the plane refused it"
    );
    assert!(
        recorded_on(&plane, EndpointId::Canonical)
            .iter()
            .any(|frame| frame.starts_with(r#"["REQ","refused""#)),
        "what the client SENT is the subject, whatever the plane answered"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seeded_event_is_indexed_by_the_circle_it_carries() {
    let plane = plane().await;
    let h = "cd".repeat(32);
    let seeded = EventBuilder::new(Kind::Custom(445), "seeded")
        .tags([Tag::parse(["h", &h]).expect("an h tag")])
        .finalize(&Keys::generate())
        .expect("a 445 signs");
    plane
        .store(std::slice::from_ref(&seeded))
        .await
        .expect("the seed lands");
    let events = plane.ledger().plane_record().events;
    assert!(
        events == vec![(seeded.id.to_hex(), 445, Some(h))],
        "an event that reached the store and no client frame is still one a \
         by-id fetch may name"
    );
}

// ---------------------------------------------------------------------------
// Closed — the prefixes the engine reads
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_closed_is_byte_identical_to_the_one_the_relay_sends_itself() {
    for native in [NativeClosed::RateLimited, NativeClosed::AuthRequired] {
        let control = SimRelay::start_refusing_natively(RelayTag::new(0), native)
            .await
            .expect("the control plane starts");
        let watcher = connected_client(&control).await;
        watcher
            .subscribe(Filter::new())
            .with_id(SubscriptionId::new("probe"))
            .await
            .expect("the REQ goes out");
        let native_messages = {
            let ledger = control.ledger().clone();
            reaching(WIRE_BOUND, 1, || ledger.closed_messages().len()).await;
            ledger.closed_messages()
        };

        let mut forged = plane().await;
        forged
            .apply(Fault::Closed(native.prefix()))
            .await
            .expect("the fault applies");
        let client = connected_client(&forged).await;
        client
            .subscribe(Filter::new())
            .with_id(SubscriptionId::new("probe"))
            .await
            .expect("the REQ goes out");
        let forged_messages = {
            let ledger = forged.ledger().clone();
            reaching(WIRE_BOUND, 1, || ledger.closed_messages().len()).await;
            ledger.closed_messages()
        };

        assert!(
            forged_messages.first() == native_messages.first(),
            "a forged CLOSED must be the bytes a relay really sends, or a scenario \
             asserting the engine's reaction to a prefix is asserting the harness's spelling"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_closed_prefix_reaches_the_client_and_its_req_never_reaches_the_relay() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;

    let seeded = an_event("a page the client must not get");
    publish(&client, &plane, &seeded).await;
    assert!(stored_within(&plane, &seeded.id, WIRE_BOUND).await);

    for (n, prefix) in ClosedPrefix::ALL.into_iter().enumerate() {
        plane
            .apply(Fault::Closed(prefix))
            .await
            .expect("the fault applies");
        let subscription = SubscriptionId::new(format!("probe-{n}"));
        client
            .subscribe(Filter::new())
            .with_id(subscription.clone())
            .await
            .expect("the REQ goes out");

        let ledger = plane.ledger().clone();
        assert!(
            reaching(WIRE_BOUND, n + 1, || ledger.closed_messages().len()).await == n + 1,
            "each refused subscription must produce exactly one CLOSED"
        );
        let delivered = ledger.closed_messages();
        assert!(
            delivered[n].starts_with(prefix.as_str()),
            "a CLOSED must carry the machine-readable prefix the fault named"
        );
        assert!(
            ledger.reqs_for(&subscription) == 1,
            "the client must have issued exactly one REQ for this key"
        );
    }

    assert!(
        plane.ledger().delivered(&seeded.id) == 0,
        "a refused REQ must never reach the relay: a plane that both served the \
         page and closed the subscription would let a scenario pass on the page"
    );

    // Negative control: the same client, the same relay, healed.
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let served = SubscriptionId::new("healed");
    client
        .subscribe(Filter::new())
        .with_id(served.clone())
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.delivered(&seeded.id)).await == 1,
        "a healed plane must serve the page it was refusing"
    );
    assert!(
        ledger.closed_messages().len() == ClosedPrefix::ALL.len(),
        "a healed plane must close nothing"
    );
}

// ---------------------------------------------------------------------------
// Notice
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_reaches_a_live_client_with_the_text_the_schedule_named() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let mut notifications = client.notifications();

    plane
        .apply(Fault::Notice(NOTICE_TEXT))
        .await
        .expect("the fault applies");

    let notice = message_within(&mut notifications, WIRE_BOUND, |message| {
        matches!(message, RelayMessage::Notice(_))
    })
    .await;
    match notice {
        Some(RelayMessage::Notice(held)) => assert!(
            held.as_ref() == NOTICE_TEXT,
            "the NOTICE must carry the text the schedule named"
        ),
        _ => panic!("the client must receive the NOTICE the schedule named"),
    }
    // The plane records a frame AFTER writing it, so the client can hold the
    // NOTICE before the ledger does.
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.notices().len()).await == 1
            && ledger.notices() == vec![NOTICE_TEXT.to_string()],
        "the ledger must hold the one NOTICE that went out"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_nobody_could_receive_is_reported_as_a_fault_that_did_not_fire() {
    let mut plane = plane().await;
    assert!(
        plane.apply(Fault::Notice(NOTICE_TEXT)).await.is_err(),
        "a notice with no live connection did not happen, and a bound derived \
         from it would be a fiction"
    );
    assert!(plane.ledger().notices().is_empty());
}

// ---------------------------------------------------------------------------
// DoubleEveryEvent
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_doubling_plane_puts_two_event_frames_on_the_wire_for_one_stored_event() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;

    let event = an_event("delivered twice");
    publish(&client, &plane, &event).await;
    assert!(stored_within(&plane, &event.id, WIRE_BOUND).await);

    plane
        .apply(Fault::DoubleEveryEvent)
        .await
        .expect("the fault applies");
    let mut notifications = client.notifications();
    let doubled = SubscriptionId::new("doubled");
    client
        .subscribe(Filter::new())
        .with_id(doubled.clone())
        .await
        .expect("the REQ goes out");

    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 2, || ledger.delivered(&event.id)).await == 2,
        "one stored event must leave as two EVENT frames"
    );
    let delivered_twice = ledger
        .tag_of(&event.id)
        .expect("the ledger names what it delivered");
    assert!(
        page_within(&mut notifications, WIRE_BOUND, &doubled, &ledger).await
            == vec![delivered_twice, delivered_twice],
        "the client must really receive both frames, not just the proxy write them"
    );

    // Negative control: healed, the next page carries it once.
    plane.apply(Fault::Heal).await.expect("the heal applies");
    client
        .subscribe(Filter::new())
        .with_id(SubscriptionId::new("healed"))
        .await
        .expect("the REQ goes out");
    assert!(
        reaching(WIRE_BOUND, 3, || ledger.delivered(&event.id)).await == 3,
        "a healed plane must deliver one frame per stored event"
    );
}

// ---------------------------------------------------------------------------
// ReversePages
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reversing_plane_delivers_the_relays_own_page_backwards() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;

    let page: Vec<Event> = (0..3)
        .map(|n| an_event_at(&format!("page entry {n}"), 30 - n))
        .collect();
    for event in &page {
        publish(&client, &plane, event).await;
        assert!(stored_within(&plane, &event.id, WIRE_BOUND).await);
    }

    let mut notifications = client.notifications();
    let straight = SubscriptionId::new("straight");
    client
        .subscribe(Filter::new())
        .with_id(straight.clone())
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    let forward = page_within(&mut notifications, WIRE_BOUND, &straight, &ledger).await;
    assert!(
        forward.len() == 3,
        "the healthy page must carry every event"
    );

    plane
        .apply(Fault::ReversePages)
        .await
        .expect("the fault applies");
    let reversed_id = SubscriptionId::new("reversed");
    client
        .subscribe(Filter::new())
        .with_id(reversed_id.clone())
        .await
        .expect("the REQ goes out");
    let reversed = page_within(&mut notifications, WIRE_BOUND, &reversed_id, &ledger).await;

    let mut backwards = forward.clone();
    backwards.reverse();
    assert!(
        reversed == backwards,
        "the same relay, the same page, the opposite order"
    );
    assert!(
        reversed != forward,
        "a page of one event would make this vacuous"
    );

    // Negative control: healed, the relay's own order survives again.
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let healed_id = SubscriptionId::new("healed");
    client
        .subscribe(Filter::new())
        .with_id(healed_id.clone())
        .await
        .expect("the REQ goes out");
    assert!(
        page_within(&mut notifications, WIRE_BOUND, &healed_id, &ledger).await == forward,
        "a healed plane must serve the relay's own order again"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_subscriptions_on_one_socket_each_get_their_own_page_reversed() {
    // The shape a device really produces: one pooled socket carrying several
    // REQs at once. A page held back per CONNECTION is released by whichever
    // `EOSE` arrives first — so one subscription's page comes back in the
    // relay's own order, with the rest of it still to come, and a scenario
    // asserting a reversal passes or fails on the scheduling.
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let one = Keys::generate();
    let other = Keys::generate();
    // Three and two: a page of one event cannot show a reversal, and two
    // lengths tell the pages apart even if the ids did not.
    let first_page: Vec<Event> = (0..3)
        .map(|n| a_note_by(&one, &format!("first {n}"), 30 - n))
        .collect();
    let second_page: Vec<Event> = (0..2)
        .map(|n| a_note_by(&other, &format!("second {n}"), 20 - n))
        .collect();
    for event in first_page.iter().chain(second_page.iter()) {
        publish(&client, &plane, event).await;
        assert!(stored_within(&plane, &event.id, WIRE_BOUND).await);
    }

    let ledger = plane.ledger().clone();
    let mut notifications = client.notifications();
    let (straight_first, straight_second) = (
        SubscriptionId::new("straight-first"),
        SubscriptionId::new("straight-second"),
    );
    for (id, keys) in [(&straight_first, &one), (&straight_second, &other)] {
        client
            .subscribe(Filter::new().author(keys.public_key()))
            .with_id(id.clone())
            .await
            .expect("the REQ goes out");
    }
    let (forward_first, forward_second) = two_pages(
        &mut notifications,
        WIRE_BOUND,
        &straight_first,
        &straight_second,
        &ledger,
    )
    .await;
    assert!(
        forward_first.len() == first_page.len() && forward_second.len() == second_page.len(),
        "the healthy pages must carry every event, or a reversal below proves nothing"
    );

    plane
        .apply(Fault::ReversePages)
        .await
        .expect("the fault applies");
    let (reversed_first, reversed_second) = (
        SubscriptionId::new("reversed-first"),
        SubscriptionId::new("reversed-second"),
    );
    for (id, keys) in [(&reversed_first, &one), (&reversed_second, &other)] {
        client
            .subscribe(Filter::new().author(keys.public_key()))
            .with_id(id.clone())
            .await
            .expect("the REQ goes out");
    }
    let (backwards_first, backwards_second) = two_pages(
        &mut notifications,
        WIRE_BOUND,
        &reversed_first,
        &reversed_second,
        &ledger,
    )
    .await;

    let mut wanted_first = forward_first.clone();
    wanted_first.reverse();
    let mut wanted_second = forward_second.clone();
    wanted_second.reverse();
    assert!(
        backwards_first == wanted_first,
        "the first subscription got a page that is not its own, reversed"
    );
    assert!(
        backwards_second == wanted_second,
        "the second subscription got a page that is not its own, reversed"
    );
}

// ---------------------------------------------------------------------------
// EoseForAnotherSubscription
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cross_subscription_eose_arrives_beside_the_clients_own() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    plane
        .apply(Fault::EoseForAnotherSubscription)
        .await
        .expect("the fault applies");

    let mut notifications = client.notifications();
    let mine = SubscriptionId::new("mine");
    client
        .subscribe(Filter::new())
        .with_id(mine.clone())
        .await
        .expect("the REQ goes out");

    let (own, stranger) = both_eoses_within(&mut notifications, WIRE_BOUND, &mine).await;
    assert!(
        stranger,
        "an EOSE naming a subscription this client never opened must reach it"
    );
    assert!(
        own,
        "the client's own EOSE must still arrive: a lost one is a different fault"
    );

    // Negative control: healed, a subscription gets exactly its own EOSE.
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let ledger = plane.ledger().clone();
    // The plane counts a frame AFTER writing it, so the client can hold both
    // frames before the second is counted.
    let before = reaching(WIRE_BOUND, 2, || ledger.eose()).await;
    assert!(
        before == 2,
        "the plane counts the EOSE it forged and the relay's own"
    );
    let healed = SubscriptionId::new("healed");
    client
        .subscribe(Filter::new())
        .with_id(healed.clone())
        .await
        .expect("the REQ goes out");
    assert!(
        reaching(WIRE_BOUND, before + 1, || ledger.eose()).await == before + 1,
        "a healed plane must send one EOSE per subscription"
    );
}

// ---------------------------------------------------------------------------
// Down / Up
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plane_that_goes_down_refuses_connections_and_comes_back_on_the_same_address() {
    let mut plane = plane().await;
    let socket = socket_of(&plane);
    let address = plane.url().to_string();
    let mut lingering = TcpStream::connect(&socket)
        .await
        .expect("a healthy plane accepts");

    plane.apply(Fault::Down).await.expect("the fault applies");

    // Not a race: taking the plane down awaits the accept task, so the listener
    // is released before the call returns.
    assert!(
        TcpStream::connect(&socket).await.is_err(),
        "a down plane must refuse the connection, not accept it and fail behind the curtain"
    );
    let mut byte = [0u8; 1];
    let lingered = tokio::time::timeout(WIRE_BOUND, lingering.read(&mut byte)).await;
    assert!(
        matches!(lingered, Ok(Ok(0) | Err(_))),
        "a connection that was live when the plane went down must not survive it"
    );

    plane.apply(Fault::Up).await.expect("the plane comes back");
    assert!(
        plane.url() == address,
        "a plane must heal onto its own address"
    );
    let (attempts, _waited) = plane.ledger().rebind();
    assert!(
        attempts >= 1,
        "the rebind must be recorded: what it cost is the measurement"
    );
    assert!(
        TcpStream::connect(&socket).await.is_ok(),
        "the same address must accept again"
    );

    // The socket is not the service: a client must be able to publish again.
    let client = connected_client(&plane).await;
    let event = an_event("after the outage");
    publish(&client, &plane, &event).await;
    assert!(acked_within(&plane, &event.id, WIRE_BOUND).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn healing_a_down_plane_brings_its_endpoint_back() {
    let mut plane = plane().await;
    let socket = socket_of(&plane);
    plane.apply(Fault::Down).await.expect("the fault applies");
    assert!(TcpStream::connect(&socket).await.is_err());

    plane.apply(Fault::Heal).await.expect("the heal applies");
    assert!(
        TcpStream::connect(&socket).await.is_ok(),
        "a heal must undo an outage, or a schedule that heals proves nothing about recovery"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dial_to_a_downed_plane_is_refused_at_once() {
    let mut plane = plane().await;
    let socket = socket_of(&plane);
    plane.apply(Fault::Down).await.expect("the fault applies");

    let dialled = tokio::time::timeout(WIRE_BOUND, TcpStream::connect(&socket)).await;
    assert!(
        matches!(&dialled, Ok(Err(refused)) if refused.kind() == std::io::ErrorKind::ConnectionRefused),
        "a down plane must refuse a dial outright, never accept it or leave it hanging"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_other_socket_can_take_a_downed_planes_port_and_it_comes_back_on_it() {
    let mut plane = plane().await;
    let socket = socket_of(&plane);
    let address = plane.url().to_string();
    plane.apply(Fault::Down).await.expect("the fault applies");

    // What a parallel test's listener or a plain socket would do with the
    // port, both held across the heal: either one that got it would keep it.
    let listener = TcpListener::bind(&socket).await;
    let port = socket
        .parse()
        .expect("a plane's address is a socket address");
    let plain = TcpSocket::new_v4().and_then(|plain| {
        plain.bind(port)?;
        Ok(plain)
    });

    plane
        .apply(Fault::Up)
        .await
        .expect("a downed plane must come back on its own port");
    assert!(
        plane.url() == address,
        "a plane must heal onto its own address"
    );
    assert!(
        TcpStream::connect(&socket).await.is_ok(),
        "the same address must accept again"
    );
    assert!(
        listener.is_err() && plain.is_err(),
        "no other socket may bind a downed plane's port"
    );
}

// ---------------------------------------------------------------------------
// WipeStore
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wiped_plane_forgets_what_it_held_and_keeps_serving() {
    let mut plane = plane().await;
    let address = plane.url().to_string();
    let client = connected_client(&plane).await;

    let forgotten = an_event("held, then forgotten");
    publish(&client, &plane, &forgotten).await;
    assert!(stored_within(&plane, &forgotten.id, WIRE_BOUND).await);

    plane
        .apply(Fault::WipeStore)
        .await
        .expect("the fault applies");

    assert!(
        !plane.stored(&forgotten.id).await.expect("the store reads"),
        "a wiped store must not hold what it held"
    );
    assert!(
        plane.url() == address,
        "forgetting is not an outage: the address must not move"
    );

    let after = an_event("after the wipe");
    publish(&client, &plane, &after).await;
    assert!(
        acked_within(&plane, &after.id, WIRE_BOUND).await,
        "a wiped plane must keep accepting: the store forgot, the relay did not stop"
    );
}

// ---------------------------------------------------------------------------
// Inject: a forged event on the wire and in nobody's store
// ---------------------------------------------------------------------------

/// A subscription that takes everything, so a forgery's delivery turns on the
/// FAULT and not on a filter this test wrote.
async fn subscribed_to_everything(client: &Client, plane: &SimRelay, id: &str) -> SubscriptionId {
    let subscription = SubscriptionId::new(id);
    client
        .subscribe(Filter::new())
        .with_id(subscription.clone())
        .await
        .expect("the REQ goes out");
    // The REQ must have CROSSED the proxy before an injection asks which
    // subscriptions are open: a race here would refuse a fault that is about
    // to be perfectly deliverable.
    let ledger = plane.ledger().clone();
    reaching(WIRE_BOUND, 1, move || ledger.reqs()).await;
    subscription
}

/// The event the plane injected, once it has injected one.
async fn injected_within(plane: &SimRelay, bound: Duration) -> EventId {
    let ledger = plane.ledger().clone();
    reaching(bound, 1, move || ledger.injected_ids().len()).await;
    *plane
        .ledger()
        .injected_ids()
        .first()
        .expect("the plane records what it forged")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injected_rewrap_carries_the_observed_ciphertext_and_no_store_holds_it() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let subscription = subscribed_to_everything(&client, &plane, "watching").await;
    let mut notifications = client.notifications();

    let observed = an_application_445();
    publish(&client, &plane, &observed).await;
    assert!(stored_within(&plane, &observed.id, WIRE_BOUND).await);

    plane
        .apply(Fault::Inject(Forgery::Rewrap {
            source: observed.id,
            offset_secs: 3600,
        }))
        .await
        .expect("the injection applies");

    let forged = message_within(&mut notifications, WIRE_BOUND, |message| {
        matches!(message, RelayMessage::Event { subscription_id, event }
            if subscription_id.as_ref() == &subscription && event.id != observed.id)
    })
    .await
    .expect("the forged event reaches a subscribed client");
    let RelayMessage::Event { event: forged, .. } = forged else {
        unreachable!("the predicate above accepted only an EVENT")
    };

    assert!(
        forged.content == observed.content,
        "a rewrap copies the ciphertext it observed"
    );
    assert!(
        forged.pubkey != observed.pubkey,
        "a rewrap is signed by somebody who holds no MLS secret"
    );
    assert!(
        !plane.stored(&forged.id).await.expect("the store reads"),
        "an injection is in flight and never retained: a later page must not serve it"
    );
    assert!(
        plane.ledger().published(&forged.id) == 0,
        "nobody published it; the plane forged it"
    );
    assert!(
        plane.ledger().injected_ids() == vec![forged.id],
        "the plane records what it forged, so a scenario can name it without minting it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injected_malformed_double_h_reaches_the_client_and_no_store_holds_it() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let subscription = subscribed_to_everything(&client, &plane, "watching").await;
    let mut notifications = client.notifications();

    plane
        .apply(Fault::Inject(Forgery::MalformedDoubleH {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await
        .expect("the injection applies");

    let message = message_within(&mut notifications, WIRE_BOUND, |message| {
        matches!(message, RelayMessage::Event { subscription_id, .. }
            if subscription_id.as_ref() == &subscription)
    })
    .await
    .expect("the forged event reaches a subscribed client");
    let RelayMessage::Event { event, .. } = message else {
        unreachable!("the predicate above accepted only an EVENT")
    };

    assert!(
        event.tags.iter().filter(|tag| tag.kind() == "h").count() == 2,
        "the doubled routing tag is what Haven's pre-engine parse refuses"
    );
    assert!(
        !plane.stored(&event.id).await.expect("the store reads"),
        "an injection is never retained"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injected_unprocessable_forgery_reaches_the_client_and_no_store_holds_it() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let subscription = subscribed_to_everything(&client, &plane, "watching").await;
    let mut notifications = client.notifications();

    plane
        .apply(Fault::Inject(Forgery::Unprocessable {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await
        .expect("the injection applies");

    let message = message_within(&mut notifications, WIRE_BOUND, |message| {
        matches!(message, RelayMessage::Event { subscription_id, .. }
            if subscription_id.as_ref() == &subscription)
    })
    .await
    .expect("the forged event reaches a subscribed client");
    let RelayMessage::Event { event, .. } = message else {
        unreachable!("the predicate above accepted only an EVENT")
    };

    assert!(
        event.tags.iter().filter(|tag| tag.kind() == "h").count() == 1,
        "one routing tag: this one parses, and the ENGINE is what refuses it"
    );
    assert!(
        !plane.stored(&event.id).await.expect("the store reads"),
        "an injection is never retained"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injected_expired_forgery_goes_out_on_the_wire_and_no_store_holds_it() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let _subscription = subscribed_to_everything(&client, &plane, "watching").await;

    plane
        .apply(Fault::Inject(Forgery::Expired {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await
        .expect("the injection applies");

    // The WIRE is the evidence here, not the client: a conformant SDK drops an
    // already-expired event before it ever emits a notification, which is the
    // whole reason this forgery can only be injected — the relay's own store
    // refuses to hold it and its queries filter it out.
    let forged = injected_within(&plane, WIRE_BOUND).await;
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 1, move || ledger.delivered(&forged)).await >= 1,
        "the forged frame must really have been written towards the client"
    );
    assert!(
        !plane.stored(&forged).await.expect("the store reads"),
        "an expired event is one no relay would retain, which is why it is injected"
    );
    assert!(
        !plane.witnessed_ok(&forged),
        "nobody published it, so nothing acknowledged it"
    );
    assert!(
        plane.ledger().plane_record().events.contains(&(
            forged.to_hex(),
            445,
            Some(hex::encode(A_CIRCLES_ROUTING_ID))
        )),
        "a forged event reaches no store and no client frame, and a by-id refetch of \
         it is still judged by the circle it carries"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injection_nobody_subscribed_for_is_reported_as_a_fault_that_did_not_fire() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;

    // Connected, but listening for something else entirely.
    let subscription = SubscriptionId::new("wants-profiles");
    client
        .subscribe(Filter::new().kind(Kind::Metadata))
        .with_id(subscription)
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    reaching(WIRE_BOUND, 1, move || ledger.reqs()).await;

    let refused = plane
        .apply(Fault::Inject(Forgery::Unprocessable {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await;
    assert!(
        matches!(refused, Err(RigError::Core(_))),
        "an injection nobody received did not happen, and a bound derived from it is a fiction"
    );
    assert!(
        plane.ledger().injected_ids().is_empty(),
        "a fault that did not fire records nothing"
    );
    assert!(
        plane.faults_applied() == 0,
        "and it must not be counted towards an arm's expectation floor"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewrap_of_an_event_this_plane_never_carried_is_refused() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let _subscription = subscribed_to_everything(&client, &plane, "watching").await;

    let never_published = an_application_445();
    let refused = plane
        .apply(Fault::Inject(Forgery::Rewrap {
            source: never_published.id,
            offset_secs: 60,
        }))
        .await;
    assert!(
        matches!(refused, Err(RigError::Core(_))),
        "an OBSERVED ciphertext means one this relay really carried; a copy of nothing is \
         a synthetic shape the arm did not ask for"
    );
}

// ---------------------------------------------------------------------------
// RefuseOversize: the rig's first forged `OK false`
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_oversize_event_is_refused_machine_readably_and_a_smaller_one_is_not() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;

    let refused = an_event("this one is over the cap");
    plane
        .apply(Fault::RefuseOversize {
            max_bytes: ByteCap::new(refused.as_json().len() - 1),
        })
        .await
        .expect("the cap applies");
    publish(&client, &plane, &refused).await;

    let ledger = plane.ledger().clone();
    let id = refused.id;
    reaching(WIRE_BOUND, 1, move || {
        usize::from(ledger.refusal(&id).is_some())
    })
    .await;
    let message = plane
        .ledger()
        .refusal(&refused.id)
        .expect("the client was told why");
    assert!(
        message.starts_with(OVERSIZE_PREFIX.as_str()),
        "a client branches on the machine-readable prefix"
    );
    assert!(
        !plane.stored(&refused.id).await.expect("the store reads"),
        "a refused event must not be in the store: a plane that stored it and said no would \
         let an arm pass on the store"
    );
    assert!(
        !plane.witnessed_ok(&refused.id),
        "a refusal is not an acknowledgement (Rule 13)"
    );

    // The matched pair: the same plane, the same client, one byte of cap the
    // other way. Without it the arm would pass on a plane that refuses
    // everything.
    let accepted = an_event("this one is under the cap");
    plane
        .apply(Fault::RefuseOversize {
            max_bytes: ByteCap::new(accepted.as_json().len() + 1),
        })
        .await
        .expect("the cap applies");
    publish(&client, &plane, &accepted).await;
    assert!(
        acked_within(&plane, &accepted.id, WIRE_BOUND).await,
        "an event inside the cap is carried and acknowledged as it always was"
    );
    assert!(
        plane.stored(&accepted.id).await.expect("the store reads"),
        "and stored"
    );
    assert!(
        plane.ledger().refusal(&accepted.id).is_none(),
        "and never refused"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_forged_refusal_has_the_shape_the_relays_own_refusal_has() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;

    // The control is the relay's OWN refusal: an event whose signature does not
    // verify, which `nostr-relay-builder` refuses with `invalid: …` of its own
    // composition. A forged frame is only worth what its shape is.
    let corrupted = corrupt_the_signature_of(&an_event("this signature is not mine"));
    publish(&client, &plane, &corrupted).await;
    let ledger = plane.ledger().clone();
    let id = corrupted.id;
    reaching(WIRE_BOUND, 1, move || {
        usize::from(ledger.refusal(&id).is_some())
    })
    .await;
    let native = plane
        .ledger()
        .refusal(&corrupted.id)
        .expect("the relay refuses an unverifiable event");

    let forged_at = an_event("this one is over the cap");
    plane
        .apply(Fault::RefuseOversize {
            max_bytes: ByteCap::new(forged_at.as_json().len() - 1),
        })
        .await
        .expect("the cap applies");
    publish(&client, &plane, &forged_at).await;
    let ledger = plane.ledger().clone();
    let id = forged_at.id;
    reaching(WIRE_BOUND, 1, move || {
        usize::from(ledger.refusal(&id).is_some())
    })
    .await;
    let forged = plane
        .ledger()
        .refusal(&forged_at.id)
        .expect("the forged refusal reaches the client");

    let prefix_of = |message: &str| {
        nostr::message::MachineReadablePrefix::parse(message)
            .map(|prefix| prefix.as_str().to_owned())
    };
    assert!(
        prefix_of(&native) == prefix_of(&forged),
        "the forged refusal must parse to the prefix a real one does, or an engine reacting \
         to the prefix is reacting to something no relay sends"
    );
    assert!(
        native != forged,
        "the two say different things: the control proves the SHAPE, not the words"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_and_a_swallowed_acknowledgement_are_distinct_in_the_ledger() {
    // S18's whole oracle is the gap between the store and the client-facing
    // ack. This is the proof that the rig's first `OK false` cannot be mistaken
    // for it: both answer `witnessed_ok` with `false` — Rule 13's disposition
    // is identical, which is correct — and the ledger tells them apart.
    let mut swallowing = plane().await;
    let swallow_client = connected_client(&swallowing).await;
    swallowing
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");
    let swallowed = an_event("stored, and the ack never arrives");
    publish(&swallow_client, &swallowing, &swallowed).await;
    assert!(
        stored_within(&swallowing, &swallowed.id, WIRE_BOUND).await,
        "a swallowed OK means the relay HAS it"
    );

    let mut refusing = plane().await;
    let refuse_client = connected_client(&refusing).await;
    let refused = an_event("refused, and never stored");
    refusing
        .apply(Fault::RefuseOversize {
            max_bytes: ByteCap::new(refused.as_json().len() - 1),
        })
        .await
        .expect("the fault applies");
    publish(&refuse_client, &refusing, &refused).await;
    let ledger = refusing.ledger().clone();
    let id = refused.id;
    reaching(WIRE_BOUND, 1, move || {
        usize::from(ledger.refusal(&id).is_some())
    })
    .await;

    assert!(
        !swallowing.witnessed_ok(&swallowed.id) && !refusing.witnessed_ok(&refused.id),
        "neither is acked, which is why the disposition is the same"
    );
    assert!(
        swallowing.ledger().refusal(&swallowed.id).is_none(),
        "a swallowed OK leaves NO frame: recording one would turn S18's silence into a refusal"
    );
    assert!(
        refusing.ledger().refusal(&refused.id).is_some(),
        "a refusal is a frame the client really received"
    );
    assert!(
        swallowing
            .stored(&swallowed.id)
            .await
            .expect("the store reads")
            && !refusing.stored(&refused.id).await.expect("the store reads"),
        "stored-and-silent against refused-and-absent: the two halves that tell them apart"
    );
}

// ---------------------------------------------------------------------------
// Per-device endpoints and DropClass: a partition between the relay and ONE
// device
// ---------------------------------------------------------------------------

/// A plane with an endpoint of its own for each of `devices`.
async fn provisioned_plane(devices: &[DeviceTag]) -> SimRelay {
    let mut plane = plane().await;
    for device in devices {
        plane
            .provision(*device)
            .await
            .expect("a device's endpoint binds");
    }
    plane
}

/// A client dialling `device`'s own endpoint and subscribed to everything on
/// it, with the REQ known to have crossed the proxy.
async fn client_on(plane: &SimRelay, device: DeviceTag, reqs_so_far: usize) -> Client {
    let client = Client::builder().build(); // test witness
    client
        .add_relay(plane.url_for(device))
        .await
        .expect("the client takes the device's own address");
    client.connect().and_wait(WIRE_BOUND).await;
    client
        .subscribe(Filter::new())
        .with_id(SubscriptionId::new("everything"))
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    reaching(WIRE_BOUND, reqs_so_far + 1, move || ledger.reqs()).await;
    client
}

/// Waits until `device`'s own endpoint has carried `marker`.
///
/// The frames of one connection are written in order, so a marker published
/// AFTER the event under test, once seen on a device's endpoint, proves that
/// endpoint's answer for the earlier event is final rather than in flight.
async fn marker_reached(plane: &SimRelay, device: DeviceTag, marker: &EventId) -> bool {
    let ledger = plane.ledger().clone();
    let marker = *marker;
    reaching(WIRE_BOUND, 1, move || {
        usize::from(ledger.delivered_to(device, &marker))
    })
    .await
        == 1
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_class_is_withheld_from_one_devices_endpoint_and_carried_to_the_others() {
    let (alice, bob) = (DeviceTag::new(0), DeviceTag::new(1));
    let mut plane = provisioned_plane(&[alice, bob]).await;
    assert!(
        plane.url_for(alice) != plane.url_for(bob) && plane.url_for(alice) != plane.url(),
        "two devices dial two endpoints, and neither is the canonical one"
    );
    let alices = client_on(&plane, alice, 0).await;
    let bobs = client_on(&plane, bob, 1).await;
    let mut alice_sees = alices.notifications();
    let mut bob_sees = bobs.notifications();

    plane
        .apply_for(alice, Fault::DropClass(DropClass::Application))
        .await
        .expect("the fault applies");

    // The application message first, then the handshake as the marker: on
    // alice's socket the handshake is the positive control AND the proof that
    // the application frame is not merely late — and it is the discriminator's
    // own control, because the two differ only in the expiration tag.
    let location = an_application_445();
    let commit = a_commit_445();
    publish_on(&bobs, plane.url_for(bob), &location).await;
    publish_on(&bobs, plane.url_for(bob), &commit).await;

    assert!(
        message_within(&mut alice_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Event { event, .. } if event.id == commit.id)
        })
        .await
        .is_some(),
        "the handshake-shaped 445 must reach the partitioned device: only the CLASS is dropped"
    );
    assert!(
        !plane.ledger().delivered_to(alice, &location.id),
        "the application 445 was written towards the partitioned device's own socket"
    );
    assert!(
        message_within(&mut bob_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Event { event, .. } if event.id == location.id)
        })
        .await
        .is_some(),
        "the other device's endpoint must carry the application message untouched"
    );
    assert!(
        marker_reached(&plane, bob, &commit.id).await,
        "and the handshake"
    );
    assert!(
        plane.stored(&location.id).await.expect("the store reads")
            && acked_within(&plane, &location.id, WIRE_BOUND).await,
        "the relay stored and acknowledged it: a drop is a partition, never an outage"
    );
}

/// Waits until `device`'s own endpoint has withheld `event_id` under a
/// dropped class: the drop's own record, which an absence of a delivery is not.
async fn dropped_reached(plane: &SimRelay, device: DeviceTag, event_id: &EventId) -> bool {
    let ledger = plane.ledger().clone();
    let event_id = *event_id;
    reaching(WIRE_BOUND, 1, move || {
        usize::from(ledger.dropped_at(device, &event_id))
    })
    .await
        == 1
}

/// S02's partition arms the application class and then the handshake class on
/// one endpoint. The second joins the first, and only the heal lifts them: a
/// replacement would lift the application drop while one of its frames could
/// still be queued for the socket, and that frame would cross after the
/// partition was declared (CI run 44516525405).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_dropped_class_joins_the_first_until_the_heal() {
    let (alice, bob) = (DeviceTag::new(0), DeviceTag::new(1));
    let mut plane = provisioned_plane(&[alice, bob]).await;
    let _alices = client_on(&plane, alice, 0).await;
    let bobs = client_on(&plane, bob, 1).await;
    for class in [DropClass::Application, DropClass::Handshake] {
        plane
            .apply_for(alice, Fault::DropClass(class))
            .await
            .expect("the fault applies");
    }

    let location = an_application_445();
    let commit = a_commit_445();
    publish_on(&bobs, plane.url_for(bob), &location).await;
    publish_on(&bobs, plane.url_for(bob), &commit).await;
    assert!(
        dropped_reached(&plane, alice, &location.id).await
            && dropped_reached(&plane, alice, &commit.id).await,
        "the partitioned endpoint withholds both classes: the second fault lifted the first"
    );
    assert!(
        !plane.ledger().delivered_to(alice, &location.id)
            && !plane.ledger().delivered_to(alice, &commit.id),
        "a withheld frame is never also a delivery"
    );
    assert!(
        marker_reached(&plane, bob, &commit.id).await
            && plane.ledger().delivered_to(bob, &location.id),
        "the other device's endpoint carries both, untouched"
    );

    plane
        .apply_for(alice, Fault::Heal)
        .await
        .expect("the heal applies");
    let healed_location = an_application_445();
    let healed_commit = a_commit_445();
    publish_on(&bobs, plane.url_for(bob), &healed_location).await;
    publish_on(&bobs, plane.url_for(bob), &healed_commit).await;
    assert!(
        marker_reached(&plane, alice, &healed_location.id).await
            && marker_reached(&plane, alice, &healed_commit.id).await,
        "the heal lifts every class the endpoint was dropping"
    );
    assert!(
        plane.faults_applied() == 2,
        "two classes are two faults, and the heal is neither"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn healing_one_devices_endpoint_restores_it_and_leaves_the_others_partition_standing() {
    let (alice, bob) = (DeviceTag::new(0), DeviceTag::new(1));
    let mut plane = provisioned_plane(&[alice, bob]).await;
    let alices = client_on(&plane, alice, 0).await;
    let _bobs = client_on(&plane, bob, 1).await;
    let mut alice_sees = alices.notifications();
    for device in [alice, bob] {
        plane
            .apply_for(device, Fault::DropClass(DropClass::Application))
            .await
            .expect("the fault applies");
    }
    plane
        .apply_for(alice, Fault::Heal)
        .await
        .expect("the heal applies");

    let location = an_application_445();
    let commit = a_commit_445();
    publish_on(&alices, plane.url_for(alice), &location).await;
    publish_on(&alices, plane.url_for(alice), &commit).await;

    assert!(
        message_within(&mut alice_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Event { event, .. } if event.id == location.id)
        })
        .await
        .is_some(),
        "a healed endpoint carries the class it was dropping"
    );
    assert!(
        marker_reached(&plane, bob, &commit.id).await,
        "the other device's endpoint is still up and carrying handshakes"
    );
    assert!(
        !plane.ledger().delivered_to(bob, &location.id),
        "and still dropping applications: healing one endpoint disturbed another's fault"
    );
    assert!(
        plane.faults_applied() == 2,
        "two faults were taken and a heal is not a fault, per device as per plane"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_with_no_endpoint_dials_the_canonical_one_and_takes_no_fault_of_its_own() {
    let (alice, stranger) = (DeviceTag::new(0), DeviceTag::new(7));
    let mut plane = provisioned_plane(&[alice]).await;
    assert!(
        plane.url_for(stranger) == plane.url(),
        "a device this plane never provisioned dials the canonical endpoint"
    );
    assert!(
        matches!(
            plane
                .apply_for(stranger, Fault::DropClass(DropClass::Handshake))
                .await,
            Err(RigError::UnknownTarget)
        ),
        "a fault aimed at an endpoint nobody dials would count towards a floor while \
         changing nothing any engine sees; it is refused rather than armed on nothing"
    );
    assert!(
        plane.faults_applied() == 0,
        "a refused fault is a fault that did not fire, and is not counted"
    );

    plane
        .apply_for(alice, Fault::DropClass(DropClass::Handshake))
        .await
        .expect("the provisioned device takes its fault");
    assert!(
        plane.faults_applied() == 1,
        "a per-device fault is counted once, against the plane's one ledger"
    );

    // The canonical endpoint is untouched by a device's fault: a client on it
    // still receives the class alice's endpoint is dropping.
    let canonical = connected_client(&plane).await;
    let mut canonical_sees = canonical.notifications();
    canonical
        .subscribe(Filter::new())
        .with_id(SubscriptionId::new("everything"))
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    reaching(WIRE_BOUND, 1, move || ledger.reqs()).await;
    let commit = a_commit_445();
    publish(&canonical, &plane, &commit).await;
    assert!(
        message_within(&mut canonical_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Event { event, .. } if event.id == commit.id)
        })
        .await
        .is_some(),
        "the canonical endpoint carries what one device's endpoint is dropping"
    );
    assert!(
        !plane.ledger().delivered_to(alice, &commit.id),
        "no device's own endpoint carried a frame the canonical one delivered"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delivery_is_answered_per_device_for_one_event_on_one_plane() {
    let (alice, bob, carol) = (DeviceTag::new(0), DeviceTag::new(1), DeviceTag::new(2));
    let mut plane = provisioned_plane(&[alice, bob]).await;
    let alices = client_on(&plane, alice, 0).await;
    let _bobs = client_on(&plane, bob, 1).await;

    let seen_by_both = an_event("carried to both endpoints");
    publish_on(&alices, plane.url_for(alice), &seen_by_both).await;
    assert!(marker_reached(&plane, alice, &seen_by_both.id).await);
    assert!(marker_reached(&plane, bob, &seen_by_both.id).await);
    assert!(
        !plane.ledger().delivered_to(carol, &seen_by_both.id),
        "a device with no endpoint on this plane was sent nothing through one"
    );
    assert!(
        plane.ledger().delivered(&seen_by_both.id) == 2,
        "the plane-wide count is the sum over the endpoints that carried it"
    );

    plane
        .apply_for(bob, Fault::DropClass(DropClass::Application))
        .await
        .expect("the fault applies");
    let location = an_application_445();
    let marker = a_commit_445();
    publish_on(&alices, plane.url_for(alice), &location).await;
    publish_on(&alices, plane.url_for(alice), &marker).await;
    assert!(marker_reached(&plane, alice, &marker.id).await);
    assert!(marker_reached(&plane, bob, &marker.id).await);
    assert!(
        plane.ledger().delivered_to(alice, &location.id)
            && !plane.ledger().delivered_to(bob, &location.id),
        "the same event on the same plane: one endpoint carried it and the other withheld it"
    );
    assert!(
        plane.ledger().delivered(&location.id) == 1,
        "and the plane-wide count says how many endpoints did"
    );
}

/// A plane-wide injection and a plane-wide notice are written on EVERY endpoint
/// with a listener — the canonical one an observer watches AND the device's own
/// one an engine dials — never on the first that answered. A fan-out that
/// stopped there would leave every engine but one unsent, and an arm's
/// "the engine received the forgery" canary would be reading luck.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plane_wide_injection_and_notice_reach_a_devices_own_endpoint_beside_the_canonical() {
    let alice = DeviceTag::new(0);
    let mut plane = provisioned_plane(&[alice]).await;
    let observer = connected_client(&plane).await;
    let observing = subscribed_to_everything(&observer, &plane, "observer").await;
    let alices = client_on(&plane, alice, 1).await;
    let mut observer_sees = observer.notifications();
    let mut alice_sees = alices.notifications();

    plane
        .apply(Fault::Inject(Forgery::OutsiderSeal {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await
        .expect("the injection applies");
    let forged = injected_within(&plane, WIRE_BOUND).await;
    assert!(
        message_within(&mut observer_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Event { subscription_id, event }
                if subscription_id.as_ref() == &observing && event.id == forged)
        })
        .await
        .is_some(),
        "the canonical endpoint carried the injection"
    );
    assert!(
        message_within(&mut alice_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Event { event, .. } if event.id == forged)
        })
        .await
        .is_some(),
        "the DEVICE endpoint — the one an engine dials — carried the injection too"
    );
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 2, move || ledger.delivered(&forged)).await == 2
            && plane.ledger().delivered_to(alice, &forged),
        "one frame per endpoint, and the ledger answers for the device's own"
    );

    plane
        .apply(Fault::Notice(NOTICE_TEXT))
        .await
        .expect("the notice applies");
    assert!(
        message_within(&mut observer_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Notice(held) if held.as_ref() == NOTICE_TEXT)
        })
        .await
        .is_some(),
        "the canonical endpoint carried the plane-wide notice"
    );
    assert!(
        message_within(&mut alice_sees, WIRE_BOUND, |message| {
            matches!(message, RelayMessage::Notice(held) if held.as_ref() == NOTICE_TEXT)
        })
        .await
        .is_some(),
        "the device's own endpoint carried the plane-wide notice too"
    );
}

/// The same fan-out in a real world: three engines on their own endpoints of
/// one plane, one plane-wide injection, and every device's endpoint carries
/// it — the ledger's per-device answer is true for each, and the plane-wide
/// count is the number of devices.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_a_world_a_plane_wide_injection_reaches_every_devices_own_endpoint() {
    install_process_globals().expect("the ws:// loopback opt-in");
    let shape = WorldShape {
        members: 3,
        circles: 1,
        relays: 1,
        account_relays: 1,
        profile_relays: 0,
    };
    let mut world: SimWorld<SimRelay, Timeline, NoDrain> = SimWorld::build(
        &shape,
        Schedule::new(Vec::new()),
        planes(1).await,
        Timeline::in_memory(),
        NoDrain,
    )
    .await
    .expect("a three-member world builds");
    let routing = *world.circles()[0].nostr_group_id();
    let tags: Vec<DeviceTag> = world.devices().iter().map(|device| device.tag).collect();
    // Every engine's group REQ has crossed the proxy before the injection is
    // asked, or an endpoint with no subscription yet would be correctly absent.
    let probe =
        mint(Forgery::OutsiderSeal { group_id: routing }, None).expect("a probe forgery mints");
    let ledger = world.relays()[0].ledger().clone();
    reaching(WIRE_BOUND, tags.len(), move || {
        ledger.subscriptions_matching(&probe).len()
    })
    .await;

    world.relays_mut()[0]
        .apply(Fault::Inject(Forgery::OutsiderSeal { group_id: routing }))
        .await
        .expect("the injection applies");
    let forged = injected_within(&world.relays()[0], WIRE_BOUND).await;
    let ledger = world.relays()[0].ledger().clone();
    let delivered = reaching(WIRE_BOUND, tags.len(), move || ledger.delivered(&forged)).await;
    let carried: Vec<bool> = tags
        .iter()
        .map(|tag| world.relays()[0].ledger().delivered_to(*tag, &forged))
        .collect();
    world.teardown().await.expect("teardown");
    assert!(
        carried.iter().all(|carried| *carried),
        "a plane-wide injection must reach every device's own endpoint, not the first with a listener"
    );
    assert!(
        delivered == tags.len(),
        "and the plane-wide count is one frame per device"
    );
}

// ---------------------------------------------------------------------------
// Heal, over everything at once
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_heal_restores_the_pass_through_whatever_was_wrong() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let seeded = an_event("seeded before everything broke");
    publish(&client, &plane, &seeded).await;
    assert!(stored_within(&plane, &seeded.id, WIRE_BOUND).await);
    // Gone before anything breaks, so no reconnect of its own can spend the
    // cold first connect the heal is meant to have cleared.
    client.disconnect().await;

    for fault in [
        Fault::SwallowOk,
        Fault::DoubleEveryEvent,
        Fault::ReversePages,
        Fault::EoseForAnotherSubscription,
        Fault::Closed(ClosedPrefix::RateLimited),
        // One byte of cap: after the heal, a publish that would have been
        // refused has to be carried again.
        Fault::RefuseOversize {
            max_bytes: ByteCap::new(1),
        },
        // A class is a partition of the canonical endpoint too; both stay
        // armed until the heal, which must undo them together, and the page
        // below carries one event of each class to prove it.
        Fault::DropClass(DropClass::Application),
        Fault::DropClass(DropClass::Handshake),
        // Each would leave its own mark below: a clamp of one cuts the page to
        // one event, a refusal of the first REQ closes the healed client's
        // only subscription, and a cold first connect refuses its connection.
        Fault::ClampLimit(RigCount::new(1)),
        Fault::RefusePage {
            nth: RigCount::new(1),
        },
        Fault::ColdFirstConnect,
        // A held handshake and a withheld EOSE: the healed client below has
        // to connect, and its page has to end.
        Fault::Unanswering,
        Fault::WithholdEose,
        Fault::RefusesNegentropy,
        Fault::Down,
    ] {
        plane.apply(fault).await.expect("the fault applies");
    }
    plane.apply(Fault::Heal).await.expect("the heal applies");

    let healed_client = connected_client(&plane).await;
    let mut notifications = healed_client.notifications();
    let event = an_event("after the heal");
    publish(&healed_client, &plane, &event).await;
    assert!(
        acked_within(&plane, &event.id, WIRE_BOUND).await,
        "a healed plane acknowledges"
    );
    let location = an_application_445();
    let commit = a_commit_445();
    for classed in [&location, &commit] {
        publish(&healed_client, &plane, classed).await;
        assert!(stored_within(&plane, &classed.id, WIRE_BOUND).await);
    }

    let subscription = SubscriptionId::new("healed");
    healed_client
        .subscribe(Filter::new())
        .with_id(subscription.clone())
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    let page = page_within(&mut notifications, WIRE_BOUND, &subscription, &ledger).await;
    let seeded_tag = ledger
        .tag_of(&seeded.id)
        .expect("the ledger names what it delivered");
    assert!(
        page.iter().filter(|tag| **tag == seeded_tag).count() == 1,
        "a healed plane delivers each stored event once"
    );
    for classed in [&location, &commit] {
        let tag = ledger
            .tag_of(&classed.id)
            .expect("the ledger names what it delivered");
        assert!(
            page.iter().filter(|held| **held == tag).count() == 1,
            "a healed plane carries every class it was dropping, once"
        );
    }
    assert!(
        ledger.closed_messages().is_empty(),
        "a healed plane closes nothing"
    );
    // Counted after it is written: the page above ended on this frame, which
    // the client can hold before the ledger does.
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.eose()).await == 1,
        "a healed plane sends one EOSE for one subscription"
    );
    assert!(
        ledger.refused_connects() == 0,
        "a healed plane refuses no connection"
    );
}

// ---------------------------------------------------------------------------
// A seeded backlog (R3) and the three page faults (R4)
// ---------------------------------------------------------------------------

/// Three notes a second apart, oldest first, and the order the relay serves
/// them in: newest first.
fn a_backlog() -> (Vec<Event>, Vec<EventId>) {
    let seed: Vec<Event> = (0..3)
        .map(|n| an_event_at(&format!("backlog entry {n}"), 30 - n))
        .collect();
    let served = seed.iter().rev().map(|event| event.id).collect();
    (seed, served)
}

/// The event ids delivered for `subscription`, in arrival order, up to its
/// `EOSE`.
///
/// Ids, not handles, where a page is compared ACROSS two planes: each ledger
/// mints its handles in its own observation order, so the first event either
/// plane served is `simevt#0` on both, whichever event it was. Compared inside
/// `assert!` with a literal message, so no id is ever rendered.
async fn page_ids_within(
    notifications: &mut impl Frames,
    bound: Duration,
    subscription: &SubscriptionId,
) -> Vec<EventId> {
    let mut page = Vec::new();
    let _ = tokio::time::timeout(bound, async {
        while let Some(message) = notifications.next_message().await {
            match message {
                RelayMessage::Event {
                    subscription_id,
                    event,
                } if subscription_id.as_ref() == subscription => page.push(event.id),
                RelayMessage::EndOfStoredEvents {
                    subscription_id, ..
                } if subscription_id.as_ref() == subscription => return,
                _ => {}
            }
        }
    })
    .await;
    page
}

/// A fresh REQ for everything on `client`, and the page it is served.
async fn a_fresh_page(
    client: &Client,
    notifications: &mut impl Frames,
    id: &str,
    filter: Filter,
) -> Vec<EventId> {
    let subscription = SubscriptionId::new(id);
    client
        .subscribe(filter)
        .with_id(subscription.clone())
        .await
        .expect("the REQ goes out");
    page_ids_within(notifications, WIRE_BOUND, &subscription).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seeded_backlog_is_stored_in_the_relays_own_order_and_reaches_no_live_subscriber() {
    let plane = plane().await;
    let client = connected_client(&plane).await;
    let mut notifications = client.notifications();
    assert!(
        a_fresh_page(&client, &mut notifications, "live", Filter::new())
            .await
            .is_empty(),
        "the store starts empty, so the live subscription's page is too"
    );

    let (seed, served) = a_backlog();
    assert!(
        plane.store(&seed).await.expect("the store takes the seed") == seed.len(),
        "every event of a fresh seed is newly saved"
    );
    let stored: Vec<EventId> = plane
        .stored_page(Filter::new())
        .await
        .expect("the store answers")
        .iter()
        .map(|event| event.id)
        .collect();
    assert!(
        stored == served,
        "a seed is held exactly as a relay that accepted it would serve it: newest first"
    );

    // Frames on one connection are written in order, so a marker published
    // AFTER the seed and delivered live proves the seed's absence from the live
    // subscription is final rather than in flight.
    let marker = an_event("published after the seed");
    publish(&client, &plane, &marker).await;
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.delivered(&marker.id)).await == 1,
        "a live subscription carries what is published after it"
    );
    assert!(
        seed.iter().all(|event| ledger.delivered(&event.id) == 0),
        "a seed reaches the store, never a live subscriber: that is what makes it a backlog"
    );

    // The client-visible change: a fresh REQ is served the backlog.
    let page = a_fresh_page(&client, &mut notifications, "fresh", Filter::new()).await;
    assert!(
        seed.iter().all(|event| page.contains(&event.id)),
        "a fresh REQ must be served the seeded backlog"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seeding_the_same_event_twice_reports_one_new_save_and_stores_it_once() {
    let plane = plane().await;
    let (seed, _) = a_backlog();
    let repeated = [seed[0].clone(), seed[0].clone(), seed[1].clone()];
    assert!(
        plane
            .store(&repeated)
            .await
            .expect("a duplicate is not an error")
            == 2,
        "a duplicate inside one seed is not a new save"
    );
    assert!(
        plane
            .store(&seed[..1])
            .await
            .expect("a duplicate is not an error")
            == 0,
        "nor is one the store already holds"
    );

    let client = connected_client(&plane).await;
    let mut notifications = client.notifications();
    let page = a_fresh_page(&client, &mut notifications, "page", Filter::new()).await;
    assert!(
        page.len() == 2 && page.iter().filter(|id| **id == seed[0].id).count() == 1,
        "the relay serves a twice-seeded event once"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_req_with_no_limit_is_served_exactly_the_relays_default_replay_cap_newest_first() {
    // The relay's own field is `pub(crate)` with no getter, so the rig's
    // constant is a literal and this is what holds it to the relay: one more
    // than the cap in the store, a REQ that sets no limit — Haven's live group
    // REQ sets none — and exactly the newest cap back, in the relay's order.
    let plane = plane().await;
    let seconds = u64::try_from(RELAY_DEFAULT_REPLAY_CAP).expect("a small cap");
    let seed: Vec<Event> = (0..=seconds)
        .map(|n| an_event_at("past the replay cap", n))
        .collect();
    assert!(
        plane.store(&seed).await.expect("the store takes the seed") == seed.len(),
        "every event of the seed is newly saved"
    );
    let newest: Vec<EventId> = plane
        .stored_page(Filter::new())
        .await
        .expect("the store answers")
        .iter()
        .take(RELAY_DEFAULT_REPLAY_CAP)
        .map(|event| event.id)
        .collect();

    let client = connected_client(&plane).await;
    let mut notifications = client.notifications();
    let page = a_fresh_page(&client, &mut notifications, "limitless", Filter::new()).await;
    assert!(
        page.len() == RELAY_DEFAULT_REPLAY_CAP,
        "a REQ with no limit is served the relay's default cap and not one more"
    );
    assert!(
        page == newest,
        "and it is the newest of them, in the order the relay serves its own page"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clamped_plane_serves_the_newest_n_of_the_relays_own_page_and_live_events_pass() {
    let mut plane = plane().await;
    let (seed, served) = a_backlog();
    plane.store(&seed).await.expect("the store takes the seed");
    let client = connected_client(&plane).await;
    let mut notifications = client.notifications();

    let healthy = a_fresh_page(&client, &mut notifications, "healthy", Filter::new()).await;
    assert!(healthy == served, "the healthy page is the relay's own");

    plane
        .apply(Fault::ClampLimit(RigCount::new(2)))
        .await
        .expect("the fault applies");
    let clamped = a_fresh_page(&client, &mut notifications, "clamped", Filter::new()).await;
    assert!(
        clamped == served[..2],
        "a clamped page is the newest two of the relay's own page, in its order"
    );

    // Past its EOSE the clamped subscription is live, and a live event is not
    // a page: holding it for an EOSE that never comes would silence the
    // subscription for good.
    let live = an_event("live after the clamped page");
    publish(&client, &plane, &live).await;
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 2, || ledger.delivered(&live.id)).await == 2,
        "a live event reaches both open subscriptions under a clamp"
    );

    plane.apply(Fault::Heal).await.expect("the heal applies");
    let healed = a_fresh_page(&client, &mut notifications, "healed", Filter::new()).await;
    assert!(
        healed.len() == seed.len() + 1,
        "a healed plane serves the whole page again"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clamped_page_is_the_page_a_relay_clamping_natively_serves() {
    let clamp = RigCount::new(2);
    let (seed, _) = a_backlog();
    // A limit above the clamp: the relay's own clamp only rewrites a `limit`
    // the client set (`local/inner.rs:840-848`).
    let asked = Filter::new().limit(seed.len() * 2);

    let control = SimRelay::start_clamping_natively(RelayTag::new(0), clamp)
        .await
        .expect("the control plane starts");
    control
        .store(&seed)
        .await
        .expect("the store takes the seed");
    let watcher = connected_client(&control).await;
    let mut native_frames = watcher.notifications();
    let native = a_fresh_page(&watcher, &mut native_frames, "probe", asked.clone()).await;

    let mut forged = plane().await;
    forged.store(&seed).await.expect("the store takes the seed");
    forged
        .apply(Fault::ClampLimit(clamp))
        .await
        .expect("the fault applies");
    let client = connected_client(&forged).await;
    let mut notifications = client.notifications();
    let page = a_fresh_page(&client, &mut notifications, "probe", asked).await;

    assert!(
        native.len() == clamp.get(),
        "the control must really clamp, or the comparison is with an unclamped page"
    );
    assert!(
        page == native,
        "a forged clamp must serve the events a relay clamping its own limit serves, in its order"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_nth_req_on_a_connection_is_refused_and_never_reaches_the_relay() {
    let mut plane = plane().await;
    let (seed, _) = a_backlog();
    plane.store(&seed).await.expect("the store takes the seed");
    let client = connected_client(&plane).await;
    let mut notifications = client.notifications();
    // Made before the arming, so it must not count towards it.
    assert!(
        a_fresh_page(&client, &mut notifications, "before", Filter::new())
            .await
            .len()
            == seed.len(),
        "the healthy page is served whole"
    );

    plane
        .apply(Fault::RefusePage {
            nth: RigCount::new(2),
        })
        .await
        .expect("the fault applies");
    let ledger = plane.ledger().clone();
    let served = a_fresh_page(&client, &mut notifications, "first", Filter::new()).await;
    assert!(
        served.len() == seed.len(),
        "the first REQ after the arming is served"
    );
    let refused_id = SubscriptionId::new("second");
    client
        .subscribe(Filter::new())
        .with_id(refused_id.clone())
        .await
        .expect("the REQ goes out");
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.closed_messages().len()).await == 1,
        "the second is closed"
    );
    assert!(
        ledger.closed_messages()[0].starts_with(ClosedPrefix::Error.as_str()),
        "with the prefix a relay's own query policy refuses with"
    );
    assert!(
        seed.iter().all(|event| ledger.delivered(&event.id) == 2),
        "a refused REQ never reaches the relay, so no page of it is delivered"
    );
    let third = a_fresh_page(&client, &mut notifications, "third", Filter::new()).await;
    assert!(
        third.len() == seed.len() && ledger.closed_messages().len() == 1,
        "only the nth is refused"
    );

    plane
        .apply(Fault::RefusePage {
            nth: RigCount::new(1),
        })
        .await
        .expect("the fault applies");
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let healed = a_fresh_page(&client, &mut notifications, "healed", Filter::new()).await;
    assert!(
        healed.len() == seed.len() && ledger.closed_messages().len() == 1,
        "a healed plane serves the REQ it would have refused"
    );
}

/// Compares the `CLOSED` message strings the ledger records, not raw frames,
/// and the forged and native refusals share one reason constant — so what this
/// proves is the relay's FRAMING of a policy refusal (prefix and separator),
/// never the reason's wording.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forged_refused_page_is_framed_as_the_relays_own_policy_refusal() {
    let nth = RigCount::new(2);
    let two_reqs = |client: Client| async move {
        for id in ["one", "two"] {
            client
                .subscribe(Filter::new())
                .with_id(SubscriptionId::new(id))
                .await
                .expect("the REQ goes out");
        }
        client
    };

    let control =
        SimRelay::start_refusing_natively(RelayTag::new(0), NativeClosed::RefusesPage { nth })
            .await
            .expect("the control plane starts");
    let _watcher = two_reqs(connected_client(&control).await).await;
    let native = {
        let ledger = control.ledger().clone();
        reaching(WIRE_BOUND, 1, || ledger.closed_messages().len()).await;
        ledger.closed_messages()
    };

    let mut forged = plane().await;
    forged
        .apply(Fault::RefusePage { nth })
        .await
        .expect("the fault applies");
    let _client = two_reqs(connected_client(&forged).await).await;
    let forged_messages = {
        let ledger = forged.ledger().clone();
        reaching(WIRE_BOUND, 1, || ledger.closed_messages().len()).await;
        ledger.closed_messages()
    };

    assert!(
        native.len() == 1,
        "the control must refuse exactly its nth REQ, or the comparison is with nothing"
    );
    assert!(
        forged_messages == native,
        "a forged refused page must be the CLOSED a relay's own query policy sends"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cold_first_connect_refuses_one_connection_and_serves_the_next() {
    let mut plane = plane().await;
    let dial = |plane: &SimRelay| {
        let url = plane.url().to_owned();
        async move {
            let client = Client::builder().build(); // test witness
            client
                .add_relay(url.as_str())
                .await
                .expect("the client takes the plane's address");
            let connected = client
                .try_connect_relay(url.as_str())
                .timeout(WIRE_BOUND)
                .await
                .is_ok();
            (client, connected)
        }
    };

    plane
        .apply(Fault::ColdFirstConnect)
        .await
        .expect("the fault applies");
    let (_cold, connected) = dial(&plane).await;
    assert!(
        !connected,
        "the first connection after the arming is refused"
    );
    assert!(
        plane.ledger().refused_connects() == 1,
        "and the plane records that it refused it"
    );

    let (warm, connected) = dial(&plane).await;
    assert!(connected, "the next one is served");
    let event = an_event("after a cold first connect");
    publish(&warm, &plane, &event).await;
    assert!(
        acked_within(&plane, &event.id, WIRE_BOUND).await,
        "and served in full, acknowledgement included"
    );
    assert!(
        plane.ledger().refused_connects() == 1,
        "exactly one connection is refused"
    );

    plane
        .apply(Fault::ColdFirstConnect)
        .await
        .expect("the fault applies");
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let (_healed, connected) = dial(&plane).await;
    assert!(
        connected && plane.ledger().refused_connects() == 1,
        "a healed plane refuses no connection"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswering_plane_cuts_its_live_connections_and_answers_no_new_one_until_the_heal() {
    let mut plane = plane().await;
    let socket = socket_of(&plane);
    // A client whose handshake was answered, so the connection is one the
    // plane is serving, not one still in its accept queue.
    let served = connected_client(&plane).await;
    let lingering = served
        .relay(plane.url())
        .await
        .expect("the pool reads")
        .expect("the client holds the plane");
    assert_eq!(lingering.status(), RelayStatus::Connected);

    plane
        .apply(Fault::Unanswering)
        .await
        .expect("the fault applies");
    let cut = poll_until(WIRE_BOUND, POLL_EVERY, || async {
        Ok(lingering.status() != RelayStatus::Connected)
    })
    .await
    .expect("a status read cannot fail");
    assert!(
        cut.is_some(),
        "a connection that was live when the plane stopped answering must not survive it"
    );
    let mut byte = [0u8; 1];

    let client = Client::builder().build(); // test witness
    client
        .add_relay(plane.url())
        .await
        .expect("the client takes the plane's address");
    assert!(
        client
            .try_connect_relay(plane.url())
            .timeout(WIRE_BOUND)
            .await
            .is_err(),
        "a handshake the plane accepted is never answered"
    );
    let ledger = plane.ledger().clone();
    let before = ledger.unanswered_connects();
    assert!(before >= 1, "and the plane records that it held it");

    let mut held = TcpStream::connect(&socket)
        .await
        .expect("an unanswering plane still accepts");
    assert!(
        reaching(WIRE_BOUND, before + 1, || ledger.unanswered_connects()).await == before + 1,
        "every connection it accepts is held"
    );
    plane.apply(Fault::Heal).await.expect("the heal applies");
    let released = tokio::time::timeout(WIRE_BOUND, held.read(&mut byte)).await;
    assert!(
        matches!(released, Ok(Ok(0) | Err(_))),
        "the heal lets every held socket go, so its client dials again"
    );

    let healed = connected_client(&plane).await;
    let event = an_event("after an unanswering plane healed");
    publish(&healed, &plane, &event).await;
    assert!(
        acked_within(&plane, &event.id, WIRE_BOUND).await,
        "a healed plane answers in full"
    );
    assert!(
        ledger.unanswered_connects() == before + 1,
        "and holds no connection after the heal"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withholding_plane_serves_the_page_and_never_its_eose() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let seeded = an_event("seeded before the EOSE was withheld");
    publish(&client, &plane, &seeded).await;
    assert!(stored_within(&plane, &seeded.id, WIRE_BOUND).await);

    plane
        .apply(Fault::WithholdEose)
        .await
        .expect("the fault applies");
    client
        .subscribe(Filter::new())
        .with_id(SubscriptionId::new("held"))
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.withheld_eose()).await == 1,
        "the relay's EOSE is kept from the client"
    );
    // One connection's frames are written in order, so the page that came
    // before the withheld EOSE is already on the wire.
    assert!(
        ledger.delivered(&seeded.id) >= 1 && ledger.eose() == 0,
        "the page is served and no EOSE ends it"
    );

    plane.apply(Fault::Heal).await.expect("the heal applies");
    client
        .subscribe(Filter::new())
        .with_id(SubscriptionId::new("healed"))
        .await
        .expect("the REQ goes out");
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.eose()).await == 1 && ledger.withheld_eose() == 1,
        "a healed plane ends its page"
    );
}

// ---------------------------------------------------------------------------
// Rule 15
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_planes_rendering_names_its_handle_and_nothing_it_carries() {
    let plane = plane().await;
    let client = connected_client(&plane).await;
    let event = an_event("a needle");
    publish(&client, &plane, &event).await;
    assert!(acked_within(&plane, &event.id, WIRE_BOUND).await);

    let rendered = format!("{plane:?}");
    assert!(
        rendered.contains("SimRelay"),
        "the rendering must say what it is, or an empty string would pass this"
    );
    assert!(rendered.contains("simrelay#0"), "it must name its handle");
    let socket = socket_of(&plane);
    let port = socket.rsplit(':').next().unwrap_or_default().to_string();
    for needle in ["ws://", "127.0.0.1", socket.as_str(), port.as_str()] {
        assert!(
            !rendered.contains(needle),
            "a plane's rendering must carry no address: a loopback URL is still a URL"
        );
    }
    assert!(
        !rendered.contains(&event.id.to_hex()),
        "a plane's rendering must carry no event id"
    );
}

// ---------------------------------------------------------------------------
// FutureInnerHeader: a co-member's seal a relay plane cannot mint, and the one
// wire shape that grows the receiving engine's convergence buffer (mdk#757).
// ---------------------------------------------------------------------------

/// A fresh two-member circle on its own plane, for the future-header case. The
/// build boilerplate lives here so the case itself stays a sequence of proofs.
async fn future_header_world() -> ([SimDevice; 2], haven_soak::rig::SimCircle, SimRelay) {
    install_process_globals().expect("the ws:// loopback opt-in");
    let plane = plane().await;
    let urls = vec![plane.url().to_string()];
    let devices = [
        SimDevice::open(DeviceTag::new(0), &urls).expect("open alice"),
        SimDevice::open(DeviceTag::new(1), &urls).expect("open bob"),
    ];
    let circle = build_circle(CircleTag::new(0), &devices, &urls)
        .await
        .expect("build a two-member circle");
    (devices, circle, plane)
}

/// A co-member seals a future-header 445 (a relay plane holds no group key, so it
/// cannot); an outsider replays it live through `Fault::Inject`; a real client
/// receives that replay; and the receiving ENGINE buffers it into convergence,
/// proven by the count seam growing and the stored row's state, not inferred.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_co_member_future_header_is_replayed_live_and_the_engine_buffers_it_into_convergence() {
    use haven_core::nostr::mls::types::{IngestOutcome, OpenMlsContentKind, ScreenedIngest};
    let (devices, circle, mut plane) = Box::pin(future_header_world()).await;
    let group = circle.mls_group_id();
    let (alice, bob) = (&devices[0], &devices[1]);
    let manager = alice.manager().expect("manager");
    let tip = alice.epoch(group).expect("epoch");
    let (sealed, _, _) = manager
        .seal_location_for_test(group, &LocationMessage::new(4.0, 5.0))
        .await
        .unwrap_or_else(|_| panic!("alice seals a location"));
    let forged = manager
        .forge_future_epoch_for_test(group, &sealed, tip + 4)
        .await
        .unwrap_or_else(|_| panic!("alice seals a future-header 445"));
    assert!(
        publish_witnessed(alice, std::slice::from_ref(&forged), |_| Ok(vec![&plane]),)
            .await
            .expect("publish the seal")
            .is_some(),
        "the seal must be acked so the plane can serve it to the injection"
    );
    let client = connected_client(&plane).await;
    let subscription = subscribed_to_everything(&client, &plane, "watching").await;
    let mut notifications = client.notifications();
    let before = bob
        .stored_reads(group, &[])
        .await
        .expect("count")
        .buffered_inputs;
    assert_eq!(before, 0, "nothing is buffered before the injection");
    plane
        .apply(Fault::Inject(Forgery::FutureInnerHeader {
            source: forged.id,
            inner_epoch: tip + 4,
        }))
        .await
        .expect("the injection applies");
    // The stored original (served on subscribe) shares the content but keeps its
    // id; the injected replay is re-signed, so `id != forged.id` selects it.
    let replayed = message_within(&mut notifications, WIRE_BOUND, |message| {
        matches!(message, RelayMessage::Event { subscription_id, event }
            if subscription_id.as_ref() == &subscription
                && event.content == forged.content
                && event.id != forged.id)
    })
    .await
    .expect("a real client receives the injected replay live");
    let RelayMessage::Event {
        event: replayed, ..
    } = replayed
    else {
        unreachable!("the predicate above accepted only an EVENT")
    };
    assert!(
        replayed.id != forged.id,
        "the replay is re-signed by an outsider, so it is a distinct event on the wire"
    );
    let settled = bob
        .manager()
        .expect("manager")
        .ingest_and_settle_for_test(&replayed, || ())
        .await;
    let Some(ScreenedIngest::Ingested(effects)) = settled.ok().and_then(|settled| settled.ingest)
    else {
        panic!("a co-member-peelable replay passes pre-authentication and reaches the engine");
    };
    assert!(
        matches!(effects.outcome, IngestOutcome::Buffered { .. }),
        "a future-epoch application message is buffered, not delivered or dropped"
    );
    let row = bob
        .manager()
        .expect("manager")
        .stored_input_for_test(group, OpenMlsContentKind::Application, tip + 1)
        .await
        .unwrap_or_else(|_| panic!("the buffered future-epoch row is present"))
        .received_id();
    let after = bob.stored_reads(group, &[row]).await.expect("count");
    let grew_by_one = after.buffered_inputs == 1;
    assert!(
        grew_by_one,
        "the injected replay grew the receiving engine's convergence buffer — proven, not inferred"
    );
    let probe = after.ids[0]
        .row
        .as_ref()
        .expect("the row the locator just returned exists");
    assert!(
        !probe.raw,
        "the row is in the convergence buffer, not the capped store of messages \
         kept unopened: a raw row would not have projected into the count above"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injected_outsider_seal_reaches_the_client_and_no_store_holds_it() {
    let mut plane = plane().await;
    let client = connected_client(&plane).await;
    let subscription = subscribed_to_everything(&client, &plane, "watching").await;
    let mut notifications = client.notifications();

    plane
        .apply(Fault::Inject(Forgery::OutsiderSeal {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await
        .expect("the injection applies");

    let message = message_within(&mut notifications, WIRE_BOUND, |message| {
        matches!(message, RelayMessage::Event { subscription_id, .. }
            if subscription_id.as_ref() == &subscription)
    })
    .await
    .expect("the forged event reaches a subscribed client");
    let RelayMessage::Event { event, .. } = message else {
        unreachable!("the predicate above accepted only an EVENT")
    };

    assert!(
        event.tags.iter().filter(|tag| tag.kind() == "h").count() == 1,
        "one routing tag: this one parses AND decodes, so the PEEL is what refuses it"
    );
    assert!(
        !plane.stored(&event.id).await.expect("the store reads"),
        "an injection is never retained"
    );
}

/// An injection is written on each connection only for the subscriptions THAT
/// connection opened. Two clients, one subscription each: the frame reaches
/// both, once each — never once per subscription on every socket, which would
/// hand each client a frame for a REQ it never opened and, on a pool that
/// notifies an event once per id, spend the one notification its own REQ was
/// owed. That is the difference between "the wire carried it" and "the engine
/// behind the socket ever saw it".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_injection_reaches_each_connection_once_and_only_on_its_own_subscription() {
    let mut plane = plane().await;
    let first = connected_client(&plane).await;
    let first_sub = subscribed_to_everything(&first, &plane, "first").await;
    let second = connected_client(&plane).await;
    // Not `subscribed_to_everything`: that helper waits for the FIRST REQ to
    // cross, which the first client already satisfied. The second REQ must
    // have crossed too, or the injection is asked before this subscription is
    // open and its absence on the second socket would be correct.
    let second_sub = SubscriptionId::new("second");
    second
        .subscribe(Filter::new())
        .with_id(second_sub.clone())
        .await
        .expect("the REQ goes out");
    let ledger = plane.ledger().clone();
    reaching(WIRE_BOUND, 2, move || ledger.reqs()).await;
    let mut first_notifications = first.notifications();
    let mut second_notifications = second.notifications();

    plane
        .apply(Fault::Inject(Forgery::OutsiderSeal {
            group_id: A_CIRCLES_ROUTING_ID,
        }))
        .await
        .expect("the injection applies");
    let forged = injected_within(&plane, WIRE_BOUND).await;

    for (notifications, own) in [
        (&mut first_notifications, &first_sub),
        (&mut second_notifications, &second_sub),
    ] {
        let message = message_within(
            notifications,
            WIRE_BOUND,
            |message| matches!(message, RelayMessage::Event { event, .. } if event.id == forged),
        )
        .await
        .expect("each client receives the injection");
        let RelayMessage::Event {
            subscription_id, ..
        } = message
        else {
            unreachable!("the predicate above accepted only an EVENT")
        };
        assert!(
            subscription_id.as_ref() == own,
            "the frame a client receives names the subscription IT opened"
        );
    }
    let ledger = plane.ledger().clone();
    assert!(
        reaching(WIRE_BOUND, 2, move || ledger.delivered(&forged)).await == 2,
        "one frame per connection: a second frame on either socket would name a \
         subscription that socket never opened"
    );
}

// ---------------------------------------------------------------------------
// A live engine's own eviction crosses its own endpoint
// ---------------------------------------------------------------------------

type EngineWorld = SimWorld<SimRelay, Timeline, NoDrain>;

/// Long enough for every remaining engine's fold of the leave, its
/// foreground drive and — under a swallowed `OK` — that drive's one call
/// into MDK's relay client, which gives up at its own ceiling.
fn auto_commit_bound() -> Duration {
    bounds::fanout_call_ceiling() + bounds::round_trip(Recovery::Undisturbed)
}
/// How often an engine predicate is re-read.
const ENGINE_POLL: Duration = Duration::from_millis(25);
const LEAVER: DeviceTag = DeviceTag::new(1);

async fn engine_world(members: usize) -> EngineWorld {
    install_process_globals().expect("the ws:// loopback opt-in");
    SimWorld::build(
        &WorldShape {
            members,
            circles: 1,
            relays: 1,
            account_relays: 1,
            profile_relays: 0,
        },
        Schedule::new(Vec::new()),
        planes(1).await,
        Timeline::in_memory(),
        NoDrain,
    )
    .await
    .expect("a world builds")
}

/// A leave of dev#1's: the proposal, and every group event the relay held
/// before it.
struct Leave {
    proposal: EventId,
    before: Vec<EventId>,
}

/// dev#1 leaves: its `SelfRemove` proposal is on the relay, acknowledged, for
/// every remaining LIVE engine to fold, and to commit once it is served as
/// the foreground ([`claim_the_foreground`]).
async fn a_published_leave(world: &EngineWorld) -> Leave {
    let before = group_events(world)
        .await
        .iter()
        .map(|event| event.id)
        .collect();
    let (_, sent) = world
        .leave(LEAVER, world.circles()[0].mls_group_id())
        .await
        .expect("dev#1 leaves");
    let [proposal] = sent.as_slice() else {
        panic!("a leave sends one proposal");
    };
    assert!(
        world.relays()[0].witnessed_ok(&proposal.id),
        "the proposal is on the relay, acknowledged"
    );
    Leave {
        proposal: proposal.id,
        before,
    }
}

/// dev#1's `SelfRemove` proposal, on no relay: no engine is delivered it.
async fn a_leave_proposal(world: &EngineWorld) -> Event {
    world
        .device(LEAVER)
        .expect("dev#1")
        .manager()
        .expect("dev#1's manager")
        .propose_leave(world.circles()[0].mls_group_id())
        .await
        .expect("dev#1 proposes to leave")
        .expect("a first leave in this epoch proposes")
}

fn remaining(world: &EngineWorld) -> Vec<DeviceTag> {
    world
        .devices()
        .iter()
        .map(|device| device.tag)
        .filter(|tag| *tag != LEAVER)
        .collect()
}

/// Whether `tag` holds a commit record whose MLS half is still pending: the
/// obligation a staged commit leaves, read where the product records it. The
/// record is written in the same hold that stages the commit, so there is no
/// instant at which a staged commit exists without it.
async fn owes(world: &EngineWorld, tag: DeviceTag) -> bool {
    !haven_soak::rig::no_pending_fanout(world.device(tag).expect("a live device"))
        .await
        .expect("the records read")
}

/// Whether `tag`'s engine has a publish between SEND and its outcome.
fn publishing(world: &EngineWorld, tag: DeviceTag) -> bool {
    world
        .device(tag)
        .and_then(SimDevice::engine)
        .expect("a live engine")
        .processor()
        .in_flight_publishes()
        > 0
}

/// Whether `tag`'s SETTLED roster still holds the leaver.
///
/// Until no commit of the device's own is in flight the answer is "still a
/// member": a staged eviction has evicted nobody yet.
fn still_a_member(world: &EngineWorld, tag: DeviceTag) -> bool {
    let leaver = world.device(LEAVER).expect("dev#1").pubkey_hex();
    match world
        .device(tag)
        .expect("a device")
        .roster(world.circles()[0].mls_group_id())
        .expect("the roster reads")
    {
        Roster::Converged { members, .. } => members.contains(&leaver),
        Roster::InFlight | Roster::Absent => true,
    }
}

/// Every kind 445 on the relay.
async fn group_events(world: &EngineWorld) -> Vec<Event> {
    world.relays()[0]
        .stored_page(Filter::new().kind(Kind::Custom(445)))
        .await
        .expect("the store reads")
}

/// Every commit `leave` was answered with: a kind-445 handshake on the relay,
/// neither the proposal nor there before it (a joiner's own self-update is).
async fn commits_of(world: &EngineWorld, leave: &Leave) -> Vec<EventId> {
    group_events(world)
        .await
        .into_iter()
        .filter(|event| {
            DropClass::of(event) == Some(DropClass::Handshake)
                && event.id != leave.proposal
                && !leave.before.contains(&event.id)
        })
        .map(|event| event.id)
        .collect()
}

/// Whether any of `tags` holds a pending commit record ([`owes`]).
async fn any_owes(world: &EngineWorld, tags: &[DeviceTag]) -> bool {
    for tag in tags {
        if owes(world, *tag).await {
            return true;
        }
    }
    false
}

/// Serves each remaining engine as the app's foreground, tick after tick,
/// until its eviction of the leaver is made or applied: the foreground's drive is
/// what stages and sends an eviction a live engine took in, under its record
/// and over the engine's own publish pool — no receive path makes it — and a
/// drive asked for before the engine may stage it stages nothing.
async fn claim_the_foreground(world: &EngineWorld) {
    for tag in remaining(world) {
        let engine = world
            .device(tag)
            .and_then(SimDevice::engine)
            .expect("a live engine");
        let made = poll_until(auto_commit_bound(), ENGINE_POLL, || async move {
            // Made, or applied already: a peer's commit of it came first.
            if owes(world, tag).await || !still_a_member(world, tag) {
                return Ok(true);
            }
            let _ = engine.maintain_subscription_health(Claim::Foreground).await;
            Ok(false)
        })
        .await
        .expect("the predicate reads");
        assert!(
            made.is_some(),
            "the foreground's drive makes the eviction, or a peer's is applied"
        );
    }
}

/// Waits until some commit is on the relay and every remaining engine that
/// owes the removal has had its publish come back.
async fn an_owed_commit_settles(world: &EngineWorld, leave: &Leave) {
    claim_the_foreground(world).await;
    let settled = poll_until(auto_commit_bound(), ENGINE_POLL, || async move {
        let tags = remaining(world);
        Ok(!commits_of(world, leave).await.is_empty()
            && any_owes(world, &tags).await
            && tags.iter().all(|tag| !publishing(world, *tag)))
    })
    .await
    .expect("the predicate reads");
    assert!(
        settled.is_some(),
        "a remaining engine publishes its eviction over its own endpoint and the publish returns"
    );
}

/// The state the convergence read below must not take for an eviction: a
/// device that has STAGED its commit and published nothing. The engine's own
/// roster already drops the leaver there, while its record awaits a relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_staged_eviction_no_relay_has_seen_is_not_yet_an_eviction() {
    let mut world = engine_world(3).await;
    let committer = DeviceTag::new(0);
    let group = world.circles()[0].mls_group_id().clone();
    // The committer's endpoint is dark, so the eviction its drive stages is
    // recorded and sent to no relay; the proposal reaches it by hand alone.
    world.relays_mut()[0]
        .apply_for(committer, Fault::Down)
        .await
        .expect("the device's fault applies");
    let proposal = a_leave_proposal(&world).await;
    let _ = world
        .ingest(committer, &proposal)
        .await
        .expect("the proposal ingests");
    // The foreground's drive makes it once the engine may stage it.
    let staged = poll_until(auto_commit_bound(), ENGINE_POLL, || async {
        if owes(&world, committer).await {
            return Ok(true);
        }
        let _ = world.resume(committer).await?;
        Ok(false)
    })
    .await
    .expect("the predicate reads")
    .is_some();
    let device = world.device(committer).expect("dev#0");
    let pending = matches!(device.roster(&group), Ok(Roster::InFlight));
    let leaver = world.device(LEAVER).expect("dev#1").pubkey_hex();
    let projected = device
        .manager()
        .expect("dev#0's manager")
        .host()
        .read_groups(|groups| groups.member_pubkeys(&group))
        .unwrap_or_else(|_| panic!("the roster reads"));
    let still = still_a_member(&world, committer);
    let in_flight = publishing(&world, committer);
    world.teardown().await.expect("teardown");

    assert!(
        staged && pending,
        "premise: the drive staged the eviction under its record"
    );
    assert!(
        !projected.contains(&leaver) && !in_flight,
        "premise: the projected roster already drops the leaver, with nothing in flight"
    );
    assert!(
        still,
        "a staged commit no relay has seen has evicted nobody"
    );
}

/// The fix, pinned: two live engines fold a peer's published leave and, served
/// as the foreground, the commit they publish over their OWN endpoints (the stored address mapped to
/// the device's) is stored and acknowledged on the wire, with nothing owed on
/// either device. With production's publisher in this rig the pool refuses
/// the stored address and both devices owe the eviction for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peers_leave_folded_by_two_live_engines_is_committed_on_the_wire_and_owed_by_neither() {
    let world = engine_world(3).await;
    let leave = a_published_leave(&world).await;
    claim_the_foreground(&world).await;

    let world_ref = &world;
    let leave_ref = &leave;
    let converged = poll_until(auto_commit_bound(), ENGINE_POLL, || async move {
        for tag in remaining(world_ref) {
            // In this order: a converged roster means the device's commit is
            // merged, the gauge is raised before that merge and lowered after
            // it, and a commit staged after the roster read is recorded in the
            // same hold that stages it — so `owes` sees it — and none of the
            // three reads can be of a resolution still under way.
            if still_a_member(world_ref, tag)
                || publishing(world_ref, tag)
                || owes(world_ref, tag).await
            {
                return Ok(false);
            }
        }
        Ok(!commits_of(world_ref, leave_ref).await.is_empty())
    })
    .await
    .expect("the predicate reads");

    let commits = commits_of(&world, &leave).await;
    let witnessed = commits
        .iter()
        .any(|commit| world.relays()[0].witnessed_ok(commit));
    let mut owed: Vec<bool> = Vec::new();
    for tag in remaining(&world) {
        owed.push(owes(&world, tag).await);
    }
    world.teardown().await.expect("teardown");
    assert!(!commits.is_empty(), "an eviction commit is on the relay");
    assert!(
        witnessed,
        "and its OK crossed the client-facing stream: a Rule-13 ack"
    );
    assert!(
        owed.iter().all(|owed| !owed),
        "an acknowledged eviction is owed by neither remaining device"
    );
    assert!(
        converged.is_some(),
        "both remaining devices evict the leaver"
    );
}

/// The twin with the committer's OWN endpoint swallowing the `OK`: the
/// commit reaches the relay over that endpoint (so the fault reaches the
/// publish) and the removal stays owed and unacknowledged.
///
/// Two members, so the one remaining engine is unambiguously the committer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_swallowed_ok_on_the_committers_own_endpoint_leaves_its_auto_commit_owed_and_unacked() {
    let mut world = engine_world(2).await;
    world.relays_mut()[0]
        .apply_for(DeviceTag::new(0), Fault::SwallowOk)
        .await
        .expect("the device's fault applies");
    let leave = a_published_leave(&world).await;
    an_owed_commit_settles(&world, &leave).await;

    let commits = commits_of(&world, &leave).await;
    let witnessed = commits
        .iter()
        .any(|commit| world.relays()[0].witnessed_ok(commit));
    let owed = owes(&world, DeviceTag::new(0)).await;
    world.teardown().await.expect("teardown");
    assert!(
        commits.len() == 1,
        "the commit went out over the device's endpoint and the relay stored it"
    );
    assert!(
        !witnessed,
        "the device's endpoint swallowed the OK: Rule 13 says that is no ack"
    );
    assert!(
        owed,
        "an unacknowledged eviction stays pending under its record: a commit a \
         relay may hold is never rolled back"
    );
}

/// The same with the fault plane-wide: `apply` reaches every endpoint, the
/// device's included, so the engine's publish is swallowed too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plane_wide_swallowed_ok_reaches_the_engines_own_auto_commit_publish() {
    let mut world = engine_world(2).await;
    let committer = DeviceTag::new(0);
    // Paused while the proposal is acknowledged — a plane-wide swallow would
    // eat that ack — so the engine takes the leave in only after the fault
    // is armed, at the foreground open that also makes the eviction.
    world
        .device_mut(committer)
        .expect("dev#0")
        .go_offline()
        .await
        .expect("the engine pauses");
    let leave = a_published_leave(&world).await;
    world.relays_mut()[0]
        .apply(Fault::SwallowOk)
        .await
        .expect("the fault applies");
    world
        .device_mut(committer)
        .expect("dev#0")
        .come_online()
        .await
        .expect("the foreground open");
    an_owed_commit_settles(&world, &leave).await;

    let commits = commits_of(&world, &leave).await;
    let witnessed = commits
        .iter()
        .any(|commit| world.relays()[0].witnessed_ok(commit));
    let owes_it = owes(&world, DeviceTag::new(0)).await;
    world.teardown().await.expect("teardown");
    assert!(
        commits.len() == 1 && !witnessed,
        "the relay stored the commit and the client never heard so"
    );
    assert!(owes_it, "so the eviction stays owed");
}

/// A foreground open redeems an owed eviction once the acknowledgement comes
/// back: the redemption pass publishes through the same mapped publisher. The
/// open only asks for it — it holds the lock a pause takes first — and the
/// session's drive task makes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_foreground_open_redeems_an_owed_eviction_once_the_ok_returns() {
    let mut world = engine_world(2).await;
    let committer = DeviceTag::new(0);
    world.relays_mut()[0]
        .apply_for(committer, Fault::SwallowOk)
        .await
        .expect("the device's fault applies");
    let leave = a_published_leave(&world).await;
    an_owed_commit_settles(&world, &leave).await;
    let commits = commits_of(&world, &leave).await;
    assert!(
        commits.len() == 1 && !world.relays()[0].witnessed_ok(&commits[0]),
        "premise: one commit on the relay, never acknowledged"
    );

    world.relays_mut()[0]
        .apply_for(committer, Fault::Heal)
        .await
        .expect("the device's endpoint heals");
    // The relay that answered nothing is asked again once its wait is over.
    world.step_clocks(SILENT_RESEND_BASE * 2);
    let device = world.device_mut(committer).expect("dev#0");
    device.go_offline().await.expect("the engine pauses");
    device.come_online().await.expect("the foreground open");
    let redeemed = poll_until(auto_commit_bound(), ENGINE_POLL, || async {
        Ok(!owes(&world, committer).await)
    })
    .await
    .expect("the predicate reads");

    let owes_it = redeemed.is_none();
    let witnessed = world.relays()[0].witnessed_ok(&commits[0]);
    let still_one = commits_of(&world, &leave).await == commits;
    world.teardown().await.expect("teardown");
    assert!(!owes_it, "the foreground open published the owed eviction");
    assert!(
        witnessed,
        "and the relay's OK for that same commit crossed the device's endpoint"
    );
    assert!(
        still_one,
        "the redemption re-sent the one commit, not a new one"
    );
}

// ---------------------------------------------------------------------------
// NIP-77 (R4): the session's frames, and a relay that does not speak it
// ---------------------------------------------------------------------------

/// One dry-run, download-only NIP-77 session over `plane`, with an empty local
/// set, as Haven's pass opens it: the relay's ids, or the pool's failure text.
async fn neg_session(client: &Client, plane: &SimRelay) -> Result<usize, String> {
    let url = RelayUrl::parse(plane.url()).expect("the plane's address parses");
    let options = nostr_sdk::prelude::SyncOptions::new()
        .initial_timeout(Duration::from_millis(500))
        .direction(nostr_sdk::prelude::SyncDirection::Down)
        .dry_run();
    let session = client
        .relay(&url)
        .await
        .expect("the pool reads")
        .expect("the client holds the plane")
        .sync(Filter::new().kind(Kind::TextNote))
        .items(std::iter::empty())
        .opts(options)
        .with_outcomes()
        .await
        .expect("the pool runs the session");
    match session.error {
        Some(failure) => Err(failure.to_string()),
        None => Ok(session.summary.remote.len()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_negentropy_session_crosses_the_proxy_and_is_ledgered() {
    let plane = plane().await;
    let client = connected_client(&plane).await;
    let stored = an_event("held for a session");
    publish(&client, &plane, &stored).await;
    assert!(stored_within(&plane, &stored.id, WIRE_BOUND).await);

    assert_eq!(
        neg_session(&client, &plane).await,
        Ok(1),
        "the relay behind the plane answers the session with what it holds"
    );
    let ledger = plane.ledger().clone();
    assert!(
        ledger.neg_total(NegFrame::Open) == 1,
        "the opening is passed on and counted"
    );
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.neg_total(NegFrame::RelayMessage)).await >= 1,
        "the relay's answer is counted where it was written"
    );
    assert!(
        reaching(WIRE_BOUND, 1, || ledger.neg_total(NegFrame::Close)).await == 1,
        "the client's close of the session it finished is counted"
    );
    assert!(
        ledger.neg_total(NegFrame::Refused) == 0,
        "a plane without the fault refuses nothing"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_refusing_negentropy_forwards_nothing_and_answers_unknown_cmd() {
    let mut plane = plane().await;
    plane
        .apply(Fault::RefusesNegentropy)
        .await
        .expect("the fault applies");
    let client = connected_client(&plane).await;

    assert_eq!(
        neg_session(&client, &plane).await,
        Err("negentropy not supported".to_string()),
        "the pool reads the plane's answer as a relay without NIP-77"
    );
    let ledger = plane.ledger().clone();
    assert!(
        ledger.neg_total(NegFrame::Refused) == 1,
        "the refusal is ledgered"
    );
    assert!(
        ledger.neg_total(NegFrame::Open) == 0 && ledger.neg_total(NegFrame::RelayMessage) == 0,
        "nothing of the session reached the relay"
    );
    assert!(
        ledger.notices() == vec![NEG_REFUSAL.to_string()],
        "the answer is strfry's text with NIP-77 off"
    );

    plane.apply(Fault::Heal).await.expect("the heal applies");
    assert!(
        neg_session(&client, &plane).await.is_ok(),
        "a healed plane passes the session on"
    );
    assert!(
        ledger.neg_total(NegFrame::Open) == 1,
        "the healed opening is counted"
    );
}

/// `AuthGatedReads` answers as strfry's default `restrictedReadKinds` answers a
/// reader that has not authenticated, as the product's anonymous read has not:
/// a gift wrap is taken, a read of gift wraps alone is refused with strfry's
/// own words and typed `refused` by the product's anonymous read, and a read
/// that also names another kind is served with the gift wrap withheld.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gated_plane_takes_a_gift_wrap_and_serves_it_to_no_unauthenticated_reader() {
    install_process_globals().expect("the ws:// loopback opt-in");
    let mut plane = plane().await;
    plane
        .apply(Fault::AuthGatedReads)
        .await
        .expect("the fault applies");
    let client = connected_client(&plane).await;
    let wrap = EventBuilder::new(Kind::GiftWrap, "c2VhbGVk")
        .tag(Tag::public_key(Keys::generate().public_key()))
        .finalize(&Keys::generate())
        .expect("a gift wrap signs");
    let note = an_event("beside the gift wrap");
    for event in [&wrap, &note] {
        publish(&client, &plane, event).await;
        assert!(
            acked_within(&plane, &event.id, WIRE_BOUND).await,
            "a gated plane takes every write"
        );
    }

    let reader = haven_core::relay::RelayManager::new();
    let url = vec![plane.url().to_owned()];
    let gated = reader
        .fetch_events_per_relay(Filter::new().kind(Kind::GiftWrap), &url)
        .await
        .expect("the read runs");
    let ledger = plane.ledger().clone();
    assert!(
        gated.len() == 1 && gated[0].refused && !gated[0].drained && gated[0].events.is_empty(),
        "a read of gift wraps alone is typed refused, and serves nothing"
    );
    assert!(
        ledger.gated_refusals(None) == 1,
        "the gate's firing is ledgered against the endpoint it answered on"
    );
    assert!(
        ledger.closed_messages().contains(
            &"ERROR: auth-required: requested filter requires authentication".to_string()
        ),
        "the refusal is strfry's text"
    );

    let mixed = reader
        .fetch_events_per_relay(Filter::new().kinds([Kind::GiftWrap, Kind::TextNote]), &url)
        .await
        .expect("the read runs");
    reader.shutdown().await;
    assert!(
        mixed.len() == 1 && !mixed[0].refused && mixed[0].drained,
        "a read naming another kind is served to its end"
    );
    let served: Vec<EventId> = mixed[0].events.iter().map(|event| event.id).collect();
    assert!(
        served == vec![note.id],
        "the note is served and the gift wrap withheld"
    );
    assert!(
        ledger.gated_refusals(None) == 1,
        "only the read of gift wraps alone was refused"
    );
}
