//! Core data types carried by the live-sync engine.
//!
//! [`LiveSyncEvent`] is what the engine emits on its broadcast bus (and, at
//! the FFI boundary, what is mapped to `FfiRelayEvent`). It carries decrypted
//! content and relay-public identifiers, so its `Debug` impl is hand-written
//! to be **presence-only** (no coordinates, group-id bytes, message content,
//! or JSON) per Security Rule 8.

/// A non-content lifecycle / status signal emitted by the engine.
///
/// Mirrors the FFI `FfiSyncStatusReason` (M3c); kept as a closed enum so a raw
/// error string never reaches the UI (Security Rule 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatusReason {
    /// The engine is establishing relay connections.
    Connecting,
    /// The receive plane is serving: all required relays are connected at
    /// session start, **and** — emitted again later — a REQ this device had lost
    /// is live once more.
    ///
    /// The second meaning is what pairs with [`Self::RelayError`]. A relay
    /// `CLOSED` emits `RelayError`; when the repair puts that REQ back on the
    /// wire, this is the recovery signal, so a consumer showing "sharing may be
    /// paused" on the error has something to clear it on. Without it that banner
    /// would stand indefinitely, because the repair is otherwise silent.
    Connected,
    /// A relay dropped and the engine is re-establishing it.
    Reconnecting,
    /// A relay is disconnected.
    Disconnected,
    /// An incoming group message could not be processed (no cursor advance).
    Unprocessable,
    /// An inbox (gift-wrap) processing step failed.
    InboxError,
    /// A relay-level operation failed.
    RelayError,
    /// A live-sync session was started.
    SessionStarted,
    /// A live-sync session was stopped.
    SessionStopped,
    /// The session resumed from background.
    BackgroundResumed,
    /// The session is paused between background bursts: no standing REQ, no
    /// socket.
    ///
    /// Emitted ONCE per ENTRY into that state, by both things that produce it:
    /// a deliberate pause, and a burst open that failed after `connect()` and
    /// therefore put the radio back itself. It is a state, never a fault — a
    /// consumer must not stamp a "disconnected since" from it. The per-relay
    /// [`Self::Disconnected`] transitions a pause necessarily produces are
    /// suppressed while paused for the same reason: a burst interval can be as
    /// long as the receive-silence threshold, so a health model fed those
    /// transitions would confirm a relay outage on a deliberate pause. The
    /// `Reconnecting`/`Connected` churn each burst produces is harmless and
    /// expected.
    Paused,
    /// The engine refused a kind-445 for a local resource bound and recorded
    /// it for a refetch by id, which only the catch-up sweep performs; the
    /// consumer runs one rather than leaving the object to the next resume.
    RefetchOwed,
}

/// An event emitted by the engine onto its internal broadcast bus.
///
/// The bus is consumed by the FFI `live_events` stream (M3c) and, internally,
/// by the settle/health machinery. `Debug` is presence-only.
#[derive(Clone, PartialEq, Eq)]
pub enum LiveSyncEvent {
    /// A decrypted location for a circle.
    Location {
        /// The circle's pseudonymous `nostr_group_id` (NOT the MLS group id).
        nostr_group_id: Vec<u8>,
        /// Sender's hex-encoded Nostr public key.
        sender_pubkey: String,
        /// Decrypted location content (JSON).
        content: String,
        /// The relay-public `created_at` of the source event (seconds).
        event_created_at_secs: i64,
    },
    /// A group membership / epoch update — the roster changed and the change is
    /// already applied locally. A UI-only signal: the consumer just refreshes;
    /// it owes no publish (every commit is the runtime's to send).
    GroupUpdate {
        /// The circle's pseudonymous `nostr_group_id`.
        nostr_group_id: Vec<u8>,
    },
    /// A raw gift-wrapped invitation (kind 1059). The engine never unwraps it;
    /// the consumer unwraps via `process_gift_wrapped_invitation`.
    ///
    /// # No wrapper timestamp
    ///
    /// The wrapper's `created_at` is deliberately NOT carried. Its only consumer
    /// was a sync-cursor advance, and it is an unauthenticated field on an event
    /// anyone who knows the recipient's (public) npub can mint — see
    /// [`super::anchor::InboxAnchor`]. The inbox cursor is advanced in-Rust from
    /// the inbox REQ's own local open time, redeemed on that REQ's `EOSE`.
    Welcome {
        /// The raw kind:1059 event JSON.
        gift_wrap_json: String,
    },
    /// A circle that cannot recover on its own and needs a re-invite.
    ///
    /// A TERMINAL verdict about ONE circle, and the only event on this bus that
    /// is. It means: this device holds group state no code path will move again,
    /// so waiting cannot help and neither can a retry — the circle has to be
    /// re-created. A consumer may therefore offer a destructive repair on it,
    /// which is exactly why nothing transient may ever be spelled this way.
    ///
    /// One thing produces it: the ENGINE reported the group `Unrecoverable`
    /// (`GroupUnrecoverable` →
    /// [`crate::nostr::mls::types::LocationMessageResult::Unrecoverable`]); it
    /// clears only when this device joins a replacement Welcome (a re-invite).
    ///
    /// # What it is NOT
    ///
    /// Not a relay outage ([`SyncStatusReason::RelayError`] /
    /// [`SyncStatusReason::Disconnected`]), not a pause
    /// ([`SyncStatusReason::Paused`]), not a message that could not be applied
    /// ([`SyncStatusReason::Unprocessable`]), and above all not a future-epoch
    /// backlog: convergence drains that on its own, and Rule 12 forbids
    /// treating legitimate offline backlog as a fault. Each of those clears by
    /// itself; this one does not, and telling a user to re-create a working
    /// circle is worse than telling them nothing.
    ///
    /// Repeats, and a consumer must treat it as idempotent per circle rather than
    /// counting it: the engine-reported source emits once per inbound event that
    /// carries the verdict, and the deferral source re-emits on every FOREGROUND
    /// re-anchor that still finds the state — so a consumer that missed the first
    /// one is not left blind. There is no paired clearing event: the state ends
    /// only when the circle is re-created or left, which removes the circle this
    /// names, or when a re-invite's Welcome is joined, which the circle's next
    /// read shows.
    GroupUnrecoverable {
        /// The circle's pseudonymous `nostr_group_id` (NOT the MLS group id).
        nostr_group_id: Vec<u8>,
    },
    /// A non-content status / lifecycle signal.
    Status {
        /// The closed status reason.
        reason: SyncStatusReason,
    },
    /// A drive of the live plane's own met a refusal every relay that
    /// answered blamed on this device's clock, and none took the commit: the
    /// evidence the clock check reads, never the relays' words.
    ClockRejected {
        /// Which way the relays said the clock is off.
        complaint: crate::relay::clock_skew::DeviceClockComplaint,
    },
    /// A relay has acknowledged a change of this device's since an outcome or
    /// this event last said so, and no hold of the live plane's own has a
    /// refusal over the clock to say instead: what ends an earlier
    /// [`Self::ClockRejected`].
    ChangeNewlyAccepted,
}

impl std::fmt::Debug for LiveSyncEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // `event_created_at_secs` goes with the rest: an absolute receive
            // instant on a location path is a position in this user's day
            // (Rule 15), and nothing reads it off a rendering.
            Self::Location { .. } => f
                .debug_struct("Location")
                .field("nostr_group_id", &"<redacted>")
                .field("sender_pubkey", &"<redacted>")
                .field("content", &"<redacted>")
                .field("event_created_at_secs", &"<redacted>")
                .finish(),
            Self::GroupUpdate { .. } => f
                .debug_struct("GroupUpdate")
                .field("nostr_group_id", &"<redacted>")
                .finish(),
            Self::Welcome { .. } => f
                .debug_struct("Welcome")
                .field("gift_wrap_json", &"<redacted>")
                .finish(),
            Self::GroupUnrecoverable { .. } => f
                .debug_struct("GroupUnrecoverable")
                .field("nostr_group_id", &"<redacted>")
                .finish(),
            Self::Status { reason } => f.debug_struct("Status").field("reason", reason).finish(),
            Self::ClockRejected { complaint } => f
                .debug_struct("ClockRejected")
                .field("complaint", complaint)
                .finish(),
            Self::ChangeNewlyAccepted => f.write_str("ChangeNewlyAccepted"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Sentinels that MUST NOT appear in any Debug output (Security Rule 8).
    const SECRET_CONTENT: &str = "SECRET_COORDS_48.0N_11.0E";
    const SENDER_PK: &str = "deadbeefcafef00d";
    const GIFTWRAP_JSON: &str = "SECRET_GIFTWRAP_JSON";

    #[test]
    fn live_sync_event_debug_redacts_every_variant() {
        let group_id = vec![0xAB, 0xCD, 0xEF];

        let location = LiveSyncEvent::Location {
            nostr_group_id: group_id.clone(),
            sender_pubkey: SENDER_PK.to_string(),
            content: SECRET_CONTENT.to_string(),
            event_created_at_secs: 1234,
        };
        let group_update = LiveSyncEvent::GroupUpdate {
            nostr_group_id: group_id.clone(),
        };
        let unrecoverable = LiveSyncEvent::GroupUnrecoverable {
            nostr_group_id: group_id,
        };
        let welcome = LiveSyncEvent::Welcome {
            gift_wrap_json: GIFTWRAP_JSON.to_string(),
        };
        let status = LiveSyncEvent::Status {
            reason: SyncStatusReason::Connected,
        };

        for ev in [&location, &group_update, &welcome, &status, &unrecoverable] {
            let dbg = format!("{ev:?}");
            assert!(!dbg.contains(SECRET_CONTENT), "leaked content: {dbg}");
            assert!(!dbg.contains(SENDER_PK), "leaked sender pubkey: {dbg}");
            assert!(!dbg.contains(GIFTWRAP_JSON), "leaked gift-wrap json: {dbg}");
            assert!(!dbg.contains("abcdef"), "leaked group id bytes: {dbg}");
            assert!(!dbg.contains("ABCDEF"), "leaked group id bytes: {dbg}");
        }

        // The receive instant goes with the rest: a per-location arrival time is
        // a position in the sender's day (Rule 15). Only the variant and the
        // closed status enum still render.
        assert!(
            !format!("{location:?}").contains("1234"),
            "the event's `created_at` must not render"
        );
        assert!(format!("{group_update:?}").starts_with("GroupUpdate"));
        assert!(format!("{status:?}").contains("Connected"));
        assert_eq!(
            format!("{:?}", LiveSyncEvent::ChangeNewlyAccepted),
            "ChangeNewlyAccepted"
        );
        crate::assert_debug_redacted!(
            location,
            "LiveSyncEvent",
            marker = "Location",
            &[SECRET_CONTENT, SENDER_PK, "abcdef"]
        );
    }
}
