//! An admin's disband, seen by a member: the circle reads as disbanded from
//! MDK's tombstone every time — after a crash that lost the announcement
//! too — nothing is sealed for it or asked of a relay for it any more, its
//! former members are neither kept current nor treated as removed, and the
//! circle's other planes go on.
//!
//! Every relay is a loopback one, and time passes on the members' injected
//! clocks: MDK settles a disband once its convergence window ends
//! (`docs/MDK_UPSTREAM_TRACKER.md` T-CONVERGENCE-CLOCK).

mod catchup_world;
mod helpers;

use std::sync::Arc;
use std::time::Duration;

use cgka_traits::OutboundFanoutStorage;
use haven_core::circle::types::CircleEngineState;
use haven_core::circle::{
    set_location_relays_for_test, CircleConfig, DirectoryReconcile, DirectoryTier,
};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, SendIntent};
use haven_core::nostr::mls::{ingest, owns_event, ChangeNote, ReceiveState};
use haven_core::relay::fanout::{EvolutionStatus, LocationSeal, RecoveryCause};
use haven_core::relay::live_sync::{CircleSpec, LiveSyncCore, StopOutcome};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{RelayManager, VerifiedEvent};
use nostr::prelude::{Event, Filter, RelayUrl};
use storage_sqlite::SqliteAccountStorage;
use tokio::sync::{mpsc, watch};

use helpers::drive::{
    disband, disbanded, group_messages, ngid, records_of, take_in_disband, HOUR_MS,
};
use helpers::stranded::{mls_db, split};
use helpers::{found_circle, invitable, setup_circle, CircleFixture, CircleMember};

/// Asserts, when dropped, that this binary has dialled nothing but plaintext
/// relays on `127.0.0.1`: each is one a test started, or the refusing inbox of
/// [`invitable`](helpers::invitable).
struct NoOtherDial;

impl NoOtherDial {
    /// From here on every relay list this crate falls back to is a loopback
    /// one, and every dial is noted: proved once, on a relay of its own.
    async fn armed() -> Self {
        static PROVED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
        PROVED
            .get_or_init(|| async {
                let watch = catchup_world::world();
                set_location_relays_for_test(vec!["ws://127.0.0.1:1".to_owned()])
                    .expect("the location pool");
                let relay = ScriptedRelay::start();
                relay.serve_kept();
                let _ = RelayManager::new()
                    .fetch_events(Filter::new().limit(1), &[relay.url().to_owned()], None)
                    .await;
                let dialled = RelayUrl::parse(relay.url()).is_ok_and(|own| {
                    let dials = watch.dials();
                    dials
                        .iter()
                        .any(|dial| RelayUrl::parse(dial).is_ok_and(|dial| dial == own))
                });
                assert!(dialled, "premise: the watch notes a dial");
            })
            .await;
        Self
    }
}

impl Drop for NoOtherDial {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let only_ours = catchup_world::world().dials().iter().all(|dial| {
            RelayUrl::parse(dial).is_ok_and(|url| {
                url.scheme().as_str() == "ws"
                    && url
                        .host()
                        .is_some_and(|host| host.to_string() == "127.0.0.1")
            })
        });
        assert!(only_ours, "a relay no test started was dialled");
    }
}

async fn circle_on(size: usize, relays: &[&ScriptedRelay]) -> CircleFixture {
    let ways: Vec<&str> = relays.iter().map(|relay| relay.url()).collect();
    setup_circle(size, &ways).await
}

/// Whether a location `member` asks to send to `group`, in front, is sealed.
async fn seals(member: &CircleMember, group: &GroupId) -> bool {
    let fix = LocationMessage::new(48.85, 2.35);
    let sent = member
        .circle
        .seal_location_driven(group, &fix, DriveMode::Full, 0)
        .await;
    matches!(sent, Ok(outcome) if matches!(outcome.seal, LocationSeal::Sealed { .. }))
}

/// What `member` is told holds `group`.
async fn cause(member: &CircleMember, group: &GroupId) -> Option<RecoveryCause> {
    member
        .circle
        .circle_recovery(group, DriveMode::Full)
        .await
        .expect("the cause is read")
}

fn state_of(member: &CircleMember, group: &GroupId) -> CircleEngineState {
    member
        .circle
        .get_circle(group)
        .expect("read")
        .expect("the circle is listed")
        .engine_state
}

fn told(member: &CircleMember, group: &GroupId) -> Vec<ChangeNote> {
    member.circle.change_notice(group).notes
}

fn spec(member: &CircleMember, group: &GroupId, relay: &ScriptedRelay) -> CircleSpec {
    CircleSpec {
        group_id_hex: hex::encode(ngid(member, group)),
        relays: vec![relay.url().to_owned()],
    }
}

/// The app comes to the front after `by_ms`.
async fn later(member: &CircleMember, by_ms: u64) {
    member.clocks.advance(Duration::from_millis(by_ms));
    let drive = member.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the drive was refused");
}

/// `member`'s engine settles the disband it holds, and the process ends
/// before anything of Haven's has seen what it announced.
async fn settles_unseen(
    member: CircleMember,
    group: &GroupId,
    commit: Option<&Event>,
) -> CircleMember {
    let state = ReceiveState::new(
        Arc::clone(&member.clocks) as _,
        Arc::clone(&member.clocks) as _,
    );
    let mut rx = member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold");
    if let Some(commit) = commit {
        let commit = VerifiedEvent::verify(commit.clone()).expect("the commit verifies");
        let taken = ingest(
            &mut rx,
            member.host(),
            &state,
            &commit,
            cgka_traits::TransportDeliveryPlane::Group,
            false,
        )
        .await;
        assert!(taken.is_ok(), "the commit is taken in");
    }
    // The first pass opens the one that selects the commit, the second
    // closes it.
    for _ in 0..2 {
        member.clocks.pass_the_window();
        let advanced = state
            .advance(&mut rx, member.host(), group, Duration::from_secs(5))
            .await;
        assert!(matches!(advanced, Ok(Ok(_))), "the advance runs");
    }
    drop(rx);
    assert!(
        disbanded(&member, group),
        "premise: the engine settled the disband"
    );
    member.reopen()
}

/// A member that took the disband in and died before Haven saw the
/// announcement: at the next open the circle reads as disbanded, nothing is
/// sealed for it, its routing id is not asked of any relay, a drive sends
/// nothing, and the notice can name who disbanded it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_after_disband_before_projection_still_stops_routing_on_next_open() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(circle_on(2, &[&relay]).await);
    let member = others.remove(0);
    let listed = spec(&member, &group, &relay);
    let commit = disband(&admin, &group, &relay).await;
    // A member that has not heard of it yet still follows the circle.
    let core = LiveSyncCore::new_local(Arc::clone(&member.circle));
    core.start(std::slice::from_ref(&listed), &[])
        .await
        .expect("the engine starts");
    assert_eq!(
        core.pool_subscription_count().await,
        1,
        "premise: the circle is followed"
    );
    assert_eq!(core.stop().await, StopOutcome::Drained);
    drop(core);

    let member = settles_unseen(member, &group, Some(&commit)).await;
    let (connections, offers) = (relay.connections(), relay.offers());

    assert_eq!(state_of(&member, &group), CircleEngineState::Disbanded);
    assert_eq!(cause(&member, &group).await, Some(RecoveryCause::Disbanded));
    assert!(
        !seals(&member, &group).await,
        "a location was sealed for a disbanded circle"
    );
    assert!(
        member.circle.disbanded_by(&group) == Some(admin.pubkey_hex()),
        "the notice cannot name who disbanded the circle",
    );
    let core = LiveSyncCore::new_local(Arc::clone(&member.circle));
    core.start(&[listed], &[]).await.expect("the engine starts");
    core.follow_routing()
        .await
        .expect("the routing is followed");
    assert_eq!(
        core.pool_subscription_count().await,
        0,
        "a disbanded circle's routing id is still asked of a relay",
    );
    assert_eq!(core.stop().await, StopOutcome::Drained);
    later(&member, HOUR_MS).await;
    assert!(
        (relay.connections(), relay.offers()) == (connections, offers),
        "a relay was dialled or sent something for a disbanded circle",
    );
}

/// The list reads a disbanded circle as the single read does, with no roster,
/// before and after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_circle_list_reads_a_disbanded_circle_as_the_single_read_does() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(circle_on(2, &[&relay]).await);
    let mut member = others.remove(0);
    let commit = disband(&admin, &group, &relay).await;
    take_in_disband(&member, &group, &commit).await;
    for restart in [false, true] {
        if restart {
            member = member.reopen();
        }
        let listed = member.circle.get_circles().expect("the list");
        let row = listed
            .iter()
            .find(|circle| circle.circle.mls_group_id == group)
            .expect("the circle is listed");
        assert_eq!(
            (row.engine_state, state_of(&member, &group)),
            (CircleEngineState::Disbanded, CircleEngineState::Disbanded),
            "the list and the single read disagree (restart: {restart})"
        );
        assert!(
            row.members.is_empty(),
            "a disbanded circle lists no members"
        );
    }
}

/// A disband takes everyone out at once, and is no removal: the member's
/// directory neither keeps the admin current for ever nor deletes them as a
/// person who removed the member — they age out as after a leave.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disband_commit_is_not_presented_as_member_removals() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(circle_on(2, &[&relay]).await);
    let member = others.remove(0);
    let now = haven_core::util::unix_now_secs();
    let admins_tier = || {
        member
            .circle
            .ranked_directory_members(now)
            .expect("the directory")
            .into_iter()
            .find(|entry| entry.pubkey_hex == admin.pubkey_hex())
            .map(|entry| entry.tier)
    };
    assert_eq!(admins_tier(), Some(DirectoryTier::Current), "premise");
    let commit = disband(&admin, &group, &relay).await;
    take_in_disband(&member, &group, &commit).await;

    member
        .circle
        .reconcile_member_directory(DirectoryReconcile::Rewrite, now)
        .await
        .expect("the directory is reconciled");

    assert_eq!(
        admins_tier(),
        Some(DirectoryTier::Recent),
        "a disband's former member was kept current, or deleted as a removal",
    );
    assert!(
        told(&member, &group).is_empty(),
        "the disband was told as a change of the circle's members",
    );
}

/// A disband touches its circle alone: the member's other circle, with the
/// same admin, is sealed for and followed as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inbound_disband_stops_send_and_receive_for_that_circle_only() {
    let _dials = NoOtherDial::armed().await;
    let (relay, elsewhere) = (ScriptedRelay::start(), ScriptedRelay::start());
    let (admin, mut others, group) = split(circle_on(2, &[&relay]).await);
    let member = others.remove(0);
    let other = found_circle(&admin, &[&member], &[elsewhere.url()]).await;
    let commit = disband(&admin, &group, &relay).await;
    take_in_disband(&member, &group, &commit).await;
    let (kept, kept_elsewhere) = (
        group_messages(&relay).len(),
        group_messages(&elsewhere).len(),
    );

    assert_eq!(cause(&member, &group).await, Some(RecoveryCause::Disbanded));
    assert!(
        !seals(&member, &group).await,
        "a location was sealed for a disbanded circle"
    );
    assert_eq!(cause(&member, &other).await, None);
    assert!(
        seals(&member, &other).await,
        "the other circle's sends stopped"
    );
    assert!(
        group_messages(&relay).len() == kept
            && group_messages(&elsewhere).len() == kept_elsewhere + 1,
        "the location did not reach the other circle's relay alone"
    );
    assert_eq!(state_of(&member, &other), CircleEngineState::Live);
    let core = LiveSyncCore::new_local(Arc::clone(&member.circle));
    core.start(
        &[
            spec(&member, &group, &relay),
            spec(&member, &other, &elsewhere),
        ],
        &[],
    )
    .await
    .expect("the engine starts");
    core.follow_routing()
        .await
        .expect("the routing is followed");
    assert_eq!(
        core.pool_subscription_count().await,
        1,
        "the disbanded circle is still followed, or the other one is not",
    );
    assert!(
        core.relays_in_pool_for_test().await
            == [RelayUrl::parse(elsewhere.url()).expect("a relay url")],
        "the REQ left is not the other circle's",
    );
    assert_eq!(core.stop().await, StopOutcome::Drained);
}

/// A commit still owed to one of the circle's relays when the circle is
/// disbanded, the disband asked for while a drive waits on that very relay:
/// the settle deletes the record, no later drive sends anything more, the
/// record is not written back, no pass is reported as an error, and the relay
/// layer no longer refuses the event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fanout_driver_tolerates_rows_deleted_by_disband() {
    let _dials = NoOtherDial::armed().await;
    let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
    let (admin, others, group) = split(circle_on(3, &[&one, &two]).await);
    // A change is confirmed on the first acknowledgement, and a frame written
    // to the other relay by then could still be unread: that relay is not
    // reached until the drive below.
    let (reachable, dials) = watch::channel(false);
    two.hold_dials(dials);
    let removed = admin
        .circle
        .remove_members_driven(&group, &[others[1].pubkey_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(
        removed.status,
        EvolutionStatus::Confirmed,
        "premise: applied on the first relay's acknowledgement"
    );
    let commit = group_messages(&one).pop().expect("the removal's commit");
    assert!(
        records_of(&admin, &group).await.len() == 1
            && owns_event(&commit.id, commit.kind)
            && two.connections() == 0,
        "premise: the commit is still owed to the second relay"
    );
    reachable.send_replace(true);

    // The second relay is asked, and keeps the drive waiting.
    let (answer, held) = watch::channel(false);
    let (arrived, mut arrivals) = mpsc::unbounded_channel();
    two.on_publish(move |event| {
        let _ = arrived.send(event.id);
        Verdict::HoldThen(held.clone(), Box::new(Verdict::HangUp))
    });
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let mut drive = Box::pin(admin.circle.drive_foreground(0));
    tokio::select! {
        biased;
        _ = &mut drive => panic!("premise: the drive ended without asking the second relay"),
        asked = arrivals.recv() => assert!(
            asked == Some(commit.id),
            "premise: the drive sent the second relay something else"
        ),
    }
    // Nor is the disband's own commit written to it: its answer to the drive
    // ends the connection, and the next one is held.
    let (reachable, dials) = watch::channel(false);
    two.hold_dials(dials);
    let mut ending = Box::pin(disband(&admin, &group, &one));
    assert!(
        futures::poll!(ending.as_mut()).is_pending(),
        "premise: the disband waits for the drive"
    );
    answer.send(true).expect("the relay runs");
    let (drive, _) = tokio::join!(drive, ending);
    assert!(
        !drive.expect("a hold").resumed.errored,
        "the drive was refused"
    );

    assert!(
        records_of(&admin, &group).await.is_empty(),
        "the disband left a record"
    );
    two.on_publish(|_| Verdict::Keep);
    let offers = (one.offers(), two.offers());
    assert_eq!(
        offers.1, 1,
        "premise: the second relay was sent the drive's frame alone"
    );
    reachable.send_replace(true);
    for _ in 0..2 {
        later(&admin, HOUR_MS).await;
    }
    assert!(
        (one.offers(), two.offers()) == offers,
        "something more was sent"
    );
    assert!(
        records_of(&admin, &group).await.is_empty(),
        "the deleted record was written back",
    );
    assert!(
        !owns_event(&commit.id, commit.kind),
        "the relay layer still refuses the deleted record's event",
    );
}

/// The store of MDK's whose files are in `dir`, beside any session over it.
fn mls_store(dir: &std::path::Path) -> SqliteAccountStorage {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(dir);
    SqliteAccountStorage::open_encrypted(&db, &key).expect("the MLS store opens")
}

/// What Haven keeps of a disbanded circle that nothing can use any more —
/// the note that a Welcome is owed, a location's record — is cleared at the
/// next open, and nothing of it is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disbanded_circles_leftovers_are_cleared_at_the_next_open() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (founder, invitee) = (CircleMember::new(), CircleMember::new());
    let created = founder
        .circle
        .create_circle_driven(
            &[invitable(&invitee).await],
            &CircleConfig::new("Disbanded").with_relays(vec![relay.url().to_owned()]),
        )
        .await
        .expect("the circle is created");
    let group = created.circle.mls_group_id;

    // The record a location has while the relay owes it an answer.
    let (never, held) = watch::channel(false);
    let (arrived, mut arrivals) = mpsc::unbounded_channel();
    relay.on_publish(move |_| {
        let _ = arrived.send(());
        Verdict::HoldThen(held.clone(), Box::new(Verdict::HangUp))
    });
    let location = {
        let mut sending = Box::pin(seals(&founder, &group));
        tokio::select! {
            biased;
            _ = &mut sending => panic!("premise: the send ended before its relay answered"),
            asked = arrivals.recv() => asked.expect("the relay runs"),
        }
        let mut stored = mls_store(founder.dir.path())
            .list_outbound_fanouts()
            .expect("the records are read");
        assert_eq!(stored.len(), 1, "premise: a location's record stands");
        stored.remove(0)
    };
    let founder = founder.closed();
    drop(never);
    relay.on_publish(|_| Verdict::Keep);

    // No inbox relay ever takes the Welcome, and its life ends.
    let founder = founder.opened();
    later(&founder, 96 * HOUR_MS).await;
    assert_eq!(
        told(&founder, &group),
        [ChangeNote::WelcomeOwed],
        "premise: a Welcome is owed"
    );
    let mut drive = founder.host().drive().await.expect("a hold");
    let asked = drive
        .send_host_change(SendIntent::Disband {
            group_id: group.clone(),
        })
        .await;
    assert!(matches!(asked, Ok(Ok(_))), "the disband is asked for");
    drop(drive);
    let mut drive = founder.host().drive().await.expect("a hold");
    let made = ReceiveState::new(
        Arc::clone(&founder.clocks) as _,
        Arc::clone(&founder.clocks) as _,
    )
    .advance(&mut drive, founder.host(), &group, Duration::from_secs(5))
    .await;
    assert!(matches!(made, Ok(Ok(_))), "the advance runs");
    drop(drive);
    let founder = settles_unseen(founder, &group, None).await;
    assert_eq!(
        told(&founder, &group),
        [ChangeNote::WelcomeOwed],
        "premise: nothing of Haven's saw the disband"
    );
    let founder = founder.closed();
    // As a process killed while it sent one leaves it.
    let store = mls_store(founder.dir.path());
    store
        .put_outbound_fanout(&location)
        .expect("the record is stored");
    assert_eq!(
        store
            .list_outbound_fanouts()
            .expect("the records are read")
            .len(),
        1,
        "premise: the location's record is the one left"
    );
    drop(store);
    let offers = relay.offers();

    let founder = founder.opened();
    founder.circle.recover_owed_outputs().await;
    later(&founder, HOUR_MS).await;

    assert!(
        told(&founder, &group).is_empty(),
        "a disbanded circle is still told a Welcome is owed",
    );
    assert!(
        records_of(&founder, &group).await.is_empty(),
        "a disbanded circle's location record outlived the open",
    );
    assert!(relay.offers() == offers, "a leftover was sent");
}
