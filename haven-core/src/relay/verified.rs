//! The one place a relay client is built, and the check every relay event
//! passes before anything acts on it.
//!
//! [`VerifiedEvents`] runs in the pool's admission hook
//! (`nostr-sdk 0.45.6 relay/inner.rs:1646-1653`): after the pool's size
//! limits, its NIP-40 expiry screen and its own check of the event
//! (`:1560-1643`), and before its database, its id-keyed de-duplication,
//! every notification and gossip (`:1656-1698`, `:1503`). An event the policy
//! refuses therefore reaches no consumer and cannot displace the genuine event
//! whose id it borrows. The pool's check is the pool's; this one is Haven's
//! (Security Rule 16), so what a relay event must pass does not move with the
//! pool's. Tracker `T-POOL-VERIFY-CACHE`; guarded by
//! `scripts/ci/check_engine_client_options.sh`.

use std::future::Future;
use std::num::NonZeroUsize;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::Arc;

use nostr::prelude::{Event, RelayUrl, SubscriptionId};
use nostr_sdk::authenticator::Authenticator;
use nostr_sdk::error::Error;
use nostr_sdk::prelude::{AdmitPolicy, AdmitStatus, Client, Monitor};

use super::nip42::Nip42Signer;

/// What the pool awaits from an admission hook.
type Admission<'a> = Pin<Box<dyn Future<Output = Result<AdmitStatus, Error>> + Send + 'a>>;

/// Admits a relay event only when its id is the hash of its fields and its
/// signature is its author's over that id.
///
/// It logs nothing and gives no reason: it runs once per frame a relay chooses
/// to send, and whatever it rendered would be relay-chosen (Security Rule 15).
/// A refused event is dropped as if the relay had withheld it.
#[derive(Debug)]
struct VerifiedEvents {
    /// Whether the client holds the identity's authenticator: on every other
    /// client an answer to a relay's NIP-42 challenge is refused here too.
    answers_auth: bool,
}

impl AdmitPolicy for VerifiedEvents {
    fn admit_event<'a>(
        &'a self,
        _relay_url: &'a RelayUrl,
        _subscription_id: &'a SubscriptionId,
        event: &'a Event,
    ) -> Admission<'a> {
        // `verify`, never `verify_signature`: a signature covers the claimed id
        // alone, so it still holds over fields swapped under a genuine id.
        let status = if event.verify().is_ok() {
            AdmitStatus::Success
        } else {
            AdmitStatus::Rejected { reason: None }
        };
        Box::pin(async move { Ok(status) })
    }

    fn admit_auth<'a>(&'a self, _relay_url: &'a RelayUrl) -> Admission<'a> {
        let status = if self.answers_auth {
            AdmitStatus::Success
        } else {
            AdmitStatus::Rejected { reason: None }
        };
        Box::pin(async move { Ok(status) })
    }

    /// The trait's own default, after telling a watching test which relay is
    /// being dialled (`dial_witness`): admission is unchanged.
    #[cfg(any(test, feature = "test-utils"))]
    fn admit_connection<'a>(&'a self, relay_url: &'a RelayUrl) -> Admission<'a> {
        super::dial_witness::note(relay_url.as_str());
        Box::pin(async move { Ok(AdmitStatus::Success) })
    }
}

/// The settings a caller chooses for a client built here; `None` is the SDK's
/// own.
///
/// It carries nothing a relay is registered with: every registration names
/// its own `RelayOptions`, which replace whatever the client would compose
/// (`nostr-sdk 0.45.6 client/api/add.rs`, `AddRelay::opts`).
#[derive(Debug, Clone, Copy, Default)]
pub struct VerifiedOptions {
    /// How many notifications the pool holds for a consumer that has fallen
    /// behind.
    pub notification_channel_size: Option<NonZeroUsize>,
}

/// The one client construction: the policy on every client, no gossip store,
/// and an authenticator only where one is handed in.
fn build(
    authenticator: Option<Arc<dyn Authenticator>>,
    opts: VerifiedOptions,
    monitor: Option<Monitor>,
) -> Client {
    let mut builder = Client::builder().admit_policy(VerifiedEvents {
        answers_auth: authenticator.is_some(),
    });
    builder.authenticator = authenticator;
    builder.monitor = monitor;
    if let Some(size) = opts.notification_channel_size {
        builder.notification_channel_size = size;
    }
    builder.build()
}

/// Builds a relay client that hands on only verified events.
///
/// Every `Client` Haven reads a relay with is built here or by
/// [`identity_client`], so none can be built without the check. Reachable from
/// `crate::relay` only: the module is private.
///
/// And none built here answers a relay's NIP-42 challenge: it holds no
/// authenticator, a client cannot be given one once built, and its policy
/// refuses the answer. An answer is the identity key's signature over a
/// relay's challenge on a socket that carries a circle's routing id.
pub fn verified_client(opts: VerifiedOptions, monitor: Option<Monitor>) -> Client {
    build(None, opts, monitor)
}

/// Builds the one kind of relay client that answers a NIP-42 challenge: under
/// the identity key, through an authenticator that makes that answer and
/// nothing else ([`Nip42Signer`]), with the same event check as
/// [`verified_client`].
///
/// Owner-directed (2026-11-16, matching White Noise): Haven authenticates for
/// its own inbox reads and, only after a relay answered `auth-required:`, for a
/// Welcome or kind-445 resend. Every other client stays anonymous, so a
/// circle's `#h` REQ never rides an authenticated socket. Its callers are held
/// to a short list (`check_engine_client_options.sh` check 12).
pub fn identity_client(
    signer: Arc<Nip42Signer>,
    opts: VerifiedOptions,
    monitor: Option<Monitor>,
) -> Client {
    build(Some(signer), opts, monitor)
}

/// A relay event Haven may act on: one a client built here handed on, so it
/// passed [`VerifiedEvents`], or one this device holds from itself.
///
/// The field is private and nothing converts an [`Event`] into it, so its
/// constructors are the only ways in. Its `Debug` prints no field: an event's
/// own prints its id, its author and its tags (Security Rule 15).
#[derive(Clone)]
pub struct VerifiedEvent(Event);

impl VerifiedEvent {
    /// `event` as a client built by [`verified_client`] or [`identity_client`]
    /// handed it on: a notification's, a stream's or a fetch's.
    pub(crate) const fn from_pool(event: Event) -> Self {
        Self(event)
    }

    /// `event` as this device holds it from itself: one it built and signed,
    /// or one re-read from its own encrypted store, checked when a relay first
    /// sent it.
    pub(crate) const fn from_local(event: Event) -> Self {
        Self(event)
    }

    /// `event`, whoever held it since, if its id and its author's signature
    /// are its own. Never for a kind-444 Welcome rumor: it is unsigned by
    /// rule (Security Rule 3), so it could only fail.
    #[must_use]
    pub fn verify(event: Event) -> Option<Self> {
        event.verify().is_ok().then_some(Self(event))
    }

    /// The event itself.
    #[must_use]
    pub fn into_inner(self) -> Event {
        self.0
    }
}

impl Deref for VerifiedEvent {
    type Target = Event;

    fn deref(&self) -> &Event {
        &self.0
    }
}

impl std::fmt::Debug for VerifiedEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedEvent").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::{FutureExt, StreamExt};
    use nostr::prelude::{
        EventBuilder, Filter, FinalizeEvent, Keys, Kind, RelayMessage, Signature, Tag, Timestamp,
    };
    use nostr_sdk::prelude::{ClientNotification, RelayNotification, ReqTarget};

    use super::*;
    use crate::relay::dial_witness::DialWatch;
    use crate::relay::recording_front::{Gate, RecordedFrame, RecordingFront};
    use crate::relay::scripted_relay::{Frame, ScriptedRelay};

    const WAIT: Duration = Duration::from_secs(30);

    fn note(keys: &Keys, content: &str) -> Event {
        EventBuilder::new(Kind::TextNote, content)
            .finalize(keys)
            .expect("a locally built event signs")
    }

    fn relay_url() -> RelayUrl {
        RelayUrl::parse("wss://relay.example.com").expect("a relay url")
    }

    /// The forgeries a relay can make of `genuine` without its author's key,
    /// each under `genuine`'s id: other content, another author — unsigned,
    /// and validly signed by a key of the relay's own over the borrowed id —
    /// another signature, another timestamp, another tag.
    fn forgeries_of(genuine: &Event) -> Vec<(&'static str, Event)> {
        let mut content = genuine.clone();
        content.content = "forged".to_string();
        let mut author = genuine.clone();
        author.pubkey = Keys::generate().public_key();
        author.sig = Signature::from_byte_array([7; 64]);
        let attacker = Keys::generate();
        let mut signing_author = genuine.clone();
        signing_author.pubkey = attacker.public_key();
        signing_author.sig = attacker.sign_schnorr(genuine.id.as_bytes());
        assert!(
            signing_author.verify_signature() && !signing_author.verify_id(),
            "the shape: a valid signature over an id the fields do not hash to"
        );
        let mut signature = genuine.clone();
        signature.sig = note(&Keys::generate(), "another event").sig;
        assert!(
            signature.verify_id() && !signature.verify_signature(),
            "the shape: the id its fields hash to, under a signature that is not its author's"
        );
        let mut created_at = genuine.clone();
        created_at.created_at = Timestamp::from(genuine.created_at.as_secs() + 1);
        let mut tag = genuine.clone();
        tag.tags.push(Tag::hashtag("forged"));
        vec![
            ("content", content),
            ("author", author),
            ("signing author", signing_author),
            ("signature", signature),
            ("created_at", created_at),
            ("tag", tag),
        ]
    }

    /// An event handed over from outside is taken as verified only with the
    /// id its bytes hash to and its author's signature over it, another
    /// event's id among those refused.
    #[test]
    fn an_event_is_verified_by_its_id_and_its_signature() {
        let genuine = note(&Keys::generate(), "genuine");
        let taken = VerifiedEvent::verify(genuine.clone()).expect("genuine");
        assert_eq!(taken.into_inner(), genuine);
        for (name, forged) in forgeries_of(&genuine) {
            assert!(VerifiedEvent::verify(forged).is_none(), "{name}");
        }
    }

    async fn admitted(policy: &VerifiedEvents, event: &Event) -> AdmitStatus {
        policy
            .admit_event(&relay_url(), &SubscriptionId::new("sub"), event)
            .await
            .expect("the policy has no failure of its own")
    }

    #[tokio::test]
    async fn the_policy_admits_a_genuine_event_and_refuses_every_forgery_of_it() {
        let genuine = note(&Keys::generate(), "genuine");
        for answers_auth in [false, true] {
            let policy = VerifiedEvents { answers_auth };
            assert_eq!(admitted(&policy, &genuine).await, AdmitStatus::Success);
            for (shape, forged) in forgeries_of(&genuine) {
                assert!(forged.id == genuine.id, "{shape}: a forgery borrows the id");
                assert_eq!(
                    admitted(&policy, &forged).await,
                    AdmitStatus::Rejected { reason: None },
                    "a {shape} forgery was admitted, or was refused with words"
                );
            }
        }
    }

    /// The second hold on Rule 16's "no client but the identity's answers a
    /// challenge": the policy of a client built without the authenticator
    /// refuses the answer, in no words.
    #[tokio::test]
    async fn the_policy_admits_an_answer_only_on_the_identity_client() {
        let asked = |answers_auth| async move {
            VerifiedEvents { answers_auth }
                .admit_auth(&relay_url())
                .await
                .expect("the policy has no failure of its own")
        };
        assert_eq!(asked(false).await, AdmitStatus::Rejected { reason: None });
        assert_eq!(asked(true).await, AdmitStatus::Success);
    }

    /// The pool asks a client's admission policy before every dial, and only
    /// [`VerifiedEvents`] notes a dial: a noted dial is a client that carries
    /// it. Both constructors' clients do.
    #[tokio::test]
    async fn every_client_built_here_carries_the_policy() {
        let watch = DialWatch::arm()
            .ok()
            .expect("no other test of this binary watches dials");
        let clients = [
            verified_client(VerifiedOptions::default(), None),
            identity_client(
                Arc::new(Nip42Signer::new(&Keys::generate())),
                VerifiedOptions::default(),
                None,
            ),
        ];
        for client in clients {
            let relay = ScriptedRelay::start();
            client.add_relay(relay.url()).await.expect("add the relay");
            client
                .try_connect_relay(relay.url())
                .timeout(WAIT)
                .await
                .expect("the relay is dialled");
            assert!(
                watch
                    .dials()
                    .iter()
                    .any(|dial| dial.trim_end_matches('/') == relay.url()),
                "a client was built without the policy: its dial was not noted"
            );
            client.shutdown().await;
        }
    }

    /// The frames one client wrote the front, once its only connection ended.
    async fn frames_of_the_closed_connection(front: &RecordingFront) -> Vec<RecordedFrame> {
        tokio::time::timeout(WAIT, front.wait_closed(1))
            .await
            .expect("the client's connection ends at its shutdown");
        front.frames()
    }

    fn verb_is(frame: &RecordedFrame, verb: &str) -> bool {
        serde_json::from_str::<serde_json::Value>(&frame.text)
            .is_ok_and(|json| json.get(0).and_then(serde_json::Value::as_str) == Some(verb))
    }

    /// One whole `REQ`/`EOSE` exchange with the relay behind `front`.
    async fn round_trip(client: &Client, front: &RecordingFront) {
        let mut stream = client
            .stream_events(ReqTarget::single(
                front.url(),
                [Filter::new().kind(Kind::TextNote)],
            ))
            .timeout(WAIT)
            .await
            .expect("the request is sent");
        assert!(stream.next().await.is_none(), "the relay holds nothing");
    }

    /// A relay that challenges a client built by [`verified_client`] the moment
    /// it connects is sent no `AUTH` frame, however long the connection lives:
    /// the challenge is read before the first exchange ends, and two exchanges
    /// and the connection's end follow it.
    #[tokio::test]
    async fn a_verified_client_sent_a_challenge_writes_no_auth_frame() {
        let relay = ScriptedRelay::start();
        relay.accept_auth();
        let front = RecordingFront::start_gating_with(
            relay.url(),
            Gate {
                challenge_on_connect: true,
                ..Gate::default()
            },
        );
        let client = verified_client(VerifiedOptions::default(), None);
        client.add_relay(front.url()).await.expect("add the relay");
        client.connect().await;
        round_trip(&client, &front).await;
        round_trip(&client, &front).await;
        client.shutdown().await;

        let frames = frames_of_the_closed_connection(&front).await;
        assert_eq!(
            frames.iter().filter(|frame| verb_is(frame, "REQ")).count(),
            2,
            "the front did not see this client's two requests"
        );
        assert!(
            !frames.iter().any(|frame| verb_is(frame, "AUTH")),
            "an anonymous client answered a relay's challenge"
        );
    }

    /// The same relay, and the one client that answers: one `AUTH` frame, the
    /// answer the relay asked for — its challenge, its address — signed by the
    /// identity key, and the pool reports the relay took it.
    #[tokio::test]
    async fn the_identity_client_answers_a_challenge_with_the_identity_keys_answer() {
        let keys = Keys::generate();
        let relay = ScriptedRelay::start();
        let front = RecordingFront::start_gating_with(
            relay.url(),
            Gate {
                challenge_on_connect: true,
                ..Gate::default()
            },
        );
        let client = identity_client(
            Arc::new(Nip42Signer::new(&keys)),
            VerifiedOptions::default(),
            Some(Monitor::new(1)),
        );
        assert!(client.monitor().is_some(), "the monitor was dropped");
        client.add_relay(front.url()).await.expect("add the relay");
        let mut notifications = client
            .relay(front.url())
            .await
            .expect("a relay url")
            .expect("the relay was added")
            .notifications();
        client.connect().await;
        tokio::time::timeout(WAIT, async {
            loop {
                match notifications.next().await {
                    Some(RelayNotification::Authenticated) => break,
                    Some(RelayNotification::AuthenticationFailed) | None => {
                        panic!("the relay refused the identity's answer")
                    }
                    Some(_) => {}
                }
            }
        })
        .await
        .expect("the relay accepts the answer");
        round_trip(&client, &front).await;
        client.shutdown().await;

        let frames = frames_of_the_closed_connection(&front).await;
        let answers: Vec<Event> = frames
            .iter()
            .filter(|frame| verb_is(frame, "AUTH"))
            .map(|frame| {
                let json: serde_json::Value =
                    serde_json::from_str(&frame.text).expect("a client frame is JSON");
                serde_json::from_value(json[1].clone()).expect("an AUTH frame carries an event")
            })
            .collect();
        let [answer] = answers.as_slice() else {
            panic!("the client answered the one challenge other than once");
        };
        assert!(answer.verify().is_ok());
        assert_eq!(answer.pubkey, keys.public_key());
        assert_eq!(answer.kind, Kind::Authentication);
        assert_eq!(answer.content, "");
        let front_url = RelayUrl::parse(front.url()).expect("the front's url");
        assert_eq!(
            answer.tags.iter().map(Tag::as_slice).collect::<Vec<_>>(),
            [["challenge", "challenge-0"], ["relay", front_url.as_str()]],
        );
        assert!(
            frames.iter().all(|frame| ["AUTH", "REQ", "CLOSE"]
                .iter()
                .any(|verb| verb_is(frame, verb))),
            "the identity client wrote something other than its answer and its request"
        );
    }

    /// What a consumer of `client` is handed by a relay that first shows it
    /// `first` under a subscription nobody opened, and then answers the fetch
    /// with `second` followed by `third`: the fetch's events, and every event
    /// any notification carried.
    async fn handed_on(
        client: &Client,
        [first, second, third]: [&Event; 3],
    ) -> (Vec<Event>, Vec<Event>) {
        let relay = ScriptedRelay::start();
        relay.answer(
            |_| true,
            vec![
                Frame::Unasked(first.clone()),
                Frame::Event(second.clone()),
                Frame::Event(third.clone()),
                Frame::Eose,
            ],
        );
        client.add_relay(relay.url()).await.expect("add the relay");
        let mut notifications = client.notifications();
        client.connect().await;
        let mut stream = client
            .stream_events(ReqTarget::single(
                relay.url(),
                [Filter::new().kind(Kind::TextNote)],
            ))
            .timeout(WAIT)
            .await
            .expect("the request is sent");
        let mut fetched = Vec::new();
        while let Some((_, event)) = stream.next().await {
            fetched.push(event.expect("the relay's answer ends on its EOSE"));
        }
        // The relay's frames are handled in order on one socket, so every
        // notification of a frame before the `EOSE` is already in hand.
        let mut notified = Vec::new();
        while let Some(Some(notification)) = notifications.next().now_or_never() {
            match notification {
                ClientNotification::Event { event, .. } => notified.push(*event),
                ClientNotification::Message { message, .. } => {
                    if let RelayMessage::Event { event, .. } = *message {
                        notified.push(event.into_owned());
                    }
                }
                ClientNotification::Shutdown => {}
            }
        }
        client.shutdown().await;
        (fetched, notified)
    }

    /// A relay shows the client `genuine`, then `forged` under its id, then
    /// `genuine` again. Nothing a consumer is handed — no fetched event, no
    /// notification of either kind — is the forgery, and the genuine event
    /// behind it still arrives. Both shapes of the two a relay can make without
    /// the author's key are among these: the fields' own id under a signature
    /// that is not the author's, and an id the fields do not hash to.
    #[tokio::test]
    async fn the_verified_client_drops_the_forgery_and_keeps_the_genuine_event_behind_it() {
        let genuine = note(&Keys::generate(), "genuine");
        for (shape, forged) in forgeries_of(&genuine) {
            let client = verified_client(VerifiedOptions::default(), None);
            let (fetched, notified) = handed_on(&client, [&genuine, &forged, &genuine]).await;
            assert!(
                fetched == std::slice::from_ref(&genuine),
                "a {shape} forgery got through, or took the genuine event's place"
            );
            assert!(
                !notified.is_empty() && notified.iter().all(|event| event == &genuine),
                "a {shape} forgery reached a notification, or the genuine event reached none"
            );
        }
    }

    /// The forgery first, before the client has seen the id at all: the same.
    #[tokio::test]
    async fn a_forgery_of_an_id_the_client_has_never_seen_is_dropped_too() {
        let genuine = note(&Keys::generate(), "genuine");
        for (shape, forged) in forgeries_of(&genuine) {
            let client = verified_client(VerifiedOptions::default(), None);
            let (fetched, notified) = handed_on(&client, [&forged, &forged, &genuine]).await;
            assert!(
                fetched == std::slice::from_ref(&genuine),
                "a {shape} forgery got through, or cost the genuine event behind it"
            );
            assert!(
                notified.iter().all(|event| event == &genuine),
                "a {shape} forgery reached a notification"
            );
        }
    }

    /// The upstream fact tracker `T-POOL-VERIFY-CACHE` rests on, kept as a
    /// test so it goes red the day it stops holding: a client with no policy
    /// refuses each forgery on the pool's own check.
    #[tokio::test]
    async fn the_pool_alone_refuses_every_forgery_of_an_id_it_has_seen() {
        let genuine = note(&Keys::generate(), "genuine");
        for (shape, forged) in forgeries_of(&genuine) {
            let (fetched, _) =
                handed_on(&Client::builder().build(), [&genuine, &forged, &genuine]).await;
            assert!(
                fetched == std::slice::from_ref(&genuine),
                "the pool handed back a {shape} forgery, or lost the genuine \
                 event beside it: its own check has changed upstream"
            );
        }
    }

    /// Refuses every event, as [`VerifiedEvents`] refuses a forgery.
    #[derive(Debug)]
    struct RefusesEverything;

    impl AdmitPolicy for RefusesEverything {
        fn admit_event<'a>(
            &'a self,
            _relay_url: &'a RelayUrl,
            _subscription_id: &'a SubscriptionId,
            _event: &'a Event,
        ) -> Admission<'a> {
            Box::pin(async { Ok(AdmitStatus::Rejected { reason: None }) })
        }
    }

    /// Where the hook sits, which no forgery can show while the pool's own
    /// check refuses the same events: an event the policy refuses — here a
    /// genuine one — reaches no fetch, no notification and not the pool's
    /// database. Red the day the pool acts on an event before it asks.
    #[tokio::test]
    async fn the_pool_hands_on_nothing_its_admission_policy_refuses() {
        let genuine = note(&Keys::generate(), "genuine");
        let client = Client::builder().admit_policy(RefusesEverything).build();
        let (fetched, notified) = handed_on(&client, [&genuine, &genuine, &genuine]).await;
        assert!(fetched.is_empty(), "a refused event was fetched");
        assert!(notified.is_empty(), "a refused event was notified");
        assert!(
            client
                .database()
                .event_by_id(&genuine.id)
                .await
                .expect("the pool's database answers")
                .is_none(),
            "a refused event was stored"
        );
    }

    /// The two callers differ only in what they pass here, so both must reach
    /// the client: the engine's channel size and its monitor, the publish
    /// client's defaults and none.
    #[tokio::test]
    async fn the_constructor_hands_on_the_callers_options_and_monitor() {
        let genuine = note(&Keys::generate(), "genuine");
        // What a consumer that reads nothing until the fetch is over finds
        // first in its notifications: a gap, when the channel is smaller than
        // what the fetch raised.
        let lagged = |client: Client| {
            let genuine = genuine.clone();
            async move {
                let relay = ScriptedRelay::start();
                relay.answer(|_| true, vec![Frame::Event(genuine), Frame::Eose]);
                client.add_relay(relay.url()).await.expect("add the relay");
                let mut notifications = client.notifications().with_gaps();
                client.connect().await;
                let mut stream = client
                    .stream_events(ReqTarget::single(
                        relay.url(),
                        [Filter::new().kind(Kind::TextNote)],
                    ))
                    .timeout(WAIT)
                    .await
                    .expect("the request is sent");
                assert!(stream.next().await.is_some(), "the event is fetched");
                assert!(stream.next().await.is_none(), "the fetch ends on EOSE");
                let first = notifications
                    .next()
                    .now_or_never()
                    .expect("the fetch raised notifications");
                client.shutdown().await;
                matches!(first, Some(Err(_)))
            }
        };

        let small = verified_client(
            VerifiedOptions {
                notification_channel_size: NonZeroUsize::new(1),
            },
            Some(Monitor::new(1)),
        );
        assert!(small.monitor().is_some(), "the monitor was dropped");
        assert!(
            lagged(small).await,
            "the options were dropped: a one-slot channel held every notification"
        );

        let plain = verified_client(VerifiedOptions::default(), None);
        assert!(plain.monitor().is_none(), "a monitor nobody asked for");
        assert!(
            !lagged(plain).await,
            "the SDK's own channel lost a notification of one fetched event"
        );
    }

    /// The check is over the event, not over its spelling. A relay may send a
    /// genuine event with its keys in another order, a field NIP-01 does not
    /// name, and `/` escaped; the id is recomputed from the parsed fields, so
    /// it is admitted, and what arrives is the event its author signed.
    #[tokio::test]
    async fn a_genuine_event_spelled_another_way_on_the_wire_is_admitted_unchanged() {
        let genuine = EventBuilder::new(Kind::TextNote, "https://example.com/a")
            .tag(Tag::parse(["r", "wss://relay.example.com/"]).expect("a tag"))
            .finalize(&Keys::generate())
            .expect("a locally built event signs");
        let field = |name: &str| {
            serde_json::to_string(&serde_json::to_value(&genuine).expect("event json")[name])
                .expect("a field")
                .replace('/', r"\/")
        };
        let respelled = format!(
            r#"{{"sig":{},"content":{},"seen_on":["wss:\/\/elsewhere.example.com"],"tags":{},"kind":{},"created_at":{},"pubkey":{},"id":{}}}"#,
            field("sig"),
            field("content"),
            field("tags"),
            field("kind"),
            field("created_at"),
            field("pubkey"),
            field("id"),
        );
        assert!(
            respelled.contains(r"https:\/\/example.com\/a") && respelled != genuine.as_json(),
            "the wire text is not the canonical spelling"
        );

        let relay = ScriptedRelay::start();
        relay.answer(|_| true, vec![Frame::Raw(respelled), Frame::Eose]);
        let client = verified_client(VerifiedOptions::default(), None);
        client.add_relay(relay.url()).await.expect("add the relay");
        client.connect().await;
        let mut stream = client
            .stream_events(ReqTarget::single(
                relay.url(),
                [Filter::new().kind(Kind::TextNote)],
            ))
            .timeout(WAIT)
            .await
            .expect("the request is sent");
        let mut events = Vec::new();
        while let Some((_, event)) = stream.next().await {
            events.push(event.expect("the relay's answer ends on its EOSE"));
        }
        client.shutdown().await;
        assert!(
            events == [genuine],
            "a genuine event in another JSON spelling was refused, or changed"
        );
    }

    /// The wrapper prints nothing of the event it holds, whichever way in.
    #[test]
    fn verified_event_debug_redacts_the_event() {
        let keys = Keys::generate();
        let event = EventBuilder::new(Kind::TextNote, "planted-content")
            .tag(Tag::hashtag("planted-tag"))
            .finalize(&keys)
            .expect("a locally built event signs");
        let planted = [
            event.id.to_hex(),
            keys.public_key().to_hex(),
            event.sig.to_string(),
            event.created_at.as_secs().to_string(),
        ];
        for verified in [
            VerifiedEvent::from_pool(event.clone()),
            VerifiedEvent::from_local(event.clone()),
        ] {
            crate::assert_debug_redacted!(
                &verified,
                "VerifiedEvent",
                &[
                    planted[0].as_str(),
                    planted[1].as_str(),
                    planted[2].as_str(),
                    planted[3].as_str(),
                    "planted-content",
                    "planted-tag",
                ]
            );
            assert!(
                *verified == event && verified.into_inner() == event,
                "the wrapper changed the event"
            );
        }
    }
}
