//! Per-call identity connections: one relay, one client that answers one
//! NIP-42 challenge, shut down on every path.
//!
//! Authentication is a property of a whole client in `nostr-sdk` 0.45.6 (the
//! authenticator lives in the pool's shared state, `shared.rs:79`), so "only
//! the relay that asked" is a client that holds only that relay. It is
//! registered with the publish pool's options (`reconnect(false)`, no ping) and
//! for one direction only: a write-only relay can carry no REQ
//! (`relay/inner.rs:1789-1797`), so no filter ever rides an authenticated
//! retry socket.
//!
//! The client holds `Nip42Signer::answering_once` and answers one challenge:
//! the pool resends a REQ refused with `auth-required:` when `Authenticated`
//! follows (`relay/inner.rs:2177-2192`, `:2225-2251`), so a second answer
//! would draw a third REQ from an own inbox read, which promises a relay
//! refusing it after authentication one second chance.
//!
//! [`with_identity_relay`] awaits the client's shutdown before it returns,
//! which ends the relay's connection task (`relay/inner.rs:1717-1751`). A call
//! dropped mid-await (a wake's budget ending) needs nothing of its own: the
//! pool shuts down when it is dropped (`pool/mod.rs:46-58`), and a relay when
//! its last handle is (`relay/mod.rs:82-89`) — pinned by
//! `nip42_identity_e2e::a_send_dropped_mid_wait_still_closes_its_identity_socket`.
//!
//! Nothing here logs: everything it handles names a relay, a key or an event
//! (Security Rule 15).

use std::borrow::Cow;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use nostr::message::MachineReadablePrefix;
use nostr::prelude::{ClientMessage, Event, RelayMessage, RelayUrl};
use nostr_sdk::prelude::{
    NotificationStreamWithGaps, Relay, RelayCapabilities, RelayNotification, RelayStatus,
};
use tokio::time::Instant;

use super::manager::{publish_relay_options, CONNECTION_TIMEOUT};
use super::nip42::Nip42Signer;
use super::url_norm::may_dial;
use super::verified::{identity_client, VerifiedOptions};

/// How long a send waits for the relay to accept the answer to its challenge.
///
/// Haven's own bound, which [`auth_send_ceiling`] is sized with. The pool's
/// default for the same wait is its `send_event`'s (10 s, `nostr-sdk 0.45.6
/// relay/api/send_event.rs`), and nothing here sends through that call.
pub const AUTH_WAIT: Duration = Duration::from_secs(7);

/// The direction the one relay is registered for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityUse {
    /// Sending only: the relay cannot read, so no REQ can be sent.
    Write,
    /// Reading only: the relay cannot write, so no EVENT can be sent.
    Read,
}

impl IdentityUse {
    /// The one capability the relay is registered with. `GOSSIP` and
    /// `DISCOVERY` each carry a direction of their own, so neither is ever
    /// among it.
    const fn capabilities(self) -> RelayCapabilities {
        match self {
            Self::Write => RelayCapabilities::WRITE,
            Self::Read => RelayCapabilities::READ,
        }
    }
}

/// The relay could not be dialled: not a URL Haven dials, not registered, or
/// not connected in time. Nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotDialled;

/// The connected relay of a [`with_identity_relay`] call.
///
/// No `Debug`: the relay handle renders its URL.
pub struct IdentityRelay {
    /// The one relay, connected.
    pub relay: Relay,
    /// The relay's own notifications, taken before it was dialled: a relay
    /// that challenges on connect is answered before any caller could
    /// subscribe, and `Authenticated` / `AuthenticationFailed` reach no other
    /// channel (`ClientNotification` drops them). A reader that fell behind
    /// is told so, as a gap, in place of what it missed.
    pub notifications: NotificationStreamWithGaps<RelayNotification>,
}

/// Runs `act` on `url`, connected through a fresh [`identity_client`] that holds
/// that relay alone, for `direction` only, answering one challenge, and shuts
/// the client down afterwards.
///
/// # Errors
///
/// [`NotDialled`] when `url` is not one Haven dials (`url_norm::may_dial`) or
/// was not connected within `CONNECTION_TIMEOUT`; `act` is not run.
pub async fn with_identity_relay<T, F, Fut>(
    signer: Arc<Nip42Signer>,
    url: &RelayUrl,
    direction: IdentityUse,
    act: F,
) -> Result<T, NotDialled>
where
    F: FnOnce(IdentityRelay) -> Fut,
    Fut: Future<Output = T>,
{
    if !may_dial(url) {
        return Err(NotDialled);
    }
    let client = identity_client(
        Arc::new(signer.answering_once()),
        VerifiedOptions::default(),
        None,
    );
    let result = async {
        // The publish pool's options — no reconnect, no ping — and one
        // direction.
        client
            .add_relay(url.as_str())
            .opts(publish_relay_options())
            .capabilities(direction.capabilities())
            .await
            .map_err(|_| NotDialled)?;
        let relay = client
            .relay(url.as_str())
            .await
            .ok()
            .flatten()
            .ok_or(NotDialled)?;
        let notifications = relay.notifications().with_gaps();
        relay
            .try_connect()
            .timeout(CONNECTION_TIMEOUT)
            .await
            .map_err(|_| NotDialled)?;
        Ok(act(IdentityRelay {
            relay,
            notifications,
        })
        .await)
    }
    .await;
    client.shutdown().await;
    result
}

/// A NIP-42 verdict for one relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthVerdict {
    /// The relay accepted the answer to its challenge.
    Authenticated,
    /// The relay refused it, on a connection it had not authenticated.
    Failed,
}

/// Reads a relay's notifications for the verdict on its connection.
///
/// `AuthenticationFailed` on a connection that already authenticated is no
/// verdict: strfry answers a second challenge's answer with `OK false
/// "already authenticated"`, and the pool reports that as a failure while the
/// connection stays authenticated. A connection that ends forgets it was.
#[derive(Debug, Default)]
pub struct AuthTracker {
    authenticated: bool,
}

impl AuthTracker {
    /// The verdict `notification` carries, if any.
    pub fn observe(&mut self, notification: &RelayNotification) -> Option<AuthVerdict> {
        match notification {
            RelayNotification::Authenticated => {
                self.authenticated = true;
                Some(AuthVerdict::Authenticated)
            }
            RelayNotification::AuthenticationFailed if !self.authenticated => {
                Some(AuthVerdict::Failed)
            }
            RelayNotification::RelayStatus { status } if *status != RelayStatus::Connected => {
                self.authenticated = false;
                None
            }
            _ => None,
        }
    }

    /// Whether the current connection has authenticated.
    #[must_use]
    pub const fn is_authenticated(&self) -> bool {
        self.authenticated
    }
}

/// What one relay did with an event [`IdentityRelay::send_once_authenticated`]
/// sent it.
///
/// Read off the relay's own `OK` frames for that event id — the category from
/// the machine-readable prefix, never the relay's prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthSendOutcome {
    /// An `OK true`, or a `duplicate:`: the relay holds the event.
    Accepted,
    /// Every frame sent was answered `OK false`, at least one of them after
    /// the connection authenticated.
    Refused,
    /// Every frame sent was answered `OK false` and none was sent after the
    /// connection authenticated: the answer to the challenge failed, no
    /// challenge came, or the relay did not accept it within [`AUTH_WAIT`].
    NotAuthenticated,
    /// A frame got no `OK` in time, or the socket went, and none was accepted:
    /// the relay may hold the event.
    Unanswered,
    /// The relay was not dialled, or nothing could be handed to its socket:
    /// nothing left the device.
    NotSent,
}

impl AuthSendOutcome {
    /// The outcome of a [`with_identity_relay`] call that ran a send: a relay
    /// that was never dialled was sent nothing.
    #[must_use]
    pub const fn or_not_sent(result: Result<Self, NotDialled>) -> Self {
        match result {
            Ok(outcome) => outcome,
            Err(NotDialled) => Self::NotSent,
        }
    }
}

/// The longest [`send_signed_once_authenticated`] can take with `ack_window`
/// per `OK`, before its shutdown.
///
/// The connect, the first frame's `OK`, the wait for authentication and the
/// second frame's `OK`. A caller with a budget adds this.
#[must_use]
pub const fn auth_send_ceiling(ack_window: Duration) -> Duration {
    CONNECTION_TIMEOUT
        .saturating_add(ack_window)
        .saturating_add(AUTH_WAIT)
        .saturating_add(ack_window)
}

/// Sends `event`, already signed, to `url` at most once after authenticating.
///
/// On its own identity connection ([`with_identity_relay`], write-only), and
/// reads the answer off the relay's own `OK` frames.
///
/// The byte-identical event goes out at most twice: once to provoke the
/// challenge a relay issues only on a gated write (strfry, nostr-sdk's local relay),
/// and once more only after `Authenticated`. Never through `Relay::send_event`,
/// whose hidden resend after an `auth-required:` would make the frames sent
/// differ from the frames counted.
pub async fn send_signed_once_authenticated(
    signer: Arc<Nip42Signer>,
    url: &RelayUrl,
    event: &Event,
    ack_window: Duration,
) -> AuthSendOutcome {
    AuthSendOutcome::or_not_sent(
        with_identity_relay(signer, url, IdentityUse::Write, |mut relay| async move {
            relay.send_once_authenticated(event, ack_window).await
        })
        .await,
    )
}

impl IdentityRelay {
    /// The next notification already in hand, if any: it waits for none, and a
    /// gap ends the reading as an empty hand does.
    pub fn in_hand(&mut self) -> Option<RelayNotification> {
        // The stream's read is cooperative: inside the task's budget it
        // answers pending with notifications still queued once that is spent.
        tokio::task::unconstrained(self.notifications.next())
            .now_or_never()??
            .ok()
    }

    /// The body of [`send_signed_once_authenticated`], on a relay already
    /// dialled.
    pub async fn send_once_authenticated(
        &mut self,
        event: &Event,
        ack_window: Duration,
    ) -> AuthSendOutcome {
        let mut auth = AuthTracker::default();
        // An answer already in hand decides whether the first frame is sent
        // after authentication.
        while let Some(notification) = self.in_hand() {
            auth.observe(&notification);
        }
        let mut sent_after_auth = auth.is_authenticated();
        if !self.send(event).await {
            return AuthSendOutcome::NotSent;
        }
        let mut unanswered = 1_usize;
        let mut auth_failed = false;
        let mut deadline = Instant::now() + ack_window;
        loop {
            let notification =
                match tokio::time::timeout_at(deadline, self.notifications.next()).await {
                    Ok(Some(Ok(notification))) => notification,
                    // A lost notification may have been an `OK`; an `OK` never
                    // read leaves its frame unanswered, which is the safe
                    // reading.
                    Ok(Some(Err(_))) => continue,
                    Ok(None) | Err(_) => return Self::ended(unanswered, sent_after_auth),
                };
            if auth.observe(&notification) == Some(AuthVerdict::Failed) {
                auth_failed = true;
            }
            match &notification {
                RelayNotification::Message { message } => match message.as_ref() {
                    RelayMessage::Ok {
                        event_id,
                        status,
                        message,
                    } if *event_id == event.id => {
                        let prefix = MachineReadablePrefix::parse(message);
                        if *status || prefix == Some(MachineReadablePrefix::Duplicate) {
                            return AuthSendOutcome::Accepted;
                        }
                        unanswered = unanswered.saturating_sub(1);
                        let wants_auth = prefix == Some(MachineReadablePrefix::AuthRequired);
                        if unanswered == 0 && !sent_after_auth && !auth.is_authenticated() {
                            // A refusal authentication would not change ends it.
                            if !wants_auth || auth_failed {
                                return AuthSendOutcome::NotAuthenticated;
                            }
                            deadline = Instant::now() + AUTH_WAIT;
                        }
                    }
                    _ => {}
                },
                RelayNotification::RelayStatus { status } if gone(*status) => {
                    return Self::ended(unanswered, sent_after_auth);
                }
                _ => {}
            }
            if unanswered > 0 {
                continue;
            }
            if sent_after_auth {
                return AuthSendOutcome::Refused;
            }
            if auth_failed {
                return AuthSendOutcome::NotAuthenticated;
            }
            if auth.is_authenticated() {
                if !self.send(event).await {
                    return AuthSendOutcome::NotAuthenticated;
                }
                sent_after_auth = true;
                unanswered = 1;
                deadline = Instant::now() + ack_window;
            }
        }
    }

    /// Hands `event` to the socket; `false` when the pool refused it there,
    /// before any byte left.
    async fn send(&self, event: &Event) -> bool {
        self.relay
            .send_msg(ClientMessage::Event(Cow::Borrowed(event)))
            .await
            .is_ok()
    }

    /// The outcome when no further answer can come.
    const fn ended(unanswered: usize, sent_after_auth: bool) -> AuthSendOutcome {
        if unanswered > 0 {
            AuthSendOutcome::Unanswered
        } else if sent_after_auth {
            AuthSendOutcome::Refused
        } else {
            AuthSendOutcome::NotAuthenticated
        }
    }
}

/// Whether `status` means the socket is gone.
const fn gone(status: RelayStatus) -> bool {
    matches!(
        status,
        RelayStatus::Disconnected
            | RelayStatus::Idle
            | RelayStatus::Banned
            | RelayStatus::Sleeping
            | RelayStatus::Shutdown
    )
}

#[cfg(test)]
mod tests {
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind};
    use nostr_sdk::prelude::NotificationStream;
    use tokio::sync::{watch, Notify};

    use super::super::scripted_relay::{ScriptedRelay, Verdict};
    use super::*;

    /// Ends a test whose relay never says what it was scripted to; no passing
    /// run waits it.
    const BUDGET: Duration = Duration::from_secs(30);

    /// More notices than a task turn's budget lets a cooperative read take.
    const NOTICES: usize = 300;

    /// The scripted relay's last frame.
    const LAST: &str = "last";

    fn status(status: RelayStatus) -> RelayNotification {
        RelayNotification::RelayStatus { status }
    }

    fn signer() -> Arc<Nip42Signer> {
        Arc::new(Nip42Signer::new(&Keys::generate()))
    }

    fn note(content: &str) -> Event {
        EventBuilder::new(Kind::TextNote, content)
            .finalize(&Keys::generate())
            .expect("a locally built event signs")
    }

    fn url(relay: &ScriptedRelay) -> RelayUrl {
        RelayUrl::parse(relay.url()).expect("the scripted relay's url")
    }

    fn notice(text: &str) -> String {
        serde_json::json!(["NOTICE", text]).to_string()
    }

    fn is_notice(notification: &RelayNotification) -> bool {
        matches!(
            notification,
            RelayNotification::Message { message }
                if matches!(message.as_ref(), RelayMessage::Notice(_))
        )
    }

    /// `count` notices, then `then`, then the notice [`LAST`].
    fn notices_then(count: usize, then: Option<String>) -> Vec<String> {
        std::iter::repeat_with(|| notice("n"))
            .take(count)
            .chain(then)
            .chain([notice(LAST)])
            .collect()
    }

    /// Reads `watcher`, a second reader of the relay's notifications, to the
    /// notice [`LAST`]: every frame the relay sent before it has then reached
    /// every reader of that relay.
    async fn until_last(watcher: &mut NotificationStream<RelayNotification>) {
        let last = async {
            while let Some(notification) = watcher.next().await {
                if let RelayNotification::Message { message } = &notification {
                    if matches!(message.as_ref(), RelayMessage::Notice(text) if text == LAST) {
                        return;
                    }
                }
            }
            panic!("the relay's notifications ended before its last frame");
        };
        tokio::time::timeout(BUDGET, last)
            .await
            .expect("the relay's scripted frames arrive");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_notification_in_hand_is_read() {
        let relay = ScriptedRelay::start();
        relay.on_publish(|_| Verdict::Frames(notices_then(NOTICES, None)));
        let read = with_identity_relay(
            signer(),
            &url(&relay),
            IdentityUse::Write,
            |mut conn| async move {
                let mut watcher = conn.relay.notifications();
                assert!(conn.send(&note("asks for the notices")).await);
                until_last(&mut watcher).await;
                let mut read = 0_usize;
                while let Some(notification) = conn.in_hand() {
                    read += usize::from(is_notice(&notification));
                }
                read
            },
        )
        .await
        .expect("the scripted relay is dialled");
        assert_eq!(
            read,
            NOTICES + 1,
            "notifications were left in hand, or one was read twice"
        );
    }

    /// The relay says `OK true` for an event before it is sent that event, and
    /// refuses it once it is: the refusal is the answer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_ok_that_arrived_before_the_event_was_sent_is_not_its_answer() {
        let event = note("answered too early");
        let early = serde_json::json!(["OK", event.id, true, ""]).to_string();
        let sent = event.id;
        let relay = ScriptedRelay::start();
        relay.on_publish(move |offered| {
            if offered.id == sent {
                Verdict::Refuse("blocked: refused".to_owned())
            } else {
                Verdict::Frames(notices_then(NOTICES, Some(early.clone())))
            }
        });
        let outcome = with_identity_relay(
            signer(),
            &url(&relay),
            IdentityUse::Write,
            |mut conn| async move {
                let mut watcher = conn.relay.notifications();
                assert!(conn.send(&note("asks for the early answer")).await);
                until_last(&mut watcher).await;
                conn.send_once_authenticated(&event, BUDGET).await
            },
        )
        .await
        .expect("the scripted relay is dialled");
        assert_eq!(outcome, AuthSendOutcome::NotAuthenticated);
    }

    /// The reader falls behind while the relay says more than the channel
    /// holds, so what was lost may have been the event's `OK`; then the relay
    /// goes away having said nothing the reader saw about the event.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lost_notification_leaves_the_frame_unanswered_never_refused() {
        // Twice what a relay's notification channel holds (2048, `nostr-sdk
        // 0.45.6 relay/constants.rs:5`), so a reader that reads none of them
        // has lost some.
        const FLOOD: usize = 4096;

        let event = note("its answer may be among the lost");
        let offered = Arc::new(Notify::new());
        let (release, released) = watch::channel(false);
        let relay = ScriptedRelay::start();
        relay.on_publish({
            let offered = Arc::clone(&offered);
            move |_| {
                offered.notify_one();
                Verdict::HoldThen(
                    released.clone(),
                    Box::new(Verdict::Frames(notices_then(FLOOD, None))),
                )
            }
        });
        let outcome = with_identity_relay(
            signer(),
            &url(&relay),
            IdentityUse::Write,
            |mut conn| async move {
                let mut watcher = conn.relay.notifications();
                let mut send = std::pin::pin!(conn.send_once_authenticated(&event, BUDGET));
                // The send runs until the relay holds the event, and is then
                // left unpolled, as a task that is not scheduled is, while the
                // relay's frames arrive.
                tokio::select! {
                    biased;
                    () = offered.notified() => {}
                    outcome = &mut send => panic!("the send ended early: {outcome:?}"),
                }
                release.send(true).expect("the relay waits for its release");
                until_last(&mut watcher).await;
                drop(relay);
                send.await
            },
        )
        .await
        .expect("the scripted relay is dialled");
        assert_eq!(outcome, AuthSendOutcome::Unanswered);
    }

    #[test]
    fn a_failure_on_a_connection_that_authenticated_is_no_verdict() {
        let mut auth = AuthTracker::default();
        assert_eq!(
            auth.observe(&RelayNotification::AuthenticationFailed),
            Some(AuthVerdict::Failed)
        );
        assert!(!auth.is_authenticated());
        assert_eq!(
            auth.observe(&RelayNotification::Authenticated),
            Some(AuthVerdict::Authenticated)
        );
        assert_eq!(auth.observe(&RelayNotification::AuthenticationFailed), None);
        assert!(
            auth.is_authenticated(),
            "strfry's 'already authenticated' undid it"
        );
    }

    #[test]
    fn a_connection_that_ends_forgets_it_authenticated() {
        let mut auth = AuthTracker::default();
        auth.observe(&RelayNotification::Authenticated);
        assert_eq!(auth.observe(&status(RelayStatus::Connected)), None);
        assert!(auth.is_authenticated());
        assert_eq!(auth.observe(&status(RelayStatus::Disconnected)), None);
        assert!(!auth.is_authenticated());
        assert_eq!(
            auth.observe(&RelayNotification::AuthenticationFailed),
            Some(AuthVerdict::Failed),
            "a failure on the next connection is that connection's verdict"
        );
    }

    #[test]
    fn the_ceiling_is_every_wait_the_send_can_make() {
        assert_eq!(
            auth_send_ceiling(Duration::from_secs(5)),
            CONNECTION_TIMEOUT + Duration::from_secs(10) + AUTH_WAIT
        );
    }
}
