//! What a hold that may not begin a change does with one (Security Rule 13).
//!
//! Away from the foreground a hold sends for a first time only what its
//! caller was permitted to send. One that was not, one whose window has no
//! room for a first send, and one whose permission was withdrawn finish what
//! a relay was already sent, and begin nothing: no commit of the engine's own
//! leaves, and a change the user asked for waits. Each thing such a hold must
//! never do has a test here that fails when its gate is ignored at that site.

mod helpers;

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use cgka_traits::engine::GroupEvent;
use cgka_traits::{FanoutTargetStatus, MemberId};
use haven_core::circle::{CircleError, CircleManager, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    set_epoch_anchor_write_fault_for_test, set_stored_message_write_fault_naming_for_test,
};
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::nostr::mls::{ChangeNote, Receive};
use haven_core::relay::fanout::{
    CircleRows, EvolutionStatus, LocationSeal, Publishing, ResumeOutcome, RoutingClaim, RowsUnread,
    SendHeld,
};
use haven_core::relay::runtime_transport::{
    BackgroundSends, DriveMode, SendsLatch, FIRST_SEND_ROOM,
};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{set_discovery_relays_for_test, RelayManager, VerifiedEvent};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Tag, Timestamp};
use tokio::sync::watch;

use helpers::drive::{
    epoch, eviction_due_in, has_fix, lands_while_waiting, leave_of, make_a_departure_due, reads,
    records_of, roster, sealed_by, settle, staged, stored_fix, takes_in, MemberClocks, HOUR_MS,
    MINUTE_MS, SECOND_MS,
};
use helpers::stranded::{mls_db, newest_commit_row, parks, split, unopenable};
use helpers::{
    create_key_package_event, found_circle, joins, setup_circle_of, CircleFixture, CircleMember,
};

// ── The relays ───────────────────────────────────────────────────────────────

/// What a relay does with a commit or a proposal; a location it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Accepted,
    /// `OK false`, final.
    Refused,
    /// Read, and never answered: the connection ends.
    Silent,
    /// No connection comes about.
    Unreachable,
}

/// A loopback relay behind a door: shut, every dial meets a closed socket.
/// It tells every group message it was handed, whatever it answered.
struct Relay {
    behind: ScriptedRelay,
    way: String,
    open: watch::Sender<bool>,
    handed: Arc<Mutex<Vec<Event>>>,
}

impl Relay {
    async fn start(answer: Answer) -> Self {
        let behind = ScriptedRelay::start();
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
        relay.answers(answer);
        relay
    }

    fn answers(&self, answer: Answer) {
        self.answers_after(answer, || ());
    }

    /// Answers every commit and every proposal with `answer`, once `first`
    /// was called: what lands while the relay holds the event.
    fn answers_after(&self, answer: Answer, first: impl Fn() + Send + Sync + 'static) {
        let _ = self.open.send(answer != Answer::Unreachable);
        let handed = Arc::clone(&self.handed);
        self.behind.on_publish(move |event| {
            if event.kind != Kind::MlsGroupMessage {
                return Verdict::Keep;
            }
            handed.lock().expect("the record").push(event.clone());
            if !is_a_change(event) {
                return Verdict::Keep;
            }
            first();
            match answer {
                Answer::Accepted => Verdict::Keep,
                Answer::Refused => Verdict::Refuse("blocked: not here".to_owned()),
                Answer::Silent | Answer::Unreachable => Verdict::HangUp,
            }
        });
    }

    /// The group messages it was handed since this was last asked.
    fn taken(&self) -> Vec<Event> {
        std::mem::take(&mut *self.handed.lock().expect("the record"))
    }

    /// [`Self::taken`], the locations left out.
    fn changes(&self) -> Vec<Event> {
        let mut taken = self.taken();
        taken.retain(is_a_change);
        taken
    }
}

/// Whether `event` is a commit or a proposal: `h` and no other tag.
fn is_a_change(event: &Event) -> bool {
    event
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

// ── The members and their holds ──────────────────────────────────────────────

/// A member whose background sends `latch` ends, as a user's choice does.
fn ended_by(latch: &Arc<SendsLatch>) -> CircleMember {
    let (keys, dir) = (
        Keys::generate(),
        tempfile::TempDir::new().expect("temp dir"),
    );
    let clocks = MemberClocks::held();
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

/// A circle of `size` on `relays`, and the latch on its admin's sends.
async fn circle_on(size: usize, relays: &[&Relay]) -> (CircleFixture, Arc<SendsLatch>) {
    LazyLock::force(&DISCOVERY);
    let latch = Arc::new(SendsLatch::default());
    let mut members = vec![ended_by(&latch)];
    members.extend((1..size).map(|_| CircleMember::new()));
    let ways: Vec<&str> = relays.iter().map(|relay| relay.way.as_str()).collect();
    (setup_circle_of(members, &ways).await, latch)
}

/// Why a background hold may not begin a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum May {
    /// Its caller was not permitted to send.
    NotPermitted,
    /// The window the operating system leaves it has no room for a first send.
    NoRoom,
}

const MAY_NOT: [May; 2] = [May::NotPermitted, May::NoRoom];

fn sends(may: May) -> BackgroundSends {
    BackgroundSends {
        permitted: may == May::NoRoom,
        window: (may == May::NoRoom)
            .then(|| FIRST_SEND_ROOM.saturating_sub(Duration::from_secs(1))),
        epoch: 0,
    }
}

/// What a caller the user permitted hands its hold, under the token `latch`
/// gives now.
fn permitted(latch: &SendsLatch) -> BackgroundSends {
    BackgroundSends {
        permitted: true,
        window: None,
        epoch: latch.epoch(),
    }
}

/// One background drive.
async fn wakes(member: &CircleMember, sends: BackgroundSends) -> ResumeOutcome {
    member.circle.drive_background(sends).await.expect("a hold")
}

fn passes(member: &CircleMember, by_ms: u64) {
    member.clocks.advance(Duration::from_millis(by_ms));
}

/// `by_ms` passes, and the app comes to the front.
async fn comes_back(member: &CircleMember, by_ms: u64) {
    passes(member, by_ms);
    let drive = member.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the foreground's drive was refused");
}

/// What a send of `mode`, asked under the token `sends_epoch`, made of a
/// location.
async fn seals(
    member: &CircleMember,
    group: &GroupId,
    mode: DriveMode,
    sends_epoch: u64,
) -> LocationSeal {
    member
        .circle
        .seal_location_driven(group, &LocationMessage::new(51.5, -0.12), mode, sends_epoch)
        .await
        .expect("the send is answered")
        .seal
}

/// What holds a location `member` asks to send from the background.
async fn held_away(member: &CircleMember, group: &GroupId) -> Option<SendHeld> {
    match seals(member, group, DriveMode::FinishOnly, 0).await {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
    }
}

/// A change of `group`'s that removes nobody: its last member an admin too.
async fn hands_over(fx: &CircleFixture) -> EvolutionStatus {
    fx.admin()
        .circle
        .admin_handoff_driven(
            &fx.group,
            &fx.members.last().expect("a member").keys.public_key(),
        )
        .await
        .expect("the change is asked for")
        .status
}

/// A circle of three on `relays`, each answering as it says, whose admin has
/// handed over to its last member and still awaits them.
async fn a_hand_over_awaiting(
    answers: &[Answer],
) -> (
    CircleMember,
    Vec<CircleMember>,
    GroupId,
    Vec<Relay>,
    Arc<SendsLatch>,
) {
    let mut relays = Vec::new();
    for answer in answers {
        relays.push(Relay::start(*answer).await);
    }
    let (fx, latch) = circle_on(3, &relays.iter().collect::<Vec<_>>()).await;
    for relay in &relays {
        let _ = relay.taken();
    }
    assert_eq!(
        hands_over(&fx).await,
        EvolutionStatus::Unresolved,
        "premise: no relay acknowledged it"
    );
    let (admin, others, group) = split(fx);
    (admin, others, group, relays, latch)
}

/// What a commit stands as: whether it is staged, and of each record the
/// bytes, each relay's answer, when one was first asked, and whether one may
/// hold it. A record a hold kept back counts as asked about, not as asked.
async fn standing(
    member: &CircleMember,
    group: &GroupId,
) -> (
    bool,
    Vec<(Vec<u8>, Vec<FanoutTargetStatus>, Option<u64>, bool)>,
) {
    let records = records_of(member, group)
        .await
        .iter()
        .map(|record| {
            (
                record.request().message.payload.clone(),
                record.target_statuses().to_vec(),
                record.first_attempt_at_ms(),
                record.possible_exposure(),
            )
        })
        .collect();
    (staged(member, group).await.is_some(), records)
}

/// What the circle has not been told.
fn told(member: &CircleMember, group: &GroupId) -> Vec<ChangeNote> {
    member.circle.change_notice(group).notes
}

fn verified(event: Event) -> VerifiedEvent {
    VerifiedEvent::verify(event).expect("a genuine event")
}

/// Nothing of a commit is left: none is staged, and no record holds one.
async fn nothing_is_left(member: &CircleMember, group: &GroupId) -> bool {
    staged(member, group).await.is_none() && records_of(member, group).await.is_empty()
}

/// Whether `result` is a location, and not word of a change.
fn is_a_fix(result: &LocationMessageResult) -> bool {
    matches!(result, LocationMessageResult::Location { .. })
}

/// Two locations of one peer's read alike but for their place.
fn latitude_of(index: u32) -> f64 {
    f64::from(index) + 10.125
}

// ── What a hold that may not begin a change finishes ─────────────────────────

/// The same bytes go to the relay that is due, and its acknowledgement
/// applies the commit in that call: nothing of it is left, and a later hold
/// asks no relay for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_call_confirms_a_commit_its_own_send_was_acknowledged_for() {
    for may in MAY_NOT {
        let (admin, _others, group, relays, _) = a_hand_over_awaiting(&[Answer::Silent]).await;
        let before = epoch(&admin, &group);
        let first = relays[0].taken();
        assert_eq!(first.len(), 1, "premise: sent once");
        relays[0].answers(Answer::Accepted);
        passes(&admin, MINUTE_MS);

        assert!(!wakes(&admin, sends(may)).await.errored);
        assert!(
            relays[0].taken() == first,
            "{may:?}: the relay that was due was not sent the same bytes once"
        );
        assert!(
            epoch(&admin, &group) == before + 1 && nothing_is_left(&admin, &group).await,
            "{may:?}: a commit its relay had just acknowledged was not confirmed"
        );

        passes(&admin, HOUR_MS);
        let _ = wakes(&admin, sends(may)).await;
        assert!(
            relays[0].taken().is_empty(),
            "{may:?}: a relay was asked again for an applied commit"
        );
    }
}

/// A commit a relay acknowledged and whose confirm failed is told as that,
/// not as awaiting its relays. The stored record is all the confirm needs: in
/// the same process or after its death, the next send from the background
/// confirms it with no relay asked again, and is itself made.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_acknowledgement_is_confirmed_by_a_finish_only_call_with_no_relay_asked_again() {
    for dies in [false, true] {
        let (mut admin, _others, group, relays, _) = a_hand_over_awaiting(&[Answer::Silent]).await;
        let before = epoch(&admin, &group);
        let (db, key) = mls_db(admin.dir.path());
        relays[0].answers(Answer::Accepted);
        let _ = relays[0].taken();
        passes(&admin, MINUTE_MS);
        set_epoch_anchor_write_fault_for_test(&db, &key, before + 1, true).expect("arm");
        let _ = wakes(&admin, sends(May::NotPermitted)).await;
        assert_eq!(relays[0].taken().len(), 1, "premise: the relay was asked");
        let (pending, records) = standing(&admin, &group).await;
        assert!(
            pending && records.len() == 1 && records[0].1 == [FanoutTargetStatus::Accepted],
            "a confirm that failed was taken for a failed publish, or lost the answer"
        );
        if dies {
            admin = admin.reopen();
        }
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::Acknowledged),
            "a send held by an acknowledged commit was told something else"
        );
        set_epoch_anchor_write_fault_for_test(&db, &key, before + 1, false).expect("disarm");

        assert_eq!(held_away(&admin, &group).await, None, "dies: {dies}");
        assert!(
            epoch(&admin, &group) == before + 1 && nothing_is_left(&admin, &group).await,
            "a stored acknowledgement was not confirmed by the next finish-only call"
        );
        let handed = relays[0].taken();
        assert!(
            handed.len() == 1 && !is_a_change(&handed[0]),
            "confirming a stored acknowledgement asked a relay again"
        );
    }
}

/// What a peer sent behind a commit whose confirm failed is read by the
/// finish-only call that finishes the confirm — whichever mode's confirm it
/// was, in the same process or after its death — ahead of the event that call
/// was made with. No relay is asked.
#[tokio::test(flavor = "multi_thread")]
async fn what_waited_behind_a_failed_confirm_is_read_by_the_finish_only_call_that_finishes_it() {
    for (in_front, dies) in [(true, false), (false, false), (false, true)] {
        let (mut admin, others, group, relays, _) = a_hand_over_awaiting(&[Answer::Silent]).await;
        let before = epoch(&admin, &group);
        let (db, key) = mls_db(admin.dir.path());
        let waiting = sealed_by(&others[0], &group, 48.25).await;
        assert!(
            parks(&admin, &waiting).await,
            "premise: kept unread behind the pending commit"
        );
        relays[0].answers(Answer::Accepted);
        passes(&admin, MINUTE_MS);
        set_epoch_anchor_write_fault_for_test(&db, &key, before + 1, true).expect("arm");
        let _ = relays[0].taken();
        if in_front {
            let _ = admin.circle.drive_foreground(0).await.expect("a hold");
        } else {
            let _ = wakes(&admin, sends(May::NotPermitted)).await;
        }
        set_epoch_anchor_write_fault_for_test(&db, &key, before + 1, false).expect("disarm");
        assert!(
            relays[0].taken().len() == 1 && staged(&admin, &group).await.is_some(),
            "premise: acknowledged, and the confirm failed"
        );
        assert!(!stored_fix(&admin, &group, &others[0], 48.25), "premise");
        if dies {
            admin = admin.reopen();
        }

        let fresh = sealed_by(&others[1], &group, 48.5).await;
        let _ = relays[0].taken();
        let mut handed = admin
            .circle
            .ingest_for_test(&fresh)
            .await
            .expect("the next finish-only call runs");
        handed.retain(is_a_fix);
        assert!(
            handed.len() == 2
                && has_fix(&handed[..1], &others[0], 48.25)
                && has_fix(&handed[1..], &others[1], 48.5),
            "in_front {in_front}, dies {dies}: what waited behind the commit was not read by \
             that call, ahead of the event it was made with"
        );
        assert!(
            !settle(&admin, &group).await.iter().any(is_a_fix),
            "in_front {in_front}, dies {dies}: a location was handed on twice"
        );
        assert!(
            epoch(&admin, &group) == before + 1
                && stored_fix(&admin, &group, &others[0], 48.25)
                && stored_fix(&admin, &group, &others[1], 48.5),
        );
        assert!(
            relays[0].taken().is_empty(),
            "finishing a stored confirm asked a relay"
        );
    }
}

/// The hold that comes after one whose replay ended on an error.
#[derive(Clone, Copy, Debug)]
enum Next {
    /// A background drive that may not send.
    Wake,
    /// The foreground's drive.
    Front,
    /// A location sent from the background.
    Seal,
}

/// What a confirm's replay leaves stranded is all handed on by the next drive
/// or send, whichever it is and however much of it there is: the replay ends
/// on an error at the first of twenty-one fixes, and that hold hands on every
/// one behind it, before anything else and in the order it came. A send is
/// made all the same, and no later hold hands on any of them again. The one
/// the replay failed at is stored by the next process at the latest.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_confirms_replay_left_stranded_is_handed_on_first_by_the_next_drive_or_send() {
    const BEHIND: u32 = 20;
    for (in_front, next) in [
        (false, Next::Wake),
        (false, Next::Front),
        (false, Next::Seal),
        (true, Next::Wake),
    ] {
        let (admin, others, group, relays, latch) = a_hand_over_awaiting(&[Answer::Silent]).await;
        let before = epoch(&admin, &group);
        let (db, key) = mls_db(admin.dir.path());
        let struck = sealed_by(&others[0], &group, 48.25).await;
        assert!(parks(&admin, &struck).await, "premise: kept unread");
        for index in 0..BEHIND {
            let fix = sealed_by(&others[1], &group, latitude_of(index)).await;
            assert!(parks(&admin, &fix).await, "premise: kept unread");
        }
        set_stored_message_write_fault_naming_for_test(&db, &key, struck.id.as_bytes(), true)
            .expect("arm");
        relays[0].answers(Answer::Accepted);
        passes(&admin, MINUTE_MS);
        let resumed = if in_front {
            let drive = admin.circle.drive_foreground(0).await.expect("a hold");
            drive.resumed
        } else {
            wakes(&admin, sends(May::NotPermitted)).await
        };
        set_stored_message_write_fault_naming_for_test(&db, &key, struck.id.as_bytes(), false)
            .expect("disarm");
        assert!(
            resumed.errored
                && epoch(&admin, &group) == before + 1
                && !resumed.replayed.iter().any(is_a_fix),
            "premise: the commit was applied, and its replay ended on an error at the first"
        );

        let _ = relays[0].taken();
        // Whether the fix the replay failed at is handed on too is not this
        // test's subject: it is left out of both counts.
        let not_the_struck =
            |one: &LocationMessageResult| !has_fix(std::slice::from_ref(one), &others[0], 48.25);
        let mut handed = match next {
            Next::Wake => wakes(&admin, sends(May::NotPermitted)).await.replayed,
            Next::Front => {
                let drive = admin.circle.drive_foreground(0).await.expect("a hold");
                drive.resumed.replayed
            }
            Next::Seal => {
                let sent = admin
                    .circle
                    .seal_location_driven(
                        &group,
                        &LocationMessage::new(51.5, -0.12),
                        DriveMode::FinishOnly,
                        latch.epoch(),
                    )
                    .await
                    .expect("the send is answered");
                assert!(
                    matches!(sent.seal, LocationSeal::Sealed { .. })
                        && relays[0].taken().len() == 1,
                    "the send that handed on what was stranded was not itself made"
                );
                sent.replayed
            }
        };
        handed.retain(not_the_struck);
        assert!(
            handed.len() == BEHIND as usize
                && (0..BEHIND).zip(&handed).all(|(index, one)| has_fix(
                    std::slice::from_ref(one),
                    &others[1],
                    latitude_of(index)
                )),
            "in_front {in_front}, {next:?}: what a confirm's replay left stranded was not all \
             handed on by the next hold, before anything else, in the order it came"
        );

        // Not again: by a wake, by the foreground, nor by an event taken in.
        let fresh = sealed_by(&others[1], &group, 77.5).await;
        let mut later = wakes(&admin, sends(May::NotPermitted)).await.replayed;
        let drive = admin.circle.drive_foreground(0).await.expect("a hold");
        later.extend(drive.resumed.replayed);
        later.extend(takes_in(&admin, &group, &[fresh]).await);
        later.retain(|one| is_a_fix(one) && not_the_struck(one));
        assert!(
            later.len() == 1 && has_fix(&later, &others[1], 77.5),
            "in_front {in_front}, {next:?}: a later hold handed on what was handed on before"
        );

        let admin = admin.reopen();
        let _ = settle(&admin, &group).await;
        assert!(
            stored_fix(&admin, &group, &others[0], 48.25),
            "in_front {in_front}, {next:?}: the fix the replay failed at was lost"
        );
        assert!(
            told(&admin, &group)
                .iter()
                .all(|note| !matches!(note, ChangeNote::UnreadLocation | ChangeNote::UnreadChange)),
            "a circle whose input was all handed on is still told it holds some"
        );
    }
}

// ── A change of the circle's relays ──────────────────────────────────────────

fn row_of(member: &CircleMember, group: &GroupId) -> Vec<String> {
    member
        .circle
        .get_circle(group)
        .expect("the circle store is read")
        .expect("the circle exists")
        .circle
        .relays
}

/// A circle of two whose admin asked to move it to a second relay, the first
/// one's answer outstanding.
async fn a_move_awaiting() -> (
    CircleMember,
    Vec<CircleMember>,
    GroupId,
    [Relay; 2],
    Arc<SendsLatch>,
) {
    let old = Relay::start(Answer::Accepted).await;
    let (fx, latch) = circle_on(2, &[&old]).await;
    let new = Relay::start(Answer::Accepted).await;
    old.answers(Answer::Silent);
    let moved = fx
        .admin()
        .circle
        .update_circle_relays_driven(&fx.group, std::slice::from_ref(&new.way))
        .await
        .expect("the change is asked for");
    assert_eq!(moved.status, EvolutionStatus::Unresolved, "premise");
    old.answers(Answer::Accepted);
    let _ = old.taken();
    let (admin, others, group) = split(fx);
    (admin, others, group, [old, new], latch)
}

/// A change of relays that a finish-only call confirms is applied, and the
/// circle's row follows. Nothing is then sealed for the circle away from the
/// foreground, where this device may not yet listen at its new relays: the
/// hold is said typed, is not acknowledged away by a shown notice, outlives
/// a restart, and is ended neither by a drive that may not send nor by one
/// whose permission ended as it waited. The app coming back ends it, and the
/// next location goes to the new relay alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_relays_already_applied_is_finished_and_the_circles_row_follows() {
    let (admin, _others, group, [old, new], latch) = a_move_awaiting().await;
    let before = epoch(&admin, &group);
    passes(&admin, MINUTE_MS);
    let _ = wakes(&admin, sends(May::NotPermitted)).await;
    assert!(
        epoch(&admin, &group) == before + 1
            && nothing_is_left(&admin, &group).await
            && row_of(&admin, &group) == [new.way.clone()],
        "an acknowledged change of relays was not finished, or the circle's row did not follow"
    );
    assert_eq!(old.taken().len(), 1, "premise: the commit was sent again");

    let waits =
        |member: &CircleMember| told(member, &group).contains(&ChangeNote::AwaitsForeground);
    assert_eq!(
        held_away(&admin, &group).await,
        Some(SendHeld::AwaitsForeground)
    );
    let notice = admin.circle.change_notice(&group);
    let _ = admin
        .circle
        .acknowledge_change_notice(&group, &notice)
        .await
        .expect("the notice is acknowledged");
    assert!(
        waits(&admin),
        "the hold was acknowledged away: it says what is, until the app is back"
    );
    let _ = wakes(&admin, sends(May::NotPermitted)).await;
    assert!(waits(&admin), "a wake ended the hold");

    // A drive whose permission ended as it waited for the session.
    let asked = permitted(&latch);
    let _ = lands_while_waiting(admin.host(), admin.circle.drive_background(asked), || {
        latch.end();
    })
    .await
    .expect("a hold");
    assert!(
        waits(&admin),
        "a drive ended while it waited ended the hold"
    );

    let admin = admin.reopen();
    assert_eq!(
        held_away(&admin, &group).await,
        Some(SendHeld::AwaitsForeground),
        "a restart ended the hold"
    );
    assert!(
        old.taken().is_empty() && new.taken().is_empty(),
        "something was sent for a circle held until the app is back"
    );

    comes_back(&admin, MINUTE_MS).await;
    assert!(!waits(&admin), "the app came back and the hold stands");
    assert_eq!(held_away(&admin, &group).await, None);
    assert!(
        new.taken().len() == 1 && old.taken().is_empty(),
        "the location did not go to the new relay alone"
    );
}

/// The app need not come back for it: a background drive the user permitted,
/// with room in its window, is a full drive and ends that hold, and the next
/// location goes to the new relay alone. One with no room does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_permitted_background_drive_with_room_ends_the_hold_of_a_moved_circle() {
    let (admin, _others, group, [old, new], latch) = a_move_awaiting().await;
    passes(&admin, MINUTE_MS);
    for may in MAY_NOT {
        let _ = wakes(&admin, sends(may)).await;
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::AwaitsForeground),
            "{may:?}: a drive that may begin no change ended the hold"
        );
    }
    assert!(
        old.taken().len() == 1 && new.taken().is_empty(),
        "premise: the commit was sent again, and no location was sent"
    );

    let resumed = wakes(&admin, permitted(&latch)).await;
    assert!(
        !resumed.errored && !resumed.cut_short,
        "premise: the permission stood throughout"
    );
    assert!(
        !told(&admin, &group).contains(&ChangeNote::AwaitsForeground),
        "a permitted background drive with room left the hold standing"
    );
    assert_eq!(held_away(&admin, &group).await, None);
    assert!(
        new.taken().len() == 1 && old.taken().is_empty(),
        "the location did not go to the new relay alone"
    );
}

/// The hold of a circle moved away from the foreground does not rest on its
/// mark: with the store refusing it, nothing is sealed there either, and
/// nothing is sent to either relay, until the app is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_relays_finished_while_its_circle_cannot_be_marked_holds_it_all_the_same() {
    let (admin, _others, group, [old, new], _) = a_move_awaiting().await;
    let before = epoch(&admin, &group);
    let store = helpers::removals::store(&admin);
    store
        .execute_batch(
            "CREATE TRIGGER mark_fault BEFORE INSERT ON commit_notes
             BEGIN SELECT RAISE(FAIL, 'fault'); END;
             CREATE TRIGGER mark_fault_update BEFORE UPDATE ON commit_notes
             BEGIN SELECT RAISE(FAIL, 'fault'); END;",
        )
        .expect("the fault is armed");
    passes(&admin, MINUTE_MS);
    let _ = wakes(&admin, sends(May::NotPermitted)).await;
    assert!(
        epoch(&admin, &group) == before + 1
            && !told(&admin, &group).contains(&ChangeNote::AwaitsForeground),
        "premise: applied, and the mark could not be written"
    );
    let _ = old.taken();
    for _ in 0..2 {
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::AwaitsForeground),
            "a location was sealed away from the foreground for a moved circle with no mark"
        );
        let _ = wakes(&admin, sends(May::NotPermitted)).await;
    }
    assert!(old.taken().is_empty() && new.taken().is_empty());

    store
        .execute_batch("DROP TRIGGER mark_fault; DROP TRIGGER mark_fault_update;")
        .expect("the fault is lifted");
    comes_back(&admin, MINUTE_MS).await;
    assert!(
        row_of(&admin, &group) == [new.way.clone()],
        "the circle's row did not follow"
    );
    assert_eq!(held_away(&admin, &group).await, None, "the app came back");
    assert!(new.taken().len() == 1 && old.taken().is_empty());
}

// ── What it never undoes, and never sends first ──────────────────────────────

/// A commit one relay may hold stays pending whatever the relays prove to a
/// call that only finishes, before ten minutes and after them: it is sent
/// again, byte for byte, and the one that takes it ends it applied.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_call_never_rolls_back_a_commit_a_relay_may_hold() {
    let (admin, _others, group, relays, _) =
        a_hand_over_awaiting(&[Answer::Silent, Answer::Refused]).await;
    let before = epoch(&admin, &group);
    let first = relays[0].taken();
    let _ = relays[1].taken();
    for relay in &relays {
        relay.answers(Answer::Refused);
    }
    let mut asked = 0;
    for by_ms in [MINUTE_MS, 11 * MINUTE_MS, HOUR_MS] {
        passes(&admin, by_ms);
        let _ = wakes(&admin, sends(May::NotPermitted)).await;
        let again = relays[0].taken();
        assert!(
            again.iter().all(|event| *event == first[0]),
            "other bytes were sent"
        );
        asked += again.len();
        assert!(
            staged(&admin, &group).await.is_some() && told(&admin, &group).is_empty(),
            "a finish-only call undid a commit a relay may hold"
        );
    }
    assert!(asked > 0, "premise: the relay refused it in such a call");

    relays[0].answers(Answer::Accepted);
    passes(&admin, 2 * HOUR_MS);
    let _ = wakes(&admin, sends(May::NotPermitted)).await;
    assert!(
        epoch(&admin, &group) == before + 1,
        "a commit a relay took after refusing it was not applied"
    );
}

/// A change no relay was ever sent is kept by a call that only finishes,
/// however long no relay could be reached: nothing is undone, no record ends
/// and no relay is asked, the one that would now refuse it included. A drive
/// in front an hour on asks it, and its refusal undoes the change.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_call_undoes_no_change_however_long_no_relay_was_reached() {
    for may in MAY_NOT {
        let (admin, _others, group, relays, _) = a_hand_over_awaiting(&[Answer::Unreachable]).await;
        let stored = standing(&admin, &group).await;
        relays[0].answers(Answer::Refused);
        for by_ms in [11 * MINUTE_MS, 25 * HOUR_MS] {
            passes(&admin, by_ms);
            let _ = wakes(&admin, sends(may)).await;
            assert!(
                standing(&admin, &group).await == stored && relays[0].taken().is_empty(),
                "{may:?}: a finish-only call undid a change, or sent one no relay was ever sent"
            );
        }
        comes_back(&admin, HOUR_MS).await;
        assert!(
            relays[0].taken().len() == 1 && nothing_is_left(&admin, &group).await,
            "{may:?}, control: the foreground asks, and the refusal undoes it"
        );
    }
}

/// A commit whose every attempt found its relay unreachable left the device
/// nowhere: its next transmission is a first one, and no finish-only call
/// makes it at any relay, nor marks an attempt. A drive in front an hour on
/// does.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_call_makes_no_first_transmission_to_any_relay() {
    for may in MAY_NOT {
        let (admin, _others, group, relays, _) =
            a_hand_over_awaiting(&[Answer::Unreachable, Answer::Unreachable]).await;
        let before = epoch(&admin, &group);
        for relay in &relays {
            relay.answers(Answer::Accepted);
        }
        passes(&admin, HOUR_MS);
        let stored = standing(&admin, &group).await;
        assert!(stored.0 && stored.1.len() == 1, "premise: it stands");
        let _ = wakes(&admin, sends(may)).await;
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::AwaitingRelays),
            "{may:?}"
        );
        assert!(
            relays.iter().all(|relay| relay.taken().is_empty())
                && standing(&admin, &group).await == stored,
            "{may:?}: a finish-only call made a commit's first transmission, or marked one"
        );

        comes_back(&admin, HOUR_MS).await;
        assert!(
            relays.iter().any(|relay| !relay.taken().is_empty())
                && epoch(&admin, &group) == before + 1,
            "{may:?}, control: the foreground sends it"
        );
    }
}

/// A commit one relay was sent may leave the device again, and goes the same
/// bytes to every relay that is due: to the one that may hold it, and to a
/// sibling no frame of it was ever sent to, whose word alone then confirms
/// it. A call whose own token has ended, permitted to send or not, sends
/// neither of them anything and marks nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_call_sends_a_commit_one_relay_had_to_every_relay_that_is_due() {
    for may in MAY_NOT {
        let (had, never) = (
            Relay::start(Answer::Accepted).await,
            Relay::start(Answer::Unreachable).await,
        );
        let (fx, latch) = circle_on(3, &[&had, &never]).await;
        // The sibling is waited on from here, so the change is not even
        // dialled there.
        let _ = seals(fx.admin(), &fx.group, DriveMode::FinishOnly, latch.epoch()).await;
        had.answers(Answer::Silent);
        let _ = had.taken();
        assert_eq!(hands_over(&fx).await, EvolutionStatus::Unresolved);
        let first = had.taken();
        let (admin, _others, group) = split(fx);
        let before = epoch(&admin, &group);
        assert!(
            first.len() == 1 && never.taken().is_empty(),
            "premise: one relay was sent the commit, its sibling nothing"
        );
        // An acknowledgement ends a pass for the relays it has not reached
        // yet, so neither gives one while both are due.
        never.answers(Answer::Silent);
        passes(&admin, MINUTE_MS);

        let stored = standing(&admin, &group).await;
        let token = latch.epoch();
        latch.end();
        for permitted in [true, false] {
            let resumed = wakes(
                &admin,
                BackgroundSends {
                    permitted,
                    window: None,
                    epoch: token,
                },
            )
            .await;
            assert!(resumed.cut_short, "premise: the call found itself ended");
            assert!(
                had.taken().is_empty()
                    && never.taken().is_empty()
                    && standing(&admin, &group).await == stored,
                "permitted {permitted}: a call whose token had ended sent a commit again"
            );
        }

        let asked = BackgroundSends {
            epoch: latch.epoch(),
            ..sends(may)
        };
        let _ = wakes(&admin, asked).await;
        assert!(
            had.taken() == first && never.taken() == first,
            "{may:?}: a relay that was due was not sent the same bytes, once"
        );

        never.answers(Answer::Accepted);
        passes(&admin, HOUR_MS);
        let _ = wakes(&admin, asked).await;
        assert!(
            never.taken() == first
                && epoch(&admin, &group) == before + 1
                && staged(&admin, &group).await.is_none(),
            "{may:?}: the sibling's acknowledgement did not confirm the commit"
        );
    }
}

/// A permitted call begins a first send only with room for one in its
/// window: short of it, a change never attempted stays so; a call with room
/// an hour on sends the change, and it is applied.
#[tokio::test(flavor = "multi_thread")]
async fn a_background_call_begins_a_first_send_only_with_room_for_it_in_its_window() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, latch) = circle_on(3, &[&relay]).await;
    let _ = relay.taken();
    relay.answers(Answer::Unreachable);
    // The relay is waited on from here, so the change is not even dialled.
    let _ = seals(fx.admin(), &fx.group, DriveMode::FinishOnly, latch.epoch()).await;
    assert_eq!(hands_over(&fx).await, EvolutionStatus::Unresolved);
    relay.answers(Answer::Accepted);
    let (admin, _others, group) = split(fx);
    let before = epoch(&admin, &group);
    let stored = standing(&admin, &group).await;
    passes(&admin, MINUTE_MS);

    let within = |window| BackgroundSends {
        window: Some(window),
        ..permitted(&latch)
    };
    let _ = wakes(
        &admin,
        within(FIRST_SEND_ROOM.saturating_sub(Duration::from_secs(1))),
    )
    .await;
    assert!(
        relay.taken().is_empty() && standing(&admin, &group).await == stored,
        "a first send was begun with no room for it"
    );
    passes(&admin, HOUR_MS);
    let _ = wakes(&admin, within(2 * FIRST_SEND_ROOM)).await;
    assert!(
        relay.taken().len() == 1 && epoch(&admin, &group) == before + 1,
        "a permitted call with room did not send the change"
    );
}

// ── Nothing is begun once the permission to send has ended ───────────────────

/// A call reads its permission and then waits for the session, which another
/// plane can be holding. Ended in that wait, it makes none of the acts it was
/// permitted: no first send, no re-send, no confirm, no undo. The record is
/// exactly as it was stored, and the app coming back does what was left.
#[tokio::test(flavor = "multi_thread")]
async fn an_act_decided_before_the_foreground_ended_is_not_made_once_the_engine_is_had() {
    for (first, then) in [
        (Answer::Unreachable, Answer::Accepted),
        (Answer::Unreachable, Answer::Refused),
        (Answer::Silent, Answer::Accepted),
    ] {
        let (admin, _others, group, relays, latch) = a_hand_over_awaiting(&[first]).await;
        let before = epoch(&admin, &group);
        relays[0].answers(then);
        let _ = relays[0].taken();
        // Past every bound a refusal could undo it at.
        passes(&admin, HOUR_MS);
        let stored = standing(&admin, &group).await;
        assert!(stored.0, "premise: it stands");

        let asked = permitted(&latch);
        let resumed =
            lands_while_waiting(admin.host(), admin.circle.drive_background(asked), || {
                latch.end();
            })
            .await
            .expect("a hold");
        assert!(resumed.cut_short, "premise: the call found itself ended");
        assert!(
            relays[0].taken().is_empty() && standing(&admin, &group).await == stored,
            "{first:?}, {then:?}: a call ended as it waited acted on a commit"
        );

        comes_back(&admin, SECOND_MS).await;
        assert!(
            relays[0].taken().len() == 1 && nothing_is_left(&admin, &group).await,
            "{first:?}, {then:?}, control: the foreground did not finish it"
        );
        assert_eq!(
            epoch(&admin, &group),
            before + u64::from(then == Answer::Accepted)
        );
    }
}

/// The permission ends while one circle's relay holds its event: the other
/// circle's commit is then begun by nobody in that call, its record untouched
/// and no attempt marked, and the next permitted call sends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_send_is_begun_only_if_the_permission_still_stands_where_its_attempt_is_marked() {
    for first in [Answer::Unreachable, Answer::Silent] {
        let (one, two) = (
            Relay::start(Answer::Accepted).await,
            Relay::start(Answer::Accepted).await,
        );
        let (fx, latch) = circle_on(2, &[&one]).await;
        let (admin, other) = (fx.admin(), &fx.members[1]);
        let beside = found_circle(admin, &[other], &[&two.way]).await;
        let circles = [(&one, &fx.group), (&two, &beside)];
        for (relay, group) in circles {
            relay.answers(first);
            let made = admin
                .circle
                .admin_handoff_driven(group, &other.keys.public_key())
                .await
                .expect("the change is asked for");
            assert_eq!(made.status, EvolutionStatus::Unresolved, "premise");
            let ending = Arc::clone(&latch);
            relay.answers_after(Answer::Accepted, move || ending.end());
            let _ = relay.taken();
        }
        passes(admin, HOUR_MS);
        let stored = [
            standing(admin, circles[0].1).await,
            standing(admin, circles[1].1).await,
        ];

        let resumed = wakes(admin, permitted(&latch)).await;
        assert!(
            resumed.cut_short,
            "premise: it ended while a relay held one"
        );
        let sent = [one.taken().len(), two.taken().len()];
        assert_eq!(
            sent[0] + sent[1],
            1,
            "{first:?}: a send was begun once the permission had ended"
        );
        let left = usize::from(sent[0] == 1);
        assert!(
            standing(admin, circles[left].1).await == stored[left],
            "{first:?}: an attempt was marked once the permission had ended"
        );

        // The relay lets nothing end this time.
        circles[left].0.answers(Answer::Accepted);
        passes(admin, MINUTE_MS);
        let _ = wakes(admin, permitted(&latch)).await;
        assert!(
            circles[left].0.taken().len() == 1 && nothing_is_left(admin, circles[left].1).await,
            "{first:?}: what was left was not sent by the next permitted call"
        );
    }
}

// ── Welcomes ─────────────────────────────────────────────────────────────────

/// Someone who can be invited, and the relay its Welcomes go to.
struct Invitee {
    member: CircleMember,
    inbox: ScriptedRelay,
}

impl Invitee {
    async fn new() -> Self {
        let invitee = Self {
            member: CircleMember::new(),
            inbox: ScriptedRelay::start(),
        };
        let list = EventBuilder::new(Kind::InboxRelays, "")
            .tag(Tag::custom("relay", [invitee.inbox.url().to_owned()]))
            .finalize(&invitee.member.keys)
            .expect("the list is signed");
        RelayManager::new()
            .publish_event(&list, &[DISCOVERY.url().to_owned()])
            .await
            .expect("the discovery plane takes it");
        invitee
    }

    /// `admin`'s invitation of it, as it stands when the call returns.
    async fn is_invited_by(&self, admin: &CircleMember, group: &GroupId) -> EvolutionStatus {
        let inboxes = vec![self.inbox.url().to_owned()];
        let invited = MemberKeyPackage {
            key_package_event: create_key_package_event(
                self.member.host(),
                &self.member.keys,
                &inboxes,
            )
            .await,
            inbox_relays: inboxes,
            nip65_relays: Vec::new(),
            nip65_write_relays: Vec::new(),
        };
        admin
            .circle
            .add_members_driven(group, &[invited])
            .await
            .expect("the invite is asked for")
            .status
    }

    fn wraps(&self) -> usize {
        self.inbox.offers()
    }

    /// It joins by the one Welcome it was sent, and reads what `admin` seals.
    async fn joins_and_reads(&self, admin: &CircleMember, group: &GroupId) {
        let [welcome] = <[Event; 1]>::try_from(self.inbox.published()).expect("one Welcome");
        joins(&self.member, &welcome).await;
        let sealed = sealed_by(admin, group, 12.5).await;
        assert!(
            reads(&self.member, &sealed).await,
            "the invitee cannot read the circle it joined"
        );
    }
}

/// A circle of two whose admin has invited a third, the circle's relay still
/// silent about the commit but ready to take it.
async fn an_invite_awaiting() -> (CircleMember, GroupId, Relay, Arc<SendsLatch>, Invitee) {
    let relay = Relay::start(Answer::Silent).await;
    let (fx, latch) = circle_on(2, &[&relay]).await;
    let invitee = Invitee::new().await;
    assert_eq!(
        invitee.is_invited_by(fx.admin(), &fx.group).await,
        EvolutionStatus::Unresolved,
        "premise"
    );
    relay.answers(Answer::Accepted);
    let _ = relay.taken();
    let (admin, _, group) = split(fx);
    (admin, group, relay, latch, invitee)
}

/// An invite a finish-only call confirms is applied on the relay's word, and
/// its Welcome waits for the app to come back: no finish-only call hands it
/// over, a restart loses nothing, and then it goes out once.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_a_finish_only_call_confirms_keeps_its_welcome_for_a_full_drive() {
    for may in MAY_NOT {
        let (admin, group, relay, _, invitee) = an_invite_awaiting().await;
        let before = epoch(&admin, &group);
        passes(&admin, MINUTE_MS);
        let _ = wakes(&admin, sends(may)).await;
        assert!(
            relay.taken().len() == 1
                && epoch(&admin, &group) == before + 1
                && roster(&admin, &group).contains(&invitee.member.pubkey_hex()),
            "{may:?}: an acknowledged invite was not applied"
        );
        passes(&admin, MINUTE_MS);
        let _ = wakes(&admin, sends(may)).await;
        let admin = admin.reopen();
        let _ = wakes(&admin, sends(may)).await;
        assert_eq!(
            invitee.wraps(),
            0,
            "{may:?}: a finish-only call sent a Welcome"
        );

        comes_back(&admin, MINUTE_MS).await;
        assert_eq!(invitee.wraps(), 1, "{may:?}: the Welcome was not delivered");
        invitee.joins_and_reads(&admin, &group).await;
    }
}

/// A Welcome is not handed over by a call whose permission ended, wherever it
/// did: while the call waited for the session, or while the circle's relay
/// was taking the invite's commit. It keeps its route, so the next permitted
/// call delivers it.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_is_not_handed_over_once_the_engine_is_had_after_the_foreground_ended() {
    // Ended while the circle's relay holds the commit.
    let (admin, group, relay, latch, invitee) = an_invite_awaiting().await;
    let before = epoch(&admin, &group);
    let ending = Arc::clone(&latch);
    relay.answers_after(Answer::Accepted, move || ending.end());
    passes(&admin, MINUTE_MS);
    let asked = permitted(&latch);
    let _ = wakes(&admin, asked).await;
    assert!(
        latch.epoch() != asked.epoch && epoch(&admin, &group) == before + 1,
        "premise: the permission ended and the commit was applied"
    );
    assert_eq!(
        invitee.wraps(),
        0,
        "a Welcome was sent once the permission had ended"
    );

    // Ended while the call waits for the session.
    passes(&admin, MINUTE_MS);
    let asked = permitted(&latch);
    let _ = lands_while_waiting(admin.host(), admin.circle.drive_background(asked), || {
        latch.end();
    })
    .await
    .expect("a hold");
    assert_eq!(
        invitee.wraps(),
        0,
        "a Welcome was sent by a call ended as it waited"
    );

    passes(&admin, MINUTE_MS);
    let _ = wakes(&admin, permitted(&latch)).await;
    assert_eq!(
        invitee.wraps(),
        1,
        "the Welcome's route was spent with nothing sent"
    );
    invitee.joins_and_reads(&admin, &group).await;
}

/// A proposal no relay was ever sent waits as a commit does: a finish-only
/// call does not send it and leaves it to the app coming back.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_call_makes_no_proposals_first_transmission() {
    for may in MAY_NOT {
        // The member's leave, which its relay could not be reached for.
        let relay = Relay::start(Answer::Accepted).await;
        let (fx, _) = circle_on(2, &[&relay]).await;
        let leaver = &fx.members[1];
        relay.answers(Answer::Unreachable);
        let now_ms = Timestamp::now().as_secs() * SECOND_MS;
        let _ = leaver
            .circle
            .leave_circle_driven(&fx.group, now_ms)
            .await
            .expect("the leave is asked for");
        relay.answers(Answer::Accepted);
        let _ = relay.taken();
        passes(leaver, MINUTE_MS);
        let stored = standing(leaver, &fx.group).await;
        assert!(
            !stored.0 && stored.1.len() == 1,
            "premise: a proposal stands, and no commit"
        );
        let _ = wakes(leaver, sends(may)).await;
        assert!(
            relay.taken().is_empty() && standing(leaver, &fx.group).await == stored,
            "{may:?}: a finish-only call made a proposal's first transmission, or marked one"
        );
        comes_back(leaver, SECOND_MS).await;
        assert_eq!(
            relay.changes().len(),
            1,
            "{may:?}, control: the foreground sends it"
        );
    }
}

// ── What is asked of such a hold ─────────────────────────────────────────────

/// Circle rows that say nothing: a change is refused before one is read.
struct NoRows;

impl CircleRows for NoRows {
    fn persist(&self, _: &mut Receive<'_>, _: &[GroupEvent]) -> Vec<LocationMessageResult> {
        Vec::new()
    }

    fn leave_asked_at(&self, _: &GroupId) -> Result<Option<u64>, RowsUnread> {
        Ok(None)
    }

    fn mark_leave(&self, _: &GroupId, _: u64, _: Option<[u8; 32]>) -> Result<(), RowsUnread> {
        Ok(())
    }

    fn end_leave(&self, _: &GroupId) -> Result<(), RowsUnread> {
        Ok(())
    }

    fn routing_claims(&self) -> Result<Vec<RoutingClaim>, RowsUnread> {
        Ok(Vec::new())
    }
}

/// Every change asked of a hold that may not begin one is refused, typed,
/// with nothing staged, queued or sent: not permitted, no room, or ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_asked_of_a_finish_only_call_is_refused_typed_and_nothing_is_staged() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, latch) = circle_on(3, &[&relay]).await;
    // Another admin, so that stepping down is a change the admin could make.
    assert_eq!(hands_over(&fx).await, EvolutionStatus::Confirmed, "premise");
    let _ = relay.taken();
    let (admin, group) = (fx.admin(), &fx.group);
    let ended = permitted(&latch);
    latch.end();
    let publishing = Publishing {
        host: admin.host(),
        state: admin.circle.receive_state(),
        circles: &NoRows,
    };
    let other = fx.members[1].keys.public_key().to_bytes();
    let row = newest_commit_row(admin, group);
    for sends in [sends(May::NotPermitted), sends(May::NoRoom), ended] {
        let mut hold = admin.host().drive_background(sends).await.expect("a hold");
        let refused = [
            publishing
                .remove_members(&mut hold, group, vec![MemberId::new(other.to_vec())])
                .await
                .err(),
            publishing
                .update_relays(&mut hold, group, vec![relay.way.clone()])
                .await
                .err(),
            publishing
                .admin_handoff(&mut hold, group, other)
                .await
                .err(),
            publishing.self_demote(&mut hold, group).await.err(),
            publishing
                .add_members(&mut hold, group, Vec::new())
                .await
                .err(),
            publishing.leave(&mut hold, group, 0).await.err(),
        ];
        drop(hold);
        for (asked, answer) in refused.iter().enumerate() {
            assert!(
                matches!(answer, Some(CircleError::ForegroundOnly)),
                "change {asked} asked of a finish-only call was not refused as foreground-only"
            );
        }
    }
    assert!(
        newest_commit_row(admin, group) == row
            && nothing_is_left(admin, group).await
            && relay.taken().is_empty(),
        "a refused change had something staged or sent"
    );
    comes_back(admin, MINUTE_MS).await;
    assert!(
        relay.taken().is_empty() && roster(admin, group).len() == 3,
        "a refused change was queued, and made later"
    );
}

// ── A member's departure ─────────────────────────────────────────────────────

/// A circle of three whose second member asked to leave, and whose admin took
/// that in away from the foreground until its eviction came due.
async fn a_departure_due() -> (
    CircleMember,
    Vec<CircleMember>,
    GroupId,
    Relay,
    Arc<SendsLatch>,
    Event,
) {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, latch) = circle_on(3, &[&relay]).await;
    let leave = leave_of(&fx, 1).await;
    make_a_departure_due(fx.admin(), &fx.group, &leave).await;
    let _ = relay.taken();
    let (admin, others, group) = split(fx);
    (admin, others, group, relay, latch, leave)
}

/// Nothing was made of the departure of `leaver`: no commit is left staged or
/// recorded, no relay was sent one, and it is still in the circle.
async fn nothing_was_made_of_it(
    admin: &CircleMember,
    group: &GroupId,
    relay: &Relay,
    leaver: &CircleMember,
) -> bool {
    nothing_is_left(admin, group).await
        && relay.changes().is_empty()
        && roster(admin, group).contains(&leaver.pubkey_hex())
}

/// The app comes back, and makes the eviction that was left due: the commit,
/// the one thing it sends.
async fn comes_back_and_evicts(
    admin: &CircleMember,
    group: &GroupId,
    relay: &Relay,
    leaver: &CircleMember,
) -> Event {
    admin
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(group));
    comes_back(admin, MINUTE_MS).await;
    let mut sent = relay.taken();
    assert!(
        sent.len() == 1 && !roster(admin, group).contains(&leaver.pubkey_hex()),
        "control: the foreground did not make the eviction that was left due"
    );
    sent.remove(0)
}

/// How long MDK waits for a better branch before it applies a commit
/// (`cgka-engine/src/canonicalization.rs`, `settlement_quiescence_ms`).
const QUIESCENCE_MS: u64 = 1_000;

/// [`a_departure_due`], then the eviction, made by the third member's app
/// and applied by this device in the background while MDK still announced
/// one of its own, which falls due once the time returned has passed
/// ([`falls_due_all_the_same`]).
async fn a_departure_another_member_committed(
) -> (CircleMember, Vec<CircleMember>, GroupId, Relay, Duration) {
    // MDK draws an eviction's wait, 250 to 2000 ms, from the circle's own
    // random ids, and drops it with the commit where it ended first: only a
    // circle whose wait outlasts the commit's can show it left standing.
    let mut drawn = None;
    for _ in 0..64 {
        let due = a_departure_due().await;
        assert_eq!(
            held_away(&due.0, &due.2).await,
            Some(SendHeld::DepartureDue),
            "premise: with the departure uncommitted, a background send is held"
        );
        if let Some(wait) = eviction_due_in(&due.0, &due.2).await {
            if wait > QUIESCENCE_MS {
                drawn = Some((due, wait));
                break;
            }
        }
    }
    let ((admin, others, group, relay, _, leave), wait) =
        drawn.expect("premise: an eviction's wait outlasts the commit's in some circle");
    let (leaver, committer) = (&others[0], &others[1]);
    let before = epoch(&admin, &group);

    make_a_departure_due(committer, &group, &leave).await;
    let eviction = comes_back_and_evicts(committer, &group, &relay, leaver).await;
    let _ = admin
        .circle
        .ingest_for_test(&eviction)
        .await
        .expect("the eviction is taken in");
    admin
        .clocks
        .step_the_window(Duration::from_millis(QUIESCENCE_MS));
    admin
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&group));
    assert!(!wakes(&admin, sends(May::NotPermitted)).await.errored);
    assert!(
        epoch(&admin, &group) == before + 1
            && !roster(&admin, &group).contains(&leaver.pubkey_hex()),
        "premise: the eviction was applied in the background"
    );
    let left = Duration::from_millis(wait - QUIESCENCE_MS);
    (admin, others, group, relay, left)
}

/// `left` passes, and whether MDK then announces as due the eviction of
/// `leaver`, whom another member's commit has already put out of the circle.
async fn falls_due_all_the_same(
    admin: &CircleMember,
    group: &GroupId,
    leaver: &CircleMember,
    left: Duration,
) -> bool {
    admin.clocks.step_the_window(left);
    !roster(admin, group).contains(&leaver.pubkey_hex())
        && eviction_due_in(admin, group).await == Some(0)
}

/// Whether `admin`'s next background send is made, at an epoch `committer`
/// reads and `leaver` does not.
async fn sends_past(
    admin: &CircleMember,
    group: &GroupId,
    committer: &CircleMember,
    leaver: &CircleMember,
) -> bool {
    let LocationSeal::Sealed {
        event: Some(event), ..
    } = seals(admin, group, DriveMode::FinishOnly, 0).await
    else {
        return false;
    };
    reads(committer, &event).await && !reads(leaver, &event).await
}

/// A departure another member has already committed holds no send: a member
/// whose app is open made the eviction, this device applied that commit in
/// the background, and its next send there is sealed at the new epoch, which
/// the member who left does not read. MDK's own word that an eviction is due
/// stands until that send and is gone after it, with nothing staged or sent
/// for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_departure_another_member_has_committed_holds_no_background_send() {
    let (admin, others, group, relay, left) = a_departure_another_member_committed().await;
    let row = newest_commit_row(&admin, &group);
    assert!(
        falls_due_all_the_same(&admin, &group, &others[0], left).await,
        "premise: the departure is committed, and MDK still announces its eviction as due"
    );
    assert!(
        sends_past(&admin, &group, &others[1], &others[0]).await,
        "a departure another member had committed held this device's background send"
    );
    assert!(
        eviction_due_in(&admin, &group).await.is_none()
            && newest_commit_row(&admin, &group) == row
            && nothing_is_left(&admin, &group).await
            && relay.changes().is_empty(),
        "sending after another member's eviction staged or sent something"
    );
}

/// Nor does one hold anything with this device's own proposal standing
/// unacknowledged: its user asked to leave too, and no relay could be
/// reached. Its sends are then held by that leave and by nothing else, from
/// before the other member's commit to after it, and neither departure has
/// anything staged or sent from the background.
#[tokio::test(flavor = "multi_thread")]
async fn a_departure_is_owed_no_more_once_this_devices_own_proposal_stands() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, _) = circle_on(4, &[&relay]).await;
    let (admin, device, leaver) = (fx.admin(), &fx.members[1], &fx.members[2]);
    let leave = leave_of(&fx, 2).await;
    let _ = device
        .circle
        .ingest_for_test(&leave)
        .await
        .expect("the leave is taken in");
    assert!(
        eviction_due_in(device, &fx.group).await.is_some(),
        "premise: this device owes the eviction"
    );
    relay.answers(Answer::Unreachable);
    let now_ms = Timestamp::now().as_secs() * SECOND_MS;
    let _ = device
        .circle
        .leave_circle_driven(&fx.group, now_ms)
        .await
        .expect("the leave is asked for");
    relay.answers(Answer::Accepted);
    let own = standing(device, &fx.group).await;
    assert!(
        !own.0 && own.1.len() == 1,
        "premise: its own proposal stands alone, unacknowledged"
    );
    assert_eq!(eviction_due_in(device, &fx.group).await, None);
    assert_eq!(held_away(device, &fx.group).await, Some(SendHeld::Leaving));

    make_a_departure_due(admin, &fx.group, &leave).await;
    let eviction = comes_back_and_evicts(admin, &fx.group, &relay, leaver).await;
    let before = epoch(device, &fx.group);
    let _ = takes_in(device, &fx.group, &[eviction]).await;
    assert!(
        epoch(device, &fx.group) == before + 1,
        "premise: the eviction was applied in the background"
    );
    assert_eq!(eviction_due_in(device, &fx.group).await, None);
    assert_eq!(held_away(device, &fx.group).await, Some(SendHeld::Leaving));
    assert!(
        standing(device, &fx.group).await == own && relay.taken().is_empty(),
        "something was made or sent of a departure from the background"
    );
    comes_back(device, HOUR_MS).await;
    assert!(
        !relay.changes().is_empty(),
        "control: the app is back and its leave goes out"
    );
}

/// A busy circle's locations hold no background send behind a departure
/// another member has committed, however many arrive.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_circles_locations_hold_no_background_send_behind_a_committed_departure() {
    const MANY: u32 = 40;
    let (admin, others, group, _, left) = a_departure_another_member_committed().await;
    for index in 0..MANY {
        let fix = sealed_by(&others[1], &group, latitude_of(index)).await;
        let handed = admin
            .circle
            .ingest_for_test(&fix)
            .await
            .expect("the fix is taken in");
        assert!(
            has_fix(&handed, &others[1], latitude_of(index)),
            "premise: it is delivered"
        );
    }
    assert!(
        falls_due_all_the_same(&admin, &group, &others[0], left).await,
        "premise: MDK still announces the committed departure's eviction as due"
    );
    assert!(
        sends_past(&admin, &group, &others[1], &others[0]).await,
        "a busy circle's locations held a background send"
    );
}

/// Nor does an outsider's flood on the circle's routing tag, which no epoch
/// key opens.
#[tokio::test(flavor = "multi_thread")]
async fn an_outsiders_flood_on_the_routing_tag_holds_no_background_send() {
    const MANY: u32 = 40;
    let (admin, others, group, _, left) = a_departure_another_member_committed().await;
    let like = sealed_by(&others[1], &group, 40.25).await;
    for index in 0..MANY {
        let junk = unopenable(&like, index);
        assert!(!reads(&admin, &junk).await, "premise: nothing opens it");
    }
    assert!(
        falls_due_all_the_same(&admin, &group, &others[0], left).await,
        "premise: MDK still announces the committed departure's eviction as due"
    );
    assert!(
        sends_past(&admin, &group, &others[1], &others[0]).await,
        "an outsider's junk on the routing tag held a background send"
    );
}

/// A departure that still stands holds a background send after a restart:
/// nothing is sealed for the member who asked to leave, and nothing is left
/// staged, sent, or kept to be sent when the app is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_departure_that_stands_holds_a_background_send_after_a_restart() {
    let (admin, others, group, relay, _, _) = a_departure_due().await;
    let admin = admin.reopen();
    for _ in 0..3 {
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::DepartureDue)
        );
        passes(&admin, MINUTE_MS);
    }
    assert!(
        relay.taken().is_empty(),
        "something was sent while the departure stands"
    );
    assert!(nothing_was_made_of_it(&admin, &group, &relay, &others[0]).await);
    let _ = comes_back_and_evicts(&admin, &group, &relay, &others[0]).await;
}

/// A finish-only poll applies what it ingests and makes nothing of an
/// eviction that is due: every location is handed on with no commit staged,
/// and the next member's leave is taken in with none left staged, recorded
/// or sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_poll_applies_what_it_ingests_and_leaves_no_eviction_staged() {
    for may in MAY_NOT {
        let (admin, others, group, relay, _, _) = a_departure_due().await;
        let row = newest_commit_row(&admin, &group);
        for index in 0..6 {
            admin.clocks.pass_the_window();
            let fix = sealed_by(&others[1], &group, latitude_of(index)).await;
            let polled = admin
                .circle
                .ingest_polled(sends(may), &verified(fix))
                .await
                .expect("the poll runs");
            assert!(
                has_fix(&polled.replayed, &others[1], latitude_of(index)),
                "{may:?}: a poll did not hand on what it took in"
            );
        }
        assert!(
            newest_commit_row(&admin, &group) == row,
            "{may:?}: polling a location staged a commit"
        );
        let next = others[1]
            .circle
            .propose_leave(&group)
            .await
            .expect("the next member proposes its leave")
            .expect("a first leave proposes");
        let _ = admin
            .circle
            .ingest_polled(sends(may), &verified(next))
            .await
            .expect("the poll runs");
        assert!(
            eviction_due_in(&admin, &group).await.is_some()
                && nothing_was_made_of_it(&admin, &group, &relay, &others[0]).await,
            "{may:?}: a finish-only poll made the eviction, or dropped it"
        );
        let _ = comes_back_and_evicts(&admin, &group, &relay, &others[0]).await;
        assert_eq!(
            roster(&admin, &group).len(),
            1,
            "{may:?}: the polled leave was lost"
        );
    }
}

/// A finish-only send is not made while an eviction is due: the answer says
/// what holds the circle, and nothing is left staged, sent or queued. A full
/// send makes the eviction first, and what is then sealed the member who left
/// cannot read.
#[tokio::test(flavor = "multi_thread")]
async fn a_finish_only_send_is_not_made_while_an_eviction_is_due_and_leaves_nothing_staged() {
    let (admin, others, group, relay, latch, _) = a_departure_due().await;
    for _ in 0..3 {
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::DepartureDue)
        );
        passes(&admin, MINUTE_MS);
    }
    assert!(
        relay.taken().is_empty(),
        "something was sent while an eviction is due"
    );
    assert!(
        nothing_was_made_of_it(&admin, &group, &relay, &others[0]).await,
        "a finish-only send left the eviction staged, or sent something"
    );

    let mut sealed = None;
    for _ in 0..3 {
        if let LocationSeal::Sealed { event, .. } =
            seals(&admin, &group, DriveMode::Full, latch.epoch()).await
        {
            sealed = event;
            break;
        }
        passes(&admin, MINUTE_MS);
    }
    let sealed = sealed.expect("the full send is made once the eviction is");
    assert!(
        !roster(&admin, &group).contains(&others[0].pubkey_hex()),
        "a full send was made with the eviction still due"
    );
    let sent = relay.taken();
    assert!(
        sent.len() == 2 && is_a_change(&sent[0]) && sent[1] == *sealed,
        "the eviction did not leave before the location, or a held one was kept and sent"
    );
    assert!(
        !reads(&others[0], &sealed).await,
        "the member who left reads a location sealed after its eviction"
    );
}

// ── An eviction left due, and a permission that ended ────────────────────────

/// A drive that could make an eviction makes none once its permission ended
/// as it waited for the session, and the app coming back makes it.
#[tokio::test(flavor = "multi_thread")]
async fn an_eviction_left_due_is_not_staged_by_a_drive_whose_foreground_ended_as_it_waited() {
    let (admin, others, group, relay, latch, _) = a_departure_due().await;
    admin
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&group));
    let row = newest_commit_row(&admin, &group);
    let asked = permitted(&latch);
    let resumed = lands_while_waiting(admin.host(), admin.circle.drive_background(asked), || {
        latch.end();
    })
    .await
    .expect("a hold");
    assert!(resumed.cut_short, "premise: the call found itself ended");
    assert!(
        newest_commit_row(&admin, &group) == row
            && nothing_was_made_of_it(&admin, &group, &relay, &others[0]).await,
        "a drive ended as it waited made the eviction"
    );
    let _ = comes_back_and_evicts(&admin, &group, &relay, &others[0]).await;
}

/// The same for the advance a polled event asks for, here the next member's
/// leave: the event is taken in either way, and the eviction that was due is
/// made only while the permission stands, and left neither staged nor sent
/// once it ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_folds_advance_leaves_nothing_staged_once_the_foreground_that_asked_for_it_has_ended() {
    for ends in [false, true] {
        let relay = Relay::start(Answer::Accepted).await;
        let (fx, latch) = circle_on(4, &[&relay]).await;
        let leave = leave_of(&fx, 1).await;
        let next = verified(leave_of(&fx, 2).await);
        let (admin, group) = (fx.admin(), &fx.group);
        make_a_departure_due(admin, group, &leave).await;
        let _ = relay.taken();
        let asked = permitted(&latch);
        let polled = lands_while_waiting(
            admin.host(),
            admin.circle.ingest_polled(asked, &next),
            || {
                if ends {
                    latch.end();
                }
            },
        )
        .await
        .expect("the poll runs");
        assert!(!polled.errored, "the poll's advance was refused");
        if ends {
            assert!(
                nothing_was_made_of_it(admin, group, &relay, &fx.members[1]).await,
                "a polled event's advance made an eviction once its permission had ended"
            );
            let _ = comes_back_and_evicts(admin, group, &relay, &fx.members[1]).await;
        } else {
            assert!(
                relay.changes().len() == 1
                    && !roster(admin, group).contains(&fx.members[1].pubkey_hex()),
                "control: a permitted poll's advance makes the eviction"
            );
        }
        assert!(
            !roster(admin, group).contains(&fx.members[2].pubkey_hex()),
            "the polled leave was lost"
        );
    }
}

/// The same for a send: ended as it waited, it seals nothing and says it was
/// stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_records_no_eviction_once_the_foreground_that_asked_for_it_has_ended() {
    for ends in [false, true] {
        let (admin, others, group, relay, latch, _) = a_departure_due().await;
        let asked = latch.epoch();
        let sent = lands_while_waiting(
            admin.host(),
            seals(&admin, &group, DriveMode::Full, asked),
            || {
                if ends {
                    latch.end();
                }
            },
        )
        .await;
        if ends {
            assert!(
                matches!(sent, LocationSeal::Stopped),
                "a send ended as it waited was not answered as stopped"
            );
            assert!(
                nothing_was_made_of_it(&admin, &group, &relay, &others[0]).await,
                "a send ended as it waited made the eviction"
            );
            let _ = comes_back_and_evicts(&admin, &group, &relay, &others[0]).await;
        } else {
            assert!(
                relay.changes().len() == 1
                    && !roster(&admin, &group).contains(&others[0].pubkey_hex()),
                "control: a permitted send makes the eviction"
            );
        }
    }
}

/// The permission can also end with the session already had: two circles owe
/// an eviction, and it ends while a relay holds the first one's. Nothing of
/// the second leaves, and the next permitted call makes it.
#[tokio::test(flavor = "multi_thread")]
async fn an_eviction_left_due_is_not_sent_once_the_foreground_ended_during_another() {
    let (one, two) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let (fx, latch) = circle_on(3, &[&one]).await;
    let (admin, leaver) = (fx.admin(), &fx.members[1]);
    let beside = found_circle(admin, &[leaver, &fx.members[2]], &[&two.way]).await;
    let circles = [(&one, &fx.group), (&two, &beside)];
    for (relay, group) in circles {
        let leave = leaver
            .circle
            .propose_leave(group)
            .await
            .expect("the member proposes its leave")
            .expect("a first leave proposes");
        make_a_departure_due(admin, group, &leave).await;
        let ending = Arc::clone(&latch);
        relay.answers_after(Answer::Accepted, move || ending.end());
        let _ = relay.taken();
    }
    let owed = [fx.group.clone(), beside.clone()];
    admin.circle.receive_state().owe_advance(&owed);
    let _ = wakes(admin, permitted(&latch)).await;
    let sent = [one.taken().len(), two.taken().len()];
    assert_eq!(
        sent[0] + sent[1],
        1,
        "an eviction was sent once the permission had ended"
    );
    let (relay, group) = circles[usize::from(sent[0] == 1)];
    assert!(
        nothing_was_made_of_it(admin, group, relay, leaver).await,
        "the eviction of the other circle was made once the permission had ended"
    );

    relay.answers(Answer::Accepted);
    admin.circle.receive_state().owe_advance(&owed);
    passes(admin, MINUTE_MS);
    let _ = wakes(admin, permitted(&latch)).await;
    assert!(
        relay.taken().len() == 1 && !roster(admin, group).contains(&leaver.pubkey_hex()),
        "control: the next permitted call makes it"
    );
}

/// A confirm made by a call that only finishes makes nothing new, whatever
/// its replay brings in: the next member's leave waited behind the eviction
/// this device had sent, and the confirm of that eviction leaves the next
/// one due. Nothing is recorded or sent for it until the app is back.
#[tokio::test(flavor = "multi_thread")]
async fn the_next_eviction_of_a_cascade_is_left_due_by_the_narrow_confirm_that_brings_it() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, _) = circle_on(4, &[&relay]).await;
    let leave = leave_of(&fx, 1).await;
    let (admin, others, group) = split(fx);
    let (first, second, witness) = (&others[0], &others[1], &others[2]);
    let before = epoch(&admin, &group);
    make_a_departure_due(&admin, &group, &leave).await;
    relay.answers(Answer::Silent);
    let _ = relay.taken();
    admin
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&group));
    comes_back(&admin, SECOND_MS).await;
    let sent = relay.taken();
    assert!(
        staged(&admin, &group).await.is_some() && sent.len() == 1,
        "premise: the first eviction is pending, sent once"
    );

    for member in [second, witness] {
        let _ = takes_in(member, &group, &[leave.clone(), sent[0].clone()]).await;
        assert!(
            epoch(member, &group) == before + 1,
            "premise: the rest of the circle applied it"
        );
    }
    let next = second
        .circle
        .propose_leave(&group)
        .await
        .expect("the next member proposes its leave")
        .expect("a first leave in this epoch proposes");
    assert!(
        parks(&admin, &next).await,
        "premise: kept unread behind this device's own eviction"
    );

    relay.answers(Answer::Accepted);
    passes(&admin, MINUTE_MS);
    let _ = wakes(&admin, sends(May::NotPermitted)).await;
    assert!(
        relay.taken().len() == 1
            && epoch(&admin, &group) == before + 1
            && !roster(&admin, &group).contains(&first.pubkey_hex()),
        "premise: the first eviction was confirmed by the call that only finishes"
    );

    for index in 0..4 {
        passes(&admin, MINUTE_MS);
        admin.clocks.pass_the_window();
        let fix = sealed_by(witness, &group, latitude_of(index)).await;
        let _ = takes_in(&admin, &group, &[fix]).await;
        assert_eq!(
            held_away(&admin, &group).await,
            Some(SendHeld::DepartureDue)
        );
    }
    assert!(
        nothing_was_made_of_it(&admin, &group, &relay, second).await,
        "a call that only finishes made the next eviction of a cascade"
    );
    let _ = comes_back_and_evicts(&admin, &group, &relay, second).await;
}

/// A commit the engine stages in a hold that may not send it is undone in
/// that hold: no relay is asked, no record is kept, and the circle still
/// reads and is still held for the departure, hold after hold.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_found_staged_by_a_finish_only_hold_is_undone_unsent() {
    for may in MAY_NOT {
        let (admin, others, group, relay, _, _) = a_departure_due().await;
        for index in 0..3 {
            admin
                .circle
                .receive_state()
                .owe_advance(std::slice::from_ref(&group));
            let row = newest_commit_row(&admin, &group);
            let _ = wakes(&admin, sends(may)).await;
            assert!(
                newest_commit_row(&admin, &group) != row,
                "{may:?}, premise: the hold staged the eviction"
            );
            assert!(
                nothing_was_made_of_it(&admin, &group, &relay, &others[0]).await,
                "{may:?}: a finish-only hold kept or sent the eviction"
            );
            assert_eq!(
                held_away(&admin, &group).await,
                Some(SendHeld::DepartureDue),
                "{may:?}"
            );
            let fix = sealed_by(&others[1], &group, latitude_of(index)).await;
            assert!(
                reads(&admin, &fix).await,
                "{may:?}: the circle stopped reading"
            );
            passes(&admin, MINUTE_MS);
        }
        let _ = relay.taken();
        let _ = comes_back_and_evicts(&admin, &group, &relay, &others[0]).await;
    }
}

/// A leave is not proposed again by a finish-only call. A commit that did
/// not carry it moves the circle on, and the leaver's own proposal is owed
/// afresh at the new epoch: a call that only finishes applies the commit and
/// sends none, and the app coming back sends it, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_leave_is_proposed_again_by_the_full_advance_and_never_by_a_finish_only_call() {
    let relay = Relay::start(Answer::Accepted).await;
    let (fx, _) = circle_on(3, &[&relay]).await;
    let leaver = &fx.members[1];
    let now_ms = Timestamp::now().as_secs() * SECOND_MS;
    let _ = leaver
        .circle
        .leave_circle_driven(&fx.group, now_ms)
        .await
        .expect("the leave is asked for");
    let first = relay.changes();
    assert_eq!(first.len(), 1, "premise: proposed once");
    // The admin commits without having seen the leave.
    assert_eq!(hands_over(&fx).await, EvolutionStatus::Confirmed, "premise");
    let commit = relay.taken().remove(0);
    let before = epoch(leaver, &fx.group);
    let _ = takes_in(leaver, &fx.group, &[commit]).await;
    assert!(epoch(leaver, &fx.group) == before + 1, "premise: applied");
    for _ in 0..3 {
        passes(leaver, MINUTE_MS);
        let _ = settle(leaver, &fx.group).await;
    }
    assert!(
        relay.taken().is_empty(),
        "a finish-only call proposed the leave again"
    );

    leaver
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&fx.group));
    comes_back(leaver, MINUTE_MS).await;
    let again = relay.changes();
    assert!(
        again.len() == 1 && again[0] != first[0],
        "the app came back and the leave was not proposed again, once, at the new epoch"
    );
}
