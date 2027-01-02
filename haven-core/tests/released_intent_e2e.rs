//! A change of a circle the user asked for while the circle was still
//! settling is queued durably by the engine, and made by the first hold that
//! may send (Security Rule 13).
//!
//! Every receive plane advances the circle, and so meets that change. One
//! that may not send leaves it queued: it publishes nothing of it, says
//! nothing of it, and goes on following the circle. One that may — the
//! foreground's live session, poll, sweep and send — makes it under a durable
//! record, and undoes it only on proof that no relay holds it.

mod helpers;

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use haven_core::circle::MemberKeyPackage;
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, SendIntent};
use haven_core::nostr::mls::ChangeNote;
use haven_core::relay::catchup::{
    run_catchup_in_background, run_catchup_in_foreground, run_refused_refetch,
    run_refused_refetch_in_background,
};
use haven_core::relay::fanout::{
    EvolutionStatus, LeaveStatus, LocationSeal, RecoveryCause, SendHeld,
};
use haven_core::relay::live_sync::{EngineProcessor, EventBus, LiveDriver};
use haven_core::relay::runtime_transport::{BackgroundSends, DriveMode, FIRST_SEND_ROOM};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{set_discovery_relays_for_test, RelayManager, VerifiedEvent};
use nostr::prelude::{Event, Kind};
use tokio::sync::watch;

use helpers::drive::{
    epoch, gift_wraps, group_messages, has_fix, ngid, reads, records_of, roster, sealed_by, settle,
    staged, takes_in, MemberClocks, MINUTE_MS,
};
use helpers::removals::{held, make_admins, store};
use helpers::stranded::mls_db;
use helpers::{
    create_key_package_event, joins, setup_circle, CircleFixture, CircleMember, ClosedMember,
};

// ── The relay ────────────────────────────────────────────────────────────────

/// What the circle's relay does with a commit or a proposal; a location it
/// keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Accepted,
    /// Read, and never answered: the connection ends.
    Silent,
    /// Refused until this device authenticates, which it never does.
    Refused,
    /// No connection comes about.
    Unreachable,
}

/// A loopback relay behind a door: shut, every dial meets a closed socket.
/// It serves what it kept, and tells every change it was handed, whatever it
/// answered.
struct Relay {
    behind: ScriptedRelay,
    way: String,
    open: watch::Sender<bool>,
    handed: Arc<Mutex<Vec<Event>>>,
}

impl Relay {
    async fn start() -> Self {
        let behind = ScriptedRelay::start();
        behind.serve_kept();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let way = format!("ws://{}", listener.local_addr().expect("its address"));
        let to = behind.url().trim_start_matches("ws://").to_owned();
        let (open, opened) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !*opened.borrow() {
                    continue;
                }
                let (to, mut opened) = (to.clone(), opened.clone());
                tokio::spawn(async move {
                    let Ok(mut relay) = tokio::net::TcpStream::connect(to).await else {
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
            way,
            open,
            handed: Arc::default(),
        };
        relay.answers(Answer::Accepted);
        relay
    }

    fn answers(&self, answer: Answer) {
        let _ = self.open.send(answer != Answer::Unreachable);
        let handed = Arc::clone(&self.handed);
        self.behind.on_publish(move |event| {
            if !is_a_change(event) {
                return Verdict::Keep;
            }
            handed.lock().expect("the record").push(event.clone());
            match answer {
                Answer::Accepted => Verdict::Keep,
                Answer::Silent | Answer::Unreachable => Verdict::HangUp,
                Answer::Refused => Verdict::Refuse("auth-required: members only".to_owned()),
            }
        });
    }

    /// The commits and proposals it was handed since this was last asked.
    fn changes(&self) -> Vec<Event> {
        std::mem::take(&mut *self.handed.lock().expect("the record"))
    }
}

/// Whether `event` is a commit or a proposal: a group message tagged `h` and
/// nothing else.
fn is_a_change(event: &Event) -> bool {
    event.kind == Kind::MlsGroupMessage
        && event
            .tags
            .iter()
            .map(|tag| tag.kind().to_string())
            .eq(["h".to_owned()])
}

/// The process's discovery plane, a loopback relay: a foreground drive looks
/// an invitee's inbox up there.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

// ── The circle, and a change queued in it ────────────────────────────────────

/// Alice and Bob both admins, Carol a member, and Bob's circle settling: he
/// has taken Alice's last commit in and its convergence window is open, so a
/// change he asks for now is queued.
struct Settling {
    alice: CircleMember,
    bob: CircleMember,
    carol: CircleMember,
    group: GroupId,
    relay: Relay,
    /// The epoch Bob stands at, one behind Alice.
    before: u64,
}

async fn a_settling_circle() -> Settling {
    LazyLock::force(&DISCOVERY);
    let relay = Relay::start().await;
    let CircleFixture { members, group } = setup_circle(3, &[&relay.way]).await;
    let [alice, bob, carol] =
        <[CircleMember; 3]>::try_from(members).unwrap_or_else(|_| panic!("three members"));
    make_admins(&alice, &[&bob, &carol], &group, &relay.behind, &[&bob]).await;
    let fx = Settling {
        before: epoch(&bob, &group),
        alice,
        bob,
        carol,
        group,
        relay,
    };
    let commit = fx.alice_commits("one").await;
    let _ = fx
        .bob
        .circle
        .ingest_for_test(&commit)
        .await
        .expect("bob takes the commit in");
    let _ = fx.relay.changes();
    assert!(
        epoch(&fx.bob, &fx.group) == fx.before && epoch(&fx.alice, &fx.group) == fx.before + 1,
        "premise: bob has not settled alice's commit"
    );
    fx
}

/// [`a_settling_circle`], Bob's removal of Carol queued in it.
async fn a_queued_removal() -> Settling {
    let fx = a_settling_circle().await;
    let asked = fx
        .bob
        .circle
        .remove_members_driven(&fx.group, &[fx.carol.pubkey_hex()])
        .await
        .expect("the removal is asked for");
    fx.premise_queued(asked.status);
    fx
}

impl Settling {
    /// A commit of Alice's that removes nobody and moves no relay: the
    /// circle renamed.
    async fn alice_commits(&self, name: &str) -> Event {
        let before = group_messages(&self.relay.behind).len();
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
        let mut sent = group_messages(&self.relay.behind).split_off(before);
        assert!(sent.len() == 1, "premise: alice made one commit");
        let _ = self.relay.changes();
        sent.remove(0)
    }

    fn premise_queued(&self, status: EvolutionStatus) {
        assert_eq!(
            status,
            EvolutionStatus::Queued,
            "premise: queued behind alice's commit"
        );
        assert!(
            queued(&self.bob, &self.group) == 1 && self.relay.changes().is_empty(),
            "premise: queued, and nothing was sent"
        );
    }

    fn lists_carol(&self, member: &CircleMember) -> bool {
        roster(member, &self.group).contains(&self.carol.pubkey_hex())
    }

    /// Bob's process ended and started again, his convergence window ending
    /// by itself from here on: for a plane that waits it out in place.
    fn bob_restarts_running(self) -> Self {
        let ClosedMember { keys, dir, .. } = self.bob.closed();
        let clocks = MemberClocks::running();
        Self {
            bob: ClosedMember { keys, dir, clocks }.opened(),
            ..self
        }
    }

    /// Bob's poll is handed Alice's commit `next`, then what she shares after
    /// it, in calls that only finish, until he stands where she does. Nothing
    /// but those calls advances his circle.
    async fn bobs_poll_follows(&self, next: &Event) {
        /// One call for each commit Bob is behind by, and as many to spare.
        const POLLS: u32 = 4;
        self.bob.clocks.pass_the_window();
        let mut polled = next.clone();
        for shared in 0..POLLS {
            let taken = self
                .bob
                .circle
                .ingest_polled(DriveMode::FinishOnly, &verified(&polled))
                .await
                .expect("the poll runs");
            assert!(!taken.errored, "the poll's advance was refused");
            if epoch(&self.bob, &self.group) == epoch(&self.alice, &self.group) {
                return;
            }
            self.bob.clocks.pass_the_window();
            polled = sealed_by(&self.alice, &self.group, f64::from(shared)).await;
        }
        panic!("the poll left the device behind its circle");
    }

    /// A plane that may not send met Bob's queued change: it stands as it
    /// was, nothing of it left the device or was said, Bob is where Alice is,
    /// and the read behind the circle's card says what holds it.
    async fn still_queued(&self, plane: &str) {
        assert!(
            self.relay.changes().is_empty(),
            "{plane}: something of the user's was published"
        );
        assert_eq!(
            queued(&self.bob, &self.group),
            1,
            "{plane}: the change was made, or dropped"
        );
        assert!(
            nothing_stands(&self.bob, &self.group).await,
            "{plane}: something is left staged or recorded"
        );
        assert!(
            self.lists_carol(&self.bob),
            "{plane}: the change was applied"
        );
        assert!(
            told(&self.bob, &self.group).is_empty(),
            "{plane}: a change still queued was told"
        );
        assert!(
            epoch(&self.bob, &self.group) == epoch(&self.alice, &self.group),
            "{plane}: the device does not follow its circle"
        );
        assert_eq!(
            cause(&self.bob, &self.group).await,
            Some(RecoveryCause::StoredInput),
            "{plane}: the circle does not say that something holds it"
        );
    }

    /// The app comes to the front, with no wait passed since, and makes the
    /// change Bob queued: one commit, which Alice applies. It is handed back.
    async fn bobs_foreground_makes_it(&self) -> Event {
        let drive = self
            .bob
            .circle
            .drive_foreground(0)
            .await
            .expect("a foreground hold");
        assert!(!drive.resumed.errored, "the foreground's drive was refused");
        self.was_made().await
    }

    /// Bob's change was made and sent, once; Alice applies it.
    async fn was_made(&self) -> Event {
        let mut sent = self.relay.changes();
        assert_eq!(
            sent.len(),
            1,
            "the first hold that may send did not make the queued change, once"
        );
        assert_eq!(queued(&self.bob, &self.group), 0, "it is still queued");
        assert!(
            nothing_stands(&self.bob, &self.group).await,
            "an acknowledged change still stands unconfirmed"
        );
        let commit = sent.remove(0);
        let _ = takes_in(&self.alice, &self.group, std::slice::from_ref(&commit)).await;
        assert!(
            epoch(&self.alice, &self.group) == epoch(&self.bob, &self.group)
                && roster(&self.alice, &self.group) == roster(&self.bob, &self.group),
            "the circle did not apply the change"
        );
        commit
    }

    /// What Bob seals in front of his user is read by Alice at her epoch.
    async fn bobs_next_fix_is_read(&self) {
        let fix = sealed_by(&self.bob, &self.group, 3.0).await;
        assert!(
            reads(&self.alice, &fix).await,
            "what the device seals is not read at its circle's epoch"
        );
    }
}

/// How many changes `member`'s engine keeps queued for `group`. Read from the
/// store, so a session that gives no hold can be asked too.
fn queued(member: &CircleMember, group: &GroupId) -> i64 {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
        .query_row(
            "SELECT COUNT(*) FROM cgka_queued_outbound WHERE group_id = ?1",
            [group.as_slice()],
            |row| row.get(0),
        )
        .expect("the queue is read")
}

/// No commit is staged and no record of a send is kept.
async fn nothing_stands(member: &CircleMember, group: &GroupId) -> bool {
    staged(member, group).await.is_none() && records_of(member, group).await.is_empty()
}

/// What the circle's card reads while the app is not in front.
async fn cause(member: &CircleMember, group: &GroupId) -> Option<RecoveryCause> {
    member
        .circle
        .circle_recovery(group, DriveMode::FinishOnly)
        .await
        .expect("the circle is read")
}

/// What the circle has not been told.
fn told(member: &CircleMember, group: &GroupId) -> Vec<ChangeNote> {
    member.circle.change_notice(group).notes
}

fn verified(event: &Event) -> VerifiedEvent {
    VerifiedEvent::verify(event.clone()).expect("a genuine event")
}

/// What a send of `mode` made of a location.
async fn seals(member: &CircleMember, group: &GroupId, mode: DriveMode) -> LocationSeal {
    member
        .circle
        .seal_location_driven(group, &LocationMessage::new(51.5, -0.12), mode, 0)
        .await
        .expect("the send is answered")
        .seal
}

/// Why a wake may begin no change: not permitted to send, or with a window
/// that has no room for a first send.
fn may_not() -> [BackgroundSends; 2] {
    [
        BackgroundSends {
            permitted: false,
            window: None,
            epoch: 0,
        },
        BackgroundSends {
            permitted: true,
            window: Some(FIRST_SEND_ROOM.saturating_sub(Duration::from_secs(1))),
            epoch: 0,
        },
    ]
}

/// A wake that may begin a change: permitted, with no window on it or one
/// with room for a first send.
fn may() -> [BackgroundSends; 2] {
    [None, Some(FIRST_SEND_ROOM * 4)].map(|window| BackgroundSends {
        permitted: true,
        window,
        epoch: 0,
    })
}

/// More than any sweep here takes: what ends each is its circle's input.
const SWEEP_SECS: u64 = 120;

// ── A plane that may not send ────────────────────────────────────────────────

/// A session only started, which nobody has claimed the foreground for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_stays_queued_on_the_live_plane() {
    let fx = a_queued_removal().await.bob_restarts_running();
    let next = fx.alice_commits("two").await;
    let plane = EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new());
    plane.for_test().note_launched();

    let _ = plane
        .process_group_event(&next, &ngid(&fx.bob, &fx.group))
        .await;

    assert!(
        epoch(&fx.bob, &fx.group) == fx.before + 2,
        "premise: the plane applied both commits"
    );
    fx.still_queued("the live plane").await;
    let _ = fx.bobs_foreground_makes_it().await;
    assert!(
        !fx.lists_carol(&fx.bob),
        "the change made is not the removal the user asked for"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_stays_queued_through_the_open_advance() {
    let fx = a_queued_removal().await.bob_restarts_running();
    assert!(
        epoch(&fx.bob, &fx.group) == fx.before,
        "premise: the open itself settled nothing"
    );
    let plane = EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new());

    plane.drain_open_advance().await;

    fx.still_queued("the open advance").await;
    let _ = fx.bobs_foreground_makes_it().await;
    assert!(
        !fx.lists_carol(&fx.bob),
        "the change made is not the removal the user asked for"
    );
}

/// The background sweep takes in what its circle sent behind a queued
/// removal and leaves the removal queued, whether its wake may send nothing
/// or has no room for a first send.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_stays_queued_on_the_catch_up_plane_and_its_circle_is_followed() {
    for sends in may_not() {
        let fx = a_queued_removal().await.bob_restarts_running();
        let _ = fx.alice_commits("two").await;

        let swept =
            run_catchup_in_background(&fx.bob.circle, &RelayManager::new(), SWEEP_SECS, sends)
                .await;

        assert_eq!(swept.circles_swept, 1, "premise: the circle was swept");
        assert!(
            epoch(&fx.bob, &fx.group) == fx.before + 2,
            "the commit behind the queued removal was not applied"
        );
        fx.still_queued("the catch-up plane").await;
        let _ = fx.bobs_foreground_makes_it().await;
        assert!(
            !fx.lists_carol(&fx.bob),
            "the change made is not the removal the user asked for"
        );
    }
}

/// Control of the sweep above: the same sweep of a wake that may send makes
/// the queued removal itself. Nothing is sent behind the removal here, which
/// would be made as its rival.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_is_made_by_the_catch_up_plane_of_a_wake_that_may_send() {
    for sends in may() {
        let fx = a_queued_removal().await.bob_restarts_running();

        let swept =
            run_catchup_in_background(&fx.bob.circle, &RelayManager::new(), SWEEP_SECS, sends)
                .await;

        assert_eq!(swept.circles_swept, 1, "premise: the circle was swept");
        let _ = fx.was_made().await;
        assert!(
            !fx.lists_carol(&fx.bob),
            "the change made is not the removal the user asked for"
        );
    }
}

/// The poll of a call that only finishes: the commit in front of the queued
/// removal is applied, and so is the one that arrives behind it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_holds_no_finish_only_poll_at_its_epoch_and_stays_queued() {
    let fx = a_queued_removal().await;
    for (ahead, name) in ["two", "three"].into_iter().enumerate() {
        let next = fx.alice_commits(name).await;
        fx.bobs_poll_follows(&next).await;
        assert!(
            epoch(&fx.bob, &fx.group) == fx.before + 2 + ahead as u64,
            "the device stayed at its epoch behind a change no finish-only call can make"
        );
        fx.still_queued("the finish-only poll").await;
        let fix = sealed_by(&fx.alice, &fx.group, 7.25).await;
        assert!(
            reads(&fx.bob, &fix).await,
            "a peer's location was not read behind the queued change"
        );
    }
    let _ = fx.bobs_foreground_makes_it().await;
    assert!(
        !fx.lists_carol(&fx.bob),
        "the change made is not the removal the user asked for"
    );
}

/// A change that removes nobody, Carol made an admin, waits the same way on
/// the live plane: peers' commits are applied behind it, it is told to
/// nobody, and no location is sealed past it until it is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_left_queued_stays_queued_when_commits_wait_behind_it_on_a_plane_that_does_not_drive(
) {
    let fx = a_settling_circle().await;
    let asked = fx
        .bob
        .circle
        .admin_handoff_driven(&fx.group, &fx.carol.keys.public_key())
        .await
        .expect("the change is asked for");
    fx.premise_queued(asked.status);
    let fx = fx.bob_restarts_running();
    let plane = EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new());
    plane.for_test().note_launched();
    for (ahead, name) in ["two", "three"].into_iter().enumerate() {
        let next = fx.alice_commits(name).await;
        let _ = plane
            .process_group_event(&next, &ngid(&fx.bob, &fx.group))
            .await;
        assert!(
            epoch(&fx.bob, &fx.group) == fx.before + 2 + ahead as u64,
            "the commit behind the queued change was not applied"
        );
        fx.still_queued("the live plane").await;
        assert!(
            matches!(
                seals(&fx.bob, &fx.group, DriveMode::FinishOnly).await,
                LocationSeal::Deferred(SendHeld::StoredInput)
            ),
            "a location was sealed past a change still queued"
        );
    }
    let admins = || {
        fx.alice
            .host()
            .read_groups(|groups| groups.admin_pubkeys(&fx.group))
            .expect("the admins are read")
    };
    assert!(
        !admins().contains(&fx.carol.keys.public_key().to_bytes()),
        "premise: not an admin"
    );
    let _ = fx.bobs_foreground_makes_it().await;
    assert!(
        admins().contains(&fx.carol.keys.public_key().to_bytes()),
        "the change made is not the one the user asked for"
    );
    fx.bobs_next_fix_is_read().await;
}

// ── A plane in front of its user ─────────────────────────────────────────────

/// The poll gives the change the user queued its attempt once the circle has
/// settled: the removal lands, and the circle is not left pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_is_made_by_the_foreground_poll() {
    let fx = a_queued_removal().await;
    // Sealed past the commit Bob is settling: he can open it only behind it.
    let fix = sealed_by(&fx.alice, &fx.group, 7.25).await;
    fx.bob.clocks.pass_the_window();

    let handed = fx
        .bob
        .circle
        .ingest_staging_for_test(&fix)
        .await
        .expect("bob polls");

    let _ = fx.was_made().await;
    assert!(
        !fx.lists_carol(&fx.bob),
        "the removal the user queued did not land"
    );
    assert!(
        has_fix(&handed, &fx.alice, 7.25),
        "what waited behind alice's commit was lost to the change made ahead of it"
    );
    fx.bobs_next_fix_is_read().await;
}

/// A live session in front whose relay cannot be reached still records what
/// it makes: the queued change has its attempt and stays staged under its
/// record, and the drive that reaches the relay sends those bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_is_recorded_with_no_relay_in_reach_and_landed_once_one_is() {
    let fx = a_queued_removal().await;
    let fix = sealed_by(&fx.alice, &fx.group, 7.25).await;
    let fx = fx.bob_restarts_running();
    fx.relay.answers(Answer::Unreachable);
    let plane = EngineProcessor::with_driver(
        Arc::clone(&fx.bob.circle),
        EventBus::new(),
        LiveDriver::default(),
    );
    plane.for_test().note_launched();
    assert!(plane.for_test().prove_foreground(), "premise: in front");

    let _ = plane
        .process_group_event(&fix, &ngid(&fx.bob, &fx.group))
        .await;

    let recorded = stands_unanswered(&fx).await;
    assert!(
        fx.relay.changes().is_empty(),
        "premise: the relay was not reached"
    );

    fx.relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(Duration::from_millis(MINUTE_MS));
    let _ = fx
        .bob
        .circle
        .drive_foreground(0)
        .await
        .expect("a foreground hold");
    lands_as_recorded(&fx, &recorded).await;
}

/// The one commit Bob's released change stands as, no relay having answered
/// for it: staged under its record, and not applied. The engine keeps the
/// queued row beside it until a relay answers, and makes no second commit of
/// it ([`lands_as_recorded`]).
async fn stands_unanswered(fx: &Settling) -> Event {
    let records = records_of(&fx.bob, &fx.group).await;
    assert!(
        records.len() == 1 && staged(&fx.bob, &fx.group).await.is_some(),
        "the released change was not recorded, or was rolled back"
    );
    assert!(
        fx.lists_carol(&fx.alice) && epoch(&fx.bob, &fx.group) == fx.before + 1,
        "a change no relay acknowledged was applied"
    );
    Event::from_json(&records[0].request().message.payload).expect("the recorded event")
}

/// Bob's released removal was sent to a relay that never answered: recorded,
/// staged, and every frame of it the same event.
async fn was_sent_and_stands(fx: &Settling) -> Event {
    let sent = fx.relay.changes();
    let recorded = stands_unanswered(fx).await;
    assert!(
        !sent.is_empty() && sent.iter().all(|event| *event == recorded),
        "the released removal was not sent as it was recorded"
    );
    recorded
}

/// The relay answers the next time it is asked: what it is sent is the
/// commit recorded, which the circle then applies.
/// A later drive makes the change no second time.
async fn lands_as_recorded(fx: &Settling, recorded: &Event) {
    assert!(
        fx.was_made().await == *recorded,
        "the commit sent again was not the one recorded"
    );
    assert!(
        !fx.lists_carol(&fx.bob),
        "the removal the user asked for was not applied on a relay's word"
    );
    fx.bob.clocks.advance(Duration::from_millis(MINUTE_MS));
    let _ = fx
        .bob
        .circle
        .drive_foreground(0)
        .await
        .expect("a foreground hold");
    assert!(
        fx.relay.changes().is_empty(),
        "a queued change already made was made again"
    );
}

/// The foreground's sweep releases a queued removal and its relay does not
/// answer: it stays staged under its record — not published once and
/// abandoned, not rolled back — and once the relay answers the same bytes
/// are applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_user_evolution_released_by_the_catchup_plane_is_fanned_out_never_rolled_back() {
    let fx = a_queued_removal().await;
    fx.relay.answers(Answer::Silent);
    fx.bob.clocks.pass_the_window();
    let relays = RelayManager::new();

    let swept = run_catchup_in_foreground(&fx.bob.circle, &relays, SWEEP_SECS).await;
    assert!(!swept.drive_errored, "the sweep's drive was refused");
    let recorded = was_sent_and_stands(&fx).await;

    fx.relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(Duration::from_millis(MINUTE_MS));
    let _ = run_catchup_in_foreground(&fx.bob.circle, &relays, SWEEP_SECS).await;
    lands_as_recorded(&fx, &recorded).await;
}

/// A queued removal every relay refuses once it is sent ends with nobody
/// waiting on it: its circle is told once and of nothing else, no location is
/// sealed for it, its card says what its relays do, and the note, dismissed,
/// does not come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_removal_its_relay_refuses_is_told_once_and_holds_its_circle() {
    let fx = a_queued_removal().await;
    let _ = settle(&fx.bob, &fx.group).await;
    fx.still_queued("a wake").await;

    fx.relay.answers(Answer::Refused);
    let foreground = || async {
        let _ = fx
            .bob
            .circle
            .drive_foreground(0)
            .await
            .expect("a foreground hold");
    };
    foreground().await;
    assert!(
        !fx.relay.changes().is_empty(),
        "premise: the removal was sent, and refused"
    );
    assert!(
        queued(&fx.bob, &fx.group) == 0 && nothing_stands(&fx.bob, &fx.group).await,
        "a removal no relay will take still stands"
    );
    let notice = fx.bob.circle.change_notice(&fx.group);
    assert_eq!(
        notice.notes, A_REMOVAL_DROPPED,
        "the removal ended and its circle was not told, once"
    );
    for mode in [DriveMode::FinishOnly, DriveMode::Full] {
        assert!(
            matches!(
                seals(&fx.bob, &fx.group, mode).await,
                LocationSeal::Deferred(SendHeld::RemovalUnmade)
            ),
            "a location was sealed for the member whose removal was not made"
        );
    }
    assert_eq!(
        cause(&fx.bob, &fx.group).await,
        Some(RecoveryCause::RelaysRequireAuth),
        "the circle does not say that its relays take nothing from this device"
    );

    fx.bob
        .circle
        .acknowledge_change_notice(&fx.group, &notice)
        .await
        .expect("the notice is acknowledged");
    for _ in 0..3 {
        fx.bob.clocks.advance(Duration::from_millis(MINUTE_MS));
        foreground().await;
        assert!(
            told(&fx.bob, &fx.group).is_empty() && fx.relay.changes().is_empty(),
            "the removal that ended was told, or sent, again"
        );
    }
}

/// The same of the foreground's poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_user_evolution_released_by_the_poll_plane_is_fanned_out_never_rolled_back() {
    let fx = a_queued_removal().await;
    fx.relay.answers(Answer::Silent);
    let first = verified(&sealed_by(&fx.alice, &fx.group, 7.25).await);
    let second = verified(&sealed_by(&fx.alice, &fx.group, 8.25).await);
    fx.bob.clocks.pass_the_window();

    let polled = fx
        .bob
        .circle
        .ingest_polled(DriveMode::Full, &first)
        .await
        .expect("the poll runs");
    assert!(!polled.errored, "the poll's advance was refused");
    let recorded = was_sent_and_stands(&fx).await;

    fx.relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(Duration::from_millis(MINUTE_MS));
    let polled = fx
        .bob
        .circle
        .ingest_polled(DriveMode::Full, &second)
        .await
        .expect("the poll runs");
    assert!(!polled.errored, "the poll's advance was refused");
    lands_as_recorded(&fx, &recorded).await;
}

/// A change an admin queued is made at the epoch its device stands at, ahead
/// of what the circle committed since and the device has not read: the
/// engine gives a queued change its one attempt before it opens another
/// convergence pass (`cgka-engine/src/message_processor/mod.rs`,
/// `converge_and_drain_with_deadline`). The sweep in front sends one commit,
/// the rival of the one on the relay, and the two admins then agree on which
/// stands.
///
/// If this fails because the commit is made at the later epoch, the engine
/// has changed and the queue can be ordered behind the backlog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_admin_change_is_made_ahead_of_the_backlog_as_a_rival_the_circle_adjudicates() {
    let fx = a_queued_removal().await;
    let _ = settle(&fx.bob, &fx.group).await;
    fx.still_queued("a wake").await;
    // Carol stands where Bob does, and reads only what is made there.
    let caught_up = group_messages(&fx.relay.behind);
    let _ = takes_in(&fx.carol, &fx.group, &caught_up).await;
    assert!(
        epoch(&fx.carol, &fx.group) == fx.before + 1,
        "premise: carol stands at bob's epoch"
    );
    let later = fx.alice_commits("two").await;

    let _ = run_catchup_in_foreground(&fx.bob.circle, &RelayManager::new(), SWEEP_SECS).await;

    let sent = fx.relay.changes();
    assert_eq!(sent.len(), 1, "the sweep did not send exactly one commit");
    let _ = takes_in(&fx.carol, &fx.group, &sent).await;
    assert!(
        !fx.lists_carol(&fx.carol) || epoch(&fx.carol, &fx.group) == fx.before + 2,
        "a queued admin change was made after the backlog it had not read: the engine's \
         one-attempt reservation no longer orders it first"
    );

    for _ in 0..3 {
        let _ = takes_in(&fx.alice, &fx.group, &sent).await;
        let _ = takes_in(&fx.bob, &fx.group, std::slice::from_ref(&later)).await;
    }
    assert!(
        epoch(&fx.alice, &fx.group) == epoch(&fx.bob, &fx.group)
            && fx.lists_carol(&fx.alice) == fx.lists_carol(&fx.bob),
        "the two rival commits left the two admins on different branches"
    );
    // The commit that lost is its author's to make again: whatever Alice
    // sends from here on, Bob is sent too.
    let before = group_messages(&fx.relay.behind).len();
    let _ = fx
        .alice
        .circle
        .drive_foreground(0)
        .await
        .expect("a foreground hold");
    let _ = sealed_by(&fx.alice, &fx.group, 7.25).await;
    let sent = group_messages(&fx.relay.behind).split_off(before);
    assert!(
        has_fix(&takes_in(&fx.bob, &fx.group, &sent).await, &fx.alice, 7.25),
        "one admin does not read the other after their rival commits"
    );
}

/// A come-back after an open only receives: in a claimed foreground it leaves
/// the queued change to that foreground's drive, and says nothing of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_come_back_in_the_foreground_drops_no_queued_change() {
    let fx = a_queued_removal().await;
    let next = fx.alice_commits("two").await;
    let _ = fx
        .bob
        .circle
        .ingest_for_test(&next)
        .await
        .expect("the peer's next commit is ingested");
    let fx = fx.bob_restarts_running();
    assert!(
        epoch(&fx.bob, &fx.group) == fx.before,
        "premise: the come-back has both commits to settle"
    );
    let plane = EngineProcessor::with_driver(
        Arc::clone(&fx.bob.circle),
        EventBus::new(),
        LiveDriver::default(),
    );
    plane.for_test().note_launched();
    assert!(plane.for_test().prove_foreground(), "premise: in front");
    fx.bob
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&fx.group));
    plane.for_test().owe_come_back();
    plane.for_test().come_back_if_owed().await;
    fx.still_queued("a come-back").await;
    let _ = fx.bobs_foreground_makes_it().await;
    assert!(
        !fx.lists_carol(&fx.bob),
        "the change made is not the removal the user asked for"
    );
}

/// The sweep's budget crosses the FFI as a number of seconds. A figure no
/// instant can represent is clamped, at every entry of the catch-up plane,
/// not added to the clock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_budget_no_instant_can_hold_is_clamped_at_every_entry() {
    let member = CircleMember::new();
    let (circle, relays) = (&member.circle, RelayManager::new());
    for outcome in [
        run_catchup_in_background(circle, &relays, u64::MAX, may_not()[0]).await,
        run_refused_refetch(circle, &relays, u64::MAX).await,
        run_refused_refetch_in_background(circle, &relays, u64::MAX, 0).await,
        run_catchup_in_foreground(circle, &relays, u64::MAX).await,
    ] {
        assert_eq!(outcome.circles_swept, 0);
        assert!(!outcome.drive_errored);
    }
}

// ── A leave asked for while the circle settles ───────────────────────────────

/// A leave asked for while the circle settles is never answered as one that
/// was not made: it is pending, it holds every location of the circle, the
/// lines it writes name nothing, and the next foreground drive proposes it.
///
/// On one thread, so the lines captured are this test's own.
#[tokio::test]
async fn a_leave_asked_while_its_circle_settles_is_pending_names_nothing_and_is_carried_on() {
    let fx = a_settling_circle().await;
    let commit = group_messages(&fx.relay.behind)
        .pop()
        .expect("alice's commit");
    let _ = fx
        .carol
        .circle
        .ingest_for_test(&commit)
        .await
        .expect("carol takes the commit in");
    let now_ms = nostr::prelude::Timestamp::now().as_secs() * 1_000;
    let lines = helpers::capture_haven_log_here(Box::pin(async {
        let left = fx
            .carol
            .circle
            .leave_circle_driven(&fx.group, now_ms)
            .await
            .expect("the leave is asked for");
        assert!(
            matches!(left.status, LeaveStatus::Pending),
            "a leave its circle is not settled for was not answered as pending"
        );
        assert!(
            queued(&fx.carol, &fx.group) == 1 && fx.relay.changes().is_empty(),
            "premise: the leave is queued, and nothing was proposed yet"
        );
        for mode in [DriveMode::FinishOnly, DriveMode::Full] {
            assert!(
                matches!(
                    seals(&fx.carol, &fx.group, mode).await,
                    LocationSeal::Deferred(SendHeld::Leaving)
                ),
                "a location was sealed for a circle being left"
            );
        }
        assert_eq!(
            cause(&fx.carol, &fx.group).await,
            Some(RecoveryCause::Leaving),
            "the circle does not say that it is being left"
        );
        fx.carol.clocks.pass_the_window();
        let drive = fx
            .carol
            .circle
            .drive_foreground(now_ms)
            .await
            .expect("a hold");
        assert!(!drive.resumed.errored, "the foreground's drive was refused");
    }))
    .await;
    helpers::assert_some_line_from(&lines, "haven_core");
    helpers::assert_no_needles(
        &helpers::haven_core_lines(&lines),
        &[
            &hex::encode(fx.group.as_slice()),
            &hex::encode(ngid(&fx.carol, &fx.group)),
            &fx.carol.pubkey_hex(),
            &fx.bob.pubkey_hex(),
        ],
    );
    let proposed = fx.relay.changes();
    assert_eq!(
        proposed.len(),
        1,
        "the leave was not proposed, once, when the circle settled"
    );
    assert_eq!(queued(&fx.carol, &fx.group), 0, "the leave is still queued");
    let _ = takes_in(&fx.alice, &fx.group, &proposed).await;
    assert!(
        helpers::drive::eviction_due_in(&fx.alice, &fx.group)
            .await
            .is_some(),
        "what was proposed is not carol's leave"
    );
}

// ── A change an upgraded store holds queued ──────────────────────────────────

/// Ends Bob's process and starts another, his store read as one an earlier
/// version wrote: its one pass of an upgrade not made yet.
fn bob_upgrades(fx: Settling, clocks: Option<Arc<MemberClocks>>) -> Settling {
    store(&fx.bob)
        .execute(
            "DELETE FROM user_settings WHERE key = 'mdk_v024_upgraded'",
            [],
        )
        .map(|gone| assert_eq!(gone, 1, "premise: the store was marked upgraded"))
        .expect("the mark is cleared");
    let mut bob = fx.bob.closed();
    if let Some(clocks) = clocks {
        bob.clocks = clocks;
    }
    Settling {
        bob: bob.opened(),
        ..fx
    }
}

/// What a circle is told of a removal dropped unmade with the member it
/// named still in the circle: that it was a REMOVAL — that member may still
/// be reading.
const A_REMOVAL_DROPPED: [ChangeNote; 1] = [ChangeNote::QueuedRemovalDropped];

/// A removal found queued at the first open of a store an earlier version
/// wrote is dropped before any advance, its circle told, in each receive
/// configuration. It is not made later, unasked, and holds no input back:
/// the peers' commits are applied. Nothing is sealed for the circle while
/// the member it named is listed, and once another admin has removed that
/// member it holds nothing and is told no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_found_queued_at_an_upgrade_is_dropped_said_and_holds_nothing_back() {
    for live_sync in [true, false] {
        let fx = a_queued_removal().await;
        assert!(told(&fx.bob, &fx.group).is_empty(), "premise");

        let mut fx = bob_upgrades(fx, live_sync.then(MemberClocks::running));
        assert_eq!(
            (queued(&fx.bob, &fx.group), told(&fx.bob, &fx.group)),
            (0, A_REMOVAL_DROPPED.to_vec()),
            "a removal found queued at the upgrade was kept, dropped with nothing said, or \
             not said as a removal"
        );

        let next = fx.alice_commits("two").await;
        if live_sync {
            let plane = EngineProcessor::new(Arc::clone(&fx.bob.circle), EventBus::new());
            let _ = plane
                .process_group_event(&next, &ngid(&fx.bob, &fx.group))
                .await;
        } else {
            fx.bobs_poll_follows(&next).await;
        }
        assert!(
            epoch(&fx.bob, &fx.group) == fx.before + 2
                && epoch(&fx.alice, &fx.group) == fx.before + 2,
            "the device did not follow its circle after the open (live_sync={live_sync})"
        );
        assert!(
            matches!(
                seals(&fx.bob, &fx.group, DriveMode::FinishOnly).await,
                LocationSeal::Deferred(SendHeld::RemovalUnmade)
            ) && cause(&fx.bob, &fx.group).await == Some(RecoveryCause::RemovalUnmade),
            "the upgrade itself left the circle unheld (live_sync={live_sync})"
        );
        let _ = fx
            .bob
            .circle
            .drive_foreground(0)
            .await
            .expect("a foreground hold");
        assert!(
            fx.lists_carol(&fx.bob) && fx.relay.changes().is_empty(),
            "the change dropped at the upgrade was made all the same"
        );
        for mode in [DriveMode::FinishOnly, DriveMode::Full] {
            assert!(
                matches!(
                    seals(&fx.bob, &fx.group, mode).await,
                    LocationSeal::Deferred(SendHeld::RemovalUnmade)
                ),
                "a removal dropped at the upgrade left its circle's sends unheld with the \
                 member it named still in the circle (live_sync={live_sync})"
            );
        }

        let removed = fx
            .alice
            .circle
            .remove_members_driven(&fx.group, &[fx.carol.pubkey_hex()])
            .await
            .expect("alice removes carol");
        assert_eq!(removed.status, EvolutionStatus::Confirmed, "premise");
        let removal = fx.relay.changes();
        for _ in 0..2 {
            let _ = takes_in(&fx.bob, &fx.group, &removal).await;
        }
        assert!(
            !fx.lists_carol(&fx.bob),
            "premise: the member is gone (live_sync={live_sync})"
        );
        fx.bob = fx.bob.reopen();
        assert!(
            told(&fx.bob, &fx.group).is_empty(),
            "a removal is still said to have to be asked for again when nobody it named is \
             in the circle (live_sync={live_sync})"
        );
        assert!(
            matches!(
                seals(&fx.bob, &fx.group, DriveMode::FinishOnly).await,
                LocationSeal::Sealed { .. }
            ),
            "a removal of nobody still in the circle holds its sends (live_sync={live_sync})"
        );
    }
}

/// A circle that cannot be told keeps its queued change: the note, and for a
/// removal whom it names, are the only other trace of what the user asked
/// for. Meanwhile the session gives no hold, so nothing makes it either; the
/// open that can tell it drops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_found_queued_at_an_upgrade_is_kept_while_its_circle_cannot_be_told() {
    const FAULTS: [(&str, &str); 2] = [
        (
            "CREATE TRIGGER test_note_insert BEFORE INSERT ON commit_notes
             BEGIN SELECT RAISE(ABORT, 'injected'); END;
             CREATE TRIGGER test_note_update BEFORE UPDATE ON commit_notes
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
            "DROP TRIGGER test_note_insert; DROP TRIGGER test_note_update;",
        ),
        (
            "CREATE TRIGGER test_target_insert BEFORE INSERT ON removal_targets
             BEGIN SELECT RAISE(ABORT, 'injected'); END;",
            "DROP TRIGGER test_target_insert;",
        ),
    ];
    for (arm, disarm) in FAULTS {
        let fx = a_queued_removal().await;
        store(&fx.bob).execute_batch(arm).expect("the fault is set");
        let mut fx = bob_upgrades(fx, None);
        assert!(
            matches!(
                fx.bob.circle.drive_foreground(0).await,
                Err(haven_core::circle::CircleError::EngineHeld)
            ),
            "a session whose upgrade is unfinished gave a hold"
        );
        assert_eq!(
            (queued(&fx.bob, &fx.group), told(&fx.bob, &fx.group)),
            (1, Vec::new()),
            "a queued removal was dropped though its circle could not be told, or whom it \
             named could not be kept"
        );
        assert!(fx.relay.changes().is_empty(), "the kept change was made");
        assert_eq!(
            cause(&fx.bob, &fx.group).await,
            Some(RecoveryCause::Quarantined),
            "a circle whose session gives no hold reads as one nothing is wrong with"
        );

        store(&fx.bob)
            .execute_batch(disarm)
            .expect("the fault is lifted");
        fx.bob = fx.bob.reopen();
        assert_eq!(
            (queued(&fx.bob, &fx.group), told(&fx.bob, &fx.group)),
            (0, A_REMOVAL_DROPPED.to_vec()),
        );
        assert!(
            held(&fx.bob) == [fx.carol.pubkey_hex()],
            "whom the dropped removal names was not kept"
        );
    }
}

// ── A queued invitation ──────────────────────────────────────────────────────

/// What an inviter fetches of `member`, whose inbox relays are `inboxes`.
async fn invitation_for(member: &CircleMember, inboxes: &[&ScriptedRelay]) -> MemberKeyPackage {
    let inboxes: Vec<String> = inboxes.iter().map(|inbox| inbox.url().to_owned()).collect();
    MemberKeyPackage {
        key_package_event: create_key_package_event(member.host(), &member.keys, &inboxes).await,
        inbox_relays: inboxes,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

/// [`a_settling_circle`], Bob's invitation of Dave, whose inbox relays are
/// `inboxes`, queued in it, and then settled.
async fn a_queued_invite(inboxes: &[&ScriptedRelay]) -> (Settling, CircleMember) {
    let fx = a_settling_circle().await;
    let dave = CircleMember::new();
    let asked = fx
        .bob
        .circle
        .add_members_driven(&fx.group, &[invitation_for(&dave, inboxes).await])
        .await
        .expect("the invite is asked for");
    fx.premise_queued(asked.status);
    assert!(
        inboxes.iter().all(|inbox| inbox.offers() == 0),
        "premise: no Welcome was sent"
    );
    fx.bob.clocks.pass_the_window();
    (fx, dave)
}

/// The Welcomes `member` still owes a relay, as its engine stored them.
async fn welcomes_owed(member: &CircleMember) -> Vec<Event> {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(None, |rt| rt.outstanding_welcome_deliveries())
        .unwrap_or_else(|_| panic!("the Welcomes owed are read"))
        .into_iter()
        .map(|(_, wrap)| Event::from_json(&wrap.payload).expect("the stored event"))
        .collect()
}

/// A send that may make no change meets a queued invite: it is not made, no
/// relay is asked, and the answer says what holds the circle. The same send
/// in front of its user makes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_that_may_make_no_change_leaves_a_queued_invite_and_says_what_holds_it() {
    let inbox = ScriptedRelay::start();
    let (fx, dave) = a_queued_invite(&[&inbox]).await;
    for _ in 0..5 {
        assert!(
            matches!(
                seals(&fx.bob, &fx.group, DriveMode::FinishOnly).await,
                LocationSeal::Deferred(SendHeld::StoredInput)
            ),
            "a send past a queued invite was sealed, or did not say what holds its circle"
        );
        fx.still_queued("a send that may make no change").await;
        assert!(
            inbox.offers() == 0 && !roster(&fx.bob, &fx.group).contains(&dave.pubkey_hex()),
            "a send that may make no change made the invite"
        );
    }

    let _ = seals(&fx.bob, &fx.group, DriveMode::Full).await;
    let _ = fx.was_made().await;
    assert!(
        roster(&fx.bob, &fx.group).contains(&dave.pubkey_hex()),
        "control: the same send in front of its user makes the invite"
    );
}

/// The send that finds its circle settled behind a queued invite makes the
/// invite first: it is recorded with its Welcome in that hold, its commit is
/// sent, and the Welcome goes to the invitee, once, only when a relay has
/// acknowledged the commit. Nothing of it is owed after, and the circle's
/// next location is sealed and read by whoever was invited.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_invite_released_by_the_deferred_send_repair_keeps_its_welcome_obligation() {
    let inbox = ScriptedRelay::start();
    let (fx, dave) = a_queued_invite(&[&inbox]).await;
    let owed_before = welcomes_owed(&fx.bob).await;

    fx.relay.answers(Answer::Silent);
    assert!(
        matches!(
            seals(&fx.bob, &fx.group, DriveMode::Full).await,
            LocationSeal::Deferred(SendHeld::AwaitingRelays)
        ),
        "a location was sealed past an invite no relay acknowledged"
    );
    let sent = fx.relay.changes();
    assert!(
        !sent.is_empty() && staged(&fx.bob, &fx.group).await.is_some(),
        "the released invite was not sent under its record"
    );
    assert_eq!(
        inbox.offers(),
        0,
        "a Welcome left before its commit was acknowledged"
    );

    fx.relay.answers(Answer::Accepted);
    fx.bob.clocks.advance(Duration::from_millis(MINUTE_MS));
    let _ = seals(&fx.bob, &fx.group, DriveMode::Full).await;
    assert!(
        fx.was_made().await == sent[0],
        "the invite acknowledged is not the one that was recorded"
    );
    assert!(
        roster(&fx.bob, &fx.group).contains(&dave.pubkey_hex()),
        "the invite was not applied"
    );
    let welcomes = gift_wraps(&inbox);
    assert!(
        welcomes.len() == 1 && inbox.offers() == 1,
        "the released invite's Welcome was not delivered once"
    );
    assert!(
        welcomes[0]
            .tags
            .iter()
            .any(|tag| tag.as_slice() == ["p".to_owned(), dave.pubkey_hex()]),
        "the Welcome was not addressed to the invitee"
    );
    assert!(
        welcomes_owed(&fx.bob).await == owed_before && queued(&fx.bob, &fx.group) == 0,
        "the delivered Welcome is still owed, or the invite is still queued"
    );

    joins(&dave, &welcomes[0]).await;
    let fix = sealed_by(&fx.bob, &fx.group, 3.0).await;
    assert!(
        reads(&dave, &fix).await,
        "who was invited does not read the circle's next location"
    );
}

/// A queued invite is made and its Welcome sent as it was sealed, whatever
/// its size: nothing is refused in advance. When every inbox relay of the
/// invitee refuses it as too large the inviter is told so, once; when one of
/// them takes it nobody is told anything, and the invitee joins from it.
///
/// A send ends at the first acknowledgement, so the inbox that takes it reads
/// it without an answer until the other has been asked, and refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_invite_whose_welcome_every_inbox_relay_refuses_for_size_is_made_and_told_once() {
    for one_takes_it in [false, true] {
        let inboxes = [ScriptedRelay::start(), ScriptedRelay::start()];
        let offered = Arc::<Mutex<Vec<(usize, Event)>>>::default();
        for (at, inbox) in inboxes.iter().enumerate() {
            let log = Arc::clone(&offered);
            inbox.on_publish(move |event| {
                let mut log = log.lock().expect("the offers");
                log.push((at, event.clone()));
                if one_takes_it && at == 1 {
                    if log.iter().any(|(at, _)| *at == 0) {
                        Verdict::Keep
                    } else {
                        Verdict::HangUp
                    }
                } else {
                    Verdict::Refuse("invalid: event too large: 65536".to_owned())
                }
            });
        }
        let (fx, dave) = a_queued_invite(&[&inboxes[0], &inboxes[1]]).await;

        let _ = fx.bobs_foreground_makes_it().await;
        assert!(
            roster(&fx.bob, &fx.group).contains(&dave.pubkey_hex()),
            "the queued invite was not made"
        );
        if one_takes_it && gift_wraps(&inboxes[1]).is_empty() {
            fx.bob.clocks.advance(Duration::from_millis(90 * MINUTE_MS));
            let _ = fx
                .bob
                .circle
                .drive_foreground(0)
                .await
                .expect("a foreground hold");
        }
        let offers = offered.lock().expect("the offers").clone();
        let wrap = &offers[0].1;
        assert!(
            [0, 1].map(|inbox| offers.iter().any(|(at, _)| *at == inbox)) == [true; 2]
                && offers.iter().all(|(_, offer)| offer == wrap),
            "the Welcome was not sent to each inbox relay, the same to both"
        );
        if one_takes_it {
            assert!(
                gift_wraps(&inboxes[1]).len() == 1,
                "premise: one inbox relay took the Welcome, after the other refused it"
            );
            assert!(
                told(&fx.bob, &fx.group).is_empty(),
                "an invitation one relay took was told as one none takes"
            );
            fx.bobs_next_fix_is_read().await;
            joins(&dave, &gift_wraps(&inboxes[1])[0]).await;
            continue;
        }

        let notice = fx.bob.circle.change_notice(&fx.group);
        assert!(
            notice.notes == [ChangeNote::WelcomeTooLarge],
            "the inviter was not told that no inbox relay takes the invitation"
        );
        assert!(
            offers.len() == 2 && welcomes_owed(&fx.bob).await == std::slice::from_ref(wrap),
            "what the inbox relays were sent is not the Welcome as it was sealed"
        );
        fx.bobs_next_fix_is_read().await;
        fx.bob
            .circle
            .acknowledge_change_notice(&fx.group, &notice)
            .await
            .expect("the notice is acknowledged");
        for _ in 0..3 {
            fx.bob.clocks.advance(Duration::from_millis(90 * MINUTE_MS));
            let _ = fx
                .bob
                .circle
                .drive_foreground(0)
                .await
                .expect("a foreground hold");
            assert!(
                told(&fx.bob, &fx.group).is_empty(),
                "the same Welcome was told of again"
            );
        }
    }
}
