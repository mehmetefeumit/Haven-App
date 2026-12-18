//! The in-process relay every binary and fixture in this crate stands on.
//!
//! nostr-sdk 0.45's [`LocalRelay`] enforces limits `nostr-relay-builder` 0.44
//! did not have, and the lanes and tests graded against this crate were
//! written against a relay without them. [`builder`] lifts every one its
//! builder can lift, and [`store`] turns off the store's NIP-62 handling.
//!
//! # What no option reaches
//!
//! These differ from 0.44 whatever the builder is given:
//!
//! * an `EVENT` of kind 13, 9734, 22242, 24242 or 27235, a kind-1059 one
//!   without exactly one `p` tag, and one already expired are answered
//!   `OK false` with a `blocked:` reason (0.44 accepted the first two and
//!   refused the third as `error:`);
//! * an event whose NIP-40 expiration has passed since it was stored is left
//!   out of a `REQ`'s answer and of a NIP-77 set (the store still holds it);
//! * of two replaceable or addressable events with one `created_at` the lower
//!   id is kept and the other refused (0.44 kept whichever came last);
//! * a connection's allowance of 60 events a minute refills only over a whole
//!   second between two of its events (0.44 also refilled one being refused);
//! * an `AUTH` answer must carry the relay's own `ws://<ip>:<port>` in its
//!   `relay` tag, so a client that dialled it by another name or through a
//!   proxy is refused (the relay challenges only for a NIP-70 protected
//!   event);
//! * a `limit` above [`FILTER_LIMIT`] is served as [`FILTER_LIMIT`], and a
//!   filter naming more ids than that with no `limit` is answered `CLOSED`;
//! * a text frame that is not a client message is answered `NOTICE` and the
//!   connection stays open;
//! * a connection whose live subscriptions fall more than 1024 events behind
//!   has each of them `CLOSED`;
//! * a TCP connection that has not finished the WebSocket handshake in 10 s
//!   is dropped, and at most 128 may be mid-handshake at once.

use std::num::NonZeroUsize;

use nostr_memory::builder::MemoryDatabaseBuilder;
use nostr_memory::MemoryDatabase;
use nostr_sdk::local_relay::{LocalRelay, LocalRelayBuilder};

/// What a `REQ` filter with neither `limit` nor `ids` is served at most:
/// 0.44's `default_filter_limit`, which Haven's catch-up page size equals.
pub const FILTER_LIMIT: usize = 500;

/// Events the default store keeps before it evicts the oldest: 0.44's default.
const STORE_CAPACITY: NonZeroUsize = NonZeroUsize::new(75_000).unwrap();

/// tungstenite's default frame ceiling, which is what 0.44 accepted with.
const MAX_FRAME_BYTES: usize = 16 << 20;

/// A relay builder that behaves as `nostr-relay-builder` 0.44's default did,
/// as far as [the module](self) says it can.
#[must_use]
pub fn builder() -> LocalRelayBuilder {
    LocalRelay::builder()
        .database(store().max_events(STORE_CAPACITY).build())
        .max_filter_limit(FILTER_LIMIT)
        .max_websocket_message_size(MAX_FRAME_BYTES)
        .max_event_size(usize::MAX)
        .max_filters_per_req(usize::MAX)
        .max_subscription_bytes(usize::MAX)
        .max_negentropy_subscriptions(usize::MAX)
        .max_negentropy_items(usize::MAX)
        .queries_per_minute(u32::MAX)
        .auth_events_per_minute(u32::MAX)
        .messages_per_minute(u32::MAX)
}

/// The store [`builder`] gives its relay, unbounded until told otherwise.
///
/// NIP-62 is off: 0.44's store kept a kind-62 event as any other, and with it
/// on one such event would erase its author's events from the relay.
#[must_use]
pub fn store() -> MemoryDatabaseBuilder {
    MemoryDatabase::builder().process_nip62(false)
}
