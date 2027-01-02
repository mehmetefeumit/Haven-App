//! Pressing Leave stops sharing at once, whatever else is pending; the leave
//! proposal is sent again byte for byte within an epoch and minted again by
//! the engine for a new one; and the leave ends at a bound measured from the
//! instant it was asked for.
//!
//! Real MDK engines over `SQLCipher` stores, driven through the circle API.
//! Every relay is a loopback one the test scripts, and a leave's instants are
//! the ones each call is given.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod helpers;

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cgka_traits::transport_adapter::OutboundFanout;
use futures::FutureExt as _;
use haven_core::circle::{
    CircleError, CircleManager, CircleStorage, DriveHold, CIRCLES_DB_FILENAME,
};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, SendIntent};
use haven_core::nostr::mls::{ChangeNote, CommitNotes as _};
use haven_core::relay::fanout::{
    EvolutionStatus, LeaveStatus, LocationSeal, RecoveryCause, SendHeld, LEAVE_BOUND_MS,
};
use haven_core::relay::runtime_transport::{BackgroundSends, DriveMode, SendsLatch};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{RelayManager, VerifiedEvent};
use nostr::prelude::Event;

use helpers::drive::{
    epoch, eviction_due_in, finishes, lands_while_waiting, leave_of, make_a_departure_due, ngid,
    records_of, roster, sealed_by, staged, takes_in, HOUR_MS, MINUTE_MS, SECOND_MS,
};
use helpers::removals::store;
use helpers::stranded::{mls_db, split};
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log, found_circle, haven_core_lines,
    setup_circle, setup_circle_of, CircleMember, ClosedMember,
};

// ── The circle's relay ───────────────────────────────────────────────────────

/// A loopback relay that notes every event it is offered, kept or not.
struct Wire {
    relay: ScriptedRelay,
    offered: Arc<Mutex<Vec<Event>>>,
}

impl Wire {
    /// A relay that keeps what it is sent.
    fn start() -> Self {
        let wire = Self {
            relay: ScriptedRelay::start(),
            offered: Arc::default(),
        };
        wire.says(|| Verdict::Keep);
        wire
    }

    /// What the relay makes of every event from here on.
    fn says(&self, verdict: impl Fn() -> Verdict + Send + Sync + 'static) {
        let offered = Arc::clone(&self.offered);
        self.relay.on_publish(move |event| {
            offered.lock().expect("the log").push(event.clone());
            verdict()
        });
    }

    /// The relay takes an event and its connection ends with no answer: it
    /// may hold the event.
    fn goes_silent(&self) {
        self.says(|| Verdict::HangUp);
    }

    /// What the relay was offered since this was last asked.
    fn offered(&self) -> Vec<Event> {
        std::mem::take(&mut *self.offered.lock().expect("the log"))
    }
}

/// Only a location carries an expiration.
fn is_location(event: &Event) -> bool {
    event.tags.expiration().is_some()
}

// ── What a member does ───────────────────────────────────────────────────────

fn fix() -> LocationMessage {
    LocationMessage::new(48.85, 2.35)
}

/// What a location asked of `member` in a hold of `mode` is answered: the
/// event sent, or what held it.
async fn seal(member: &CircleMember, group: &GroupId, mode: DriveMode) -> Result<Event, SendHeld> {
    seal_under(member, group, mode, 0).await
}

/// [`seal`] under `token`, the sends' epoch the caller read.
async fn seal_under(
    member: &CircleMember,
    group: &GroupId,
    mode: DriveMode,
    token: u64,
) -> Result<Event, SendHeld> {
    let asked = member
        .circle
        .seal_location_driven(group, &fix(), mode, token)
        .await
        .expect("the seal runs");
    match asked.seal {
        LocationSeal::Sealed { event, .. } => Ok(*event.expect("premise: the sealed event")),
        LocationSeal::Deferred(held) => Err(held),
        LocationSeal::Stopped => panic!("the seal was stopped"),
    }
}

/// Whether a location asked of `member` now is held by the leave, in the app
/// in front and in a call that may make nothing new.
async fn held_as_leaving(member: &CircleMember, group: &GroupId) -> bool {
    matches!(
        seal(member, group, DriveMode::Full).await,
        Err(SendHeld::Leaving)
    ) && matches!(
        seal(member, group, DriveMode::FinishOnly).await,
        Err(SendHeld::Leaving)
    )
}

/// Why `member` cannot share, as its circle's card reads it in front of the
/// user and behind.
async fn causes(member: &CircleMember, group: &GroupId) -> [Option<RecoveryCause>; 2] {
    let read = |foreground| async move {
        member
            .circle
            .circle_recovery_for_test(group, foreground)
            .await
            .expect("the circle is read")
    };
    [read(true).await, read(false).await]
}

const LEAVING: [Option<RecoveryCause>; 2] =
    [Some(RecoveryCause::Leaving), Some(RecoveryCause::Leaving)];

/// `member` presses Leave at `now_ms`.
async fn press(member: &CircleMember, group: &GroupId, now_ms: u64) -> LeaveStatus {
    member
        .circle
        .leave_circle_driven(group, now_ms)
        .await
        .expect("the leave is accepted")
        .status
}

/// `member`'s leave is carried on at `now_ms` by the app in front.
async fn carried_on(member: &CircleMember, group: &GroupId, now_ms: u64) -> LeaveStatus {
    member
        .circle
        .resume_leave_driven(group, now_ms, DriveHold::Foreground)
        .await
        .expect("the leave carries on")
        .status
}

/// `member`'s leave is carried on by the app in front, each time past the
/// engine's window and every relay's wait, until it reads proposed or the
/// drives run out: the caller asserts which.
async fn carried_until_proposed(
    member: &CircleMember,
    group: &GroupId,
    now_ms: u64,
) -> LeaveStatus {
    let mut status = LeaveStatus::Pending;
    for _ in 0..6 {
        driven(member, now_ms).await;
        status = carried_on(member, group, now_ms).await;
        if status == LeaveStatus::Proposed {
            break;
        }
    }
    status
}

/// The app in front drives `member`'s session at `now_ms`, every relay's
/// retry wait past.
async fn driven(member: &CircleMember, now_ms: u64) {
    member.clocks.advance(Duration::from_millis(HOUR_MS));
    let _ = member
        .circle
        .drive_foreground(now_ms)
        .await
        .expect("the foreground drives");
}

/// Whether `member` still lists `group`.
fn listed(member: &CircleMember, group: &GroupId) -> bool {
    member.circle.get_circle(group).expect("read").is_some()
}

/// A commit of `member`'s own its one relay, `wire`, was sent and never
/// answered for: it stays pending. The commit as it was offered.
async fn stages_a_commit(member: &CircleMember, group: &GroupId, wire: &Wire) -> Event {
    wire.goes_silent();
    let _ = wire.offered();
    let asked = member
        .host()
        .drive()
        .await
        .expect("a hold")
        .send_host_change(SendIntent::SelfUpdate {
            group_id: group.clone(),
        })
        .await;
    assert!(matches!(asked, Ok(Ok(_))), "the commit is asked for");
    assert!(
        staged(member, group).await.is_some(),
        "premise: the commit is pending",
    );
    let mut sent = wire.offered();
    assert_eq!(sent.len(), 1, "premise: the commit was sent once");
    sent.remove(0)
}

/// `member`'s MLS store, opened beside its live session.
fn mls_store(member: &CircleMember) -> rusqlite::Connection {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
}

/// How many changes the engine of `member` holds queued.
fn queued(member: &CircleMember) -> i64 {
    mls_store(member)
        .query_row("SELECT count(*) FROM cgka_queued_outbound", [], |row| {
            row.get(0)
        })
        .expect("the queue is counted")
}

/// A member of a circle of two on a relay that never answers, who pressed
/// Leave at 0, and whose process ended after the engine recorded the request
/// and before the record of its proposal was written: no relay is owed it.
async fn a_request_without_its_record() -> (CircleMember, CircleMember, GroupId, Wire) {
    let wire = Wire::start();
    let (admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    wire.goes_silent();
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Pending);
    let gone = mls_store(&member)
        .execute("DELETE FROM cgka_outbound_fanout", [])
        .expect("the record goes");
    assert_eq!(gone, 1, "premise: the proposal had its record");
    let member = member.reopen();
    assert!(
        records_of(&member, &group).await.is_empty()
            && member
                .host()
                .reading()
                .await
                .expect("the session reads")
                .leave_in_progress(&group)
                .unwrap_or_else(|_| panic!("the request is read")),
        "premise: the request stands and no record of it does",
    );
    let _ = wire.offered();
    (admin, member, group, wire)
}

// ── A departure due on a member ──────────────────────────────────────────────

/// A circle of four whose member 1 has left and whose eviction of that member
/// is due on `device`.
struct DepartureDue {
    gone: CircleMember,
    device: CircleMember,
    witness: CircleMember,
    /// The proposal member 1 left by.
    leave: Event,
    group: GroupId,
    wire: Wire,
    /// What ends the sends of `device`'s process.
    latch: Arc<SendsLatch>,
}

/// Starts a process over `closed`'s stores whose sends `latch` ends.
fn opened_on(closed: ClosedMember, latch: &Arc<SendsLatch>) -> CircleMember {
    let ClosedMember { keys, dir, clocks } = closed;
    let circle = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        Arc::clone(latch),
        clocks.options(),
    )
    .expect("the member's stores open");
    CircleMember {
        circle: Arc::new(circle),
        keys,
        dir,
        clocks,
    }
}

async fn a_departure_due() -> DepartureDue {
    a_departure_due_in(false).await
}

/// [`a_departure_due`], in a circle `device`'s process was started to hold as
/// one whose routing id is another circle's too, if `collided`.
async fn a_departure_due_in(collided: bool) -> DepartureDue {
    let latch = Arc::<SendsLatch>::default();
    let device = opened_on(CircleMember::new().closed(), &latch);
    let wire = Wire::start();
    let members = vec![
        CircleMember::new(),
        CircleMember::new(),
        device,
        CircleMember::new(),
    ];
    let fx = setup_circle_of(members, &[wire.relay.url()]).await;
    let leave = leave_of(&fx, 1).await;
    let (_admin, mut others, group) = split(fx);
    let (gone, mut device, witness) = (others.remove(0), others.remove(0), others.remove(0));
    if collided {
        let notes = CircleStorage::new(&device.dir.path().join(CIRCLES_DB_FILENAME), None)
            .expect("the circle store opens");
        assert!(
            notes.note(&group, ChangeNote::RoutingCollision),
            "premise: the collision is noted",
        );
        device = opened_on(device.closed(), &latch);
    }
    make_a_departure_due(&device, &group, &leave).await;
    // Caught up, as a sweep or the live plane's end of stored events makes it.
    device.host().mark_caught_up(&group);
    DepartureDue {
        gone,
        device,
        witness,
        leave,
        group,
        wire,
        latch,
    }
}

impl DepartureDue {
    /// A background call's word that it may send, its token read now.
    fn permitted(&self) -> BackgroundSends {
        BackgroundSends {
            permitted: true,
            window: None,
            epoch: self.latch.epoch(),
        }
    }

    /// `call` is made while the session is held elsewhere, and the sends end
    /// while it waits.
    async fn ends_while_waiting<T>(&self, call: impl Future<Output = T>) -> T {
        lands_while_waiting(self.device.host(), call, || self.latch.end()).await
    }

    /// Whether nothing was made of the eviction: nothing stands staged or
    /// recorded, nothing was offered, and it is still owed.
    async fn still_due(&self) -> bool {
        staged(&self.device, &self.group).await.is_none()
            && records_of(&self.device, &self.group).await.is_empty()
            && self.wire.offered().is_empty()
            && eviction_due_in(&self.device, &self.group).await.is_some()
            && self.still_lists_the_member()
    }

    /// The engine's wait before it makes the eviction, which each try starts
    /// anew, passes.
    async fn falls_due_again(&self) {
        let wait = eviction_due_in(&self.device, &self.group)
            .await
            .expect("premise: the eviction is owed");
        self.device
            .clocks
            .step_the_window(Duration::from_millis(wait));
        assert_eq!(
            eviction_due_in(&self.device, &self.group).await,
            Some(0),
            "premise: the eviction is due",
        );
    }

    fn still_lists_the_member(&self) -> bool {
        roster(&self.device, &self.group).contains(&self.gone.pubkey_hex())
    }
}

// ── What the press holds ─────────────────────────────────────────────────────

/// From the instant Leave is pressed nothing of the circle is sealed or
/// sent, whatever its relay makes of the request — nothing, or a refusal of
/// any kind — in the app in front and in a call that may make nothing new,
/// after a drive and after a restart; the circle's card says it is being
/// left. A location sent just before is not sent after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_leave_stops_location_publishing_on_every_plane_immediately() {
    for answer in [None, Some("blocked: no"), Some("auth-required: who")] {
        let wire = Wire::start();
        let (_admin, mut others, group) = split(setup_circle(3, &[wire.relay.url()]).await);
        let member = others.remove(0);
        assert!(
            seal(&member, &group, DriveMode::Full).await.is_ok()
                && wire.offered().iter().filter(|e| is_location(e)).count() == 1,
            "premise: a location is sent before the leave",
        );

        wire.says(move || {
            answer.map_or(Verdict::HangUp, |refused| {
                Verdict::Refuse(refused.to_owned())
            })
        });
        assert_eq!(press(&member, &group, 0).await, LeaveStatus::Pending);
        assert!(
            held_as_leaving(&member, &group).await,
            "a location was sealed for a circle this device is leaving",
        );
        assert_eq!(causes(&member, &group).await, LEAVING);

        let member = member.reopen();
        assert!(
            held_as_leaving(&member, &group).await,
            "a restart ended the leave's hold on the circle's sharing",
        );
        assert_eq!(causes(&member, &group).await, LEAVING);
        driven(&member, HOUR_MS).await;
        assert!(
            held_as_leaving(&member, &group).await,
            "a drive ended the leave's hold on the circle's sharing",
        );
        let offered = wire.offered();
        assert!(
            !offered.is_empty() && !offered.iter().any(is_location),
            "a location left after Leave was pressed, or the leave itself never did",
        );
    }
}

/// A leave proposal no relay acknowledged is sent again as the same bytes:
/// the engine's own stored proposal, never a fresh one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_leave_proposal_is_redriven_byte_identical_in_a_quiet_circle() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    wire.goes_silent();
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Pending);
    let first = wire.offered();
    assert!(first.len() == 1, "premise: the proposal was sent once");

    let member = member.reopen();
    assert_eq!(
        carried_on(&member, &group, HOUR_MS).await,
        LeaveStatus::Pending
    );
    assert!(
        wire.offered().is_empty(),
        "premise: the relay is not due it yet"
    );
    wire.says(|| Verdict::Keep);
    driven(&member, LEAVE_BOUND_MS / 2).await;
    let again = carried_on(&member, &group, LEAVE_BOUND_MS / 2).await;
    let second = wire.offered();
    assert!(
        again == LeaveStatus::Proposed
            && second.len() == 1
            && second[0].as_json() == first[0].as_json(),
        "a leave proposal was sent again as anything but the bytes first sent",
    );
}

/// A leave pressed while a commit of this device's is pending stops sharing
/// at once, is not proposed while the circle cannot take one, and is
/// proposed once the commit is applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_pressed_while_a_commit_is_pending_stops_sharing_and_is_proposed_after_the_ack() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    let commit = stages_a_commit(&member, &group, &wire).await;
    let before = epoch(&member, &group);

    assert_eq!(
        press(&member, &group, 0).await,
        LeaveStatus::Pending,
        "a leave behind a pending commit was not accepted as pending",
    );
    assert!(
        member.circle.leave_intent_at(&group).expect("read") == Some(0)
            && held_as_leaving(&member, &group).await,
        "a leave behind a pending commit let the circle share",
    );
    assert!(
        wire.offered().iter().all(|sent| sent.id == commit.id)
            && staged(&member, &group).await.is_some(),
        "a leave was proposed behind a pending commit, or undid it",
    );

    wire.says(|| Verdict::Keep);
    member.clocks.advance(Duration::from_millis(HOUR_MS));
    let status = carried_until_proposed(&member, &group, HOUR_MS).await;
    let sent = wire.offered();
    assert!(
        status == LeaveStatus::Proposed
            && epoch(&member, &group) == before + 1
            && sent.len() == 2
            && sent[0].as_json() == commit.as_json(),
        "the leave was not proposed once the pending commit was applied",
    );
}

// ── A process that ends inside a leave ───────────────────────────────────────

/// A process that died after the engine recorded the leave and before its
/// proposal had a record still ends the leave: the engine proposes once per
/// epoch, so nothing more is sent at this one, and the leave ends at its
/// bound, measured from the press.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kill_between_the_leave_request_and_its_fanout_put_still_ends_the_leave() {
    let (_admin, member, group, wire) = a_request_without_its_record().await;

    let early = carried_on(&member, &group, LEAVE_BOUND_MS - SECOND_MS).await;
    assert!(
        early != LeaveStatus::Completed && held_as_leaving(&member, &group).await,
        "the leave ended before its bound, or let the circle share",
    );
    let ended = carried_on(&member, &group, LEAVE_BOUND_MS).await;
    assert!(
        ended == LeaveStatus::Completed && !listed(&member, &group),
        "a leave whose proposal a kill kept from its relays never ended",
    );
    assert!(
        wire.offered().is_empty(),
        "a second proposal was made in one epoch",
    );
}

/// A process that died right after the press was written, waiting for the
/// session or having marked the leave, leaves no engine trace of it; the
/// next process proposes it, and shares nothing before it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_killed_between_the_mark_and_the_proposal_is_reproposed_on_reopen() {
    for marked in [false, true] {
        let wire = Wire::start();
        let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
        let member = others.remove(0);
        {
            let rows = CircleStorage::new(&member.dir.path().join(CIRCLES_DB_FILENAME), None)
                .expect("the circle store opens");
            if marked {
                rows.mark_leave_intent(&group, 0, None).expect("marked");
            } else {
                assert!(rows.record_leave_press(&group, 0).expect("pressed"));
            }
        }
        let member = member.reopen();
        assert!(
            held_as_leaving(&member, &group).await,
            "a circle whose leave was pressed shared before the leave was proposed",
        );
        assert_eq!(causes(&member, &group).await, LEAVING);
        assert!(wire.offered().is_empty(), "premise: nothing was proposed");

        let proposed = carried_on(&member, &group, HOUR_MS).await;
        let sent = wire.offered();
        assert!(
            proposed == LeaveStatus::Proposed && sent.len() == 1 && !is_location(&sent[0]),
            "a leave whose process died before its proposal was not proposed by the next",
        );
    }
}

// ── The bound ────────────────────────────────────────────────────────────────

/// The leave ends at its bound, a day from the instant Leave was first
/// pressed once a relay may hold its proposal: neither a later press nor a
/// later attempt moves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_leave_ends_at_its_bound_anchored_on_the_intent_time() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    wire.goes_silent();

    let _ = press(&member, &group, 0).await;
    assert_eq!(wire.offered().len(), 1, "premise: a relay may hold it");
    let _ = press(&member, &group, LEAVE_BOUND_MS / 2).await;
    let early = carried_on(&member, &group, LEAVE_BOUND_MS - SECOND_MS).await;
    assert!(
        early != LeaveStatus::Completed && listed(&member, &group),
        "the leave ended before a day had passed since it was first asked for",
    );
    let ended = carried_on(&member, &group, LEAVE_BOUND_MS).await;
    assert!(
        ended == LeaveStatus::Completed && !listed(&member, &group),
        "a leave nobody committed did not end a day after it was first asked for",
    );
}

/// A location no relay could be reached for, or none answered for, when
/// Leave is then pressed is not sent once the relay is back: a location has
/// one attempt, and its record goes with it. The leave's own proposal is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unattempted_location_for_a_leaving_circle_is_deleted_not_published() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    let (reachable, dials) = tokio::sync::watch::channel(false);
    wire.relay.hold_dials(dials);
    let location = seal(&member, &group, DriveMode::Full)
        .await
        .unwrap_or_else(|_| panic!("premise: sealed"));
    assert!(
        wire.offered().is_empty() && records_of(&member, &group).await.is_empty(),
        "premise: no relay was sent the location, and it is owed to none",
    );

    reachable.send_replace(true);
    wire.goes_silent();
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Pending);
    driven(&member, HOUR_MS).await;
    let offered = wire.offered();
    assert!(
        offered.len() >= 2 && offered.iter().all(|sent| sent.id == offered[0].id),
        "premise: the drive sent the leave's proposal again",
    );
    assert!(
        !offered
            .iter()
            .any(|sent| sent.id == location.id || is_location(sent)),
        "a location of a circle being left was published",
    );
}

/// When the circle moves to a new epoch, the engine mints the leave's next
/// proposal itself; it is recorded and sent, and neither the stale epoch's
/// bytes nor its record are seen again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_leave_proposal_for_a_new_epoch_deletes_the_stale_epochs_fanout() {
    let wire = Wire::start();
    let (admin, mut others, group) = split(setup_circle(3, &[wire.relay.url()]).await);
    let (member, other) = (others.remove(0), others.remove(0));
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Proposed);
    let first = wire.offered();
    assert!(first.len() == 1, "premise: one proposal");

    // The admin, who has not read it, removes somebody else: a new epoch.
    let removal = admin
        .circle
        .remove_members_driven(&group, &[other.pubkey_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(removal.status, EvolutionStatus::Confirmed, "premise");
    let commit = wire.offered().pop().expect("premise: the removal was sent");
    let before = epoch(&member, &group);
    wire.goes_silent();
    let _ = takes_in(&member, &group, &[commit]).await;
    assert!(epoch(&member, &group) == before + 1, "premise: a new epoch");

    driven(&member, HOUR_MS).await;
    let sent = wire.offered();
    let records = records_of(&member, &group).await;
    assert!(
        !sent.is_empty()
            && sent[0].id != first[0].id
            && sent.iter().all(|event| event.id == sent[0].id)
            && records.len() == 1
            && records[0].message_id().as_slice() == sent[0].id.as_bytes()
            && carried_on(&member, &group, HOUR_MS).await == LeaveStatus::Pending,
        "the leave's proposal for the new epoch was not recorded and sent, or the stale \
         epoch's stood for it",
    );
    wire.says(|| Verdict::Keep);
    assert!(
        carried_until_proposed(&member, &group, HOUR_MS).await == LeaveStatus::Proposed
            && wire.offered().iter().all(|event| event.id == sent[0].id),
        "the new epoch's proposal was not taken, or the stale epoch's was sent again",
    );
}

// ── A leave that is refused ──────────────────────────────────────────────────

/// Every write to `member`'s table `table` fails from here on.
fn fail_writes_to(member: &CircleMember, table: &str) {
    store(member)
        .execute_batch(&format!(
            "CREATE TRIGGER fail_{table} BEFORE INSERT ON {table} \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ))
        .expect("the trigger is made");
}

/// A leave refused before anything was made of it — here a sole admin's,
/// whose hand-over cannot be written down — ends its intent and forgets the
/// successor: the circle shares again, no later drive carries the leave on,
/// and a later removal of this device reads as what it is. A circle the
/// engine does not hold has nothing to leave, and no intent is left standing
/// for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permanently_refused_leave_clears_the_intent_and_keeps_its_directory_semantics() {
    let wire = Wire::start();
    let (admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let other = others.remove(0);
    let rows = CircleStorage::new(&admin.dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("the circle store opens");
    fail_writes_to(&admin, "asked_changes");
    assert!(
        admin.circle.leave_circle_driven(&group, 0).await.is_err() && wire.offered().is_empty(),
        "premise: refused, with nothing sent",
    );
    assert!(
        admin
            .circle
            .leave_intent_at(&group)
            .expect("read")
            .is_none()
            && rows.leave_successor(&group).expect("read").is_none()
            && seal(&admin, &group, DriveMode::Full).await.is_ok(),
        "a leave that was refused kept the circle from sharing, or kept its successor",
    );
    store(&admin)
        .execute_batch("DROP TRIGGER fail_asked_changes;")
        .expect("the trigger goes");
    let _ = wire.offered();
    driven(&admin, HOUR_MS).await;
    assert!(
        wire.offered().is_empty() && causes(&admin, &group).await == [None, None],
        "a drive carried on a leave that was refused",
    );

    // Removed later by another admin, this device was not leaving.
    let handed = admin
        .circle
        .admin_handoff_driven(&group, &other.keys.public_key())
        .await
        .expect("the change is made");
    assert_eq!(handed.status, EvolutionStatus::Confirmed, "premise");
    let _ = takes_in(&other, &group, &wire.offered()).await;
    let removed = other
        .circle
        .remove_members_driven(&group, &[admin.pubkey_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
    let _ = takes_in(&admin, &group, &wire.offered()).await;
    assert_eq!(
        causes(&admin, &group).await,
        [Some(RecoveryCause::Removed), Some(RecoveryCause::Removed)],
        "a removal after a refused leave does not read as a removal",
    );

    let unknown = GroupId::new(vec![7_u8; 32]);
    let _ = admin.circle.leave_circle_driven(&unknown, 0).await;
    assert!(
        admin
            .circle
            .leave_intent_at(&unknown)
            .expect("read")
            .is_none()
            && wire.offered().is_empty(),
        "a leave of a circle the engine does not hold left its intent standing",
    );
}

/// A call that may make nothing new still offers the leave proposal one relay
/// took to the circle's other relay, the same bytes. A leave the engine was
/// not asked for waits there, unsent, with the circle still held, and a
/// background call that may send carries it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposal_is_sent_by_a_drive_that_only_finishes() {
    let (one, two) = (Wire::start(), Wire::start());
    let (_admin, mut others, group) =
        split(setup_circle(3, &[one.relay.url(), two.relay.url()]).await);
    let (sent_before, never_asked) = (others.remove(0), others.remove(0));
    let may = |permitted| {
        DriveHold::Background(BackgroundSends {
            permitted,
            window: None,
            epoch: 0,
        })
    };
    two.goes_silent();
    assert_eq!(press(&sent_before, &group, 0).await, LeaveStatus::Proposed);
    let first = one.offered();
    assert!(
        first.len() == 1 && two.offered().len() == 1,
        "premise: the proposal was sent once to each",
    );
    two.says(|| Verdict::Keep);
    sent_before.clocks.advance(Duration::from_millis(HOUR_MS));
    let _ = finishes(&sent_before).await;
    let again = two.offered();
    assert!(
        one.offered().is_empty() && again.len() == 1 && again[0].as_json() == first[0].as_json(),
        "a drive that only finishes did not send the leave's proposal to the relay still owed it",
    );

    CircleStorage::new(&never_asked.dir.path().join(CIRCLES_DB_FILENAME), None)
        .and_then(|rows| rows.mark_leave_intent(&group, 0, None))
        .expect("the press of a process that died there");
    let waits = never_asked
        .circle
        .resume_leave_driven(&group, HOUR_MS, may(false))
        .await;
    assert!(
        matches!(waits, Err(CircleError::ForegroundOnly))
            && one.offered().is_empty()
            && two.offered().is_empty()
            && held_as_leaving(&never_asked, &group).await,
        "a call that may make nothing new made a first request to leave, or ended the leave",
    );
    let asked = never_asked
        .circle
        .resume_leave_driven(&group, HOUR_MS, may(true))
        .await
        .expect("the leave carries on")
        .status;
    assert!(
        asked == LeaveStatus::Proposed && one.offered().len() == 1 && two.offered().len() == 1,
        "a background call that may send did not ask to leave",
    );
}

/// An admin's leave holds the circle's sharing from its first step, the
/// hand-over of the circle — not only once its own proposal is made —
/// whether the circle's relay stays silent or refuses it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admins_leave_holds_sharing_from_its_first_step() {
    for silent in [true, false] {
        let wire = Wire::start();
        let (admin, _others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
        wire.says(move || {
            if silent {
                Verdict::HangUp
            } else {
                Verdict::Refuse("blocked: no".to_owned())
            }
        });
        assert_eq!(press(&admin, &group, 0).await, LeaveStatus::Pending);
        assert!(
            staged(&admin, &group).await.is_some() == silent && !wire.offered().is_empty(),
            "premise: the hand-over awaits a silent relay, and is undone by a refusing one",
        );
        assert!(
            held_as_leaving(&admin, &group).await && causes(&admin, &group).await == LEAVING,
            "an admin's leave let the circle share while its hand-over awaited its relays",
        );
        assert!(
            !wire.offered().iter().any(is_location),
            "a location was sent after an admin pressed Leave",
        );
    }
}

/// Leave pressed while a location waits for the session holds that location:
/// the press is written before it waits, and read by the seal once it has
/// the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_asked_for_while_the_legacy_seal_hands_back_holds_that_seal() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    let mut leave = Box::pin(member.circle.leave_circle_driven(&group, 0));
    let held = lands_while_waiting(
        member.host(),
        seal(&member, &group, DriveMode::Full),
        || {
            assert!(
                leave.as_mut().now_or_never().is_none(),
                "premise: the leave waits behind the seal",
            );
        },
    )
    .await;
    assert!(
        matches!(held, Err(SendHeld::Leaving)) && wire.offered().is_empty(),
        "a seal that was waiting for the session when Leave was pressed was made",
    );
    let left = leave.await.expect("the leave is accepted");
    let sent = wire.offered();
    assert!(
        left.status == LeaveStatus::Proposed && sent.len() == 1 && !is_location(&sent[0]),
        "the leave pressed behind a seal was not proposed",
    );
}

// ── A leave that has ended ───────────────────────────────────────────────────

/// A location sent before a leave is never sent again once the circle is
/// left: no drive offers it, and the ended leave keeps no record of the
/// circle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_location_sealed_before_a_leave_is_never_sent_once_the_circle_is_left() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    wire.goes_silent();
    let location = seal(&member, &group, DriveMode::Full)
        .await
        .unwrap_or_else(|_| panic!("premise: sealed"));
    assert!(
        wire.offered().len() == 1,
        "premise: sent once, and never answered for",
    );
    let _ = press(&member, &group, 0).await;
    assert_eq!(
        carried_on(&member, &group, LEAVE_BOUND_MS).await,
        LeaveStatus::Completed
    );
    wire.says(|| Verdict::Keep);
    driven(&member, LEAVE_BOUND_MS + HOUR_MS).await;
    let member = member.reopen();
    driven(&member, LEAVE_BOUND_MS + 2 * HOUR_MS).await;
    assert!(
        !wire
            .offered()
            .iter()
            .any(|sent| sent.id == location.id || is_location(sent))
            && records_of(&member, &group).await.is_empty(),
        "a location of a circle this device has left was sent, or a record of it kept",
    );
}

/// Once the leave has completed its proposal is not sent again by any drive,
/// where the same drive sends again the proposal of a leave still pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposal_is_not_sent_once_the_leave_has_completed() {
    for completed in [false, true] {
        let wire = Wire::start();
        let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
        let member = others.remove(0);
        wire.goes_silent();
        let _ = press(&member, &group, 0).await;
        assert!(wire.offered().len() == 1, "premise: proposed once");
        if completed {
            assert_eq!(
                carried_on(&member, &group, LEAVE_BOUND_MS).await,
                LeaveStatus::Completed
            );
            let _ = wire.offered();
        }
        // Within the record's day, after the relay's longest wait: a record
        // still owed is sent now.
        driven(&member, HOUR_MS).await;
        assert!(
            wire.offered().is_empty() == completed,
            "a leave proposal was sent after the leave had completed, or a pending one was not",
        );
    }
}

/// A leave whose intent lies further ahead of the clock than its bound — the
/// clock was stepped back — ends: its age can no longer be known. A smaller
/// step is an ordinary correction and ends nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_whose_intent_lies_ahead_of_a_stepped_back_clock_ends() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    wire.goes_silent();
    let pressed = 3 * LEAVE_BOUND_MS;
    let _ = press(&member, &group, pressed).await;
    for corrected in [MINUTE_MS, LEAVE_BOUND_MS - SECOND_MS] {
        assert!(
            carried_on(&member, &group, pressed - corrected).await != LeaveStatus::Completed
                && listed(&member, &group),
            "a correction of the clock shorter than the bound ended the leave",
        );
    }
    let ended = carried_on(&member, &group, pressed - LEAVE_BOUND_MS - SECOND_MS).await;
    assert!(
        ended == LeaveStatus::Completed && !listed(&member, &group),
        "a leave whose intent lies far ahead of a stepped-back clock did not end",
    );
}

/// A press that finds the leave standing and no proposal ever minted for it
/// renews the leave's instant: the bound limits the wait once a relay may
/// hold the proposal, and none could.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_finds_no_proposal_ever_minted_renews_the_leaves_instant() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    let commit = stages_a_commit(&member, &group, &wire).await;
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Pending);
    assert!(
        wire.offered().iter().all(|sent| sent.id == commit.id),
        "premise: nothing proposed",
    );
    let _ = press(&member, &group, LEAVE_BOUND_MS - SECOND_MS).await;
    let _ = wire.offered();

    wire.says(|| Verdict::Keep);
    member.clocks.advance(Duration::from_millis(HOUR_MS));
    let later = carried_until_proposed(&member, &group, LEAVE_BOUND_MS + SECOND_MS).await;
    let sent = wire.offered();
    assert!(
        later == LeaveStatus::Proposed
            && sent.iter().filter(|event| event.id != commit.id).count() == 1
            && listed(&member, &group),
        "a leave pressed again before any proposal could exist was ended by the first press's \
         bound instead of being proposed",
    );
}

/// A leave pressed while the removal of a member who left is due goes behind
/// it: the removal is made first, then the leave is proposed, each sent from
/// its record, and nothing stays queued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_the_engine_queued_is_taken_back_and_proposed_from_its_record() {
    let due = a_departure_due().await;
    let (device, group, wire) = (&due.device, &due.group, &due.wire);
    assert!(
        press(device, group, 0).await == LeaveStatus::Pending && queued(device) == 1,
        "premise: the engine queued the leave",
    );
    let status = carried_until_proposed(device, group, 0).await;
    let sent = wire.offered();
    assert!(
        status == LeaveStatus::Proposed
            && sent.len() == 2
            && !due.still_lists_the_member()
            && queued(device) == 0,
        "the leave was not proposed once the removal it waited for was made",
    );

    // Another member reads both: the one who left is out, and the leave is a
    // request this member may now commit.
    for event in std::iter::once(&due.leave).chain(&sent) {
        let _ = takes_in(&due.witness, group, std::slice::from_ref(event)).await;
    }
    assert!(
        !roster(&due.witness, group).contains(&due.gone.pubkey_hex())
            && eviction_due_in(&due.witness, group).await.is_some(),
        "the removal, or the leave made behind it, did not reach the circle",
    );
}

// ── Stores that fail ─────────────────────────────────────────────────────────

/// What may not be logged of `member`, its circle and its relay.
fn needles_of(member: &CircleMember, group: &GroupId, wire: &Wire) -> [String; 4] {
    let host = wire.relay.url().trim_start_matches("ws://").to_owned();
    [
        hex::encode(group.as_slice()),
        hex::encode(ngid(member, group)),
        member.pubkey_hex(),
        host,
    ]
}

/// Runs `body` and asserts that haven-core logged something of it, and none
/// of `needles`.
async fn logs_nothing_identifying(needles: &[String], body: impl Future<Output = ()>) {
    let lines = haven_core_lines(&capture_haven_log(Box::pin(body)).await);
    assert_some_line_from(&lines, "haven_core");
    let needles: Vec<&str> = needles.iter().map(String::as_str).collect();
    assert_no_needles(&lines, &needles);
}

/// A leave refused before anything was made of it, whose intent cannot be
/// cleared, keeps the circle held and is answered as pending; what is logged
/// of it, and of the drive that finds it refused again, names no circle, no
/// member and no relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_leave_whose_intent_cannot_be_cleared_holds_and_logs_nothing_identifying() {
    let wire = Wire::start();
    let (admin, _others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let needles = needles_of(&admin, &group, &wire);
    fail_writes_to(&admin, "asked_changes");
    store(&admin)
        .execute_batch(
            "CREATE TRIGGER keep_settings BEFORE DELETE ON user_settings \
             WHEN OLD.key LIKE 'leave_intent_v1:%' \
             BEGIN SELECT RAISE(ABORT, 'kept'); END;",
        )
        .expect("the store refuses deletes");
    logs_nothing_identifying(&needles, async {
        assert_eq!(press(&admin, &group, 0).await, LeaveStatus::Pending);
        driven(&admin, HOUR_MS).await;
    })
    .await;
    assert!(
        wire.offered().is_empty() && held_as_leaving(&admin, &group).await,
        "a leave refused whose intent could not be cleared let the circle share",
    );
}

/// A store that cannot say whether the circle's row stands seals nothing for
/// it, and one that cannot say whether a leave was asked for holds the
/// circle's seals; what is logged of either names nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_circle_store_holds_every_send_and_logs_nothing_identifying() {
    let wire = Wire::start();
    let (admin, _others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let needles = needles_of(&admin, &group, &wire);
    assert!(
        seal(&admin, &group, DriveMode::Full).await.is_ok() && wire.offered().len() == 1,
        "premise: the circle shares",
    );

    store(&admin)
        .execute_batch("ALTER TABLE circles RENAME TO circles_unread;")
        .expect("the circles table is hidden");
    logs_nothing_identifying(&needles, async {
        for mode in [DriveMode::Full, DriveMode::FinishOnly] {
            assert!(
                admin
                    .circle
                    .seal_location_driven(&group, &fix(), mode, 0)
                    .await
                    .is_err(),
                "a location was sealed though its circle's row could not be read",
            );
        }
        driven(&admin, HOUR_MS).await;
    })
    .await;
    store(&admin)
        .execute_batch(
            "ALTER TABLE circles_unread RENAME TO circles; \
             ALTER TABLE user_settings RENAME TO user_settings_unread;",
        )
        .expect("the settings table is hidden");
    logs_nothing_identifying(&needles, async {
        assert!(
            held_as_leaving(&admin, &group).await,
            "a location was sealed though whether a leave was asked for could not be read",
        );
        driven(&admin, HOUR_MS).await;
    })
    .await;
    store(&admin)
        .execute_batch("ALTER TABLE user_settings_unread RENAME TO user_settings;")
        .expect("the settings table reads again");
    assert!(
        wire.offered().is_empty(),
        "something was sent while the store could not be read",
    );
    assert!(
        seal(&admin, &group, DriveMode::Full).await.is_ok(),
        "the circle did not share again once its store could be read",
    );
}

/// An admin's one press of Leave runs its whole plan: the circle is handed
/// over, and the app's own drives then have him step down and propose the
/// leave, each once, with nothing shared between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admins_leave_hands_over_steps_down_and_proposes_from_one_press() {
    let wire = Wire::start();
    let (admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let other = others.remove(0);
    let before = epoch(&admin, &group);
    let _ = press(&admin, &group, 0).await;
    let admins = || {
        admin
            .host()
            .read_groups(|groups| groups.admin_pubkeys(&group))
            .expect("the admins are read")
    };
    assert!(
        admins().contains(&other.keys.public_key().to_bytes())
            && held_as_leaving(&admin, &group).await,
        "the press did not hand the circle over, or let it share",
    );
    let status = carried_until_proposed(&admin, &group, HOUR_MS).await;
    let sent = wire.offered();
    assert!(
        status == LeaveStatus::Proposed
            && epoch(&admin, &group) == before + 2
            && admins() == [other.keys.public_key().to_bytes()]
            && sent.len() == 3
            && !sent.iter().any(is_location)
            && held_as_leaving(&admin, &group).await,
        "one press did not hand over, step down and propose, each once, sharing nothing",
    );
}

/// A leave this device's copy has already seen made — a peer committed it —
/// ends on this device at the next attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_a_peer_has_committed_ends_on_this_device() {
    let wire = Wire::start();
    let (admin, mut others, group) = split(setup_circle(3, &[wire.relay.url()]).await);
    let member = others.remove(0);
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Proposed);
    let proposal = wire
        .offered()
        .pop()
        .expect("premise: the proposal was sent");

    // The admin makes the removal the leave asks for; the device applies it.
    make_a_departure_due(&admin, &group, &proposal).await;
    admin.host().mark_caught_up(&group);
    let _ = admin
        .circle
        .drive_foreground(HOUR_MS)
        .await
        .expect("the admin drives");
    let removal = wire.offered();
    assert_eq!(removal.len(), 1, "premise: the admin sent the removal");
    let _ = takes_in(&member, &group, &removal).await;
    assert!(
        member.host().read_groups(|groups| groups.removed(&group)),
        "premise: this device's copy is marked removed",
    );
    assert!(
        carried_on(&member, &group, HOUR_MS).await == LeaveStatus::Completed
            && !listed(&member, &group)
            && wire.offered().is_empty(),
        "a leave a peer had committed did not end on this device",
    );
}

/// The last member of a circle leaves it on this device alone: there is
/// nobody to propose to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_members_leave_abandons_the_circle_locally() {
    let wire = Wire::start();
    let (admin, _others, group) = split(setup_circle(1, &[wire.relay.url()]).await);
    let left = press(&admin, &group, 0).await;
    assert!(
        left == LeaveStatus::Completed && !listed(&admin, &group) && wire.offered().is_empty(),
        "the last member's leave was not abandoned locally, or reached a relay",
    );
}

/// A leave proposal's record whose circle's row cannot be read is ended by
/// no drive: what cannot be read ends nothing, and what is logged of it
/// names nothing. Once the row reads again, it is sent when due.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposal_whose_circles_row_cannot_be_read_is_kept_untouched() {
    let wire = Wire::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[wire.relay.url()]).await);
    let member = others.remove(0);
    let needles = needles_of(&member, &group, &wire);
    wire.goes_silent();
    assert_eq!(press(&member, &group, 0).await, LeaveStatus::Pending);
    let first = wire.offered();
    assert!(first.len() == 1, "premise: proposed once");
    let ids = |rows: &[OutboundFanout]| {
        rows.iter()
            .map(|row| row.message_id().clone())
            .collect::<Vec<_>>()
    };
    let record = ids(&records_of(&member, &group).await);

    store(&member)
        .execute_batch("ALTER TABLE circles RENAME TO circles_unread;")
        .expect("the circles table is hidden");
    logs_nothing_identifying(&needles, driven(&member, HOUR_MS)).await;
    assert!(
        wire.offered().is_empty() && ids(&records_of(&member, &group).await) == record,
        "a leave proposal whose circle's row could not be read was sent, or ended",
    );

    store(&member)
        .execute_batch("ALTER TABLE circles_unread RENAME TO circles;")
        .expect("the circles table reads again");
    driven(&member, HOUR_MS).await;
    let sent = wire.offered();
    assert!(
        !sent.is_empty() && sent.iter().all(|event| event.id == first[0].id),
        "a leave proposal kept while its circle's row could not be read was not sent once it \
         could",
    );
}

/// A leave the engine queued, behind the removal of a member who left that
/// the same press made, is answered as standing — not as a failure — and
/// stays queued, once, until that removal is resolved and the circle has
/// settled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_leave_the_engine_queued_stands_and_stays_queued() {
    for silent in [false, true] {
        let due = a_departure_due().await;
        let (device, group, wire) = (&due.device, &due.group, &due.wire);
        if silent {
            wire.goes_silent();
        }
        assert_eq!(
            press(device, group, 0).await,
            LeaveStatus::Pending,
            "a leave the engine could not make yet was answered as a failure",
        );
        assert!(
            staged(device, group).await.is_some() == silent,
            "premise: the removal awaits its relay only where that is silent",
        );
        let removal = wire.offered();
        assert!(removal.len() == 1, "premise: the removal was sent");
        // The circle has not settled: nothing that reads it moves the leave.
        let _ = finishes(device).await;
        assert!(
            queued(device) == 1
                && held_as_leaving(device, group).await
                && wire.offered().iter().all(|sent| sent.id == removal[0].id),
            "a leave the engine queued was taken out of the queue, or made ahead of its turn",
        );
    }
}

/// A leave whose proposal the engine holds and no record of which stands is
/// not answered as proposed: nothing says it was sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_proposed_with_no_record_is_not_answered_as_proposed() {
    let (_admin, member, group, wire) = a_request_without_its_record().await;
    wire.says(|| Verdict::Keep);
    member.clocks.advance(Duration::from_millis(HOUR_MS));
    assert_eq!(
        carried_on(&member, &group, HOUR_MS).await,
        LeaveStatus::Pending,
        "a proposal no record stands for was answered as proposed",
    );
    assert!(wire.offered().is_empty(), "premise: nothing was sent");
}

// ── A foreground that ends while a call waits for the session ────────────────

/// A send asked for with the removal of a member who left due, whose sends
/// end while it waits for the session, makes nothing: no removal is staged,
/// and no location the member who left can read is sealed. One that may make
/// nothing new is held by the removal. A send that stands makes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_whose_foreground_ends_in_its_hand_back_is_held_for_a_due_departure() {
    let due = a_departure_due().await;
    let (device, group) = (&due.device, &due.group);
    let location = fix();
    let asked =
        device
            .circle
            .seal_location_driven(group, &location, DriveMode::Full, due.latch.epoch());
    let ended = due.ends_while_waiting(asked).await.expect("the call runs");
    assert!(
        matches!(ended.seal, LocationSeal::Stopped) && due.still_due().await,
        "a send whose foreground ended as it waited was made, or staged the due removal",
    );
    let asked_as = |mode| {
        device
            .circle
            .seal_location_driven(group, &location, mode, due.latch.epoch())
    };
    let narrow = asked_as(DriveMode::FinishOnly)
        .await
        .expect("the call runs");
    assert!(
        matches!(narrow.seal, LocationSeal::Deferred(SendHeld::DepartureDue))
            && due.still_due().await,
        "a send that may make nothing new was not held by the due removal",
    );

    let before = sealed_by(&due.witness, group, 21.0).await;
    assert!(
        helpers::drive::reads(&due.gone, &before).await,
        "premise: the member who left reads what is sealed before its removal",
    );
    let _ = due.wire.offered();
    due.falls_due_again().await;
    let standing = asked_as(DriveMode::Full).await.expect("the call runs");
    assert!(
        matches!(standing.seal, LocationSeal::Sealed { .. }) && !due.still_lists_the_member(),
        "control: a send that stands makes the removal, and is sealed after it",
    );
    let LocationSeal::Sealed {
        event: Some(event), ..
    } = standing.seal
    else {
        panic!("control: the sealed event");
    };
    assert!(
        !helpers::drive::reads(&due.gone, &event).await,
        "the member who left reads a location sealed after its removal",
    );
}

/// A leave carried on with the removal of a member who left due, whose
/// permission to send ends while it waits for the session, makes nothing:
/// no removal, no request, and the circle stays held by the leave. One whose
/// permission stands makes the removal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_whose_foreground_ends_in_its_hand_back_records_no_eviction() {
    let due = a_departure_due().await;
    let (device, group) = (&due.device, &due.group);
    CircleStorage::new(&device.dir.path().join(CIRCLES_DB_FILENAME), None)
        .and_then(|rows| rows.mark_leave_intent(group, 0, None))
        .expect("a press no session has taken to the engine");
    let hold = DriveHold::Background(due.permitted());
    let asked = device.circle.resume_leave_driven(group, HOUR_MS, hold);
    let ended = due.ends_while_waiting(asked).await;
    assert!(
        matches!(ended, Err(CircleError::ForegroundOnly)) && due.still_due().await,
        "a leave whose permission ended as it waited made the due removal, or was asked for",
    );
    assert!(
        matches!(
            seal_under(device, group, DriveMode::Full, due.latch.epoch()).await,
            Err(SendHeld::Leaving)
        ),
        "a leave cut short let the circle share",
    );

    let hold = DriveHold::Background(due.permitted());
    let _ = device
        .circle
        .resume_leave_driven(group, HOUR_MS, hold)
        .await
        .expect("the leave carries on");
    assert!(
        !due.still_lists_the_member() && !due.wire.offered().is_empty(),
        "control: a leave whose permission stands makes the removal it waits for",
    );
}

/// A polled event taken in by a call whose permission to send ends while it
/// waits for the session is applied, and makes no removal of the member who
/// left. Nor does one whose permission stands: the engine makes a removal in
/// an advance, which an event that moves nothing does not ask for. The next
/// drive that may send makes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ingest_whose_foreground_ends_in_its_hand_back_records_no_commit() {
    let due = a_departure_due().await;
    let (device, group) = (&due.device, &due.group);
    let first =
        VerifiedEvent::verify(sealed_by(&due.witness, group, 30.25).await).expect("it is signed");
    let second =
        VerifiedEvent::verify(sealed_by(&due.witness, group, 30.5).await).expect("it is signed");
    let _ = due.wire.offered();
    let asked = device.circle.ingest_polled(due.permitted(), &first);
    let ended = due
        .ends_while_waiting(asked)
        .await
        .expect("the event is taken in");
    assert!(
        helpers::drive::has_fix(&ended.replayed, &due.witness, 30.25),
        "premise: the event was applied",
    );
    assert!(
        due.still_due().await,
        "an ingest whose permission ended as it waited made a commit",
    );
    let standing = device
        .circle
        .ingest_polled(due.permitted(), &second)
        .await
        .expect("the event is taken in");
    assert!(
        helpers::drive::has_fix(&standing.replayed, &due.witness, 30.5) && due.still_due().await,
        "an ingest whose permission stands made a commit: its mode now decides one",
    );
    let _ = device
        .circle
        .drive_background(due.permitted())
        .await
        .expect("the background drives");
    assert!(
        !due.still_lists_the_member() && !due.wire.offered().is_empty(),
        "control: the next drive that may send makes the removal",
    );
}

// ── Circles that share a routing id, or a device ─────────────────────────────

/// The removal of a member who left, due in a circle whose routing id is
/// another circle's on this device too, is made by no drive, no ingest and
/// no seal of this device's: in the circle relays stopped routing to it
/// would be a fork at an epoch the circle may have left. It stays due. The
/// leave is the one exception: the engine makes the due removal before it
/// proposes, so that one commit goes with the leave, to the circle's own
/// relay; the leave is proposed, and ends at its bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_due_eviction_in_a_collided_circle_is_not_made_and_the_leave_still_ends() {
    let due = a_departure_due_in(true).await;
    let (device, group) = (&due.device, &due.group);
    let location = sealed_by(&due.witness, group, 21.0).await;
    let _ = due.wire.offered();
    for _ in 0..2 {
        let _ = device
            .circle
            .drive_foreground(0)
            .await
            .expect("the foreground drives");
        let _ = device
            .circle
            .drive_background(due.permitted())
            .await
            .expect("the background drives");
    }
    let _ = device
        .circle
        .ingest_staging_for_test(&location)
        .await
        .expect("a location is received");
    assert!(
        matches!(
            seal(device, group, DriveMode::Full).await,
            Err(SendHeld::RoutingCollision)
        ) && due.still_due().await,
        "a removal was made in a circle whose routing id is shared, or stopped being due",
    );

    due.falls_due_again().await;
    let _ = press(device, group, 0).await;
    let status = carried_until_proposed(device, group, 0).await;
    let sent = due.wire.offered();
    let own = hex::encode(ngid(device, group));
    assert!(
        status == LeaveStatus::Proposed
            && sent.len() == 2
            && sent.iter().all(|event| addressed_to(event) == own)
            && !due.still_lists_the_member(),
        "the leave of a held circle, with the removal it waits for, did not go to its own relay",
    );
    assert!(
        carried_on(device, group, LEAVE_BOUND_MS).await == LeaveStatus::Completed
            && !listed(device, group),
        "the leave of a held circle did not end at its bound",
    );
}

/// The routing id `event` is addressed to (its `h` tag).
fn addressed_to(event: &Event) -> String {
    event
        .tags
        .iter()
        .find_map(|tag| match tag.as_slice() {
            [name, id] if name == "h" => Some(id.clone()),
            _ => None,
        })
        .expect("an h tag")
}

/// A leave proposal the engine makes again for the epoch another member's
/// commit moved its circle to goes to that circle's relay, whichever call
/// has the engine make it — here the leave of a circle on another relay —
/// and never to that other relay, which it would tell of a circle it does
/// not carry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_circles_proposal_a_leave_hands_back_goes_to_that_circles_relays() {
    let (device, admin_a, peer, admin_b) = (
        CircleMember::new(),
        CircleMember::new(),
        CircleMember::new(),
        CircleMember::new(),
    );
    let (a, b) = (Wire::start(), Wire::start());
    let group_a = found_circle(&admin_a, &[&device, &peer], &[a.relay.url()]).await;
    let group_b = found_circle(&admin_b, &[&device], &[b.relay.url()]).await;
    let (id_a, id_b) = (
        hex::encode(ngid(&device, &group_a)),
        hex::encode(ngid(&device, &group_b)),
    );
    assert_eq!(press(&device, &group_a, 0).await, LeaveStatus::Proposed);
    let first = a.offered().pop().expect("premise: A's proposal was sent");
    let removed = admin_a
        .circle
        .remove_members_driven(&group_a, &[peer.pubkey_hex()])
        .await
        .expect("A's admin removes the peer");
    assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
    let commit = a.offered().pop().expect("premise: the removal was sent");
    let before = epoch(&device, &group_a);
    let _ = takes_in(&device, &group_a, &[commit]).await;
    assert_eq!(
        epoch(&device, &group_a),
        before + 1,
        "premise: the commit is applied"
    );

    assert_eq!(press(&device, &group_b, 0).await, LeaveStatus::Proposed);
    for _ in 0..4 {
        if carried_on(&device, &group_a, HOUR_MS).await == LeaveStatus::Proposed {
            break;
        }
        driven(&device, HOUR_MS).await;
    }
    let (sent_a, sent_b) = (a.offered(), b.offered());
    assert!(
        sent_a.iter().all(|event| addressed_to(event) == id_a)
            && sent_b.iter().all(|event| addressed_to(event) == id_b),
        "a circle's leave proposal reached another circle's relay",
    );
    assert!(
        sent_a.len() == 1 && sent_a[0].id != first.id && sent_b.len() == 1,
        "A's proposal for its new epoch or B's own was not sent once to its circle's relay",
    );
}
