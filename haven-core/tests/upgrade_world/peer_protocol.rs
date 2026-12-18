//! What `examples/release_peer.rs` prints on stdout, as JSON, for
//! `examples/mixed_version_exchange.rs` to read.
//!
//! This is the wire between releases: a peer built from an older tag speaks
//! the version of this file that tag carries, so a field is never renamed,
//! removed or given another meaning, and a new one is optional.
//!
//! Both sides admit an event as the app's relay boundary does, with
//! `Event::verify()`. No kind-444 rumor is exchanged: a rumor is unsigned and
//! is never handed to it (Security Rules 3, 16).

#![allow(dead_code)]

use serde::{Deserialize, Serialize};

/// A fix as the peer's own location parser read it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct Point {
    pub latitude: f64,
    pub longitude: f64,
}

/// One result an ingest handed back.
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Taken {
    /// A location that decrypted; `point` is `None` when its payload did not
    /// parse as a location.
    Location {
        sender: String,
        epoch: u64,
        point: Option<Point>,
    },
    GroupUpdate,
    Invalidated,
    Unrecoverable,
    Other,
    /// The event failed `Event::verify()`, its id or its signature, so the
    /// app's relay boundary (`src/relay/verified.rs`) would have dropped it;
    /// it was not taken in, and is the event's only result.
    Unverified,
}

/// A row of the peer's last-known store: the pin its map shows.
#[derive(Serialize, Deserialize, Debug)]
pub struct Pinned {
    pub sender: String,
    pub point: Point,
}

/// What `receive` printed: each event's results, in the order given, and the
/// circle as the peer holds it afterwards.
#[derive(Serialize, Deserialize, Debug)]
pub struct Received {
    pub taken: Vec<Vec<Taken>>,
    pub epoch: u64,
    /// Sorted.
    pub roster: Vec<String>,
    /// Sorted.
    pub relays: Vec<String>,
    /// Read at the last event's instant.
    pub last_known: Vec<Pinned>,
}

/// What `relays` printed: the commit the change made, whether a relay
/// acknowledged it, and the epoch it left the peer at.
#[derive(Serialize, Deserialize, Debug)]
pub struct Changed {
    pub confirmed: bool,
    pub commit: Option<nostr::prelude::Event>,
    pub epoch: u64,
}

/// `result`'s value, or a panic naming `what` alone: an error's rendering
/// can quote what it was decoding, and that holds keys, ids and fixes
/// (Security Rule 15).
pub fn or_fail<T, E>(result: Result<T, E>, what: &str) -> T {
    result.unwrap_or_else(|_| panic!("{what}"))
}
