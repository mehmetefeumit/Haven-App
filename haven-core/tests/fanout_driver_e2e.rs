//! How a circle's commit leaves this device, and what decides it (Security
//! Rule 13).
//!
//! MDK's runtime records a commit before any byte of it can leave, sends the
//! recorded event through Haven's transport, applies it on the first relay
//! acknowledgement and undoes it only when no relay can hold it. Every test
//! drives the calls the app makes, over real stores and loopback relays whose
//! answers it scripts; time passes on the members' injected clocks.

mod helpers;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use cgka_traits::app_components::{
    encode_nostr_routing_v1, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::OutboundFanoutStorage;
use cgka_traits::{FanoutMlsState, OutboundFanout};
use haven_core::circle::{MemberKeyPackage, CIRCLES_DB_FILENAME};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    set_engine_write_fault_for_test, set_epoch_anchor_write_fault_for_test, EngineWrite,
};
use haven_core::nostr::mls::types::{
    AppComponentData, GroupId, LocationMessageResult, MessageState, SendIntent,
};
use haven_core::nostr::mls::ChangeNote;
use haven_core::relay::fanout::{EvolutionStatus, LocationSeal, SendHeld};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{
    set_discovery_relays_for_test, RelayError, RelayManager, OFFER_ACK_TIMEOUT,
};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Kind, Tag};
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::watch;

use helpers::drive::{
    epoch, eviction_due_in, finishes, has_fix, leave_of, make_a_departure_due, ngid, reads,
    records_of, roster, sealed_by, settle, staged, takes_in, HOUR_MS, MINUTE_MS,
};
use helpers::removals::held;
use helpers::stranded::{co_admin, mls_db, parks, split, state_of};
use helpers::{
    assert_no_needles, capture_haven_log, create_key_package_event, haven_core_lines, joins,
    setup_circle, CircleFixture, CircleMember,
};

// ── The relays ───────────────────────────────────────────────────────────────

/// What a relay does with a commit or a proposal; a location it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// `OK true`.
    Accepted,
    /// `OK false`, final.
    Refused,
    /// `OK false`, final, and before the relay looked at the event.
    AuthRequired,
    /// `OK false`, for now.
    RateLimited,
    /// Read, and never answered: the connection ends.
    Silent,
    /// `OK false`, with words that classify nothing.
    Unclear,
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
        let relay = ScriptedRelay::start();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let behind = relay.url().trim_start_matches("ws://").to_owned();
        let (open, opened) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !*opened.borrow() {
                    continue;
                }
                let (behind, mut opened) = (behind.clone(), opened.clone());
                tokio::spawn(async move {
                    let Ok(mut relay) = tokio::net::TcpStream::connect(behind).await else {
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
            behind: relay,
            way: format!("ws://127.0.0.1:{port}"),
            open,
            handed: Arc::default(),
        };
        relay.answers(answer);
        relay
    }

    fn answers(&self, answer: Answer) {
        let _ = self.open.send(answer != Answer::Unreachable);
        self.decides(move |_| match answer {
            Answer::Accepted => Verdict::Keep,
            Answer::Refused => Verdict::Refuse("blocked: not here".to_owned()),
            Answer::AuthRequired => Verdict::Refuse("auth-required: who is this".to_owned()),
            Answer::RateLimited => Verdict::Refuse("rate-limited: slow down".to_owned()),
            Answer::Unclear => Verdict::Refuse("something went wrong".to_owned()),
            Answer::Silent | Answer::Unreachable => Verdict::HangUp,
        });
    }

    /// Answers every commit and every proposal with `verdict`.
    fn decides(&self, verdict: impl Fn(&Event) -> Verdict + Send + Sync + 'static) {
        let handed = Arc::clone(&self.handed);
        self.behind.on_publish(move |event| {
            if event.kind != Kind::MlsGroupMessage {
                return Verdict::Keep;
            }
            handed.lock().expect("the record").push(event.clone());
            if is_a_change(event) {
                verdict(event)
            } else {
                Verdict::Keep
            }
        });
    }

    /// The group messages it was handed since this was last asked.
    fn taken(&self) -> Vec<Event> {
        std::mem::take(&mut *self.handed.lock().expect("the record"))
    }
}

/// The process's discovery plane, a loopback relay: a Welcome owed across a
/// restart has its invitee's inbox looked up there, as the app does.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

/// A circle of `size` on `relays`.
async fn circle_on(size: usize, relays: &[&Relay]) -> CircleFixture {
    LazyLock::force(&DISCOVERY);
    let ways: Vec<&str> = relays.iter().map(|relay| relay.way.as_str()).collect();
    let fx = setup_circle(size, &ways).await;
    for relay in relays {
        let _ = relay.taken();
    }
    fx
}

// ── The changes ──────────────────────────────────────────────────────────────

/// A change the user asks for: one that removes nobody, or a removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// The circle's last member becomes an admin.
    Handoff,
    /// The circle's last member is removed.
    Removal,
}

async fn asks(fx: &CircleFixture, change: Change) -> EvolutionStatus {
    let (admin, last) = (fx.admin(), fx.members.last().expect("a member"));
    match change {
        Change::Handoff => {
            admin
                .circle
                .admin_handoff_driven(&fx.group, &last.keys.public_key())
                .await
        }
        Change::Removal => {
            admin
                .circle
                .remove_members_driven(&fx.group, &[last.pubkey_hex()])
                .await
        }
    }
    .expect("the change is asked for")
    .status
}

/// `by` passes, and the app comes to the front.
async fn later(member: &CircleMember, by_ms: u64) {
    member.clocks.advance(Duration::from_millis(by_ms));
    let drive = member.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the drive was refused");
}

/// The circle as a member reads it: its epoch, its members and its admins.
type Read = (u64, Vec<String>, Vec<[u8; 32]>);

fn read(member: &CircleMember, group: &GroupId) -> Read {
    let mut members = roster(member, group);
    members.sort();
    let mut admins = member
        .host()
        .read_groups(|groups| groups.admin_pubkeys(group))
        .expect("the admins are read");
    admins.sort_unstable();
    (epoch(member, group), members, admins)
}

/// Nothing of a commit is left: none is staged, and no record holds one.
async fn nothing_is_left(member: &CircleMember, group: &GroupId) -> bool {
    staged(member, group).await.is_none() && records_of(member, group).await.is_empty()
}

/// What holds the location `member` asks to send now, or `None` when it was
/// sealed and sent.
async fn seal_held(member: &CircleMember, group: &GroupId, mode: DriveMode) -> Option<SendHeld> {
    let sealed = member
        .circle
        .seal_location_driven(group, &LocationMessage::new(51.5, -0.12), mode, 0)
        .await
        .expect("the send runs");
    match sealed.seal {
        LocationSeal::Sealed { .. } => None,
        LocationSeal::Deferred(held) => Some(held),
        LocationSeal::Stopped => panic!("nothing stopped the send"),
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

fn location(member: &CircleMember, results: &[LocationMessageResult]) -> bool {
    has_fix(results, member, LATITUDE)
}

const LATITUDE: f64 = 7.0;
const MINUTES_5: u64 = 5 * MINUTE_MS;
const MINUTES_11: u64 = 11 * MINUTE_MS;

// ── The decision rule (Security Rule 13.3) ───────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    /// Staged and recorded, sent again.
    Pending,
    /// As if it had not been asked for.
    Undone,
    Applied,
}

/// A commit is applied on one acknowledgement, undone when every relay proved
/// that it does not hold it, and otherwise neither: it stays pending, the
/// same bytes are sent again, and an acknowledgement still applies it. A
/// removal is undone on `auth-required:` alone, since whoever refuses one with
/// any other words may have taken it.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_is_undone_only_when_no_relay_can_hold_it() {
    use Answer::{Accepted, AuthRequired, RateLimited, Refused, Silent, Unreachable};
    use Stands::{Applied, Pending, Undone};
    let rows = [
        // relay 1, relay 2, a change that removes nobody, a removal
        (Refused, Silent, Pending, Pending),
        (Refused, Unreachable, Pending, Pending),
        (Refused, RateLimited, Pending, Pending),
        (Silent, Silent, Pending, Pending),
        (Unreachable, Unreachable, Pending, Pending),
        (Refused, Refused, Undone, Pending),
        (AuthRequired, AuthRequired, Undone, Undone),
        (AuthRequired, Refused, Undone, Pending),
        (AuthRequired, RateLimited, Pending, Pending),
        (AuthRequired, Silent, Pending, Pending),
        (AuthRequired, Unreachable, Pending, Pending),
        (Accepted, Refused, Applied, Applied),
        (Silent, Accepted, Applied, Applied),
    ];
    for (one, two, handoff, removal) in rows {
        for (change, stands) in [(Change::Handoff, handoff), (Change::Removal, removal)] {
            settles(one, two, change, stands).await;
        }
    }
}

/// Asks for `change` on two relays that answer `one` and `two`, and holds it
/// to `stands`.
async fn settles(one: Answer, two: Answer, change: Change, stands: Stands) {
    let row = format!("{change:?} answered {one:?} and {two:?}");
    let relays = [Relay::start(one).await, Relay::start(two).await];
    let fx = circle_on(2, &[&relays[0], &relays[1]]).await;
    let admin = fx.admin();
    let before = read(admin, &fx.group);

    let status = asks(&fx, change).await;
    let sent: Vec<Vec<Event>> = relays.iter().map(Relay::taken).collect();
    for (handed, answer) in sent.iter().zip([one, two]) {
        // An acknowledgement ends the call: the other relay may not have been
        // reached yet, and is sent the same event by a later drive.
        let calls = usize::from(answer != Answer::Unreachable);
        assert!(
            handed.len() == calls || stands == Stands::Applied,
            "{row}: one call for each relay"
        );
    }
    let mut commits = sent.concat();
    let commit = commits.pop();
    assert!(commits.iter().all(|event| Some(event) == commit.as_ref()));

    match stands {
        Stands::Applied => {
            assert_eq!(status, EvolutionStatus::Confirmed, "{row}");
            assert!(staged(admin, &fx.group).await.is_none(), "{row}");
            assert_eq!(epoch(admin, &fx.group), before.0 + 1, "{row}");
            assert_took_effect(&fx, change, &row);
            later(admin, MINUTES_5).await;
            for (relay, first) in relays.iter().zip(sent) {
                let handed = [first, relay.taken()].concat();
                assert!(!handed.is_empty(), "{row}: a relay was left out");
                assert!(handed.iter().all(|event| Some(event) == commit.as_ref()));
            }
        }
        Stands::Undone => {
            assert_eq!(status, EvolutionStatus::RolledBack, "{row}");
            assert!(nothing_is_left(admin, &fx.group).await, "{row}");
            assert!(read(admin, &fx.group) == before, "{row}: it was applied");
            for relay in &relays {
                relay.answers(Answer::Accepted);
            }
            later(admin, HOUR_MS).await;
            assert!(
                relays.iter().all(|relay| relay.taken().is_empty()),
                "{row}: an undone commit was sent"
            );
        }
        Stands::Pending => {
            assert_eq!(status, EvolutionStatus::Unresolved, "{row}");
            // A relay that may hold it, or can take it yet, is asked again:
            // five minutes on, and past the ten after which a commit no
            // relay can hold may be given up.
            for wait in [MINUTES_5, MINUTES_11, HOUR_MS] {
                stays_pending(&fx, &before, &row).await;
                later(admin, wait).await;
                for (relay, answer) in relays.iter().zip([one, two]) {
                    let asked = match (answer, change) {
                        (Answer::Refused, Change::Handoff)
                        | (Answer::AuthRequired | Answer::Unreachable, _) => 0,
                        _ => 1,
                    };
                    let handed = relay.taken();
                    assert_eq!(handed.len(), asked, "{row}: {answer:?} on a later drive");
                    assert!(
                        handed.iter().all(|event| Some(event) == commit.as_ref()),
                        "{row}: what was sent again is not the recorded event",
                    );
                }
            }
            stays_pending(&fx, &before, &row).await;
            for relay in &relays {
                relay.answers(Answer::Accepted);
            }
            later(admin, 2 * HOUR_MS).await;
            assert_eq!(
                epoch(admin, &fx.group),
                before.0 + 1,
                "{row}: taken at last"
            );
            assert_took_effect(&fx, change, &row);
        }
    }
}

async fn stays_pending(fx: &CircleFixture, before: &Read, row: &str) {
    let admin = fx.admin();
    assert!(
        staged(admin, &fx.group).await.is_some() && records_of(admin, &fx.group).await.len() == 1,
        "{row}: the commit was given up",
    );
    assert_eq!(epoch(admin, &fx.group), before.0, "{row}: it was applied");
}

fn assert_took_effect(fx: &CircleFixture, change: Change, row: &str) {
    let (_, members, admins) = read(fx.admin(), &fx.group);
    let expected = match change {
        Change::Handoff => (2, 2),
        Change::Removal => (1, 1),
    };
    assert_eq!((members.len(), admins.len()), expected, "{row}");
}

/// A commit no relay took and none can hold is given up ten minutes after its
/// first attempt, at the next final refusal by any relay: the others were
/// never reached. A refusal before that ends only its own relay, and a
/// removal's refusal proves nothing at any time.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_no_relay_was_reached_for_is_given_up_at_a_refusal_after_ten_minutes() {
    for (change, refused_after, undone) in [
        (Change::Handoff, MINUTES_5, false),
        (Change::Handoff, MINUTES_11, true),
        (Change::Removal, MINUTES_11, false),
    ] {
        let row = format!(
            "{change:?} refused {} minutes on",
            refused_after / MINUTE_MS
        );
        let (one, two) = (
            Relay::start(Answer::Unreachable).await,
            Relay::start(Answer::Unreachable).await,
        );
        let fx = circle_on(2, &[&one, &two]).await;
        let admin = fx.admin();
        let before = read(admin, &fx.group);
        assert_eq!(asks(&fx, change).await, EvolutionStatus::Unresolved);

        one.answers(Answer::Refused);
        later(admin, refused_after).await;
        assert_eq!(one.taken().len(), 1, "{row}: premise: it was refused");
        if undone {
            assert!(nothing_is_left(admin, &fx.group).await, "{row}: kept");
            assert!(read(admin, &fx.group) == before, "{row}");
            two.answers(Answer::Accepted);
            later(admin, HOUR_MS).await;
            assert!(two.taken().is_empty(), "{row}: an undone commit was sent");
        } else {
            later(admin, HOUR_MS).await;
            stays_pending(&fx, &before, &row).await;
        }
    }
}

/// A removal given up that way was not made, and nobody it named may read
/// what is shared next: the circle is told, and seals nothing, in no mode and
/// across a restart, until the user has answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_given_up_after_ten_minutes_is_told_and_shares_nothing_until_answered() {
    let (one, two) = (
        Relay::start(Answer::Unreachable).await,
        Relay::start(Answer::Unreachable).await,
    );
    let fx = circle_on(2, &[&one, &two]).await;
    let before = read(fx.admin(), &fx.group);
    assert_eq!(
        asks(&fx, Change::Removal).await,
        EvolutionStatus::Unresolved
    );
    let (mut admin, others, group) = split(fx);

    one.answers(Answer::AuthRequired);
    later(&admin, MINUTES_11).await;
    assert_eq!(one.taken().len(), 1, "premise: the relay refused it");
    assert!(nothing_is_left(&admin, &group).await, "it was kept");
    assert!(read(&admin, &group) == before, "the removal took effect");

    one.answers(Answer::Accepted);
    two.answers(Answer::Accepted);
    for _ in 0..2 {
        assert!(
            admin
                .circle
                .change_notice(&group)
                .notes
                .contains(&ChangeNote::QueuedRemovalDropped),
            "the user is not told that the removal was not made"
        );
        assert!(held(&admin) == [others[0].pubkey_hex()], "whom it is for");
        for mode in [DriveMode::Full, DriveMode::FinishOnly] {
            assert_eq!(
                seal_held(&admin, &group, mode).await,
                Some(SendHeld::RemovalUnmade),
                "what holds the circle's sends"
            );
        }
        later(&admin, HOUR_MS).await;
        admin = admin.reopen();
    }
    assert!(
        one.taken().is_empty() && two.taken().is_empty(),
        "a relay was sent the removal, or a location, after it was given up"
    );

    // The user answers: shares with the circle as it is.
    let notice = admin.circle.change_notice(&group);
    assert!(admin
        .circle
        .acknowledge_change_notice(&group, &notice)
        .await
        .expect("the answer is kept"));
    assert_eq!(seal_held(&admin, &group, DriveMode::Full).await, None);
    let [sent] = <[Event; 1]>::try_from(two.taken()).expect("one location");
    assert!(reads(&others[0], &sent).await, "the circle reads it again");
}

/// The relay took the commit and its `OK` was lost. Another relay's final
/// refusal does not undo it, and the same bytes sent again are acknowledged.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_ok_is_never_rolled_back_and_the_commit_applies_when_the_ack_arrives() {
    let (lost, refusing) = (
        Relay::start(Answer::Silent).await,
        Relay::start(Answer::Refused).await,
    );
    let fx = circle_on(2, &[&lost, &refusing]).await;
    let admin = fx.admin();
    let before = epoch(admin, &fx.group);

    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let [first] = <[Event; 1]>::try_from(lost.taken()).expect("one call");
    assert_eq!(refusing.taken().len(), 1);
    assert_eq!(epoch(admin, &fx.group), before);

    lost.decides(|_| Verdict::KeepSaying("duplicate: already have it".to_owned()));
    later(admin, MINUTES_5).await;
    assert!(
        lost.taken() == [first],
        "not the recorded event, byte for byte"
    );
    assert!(
        refusing.taken().is_empty(),
        "a final refusal was asked again"
    );
    assert_eq!(epoch(admin, &fx.group), before + 1);
    assert!(
        nothing_is_left(admin, &fx.group).await,
        "an applied commit's record outlived its last relay: one took it, the \
         other refused it for good",
    );
}

/// Exposure is never forgotten: a relay that may hold the commit and LATER
/// refuses it still forbids the rollback, however often it is asked and
/// however long after.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_never_retires_a_commit_a_relay_may_hold() {
    let (one, two) = (
        Relay::start(Answer::Silent).await,
        Relay::start(Answer::Refused).await,
    );
    let fx = circle_on(2, &[&one, &two]).await;
    let before = read(fx.admin(), &fx.group);
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let [commit] = <[Event; 1]>::try_from(one.taken()).expect("one call");
    one.answers(Answer::Refused);

    let (mut admin, _others, group) = split(fx);
    for wait in [MINUTES_5, MINUTES_11, 24 * HOUR_MS, 24 * HOUR_MS] {
        later(&admin, wait).await;
        assert!(
            staged(&admin, &group).await.is_some() && records_of(&admin, &group).await.len() == 1,
            "a commit a relay may hold was rolled back",
        );
        assert_eq!(state_of(&admin, &commit), Some(MessageState::Sent));
        assert!(
            read(&admin, &group) == before,
            "the restart changed the circle"
        );
        admin = admin.reopen();
    }
    assert!(
        !one.taken().is_empty(),
        "premise: it refused the commit since"
    );
}

/// An answer that classifies nothing proves nothing: its relay may hold the
/// commit, and no later refusal undoes that.
#[tokio::test(flavor = "multi_thread")]
async fn an_outcome_with_no_per_target_classification_is_possibly_exposed() {
    let (one, two) = (
        Relay::start(Answer::Unclear).await,
        Relay::start(Answer::Unclear).await,
    );
    let fx = circle_on(2, &[&one, &two]).await;
    let admin = fx.admin();
    let before = read(admin, &fx.group);
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let [record] = <[_; 1]>::try_from(records_of(admin, &fx.group).await).expect("one record");
    assert!(
        record.possible_exposure(),
        "an answer that says nothing of the event was stored as one a rollback may act on",
    );

    for relay in [&one, &two] {
        let _ = relay.taken();
        relay.answers(Answer::Refused);
    }
    for wait in [MINUTES_5, MINUTES_11, HOUR_MS] {
        later(admin, wait).await;
        stays_pending(&fx, &before, "refused after an unclear answer").await;
    }
    assert!(
        !one.taken().is_empty() && !two.taken().is_empty(),
        "premise"
    );
}

/// A send the process or its caller dropped before the relay answered may
/// have been taken: refusals from every relay afterwards prove nothing about
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_never_returned_is_possibly_exposed_before_it_is_tried_again() {
    let (one, two) = (
        Relay::start(Answer::Refused).await,
        Relay::start(Answer::Refused).await,
    );
    let fx = circle_on(2, &[&one, &two]).await;
    let before = read(fx.admin(), &fx.group);
    let (never, waiting) = watch::channel(false);
    let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
    for relay in [&one, &two] {
        let (waiting, arrived) = (waiting.clone(), arrived.clone());
        relay.decides(move |_| {
            let _ = arrived.send(());
            Verdict::HoldThen(waiting.clone(), Box::new(Verdict::HangUp))
        });
    }
    {
        let mut asking = Box::pin(asks(&fx, Change::Handoff));
        for _ in 0..2 {
            tokio::select! {
                biased;
                _ = &mut asking => panic!("the call ended before a relay answered"),
                _ = arrivals.recv() => {}
            }
        }
        // Dropped here, both calls made and neither answered.
    }
    let _ = (one.taken(), two.taken());
    for relay in [&one, &two] {
        relay.answers(Answer::Refused);
    }
    let _ = never.send(true);

    let (admin, others, group) = split(fx);
    let fx = CircleFixture {
        members: std::iter::once(admin.reopen()).chain(others).collect(),
        group,
    };
    for wait in [MINUTES_5, MINUTES_11] {
        later(fx.admin(), wait).await;
        stays_pending(&fx, &before, "refused after a call that never returned").await;
    }
    assert!(
        !one.taken().is_empty() && !two.taken().is_empty(),
        "premise"
    );
}

// ── The record ───────────────────────────────────────────────────────────────

/// How many fanout records `member`'s store holds, read beside its session.
fn stored_records(db: &std::path::Path, key: &storage_sqlite::SqlCipherKey) -> i64 {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
        .query_row("SELECT COUNT(*) FROM cgka_outbound_fanout", [], |row| {
            row.get(0)
        })
        .expect("the records are counted")
}

/// The record is on disk before a relay is handed the first byte: read from
/// the store at the moment each relay reads the commit.
#[tokio::test(flavor = "multi_thread")]
async fn fanout_record_durable_before_first_write() {
    let (one, two) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(2, &[&one, &two]).await;
    let (db, _) = mls_db(fx.admin().dir.path());
    let found = Arc::new(Mutex::new(Vec::new()));
    for relay in [&one, &two] {
        let (db, found) = (db.clone(), Arc::clone(&found));
        relay.decides(move |_| {
            let key = haven_core::nostr::mls::StorageConfig::test_sqlcipher_key();
            let records = stored_records(&db, &key.expect("the test key"));
            found.lock().expect("the record").push(records);
            Verdict::Keep
        });
    }

    assert_eq!(asks(&fx, Change::Removal).await, EvolutionStatus::Confirmed);
    later(fx.admin(), MINUTES_5).await;
    let found = found.lock().expect("the record").clone();
    assert!(
        found.len() >= 2 && found.iter().all(|records| *records == 1),
        "a relay was handed the commit before its record was stored",
    );
    let (first, second) = (one.taken(), two.taken());
    assert!(
        !first.is_empty() && !second.is_empty(),
        "a relay was left out"
    );
    assert!(second.iter().chain(&first).all(|event| *event == first[0]));
}

/// A commit whose record cannot be written is undone in the same hold:
/// nothing leaves the device, nothing is held back, and the same change is
/// made once the store takes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_whose_row_cannot_be_written_is_rolled_back_at_once() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let admin = fx.admin();
    let before = read(admin, &fx.group);
    let (db, key) = mls_db(admin.dir.path());

    set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, true).expect("arm");
    let mut made = None;
    let lines = capture_haven_log(async {
        let last = [fx.members[2].pubkey_hex()];
        made = Some(admin.circle.remove_members_driven(&fx.group, &last).await);
    })
    .await;
    set_engine_write_fault_for_test(&db, &key, EngineWrite::FanoutPut, false).expect("disarm");

    let made = made.expect("ran");
    assert!(made.is_err(), "it was reported as made");
    assert!(relay.taken().is_empty(), "an unrecorded commit was sent");
    assert!(
        nothing_is_left(admin, &fx.group).await,
        "it was left staged"
    );
    assert!(read(admin, &fx.group) == before, "the removal happened");
    let told = format!("{made:?}");
    let (group, ways) = (hex::encode(fx.group.as_slice()), relay.way.clone());
    let needles = [
        group.as_str(),
        &admin.pubkey_hex(),
        &fx.members[2].pubkey_hex(),
        ways.trim_start_matches("ws://"),
    ];
    assert_no_needles(&haven_core_lines(&lines), &needles);
    assert!(!needles.iter().any(|needle| told.contains(needle)));

    assert_eq!(asks(&fx, Change::Removal).await, EvolutionStatus::Confirmed);
    assert_eq!(roster(admin, &fx.group).len(), 2);
}

/// A change of the circle's relays goes to the relays of the epoch it leaves,
/// where the members still listen, and the next commit to those of the new.
#[tokio::test(flavor = "multi_thread")]
async fn routing_change_commit_targets_prior_relays() {
    let (one, two, moved) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Refused).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(2, &[&one, &two]).await;
    let made = fx
        .admin()
        .circle
        .update_circle_relays_driven(&fx.group, std::slice::from_ref(&moved.way))
        .await
        .expect("the change is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed);
    later(fx.admin(), MINUTES_5).await;
    let (first, second) = (one.taken(), two.taken());
    assert!(
        !first.is_empty() && !second.is_empty(),
        "a relay was left out"
    );
    assert!(second.iter().chain(&first).all(|event| *event == first[0]));
    assert!(moved.taken().is_empty(), "nobody listens there yet");

    assert_eq!(asks(&fx, Change::Handoff).await, EvolutionStatus::Confirmed);
    assert_eq!(moved.taken().len(), 1);
    assert!(one.taken().is_empty() && two.taken().is_empty());
}

/// The circle's relay list as another client's admin may write it, past what
/// Haven checks of its own.
async fn routed_by_another_client(fx: &CircleFixture, relays: Vec<String>) {
    let routing = NostrRoutingV1::new(ngid(fx.admin(), &fx.group), relays).expect("MDK admits ws");
    let mut drive = fx.admin().host().drive().await.expect("a hold");
    let made = drive
        .send_host_change(SendIntent::UpdateAppComponents {
            group_id: fx.group.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data: encode_nostr_routing_v1(&routing).expect("the component encodes"),
            }],
        })
        .await;
    drop(drive);
    assert!(matches!(made, Ok(Ok(_))), "premise: the circle was moved");
}

/// A circle with no relay this device may dial can be sent no commit. The
/// commit is undone in the hold that staged it: it never sits pending,
/// holding the circle's sends and its unread traffic.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_with_no_relay_to_go_to_is_undone_in_the_hold_that_staged_it() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let last = [fx.members[2].pubkey_hex()];
    routed_by_another_client(&fx, vec!["ws://refused-entry.invalid".to_owned()]).await;
    let (admin, others, group) = split(fx);
    let fx = CircleFixture {
        members: std::iter::once(admin.reopen()).chain(others).collect(),
        group,
    };
    let admin = fx.admin();
    let before = read(admin, &fx.group);
    let _ = relay.taken();

    let made = admin.circle.remove_members_driven(&fx.group, &last).await;
    assert_eq!(
        made.expect("the removal is asked for").status,
        EvolutionStatus::RolledBack
    );
    let told = [ChangeNote::RemovalUndone, ChangeNote::QueuedRemovalDropped];
    assert!(
        admin.circle.change_notice(&fx.group).notes == told,
        "nobody was told that the removal was not made",
    );
    assert!(
        held(admin) == last,
        "the removal no longer holds its circle"
    );
    assert!(
        nothing_is_left(admin, &fx.group).await,
        "a commit no relay can be sent was left pending",
    );
    assert!(read(admin, &fx.group) == before, "the removal happened");
    assert!(
        relay.taken().is_empty(),
        "a relay it no longer names was asked"
    );
}

// ── One sender, one resolver ─────────────────────────────────────────────────

/// While a record holds an event, no publish path of any relay manager sends
/// it or dials a relay for it, in this process and after a restart; once the
/// record has ended the event is nobody's.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_but_the_driver_sends_an_event_that_has_a_fanout_row() {
    let relay = Relay::start(Answer::Silent).await;
    let fx = circle_on(2, &[&relay]).await;
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let [event] = <[Event; 1]>::try_from(relay.taken()).expect("one call");
    let targets = [relay.way.clone()];
    let refused = || async {
        let relays = RelayManager::new();
        let ladder = relays.publish_event(&event, &targets).await;
        let profile = relays.publish_profile_event(&event, &targets).await;
        let offer = relays
            .offer_event_to(&event, &targets[0], OFFER_ACK_TIMEOUT)
            .await;
        let background = relays.publish_event_background(event.clone(), &targets);
        matches!(ladder, Err(RelayError::FanoutOwned))
            && matches!(profile, Err(RelayError::FanoutOwned))
            && matches!(offer, Err(RelayError::FanoutOwned))
            && matches!(background, Err(RelayError::FanoutOwned))
            && relays.get_relay_status().await.is_empty()
    };

    relay.answers(Answer::Accepted);
    assert!(
        refused().await,
        "another path sent, or dialled for, the event"
    );
    let (admin, others, group) = split(fx);
    let admin = admin.reopen();
    assert!(refused().await, "after a restart it was no longer refused");
    assert!(relay.taken().is_empty(), "another path sent the event");

    later(&admin, MINUTES_5).await;
    assert!(
        relay.taken() == [event.clone()],
        "the driver sends it again"
    );
    assert!(
        nothing_is_left(&admin, &group).await,
        "premise: it has ended"
    );

    // One whose record this session ended is no longer refused as owned.
    let removed = admin
        .circle
        .remove_members_driven(&group, &[others[0].pubkey_hex()])
        .await
        .expect("the removal is asked for");
    assert_eq!(removed.status, EvolutionStatus::Confirmed);
    let ended = relay.taken().pop().expect("the removal");
    assert!(ended != event && nothing_is_left(&admin, &group).await);
    assert!(
        !matches!(
            RelayManager::new().publish_event(&ended, &[]).await,
            Err(RelayError::FanoutOwned)
        ),
        "an event whose record is gone is refused as if it still had one",
    );
}

/// Nothing resolves a commit no relay has answered for: not a convergence
/// pass, not a wake that may send nothing, not another change asked for
/// beside it, not a restart. An acknowledgement of that commit does.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_under_a_fanout_is_never_resolved_but_by_the_driver() {
    let relay = Relay::start(Answer::Silent).await;
    let fx = circle_on(2, &[&relay]).await;
    let before = read(fx.admin(), &fx.group);
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let [commit] = <[Event; 1]>::try_from(relay.taken()).expect("one call");
    let stands = |member: Option<marmot_session::PendingCommit>| {
        member.is_some_and(|pending| pending.message_id.as_slice() == commit.id.as_bytes())
    };

    let admin = fx.admin();
    for _ in 0..3 {
        let _ = settle(admin, &fx.group).await;
    }
    assert!(stands(staged(admin, &fx.group).await), "a convergence pass");
    let last = [fx.members[1].pubkey_hex()];
    let beside = admin.circle.remove_members_driven(&fx.group, &last).await;
    assert!(beside.is_err(), "it was reported as made");
    assert!(stands(staged(admin, &fx.group).await), "another change");
    assert!(
        read(admin, &fx.group) == before,
        "the change took effect unanswered"
    );
    assert_eq!(records_of(admin, &fx.group).await.len(), 1);

    let (admin, _others, group) = split(fx);
    let admin = admin.reopen();
    let _ = finishes(&admin).await;
    assert!(stands(staged(&admin, &group).await), "a restart");
    assert!(
        read(&admin, &group) == before,
        "the restart applied the change"
    );

    let _ = relay.taken();
    relay.answers(Answer::Accepted);
    later(&admin, MINUTES_5).await;
    assert!(
        relay.taken().first() == Some(&commit),
        "the driver asks again"
    );
    assert!(epoch(&admin, &group) > before.0, "and applies it");
}

/// A confirm that fails is not a failed publish: the commit is not undone,
/// its record keeps the acknowledgement, and the next drive applies it with
/// no relay asked again.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_confirm_is_never_a_rollback_and_the_next_drive_confirms_it() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(2, &[&relay]).await;
    let admin = fx.admin();
    let before = epoch(admin, &fx.group);
    let (db, key) = mls_db(admin.dir.path());

    set_epoch_anchor_write_fault_for_test(&db, &key, before + 1, true).expect("arm");
    let last = [fx.members[1].pubkey_hex()];
    let failed = admin.circle.remove_members_driven(&fx.group, &last).await;
    assert!(failed.is_err(), "it was reported as made");
    assert_eq!(relay.taken().len(), 1, "premise: a relay took it");
    assert!(
        staged(admin, &fx.group).await.is_some(),
        "a failed confirm undid an acknowledged commit",
    );
    assert_eq!(epoch(admin, &fx.group), before);
    let [record] = <[_; 1]>::try_from(records_of(admin, &fx.group).await).expect("one record");
    assert_eq!(record.outcome().accepted_targets, 1, "the acknowledgement");
    assert_eq!(
        seal_held(admin, &fx.group, DriveMode::FinishOnly).await,
        Some(SendHeld::Acknowledged)
    );
    set_epoch_anchor_write_fault_for_test(&db, &key, before + 1, false).expect("disarm");

    // The next send in the background applies the commit, and the relay, which
    // would take it again, is not asked to.
    assert_eq!(
        seal_held(admin, &fx.group, DriveMode::FinishOnly).await,
        None,
        "it was not applied",
    );
    assert_eq!(epoch(admin, &fx.group), before + 1);
    assert_eq!(roster(admin, &fx.group).len(), 1);
    assert!(nothing_is_left(admin, &fx.group).await);
    later(admin, HOUR_MS).await;
    let handed = relay.taken();
    assert!(!handed.is_empty(), "premise: it was handed the location");
    assert!(
        !handed.iter().any(is_a_change),
        "a relay was asked again for a commit it had acknowledged",
    );
}

// ── Rollback, and what follows it ────────────────────────────────────────────

/// The eviction of a member who left, refused by every relay, is undone and
/// owed again: nothing is sealed meanwhile, and the next one is a new commit
/// that removes the leaver.
#[tokio::test(flavor = "multi_thread")]
async fn a_proven_rejection_everywhere_rolls_back_and_re_arms_the_self_remove() {
    let (one, two) = (
        Relay::start(Answer::Refused).await,
        Relay::start(Answer::Refused).await,
    );
    let fx = circle_on(3, &[&one, &two]).await;
    let admin = fx.admin();
    let leave = leave_of(&fx, 2).await;
    make_a_departure_due(admin, &fx.group, &leave).await;
    let _ = (one.taken(), two.taken());
    let due = std::slice::from_ref(&fx.group);

    admin.circle.receive_state().owe_advance(due);
    later(admin, 1).await;
    let (first, second) = (one.taken(), two.taken());
    assert!(
        first.len() == 1 && first == second,
        "premise: it was refused"
    );
    assert!(nothing_is_left(admin, &fx.group).await, "it was kept");
    assert_eq!(roster(admin, &fx.group).len(), 3, "nobody was removed");
    assert_eq!(
        seal_held(admin, &fx.group, DriveMode::FinishOnly).await,
        Some(SendHeld::DepartureDue)
    );

    one.answers(Answer::Accepted);
    admin.circle.receive_state().owe_advance(due);
    later(admin, HOUR_MS).await;
    let [again] = <[Event; 1]>::try_from(one.taken()).expect("one commit");
    assert!(again != first[0], "the undone commit was sent again");
    assert_eq!(roster(admin, &fx.group).len(), 2, "the leaver is gone");
    assert_eq!(eviction_due_in(admin, &fx.group).await, None);
}

/// A pending commit of `change` in a circle of three whose second member is
/// an admin beside the first, and how to end it: applied, or undone.
async fn a_pending_commit(applied: bool) -> (CircleFixture, Relay, Relay) {
    let (one, two) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(3, &[&one, &two]).await;
    // The first acknowledgement confirms, whichever relay gives it, and the
    // peers are handed what `one` holds.
    two.answers(Answer::Unreachable);
    co_admin(&fx, &one.behind).await;
    two.answers(Answer::Accepted);
    later(fx.admin(), MINUTES_5).await;
    assert!(
        nothing_is_left(fx.admin(), &fx.group).await,
        "premise: only the change below is owed to a relay",
    );
    one.answers(Answer::Refused);
    two.answers(if applied {
        Answer::Silent
    } else {
        Answer::Unreachable
    });
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let _ = (one.taken(), two.taken());
    two.answers(if applied {
        Answer::Accepted
    } else {
        Answer::Refused
    });
    (fx, one, two)
}

/// What arrived while the commit was staged is held unread, and is handed
/// back by whichever way the commit is resolved.
#[tokio::test(flavor = "multi_thread")]
async fn traffic_buffered_behind_a_pending_commit_is_delivered_by_either_resolution() {
    for applied in [true, false] {
        let (fx, _one, _two) = a_pending_commit(applied).await;
        let (admin, peer) = (fx.admin(), &fx.members[1]);
        let before = epoch(admin, &fx.group);
        let sealed = sealed_by_to_nobody(peer, &fx.group).await;
        assert!(
            parks(admin, &sealed).await,
            "premise: a location that arrives behind a pending commit is held",
        );
        let _ = finishes(admin).await;
        assert_eq!(state_of(admin, &sealed), Some(MessageState::Retryable));

        admin.clocks.advance(Duration::from_millis(MINUTES_5));
        let drive = admin.circle.drive_foreground(0).await.expect("a hold");
        assert_eq!(epoch(admin, &fx.group), before + u64::from(applied));
        assert!(nothing_is_left(admin, &fx.group).await, "premise: resolved");
        let locations = drive
            .resumed
            .replayed
            .iter()
            .filter(|result| matches!(result, LocationMessageResult::Location { .. }))
            .count();
        assert!(
            locations == 1 && location(peer, &drive.resumed.replayed),
            "the location held behind the commit was not handed back once when the \
             commit was resolved (applied: {applied})",
        );
    }
}

/// A location `sender` seals; what its relays make of it is not asked.
async fn sealed_by_to_nobody(sender: &CircleMember, group: &GroupId) -> Event {
    sealed_by(sender, group, LATITUDE).await
}

/// A commit every relay refused is gone for good, and the circle goes on: a
/// peer's commit from the same epoch is applied over it.
#[tokio::test(flavor = "multi_thread")]
async fn a_peers_commit_from_the_same_epoch_applies_after_a_rollback() {
    let (fx, one, two) = a_pending_commit(false).await;
    let (admin, peer) = (fx.admin(), &fx.members[1]);
    later(admin, MINUTES_5).await;
    assert!(nothing_is_left(admin, &fx.group).await, "premise: undone");
    for relay in [&one, &two] {
        relay.answers(Answer::Accepted);
        let _ = relay.taken();
    }

    let commit = a_peers_removal(&fx, [&one, &two]).await;
    let _ = takes_in(admin, &fx.group, &[commit]).await;
    assert!(
        read(admin, &fx.group) == read(peer, &fx.group),
        "the two devices differ"
    );
    assert_eq!(roster(admin, &fx.group).len(), 2);
    let sealed = sealed_by(peer, &fx.group, LATITUDE).await;
    assert!(reads(admin, &sealed).await, "it did not follow the peer");
}

/// The second member removes the third, from the epoch it stands on. Either
/// of the circle's relays may have acknowledged it before the other was
/// reached.
async fn a_peers_removal(fx: &CircleFixture, relays: [&Relay; 2]) -> Event {
    let made = fx.members[1]
        .circle
        .remove_members_driven(&fx.group, &[fx.members[2].pubkey_hex()])
        .await
        .expect("the removal is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed);
    let handed: Vec<Event> = relays.into_iter().flat_map(Relay::taken).collect();
    let commit = handed.first().expect("a relay was handed it");
    assert!(handed.iter().all(|event| event == commit), "one commit");
    commit.clone()
}

/// The third member leaves and the second commits its eviction: the two
/// events, in the order they were sent.
async fn a_peers_eviction(fx: &CircleFixture, relays: [&Relay; 2]) -> [Event; 2] {
    let peer = &fx.members[1];
    let leave = leave_of(fx, 2).await;
    make_a_departure_due(peer, &fx.group, &leave).await;
    for relay in relays {
        let _ = relay.taken();
    }
    peer.circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&fx.group));
    later(peer, 1).await;
    assert_eq!(roster(peer, &fx.group).len(), 2, "premise: it was evicted");
    let handed: Vec<Event> = relays.into_iter().flat_map(Relay::taken).collect();
    let eviction = handed.first().expect("a relay was handed it");
    assert!(handed.iter().all(|event| event == eviction), "one commit");
    [leave, eviction.clone()]
}

/// A peer's commit held unread behind this device's pending commit, and held
/// again by a page that still reads it as current, is released by either
/// resolution: MDK reads it when the pending commit resolves, so the circle's
/// sends wait on no refetch.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_buffered_behind_a_pending_commit_and_held_again_is_released_by_either_resolution()
{
    for applied in [true, false] {
        let (fx, one, two) = a_pending_commit(applied).await;
        let (admin, peer, last) = (fx.admin(), &fx.members[1], &fx.members[2]);
        // The peer's own way out, while the admin's commit waits.
        one.answers(Answer::Accepted);
        let [leave, eviction] = a_peers_eviction(&fx, [&one, &two]).await;
        one.answers(Answer::Refused);
        for event in [&leave, &eviction] {
            assert!(parks(admin, event).await, "premise: held unread");
        }
        let state = admin.circle.receive_state();
        state.hold_pager_commits(&fx.group, [&eviction.id]);
        assert!(state.holds_unread_input(admin.host(), &fx.group), "premise");

        later(admin, MINUTES_5).await;
        assert!(nothing_is_left(admin, &fx.group).await, "premise: resolved");
        assert!(
            !state.holds_unread_input(admin.host(), &fx.group),
            "the hold outlived the read that took the commit in",
        );
        for _ in 0..2 {
            let _ = settle(admin, &fx.group).await;
        }
        one.answers(Answer::Accepted);
        assert_eq!(seal_held(admin, &fx.group, DriveMode::Full).await, None);
        assert_eq!(epoch(admin, &fx.group), epoch(peer, &fx.group));
        if applied {
            // MDK ranks an admin's change above an eviction from the same
            // epoch: the leaver is still listed, and the handover stands.
            let (_, members, admins) = read(admin, &fx.group);
            assert_eq!((members.len(), admins.len()), (3, 3), "which one stands");
        } else {
            // The peer's eviction is the only commit from that epoch.
            assert!(
                read(admin, &fx.group) == read(peer, &fx.group),
                "the two devices differ"
            );
            assert_eq!(roster(admin, &fx.group).len(), 2);
            let sealed = sealed_by(admin, &fx.group, LATITUDE).await;
            assert!(
                reads(peer, &sealed).await && !reads(last, &sealed).await,
                "the location is not sealed on the peer's eviction",
            );
        }
    }
}

// ── What the commit is to everyone else ──────────────────────────────────────

/// What was sent is a commit a peer applies, and it carries the one tag a
/// commit may: `h`.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_applies_the_frozen_event_a_confirmed_drive_sent() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let (admin, peer) = (fx.admin(), &fx.members[1]);
    assert_eq!(asks(&fx, Change::Removal).await, EvolutionStatus::Confirmed);
    let [commit] = <[Event; 1]>::try_from(relay.taken()).expect("one commit");
    assert!(commit.verify().is_ok() && is_a_change(&commit));

    let _ = takes_in(peer, &fx.group, &[commit]).await;
    assert!(
        read(peer, &fx.group) == read(admin, &fx.group),
        "the peer reads another circle"
    );
    assert_eq!(roster(peer, &fx.group).len(), 2);
    let sealed = sealed_by(admin, &fx.group, LATITUDE).await;
    assert!(reads(peer, &sealed).await, "they stand on two branches");
}

/// An invite's Welcome is handed to its invitee's inbox relay once its commit
/// is applied and never before; one whose commit was still unanswered when the
/// process ended goes out when the commit is taken later, and one whose commit
/// was undone never does (Security Rule 3).
#[tokio::test(flavor = "multi_thread")]
async fn an_invites_welcome_is_handed_over_by_its_commits_confirm_and_by_nothing_else() {
    for (answer, status) in [
        (Answer::Accepted, EvolutionStatus::Confirmed),
        (Answer::Silent, EvolutionStatus::Unresolved),
        (Answer::Refused, EvolutionStatus::RolledBack),
    ] {
        let relay = Relay::start(answer).await;
        let fx = circle_on(1, &[&relay]).await;
        let (inbox, joiner) = (ScriptedRelay::start(), CircleMember::new());
        // What the circle's relay had been handed when the Welcome arrived.
        let (handed, wraps) = (Arc::clone(&relay.handed), Arc::new(AtomicUsize::new(0)));
        let early = Arc::new(AtomicUsize::new(0));
        inbox.on_publish({
            let (wraps, early) = (Arc::clone(&wraps), Arc::clone(&early));
            move |event| {
                assert_eq!(event.kind, Kind::GiftWrap);
                wraps.fetch_add(1, Ordering::SeqCst);
                if handed.lock().expect("the record").is_empty() {
                    early.fetch_add(1, Ordering::SeqCst);
                }
                Verdict::Keep
            }
        });
        let inboxes = vec![inbox.url().to_owned()];
        let list = EventBuilder::new(Kind::InboxRelays, "")
            .tag(Tag::custom("relay", inboxes.clone()))
            .finalize(&joiner.keys)
            .expect("the list is signed");
        RelayManager::new()
            .publish_event(&list, &[DISCOVERY.url().to_owned()])
            .await
            .expect("the discovery plane takes it");
        let invitee = MemberKeyPackage {
            key_package_event: create_key_package_event(joiner.host(), &joiner.keys, &inboxes)
                .await,
            inbox_relays: inboxes,
            nip65_relays: Vec::new(),
            nip65_write_relays: Vec::new(),
        };
        let made = fx
            .admin()
            .circle
            .add_members_driven(&fx.group, &[invitee])
            .await
            .expect("the invite is asked for");
        assert_eq!(made.status, status);
        assert!(relay
            .handed
            .lock()
            .expect("the record")
            .iter()
            .all(is_a_change));

        let (admin, _, group) = split(fx);
        let delivered = usize::from(answer == Answer::Accepted);
        assert_eq!(wraps.load(Ordering::SeqCst), delivered, "{answer:?}");
        let admin = admin.reopen();
        let _ = finishes(&admin).await;
        assert_eq!(wraps.load(Ordering::SeqCst), delivered, "{answer:?}: early");

        relay.answers(Answer::Accepted);
        later(&admin, MINUTES_5).await;
        later(&admin, HOUR_MS).await;
        assert_eq!(
            early.load(Ordering::SeqCst),
            0,
            "{answer:?}: before its commit"
        );
        let expected = usize::from(answer != Answer::Refused);
        assert_eq!(wraps.load(Ordering::SeqCst), expected, "{answer:?}: once");
        assert_eq!(roster(&admin, &group).len(), 1 + expected);
        for welcome in inbox.published() {
            joins(&joiner, &welcome).await;
            assert!(
                read(&joiner, &group) == read(&admin, &group),
                "the invitee reads another circle"
            );
        }
    }
}

/// A peer's relay change that this device holds unapplied is applied by the
/// call that makes its next commit. That commit leaves the epoch AFTER the
/// change, so it goes to the relays the change named, and to no other.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_staged_after_a_folded_peer_routing_change_targets_its_source_epoch_relays() {
    let (old, new) = (
        Relay::start(Answer::Accepted).await,
        Relay::start(Answer::Accepted).await,
    );
    let fx = circle_on(3, &[&old]).await;
    co_admin(&fx, &old.behind).await;
    let (alice, bob) = (fx.admin(), &fx.members[1]);
    let _ = old.taken();
    let moved = alice
        .circle
        .update_circle_relays_driven(&fx.group, std::slice::from_ref(&new.way))
        .await
        .expect("the change is asked for");
    assert_eq!(moved.status, EvolutionStatus::Confirmed);
    let [commit] = <[Event; 1]>::try_from(old.taken()).expect("one commit");
    let before = epoch(bob, &fx.group);
    let _ = bob.circle.ingest_for_test(&commit).await.expect("taken in");
    bob.clocks.pass_the_window();
    assert_eq!(epoch(bob, &fx.group), before, "premise: not applied yet");

    let made = bob
        .circle
        .remove_members_driven(&fx.group, &[fx.members[2].pubkey_hex()])
        .await
        .expect("the removal is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed);
    later(bob, MINUTE_MS).await;
    assert!(
        old.taken().is_empty(),
        "the commit went where its source epoch no longer listens"
    );
    assert_eq!(new.taken().len(), 1);
    assert_eq!(epoch(bob, &fx.group), before + 2);
    assert_eq!(roster(bob, &fx.group).len(), 2);
}

// ── A store an earlier release left ──────────────────────────────────────────

/// `member`'s stores as an earlier release may leave them for the first open
/// after an update: `records` stored beside what is there, and the mark that
/// the update's open has run gone. `records` were stored first, so they are
/// taken up first. The process that opens them next.
fn updated_over(member: CircleMember, records: &[OutboundFanout]) -> CircleMember {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let member = member.closed();
    let (db, key) = mls_db(member.dir.path());
    let store = SqliteAccountStorage::open_encrypted(&db, &key).expect("the MLS store opens");
    let since = store.list_outbound_fanouts().expect("the records are read");
    for record in &since {
        store
            .delete_outbound_fanout(record.message_id())
            .expect("a record is taken out");
    }
    for record in records.iter().chain(&since) {
        store
            .put_outbound_fanout(record)
            .expect("a record is stored");
    }
    drop(store);
    let circles = rusqlite::Connection::open(member.dir.path().join(CIRCLES_DB_FILENAME))
        .expect("the circle store opens");
    let cleared = circles
        .execute(
            "DELETE FROM user_settings WHERE key = 'mdk_v024_upgraded'",
            [],
        )
        .expect("the mark is cleared");
    assert_eq!(cleared, 1, "premise: the first open left its mark");
    drop(circles);
    member.opened()
}

/// A pending record whose commit another path applied is no licence to apply
/// whatever is staged later: after an update the removal staged since is held
/// under its own record, the older one is owed to its own relays alone, and
/// an acknowledgement of either says nothing of the other.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_pending_row_is_never_bound_to_a_later_staged_commit_on_reopen() {
    let relay = Relay::start(Answer::Silent).await;
    let fx = circle_on(3, &[&relay]).await;
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let [first] = <[Event; 1]>::try_from(relay.taken()).expect("one call");
    let stale = records_of(fx.admin(), &fx.group).await;
    relay.answers(Answer::Accepted);
    later(fx.admin(), MINUTES_5).await;
    assert!(
        nothing_is_left(fx.admin(), &fx.group).await,
        "premise: applied"
    );
    let _ = relay.taken();

    relay.answers(Answer::Silent);
    let after_first = epoch(fx.admin(), &fx.group);
    assert_eq!(
        asks(&fx, Change::Removal).await,
        EvolutionStatus::Unresolved
    );
    let [removal] = <[Event; 1]>::try_from(relay.taken()).expect("one call");
    let (admin, _others, group) = split(fx);
    let admin = updated_over(admin, &stale);
    let records = records_of(&admin, &group).await;
    let states: Vec<_> = records.iter().map(OutboundFanout::mls_state).collect();
    assert!(
        matches!(
            states[..],
            [FanoutMlsState::Confirmed, FanoutMlsState::Pending(_)]
        ),
        "the older record waits for a commit that is applied",
    );

    // An acknowledgement of the older commit applies nothing.
    let older = first.id;
    relay.decides(move |event| {
        if event.id == older {
            Verdict::Keep
        } else {
            Verdict::HangUp
        }
    });
    later(&admin, HOUR_MS).await;
    let handed = relay.taken();

    assert!(
        handed.contains(&first),
        "the older commit's relay is owed it"
    );
    assert!(handed
        .iter()
        .all(|event| *event == first || *event == removal));
    let standing = staged(&admin, &group).await.expect("the removal is staged");
    assert_eq!(standing.message_id.as_slice(), removal.id.as_bytes());
    assert_eq!(
        epoch(&admin, &group),
        after_first,
        "it was applied unanswered"
    );

    relay.answers(Answer::Accepted);
    later(&admin, 2 * HOUR_MS).await;
    assert_eq!(epoch(&admin, &group), after_first + 1);
    assert_eq!(roster(&admin, &group).len(), 2);
}

/// An older record beside it costs a staged commit nothing: whether a relay
/// may hold it or none was reached, it survives the update, and the bytes
/// first recorded are what a relay is then sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_row_never_costs_the_commit_staged_after_it() {
    for answer in [Answer::Silent, Answer::Unreachable] {
        let relay = Relay::start(Answer::Silent).await;
        let fx = circle_on(3, &[&relay]).await;
        assert_eq!(
            asks(&fx, Change::Handoff).await,
            EvolutionStatus::Unresolved
        );
        let stale = records_of(fx.admin(), &fx.group).await;
        relay.answers(Answer::Accepted);
        later(fx.admin(), MINUTES_5).await;

        relay.answers(answer);
        assert_eq!(
            asks(&fx, Change::Removal).await,
            EvolutionStatus::Unresolved
        );
        let (admin, _others, group) = split(fx);
        let live = staged(&admin, &group).await.expect("staged").message_id;
        let payload = |records: &[OutboundFanout]| {
            let record = records.iter().find(|record| *record.message_id() == live);
            record.map(|record| record.request().message.payload.clone())
        };
        let recorded = payload(&records_of(&admin, &group).await);
        assert!(recorded.is_some(), "premise: the removal is recorded");
        let _ = relay.taken();

        let admin = updated_over(admin, &stale);
        let restored = staged(&admin, &group).await.map(|commit| commit.message_id);
        assert!(restored.as_ref() == Some(&live), "{answer:?}: not restored");
        assert!(
            payload(&records_of(&admin, &group).await) == recorded,
            "the recorded bytes changed"
        );

        relay.answers(Answer::Accepted);
        later(&admin, HOUR_MS).await;
        let handed = relay.taken();
        let sent = handed
            .iter()
            .filter(|event| event.id.as_bytes() == live.as_slice());
        assert_eq!(sent.count(), 1, "{answer:?}: the removal is sent");
        assert_eq!(roster(&admin, &group).len(), 2, "{answer:?}");
    }
}

/// A record an attempt was begun under, for a commit that is no longer
/// staged: a relay may hold a commit this device can neither apply nor undo.
/// The first open after the update tells the circle that it may be out of
/// step and removes the record, so nothing is sent under it and no later
/// change waits for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_pending_row_a_relay_may_hold_that_is_no_longer_staged_is_told_and_blocks_no_change() {
    let relay = Relay::start(Answer::Unreachable).await;
    let fx = circle_on(3, &[&relay]).await;
    let before = read(fx.admin(), &fx.group);
    assert_eq!(
        asks(&fx, Change::Handoff).await,
        EvolutionStatus::Unresolved
    );
    let mut begun = records_of(fx.admin(), &fx.group).await;
    assert!(begun[0].mark_attempt_started(0).expect("its one target"));
    relay.answers(Answer::Refused);
    later(fx.admin(), MINUTES_5).await;
    let old = relay.taken().pop().expect("premise: it was refused");
    assert!(
        nothing_is_left(fx.admin(), &fx.group).await,
        "premise: undone"
    );

    let (admin, others, group) = split(fx);
    let mut reopened = None;
    let lines = capture_haven_log(async { reopened = Some(updated_over(admin, &begun)) }).await;
    let admin = reopened.expect("reopened");
    assert_no_needles(
        &haven_core_lines(&lines),
        &[
            &hex::encode(group.as_slice()),
            &admin.pubkey_hex(),
            &old.id.to_hex(),
            relay.way.trim_start_matches("ws://"),
        ],
    );
    assert!(admin
        .circle
        .change_notice(&group)
        .notes
        .contains(&ChangeNote::MayBeOutOfStep));
    assert!(nothing_is_left(&admin, &group).await, "the record was kept");
    assert_eq!(
        state_of(&admin, &old),
        Some(MessageState::Sent),
        "the commit's own row was changed on the record's word",
    );
    assert!(
        read(&admin, &group) == before,
        "the record changed the circle"
    );

    relay.answers(Answer::Accepted);
    later(&admin, HOUR_MS).await;
    assert!(relay.taken().is_empty(), "something was sent under it");
    let made = admin
        .circle
        .remove_members_driven(&group, &[others[1].pubkey_hex()])
        .await
        .expect("the change is asked for");
    assert_eq!(made.status, EvolutionStatus::Confirmed, "it waited for it");
    assert!(relay.taken().iter().all(|event| event.id != old.id));
}

/// A commit that could be neither recorded nor undone is not lost: nothing
/// of it leaves the device, its circle seals nothing for the member it
/// removes, and the removal is made once the store answers again.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_handed_to_the_staging_step_is_recorded_or_handed_back_never_dropped() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let (db, key) = mls_db(fx.admin().dir.path());
    let faults = [EngineWrite::FanoutPut, EngineWrite::OwnCommitIntentDelete];
    for fault in faults {
        set_engine_write_fault_for_test(&db, &key, fault, true).expect("arm");
    }
    let last = [fx.members[2].pubkey_hex()];
    let mut made = None;
    let lines = capture_haven_log(async {
        made = Some(
            fx.admin()
                .circle
                .remove_members_driven(&fx.group, &last)
                .await,
        );
    })
    .await;
    for fault in faults {
        set_engine_write_fault_for_test(&db, &key, fault, false).expect("disarm");
    }
    assert!(made.expect("ran").is_err(), "it was reported as made");
    let group_hex = hex::encode(fx.group.as_slice());
    assert_no_needles(&haven_core_lines(&lines), &[&group_hex, &last[0]]);
    assert!(relay.taken().is_empty(), "an unrecorded commit was sent");
    assert!(
        seal_held(fx.admin(), &fx.group, DriveMode::FinishOnly)
            .await
            .is_some(),
        "a location was sealed for the member it removes",
    );

    let (admin, _others, group) = split(fx);
    let admin = admin.reopen();
    assert!(
        seal_held(&admin, &group, DriveMode::FinishOnly)
            .await
            .is_some(),
        "a restart sealed a location for the member it removes",
    );
    later(&admin, HOUR_MS).await;
    assert_eq!(roster(&admin, &group).len(), 2, "the removal was dropped");
}

/// While a commit a relay may hold is pending, a member's leave that arrives
/// waits behind it: no hold makes its eviction beside the commit, stages
/// anything or sends anything else, and an acknowledgement applies that one
/// commit alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_makes_no_commit_hands_on_none_staged_beside_a_pending_row_a_relay_may_hold() {
    let relay = Relay::start(Answer::Accepted).await;
    let fx = circle_on(3, &[&relay]).await;
    let admin = fx.admin();
    let leave = leave_of(&fx, 2).await;
    let _ = relay.taken();
    let before = epoch(admin, &fx.group);
    relay.answers(Answer::Silent);
    let peer = fx.members[1].keys.public_key();
    let made = admin.circle.admin_handoff_driven(&fx.group, &peer).await;
    assert_eq!(made.expect("asked for").status, EvolutionStatus::Unresolved);
    let pending = staged(admin, &fx.group).await.expect("staged").message_id;
    assert!(parks(admin, &leave).await, "premise: the leave waits");
    let _ = relay.taken();

    for _ in 0..3 {
        let _ = settle(admin, &fx.group).await;
        later(admin, MINUTES_5).await;
        assert!(seal_held(admin, &fx.group, DriveMode::FinishOnly)
            .await
            .is_some());
        let standing = staged(admin, &fx.group).await.expect("still staged");
        assert!(
            standing.message_id == pending,
            "another commit took its place"
        );
        assert_eq!(records_of(admin, &fx.group).await.len(), 1);
    }
    let sent = relay.taken();
    assert!(
        !sent.is_empty()
            && sent
                .iter()
                .all(|event| event.id.as_bytes() == pending.as_slice()),
        "something else was sent beside the pending commit",
    );

    relay.answers(Answer::Accepted);
    later(admin, HOUR_MS).await;
    assert_eq!(
        epoch(admin, &fx.group),
        before + 1,
        "one commit was applied"
    );
    assert!(nothing_is_left(admin, &fx.group).await);
    assert!(relay
        .taken()
        .iter()
        .all(|event| event.id.as_bytes() == pending.as_slice()));
}
