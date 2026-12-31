//! Relay manager for Nostr event publishing and subscription.
//!
//! This module provides a relay manager that handles all communication
//! with Nostr relays via direct WSS connections.
//!
//! # Security Model
//!
//! - **WSS Only**: Plaintext ws:// connections are rejected

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
#[cfg(debug_assertions)]
use std::sync::OnceLock;
use std::time::Duration;

use cgka_traits::app_components::{is_loopback_host, is_public_ip};
use cgka_traits::engine::KeyPackage;
use cgka_traits::TransportEndpoint;
use futures::StreamExt;
use nostr::message::MachineReadablePrefix;
#[cfg(debug_assertions)]
use nostr::prelude::Url;
use nostr::prelude::{
    ClientMessage, Event, EventId, Filter, Kind, PublicKey, RelayMessage, RelayUrl, SubscriptionId,
    Timestamp,
};
// The pool's own per-socket status, aliased because `super::types` exports a
// Haven `RelayStatus` of its own (the UI-facing one).
use nostr_sdk::prelude::{
    Client, EventSendStatus, NotificationStreamWithGaps, Output, Relay, RelayNotification,
    RelayOptions, RelayStatus as PoolRelayStatus, ReqExitPolicy, ReqTarget, SleepWhenIdle,
    SubscribeAutoCloseOptions, SyncDirection, SyncOptions,
};
use transport_nostr_adapter::parse_nip65_relay_set;
use transport_nostr_peeler::NostrTransportEvent;
use url::Host;

use super::clock_skew;
use super::discovery::discovery_relays;
use super::error::{InvalidUrlReason, RelayError, RelayResult};
use super::fanout::{InboxLookup, MemberFound, ReinviteLookup};
use super::identity::{with_identity_relay, AuthTracker, AuthVerdict, AUTH_WAIT};
use super::maintenance::key_package::{
    is_pre_migration_key_package_of, key_package_from_event, kp_event_d_tag, KeyPackageCandidate,
};
use super::nip42::Nip42Signer;
use super::types::{PublishResult, RelayConnectionStatus, RelayFetchOutcome, RelayStatus};
use super::url_norm;
use super::verified::{verified_client, VerifiedOptions};
use crate::circle::MemberKeyPackage;
use crate::log_alias::{self, bucket, RelayUrl as AliasRelayUrl};
use crate::nostr::mls::types::KeyPackageAdmissionRule;
use crate::validation::parse_public_key;

/// Default timeout for relay operations.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Ceiling on how many events ONE per-relay REQ may take in from a filter that
/// names no `limit` of its own.
///
/// Rule 12: a relay must not be able to make a single fetch unbounded in memory.
/// Every filter Haven builds carries a `limit`, and that limit is the cap
/// whenever it is present; this is only the fail-safe for one that does not.
/// Overflowing the cap stops the read WITHOUT an `EOSE`, so the page comes back
/// `drained == false` and no caller may treat it as the relay's whole answer.
const MAX_EVENTS_PER_UNLIMITED_REQ: usize = 1_000;

/// Process-static opt-in for plaintext `ws://` URLs targeting loopback /
/// emulator-host aliases. Set once via [`allow_ws_loopback_for_test`] in
/// debug builds and never observable in release (the sibling stub returns
/// `Err`).
///
/// `OnceLock<()>` gives install-once semantics — a second call returns an
/// error rather than silently re-arming the flag — and atomic reads with no
/// extra synchronisation in the validator hot path.
/// Gated behind `#[cfg(debug_assertions)]` so the static itself is not
/// emitted into release binaries — the release [`allow_ws_loopback_for_test`]
/// stub never touches it, and the release [`is_allowed_ws_loopback`] stub
/// returns `false` unconditionally without reading it.
#[cfg(debug_assertions)]
static ALLOW_WS_LOOPBACK_FOR_TEST: OnceLock<()> = OnceLock::new();

/// Hosts considered safe for plaintext `ws://` when the
/// [`ALLOW_WS_LOOPBACK_FOR_TEST`] flag is installed.
///
/// * `localhost` / `127.0.0.1` / `::1` — IPv4/IPv6 loopback.
/// * `10.0.2.2` — Android emulator's alias for the host's `127.0.0.1`. The
///   AVD cannot reach external networks via this address, so it is
///   semantically loopback even though it is not in `127.0.0.0/8`.
///
/// Any other host (including `0.0.0.0`, private LAN ranges, public FQDNs)
/// is rejected even with the test flag installed. Keeping this list short
/// and explicit guards against a misconfigured
/// `--dart-define=HAVEN_E2E_RELAY=ws://relay.example/` leaking events to a
/// real relay.
///
/// Gated behind `#[cfg(debug_assertions)]` so the literal hostnames
/// (notably `10.0.2.2`, the Android-emulator host-loopback alias) do not
/// end up in the release binary's `.rodata`. Their presence would be a
/// fingerprintable test-mode artifact in shipping `.so`s. Release builds
/// don't need this list — the sibling [`is_allowed_ws_loopback`] release
/// stub always returns `false`.
#[cfg(debug_assertions)]
const TEST_LOOPBACK_HOSTS: &[&str] = &["localhost", "127.0.0.1", "::1", "10.0.2.2"];

/// A user's NIP-65 relay list (kind 10002), split by marker.
///
/// No `Debug`: every field is a relay URL (Security Rule 15).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Nip65Relays {
    /// Where the user reads: unmarked and `read` entries.
    pub read: Vec<String>,
    /// Where the user writes, so where others fetch the user's events —
    /// `KeyPackage`s included: unmarked and `write` entries.
    pub write: Vec<String>,
}

/// Most relays Haven takes from ONE other account's relay list (10002 or 10050).
///
/// The list is that account's to write and every entry is a socket this device
/// opens. MDK bounds a relay route at the same number (`transport-nostr`
/// `MAX_RELAY_ENDPOINTS_PER_ROUTE`; `transport-nostr-peeler`
/// `MAX_WELCOME_RELAYS`).
const MAX_FOREIGN_LIST_RELAYS: usize = 16;

/// Timeout for waiting for relay WebSocket connections to establish.
pub const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);

/// The `limit` of an invitation read's one REQ to a relay
/// ([`RelayManager::read_own_inbox_per_relay`]), the background poll's and
/// the invitations page's alike.
///
/// Anyone who knows the npub can store gift
/// wraps addressed to it at whatever `created_at` they like, and NIP-59
/// backdates a genuine one at random, so what pushes a Welcome out of the read
/// is more wraps in the lookback window than one REQ is served: this many, or
/// fewer where the relay caps a REQ lower. The relay-plane matrix's
/// `REQ-1059-P` bound.
pub const OWN_INBOX_READ_CAP: usize = 1_000;

/// Maximum number of attempts (initial try + retries) for [`RelayManager::publish_event`].
///
/// The first publish after a cold start — e.g. the app foregrounds and the
/// previous WebSocket was closed on background — races the 5 s connection
/// handshake against the per-event `OK` acknowledgement. When the handshake
/// loses that race the relay never acknowledges in time, `accepted_by` comes
/// back empty, and the event (a welcome, a relay-removal scrub) is silently
/// dropped. Retrying re-drives
/// [`RelayManager::add_relays_and_connect`] — a fast no-op once the socket is
/// warm — and republishes the **same** event id, which relays dedupe by id, so
/// the retry is idempotent and lands on the now-established connection.
///
/// This ladder is worth its cost precisely for what it carries: an event the
/// runtime has no record of, which nothing re-sends once this call gives up. A
/// kind 445 or a gift wrap never comes here — each leaves only through the
/// runtime's transport (Security Rule 13).
///
/// Worst case (a genuinely unreachable relay): ~3 × (`CONNECTION_TIMEOUT` +
/// `DEFAULT_TIMEOUT`) + 2 × `PUBLISH_RETRY_BACKOFF` ≈ 49 s before
/// `AllRelaysFailed` surfaces.
const MAX_PUBLISH_ATTEMPTS: u32 = 3;

/// Backoff between [`RelayManager::publish_event`] attempts.
///
/// Short enough to keep worst-case publish latency bounded, long enough to
/// let an in-flight WebSocket handshake finish before the next attempt sends
/// into it.
const PUBLISH_RETRY_BACKOFF: Duration = Duration::from_secs(2);

/// Maximum attempts (initial try + one retry) for
/// [`RelayManager::publish_profile_event`].
///
/// Shorter than [`MAX_PUBLISH_ATTEMPTS`], because the two paths fail
/// differently. What that ladder carries is lost when it gives up. A profile
/// publish is idempotent and durable — the edit stays in the local outbox and
/// is re-published by the ordinary foreground/resume triggers — so a long
/// in-call ladder buys nothing except a user watching a spinner. One retry
/// still covers the case the ladder exists for (a cold socket losing the race
/// against the first ack).
const PROFILE_PUBLISH_MAX_ATTEMPTS: u32 = 2;

/// Backoff between [`RelayManager::publish_profile_event`] attempts.
///
/// A second is enough for a handshake that was already in flight to complete,
/// and it is a second the user spends in front of a "syncing" line.
const PROFILE_PUBLISH_RETRY_BACKOFF: Duration = Duration::from_secs(1);

/// Per-relay bound on waiting for ONE relay's `OK` acknowledgement.
///
/// Handed to the send as its own wait for the `OK` ([`send_to_one`]), so the
/// per-relay cost is a number this module chose. Worst case for one attempt
/// is therefore `CONNECTION_TIMEOUT` (5 s) + this (6 s) = 11 s, and the full
/// ladder is `2 × 11 + PROFILE_PUBLISH_RETRY_BACKOFF` ≈ 23 s — roughly half
/// what [`MAX_PUBLISH_ATTEMPTS`] costs.
///
/// [`write_event`] reads the `OK` itself, so the SDK's NIP-42 re-send never
/// runs here, and this bound covers the write and the `OK` together.
const PROFILE_PUBLISH_ACK_TIMEOUT: Duration = Duration::from_secs(6);

/// Per-relay bound on ONE relay's `OK` for [`RelayManager::offer_event_to`]:
/// the profile plane's.
pub const OFFER_ACK_TIMEOUT: Duration = PROFILE_PUBLISH_ACK_TIMEOUT;

/// Per-relay bound on ONE relay's `OK` for a kind-445 LOCATION publish.
///
/// Tighter again than the profile plane's window. With the connect it bounds
/// one relay's attempt at `CONNECTION_TIMEOUT` + this = 10 s of radio — the
/// number that decides how long one location tick keeps the modem awake.
///
/// Cutting at five seconds does not un-send the event: a relay that acks at
/// six has stored it, Haven simply records that relay as silent. If no relay
/// acked, the circle stays due and the next tick sends a fresh event; if one
/// did, the late relay's copy is an extra archive.
pub(super) const LOCATION_ACK_WINDOW: Duration = Duration::from_secs(5);

/// The longest one location send holds the radio: the connect and the
/// acknowledgement window, once. What a location's record must have left
/// before its expiration for a send to be begun.
pub const LOCATION_SEND_MS: u64 =
    (CONNECTION_TIMEOUT.as_secs() + LOCATION_ACK_WINDOW.as_secs()) * 1_000;
const _: () = assert!(
    LOCATION_ACK_WINDOW.as_millis() < DEFAULT_TIMEOUT.as_millis(),
    "a location's window must stay tighter than a change's, or a silent relay \
     holds the radio for a fix the next tick supersedes",
);

/// How long a publish socket may sit idle before the pool closes it.
///
/// The SDK polls once a minute from inside the connection task
/// (`SLEEP_INTERVAL`, counted from the connect) and closes a socket it finds
/// idle this long, so an idle socket lasts at least this value after its last
/// send and at most a minute more: 10 to 70 s.
const PUBLISH_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// The options every relay in the publish pool is registered with.
///
/// This pool is a *burst* pool: it connects, sends, collects the `OK`s and then
/// has nothing to say until the next location tick, key-package rotation or
/// profile save — nothing here holds a standing REQ. So `ping(false)` removes a
/// keepalive frame that keeps nothing alive (~65 radio wakes an hour, one per
/// relay per 55 s), and `sleep_when_idle` lets the socket close between bursts
/// instead of being held open for the same reason.
///
/// `reconnect(false)` is not optional once sleeping is on: the idle monitor
/// runs only while a connection is up, so a relay that DROPS while
/// reconnection is enabled never reaches `Sleeping` — it retries forever,
/// waking the radio for a relay nobody is publishing to. Neither option can
/// strand a publish: every send path re-drives
/// [`RelayManager::add_relays_and_connect`], where a dial wakes a `Sleeping`
/// relay and one whose connection ended is replaced by a fresh object, inside
/// the caller's own wake.
///
/// Both are options of the relay object, fixed when it is built: adding a URL
/// the pool already holds changes neither (pinned by
/// `a_second_add_of_the_same_url_never_restores_ping`). Every path registers
/// through [`fresh_publish_target`].
///
/// The ENGINE pool (`live_sync::session::build_engine_client`) deliberately does
/// NOT get these options: it holds standing REQs, so its socket carries no other
/// traffic and a ping-less NAT drop there would be silent until the 15-minute
/// health tick.
pub(super) fn publish_relay_options() -> RelayOptions {
    RelayOptions::default()
        .ping(false)
        .reconnect(false)
        .sleep_when_idle(SleepWhenIdle::Enabled {
            timeout: PUBLISH_POOL_IDLE_TIMEOUT,
        })
}

/// Whether a relay object has had a connection end or a dial fail, or is
/// shut down or banned: `Idle` with reconnection off, `Shutdown`, `Banned`,
/// and `Disconnected`, which only a reconnecting relay reads.
///
/// An `Idle` object can be dialled again, and when it is the SDK writes every
/// frame queued on it while it was down and re-sends every REQ still
/// registered on it. So an ended object is never dialled: it is dropped and a
/// fresh one registered ([`fresh_publish_target`]). `Sleeping` is not ended:
/// the publish pool closed that socket itself and a send wakes it. A status
/// this build does not know reads as ended.
#[must_use]
pub(super) const fn has_ended(status: PoolRelayStatus) -> bool {
    !matches!(
        status,
        PoolRelayStatus::Initialized
            | PoolRelayStatus::Connecting
            | PoolRelayStatus::Connected
            | PoolRelayStatus::Sleeping
    )
}

/// Whether a status a relay announces while a read waits on it says the
/// read's connection is gone. A status this build does not know reads as
/// gone.
const fn connection_over(status: PoolRelayStatus) -> bool {
    !matches!(
        status,
        PoolRelayStatus::Initialized | PoolRelayStatus::Connecting | PoolRelayStatus::Connected
    )
}

/// Drops `relay` from the publish pool, whatever it is doing.
///
/// Shut down first: a clone of the object another call still holds can then
/// never dial it again, so nothing queued on it can leave later (tracker
/// T-SDK-RESIDUALS). The pool's
/// entry for its URL goes only if it has ended too, which `relay` now has:
/// a fresh object another caller registered there since normally stays in
/// use.
pub(super) async fn drop_publish_target(client: &Client, relay: &Relay) {
    relay.shutdown();
    if let Ok(Some(held)) = client.relay(relay.url()).await {
        if has_ended(held.status()) {
            held.shutdown();
            let _ = client.remove_relay(held.url()).force().await;
        }
    }
}

/// The publish pool's relay object for `url`, registered with
/// [`publish_relay_options`] and not dialled: the one it holds, or a fresh one
/// when it holds none or holds one that [`has_ended`]. `None` when the pool
/// refuses the registration.
pub(super) async fn fresh_publish_target(client: &Client, url: &RelayUrl) -> Option<Relay> {
    if let Ok(Some(relay)) = client.relay(url).await {
        if !has_ended(relay.status()) {
            return Some(relay);
        }
        drop_publish_target(client, &relay).await;
    }
    let added = client.add_relay(url).opts(publish_relay_options()).await;
    let Ok(newly_added) = added else {
        // The reason is the pool's own prose and can quote the URL, so only
        // the failure's presence is logged (Security Rule 15).
        log::debug!(
            "[RelayManager] add_relay {} failed",
            log_alias::relay(AliasRelayUrl(url.as_str()))
        );
        return None;
    };
    log::debug!(
        "[RelayManager] add_relay {}: newly_added={newly_added}",
        log_alias::relay(AliasRelayUrl(url.as_str()))
    );
    client.relay(url).await.ok().flatten()
}

/// Disconnects from every relay of a publish pool and drops them: every send
/// path registers what it needs again.
///
/// Never kept: a relay object whose connection ended is not dialled again
/// ([`has_ended`]). The `disconnect` first ends every in-flight wait, so the
/// removal's write lock is not queued behind a full `OK` timeout.
pub(super) async fn close_pool(client: &Client) {
    client.disconnect().await;
    let _ = client.remove_all_relays().force().await;
}

/// Every relay of `client`'s pool, and whether it is connected.
pub(super) async fn statuses(client: &Client) -> Vec<RelayConnectionStatus> {
    let relays = client.relays().await;
    relays
        .into_iter()
        .map(|(url, relay)| RelayConnectionStatus {
            url: url.to_string(),
            status: if relay.status().is_connected() {
                RelayStatus::Connected
            } else {
                RelayStatus::Disconnected
            },
            last_seen: None,
        })
        .collect()
}

/// Runs an idempotent publish `attempt` up to `max_attempts` times,
/// returning the first result for which [`PublishResult::is_success`] holds.
///
/// Retries on BOTH a transport error (`Err`) and a "relays reached but none
/// acknowledged" outcome (`Ok` with empty `accepted_by`), because a cold
/// connection surfaces as the latter. Sleeps `backoff` between attempts (never
/// after the last). When every attempt fails the most recent error is
/// returned, defaulting to [`RelayError::AllRelaysFailed`] when the last
/// attempt produced a non-accepting `Ok` — preserving the historical contract
/// that a fully-unacknowledged publish is an `AllRelaysFailed` error.
///
/// The send logic is injected as a closure (receiving the zero-based attempt
/// index) so the retry policy is unit tested without a live relay.
///
/// # Device-clock rejections are not collapsed
///
/// A non-accepting `Ok` used to be flattened to a bare
/// [`RelayError::AllRelaysFailed`], discarding the per-relay reasons entirely.
/// That is where a fast-clock failure went silent: the relay had *said* the
/// timestamp was out of range, and no layer above the retry loop could ever
/// learn it. Now the reasons are classified
/// ([`clock_skew::classify_publish_outcome`]) and, when the clock is the
/// stated cause, surfaced as [`RelayError::DeviceClockRejected`].
///
/// When *every* relay that answered blamed the clock the loop also stops
/// early: a retry re-offers the same signed event with the same `created_at`,
/// so it is provably hopeless, and spending two more radio round trips on it
/// only drains a device that is already failing to share location. That
/// holds however old the event is; `age_secs` — how long ago it was signed,
/// read when a refusal is classified — decides only whether the refusal is
/// said to be about this device's clock ([`clock_skew::on_this_clock`]).
async fn publish_with_retry<F, Fut>(
    max_attempts: u32,
    backoff: Duration,
    age_secs: impl Fn() -> u64,
    mut attempt: F,
) -> RelayResult<PublishResult>
where
    F: FnMut(u32) -> Fut,
    Fut: std::future::Future<Output = RelayResult<PublishResult>>,
{
    let attempts = max_attempts.max(1);
    let mut last_err = RelayError::AllRelaysFailed;
    for i in 0..attempts {
        match attempt(i).await {
            Ok(result) if result.is_success() => return Ok(result),
            // Relays reached but none acknowledged. Classify BEFORE collapsing
            // so the one actionable diagnosis the relays offered survives.
            Ok(result) => {
                let accepted = result.is_success();
                let hopeless = clock_skew::publish_retry_is_hopeless(accepted, &result.rejected_by);
                // Preserve the historical contract that a fully unacknowledged
                // publish with no stated cause is `AllRelaysFailed`.
                last_err = RelayError::AllRelaysFailed;
                if let Some(complaint) =
                    clock_skew::classify_publish_outcome(accepted, &result.rejected_by)
                        .and_then(|complaint| clock_skew::on_this_clock(complaint, age_secs()))
                {
                    log::warn!(
                        "[RelayManager] publish rejected on timestamp grounds \
                         (device clock {}); not retrying={hopeless}",
                        complaint.wire_token(),
                    );
                    last_err = RelayError::DeviceClockRejected { complaint };
                }
                if hopeless {
                    return Err(last_err);
                }
            }
            Err(e) => last_err = e,
        }
        if i + 1 < attempts {
            tokio::time::sleep(backoff).await;
        }
    }
    Err(last_err)
}

/// What ONE relay did with a harvested publish, before it is folded into a
/// [`PublishResult`].
///
/// The third case is the one the pooled send cannot express and the profile
/// plane needs: a relay that neither accepted nor refused, because it never
/// answered. Its ladder retries on it.
enum AckOutcome {
    /// The relay returned `OK true`.
    Accepted,
    /// The relay returned `OK false`. Its reason is carried for
    /// [`clock_skew::classify_publish_outcome`] and never rendered.
    Refused(String),
    /// No `OK` inside the ack bound: silence, a socket that went away, a
    /// write the pool never confirmed, or a relay that was not in the pool.
    Unanswered,
}

/// What ONE relay did with [`RelayManager::offer_event_to`]. Fieldless but for
/// the clock verdict: the relay's own words never leave the call (Rule 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAck {
    /// The relay returned `OK true`, `duplicate:` included.
    Accepted,
    /// The relay returned `OK false`; `clock` is what that refusal said about
    /// this device's clock ([`clock_skew::on_this_clock`]).
    Refused {
        /// The refusal's clock complaint, when it is about this clock.
        clock: Option<clock_skew::DeviceClockComplaint>,
    },
    /// No `OK` within the bound: not connected, the socket went away, or
    /// silence.
    Unanswered,
}

/// What ONE relay did with an `EVENT` frame [`write_event`] handed its relay
/// object. No formatter: an answer carries the relay's own text.
pub(super) enum Written {
    /// The pool never confirmed the frame written: the object was not
    /// connected, or the write did not finish within the bound. An object
    /// the frame may be queued on is shut down, so no later step writes it;
    /// part or all of it may already be out.
    Unconfirmed,
    /// Written whole, and no `OK` naming the event within the bound.
    Unanswered,
    /// The relay's `OK` for the event: whether it accepted, and its message,
    /// which is never logged (Security Rule 15).
    Answered(bool, String),
}

/// Ends its relay object for good unless disarmed, also when the write's
/// future is dropped.
struct Spend<'a> {
    relay: &'a Relay,
    armed: bool,
}

impl Drop for Spend<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.relay.shutdown();
        }
    }
}

/// Writes `event` to `relay`, connected, and waits for the `OK` naming it,
/// `bound` in all.
///
/// The pool's confirmation of the write is waited for, not assumed: a frame
/// only queued on a relay object has not left, and a dial of that object
/// would write it after its caller was told otherwise. So every way out
/// before the confirmation ends the object ([`Spend`]), and an object that
/// reads `Connected` while nothing serves it costs the one write that finds
/// it. A relay that took the frame and says nothing keeps its socket.
pub(super) async fn write_event(relay: &Relay, event: &Event, bound: Duration) -> Written {
    use std::future::IntoFuture;

    // Subscribed before the write, so the `OK` cannot be missed; the status
    // is read after, because a connection that ended before the stream
    // began would say so to nobody.
    let heard = relay.notifications().with_gaps();
    if !relay.status().is_connected() {
        return Written::Unconfirmed;
    }
    let mut spend = Spend { relay, armed: true };
    let sent = relay
        .send_msg(ClientMessage::Event(Cow::Borrowed(event)))
        .wait_until_sent(bound)
        .into_future();
    answer_to(event.id, sent, heard, bound, &mut spend.armed).await
}

/// What the relay answered the frame `sent` writes, as `heard` tells it,
/// waiting no longer than `bound`. `unwritten` is cleared when the write is
/// confirmed.
async fn answer_to<E, G>(
    id: EventId,
    sent: impl std::future::Future<Output = Result<(), E>>,
    heard: impl futures::Stream<Item = Result<RelayNotification, G>>,
    bound: Duration,
    unwritten: &mut bool,
) -> Written {
    use futures::FutureExt;
    use tokio::task::coop::unconstrained;

    let sent = sent.fuse();
    let ends = tokio::time::sleep(bound).fuse();
    futures::pin_mut!(sent, heard, ends);
    loop {
        futures::select_biased! {
            sent = sent => {
                if sent.is_err() {
                    break;
                }
                *unwritten = false;
            }
            notification = heard.next().fuse() => match notification {
                Some(Ok(RelayNotification::Message { message })) => {
                    if let RelayMessage::Ok { event_id, status, message } = message.as_ref() {
                        if *event_id == id {
                            // The pool confirms a write before it reads the
                            // answer, but this task can be shown the answer
                            // first: the write is asked about once more,
                            // outside the scheduler's budget.
                            if *unwritten {
                                match unconstrained(sent.as_mut()).now_or_never() {
                                    Some(Ok(())) => *unwritten = false,
                                    Some(Err(_)) => break,
                                    None => {}
                                }
                            }
                            // An `OK` read before the frame was written
                            // whole is not an answer to it.
                            if !*unwritten {
                                return Written::Answered(*status, message.to_string());
                            }
                        }
                    }
                }
                Some(Ok(RelayNotification::RelayStatus { status })) if connection_over(status) => {
                    break;
                }
                // A notification lost to a gap may have been the `OK`: one
                // never read leaves the frame unanswered.
                Some(_) => {}
                None => break,
            },
            () = ends => break,
        }
    }
    if *unwritten {
        Written::Unconfirmed
    } else {
        Written::Unanswered
    }
}

/// Sends `event` to ONE relay and waits at most `bound` for that relay's `OK`.
///
/// The unit the profile plane's fan-outs are built from: only `OK true` is
/// [`AckOutcome::Accepted`] and only `OK false` [`AckOutcome::Refused`];
/// everything else [`write_event`] reports is [`AckOutcome::Unanswered`],
/// because a relay that never answered did not refuse.
///
/// A URL missing from the pool is `Unanswered` rather than an error:
/// [`RelayManager::add_relays_and_connect`] logs and swallows a failed
/// registration, so a URL can legitimately not be there, and that is this
/// relay's outcome — never a verdict on the publish.
async fn send_to_one(
    client: &Client,
    url: &RelayUrl,
    event: &Event,
    bound: Duration,
) -> (String, AckOutcome) {
    let Ok(Some(relay)) = client.relay(url).await else {
        return (url.to_string(), AckOutcome::Unanswered);
    };
    let outcome = match write_event(&relay, event, bound).await {
        Written::Answered(true, _) => AckOutcome::Accepted,
        Written::Answered(false, reason) => AckOutcome::Refused(reason),
        Written::Unconfirmed | Written::Unanswered => AckOutcome::Unanswered,
    };
    (url.to_string(), outcome)
}

/// Interprets ONE harvested profile-publish attempt for [`publish_with_retry`].
///
/// A harvest is a verdict only when every relay answered. `failed` holds the
/// relays that did not — an ack timeout, or a handle missing from the pool —
/// and about those this attempt learned nothing whatsoever.
///
/// That distinction is load-bearing because of how the retry loop gives up
/// early: [`clock_skew::publish_retry_is_hopeless`] reads `rejected_by` alone,
/// so an attempt whose ONLY answers came from clock-blaming relays reads as
/// provably hopeless even when another relay simply never spoke. It is not: the
/// silent relay may accept on the next attempt, and no relay ever judged this
/// event's timestamp on its behalf. Reporting that shape as an error keeps the
/// retry alive and keeps the clock verdict for the case where every relay
/// really did answer.
fn profile_attempt_outcome(result: PublishResult) -> RelayResult<PublishResult> {
    if result.is_success() || result.failed.is_empty() {
        return Ok(result);
    }
    // A fixed literal, not the silent relays' count: `Timeout`'s payload is
    // excluded from both renderings and no caller reads it, so a formatted count
    // would be an allocation nothing can observe — and one more place a
    // magnitude could leak from later (Security Rule 15).
    Err(RelayError::Timeout(
        "relays did not answer the publish".to_string(),
    ))
}

/// Manager for Nostr relay connections.
///
/// The `RelayManager` handles all communication with Nostr relays
/// using direct WSS connections via nostr-sdk.
///
/// # Example
///
/// ```rust,ignore
/// use haven_core::relay::RelayManager;
///
/// let manager = RelayManager::new();
///
/// // Publish an event
/// let result = manager.publish_event(&event, &relays).await?;
/// ```
pub struct RelayManager {
    /// The nostr-sdk client.
    client: Client,
    /// What a publish reads an event's age off ([`SecondsClock`]).
    clock: SecondsClock,
}

/// Unix seconds now, as a publish reads off it how long ago an event was
/// signed ([`clock_skew::on_this_clock`]): the device's clock, or one a test
/// sets.
type SecondsClock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn device_clock() -> SecondsClock {
    Arc::new(|| nostr::prelude::Timestamp::now().as_secs())
}

/// How long ago `event` was signed by `clock`, read each time it is asked.
fn age_on<'a>(clock: &'a SecondsClock, event: &Event) -> impl Fn() -> u64 + 'a {
    let signed_at = event.created_at.as_secs();
    move || clock().saturating_sub(signed_at)
}

/// What [`RelayManager::neg_probe_ids`] heard from one relay. No formatter:
/// it holds event ids.
#[cfg(feature = "test-utils")]
pub enum NegProbe {
    /// The ids the relay reported for the window.
    Ids(HashSet<EventId>),
    /// The relay refused NIP-77 outright.
    Unsupported,
    /// No answer in time, a socket that went away, or a refusal of this one
    /// session.
    NoAnswer,
}

impl RelayManager {
    /// Creates a new relay manager.
    ///
    /// The client holds no signer and is told never to answer a NIP-42
    /// challenge: an answer would be the identity key's signature over a
    /// relay's challenge, on a socket that carries a circle's routing id. A
    /// challenged connection writes no `AUTH` frame
    /// (`the_publish_client_answers_no_nip42_challenge`), and no source but
    /// `verified::identity_client` may install a signer
    /// (`scripts/ci/check_engine_client_options.sh` check 11).
    #[must_use]
    pub fn new() -> Self {
        Self {
            client: verified_client(VerifiedOptions::default(), None),
            clock: device_clock(),
        }
    }

    /// The publish client: what `runtime_transport`'s constructor is handed,
    /// so the runtime's sends ride this pool and pass its admission policy
    /// (Security Rule 16).
    #[must_use]
    pub(crate) const fn publish_client(&self) -> &Client {
        &self.client
    }

    /// Drops `url`'s relay object from the publish pool
    /// ([`drop_publish_target`]): the next send to it registers a fresh one.
    pub(crate) async fn drop_target(&self, url: &RelayUrl) {
        if let Ok(Some(relay)) = self.client.relay(url).await {
            drop_publish_target(&self.client, &relay).await;
        }
    }

    /// [`Self::new`] reading every event's age off a clock that always says
    /// `now_secs`.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn at_for_test(now_secs: u64) -> Self {
        Self {
            clock: Arc::new(move || now_secs),
            ..Self::new()
        }
    }

    /// Refuses an event that has a durable record of its sending: the runtime's
    /// transport is its only sender on any publish pool
    /// ([`owns_event`](crate::nostr::mls::owns_event)).
    fn refuse_fanout_owned(event: &Event) -> RelayResult<()> {
        if crate::nostr::mls::owns_event(&event.id, event.kind) {
            return Err(RelayError::FanoutOwned);
        }
        Ok(())
    }

    /// Adds relays and connects only to the specified ones.
    ///
    /// Dials each URL's own relay object, never the pool, so no relay the
    /// pool already holds is reconnected, which would leak connection
    /// metadata to unrelated relay operators.
    ///
    /// Takes the [`Client`] by reference (rather than `&self`) so the
    /// publish retry path can drive it from a closure that owns a cheap
    /// `Client` clone without borrowing the manager across `await` points.
    async fn add_relays_and_connect(client: &Client, relay_urls: &[RelayUrl]) {
        // Connect to all relays in parallel (each has CONNECTION_TIMEOUT)
        let connect_futures = relay_urls
            .iter()
            .map(|url| Self::connect_one(client, url, CONNECTION_TIMEOUT));
        futures::future::join_all(connect_futures).await;
    }

    /// Registers `url` in the publish pool and dials it within `bound`:
    /// whether it is connected.
    async fn connect_one(client: &Client, url: &RelayUrl, bound: Duration) -> bool {
        let connected = match fresh_publish_target(client, url).await {
            Some(relay) => relay.try_connect().timeout(bound).await.is_ok(),
            None => false,
        };
        if connected {
            log::debug!(
                "[RelayManager] connected to {}",
                log_alias::relay(AliasRelayUrl(url.as_str()))
            );
        } else {
            log::debug!(
                "[RelayManager] failed to connect to {}",
                log_alias::relay(AliasRelayUrl(url.as_str()))
            );
        }
        connected
    }

    /// Publishes an event to the specified relays, with a retry ladder.
    ///
    /// The path for a signed event the runtime has no record of: the
    /// relay-removal scrub and the `KeyPackage` slot retraction. Each is lost
    /// for good if this call gives up, so they pay [`MAX_PUBLISH_ATTEMPTS`]. The
    /// account's own `KeyPackage` and relay lists are not among them: every
    /// maintenance pass re-checks each relay and offers them once where they
    /// are missing ([`offer_event_to`](Self::offer_event_to)). A commit, a proposal, a
    /// location or a Welcome never comes here: each leaves only through the
    /// runtime's transport, and an event a record holds is refused (Security
    /// Rule 13).
    ///
    /// Returns a [`PublishResult`] indicating which relays accepted or
    /// rejected the event.
    ///
    /// # Arguments
    ///
    /// * `event` - The signed Nostr event to publish
    /// * `relays` - List of relay URLs (must be wss://)
    ///
    /// # Errors
    ///
    /// Returns an error if all relays reject the event or connection fails.
    pub async fn publish_event(
        &self,
        event: &Event,
        relays: &[String],
    ) -> RelayResult<PublishResult> {
        Self::refuse_fanout_owned(event)?;
        // Validate relay URLs (must be wss://)
        let relay_urls = Self::validate_relay_urls(relays)?;

        log::debug!(
            "[RelayManager] publish_event: sending kind {} to {} relay(s)",
            event.kind.as_u16(),
            bucket(relay_urls.len())
        );

        // Retry the connect+send a bounded number of times so the first
        // publish after a cold start (foreground resume / fresh process)
        // is not silently dropped when the WebSocket handshake loses the
        // race against the per-event OK ack. Each attempt owns cheap clones
        // (the `Client` is internally `Arc`-backed) so the retry closure
        // does not borrow `self` across `await` points. Republishing the
        // same event id is idempotent — relays dedupe by id.
        let client = self.client.clone();
        publish_with_retry(
            MAX_PUBLISH_ATTEMPTS,
            PUBLISH_RETRY_BACKOFF,
            age_on(&self.clock, event),
            move |attempt| {
                let client = client.clone();
                let relay_urls = relay_urls.clone();
                let event = event.clone();
                async move {
                    if attempt > 0 {
                        log::debug!("[RelayManager] publish_event: retry attempt {attempt}");
                    }
                    Self::try_publish_once(&client, &relay_urls, &event).await
                }
            },
        )
        .await
    }

    /// Performs a single connect-and-publish attempt.
    ///
    /// Returns `Ok` with a [`PublishResult`] that may be unsuccessful
    /// (empty `accepted_by`) when the relays were reached but none
    /// acknowledged in time; the caller's retry loop treats that the same
    /// as a transport error. Returns `Err` on a publish timeout or a
    /// transport-level send error.
    async fn try_publish_once(
        client: &Client,
        relay_urls: &[RelayUrl],
        event: &Event,
    ) -> RelayResult<PublishResult> {
        // Add relays, connect, and wait for WebSocket handshakes.
        Self::add_relays_and_connect(client, relay_urls).await;

        let sent = tokio::time::timeout(
            DEFAULT_TIMEOUT,
            client
                .send_event(event)
                .to(relay_urls)
                .ok_timeout(DEFAULT_TIMEOUT),
        )
        .await;
        Self::publish_result(event, sent)
    }

    /// What one pooled send came to, as [`Self::try_publish_once`] returns it.
    fn publish_result(
        event: &Event,
        sent: Result<
            Result<Output<EventId, EventSendStatus>, nostr_sdk::error::Error>,
            tokio::time::error::Elapsed,
        >,
    ) -> RelayResult<PublishResult> {
        let send_result = sent
            .map_err(|_| {
                log::warn!(
                    "[RelayManager] publish_event: timed out after {}s",
                    DEFAULT_TIMEOUT.as_secs()
                );
                RelayError::Timeout("Event publish timed out".to_string())
            })?
            .map_err(|e| {
                // The type only: a pool error's prose quotes relay URLs and the
                // relay's own refusal text (Security Rule 15 / Rule 8).
                log::debug!("[RelayManager] publish_event: send_event failed");
                RelayError::Publish(e.to_string())
            })?;
        log::debug!(
            "[RelayManager] publish_event: success={}, failed={}",
            bucket(send_result.success.len()),
            bucket(send_result.failed.len())
        );
        for url in send_result.failed.keys() {
            // The relay's own words are remote-authored prose, so the handle
            // says WHICH relay failed and nothing says what it claimed.
            log::debug!(
                "[RelayManager] publish_event: relay {} failed",
                log_alias::relay(AliasRelayUrl(url.as_str()))
            );
        }

        Ok(PublishResult {
            event_id: event.id,
            accepted_by: send_result
                .success
                .keys()
                .map(ToString::to_string)
                .collect(),
            rejected_by: send_result
                .failed
                .into_iter()
                .map(|(url, error)| (url.to_string(), error))
                .collect(),
            failed: Vec::new(),
        })
    }

    /// Publishes a public-profile event, harvesting EVERY relay's answer.
    ///
    /// The sibling of [`publish_event`](Self::publish_event) for the profile
    /// plane. It differs in the two ways that plane needs:
    ///
    /// * **Every relay's outcome is reported.** The returned [`PublishResult`]
    ///   partitions the relay set into accepted / refused / unanswered, so a
    ///   caller can tell a full publish from a partial one and keep the edit
    ///   pending until it is fully covered: a profile edit that landed on two
    ///   of eight relays is still invisible to most peers reading it.
    /// * **A shorter, tighter ladder.** Each relay's ack is bounded by
    ///   [`PROFILE_PUBLISH_ACK_TIMEOUT`] and the ladder by
    ///   [`PROFILE_PUBLISH_MAX_ATTEMPTS`], because a user is waiting on this and
    ///   the edit is durable if it fails.
    ///
    /// Retries re-send the SAME signed event, which relays dedupe by id, and can
    /// never re-send to a relay that already accepted: any acceptance ends the
    /// ladder ([`publish_with_retry`] returns on the first successful result).
    ///
    /// # Errors
    ///
    /// Returns an error when no relay accepted after the full ladder: the
    /// per-relay reasons where every relay answered (including
    /// [`RelayError::DeviceClockRejected`]), or a timeout when one or more
    /// relays never answered.
    pub async fn publish_profile_event(
        &self,
        event: &Event,
        relays: &[String],
    ) -> RelayResult<PublishResult> {
        Self::refuse_fanout_owned(event)?;
        let relay_urls = Self::validate_relay_urls(relays)?;

        log::debug!(
            "[RelayManager] publish_profile_event: sending kind {} to {} relay(s)",
            event.kind.as_u16(),
            bucket(relay_urls.len())
        );

        let client = self.client.clone();
        publish_with_retry(
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            PROFILE_PUBLISH_RETRY_BACKOFF,
            age_on(&self.clock, event),
            move |attempt| {
                let client = client.clone();
                let relay_urls = relay_urls.clone();
                let event = event.clone();
                async move {
                    if attempt > 0 {
                        log::debug!(
                            "[RelayManager] publish_profile_event: retry attempt {attempt}"
                        );
                    }
                    let harvested = Self::try_publish_once_harvesting(
                        &client,
                        &relay_urls,
                        &event,
                        PROFILE_PUBLISH_ACK_TIMEOUT,
                    )
                    .await;
                    profile_attempt_outcome(harvested)
                }
            },
        )
        .await
    }

    /// Offers a public-profile event to `relays` once, each relay sent the
    /// moment its own connect succeeds, and harvests every relay's answer.
    ///
    /// The sync pass's send. One relay's slow handshake holds back no other
    /// relay, and a relay whose connect failed is never sent (it is
    /// unanswered, not refused). There is no in-call retry: the cold-socket
    /// race the [`publish_profile_event`](Self::publish_profile_event) ladder
    /// covers cannot occur once each send follows its own connect, and the
    /// outbox's persisted ladder owns every retry.
    ///
    /// # Errors
    ///
    /// Only before any relay is dialled: an event the runtime has a record of
    /// sending, a Welcome included, or a relay URL that may not be dialled. Otherwise always `Ok`, even when no
    /// relay accepted.
    pub async fn offer_profile_event(
        &self,
        event: &Event,
        relays: &[String],
    ) -> RelayResult<PublishResult> {
        Self::refuse_fanout_owned(event)?;
        let relay_urls = Self::validate_relay_urls(relays)?;
        log::debug!(
            "[RelayManager] offer_profile_event: sending kind {} to {} relay(s)",
            event.kind.as_u16(),
            bucket(relay_urls.len())
        );
        Ok(Self::offer_harvest(
            &self.client,
            &relay_urls,
            event,
            CONNECTION_TIMEOUT,
            PROFILE_PUBLISH_ACK_TIMEOUT,
        )
        .await)
    }

    /// Offers `event` to ONE relay once, after its own connect, and reports
    /// what that relay did ([`SendAck`]): the own-event planes (kinds 30443,
    /// 10002 and 10050), which show the user each relay's answer.
    ///
    /// Only an `OK false` is [`SendAck::Refused`]; a failed connect, a write
    /// the pool never confirmed, a socket that went away mid-wait and silence
    /// past `ack` are all [`SendAck::Unanswered`], because a relay that never
    /// answered did not refuse ([`write_event`]). The relay's text is read
    /// for a clock complaint here and dropped (Rules 8, 15). No in-call
    /// retry: the send follows its own connect, so the cold-socket race
    /// [`MAX_PUBLISH_ATTEMPTS`] covers cannot occur, and the next maintenance
    /// pass owns every retry.
    ///
    /// # Errors
    ///
    /// Only before the relay is dialled: an event the runtime has a record of
    /// sending, a Welcome included, or a relay URL that may not be dialled.
    pub async fn offer_event_to(
        &self,
        event: &Event,
        target: &str,
        ack: Duration,
    ) -> RelayResult<SendAck> {
        Self::refuse_fanout_owned(event)?;
        let url = Self::validate_single_relay_url(target)?;
        if !Self::connect_one(&self.client, &url, CONNECTION_TIMEOUT).await {
            return Ok(SendAck::Unanswered);
        }
        let Ok(Some(relay)) = self.client.relay(&url).await else {
            return Ok(SendAck::Unanswered);
        };
        Ok(match write_event(&relay, event, ack).await {
            Written::Answered(true, _) => SendAck::Accepted,
            Written::Answered(false, reason) => SendAck::Refused {
                clock: clock_skew::classify_clock_refusal(&reason).and_then(|complaint| {
                    clock_skew::on_this_clock(complaint, age_on(&self.clock, event)())
                }),
            },
            Written::Unconfirmed | Written::Unanswered => SendAck::Unanswered,
        })
    }

    /// Per relay concurrently: connect within `connect`, then send and wait
    /// `ack` for its `OK`.
    async fn offer_harvest(
        client: &Client,
        relay_urls: &[RelayUrl],
        event: &Event,
        connect: Duration,
        ack: Duration,
    ) -> PublishResult {
        let offers = relay_urls.iter().map(|url| async move {
            if !Self::connect_one(client, url, connect).await {
                return (url.to_string(), AckOutcome::Unanswered);
            }
            send_to_one(client, url, event, ack).await
        });
        Self::fold_harvest(event, futures::future::join_all(offers).await)
    }

    /// Performs a single connect-and-publish attempt that waits for EVERY
    /// relay's acknowledgement, each bounded independently by `ack_timeout`.
    ///
    /// Never returns an error: a relay's failure is that relay's outcome, and
    /// folding it into the result rather than propagating it is the whole point
    /// — one unreachable relay must not discard the acks the others gave.
    ///
    /// `ack_timeout` is a parameter so a test can prove the harvest against a
    /// hung relay without spending [`PROFILE_PUBLISH_ACK_TIMEOUT`] in
    /// wall-clock time.
    ///
    /// # Why not the pooled send
    ///
    /// [`Self::try_publish_once`]'s send returns one merged output in which a
    /// relay that never answered and one that refused are the same thing.
    async fn try_publish_once_harvesting(
        client: &Client,
        relay_urls: &[RelayUrl],
        event: &Event,
        ack_timeout: Duration,
    ) -> PublishResult {
        // Add relays, connect, and wait for WebSocket handshakes.
        Self::add_relays_and_connect(client, relay_urls).await;

        let sends = relay_urls
            .iter()
            .map(|url| send_to_one(client, url, event, ack_timeout));
        Self::fold_harvest(event, futures::future::join_all(sends).await)
    }

    /// Folds each relay's [`AckOutcome`] into a [`PublishResult`].
    fn fold_harvest(event: &Event, outcomes: Vec<(String, AckOutcome)>) -> PublishResult {
        let mut accepted_by = Vec::new();
        let mut rejected_by = Vec::new();
        let mut failed = Vec::new();
        for (url, outcome) in outcomes {
            match outcome {
                AckOutcome::Accepted => accepted_by.push(url),
                AckOutcome::Refused(reason) => rejected_by.push((url, reason)),
                AckOutcome::Unanswered => failed.push(url),
            }
        }

        // Counts only: which relays a device publishes to is itself linkable
        // metadata and a refusal is remote prose (Rule 8), so neither a URL nor
        // a reason is logged here (matching the per-relay fetch probe).
        log::debug!(
            "[RelayManager] publish harvest: accepted={}, refused={}, silent={}",
            bucket(accepted_by.len()),
            bucket(rejected_by.len()),
            bucket(failed.len())
        );

        PublishResult {
            event_id: event.id,
            accepted_by,
            rejected_by,
            failed,
        }
    }

    /// Publishes an event in the background without waiting for relay acknowledgment.
    ///
    /// Spawns a `tokio::spawn` task to perform the publish. Failures are
    /// logged but not returned to the caller. Suitable only for an event a
    /// periodic timer re-sends.
    ///
    /// # Errors
    ///
    /// Returns an error only if relay URL validation fails (before spawning).
    pub fn publish_event_background(&self, event: Event, relays: &[String]) -> RelayResult<()> {
        Self::refuse_fanout_owned(&event)?;
        let relay_urls = Self::validate_relay_urls(relays)?;
        let client = self.client.clone();

        tokio::spawn(async move {
            Self::add_relays_and_connect(&client, &relay_urls).await;

            // Publish with timeout
            match tokio::time::timeout(
                DEFAULT_TIMEOUT,
                client
                    .send_event(&event)
                    .to(&relay_urls)
                    .ok_timeout(DEFAULT_TIMEOUT),
            )
            .await
            {
                Ok(Ok(result)) => {
                    log::debug!(
                        "[RelayManager] background publish: {} accepted, {} failed",
                        bucket(result.success.len()),
                        bucket(result.failed.len())
                    );
                }
                Ok(Err(_)) => {
                    log::debug!("[RelayManager] background publish failed");
                }
                Err(_) => {
                    log::debug!("[RelayManager] background publish timed out");
                }
            }
        });

        Ok(())
    }

    /// Gets the relay connection status for all connected relays.
    pub async fn get_relay_status(&self) -> Vec<RelayConnectionStatus> {
        statuses(&self.client).await
    }

    /// Fetches events matching the given filter from relays.
    ///
    /// Performs a one-shot fetch of events matching the filter,
    /// waiting for responses from all relays or until timeout.
    ///
    /// # Arguments
    ///
    /// * `filter` - Nostr filter for the query
    /// * `relays` - List of relay URLs to query
    /// * `timeout` - Optional timeout (defaults to 10 seconds)
    ///
    /// # Errors
    ///
    /// Returns an error if fetching fails.
    pub async fn fetch_events(
        &self,
        filter: Filter,
        relays: &[String],
        timeout: Option<Duration>,
    ) -> RelayResult<Vec<Event>> {
        let relay_urls = Self::validate_relay_urls(relays)?;

        // Add relays, connect, and wait for WebSocket handshakes
        Self::add_relays_and_connect(&self.client, &relay_urls).await;

        // Fetch events with timeout
        let timeout_duration = timeout.unwrap_or(DEFAULT_TIMEOUT);

        let targets = relay_urls.iter().map(|url| (url, [filter.clone()]));
        // The stream's default exit policy closes each REQ at its EOSE, and
        // dropping the stream closes whatever is still open.
        let mut stream = self
            .client
            .stream_events(ReqTarget::manual(targets))
            .timeout(timeout_duration)
            .await
            .map_err(|e| {
                log::debug!("[RelayManager] fetch_events failed");
                RelayError::Fetch(e.to_string())
            })?;

        // One relay's error ends that relay's part and no other's. Ordered
        // and de-duplicated as the SDK orders events: newest first.
        let mut events = BTreeSet::new();
        while let Some((_, served)) = stream.next().await {
            if let Ok(event) = served {
                events.insert(event);
            }
        }
        Ok(events.into_iter().collect())
    }

    /// Extracts the dialable relay URLs from `"relay"` tags — the
    /// `["relay", "<url>"]` format of the kind-10050 inbox list — capped: see
    /// [`retain_dialable_foreign_relays`]. Tracker `T-INBOX-LIST-PARSE`.
    fn extract_relay_tag_urls(tags: &nostr::prelude::Tags) -> Vec<String> {
        retain_dialable_foreign_relays(tags.iter().filter_map(|tag| {
            let values = tag.as_slice();
            (values.len() >= 2 && values[0] == "relay").then(|| values[1].as_str())
        }))
    }

    /// Fetches a user's relay list for the given event kind.
    ///
    /// Queries the discovery plane
    /// ([`discovery_relays`][crate::relay::discovery::discovery_relays]) for
    /// the user's replaceable relay list event and extracts `wss://` URLs
    /// from `"relay"` tags. This resolves *another* user's relays by bare
    /// pubkey without ever publishing the local user's own list.
    ///
    /// # Errors
    ///
    /// Returns an error if the pubkey is invalid or fetching fails.
    async fn fetch_relay_list(&self, pubkey: &str, kind: Kind) -> RelayResult<Vec<String>> {
        let pk = parse_public_key(pubkey).ok_or(RelayError::InvalidPubkey)?;

        let filter = Filter::new().kind(kind).author(pk).limit(1);
        let discovery = discovery_relays();
        let events = self.fetch_events(filter, &discovery, None).await?;

        Ok(Self::newest_authored(events, &pk, kind, |_| true)
            .map_or_else(Vec::new, |list| Self::extract_relay_tag_urls(&list.tags)))
    }

    /// Fetches a user's inbox relay list (kind 10050).
    ///
    /// Returns the relay URLs where the user receives gift-wrapped messages
    /// (NIP-17 / NIP-59). Used as the first tier in the Welcome delivery
    /// cascade per the Marmot Protocol reference implementation.
    ///
    /// # Errors
    ///
    /// Returns an error if the pubkey is invalid or fetching fails.
    pub async fn fetch_inbox_relays(&self, pubkey: &str) -> RelayResult<Vec<String>> {
        self.fetch_relay_list(pubkey, Kind::InboxRelays).await
    }

    /// The relays another account's verified kind-10002 `list` names, split by
    /// direction as MDK reads them ([`parse_nip65_relay_set`]): an unmarked
    /// entry is in both, a `read` or `write` one in its own, and an entry with
    /// any other marker in neither.
    ///
    /// Each direction is kept only where dialable, and capped: see
    /// [`retain_dialable_foreign_relays`]. The write set is where another
    /// user's `KeyPackage` is fetched from (Marmot
    /// `transports/nostr.md:297-302`).
    fn nip65_relays(list: &Event) -> Nip65Relays {
        let Ok(list) = NostrTransportEvent::from_nostr_event(list) else {
            return Nip65Relays::default();
        };
        let listed = parse_nip65_relay_set(&list);
        let dialable = |relays: &[TransportEndpoint]| {
            retain_dialable_foreign_relays(relays.iter().map(|relay| relay.0.as_str()))
        };
        Nip65Relays {
            read: dialable(&listed.read_relays),
            write: dialable(&listed.write_relays),
        }
    }

    /// Fetches a user's NIP-65 relay list (kind 10002) once, split by marker.
    ///
    /// # Errors
    ///
    /// Returns an error if the pubkey is invalid or fetching fails.
    pub async fn fetch_nip65_relay_list(&self, pubkey: &str) -> RelayResult<Nip65Relays> {
        let pk = parse_public_key(pubkey).ok_or(RelayError::InvalidPubkey)?;

        let filter = Filter::new().kind(Kind::RelayList).author(pk).limit(1);

        let discovery = discovery_relays();
        let events = self.fetch_events(filter, &discovery, None).await?;

        Ok(
            Self::newest_authored(events, &pk, Kind::RelayList, |_| true)
                .map(|list| Self::nip65_relays(&list))
                .unwrap_or_default(),
        )
    }

    /// Fetches a user's NIP-65 read-capable relays (kind 10002).
    ///
    /// Used as the second tier in the Welcome delivery cascade when inbox
    /// relays (kind 10050) are unavailable.
    ///
    /// # Errors
    ///
    /// Returns an error if the pubkey is invalid or fetching fails.
    pub async fn fetch_nip65_relays(&self, pubkey: &str) -> RelayResult<Vec<String>> {
        Ok(self.fetch_nip65_relay_list(pubkey).await?.read)
    }

    /// Fetches a user's key package (kind 30443) with no target in mind: every
    /// valid candidate is eligible.
    ///
    /// Test-only, as the two no-target fetches below are: an invite always has
    /// a target, and [`Self::lookup_member_for_invite`] is the one lookup a
    /// shipped build can reach. The tests of author binding, slot supersession
    /// and discovery use these to read selection without a session.
    ///
    /// Resolves the user's NIP-65 write-capable relays (kind 10002) and fetches
    /// from them, falling back to the discovery plane
    /// ([`discovery_relays`][crate::relay::discovery::discovery_relays]) when
    /// that set is empty or holds no usable `KeyPackage`.
    ///
    /// # Arguments
    ///
    /// * `pubkey` - The user's public key (hex or npub)
    ///
    /// # Returns
    ///
    /// The selected `KeyPackage` event ([`Self::pick_keypackage_from_events`]),
    /// or `None` if no tier returned one.
    ///
    /// # Errors
    ///
    /// Returns an error if the pubkey is invalid or fetching fails.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn fetch_keypackage(&self, pubkey: &str) -> RelayResult<Option<Event>> {
        // A failed list is treated as empty so the cascade still reaches the
        // discovery plane instead of aborting.
        let write = self
            .fetch_nip65_relay_list(pubkey)
            .await
            .map(|list| list.write)
            .unwrap_or_default();

        self.fetch_keypackage_with_cascade(pubkey, &write).await
    }

    /// Looks `pubkey` up to invite them into the target whose admission rule is
    /// `admit`, and says whether absence was proven.
    ///
    /// The inviter sequence of Marmot `transports/nostr.md` "Migration from
    /// kind 10051": the account's kind 10050 and 10002 from the read-only
    /// discovery plane, then its `KeyPackage`s from the 10002 write set, then
    /// from discovery when the write set is empty or holds nothing invitable.
    /// The rule is applied to every valid candidate BEFORE they are ranked
    /// ([`Self::pick_keypackage_from_events`]); when nothing is admissible the
    /// best valid candidate, failing that a pre-migration one, is still
    /// [`MemberLookup::Found`], so the caller's admission check can say why.
    ///
    /// Every REQ goes out on one client of its own, shut down before this
    /// returns: the shared pool never collects every invitee's relays, and a
    /// socket it left half-dead cannot answer for a lookup.
    ///
    /// # Errors
    ///
    /// Only for a `pubkey` that does not parse. An unreachable or unfinished
    /// relay is [`MemberLookup::Incomplete`], never an error.
    pub async fn lookup_member_for_invite(
        pubkey: &str,
        admit: &KeyPackageAdmissionRule,
    ) -> RelayResult<MemberLookup> {
        Self::member_lookup(pubkey, Some(admit), None, DEFAULT_TIMEOUT).await
    }

    /// [`Self::lookup_member_for_invite`] with each REQ bounded by
    /// `req_timeout`, so a test of a silent relay does not wait out
    /// [`DEFAULT_TIMEOUT`].
    ///
    /// # Errors
    ///
    /// As [`Self::lookup_member_for_invite`].
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn lookup_member_for_invite_within(
        pubkey: &str,
        admit: &KeyPackageAdmissionRule,
        req_timeout: Duration,
    ) -> RelayResult<MemberLookup> {
        Self::member_lookup(pubkey, Some(admit), None, req_timeout).await
    }

    /// [`Self::lookup_member_for_invite`]'s `KeyPackage` step alone, over a
    /// write set the caller already holds: no relay list is asked for, so the
    /// found member carries `write_relays` and no other list.
    ///
    /// # Errors
    ///
    /// As [`Self::lookup_member_for_invite`].
    #[cfg(feature = "test-utils")]
    pub async fn lookup_key_package_on(
        pubkey: &str,
        write_relays: &[String],
        admit: &KeyPackageAdmissionRule,
    ) -> RelayResult<MemberLookup> {
        Self::member_lookup(pubkey, Some(admit), Some(write_relays), DEFAULT_TIMEOUT).await
    }

    /// Runs the `KeyPackage` discovery cascade with no target in mind: every
    /// valid candidate is eligible.
    ///
    /// # Errors
    ///
    /// Returns an error if the pubkey is invalid.
    #[cfg(any(test, feature = "test-utils"))]
    pub async fn fetch_keypackage_with_cascade(
        &self,
        pubkey: &str,
        write_relays: &[String],
    ) -> RelayResult<Option<Event>> {
        Ok(
            match Self::member_lookup(pubkey, None, Some(write_relays), DEFAULT_TIMEOUT).await? {
                MemberLookup::Found(member) => Some(member.key_package_event),
                MemberLookup::NotFound | MemberLookup::Incomplete => None,
            },
        )
    }

    /// The lookup on a client of its own, shut down on every path.
    async fn member_lookup(
        pubkey: &str,
        admit: Option<&KeyPackageAdmissionRule>,
        write_relays: Option<&[String]>,
        req_timeout: Duration,
    ) -> RelayResult<MemberLookup> {
        let account = parse_public_key(pubkey).ok_or(RelayError::InvalidPubkey)?;
        let lookup = Self::new();
        // Boxed: a lookup holds several relays' answers at once, and every
        // caller's own future would otherwise carry them.
        let found =
            Box::pin(lookup.member_lookup_on(&account, admit, write_relays, req_timeout)).await;
        lookup.shutdown().await;
        found
    }

    /// The lookup's REQs, each through [`Self::fetch_events_per_relay_within`]
    /// so that every relay's answer says whether it was whole. `write_relays`
    /// stands in for the relay lists when the caller already holds them.
    async fn member_lookup_on(
        &self,
        account: &PublicKey,
        admit: Option<&KeyPackageAdmissionRule>,
        write_relays: Option<&[String]>,
        req_timeout: Duration,
    ) -> RelayResult<MemberLookup> {
        let discovery = discovery_relays();
        let (inbox_relays, nip65, lists_answered) = if let Some(write) = write_relays {
            let nip65 = Nip65Relays {
                read: Vec::new(),
                write: write.to_vec(),
            };
            (Vec::new(), nip65, true)
        } else {
            let list = |kind| Filter::new().kind(kind).author(*account).limit(1);
            let (inbox, nip65) = tokio::join!(
                self.fetch_events_per_relay_within(
                    list(Kind::InboxRelays),
                    &discovery,
                    req_timeout
                ),
                self.fetch_events_per_relay_within(list(Kind::RelayList), &discovery, req_timeout),
            );
            let (inbox, nip65) = (inbox?, nip65?);
            let inbox_relays =
                Self::newest_authored(all_events(&inbox), account, Kind::InboxRelays, |_| true)
                    .map_or_else(Vec::new, |list| Self::extract_relay_tag_urls(&list.tags));
            // A relay that connected and stopped short may hold a newer 10002
            // naming other write relays, so it withholds the holders as well.
            let lists_answered = answered_whole(&nip65);
            let nip65 =
                Self::newest_authored(all_events(&nip65), account, Kind::RelayList, |_| true)
                    .map(|list| Self::nip65_relays(&list))
                    .unwrap_or_default();
            (inbox_relays, nip65, lists_answered)
        };

        // `limit(10)`: well above any reasonable account's published slots.
        let filter = Filter::new()
            .kind(Kind::Custom(30443))
            .author(*account)
            .limit(10);
        let (mut seen, mut holders) = if nip65.write.is_empty() {
            (Vec::new(), None)
        } else {
            let answers = self
                .fetch_events_per_relay_within(filter.clone(), &nip65.write, req_timeout)
                .await?;
            (all_events(&answers), Some(answers))
        };
        let mut picked = Self::pick_keypackage_from_events(account, seen.clone(), admit);
        if !matches!(picked, Some(PickedKeyPackage::Invitable(_))) {
            // The second tier is judged together with what the first returned:
            // a slot's newest event stands for the slot across tiers, so a
            // relay that still serves a superseded event cannot revive it.
            let answers = self
                .fetch_events_per_relay_within(filter, &discovery, req_timeout)
                .await?;
            seen.extend(all_events(&answers));
            picked = Self::pick_keypackage_from_events(account, seen, admit);
            holders.get_or_insert(answers);
        }

        let Some(picked) = picked else {
            let holders = holders.unwrap_or_default();
            return Ok(if absence_proven(lists_answered, &holders) {
                MemberLookup::NotFound
            } else {
                MemberLookup::Incomplete
            });
        };
        Ok(MemberLookup::Found(Box::new(MemberKeyPackage {
            key_package_event: picked.into_event(),
            inbox_relays,
            nip65_relays: nip65.read,
            nip65_write_relays: nip65.write,
        })))
    }

    /// Selects `account`'s key package from what the relays returned, or
    /// `None`: nothing `account` published a `KeyPackage` in.
    ///
    /// The relay chooses what it answers, so only a kind-30443 `account`
    /// signed is looked at. Within one `d` slot the newest event stands for
    /// the slot (lower id on a tie, `transports/nostr.md:304-307`) even when
    /// it is invalid: an older one may name material its owner has deleted.
    /// Each slot's event is then validated ([`KeyPackageCandidate::validate`]:
    /// the Welcome goes to the event's author and the leaf joins under the
    /// package's credential, so both must be the account asked for; tracker
    /// T-KP-AUTHOR), the
    /// valid ones are filtered by the target's admission rule `admit`, and
    /// only then ranked ([`KeyPackageCandidate::rank`]) — the order
    /// `foundation/key-packages.md:65-66,72-75` requires, and MDK's own
    /// (`nostr-directory/src/published_records.rs`). Freshness therefore
    /// never puts a package the target cannot admit ahead of one it can.
    ///
    /// When nothing is admissible the best valid candidate is handed back, and
    /// when nothing is valid the newest pre-migration package of `account`, so
    /// the caller can say "cannot be invited" or "needs to update" instead of
    /// "not found". Neither is ever invited: the caller's admission check
    /// refuses both.
    ///
    /// Kept separate from the fetch so the selection logic can be unit-tested
    /// without a relay round-trip.
    fn pick_keypackage_from_events(
        account: &PublicKey,
        mut events: Vec<Event>,
        admit: Option<&KeyPackageAdmissionRule>,
    ) -> Option<PickedKeyPackage> {
        events.retain(|e| e.pubkey == *account && e.kind == Kind::Custom(30443));
        events.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut slots = HashSet::new();
        events.retain(|e| kp_event_d_tag(e).is_none_or(|d| d.is_empty() || slots.insert(d)));

        let valid: Vec<KeyPackageCandidate> = events
            .iter()
            .filter_map(|e| KeyPackageCandidate::validate(e, account))
            .collect();
        let admitted = valid
            .iter()
            .filter(|candidate| admit.is_none_or(|rule| rule.admits(&candidate.key_package)))
            .max_by(|a, b| a.rank(b));
        if let Some(best) = admitted {
            return Some(PickedKeyPackage::Invitable(best.event.clone()));
        }
        if let Some(best) = valid.iter().max_by(|a, b| a.rank(b)) {
            return Some(PickedKeyPackage::Inadmissible(best.event.clone()));
        }
        events
            .into_iter()
            .find(|e| is_pre_migration_key_package_of(e, account))
            .map(PickedKeyPackage::PreMigration)
    }

    /// The newest event `author` signed as `kind` that also passes `valid` —
    /// the only one a per-author fetch may act on.
    ///
    /// The relay chooses what it answers and this client does not hold it to
    /// the filter (`verify_subscriptions` is off), so a relay can hand back
    /// another account's validly signed event, or the right account's event of
    /// another kind (Marmot `transports/nostr.md:331-333`). Turning that option
    /// on would not replace this check, and is not done: its `limit` half drops
    /// a relay's over-limit events before [`Self::read_one_relays_answer`]
    /// counts them (the SDK's subscription check, `relay/inner.rs`), so a
    /// flooding relay's page would read as drained (Rule 12). Ties go to the lower
    /// event id (`transports/nostr.md:306-307`, NIP-01), so arrival order — the
    /// relay's choice — decides nothing.
    fn newest_authored(
        events: Vec<Event>,
        author: &PublicKey,
        kind: Kind,
        valid: impl Fn(&Event) -> bool,
    ) -> Option<Event> {
        events
            .into_iter()
            .filter(|e| e.pubkey == *author && e.kind == kind && valid(e))
            .max_by(|a, b| {
                a.created_at
                    .cmp(&b.created_at)
                    .then_with(|| b.id.cmp(&a.id))
            })
    }

    /// Fetches events matching `filter` from each relay independently,
    /// reporting per-relay reachability AND whether each relay finished
    /// answering.
    ///
    /// For every relay this attempts the WebSocket handshake (bounded by
    /// [`CONNECTION_TIMEOUT`]); on success it issues one REQ and reads that
    /// relay's own message stream (bounded by [`DEFAULT_TIMEOUT`]), marking the
    /// relay `responded`. A relay whose handshake fails is marked not responded
    /// and is not queried. Relays are processed concurrently.
    ///
    /// Unlike [`fetch_events`](Self::fetch_events), one unreachable relay never
    /// fails the whole call: each relay's outcome is independent. This is what
    /// lets a caller report an accurate reached/unreached tally (e.g. the
    /// Invitations refresh feedback) instead of a single merged result that
    /// hides which relays were reached. A relay that answers with zero events
    /// is `responded == true` with an empty `events` list — distinct from an
    /// unreachable relay (`responded == false`).
    ///
    /// # Why this drives the REQ itself instead of calling the pooled fetch
    ///
    /// [`RelayFetchOutcome::drained`] cannot be derived from a pooled fetch.
    /// `Client::fetch_events` collects a merged stream and returns
    /// `Ok(collected)` however that stream ended, DROPPING each per-relay
    /// stream error; `Relay::stream_events` is no better on its own, because
    /// the timeout and a mid-delivery disconnect both end its stream with
    /// `None` — exactly as a clean `EOSE` does. So a cut-off delivery is
    /// byte-for-byte a complete short page, and a caller reading that page as
    /// "this relay is drained" advances over whatever the relay had not sent
    /// yet.
    ///
    /// Reading the relay's own notification stream recovers the one signal that
    /// distinguishes them: NIP-01 `EOSE`, the relay stating it has served
    /// everything it stores for this REQ. Everything else the stream can end
    /// with — the timeout, a `CLOSED`, a disconnect, a lagged broadcast, our own
    /// intake cap — leaves `drained == false`.
    ///
    /// A **malformed / non-`wss://` URL is fault-isolated too**: it yields one
    /// `responded == false` outcome (structurally excluded from any
    /// responders-only republish target, consistent with the fail-closed
    /// maintenance design) instead of collapsing the whole probe. A single bad
    /// entry in a user's stored relay list therefore never disables the probe
    /// for their other, valid relays. The bad URL is validated PER relay via
    /// [`validate_single_relay_url`](Self::validate_single_relay_url); the
    /// original string is preserved verbatim in the outcome so a caller's
    /// `relay_url == configured_entry` matching still works.
    ///
    /// # Errors
    ///
    /// This call never returns a top-level error: both URL validation and
    /// per-relay connection/fetch failures are captured in the returned
    /// outcomes (as non-responders). The `Result` is retained for signature
    /// stability with the other fetch primitives and for forward-compatibility.
    pub async fn fetch_events_per_relay(
        &self,
        filter: Filter,
        relays: &[String],
    ) -> RelayResult<Vec<RelayFetchOutcome>> {
        self.fetch_events_per_relay_within(filter, relays, DEFAULT_TIMEOUT)
            .await
    }

    /// [`Self::fetch_events_per_relay`] with each relay's `REQ` bounded by
    /// `req_timeout` instead of [`DEFAULT_TIMEOUT`].
    ///
    /// The connect keeps [`CONNECTION_TIMEOUT`]. Every relay is asked at once.
    ///
    /// # Errors
    ///
    /// Never, as [`Self::fetch_events_per_relay`].
    pub async fn fetch_events_per_relay_within(
        &self,
        filter: Filter,
        relays: &[String],
        req_timeout: Duration,
    ) -> RelayResult<Vec<RelayFetchOutcome>> {
        let client = &self.client;

        let fetch_futures = relays.iter().map(|relay| {
            let filter = filter.clone();
            async move {
                // Validate PER relay: a malformed / non-`wss://` URL becomes a
                // single non-responder outcome, not a whole-probe abort. The
                // raw string is echoed back verbatim so URL-equality matching
                // in the caller is unaffected.
                let Ok(url) = Self::validate_single_relay_url(relay) else {
                    // Presence-only log: no URL string at debug/error level
                    // (it may be sensitive); only that one entry was invalid.
                    log::debug!(
                        "[RelayManager] per-relay: skipping one invalid relay url (non-responder)"
                    );
                    return RelayFetchOutcome {
                        relay_url: relay.clone(),
                        responded: false,
                        drained: false,
                        refused: false,
                        events: Vec::new(),
                    };
                };
                let relay_url = url.as_str().to_string();

                // Register the relay, then attempt a bounded handshake: the
                // socket is (or becomes) connected within CONNECTION_TIMEOUT —
                // the transport-level equivalent of the relay answering our
                // knock.
                if !Self::connect_one(client, &url, CONNECTION_TIMEOUT).await {
                    // Presence-only: never log the own-relay URL (may be
                    // sensitive), matching the invalid-URL branch above.
                    log::debug!("[RelayManager] per-relay: one own relay did not respond");
                    return RelayFetchOutcome {
                        relay_url,
                        responded: false,
                        drained: false,
                        refused: false,
                        events: Vec::new(),
                    };
                }

                // Connected a moment ago, yet no handle in the pool: nothing was
                // read, so nothing may be reported as this relay's whole answer.
                let Ok(Some(handle)) = client.relay(&url).await else {
                    log::debug!("[RelayManager] per-relay: one own relay left the pool");
                    return RelayFetchOutcome {
                        relay_url,
                        responded: true,
                        drained: false,
                        refused: false,
                        events: Vec::new(),
                    };
                };

                let notifications = handle.notifications().with_gaps();
                let (drained, refused, events) =
                    Self::read_one_relays_answer(&handle, notifications, None, filter, req_timeout)
                        .await;
                RelayFetchOutcome {
                    relay_url,
                    responded: true,
                    drained,
                    refused,
                    events,
                }
            }
        });

        Ok(futures::future::join_all(fetch_futures).await)
    }

    /// Reads the user's own inbox — kind 1059 addressed to `signer`'s key,
    /// from `since`, at most `limit` events a relay — from each relay of
    /// `relays`, as [`Self::fetch_events_per_relay`] reads a page, on an
    /// identity connection of its own that answers the relay's NIP-42
    /// challenge (`with_identity_relay`, read-only, shut down when its read
    /// ends). Owner-directed (2026-11-16): White Noise reads an inbox so, and
    /// a relay that serves gift wraps only to their authenticated recipient
    /// (damus, strfry's `restrictedReadKinds`) holds invitations no anonymous
    /// read can reach.
    ///
    /// The `#p` is the signer's own key, never one a caller names: such a
    /// relay serves only the key that authenticated. A connection of its own
    /// for every relay and every call, so no other read's challenge can be
    /// answered twice on it (strfry refuses a second answer). `refused` is a
    /// relay that refused an authenticated read, or the answer to its
    /// challenge, or asked for one and sent none.
    pub async fn read_own_inbox_per_relay(
        signer: &Arc<Nip42Signer>,
        since: Option<Timestamp>,
        limit: usize,
        relays: &[String],
    ) -> Vec<RelayFetchOutcome> {
        let mut filter = Filter::new()
            .kind(Kind::GiftWrap)
            .pubkey(signer.public_key())
            .limit(limit);
        if let Some(since) = since {
            filter = filter.since(since);
        }
        let reads = relays.iter().map(|relay| {
            let filter = filter.clone();
            async move {
                let unreached = |relay_url: String| RelayFetchOutcome {
                    relay_url,
                    responded: false,
                    drained: false,
                    refused: false,
                    events: Vec::new(),
                };
                let Ok(url) = Self::validate_single_relay_url(relay) else {
                    log::debug!("[RelayManager] own inbox: skipping one invalid relay url");
                    return unreached(relay.clone());
                };
                let read = with_identity_relay(Arc::clone(signer), &url, |mut conn| async move {
                    // A challenge answered before the REQ decides how its
                    // refusal reads.
                    let mut auth = AuthTracker::default();
                    while let Some(notification) = conn.in_hand() {
                        auth.observe(&notification);
                    }
                    Self::read_one_relays_answer(
                        &conn.relay,
                        conn.notifications,
                        Some(auth),
                        filter,
                        DEFAULT_TIMEOUT,
                    )
                    .await
                })
                .await;
                let Ok((drained, refused, events)) = read else {
                    log::debug!("[RelayManager] own inbox: one relay did not respond");
                    return unreached(url.as_str().to_string());
                };
                RelayFetchOutcome {
                    relay_url: url.as_str().to_string(),
                    responded: true,
                    drained,
                    refused,
                    events,
                }
            }
        });
        futures::future::join_all(reads).await
    }

    /// Registers and dials every relay of `relays` that may be dialled, for a
    /// NIP-77 pass, before any session of it opens: a session's own wait is
    /// then spent on the session, never on a handshake.
    pub(crate) async fn neg_prepare(&self, relays: &[String]) {
        let urls: Vec<RelayUrl> = relays
            .iter()
            .filter_map(|relay| Self::validate_single_relay_url(relay).ok())
            .collect();
        Self::add_relays_and_connect(&self.client, &urls).await;
    }

    /// One NIP-77 session with `relay`, already dialled by
    /// [`Self::neg_prepare`], over `routing_id`'s `kind:445` window
    /// `[since, until]`, ending by `ends`.
    ///
    /// The session advertises nothing the device holds: its local set is
    /// given, and empty, so the pool's database is never read for one, the
    /// opening message is `6100000200` and every later client message an
    /// empty `IdList` or a `Skip`. As a dry run in the download direction it
    /// sends no REQ and no EVENT, only NEG-OPEN, NEG-MSG and NEG-CLOSE. A
    /// session that fails or is cut at `ends` is closed by the SDK's own
    /// guard, which writes NEG-CLOSE after a CLOSE for an id no REQ opened.
    /// One relay's own handle per call: an answer is that relay's alone, and
    /// what a failed session had reported is no answer. Logs nothing, and
    /// keeps no relay text (Security Rule 15).
    pub(crate) async fn neg_remote_ids(
        &self,
        routing_id: &[u8; 32],
        relay: &str,
        since: u64,
        until: u64,
        ends: tokio::time::Instant,
    ) -> super::negentropy::NegAnswer {
        use super::negentropy::{NegAnswer, NEG_NEGOTIATION_WAIT, NEG_SET_LIMIT};
        let Ok(url) = Self::validate_single_relay_url(relay) else {
            return NegAnswer::Failed;
        };
        let Ok(Some(handle)) = self.client.relay(&url).await else {
            return NegAnswer::Failed;
        };
        if !handle.status().is_connected() {
            return NegAnswer::Failed;
        }
        let filter = super::live_sync::planes::group::group_filter(
            &[hex::encode(routing_id)],
            i64::try_from(since).unwrap_or(0),
        )
        .until(nostr::prelude::Timestamp::from(until))
        .limit(NEG_SET_LIMIT);
        let options = SyncOptions::new()
            .initial_timeout(NEG_NEGOTIATION_WAIT)
            .direction(SyncDirection::Down)
            .dry_run();
        let session = handle
            .sync(filter)
            .items(std::iter::empty())
            .opts(options)
            .with_outcomes();
        let Ok(Ok(outcome)) = tokio::time::timeout_at(ends, session).await else {
            return NegAnswer::Failed;
        };
        match outcome.error {
            Some(failure) => NegAnswer::from_failure(&failure.to_string()),
            None => NegAnswer::from_remote(outcome.summary.remote),
        }
    }

    /// [`Self::neg_prepare`] and [`Self::neg_remote_ids`] for one relay over
    /// `routing_id`'s window `[since, until]`, within [`NEG_ROUTE_WAIT`]: the
    /// location-pool vetting probe gates on the session a circle's catch-up
    /// runs, not on a copy of it.
    ///
    /// [`NEG_ROUTE_WAIT`]: super::negentropy::NEG_ROUTE_WAIT
    #[cfg(feature = "test-utils")]
    pub async fn neg_probe_ids(
        &self,
        relay: &str,
        routing_id: &[u8; 32],
        since: u64,
        until: u64,
    ) -> NegProbe {
        use super::negentropy::{NegAnswer, NEG_ROUTE_WAIT};
        self.neg_prepare(&[relay.to_string()]).await;
        let ends = tokio::time::Instant::now() + NEG_ROUTE_WAIT;
        match self
            .neg_remote_ids(routing_id, relay, since, until, ends)
            .await
        {
            NegAnswer::Complete(ids) | NegAnswer::Saturated(ids) => NegProbe::Ids(ids),
            NegAnswer::Unsupported => NegProbe::Unsupported,
            NegAnswer::Failed => NegProbe::NoAnswer,
        }
    }

    /// Issues ONE REQ to ONE relay and reads that relay's own answer, reporting
    /// whether the relay finished giving it (`EOSE`), whether a `CLOSED`
    /// refused the read itself ([`RelayFetchOutcome::refused`]), and what
    /// arrived.
    ///
    /// # Why the notification stream and not the subscription's event stream
    ///
    /// `Relay::stream_events` hands back a stream that ends with `None` on a
    /// clean `EOSE`, on the subscription timeout, on the idle timeout and on a
    /// mid-delivery disconnect alike — the reason is dropped before it reaches
    /// the caller. The relay's raw notification stream still carries it, and
    /// `EOSE` is the only member of that set which says the page is whole
    /// (tracker T-POOL-EOSE).
    ///
    /// # Ordering, and the two races that are closed by construction
    ///
    /// The caller takes `notifications` BEFORE the REQ goes out, because
    /// `notifications()` yields nothing that arrived before the call and a relay
    /// can answer inside the subscribe. And the relay's socket reader handles
    /// messages strictly sequentially, so the `EOSE` notification cannot
    /// overtake an `EVENT` the relay sent ahead of it — stopping at the `EOSE`
    /// therefore cannot leave a delivered event unread.
    ///
    /// The subscription is auto-closing on `EOSE` (it registers its filter
    /// BEFORE sending the REQ, so it is not exposed to the registration race
    /// that bars `verify_subscriptions`), and its handler sends the NIP-01
    /// `CLOSE` when it sees that `EOSE`.
    ///
    /// # On a connection that answers NIP-42 (`auth` is `Some`)
    ///
    /// A `CLOSED` asking for authentication is not the end while the relay's
    /// verdict on the answer to its challenge is awaited (at most
    /// [`AUTH_WAIT`]); the read then goes on as the pool's own does. A refusal
    /// spelled exactly `auth-required:` is resent by the pool under the same id
    /// once it authenticates, so the read keeps that id. strfry's
    /// `ERROR: auth-required:` the pool drops, and a refusal arriving after
    /// the connection authenticated it never resends, so the read sends its
    /// REQ once more under a new id. One second chance in all: a second such
    /// `CLOSED`, or a failed answer, is the relay's refusal, and a relay that
    /// never challenges is one too. All of it within `req_timeout`. The
    /// connection answers one challenge (`Nip42Signer::answering_once`), so it
    /// authenticates once and the pool's resend — which follows every
    /// `Authenticated` — comes at most once: no third REQ, whatever the relay
    /// asks after the read has ended.
    ///
    /// # Why an early exit sends its own `CLOSE`
    ///
    /// That handler is a separate task with its own receiver, so it learns
    /// NOTHING from this loop giving up: on the intake cap, on a `CLOSED`, or on
    /// a disconnect it goes on waiting for an `EOSE` that may never come, and
    /// closes only when its own `req_timeout` expires. The REQ stays open
    /// for the rest of that timeout while the relay keeps streaming into a
    /// bounded broadcast channel nobody is reading — the next page's read shares
    /// that channel, so it can be pushed into `Lagged` and reported unfinished
    /// itself. That is the same "a page nobody finished" evidence that holds a
    /// circle's cursor, self-inflicted. `Relay::unsubscribe` cannot help (it is
    /// a no-op for an auto-closing subscription), so the `CLOSE` is sent
    /// directly. A duplicate reaching the relay when the handler later times out
    /// is inert: NIP-01 closes an unknown subscription id by ignoring it.
    ///
    /// # The intake cap (Rule 12)
    ///
    /// A relay is free to ignore the REQ's `limit`, so the read is bounded by
    /// that limit (or [`MAX_EVENTS_PER_UNLIMITED_REQ`] when the filter names
    /// none), counted over what ARRIVES rather than what is kept — a relay that
    /// repeats one event forever must be bounded in work, not only in memory.
    /// Reaching the cap stops the read short of any `EOSE`, so the page is
    /// reported NOT drained and the overflow is throttled without being silently
    /// treated as the relay's whole answer.
    ///
    /// Repeats are dropped rather than collected, because the pooled collection
    /// this replaced was a SET: callers counting a relay's events (the
    /// `KeyPackage` and relay-list maintenance probes) would otherwise start
    /// seeing a duplicate as a second on-relay event.
    ///
    /// # Why the page is sorted before it is returned
    ///
    /// Arrival order is the relay's to choose, and one caller resolves an
    /// ambiguity positionally (the `KeyPackage` probe's first entry for a `d`
    /// slot), so leaving it unsorted hands a relay a lever over which of two
    /// events a maintenance decision reads. Newest-first by `created_at`, then
    /// the LOWER id first, is a total order this device computes: the first
    /// event of a replaceable coordinate is the one NIP-01 keeps (Marmot
    /// `transports/nostr.md:304-307`), and it is the order of the pooled
    /// `Events` collection this replaced.
    async fn read_one_relays_answer(
        relay: &Relay,
        mut notifications: NotificationStreamWithGaps<RelayNotification>,
        mut auth: Option<AuthTracker>,
        filter: Filter,
        req_timeout: Duration,
    ) -> (bool, bool, Vec<Event>) {
        let intake_cap = filter.limit.unwrap_or(MAX_EVENTS_PER_UNLIMITED_REQ);
        let deadline = tokio::time::Instant::now() + req_timeout;
        let mut id = SubscriptionId::generate();
        if !Self::issue_page_req(relay, &id, filter.clone(), deadline).await {
            // Presence-only: neither the own-relay URL nor the relay's own
            // words (Security Rule 15), matching the branches above.
            log::debug!("[RelayManager] per-relay REQ failed (one own relay)");
            return (false, false, Vec::new());
        }

        let mut refused = false;
        let mut events: Vec<Event> = Vec::new();
        let mut seen: HashSet<EventId> = HashSet::new();
        let mut arrivals: usize = 0;
        let mut chance = SecondChance::default();
        let mut wait_until = deadline;
        let drained = loop {
            // The stream ends when the relay object is shut down or banned,
            // and a gap stands for deliveries this reader will never see —
            // after which an `EOSE` would vouch for a page it did not receive
            // whole. Neither is the relay saying it is done.
            let Ok(Some(Ok(received))) =
                tokio::time::timeout_at(wait_until, notifications.next()).await
            else {
                break false;
            };
            let verdict = auth.as_mut().and_then(|auth| auth.observe(&received));
            let mut reissue = false;
            match received {
                RelayNotification::Message { message } => match *message {
                    RelayMessage::Event {
                        subscription_id,
                        event,
                    } if subscription_id.as_ref() == &id => {
                        if arrivals >= intake_cap {
                            break false;
                        }
                        arrivals += 1;
                        if seen.insert(event.id) {
                            events.push(event.into_owned());
                        }
                    }
                    RelayMessage::EndOfStoredEvents {
                        subscription_id, ..
                    } if subscription_id.as_ref() == &id => break true,
                    // The relay ended this subscription itself (rate limit,
                    // auth required, refusal). Whatever it had not sent, it
                    // is not going to — unless the connection can answer an
                    // `auth-required:` it has not already been refused after.
                    RelayMessage::Closed {
                        subscription_id,
                        message,
                    } if subscription_id.as_ref() == &id => {
                        refused = super::live_sync::repair::refuses_read(&message);
                        match auth
                            .as_ref()
                            .map(|a| chance.on_closed(a.is_authenticated(), &message))
                        {
                            Some(AfterClosed::Reissue) => reissue = true,
                            Some(AfterClosed::AwaitVerdict) => {
                                wait_until = deadline.min(tokio::time::Instant::now() + AUTH_WAIT);
                            }
                            Some(AfterClosed::End) | None => break false,
                        }
                    }
                    _ => {}
                },
                // The socket went away mid-delivery: not the relay saying it
                // is done, which is the only thing that ends this read as
                // drained.
                RelayNotification::RelayStatus { status } if connection_over(status) => {
                    break false;
                }
                _ => {}
            }
            match verdict.and_then(|verdict| chance.on_verdict(verdict)) {
                Some(AfterVerdict::End) => break false,
                Some(after) => {
                    refused = false;
                    wait_until = deadline;
                    reissue = matches!(after, AfterVerdict::Reissue);
                }
                None => {}
            }
            if reissue {
                refused = false;
                id = SubscriptionId::generate();
                if !Self::issue_page_req(relay, &id, filter.clone(), deadline).await {
                    break false;
                }
                log::debug!("[RelayManager] per-relay REQ asked again after authentication");
            }
        };

        if !drained {
            // Nothing else closes this REQ until the auto-close handler spends
            // its own timeout; see above for what the relay does in between.
            let _ = relay.send_msg(ClientMessage::Close(Cow::Owned(id))).await;
        }

        events.sort_unstable_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        (drained, refused, events)
    }

    /// Sends [`Self::read_one_relays_answer`]'s REQ under `id`, closing itself
    /// on `EOSE` or at `deadline`; `false` when it could not be handed to the
    /// socket.
    async fn issue_page_req(
        relay: &Relay,
        id: &SubscriptionId,
        filter: Filter,
        deadline: tokio::time::Instant,
    ) -> bool {
        let opts = SubscribeAutoCloseOptions::default()
            .exit_policy(ReqExitPolicy::ExitOnEOSE)
            .timeout(Some(
                deadline.saturating_duration_since(tokio::time::Instant::now()),
            ));
        // auto-closing REQ: `opts` exits on EOSE, so this registers nothing in
        // the pool's long-lived subscription map and the socket can still sleep.
        // The marker is what `check_engine_client_options.sh` check 7 allows it
        // by; an unmarked subscribe anywhere in this file is a standing REQ.
        // auto-closing REQ
        let req = relay.subscribe(filter).with_id(id.clone());
        req.close_on(opts).await.is_ok()
    }

    /// Validates relay URLs and ensures they use wss://.
    ///
    /// Plaintext `ws://` is rejected unless the debug-only
    /// [`allow_ws_loopback_for_test`] opt-in has been installed AND the URL
    /// targets a host in [`TEST_LOOPBACK_HOSTS`]. Release builds physically
    /// cannot install the opt-in, so the loopback branch is unreachable
    /// outside of debug-built test binaries.
    fn validate_relay_urls(relays: &[String]) -> RelayResult<Vec<RelayUrl>> {
        let mut urls = Vec::with_capacity(relays.len());

        for relay in relays {
            urls.push(Self::validate_single_relay_url(relay)?);
        }

        Ok(urls)
    }

    /// Validates ONE relay URL, enforcing the `wss://`-only policy (with the
    /// debug-only loopback opt-in).
    ///
    /// This is the per-URL primitive behind [`validate_relay_urls`]. It exists
    /// so a caller that must be per-relay fault-isolated
    /// ([`fetch_events_per_relay`](Self::fetch_events_per_relay)) can validate
    /// each URL independently — one malformed / non-`wss://` entry becomes one
    /// per-relay failure instead of collapsing the whole batch — while the
    /// batch validator keeps its fail-fast semantics for the write paths that
    /// want it.
    ///
    /// # Errors
    ///
    /// Returns [`RelayError::InvalidUrl`] for a plaintext `ws://` URL (outside
    /// the debug loopback opt-in) or an unparseable URL.
    pub(super) fn validate_single_relay_url(relay: &str) -> RelayResult<RelayUrl> {
        // The rejected URL is deliberately not carried: this error crosses the
        // FFI and reaches a log line (Security Rule 15).
        let url = RelayUrl::parse(relay)
            .map_err(|_| RelayError::InvalidUrl(InvalidUrlReason::Unparseable))?;
        if !url_norm::may_dial(&url) {
            return Err(RelayError::InvalidUrl(InvalidUrlReason::PlaintextWs));
        }
        Ok(url)
    }

    /// Returns `true` iff `relay` is a `ws://` URL targeting a known
    /// loopback / emulator-host alias AND the debug-only test opt-in has
    /// been installed via [`allow_ws_loopback_for_test`].
    ///
    /// The two conditions are AND-ed deliberately: the opt-in alone does
    /// not relax the policy for arbitrary hosts, and the host list alone
    /// does not relax it for production callers.
    #[cfg(debug_assertions)]
    fn is_allowed_ws_loopback(relay: &str) -> bool {
        if ALLOW_WS_LOOPBACK_FOR_TEST.get().is_none() {
            return false;
        }
        // Parse via `Url` so we get robust host extraction even when the
        // URL includes a port, path, or IPv6-bracketed authority.
        let Ok(parsed) = Url::parse(relay) else {
            return false;
        };
        let Some(host) = parsed.host_str() else {
            return false;
        };
        // Strip the brackets the url crate keeps around IPv6 literals so
        // `[::1]` compares equal to the bare `::1` in `TEST_LOOPBACK_HOSTS`.
        let normalised = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        TEST_LOOPBACK_HOSTS
            .iter()
            .any(|allowed| normalised.eq_ignore_ascii_case(allowed))
    }

    /// Release-build stub: `ws://` URLs are never allowed in production.
    ///
    /// The release [`allow_ws_loopback_for_test`] stub can never install
    /// `ALLOW_WS_LOOPBACK_FOR_TEST`, so the only honest answer is `false`.
    /// Declared `const fn` so LLVM constant-folds the call site in
    /// [`validate_relay_urls`] into an unconditional rejection branch for
    /// `ws://`, with no host-list lookup compiled in and no
    /// `TEST_LOOPBACK_HOSTS` literals in `.rodata`.
    #[cfg(not(debug_assertions))]
    const fn is_allowed_ws_loopback(_relay: &str) -> bool {
        false
    }

    /// Disconnects from all relays and drops them, whatever is under way on
    /// them ([`close_pool`]).
    ///
    /// Never the pool a session sends on: that one is closed between its
    /// sends (`relay::send_pool`).
    pub async fn shutdown(&self) {
        close_pool(&self.client).await;
    }

    /// Removes a relay from the connection pool and tears down its WebSocket.
    ///
    /// Used by the user-configurable relay flow when the user explicitly
    /// removes a relay from their preferences. Without this call, the
    /// `nostr_sdk::Client` keeps an idle WebSocket open to the user-removed
    /// relay until process exit, leaking metadata.
    ///
    /// The relay object is dropped as [`Self::drop_target`] drops one, so
    /// nothing still holding it can dial the removed relay again. The URL is
    /// rejected if it is not `wss://`. Relays the client never connected to
    /// are silently ignored.
    ///
    /// # Errors
    ///
    /// Returns [`RelayError::InvalidUrl`] for non-`wss://` input.
    pub async fn remove_relay(&self, url: &str) -> RelayResult<()> {
        let url = Self::validate_single_relay_url(url)?;
        self.drop_target(&url).await;
        Ok(())
    }
}

impl Default for RelayManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Keeps the entries of ANOTHER account's relay list (10002 / 10050) that this
/// device may dial, without repeats, up to [`MAX_FOREIGN_LIST_RELAYS`].
///
/// Entries are dropped, never the list: rejecting all of it over one bad entry
/// would let an account make itself unresolvable (MDK draws the same line,
/// `transport-nostr` `retain_safe_endpoints`; tracker T-FOREIGN-RELAYS).
pub fn retain_dialable_foreign_relays<'a>(
    candidates: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for url in candidates {
        if kept.len() == MAX_FOREIGN_LIST_RELAYS {
            break;
        }
        if foreign_relay_dialable(url) && !kept.iter().any(|k| k == url) {
            kept.push(url.to_owned());
        }
    }
    kept
}

/// Whether an entry of another account's relay list, or of a circle's routing
/// component, may be dialled: `wss://` to a host that is neither loopback nor a
/// non-public address, by MDK's canonical set
/// (`cgka_traits::app_components::{is_loopback_host, is_public_ip}`, Marmot
/// `implementation-model.md` "Network destination safety").
///
/// Another client chose the URL, not this device's user, so without this a
/// published list or an admin's routing steers Haven's sockets at the user's
/// own network, and a routing Haven wrote would steer every other member's. A
/// domain is accepted unresolved: the relay pool resolves it and owns the
/// socket, so a name resolving to a private address stays a residual, as it is
/// for MDK (`transport-nostr` `reject_unsafe_relay_host`). A `ws://` URL is
/// [`url_norm::may_dial`]'s to decide, so the debug-only hermetic-test loopback
/// opt-in ([`ws_loopback_allowed_for_test`]) is the one exception; it names
/// hosts, not schemes, so it is asked about `ws://` only.
pub fn foreign_relay_dialable(url: &str) -> bool {
    let Ok(url) = RelayUrl::parse(url) else {
        return false;
    };
    if !url_norm::is_encrypted(&url) {
        return url_norm::may_dial(&url);
    }
    match url.host() {
        Some(host @ Host::Domain(_)) => !is_loopback_host(host),
        Some(Host::Ipv4(ip)) => is_public_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => is_public_ip(IpAddr::V6(ip)),
        None => false,
    }
}

/// What an invite lookup established about one account
/// ([`RelayManager::lookup_member_for_invite`]).
///
/// No `Debug`: `Found` carries the account's relay lists (Security Rule 15).
pub enum MemberLookup {
    /// A package of the account's, with the lists its Welcome is routed by.
    /// It may be one the target cannot admit: the caller's admission check
    /// says why.
    Found(Box<MemberKeyPackage>),
    /// Every discovery relay that connected finished its answer to the
    /// 10002 REQ, as did every relay that holds the account's packages and
    /// connected — at least one of each — and none held one.
    NotFound,
    /// Some such relay did not finish, or none did, so absence is unproven:
    /// the account may well have a package.
    Incomplete,
}

/// Whether a lookup that selected no package proved there is none.
///
/// `holders` are the relays that hold the account's packages: its 10002 write
/// set, or the discovery plane when that set is empty (Marmot
/// `transports/nostr.md`: an absent list and an empty one both leave nothing
/// else to ask). Fetching from every one of them is not an interop
/// requirement, so a relay that never connected does not hold the verdict
/// back; one that connected and did not finish (`CLOSED`, a timeout, the
/// intake cap) does, and at least one must have finished. The 10002 REQ is
/// held to the same rule ([`answered_whole`], `lists_answered`): without it
/// the holders themselves are unknown.
fn absence_proven(lists_answered: bool, holders: &[RelayFetchOutcome]) -> bool {
    lists_answered && answered_whole(holders)
}

/// At least one relay finished its answer and every relay that connected did.
fn answered_whole(answers: &[RelayFetchOutcome]) -> bool {
    answers.iter().any(|answer| answer.drained)
        && answers
            .iter()
            .all(|answer| answer.drained || !answer.responded)
}

impl RelayManager {
    /// The inbox relays Haven may dial that `recipient`'s newest kind 10050
    /// read from `relays` lists ([`Self::extract_relay_tag_urls`]), empty when
    /// it lists none or no relay serves one; `None` for a `recipient` that
    /// does not parse, or unless the read was whole ([`answered_whole`]).
    /// Asked on a client of its own, shut down before this returns.
    async fn inbox_lookup_on(
        relays: &[String],
        recipient: &str,
        req_timeout: Duration,
    ) -> Option<Vec<String>> {
        let account = parse_public_key(recipient)?;
        let filter = Filter::new()
            .kind(Kind::InboxRelays)
            .author(account)
            .limit(1);
        let lookup = Self::new();
        let answers = lookup
            .fetch_events_per_relay_within(filter, relays, req_timeout)
            .await;
        lookup.shutdown().await;
        let answers = answers.ok().filter(|answers| answered_whole(answers))?;
        Some(
            Self::newest_authored(all_events(&answers), &account, Kind::InboxRelays, |_| true)
                .map_or_else(Vec::new, |list| Self::extract_relay_tag_urls(&list.tags)),
        )
    }

    /// What a re-invite may take of `found`: a package `admit` admits, and the
    /// inbox relays it found. The lookup does not say whether its 10050 read
    /// was whole, so an empty list is read again from `discovery` before it
    /// stands as one that lists none.
    async fn reinvite_member(
        found: MemberLookup,
        admit: &KeyPackageAdmissionRule,
        invitee: &str,
        discovery: &[String],
        req_timeout: Duration,
    ) -> Option<(KeyPackage, Vec<String>)> {
        let MemberLookup::Found(member) = found else {
            return None;
        };
        let package = key_package_from_event(&member.key_package_event).ok()?;
        if !admit.admits(&package) {
            return None;
        }
        let inbox = if member.inbox_relays.is_empty() {
            Self::inbox_lookup_on(discovery, invitee, req_timeout).await?
        } else {
            member.inbox_relays
        };
        Some((package, inbox))
    }
}

fn endpoints(relays: Vec<String>) -> Vec<TransportEndpoint> {
    relays.into_iter().map(TransportEndpoint).collect()
}

impl ReinviteLookup for RelayManager {
    fn member<'a>(
        &'a self,
        invitee: &'a str,
        admit: &'a KeyPackageAdmissionRule,
    ) -> MemberFound<'a> {
        Box::pin(async move {
            let found = Self::lookup_member_for_invite(invitee, admit).await.ok()?;
            let (package, inbox) =
                Self::reinvite_member(found, admit, invitee, &discovery_relays(), DEFAULT_TIMEOUT)
                    .await?;
            Some((package, endpoints(inbox)))
        })
    }
}

impl InboxLookup for RelayManager {
    fn inbox<'a>(
        &'a self,
        recipient: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<Vec<TransportEndpoint>>> + Send + 'a>> {
        Box::pin(async move {
            Self::inbox_lookup_on(&discovery_relays(), recipient, DEFAULT_TIMEOUT)
                .await
                .map(endpoints)
        })
    }
}

/// An authenticating page read's one second chance after `auth-required:`.
#[derive(Default)]
struct SecondChance {
    /// Spent.
    taken: bool,
    /// While the relay's verdict on the answer to its challenge is awaited:
    /// whether the pool resends the REQ itself once it authenticates.
    pool_resends: Option<bool>,
}

/// What a read does once the relay's verdict on its answer is in.
enum AfterVerdict {
    /// Reads on under the same id: the pool resent the REQ.
    Read,
    /// Sends the REQ once more, under a new id.
    Reissue,
    /// Nothing more: the relay refused the answer, so the refusal stands.
    End,
}

/// What a read does after its REQ's `CLOSED`.
enum AfterClosed {
    /// Nothing more: the refusal stands.
    End,
    /// Sends the REQ once more, under a new id.
    Reissue,
    /// Waits for the relay's verdict on the answer to its challenge.
    AwaitVerdict,
}

impl SecondChance {
    /// The step after a `CLOSED` saying `message`, on a connection that has
    /// (`authenticated`) or has not authenticated.
    fn on_closed(&mut self, authenticated: bool, message: &str) -> AfterClosed {
        if self.taken || !asks_to_authenticate(message) {
            return AfterClosed::End;
        }
        self.taken = true;
        if authenticated {
            // Authenticated before this answer: the pool resends nothing.
            return AfterClosed::Reissue;
        }
        // The pool resends under the same id only a refusal spelled exactly
        // `auth-required:` (strfry puts `ERROR: ` before its own).
        self.pool_resends = Some(
            MachineReadablePrefix::parse(message) == Some(MachineReadablePrefix::AuthRequired),
        );
        AfterClosed::AwaitVerdict
    }

    /// The step after `verdict`, when one is awaited.
    fn on_verdict(&mut self, verdict: AuthVerdict) -> Option<AfterVerdict> {
        match verdict {
            AuthVerdict::Authenticated => self.pool_resends.take().map(|resent| {
                if resent {
                    AfterVerdict::Read
                } else {
                    AfterVerdict::Reissue
                }
            }),
            AuthVerdict::Failed => self.pool_resends.is_some().then_some(AfterVerdict::End),
        }
    }
}

/// Whether a `CLOSED` asks for authentication, spelled `auth-required:` or
/// with strfry's `ERROR: ` before it.
fn asks_to_authenticate(message: &str) -> bool {
    let message = message
        .strip_prefix("ERROR:")
        .or_else(|| message.strip_prefix("error:"))
        .map_or(message, str::trim_start);
    MachineReadablePrefix::parse(message) == Some(MachineReadablePrefix::AuthRequired)
}

/// Every event of every relay's answer.
fn all_events(answers: &[RelayFetchOutcome]) -> Vec<Event> {
    answers
        .iter()
        .flat_map(|answer| answer.events.iter().cloned())
        .collect()
}

/// What [`RelayManager::pick_keypackage_from_events`] selected.
enum PickedKeyPackage {
    /// A valid, current package the target admits: the one to invite with.
    Invitable(Event),
    /// The account has valid packages and the target admits none of them: it
    /// cannot be invited there, and the caller says so.
    Inadmissible(Event),
    /// The account's only package is a pre-migration one: it cannot be
    /// invited, and the caller says so.
    PreMigration(Event),
}

impl PickedKeyPackage {
    fn into_event(self) -> Event {
        match self {
            Self::Invitable(event) | Self::Inadmissible(event) | Self::PreMigration(event) => event,
        }
    }
}

/// Opt in to plaintext `ws://` URLs targeting loopback / emulator-host
/// aliases for hermetic E2E tests.
///
/// Intended exclusively for harnesses that need to point [`RelayManager`]
/// — and every other call site that goes through `validate_relay_urls`
/// — at a local strfry on `ws://10.0.2.2:7777` (Android emulator host
/// loopback) or `ws://localhost:7777` (direct host). Without this opt-in
/// the validator hard-rejects every `ws://` URL.
///
/// Even with the opt-in, only the hosts in [`TEST_LOOPBACK_HOSTS`] are
/// accepted. Any other host (LAN address, public FQDN) continues to be
/// rejected. The two checks are AND-ed, so a misconfigured
/// `--dart-define=HAVEN_E2E_RELAY=ws://relay.example/` cannot leak through.
///
/// # Errors
///
/// * Returns `Err` if called more than once in the same process — the
///   opt-in is install-once via [`OnceLock`].
///
/// In release builds the opt-in is unreachable; the sibling stub returns
/// an error so callers fail loudly.
#[cfg(debug_assertions)]
pub fn allow_ws_loopback_for_test() -> Result<(), String> {
    ALLOW_WS_LOOPBACK_FOR_TEST
        .set(())
        .map_err(|_existing| "allow_ws_loopback_for_test already installed".to_string())
}

/// Release-build stub for [`allow_ws_loopback_for_test`].
///
/// Always returns an error so release callers fail closed — the opt-in
/// path is physically unreachable here.
///
/// # Errors
///
/// Always returns an error.
#[cfg(not(debug_assertions))]
pub fn allow_ws_loopback_for_test() -> Result<(), String> {
    Err("allow_ws_loopback_for_test is disabled in release builds".to_string())
}

/// Test-only predicate: `true` iff `relay` is a `ws://` loopback /
/// emulator-host URL **and** the [`allow_ws_loopback_for_test`] opt-in is
/// installed.
///
/// This re-exposes [`RelayManager::is_allowed_ws_loopback`] so that
/// storage-layer validators — specifically
/// [`crate::circle::storage_relay_prefs::normalize_url`] — can honor the
/// **same** install-once opt-in and the **same** [`TEST_LOOPBACK_HOSTS`]
/// allowlist already used at publish/connect time by
/// [`RelayManager::validate_relay_urls`]. There is exactly one flag and one
/// host list in the codebase; the storage `add_user_relay` path and the
/// publish path relax `ws://` together, never independently.
///
/// Behaviour is byte-for-byte identical to today in production: the release
/// sibling is a `const fn` returning `false`, so any `ws://`-gating caller
/// constant-folds back to an unconditional rejection and no host literals
/// are emitted into the shipping binary.
#[cfg(debug_assertions)]
#[must_use]
pub fn ws_loopback_allowed_for_test(relay: &str) -> bool {
    RelayManager::is_allowed_ws_loopback(relay)
}

/// Release-build stub for [`ws_loopback_allowed_for_test`].
///
/// `const fn` returning `false` so callers (e.g. `normalize_url`'s `ws://`
/// branch) constant-fold to an unconditional rejection — preserving the
/// production invariant that no plaintext `ws://` relay can ever be stored,
/// published to, or connected to.
#[cfg(not(debug_assertions))]
#[must_use]
pub const fn ws_loopback_allowed_for_test(_relay: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use nostr::prelude::FinalizeEvent;
    use nostr_sdk::local_relay::{
        LocalRelay, QueryPolicy, QueryPolicyResult, WritePolicy, WritePolicyResult,
    };
    use nostr_sdk::prelude::NotificationStream;

    use super::*;
    use crate::nostr::mls::SessionHost;
    use crate::nostr::KIND_GROUP_MESSAGE;
    use crate::relay::recording_front::{Gate, RecordingFront};
    use crate::relay::scripted_relay::{Frame, ScriptedRelay, Verdict};

    /// What a local relay's policy hands back.
    type PolicyFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

    #[test]
    fn validate_relay_urls_rejects_plaintext() {
        let relays = vec!["ws://insecure.relay.com".to_string()];
        let result = RelayManager::validate_relay_urls(&relays);

        assert!(matches!(
            result,
            Err(RelayError::InvalidUrl(InvalidUrlReason::PlaintextWs))
        ));
    }

    /// The policy is about the scheme a URL HAS, not about how its text
    /// begins: each of these parses as plaintext `ws`.
    #[test]
    fn a_plaintext_relay_is_refused_however_its_scheme_is_spelled() {
        for spelling in [
            "ws://relay.example",
            "WS://relay.example",
            "wS://relay.example",
            "ws:relay.example",
            " ws://relay.example",
        ] {
            assert!(
                matches!(
                    RelayManager::validate_single_relay_url(spelling),
                    Err(RelayError::InvalidUrl(InvalidUrlReason::PlaintextWs))
                ),
                "a plaintext relay passed the wss-only policy under another \
                 spelling of its scheme",
            );
        }
        assert!(
            RelayManager::validate_single_relay_url("WSS://Relay.Example").is_ok(),
            "an encrypted relay is accepted however its scheme is spelled",
        );
    }

    #[test]
    fn validate_relay_urls_accepts_wss() {
        let relays = vec!["wss://relay.damus.io".to_string()];
        let result = RelayManager::validate_relay_urls(&relays);

        assert!(result.is_ok());
    }

    #[test]
    fn validate_relay_urls_rejects_multiple_plaintext() {
        let relays = vec![
            "wss://good.relay.com".to_string(),
            "ws://bad.relay.com".to_string(),
        ];
        let result = RelayManager::validate_relay_urls(&relays);

        assert!(result.is_err());
    }

    #[test]
    fn validate_relay_urls_accepts_multiple_wss() {
        let relays = vec![
            "wss://relay.damus.io".to_string(),
            "wss://relay.primal.net".to_string(),
            "wss://nos.lol".to_string(),
        ];
        let result = RelayManager::validate_relay_urls(&relays);

        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 3);
    }

    #[test]
    fn validate_relay_urls_empty_list() {
        let relays: Vec<String> = vec![];
        let result = RelayManager::validate_relay_urls(&relays);

        assert!(result.is_ok());
        assert!(result.unwrap().is_empty());
    }

    #[test]
    fn validate_relay_urls_invalid_url_format() {
        let relays = vec!["not-a-url".to_string()];
        let result = RelayManager::validate_relay_urls(&relays);

        assert!(matches!(result, Err(RelayError::InvalidUrl(_))));
    }

    // ----------------------------------------------------------------------
    // ws:// loopback test opt-in (debug-only)
    //
    // Install-once OnceLock semantics mean the flag pollutes any test that
    // runs in the same binary. Cargo's default per-binary process isolation
    // does NOT extend to inter-test isolation within a binary, so each
    // negative-path test below explicitly avoids depending on the flag's
    // pre-state. The positive-path test runs last (alphabetically last
    // among its file's tests via the `_z_` prefix would be unreliable
    // because cargo doesn't guarantee ordering), so we instead encode the
    // host-rejection check as a unit assertion on `is_allowed_ws_loopback`
    // directly — it only reads the flag, so the positive and negative
    // sub-cases compose without ordering hazard.
    // ----------------------------------------------------------------------

    #[test]
    fn is_allowed_ws_loopback_rejects_when_flag_unset() {
        // Without the flag, every ws:// URL must be rejected even for
        // loopback. Note: this assertion is robust to flag state set by
        // another test in the same binary, because if the flag IS set,
        // the host-list still gates the result.
        if ALLOW_WS_LOOPBACK_FOR_TEST.get().is_none() {
            assert!(!RelayManager::is_allowed_ws_loopback("ws://localhost:7777"));
        }
    }

    #[test]
    fn is_allowed_ws_loopback_rejects_nonloopback_hosts() {
        // Set the flag (idempotent for repeat runs within a binary).
        let _ = allow_ws_loopback_for_test();
        // Public + LAN + bogus + 0.0.0.0 must all stay rejected.
        for host in [
            "ws://relay.damus.io",
            "ws://192.168.1.10:7777",
            "ws://10.0.0.5:7777",  // similar prefix but NOT 10.0.2.2
            "ws://0.0.0.0:7777",   // wildcard, not loopback
            "ws://relay.example/", // FQDN
        ] {
            assert!(
                !RelayManager::is_allowed_ws_loopback(host),
                "expected {host} to be rejected even with the opt-in installed",
            );
        }
    }

    #[test]
    fn is_allowed_ws_loopback_accepts_loopback_hosts_when_optin_installed() {
        let _ = allow_ws_loopback_for_test();
        for host in [
            "ws://localhost:7777",
            "ws://127.0.0.1:7777",
            "ws://[::1]:7777",
            "ws://10.0.2.2:7777",
        ] {
            assert!(
                RelayManager::is_allowed_ws_loopback(host),
                "expected {host} to be accepted once the opt-in is installed",
            );
        }
    }

    #[test]
    fn validate_relay_urls_accepts_ws_loopback_with_optin() {
        let _ = allow_ws_loopback_for_test();
        // strfry-style URL the e2e harness uses.
        let relays = vec!["ws://10.0.2.2:7777".to_string()];
        let result = RelayManager::validate_relay_urls(&relays);
        assert!(
            result.is_ok(),
            "ws:// loopback must round-trip the validator with the opt-in installed"
        );
    }

    #[test]
    fn allow_ws_loopback_for_test_install_once() {
        // First install may or may not be the first call in this binary,
        // but a subsequent install MUST always error.
        let _ = allow_ws_loopback_for_test();
        let err =
            allow_ws_loopback_for_test().expect_err("second install must report already-installed");
        assert!(err.contains("already installed"), "got: {err}");
    }

    #[tokio::test]
    async fn fetch_events_per_relay_plaintext_is_a_non_responder_not_a_whole_probe_error() {
        // A plaintext ws:// URL is fault-isolated PER relay: it yields one
        // `responded == false` outcome instead of collapsing the whole probe.
        // This is what stops a single bad own-relay entry from disabling
        // maintenance for the user's other, valid relays. The outcome is never
        // a responder (fail-closed: never a republish target, never "healthy").
        let manager = RelayManager::new();
        let filter = Filter::new().kind(Kind::GiftWrap).limit(1);
        let result = manager
            .fetch_events_per_relay(filter, &["ws://insecure.relay.com".to_string()])
            .await
            .expect("a bad url must not fail the whole probe");
        assert_eq!(result.len(), 1, "one input url ⇒ one per-relay outcome");
        assert!(
            !result[0].responded,
            "a plaintext ws:// url is a non-responder (never a republish target)"
        );
        assert!(result[0].events.is_empty());
    }

    #[tokio::test]
    async fn fetch_events_per_relay_invalid_url_is_a_non_responder_not_a_whole_probe_error() {
        let manager = RelayManager::new();
        let filter = Filter::new().kind(Kind::GiftWrap).limit(1);
        let result = manager
            .fetch_events_per_relay(filter, &["not-a-url".to_string()])
            .await
            .expect("a malformed url must not fail the whole probe");
        assert_eq!(result.len(), 1, "one input url ⇒ one per-relay outcome");
        assert!(
            !result[0].responded,
            "a malformed url is a non-responder (never a republish target)"
        );
        assert!(result[0].events.is_empty());
    }

    #[tokio::test]
    async fn fetch_events_per_relay_empty_returns_empty() {
        // No relays => no connections attempted => an empty outcome list,
        // never an error. The Invitations refresh relies on this to render
        // its zero-relays state without pinging anything.
        let manager = RelayManager::new();
        let filter = Filter::new().kind(Kind::GiftWrap).limit(1);
        let result = manager.fetch_events_per_relay(filter, &[]).await;
        assert!(result.is_ok());
        assert!(result.unwrap().is_empty());
    }

    #[tokio::test]
    async fn fetch_events_per_relay_one_bad_url_does_not_collapse_the_probe() {
        // HEADLINE robustness fix: a single malformed URL in the relay set must
        // NOT collapse the whole probe. Before the fix, `validate_relay_urls`
        // ran up-front with `?`, so ONE bad entry returned a top-level Err and
        // NONE of the (valid) relays were probed at all — silently disabling
        // maintenance for every good relay.
        //
        // After the fix the probe validates PER relay: the malformed entry
        // becomes one non-responder outcome while the well-formed relays are
        // each attempted independently. We use a well-formed `wss://` URL to an
        // unreachable host as the "valid" relay: it is a non-responder too
        // (handshake fails), but crucially it is STILL PRESENT in the per-relay
        // outcome list, proving the bad URL did not abort the batch. (Live
        // responder behaviour is covered by the MockRelay integration test.)
        let manager = RelayManager::new();
        let filter = Filter::new().kind(Kind::GiftWrap).limit(1);

        let bad = "not-a-url".to_string();
        // Documentation-reserved TLD; well-formed wss:// that resolves nowhere.
        let good_but_unreachable = "wss://relay.invalid.example".to_string();
        let relays = vec![bad.clone(), good_but_unreachable.clone()];

        let outcomes = manager
            .fetch_events_per_relay(filter, &relays)
            .await
            .expect("one bad url must not fail the whole probe");

        // Both inputs yield a per-relay outcome — the malformed one did NOT
        // short-circuit the valid one out of the batch (the mutation this test
        // kills: revert to `validate_relay_urls(relays)?` ⇒ this call is Err ⇒
        // `.expect` panics / zero probed relays).
        assert_eq!(outcomes.len(), 2, "each input url ⇒ one per-relay outcome");

        // The malformed URL is echoed back verbatim and is a non-responder
        // (fail-closed: never a republish target, never healthy).
        let bad_outcome = outcomes
            .iter()
            .find(|o| o.relay_url == bad)
            .expect("the malformed url must appear as its own outcome");
        assert!(
            !bad_outcome.responded,
            "a malformed url is structurally a non-responder"
        );
        assert!(bad_outcome.events.is_empty());

        // The well-formed relay was independently attempted (present in the
        // outcomes under its canonical url) rather than skipped.
        assert!(
            outcomes.iter().any(|o| o.relay_url == good_but_unreachable),
            "the well-formed relay must be probed independently of the bad one"
        );
    }

    #[test]
    fn new_creates_manager() {
        let manager = RelayManager::new();
        // Just verify it can be created without panicking
        drop(manager);
    }

    #[test]
    fn default_creates_manager() {
        let manager = RelayManager::default();
        drop(manager);
    }

    // ----------------------------------------------------------------------
    // publish_with_retry — bounded, idempotent retry policy
    //
    // The send logic is injected as a closure, so these cover the retry
    // policy end-to-end without a live relay. `Duration::ZERO` backoff keeps
    // them instant.
    // ----------------------------------------------------------------------

    fn dummy_publish_result(accepted: bool) -> PublishResult {
        PublishResult {
            event_id: nostr::prelude::EventId::from_slice(&[0u8; 32]).expect("32-byte id"),
            accepted_by: if accepted {
                vec!["wss://relay.example.com".to_string()]
            } else {
                vec![]
            },
            rejected_by: vec![],
            failed: vec![],
        }
    }

    #[tokio::test]
    async fn publish_with_retry_returns_on_first_success() {
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async { Ok(dummy_publish_result(true)) }
            },
        )
        .await;
        assert!(result.expect("success").is_success());
        assert_eq!(calls.get(), 1, "must not retry after the first acceptance");
    }

    #[tokio::test]
    async fn publish_with_retry_recovers_from_cold_connection() {
        // First two attempts reach the relays but get no OK (empty
        // accepted_by) — the cold-connect race — then the third lands.
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |attempt| async move {
                if attempt < 2 {
                    Ok(dummy_publish_result(false))
                } else {
                    Ok(dummy_publish_result(true))
                }
            },
        )
        .await;
        assert!(result.expect("eventual success").is_success());
    }

    #[tokio::test]
    async fn publish_with_retry_recovers_from_transport_error() {
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |attempt| async move {
                if attempt == 0 {
                    Err(RelayError::Timeout("cold socket".to_string()))
                } else {
                    Ok(dummy_publish_result(true))
                }
            },
        )
        .await;
        assert!(result.expect("recovered").is_success());
    }

    /// A publish every relay refused on timestamp grounds is not offered
    /// again however old the event is — the retry would carry the same
    /// timestamp — though for an event signed hours ago the refusal is no
    /// verdict on this device's clock.
    #[tokio::test]
    async fn an_old_event_every_relay_refused_on_timestamp_grounds_is_not_retried() {
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 3 * 3600,
            |_| {
                calls.set(calls.get() + 1);
                async {
                    Ok(rejected_publish_result(&[
                        "blocked: event too old",
                        "invalid: created_at too old",
                    ]))
                }
            },
        )
        .await;
        assert!(
            matches!(result, Err(RelayError::AllRelaysFailed)) && calls.get() == 1,
            "an event every relay refused on timestamp grounds was offered again, or its age \
             was read as this clock ({result:?}, {} attempt(s))",
            calls.get(),
        );
    }

    #[tokio::test]
    async fn publish_with_retry_exhausts_then_returns_all_relays_failed() {
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async { Ok(dummy_publish_result(false)) }
            },
        )
        .await;
        assert!(matches!(result, Err(RelayError::AllRelaysFailed)));
        assert_eq!(calls.get(), 3, "must use the full attempt budget");
    }

    // ----------------------------------------------------------------------
    // Device-clock rejections. These are the tests that prove
    // `relay::clock_skew` is REACHED from the production publish path rather
    // than merely existing: they drive `publish_with_retry` — the same
    // function `RelayManager::publish_event` calls — with the wire text a
    // spec-conformant relay actually returns.
    // ----------------------------------------------------------------------

    /// A no-acceptance result whose relays all rejected with `reason`.
    fn rejected_publish_result(reasons: &[&str]) -> PublishResult {
        PublishResult {
            event_id: nostr::prelude::EventId::from_slice(&[0u8; 32]).expect("32-byte id"),
            accepted_by: vec![],
            rejected_by: reasons
                .iter()
                .enumerate()
                .map(|(i, r)| (format!("wss://relay{i}.example.com"), (*r).to_string()))
                .collect(),
            failed: vec![],
        }
    }

    #[tokio::test]
    async fn publish_with_retry_reports_a_clock_rejection_instead_of_swallowing_it() {
        // Before the fix this returned a bare `AllRelaysFailed` and the
        // relay's stated reason never left this function — the fast-clock
        // failure mode was invisible to every layer above.
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |_| async {
                Ok(rejected_publish_result(&[
                    "invalid: event too far off from the current time",
                ]))
            },
        )
        .await;
        assert!(
            matches!(
                result,
                Err(RelayError::DeviceClockRejected {
                    complaint: clock_skew::DeviceClockComplaint::Unspecified
                })
            ),
            "a timestamp rejection must survive the retry loop as a clock \
             diagnosis, not collapse to AllRelaysFailed"
        );
    }

    #[tokio::test]
    async fn publish_with_retry_stops_retrying_a_hopeless_clock_rejection() {
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async {
                    Ok(rejected_publish_result(&[
                        "invalid: created_at is in the future",
                    ]))
                }
            },
        )
        .await;
        assert!(matches!(
            result,
            Err(RelayError::DeviceClockRejected {
                complaint: clock_skew::DeviceClockComplaint::Ahead
            })
        ));
        assert_eq!(
            calls.get(),
            1,
            "re-offering the same signed event with the same created_at to a \
             relay that already judged it out of range cannot succeed"
        );
    }

    #[tokio::test]
    async fn publish_with_retry_keeps_retrying_a_mixed_rejection() {
        // One relay blames the clock, another rate-limits. The second may well
        // accept next time, so the normal retry budget must stand — and the
        // clock diagnosis must still be the reported cause when it does not.
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async {
                    Ok(rejected_publish_result(&[
                        "invalid: event too far off from the current time",
                        "rate-limited: slow down",
                    ]))
                }
            },
        )
        .await;
        assert!(matches!(
            result,
            Err(RelayError::DeviceClockRejected {
                complaint: clock_skew::DeviceClockComplaint::Unspecified
            })
        ));
        assert_eq!(calls.get(), 3, "a recoverable relay must still be retried");
    }

    #[tokio::test]
    async fn publish_with_retry_does_not_blame_the_clock_for_ordinary_rejections() {
        // The negative control for the whole mechanism: a non-timestamp
        // rejection must keep producing the historical error, or every
        // ordinary outage would be misreported to the user as a broken clock.
        let result = publish_with_retry(
            2,
            Duration::ZERO,
            || 0,
            |_| async { Ok(rejected_publish_result(&["blocked: pubkey not allowed"])) },
        )
        .await;
        assert!(matches!(result, Err(RelayError::AllRelaysFailed)));
    }

    #[tokio::test]
    async fn publish_with_retry_prefers_a_later_acceptance_over_a_clock_rejection() {
        // A transient clock complaint from one attempt must not mask a
        // subsequent success (e.g. the user fixed the clock, or a second relay
        // came up).
        let result = publish_with_retry(
            3,
            Duration::ZERO,
            || 0,
            |attempt| async move {
                if attempt == 0 {
                    Ok(rejected_publish_result(&[
                        "invalid: event too far off from the current time",
                        "rate-limited: slow down",
                    ]))
                } else {
                    Ok(dummy_publish_result(true))
                }
            },
        )
        .await;
        assert!(result.expect("later acceptance wins").is_success());
    }

    #[tokio::test]
    async fn publish_with_retry_surfaces_last_transport_error() {
        let result = publish_with_retry(
            2,
            Duration::ZERO,
            || 0,
            |_| async { Err(RelayError::Timeout("still cold".to_string())) },
        )
        .await;
        assert!(matches!(result, Err(RelayError::Timeout(_))));
    }

    #[tokio::test]
    async fn publish_with_retry_honours_single_attempt() {
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            1,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async { Ok(dummy_publish_result(false)) }
            },
        )
        .await;
        assert!(matches!(result, Err(RelayError::AllRelaysFailed)));
        assert_eq!(calls.get(), 1, "max_attempts=1 must not retry");
    }

    /// The ladder's wall-clock cost is `attempts × attempt + (attempts − 1) ×
    /// backoff`: the backoff runs BETWEEN attempts and never after the last
    /// one. That relation is what bounds how long a single publish keeps the
    /// radio awake, so it is pinned rather than left to the doc comment.
    ///
    /// Pure futures under a paused clock — with no I/O to wait on, tokio
    /// auto-advances straight to each deadline, so the elapsed time is exact
    /// and the test costs no wall clock. Measured against a real socket the
    /// same assertion would race the handshake.
    #[tokio::test(start_paused = true)]
    async fn publish_with_retry_pays_the_backoff_between_attempts_and_never_after_the_last() {
        let backoff = Duration::from_secs(7);

        let started = tokio::time::Instant::now();
        let exhausted = publish_with_retry(
            3,
            backoff,
            || 0,
            |_| async { Ok(dummy_publish_result(false)) },
        )
        .await;
        assert!(matches!(exhausted, Err(RelayError::AllRelaysFailed)));
        assert_eq!(
            started.elapsed(),
            backoff * 2,
            "three attempts pay two backoffs, and none after the final one",
        );

        let started = tokio::time::Instant::now();
        publish_with_retry(
            3,
            backoff,
            || 0,
            |_| async { Ok(dummy_publish_result(true)) },
        )
        .await
        .expect("first attempt accepted");
        assert_eq!(
            started.elapsed(),
            Duration::ZERO,
            "a publish that lands on the first attempt pays no backoff at all",
        );
    }

    #[tokio::test]
    async fn publish_with_retry_clamps_zero_attempts_to_one() {
        let calls = std::cell::Cell::new(0u32);
        let _ = publish_with_retry(
            0,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async { Ok(dummy_publish_result(false)) }
            },
        )
        .await;
        assert_eq!(calls.get(), 1, "zero attempts clamps to a single try");
    }

    // ----------------------------------------------------------------------
    // Profile-plane publish: a shorter ladder that harvests every ack.
    //
    // The transport is kind-agnostic, and these tests deliberately publish a
    // kind-1: a kind-0 may only be constructed inside `haven-core/src/profile`
    // (CI-enforced by check_profile_privacy_boundaries.sh check 4), and nothing
    // under test here depends on the kind.
    // ----------------------------------------------------------------------

    /// One relay's clock complaint, plus optionally one relay that said nothing.
    fn clock_rejection_harvest(with_a_silent_relay: bool) -> PublishResult {
        PublishResult {
            event_id: nostr::prelude::EventId::from_slice(&[0u8; 32]).expect("32-byte id"),
            accepted_by: vec![],
            rejected_by: vec![(
                "wss://answered.example.com".to_string(),
                "invalid: created_at is in the future".to_string(),
            )],
            failed: if with_a_silent_relay {
                vec!["wss://silent.example.com".to_string()]
            } else {
                vec![]
            },
        }
    }

    /// Renamed with the location path's move off this ladder: `publish_event`
    /// is now the COMMIT/welcome/key-package/relay-list ladder, and the
    /// location worst case is pinned separately (and is shorter than both) by
    /// `location_ladder_worst_case_equals_one_publish_attempt`.
    #[test]
    fn profile_publish_ladder_is_strictly_shorter_than_the_commit_ladder() {
        // Worst case for a ladder: every attempt pays a full handshake plus a
        // full per-relay wait, with a backoff between attempts.
        let worst = |attempts: u32, wait: Duration, backoff: Duration| {
            CONNECTION_TIMEOUT.saturating_mul(attempts)
                + wait.saturating_mul(attempts)
                + backoff.saturating_mul(attempts.saturating_sub(1))
        };
        let profile = worst(
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            PROFILE_PUBLISH_ACK_TIMEOUT,
            PROFILE_PUBLISH_RETRY_BACKOFF,
        );
        let commit = worst(MAX_PUBLISH_ATTEMPTS, DEFAULT_TIMEOUT, PUBLISH_RETRY_BACKOFF);

        assert_eq!(
            profile,
            Duration::from_secs(23),
            "the documented profile worst case moved",
        );
        assert!(
            profile < commit,
            "a user is waiting on the profile publish and the edit survives a \
             failure in the outbox; a commit that is neither confirmed nor \
             rolled back forks the group, so it keeps the longer ladder: \
             {profile:?} vs {commit:?}",
        );
        assert!(
            PROFILE_PUBLISH_ACK_TIMEOUT < DEFAULT_TIMEOUT,
            "the per-relay ack bound must be strictly tighter than the pooled \
             send's own wait, or it is not the deadline that fires",
        );
    }

    #[tokio::test]
    async fn profile_publish_succeeds_on_a_partial_ack_and_still_reports_the_rest() {
        // One acceptance is enough to succeed — but the relays that refused and
        // the relay that never answered must survive into the result, because
        // that is how the caller learns the edit is only partially covered and
        // must stay pending.
        let harvest = PublishResult {
            event_id: nostr::prelude::EventId::from_slice(&[0u8; 32]).expect("32-byte id"),
            accepted_by: vec!["wss://took-it.example.com".to_string()],
            rejected_by: vec![(
                "wss://refused.example.com".to_string(),
                "rate-limited: slow down".to_string(),
            )],
            failed: vec!["wss://silent.example.com".to_string()],
        };
        let result = publish_with_retry(
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            Duration::ZERO,
            || 0,
            |_| {
                let harvest = harvest.clone();
                async move { profile_attempt_outcome(harvest) }
            },
        )
        .await
        .expect("one acceptance is a successful publish");

        assert!(result.is_success());
        assert_eq!(result.accepted_by.len(), 1);
        assert_eq!(result.rejected_by.len(), 1);
        assert_eq!(
            result.failed.len(),
            1,
            "an unanswered relay must be reported, not swallowed by the success",
        );
        assert_eq!(result.total_attempted(), 3, "every relay is accounted for");
    }

    #[tokio::test]
    async fn profile_publish_fails_when_no_relay_accepted() {
        let harvest = PublishResult {
            event_id: nostr::prelude::EventId::from_slice(&[0u8; 32]).expect("32-byte id"),
            accepted_by: vec![],
            rejected_by: vec![(
                "wss://refused.example.com".to_string(),
                "rate-limited: slow down".to_string(),
            )],
            failed: vec![],
        };
        let result = publish_with_retry(
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            Duration::ZERO,
            || 0,
            |_| {
                let harvest = harvest.clone();
                async move { profile_attempt_outcome(harvest) }
            },
        )
        .await;
        assert!(matches!(result, Err(RelayError::AllRelaysFailed)));
    }

    #[tokio::test]
    async fn a_silent_relay_keeps_profile_retries_alive_past_a_clock_verdict() {
        // THE trap this pins: `publish_retry_is_hopeless` reads `rejected_by`
        // alone, so a harvest whose only ANSWER blamed the device clock looks
        // provably hopeless — even when another relay never spoke at all and
        // has, by definition, no opinion about our timestamp. Abandoning the
        // publish after one attempt on that basis would strand the edit.
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async { profile_attempt_outcome(clock_rejection_harvest(true)) }
            },
        )
        .await;

        assert!(result.is_err(), "nothing was accepted");
        assert_eq!(
            calls.get(),
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            "the silent relay must still get its second chance",
        );
    }

    #[tokio::test]
    async fn a_fully_answered_clock_rejection_still_stops_the_profile_ladder() {
        // The negative control for the test above: with every relay answering,
        // the clock verdict IS the whole truth about this event, and re-offering
        // the same `created_at` cannot succeed. The early exit must survive.
        let calls = std::cell::Cell::new(0u32);
        let result = publish_with_retry(
            PROFILE_PUBLISH_MAX_ATTEMPTS,
            Duration::ZERO,
            || 0,
            |_| {
                calls.set(calls.get() + 1);
                async { profile_attempt_outcome(clock_rejection_harvest(false)) }
            },
        )
        .await;

        assert!(matches!(
            result,
            Err(RelayError::DeviceClockRejected {
                complaint: clock_skew::DeviceClockComplaint::Ahead
            })
        ));
        assert_eq!(calls.get(), 1, "a unanimous clock verdict is not retried");
    }

    /// A TCP listener that completes the connection and then says nothing.
    ///
    /// This is the wedged-relay shape, distinct from a departed one (which
    /// refuses the connection and fails fast): the WebSocket handshake can only
    /// end at the connection timeout, and any send into it can only end at the
    /// ack bound. Accepted sockets are held so the peer never sees EOF.
    async fn hung_relay_url() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let port = listener.local_addr().expect("local addr").port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(hold_socket_open_in_silence(socket));
            }
        });
        format!("ws://127.0.0.1:{port}")
    }

    /// Owns an accepted socket for the rest of the test without ever writing to
    /// it. Dropping it instead would close the connection, and the peer would
    /// fail fast rather than wait — which is the opposite of "hung".
    async fn hold_socket_open_in_silence(_socket: tokio::net::TcpStream) {
        std::future::pending::<()>().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn profile_publish_harvests_every_ack_despite_a_hung_relay() {
        // The reason this path exists: one relay that never answers must not
        // cost the acks the others gave. The ack bound is injected (rather than
        // the production 6 s) so the test spends only the connection timeout the
        // wedged socket forces, and no wall-clock assertion depends on either.
        let _ = allow_ws_loopback_for_test();
        let alpha = LocalRelay::new();
        alpha.run().await.expect("local relay alpha runs");
        let beta = LocalRelay::new();
        beta.run().await.expect("local relay beta runs");

        let urls = RelayManager::validate_relay_urls(&[
            alpha.url().await.to_string(),
            beta.url().await.to_string(),
            hung_relay_url().await,
        ])
        .expect("ws:// loopback urls validate with the opt-in installed");

        let event = nostr::prelude::EventBuilder::new(Kind::TextNote, "harvest me")
            .finalize(&nostr::prelude::Keys::generate())
            .expect("sign");

        let manager = RelayManager::new();
        let result = RelayManager::try_publish_once_harvesting(
            &manager.client,
            &urls,
            &event,
            Duration::from_millis(500),
        )
        .await;

        assert_eq!(
            result.accepted_by.len(),
            2,
            "both live relays acknowledged; a wedged third relay must not \
             discard their acks: {result:?}",
        );
        assert!(result.is_success());
        assert_eq!(
            result.total_attempted(),
            3,
            "every relay lands in exactly one bucket: {result:?}",
        );
    }

    // ------------------------------------------------------------------
    // NIP-65 relay tag parsing tests
    // ------------------------------------------------------------------

    /// Helper to build a `Tags` from a vec of parsed tags.
    fn make_tags(tag_data: Vec<Vec<&str>>) -> nostr::prelude::Tags {
        let tags: Vec<nostr::prelude::Tag> = tag_data
            .into_iter()
            .map(|t| nostr::prelude::Tag::parse(t).expect("should parse tag"))
            .collect();
        nostr::prelude::Tags::from_list(tags)
    }

    /// What Haven takes from another account's signed kind 10002 carrying
    /// `tags`.
    fn nip65_of(tags: nostr::prelude::Tags) -> Nip65Relays {
        let list = nostr::prelude::EventBuilder::new(Kind::RelayList, "")
            .tags(tags)
            .finalize(&nostr::prelude::Keys::generate())
            .expect("a relay list signs");
        RelayManager::nip65_relays(&list)
    }

    #[test]
    fn nip65_includes_unmarked_relay() {
        let tags = make_tags(vec![vec!["r", "wss://relay.example.com"]]);
        let relays = nip65_of(tags).read;
        assert_eq!(relays, vec!["wss://relay.example.com"]);
    }

    #[test]
    fn nip65_includes_read_marked_relay() {
        let tags = make_tags(vec![vec!["r", "wss://read.example.com", "read"]]);
        let relays = nip65_of(tags).read;
        assert_eq!(relays, vec!["wss://read.example.com"]);
    }

    #[test]
    fn nip65_excludes_write_only_relay() {
        let tags = make_tags(vec![vec!["r", "wss://write.example.com", "write"]]);
        let relays = nip65_of(tags).read;
        assert!(relays.is_empty(), "Write-only relays must be excluded");
    }

    #[test]
    fn nip65_mixed_markers_filters_correctly() {
        let tags = make_tags(vec![
            vec!["r", "wss://both.example.com"],
            vec!["r", "wss://read.example.com", "read"],
            vec!["r", "wss://write.example.com", "write"],
        ]);
        let relays = nip65_of(tags).read;
        assert_eq!(
            relays,
            vec!["wss://both.example.com", "wss://read.example.com"]
        );
    }

    #[test]
    fn nip65_excludes_non_wss_urls() {
        let tags = make_tags(vec![
            vec!["r", "ws://insecure.example.com"],
            vec!["r", "http://web.example.com"],
            vec!["r", "wss://secure.example.com"],
        ]);
        let relays = nip65_of(tags).read;
        assert_eq!(relays, vec!["wss://secure.example.com"]);
    }

    #[test]
    fn nip65_empty_tags_returns_empty() {
        let tags = nostr::prelude::Tags::from_list(vec![]);
        let relays = nip65_of(tags).read;
        assert!(relays.is_empty());
    }

    #[test]
    fn nip65_ignores_non_r_tags() {
        let tags = make_tags(vec![
            vec!["p", "wss://not-a-relay.example.com"],
            vec!["e", "wss://also-not.example.com"],
            vec!["r", "wss://real-relay.example.com"],
        ]);
        let relays = nip65_of(tags).read;
        assert_eq!(relays, vec!["wss://real-relay.example.com"]);
    }

    // ------------------------------------------------------------------
    // NIP-65 WRITE-relay extraction (mirror of the read-relay tests above)
    // ------------------------------------------------------------------

    #[test]
    fn nip65_write_includes_unmarked_relay() {
        let tags = make_tags(vec![vec!["r", "wss://relay.example.com"]]);
        let relays = nip65_of(tags).write;
        assert_eq!(relays, vec!["wss://relay.example.com"]);
    }

    #[test]
    fn nip65_write_includes_write_marked_relay() {
        let tags = make_tags(vec![vec!["r", "wss://write.example.com", "write"]]);
        let relays = nip65_of(tags).write;
        assert_eq!(relays, vec!["wss://write.example.com"]);
    }

    #[test]
    fn nip65_write_excludes_read_only_relay() {
        let tags = make_tags(vec![vec!["r", "wss://read.example.com", "read"]]);
        let relays = nip65_of(tags).write;
        assert!(relays.is_empty(), "Read-only relays must be excluded");
    }

    #[test]
    fn nip65_write_mixed_markers_filters_correctly() {
        let tags = make_tags(vec![
            vec!["r", "wss://both.example.com"],
            vec!["r", "wss://read.example.com", "read"],
            vec!["r", "wss://write.example.com", "write"],
        ]);
        let relays = nip65_of(tags).write;
        assert_eq!(
            relays,
            vec!["wss://both.example.com", "wss://write.example.com"]
        );
    }

    #[test]
    fn nip65_write_excludes_non_wss_urls() {
        let tags = make_tags(vec![
            vec!["r", "ws://insecure.example.com"],
            vec!["r", "http://web.example.com"],
            vec!["r", "wss://secure.example.com"],
        ]);
        let relays = nip65_of(tags).write;
        assert_eq!(relays, vec!["wss://secure.example.com"]);
    }

    #[test]
    fn nip65_write_empty_tags_returns_empty() {
        let tags = nostr::prelude::Tags::from_list(vec![]);
        let relays = nip65_of(tags).write;
        assert!(relays.is_empty());
    }

    // ------------------------------------------------------------------
    // How a NIP-65 entry is read, in both directions
    // ------------------------------------------------------------------

    /// `n` distinct dialable relays, in order.
    fn dialable_relays(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("wss://r{i}.example.com")).collect()
    }

    /// An unmarked entry for each of `urls`.
    fn unmarked(urls: &[String]) -> Vec<Vec<&str>> {
        urls.iter().map(|url| vec!["r", url.as_str()]).collect()
    }

    /// NIP-65 defines `read`, `write` and no marker: an entry marked any other
    /// way is not a relay to dial, and leaves the entries beside it alone.
    #[test]
    fn nip65_skips_an_entry_with_a_marker_nip65_does_not_define() {
        for marker in ["", "both", "readwrite", "read ", "reads"] {
            let nip65 = nip65_of(make_tags(vec![
                vec!["r", "wss://unknown.example.com", marker],
                vec!["r", "wss://both.example.com"],
            ]));
            assert_eq!(nip65.read, ["wss://both.example.com"], "marker {marker:?}");
            assert_eq!(nip65.write, ["wss://both.example.com"], "marker {marker:?}");
        }
    }

    #[test]
    fn nip65_reads_a_marker_ignoring_ascii_case() {
        let nip65 = nip65_of(make_tags(vec![
            vec!["r", "wss://read1.example.com", "READ"],
            vec!["r", "wss://write1.example.com", "WRITE"],
            vec!["r", "wss://read2.example.com", "Read"],
            vec!["r", "wss://write2.example.com", "wRiTe"],
        ]));
        assert_eq!(
            nip65.read,
            ["wss://read1.example.com", "wss://read2.example.com"]
        );
        assert_eq!(
            nip65.write,
            ["wss://write1.example.com", "wss://write2.example.com"]
        );
    }

    #[test]
    fn nip65_trims_the_url_before_it_judges_a_repeat() {
        let nip65 = nip65_of(make_tags(vec![
            vec!["r", " wss://relay.example.com\t"],
            vec!["r", "wss://relay.example.com"],
            vec!["r", "  "],
        ]));
        assert_eq!(nip65.read, ["wss://relay.example.com"]);
        assert_eq!(nip65.write, ["wss://relay.example.com"]);
    }

    #[test]
    fn nip65_takes_the_marker_from_the_third_value_only() {
        let nip65 = nip65_of(make_tags(vec![
            vec!["r", "wss://read.example.com", "read", "write"],
            vec!["r", "wss://write.example.com", "write", "read", "x"],
            vec!["r", "wss://unknown.example.com", "x", "read", "write"],
        ]));
        assert_eq!(nip65.read, ["wss://read.example.com"]);
        assert_eq!(nip65.write, ["wss://write.example.com"]);
    }

    /// Each direction keeps its own first [`MAX_FOREIGN_LIST_RELAYS`] dialable
    /// entries in the order listed: an undialable entry spends no place, and
    /// neither does one listed for the other direction.
    #[test]
    fn nip65_caps_each_direction_over_the_entries_it_keeps_in_listed_order() {
        let undialable: Vec<String> = (0..=MAX_FOREIGN_LIST_RELAYS)
            .map(|i| format!("wss://10.0.0.{i}"))
            .collect();
        let relays = dialable_relays(2 * (MAX_FOREIGN_LIST_RELAYS + 4));
        let (reads, writes) = relays.split_at(MAX_FOREIGN_LIST_RELAYS + 4);
        let mut tags = unmarked(&undialable);
        for (read, write) in reads.iter().zip(writes) {
            tags.push(vec!["r", read, "read"]);
            tags.push(vec!["r", write, "write"]);
        }

        let nip65 = nip65_of(make_tags(tags));
        assert_eq!(nip65.read, reads[..MAX_FOREIGN_LIST_RELAYS]);
        assert_eq!(nip65.write, writes[..MAX_FOREIGN_LIST_RELAYS]);
    }

    #[test]
    fn nip65_an_entry_skipped_for_its_marker_spends_no_place_under_the_cap() {
        let relays = dialable_relays(MAX_FOREIGN_LIST_RELAYS + 1);
        let mut tags = unmarked(&relays);
        tags[0].push("unknown");

        let nip65 = nip65_of(make_tags(tags));
        assert_eq!(nip65.read, relays[1..]);
        assert_eq!(nip65.write, relays[1..]);
    }

    #[test]
    fn nip65_an_upper_case_marker_spends_a_place_in_its_own_direction_only() {
        let relays = dialable_relays(MAX_FOREIGN_LIST_RELAYS + 1);
        let mut tags = unmarked(&relays);
        tags[0].push("READ");

        let nip65 = nip65_of(make_tags(tags));
        assert_eq!(nip65.read, relays[..MAX_FOREIGN_LIST_RELAYS]);
        assert_eq!(nip65.write, relays[1..]);
    }

    #[test]
    fn nip65_a_repeat_told_apart_by_spaces_alone_spends_no_place_under_the_cap() {
        let relays = dialable_relays(MAX_FOREIGN_LIST_RELAYS);
        let padded = format!(" {} ", relays[0]);
        let mut tags = unmarked(&relays);
        tags.insert(0, vec!["r", padded.as_str()]);

        let nip65 = nip65_of(make_tags(tags));
        assert_eq!(nip65.read, relays);
        assert_eq!(nip65.write, relays);
    }

    // ------------------------------------------------------------------
    // "relay" tag parsing tests (kind 10050 / 10051)
    // ------------------------------------------------------------------

    #[test]
    fn relay_tag_extracts_wss_url() {
        let tags = make_tags(vec![vec!["relay", "wss://inbox.example.com"]]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(relays, vec!["wss://inbox.example.com"]);
    }

    #[test]
    fn relay_tag_excludes_non_wss() {
        let tags = make_tags(vec![
            vec!["relay", "ws://insecure.example.com"],
            vec!["relay", "http://web.example.com"],
            vec!["relay", "wss://secure.example.com"],
        ]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(relays, vec!["wss://secure.example.com"]);
    }

    #[test]
    fn relay_tag_ignores_r_tags() {
        let tags = make_tags(vec![
            vec!["r", "wss://nip65.example.com"],
            vec!["relay", "wss://inbox.example.com"],
        ]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(relays, vec!["wss://inbox.example.com"]);
    }

    #[test]
    fn relay_tag_multiple_urls() {
        let tags = make_tags(vec![
            vec!["relay", "wss://inbox1.example.com"],
            vec!["relay", "wss://inbox2.example.com"],
        ]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(
            relays,
            vec!["wss://inbox1.example.com", "wss://inbox2.example.com"]
        );
    }

    #[test]
    fn relay_tag_empty_returns_empty() {
        let tags = nostr::prelude::Tags::from_list(vec![]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert!(relays.is_empty());
    }

    #[test]
    fn relay_tag_malformed_single_element_ignored() {
        let tags = make_tags(vec![
            vec!["relay"],
            vec!["relay", "wss://valid.example.com"],
        ]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(relays, vec!["wss://valid.example.com"]);
    }

    #[test]
    fn relay_tag_extra_element_still_accepted() {
        let tags = make_tags(vec![vec!["relay", "wss://relay.example.com", "extra"]]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(relays, vec!["wss://relay.example.com"]);
    }

    #[test]
    fn relay_tag_empty_url_excluded() {
        let tags = make_tags(vec![
            vec!["relay", ""],
            vec!["relay", "wss://valid.example.com"],
        ]);
        let relays = RelayManager::extract_relay_tag_urls(&tags);
        assert_eq!(relays, vec!["wss://valid.example.com"]);
    }

    /// Every extractor of another account's list, as the fetches apply them.
    fn foreign_extractions(url: &str) -> [Vec<String>; 3] {
        let tags = make_tags(vec![vec!["r", url], vec!["relay", url]]);
        let inbox = RelayManager::extract_relay_tag_urls(&tags);
        let nip65 = nip65_of(tags);
        [nip65.read, nip65.write, inbox]
    }

    /// Another account's list naming a host on the user's own network would
    /// otherwise point this device's sockets at it. Every host here is `wss://`,
    /// so the debug-only `ws://` loopback opt-in cannot excuse one.
    #[test]
    fn a_foreign_list_never_yields_a_loopback_or_non_public_host() {
        for refused in [
            "wss://127.0.0.1",
            "wss://127.8.9.10:7777",
            "wss://2130706433",
            "wss://0x7f.1",
            "wss://10.1.2.3",
            "wss://172.16.0.1",
            "wss://192.168.1.20",
            "wss://169.254.169.254",
            "wss://100.64.0.1",
            "wss://0.0.0.0",
            "wss://[::1]",
            "wss://[fe80::1]",
            "wss://[fd12:3456::1]",
            "wss://[::ffff:192.168.0.1]",
            "wss://localhost",
            "wss://LOCALHOST.",
            "wss://relay.localhost",
        ] {
            for extracted in foreign_extractions(refused) {
                assert!(extracted.is_empty(), "{refused} was kept");
            }
        }
        for kept in [
            "wss://relay.example.com",
            "wss://8.8.8.8",
            "wss://[2606:4700::1111]",
        ] {
            for extracted in foreign_extractions(kept) {
                assert_eq!(extracted, [kept]);
            }
        }
    }

    #[test]
    fn a_foreign_list_yields_at_most_the_cap_and_a_repeat_does_not_spend_it() {
        let distinct: Vec<String> = (0..MAX_FOREIGN_LIST_RELAYS + 4)
            .map(|i| format!("wss://r{i}.example.com"))
            .collect();
        let mut listed = vec!["wss://r0.example.com".to_owned(); 3];
        listed.extend(distinct.iter().cloned());
        let tags = make_tags(listed.iter().map(|url| vec!["r", url.as_str()]).collect());
        let relay_tags = make_tags(
            listed
                .iter()
                .map(|url| vec!["relay", url.as_str()])
                .collect(),
        );

        let expected = &distinct[..MAX_FOREIGN_LIST_RELAYS];
        let nip65 = nip65_of(tags);
        assert_eq!(nip65.read, expected);
        assert_eq!(nip65.write, expected);
        assert_eq!(RelayManager::extract_relay_tag_urls(&relay_tags), expected);
    }

    // ------------------------------------------------------------------
    // KeyPackage selection tests
    // ------------------------------------------------------------------

    /// A real, valid kind-30443 of `keys`'s account in slot `d`: a package its
    /// own session minted, tagged by the production builder.
    async fn published_key_package(keys: &nostr::prelude::Keys, d: &str) -> Event {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let host = SessionHost::open_unencrypted(
            dir.path(),
            keys,
            RelayManager::new().publish_client().clone(),
        )
        .unwrap_or_else(|_| panic!("a session opens"));
        crate::relay::maintenance::build_kp_maintenance_events(
            &host,
            keys,
            &["wss://own.example.com".to_string()],
            Some(d),
            None,
        )
        .await
        .expect("build")
        .event
    }

    /// `event` re-signed by `keys` as `kind` at `created_at_secs`, tags and
    /// content untouched.
    fn restamped(
        keys: &nostr::prelude::Keys,
        event: &Event,
        kind: Kind,
        created_at_secs: u64,
    ) -> Event {
        nostr::prelude::EventBuilder::new(kind, event.content.clone())
            .tags(event.tags.clone())
            .custom_created_at(nostr::prelude::Timestamp::from_secs(created_at_secs))
            .finalize(keys)
            .expect("event signing must succeed for tests")
    }

    fn slot(seed: u8) -> String {
        hex::encode([seed; 32])
    }

    fn invitable(account: &PublicKey, events: Vec<Event>) -> Option<Event> {
        match RelayManager::pick_keypackage_from_events(account, events, None) {
            Some(PickedKeyPackage::Invitable(event)) => Some(event),
            Some(PickedKeyPackage::Inadmissible(_) | PickedKeyPackage::PreMigration(_)) | None => {
                None
            }
        }
    }

    /// "Not found" is a claim about every relay that holds the account's
    /// packages, so only answers that ended in `EOSE` make it; a relay that
    /// never connected is no evidence either way, and one that connected and
    /// stopped short (`CLOSED`, timeout, intake cap) withholds it.
    #[test]
    fn absence_is_proven_only_by_finished_answers_from_every_connected_holder() {
        let answer = |responded: bool, drained: bool| RelayFetchOutcome {
            relay_url: String::new(),
            responded,
            drained,
            refused: false,
            events: Vec::new(),
        };
        let finished = answer(true, true);
        let cut_short = answer(true, false);
        let unreachable = answer(false, false);
        let rows: [(&str, bool, Vec<RelayFetchOutcome>, bool); 9] = [
            ("one holder finished", true, vec![finished.clone()], true),
            (
                "every holder finished",
                true,
                vec![finished.clone(), finished.clone()],
                true,
            ),
            (
                "an unreachable holder does not hold the verdict back",
                true,
                vec![unreachable.clone(), finished.clone()],
                true,
            ),
            (
                "a holder that connected and stopped short does",
                true,
                vec![finished.clone(), cut_short.clone()],
                false,
            ),
            ("no holder connected", true, vec![unreachable], false),
            ("every holder stopped short", true, vec![cut_short], false),
            ("no holder at all", true, Vec::new(), false),
            (
                "the 10002 lookup never finished, so the holders are unknown",
                false,
                vec![finished.clone()],
                false,
            ),
            (
                "nor does an unfinished 10002 lookup with every holder finished",
                false,
                vec![finished.clone(), finished],
                false,
            ),
        ];
        for (case, lists_answered, holders, proven) in rows {
            assert_eq!(absence_proven(lists_answered, &holders), proven, "{case}");
        }
    }

    /// The 10002 REQ names the holders, so it is held to the holders' rule: a
    /// discovery relay that connected and stopped short may serve a newer
    /// list naming other write relays.
    #[test]
    fn the_relay_list_answer_is_held_to_the_holders_rule() {
        let answer = |responded: bool, drained: bool| RelayFetchOutcome {
            relay_url: String::new(),
            responded,
            drained,
            refused: false,
            events: Vec::new(),
        };
        let (finished, cut_short, unreachable) = (
            answer(true, true),
            answer(true, false),
            answer(false, false),
        );
        let rows: [(&str, Vec<RelayFetchOutcome>, bool); 5] = [
            (
                "every indexer finished",
                vec![finished.clone(), finished.clone()],
                true,
            ),
            (
                "an unreachable indexer does not hold it back",
                vec![unreachable.clone(), finished.clone()],
                true,
            ),
            (
                "an indexer that connected and stopped short does",
                vec![cut_short.clone(), finished],
                false,
            ),
            ("no indexer connected", vec![unreachable], false),
            ("every indexer stopped short", vec![cut_short], false),
        ];
        for (case, lists, proven) in rows {
            assert_eq!(answered_whole(&lists), proven, "{case}");
        }
    }

    #[test]
    fn pick_keypackage_returns_none_for_empty_input() {
        let account = nostr::prelude::Keys::generate().public_key();
        assert!(RelayManager::pick_keypackage_from_events(&account, vec![], None).is_none());
    }

    #[tokio::test]
    async fn pick_keypackage_prefers_30443_over_443_even_when_443_is_newer() {
        let keys = nostr::prelude::Keys::generate();
        let kp = published_key_package(&keys, &slot(1)).await;
        let canonical_old = restamped(&keys, &kp, Kind::Custom(30443), 1_000);
        let legacy_new = restamped(&keys, &kp, Kind::MlsKeyPackage, 9_000);

        let picked = invitable(&keys.public_key(), vec![legacy_new, canonical_old.clone()])
            .expect("should pick a key package");

        assert_eq!(picked.id, canonical_old.id);
    }

    /// Within one slot the newest event is the slot (`transports/nostr.md:304-307`).
    #[tokio::test]
    async fn pick_keypackage_picks_the_newest_event_of_a_slot() {
        let keys = nostr::prelude::Keys::generate();
        let kp = published_key_package(&keys, &slot(1)).await;
        let old = restamped(&keys, &kp, Kind::Custom(30443), 1_000);
        let new = restamped(&keys, &kp, Kind::Custom(30443), 5_000);

        let picked =
            invitable(&keys.public_key(), vec![old, new.clone()]).expect("should pick a package");

        assert_eq!(picked.id, new.id);
    }

    /// A slot's newest event stands for the slot even when it is invalid: the
    /// older one may name material its owner already deleted.
    #[tokio::test]
    async fn an_invalid_newest_event_never_revives_the_one_it_replaced() {
        let keys = nostr::prelude::Keys::generate();
        let kp = published_key_package(&keys, &slot(1)).await;
        let valid_old = restamped(&keys, &kp, Kind::Custom(30443), 1_000);
        let mut hollow = kp;
        hollow.content = String::new();
        let invalid_new = restamped(&keys, &hollow, Kind::Custom(30443), 5_000);

        assert!(invitable(&keys.public_key(), vec![valid_old, invalid_new]).is_none());
    }

    /// Relays choose the order they answer in; a timestamp tie must not hand
    /// them the choice of package.
    #[tokio::test]
    async fn pick_keypackage_breaks_a_timestamp_tie_by_the_lower_id_in_any_order() {
        let keys = nostr::prelude::Keys::generate();
        let (first, second) = (
            published_key_package(&keys, &slot(1)).await,
            published_key_package(&keys, &slot(1)).await,
        );
        let a = restamped(&keys, &first, Kind::Custom(30443), 5_000);
        let b = restamped(&keys, &second, Kind::Custom(30443), 5_000);
        let lower = if a.id < b.id { a.id } else { b.id };

        for order in [vec![a.clone(), b.clone()], vec![b, a]] {
            let picked = invitable(&keys.public_key(), order).expect("should pick a key package");
            assert_eq!(picked.id, lower);
        }
    }

    #[tokio::test]
    async fn pick_keypackage_ignores_legacy_443_returns_none() {
        // A 443-only result (un-migrated member) is NOT usable — a 443
        // KeyPackage cannot be processed by the engine, so selection must
        // resolve to None rather than return an unprocessable KP.
        let keys = nostr::prelude::Keys::generate();
        let kp = published_key_package(&keys, &slot(1)).await;
        let legacy = restamped(&keys, &kp, Kind::MlsKeyPackage, 1_000);

        assert!(
            RelayManager::pick_keypackage_from_events(&keys.public_key(), vec![legacy], None)
                .is_none(),
            "a legacy 443 must never be selected as a usable key package"
        );
    }

    #[tokio::test]
    async fn pick_keypackage_ignores_unrelated_kinds() {
        let keys = nostr::prelude::Keys::generate();
        let kp = published_key_package(&keys, &slot(1)).await;
        let unrelated = restamped(&keys, &kp, Kind::TextNote, 9_000);

        assert!(
            RelayManager::pick_keypackage_from_events(&keys.public_key(), vec![unrelated], None)
                .is_none(),
            "unrelated kinds must not be returned"
        );
    }

    /// Content that is no `KeyPackage` is no candidate, however it is signed.
    #[tokio::test]
    async fn pick_keypackage_ignores_a_30443_that_carries_no_key_package() {
        let keys = nostr::prelude::Keys::generate();
        let mut hollow = published_key_package(&keys, &slot(1)).await;
        hollow.content = String::new();
        let hollow = restamped(&keys, &hollow, Kind::Custom(30443), 9_000);

        assert!(
            RelayManager::pick_keypackage_from_events(&keys.public_key(), vec![hollow], None)
                .is_none()
        );
    }

    /// Two valid last-resort packages in two slots: the more recently
    /// published wins, and on a tie the lower decoded `KeyPackageRef` does —
    /// in any arrival order.
    #[tokio::test]
    async fn across_slots_the_fresher_package_wins_then_the_lower_ref() {
        let keys = nostr::prelude::Keys::generate();
        let one = published_key_package(&keys, &slot(1)).await;
        let two = published_key_package(&keys, &slot(2)).await;

        let older = restamped(&keys, &one, Kind::Custom(30443), 1_000);
        let newer = restamped(&keys, &two, Kind::Custom(30443), 2_000);
        for order in [
            vec![older.clone(), newer.clone()],
            vec![newer.clone(), older],
        ] {
            assert_eq!(
                invitable(&keys.public_key(), order).map(|e| e.id),
                Some(newer.id)
            );
        }

        let a = restamped(&keys, &one, Kind::Custom(30443), 5_000);
        let b = restamped(&keys, &two, Kind::Custom(30443), 5_000);
        let key_package_ref = |event: &Event| -> String {
            event
                .tags
                .iter()
                .find(|t| t.as_slice()[0] == "i")
                .map(|t| t.as_slice()[1].clone())
                .expect("i tag")
        };
        let lower = if key_package_ref(&a) < key_package_ref(&b) {
            a.id
        } else {
            b.id
        };
        for order in [vec![a.clone(), b.clone()], vec![b, a]] {
            assert_eq!(
                invitable(&keys.public_key(), order).map(|e| e.id),
                Some(lower)
            );
        }
    }

    /// `event` as another app would have published it: the same package and
    /// tags plus that app's `client` label, signed at `created_at_secs`.
    fn client_tagged(keys: &nostr::prelude::Keys, event: &Event, created_at_secs: u64) -> Event {
        let mut labelled = event.clone();
        labelled
            .tags
            .push(nostr::prelude::Tag::parse(["client", "another-app"]).expect("tag"));
        restamped(keys, &labelled, Kind::Custom(30443), created_at_secs)
    }

    /// A Welcome built on another app's package reaches that app, so a package
    /// published without a `client` label is taken first — however much
    /// fresher the labelled one is, and whichever the relay answers first.
    #[tokio::test]
    async fn an_unlabelled_package_is_preferred_to_a_fresher_one_another_app_labelled() {
        let keys = nostr::prelude::Keys::generate();
        let own = published_key_package(&keys, &slot(1)).await;
        let foreign = published_key_package(&keys, &slot(2)).await;

        let unlabelled = restamped(&keys, &own, Kind::Custom(30443), 1_000);
        let labelled = client_tagged(&keys, &foreign, 9_000);
        for order in [
            vec![unlabelled.clone(), labelled.clone()],
            vec![labelled, unlabelled.clone()],
        ] {
            assert_eq!(
                invitable(&keys.public_key(), order).map(|e| e.id),
                Some(unlabelled.id)
            );
        }
    }

    /// An account that only uses another app stays invitable.
    #[tokio::test]
    async fn a_labelled_package_is_selected_when_it_is_the_only_one() {
        let keys = nostr::prelude::Keys::generate();
        let foreign = published_key_package(&keys, &slot(1)).await;
        let labelled = client_tagged(&keys, &foreign, 9_000);
        assert_eq!(
            invitable(&keys.public_key(), vec![labelled.clone()]).map(|e| e.id),
            Some(labelled.id)
        );
    }

    /// Between two labelled packages, and between two unlabelled ones, the
    /// spec's order decides — the label tier is the same for both.
    #[tokio::test]
    async fn the_label_tier_leaves_equals_to_the_spec_order_in_any_arrival_order() {
        let keys = nostr::prelude::Keys::generate();
        let one = published_key_package(&keys, &slot(1)).await;
        let two = published_key_package(&keys, &slot(2)).await;

        let older = client_tagged(&keys, &one, 1_000);
        let newer = client_tagged(&keys, &two, 2_000);
        for order in [
            vec![older.clone(), newer.clone()],
            vec![newer.clone(), older],
        ] {
            assert_eq!(
                invitable(&keys.public_key(), order).map(|e| e.id),
                Some(newer.id),
                "two labelled packages: the fresher"
            );
        }
    }

    // ------------------------------------------------------------------
    // The publish pool's relay objects.
    //
    // This pool connects, sends, collects the `OK`s and then has nothing more
    // to say until the next tick — it holds no standing REQ. These tests pin
    // what that makes possible (no keepalive frame, no self-driven retry loop,
    // a socket that closes between bursts), what the runtime's transport is
    // handed (`publish_client`, `drop_target`), and that a relay object whose
    // connection ended is replaced, never dialled again.
    // ------------------------------------------------------------------

    /// Scales the wall-clock budget of the relay-backed waits below, as the
    /// `*_e2e` targets do. Each budget bounds how long a TRANSITION may take,
    /// never the property under test, so a larger budget can only remove a
    /// false negative: a transition that never happens exhausts any budget.
    fn wait_budget(base_secs: u64) -> Duration {
        let scale: u64 = std::env::var("HAVEN_TEST_WAIT_SCALE")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|s| *s >= 1)
            .unwrap_or(1);
        Duration::from_secs(base_secs * scale)
    }

    /// A loopback port that was free at the instant it was returned.
    ///
    /// Stale by construction (TOCTOU): the probe socket is released before
    /// returning, so a foreign socket arriving there turns an expected
    /// connection refusal into a live relay.
    async fn ephemeral_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        listener.local_addr().expect("local addr").port()
    }

    /// A loopback front door to a relay, on a port the TEST holds for its whole
    /// life, whose open connections the test can cut.
    ///
    /// This is how a test drops the relay's side of a socket, because
    /// `LocalRelay::shutdown` cannot promise to: it is a
    /// `Notify::notify_waiters`, which stores no permit, so a relay connection
    /// task that is not parked in its `select!` at that instant (still
    /// finishing the EVENT it just acknowledged) never hears it and keeps the
    /// socket open. It also returns before the relay's listener is released,
    /// so re-binding that port races the relay's own task.
    struct CuttableDoor {
        url: String,
        open: std::sync::Arc<std::sync::Mutex<tokio::task::JoinSet<()>>>,
    }

    impl CuttableDoor {
        async fn in_front_of(relay: &LocalRelay) -> Self {
            let target = relay
                .url()
                .await
                .as_str_without_trailing_slash()
                .trim_start_matches("ws://")
                .to_string();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind the front door");
            let url = format!("ws://{}", listener.local_addr().expect("local addr"));
            let open = std::sync::Arc::new(std::sync::Mutex::new(tokio::task::JoinSet::new()));
            let accepted = std::sync::Arc::clone(&open);
            tokio::spawn(async move {
                while let Ok((inbound, _)) = listener.accept().await {
                    let splice = Self::splice(inbound, target.clone());
                    accepted.lock().expect("door lock").spawn(splice);
                }
            });
            Self { url, open }
        }

        /// Carries one accepted connection to the relay until either side
        /// closes it — or until the test cuts the task holding both sockets.
        async fn splice(mut inbound: tokio::net::TcpStream, target: String) {
            if let Ok(mut outbound) = tokio::net::TcpStream::connect(target).await {
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            }
        }

        /// Closes every connection accepted so far, returning once their
        /// sockets are closed.
        async fn cut(&self) {
            let mut open = std::mem::take(&mut *self.open.lock().expect("door lock"));
            open.shutdown().await;
        }
    }

    /// A signed note nobody reads, for driving one publish.
    fn throwaway_note(content: &str) -> Event {
        nostr::prelude::EventBuilder::new(Kind::TextNote, content)
            .finalize(&nostr::prelude::Keys::generate())
            .expect("sign")
    }

    /// A loopback front door that can stop carrying what the relay SAYS while
    /// still carrying everything the client sends.
    ///
    /// This is how a test gets a relay that took the publish and never
    /// answered: `LocalRelay` has no hook for withholding an `OK`, and cutting
    /// the socket answers a different question — a cut socket terminates, a
    /// muted one stays `Connected` with an empty queue, which is the shape a
    /// slow relay has.
    struct MutingDoor {
        url: String,
        muted: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl MutingDoor {
        async fn in_front_of(relay: &LocalRelay) -> Self {
            let target = relay
                .url()
                .await
                .as_str_without_trailing_slash()
                .trim_start_matches("ws://")
                .to_string();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind the front door");
            let url = format!("ws://{}", listener.local_addr().expect("local addr"));
            let muted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let accepted = std::sync::Arc::clone(&muted);
            tokio::spawn(async move {
                while let Ok((inbound, _)) = listener.accept().await {
                    tokio::spawn(Self::splice(
                        inbound,
                        target.clone(),
                        std::sync::Arc::clone(&accepted),
                    ));
                }
            });
            Self { url, muted }
        }

        /// Carries one accepted connection. The relay's side is always READ —
        /// so the relay is never backpressured into looking slow — and only
        /// forwarded while the door is unmuted.
        async fn splice(
            inbound: tokio::net::TcpStream,
            target: String,
            muted: std::sync::Arc<std::sync::atomic::AtomicBool>,
        ) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};

            let Ok(outbound) = tokio::net::TcpStream::connect(target).await else {
                return;
            };
            let (mut from_client, mut to_client) = inbound.into_split();
            let (mut from_relay, mut to_relay) = outbound.into_split();
            let upstream = tokio::spawn(async move {
                let _ = tokio::io::copy(&mut from_client, &mut to_relay).await;
            });

            let mut buf = [0u8; 8192];
            loop {
                match from_relay.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if !muted.load(std::sync::atomic::Ordering::SeqCst)
                            && to_client.write_all(&buf[..read]).await.is_err()
                        {
                            break;
                        }
                    }
                }
            }
            upstream.abort();
        }

        /// Drops everything the relay says from here on.
        fn mute(&self) {
            self.muted.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A relay that acknowledges every event, ends every `REQ` at once, and
    /// counts the WebSocket pings it is sent.
    struct PingCounter {
        url: String,
        pings: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl PingCounter {
        async fn start() -> Self {
            let _ = allow_ws_loopback_for_test();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind the relay");
            let url = format!("ws://{}", listener.local_addr().expect("local addr"));
            let pings = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = Arc::clone(&pings);
            tokio::spawn(async move {
                while let Ok((tcp, _)) = listener.accept().await {
                    tokio::spawn(Self::serve(tcp, Arc::clone(&counted)));
                }
            });
            Self { url, pings }
        }

        async fn serve(tcp: tokio::net::TcpStream, pings: Arc<std::sync::atomic::AtomicUsize>) {
            use futures::SinkExt;
            use tokio_tungstenite::tungstenite::Message;

            let Ok(mut socket) = tokio_tungstenite::accept_async(tcp).await else {
                return;
            };
            while let Some(Ok(frame)) = socket.next().await {
                let text = match frame {
                    Message::Ping(_) => {
                        pings.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        continue;
                    }
                    Message::Text(text) => text,
                    _ => continue,
                };
                let Ok(json) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
                    continue;
                };
                let reply = match json[0].as_str() {
                    Some("EVENT") => serde_json::json!(["OK", json[1]["id"], true, ""]),
                    Some("REQ") => serde_json::json!(["EOSE", json[1]]),
                    _ => continue,
                };
                if socket.send(Message::text(reply.to_string())).await.is_err() {
                    return;
                }
            }
        }

        fn pings(&self) -> usize {
            self.pings.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// The relay object the publish pool holds for `url` now.
    async fn pool_relay(manager: &RelayManager, url: &str) -> Relay {
        manager
            .client
            .relay(url)
            .await
            .expect("a relay url")
            .expect("the pool holds the relay")
    }

    /// The publish pool sends no keepalive frame: nothing here listens between
    /// bursts, so a ping is a radio wake that keeps nothing alive.
    ///
    /// A pinging socket asks for its first ping as it opens and writes it
    /// before the second event it is handed, so the relay has counted it by
    /// the time it acknowledges that event
    /// (`a_relay_registered_with_the_sdks_defaults_pings`).
    #[tokio::test]
    async fn publish_relay_options_turn_ping_off() {
        let relay = PingCounter::start().await;
        let relays = [relay.url.clone()];
        let manager = RelayManager::new();
        for note in ["the first burst", "the second"] {
            assert!(manager
                .publish_event(&throwaway_note(note), &relays)
                .await
                .expect("the relay is up")
                .is_success());
        }

        assert_eq!(relay.pings(), 0, "the publish pool sent a keepalive frame");
        let held = pool_relay(&manager, &relay.url).await;
        assert!(
            held.capabilities().has_write(),
            "a publish pool that cannot write is not a publish pool",
        );
        assert!(
            held.capabilities().has_read(),
            "...and it reads: the per-relay fetches and NIP-77 ride it too",
        );
        assert!(
            format!("{:?}", held.opts()) == format!("{:?}", publish_relay_options()),
            "the relay's options are not publish_relay_options()",
        );
    }

    /// Every publish and every fetch registers its relays again. Each
    /// registration site has run here against a relay the pool already holds,
    /// and none of them leaves it pinging — a site that registered the relay
    /// on other options would.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_add_of_the_same_url_never_restores_ping() {
        let relay = PingCounter::start().await;
        let relays = vec![relay.url.clone()];

        let manager = RelayManager::new();
        manager
            .publish_event(&throwaway_note("registers the relay"), &relays)
            .await
            .expect("the relay is up");
        manager
            .publish_event(&throwaway_note("re-registers it"), &relays)
            .await
            .expect("the relay is still up");
        manager
            .fetch_events_per_relay(Filter::new().kind(Kind::TextNote).limit(1), &relays)
            .await
            .expect("per-relay probe never fails as a whole");

        let held = pool_relay(&manager, &relay.url).await;
        let mut notifications = held.notifications();
        let backgrounded = throwaway_note("re-registers it from the background path");
        let backgrounded_id = backgrounded.id;
        manager
            .publish_event_background(backgrounded, &relays)
            .expect("the fire-and-forget path validates its urls");
        assert!(
            await_ok_for(&mut notifications, backgrounded_id, wait_budget(30)).await,
            "the background publish has to reach the relay before its \
             registration can be judged",
        );

        // One more acknowledged event: the relay reads a ping any of the
        // sites above caused before it reads this.
        manager
            .publish_event(&throwaway_note("the last word"), &relays)
            .await
            .expect("the relay is still up");
        assert_eq!(
            relay.pings(),
            0,
            "a registration site left the relay pinging",
        );
        assert!(
            format!("{:?}", pool_relay(&manager, &relay.url).await.opts())
                == format!("{:?}", publish_relay_options()),
            "a registration site replaced the relay's options",
        );
    }

    /// `true` once the relay has acknowledged `event_id`, which is the earliest
    /// point at which the fire-and-forget publish is known to have registered
    /// and used its relay.
    async fn await_ok_for(
        notifications: &mut NotificationStream<RelayNotification>,
        event_id: EventId,
        budget: Duration,
    ) -> bool {
        tokio::time::timeout(budget, async {
            loop {
                match notifications.next().await {
                    Some(RelayNotification::Message { message }) => {
                        if matches!(*message, RelayMessage::Ok { event_id: id, .. } if id == event_id)
                        {
                            return true;
                        }
                    }
                    Some(_) => {}
                    None => return false,
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    /// What `publish_relay_options` turns off, measured: a relay registered on
    /// the SDK's own defaults pings, so the zero the two tests above read is
    /// the options' doing and not the witness's.
    ///
    /// The ONE `add_relay` in this file without the publish pool's options,
    /// kept on a single line and marked, so the guard that bans the call
    /// everywhere else can exclude exactly this one.
    #[tokio::test]
    async fn a_relay_registered_with_the_sdks_defaults_pings() {
        let relay = PingCounter::start().await;
        let manager = RelayManager::new();
        let added = manager.client.add_relay(relay.url.as_str()).await; // negative control
        added.expect("register the relay");
        let held = pool_relay(&manager, &relay.url).await;
        held.try_connect()
            .timeout(CONNECTION_TIMEOUT)
            .await
            .expect("the relay is up");
        for note in ["the first burst", "the second"] {
            held.send_event(&throwaway_note(note))
                .await
                .expect("the relay acknowledges");
        }

        assert!(
            relay.pings() >= 1,
            "a relay on the SDK's default options sent no ping before its \
             second event: the witness no longer sees what \
             `publish_relay_options` turns off",
        );
    }

    // ---- the fanout's lookups --------------------------------------------------

    /// `keys`'s kind-10050 inbox list naming `relays`.
    fn inbox_list(keys: &nostr::prelude::Keys, relays: &[&str]) -> Event {
        nostr::prelude::EventBuilder::new(Kind::InboxRelays, "")
            .tags(
                relays
                    .iter()
                    .map(|relay| nostr::prelude::Tag::parse(["relay", relay]).expect("a tag")),
            )
            .finalize(keys)
            .expect("sign")
    }

    fn asks_inbox(filter: &Filter) -> bool {
        filter
            .kinds
            .as_ref()
            .is_some_and(|kinds| kinds.contains(&Kind::InboxRelays))
    }

    /// A relay that serves `keys`'s inbox list naming `relays`, then `EOSE`.
    fn serving_inbox(keys: &nostr::prelude::Keys, relays: &[&str]) -> ScriptedRelay {
        let relay = ScriptedRelay::start();
        relay.answer(
            asks_inbox,
            vec![Frame::Event(inbox_list(keys, relays)), Frame::Eose],
        );
        relay
    }

    /// A relay that ends the inbox REQ with `CLOSED`, never saying it sent all.
    fn closing_inbox() -> ScriptedRelay {
        let relay = ScriptedRelay::start();
        relay.answer(asks_inbox, vec![Frame::Closed("error: not now".to_owned())]);
        relay
    }

    /// The inbox lookup a Welcome with no route waits on (Security Rule 16):
    /// a listed relay Haven may not dial never comes back, so a list of only
    /// such entries answers "lists none" rather than handing one on; and a read
    /// that was not whole answers nothing, so an unread list never stands as
    /// an empty one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_inbox_lookup_answers_some_empty_when_no_listed_relay_is_dialable_and_none_when_unread(
    ) {
        let keys = nostr::prelude::Keys::generate();
        let recipient = keys.public_key().to_hex();
        let budget = wait_budget(10);
        let on = |relays: &[&ScriptedRelay]| -> Vec<String> {
            relays.iter().map(|relay| relay.url().to_owned()).collect()
        };

        let undialable = serving_inbox(
            &keys,
            &[
                "ws://inbox.example",
                "https://inbox.example",
                "wss://localhost",
                "wss://127.0.0.1",
                "wss://10.0.0.7",
                "wss://[::1]",
            ],
        );
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&undialable]), &recipient, budget).await,
            Some(Vec::new()),
            "a listed relay Haven may not dial was handed on",
        );

        let bare = ScriptedRelay::start();
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&bare]), &recipient, budget).await,
            Some(Vec::new()),
            "a whole read that served no list lists none",
        );

        let listed: Vec<String> = (0..20).map(|n| format!("wss://inbox{n}.example")).collect();
        let mut named: Vec<&str> = vec!["wss://10.0.0.7"];
        named.extend(listed.iter().map(String::as_str));
        let serving = serving_inbox(&keys, &named);
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&serving]), &recipient, budget).await,
            Some(listed[..MAX_FOREIGN_LIST_RELAYS].to_vec()),
            "the dialable entries, in order and capped",
        );
        let other = nostr::prelude::Keys::generate();
        let foreign = serving_inbox(&other, &["wss://inbox.example"]);
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&foreign]), &recipient, budget).await,
            Some(Vec::new()),
            "another account's list was read as the recipient's",
        );

        let closing = closing_inbox();
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&closing]), &recipient, budget).await,
            None,
            "a relay that never finished answered for the list",
        );
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&serving, &closing]), &recipient, budget).await,
            None,
            "a relay that connected and stopped short may hold a newer list",
        );
        // Still bound, and never ends its answer: only the read's own bound
        // stops it, and at zero that is immediate.
        let (_never_opened, held) = tokio::sync::watch::channel(false);
        let holding = ScriptedRelay::start();
        holding.answer(asks_inbox, vec![Frame::Hold(held)]);
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&holding]), &recipient, Duration::ZERO).await,
            None,
            "no relay answered",
        );
        assert_eq!(
            RelayManager::inbox_lookup_on(&on(&[&serving]), "not an account", budget).await,
            None,
        );
    }

    /// A key written longer than 32 bytes names no account: it is not read
    /// as the account its first 32 bytes spell, by any lookup.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_lookup_reads_a_longer_key_as_the_account_it_begins_with() {
        let keys = nostr::prelude::Keys::generate();
        let longer = format!("{}00", keys.public_key().to_hex());
        let serving = serving_inbox(&keys, &["wss://inbox.example"]);
        let manager = RelayManager::new();

        assert_eq!(
            RelayManager::inbox_lookup_on(&[serving.url().to_owned()], &longer, wait_budget(10))
                .await,
            None
        );
        assert!(matches!(
            RelayManager::member_lookup(&longer, None, Some(&[]), wait_budget(10)).await,
            Err(RelayError::InvalidPubkey)
        ));
        assert!(matches!(
            manager.fetch_relay_list(&longer, Kind::InboxRelays).await,
            Err(RelayError::InvalidPubkey)
        ));
        assert!(matches!(
            manager.fetch_nip65_relay_list(&longer).await,
            Err(RelayError::InvalidPubkey)
        ));
    }

    /// A circle's admission rule, the account `keys` it may invite, and a
    /// package of that account's it admits.
    async fn reinvite_fixture() -> (KeyPackageAdmissionRule, nostr::prelude::Keys, Event) {
        use crate::nostr::mls::host_tests::{circle_request, Party};

        let founder = Party::open();
        let admit = KeyPackageAdmissionRule(
            founder
                .host
                .reading()
                .await
                .expect("a runtime")
                .create_key_package_requirements(&circle_request(
                    &[TransportEndpoint("wss://relay.example".to_owned())],
                    vec![],
                ))
                .unwrap_or_else(|_| panic!("the rule for a new circle")),
        );
        let keys = nostr::prelude::Keys::generate();
        let event = published_key_package(&keys, &slot(1)).await;
        (admit, keys, event)
    }

    /// A found member whose package is `event` and whose lookup read `inbox`.
    fn found_member(event: &Event, inbox: &[&str]) -> MemberLookup {
        MemberLookup::Found(Box::new(MemberKeyPackage {
            key_package_event: event.clone(),
            inbox_relays: inbox.iter().map(|relay| (*relay).to_owned()).collect(),
            nip65_relays: Vec::new(),
            nip65_write_relays: Vec::new(),
        }))
    }

    /// The re-invite lookup: a member whose lookup could not finish, or that
    /// has no package, gives the re-invite nothing, and a package the circle
    /// does not admit is never handed on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_reinvite_lookup_returns_none_for_an_incomplete_member() {
        use base64::Engine as _;

        let (admit, keys, event) = reinvite_fixture().await;
        let account = keys.public_key().to_hex();
        let budget = wait_budget(10);
        let nowhere: [String; 0] = [];

        for unfound in [MemberLookup::Incomplete, MemberLookup::NotFound] {
            assert!(
                RelayManager::reinvite_member(unfound, &admit, &account, &nowhere, budget)
                    .await
                    .is_none(),
                "a member the lookup did not find was handed on",
            );
        }

        let (package, inbox) = RelayManager::reinvite_member(
            found_member(&event, &["wss://inbox.example"]),
            &admit,
            &account,
            &nowhere,
            budget,
        )
        .await
        .expect("a package the circle admits");
        assert_eq!(inbox, ["wss://inbox.example"]);
        assert_eq!(
            package.bytes,
            key_package_from_event(&event).expect("decodes").bytes
        );
        assert!(
            package.source.map(|source| source.event_id)
                == Some(cgka_traits::MessageId::new(event.id.to_bytes().to_vec())),
            "the package does not name the event its Welcome cites",
        );

        for content in [
            "not base64".to_owned(),
            base64::engine::general_purpose::STANDARD.encode(b"no key package"),
        ] {
            let refused = nostr::prelude::EventBuilder::new(event.kind, content)
                .tags(event.tags.clone())
                .finalize(&keys)
                .expect("sign");
            assert!(
                RelayManager::reinvite_member(
                    found_member(&refused, &["wss://inbox.example"]),
                    &admit,
                    &account,
                    &nowhere,
                    budget,
                )
                .await
                .is_none(),
                "a package the circle does not admit was handed on",
            );
        }
    }

    /// The lookup does not say whether its inbox read was whole, so an empty
    /// list is read again: only a whole read stands as one that lists none,
    /// and what it lists passes the same filter.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_empty_inbox_list_is_read_again_before_the_reinvite_takes_it() {
        let (admit, keys, event) = reinvite_fixture().await;
        let account = keys.public_key().to_hex();
        let budget = wait_budget(10);
        let reread = |relay: &ScriptedRelay| vec![relay.url().to_owned()];

        let closing = closing_inbox();
        assert!(
            RelayManager::reinvite_member(
                found_member(&event, &[]),
                &admit,
                &account,
                &reread(&closing),
                budget,
            )
            .await
            .is_none(),
            "an unread inbox list stood as one that lists none",
        );
        let bare = ScriptedRelay::start();
        let (_, inbox) = RelayManager::reinvite_member(
            found_member(&event, &[]),
            &admit,
            &account,
            &reread(&bare),
            budget,
        )
        .await
        .expect("a whole read");
        assert!(inbox.is_empty(), "a whole read that served no list");
        let serving = serving_inbox(&keys, &["wss://inbox.example", "wss://10.0.0.7"]);
        let (_, inbox) = RelayManager::reinvite_member(
            found_member(&event, &[]),
            &admit,
            &account,
            &reread(&serving),
            budget,
        )
        .await
        .expect("a whole read");
        assert_eq!(inbox, ["wss://inbox.example"]);
    }

    // ---- what the runtime's transport is handed ------------------------------

    /// A send on [`RelayManager::publish_client`] rides the publish pool's own
    /// socket: a relay the pool is already connected to sees no second one, so
    /// what the runtime sends passes this pool's admission policy and options
    /// (Security Rule 16).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_send_on_the_publish_client_rides_the_socket_a_publish_opened() {
        let relay = ScriptedRelay::start();
        let manager = RelayManager::new();
        manager
            .publish_event(
                &throwaway_note("opens the socket"),
                &[relay.url().to_string()],
            )
            .await
            .expect("the relay is up");
        assert!(relay.connections() == 1, "one publish, one socket");

        let sent = manager
            .publish_client()
            .send_event(&throwaway_note("sent on the client handed out"))
            .to([relay.url()])
            .await
            .expect("the send is made");
        assert!(sent.success.len() == 1, "the relay acknowledged");
        assert!(
            relay.published().len() == 2,
            "both events reached the relay"
        );
        assert!(
            relay.connections() == 1,
            "the send opened a socket of its own: the client handed out is not \
             the publish pool's",
        );
    }

    /// [`RelayManager::drop_target`] retires the relay object for good — a
    /// clone of it another call still holds can never dial again — and the
    /// next send to that relay registers a fresh one on the pool's options.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dropped_target_is_shut_down_and_the_next_send_registers_a_fresh_one() {
        let relay = ScriptedRelay::start();
        let relays = [relay.url().to_string()];
        let url = RelayUrl::parse(relay.url()).expect("loopback url");
        let manager = RelayManager::new();
        manager
            .publish_event(&throwaway_note("before the drop"), &relays)
            .await
            .expect("the relay is up");
        let dropped = pool_relay(&manager, relay.url()).await;

        manager.drop_target(&url).await;
        assert_eq!(dropped.status(), PoolRelayStatus::Shutdown);
        assert!(
            manager
                .client
                .relay(&url)
                .await
                .expect("a relay url")
                .is_none(),
            "the pool still holds the relay it was told to drop",
        );
        assert!(
            dropped
                .try_connect()
                .timeout(CONNECTION_TIMEOUT)
                .await
                .is_err(),
            "a dropped relay object was dialled again",
        );
        // Dropping a relay the pool does not hold is not an error.
        manager.drop_target(&url).await;

        assert!(manager
            .publish_event(&throwaway_note("after the drop"), &relays)
            .await
            .expect("the relay is still up")
            .is_success());
        let fresh = pool_relay(&manager, relay.url()).await;
        assert!(fresh.status().is_connected());
        assert!(
            format!("{:?}", fresh.opts()) == format!("{:?}", publish_relay_options()),
            "the relay registered after a drop is not on the pool's options",
        );
        assert!(
            relay.connections() == 2,
            "the send after a drop did not open a connection of its own",
        );
    }

    /// [`RelayManager::remove_relay`] retires the relay object as a drop
    /// does: a frame handed afterwards to a clone another call still holds
    /// has no way out, because that object is never dialled again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_removed_relays_object_is_never_dialled_again() {
        let relay = ScriptedRelay::start();
        let manager = RelayManager::new();
        assert!(manager
            .publish_event(
                &throwaway_note("before the removal"),
                &[relay.url().to_string()]
            )
            .await
            .expect("the relay is up")
            .is_success());
        let removed = pool_relay(&manager, relay.url()).await;

        manager
            .remove_relay(relay.url())
            .await
            .expect("a loopback url");
        let handed = throwaway_note("handed to the removed relay's object");
        let _ = removed
            .send_msg(ClientMessage::Event(Cow::Borrowed(&handed)))
            .await;
        assert!(
            removed
                .try_connect()
                .timeout(CONNECTION_TIMEOUT)
                .await
                .is_err(),
            "a removed relay's object was dialled again",
        );
        assert_eq!(removed.status(), PoolRelayStatus::Shutdown);
        assert_eq!((relay.offers(), relay.connections()), (1, 1));
        assert!(
            manager
                .client
                .relay(relay.url())
                .await
                .expect("a relay url")
                .is_none(),
            "the pool still holds the relay it was told to remove",
        );
    }

    /// Dropping a relay object its caller judged ended ends that object and
    /// no other: the fresh one another caller registered for the same relay
    /// since stays connected and in the pool.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn dropping_an_ended_relay_object_spares_the_fresh_one_registered_since() {
        let (server, _, manager) = local_relay_and_manager().await;
        let door = CuttableDoor::in_front_of(&server).await;
        let url = RelayUrl::parse(&door.url).expect("loopback url");
        assert!(RelayManager::connect_one(&manager.client, &url, CONNECTION_TIMEOUT).await);
        let ended = pool_relay(&manager, &door.url).await;
        let mut notifications = ended.notifications();
        door.cut().await;
        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(30)).await,
            Some(PoolRelayStatus::Idle),
        );
        assert!(RelayManager::connect_one(&manager.client, &url, CONNECTION_TIMEOUT).await);
        let fresh = pool_relay(&manager, &door.url).await;

        drop_publish_target(&manager.client, &ended).await;
        assert_eq!(ended.status(), PoolRelayStatus::Shutdown);
        assert!(
            fresh.status().is_connected() && pool_relay_connected(&manager, &door.url).await,
            "dropping an ended relay object took the fresh one with it",
        );
    }

    /// The publish client answers no NIP-42 challenge: an answer would be the
    /// identity key's signature over a relay's challenge, on a socket that
    /// carries a circle's routing id. The relay challenges the connection as
    /// it opens; two acknowledged publishes and the connection's end follow,
    /// and no `AUTH` frame was written.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_publish_client_answers_no_nip42_challenge() {
        let relay = ScriptedRelay::start();
        relay.accept_auth();
        let front = RecordingFront::start_gating_with(
            relay.url(),
            Gate {
                challenge_on_connect: true,
                ..Gate::default()
            },
        );
        let relays = [front.url().to_string()];
        let manager = RelayManager::new();
        for note in ["after the challenge", "and again"] {
            assert!(manager
                .publish_event(&throwaway_note(note), &relays)
                .await
                .expect("the relay is up")
                .is_success());
        }
        manager.shutdown().await;
        tokio::time::timeout(wait_budget(30), front.wait_closed(1))
            .await
            .expect("the connection ends at the shutdown");

        let verbs: Vec<String> = front
            .frames()
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(&frame.text).ok())
            .filter_map(|json| {
                json.get(0)
                    .and_then(|verb| verb.as_str().map(str::to_string))
            })
            .collect();
        assert_eq!(
            verbs.iter().filter(|verb| *verb == "EVENT").count(),
            2,
            "the front did not see this client's two publishes",
        );
        assert!(
            !verbs.iter().any(|verb| verb == "AUTH"),
            "the publish client answered a relay's challenge",
        );
    }

    /// A relay the pool already holds is found, not registered again: the
    /// registration takes the pool's write lock, which waits behind a publish
    /// that is still waiting for its `OK`.
    #[tokio::test(flavor = "current_thread")]
    async fn a_relay_the_pool_already_holds_is_not_registered_again() {
        let relay = ScriptedRelay::start();
        let relays = [relay.url().to_string()];
        let manager = RelayManager::new();
        let registrations = |lines: Vec<String>| {
            lines
                .iter()
                .filter(|line| line.starts_with("[RelayManager] add_relay "))
                .count()
        };

        let first = crate::test_log::capture_log_lines(async {
            manager
                .publish_event(&throwaway_note("registers the relay"), &relays)
                .await
                .expect("the relay is up");
        })
        .await;
        assert!(registrations(first) == 1, "the first publish registers it");

        let second = crate::test_log::capture_log_lines(async {
            manager
                .publish_event(&throwaway_note("finds it registered"), &relays)
                .await
                .expect("the relay is still up");
        })
        .await;
        assert!(
            registrations(second) == 0,
            "a relay the pool already held was registered again",
        );
    }

    /// The same holds for the two other paths that register relays: a
    /// catch-up page or a fire-and-forget publish to a relay the pool holds
    /// takes no write lock, so it never waits behind a send that is waiting
    /// for its `OK` — and never makes the readers behind it wait either, the
    /// runtime's next send among them.
    ///
    /// The silent send holds the pool's read lock for the pool's whole `OK`
    /// wait (10 s). Each path must finish while it is still waiting; the red
    /// outcome is the send finishing first, so the wait is only paid then.
    #[tokio::test(flavor = "current_thread")]
    async fn no_path_registers_a_held_relay_behind_a_send_awaiting_its_ok() {
        use std::future::IntoFuture;

        let relay = ScriptedRelay::start();
        relay.on_publish(|event| {
            if event.content == "never answered" {
                Verdict::KeepSilently
            } else {
                Verdict::Keep
            }
        });
        let relays = [relay.url().to_string()];
        let manager = RelayManager::new();
        manager
            .publish_event(&throwaway_note("registers the relay"), &relays)
            .await
            .expect("the relay is up");
        let held = pool_relay(&manager, relay.url()).await;

        let silent = throwaway_note("never answered");
        let waiting = manager
            .client
            .send_event(&silent)
            .to([relay.url()])
            .into_future();
        tokio::pin!(waiting);

        let fetched = tokio::select! {
            biased;
            _ = &mut waiting => None,
            page = manager.fetch_events_per_relay(
                Filter::new().kind(Kind::TextNote).limit(1),
                &relays,
            ) => Some(page),
        };
        assert!(
            fetched.is_some_and(|page| page.is_ok_and(|outcomes| outcomes[0].responded)),
            "a per-relay fetch from a relay the pool holds waited behind a send \
             that was waiting for its OK",
        );

        let mut notifications = held.notifications();
        let backgrounded = throwaway_note("sent from the background path");
        let backgrounded_id = backgrounded.id;
        manager
            .publish_event_background(backgrounded, &relays)
            .expect("the fire-and-forget path validates its urls");
        let acked = tokio::select! {
            biased;
            _ = &mut waiting => false,
            acked = await_ok_for(&mut notifications, backgrounded_id, wait_budget(30)) => acked,
        };
        assert!(
            acked,
            "a background publish to a relay the pool holds waited behind a \
             send that was waiting for its OK",
        );
    }

    // ---- the life of a publish socket ----------------------------------------

    /// The next relay status transition broadcast on `notifications`, or `None`
    /// if the budget expires first. Panics if the stream ends, which is a
    /// relay shut down rather than an answer about the relay.
    ///
    /// Event-driven on purpose: polling `status()` could both miss a transition
    /// and pass on a lucky sample. An overrun is passed over by the stream
    /// itself: it means messages were SKIPPED, not that the relay stood still.
    async fn next_relay_status(
        notifications: &mut NotificationStream<RelayNotification>,
        budget: Duration,
    ) -> Option<PoolRelayStatus> {
        tokio::time::timeout(budget, async {
            loop {
                match notifications.next().await {
                    Some(RelayNotification::RelayStatus { status }) => return status,
                    Some(_) => {}
                    None => panic!(
                        "the relay's notification stream ended before any \
                         status transition; the relay was shut down, so this \
                         test cannot observe what it is asserting",
                    ),
                }
            }
        })
        .await
        .ok()
    }

    /// A local relay and a manager that has not touched it yet.
    async fn local_relay_and_manager() -> (LocalRelay, String, RelayManager) {
        let _ = allow_ws_loopback_for_test();
        let server = LocalRelay::new();
        server.run().await.expect("local relay runs");
        let url = server.url().await.to_string();
        (server, url, RelayManager::new())
    }

    /// The socket a burst leaves behind must close itself, and the next burst
    /// must bring it back.
    ///
    /// About 60 s of wall clock by construction: the pool's idle poll is a
    /// one-minute crate constant counted from the connect, which the one send
    /// here follows at once, so no clock trick reaches it against a real socket. The wait is bounded and
    /// event-driven, so a build whose socket never sleeps fails at the budget
    /// rather than hanging.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_publish_socket_sleeps_after_a_burst_and_wakes_for_the_next() {
        let (_server, url, manager) = local_relay_and_manager().await;
        assert!(manager
            .publish_event(&throwaway_note("burst one"), std::slice::from_ref(&url))
            .await
            .expect("the first burst reaches the relay")
            .is_success(),);

        let relay = pool_relay(&manager, &url).await;
        let handshakes = relay.stats().attempts();
        let mut notifications = relay.notifications();
        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(180)).await,
            Some(PoolRelayStatus::Sleeping),
            "an idle publish socket must close itself; with nothing else \
             happening, the only transition after a finished burst is to sleep",
        );

        assert!(
            manager
                .publish_event(&throwaway_note("burst two"), &[url])
                .await
                .expect("the second burst reaches the relay")
                .is_success(),
            "a sleeping socket must be woken by the next publish, inside that \
             publish's own wake",
        );
        assert!(
            relay.status().is_connected(),
            "the relay object that slept is the one the next burst woke",
        );
        assert_eq!(
            relay.stats().attempts(),
            handshakes + 1,
            "the wake costs one handshake",
        );
    }

    /// `reconnect(false)`: a dropped publish socket goes `Idle` and stays
    /// there.
    ///
    /// With reconnection on it would go `Disconnected` and retry every 10–60 s
    /// forever — and never reach `Sleeping`, because the idle monitor lives
    /// inside the connection task. The second half proves the option cannot
    /// strand a later publish (a relay list, a retraction): every send path
    /// re-drives `add_relays_and_connect`, which replaces a relay object whose
    /// connection ended, so the one that dropped is never dialled again.
    #[tokio::test(flavor = "current_thread")]
    async fn a_dropped_publish_socket_does_not_reconnect_on_its_own() {
        let (server, _, manager) = local_relay_and_manager().await;
        let door = CuttableDoor::in_front_of(&server).await;
        let url = door.url.clone();
        assert!(manager
            .publish_event(
                &throwaway_note("before the drop"),
                std::slice::from_ref(&url)
            )
            .await
            .expect("the relay is up")
            .is_success(),);

        let relay = pool_relay(&manager, &url).await;
        let mut notifications = relay.notifications();
        door.cut().await;

        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(30)).await,
            Some(PoolRelayStatus::Idle),
            "a dropped publish socket must go idle, not enter a retry loop \
             that wakes the radio every 10-60 s for a relay nobody is \
             publishing to",
        );

        assert!(
            manager
                .publish_event(&throwaway_note("after the drop"), &[url])
                .await
                .expect("the next publish reconnects")
                .is_success(),
            "reconnect(false) must never strand a later publish: the send path \
             connects a fresh relay object inside its own attempt",
        );
        assert_eq!(
            (relay.status(), relay.stats().attempts()),
            (PoolRelayStatus::Shutdown, 1),
            "the relay object whose socket dropped was dialled again",
        );
    }

    /// Which relay objects a registration replaces, over every status the SDK
    /// has: one whose connection ended or whose dial failed, never one that is
    /// connecting, connected or asleep. A read in flight ends on every status
    /// but the three a live connection has.
    #[test]
    fn only_a_relay_whose_connection_is_over_is_replaced() {
        use PoolRelayStatus::{
            Banned, Connected, Connecting, Disconnected, Idle, Initialized, Shutdown, Sleeping,
        };
        for (status, ended, over) in [
            (Initialized, false, false),
            (Connecting, false, false),
            (Connected, false, false),
            (Sleeping, false, true),
            (Disconnected, true, true),
            (Idle, true, true),
            (Banned, true, true),
            (Shutdown, true, true),
        ] {
            assert_eq!(has_ended(status), ended, "has_ended({status:?})");
            assert_eq!(connection_over(status), over, "connection_over({status:?})");
        }
    }

    /// A frame handed to a relay object whose connection ended is queued on
    /// it, and a dial of that object would write it. The per-relay send hands
    /// such an object nothing; the pooled send does, and the next send
    /// replaces the object instead, so the queued event — reported unanswered
    /// to its caller — never reaches the relay behind a later one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_event_queued_on_an_ended_relay_object_never_leaves() {
        let (server, _, manager) = local_relay_and_manager().await;
        let door = CuttableDoor::in_front_of(&server).await;
        let url = RelayUrl::parse(&door.url).expect("loopback url");
        assert!(RelayManager::connect_one(&manager.client, &url, CONNECTION_TIMEOUT).await);
        let ended = pool_relay(&manager, &door.url).await;
        let mut notifications = ended.notifications();
        door.cut().await;
        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(30)).await,
            Some(PoolRelayStatus::Idle),
        );

        // No socket carries either, so no `OK` can arrive: the bounds only
        // end the waits.
        let (_, unanswered) = send_to_one(
            &manager.client,
            &url,
            &throwaway_note("never handed to the ended object"),
            Duration::from_millis(200),
        )
        .await;
        assert!(matches!(unanswered, AckOutcome::Unanswered));
        let queued = throwaway_note("queued on the ended object");
        let pooled = manager
            .client
            .send_event(&queued)
            .to(std::slice::from_ref(&url))
            .ok_timeout(Duration::from_millis(200))
            .await
            .expect("the pool holds the relay");
        assert!(
            pooled.success.is_empty(),
            "nothing can have acknowledged it"
        );

        assert!(RelayManager::connect_one(&manager.client, &url, CONNECTION_TIMEOUT).await);
        let sent = throwaway_note("sent on the fresh object");
        let (_, accepted) = send_to_one(&manager.client, &url, &sent, wait_budget(30)).await;
        assert!(matches!(accepted, AckOutcome::Accepted));
        assert_eq!(
            ended.status(),
            PoolRelayStatus::Shutdown,
            "the relay object whose connection ended was kept",
        );

        let held = manager
            .fetch_events(
                Filter::new().kind(Kind::TextNote),
                std::slice::from_ref(&door.url),
                Some(wait_budget(30)),
            )
            .await
            .expect("the relay answers");
        assert!(
            held == [sent],
            "the relay holds something other than the one event it \
             acknowledged: an event reported unanswered left later",
        );
    }

    /// A relay object the pool holds whose connection task is gone: it still
    /// reads `Connected`, and nothing writes what it is handed.
    ///
    /// A connection task lives on the runtime its relay object was first
    /// dialled on, so the object is dialled on a runtime of its own and that
    /// runtime dropped.
    fn relay_object_nothing_serves(relay: &ScriptedRelay) -> (RelayManager, Relay) {
        let dialling = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let (manager, unserved) = dialling.block_on(async {
            let manager = RelayManager::new();
            assert!(manager
                .publish_event(&throwaway_note("served"), &[relay.url().to_string()])
                .await
                .expect("the relay is up")
                .is_success());
            let unserved = pool_relay(&manager, relay.url()).await;
            (manager, unserved)
        });
        drop(dialling);
        assert_eq!(
            unserved.status(),
            PoolRelayStatus::Connected,
            "premise: an object whose connection task is gone still reads \
             connected",
        );
        (manager, unserved)
    }

    /// The runtime the sends to a [`relay_object_nothing_serves`] run on.
    fn sending_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime")
    }

    /// A relay object that reads `Connected` and that nothing serves costs
    /// the one own-event offer that finds it: that offer's write is never
    /// confirmed, so it is unanswered and the object is spent, and the next
    /// offer lands on a fresh connection.
    ///
    /// The first offer's bound only ends its wait: with no connection task,
    /// nothing can confirm the write however long it is.
    #[test]
    fn a_connected_relay_object_nothing_serves_costs_one_own_event_offer() {
        let relay = ScriptedRelay::start();
        let (manager, unserved) = relay_object_nothing_serves(&relay);
        sending_runtime().block_on(async {
            let lost = throwaway_note("handed to the object nothing serves");
            let found_it = manager
                .offer_event_to(&lost, relay.url(), Duration::from_millis(200))
                .await
                .expect("a loopback relay may be dialled");
            assert_eq!(
                found_it,
                SendAck::Unanswered,
                "a write nothing confirmed is not an answer from the relay",
            );
            assert_eq!(
                unserved.status(),
                PoolRelayStatus::Shutdown,
                "the relay object whose write nothing confirmed was kept",
            );

            let next = throwaway_note("the next offer");
            let landed = manager
                .offer_event_to(&next, relay.url(), wait_budget(30))
                .await
                .expect("a loopback relay may be dialled");
            assert_eq!(
                landed,
                SendAck::Accepted,
                "a relay object nothing serves cost more than the one offer \
                 that found it",
            );
            assert_eq!((relay.offers(), relay.connections()), (2, 2));
            assert!(
                relay.published().iter().all(|held| held.id != lost.id),
                "the event whose write nothing confirmed left later",
            );
        });
    }

    /// The same for the profile plane's per-relay send: the offer that finds
    /// the object reports its relay unanswered, never refused, and the next
    /// one lands.
    #[test]
    fn a_connected_relay_object_nothing_serves_costs_one_profile_offer() {
        let relay = ScriptedRelay::start();
        let (manager, unserved) = relay_object_nothing_serves(&relay);
        let relays = [relay.url().to_string()];
        let expected = RelayManager::validate_relay_urls(&relays).expect("a loopback url");
        sending_runtime().block_on(async {
            let lost = throwaway_note("handed to the object nothing serves");
            let (_, found_it) = send_to_one(
                &manager.client,
                &expected[0],
                &lost,
                Duration::from_millis(200),
            )
            .await;
            assert!(
                matches!(found_it, AckOutcome::Unanswered),
                "a write nothing confirmed is not an answer from the relay",
            );
            assert_eq!(unserved.status(), PoolRelayStatus::Shutdown);

            let next = throwaway_note("the next offer");
            let landed = manager
                .offer_profile_event(&next, &relays)
                .await
                .expect("an offer is always a harvest");
            assert_eq!(
                landed.accepted_by,
                vec![expected[0].to_string()],
                "a relay object nothing serves cost more than the one offer \
                 that found it",
            );
            assert_eq!((relay.offers(), relay.connections()), (2, 2));
            assert!(relay.published().iter().all(|held| held.id != lost.id));
        });
    }

    /// An `OK` naming the event while its write is still unconfirmed is not
    /// the relay's answer to that write: the wait goes on to its bound and
    /// ends not written.
    #[tokio::test(start_paused = true)]
    async fn an_ok_shown_before_the_write_is_confirmed_is_not_its_answer() {
        let id = throwaway_note("not written yet").id;
        let early = RelayNotification::Message {
            message: Box::new(RelayMessage::ok(id, false, "blocked: not here")),
        };
        let heard = futures::stream::iter([Ok::<_, ()>(early)]).chain(futures::stream::pending());
        let unconfirmed = futures::future::pending::<Result<(), ()>>();
        let mut unwritten = true;

        let answer = answer_to(
            id,
            unconfirmed,
            heard,
            Duration::from_secs(1),
            &mut unwritten,
        )
        .await;

        assert!(matches!(answer, Written::Unconfirmed) && unwritten);
    }

    /// What a write answers, and whether it is still unwritten, when it ends
    /// as `confirmed` says and the `OK` is read between this task's look at
    /// the write and its look at the relay, with the task's scheduler budget
    /// used up by then.
    async fn ok_read_as_the_write_ends(confirmed: bool) -> (Written, bool) {
        use std::task::Poll;

        use tokio::task::coop::{has_budget_remaining, poll_proceed};

        let id = throwaway_note("written as its answer is read").id;
        let (confirm, sent) = tokio::sync::oneshot::channel::<()>();
        let mut confirm = Some(confirm);
        let heard = futures::stream::poll_fn(|cx| {
            let Some(confirm) = confirm.take() else {
                return Poll::Ready(None);
            };
            if confirmed {
                confirm.send(()).expect("the write still waits");
            }
            while let Poll::Ready(budget) = poll_proceed(cx) {
                budget.made_progress();
            }
            assert!(!has_budget_remaining());
            let message = Box::new(RelayMessage::ok(id, true, ""));
            Poll::Ready(Some(Ok::<_, ()>(RelayNotification::Message { message })))
        });
        let mut unwritten = true;
        let answer = answer_to(id, sent, heard, wait_budget(30), &mut unwritten).await;
        (answer, unwritten)
    }

    /// The pool confirms a write before it reads the relay's answer, and
    /// this task can be shown the two the other way round: the answer read
    /// in that instant is the relay's, and its socket is kept.
    #[tokio::test]
    async fn an_ok_read_in_the_instant_its_write_is_confirmed_is_the_relays_answer() {
        assert!(matches!(
            ok_read_as_the_write_ends(true).await,
            (Written::Answered(true, _), false)
        ));
        assert!(
            matches!(
                ok_read_as_the_write_ends(false).await,
                (Written::Unconfirmed, true)
            ),
            "a write that failed is answered by no `OK`",
        );
    }

    /// A write confirmed whole that no `OK` naming it follows is unanswered
    /// when its bound runs out, never refused: an `OK` for another event is
    /// not its answer. Its relay object is kept.
    #[tokio::test(start_paused = true)]
    async fn a_confirmed_write_with_no_ok_of_its_own_is_unanswered_at_its_bound() {
        let id = throwaway_note("written and never answered").id;
        let other = RelayNotification::Message {
            message: Box::new(RelayMessage::ok(
                throwaway_note("another event").id,
                false,
                "blocked: not here",
            )),
        };
        let heard = futures::stream::iter([Ok::<_, ()>(other)]).chain(futures::stream::pending());
        let bound = Duration::from_secs(6);
        let started = tokio::time::Instant::now();
        let mut unwritten = true;

        let answer = answer_to(id, async { Ok::<_, ()>(()) }, heard, bound, &mut unwritten).await;

        assert!(matches!(answer, Written::Unanswered) && !unwritten);
        assert_eq!(started.elapsed(), bound, "the wait ended before its bound");
    }

    /// A connection that ends before the write is confirmed ends the wait at
    /// once, the frame not written and its relay object to be spent — also
    /// when the pool put the socket to sleep in the instant after the status
    /// was read, so a wake of that object can never write the frame later.
    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ends_before_the_write_is_confirmed_leaves_it_not_written() {
        let id = throwaway_note("handed as the socket went").id;
        for status in [
            PoolRelayStatus::Sleeping,
            PoolRelayStatus::Idle,
            PoolRelayStatus::Shutdown,
        ] {
            let over = RelayNotification::RelayStatus { status };
            let heard =
                futures::stream::iter([Ok::<_, ()>(over)]).chain(futures::stream::pending());
            let unconfirmed = futures::future::pending::<Result<(), ()>>();
            let started = tokio::time::Instant::now();
            let mut unwritten = true;

            let answer = answer_to(id, unconfirmed, heard, wait_budget(30), &mut unwritten).await;

            assert!(
                matches!(answer, Written::Unconfirmed) && unwritten,
                "{status:?}"
            );
            assert_eq!(
                started.elapsed(),
                Duration::ZERO,
                "{status:?}: the wait outlived the connection",
            );
        }
    }

    /// Registers `url` and drops its first dial after one poll, as a send
    /// cut short by its caller's bound does: `Connecting`.
    ///
    /// One poll on a single thread: the dial is requested at once, while the
    /// handshake needs the server, which cannot run until this returns.
    async fn cut_short_mid_dial(manager: &RelayManager, url: &str) {
        use std::future::IntoFuture;

        use futures::FutureExt;
        let relay_url = RelayUrl::parse(url).expect("loopback url");
        let relay = fresh_publish_target(&manager.client, &relay_url)
            .await
            .expect("the pool registers the relay");
        assert!(
            relay
                .try_connect()
                .timeout(CONNECTION_TIMEOUT)
                .into_future()
                .now_or_never()
                .is_none(),
            "the dial finished in one poll, so nothing was cut short",
        );
        assert_eq!(relay.status(), PoolRelayStatus::Connecting);
    }

    /// Whether the pool's relay at `url` is connected now.
    async fn pool_relay_connected(manager: &RelayManager, url: &str) -> bool {
        manager
            .client
            .relay(url)
            .await
            .is_ok_and(|relay| relay.is_some_and(|relay| relay.status().is_connected()))
    }

    /// A relay the pool holds but never dialled is `Initialized`. The pool
    /// must stay usable across shutdown after shutdown: by a one-relay offer,
    /// by a plain publish and by a NIP-77 pass.
    #[tokio::test(flavor = "current_thread")]
    async fn a_relay_registered_but_never_dialled_is_reachable_after_shutdown() {
        let (_server, url, manager) = local_relay_and_manager().await;
        let relay_url = RelayUrl::parse(&url).expect("loopback url");
        let registered = fresh_publish_target(&manager.client, &relay_url)
            .await
            .expect("the pool registers the relay");
        assert_eq!(registered.status(), PoolRelayStatus::Initialized);

        manager.shutdown().await;
        assert_eq!(
            manager
                .offer_event_to(
                    &throwaway_note("after the first shutdown"),
                    &url,
                    wait_budget(30)
                )
                .await
                .expect("a loopback relay may be dialled"),
            SendAck::Accepted,
            "a relay the shutdown disconnected before it was ever dialled must \
             still take the next offer",
        );
        assert!(pool_relay_connected(&manager, &url).await);

        manager.shutdown().await;
        assert!(
            manager
                .publish_event(
                    &throwaway_note("after the second shutdown"),
                    std::slice::from_ref(&url)
                )
                .await
                .expect("the relay is up")
                .is_success(),
            "the pool must take a plain publish after another shutdown",
        );

        manager.shutdown().await;
        manager.neg_prepare(std::slice::from_ref(&url)).await;
        let ends = tokio::time::Instant::now() + wait_budget(30);
        assert!(
            matches!(
                manager
                    .neg_remote_ids(
                        &[0xab; 32],
                        &url,
                        0,
                        nostr::prelude::Timestamp::now().as_secs(),
                        ends
                    )
                    .await,
                crate::relay::negentropy::NegAnswer::Complete(_)
            ),
            "and a NIP-77 pass after a third",
        );
    }

    /// A dial its caller's bound cut short leaves the relay `Connecting`; the
    /// shutdown retires it, and the next send finds the relay.
    #[tokio::test(flavor = "current_thread")]
    async fn a_dial_cancelled_mid_handshake_is_healed_by_shutdown() {
        let (_server, url, manager) = local_relay_and_manager().await;
        cut_short_mid_dial(&manager, &url).await;

        manager.shutdown().await;
        assert!(
            manager
                .publish_event(
                    &throwaway_note("after the shutdown"),
                    std::slice::from_ref(&url)
                )
                .await
                .expect("the relay is up")
                .is_success(),
            "after the shutdown the relay a cut dial left connecting must take \
             the next publish",
        );
        assert!(pool_relay_connected(&manager, &url).await);
    }

    /// The burst pool's own idle sleep: a relay that slept after a burst is
    /// shut down at the pause and must take the next burst's send.
    ///
    /// About 60 s of wall clock, for the reason
    /// `the_publish_socket_sleeps_after_a_burst_and_wakes_for_the_next` gives.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_sleeping_publish_socket_is_reachable_after_shutdown() {
        let (_server, url, manager) = local_relay_and_manager().await;
        assert!(manager
            .publish_event(&throwaway_note("the burst"), std::slice::from_ref(&url))
            .await
            .expect("the burst reaches the relay")
            .is_success());
        let mut notifications = pool_relay(&manager, &url).await.notifications();
        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(180)).await,
            Some(PoolRelayStatus::Sleeping),
        );

        manager.shutdown().await;
        assert!(
            manager
                .publish_event(
                    &throwaway_note("the next burst"),
                    std::slice::from_ref(&url)
                )
                .await
                .expect("the relay is up")
                .is_success(),
            "a relay that slept before the shutdown must take the next publish",
        );
        assert!(pool_relay_connected(&manager, &url).await);
    }

    /// A real relay that received the offer and answered nothing keeps its
    /// socket, and pays no new handshake: the bytes DID leave, so the relay
    /// was slow, or its answer was lost, and its socket is still the cheapest
    /// way to reach it.
    ///
    /// Costs the offer's one-second bound of wall clock by construction: the
    /// answer is dropped on the floor, so the only way out is the bound.
    /// Deterministic for the same reason — no `OK` can arrive.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_relay_that_took_the_publish_and_went_silent_keeps_its_socket() {
        let (server, _, manager) = local_relay_and_manager().await;
        let door = MutingDoor::in_front_of(&server).await;
        let url = door.url.clone();
        assert!(manager
            .publish_event(&throwaway_note("heard"), std::slice::from_ref(&url))
            .await
            .expect("the relay is up")
            .is_success(),);

        let relay = pool_relay(&manager, &url).await;
        let handshakes = relay.stats().attempts();
        door.mute();

        let silent = manager
            .offer_event_to(&throwaway_note("unanswered"), &url, Duration::from_secs(1))
            .await
            .expect("a loopback relay may be dialled");
        assert_eq!(
            silent,
            SendAck::Unanswered,
            "the relay's OK never reaches us, so nothing acknowledged",
        );
        assert_eq!(
            relay.status(),
            PoolRelayStatus::Connected,
            "the socket must survive: dropping a silent relay would \
             re-handshake it on every publish for as long as it stays slow",
        );
        assert_eq!(
            relay.stats().attempts(),
            handshakes,
            "and not one new handshake was paid for",
        );
    }

    /// Every way Haven itself hands the publish pool an event.
    #[derive(Clone, Copy, Debug)]
    enum SendPath {
        Ladder,
        ProfileLadder,
        ProfileOffer,
        Offer,
        Background,
    }

    impl SendPath {
        const ALL: [Self; 5] = [
            Self::Ladder,
            Self::ProfileLadder,
            Self::ProfileOffer,
            Self::Offer,
            Self::Background,
        ];

        /// Sends `event` and returns once the send has ended: whether the
        /// relay took it, which the background path does not say.
        async fn send(self, manager: &RelayManager, event: &Event, relays: &[String]) -> bool {
            let sent = match self {
                Self::Ladder => manager.publish_event(event, relays).await,
                Self::ProfileLadder => manager.publish_profile_event(event, relays).await,
                Self::ProfileOffer => manager.offer_profile_event(event, relays).await,
                Self::Offer => {
                    return manager
                        .offer_event_to(event, &relays[0], wait_budget(30))
                        .await
                        .expect("a loopback relay may be dialled")
                        == SendAck::Accepted;
                }
                Self::Background => {
                    // Its send runs in a task nothing hands back, so the task
                    // is spawned on a runtime that holds no other: the send
                    // has ended when that runtime holds none.
                    let own = sending_runtime();
                    let begun = {
                        let _on = own.enter();
                        manager.publish_event_background(event.clone(), relays)
                    };
                    while own.metrics().num_alive_tasks() > 0 {
                        tokio::task::yield_now().await;
                    }
                    own.shutdown_background();
                    return begun.is_ok();
                }
            };
            sent.is_ok_and(|result| result.is_success())
        }
    }

    /// A read under way on a relay's socket as that relay acknowledges a
    /// publish gets its whole answer there: an acknowledged publish ends
    /// neither the relay object nor its connection, on any send path.
    ///
    /// The relay sets the order, so none of it is the scheduler's: it
    /// acknowledges the event only in answer to the read's REQ, which it is
    /// sent once it holds the event, and serves the read only once the
    /// publish has ended.
    #[tokio::test]
    async fn a_publish_never_cuts_a_read_that_starts_as_it_ends() {
        for path in SendPath::ALL {
            let relay = ScriptedRelay::start();
            let relays = [relay.url().to_string()];
            let url = RelayUrl::parse(relay.url()).expect("loopback url");
            let manager = RelayManager::new();
            // Dialled here: a connection is served on the runtime that
            // dialled it, and the background path sends from one of its own.
            assert!(RelayManager::connect_one(&manager.client, &url, CONNECTION_TIMEOUT).await);
            let socket = pool_relay(&manager, relay.url()).await;
            let event = throwaway_note("acknowledged");
            let (offered, mut reached) = tokio::sync::watch::channel(false);
            relay.on_publish(move |_| {
                offered.send_replace(true);
                Verdict::KeepSilently
            });
            let (ended, publish_ended) = tokio::sync::watch::channel(false);
            relay.answer(
                |_| true,
                vec![
                    Frame::Text(serde_json::json!(["OK", event.id, true, ""]).to_string()),
                    Frame::Hold(publish_ended),
                    Frame::Event(event.clone()),
                    Frame::Eose,
                ],
            );

            let read = async {
                reached.wait_for(|offered| *offered).await.expect("it runs");
                manager
                    .fetch_events_per_relay(Filter::new().id(event.id).limit(1), &relays)
                    .await
                    .expect("never errs")
                    .remove(0)
            };
            let publish = async {
                let accepted = path.send(&manager, &event, &relays).await;
                ended.send_replace(true);
                accepted
            };
            let (answer, accepted) = futures::future::join(read, publish).await;

            assert!(accepted, "{path:?}: the relay acknowledged the event");
            assert!(
                answer.drained && answer.events == [event],
                "{path:?}: the read under way as the publish ended did not get \
                 its whole answer",
            );
            assert_eq!(
                (socket.status(), relay.connections()),
                (PoolRelayStatus::Connected, 1),
                "{path:?}: the publish ended the relay object the read was on",
            );
        }
    }

    // ---- NIP-77 ---------------------------------------------------------------

    /// A NIP-77 session advertises nothing the device holds and asks for
    /// nothing: its `NEG-OPEN` carries the empty set, and no `REQ` and no
    /// `EVENT` follows it on that connection, though the relay holds events
    /// the session learns of.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_nip77_session_opens_with_the_empty_set_and_sends_no_req_and_no_event() {
        let (server, _, manager) = local_relay_and_manager().await;
        let routing_id = [0xab; 32];
        let keys = nostr::prelude::Keys::generate();
        let mut stored = HashSet::new();
        for content in ["one", "two"] {
            let event =
                nostr::prelude::EventBuilder::new(Kind::Custom(KIND_GROUP_MESSAGE), content)
                    .tag(
                        nostr::prelude::Tag::parse(["h", &hex::encode(routing_id)])
                            .expect("an h tag"),
                    )
                    .finalize(&keys)
                    .expect("sign");
            stored.insert(event.id);
            server.add_event(event).await.expect("the relay stores it");
        }
        let front = RecordingFront::start(server.url().await.as_str_without_trailing_slash());
        let url = front.url().to_string();

        manager.neg_prepare(std::slice::from_ref(&url)).await;
        let ends = tokio::time::Instant::now() + wait_budget(30);
        let until = nostr::prelude::Timestamp::now().as_secs() + 60;
        let answer = manager
            .neg_remote_ids(&routing_id, &url, 0, until, ends)
            .await;
        assert!(
            matches!(answer, crate::relay::negentropy::NegAnswer::Complete(ids) if ids == stored),
            "the session did not report the relay's two events",
        );
        manager.shutdown().await;
        tokio::time::timeout(wait_budget(30), front.wait_closed(1))
            .await
            .expect("the connection ends at the shutdown");

        let frames: Vec<serde_json::Value> = front
            .frames()
            .iter()
            .filter_map(|frame| serde_json::from_str(&frame.text).ok())
            .collect();
        let verbs: Vec<&str> = frames
            .iter()
            .filter_map(|frame| frame.get(0).and_then(serde_json::Value::as_str))
            .collect();
        assert_eq!(
            verbs.iter().filter(|verb| **verb == "NEG-OPEN").count(),
            1,
            "one session, one NEG-OPEN: {verbs:?}",
        );
        let open = frames
            .iter()
            .find(|frame| frame[0] == "NEG-OPEN")
            .expect("counted above");
        assert_eq!(
            open[3], "6100000200",
            "the opening message is not the empty set",
        );
        assert!(
            verbs
                .iter()
                .all(|verb| ["NEG-OPEN", "NEG-MSG", "NEG-CLOSE"].contains(verb)),
            "a dry run sent something besides its own session: {verbs:?}",
        );
    }

    /// A relay that answers a `NEG-OPEN` with one id and a fingerprint for
    /// the rest of the window that no empty set matches, and the session's
    /// next message by refusing the session. `went_on` is set by that next
    /// message: the client had read the first answer by then.
    async fn relay_failing_a_nip77_session_part_way(
        reported: EventId,
        went_on: Arc<std::sync::atomic::AtomicBool>,
    ) -> String {
        use futures::SinkExt;
        use tokio_tungstenite::tungstenite::Message;

        let _ = allow_ws_loopback_for_test();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the relay");
        let url = format!("ws://{}", listener.local_addr().expect("local addr"));
        // Negentropy v1: the ids up to second 1, then a fingerprint to the
        // end of time.
        let first_answer = format!("6102000201{}000001{}", reported.to_hex(), "ff".repeat(16));
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (first_answer, went_on) = (first_answer.clone(), Arc::clone(&went_on));
                tokio::spawn(async move {
                    let Ok(mut socket) = tokio_tungstenite::accept_async(tcp).await else {
                        return;
                    };
                    while let Some(Ok(frame)) = socket.next().await {
                        let Message::Text(text) = frame else { continue };
                        let Ok(json) = serde_json::from_str::<serde_json::Value>(text.as_str())
                        else {
                            continue;
                        };
                        let reply = match json[0].as_str() {
                            Some("NEG-OPEN") => {
                                serde_json::json!(["NEG-MSG", json[1], first_answer])
                            }
                            Some("NEG-MSG") => {
                                went_on.store(true, std::sync::atomic::Ordering::SeqCst);
                                serde_json::json!(["NEG-ERR", json[1], "blocked: this session"])
                            }
                            _ => continue,
                        };
                        if socket.send(Message::text(reply.to_string())).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        url
    }

    /// The ids a session reported before it failed are not its answer: a
    /// window read as complete from them would end a catch-up that has not
    /// seen the rest.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_nip77_session_that_fails_part_way_is_no_answer() {
        let went_on = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reported = throwaway_note("reported before the session failed").id;
        let url = relay_failing_a_nip77_session_part_way(reported, Arc::clone(&went_on)).await;
        let manager = RelayManager::new();

        manager.neg_prepare(std::slice::from_ref(&url)).await;
        let ends = tokio::time::Instant::now() + wait_budget(30);
        let until = nostr::prelude::Timestamp::now().as_secs() + 60;
        let answer = manager
            .neg_remote_ids(&[0xab; 32], &url, 0, until, ends)
            .await;

        assert!(
            went_on.load(std::sync::atomic::Ordering::SeqCst),
            "premise: the session read the relay's first answer and went on",
        );
        assert!(
            matches!(answer, crate::relay::negentropy::NegAnswer::Failed),
            "a failed session's partial report was read as the relay's answer",
        );
    }

    /// A session is opened only on a connected relay object. One whose
    /// connection ended would queue the session's frames, and they would be
    /// written by a dial of that object: here that dial is made, and the
    /// relay is sent nothing of a session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_nip77_session_is_never_opened_on_a_relay_object_that_is_not_connected() {
        let (server, _, manager) = local_relay_and_manager().await;
        let front = RecordingFront::start(server.url().await.as_str_without_trailing_slash());
        let url = front.url().to_string();
        manager.neg_prepare(std::slice::from_ref(&url)).await;
        let ended = pool_relay(&manager, &url).await;
        let mut notifications = ended.notifications();
        front.sever();
        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(30)).await,
            Some(PoolRelayStatus::Idle),
        );

        let ends = tokio::time::Instant::now() + wait_budget(30);
        let until = nostr::prelude::Timestamp::now().as_secs() + 60;
        let answer = manager
            .neg_remote_ids(&[0xab; 32], &url, 0, until, ends)
            .await;
        assert!(matches!(
            answer,
            crate::relay::negentropy::NegAnswer::Failed
        ));

        // Frames leave a relay object in the order it was handed them, so
        // once the relay acknowledges this one it has been sent everything
        // handed before it.
        ended
            .try_connect()
            .timeout(CONNECTION_TIMEOUT)
            .await
            .expect("the relay is still up");
        ended
            .send_event(&throwaway_note("the only frame this object was handed"))
            .ok_timeout(wait_budget(30))
            .await
            .expect("the relay acknowledges it");
        let verbs: Vec<String> = front
            .frames()
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(&frame.text).ok())
            .filter_map(|frame| frame[0].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            verbs,
            ["EVENT"],
            "a session's frames were queued on a relay object that was not \
             connected",
        );
    }

    /// One production function, comment-free and whitespace-free.
    struct ScannedFn {
        name: String,
        code: String,
    }

    /// `line` up to the `//` that starts a comment, string literals respected.
    ///
    /// Without the literal state a `wss://` URL truncates its own line; without
    /// the strip, a commented-out call site counts as a call site.
    fn code_before_comment(line: &str) -> &str {
        let bytes = line.as_bytes();
        let mut in_string = false;
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if in_string => i += 1,
                b'"' => in_string = !in_string,
                b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
                _ => {}
            }
            i += 1;
        }
        line
    }

    /// The name a function-declaring line declares, if it is one.
    ///
    /// Every modifier Rust allows before `fn` has to be stripped, `pub(crate)`
    /// included: a declaration this misses is not a function, so its body is
    /// appended to the previous one and inherits whatever THAT one does.
    fn declared_name(line: &str) -> Option<&str> {
        let mut rest = line.trim_start();
        loop {
            if let Some(after_pub) = rest.strip_prefix("pub(") {
                let close = after_pub.find(')')?;
                rest = after_pub[close + 1..].trim_start();
                continue;
            }
            match ["pub ", "async ", "const "]
                .iter()
                .find_map(|prefix| rest.strip_prefix(prefix))
            {
                Some(stripped) => rest = stripped.trim_start(),
                None => break,
            }
        }
        rest.strip_prefix("fn ")?.split(['(', '<', ' ']).next()
    }

    /// Every production function in `source`, in declaration order.
    ///
    /// Whitespace is squeezed out of each body so a call rustfmt broke over
    /// three lines is still the same call: `self\n.client\n.send_event(`
    /// matches nothing a line-at-a-time substring search looks for.
    fn scan_production_functions(source: &str) -> Vec<ScannedFn> {
        let production = &source[..source
            .find("#[cfg(test)]")
            .expect("this module's own tests are not production source")];
        assert!(
            !production.contains("/*"),
            "this scan strips `//` comments only, so a block comment would be \
             read back as code; teach `code_before_comment` about it rather \
             than trusting what it says about this file",
        );

        let mut functions: Vec<ScannedFn> = Vec::new();
        for line in production.lines() {
            let code = code_before_comment(line);
            if let Some(name) = declared_name(code) {
                functions.push(ScannedFn {
                    name: name.to_string(),
                    code: String::new(),
                });
            }
            if let Some(function) = functions.last_mut() {
                function
                    .code
                    .extend(code.chars().filter(|c| !c.is_whitespace()));
            }
        }
        functions
    }

    /// Wraps a fixture as a whole production half, so the scan treats it the
    /// way it treats this file.
    fn fixture(production: &str) -> String {
        format!("{production}\n#[cfg(test)]\nmod tests {{}}\n")
    }

    /// The two calls that register a relay in the publish pool and dial it,
    /// and the ways an event is handed to a relay: a pool's or a relay
    /// handle's own send, whatever the receiver is called, an `EVENT` frame
    /// written through a handle, and this file's two per-relay units.
    const DIALS: [&str; 2] = ["connect_one(", "add_relays_and_connect("];
    const SENDS: [&str; 5] = [
        ".send_event(",
        ".send_msg(ClientMessage::Event(",
        ".send_msg(ClientMessage::event(",
        "send_to_one(client,",
        "write_event(&relay,",
    ];

    impl ScannedFn {
        fn first_of(&self, calls: &[&str]) -> Option<usize> {
            calls.iter().filter_map(|call| self.code.find(call)).min()
        }

        /// Whether this body dials before the FIRST event it hands a relay —
        /// the promise itself. A dial that follows the send registers nothing
        /// the send could use, and reads as compliant to anything that only
        /// looks for the call.
        fn dials_before(&self, sends: &[&str]) -> bool {
            match (self.first_of(&DIALS), self.first_of(sends)) {
                (Some(dial), Some(send)) => dial < send,
                _ => false,
            }
        }

        fn sends(&self) -> bool {
            self.first_of(&SENDS).is_some()
        }
    }

    /// How a send path breaks the promise. Named rather than described, so a
    /// fixture asserts the fault it means instead of counting faults — a
    /// different fault arriving at the same count is how a blind spot hides.
    #[derive(Debug, PartialEq, Eq)]
    enum SendPathFault {
        /// Hands an event to a relay it never registered: whatever object the
        /// pool holds for that relay takes the event, one whose connection
        /// ended included.
        NoDial(String),
        /// Dials after the send the dial exists for.
        DialAfterSend(String),
        /// A per-relay unit is covered by its callers — and this caller does
        /// not dial before calling it, nor do all of its own callers.
        DelegatedToUndialled { sender: String, caller: String },
    }

    /// The functions of `functions` that call `function`.
    fn callers_of<'a>(
        functions: &'a [ScannedFn],
        function: &ScannedFn,
    ) -> impl Iterator<Item = &'a ScannedFn> {
        let (name, call) = (function.name.clone(), format!("{}(", function.name));
        functions
            .iter()
            .filter(move |other| other.name != name && other.code.contains(&call))
    }

    /// Whether `function` dials before it calls `unit`, or leaves the dial
    /// to callers that every one do.
    fn dials_before_calling(functions: &[ScannedFn], function: &ScannedFn, unit: &str) -> bool {
        if function.first_of(&DIALS).is_some() {
            return function.dials_before(&[unit]);
        }
        let call = format!("{}(", function.name);
        let mut callers = callers_of(functions, function).peekable();
        callers.peek().is_some()
            && callers.all(|caller| dials_before_calling(functions, caller, &call))
    }

    /// Which functions hand an event to a relay, and which of them break the
    /// promise that the relay is registered and dialled first.
    fn audit_send_paths(source: &str) -> (Vec<String>, Vec<SendPathFault>) {
        let functions = scan_production_functions(source);
        let mut senders = Vec::new();
        let mut faults = Vec::new();

        for function in functions.iter().filter(|f| f.sends()) {
            senders.push(function.name.clone());
            if function.dials_before(&SENDS) {
                continue;
            }
            if function.first_of(&DIALS).is_some() {
                faults.push(SendPathFault::DialAfterSend(function.name.clone()));
                continue;
            }
            // Or it delegates: a per-relay unit whose every caller dials
            // before calling it is covered.
            let call = format!("{}(", function.name);
            let mut callers = callers_of(&functions, function).peekable();
            if callers.peek().is_none() {
                faults.push(SendPathFault::NoDial(function.name.clone()));
            } else if let Some(undialled) =
                callers.find(|caller| !dials_before_calling(&functions, caller, &call))
            {
                faults.push(SendPathFault::DelegatedToUndialled {
                    sender: function.name.clone(),
                    caller: undialled.name.clone(),
                });
            }
        }
        (senders, faults)
    }

    /// The functions of `source` that hand `send_msg` a frame the call does
    /// not build: the scan knows an event by its spelling in the call, so it
    /// cannot vouch for one of these.
    fn frames_built_elsewhere(source: &str) -> Vec<String> {
        scan_production_functions(source)
            .into_iter()
            .filter(|function| {
                function.code.matches(".send_msg(").count()
                    != function.code.matches(".send_msg(ClientMessage::").count()
            })
            .map(|function| function.name)
            .collect()
    }

    /// Every function that hands an event to a relay registers and dials that
    /// relay first — including one written after this.
    ///
    /// Structural, for the ORDER: what the registration does is pinned against
    /// real sockets (`an_event_queued_on_an_ended_relay_object_never_leaves`),
    /// but that every send path makes it first is a property of the source. A
    /// path that sent on whatever object the pool held would look identical
    /// from outside until that object was one whose connection had ended.
    ///
    /// The scan knows a frame by how its `send_msg` spells it, so every
    /// `send_msg` here names its frame in the call.
    #[test]
    fn every_function_that_sends_an_event_dials_its_relay_first() {
        let source = include_str!("manager.rs");
        let (senders, faults) = audit_send_paths(source);
        assert!(
            faults.is_empty(),
            "the publish paths have to register and dial a relay BEFORE handing \
             it an event: {faults:?}",
        );
        let unread = frames_built_elsewhere(source);
        assert!(
            unread.is_empty(),
            "{unread:?} hand `send_msg` a frame built elsewhere, which this scan \
             cannot tell from an event",
        );
        for expected in [
            "write_event",
            "send_to_one",
            "try_publish_once",
            "offer_event_to",
            "offer_harvest",
            "try_publish_once_harvesting",
            "publish_event_background",
        ] {
            assert!(
                senders.iter().any(|name| name == expected),
                "the scan has to reach `{expected}` or it is reading nothing: \
                 {senders:?}",
            );
        }
    }

    /// Every method that publishes an event a CALLER hands it refuses one
    /// that has a durable fanout row, before anything else: the runtime's
    /// transport is such an event's only sender on any publish pool, and it
    /// is not in this file.
    #[test]
    fn every_method_that_publishes_a_callers_event_refuses_a_fanout_owned_one_first() {
        let takes_an_event = |function: &ScannedFn| {
            function.code.contains("(&self,event:&Event,")
                || function.code.contains("(&self,event:Event,")
        };
        let publishers: Vec<ScannedFn> = scan_production_functions(include_str!("manager.rs"))
            .into_iter()
            .filter(takes_an_event)
            .collect();
        let names: Vec<&str> = publishers.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "publish_event",
                "publish_profile_event",
                "offer_profile_event",
                "offer_event_to",
                "publish_event_background",
            ],
            "the scan reads the publish entry points, or it is reading nothing",
        );
        for function in &publishers {
            let body = function.code.split_once('{').map_or("", |(_, body)| body);
            assert!(
                body.starts_with("Self::refuse_fanout_owned(event)?;")
                    || body.starts_with("Self::refuse_fanout_owned(&event)?;"),
                "`{}` can send an event that has a fanout row: a second sender's \
                 relay answers would be counted as the fanout's own",
                function.name,
            );
        }
    }

    /// The refusal itself, at every entry that publishes a caller's event:
    /// an event the runtime holds a record of — a group message or a Welcome
    /// — is refused and its relay never dialled, and the same event is taken
    /// once nothing owns it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn every_publish_entry_refuses_a_fanout_owned_event_and_dials_nothing() {
        use cgka_traits::storage::OutboundFanoutStorage;

        use crate::nostr::mls::host_tests::{found, owing_a_welcome, row_for, Party};
        use crate::relay::fanout::DriveMode;

        let relay = ScriptedRelay::start();
        let relays = [relay.url().to_string()];
        let manager = RelayManager::new();
        // A session of this process holds the group message's row, founded on
        // a relay of its own, and another owes the Welcome.
        let message = nostr::prelude::EventBuilder::new(Kind::MlsGroupMessage, "owned")
            .finalize(&nostr::prelude::Keys::generate())
            .expect("sign");
        let holder = Party::open();
        let circle = found(&holder, &[&ScriptedRelay::start()], vec![]).await;
        holder
            .host
            .store()
            .put_outbound_fanout(&row_for(&circle, message.id.to_bytes(), 9))
            .unwrap_or_else(|_| panic!("a row is stored"));
        let (inviter, welcome, _) = owing_a_welcome().await;

        for owned in [&message, &welcome] {
            let refusals = [
                manager.publish_event(owned, &relays).await.err(),
                manager.publish_profile_event(owned, &relays).await.err(),
                manager.offer_profile_event(owned, &relays).await.err(),
                manager
                    .offer_event_to(owned, relay.url(), wait_budget(30))
                    .await
                    .err(),
                manager
                    .publish_event_background(owned.clone(), &relays)
                    .err(),
            ];
            for (entry, refusal) in refusals.iter().enumerate() {
                assert!(
                    matches!(refusal, Some(RelayError::FanoutOwned)),
                    "publish entry {entry} took a recorded kind {}",
                    owned.kind.as_u16(),
                );
            }
        }
        assert_eq!(
            (relay.connections(), relay.offers()),
            (0, 0),
            "a refused event's relay was dialled",
        );

        let id = |event: &Event| cgka_traits::MessageId::new(event.id.to_bytes().to_vec());
        {
            let _hold = holder
                .host
                .receive(DriveMode::FinishOnly)
                .await
                .unwrap_or_else(|_| panic!("a hold"));
            holder
                .host
                .store()
                .delete_outbound_fanout(&id(&message))
                .unwrap_or_else(|_| panic!("the row is deleted"));
        }
        inviter
            .host
            .drive()
            .await
            .unwrap_or_else(|_| panic!("a hold"))
            .local(None, |rt| rt.withdraw_welcome(&id(&welcome)))
            .unwrap_or_else(|_| panic!("the Welcome is withdrawn"));
        for released in [&message, &welcome] {
            assert_eq!(
                manager
                    .offer_event_to(released, relay.url(), wait_budget(30))
                    .await
                    .expect("nothing owns the event now"),
                SendAck::Accepted,
            );
        }
    }

    /// A commented-out call site is not a call site.
    #[test]
    fn the_scan_reads_code_and_not_comments() {
        let (senders, faults) = audit_send_paths(&fixture(
            "async fn publish(client: &Client) {
                 // connect_one(client, url, bound).await;
                 client.send_event(event).to(urls).await;
             }",
        ));
        assert_eq!(senders, ["publish"]);
        assert_eq!(
            faults,
            [SendPathFault::NoDial("publish".to_string())],
            "a `//` in front of the call site is the whole of the dial, and it \
             cannot be allowed to read as a call",
        );
    }

    /// A URL is not a comment: the literal that carries `wss://` keeps its
    /// line, or every send written on one is invisible to this scan.
    #[test]
    fn the_scan_keeps_a_line_that_carries_a_url_literal() {
        let (senders, faults) = audit_send_paths(&fixture(
            "async fn publish(client: &Client) {
                 let urls = [\"wss://relay.example.com\"]; client.send_event(event).to(urls).await;
             }",
        ));
        assert_eq!(senders, ["publish"]);
        assert_eq!(faults, [SendPathFault::NoDial("publish".to_string())]);
    }

    /// A call rustfmt broke over lines is still that call.
    #[test]
    fn the_scan_follows_a_send_split_over_lines() {
        let (senders, faults) = audit_send_paths(&fixture(
            "async fn publish(&self) {
                 let _sent = self
                     .client
                     .send_event(event)
                     .await;
             }",
        ));
        assert_eq!(senders, ["publish"], "the split send has to be found");
        assert_eq!(faults, [SendPathFault::NoDial("publish".to_string())]);
    }

    /// A `pub(crate)` body belongs to itself, not to whatever came before it.
    #[test]
    fn the_scan_attributes_a_pub_crate_body_to_its_own_function() {
        let (senders, faults) = audit_send_paths(&fixture(
            "async fn dialled(client: &Client) {
                 connect_one(client, url, bound).await;
                 client.send_event(event).to(urls).await;
             }

             pub(crate) async fn undialled(client: &Client) {
                 client.send_event(event).to(urls).await;
             }",
        ));
        assert_eq!(senders, ["dialled", "undialled"], "{senders:?}");
        assert_eq!(
            faults,
            [SendPathFault::NoDial("undialled".to_string())],
            "a declaration the scan misses appends its body to the function \
             before it, where it inherits that one's dial",
        );
    }

    /// The `Relay` handle's own send counts as handing an event to a relay.
    #[test]
    fn the_scan_knows_the_relay_handles_own_send() {
        let (senders, faults) = audit_send_paths(&fixture(
            "async fn hand_it_over(relay: &Relay, event: &Event) {
                 let _ = relay.send_event(event).await;
             }",
        ));
        assert_eq!(senders, ["hand_it_over"], "{senders:?}");
        assert_eq!(faults, [SendPathFault::NoDial("hand_it_over".to_string())],);
    }

    /// A send is a send whatever its receiver is called, and an `EVENT`
    /// frame written through a handle is one too.
    #[test]
    fn the_scan_knows_a_send_by_its_call_and_not_by_its_receiver() {
        for send in [
            "handle.send_event(event)",
            "self.pool.send_event(event).to(urls)",
            "handle.send_msg(ClientMessage::event(event))",
            "handle
                 .send_msg(ClientMessage::Event(Cow::Borrowed(event)))
                 .wait_until_sent(bound)",
        ] {
            let (senders, faults) = audit_send_paths(&fixture(&format!(
                "async fn hand_it_over(handle: &Relay, event: &Event) {{
                     let _ = {send}.await;
                 }}",
            )));
            assert_eq!(senders, ["hand_it_over"], "{send}");
            assert_eq!(
                faults,
                [SendPathFault::NoDial("hand_it_over".to_string())],
                "{send}",
            );
        }
    }

    /// A `send_msg` handed a frame built elsewhere is named, whatever the
    /// frame holds; one that builds a frame that is no event in the call is
    /// neither a send nor such a frame.
    #[test]
    fn the_scan_names_a_frame_it_cannot_read() {
        let source = fixture(
            "async fn hand_it_over(handle: &Relay, frame: ClientMessage<'_>) {
                 let _ = handle.send_msg(frame).await;
             }

             async fn close_it(handle: &Relay, id: SubscriptionId) {
                 let _ = handle
                     .send_msg(ClientMessage::Close(Cow::Owned(id)))
                     .await;
             }",
        );
        assert_eq!(frames_built_elsewhere(&source), ["hand_it_over"]);
        let (senders, faults) = audit_send_paths(&source);
        assert!(senders.is_empty() && faults.is_empty(), "{senders:?}");
    }

    /// A unit's caller may itself leave the dial to its callers: the chain
    /// is covered while every path down it starts at a dial, and names the
    /// caller under which one does not.
    #[test]
    fn the_scan_follows_a_send_unit_through_a_caller_that_delegates_too() {
        let units = "async fn write_event(relay: &Relay, event: &Event) {
                 let _ = relay.send_msg(ClientMessage::Event(frame)).await;
             }

             async fn send_to_one(client: &Client, url: &RelayUrl) {
                 let _ = write_event(&relay, event, bound).await;
             }";
        let (senders, faults) = audit_send_paths(&fixture(&format!(
            "{units}

             async fn harvest(client: &Client) {{
                 add_relays_and_connect(client, urls).await;
                 let _outcomes = urls.map(|url| send_to_one(client, url, event, bound));
             }}",
        )));
        assert_eq!(senders, ["write_event", "send_to_one", "harvest"]);
        assert_eq!(faults, []);

        let (_, undialled) = audit_send_paths(&fixture(&format!(
            "{units}

             async fn harvest(client: &Client) {{
                 let _outcomes = urls.map(|url| send_to_one(client, url, event, bound));
             }}",
        )));
        assert_eq!(
            undialled,
            [
                SendPathFault::DelegatedToUndialled {
                    sender: "write_event".to_string(),
                    caller: "send_to_one".to_string(),
                },
                SendPathFault::DelegatedToUndialled {
                    sender: "send_to_one".to_string(),
                    caller: "harvest".to_string(),
                },
                SendPathFault::NoDial("harvest".to_string()),
            ],
        );
    }

    /// A dial that follows the send is not a dial.
    #[test]
    fn the_scan_rejects_a_dial_that_follows_the_send() {
        let (_, faults) = audit_send_paths(&fixture(
            "async fn publish(client: &Client) {
                 client.send_event(event).to(urls).await;
                 add_relays_and_connect(client, urls).await;
             }",
        ));
        assert_eq!(
            faults,
            [SendPathFault::DialAfterSend("publish".to_string())],
            "a dial that runs second registers nothing its own send could use, \
             and reads as compliant to anything that only looks for the call",
        );
    }

    /// A per-relay unit is covered by its callers, and only while they cover
    /// it.
    #[test]
    fn the_scan_accepts_a_send_unit_every_caller_dials_before() {
        let delegating = "async fn send_to_one(client: &Client, url: &RelayUrl) {
                 let _ = relay.send_event(event).await;
             }";
        let (senders, faults) = audit_send_paths(&fixture(&format!(
            "{delegating}

             async fn harvest(client: &Client) {{
                 add_relays_and_connect(client, urls).await;
                 let _outcomes = urls.map(|url| send_to_one(client, url, event, bound));
             }}",
        )));
        assert_eq!(senders, ["send_to_one", "harvest"], "{senders:?}");
        assert_eq!(
            faults,
            [],
            "the caller dials before the call, so both are covered"
        );

        let (_, reversed) = audit_send_paths(&fixture(&format!(
            "{delegating}

             async fn harvest(client: &Client) {{
                 let _outcomes = urls.map(|url| send_to_one(client, url, event, bound));
                 add_relays_and_connect(client, urls).await;
             }}",
        )));
        assert_eq!(
            reversed,
            [
                SendPathFault::DelegatedToUndialled {
                    sender: "send_to_one".to_string(),
                    caller: "harvest".to_string(),
                },
                SendPathFault::DialAfterSend("harvest".to_string()),
            ],
            "the delegation is good only while the caller's dial precedes the \
             call",
        );
    }

    /// Fails with the name of the primitive that left a REQ behind, so a red
    /// run names the leak instead of only reporting a non-empty map.
    async fn assert_no_long_lived_subscription(manager: &RelayManager, after: &str) {
        let registered = manager.client.subscriptions().await;
        assert!(
            registered.is_empty(),
            "{after} left a long-lived subscription registered; the socket can \
             never sleep while one exists",
        );
    }

    /// Refuses every REQ that names `0` as an author, so ONE relay can serve
    /// both the ordinary `EOSE` read path and the `CLOSED` one.
    struct RefuseAuthor(PublicKey);

    /// `QueryPolicy` needs a `Debug`; a test failure is a CI log, so the key
    /// stays out of it (Rule 15).
    impl std::fmt::Debug for RefuseAuthor {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_tuple("RefuseAuthor").finish_non_exhaustive()
        }
    }

    #[test]
    fn refuse_author_debug_redacts_the_author() {
        let author = nostr::prelude::Keys::generate().public_key();
        crate::assert_debug_redacted!(RefuseAuthor(author), "RefuseAuthor", &[&author.to_hex()]);
    }

    impl QueryPolicy for RefuseAuthor {
        fn admit_query<'a>(
            &'a self,
            query: &'a mut Filter,
            _addr: &'a std::net::SocketAddr,
        ) -> PolicyFuture<'a, QueryPolicyResult> {
            Box::pin(async move {
                if query
                    .authors
                    .as_ref()
                    .is_some_and(|authors| authors.contains(&self.0))
                {
                    QueryPolicyResult::reject(
                        MachineReadablePrefix::Blocked,
                        "author not served here",
                    )
                } else {
                    QueryPolicyResult::Accept
                }
            })
        }
    }

    /// A REQ Haven forgets to close is a socket that can never sleep: the
    /// idle monitor leaves a socket open while ANY subscription is registered
    /// on it, and this pool does not ping, so such a socket stays open
    /// carrying nothing at all.
    ///
    /// Two assertions, because neither can see the other's leak.
    /// `subscriptions()` reports only LONG-LIVED registrations (it filters the
    /// ones that close themselves out) — caught the instant a fetch returns.
    /// Those are invisible there and are covered by the socket actually
    /// reaching `Sleeping`, which reads the unfiltered map.
    ///
    /// # What is driven, and what is NOT
    ///
    /// Two of `read_one_relays_answer`'s exits run here: the clean `EOSE`, and
    /// the `CLOSED` arm — the interesting one, because it returns while the
    /// pool's own auto-close handler is still waiting for an `EOSE` that will
    /// never come, which is why that arm sends its own `CLOSE`.
    ///
    /// Its remaining exits are NOT covered by this test and are unproven here:
    /// the intake cap (an in-process relay serves a bounded fixture, so it never
    /// overflows) and the outer [`DEFAULT_TIMEOUT`], which would need a relay
    /// that accepts the REQ and then goes silent for ten seconds — a wall-clock
    /// cost with no way to shorten it, since the bound is a production constant
    /// rather than an injected one. Both exits return `drained == false` through
    /// the same tail as the `CLOSED` arm, so what is unproven is the exit
    /// CONDITION, not the cleanup that follows it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn every_fetch_primitive_leaves_no_subscription_registered() {
        let _ = allow_ws_loopback_for_test();
        let refused_author = nostr::prelude::Keys::generate().public_key();
        let server = LocalRelay::builder()
            .query_policy(RefuseAuthor(refused_author))
            .build();
        server.run().await.expect("local relay runs");
        let url = server.url().await.to_string();
        let relays = vec![url.clone()];

        let manager = RelayManager::new();
        let answered = Filter::new().kind(Kind::TextNote).limit(4);
        let refused = Filter::new().author(refused_author).limit(4);

        manager
            .fetch_events(answered.clone(), &relays, None)
            .await
            .expect("the relay answers");
        assert_no_long_lived_subscription(&manager, "fetch_events").await;

        let drained = manager
            .fetch_events_per_relay(answered, &relays)
            .await
            .expect("per-relay probe never fails as a whole");
        assert!(
            drained[0].drained,
            "the relay served this filter, so the page ends at an EOSE: {drained:?}",
        );
        assert_no_long_lived_subscription(&manager, "fetch_events_per_relay (EOSE)").await;

        let closed = manager
            .fetch_events_per_relay(refused, &relays)
            .await
            .expect("per-relay probe never fails as a whole");
        assert!(closed[0].responded, "the socket was up: {closed:?}");
        assert!(
            !closed[0].drained,
            "a relay that CLOSED the REQ never vouched for the page: {closed:?}",
        );
        assert_no_long_lived_subscription(&manager, "fetch_events_per_relay (CLOSED)").await;

        let mut notifications = pool_relay(&manager, &url).await.notifications();
        assert_eq!(
            next_relay_status(&mut notifications, wait_budget(180)).await,
            Some(PoolRelayStatus::Sleeping),
            "a socket the fetches left a REQ on can never sleep, and this pool \
             sends no keepalive — it would stay open forever carrying nothing",
        );
    }

    /// Counts every event a relay was asked to store and refuses each one with
    /// `reason`, so "how many times was this relay asked" is observable from
    /// the test rather than inferred from timing.
    #[derive(Debug)]
    struct RefuseAndCount {
        reason: String,
        seen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl WritePolicy for RefuseAndCount {
        fn admit_event<'a>(
            &'a self,
            _event: &'a Event,
            _addr: &'a std::net::SocketAddr,
        ) -> PolicyFuture<'a, WritePolicyResult> {
            Box::pin(async move {
                self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                WritePolicyResult::reject(MachineReadablePrefix::Blocked, self.reason.clone())
            })
        }
    }

    /// A relay that refuses every event with `reason`, plus the counter of how
    /// many events it was offered.
    async fn refusing_relay(
        reason: &str,
    ) -> (
        LocalRelay,
        String,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server = LocalRelay::builder()
            .write_policy(RefuseAndCount {
                reason: reason.to_string(),
                seen: std::sync::Arc::clone(&seen),
            })
            .build();
        server.run().await.expect("local relay runs");
        let url = server.url().await.to_string();
        (server, url, seen)
    }

    use crate::test_log::capture_log_lines;

    // ---- the profile offer and the per-relay read bound ----------------------

    /// A relay that was free a moment ago and now refuses every connection.
    async fn dead_relay_for_offer() -> String {
        format!("ws://127.0.0.1:{}", ephemeral_port().await)
    }

    /// The live relay's admission signal: the id of each event it is offered,
    /// so a test can wait for the offer to ARRIVE rather than for time to pass.
    /// It fires as the relay judges the event, before the relay records it, so
    /// a test reads the id it carries rather than racing `published()`.
    fn admissions_of(relay: &ScriptedRelay) -> tokio::sync::mpsc::UnboundedReceiver<EventId> {
        let (admitted, admissions) = tokio::sync::mpsc::unbounded_channel::<EventId>();
        relay.on_publish(move |event| {
            let _ = admitted.send(event.id);
            Verdict::Keep
        });
        admissions
    }

    /// The old shape connected EVERY relay before it sent to any, so one relay
    /// whose handshake never ends held back the whole offer. With the connect
    /// bound at an hour, that shape cannot deliver to the live relay inside the
    /// 60 s wait; one that sends each relay the moment its own connect succeeds
    /// delivers at once. The wait is a bound the outcome does not depend on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_profile_offer_reaches_a_live_relay_while_another_relays_handshake_hangs() {
        let _ = allow_ws_loopback_for_test();
        let live = ScriptedRelay::start();
        let mut admissions = admissions_of(&live);
        let urls =
            RelayManager::validate_relay_urls(&[live.url().to_string(), hung_relay_url().await])
                .expect("ws:// loopback urls validate with the opt-in installed");
        let manager = RelayManager::new();
        let event = throwaway_note("offered past a hung handshake");

        let offering = RelayManager::offer_harvest(
            &manager.client,
            &urls,
            &event,
            Duration::from_hours(1),
            PROFILE_PUBLISH_ACK_TIMEOUT,
        );
        tokio::pin!(offering);
        let delivered = tokio::time::timeout(Duration::from_mins(1), async {
            tokio::select! {
                _ = &mut offering => None,
                got = admissions.recv() => got,
            }
        })
        .await;

        assert_eq!(
            delivered.ok().flatten(),
            Some(event.id),
            "the live relay was not offered the event while the other relay's handshake hung"
        );
        assert_eq!(live.offers(), 1);
    }

    /// A front door to a relay that turns every connection away until it is
    /// opened: a relay that cannot be connected and comes up later, on one
    /// port the test holds throughout.
    struct ShutDoor {
        url: String,
        open: Arc<std::sync::atomic::AtomicBool>,
    }

    impl ShutDoor {
        async fn in_front_of(relay: &ScriptedRelay) -> Self {
            let _ = allow_ws_loopback_for_test();
            let target = relay.url().trim_start_matches("ws://").to_string();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind the front door");
            let url = format!("ws://{}", listener.local_addr().expect("local addr"));
            let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let admitting = Arc::clone(&open);
            tokio::spawn(async move {
                while let Ok((inbound, _)) = listener.accept().await {
                    // Turned away: the socket closes under the handshake.
                    if admitting.load(std::sync::atomic::Ordering::SeqCst) {
                        tokio::spawn(CuttableDoor::splice(inbound, target.clone()));
                    }
                }
            });
            Self { url, open }
        }

        fn open(&self) {
            self.open.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Proves on the wire that a send which could not connect `door`'s relay
    /// handed its relay object nothing: the door opens, that same object is
    /// dialled and sent one event, and the relay holds that event alone.
    /// Frames leave a relay object in the order it was handed them, so an
    /// earlier one would have been written first.
    async fn assert_nothing_was_handed_to_the_relay_behind(
        door: &ShutDoor,
        late: &ScriptedRelay,
        manager: &RelayManager,
    ) {
        let undialled = pool_relay(manager, &door.url).await;
        door.open();
        undialled
            .try_connect()
            .timeout(CONNECTION_TIMEOUT)
            .await
            .expect("the relay is up now, and nothing ended the object whose dial failed");
        let first = throwaway_note("the first event this relay object is handed");
        undialled
            .send_event(&first)
            .ok_timeout(wait_budget(30))
            .await
            .expect("the relay acknowledges it");
        assert_eq!(late.offers(), 1, "the relay was sent an earlier event");
        assert_eq!(late.published(), [first]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_profile_offer_never_sends_to_a_relay_it_could_not_connect() {
        let live = ScriptedRelay::start();
        let late = ScriptedRelay::start();
        let door = ShutDoor::in_front_of(&late).await;
        let relays = vec![live.url().to_string(), door.url.clone()];
        let expected = RelayManager::validate_relay_urls(&relays).expect("valid urls");
        let event = throwaway_note("never sent to a relay that was down");
        let manager = RelayManager::new();

        let result = manager
            .offer_profile_event(&event, &relays)
            .await
            .expect("an offer is always a harvest");

        assert_eq!(result.event_id, event.id);
        assert_eq!(result.accepted_by, vec![expected[0].to_string()]);
        // Not connected means not sent, which is silence and no refusal.
        assert_eq!(result.failed, vec![expected[1].to_string()]);
        assert!(result.rejected_by.is_empty(), "{result:?}");
        assert_nothing_was_handed_to_the_relay_behind(&door, &late, &manager).await;
    }

    /// The same for the profile ladder's attempt, which dials every relay
    /// and then sends to each whatever its dial came to.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_profile_publish_attempt_never_sends_to_a_relay_it_could_not_connect() {
        let late = ScriptedRelay::start();
        let door = ShutDoor::in_front_of(&late).await;
        let urls = RelayManager::validate_relay_urls(std::slice::from_ref(&door.url))
            .expect("a loopback url");
        let manager = RelayManager::new();

        let attempt = RelayManager::try_publish_once_harvesting(
            &manager.client,
            &urls,
            &throwaway_note("never sent to a relay that was down"),
            wait_budget(30),
        )
        .await;

        assert_eq!(attempt.failed, vec![urls[0].to_string()]);
        assert!(attempt.accepted_by.is_empty() && attempt.rejected_by.is_empty());
        assert_nothing_was_handed_to_the_relay_behind(&door, &late, &manager).await;
    }

    /// And for the own-event offer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_own_event_offer_never_sends_to_a_relay_it_could_not_connect() {
        let late = ScriptedRelay::start();
        let door = ShutDoor::in_front_of(&late).await;
        let manager = RelayManager::new();

        let offered = manager
            .offer_event_to(
                &throwaway_note("never sent to a relay that was down"),
                &door.url,
                wait_budget(30),
            )
            .await
            .expect("a loopback relay may be dialled");

        assert_eq!(offered, SendAck::Unanswered);
        assert_nothing_was_handed_to_the_relay_behind(&door, &late, &manager).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_profile_offer_is_one_attempt_and_reports_every_relay() {
        let keeping = ScriptedRelay::start();
        let refusing = ScriptedRelay::start();
        refusing.on_publish(|_| Verdict::Refuse("blocked: not here".to_string()));
        let relays = vec![
            keeping.url().to_string(),
            refusing.url().to_string(),
            dead_relay_for_offer().await,
        ];
        let expected = RelayManager::validate_relay_urls(&relays).expect("valid urls");

        let result = RelayManager::new()
            .offer_profile_event(&throwaway_note("one attempt"), &relays)
            .await
            .expect("an offer is always a harvest");

        assert_eq!(result.accepted_by, vec![expected[0].to_string()]);
        assert_eq!(result.rejected_by.len(), 1, "{result:?}");
        assert_eq!(result.rejected_by[0].0, expected[1].to_string());
        assert_eq!(result.failed, vec![expected[2].to_string()]);
        assert_eq!((keeping.offers(), refusing.offers()), (1, 1));

        // Even when nobody accepts, the offer is a harvest and not an error,
        // and a refusal is not asked again in the call: the persisted ladder
        // owns every retry.
        let alone = ScriptedRelay::start();
        alone.on_publish(|_| Verdict::Refuse("blocked: not here".to_string()));
        let refused = RelayManager::new()
            .offer_profile_event(&throwaway_note("refused once"), &[alone.url().to_string()])
            .await
            .expect("a refusal is a bucket");
        assert!(refused.accepted_by.is_empty() && refused.rejected_by.len() == 1);
        assert_eq!(alone.offers(), 1, "an offer is not retried within the call");
    }

    /// Every bucket of the harvest is non-empty, so a line that printed any of
    /// them instead of counting them leaks here: one relay refuses with prose
    /// that quotes a URL, one accepts, and nothing listens on the third port.
    #[tokio::test]
    async fn a_profile_offer_logs_counts_only() {
        let _ = allow_ws_loopback_for_test();
        let (_refuser, refused_url, _seen) =
            refusing_relay("blocked because wss://leak.example said so").await;
        let accepting = LocalRelay::new();
        accepting.run().await.expect("local relay runs");
        let relays = vec![
            refused_url,
            accepting.url().await.to_string(),
            format!("ws://127.0.0.1:{}", ephemeral_port().await),
        ];
        let event = throwaway_note("who is listening");

        let manager = RelayManager::new();
        let lines = capture_log_lines(async {
            let result = manager
                .offer_profile_event(&event, &relays)
                .await
                .expect("an offer is always a harvest");
            assert!(result.is_success(), "one relay accepted: {result:?}");
        })
        .await;

        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("[RelayManager] offer_profile_event:")),
            "the offer path has to have spoken for its silence to mean anything: {lines:?}",
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("[RelayManager] publish harvest:")),
            "the harvest summary is the line most likely to grow a url: {lines:?}",
        );
        let event_id = event.id.to_hex();
        for line in &lines {
            for needle in [
                "ws://",
                "wss://",
                "127.0.0.1",
                "leak.example",
                event_id.as_str(),
            ] {
                assert!(
                    !line.contains(needle),
                    "a profile offer named `{needle}` in its log: {line}"
                );
            }
            assert!(
                !line.contains(&event_id[..8]),
                "a profile offer logged an event id prefix: {line}"
            );
        }
    }

    /// A relay holding its answer can never end it, so the only thing that can
    /// stop the read is its own bound. With the bound at zero that is
    /// immediate, and nothing about the outcome depends on time passing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_per_relay_read_ends_at_its_own_req_bound() {
        let (_never_opened, held) = tokio::sync::watch::channel(false);
        let holding = ScriptedRelay::start();
        holding.answer(
            |_| true,
            vec![crate::relay::scripted_relay::Frame::Hold(held)],
        );
        let answering = ScriptedRelay::start();
        let filter = Filter::new().kind(Kind::TextNote);
        let manager = RelayManager::new();

        let cut = manager
            .fetch_events_per_relay_within(
                filter.clone(),
                &[holding.url().to_string()],
                Duration::ZERO,
            )
            .await
            .expect("a read never fails as a whole");
        assert_eq!(cut.len(), 1);
        assert!(cut[0].responded, "the relay was reached");
        assert!(!cut[0].drained, "a held answer was reported as ended");

        // Anti-vacuity: with room to finish, the same call reports a relay
        // that ends its answer as drained, so the false above is the bound.
        let finished = manager
            .fetch_events_per_relay_within(
                filter,
                &[answering.url().to_string()],
                Duration::from_mins(1),
            )
            .await
            .expect("a read never fails as a whole");
        assert!(finished[0].responded && finished[0].drained);
    }

    /// Five relays each hold their `REQ` behind a gate, with the read's bound
    /// at an hour so nothing can end it early: all five must be asked before
    /// any is released. A read that kept fewer in flight could only reach the
    /// last ones by waiting out the bound.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn fetch_events_per_relay_within_asks_every_relay_at_once() {
        let (open, gate) = tokio::sync::watch::channel(false);
        let (asked_tx, mut asked_rx) = tokio::sync::mpsc::unbounded_channel::<usize>();
        let relays: Vec<ScriptedRelay> = (0..5)
            .map(|i| {
                let relay = ScriptedRelay::start();
                let asked_tx = asked_tx.clone();
                relay.answer(
                    move |_| {
                        let _ = asked_tx.send(i);
                        true
                    },
                    vec![
                        crate::relay::scripted_relay::Frame::Hold(gate.clone()),
                        crate::relay::scripted_relay::Frame::Eose,
                    ],
                );
                relay
            })
            .collect();
        let urls: Vec<String> = relays.iter().map(|r| r.url().to_string()).collect();

        let manager = RelayManager::new();
        let fetching = manager.fetch_events_per_relay_within(
            Filter::new().kind(Kind::TextNote),
            &urls,
            Duration::from_hours(1),
        );
        tokio::pin!(fetching);
        let mut asked = HashSet::new();
        let all_asked = tokio::time::timeout(Duration::from_mins(1), async {
            while asked.len() < urls.len() {
                tokio::select! {
                    _ = &mut fetching => return false,
                    got = asked_rx.recv() => match got {
                        Some(i) => { asked.insert(i); }
                        None => return false,
                    },
                }
            }
            true
        })
        .await;
        assert!(
            matches!(all_asked, Ok(true)),
            "only {} of 5 relays were asked while the others were held",
            asked.len(),
        );

        open.send(true).expect("release the relays");
        let outcomes = tokio::time::timeout(Duration::from_mins(1), fetching)
            .await
            .expect("released relays end their answers")
            .expect("a read never fails as a whole");
        assert_eq!(outcomes.len(), urls.len());
        assert!(outcomes.iter().all(|o| o.responded && o.drained));
    }

    /// A relay that gates gift-wrap reads behind NIP-42 (strfry's default
    /// `restrictedReadKinds`) ends the REQ refused, never served: the
    /// Invitations page must not paint it "up to date". Every other `CLOSED`
    /// is a read that did not finish, and only `EOSE` serves one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_closed_refusing_the_read_ends_a_page_refused_and_never_served() {
        use crate::relay::scripted_relay::Frame;
        use crate::relay::InboxRead;

        let wrap = |closed: Option<&str>| {
            closed.map_or_else(
                || vec![Frame::Eose],
                |text| vec![Frame::Closed(text.to_owned())],
            )
        };
        let cases = [
            (
                Some("auth-required: requested filter requires authentication"),
                InboxRead::Refused,
            ),
            (Some("restricted: not your inbox"), InboxRead::Refused),
            // relay.damus.io's own words, strfry's `ERROR: ` and all.
            (
                Some("ERROR: auth-required: requested filter requires authentication"),
                InboxRead::Refused,
            ),
            (Some("rate-limited: slow down"), InboxRead::Incomplete),
            (Some("error: shutting down"), InboxRead::Incomplete),
            (Some(""), InboxRead::Incomplete),
            (None, InboxRead::Served),
        ];
        let manager = RelayManager::new();
        for (closed, expected) in cases {
            let relay = ScriptedRelay::start();
            relay.answer(|_| true, wrap(closed));
            let outcomes = manager
                .fetch_events_per_relay(
                    Filter::new()
                        .kind(Kind::GiftWrap)
                        .pubkey(nostr::prelude::Keys::generate().public_key()),
                    &[relay.url().to_string()],
                )
                .await
                .expect("a read never fails as a whole");
            let outcome = &outcomes[0];
            assert_eq!(outcome.inbox_read(), expected, "{closed:?}");
            assert!(outcome.responded, "{closed:?}");
            assert!(
                !(outcome.refused && outcome.drained),
                "a refused read is never a whole page: {closed:?}"
            );
        }
    }

    #[test]
    fn the_own_read_bound_is_the_relay_layers_connect_bound_plus_one_author_fetch() {
        assert_eq!(
            crate::profile::config::PROFILE_OWN_READ_BOUND,
            CONNECTION_TIMEOUT + crate::profile::PROFILE_AUTHOR_FETCH_TIMEOUT,
            "the soak oracle's bound for an own-profile read drifted from the dial it waits on"
        );
    }

    // ---- the own-event offer --------------------------------------------------

    /// A case of the offer test: what it is, the relay's verdict, the answer.
    type OfferCase = (&'static str, fn() -> Verdict, SendAck);

    /// Each relay's own answer, and only an `OK false` is a refusal: a relay
    /// that hung up, went silent or could not be reached never answered.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offer_event_to_reports_only_an_ok_false_as_a_refusal() {
        let _ = allow_ws_loopback_for_test();
        let manager = RelayManager::new();
        let offered = |verdict: fn() -> Verdict| {
            let manager = &manager;
            async move {
                let relay = ScriptedRelay::start();
                relay.on_publish(move |_| verdict());
                let sent = manager
                    .offer_event_to(
                        &throwaway_note("own"),
                        relay.url(),
                        Duration::from_millis(300),
                    )
                    .await
                    .expect("the relay may be dialled");
                (sent, relay.offers())
            }
        };
        let cases: [OfferCase; 7] = [
            ("OK true", || Verdict::Keep, SendAck::Accepted),
            (
                "OK true, duplicate",
                || Verdict::KeepSaying("duplicate: already have it".to_string()),
                SendAck::Accepted,
            ),
            (
                "OK false",
                || Verdict::Refuse("blocked: not here".to_string()),
                SendAck::Refused { clock: None },
            ),
            (
                "OK false naming the timestamp",
                || {
                    Verdict::Refuse(
                        "invalid: event creation date is too far off from the current time"
                            .to_string(),
                    )
                },
                SendAck::Refused {
                    clock: Some(clock_skew::DeviceClockComplaint::Unspecified),
                },
            ),
            (
                "OK false naming the timestamp under another prefix",
                || {
                    Verdict::Refuse(
                        "rate-limited: event creation date is too far off from the current time"
                            .to_string(),
                    )
                },
                SendAck::Refused { clock: None },
            ),
            ("a hang-up", || Verdict::HangUp, SendAck::Unanswered),
            ("silence", || Verdict::KeepSilently, SendAck::Unanswered),
        ];
        for (case, verdict, expected) in cases {
            assert_eq!(
                offered(verdict).await,
                (expected, 1),
                "{case}: one offer, this answer"
            );
        }
        assert_eq!(
            manager
                .offer_event_to(
                    &throwaway_note("own"),
                    &dead_relay_for_offer().await,
                    OFFER_ACK_TIMEOUT
                )
                .await
                .expect("the relay may be dialled"),
            SendAck::Unanswered,
            "a relay that refused the connection never answered the event",
        );
        assert!(
            matches!(
                manager
                    .offer_event_to(
                        &throwaway_note("own"),
                        "ws://insecure.relay.example.com",
                        OFFER_ACK_TIMEOUT
                    )
                    .await,
                Err(RelayError::InvalidUrl(_))
            ),
            "a relay that may not be dialled is refused before anything is sent",
        );
    }

    /// The profile plane's per-relay send under the same rule: only an `OK`
    /// is an answer, and only an `OK false` a refusal, carrying the relay's
    /// reason for the clock classifier. A relay that hangs up on the event
    /// or keeps it in silence never answered.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_profile_planes_send_reports_only_an_ok_false_as_a_refusal() {
        let manager = RelayManager::new();
        // A relay that answers gets a budget no transition exhausts; a silent
        // one never answers, so its short bound only decides when that is read.
        let sent = |verdict: fn() -> Verdict, bound: Duration| {
            let manager = &manager;
            async move {
                let relay = ScriptedRelay::start();
                relay.on_publish(move |_| verdict());
                let url = RelayUrl::parse(relay.url()).expect("loopback url");
                assert!(RelayManager::connect_one(&manager.client, &url, CONNECTION_TIMEOUT).await);
                let (_, outcome) =
                    send_to_one(&manager.client, &url, &throwaway_note("a profile"), bound).await;
                assert_eq!(relay.offers(), 1);
                outcome
            }
        };
        let silent = Duration::from_millis(300);
        assert!(matches!(
            sent(|| Verdict::Keep, wait_budget(30)).await,
            AckOutcome::Accepted
        ));
        assert!(matches!(
            sent(|| Verdict::Refuse("blocked: not here".to_string()), wait_budget(30)).await,
            AckOutcome::Refused(reason) if reason == "blocked: not here"
        ));
        assert!(matches!(
            sent(|| Verdict::HangUp, wait_budget(30)).await,
            AckOutcome::Unanswered
        ));
        assert!(matches!(
            sent(|| Verdict::KeepSilently, silent).await,
            AckOutcome::Unanswered
        ));
    }

    /// The relay's own words never reach a log: neither the relay nor what it
    /// said is named, whatever it said (Rule 15).
    #[tokio::test(flavor = "current_thread")]
    async fn an_own_event_offer_logs_neither_the_relay_nor_its_refusal() {
        use nostr::nips::nip19::ToBech32 as _;
        let _ = allow_ws_loopback_for_test();
        let relay = ScriptedRelay::start();
        let npub = nostr::prelude::Keys::generate()
            .public_key()
            .to_bech32()
            .expect("an npub");
        let refusal = format!("blocked: {npub} is banned here");
        let said = refusal.clone();
        relay.on_publish(move |_| Verdict::Refuse(said.clone()));
        let port = relay.url().rsplit(':').next().expect("a port").to_owned();
        let manager = RelayManager::new();
        let lines = capture_log_lines(async {
            let sent = manager
                .offer_event_to(&throwaway_note("own"), relay.url(), OFFER_ACK_TIMEOUT)
                .await;
            assert_eq!(sent.ok(), Some(SendAck::Refused { clock: None }));
        })
        .await;
        assert!(
            !lines.is_empty(),
            "nothing was captured, so this proves nothing"
        );
        for line in &lines {
            assert!(
                !line.contains(&npub)
                    && !line.contains(&format!("127.0.0.1:{port}"))
                    && !line.contains("banned"),
                "an offer named the relay or what it said: {line}",
            );
        }
    }
}
