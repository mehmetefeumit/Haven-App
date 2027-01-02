//! Types for relay management.
//!
//! This module defines types for relay status and publish results.

use nostr::prelude::{Event, EventId};

use crate::log_alias::{self, bucket};

/// Connection status for a relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayStatus {
    /// Not connected to the relay.
    Disconnected,

    /// Connecting to the relay.
    Connecting,

    /// Connected and ready.
    Connected,

    /// Connection failed.
    Failed {
        /// The reason for the failure.
        reason: String,
    },
}

/// Status of a single relay connection.
#[derive(Clone)]
pub struct RelayConnectionStatus {
    /// The relay URL.
    pub url: String,
    /// Current connection status.
    pub status: RelayStatus,
    /// Last time the relay was seen (Unix timestamp).
    pub last_seen: Option<i64>,
}

/// Result of publishing an event to relays.
#[derive(Clone)]
pub struct PublishResult {
    /// The event ID that was published.
    pub event_id: EventId,
    /// Relays that accepted the event.
    pub accepted_by: Vec<String>,
    /// Relays that rejected the event (with reasons).
    pub rejected_by: Vec<(String, String)>,
    /// Relays that failed to respond.
    pub failed: Vec<String>,
}

/// The id names the event, the relays are URLs and a rejection's reason is the
/// relay's own text: only how many relays answered each way renders, bucketed
/// (Rule 15).
impl std::fmt::Debug for PublishResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublishResult")
            .field("accepted_by", &bucket(self.accepted_by.len()))
            .field("rejected_by", &bucket(self.rejected_by.len()))
            .field("failed", &bucket(self.failed.len()))
            .finish_non_exhaustive()
    }
}

/// Outcome of a per-relay event fetch.
///
/// Distinguishes a relay that answered our connection (`responded == true`,
/// even when it returned zero events) from one we could not reach
/// (`responded == false`). The WebSocket handshake is the definitive
/// "reachable" signal: a relay that completes the handshake within the
/// connection timeout is counted as responded, regardless of how many
/// events it then returns. This lets a caller report an accurate
/// reached/unreached tally instead of a single merged result that hides
/// which relays were contacted.
///
/// `responded` is a transport-level signal (reachable), not proof the relay
/// answered the specific query: because connections are pooled across calls,
/// a relay reachable on a prior call may report `responded` even if its
/// socket has since gone half-open. This is the accepted, documented
/// trade-off for a simple, truthful "reachable" count. Whether the relay
/// answered THIS query is a different fact, and it has its own field —
/// [`drained`](Self::drained).
#[derive(Clone)]
pub struct RelayFetchOutcome {
    /// The relay URL that was queried.
    pub relay_url: String,
    /// Whether the relay completed the WebSocket handshake (it was reachable).
    pub responded: bool,
    /// Whether this relay stated it had served everything it stores for this
    /// filter: it sent NIP-01 `EOSE` for this REQ, and every event it sent
    /// before that reached us.
    ///
    /// The ONLY evidence a page is whole. `events` alone cannot say: a
    /// delivery cut off part-way — by the fetch timeout, a dropped socket, a
    /// `CLOSED`, or our own intake cap — is byte-for-byte a complete short
    /// answer. A caller that advances a cursor over a page must gate that
    /// advance on this flag; a page without it may be a prefix of an unknown
    /// whole, and treating it as the whole silently drops the remainder.
    pub drained: bool,
    /// Whether the relay ended this REQ with a `CLOSED` refusing the read
    /// itself (`auth-required:` or `restricted:`): it serves the filter only
    /// to a NIP-42-authenticated reader. The publish client never
    /// authenticates (Security Rule 16); an own-inbox read
    /// (`RelayManager::read_own_inbox_per_relay`) does, and is `refused` only
    /// when the relay still refused it. Never `true` with `drained`; the
    /// relay's text is not kept.
    pub refused: bool,
    /// Events fetched from this relay (empty unless `responded`), each at most
    /// once and ordered NEWEST FIRST by `created_at`, ties broken by id.
    ///
    /// The order is this device's, not the relay's: a caller that resolves an
    /// ambiguity positionally would otherwise be resolving it by whatever order
    /// the relay chose to deliver in.
    pub events: Vec<Event>,
}

/// The relay renders as a per-process handle, so two outcomes stay apart in a
/// failed assertion; the events carry keys, ids and content, so only their
/// count's bucket renders (Rule 15).
impl std::fmt::Debug for RelayFetchOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayFetchOutcome")
            .field(
                "relay",
                &log_alias::relay(log_alias::RelayUrl(&self.relay_url)),
            )
            .field("responded", &self.responded)
            .field("drained", &self.drained)
            .field("refused", &self.refused)
            .field("events", &bucket(self.events.len()))
            .finish()
    }
}

/// How one relay answered a read of the user's own inbox (`kind:1059`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxRead {
    /// It ended the read with `EOSE`: what it holds for this account, it sent.
    Served,
    /// It refused the read: after this device answered its NIP-42 challenge,
    /// or refused that answer, or asked for one and sent no challenge. An
    /// invitation stored there is not read from it.
    Refused,
    /// It was reached but did not finish its answer.
    Incomplete,
    /// It could not be reached.
    Unreached,
}

impl RelayFetchOutcome {
    /// This answer as a read of the user's own inbox.
    #[must_use]
    pub const fn inbox_read(&self) -> InboxRead {
        if self.drained {
            InboxRead::Served
        } else if self.refused {
            InboxRead::Refused
        } else if self.responded {
            InboxRead::Incomplete
        } else {
            InboxRead::Unreached
        }
    }
}

impl PublishResult {
    /// Returns true if at least one relay accepted the event.
    #[must_use]
    pub const fn is_success(&self) -> bool {
        !self.accepted_by.is_empty()
    }

    /// Returns the number of successful relays.
    #[must_use]
    pub const fn success_count(&self) -> usize {
        self.accepted_by.len()
    }

    /// Returns the total number of relays attempted.
    #[must_use]
    pub const fn total_attempted(&self) -> usize {
        self.accepted_by.len() + self.rejected_by.len() + self.failed.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELAY: &str = "wss://relay-canary7f3a.example.com/inbox";
    const RELAY_TEXT: &str = "blocked: canary7f3a said no";

    #[test]
    fn publish_result_debug_redacts_the_event_the_relays_and_their_text() {
        let event_id = EventId::from_byte_array([0x5a; 32]);
        let result = PublishResult {
            event_id,
            accepted_by: vec![RELAY.to_owned()],
            rejected_by: vec![(
                "wss://second-canary.example.net".to_owned(),
                RELAY_TEXT.to_owned(),
            )],
            failed: vec!["wss://third-canary.example.org".to_owned()],
        };
        assert!(
            format!("{result:?}").contains(r#"accepted_by: "1", rejected_by: "1", failed: "1""#)
        );
        crate::assert_debug_redacted!(
            result,
            "PublishResult",
            &[
                &event_id.to_hex(),
                RELAY,
                "second-canary.example.net",
                "third-canary.example.org",
                RELAY_TEXT,
            ]
        );
    }

    #[test]
    fn relay_fetch_outcome_debug_redacts_the_relay_and_the_events() {
        use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind};
        let keys = Keys::generate();
        let event = EventBuilder::new(Kind::TextNote, "canary note 7f3a")
            .finalize(&keys)
            .expect("sign");
        let outcome = RelayFetchOutcome {
            relay_url: RELAY.to_owned(),
            responded: true,
            drained: true,
            refused: false,
            events: vec![event.clone()],
        };
        assert!(format!("{outcome:?}").contains("events: \"1\""));
        crate::assert_debug_redacted!(
            outcome,
            "RelayFetchOutcome",
            &[
                RELAY,
                "relay-canary7f3a.example.com",
                &event.id.to_hex(),
                &event.pubkey.to_hex(),
                "canary note 7f3a",
            ]
        );
    }

    #[test]
    fn only_an_eose_serves_an_inbox_read_and_only_a_gating_close_refuses_one() {
        let answer = |responded, drained, refused| RelayFetchOutcome {
            relay_url: String::new(),
            responded,
            drained,
            refused,
            events: Vec::new(),
        };
        assert_eq!(answer(true, true, false).inbox_read(), InboxRead::Served);
        assert_eq!(answer(true, false, true).inbox_read(), InboxRead::Refused);
        assert_eq!(
            answer(true, false, false).inbox_read(),
            InboxRead::Incomplete
        );
        assert_eq!(
            answer(false, false, false).inbox_read(),
            InboxRead::Unreached
        );
    }

    #[test]
    fn relay_status_variants() {
        assert_eq!(RelayStatus::Disconnected, RelayStatus::Disconnected);
        assert_eq!(RelayStatus::Connecting, RelayStatus::Connecting);
        assert_eq!(RelayStatus::Connected, RelayStatus::Connected);

        let failed = RelayStatus::Failed {
            reason: "test".to_string(),
        };
        if let RelayStatus::Failed { reason } = failed {
            assert_eq!(reason, "test");
        }
    }

    #[test]
    fn publish_result_is_success_with_accepted() {
        let result = PublishResult {
            event_id: EventId::from_byte_array([0; 32]),
            accepted_by: vec!["wss://relay.example.com".to_string()],
            rejected_by: vec![],
            failed: vec![],
        };
        assert!(result.is_success());
        assert_eq!(result.success_count(), 1);
        assert_eq!(result.total_attempted(), 1);
    }

    #[test]
    fn publish_result_not_success_when_empty() {
        let result = PublishResult {
            event_id: EventId::from_byte_array([0; 32]),
            accepted_by: vec![],
            rejected_by: vec![("wss://relay.com".to_string(), "rejected".to_string())],
            failed: vec!["wss://fail.com".to_string()],
        };
        assert!(!result.is_success());
        assert_eq!(result.success_count(), 0);
        assert_eq!(result.total_attempted(), 2);
    }
}
