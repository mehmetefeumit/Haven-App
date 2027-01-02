//! What a live REQ holds of its stored replay, and when it hands it in.
//!
//! The live plane holds what a relay sends ahead of its `EOSE`, orders it, and
//! while it does the circle seals no location (Security Rules 10, 12): for a
//! REQ issued while the session is live as for one its open issued. When the
//! plane closes the REQ, or none of its relays is left to answer it, no answer
//! of a relay's ends the hold: the plane itself does.

mod helpers;

use std::future::Future;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::Duration;

use haven_core::circle::CircleConfig;
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{DriveMode, LocationSeal, SendHeld};
use haven_core::relay::live_sync::{group_cursor_stream, CircleSpec, LiveSyncCore, LiveSyncEvent};
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use helpers::drive::{
    epoch, group_messages, is_at, make_a_departure_due, ngid, roster, sealed_by, settle, takes_in,
};
use helpers::{found_circle, invitable, joins, setup_circle, setup_circle_of, CircleMember};
use nostr::prelude::{Event, Filter, Kind, RelayUrl};
use tokio::sync::broadcast::Receiver;

fn group_req(filter: &Filter) -> bool {
    filter
        .kinds
        .as_ref()
        .is_some_and(|kinds| kinds.contains(&Kind::MlsGroupMessage))
}

/// Holds tokio's clock still until dropped, so that no wait of the session's
/// ends however slow the machine is: a paused clock does not advance while a
/// blocking task is outstanding. What the test waits for is signalled, never
/// timed.
struct StillClock {
    running: std::sync::mpsc::Sender<()>,
}

impl StillClock {
    fn hold() -> Self {
        let (running, ended) = std::sync::mpsc::channel();
        tokio::task::spawn_blocking(move || ended.recv());
        tokio::time::pause();
        Self { running }
    }

    /// Lets the clock run on, for a worker that waits out MDK's convergence
    /// window behind a commit.
    fn run_on(self) {
        tokio::time::resume();
        drop(self.running);
    }
}

/// What `wait` ends with, or a failure when a minute of the machine's clock,
/// which no passing run nears, ends first: a tokio timeout never ends on a
/// clock held still.
async fn reached<T>(what: &str, wait: impl Future<Output = T>) -> T {
    let (gave_up, given_up) = tokio::sync::oneshot::channel();
    let (_waiting, waited) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if waited.recv_timeout(Duration::from_mins(1)) == Err(RecvTimeoutError::Timeout) {
            let _ = gave_up.send(());
        }
    });
    tokio::select! {
        biased;
        ended = wait => ended,
        _ = given_up => panic!("{what} never came"),
    }
}

/// The circle as its relays name it, asked for on `relays`.
fn spec(member: &CircleMember, group: &GroupId, relays: &[&str]) -> CircleSpec {
    CircleSpec {
        group_id_hex: hex::encode(ngid(member, group)),
        relays: relays.iter().map(ToString::to_string).collect(),
    }
}

/// Waits until `core` has read `count` group events.
async fn taken_in(core: &LiveSyncCore, count: usize) {
    reached("the relay's stored events", async {
        while core.group_events_taken_in_for_test().len() < count {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// Whether input `member` has not taken in holds `group`'s sends.
fn holds_unread_input(member: &CircleMember, group: &GroupId) -> bool {
    member
        .circle
        .receive_state()
        .holds_unread_input(member.host(), group)
}

/// `group`'s cursor, and from when `relay` owes it its history.
fn position(member: &CircleMember, group: &GroupId, relay: &str) -> (Option<i64>, Option<i64>) {
    let hex = hex::encode(ngid(member, group));
    (
        member
            .circle
            .read_sync_cursor(&group_cursor_stream(&hex))
            .expect("the cursor is read"),
        member.circle.relay_floor_for_test(&hex, relay),
    )
}

/// Which of `latitudes` `bus` has carried, in the order it did.
fn handed_on(bus: &mut Receiver<LiveSyncEvent>, latitudes: &[f64]) -> Vec<f64> {
    let mut handed = Vec::new();
    while let Ok(event) = bus.try_recv() {
        if let LiveSyncEvent::Location { content, .. } = event {
            handed.extend(latitudes.iter().filter(|at| is_at(&content, **at)));
        }
    }
    handed
}

/// Bob's leave, and the commit by which Alice evicts him, made and applied on
/// her side: what `relay`, one of the circle's, stores.
async fn departure(
    alice: &CircleMember,
    bob: &CircleMember,
    group: &GroupId,
    relay: &ScriptedRelay,
) -> (Event, Event) {
    let leave = bob
        .circle
        .propose_leave(group)
        .await
        .expect("the member proposes its leave")
        .expect("a first leave in this epoch proposes");
    make_a_departure_due(alice, group, &leave).await;
    let (before, sent) = (epoch(alice, group), group_messages(relay).len());
    let drive = alice.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the drive was refused");
    let eviction = group_messages(relay)
        .get(sent)
        .cloned()
        .expect("premise: the eviction is sent");
    assert_eq!(epoch(alice, group), before + 1, "premise: it is applied");
    (leave, eviction)
}

/// `member`'s advance ends with it where `alice` is, the member who left off
/// its roster: the eviction was taken in behind the leave it commits. One
/// taken in first is dropped for good.
async fn assert_follows_the_eviction(
    member: &CircleMember,
    alice: &CircleMember,
    bob: &CircleMember,
    group: &GroupId,
) {
    let _ = settle(member, group).await;
    assert_eq!(
        epoch(member, group),
        epoch(alice, group),
        "the eviction was not applied"
    );
    assert!(
        !roster(member, group).contains(&bob.pubkey_hex()),
        "the member who left is still on the roster"
    );
}

/// What holds the location `member` asks to send now, or `None` when it was
/// sealed.
async fn seal_held(member: &CircleMember, group: &GroupId) -> Option<SendHeld> {
    let location = LocationMessage::new(51.5, -0.12);
    let sealed = reached(
        "an answer to the send",
        member
            .circle
            .seal_location_driven(group, &location, DriveMode::Full, 0),
    )
    .await
    .expect("the send runs");
    match sealed.seal {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

/// The day of the relay a circle left ends while that relay is mid-replay:
/// the follow closes the REQ it is asked on and gives the circle one on its
/// own relay alone. What the closed REQ held is taken in, oldest first, and
/// the circle seals at once. Nothing else could have taken it in: the relay
/// sent no `EOSE`, nothing paused, two events are no cap, and the wait that
/// releases a silent relay does not run on a clock held still.
#[tokio::test]
async fn a_req_the_plane_closes_hands_in_the_stored_replay_it_held() {
    const LATITUDES: [f64; 2] = [11.0, 12.0];
    let (own, left) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = setup_circle(2, &[left.url()]).await;
    let (alice, bob) = (&fx.members[0], &fx.members[1]);
    let moved = alice
        .circle
        .update_relays_for_test(&fx.group, &[own.url().to_owned()])
        .await
        .expect("the admin moves the circle");
    takes_in(bob, &fx.group, &[moved]).await;
    let mut stored = Vec::new();
    for latitude in LATITUDES {
        stored.push((sealed_by(bob, &fx.group, latitude).await, latitude));
    }
    stored.sort_by_key(|(event, _)| (event.created_at, event.id));
    let (serve, serves) = tokio::sync::watch::channel(false);
    let (_never, stalls) = tokio::sync::watch::channel(false);
    left.answer(
        group_req,
        vec![
            Frame::Hold(serves),
            Frame::Event(stored[1].0.clone()),
            Frame::Event(stored[0].0.clone()),
            Frame::Hold(stalls.clone()),
        ],
    );

    let _still = StillClock::hold();
    let core = LiveSyncCore::new_local(Arc::clone(&alice.circle));
    core.start(
        &[CircleSpec {
            group_id_hex: hex::encode(ngid(alice, &fx.group)),
            relays: vec![own.url().to_owned(), left.url().to_owned()],
        }],
        &[],
    )
    .await
    .expect("the engine starts");
    let own_url = RelayUrl::parse(own.url()).expect("a relay url");
    reached(
        "the end of the circle's own relay's stored events",
        core.settles_until_for_test(|| core.endpoint_settled_for_test(&own_url)),
    )
    .await;
    // The REQ that follows the close is never answered: the cursor and the
    // floors read below are the close's own work.
    own.answer(group_req, vec![Frame::Hold(stalls)]);
    serve.send_replace(true);
    taken_in(&core, 2).await;
    assert_eq!(
        seal_held(alice, &fx.group).await,
        Some(SendHeld::StoredInput),
        "premise: the REQ holds what the slow relay stored"
    );
    let stood = position(alice, &fx.group, left.url());

    alice
        .circle
        .date_prior_routing_for_test(&fx.group, haven_core::util::unix_now_secs() - 86_401);
    let mut bus = core.bus().subscribe();
    assert_eq!(
        core.follow_routing().await.expect("followed"),
        1,
        "premise: the follow moved the circle's REQ"
    );

    assert!(
        !holds_unread_input(alice, &fx.group),
        "the circle's sends wait on a REQ the plane closed"
    );
    assert_eq!(
        position(alice, &fx.group, left.url()),
        stood,
        "closing a REQ moved the circle's cursor, or what the relay owes it"
    );
    assert_eq!(
        handed_on(&mut bus, &LATITUDES),
        [stored[0].1, stored[1].1],
        "the closed REQ's stored replay was not taken in, in order"
    );
    assert_eq!(
        seal_held(alice, &fx.group).await,
        None,
        "a location was held after the REQ that held the circle was closed"
    );
    let _ = core.stop().await;
}

/// A session already live when Carol joins the circle, its REQ issued then.
/// The circle's relay stores a leave and its eviction and serves the newest
/// first, then ends its stored events once `ends` reads `true`.
struct JoinedWhileLive {
    still: StillClock,
    relay: RelayUrl,
    _relay: ScriptedRelay,
    core: LiveSyncCore,
    alice: CircleMember,
    bob: CircleMember,
    carol: CircleMember,
    group: GroupId,
    ends: tokio::sync::watch::Sender<bool>,
}

async fn joined_while_live() -> JoinedWhileLive {
    let relay = ScriptedRelay::start();
    let (alice, bob, carol) = (
        CircleMember::new(),
        CircleMember::new(),
        CircleMember::running(),
    );
    let invited = vec![invitable(&bob).await, invitable(&carol).await];
    let created = alice
        .circle
        .create_circle(
            &alice.keys,
            invited,
            &CircleConfig::new("Fixture").with_relays([relay.url().to_owned()]),
        )
        .await
        .expect("the circle is created");
    let group = created.circle.mls_group_id;
    let welcome_of = |member: &CircleMember| {
        created
            .welcome_events
            .iter()
            .find(|welcome| welcome.recipient_pubkey == member.pubkey_hex())
            .expect("a welcome for each member")
            .event
            .clone()
    };
    joins(&bob, &welcome_of(&bob)).await;
    let (leave, eviction) = departure(&alice, &bob, &group, &relay).await;
    let (ends, ended) = tokio::sync::watch::channel(false);
    relay.answer(
        group_req,
        vec![
            Frame::Event(eviction),
            Frame::Event(leave),
            Frame::Hold(ended),
            Frame::Eose,
        ],
    );

    let still = StillClock::hold();
    let core = LiveSyncCore::new_local(Arc::clone(&carol.circle));
    core.start(&[], &[]).await.expect("the engine starts");
    joins(&carol, &welcome_of(&carol)).await;
    core.subscribe_circle(&spec(&carol, &group, &[relay.url()]))
        .await
        .expect("the circle is subscribed");
    JoinedWhileLive {
        still,
        relay: RelayUrl::parse(relay.url()).expect("a relay url"),
        _relay: relay,
        core,
        alice,
        bob,
        carol,
        group,
        ends,
    }
}

/// A REQ issued while the session is live hands its stored replay in ordered:
/// the leave goes in ahead of the eviction that commits it, though the relay
/// served the eviction first, and the member ends where the committer is.
#[tokio::test]
async fn a_circle_subscribed_while_live_takes_a_leave_in_ahead_of_its_eviction() {
    let live = joined_while_live().await;
    let (core, carol) = (&live.core, &live.carol);
    live.still.run_on();
    live.ends.send_replace(true);
    reached(
        "the end of the relay's stored events",
        core.settles_until_for_test(|| core.endpoint_settled_for_test(&live.relay)),
    )
    .await;
    assert_follows_the_eviction(carol, &live.alice, &live.bob, &live.group).await;
    let _ = core.stop().await;
}

/// While a REQ issued in a live session holds its stored replay, the circle
/// seals no location: the member who left would read it. Once what it held is
/// taken in and applied, one is sealed.
#[tokio::test]
async fn a_circle_subscribed_while_live_seals_nothing_until_its_stored_replay_is_in() {
    let live = joined_while_live().await;
    let (core, carol) = (&live.core, &live.carol);
    taken_in(core, 1).await;
    assert!(
        holds_unread_input(carol, &live.group),
        "the REQ's stored replay does not hold the circle's sends"
    );
    assert_eq!(
        seal_held(carol, &live.group).await,
        Some(SendHeld::StoredInput),
        "a location was sealed while the REQ's stored replay was unread"
    );
    live.still.run_on();
    live.ends.send_replace(true);
    reached(
        "the end of the hold on the circle's sends",
        core.settles_until_for_test(|| !holds_unread_input(carol, &live.group)),
    )
    .await;
    let _ = settle(carol, &live.group).await;
    assert_eq!(seal_held(carol, &live.group).await, None);
    let _ = core.stop().await;
}

/// A circle moved to other relays while one it is leaving is mid-replay: what
/// the old REQ held is taken in at the close, and the new REQ holds what its
/// relay stored, orders it, and holds the circle's sends from the first of it
/// until it is in.
#[tokio::test]
async fn a_moved_circles_new_req_holds_and_orders_its_stored_replay() {
    let (own, left) = (ScriptedRelay::start(), ScriptedRelay::start());
    let members = vec![
        CircleMember::new(),
        CircleMember::new(),
        CircleMember::running(),
    ];
    let fx = setup_circle_of(members, &[left.url()]).await;
    let [alice, bob, carol] = fx.members.as_slice() else {
        panic!("three members");
    };
    let moved = alice
        .circle
        .update_relays_for_test(&fx.group, &[own.url().to_owned()])
        .await
        .expect("the admin moves the circle");
    for member in [bob, carol] {
        takes_in(member, &fx.group, std::slice::from_ref(&moved)).await;
    }
    let held_by_the_old = sealed_by(alice, &fx.group, 11.0).await;
    let (leave, eviction) = departure(alice, bob, &fx.group, &own).await;
    let (serve, serves) = tokio::sync::watch::channel(false);
    let (_never, stalls) = tokio::sync::watch::channel(false);
    left.answer(
        group_req,
        vec![
            Frame::Hold(serves),
            Frame::Event(held_by_the_old),
            Frame::Hold(stalls),
        ],
    );

    let still = StillClock::hold();
    let core = LiveSyncCore::new_local(Arc::clone(&carol.circle));
    core.start(&[spec(carol, &fx.group, &[own.url(), left.url()])], &[])
        .await
        .expect("the engine starts");
    let own_url = RelayUrl::parse(own.url()).expect("a relay url");
    reached(
        "the end of the circle's own relay's stored events",
        core.settles_until_for_test(|| core.endpoint_settled_for_test(&own_url)),
    )
    .await;
    serve.send_replace(true);
    taken_in(&core, 1).await;
    assert_eq!(
        seal_held(carol, &fx.group).await,
        Some(SendHeld::StoredInput),
        "premise: the old REQ holds what the relay being left stored"
    );
    let (ends, ended) = tokio::sync::watch::channel(false);
    own.answer(
        group_req,
        vec![
            Frame::Event(eviction),
            Frame::Event(leave),
            Frame::Hold(ended),
            Frame::Eose,
        ],
    );

    carol
        .circle
        .date_prior_routing_for_test(&fx.group, haven_core::util::unix_now_secs() - 86_401);
    assert_eq!(
        core.follow_routing().await.expect("followed"),
        1,
        "premise: the follow moved the circle's REQ"
    );
    taken_in(&core, 2).await;
    assert!(
        holds_unread_input(carol, &fx.group),
        "the new REQ's stored replay does not hold the circle's sends"
    );
    assert_eq!(
        seal_held(carol, &fx.group).await,
        Some(SendHeld::StoredInput),
        "a location was sealed while the new REQ's stored replay was unread"
    );
    still.run_on();
    ends.send_replace(true);
    reached(
        "the end of the hold on the circle's sends",
        core.settles_until_for_test(|| !holds_unread_input(carol, &fx.group)),
    )
    .await;
    assert_follows_the_eviction(carol, alice, bob, &fx.group).await;
    assert_eq!(seal_held(carol, &fx.group).await, None);
    let _ = core.stop().await;
}

/// A REQ re-issued while none of its relays is connected is one no relay can
/// answer: what it held is taken in, oldest first, and the circle seals, with
/// no pause. No end of stored events came, so the cursor stands and the relay
/// still owes the circle its history.
#[tokio::test]
async fn a_req_no_relay_is_left_to_answer_hands_in_what_it_held() {
    const LATITUDES: [f64; 2] = [11.0, 12.0];
    let relay = ScriptedRelay::start();
    let front = RecordingFront::start(relay.url());
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    let group = found_circle(&alice, &[&bob], &[front.url()]).await;
    let other = found_circle(&alice, &[&bob], &[front.url()]).await;
    let mut stored = Vec::new();
    for latitude in LATITUDES {
        stored.push((sealed_by(&bob, &group, latitude).await, latitude));
    }
    stored.sort_by_key(|(event, _)| (event.created_at, event.id));
    let (_never, stalls) = tokio::sync::watch::channel(false);
    relay.answer(
        group_req,
        vec![
            Frame::Event(stored[1].0.clone()),
            Frame::Event(stored[0].0.clone()),
            Frame::Hold(stalls),
        ],
    );

    let _still = StillClock::hold();
    let core = LiveSyncCore::new_local(Arc::clone(&alice.circle));
    let specs = [&group, &other].map(|group| spec(&alice, group, &[front.url()]));
    core.start(&specs, &[]).await.expect("the engine starts");
    taken_in(&core, 2).await;
    assert_eq!(
        seal_held(&alice, &group).await,
        Some(SendHeld::StoredInput),
        "premise: the REQ holds what the relay stored"
    );
    front.sever();
    reached("the end of the relay's connection", async {
        while core.relay_health().await.connected > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let (cursor, _) = position(&alice, &group, front.url());

    let mut bus = core.bus().subscribe();
    core.unsubscribe_circle(&specs[1].group_id_hex)
        .await
        .expect("the REQ is issued again for the circle that stays");

    assert!(
        !holds_unread_input(&alice, &group),
        "the circle's sends wait on a REQ no relay is left to answer"
    );
    assert_eq!(
        handed_on(&mut bus, &LATITUDES),
        [stored[0].1, stored[1].1],
        "what the REQ held was not taken in, in order"
    );
    let (after, owed) = position(&alice, &group, front.url());
    assert_eq!(
        after, cursor,
        "the cursor moved with no end of stored events"
    );
    assert!(
        owed.is_some(),
        "a relay that answered nothing owes the circle nothing"
    );
    assert_eq!(seal_held(&alice, &group).await, None);
    let _ = core.stop().await;
}
