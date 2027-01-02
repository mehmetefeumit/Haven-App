//! Proofs of the shared test support: that each helper does what its doc
//! says, so that a test built on it fails for its own reason.

#![allow(clippy::unwrap_used)]

mod helpers;
mod vetting;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use cgka_engine::message_processor::MAX_PEEL_DEFERRED_BYTES_PER_GROUP;
use cgka_traits::maintenance::{SystemWallClock, WallClock as _};
use futures::{SinkExt as _, StreamExt as _};
use haven_core::circle::{
    CircleConfig, CircleManager, CircleStorage, RepairOutcome, SkipReason, CIRCLES_DB_FILENAME,
};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{
    GroupEvent, GroupId, MemberId, MessageId, MessageState, SendIntent,
};
use haven_core::nostr::mls::{ChangeNote, CommitNotes, TestOpenOptions};
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::live_sync::{CircleSpec, LiveSyncCore, LiveSyncEvent};
use haven_core::relay::runtime_transport::BackgroundSends;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::RelayManager;
use nostr::prelude::{
    Event, EventBuilder, Filter, FinalizeEvent as _, Keys, Kind, Tag, Timestamp, ToBech32 as _,
};
use nostr_sdk::local_relay::{LocalRelay, LocalRelayBuilderNip42};

use helpers::drive::{
    arrived_at, disband, disbanded, epoch, eviction_due_in, finishes, gift_wraps, group_messages,
    has_fix, is_at, lands_while_waiting, leave_of, make_a_departure_due, ngid, reads, records_of,
    roster, sealed_by, settle, stage_relays, staged, stored_fix, take_in_disband, takes_in,
    MemberClocks, HOUR_MS, MINUTE_MS, SECOND_MS,
};
use helpers::neg_wire::{id_list_message, Dir, NegPolicy, NegWire};
use helpers::removals::{held, make_admins, store};
use helpers::signals::{signed_at, until_location, until_welcome, within};
use helpers::stranded::{
    co_admin, deferred_bytes, fill_the_deferral_store, newest_commit_row, parks, split, state_of,
    unopenable, unopenable_at, CANARY, ONE, THREE, TWO,
};
use helpers::twin_key_packages::{
    expired_lifetime, mint_like, mint_unowned_like, pre_migration, Twin,
};
use helpers::{
    advance_epoch_to_at_least, assert_no_needles, assert_no_raw_mls_group_id_leak,
    assert_some_line_from, capture_haven_log, capture_haven_log_here, cleanup_dir,
    create_key_package_event, found_circle, haven_core_lines, invitable, location_senders,
    nip42_signer_of, setup_circle, setup_circle_of, setup_two_party_group, unique_temp_dir,
    CircleFixture, CircleMember, LogLine,
};

/// A circle of `size` whose one relay is the one handed back.
async fn on_a_relay(size: usize) -> (CircleFixture, ScriptedRelay) {
    let relay = ScriptedRelay::start();
    let fx = setup_circle(size, &[relay.url()]).await;
    (fx, relay)
}

/// The last commit `relay` was sent.
fn last_message(relay: &ScriptedRelay) -> Event {
    group_messages(relay).pop().expect("a message was sent")
}

// ── The clocks ───────────────────────────────────────────────────────────────

/// Wall and uptime are real time plus what was stepped, by one call for both;
/// the convergence window is held, and moves alone where its doc says so.
#[test]
fn a_members_clocks_are_real_time_plus_the_steps() {
    assert_eq!((MINUTE_MS, HOUR_MS), (60 * SECOND_MS, 3_600 * SECOND_MS));
    let started = Instant::now();
    let member = MemberClocks::held();
    let options = member.options();
    let window = options.convergence.expect("a convergence clock");
    let check = |stepped_ms: u64| {
        let stepped = Duration::from_millis(stepped_ms);
        let up = options.uptime.elapsed();
        assert!((stepped..=stepped + started.elapsed()).contains(&up));
        let from = SystemWallClock.now_ms() + stepped_ms;
        let wall = options.wall.now_ms();
        assert!((from..=SystemWallClock.now_ms() + stepped_ms).contains(&wall));
    };
    check(0);
    let start = window.now();
    assert_eq!(start.monotonic_ms, 0, "the window was not held");

    member.advance(Duration::from_millis(HOUR_MS));
    check(HOUR_MS);
    let now = window.now();
    assert_eq!(now.monotonic_ms, HOUR_MS);
    assert_eq!(now.wall_ms - start.wall_ms, HOUR_MS);

    member.step_the_window(Duration::from_millis(7));
    assert_eq!(window.now().monotonic_ms, HOUR_MS + 7);
    member.pass_the_window();
    assert_eq!(window.now().monotonic_ms, HOUR_MS + 7 + 10_000);
    check(HOUR_MS);
}

/// A window that runs ends without a step, for a plane that waits in place.
#[test]
fn a_running_window_moves_by_itself() {
    let options = MemberClocks::running().options();
    let window = options.convergence.expect("a convergence clock");
    let from = window.now().monotonic_ms;
    let made = Instant::now();
    while made.elapsed() < Duration::from_millis(5) {
        std::hint::spin_loop();
    }
    assert!(window.now().monotonic_ms >= from + 4);
}

/// A device and its peer, both a day ahead of real time: the location the
/// device seals reaches the relay and the peer reads it; what the peer sends
/// next is taken in by the device's live session, and again by the next one,
/// which asks from the cursor the first left.
#[tokio::test(flavor = "multi_thread")]
async fn a_circle_a_day_ahead_sends_and_receives() {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    let members = vec![CircleMember::running(), CircleMember::running()];
    let fx = setup_circle_of(members, &[relay.url()]).await;
    let (device, peer) = (fx.admin(), &fx.members[1]);
    for member in &fx.members {
        member.clocks.advance(Duration::from_millis(24 * HOUR_MS));
    }
    let day_ahead = Timestamp::now().as_secs() + 86_000;

    let sealed = sealed_by(device, &fx.group, 7.0).await;
    assert!(sealed.created_at.as_secs() > day_ahead);
    assert!(group_messages(&relay) == [sealed.clone()], "the location");
    assert!(reads(peer, &sealed).await);

    for latitude in [8.0, 9.0] {
        let sent = sealed_by(peer, &fx.group, latitude).await;
        assert!(sent.created_at.as_secs() > day_ahead);
        let core = LiveSyncCore::new_local(Arc::clone(&device.circle));
        let mut bus = core.bus().subscribe();
        core.start(
            &[CircleSpec {
                group_id_hex: hex::encode(ngid(device, &fx.group)),
                relays: vec![relay.url().to_owned()],
            }],
            &[],
        )
        .await
        .expect("starts");
        let _ = until_location(&mut bus, peer, latitude).await;
        let _ = core.stop().await;
    }
}

/// The manager dates what it seals by the wall clock it was opened on.
#[tokio::test(flavor = "multi_thread")]
async fn a_manager_reads_the_wall_clock_handed_in() {
    let (fx, _relay) = on_a_relay(1).await;
    let before = sealed_by(fx.admin(), &fx.group, 1.0).await;
    fx.admin().clocks.advance(Duration::from_millis(HOUR_MS));
    let after = sealed_by(fx.admin(), &fx.group, 1.0).await;
    let moved = after.created_at.as_secs() - before.created_at.as_secs();
    assert!(
        (3_600..3_700).contains(&moved),
        "the seal was not dated by it"
    );
}

/// A manager's session applies a peer's commit once its convergence clock is
/// stepped past the window, and not before.
#[tokio::test(flavor = "multi_thread")]
async fn a_manager_reads_the_convergence_clock_handed_in() {
    let (fx, relay) = on_a_relay(2).await;
    let (admin, bob) = (fx.admin(), &fx.members[1]);
    let made = admin
        .circle
        .update_circle_relays_driven(&fx.group, &[relay.url().to_owned(), ONE.to_owned()])
        .await
        .expect("the change is made");
    assert_eq!(made.status, EvolutionStatus::Confirmed);
    let commit = last_message(&relay);
    let from = epoch(bob, &fx.group);

    let _ = bob.circle.ingest_for_test(&commit).await.expect("taken in");
    bob.circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&fx.group));
    let _ = finishes(bob).await;
    assert_eq!(epoch(bob, &fx.group), from, "applied inside its window");

    let _ = settle(bob, &fx.group).await;
    assert_eq!(epoch(bob, &fx.group), from + 1, "not applied after it");
    assert_eq!(epoch(admin, &fx.group), from + 1);
}

/// A background wake's window is counted on the uptime handed in, from the
/// call that asked for the session, and a step made while that call waits
/// lands before it runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_manager_reads_the_uptime_handed_in_and_a_step_lands_while_it_waits() {
    for step in [Duration::ZERO, Duration::from_millis(HOUR_MS)] {
        let (fx, relay) = on_a_relay(1).await;
        let admin = fx.admin();
        let before = group_messages(&relay).len();
        let sends = BackgroundSends {
            permitted: true,
            window: Some(Duration::from_millis(HOUR_MS)),
            epoch: 0,
        };
        let hold = lands_while_waiting(admin.host(), admin.host().drive_background(sends), || {
            admin.clocks.advance(step);
        });
        let mut drive = hold.await.expect("a hold");
        let asked = drive
            .send_host_change(SendIntent::UpdateGroupData {
                group_id: fx.group.clone(),
                name: Some("renamed".to_owned()),
                description: None,
            })
            .await;
        assert!(asked.is_ok());
        drop(drive);
        let sent = group_messages(&relay).len() - before;
        assert_eq!(sent, usize::from(step.is_zero()));
    }
}

#[tokio::test(flavor = "multi_thread")]
#[should_panic(expected = "did not wait for the session")]
async fn a_call_that_does_not_wait_is_refused() {
    let member = CircleMember::new();
    lands_while_waiting(member.host(), std::future::ready(()), || ()).await;
}

/// The opener needs none of its clocks named: the default is a session of the
/// account it is given.
#[test]
fn a_manager_opens_with_no_clock_named() {
    let (keys, dir) = (Keys::generate(), tempfile::TempDir::new().unwrap());
    let opened = CircleManager::new_on_clocks_for_test(
        dir.path(),
        &keys,
        Arc::new(RelayManager::new()),
        Arc::default(),
        TestOpenOptions::default(),
    )
    .expect("opens");
    assert!(
        opened.host().identity_pubkey() == keys.public_key(),
        "whose"
    );
}

// ── Members and circles ──────────────────────────────────────────────────────

#[test]
fn temp_dirs_are_unique_and_removed() {
    let (one, two) = (unique_temp_dir("self"), unique_temp_dir("self"));
    assert_ne!(one, two);
    std::fs::create_dir_all(one.join("inner")).unwrap();
    cleanup_dir(&one);
    assert!(!one.exists());
    cleanup_dir(&two);
}

#[test]
fn a_nip42_signer_is_the_accounts() {
    let keys = Keys::generate();
    let (signer, _dir) = nip42_signer_of(&keys);
    assert!(signer.public_key() == keys.public_key(), "whose");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_minted_key_package_is_the_members_and_verifies() {
    let member = CircleMember::new();
    let event = create_key_package_event(member.host(), &member.keys, &[ONE.to_owned()]).await;
    assert_eq!(event.kind.as_u16(), 30443);
    assert!(event.verify().is_ok() && event.pubkey == member.keys.public_key());
}

/// Every member of a fixture stands in the same circle, reads the others, and
/// keeps doing so across a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_fixtures_members_share_a_circle_across_a_restart() {
    let (fx, relay) = on_a_relay(3).await;
    let mut expected: Vec<String> = fx.members.iter().map(CircleMember::pubkey_hex).collect();
    expected.sort();
    for member in &fx.members {
        let mut seen = roster(member, &fx.group);
        seen.sort();
        assert!(seen == expected, "a member's roster differs");
        assert!(
            ngid(member, &fx.group) == ngid(fx.admin(), &fx.group),
            "routing"
        );
        assert_eq!(epoch(member, &fx.group), epoch(fx.admin(), &fx.group));
    }
    assert!(!relay.url().is_empty());

    let (admin, mut others, group) = split(fx);
    assert_eq!(others.len(), 2);
    let bob = others.remove(0).reopen();
    let first = sealed_by(&admin, &group, 10.5).await;
    let second = sealed_by(&admin, &group, 11.5).await;
    let told = takes_in(&bob, &group, std::slice::from_ref(&first)).await;
    assert!(has_fix(&told, &admin, 10.5));
    assert!(!has_fix(&told, &admin, 11.5), "a fix nobody sealed");
    assert!(!has_fix(&told, &bob, 10.5), "a fix of another member's");
    assert!(stored_fix(&bob, &group, &admin, 10.5));
    assert!(!stored_fix(&bob, &group, &admin, 11.5));
    assert!(arrived_at(&bob, &group).is_some() && arrived_at(&admin, &group).is_none());
    assert!(reads(&bob, &second).await);
    assert!(!reads(&bob, &unopenable(&second, 0)).await);
    assert_eq!(group_messages(&relay).len(), 2);
}

/// A member may found a circle and be invited to another.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_may_be_in_two_circles() {
    let relay = ScriptedRelay::start();
    let fx = setup_circle_of(
        vec![CircleMember::running(), CircleMember::new()],
        &[relay.url()],
    )
    .await;
    let other = found_circle(&fx.members[1], &[fx.admin()], &[relay.url()]).await;
    assert!(other != fx.group, "one circle twice");
    assert_eq!(roster(fx.admin(), &other).len(), 2);
    assert_eq!(roster(fx.admin(), &fx.group).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_two_party_circle_is_the_one_its_welcome_opened() {
    let relay = ScriptedRelay::start();
    let pair = setup_two_party_group(&[relay.url()]).await;
    let wrap = &pair.bob_welcome_gift_wrap;
    assert!(wrap.kind == Kind::GiftWrap && wrap.verify().is_ok());
    assert!(
        ngid(&pair.bob, &pair.group_id) == pair.nostr_group_id,
        "routing"
    );
    let sealed = sealed_by(&pair.alice, &pair.group_id, 3.0).await;
    assert!(reads(&pair.bob, &sealed).await);
    assert_no_raw_mls_group_id_leak(&sealed, pair.group_id.as_slice(), &pair.nostr_group_id);
}

#[test]
#[should_panic(expected = "must NOT appear anywhere")]
fn a_raw_group_id_in_an_event_is_caught() {
    let (raw, routing) = ([7_u8; 32], [8_u8; 32]);
    let event = EventBuilder::new(Kind::MlsGroupMessage, hex::encode(raw))
        .tag(Tag::custom("h", [hex::encode(routing)]))
        .finalize(&Keys::generate())
        .unwrap();
    assert_no_raw_mls_group_id_leak(&event, &raw, &routing);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_epoch_is_advanced_to_the_target_and_no_further() {
    let fx = setup_circle(1, &[ONE]).await;
    let from = epoch(fx.admin(), &fx.group);
    let reached = advance_epoch_to_at_least(fx.admin(), &fx.group, from + 3, 5).await;
    assert_eq!(reached, from + 3);
    assert_eq!(epoch(fx.admin(), &fx.group), reached);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_halted_circle_is_read_so_after_the_open() {
    let (fx, _relay) = on_a_relay(1).await;
    let (admin, _, group) = split(fx);
    let halted = |member: &CircleMember| {
        member
            .host()
            .read_groups(|groups| groups.unrecoverable(&group))
    };
    assert_eq!(halted(&admin), Some(false));
    assert_eq!(halted(&admin.halted(&group)), Some(true));
}

#[test]
fn location_senders_names_only_who_sent_a_message() {
    let group = GroupId::new(vec![1; 32]);
    let received = GroupEvent::MessageReceived {
        group_id: group.clone(),
        message_id: MessageId::new([2; 32]),
        sender: MemberId::new([0xab; 32]),
        sender_leaf_index: None,
        epoch: cgka_traits::EpochId(1),
        payload: Vec::new(),
        retention: None,
        authority: None,
        encrypted_media_secret: None,
    };
    let other = GroupEvent::GroupUnrecoverable { group_id: group };
    assert_eq!(location_senders(&[other, received]), ["ab".repeat(32)]);
}

/// The notes answer from the member's own store until told to fail, and a
/// failing write writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn balky_notes_fail_when_told_and_keep_the_store_otherwise() {
    let (fx, _relay) = on_a_relay(1).await;
    let (admin, _, group) = split(fx);
    let closed = admin.closed();
    let notes = closed.balky_notes();
    let note = ChangeNote::AwaitsForeground;

    notes.refusing.store(true, Ordering::SeqCst);
    assert!(!notes.note(&group, note), "a refused write said it wrote");
    assert_eq!(notes.kept.stands(&group, note), Some(false));
    notes.refusing.store(false, Ordering::SeqCst);
    assert!(notes.note(&group, note));
    assert_eq!(notes.stands(&group, note), Some(true));
    notes.unreadable.store(true, Ordering::SeqCst);
    assert_eq!(notes.stands(&group, note), None, "an unreadable store said");
    assert_eq!(notes.kept.stands(&group, note), Some(true));
    notes.unreadable.store(false, Ordering::SeqCst);

    let host = closed.session_over(&notes).expect("the session opens");
    assert!(host.read_groups(|groups| groups.live_group_ids().contains(&group)));
    drop(host);
    let own = CircleStorage::new(&closed.dir.path().join(CIRCLES_DB_FILENAME), None).unwrap();
    assert_eq!(
        own.stands(&group, note),
        Some(true),
        "not the member's own store"
    );
}

// ── What a member does over a scripted relay ─────────────────────────────────

/// A commit no relay answered for is pending and recorded, holds what comes
/// in, and is confirmed by the resend the relay takes.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_no_relay_answered_for_is_pending_until_a_resend() {
    let (fx, relay) = on_a_relay(2).await;
    let (admin, bob) = (fx.admin(), &fx.members[1]);
    assert!(staged(admin, &fx.group).await.is_none());
    let pending = stage_relays(admin, &fx.group, &relay, &[relay.url(), ONE]).await;
    let records = records_of(admin, &fx.group).await;
    assert_eq!(records.len(), 1);
    assert!(
        records[0].message_id() == &pending.message_id,
        "whose record"
    );

    let fix = sealed_by(bob, &fx.group, 4.0).await;
    assert!(parks(admin, &fix).await, "inbound behind a commit is held");
    assert!(!parks(bob, &unopenable(&fix, 0)).await);

    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let _ = admin.circle.drive_foreground(0).await.expect("a drive");
    assert!(staged(admin, &fx.group).await.is_none());
    assert!(records_of(admin, &fx.group).await.is_empty());
    // The held envelope has a row under its own id, so its opening shows.
    let _ = settle(admin, &fx.group).await;
    assert!(
        state_of(admin, &fix) == Some(MessageState::Processed),
        "opened"
    );
}

/// A commit every relay refused is undone and leaves its row, which `staged`
/// does not show; a pass that stages nothing, and a location sealed, leave
/// the newest one where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_staged_and_undone_leaves_its_row() {
    let (fx, relay) = on_a_relay(2).await;
    let admin = fx.admin();
    let before = newest_commit_row(admin, &fx.group);
    let _ = settle(admin, &fx.group).await;
    let _ = sealed_by(admin, &fx.group, 3.0).await;
    assert_eq!(newest_commit_row(admin, &fx.group), before);

    relay.refuse(|event| event.kind == Kind::MlsGroupMessage);
    let asked = [relay.url().to_owned(), ONE.to_owned()];
    let made = admin
        .circle
        .update_circle_relays_driven(&fx.group, &asked)
        .await
        .expect("the change is asked for");
    assert!(made.status == EvolutionStatus::RolledBack, "undone");
    assert!(staged(admin, &fx.group).await.is_none());
    assert!(records_of(admin, &fx.group).await.is_empty());
    let undone = newest_commit_row(admin, &fx.group);
    assert!(undone > before, "the commit left no row");
    let _ = settle(admin, &fx.group).await;
    assert_eq!(newest_commit_row(admin, &fx.group), undone);
}

/// A repair a test asks for is made and confirmed on stepped clocks, and
/// declined when asked for again within a day of it by the system's: what a
/// test drives in place of a seam that made one at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_repair_asked_for_is_made_on_the_members_clocks() {
    let (fx, relay) = on_a_relay(2).await;
    let (admin, bob) = (fx.admin(), &fx.members[1]);
    let began = epoch(admin, &fx.group);
    let sent = group_messages(&relay).len();
    let now = u64::try_from(haven_core::util::unix_now_secs()).unwrap();
    let asked = |at| admin.circle.repair_epoch_rotation(&fx.group, at);
    // Past the day the circle's last epoch change is waited out for.
    let scheduled = asked(now + 25 * 3_600).await;
    assert!(matches!(scheduled, Ok(RepairOutcome::Scheduled)), "asked");
    admin.host().mark_caught_up(&fx.group);
    // MDK's quiet minute, then the jitter of at most half of one.
    for wait in [61, 31] {
        assert_eq!(group_messages(&relay).len(), sent, "made too early");
        admin.clocks.advance(Duration::from_secs(wait));
        let _ = admin.circle.drive_foreground(0).await.expect("a drive");
    }
    assert_eq!(group_messages(&relay).len(), sent + 1, "not one commit");
    assert!(staged(admin, &fx.group).await.is_none());
    assert_eq!(epoch(admin, &fx.group), began + 1);
    let _ = takes_in(bob, &fx.group, &[last_message(&relay)]).await;
    assert_eq!(epoch(bob, &fx.group), began + 1);

    let again = asked(now + 23 * 3_600).await;
    assert!(
        matches!(
            again,
            Ok(RepairOutcome::Skipped(SkipReason::RecentEpochChange))
        ),
        "made again within the day"
    );
}

/// A departure made due stands so until a full drive commits the eviction.
#[tokio::test(flavor = "multi_thread")]
async fn a_departure_made_due_is_evicted_by_the_next_full_drive() {
    let (fx, relay) = on_a_relay(3).await;
    let admin = fx.admin();
    assert_eq!(eviction_due_in(admin, &fx.group).await, None);
    let leave = leave_of(&fx, 2).await;
    assert!(leave.verify().is_ok());
    let sent = group_messages(&relay).len();
    make_a_departure_due(admin, &fx.group, &leave).await;
    assert_eq!(group_messages(&relay).len(), sent, "something was sent");
    assert_eq!(roster(admin, &fx.group).len(), 3);

    admin
        .circle
        .receive_state()
        .owe_advance(std::slice::from_ref(&fx.group));
    let _ = admin.circle.drive_foreground(0).await.expect("a drive");
    assert_eq!(roster(admin, &fx.group).len(), 2);
    assert_eq!(group_messages(&relay).len(), sent + 1);

    let evicted = [leave, last_message(&relay)];
    let _ = takes_in(&fx.members[1], &fx.group, &evicted).await;
    assert_eq!(roster(&fx.members[1], &fx.group).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disband_reaches_every_member_that_takes_it_in() {
    let (fx, relay) = on_a_relay(2).await;
    let (admin, bob) = (fx.admin(), &fx.members[1]);
    let commit = disband(admin, &fx.group, &relay).await;
    assert!(disbanded(admin, &fx.group) && !disbanded(bob, &fx.group));
    take_in_disband(bob, &fx.group, &commit).await;
    assert!(disbanded(bob, &fx.group));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_is_read_by_kind() {
    let relay = ScriptedRelay::start();
    let url = [relay.url().to_owned()];
    let keys = Keys::generate();
    let of = |kind| EventBuilder::new(kind, "").finalize(&keys).unwrap();
    let (wrap, message) = (of(Kind::GiftWrap), of(Kind::MlsGroupMessage));
    let client = vetting::connect(relay.url()).await.expect("connects");
    for event in [&wrap, &message] {
        assert_eq!(vetting::publish(&client, &url[0], event).await, Ok(()));
    }
    client.shutdown().await;
    assert!(gift_wraps(&relay) == [wrap], "the gift wrap");
    assert!(group_messages(&relay) == [message], "the group message");
}

/// Every member holds the admins `make_admins` and `co_admin` made.
#[tokio::test(flavor = "multi_thread")]
async fn admins_are_made_in_every_members_view() {
    let (fx, relay) = on_a_relay(3).await;
    let admins = |member: &CircleMember| {
        member
            .host()
            .read_groups(|groups| groups.admin_pubkeys(&fx.group))
            .expect("admins")
            .len()
    };
    let counts = || fx.members.iter().map(admins).collect::<Vec<_>>();
    assert_eq!(counts(), [1, 1, 1]);
    co_admin(&fx, &relay).await;
    assert_eq!(counts(), [2, 2, 2]);
    let (bob, carol) = (&fx.members[1], &fx.members[2]);
    make_admins(bob, &[fx.admin(), carol], &fx.group, &relay, &[carol]).await;
    assert_eq!(counts(), [3, 3, 3]);
}

/// `held` lists the members a removal set aside still holds the circle for.
#[tokio::test(flavor = "multi_thread")]
async fn held_lists_the_members_not_yet_taken_out() {
    let (fx, _relay) = on_a_relay(2).await;
    let (admin, bob) = (fx.admin(), &fx.members[1]);
    assert!(held(admin).is_empty());
    let target = MemberId::new(bob.keys.public_key().to_bytes());
    let notes = CircleStorage::new(&admin.dir.path().join(CIRCLES_DB_FILENAME), None).unwrap();
    assert!(notes.keep_removal_targets(&fx.group, std::slice::from_ref(&target), 1, 0));
    assert!(held(admin) == [bob.pubkey_hex()], "bob is held");
    assert!(notes.take_out_removal_targets(&fx.group, &[target], 2, None));
    assert!(held(admin).is_empty());
    let rows: i64 = store(admin)
        .query_row("SELECT COUNT(*) FROM circles", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

// ── Events nothing opens ─────────────────────────────────────────────────────

/// An unopenable envelope is a genuine event to the circle's tag, and the
/// engine defers it.
#[tokio::test(flavor = "multi_thread")]
async fn an_unopenable_event_verifies_and_is_deferred() {
    let (fx, _relay) = on_a_relay(2).await;
    let bob = &fx.members[1];
    let like = sealed_by(fx.admin(), &fx.group, 5.0).await;
    let at = Timestamp::from(like.created_at.as_secs() - 60);
    let made = [
        unopenable(&like, 1),
        unopenable(&like, 2),
        unopenable_at(&like, 1, at),
    ];
    assert!(made[2].created_at == at, "dated as asked");
    for (index, event) in made.iter().enumerate() {
        assert!(event.verify().is_ok() && event.kind == like.kind);
        assert!(event.tags == like.tags && event.pubkey != like.pubkey);
        assert!(made[..index].iter().all(|other| other.id != event.id));
        assert!(state_of(bob, event).is_none());
        let _ = bob.circle.ingest_for_test(event).await.expect("taken in");
        assert!(
            state_of(bob, event) == Some(MessageState::PeelDeferred),
            "deferred"
        );
    }
    assert!(reads(bob, &like).await);
    // Opened at the first try, so there is no row under the envelope's id.
    assert!(state_of(bob, &like).is_none());
}

/// Once the store of deferred events is full the next one leaves no row, and
/// what the circle can open is still read.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_deferral_store_refuses_and_the_circle_still_reads() {
    let (fx, _relay) = on_a_relay(2).await;
    let bob = &fx.members[1];
    let like = sealed_by(fx.admin(), &fx.group, 5.0).await;
    assert_eq!(deferred_bytes(bob, &fx.group), 0);
    let refused = fill_the_deferral_store(bob, &fx.group, &like).await;
    assert!(refused.verify().is_ok() && state_of(bob, &refused).is_none());
    let kept = deferred_bytes(bob, &fx.group);
    let cap = MAX_PEEL_DEFERRED_BYTES_PER_GROUP;
    assert!((cap - 2 * 1024 * 1024..=cap).contains(&kept), "not full");
    assert!(reads(bob, &sealed_by(fx.admin(), &fx.group, 6.0).await).await);
}

#[test]
fn every_stranded_name_carries_the_canary() {
    for name in [ONE, TWO, THREE] {
        assert!(name.contains(CANARY));
    }
}

// ── Signals ──────────────────────────────────────────────────────────────────

fn location(sender: &CircleMember, latitude: f64) -> LiveSyncEvent {
    LiveSyncEvent::Location {
        nostr_group_id: vec![0; 32],
        sender_pubkey: sender.pubkey_hex(),
        content: LocationMessage::new(latitude, 0.0).to_string().unwrap(),
        event_created_at_secs: 0,
    }
}

/// The sentinel wait returns what came before the sentinel too, and is not
/// ended by another sender's fix nor another place.
#[tokio::test]
async fn a_sentinel_wait_ends_on_its_own_sentinel() {
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    let (tx, mut rx) = tokio::sync::broadcast::channel(8);
    for event in [
        location(&bob, 1.0),
        location(&alice, 2.0),
        location(&alice, 1.0),
        location(&alice, 1.0),
    ] {
        assert!(tx.send(event).is_ok());
    }
    assert_eq!(until_location(&mut rx, &alice, 1.0).await.len(), 3);
    assert_eq!(rx.len(), 1);
}

#[tokio::test]
#[should_panic(expected = "the bus dropped events")]
async fn a_sentinel_wait_that_missed_something_fails() {
    let alice = CircleMember::new();
    let (tx, mut rx) = tokio::sync::broadcast::channel(1);
    for _ in 0..2 {
        assert!(tx.send(location(&alice, 1.0)).is_ok());
    }
    let _ = until_location(&mut rx, &alice, 1.0).await;
}

#[tokio::test]
#[should_panic(expected = "the bus closed")]
async fn a_sentinel_wait_on_a_closed_bus_fails() {
    let (tx, mut rx) = tokio::sync::broadcast::channel(1);
    drop(tx);
    let _ = until_location(&mut rx, &CircleMember::new(), 1.0).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "the answer never came")]
async fn a_signal_that_never_comes_fails_by_name() {
    within("the answer", std::future::pending::<()>()).await;
}

/// Over a live session: by the time the sentinel is handed on, a location sent
/// before it has been on the bus and an envelope nothing opens has its
/// deferred row; and a gift wrap is handed on under its own id.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_sentinel_comes_after_what_was_sent_before_it() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let (relay, url) = vetting::local_relay(LocalRelay::builder()).await;
    let members = vec![CircleMember::new(), CircleMember::running()];
    let fx = setup_circle_of(members, &[&url]).await;
    let (alice, bob) = (fx.admin(), &fx.members[1]);
    let core = LiveSyncCore::new_local(Arc::clone(&bob.circle));
    let mut bus = core.bus().subscribe();
    core.start(
        &[CircleSpec {
            group_id_hex: hex::encode(ngid(bob, &fx.group)),
            relays: vec![url.clone()],
        }],
        std::slice::from_ref(&url),
    )
    .await
    .expect("starts");
    let caught_up = || bob.host().is_caught_up(&fx.group);
    within("the backlog's end", core.settles_until_for_test(caught_up)).await;

    let opaque = unopenable(&sealed_by(alice, &fx.group, 1.0).await, 1);
    assert!(relay.add_event(opaque.clone()).await.is_ok());
    let _ = sealed_by(alice, &fx.group, 2.0).await;
    let said = until_location(&mut bus, alice, 2.0).await;
    assert!(said.iter().any(|event| matches!(
        event,
        LiveSyncEvent::Location { content, .. } if is_at(content, 1.0)
    )));
    assert!(
        state_of(bob, &opaque) == Some(MessageState::PeelDeferred),
        "deferred"
    );

    let carol = CircleMember::new();
    let created = carol
        .circle
        .create_circle(
            &carol.keys,
            vec![invitable(bob).await],
            &CircleConfig::new("Another").with_relays([url.clone()]),
        )
        .await
        .expect("the circle is created");
    let wrap = &created.welcome_events[0].event;
    assert!(relay.add_event(wrap.clone()).await.is_ok());
    let said = until_welcome(&mut bus, &wrap.id).await;
    assert!(matches!(said.last(), Some(LiveSyncEvent::Welcome { .. })));
    let _ = core.stop().await;
}

#[test]
fn an_event_is_dated_by_the_test() {
    let keys = Keys::generate();
    let at = Timestamp::from(1_700_000_000);
    let event = signed_at(EventBuilder::new(Kind::TextNote, "x"), &keys, at);
    assert!(event.created_at == at && event.pubkey == keys.public_key());
    assert!(event.verify().is_ok());
}

// ── KeyPackages the product never mints ──────────────────────────────────────

mod twins {
    use super::*;
    use openmls::prelude::tls_codec::Deserialize as _;
    use openmls::prelude::{
        ExtensionType, KeyPackage, KeyPackageIn, MlsMessageBodyIn, MlsMessageIn, OpenMlsProvider,
        ProtocolVersion,
    };
    use openmls_rust_crypto::OpenMlsRustCrypto;

    fn read(bytes: &[u8]) -> KeyPackageIn {
        match MlsMessageIn::tls_deserialize_exact(bytes)
            .expect("framed")
            .extract()
        {
            MlsMessageBodyIn::KeyPackage(package) => package,
            _ => panic!("not a KeyPackage"),
        }
    }

    fn valid(bytes: &[u8]) -> KeyPackage {
        read(bytes)
            .validate(
                OpenMlsRustCrypto::default().crypto(),
                ProtocolVersion::Mls10,
            )
            .expect("validates")
    }

    async fn template() -> (CircleMember, Vec<u8>) {
        let member = CircleMember::new();
        let event = create_key_package_event(member.host(), &member.keys, &[ONE.to_owned()]).await;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&event.content)
            .expect("base64");
        (member, bytes)
    }

    const AS_IT_IS: Twin = Twin {
        lifetime: None,
        last_resort: true,
        without_component: None,
    };

    #[tokio::test(flavor = "multi_thread")]
    async fn a_twin_differs_from_its_template_only_as_asked() {
        let (member, bytes) = template().await;
        let original = valid(&bytes);
        assert!(original.last_resort());

        let same = mint_unowned_like(&bytes, &member.keys, AS_IT_IS);
        let twin = valid(&same.bytes);
        assert!(twin.last_resort() && twin.life_time() == original.life_time());
        assert!(
            twin.leaf_node().credential() == original.leaf_node().credential(),
            "account"
        );
        assert!(
            twin.leaf_node().signature_key() != original.leaf_node().signature_key(),
            "key"
        );
        assert!(
            twin.leaf_node().signature_key().as_slice() != member.keys.public_key().to_bytes(),
            "separate"
        );
        let reference = twin
            .hash_ref(OpenMlsRustCrypto::default().crypto())
            .expect("a reference");
        assert!(
            same.key_package_ref == reference.as_slice(),
            "its reference"
        );

        let single_use = Twin {
            last_resort: false,
            ..AS_IT_IS
        };
        assert!(!valid(&mint_unowned_like(&bytes, &member.keys, single_use).bytes).last_resort());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_expired_twin_is_past_its_lifetime() {
        let (member, bytes) = template().await;
        let expired = Twin {
            lifetime: Some(expired_lifetime()),
            ..AS_IT_IS
        };
        let minted = mint_unowned_like(&bytes, &member.keys, expired);
        let twin = read(&minted.bytes);
        let now = u64::try_from(haven_core::util::unix_now_secs()).unwrap();
        let lifetime = expired_lifetime();
        assert!(lifetime.not_after() < now && lifetime.not_before() < lifetime.not_after());
        assert!(
            twin.validate(
                OpenMlsRustCrypto::default().crypto(),
                ProtocolVersion::Mls10
            )
            .is_err(),
            "an expired twin validates"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_twin_without_a_component_does_not_list_it() {
        use cgka_traits::app_components::{decode_components_list, APP_COMPONENTS_COMPONENT_ID};
        const DROPPED: u16 = 0x800c;
        let (member, bytes) = template().await;
        let lists = |bytes: &[u8]| {
            let package = valid(bytes);
            let dictionary = package
                .leaf_node()
                .extensions()
                .app_data_dictionary()
                .expect("a dictionary")
                .dictionary()
                .clone();
            decode_components_list(dictionary.get(&APP_COMPONENTS_COMPONENT_ID).unwrap())
                .unwrap()
                .contains(&DROPPED)
        };
        assert!(lists(&bytes));
        let without = Twin {
            without_component: Some(DROPPED),
            ..AS_IT_IS
        };
        assert!(!lists(
            &mint_unowned_like(&bytes, &member.keys, without).bytes
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_owned_twins_private_half_is_in_the_providers_store() {
        let (member, bytes) = template().await;
        let provider = OpenMlsRustCrypto::default();
        let _ = mint_like(&provider, &bytes, &member.keys, AS_IT_IS);
        assert!(!provider.storage().values.read().unwrap().is_empty());
    }

    #[test]
    fn a_pre_migration_package_binds_its_account_with_the_old_proof() {
        let package = valid(&pre_migration(&Keys::generate()));
        let extensions = package.leaf_node().extensions();
        assert!(extensions.contains(ExtensionType::Unknown(0xF2F1)));
        assert!(extensions.app_data_dictionary().is_none());
    }
}

// ── The NIP-77 endpoint ──────────────────────────────────────────────────────

mod neg {
    use super::*;
    use tokio_tungstenite::tungstenite::Message;

    /// A bare client of the endpoint, over its own socket.
    struct Socket(tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>);

    impl Socket {
        async fn open(wire: &NegWire) -> Self {
            let tcp = tokio::net::TcpStream::connect(wire.url.trim_start_matches("ws://"))
                .await
                .expect("connects");
            let (socket, _) = tokio_tungstenite::client_async(wire.url.as_str(), tcp)
                .await
                .expect("a handshake");
            Self(socket)
        }

        async fn says(&mut self, frame: serde_json::Value) {
            self.0
                .send(Message::text(frame.to_string()))
                .await
                .expect("sent");
        }

        async fn hears(&mut self) -> Vec<serde_json::Value> {
            within("a frame", async {
                loop {
                    if let Message::Text(text) = self.0.next().await.expect("open").expect("read") {
                        return serde_json::from_str(text.as_str()).expect("a frame");
                    }
                }
            })
            .await
        }
    }

    /// Yields until `holds`, which another task of this test makes true.
    async fn until(what: &str, holds: impl Fn() -> bool + Send + Sync) {
        within(what, async {
            while !holds() {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    async fn a_wire(policy: NegPolicy) -> (NegWire, LocalRelay, Event) {
        let (relay, url) = vetting::local_relay(LocalRelay::builder()).await;
        let event = EventBuilder::new(Kind::TextNote, "genuine")
            .finalize(&Keys::generate())
            .unwrap();
        assert!(relay.add_event(event.clone()).await.is_ok());
        (NegWire::in_front_of(&url, policy).await, relay, event)
    }

    #[tokio::test]
    async fn a_neg_open_is_answered_as_the_policy_says() {
        let (wire, _relay, event) = a_wire(NegPolicy::Notice("no such verb".into())).await;
        let mut socket = Socket::open(&wire).await;
        let id = event.id.to_bytes();
        // The empty set: version 1 and nothing.
        let open =
            |sub: &str| serde_json::json!(["NEG-OPEN", sub, {"kinds": [1]}, id_list_message(&[])]);

        socket.says(open("a")).await;
        assert_eq!(socket.hears().await, ["NOTICE", "no such verb"]);
        wire.set_policy(NegPolicy::NegErr("blocked".into()));
        socket.says(open("b")).await;
        assert_eq!(socket.hears().await, ["NEG-ERR", "b", "blocked"]);
        wire.set_policy(NegPolicy::Answer(vec![id]));
        socket.says(open("c")).await;
        let answer = socket.hears().await;
        assert_eq!(answer[..2], ["NEG-MSG", "c"]);
        assert!(answer[2].as_str().unwrap().ends_with(&event.id.to_hex()));
        wire.set_policy(NegPolicy::Forward);
        socket.says(open("d")).await;
        let answer = socket.hears().await;
        assert_eq!(answer[..2], ["NEG-MSG", "d"]);
        // Swallowed: the next thing heard answers the REQ after it.
        wire.set_policy(NegPolicy::Silent);
        socket.says(open("e")).await;
        socket
            .says(serde_json::json!(["REQ", "f", {"kinds": [9]}]))
            .await;
        assert_eq!(socket.hears().await, ["EOSE", "f"]);

        assert_eq!(wire.frames_of(Dir::ToRelay, "NEG-OPEN").len(), 5);
        assert_eq!(wire.frames_of(Dir::ToClient, "NEG-MSG").len(), 2);
        assert_eq!(wire.frames_of(Dir::ToRelay, "NEG-MSG").len(), 0);
        let first = &wire.frames()[0];
        assert_eq!((first.conn, first.dir), (0, Dir::ToRelay));
        assert_eq!(first.verb().as_deref(), Some("NEG-OPEN"));
        assert_eq!(first.json().unwrap()[1], "a");
    }

    #[tokio::test]
    async fn an_event_is_forged_and_an_answers_end_held_or_withheld_as_told() {
        let (wire, _relay, event) = a_wire(NegPolicy::Forward).await;
        let mut socket = Socket::open(&wire).await;
        let by_id = |sub: &str| serde_json::json!(["REQ", sub, {"ids": [event.id.to_hex()]}]);
        let served = |frame: &[serde_json::Value]| {
            serde_json::from_value::<Event>(frame[2].clone()).expect("an event")
        };

        let release = wire.hold_by_id_answer_end(1);
        socket.says(by_id("a")).await;
        assert!(served(&socket.hears().await).verify().is_ok());
        socket
            .says(serde_json::json!(["REQ", "b", {"kinds": [9]}]))
            .await;
        assert_eq!(socket.hears().await, ["EOSE", "b"], "the end was not held");
        release.send_replace(true);
        assert_eq!(socket.hears().await, ["EOSE", "a"]);

        wire.forge(&[event.id.to_hex()]);
        wire.leave_by_id_answers_unfinished();
        socket.says(by_id("c")).await;
        let forged = served(&socket.hears().await);
        assert!(forged.id == event.id && forged.verify().is_err());
        socket
            .says(serde_json::json!(["REQ", "d", {"kinds": [9]}]))
            .await;
        assert_eq!(socket.hears().await, ["EOSE", "d"], "the answer finished");
    }

    #[tokio::test]
    async fn connections_are_counted_held_and_seen_to_close() {
        let (wire, _relay, _event) = a_wire(NegPolicy::Forward).await;
        assert_eq!((wire.connections(), wire.held()), (0, 0));
        let first = Socket::open(&wire).await;
        assert_eq!(wire.connections(), 1);
        wire.hold_new_connections();
        let mut second = Box::pin(Socket::open(&wire));
        assert!(futures::poll!(second.as_mut()).is_pending());
        within("the held connection", async {
            while wire.held() == 0 {
                assert!(
                    futures::poll!(second.as_mut()).is_pending(),
                    "it was served"
                );
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(wire.connections(), 2);
        assert!(
            futures::poll!(second.as_mut()).is_pending(),
            "it was served"
        );
        wire.release_connections();
        let _second = within("the released handshake", second).await;
        assert_eq!(wire.held(), 0);
        assert!(wire.closed_conns().is_empty());
        drop(first);
        until("the close", || wire.closed_conns() == [0]).await;
    }
}

// ── The relay-pool probes ────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_passes_an_open_relay_and_fails_one_that_asks_or_refuses() {
    use vetting::{connect, local_relay, probe_read_without_auth, publish, read_back};
    let note = EventBuilder::new(Kind::TextNote, "probe")
        .finalize(&Keys::generate())
        .unwrap();
    let filter = || Filter::new().id(note.id);

    let (_open, url) = local_relay(LocalRelay::builder()).await;
    let client = connect(&url).await.expect("connects");
    assert!(probe_read_without_auth(&client, &url, filter())
        .await
        .is_pass());
    assert!(read_back(&client, &url, &note, filter()).await.is_fail());
    assert_eq!(publish(&client, &url, &note).await, Ok(()));
    let served = read_back(&client, &url, &note, filter()).await;
    assert_eq!(served.cell(), "pass");
    client.shutdown().await;

    let asks = LocalRelay::builder().nip42(LocalRelayBuilderNip42::read());
    let (_asks, url) = local_relay(asks).await;
    let client = connect(&url).await.expect("connects");
    let asked = probe_read_without_auth(&client, &url, filter()).await;
    assert!(asked.is_fail() && asked.cell().contains("AUTH"));
    client.shutdown().await;

    let closed = LocalRelay::builder().write_policy(vetting::RefuseEveryWrite);
    let (_closed, url) = local_relay(closed).await;
    let client = connect(&url).await.expect("connects");
    let refused = publish(&client, &url, &note).await.expect_err("refused");
    assert!(refused.is_fail() && refused.cell().contains("restricted"));
    client.shutdown().await;

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("ws://{}", port.local_addr().unwrap());
    drop(port);
    assert!(connect(&dead).await.is_err());
    assert!(!vetting::Verdict::Unknown(String::new()).is_pass());
}

#[test]
fn a_relays_text_is_cut_and_stripped_for_the_table() {
    assert_eq!(vetting::relay_text("a|b`c\n[d]<e>"), "abcde");
    assert_eq!(vetting::relay_text(&"x".repeat(500)).len(), 80);
}

// ── The log capture ──────────────────────────────────────────────────────────

/// A line logged in the window is captured with its target and level, one
/// logged before it is not, and only this crate's survive the narrowing.
#[tokio::test]
async fn a_line_logged_in_the_window_is_captured() {
    let _ = capture_haven_log_here(async { log::info!(target: "haven_core::self", "early") }).await;
    let body = async {
        log::warn!(target: "haven_core::self", "planted");
        log::debug!(target: "a_dependency", "planted too");
    };
    let lines = capture_haven_log_here(body).await;
    let said: Vec<_> = lines
        .iter()
        .map(|line| (line.level, line.target.as_str(), line.message.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            (log::Level::Warn, "haven_core::self", "planted"),
            (log::Level::Debug, "a_dependency", "planted too"),
        ]
    );
    let own = haven_core_lines(&lines);
    assert_eq!(own.len(), 1);
    assert_some_line_from(&own, "haven_core::self");
}

/// The capture of this thread leaves another thread's lines out, which the
/// process-wide one has.
#[tokio::test]
async fn another_threads_line_is_only_in_the_process_wide_capture() {
    let elsewhere = || async {
        std::thread::spawn(|| log::warn!(target: "haven_core::self", "from elsewhere"))
            .join()
            .unwrap();
    };
    let has = |lines: &[LogLine]| lines.iter().any(|line| line.message == "from elsewhere");
    assert!(has(&capture_haven_log(elsewhere()).await));
    assert!(!has(&capture_haven_log_here(elsewhere()).await));
}

#[tokio::test(flavor = "multi_thread")]
#[should_panic(expected = "runs the body on other threads too")]
async fn the_thread_capture_refuses_a_multi_thread_runtime() {
    let _ = capture_haven_log_here(async {}).await;
}

mod log_capture_self_tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use nostr::prelude::PublicKey;

    fn line(target: &str, message: &str) -> LogLine {
        LogLine {
            level: log::Level::Debug,
            target: target.to_owned(),
            message: message.to_owned(),
            thread: std::thread::current().id(),
        }
    }

    const NEEDLE_HEX: &str = "e1d9e8e1e35d8a5a1a1dbe6d3e0aa1b9f5f0f2a3b4c5d6e7f8091a2b3c4d5e6f";

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_the_literal_value() {
        assert_no_needles(
            &[line("haven_core::x", &format!("leaked {NEEDLE_HEX}"))],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_an_upper_case_recasing() {
        assert_no_needles(
            &[line(
                "haven_core::x",
                &format!("leaked {}", NEEDLE_HEX.to_uppercase()),
            )],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_an_eight_char_prefix() {
        assert_no_needles(
            &[line("haven_core::x", &format!("evt={}", &NEEDLE_HEX[..8]))],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_a_sixteen_char_prefix() {
        assert_no_needles(
            &[line(
                "haven_core::x",
                &format!("group={}", &NEEDLE_HEX[..16]),
            )],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_a_base64_encoding_of_a_hex_needle() {
        // Computed with the SAME encoder `needle_forms` uses internally, not
        // hand-derived, so this proves the conversion is wired in rather than
        // asserting a string this test happened to get right by hand.
        let bytes = hex::decode(NEEDLE_HEX).expect("test vector is hex");
        let leaked = STANDARD.encode(&bytes);
        assert_no_needles(
            &[line("haven_core::x", &format!("leaked: {leaked}"))],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_an_npub_encoding_of_a_hex_needle() {
        let npub = PublicKey::parse(NEEDLE_HEX)
            .expect("test vector is a valid pubkey")
            .to_bech32()
            .expect("encodes as npub");
        assert_no_needles(
            &[line("haven_core::x", &format!("peer {npub} connected"))],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "carries")]
    fn catches_a_debug_byte_slice_rendering_of_a_hex_needle() {
        // The shape `{:?}` on a `[u8; 32]`, a `GroupId` or a `Vec<u8>` prints —
        // which is what a group id, an event id and a key all are in this crate
        // before anyone hex-encodes them. Built with the same `{:?}` the leak
        // would use rather than hand-written, so it proves the form is wired in.
        let bytes = hex::decode(NEEDLE_HEX).expect("test vector is hex");
        assert_no_needles(
            &[line("haven_core::x", &format!("group {bytes:?} advanced"))],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    fn passes_when_the_needle_never_appears() {
        // Must not panic — the anti-vacuity half of these tests: a helper that
        // flagged everything would "catch" every case above for the wrong
        // reason.
        assert_no_needles(
            &[line("haven_core::x", "nothing sensitive here")],
            &[NEEDLE_HEX],
        );
    }

    #[test]
    #[should_panic(expected = "asserts nothing")]
    fn rejects_an_empty_needle_list() {
        assert_no_needles(&[line("haven_core::x", "anything")], &[]);
    }

    #[test]
    #[should_panic(expected = "too short")]
    fn rejects_a_needle_shorter_than_four_chars() {
        assert_no_needles(&[line("haven_core::x", "abc")], &["abc"]);
    }

    #[test]
    #[should_panic(expected = "no captured line came from")]
    fn assert_some_line_from_fails_on_an_empty_capture() {
        assert_some_line_from(&[], "haven_core::relay");
    }

    #[test]
    fn assert_some_line_from_passes_when_a_matching_target_exists() {
        assert_some_line_from(
            &[line("haven_core::relay::live_sync", "ok")],
            "haven_core::relay",
        );
    }
}
