//! What a background hold sends, counted on the wire (Security Rule 13).
//!
//! Away from the foreground a hold makes a first transmission only when its
//! caller was permitted to send, the user has not ended background sends
//! since, and the window the operating system leaves it has room for one.
//! Three planes make such holds: the sharing service's drive, the catch-up
//! sweep and a live session's burst. Each test here drives them as the bridge
//! does, and counts the frames each relay was written; every silence has a
//! premise, that the thing was owed, and a control that sends it.

mod helpers;

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use cgka_traits::maintenance::{MonotonicClock as _, WallClock};
use cgka_traits::Timestamp;
use haven_core::circle::{CircleManager, MemberKeyPackage, RelayType};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, SendIntent};
use haven_core::nostr::mls::ChangeNote;
use haven_core::relay::catchup::run_catchup_in_background;
use haven_core::relay::fanout::{EvolutionStatus, LocationPublish, LocationSeal};
use haven_core::relay::live_sync::{BacklogOutcome, CircleSpec, LiveSyncCore};
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::runtime_transport::{
    BackgroundSends, DriveMode, SendsLatch, FIRST_SEND_ROOM,
};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{set_discovery_relays_for_test, RelayManager};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Tag};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use helpers::drive::{
    epoch, eviction_due_in, lands_while_waiting, make_a_departure_due, ngid, records_of, roster,
    staged, takes_in, MemberClocks, HOUR_MS, MINUTE_MS,
};
use helpers::removals::make_admins;
use helpers::stranded::mls_db;
use helpers::{create_key_package_event, found_circle, CircleMember, ClosedMember};

/// The longest a published package stands before its refresh is due.
const WEEK_MS: u64 = 7 * 24 * HOUR_MS;

const KEY_PACKAGE: Kind = Kind::Custom(30443);

// ── The relays ───────────────────────────────────────────────────────────────

/// A relay behind a front, which records every frame its clients write before
/// the relay reads it, behind a door: shut, a dial meets a closed socket.
struct Wire {
    behind: ScriptedRelay,
    front: RecordingFront,
    way: String,
    open: watch::Sender<bool>,
}

impl Wire {
    async fn start() -> Self {
        let behind = ScriptedRelay::start();
        let front = RecordingFront::start(behind.url());
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let way = format!("ws://{}", listener.local_addr().expect("its address"));
        let to = front.url().trim_start_matches("ws://").to_owned();
        let (open, opened) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !*opened.borrow() {
                    continue;
                }
                let to = to.clone();
                tokio::spawn(async move {
                    if let Ok(mut relay) = TcpStream::connect(to).await {
                        let _ = tokio::io::copy_bidirectional(&mut caller, &mut relay).await;
                    }
                });
            }
        });
        Self {
            behind,
            front,
            way,
            open,
        }
    }

    fn url(&self) -> &str {
        &self.way
    }

    /// Every event of `kind` it was written, repeats included, in order.
    fn sent(&self, kind: Kind) -> Vec<Event> {
        self.front
            .frames()
            .iter()
            .filter_map(|frame| {
                let frame: serde_json::Value = serde_json::from_str(&frame.text).ok()?;
                (frame.get(0)? == "EVENT")
                    .then(|| serde_json::from_value::<Event>(frame.get(1)?.clone()).ok())?
            })
            .filter(|event| event.kind == kind)
            .collect()
    }

    /// The commits and proposals it was written: group messages tagged `h`
    /// and nothing else.
    fn changes(&self) -> Vec<Event> {
        let mut sent = self.sent(Kind::MlsGroupMessage);
        sent.retain(|event| {
            event
                .tags
                .iter()
                .map(|tag| tag.kind().to_string())
                .eq(["h".to_owned()])
        });
        sent
    }
}

/// The process's discovery plane, a loopback relay: a hold that sends a
/// Welcome looks the invitee's inbox up there.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

// ── The planes ───────────────────────────────────────────────────────────────

/// Who makes the hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plane {
    /// The sharing service's drive.
    Service,
    /// The catch-up sweep.
    Sweep,
    /// A live session's burst: its open, and its maintenance after.
    Burst,
}

const PLANES: [Plane; 3] = [Plane::Service, Plane::Sweep, Plane::Burst];

/// More than any sweep here takes: what ends each is its circles' input.
const SWEEP_SECS: u64 = 120;

/// A burst's budget where a test does not measure one.
const ROOM: Duration = Duration::from_mins(5);

/// The member's wall clock, set back by a stretch its session once lived: the
/// rest of the process stays on the system's, which a Welcome is dated by.
struct Past {
    clocks: Arc<MemberClocks>,
    behind_ms: AtomicU64,
}

impl WallClock for Past {
    fn now(&self) -> Timestamp {
        Timestamp(self.now_ms() / 1_000)
    }

    fn now_ms(&self) -> u64 {
        WallClock::now_ms(&*self.clocks) - self.behind_ms.load(Ordering::SeqCst)
    }
}

/// A member whose background sends its `latch` ends, as a user's choice does,
/// and its live session, paused as it is between bursts.
struct Device {
    member: CircleMember,
    latch: Arc<SendsLatch>,
    wall: Arc<Past>,
    core: LiveSyncCore,
}

impl Device {
    fn new() -> Self {
        LazyLock::force(&DISCOVERY);
        let _ = haven_core::relay::allow_ws_loopback_for_test();
        Self::over(ClosedMember {
            keys: Keys::generate(),
            dir: tempfile::TempDir::new().expect("temp dir"),
            clocks: MemberClocks::held(),
        })
    }

    /// A process over a member's stores.
    fn over(stores: ClosedMember) -> Self {
        let ClosedMember { keys, dir, clocks } = stores;
        let latch = Arc::new(SendsLatch::default());
        let wall = Arc::new(Past {
            clocks: Arc::clone(&clocks),
            behind_ms: AtomicU64::new(0),
        });
        let mut options = clocks.options();
        options.wall = Arc::clone(&wall) as Arc<dyn WallClock>;
        let circle = CircleManager::new_on_clocks_for_test(
            dir.path(),
            &keys,
            Arc::new(RelayManager::new()),
            Arc::clone(&latch),
            options,
        )
        .expect("the member's stores open");
        let member = CircleMember {
            circle: Arc::new(circle),
            keys,
            dir,
            clocks,
        };
        let core = LiveSyncCore::new_local(Arc::clone(&member.circle));
        Self {
            member,
            latch,
            wall,
            core,
        }
    }

    /// Ends its process.
    async fn ends(self) -> ClosedMember {
        let _ = self.core.stop().await;
        let Self { member, core, .. } = self;
        drop(core);
        member.closed()
    }

    /// Its package went to `accounts`, its own relays, so long ago that the
    /// one to replace it is due.
    async fn owes_a_package(&self, accounts: &[&Wire]) {
        let member = &self.member;
        for account in accounts {
            member
                .circle
                .add_user_relay(account.url(), RelayType::KeyPackage)
                .expect("an own relay");
        }
        self.wall.behind_ms.store(WEEK_MS, Ordering::SeqCst);
        member
            .circle
            .maintain_key_package()
            .await
            .expect("the package is published");
        self.wall.behind_ms.store(0, Ordering::SeqCst);
        assert!(
            accounts
                .iter()
                .all(|account| account.sent(KEY_PACKAGE).len() == 1)
                && refresh_at(member).await <= now_secs(member),
            "premise: one package was published, and is due to be replaced"
        );
    }

    /// Starts its live session on `circles`, and pauses it.
    async fn goes_live_and_away(&self, circles: &[(&GroupId, &Wire)]) {
        let specs: Vec<CircleSpec> = circles
            .iter()
            .map(|(group, relay)| CircleSpec {
                group_id_hex: hex::encode(ngid(&self.member, group)),
                relays: vec![relay.url().to_owned()],
            })
            .collect();
        self.core.start(&specs, &[]).await.expect("it starts");
        self.core.pause_subscriptions().await.expect("it pauses");
    }

    /// What a caller the user permitted hands its hold.
    fn permitted(&self) -> BackgroundSends {
        BackgroundSends {
            permitted: true,
            window: None,
            epoch: self.latch.epoch(),
        }
    }

    fn not_permitted(&self) -> BackgroundSends {
        BackgroundSends {
            permitted: false,
            ..self.permitted()
        }
    }

    /// One wake of `plane`, as the bridge makes it.
    async fn wakes(&self, plane: Plane, sends: BackgroundSends) {
        let circle = &self.member.circle;
        match plane {
            Plane::Service => {
                let _ = circle.drive_background(sends).await.expect("a hold");
            }
            Plane::Sweep => {
                let _ = run_catchup_in_background(circle, &RelayManager::new(), SWEEP_SECS, sends)
                    .await;
            }
            Plane::Burst => {
                self.opens_a_burst(sends).await;
                self.core
                    .run_burst_maintenance(sends.permitted, sends.epoch)
                    .await;
                self.core.pause_subscriptions().await.expect("it pauses");
            }
        }
    }

    async fn opens_a_burst(&self, sends: BackgroundSends) {
        let budget_ms = sends.window.unwrap_or(ROOM).as_millis();
        self.core
            .open_background_burst_within(
                u64::try_from(budget_ms).expect("a budget"),
                sends.permitted,
                sends.epoch,
            )
            .await
            .expect("the burst opens");
        assert!(
            self.core.wait_backlog_settled().await == BacklogOutcome::Settled,
            "premise: the burst's relays answered"
        );
    }

    fn passes(&self, by_ms: u64) {
        self.member.clocks.advance(Duration::from_millis(by_ms));
    }
}

// ── A device that owes one of each ───────────────────────────────────────────

/// An admin that owes its circle the eviction of a member who left, its
/// account a fresh `KeyPackage`, and an invitee the Welcome its inbox relay
/// was sent once and never answered for.
struct Owing {
    device: Device,
    group: GroupId,
    leaver: CircleMember,
    circle: Wire,
    account: Wire,
    inbox: Wire,
    /// What each relay had been written when the last was owed.
    before: [usize; 3],
}

impl Owing {
    async fn one_of_each() -> Self {
        let (circle, account, inbox) = (
            Wire::start().await,
            Wire::start().await,
            Wire::start().await,
        );
        account.behind.serve_kept();
        let device = Device::new();
        let admin = &device.member;
        let (leaver, invitee) = (CircleMember::new(), CircleMember::new());
        let group = found_circle(admin, &[&leaver], &[circle.url()]).await;
        device.goes_live_and_away(&[(&group, &circle)]).await;

        device.owes_a_package(&[&account]).await;
        // Read, and never answered: a relay may hold it.
        inbox.behind.on_publish(|_| Verdict::HangUp);
        is_invited(&invitee, admin, &group, &inbox).await;
        assert_eq!(inbox.sent(Kind::GiftWrap).len(), 1, "premise: sent once");
        inbox.behind.on_publish(|_| Verdict::Keep);
        let _ = takes_in(&leaver, &group, &circle.changes()).await;
        let leave = leaver
            .circle
            .propose_leave(&group)
            .await
            .expect("the member proposes its leave")
            .expect("a first leave in this epoch proposes");
        // The inbox relay's wait ends.
        device.passes(MINUTE_MS);
        make_a_departure_due(admin, &group, &leave).await;

        let before = [
            circle.changes().len(),
            account.sent(KEY_PACKAGE).len(),
            inbox.sent(Kind::GiftWrap).len(),
        ];
        let owing = Self {
            device,
            group,
            leaver,
            circle,
            account,
            inbox,
            before,
        };
        owing.all_is_due("premise").await;
        owing
    }

    /// The changes, packages and Welcomes written since all were owed.
    fn sent(&self) -> [usize; 3] {
        [
            self.circle.changes().len() - self.before[0],
            self.account.sent(KEY_PACKAGE).len() - self.before[1],
            self.inbox.sent(Kind::GiftWrap).len() - self.before[2],
        ]
    }

    /// The eviction is due now, as the package and the Welcome are.
    async fn all_is_due(&self, when: &str) {
        self.still_owes_all(when).await;
        assert_eq!(
            eviction_due_in(&self.device.member, &self.group).await,
            Some(0),
            "{when}: the eviction is not due"
        );
    }

    /// Nothing was sent, and each of the three is owed.
    async fn still_owes_all(&self, when: &str) {
        let admin = &self.device.member;
        assert_eq!(self.sent(), [0; 3], "{when}: something owed was sent");
        assert!(
            eviction_due_in(admin, &self.group).await.is_some()
                && roster(admin, &self.group).contains(&self.leaver.pubkey_hex()),
            "{when}: no eviction is owed"
        );
        assert!(
            refresh_at(admin).await <= now_secs(admin),
            "{when}: no package is owed"
        );
        assert_eq!(welcomes_owed(admin).await, 1, "{when}: no Welcome is owed");
    }

    /// Each of the three was sent, once, and is owed no more.
    async fn sent_each_once(&self, when: &str) {
        assert_eq!(
            self.sent(),
            [1; 3],
            "{when}: not each of them was sent once"
        );
        let admin = &self.device.member;
        assert!(
            !roster(admin, &self.group).contains(&self.leaver.pubkey_hex()),
            "{when}: the change sent is not the eviction"
        );
        let wraps = self.inbox.sent(Kind::GiftWrap);
        assert!(
            wraps[0] == wraps[1],
            "{when}: the Welcome was sealed again instead of sent again"
        );
        assert_eq!(welcomes_owed(admin).await, 0, "{when}: it is owed still");
    }
}

/// `admin` invites `invitee`, whose inbox relay is `inbox`, and the circle's
/// relay takes the commit.
async fn is_invited(invitee: &CircleMember, admin: &CircleMember, group: &GroupId, inbox: &Wire) {
    let list = EventBuilder::new(Kind::InboxRelays, "")
        .tag(Tag::custom("relay", [inbox.url().to_owned()]))
        .finalize(&invitee.keys)
        .expect("the list is signed");
    RelayManager::new()
        .publish_event(&list, &[DISCOVERY.url().to_owned()])
        .await
        .expect("the discovery plane takes it");
    let inboxes = vec![inbox.url().to_owned()];
    let asked = MemberKeyPackage {
        key_package_event: create_key_package_event(invitee.host(), &invitee.keys, &inboxes).await,
        inbox_relays: inboxes,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    };
    let made = admin
        .circle
        .add_members_driven(group, &[asked])
        .await
        .expect("the invite is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed, "premise");
}

/// When `member`'s published package is due to be replaced.
async fn refresh_at(member: &CircleMember) -> u64 {
    member
        .host()
        .reading()
        .await
        .expect("the session reads")
        .key_package_maintenance_status()
        .unwrap_or_else(|_| panic!("the record is read"))
        .expect("a slot is tracked")
        .refresh_at
        .expect("a refresh time")
        .0
}

fn now_secs(member: &CircleMember) -> u64 {
    WallClock::now(&*member.clocks).0
}

async fn welcomes_owed(member: &CircleMember) -> usize {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(None, |rt| rt.outstanding_welcome_deliveries())
        .unwrap_or_else(|_| panic!("the Welcomes owed are read"))
        .len()
}

// ── What may not be sent, and what may ───────────────────────────────────────

/// Not permitted to send, a plane sends none of what the device owes, however
/// often it wakes. Permitted, its next wake sends the package and the
/// Welcome, and the service's drive after it leaves each of the three sent,
/// once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_background_hold_not_permitted_sends_no_eviction_key_package_or_welcome() {
    for plane in PLANES {
        let owing = Owing::one_of_each().await;
        for _ in 0..3 {
            owing.all_is_due("premise").await;
            owing
                .device
                .wakes(plane, owing.device.not_permitted())
                .await;
            owing
                .still_owes_all(&format!("{plane:?}, not permitted"))
                .await;
            owing.device.passes(MINUTE_MS);
        }

        owing.device.wakes(plane, owing.device.permitted()).await;
        assert_eq!(
            owing.sent()[1..],
            [1, 1],
            "{plane:?}, control: a permitted wake did not send the package and the Welcome"
        );
        owing.device.passes(MINUTE_MS);
        owing
            .device
            .wakes(Plane::Service, owing.device.permitted())
            .await;
        owing.sent_each_once(&format!("{plane:?}, control")).await;
    }
}

/// The eviction of a member who left is published by the service's drive and
/// by a burst, with no window or with room in it, and is never published
/// again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permitted_background_hold_publishes_a_departed_members_eviction() {
    for plane in [Plane::Service, Plane::Burst] {
        for window in [None, Some(2 * FIRST_SEND_ROOM)] {
            let owing = Owing::one_of_each().await;
            let before = epoch(&owing.device.member, &owing.group);
            for wake in 0..2 {
                let sends = BackgroundSends {
                    window,
                    ..owing.device.permitted()
                };
                owing.device.wakes(plane, sends).await;
                owing
                    .sent_each_once(&format!("{plane:?}, wake {wake}"))
                    .await;
                assert_eq!(epoch(&owing.device.member, &owing.group), before + 1);
                owing.device.passes(HOUR_MS);
            }
        }
    }
}

/// A burst whose window has no room for a first send begins none, and the
/// next that has sends each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_ios_window_declines_an_eviction_with_zero_frames_and_the_next_hold_with_room_sends_it(
) {
    let owing = Owing::one_of_each().await;
    let within = |window| BackgroundSends {
        window: Some(window),
        ..owing.device.permitted()
    };
    owing
        .device
        .wakes(
            Plane::Burst,
            within(FIRST_SEND_ROOM.saturating_sub(Duration::from_secs(1))),
        )
        .await;
    owing.still_owes_all("a burst with no room").await;

    // The engine schedules an eviction it was declined again, seconds on.
    owing.device.passes(MINUTE_MS);
    owing.device.wakes(Plane::Burst, within(ROOM)).await;
    owing.sent_each_once("a burst with room").await;
}

// ── The user ends background sends ───────────────────────────────────────────

/// The user's end lands after a wake read its permission, while another hold
/// has the session. Once that one is over the wake sends nothing it was
/// permitted to; asked anew, it sends each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_latch_that_lands_while_a_hold_waits_for_the_host_sends_nothing() {
    for plane in PLANES {
        let owing = Owing::one_of_each().await;
        let device = &owing.device;
        let asked = device.permitted();
        lands_while_waiting(device.member.host(), device.wakes(plane, asked), || {
            device.latch.end();
        })
        .await;
        assert!(asked.epoch != device.latch.epoch(), "premise");
        owing
            .still_owes_all(&format!("{plane:?}, ended as it waited"))
            .await;

        device.passes(MINUTE_MS);
        device.wakes(Plane::Service, device.permitted()).await;
        owing.sent_each_once(&format!("{plane:?}, control")).await;
    }

    // A burst's maintenance waits for the session by itself.
    let owing = Owing::one_of_each().await;
    let device = &owing.device;
    device.opens_a_burst(device.not_permitted()).await;
    let epoch = device.latch.epoch();
    lands_while_waiting(
        device.member.host(),
        device.core.run_burst_maintenance(true, epoch),
        || {
            device.latch.end();
        },
    )
    .await;
    owing.still_owes_all("maintenance ended as it waited").await;
    device
        .core
        .run_burst_maintenance(true, device.latch.epoch())
        .await;
    assert_eq!(
        owing.sent(),
        [0, 1, 1],
        "control: the same burst's maintenance did not send what it owes"
    );
}

/// An admin of two circles, in the order its holds visit them.
struct TwoCircles {
    device: Device,
    leaver: CircleMember,
    circles: [(GroupId, Wire); 2],
}

impl TwoCircles {
    async fn new() -> Self {
        let device = Device::new();
        let leaver = CircleMember::new();
        let mut circles = Vec::new();
        for _ in 0..2 {
            let relay = Wire::start().await;
            let group = found_circle(&device.member, &[&leaver], &[relay.url()]).await;
            circles.push((group, relay));
        }
        let visited = device
            .member
            .host()
            .reading()
            .await
            .expect("the session reads")
            .live_group_ids()
            .unwrap_or_else(|_| panic!("the circles are listed"));
        circles.sort_by_key(|(group, _)| visited.iter().position(|held| held == group));
        let circles =
            <[(GroupId, Wire); 2]>::try_from(circles).unwrap_or_else(|_| panic!("two circles"));
        let live: Vec<_> = circles
            .iter()
            .map(|(group, relay)| (group, relay))
            .collect();
        device.goes_live_and_away(&live).await;
        Self {
            device,
            leaver,
            circles,
        }
    }

    /// The leaver's departure from circle `at` is taken in, and its eviction
    /// due.
    async fn owes_an_eviction(&self, at: usize) {
        let group = &self.circles[at].0;
        let leave = self
            .leaver
            .circle
            .propose_leave(group)
            .await
            .expect("the member proposes its leave")
            .expect("a first leave in this epoch proposes");
        make_a_departure_due(&self.device.member, group, &leave).await;
    }

    /// How many changes each circle's relay was written.
    fn changes(&self) -> [usize; 2] {
        [0, 1].map(|at| self.circles[at].1.changes().len())
    }

    fn lists_the_leaver(&self, at: usize) -> bool {
        roster(&self.device.member, &self.circles[at].0).contains(&self.leaver.pubkey_hex())
    }

    /// From here on `relay` ends the user's permission when it is handed a
    /// change, before it answers `verdict`.
    fn ends_at(&self, relay: &Wire, verdict: impl Fn() -> Verdict + Send + Sync + 'static) {
        let latch = Arc::clone(&self.device.latch);
        relay.behind.on_publish(move |_| {
            latch.end();
            verdict()
        });
    }
}

/// Sharing is turned off while a permitted hold runs: it is sending one
/// circle's stored change again when its relay reads the end, and the
/// eviction the next circle owes is not sent, by it nor by the next hold,
/// which is not permitted. Left on, the same hold sends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_background_hold_sends_an_owed_eviction_after_sharing_is_turned_off() {
    for plane in [Plane::Service, Plane::Burst] {
        for turned_off in [true, false] {
            let two = TwoCircles::new().await;
            let (device, [(first, resends), _]) = (&two.device, &two.circles);
            resends.behind.on_publish(|_| Verdict::HangUp);
            let made = device
                .member
                .circle
                .admin_handoff_driven(first, &two.leaver.keys.public_key())
                .await
                .expect("the change is asked for");
            assert_eq!(made.status, EvolutionStatus::Unresolved, "premise");
            device.passes(MINUTE_MS);
            two.owes_an_eviction(1).await;
            assert_eq!(two.changes(), [1, 0], "premise");
            if turned_off {
                two.ends_at(resends, || Verdict::Keep);
            } else {
                resends.behind.on_publish(|_| Verdict::Keep);
            }

            let asked = device.permitted();
            device.wakes(plane, asked).await;
            assert_eq!(
                (two.changes()[0], asked.epoch != device.latch.epoch()),
                (2, turned_off),
                "{plane:?}, premise: the hold ran, and whether its permission ended in it"
            );
            assert_eq!(
                (two.changes()[1], two.lists_the_leaver(1)),
                (usize::from(!turned_off), turned_off),
                "{plane:?}, turned off {turned_off}: of an eviction owed"
            );

            if turned_off {
                for _ in 0..2 {
                    device.passes(MINUTE_MS);
                    device.wakes(plane, device.not_permitted()).await;
                    assert!(
                        two.changes() == [2, 0] && two.lists_the_leaver(1),
                        "{plane:?}: an eviction left after sharing was turned off"
                    );
                }
            }
        }
    }
}

/// How long `call` took on `device`'s uptime, the clock its holds measure
/// their windows on.
async fn took(device: &Device, call: impl Future<Output = ()>) -> Duration {
    let began = device.member.clocks.elapsed();
    call.await;
    device.member.clocks.elapsed().saturating_sub(began)
}

/// The app comes back, or the user ends the sends, while a background hold
/// waits on a silent relay. The hold finishes that one attempt and begins no
/// other: it gives the session up within the time of one, with the second
/// circle's relay asked nothing — in its advances, and in its maintenance.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_mid_pass_returns_the_background_drive_within_one_change_budget() {
    for plane in [Plane::Service, Plane::Burst] {
        let two = TwoCircles::new().await;
        let device = &two.device;
        for (at, (_, relay)) in two.circles.iter().enumerate() {
            two.owes_an_eviction(at).await;
            two.ends_at(relay, || Verdict::KeepSilently);
        }
        let asked = device.permitted();
        let wait = took(device, async {
            if plane == Plane::Burst {
                device.opens_a_burst(asked).await;
            } else {
                device.wakes(plane, asked).await;
            }
        })
        .await;
        assert_eq!(
            two.changes(),
            [1, 0],
            "{plane:?}: a send was begun after the first was overtaken"
        );
        assert!(
            wait <= FIRST_SEND_ROOM,
            "{plane:?}: the hold outlived one attempt"
        );

        for (_, relay) in &two.circles {
            relay.behind.on_publish(|_| Verdict::Keep);
        }
        device.passes(HOUR_MS);
        device.wakes(Plane::Service, device.permitted()).await;
        assert_eq!(two.changes(), [2, 1], "{plane:?}, control");
    }

    a_confirmed_tail_is_left_once_the_first_was_overtaken().await;
    a_maintenance_pass_is_left_once_its_package_was_overtaken().await;
}

/// Two circles each carry a confirmed change that one of their relays never
/// answered for, and is due again.
async fn a_confirmed_tail_is_left_once_the_first_was_overtaken() {
    let device = Device::new();
    let other = CircleMember::new();
    let (mut tails, mut relays, mut groups) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..2 {
        let (takes, silent) = (Wire::start().await, Wire::start().await);
        silent.behind.on_publish(|_| Verdict::HangUp);
        let group = found_circle(&device.member, &[&other], &[takes.url(), silent.url()]).await;
        let made = device
            .member
            .circle
            .admin_handoff_driven(&group, &other.keys.public_key())
            .await
            .expect("the change is asked for");
        assert!(
            made.status == EvolutionStatus::Confirmed
                && staged(&device.member, &group).await.is_none()
                && records_of(&device.member, &group).await.len() == 1,
            "premise: confirmed, and a relay is owed it"
        );
        relays.push(takes);
        tails.push(silent);
        groups.push(group);
    }
    let written = || {
        tails
            .iter()
            .map(|relay| relay.changes().len())
            .sum::<usize>()
    };
    let before = written();
    for relay in &tails {
        let latch = Arc::clone(&device.latch);
        relay.behind.on_publish(move |_| {
            latch.end();
            Verdict::KeepSilently
        });
    }
    device.passes(HOUR_MS);
    let asked = device.permitted();
    let wait = took(&device, device.wakes(Plane::Service, asked)).await;
    assert_eq!(
        written() - before,
        1,
        "of two confirmed changes due again, not the first alone was sent"
    );
    assert!(wait <= FIRST_SEND_ROOM, "the hold outlived one attempt");

    for relay in &tails {
        relay.behind.on_publish(|_| Verdict::Keep);
    }
    device.passes(HOUR_MS);
    device.wakes(Plane::Service, device.permitted()).await;
    assert_eq!(written() - before, 3, "control: both are due");
}

/// A burst's maintenance owes a package and a Welcome, and the account's
/// relay never answers for the package.
async fn a_maintenance_pass_is_left_once_its_package_was_overtaken() {
    let owing = Owing::one_of_each().await;
    let device = &owing.device;
    device.opens_a_burst(device.not_permitted()).await;
    let latch = Arc::clone(&device.latch);
    owing.account.behind.on_publish(move |_| {
        latch.end();
        Verdict::KeepSilently
    });
    let maintenance = device
        .core
        .run_burst_maintenance(true, device.latch.epoch());
    let wait = took(device, maintenance).await;
    assert_eq!(
        owing.sent(),
        [0, 1, 0],
        "a Welcome left after the package's send was overtaken, or no package did"
    );
    assert!(
        wait <= FIRST_SEND_ROOM,
        "the maintenance outlived one attempt"
    );

    owing.account.behind.on_publish(|_| Verdict::Keep);
    device.passes(MINUTE_MS);
    device
        .core
        .run_burst_maintenance(true, device.latch.epoch())
        .await;
    assert_eq!(owing.sent()[2], 1, "control: the Welcome is owed");
}

// ── A burst's order ──────────────────────────────────────────────────────────

/// A `KeyPackage` is due and one of the account's relays is silent: the
/// burst's open asks neither for it, its location goes first, and only the
/// maintenance after it meets that relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_sends_its_location_before_any_key_package_frame() {
    let (circle, answers, silent) = (
        Wire::start().await,
        Wire::start().await,
        Wire::start().await,
    );
    answers.behind.serve_kept();
    let device = Device::new();
    let other = CircleMember::new();
    let group = found_circle(&device.member, &[&other], &[circle.url()]).await;
    device.goes_live_and_away(&[(&group, &circle)]).await;
    device.owes_a_package(&[&answers, &silent]).await;
    silent.behind.on_publish(|_| Verdict::KeepSilently);
    // Maintenance passes are spaced.
    device.passes(MINUTE_MS);
    let packages = || [&answers, &silent].map(|relay| relay.sent(KEY_PACKAGE).len());

    let sends = device.permitted();
    device.opens_a_burst(sends).await;
    assert_eq!(packages(), [1, 1], "the open sent a package");
    let sealed = device
        .member
        .circle
        .seal_location_driven(
            &group,
            &LocationMessage::new(51.5, -0.12),
            DriveMode::FinishOnly,
            sends.epoch,
        )
        .await
        .expect("the send is answered");
    assert!(
        matches!(
            sealed.seal,
            LocationSeal::Sealed {
                publish: LocationPublish::Accepted,
                ..
            }
        ) && circle.sent(Kind::MlsGroupMessage).len() == 1,
        "the burst's location was not sent"
    );
    assert_eq!(packages(), [1, 1], "a package went before the location");

    device.core.run_burst_maintenance(true, sends.epoch).await;
    assert_eq!(packages(), [2, 2], "control: the package was due");
}

// ── A change the user asked for ──────────────────────────────────────────────

/// Why a wake may begin no change: not permitted to send, or with a window
/// that has no room for a first send.
fn may_not(device: &Device) -> [BackgroundSends; 2] {
    [
        device.not_permitted(),
        BackgroundSends {
            window: Some(FIRST_SEND_ROOM.saturating_sub(Duration::from_secs(1))),
            ..device.permitted()
        },
    ]
}

/// A change whose relay could not be reached is kept by every hold that may
/// not send: neither sent nor undone, and the same bytes throughout. A hold
/// that may send, once the relay's wait is over, sends those bytes, once, and
/// the circle has the change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_change_that_reached_no_relay_is_held_then_sent_by_the_next_hold_that_may_send_and_never_rolled_back(
) {
    for plane in PLANES {
        for why in 0..2 {
            let circle = Wire::start().await;
            let device = Device::new();
            let admin = &device.member;
            let other = CircleMember::new();
            let group = found_circle(admin, &[&other], &[circle.url()]).await;
            device.goes_live_and_away(&[(&group, &circle)]).await;
            let before = epoch(admin, &group);
            let _ = circle.open.send(false);
            let made = admin
                .circle
                .admin_handoff_driven(&group, &other.keys.public_key())
                .await
                .expect("the change is asked for");
            assert_eq!(made.status, EvolutionStatus::Unresolved, "premise");
            let _ = circle.open.send(true);
            let asked = recorded(admin, &group).await;

            for _ in 0..3 {
                device.passes(HOUR_MS);
                device.wakes(plane, may_not(&device)[why]).await;
                assert!(
                    circle.changes().is_empty(),
                    "{plane:?}: a hold that may not send sent a change for the first time"
                );
                assert!(
                    recorded(admin, &group).await == asked && epoch(admin, &group) == before,
                    "{plane:?}: a change no relay was sent was undone, made anew or applied"
                );
            }

            device.passes(HOUR_MS);
            let sends = match plane {
                // The sweep's control is the service's drive.
                Plane::Service | Plane::Sweep => Plane::Service,
                Plane::Burst => Plane::Burst,
            };
            device.wakes(sends, device.permitted()).await;
            let sent = circle.changes();
            assert!(
                sent.len() == 1 && sent[0] == asked,
                "{plane:?}: the change was not sent once, as it was made"
            );
            assert!(
                epoch(admin, &group) == before + 1 && staged(admin, &group).await.is_none(),
                "{plane:?}: the acknowledged change was not applied"
            );
            let _ = takes_in(&other, &group, &sent).await;
            assert!(
                epoch(&other, &group) == before + 1,
                "{plane:?}: the circle did not follow the change"
            );
        }
    }
}

/// The one change `member` keeps staged and recorded for `group`, as a relay
/// is sent it.
async fn recorded(member: &CircleMember, group: &GroupId) -> Event {
    let records = records_of(member, group).await;
    assert!(
        records.len() == 1 && staged(member, group).await.is_some(),
        "the change does not stand staged and recorded"
    );
    serde_json::from_slice(&records[0].request().message.payload).expect("a signed event")
}

// ── A change queued behind an unsettled commit ───────────────────────────────

/// Bob, an admin beside Alice, has a change queued: he asked for it while a
/// commit of hers was not settled. No hold of his has met it since.
struct Queued {
    bob: Device,
    alice: CircleMember,
    carol: CircleMember,
    group: GroupId,
    circle: Wire,
    /// How many changes the relay had been written by then.
    before: usize,
}

impl Queued {
    async fn a_removal() -> Self {
        let circle = Wire::start().await;
        let (alice, carol, bob) = (CircleMember::new(), CircleMember::new(), Device::new());
        let group = found_circle(&alice, &[&bob.member, &carol], &[circle.url()]).await;
        make_admins(
            &alice,
            &[&bob.member, &carol],
            &group,
            &circle.behind,
            &[&bob.member],
        )
        .await;
        bob.goes_live_and_away(&[(&group, &circle)]).await;
        let mut fx = Self {
            bob,
            alice,
            carol,
            group,
            circle,
            before: 0,
        };
        fx.bob_updates_himself().await;
        fx.an_unsettled_commit("one").await;
        let asked = fx
            .bob
            .member
            .circle
            .remove_members_driven(&fx.group, &[fx.carol.pubkey_hex()])
            .await
            .expect("the removal is asked for");
        fx.premise_queued(asked.status);
        fx
    }

    /// Bob makes the self-update a joiner owes, so that no later wake does.
    async fn bob_updates_himself(&self) {
        let bob = &self.bob.member;
        bob.host().mark_caught_up(&self.group);
        let before = self.circle.changes().len();
        for _ in 0..8 {
            self.bob.passes(3 * MINUTE_MS);
            let _ = bob.circle.drive_foreground(0).await.expect("a hold");
            if self.circle.changes().len() > before {
                break;
            }
        }
        let made = self.circle.changes().split_off(before);
        assert_eq!(made.len(), 1, "premise: bob made his self-update");
        for member in [&self.alice, &self.carol] {
            let _ = takes_in(member, &self.group, &made).await;
        }
        assert!(
            epoch(&self.alice, &self.group) == epoch(bob, &self.group),
            "premise: the circle followed it"
        );
    }

    /// Alice renames the circle, and Bob has taken that in and not settled it.
    async fn an_unsettled_commit(&mut self, name: &str) {
        let before = self.circle.changes().len();
        let mut drive = self.alice.host().drive().await.expect("a hold");
        let made = drive
            .send_host_change(SendIntent::UpdateGroupData {
                group_id: self.group.clone(),
                name: Some(name.to_owned()),
                description: None,
            })
            .await;
        assert!(matches!(made, Ok(Ok(_))), "alice's change is asked for");
        drop(drive);
        let sent = self.circle.changes().split_off(before);
        assert_eq!(sent.len(), 1, "premise: alice made one commit");
        let _ = self
            .bob
            .member
            .circle
            .ingest_for_test(&sent[0])
            .await
            .expect("bob takes the commit in");
        self.before = self.circle.changes().len();
    }

    fn premise_queued(&self, status: EvolutionStatus) {
        assert_eq!(status, EvolutionStatus::Queued, "premise");
        assert!(
            self.sent().is_empty() && queued(&self.bob.member, &self.group) == 1,
            "premise: queued, and nothing was sent"
        );
    }

    /// The changes the relay was written since.
    fn sent(&self) -> Vec<Event> {
        self.circle.changes().split_off(self.before)
    }

    fn lists_carol(&self) -> bool {
        roster(&self.bob.member, &self.group).contains(&self.carol.pubkey_hex())
    }

    /// The removal was made and sent, once, and Alice applies it.
    async fn the_removal_was_made(&self, by: &str) {
        let sent = self.sent();
        assert!(
            sent.len() == 1 && !self.lists_carol(),
            "{by}: the queued removal was not made, once"
        );
        assert_eq!(
            queued(&self.bob.member, &self.group),
            0,
            "{by}: queued still"
        );
        let _ = takes_in(&self.alice, &self.group, &sent).await;
        assert!(
            epoch(&self.alice, &self.group) == epoch(&self.bob.member, &self.group)
                && !roster(&self.alice, &self.group).contains(&self.carol.pubkey_hex()),
            "{by}: the circle did not apply the removal"
        );
    }

    /// Ends Bob's process, does `between` to his stores, and starts another.
    async fn bob_restarts(self, between: impl FnOnce(&ClosedMember)) -> Self {
        let closed = self.bob.ends().await;
        between(&closed);
        let bob = Device::over(closed);
        Self { bob, ..self }
    }
}

/// `member`'s MLS store, opened beside its own handle.
fn mls_store(dir: &std::path::Path) -> rusqlite::Connection {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(dir);
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
}

/// How many changes `member`'s engine keeps queued for `group`.
fn queued(member: &CircleMember, group: &GroupId) -> i64 {
    mls_store(member.dir.path())
        .query_row(
            "SELECT COUNT(*) FROM cgka_queued_outbound WHERE group_id = ?1",
            [group.as_slice()],
            |row| row.get(0),
        )
        .expect("the queue is read")
}

/// A queued change stays queued through every wake that may not send, which
/// leaves nothing of it staged or recorded and follows the circle all the
/// same. The next wake that may send makes it, with no wait passed since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_change_stays_queued_through_a_hold_that_may_not_send() {
    for plane in PLANES {
        for why in 0..2 {
            let fx = Queued::a_removal().await;
            let (bob, group) = (&fx.bob.member, &fx.group);
            for _ in 0..3 {
                fx.bob.passes(MINUTE_MS);
                fx.bob.wakes(plane, may_not(&fx.bob)[why]).await;
                assert!(
                    fx.sent().is_empty() && queued(bob, group) == 1 && fx.lists_carol(),
                    "{plane:?}: a hold that may not send made the change, or dropped it"
                );
                assert!(
                    staged(bob, group).await.is_none() && records_of(bob, group).await.is_empty(),
                    "{plane:?}: something of the change is left staged or recorded"
                );
                assert!(
                    epoch(bob, group) == epoch(&fx.alice, group),
                    "{plane:?}: the device does not follow its circle"
                );
            }
            fx.bob.wakes(plane, fx.bob.permitted()).await;
            fx.the_removal_was_made(&format!("{plane:?}")).await;
        }
    }
}

/// A change queued when the process died is made by the first hold that may
/// send, whichever plane's it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_change_survives_a_restart_and_is_made_by_the_first_hold_that_may_send() {
    for plane in PLANES {
        let fx = Queued::a_removal().await.bob_restarts(|_| ()).await;
        if plane == Plane::Burst {
            fx.bob.goes_live_and_away(&[(&fx.group, &fx.circle)]).await;
        }
        fx.bob.passes(MINUTE_MS);
        assert!(
            queued(&fx.bob.member, &fx.group) == 1 && fx.sent().is_empty(),
            "premise: the open made nothing of it and lost nothing"
        );
        fx.bob.wakes(plane, fx.bob.permitted()).await;
        fx.the_removal_was_made(&format!("{plane:?}")).await;
    }
}

// ── A store an earlier version wrote ─────────────────────────────────────────

/// Has the stores read as an earlier version's: the one pass an upgrade
/// makes not made yet.
fn as_an_earlier_version_left_it(stores: &ClosedMember) {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let store = rusqlite::Connection::open(
        stores
            .dir
            .path()
            .join(haven_core::circle::CIRCLES_DB_FILENAME),
    )
    .expect("the circle store opens");
    let gone = store
        .execute(
            "DELETE FROM user_settings WHERE key = 'mdk_v024_upgraded'",
            [],
        )
        .expect("the mark is cleared");
    assert_eq!(gone, 1, "premise: the store was marked upgraded");
}

/// An upgrade drops the change it finds queued and tells its circle. A change
/// queued after that is the engine's to make: no later open drops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgraded_store_drops_its_queued_changes_once_and_never_again() {
    let fx = Queued::a_removal().await;
    let told = |fx: &Queued| fx.bob.member.circle.change_notice(&fx.group).notes;
    let mut fx = fx.bob_restarts(as_an_earlier_version_left_it).await;
    assert!(
        queued(&fx.bob.member, &fx.group) == 0 && told(&fx) == [ChangeNote::QueuedRemovalDropped],
        "a change found queued at the upgrade was kept, or dropped with nothing said"
    );

    fx.bob.passes(MINUTE_MS);
    fx.bob.wakes(Plane::Service, fx.bob.not_permitted()).await;
    fx.an_unsettled_commit("two").await;
    let asked = fx
        .bob
        .member
        .circle
        .remove_members_driven(&fx.group, &[fx.carol.pubkey_hex()])
        .await
        .expect("the removal is asked for again");
    fx.premise_queued(asked.status);
    for _ in 0..2 {
        fx = fx.bob_restarts(|_| ()).await;
        assert_eq!(
            queued(&fx.bob.member, &fx.group),
            1,
            "a change queued after the upgrade was dropped by a later open"
        );
    }
    fx.bob.passes(MINUTE_MS);
    fx.bob.wakes(Plane::Service, fx.bob.permitted()).await;
    fx.the_removal_was_made("the service").await;
}

/// A background plane is the first to open an upgraded store: what it finds
/// queued is gone when the open returns, which has dialled no relay, and no
/// wake that may send writes a relay any of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upgraded_store_opened_by_a_background_plane_has_its_stale_rows_gone_before_any_adapter_call(
) {
    for plane in PLANES {
        let fx = Queued::a_removal().await;
        let dialled = fx.circle.front.connections();
        let fx = fx.bob_restarts(as_an_earlier_version_left_it).await;
        assert_eq!(
            (
                queued(&fx.bob.member, &fx.group),
                fx.circle.front.connections()
            ),
            (0, dialled),
            "{plane:?}: a stale change outlived the open, or the open dialled the relay"
        );
        if plane == Plane::Burst {
            fx.bob.goes_live_and_away(&[(&fx.group, &fx.circle)]).await;
        }
        for _ in 0..3 {
            fx.bob.passes(MINUTE_MS);
            fx.bob.wakes(plane, fx.bob.permitted()).await;
            assert!(
                fx.sent().is_empty() && fx.lists_carol(),
                "{plane:?}: a change dropped at the upgrade was made all the same"
            );
        }
        assert!(
            epoch(&fx.bob.member, &fx.group) == epoch(&fx.alice, &fx.group),
            "{plane:?}: the device does not follow its circle"
        );
    }
}

// ── What a day of declines costs ─────────────────────────────────────────────

/// How many commits `member`'s engine keeps rows of for `group`.
fn commit_rows(member: &CircleMember, group: &GroupId) -> i64 {
    // `OPENMLS_CONTENT_COMMIT` in `storage-sqlite`
    // (`protocol/storage/messages.rs`).
    const COMMIT: i64 = 1;
    mls_store(member.dir.path())
        .query_row(
            "SELECT COUNT(*) FROM cgka_messages WHERE group_id = ?1 AND openmls_content = ?2",
            rusqlite::params![group.as_slice(), COMMIT],
            |row| row.get(0),
        )
        .expect("the rows are read")
}

/// A queued change meets a day of wakes that may not send: the sharing
/// service's drive at every location tick and the catch-up sweep at its
/// period. Each time a wake drains the circle the change is staged and undone
/// at most once, leaving one row the engine does not prune (tracker
/// `T-RECEIVE-ONLY-ADVANCE`), and the change is still made by the first wake
/// that may send.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_day_of_wakes_that_may_not_send_declines_a_queued_change_at_most_once_a_drain() {
    // `kLocationUpdateInterval`, and `haven.background_catchup`'s period.
    const TICK_MIN: u64 = 2;
    const SWEEP_MIN: u64 = 15;
    // A sweep drains what it is owed, and advances every circle as it closes.
    const WAKES: [(Plane, i64); 2] = [(Plane::Service, 1), (Plane::Sweep, 2)];
    let fx = Queued::a_removal().await;
    let (bob, group) = (&fx.bob.member, &fx.group);
    let first = commit_rows(bob, group);
    let (mut rows, mut swept) = (first, 0);
    for tick in 1..=24 * 60 / TICK_MIN {
        fx.bob.passes(TICK_MIN * MINUTE_MS);
        let due = tick * TICK_MIN / SWEEP_MIN > swept;
        for (plane, drains) in WAKES {
            if plane == Plane::Sweep && !due {
                continue;
            }
            swept += u64::from(plane == Plane::Sweep);
            fx.bob.wakes(plane, fx.bob.not_permitted()).await;
            let now = commit_rows(bob, group);
            assert!(
                now - rows <= drains,
                "{plane:?}: a wake staged the change more than once a drain"
            );
            rows = now;
        }
    }
    assert_eq!(swept, 24 * 60 / SWEEP_MIN, "premise: a day of sweeps");
    assert!(rows > first, "premise: the wakes met the change");
    assert!(
        fx.sent().is_empty() && queued(bob, group) == 1,
        "a day of wakes that may not send made the change, or dropped it"
    );
    fx.bob.wakes(Plane::Service, fx.bob.permitted()).await;
    fx.the_removal_was_made("the first that may send").await;
}
