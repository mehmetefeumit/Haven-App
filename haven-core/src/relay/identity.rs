//! Per-call identity connections for the account's own inbox reads.
//!
//! One relay, one client that answers one NIP-42 challenge, registered to read
//! only, shut down on every path. Nothing Haven publishes is ever sent on one
//! (owner-directed 2026-12-19).
//!
//! Authentication is a property of a whole client in `nostr-sdk` 0.45.6 (the
//! authenticator lives in the pool's shared state, `shared.rs:79`), so "only
//! the relay that asked" is a client that holds only that relay. It is
//! registered with the publish pool's options (`reconnect(false)`, no ping) and
//! for reading only: a read-only relay can carry no `EVENT`
//! (`relay/inner.rs:1788-1790`).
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
//! `nip42_identity_e2e::a_read_dropped_mid_wait_still_closes_its_identity_socket`.
//!
//! Nothing here logs: everything it handles names a relay, a key or an event
//! (Security Rule 15).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use nostr::prelude::RelayUrl;
use nostr_sdk::prelude::{
    NotificationStreamWithGaps, Relay, RelayCapabilities, RelayNotification, RelayStatus,
};

use super::manager::{publish_relay_options, CONNECTION_TIMEOUT};
use super::nip42::Nip42Signer;
use super::url_norm::may_dial;
use super::verified::{identity_client, VerifiedOptions};

/// How long an inbox read waits for the relay to accept the answer to its
/// challenge: Haven's own bound.
pub const AUTH_WAIT: Duration = Duration::from_secs(7);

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
/// that relay alone, for reading only, answering one challenge, and shuts the
/// client down afterwards.
///
/// # Errors
///
/// [`NotDialled`] when `url` is not one Haven dials (`url_norm::may_dial`) or
/// was not connected within `CONNECTION_TIMEOUT`; `act` is not run.
pub async fn with_identity_relay<T, F, Fut>(
    signer: Arc<Nip42Signer>,
    url: &RelayUrl,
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
        // The publish pool's options — no reconnect, no ping — and reading
        // only: `GOSSIP` and `DISCOVERY` each carry a direction of their own,
        // so neither is among it.
        client
            .add_relay(url.as_str())
            .opts(publish_relay_options())
            .capabilities(RelayCapabilities::READ)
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
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use nostr::prelude::{
        ClientMessage, EventBuilder, Filter, FinalizeEvent, Keys, Kind, RelayMessage,
        SubscriptionId,
    };
    use nostr_sdk::prelude::NotificationStream;

    use super::super::scripted_relay::{Frame, ScriptedRelay};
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

    fn url(relay: &ScriptedRelay) -> RelayUrl {
        RelayUrl::parse(relay.url()).expect("the scripted relay's url")
    }

    fn notice(text: &str) -> Frame {
        Frame::Text(serde_json::json!(["NOTICE", text]).to_string())
    }

    fn is_notice(notification: &RelayNotification) -> bool {
        matches!(
            notification,
            RelayNotification::Message { message }
                if matches!(message.as_ref(), RelayMessage::Notice(_))
        )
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
        relay.answer(
            |_| true,
            std::iter::repeat_with(|| notice("n"))
                .take(NOTICES)
                .chain([notice(LAST)])
                .collect(),
        );
        let read = with_identity_relay(signer(), &url(&relay), |mut conn| async move {
            let mut watcher = conn.relay.notifications();
            let asked = ClientMessage::req(SubscriptionId::generate(), vec![Filter::new()]);
            conn.relay
                .send_msg(asked)
                .await
                .expect("a read-only relay carries a REQ");
            until_last(&mut watcher).await;
            let mut read = 0_usize;
            while let Some(notification) = conn.in_hand() {
                read += usize::from(is_notice(&notification));
            }
            read
        })
        .await
        .expect("the scripted relay is dialled");
        assert_eq!(
            read,
            NOTICES + 1,
            "notifications were left in hand, or one was read twice"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_identity_connection_is_registered_read_only_and_refuses_an_event() {
        let relay = ScriptedRelay::start();
        let event = EventBuilder::new(Kind::TextNote, "never sent")
            .finalize(&Keys::generate())
            .expect("a locally built event signs");
        let (readable, writable, sent) =
            with_identity_relay(signer(), &url(&relay), |conn| async move {
                let capabilities = conn.relay.capabilities();
                let sent = conn
                    .relay
                    .send_msg(ClientMessage::Event(Cow::Borrowed(&event)))
                    .await;
                (
                    capabilities.can_read(),
                    capabilities.can_write(),
                    sent.is_ok(),
                )
            })
            .await
            .expect("the scripted relay is dialled");
        assert!(readable && !writable);
        assert!(!sent, "the pool refused the EVENT before any byte left");
        assert_eq!(relay.offers(), 0);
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
}
