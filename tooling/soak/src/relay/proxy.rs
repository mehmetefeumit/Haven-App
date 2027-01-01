//! The endpoint the devices actually dial, and the only place a fault can
//! change what a client sees.
//!
//! Every plane puts this in front of its relay, always — not only while a fault
//! is armed. Two things follow from that, and both are the point:
//!
//! * The ledger is a record of the **client-facing** stream. A plane that
//!   answered "was this acked?" from the relay's side would let the rig confirm
//!   a commit whose acknowledgement never left the building (Rule 13).
//! * `Down` closes the endpoint the client dials, so a down plane refuses
//!   connections rather than accepting them and failing behind the curtain,
//!   and holds its port, so `Up` serves on the SAME port — a schedule that
//!   moved the URL would be testing the rig's bookkeeping, not the subject's
//!   reconnect.
//!
//! The shape is promoted from `haven-core/tests/catchup_sweep_e2e.rs`'s
//! `TamperedRelay`; this copy is authoritative for the rig, and the test copy
//! stays where it is.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Instant;

use nostr::prelude::{ClientMessage, Event, EventId, Filter, Kind, RelayMessage, SubscriptionId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::nemesis::types::{ClosedPrefix, DropClass, RigCount};
use crate::relay::forge::{take_frame, take_http_head, text_frame, Frame};
use crate::relay::ledger::{next_connection, EndpointId, Ledger, NegFrame};
use crate::relay::policies::{closed_message, oversize_message};
use crate::rig::{DeviceTag, RigError, Step};

/// The accept backlog of an endpoint: the one `TcpListener::bind` gives.
const BACKLOG: u32 = 1024;
/// How much room each read asks for. One page holds any NIP-01 frame the rig
/// sees whole, and a bigger frame simply takes two reads.
const READ_CHUNK: usize = 4096;
/// Forged frames in flight from the client-facing pump to the writer.
const FORGED_DEPTH: usize = 16;
/// Injected frames a connection may fall behind by before it drops the oldest.
const INJECT_DEPTH: usize = 16;
/// The subscription a cross-subscription `EOSE` names. Harness-authored: one
/// pooled connection carries every REQ, so an `EOSE` for a subscription this
/// client never opened is an ordinary sight on a real relay.
const FOREIGN_SUBSCRIPTION: &str = "a-subscription-this-client-never-opened";

/// One `EVENT` frame held back from a page, with the event it carries and its
/// class — read when it is held, because the frame is not re-parsed when a
/// later `EOSE` releases it.
type HeldEvent = (Vec<u8>, EventId, Option<DropClass>);

/// Pages held back under [`FaultState::reverse_pages`] or
/// [`FaultState::clamp_limit`], PER SUBSCRIPTION.
///
/// Per subscription and never per connection: one pooled socket carries every
/// REQ a device makes, so a connection-wide hold releases one subscription's
/// page at another's `EOSE` — and then delivers the rest of it in the order the
/// relay stored it, which is the opposite of the fault. A scenario asserting a
/// reversed page would pass or fail on which subscription's `EOSE` happened to
/// land first.
type HeldPages = HashMap<SubscriptionId, Vec<HeldEvent>>;

/// Holds one event of `subscription`'s page back.
fn hold(held: &mut HeldPages, subscription: SubscriptionId, event: HeldEvent) {
    held.entry(subscription).or_default().push(event);
}

/// Takes the page `subscription`'s `EOSE` releases, leaving every other
/// subscription's alone: cut to the newest `clamp_limit` events, then — under
/// `reverse_pages` — in the reverse of the order the relay served it.
///
/// The relay serves newest first, so the newest `n` are the first `n` it
/// served, which is exactly the page a relay clamping `limit` to `n` would
/// have served (nostr-sdk's `LocalRelay` clamps the filter, then the store
/// answers it). Shaped by the state at the `EOSE`,
/// so a heal that lands mid-page releases the page as the relay served it.
fn release(
    held: &mut HeldPages,
    subscription: &SubscriptionId,
    faults: FaultState,
) -> Vec<HeldEvent> {
    let mut page = held.remove(subscription).unwrap_or_default();
    if let Some(n) = faults.clamp_limit {
        page.truncate(n);
    }
    if faults.reverse_pages {
        page.reverse();
    }
    page
}

/// Where [`RefusedPage::arming`] comes from: a fresh value per arming, so a
/// connection counts its `REQ`s from the arming it sees and never from its
/// own first `REQ`.
static ARMINGS: AtomicU64 = AtomicU64::new(1);

/// A [`FaultState::refuse_page`] armed now, refusing the `nth` `REQ`.
pub fn arm_refuse_page(nth: RigCount) -> RefusedPage {
    RefusedPage {
        nth: nth.get(),
        arming: ARMINGS.fetch_add(1, Ordering::Relaxed),
    }
}

/// Which `REQ` a connection refuses, and which arming that count belongs to.
#[derive(Clone, Copy)]
pub struct RefusedPage {
    nth: usize,
    arming: u64,
}

/// The `REQ`s one connection has made under the current arming.
///
/// Per connection because a relay's page is per connection, and per ARMING
/// because the fault is armed mid-run: counted from the connection's own first
/// `REQ`, a pooled socket that had already made `nth` would never be refused.
#[derive(Default)]
struct ReqCount {
    arming: u64,
    seen: usize,
}

impl ReqCount {
    /// Counts one `REQ`; whether it is the one `armed` refuses.
    const fn refuses(&mut self, armed: Option<RefusedPage>) -> bool {
        let Some(armed) = armed else {
            return false;
        };
        if armed.arming != self.arming {
            self.arming = armed.arming;
            self.seen = 0;
        }
        self.seen += 1;
        self.seen == armed.nth
    }
}

/// What is currently wrong with a plane's client-facing stream.
///
/// `Copy`, and read once per frame: a fault must be able to change mid-run
/// without restarting the relay, and holding a lock across a write would make
/// one slow client stall another.
#[derive(Clone, Copy, Default)]
// The proxy faults are independent by construction — a schedule may arm any
// subset at once — so folding them into a state machine would assert an
// ordering the nemesis does not have.
#[allow(clippy::struct_excessive_bools)]
pub struct FaultState {
    pub swallow_ok: bool,
    pub double_events: bool,
    pub reverse_pages: bool,
    pub cross_eose: bool,
    pub closed: Option<ClosedPrefix>,
    /// The largest `EVENT` this plane forwards, when one is capped.
    pub max_event_bytes: Option<usize>,
    /// The classes of `EVENT` frame this endpoint withholds. Each
    /// `DropClass` fault adds one and only a heal lifts them: replacing one
    /// class with another would let a frame of the first, still queued behind
    /// a slow socket, cross after its partition was declared.
    pub drop_classes: DropClasses,
    /// The most events a stored-event page carries, when pages are clamped.
    pub clamp_limit: Option<usize>,
    /// The `REQ` each connection has refused, when one is.
    pub refuse_page: Option<RefusedPage>,
    /// Whether the next connection this endpoint accepts is dropped.
    pub cold_first_connect: bool,
    /// Whether every connection this endpoint accepts is held unanswered.
    pub unanswering: bool,
    /// Whether every `EOSE` the relay sends is kept from the client.
    pub withhold_eose: bool,
    /// Whether every `NEG-OPEN` is answered as a relay without NIP-77 answers
    /// it, and never passed on.
    pub refuse_negentropy: bool,
    /// Whether kind-1059 reads are refused to a client that has not
    /// authenticated, and gift wraps withheld from every other answer.
    pub gate_reads: bool,
}

impl FaultState {
    /// Whether an `EVENT` frame of `class` is withheld by this state.
    fn drops(self, class: Option<DropClass>) -> bool {
        class.is_some_and(|class| {
            self.drop_classes.contains(class) || (self.gate_reads && class == DropClass::GiftWrap)
        })
    }
}

/// A set of [`DropClass`]es.
#[derive(Clone, Copy, Default)]
pub struct DropClasses(u8);

impl DropClasses {
    /// Adds `class`.
    pub const fn add(&mut self, class: DropClass) {
        self.0 |= 1 << class.code();
    }

    const fn contains(self, class: DropClass) -> bool {
        self.0 & (1 << class.code()) != 0
    }
}

/// strfry's refusal of a read only an authenticated client may make, with the
/// `ERROR: ` its `sendClosedError` puts before every `CLOSED` reason.
pub const GATED_READ: &str = "auth-required: requested filter requires authentication";

/// strfry's `isFilterFullyRestricted` for a gate on kind 1059: the filter
/// names kinds, every one of them 1059.
fn gift_wraps_only(filter: &Filter) -> bool {
    filter
        .kinds
        .as_ref()
        .is_some_and(|kinds| kinds.iter().all(|kind| *kind == Kind::GiftWrap))
}

/// What a gate on kind 1059 answers in place of the relay, after its `AUTH`
/// challenge: strfry refuses a `REQ` whose every filter names only gift
/// wraps, a `COUNT` naming them and a `NEG-OPEN` naming only them. `None` for
/// a frame it hands on.
fn gated_refusal(message: &ClientMessage<'_>) -> Option<RelayMessage<'static>> {
    // strfry's `sendClosedError` puts `ERROR: ` before every `CLOSED` reason.
    let closed = |id: &SubscriptionId| RelayMessage::Closed {
        subscription_id: Cow::Owned(id.clone()),
        message: Cow::Owned(format!("ERROR: {GATED_READ}")),
    };
    match message {
        ClientMessage::Req {
            subscription_id,
            filters,
        } if !filters.is_empty() && filters.iter().all(|filter| gift_wraps_only(filter)) => {
            Some(closed(subscription_id))
        }
        ClientMessage::Count {
            subscription_id,
            filter,
        } if filter
            .kinds
            .as_ref()
            .is_some_and(|kinds| kinds.contains(&Kind::GiftWrap)) =>
        {
            Some(closed(subscription_id))
        }
        ClientMessage::NegOpen {
            subscription_id,
            filter,
            ..
        } if gift_wraps_only(filter) => Some(RelayMessage::NegErr {
            subscription_id: Cow::Owned(subscription_id.clone().into_owned()),
            message: Cow::Borrowed(GATED_READ),
        }),
        _ => None,
    }
}

/// The gate's answer to a read it refuses, in place of the relay, which never
/// sees it: an `AUTH` challenge, then the refusal, counted as the gate firing.
/// `None` for a frame the gate hands on, and under no gate.
async fn refuse_gated(
    message: &ClientMessage<'_>,
    faults: FaultState,
    device: Option<DeviceTag>,
    ledger: &Ledger,
    forged: &mpsc::Sender<String>,
) -> Option<bool> {
    let refusal = faults
        .gate_reads
        .then(|| gated_refusal(message))
        .flatten()?;
    if let ClientMessage::Req {
        subscription_id,
        filters,
    } = message
    {
        let filters = filters
            .iter()
            .map(|filter| filter.as_ref().clone())
            .collect();
        ledger.note_req(subscription_id.as_ref().clone(), filters);
    }
    ledger.note_gated_refusal(device);
    let challenge = RelayMessage::Auth {
        challenge: Cow::Borrowed("challenge-soak"),
    };
    Some(
        forged.send(challenge.as_json()).await.is_ok()
            && forged.send(refusal.as_json()).await.is_ok(),
    )
}

/// What a plane under [`crate::nemesis::Fault::RefusesNegentropy`] answers a
/// `NEG-OPEN` with: strfry's text with NIP-77 off.
pub const NEG_REFUSAL: &str = "ERROR: bad msg: unknown cmd";

/// The listening half of a plane: one endpoint, canonical or a device's own.
pub struct Proxy {
    url: String,
    addr: SocketAddr,
    target: String,
    /// Whose endpoint this is. The canonical one is what circles, key packages
    /// and catch-up dial; the ledger records every delivery under its device,
    /// which is the dimension a partition arm reads back, and every client
    /// frame under the endpoint itself (O7).
    endpoint: EndpointId,
    state: Arc<RwLock<FaultState>>,
    ledger: Ledger,
    /// Bumped to cancel every live connection. Held behind an `Arc` so the
    /// accept loop can mint a receiver PER CONNECTION: a receiver cloned before
    /// a bump would see that bump and kill a connection accepted after it.
    generation: Arc<watch::Sender<u64>>,
    inject: broadcast::Sender<String>,
    accept: Option<JoinHandle<()>>,
    /// The port, bound and not listening, while the endpoint is down.
    held: Option<TcpSocket>,
}

/// A socket bound to `addr` and not listening.
///
/// A dial to it is refused exactly as a dial to a closed port is. Without
/// `SO_REUSEADDR` no other socket can bind the port while it is not listening:
/// two sockets that both set it may share a port neither listens on, and
/// tokio's and std's listeners set it. With `SO_REUSEPORT` it can be bound
/// beside the endpoint's own listener, so the port is never free between the
/// two.
fn reserve(addr: SocketAddr) -> std::io::Result<TcpSocket> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(false)?;
    socket.set_reuseport(true)?;
    socket.bind(addr)?;
    Ok(socket)
}

impl Proxy {
    /// Binds a loopback endpoint in front of `relay_url` and starts accepting.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ApplyFault`] if the endpoint cannot be
    /// bound — a plane with no address is not a plane.
    pub fn start(relay_url: &str, ledger: Ledger, endpoint: EndpointId) -> Result<Self, RigError> {
        let listener = reserve((Ipv4Addr::LOCALHOST, 0).into())
            .and_then(|socket| socket.listen(BACKLOG))
            .map_err(|_| RigError::Core(Step::ApplyFault))?;
        let addr = listener
            .local_addr()
            .map_err(|_| RigError::Core(Step::ApplyFault))?;
        let (generation, _) = watch::channel(0);
        let (inject, _) = broadcast::channel(INJECT_DEPTH);
        let mut proxy = Self {
            url: format!("ws://{addr}"),
            addr,
            target: relay_url
                .trim_start_matches("ws://")
                .trim_end_matches('/')
                .to_string(),
            endpoint,
            state: Arc::new(RwLock::new(FaultState::default())),
            ledger,
            generation: Arc::new(generation),
            inject,
            accept: None,
            held: None,
        };
        proxy.serve_on(listener);
        Ok(proxy)
    }

    /// The `ws://` address devices dial.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Whether the endpoint is accepting connections.
    pub const fn is_up(&self) -> bool {
        self.accept.is_some()
    }

    /// Changes what is wrong with the stream, effective on the next frame.
    pub fn edit<T>(&self, change: impl FnOnce(&mut FaultState) -> T) -> T {
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        change(&mut state)
    }

    /// Drops every live connection, the listener left accepting.
    pub fn cut_connections(&self) {
        self.generation.send_modify(|generation| *generation += 1);
    }

    /// Undoes every fault, the endpoint included. Held sockets go after the
    /// state clears, so the client's next dial is served.
    ///
    /// # Errors
    ///
    /// As [`Self::bring_up`].
    pub fn heal(&mut self) -> Result<(), RigError> {
        if self.edit(|state| std::mem::take(state).unanswering) {
            self.cut_connections();
        }
        self.bring_up()
    }

    /// Closes the endpoint and drops every live connection, keeping the port.
    ///
    /// The port is reserved before the listener goes, so it is never free: in
    /// a process full of other listeners and outbound dials, a released port
    /// is anybody's, and `Up` would have nowhere to come back to. Awaits the
    /// accept task so the listener is closed before returning: one still open
    /// at `Up` would share the port with the listener `Up` makes.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ApplyFault`] if the port cannot be
    /// reserved; the endpoint is then left up.
    pub async fn take_down(&mut self) -> Result<(), RigError> {
        if self.is_up() {
            self.held = Some(reserve(self.addr).map_err(|_| RigError::Core(Step::ApplyFault))?);
        }
        if let Some(accept) = self.accept.take() {
            accept.abort();
            let _ = accept.await;
        }
        self.generation.send_modify(|generation| *generation += 1);
        Ok(())
    }

    /// Serves on the port the endpoint held while it was down.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ApplyFault`] if the held port cannot
    /// listen: a plane that healed onto a different address would prove
    /// nothing about a client's reconnect.
    pub fn bring_up(&mut self) -> Result<(), RigError> {
        if self.is_up() {
            return Ok(());
        }
        let started = Instant::now();
        let listener = self
            .held
            .take()
            .ok_or(RigError::Core(Step::ApplyFault))?
            .listen(BACKLOG)
            .map_err(|_| RigError::Core(Step::ApplyFault))?;
        self.ledger.note_rebind(1, started.elapsed());
        self.serve_on(listener);
        Ok(())
    }

    /// Sends a `NOTICE` to every live connection.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ApplyFault`] if nothing is connected: a
    /// notice nobody received did not happen, and a bound derived from a fault
    /// that never fired is a fiction.
    pub fn notice(&self, text: &'static str) -> Result<(), RigError> {
        self.inject
            .send(RelayMessage::Notice(Cow::Borrowed(text)).as_json())
            .map(|_| ())
            .map_err(|_| RigError::Core(Step::ApplyFault))
    }

    /// Writes `forged` onto this endpoint's live connections — on each one,
    /// once per subscription in `matching` that THAT connection opened — and
    /// never saves it.
    ///
    /// # Errors
    ///
    /// [`RigError::Core`] with [`Step::ApplyFault`] if nothing is connected
    /// here: an injection nobody received did not happen.
    pub fn broadcast_event(
        &self,
        forged: &Event,
        matching: &[SubscriptionId],
    ) -> Result<(), RigError> {
        for subscription_id in matching {
            self.inject
                .send(
                    RelayMessage::Event {
                        subscription_id: Cow::Borrowed(subscription_id),
                        event: Cow::Borrowed(forged),
                    }
                    .as_json(),
                )
                .map_err(|_| RigError::Core(Step::ApplyFault))?;
        }
        Ok(())
    }

    fn serve_on(&mut self, listener: TcpListener) {
        let target = self.target.clone();
        let endpoint = self.endpoint;
        let state = Arc::clone(&self.state);
        let ledger = self.ledger.clone();
        let generation = Arc::clone(&self.generation);
        let inject = self.inject.clone();
        self.accept = Some(tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                if refuses_connect(&state) {
                    // Closed before the upgrade head is read: the client's
                    // handshake fails the way a relay that is still starting
                    // fails it, and nothing reaches the relay behind.
                    drop(client);
                    ledger.note_refused_connect(endpoint);
                    continue;
                }
                if unanswered(&state) {
                    ledger.note_unanswered_connect(endpoint);
                    tokio::spawn(hold_unanswered(client, generation.subscribe()));
                    continue;
                }
                tokio::spawn(serve(
                    client,
                    target.clone(),
                    endpoint,
                    Arc::clone(&state),
                    ledger.clone(),
                    generation.subscribe(),
                    inject.subscribe(),
                ));
            }
        }));
    }
}

/// Whether this accept is one [`FaultState::unanswering`] holds.
fn unanswered(state: &RwLock<FaultState>) -> bool {
    state
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .unanswering
}

/// Holds an accepted socket, never reading its handshake, until the endpoint
/// cuts its connections or goes away.
async fn hold_unanswered(client: TcpStream, mut cancel: watch::Receiver<u64>) {
    let _ = cancel.changed().await;
    drop(client);
}

/// Whether this accept is the one [`FaultState::cold_first_connect`] refuses,
/// consuming the fault so exactly one is.
fn refuses_connect(state: &RwLock<FaultState>) -> bool {
    let mut state = state.write().unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut state.cold_first_connect)
}

// The accept task owns the listener, so the endpoint stays bound until the task
// is dropped; live connections end when the last `generation` sender goes with
// it.
impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(accept) = self.accept.take() {
            accept.abort();
        }
    }
}

/// Pipes one client connection to the relay until either end closes or the
/// plane goes down.
async fn serve(
    client: TcpStream,
    target: String,
    endpoint: EndpointId,
    state: Arc<RwLock<FaultState>>,
    ledger: Ledger,
    mut cancel: watch::Receiver<u64>,
    inject: broadcast::Receiver<String>,
) {
    let Ok(relay) = TcpStream::connect(&target).await else {
        return;
    };
    let (from_client, to_client) = client.into_split();
    let (from_relay, to_relay) = relay.into_split();
    let (forged_tx, forged_rx) = mpsc::channel(FORGED_DEPTH);
    // The subscriptions THIS connection opened. An injection is delivered by
    // the relay's rule — onto every open subscription its filter matches — but
    // a subscription is open on one connection, and the pool on the other end
    // notifies an event ONCE per id: a forged frame carrying somebody else's
    // subscription id would burn that one notification on a REQ this client
    // never opened, and the engine behind it would never see the injection.
    let subscriptions: Arc<Mutex<Subscriptions>> = Arc::default();

    let mut upstream = tokio::spawn(pump_to_relay(
        from_client,
        to_relay,
        (endpoint, next_connection()),
        Arc::clone(&state),
        ledger.clone(),
        forged_tx,
        Arc::clone(&subscriptions),
    ));
    let connection = Connection {
        device: endpoint.device(),
        id: endpoint,
        state,
        ledger,
        subscriptions,
    };
    let mut downstream = tokio::spawn(pump_to_client(
        from_relay, to_client, connection, forged_rx, inject,
    ));

    tokio::select! {
        _ = &mut upstream => {}
        _ = &mut downstream => {}
        _ = cancel.changed() => {}
    }
    upstream.abort();
    downstream.abort();
}

/// Client → relay: records what the client sent, and answers a `REQ` itself
/// when the plane is refusing subscriptions.
async fn pump_to_relay(
    mut from_client: OwnedReadHalf,
    mut to_relay: OwnedWriteHalf,
    (endpoint, conn): (EndpointId, u64),
    state: Arc<RwLock<FaultState>>,
    ledger: Ledger,
    forged: mpsc::Sender<String>,
    subscriptions: Arc<Mutex<Subscriptions>>,
) {
    if !forward_head(&mut from_client, &mut to_relay).await {
        return;
    }
    let mut buf = Vec::new();
    let mut reqs = ReqCount::default();
    loop {
        while let Some(frame) = take_frame(&mut buf) {
            let upstream = Upstream {
                endpoint,
                conn,
                state: &state,
                ledger: &ledger,
                forged: &forged,
                subscriptions: &subscriptions,
            };
            if !forward_from_client(&frame, &mut to_relay, upstream, &mut reqs).await {
                return;
            }
        }
        if read_more(&mut from_client, &mut buf).await.is_none() {
            return;
        }
    }
}

/// Relay → client: applies the client-facing faults and records every frame
/// that really went out.
async fn pump_to_client(
    mut from_relay: OwnedReadHalf,
    mut to_client: OwnedWriteHalf,
    connection: Connection,
    mut forged: mpsc::Receiver<String>,
    mut inject: broadcast::Receiver<String>,
) {
    // The 101 response is not framed, and nothing may be injected before it:
    // a forged frame ahead of the handshake would corrupt it.
    if !forward_head(&mut from_relay, &mut to_client).await {
        return;
    }
    let mut buf = Vec::new();
    let mut held = HeldPages::new();
    let endpoint = Endpoint {
        device: connection.device,
        id: connection.id,
        state: &connection.state,
        ledger: &connection.ledger,
        subscriptions: &connection.subscriptions,
    };
    loop {
        while let Some(frame) = take_frame(&mut buf) {
            if !deliver(&frame, &mut to_client, endpoint, &mut held).await {
                return;
            }
        }
        tokio::select! {
            read = read_more(&mut from_relay, &mut buf) => {
                if read.is_none() {
                    return;
                }
            }
            message = forged.recv() => {
                let Some(json) = message else { return };
                if !write_forged(&json, &mut to_client, endpoint).await {
                    return;
                }
            }
            message = inject.recv() => match message {
                Ok(json) => {
                    if !write_forged(&json, &mut to_client, endpoint).await {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

/// Copies one side's HTTP upgrade head through, up to and including the blank
/// line that ends it. Whatever arrived after it is left for the framing loop.
async fn forward_head(from: &mut OwnedReadHalf, to: &mut OwnedWriteHalf) -> bool {
    let mut buf = Vec::new();
    loop {
        if let Some(head) = take_http_head(&mut buf) {
            return to.write_all(&head).await.is_ok();
        }
        if read_more(from, &mut buf).await.is_none() {
            return false;
        }
    }
}

/// Reads whatever is available, or `None` at end of stream.
async fn read_more(from: &mut OwnedReadHalf, buf: &mut Vec<u8>) -> Option<usize> {
    // Without spare capacity a buffered read reports zero bytes, which reads
    // exactly like an end of stream.
    buf.reserve(READ_CHUNK);
    match from.read_buf(buf).await {
        Ok(0) | Err(_) => None,
        Ok(read) => Some(read),
    }
}

/// The client→relay side of one connection: what is wrong with it, where its
/// frames are recorded, where a forged answer goes, and what it has open.
#[derive(Clone, Copy)]
struct Upstream<'a> {
    endpoint: EndpointId,
    conn: u64,
    state: &'a RwLock<FaultState>,
    ledger: &'a Ledger,
    forged: &'a mpsc::Sender<String>,
    subscriptions: &'a Mutex<Subscriptions>,
}

/// The subscriptions one connection holds.
#[derive(Default)]
struct Subscriptions {
    /// Opened and not closed.
    open: HashSet<SubscriptionId>,
    /// Forwarded and not yet answered with `EOSE`: an `EVENT` for one of these
    /// is a stored-event page, and any other is a live delivery.
    paging: HashSet<SubscriptionId>,
}

/// strfry's answer to a NEG-OPEN with NIP-77 off: a `NOTICE` the pool
/// classifies as "negentropy not supported" (`check_negentropy_support`). The NEG-OPEN is never passed
/// on.
async fn refuse_negentropy(
    device: Option<DeviceTag>,
    ledger: &Ledger,
    forged: &mpsc::Sender<String>,
) -> bool {
    ledger.note_neg(device, NegFrame::Refused);
    forged
        .send(RelayMessage::Notice(Cow::Borrowed(NEG_REFUSAL)).as_json())
        .await
        .is_ok()
}

#[allow(clippy::too_many_lines)]
async fn forward_from_client(
    frame: &Frame,
    to_relay: &mut OwnedWriteHalf,
    upstream: Upstream<'_>,
    reqs: &mut ReqCount,
) -> bool {
    let Upstream {
        endpoint,
        conn,
        state,
        ledger,
        forged,
        subscriptions,
    } = upstream;
    let device = endpoint.device();
    record(frame, ledger, endpoint, conn);
    if frame.is_text() {
        if let Ok(message) = ClientMessage::from_json(frame.payload().as_ref()) {
            let faults = *state.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(sent) = refuse_gated(&message, faults, device, ledger, forged).await {
                return sent;
            }
            match message {
                ClientMessage::Event(event) => {
                    ledger.note_published(endpoint, event.id, event.kind.as_u16());
                    ledger.note_carried(device, &event);
                    if oversize(&event, faults) {
                        ledger.note_oversized(device, &event);
                        // Refused on the way OUT, so the relay never sees it:
                        // a plane that both stored the event and told the
                        // client it was too large would let an arm pass on the
                        // store.
                        return forged
                            .send(
                                RelayMessage::Ok {
                                    event_id: event.id,
                                    status: false,
                                    message: Cow::Owned(oversize_message()),
                                }
                                .as_json(),
                            )
                            .await
                            .is_ok();
                    }
                }
                ClientMessage::Req {
                    subscription_id,
                    filters,
                } => {
                    let subscription_id = subscription_id.into_owned();
                    ledger.note_req(
                        subscription_id.clone(),
                        filters.into_iter().map(Cow::into_owned).collect(),
                    );
                    if let Some(prefix) = faults.closed {
                        // A refused REQ never reaches the relay: a relay that
                        // both served the page and closed the subscription
                        // would let a scenario pass on the page.
                        return forged
                            .send(
                                RelayMessage::Closed {
                                    subscription_id: Cow::Owned(subscription_id),
                                    message: Cow::Owned(closed_message(prefix)),
                                }
                                .as_json(),
                            )
                            .await
                            .is_ok();
                    }
                    if reqs.refuses(faults.refuse_page) {
                        // The relay's own `QueryPolicy` rejection, forged:
                        // `CLOSED "error: …"` and no page at all.
                        return forged
                            .send(
                                RelayMessage::Closed {
                                    subscription_id: Cow::Owned(subscription_id),
                                    message: Cow::Owned(closed_message(ClosedPrefix::Error)),
                                }
                                .as_json(),
                            )
                            .await
                            .is_ok();
                    }
                    {
                        let mut held = subscriptions.lock().unwrap_or_else(PoisonError::into_inner);
                        held.open.insert(subscription_id.clone());
                        // Before the REQ is forwarded, so no frame of its page
                        // can arrive ahead of the mark.
                        held.paging.insert(subscription_id);
                    }
                    if faults.cross_eose
                        && forged
                            .send(
                                RelayMessage::eose(SubscriptionId::new(FOREIGN_SUBSCRIPTION))
                                    .as_json(),
                            )
                            .await
                            .is_err()
                    {
                        return false;
                    }
                }
                ClientMessage::Close(subscription_id) => {
                    let mut held = subscriptions.lock().unwrap_or_else(PoisonError::into_inner);
                    held.open.remove(subscription_id.as_ref());
                    held.paging.remove(subscription_id.as_ref());
                }
                ClientMessage::NegOpen { .. } if faults.refuse_negentropy => {
                    return refuse_negentropy(device, ledger, forged).await;
                }
                ClientMessage::NegOpen { .. } => ledger.note_neg(device, NegFrame::Open),
                ClientMessage::NegMsg { .. } => ledger.note_neg(device, NegFrame::ClientMessage),
                ClientMessage::NegClose { .. } => ledger.note_neg(device, NegFrame::Close),
                _ => {}
            }
        }
    }
    to_relay.write_all(frame.bytes()).await.is_ok()
}

/// Records `frame` in the plane record if it is a data frame — here, before
/// anything parses it, answers it or refuses it: what the client SENT is O7's
/// subject, whatever the plane did with it.
fn record(frame: &Frame, ledger: &Ledger, endpoint: EndpointId, conn: u64) {
    if frame.is_data() {
        let payload = frame.payload();
        let text = frame
            .is_text()
            .then(|| std::str::from_utf8(&payload).ok())
            .flatten();
        ledger.note_plane_frame(endpoint, conn, text);
    }
}

/// What one connection's client-facing pump owns: the same four things
/// [`Endpoint`] borrows, held for the life of the socket.
struct Connection {
    device: Option<DeviceTag>,
    id: EndpointId,
    state: Arc<RwLock<FaultState>>,
    ledger: Ledger,
    subscriptions: Arc<Mutex<Subscriptions>>,
}

/// The client-facing side of one connection: whose endpoint it is, what is
/// wrong with it, and where its frames are recorded.
#[derive(Clone, Copy)]
struct Endpoint<'a> {
    device: Option<DeviceTag>,
    /// The endpoint it is, for the plane record.
    id: EndpointId,
    state: &'a RwLock<FaultState>,
    ledger: &'a Ledger,
    /// The subscriptions this connection opened and has not closed.
    subscriptions: &'a Mutex<Subscriptions>,
}

impl Endpoint<'_> {
    fn faults(self) -> FaultState {
        *self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn opened(self, subscription_id: &SubscriptionId) -> bool {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open
            .contains(subscription_id)
    }

    fn paging(self, subscription_id: &SubscriptionId) -> bool {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .paging
            .contains(subscription_id)
    }

    fn page_ended(self, subscription_id: &SubscriptionId) {
        self.subscriptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .paging
            .remove(subscription_id);
    }
}

async fn deliver(
    frame: &Frame,
    to_client: &mut OwnedWriteHalf,
    endpoint: Endpoint<'_>,
    held: &mut HeldPages,
) -> bool {
    let ledger = endpoint.ledger;
    if frame.is_text() {
        if let Ok(message) = RelayMessage::from_json(frame.payload().as_ref()) {
            let faults = endpoint.faults();
            match message {
                RelayMessage::Ok {
                    event_id,
                    status,
                    message,
                } => {
                    if faults.swallow_ok {
                        // The relay has it and said so; the client never hears
                        // it. Recording it here would defeat the fault.
                        return true;
                    }
                    if !write(to_client, frame.bytes()).await {
                        return false;
                    }
                    ledger.note_ok(endpoint.id, event_id, status, &message);
                    if !status && message.starts_with("auth-required:") {
                        ledger.note_auth_demand(endpoint.id, event_id);
                    }
                    return true;
                }
                RelayMessage::Event {
                    subscription_id,
                    event,
                } => {
                    let class = DropClass::of(&event);
                    if faults.reverse_pages
                        || (faults.clamp_limit.is_some() && endpoint.paging(&subscription_id))
                    {
                        hold(
                            held,
                            subscription_id.into_owned(),
                            (frame.bytes().to_vec(), event.id, class),
                        );
                        return true;
                    }
                    return write_event(to_client, frame.bytes(), (event.id, class), endpoint)
                        .await;
                }
                RelayMessage::EndOfStoredEvents {
                    subscription_id, ..
                } => {
                    endpoint.page_ended(subscription_id.as_ref());
                    let page = release(held, subscription_id.as_ref(), faults);
                    let ids: Vec<EventId> = page.iter().map(|(_, event_id, _)| *event_id).collect();
                    for (bytes, event_id, class) in page {
                        if !write_event(to_client, &bytes, (event_id, class), endpoint).await {
                            return false;
                        }
                    }
                    if faults.reverse_pages {
                        ledger.note_reversed(endpoint.device, ids);
                    }
                    if faults.withhold_eose {
                        ledger.note_withheld_eose();
                        return true;
                    }
                    if !write(to_client, frame.bytes()).await {
                        return false;
                    }
                    ledger.note_eose();
                    return true;
                }
                RelayMessage::Closed { message, .. } => {
                    if !write(to_client, frame.bytes()).await {
                        return false;
                    }
                    ledger.note_closed(endpoint.device, message.into_owned());
                    return true;
                }
                RelayMessage::Notice(text) => {
                    if !write(to_client, frame.bytes()).await {
                        return false;
                    }
                    ledger.note_notice(text.into_owned());
                    return true;
                }
                #[cfg(test)]
                RelayMessage::NegMsg { .. } if ledger.negentropy_unanswered() => return true,
                RelayMessage::NegMsg { .. } | RelayMessage::NegErr { .. } => {
                    if !write(to_client, frame.bytes()).await {
                        return false;
                    }
                    let seen = if matches!(message, RelayMessage::NegMsg { .. }) {
                        NegFrame::RelayMessage
                    } else {
                        NegFrame::Error
                    };
                    ledger.note_neg(endpoint.device, seen);
                    return true;
                }
                _ => {}
            }
        }
    }
    write(to_client, frame.bytes()).await
}

/// Whether this `EVENT` is over the plane's cap.
///
/// The EVENT's own JSON, not the frame's: that is what a relay's size limit
/// measures, and it is the quantity an arm can take off an event it has staged
/// but not yet published. The `["EVENT", …]` envelope belongs to the transport.
fn oversize(event: &Event, faults: FaultState) -> bool {
    faults
        .max_event_bytes
        .is_some_and(|cap| event.as_json().len() > cap)
}

/// Writes a forged frame and records it exactly as a relay-sent one would be.
///
/// An injected `EVENT` is subject to the endpoint's dropped class like any
/// other: the partition is between the relay's side of the proxy and this
/// socket, and a frame the plane composed crosses the same socket.
///
/// And it is written only for a subscription THIS connection opened: the plane
/// broadcasts one frame per matching subscription to every connection, and a
/// frame naming a subscription some other connection holds is one the client
/// on this socket never asked for — worse, a pool notifies an event once per
/// id, so that frame would spend the notification the client's own
/// subscription was owed.
async fn write_forged(json: &str, to_client: &mut OwnedWriteHalf, endpoint: Endpoint<'_>) -> bool {
    let ledger = endpoint.ledger;
    let message = RelayMessage::from_json(json).ok();
    if let Some(RelayMessage::Event {
        subscription_id,
        event,
    }) = &message
    {
        if !endpoint.opened(subscription_id) {
            return true;
        }
        if endpoint.faults().drops(DropClass::of(event)) {
            ledger.note_dropped(endpoint.device, event.id);
            return true;
        }
    }
    if !write(to_client, &text_frame(json.as_bytes())).await {
        return false;
    }
    match message {
        Some(RelayMessage::Closed { message, .. }) => {
            ledger.note_closed(endpoint.device, message.into_owned());
        }
        Some(RelayMessage::Notice(text)) => ledger.note_notice(text.into_owned()),
        Some(RelayMessage::EndOfStoredEvents { .. }) => ledger.note_eose(),
        Some(RelayMessage::Ok {
            event_id,
            status,
            message,
        }) => ledger.note_ok(endpoint.id, event_id, status, &message),
        // An injected `EVENT` is recorded as a delivery like any other: it
        // really went out, and the ledger is the record of what the client was
        // sent, not of who composed it.
        Some(RelayMessage::Event { event, .. }) => {
            ledger.note_delivered(endpoint.device, event.id);
        }
        _ => {}
    }
    true
}

/// Writes one `EVENT` frame towards the client — twice under a doubling fault,
/// never under a fault dropping its class — and records what went out.
async fn write_event(
    to_client: &mut OwnedWriteHalf,
    bytes: &[u8],
    (event_id, class): (EventId, Option<DropClass>),
    endpoint: Endpoint<'_>,
) -> bool {
    let faults = endpoint.faults();
    if faults.drops(class) {
        // Recorded as dropped, never as delivered: the frame never went out,
        // and a ledger that counted it would hand the partition arm the
        // delivery it is asserting away.
        endpoint.ledger.note_dropped(endpoint.device, event_id);
        return true;
    }
    let copies = if faults.double_events { 2 } else { 1 };
    for _ in 0..copies {
        if !write(to_client, bytes).await {
            return false;
        }
        endpoint.ledger.note_delivered(endpoint.device, event_id);
    }
    true
}

async fn write(to_client: &mut OwnedWriteHalf, bytes: &[u8]) -> bool {
    to_client.write_all(bytes).await.is_ok()
}

#[cfg(test)]
mod tests {
    use super::{arm_refuse_page, hold, release, FaultState, HeldEvent, HeldPages, ReqCount};
    use crate::nemesis::types::RigCount;
    use nostr::prelude::{EventId, SubscriptionId};

    fn reversing() -> FaultState {
        FaultState {
            reverse_pages: true,
            ..FaultState::default()
        }
    }

    fn an_event(byte: u8) -> HeldEvent {
        (
            vec![byte],
            EventId::from_slice(&[byte; 32]).expect("32 bytes is an event id"),
            None,
        )
    }

    #[test]
    fn a_state_drops_exactly_the_class_it_was_armed_with() {
        use crate::nemesis::types::DropClass;

        let mut state = FaultState::default();
        state.drop_classes.add(DropClass::Application);
        assert!(state.drops(Some(DropClass::Application)));
        assert!(!state.drops(Some(DropClass::Handshake)));
        assert!(
            !state.drops(None),
            "a frame no class names is never dropped, whatever class is armed"
        );
        assert!(
            !FaultState::default().drops(Some(DropClass::Application)),
            "an unarmed state drops nothing, and `None == None` must not read as a match"
        );
    }

    #[test]
    fn a_page_is_released_by_its_own_subscriptions_eose_and_no_other() {
        // The interleaving a device really produces: one pooled socket, two
        // subscriptions, and the second one's page ending in the middle of the
        // first one's. A connection-wide hold releases everything held at THAT
        // moment — which is the first subscription's page, in the order the
        // relay stored it, with the rest of it still to come.
        let mut held = HeldPages::new();
        let first = SubscriptionId::new("first");
        let second = SubscriptionId::new("second");

        hold(&mut held, first.clone(), an_event(1));
        hold(&mut held, first.clone(), an_event(2));
        hold(&mut held, second.clone(), an_event(9));
        hold(&mut held, first.clone(), an_event(3));

        let stranger = release(&mut held, &second, reversing());
        assert_eq!(
            stranger,
            vec![an_event(9)],
            "one subscription's EOSE released another's page"
        );

        let page = release(&mut held, &first, reversing());
        assert_eq!(
            page,
            vec![an_event(3), an_event(2), an_event(1)],
            "a page released by its own EOSE must carry every event it held, newest first"
        );
        assert!(
            release(&mut held, &first, reversing()).is_empty(),
            "a page is released once; a second EOSE has nothing to deliver"
        );
    }

    #[test]
    fn a_subscription_that_held_nothing_releases_nothing() {
        let mut held = HeldPages::new();
        assert!(release(&mut held, &SubscriptionId::new("quiet"), reversing()).is_empty());
        hold(&mut held, SubscriptionId::new("loud"), an_event(1));
        assert!(
            release(&mut held, &SubscriptionId::new("quiet"), reversing()).is_empty(),
            "an EOSE for a subscription this connection never carried takes nobody's page"
        );
    }

    #[test]
    fn a_clamped_page_keeps_the_newest_events_in_the_relays_order_and_reverses_after_the_cut() {
        let page = || {
            let mut held = HeldPages::new();
            // Held in the order the relay served them: newest first.
            for byte in 1..=4 {
                hold(&mut held, SubscriptionId::new("page"), an_event(byte));
            }
            held
        };
        let clamped = FaultState {
            clamp_limit: Some(2),
            ..FaultState::default()
        };
        assert_eq!(
            release(&mut page(), &SubscriptionId::new("page"), clamped),
            vec![an_event(1), an_event(2)],
            "a clamp keeps the first events the relay served, which are its newest"
        );
        assert_eq!(
            release(
                &mut page(),
                &SubscriptionId::new("page"),
                FaultState {
                    reverse_pages: true,
                    ..clamped
                }
            ),
            vec![an_event(2), an_event(1)],
            "both armed, the page is cut first and reversed after: reversing first would keep the oldest"
        );
        assert_eq!(
            release(
                &mut page(),
                &SubscriptionId::new("page"),
                FaultState::default()
            )
            .len(),
            4,
            "a page held under a fault healed before its EOSE is released whole, as served"
        );
    }

    #[test]
    fn a_refused_page_is_the_nth_req_after_the_arming_and_no_other() {
        let mut reqs = ReqCount::default();
        assert!(!reqs.refuses(None), "nothing armed refuses nothing");
        assert!(!reqs.refuses(None));

        // Two REQs already made on this connection do not count towards it.
        let armed = Some(arm_refuse_page(RigCount::new(2)));
        assert!(
            !reqs.refuses(armed),
            "the first REQ after the arming is served"
        );
        assert!(reqs.refuses(armed), "the second is refused");
        assert!(!reqs.refuses(armed), "and only the second");

        let rearmed = Some(arm_refuse_page(RigCount::new(1)));
        assert!(
            reqs.refuses(rearmed),
            "a fresh arming counts afresh, whatever the connection made before it"
        );
    }
}
