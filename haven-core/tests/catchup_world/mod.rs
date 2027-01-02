//! What the tests of the catch-up sweep and of its order share: relays whose
//! stores the test writes, a world no dial leaves, and group events dated by
//! the test.

#![allow(dead_code)]

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use haven_core::circle::{set_default_relays_for_test, CircleStorage, CIRCLES_DB_FILENAME};
use haven_core::nostr::mls::types::GroupId;
use haven_core::nostr::mls::{
    receive_retick_after, still_owes_advance, RefusedRedeliveryLedger as _,
};
use haven_core::profile::set_profile_relays_for_test;
use haven_core::relay::catchup::run_catchup_in_background;
use haven_core::relay::dial_witness::DialWatch;
use haven_core::relay::fanout::DriveMode;
use haven_core::relay::retick::MAX_CONVERGENCE_RETICKS;
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{
    allow_ws_loopback_for_test, normalize_relay_url, set_discovery_relays_for_test, CatchupOutcome,
    RelayManager,
};
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind, MachineReadablePrefix,
    RelayUrl, Timestamp,
};
use nostr_memory::MemoryDatabase;
use nostr_sdk::local_relay::{
    LocalRelay, LocalRelayBuilder, QueryPolicy, QueryPolicyResult, RateLimit,
};
use nostr_sdk::prelude::NostrDatabase;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::helpers::drive::{epoch, settle};
use crate::helpers::neg_wire::{NegPolicy, NegWire};
use crate::helpers::{setup_circle_of, CircleFixture, CircleMember};

/// Longer than any sweep here takes on a loaded machine: no answer is the
/// deadline's, but where a test gives the sweep a shorter one.
pub const AMPLE_SECS: u64 = 600;

/// The wake that may send nothing new: it receives, and finishes.
pub const MAY_NOT_SEND: BackgroundSends = BackgroundSends {
    permitted: false,
    window: None,
    epoch: 0,
};

/// This binary's world: the lists this crate falls back to are relays of its
/// own that hold nothing, and every dial is noted from here on. Every circle
/// of these files is made in it ([`circle_of`]).
pub fn world() -> &'static DialWatch {
    static WORLD: OnceLock<([ScriptedRelay; 3], DialWatch)> = OnceLock::new();
    &WORLD
        .get_or_init(|| {
            let relays = [
                ScriptedRelay::start(),
                ScriptedRelay::start(),
                ScriptedRelay::start(),
            ];
            let urls: Vec<String> = relays
                .iter()
                .filter_map(|relay| normalize_relay_url(relay.url()))
                .collect();
            assert_eq!(urls.len(), 3, "a loopback url did not normalize");
            set_default_relays_for_test(urls[..1].to_vec()).expect("the account seed");
            set_discovery_relays_for_test(urls[..1].to_vec()).expect("the discovery plane");
            set_profile_relays_for_test(urls).expect("the profile pool");
            let watch = DialWatch::arm().unwrap_or_else(|_| panic!("this binary's only watch"));
            (relays, watch)
        })
        .1
}

/// Ends a test that dialled: this binary has reached no host but loopback.
pub fn only_loopback_was_dialled() {
    assert!(!world().dials().is_empty(), "premise: a relay was dialled");
    assert!(!dialled_past_loopback(), "a dial left the loopback");
}

/// Asserts, when dropped, that this binary has reached no host but loopback:
/// a field of a fixture is its test's last word.
pub struct OnlyLoopback;

impl Drop for OnlyLoopback {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(!dialled_past_loopback(), "a dial left the loopback");
        }
    }
}

fn dialled_past_loopback() -> bool {
    world().dials().iter().any(|dial| {
        !RelayUrl::parse(dial).is_ok_and(|url| {
            url.host()
                .is_some_and(|host| host.to_string() == "127.0.0.1")
        })
    })
}

/// A circle of `members` as given on `relays`, in this binary's [`world`].
pub async fn circle_of(members: Vec<CircleMember>, relays: &[&str]) -> CircleFixture {
    let _ = world();
    setup_circle_of(members, relays).await
}

/// What a relay serves a `REQ` that names no `limit`.
const RELAY_ROOM: usize = 10_000;

/// What a relay does with one filter of a `REQ`, before it serves it.
pub enum Admits {
    /// Serves it.
    Serve,
    /// Refuses the `REQ` with a `CLOSED`.
    Refuse,
    /// Serves it once the switch reads `true`, or nothing holds it any more.
    Once(watch::Receiver<bool>),
    /// Serves it this long after it was asked: a slow relay.
    OnceIn(Duration),
}

type Judged = Box<dyn Fn(&mut Filter) -> Admits + Send + Sync>;

/// A relay's judgement of each filter, which it may also rewrite: a relay's
/// own cap on an answer is a smaller `limit`.
struct Judge(Judged);

impl std::fmt::Debug for Judge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Judge")
    }
}

impl QueryPolicy for Judge {
    fn admit_query<'a>(
        &'a self,
        query: &'a mut Filter,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = QueryPolicyResult> + Send + 'a>> {
        let admits = (self.0)(query);
        Box::pin(async move {
            match admits {
                Admits::Serve => {}
                Admits::Refuse => {
                    return QueryPolicyResult::reject(MachineReadablePrefix::Blocked, "withheld")
                }
                Admits::Once(mut open) => {
                    let _ = open.wait_for(|open| *open).await;
                }
                Admits::OnceIn(delay) => tokio::time::sleep(delay).await,
            }
            QueryPolicyResult::Accept
        })
    }
}

/// Clamps the `limit` a `REQ` names to `cap`.
pub fn capped(query: &mut Filter, cap: usize) {
    query.limit = query.limit.map(|limit| limit.min(cap));
}

/// An in-process relay whose store the test reads and writes directly, asked
/// over a real socket: it answers a `REQ` as NIP-01 and its own caps say.
pub struct SeededRelay {
    relay: LocalRelay,
    pub url: String,
    db: Arc<MemoryDatabase>,
    /// The endpoint that declines NIP-77 in front of the relay, when
    /// [`SeededRelay::without_negentropy`] put one there.
    declines: Option<NegWire>,
}

impl SeededRelay {
    /// A relay that serves every `REQ` up to the `limit` it asks for.
    pub async fn run() -> Self {
        Self::judging(|_| Admits::Serve).await
    }

    /// `cap` is the relay's NIP-11 `limitation.max_limit`: a `REQ` asking for
    /// more is clamped to it, never rejected.
    pub async fn with_cap(cap: usize) -> Self {
        Self::judging(move |query| {
            capped(query, cap);
            Admits::Serve
        })
        .await
    }

    /// A relay that serves every `REQ` as `judged` says.
    pub async fn judging(judged: impl Fn(&mut Filter) -> Admits + Send + Sync + 'static) -> Self {
        Self::with(
            LocalRelay::builder()
                .max_filter_limit(RELAY_ROOM)
                .query_policy(Judge(Box::new(judged))),
        )
        .await
    }

    async fn with(builder: LocalRelayBuilder) -> Self {
        let _ = allow_ws_loopback_for_test();
        let db = Arc::new(MemoryDatabase::unbounded());
        let relay = builder
            .database(Arc::clone(&db))
            .rate_limit(RateLimit {
                notes_per_minute: u32::MAX,
                ..RateLimit::default()
            })
            .build();
        relay.run().await.expect("the relay runs");
        let url = relay.url().await.to_string();
        Self {
            relay,
            url,
            db,
            declines: None,
        }
    }

    /// This relay as one that does not speak NIP-77: where the pager is a
    /// circle's only catch-up. On a relay that speaks it, a window the pager
    /// cannot finish completes by reconciliation instead.
    pub async fn without_negentropy(self) -> Self {
        let declines = NegWire::in_front_of(
            &self.url,
            NegPolicy::Notice("ERROR: bad msg: unknown cmd".into()),
        )
        .await;
        Self {
            url: declines.url.clone(),
            declines: Some(declines),
            ..self
        }
    }

    /// Stores `events` verbatim.
    pub async fn seed(&self, events: &[Event]) {
        for event in events {
            assert!(
                self.db.save_event(event).await.expect("seed").is_success(),
                "premise: the relay holds every seeded event"
            );
        }
    }

    /// Empties the store, then [`seed`](Self::seed)s it: the relay holds
    /// `events` and nothing a member sent it.
    pub async fn hold_only(&self, events: &[Event]) {
        self.db
            .delete(Filter::new())
            .await
            .expect("the store empties");
        self.seed(events).await;
    }

    /// The group messages the relay holds.
    pub async fn group_messages(&self) -> Vec<Event> {
        self.db
            .query(Filter::new().kind(Kind::MlsGroupMessage))
            .await
            .expect("the store is read")
            .into_iter()
            .collect()
    }
}

/// `genuine`'s content and tags under a key of its own, dated `at`, as a
/// sender whose clock read `at` would have sent them: the group event layer
/// binds neither the key nor the date.
pub fn dated(genuine: &Event, at: Timestamp) -> Event {
    EventBuilder::new(genuine.kind, genuine.content.clone())
        .tags(genuine.tags.iter().cloned())
        .custom_created_at(at)
        .finalize(&Keys::generate())
        .expect("a locally built event signs")
}

/// One catch-up sweep of `member`'s, as a wake that may send nothing new
/// runs it, over a pool of its own.
pub async fn sweep(member: &CircleMember) -> CatchupOutcome {
    sweep_over(member, &RelayManager::new()).await
}

/// [`sweep`], over `relays`.
pub async fn sweep_over(member: &CircleMember, relays: &RelayManager) -> CatchupOutcome {
    run_catchup_in_background(&member.circle, relays, AMPLE_SECS, MAY_NOT_SEND).await
}

/// Whether `member`'s engine recorded the event `id` of `group` as taken in.
pub async fn took_in(member: &CircleMember, group: &GroupId, id: &EventId) -> bool {
    member
        .circle
        .stored_reads_for_test(group, &[id.to_bytes()])
        .await
        .expect("the store is read")
        .ids[0]
        .processed
}

/// Has `member` owe `group` another delivery of `ids`, written where its
/// receive planes write what its engine had no room for.
pub fn owes_again(member: &CircleMember, group: &GroupId, ids: &[EventId]) {
    let ledger = CircleStorage::new(&member.dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("the circle store opens");
    assert!(
        ledger.record(group, ids, haven_core::util::unix_now_secs()),
        "premise: the ids are owed"
    );
}

/// Passes `member`'s convergence window for as long as its engine still has
/// input of `group`'s to resolve: one advance is cut at MDK's own real-time
/// budget, so none is assumed to finish the work.
pub async fn resolve(member: &CircleMember, group: &GroupId) {
    for _ in 0..MAX_CONVERGENCE_RETICKS {
        let owing = {
            let mut rx = member
                .host()
                .receive(DriveMode::FinishOnly)
                .await
                .expect("a hold");
            still_owes_advance(&mut rx, group)
        };
        if !owing {
            break;
        }
        let _ = settle(member, group).await;
    }
}

/// Leaves `member` exactly where a process killed between two receive
/// advances leaves it, given a chain of two commits it was away for: the
/// older one applied, the newer one not, and nothing having advanced the
/// circle since. Returns the epoch it started at.
///
/// Driven through the bare engine on purpose — every Haven receive plane
/// serves each deadline the engine announces, so no plane can produce this
/// state inside one session. The newer commit cannot peel at the member's
/// epoch; the older one is held for its convergence window. Exactly one
/// advance, at the older commit's cutoff, applies it; the newer one, peelable
/// only now, opens a second window nothing serves.
pub async fn strand(member: &CircleMember, group: &GroupId, [older, newer]: &[Event; 2]) -> u64 {
    let n = epoch(member, group);
    for event in [newer, older] {
        let _ = member
            .circle
            .ingest_for_test(event)
            .await
            .expect("the engine takes the event");
    }
    let mut rx = member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold");
    let cutoff = receive_retick_after(&mut rx, group, false)
        .expect("the older commit owes a convergence cutoff");
    member.clocks.step_the_window(cutoff);
    let served = member
        .circle
        .receive_state()
        .advance(&mut rx, member.host(), group, Duration::ZERO)
        .await;
    drop(rx);
    assert!(matches!(served, Ok(Ok(_))), "the cutoff is served");
    assert_eq!(
        epoch(member, group),
        n + 1,
        "premise: the older commit applied and the newer one did not"
    );
    n
}

/// What a relay answers the commits it is sent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Accepted,
    /// `OK false`, final.
    Refused,
    /// `OK false`, for now: it settles nothing.
    Busy,
    /// The socket closes unanswered: the relay may hold what it was sent.
    HangUp,
    /// No connection comes about: nothing is sent.
    Unreachable,
}

/// A relay that tells every commit and proposal it was handed, whatever it
/// answered, behind a door: shut, every dial meets a closed socket.
pub struct Relay {
    pub behind: ScriptedRelay,
    door: String,
    open: watch::Sender<bool>,
    handed: Arc<Mutex<Vec<Event>>>,
}

impl Relay {
    pub async fn start() -> Self {
        let behind = ScriptedRelay::start();
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let at = behind.url().trim_start_matches("ws://").to_owned();
        let (open, opened) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !*opened.borrow() {
                    continue;
                }
                let (at, mut opened) = (at.clone(), opened.clone());
                tokio::spawn(async move {
                    let Ok(mut relay) = TcpStream::connect(at).await else {
                        return;
                    };
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut caller, &mut relay) => {}
                        _ = opened.wait_for(|open| !open) => {}
                    }
                });
            }
        });
        let relay = Self {
            behind,
            door: format!("ws://127.0.0.1:{port}"),
            open,
            handed: Arc::default(),
        };
        relay.answers(Answer::Accepted);
        relay
    }

    pub fn url(&self) -> &str {
        &self.door
    }

    pub fn answers(&self, answer: Answer) {
        let _ = self.open.send(answer != Answer::Unreachable);
        self.decides(move |_| match answer {
            Answer::Accepted => Verdict::Keep,
            Answer::Refused => Verdict::Refuse("blocked: not here".to_owned()),
            Answer::Busy => Verdict::Refuse("rate-limited: slow down".to_owned()),
            Answer::HangUp | Answer::Unreachable => Verdict::HangUp,
        });
    }

    /// Answers every commit and every proposal with `verdict`; a location and
    /// a Welcome are kept.
    pub fn decides(&self, verdict: impl Fn(&Event) -> Verdict + Send + Sync + 'static) {
        let handed = Arc::clone(&self.handed);
        self.behind.on_publish(move |event| {
            // `h` and no other tag: a location carries its expiration too.
            if event.kind != Kind::MlsGroupMessage || event.tags.iter().count() != 1 {
                return Verdict::Keep;
            }
            handed.lock().expect("the record").push(event.clone());
            verdict(event)
        });
    }

    /// The commits and proposals it was handed since this was last asked.
    pub fn taken(&self) -> Vec<Event> {
        std::mem::take(&mut *self.handed.lock().expect("the record"))
    }
}
