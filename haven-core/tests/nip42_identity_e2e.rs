//! The identity's NIP-42 connections (`relay::identity` and the live plane's
//! inbox socket), behind a frame recorder.
//!
//! What is promised: an identity connection answers a relay's challenge, and
//! no second one, with exactly the answer NIP-42 asks for, and is then served
//! what the relay gates, while the anonymous client on the same relay is not;
//! it reads and nothing else, so nothing Haven publishes is ever sent on a
//! connection that answered a challenge (owner-directed 2026-12-19); and it
//! closes its socket whether its call finishes or is dropped mid-wait.

mod helpers;

use std::collections::BTreeSet;
use std::sync::Arc;

use futures::StreamExt as _;
use haven_core::circle::MemberKeyPackage;
use haven_core::relay::dial_witness::DialWatch;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::identity::{with_identity_relay, NotDialled};
use haven_core::relay::live_sync::{CircleSpec, LiveSyncCore};
use haven_core::relay::recording_front::{Gate, RecordedFrame, RecordingFront};
use haven_core::relay::scripted_relay::{Frame, ScriptedRelay};
use haven_core::relay::RelayManager;
use helpers::drive::{ngid, sealed_by};
use helpers::signals::within;
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log_here, create_key_package_event,
    haven_core_lines, invitable, nip42_signer_of, setup_circle, CircleMember,
};
use nostr::prelude::{
    ClientMessage, Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, PublicKey,
    RelayUrl, SubscriptionId, Tag, Timestamp,
};
use nostr_sdk::prelude::{RelayNotification, RelayStatus};

fn url(raw: &str) -> RelayUrl {
    RelayUrl::parse(raw).expect("a relay url")
}

/// Each recorded frame, parsed, with its connection.
fn frames(front: &RecordingFront) -> Vec<(usize, serde_json::Value)> {
    front
        .frames()
        .into_iter()
        .map(|frame| {
            assert!(!frame.binary, "a binary frame was sent");
            let parsed = serde_json::from_str(&frame.text).expect("a client frame is JSON");
            (frame.conn, parsed)
        })
        .collect()
}

/// The connections that carried a frame with `verb`.
fn carried(front: &RecordingFront, verb: &str) -> BTreeSet<usize> {
    frames(front)
        .into_iter()
        .filter(|(_, frame)| frame[0] == verb)
        .map(|(conn, _)| conn)
        .collect()
}

fn auths(recorded: &[RecordedFrame]) -> usize {
    recorded
        .iter()
        .filter(|frame| frame.text.starts_with(r#"["AUTH""#))
        .count()
}

/// The one `AUTH` on `conn`, checked against NIP-42: kind 22242, no content,
/// the `challenge` tag then the `relay` tag naming the address dialled, signed
/// by `identity` just now. Returns the challenge it answered.
fn the_one_answer(front: &RecordingFront, conn: usize, identity: PublicKey) -> String {
    let answers: Vec<Event> = frames(front)
        .into_iter()
        .filter(|(on, frame)| *on == conn && frame[0] == "AUTH")
        .map(|(_, frame)| Event::from_json(frame[1].to_string()).expect("an AUTH event"))
        .collect();
    assert_eq!(answers.len(), 1, "one challenge, one answer");
    let answer = &answers[0];
    assert!(
        answer.verify().is_ok(),
        "the answer's id or signature is wrong"
    );
    assert_eq!(answer.kind, Kind::Authentication);
    assert!(answer.content.is_empty());
    assert!(
        answer.pubkey == identity,
        "the answer is not the identity's"
    );
    let tags: Vec<Vec<String>> = answer.tags.iter().map(|tag| tag.clone().to_vec()).collect();
    assert_eq!(
        tags.len(),
        2,
        "the answer carries a tag besides challenge and relay"
    );
    assert_eq!(tags[0][0], "challenge");
    assert!(
        tags[1] == ["relay".to_owned(), url(front.url()).to_string()],
        "the relay tag is not the address dialled"
    );
    let now = Timestamp::now().as_secs();
    let skew = answer.created_at.as_secs().abs_diff(now);
    assert!(skew <= 60, "the answer is dated {skew}s away from now");
    tags[0][1].clone()
}

/// A gift wrap to `to`, opaque to everything here.
fn wrap_to(to: &Keys) -> Event {
    EventBuilder::new(Kind::GiftWrap, "sealed")
        .tag(Tag::public_key(to.public_key()))
        .finalize(&Keys::generate())
        .expect("a wrap signs")
}

/// A relay that holds a kind 1059 for the identity and serves it only to that
/// identity, once it has authenticated: Haven's own inbox reads, which the
/// anonymous client cannot make.
#[tokio::test(flavor = "current_thread")]
async fn an_identity_read_is_served_the_gift_wrap_an_anonymous_read_is_refused() {
    let me = Keys::generate();
    let (signer, _dir) = nip42_signer_of(&me);
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    let wrap = wrap_to(&me);
    let manager = RelayManager::new();
    store(relay.url(), &wrap).await;
    let front = RecordingFront::start_gating(relay.url());
    let inbox = [front.url().to_owned()];

    let mut served = Vec::new();
    let mut anonymous = Vec::new();
    let lines = capture_haven_log_here(async {
        served = RelayManager::read_own_inbox_per_relay(&signer, None, 10, &inbox).await;
        within("the read's socket's end", front.wait_closed(1)).await;
        let filter = Filter::new().kind(Kind::GiftWrap).pubkey(me.public_key());
        anonymous = manager
            .fetch_events_per_relay(filter, &inbox)
            .await
            .expect("the per-relay fetch never fails as a whole");
        manager.shutdown().await;
    })
    .await;

    assert!(
        served.len() == 1 && served[0].drained && served[0].events == [wrap],
        "the identity read was not served the wrap"
    );
    assert!(
        anonymous.len() == 1 && anonymous[0].events.is_empty() && !anonymous[0].drained,
        "the anonymous client was served, or took the refusal for a whole answer"
    );
    let challenge = the_one_answer(&front, 0, me.public_key());
    assert_eq!(carried(&front, "AUTH"), [0].into(), "an anonymous answer");
    assert!(carried(&front, "EVENT").is_empty());

    let lines = haven_core_lines(&lines);
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(
        &lines,
        &[
            &challenge,
            front.url(),
            relay.url(),
            &me.public_key().to_hex(),
        ],
    );
}

/// Stores `event` on the relay at `url`, as a peer of this device would.
async fn store(url: &str, event: &Event) {
    let client = nostr_sdk::prelude::Client::default();
    client.add_relay(url).await.expect("a relay url");
    client.connect().await;
    let sent = client.send_event(event).await.expect("the relay answers");
    assert_eq!(sent.success.len(), 1, "the relay did not take the event");
    client.shutdown().await;
}

/// One relay in every role it can have for a device — the circle's, an
/// invitee's inbox, the device's own inbox and `KeyPackage` relay — that
/// challenges every connection the moment it opens. The device answers on the
/// connections that read its own inbox, live and by a poll, and sends a
/// location, a commit, a Welcome and a `KeyPackage`: none on one of those.
#[tokio::test(flavor = "multi_thread")]
async fn no_connection_that_answered_a_challenge_ever_carried_an_event() {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    let front = RecordingFront::start_gating_with(
        relay.url(),
        Gate {
            challenge_on_connect: true,
            ..Gate::default()
        },
    );
    let here = [front.url().to_owned()];
    let fx = setup_circle(2, &[front.url()]).await;
    let device = fx.admin();
    let core = LiveSyncCore::new_local(Arc::clone(&device.circle));
    let circle = CircleSpec {
        group_id_hex: hex::encode(ngid(device, &fx.group)),
        relays: here.to_vec(),
    };
    core.start(&[circle], &here).await.expect("starts");
    within(
        "the inbox socket's answer",
        front.wait_for(|f| auths(f) == 1),
    )
    .await;

    let _ = sealed_by(device, &fx.group, 7.0).await;
    let carol = CircleMember::new();
    let invited = MemberKeyPackage {
        inbox_relays: here.to_vec(),
        ..invitable(&carol).await
    };
    let made = device
        .circle
        .add_members_driven(&fx.group, &[invited])
        .await
        .expect("the invite is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed);
    assert_eq!(made.welcomes_sent, 1);
    let package = create_key_package_event(device.host(), &device.keys, &here).await;
    let manager = RelayManager::new();
    manager
        .publish_event(&package, &here)
        .await
        .expect("the relay takes the key package");
    let signer = device.circle.nip42_signer();
    let read = RelayManager::read_own_inbox_per_relay(&signer, None, 10, &here).await;
    assert!(read[0].drained && !read[0].refused, "the poll was refused");
    let _ = sealed_by(device, &fx.group, 8.0).await;
    let _ = core.stop().await;
    manager.shutdown().await;

    let sent: Vec<u16> = relay
        .published()
        .iter()
        .map(|event| event.kind.as_u16())
        .collect();
    for kind in [445, 1059, 30443] {
        assert!(sent.contains(&kind), "premise: no kind {kind} was sent");
    }
    let (answered, sending) = (carried(&front, "AUTH"), carried(&front, "EVENT"));
    assert_eq!(answered.len(), 2, "the live inbox and the poll, each once");
    assert!(
        answered.is_disjoint(&sending),
        "an event was sent on a connection that authenticated"
    );
    let verbs: BTreeSet<String> = frames(&front)
        .into_iter()
        .filter(|(conn, _)| answered.contains(conn))
        .map(|(_, frame)| frame[0].as_str().expect("a verb").to_owned())
        .collect();
    assert!(
        verbs
            .iter()
            .all(|verb| ["AUTH", "REQ", "CLOSE"].contains(&verb.as_str())),
        "an authenticated connection carried something besides its reads"
    );
    assert!(
        frames(&front)
            .iter()
            .filter(|(conn, _)| answered.contains(conn))
            .all(|(_, frame)| !frame.to_string().contains(r##""#h""##)),
        "a circle was asked for on a connection that authenticated"
    );
}

/// The challenge and the refusal a gated relay answers every `REQ` with.
fn challenged() -> Vec<Frame> {
    vec![
        Frame::Text(serde_json::json!(["AUTH", "scripted-challenge-0b7e"]).to_string()),
        Frame::Closed("auth-required: sign in".to_owned()),
    ]
}

/// The call dropped while it waits on the relay's verdict on its answer — a
/// wake's budget ending mid-read — still closes the authenticated socket, and
/// nothing dials or answers again. Haven adds nothing for this: the pool's
/// last handle shuts it down when dropped, and this is what goes red the day
/// an SDK bump stops doing so. A connection nothing shut down is closed by the
/// pool too, once idle, so its status is what tells the two apart.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_dropped_mid_wait_still_closes_its_identity_socket() {
    let (signer, _dir) = nip42_signer_of(&Keys::generate());
    let relay = ScriptedRelay::start();
    relay.answer(|_| true, challenged());
    let front = RecordingFront::start(relay.url());
    let target = url(front.url());
    let (hand_out, handed) = tokio::sync::oneshot::channel();

    let read = with_identity_relay(signer, &target, |conn| async move {
        let asked = ClientMessage::req(SubscriptionId::new("read"), vec![Filter::new()]);
        conn.relay.send_msg(asked).await.expect("the REQ is sent");
        assert!(hand_out.send(conn.relay.clone()).is_ok());
        std::future::pending::<()>().await;
    });
    tokio::select! {
        _ = read => panic!("the read ended before the relay judged its answer"),
        () = within("the answer", front.wait_for(|frames| auths(frames) == 1)) => {}
    }

    let held = handed.await.expect("the connection was made");
    assert!(
        held.status() == RelayStatus::Shutdown,
        "the dropped read left its identity connection open"
    );
    within("the dropped read's socket's end", front.wait_closed(1)).await;
    assert_eq!(front.connections(), 1, "the identity client dialled again");
    assert_eq!(auths(&front.frames()), 1, "the identity answered again");
}

/// A connection answers one challenge, whatever the relay sends after it: a
/// relay that challenges at every REQ and accepts every answer is answered
/// once, and its second challenge fails inside the pool — so the pool, which
/// resends a refused REQ after every `Authenticated`, can never resend twice.
#[tokio::test(flavor = "multi_thread")]
async fn an_identity_connection_answers_one_challenge() {
    let me = Keys::generate();
    let (signer, _dir) = nip42_signer_of(&me);
    let relay = ScriptedRelay::start();
    relay.accept_auth();
    relay.answer(|_| true, challenged());
    let front = RecordingFront::start(relay.url());

    let target = url(front.url());
    let verdicts = with_identity_relay(signer, &target, |mut conn| async move {
        let mut verdicts = Vec::new();
        for id in ["first", "second"] {
            let asked = ClientMessage::req(SubscriptionId::new(id), vec![Filter::new()]);
            conn.relay
                .send_msg(asked)
                .await
                .expect("the REQ is handed to the socket");
            let verdict = loop {
                match conn.notifications.next().await {
                    Some(Ok(RelayNotification::Authenticated)) => break true,
                    Some(Ok(RelayNotification::AuthenticationFailed)) => break false,
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => panic!("the relay's notifications ended"),
                }
            };
            verdicts.push(verdict);
        }
        verdicts
    });
    let verdicts = within("a verdict on each challenge", verdicts)
        .await
        .expect("the relay is dialled");

    assert_eq!(verdicts, [true, false], "the second challenge was answered");
    within("the identity socket's end", front.wait_closed(1)).await;
    the_one_answer(&front, 0, me.public_key());
}

/// A relay Haven does not dial is not dialled, where a failed dial would give
/// the same answer: no connection to it is even attempted.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_haven_does_not_dial_is_sent_nothing() {
    let (signer, _dir) = nip42_signer_of(&Keys::generate());
    let relay = ScriptedRelay::start();
    let Ok(watch) = DialWatch::arm() else {
        panic!("another test of this binary watches the dials")
    };

    let plaintext = url("ws://relay.example.com");
    let asked = with_identity_relay(Arc::clone(&signer), &plaintext, |_| async {
        panic!("a relay Haven does not dial was connected")
    })
    .await;
    assert_eq!(asked, Err::<(), _>(NotDialled));
    let dialled = with_identity_relay(signer, &url(relay.url()), |_| async {}).await;
    assert_eq!(dialled, Ok(()));

    let dials: Vec<RelayUrl> = watch.dials().iter().map(|dial| url(dial)).collect();
    assert!(dials.contains(&url(relay.url())), "premise: dials are seen");
    assert!(!dials.contains(&plaintext), "it was dialled");
}
