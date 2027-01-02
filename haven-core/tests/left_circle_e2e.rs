//! A circle that has ended on this device leaves no MLS state behind: its
//! leave forgets the group through MDK's `forget_group_local`, and so does
//! the sweep at the next open for a group a dead process left with no
//! circle. A disbanded group is never forgotten, and neither is one a
//! re-invite held unanswered may still need.
//!
//! Real MDK engines over `SQLCipher` stores. Every relay, the invitees'
//! inboxes among them, is a loopback one.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cgka_traits::app_components::{
    encode_nostr_routing_v1, AppComponentData, NostrRoutingV1,
    GROUP_MESSAGE_RETENTION_COMPONENT_ID, NOSTR_ROUTING_COMPONENT_ID,
};
use cgka_traits::engine::CreateGroupRequest;
use haven_core::circle::{
    set_location_relays_for_test, DriveHold, MemberKeyPackage, RepairOutcome, SkipReason,
};
use haven_core::circle::{CircleEngineState, CircleError, DirectoryReconcile, DirectoryTier};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::owns_event;
use haven_core::nostr::mls::storage::{
    delete_openmls_group_state_for_test, openmls_group_keys_for_test,
    restore_openmls_group_state_for_test, stash_openmls_group_state_for_test,
    ungrouped_openmls_labels_for_test as ungrouped,
};
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{EvolutionStatus, LeaveStatus, LocationSeal, LEAVE_BOUND_MS};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::RelayManager;
use nostr::nips::nip59::{extract_rumor, GiftWrapBuilder};
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, FinalizeEvent as _, FinalizeUnsignedEvent as _, Keys,
    RelayUrl,
};
use tokio::sync::watch;

use helpers::drive::{
    disband, disbanded, epoch, eviction_due_in, gift_wraps, group_messages, reads, records_of,
    roster, sealed_by, stage_relays, staged, takes_in, HOUR_MS,
};
use helpers::removals::store;
use helpers::stranded::{co_admin, mls_db, split};
use helpers::{found_circle, invitable, joins, setup_circle, CircleFixture, CircleMember};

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

/// Whether the engine of `member` still holds anything of `group`.
fn holds(member: &CircleMember, group: &GroupId) -> bool {
    member.host().read_groups(|groups| {
        groups.stored_record(group).is_some() || groups.live_group_ids().contains(group)
    })
}

/// Whether `member`'s circle store lists `group`, whatever its engine holds.
fn listed(member: &CircleMember, group: &GroupId) -> bool {
    member
        .circle
        .get_circles()
        .expect("read")
        .iter()
        .any(|kept| &kept.circle.mls_group_id == group)
}

fn removed(member: &CircleMember, group: &GroupId) -> bool {
    member.host().read_groups(|groups| groups.removed(group))
}

fn quarantined(member: &CircleMember, group: &GroupId) -> bool {
    member
        .host()
        .read_groups(|groups| groups.quarantined_group_ids().contains(group))
}

/// Whether `member`'s engine holds a request to leave `group`.
async fn leave_asked(member: &CircleMember, group: &GroupId) -> bool {
    member
        .host()
        .reading()
        .await
        .expect("the session reads")
        .leave_in_progress(group)
        .unwrap_or_else(|_| panic!("the request is read"))
}

/// How many replacement offers `member`'s engine holds for `group`.
async fn offers_held(member: &CircleMember, group: &GroupId) -> usize {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(None, |rt| rt.pending_group_rejoins_for(group))
        .unwrap_or_else(|_| panic!("the offers are read"))
        .len()
}

/// Whether a location asked of `member` for `group` now is sealed.
async fn seals(member: &CircleMember, group: &GroupId) -> bool {
    let fix = LocationMessage::new(48.85, 2.35);
    let sealed = member
        .circle
        .seal_location_driven(group, &fix, DriveMode::Full, 0)
        .await;
    matches!(sealed, Ok(outcome) if matches!(outcome.seal, LocationSeal::Sealed { .. }))
}

/// Forgets `group` in `member`'s engine as a leave's end does, and leaves its
/// row: what a process that died between the two leaves.
async fn forgets_only(member: &CircleMember, group: &GroupId) {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .forget_group_local(member.circle.receive_state(), group)
        .expect("the group is forgotten");
}

/// Runs `look` on `member`'s closed MLS store; `member` comes back reopened.
fn in_the_closed_store(
    member: CircleMember,
    look: impl FnOnce(&std::path::Path, &storage_sqlite::SqlCipherKey),
) -> CircleMember {
    let member = member.closed();
    let (db, key) = mls_db(member.dir.path());
    look(&db, &key);
    member.opened()
}

/// How many groups `OpenMLS` keeps state of in `member`'s closed MLS store.
fn openmls_groups(member: CircleMember) -> usize {
    let mut groups = None;
    let _ = in_the_closed_store(member, |db, key| {
        groups = Some(
            openmls_group_keys_for_test(db, key)
                .expect("the closed store is read")
                .len(),
        );
    });
    groups.expect("the store was looked at")
}

/// A fresh `KeyPackage` of `member`'s as an inviter fetches it, its inbox on
/// `relay`.
async fn package_of(member: &CircleMember, relay: &ScriptedRelay) -> MemberKeyPackage {
    let mut package = invitable(member).await;
    package.inbox_relays = vec![relay.url().to_owned()];
    package
}

/// `admin` removes `member` from `group`, `relay` acknowledging it; the
/// removal commit is handed back.
async fn removal_of(
    admin: &CircleMember,
    group: &GroupId,
    member: &CircleMember,
    relay: &ScriptedRelay,
) -> Event {
    relay.on_publish(|_| Verdict::Keep);
    let removed = admin
        .circle
        .remove_members_driven(group, &[member.pubkey_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(
        removed.status,
        EvolutionStatus::Confirmed,
        "premise: the removal is applied",
    );
    group_messages(relay)
        .pop()
        .expect("premise: the removal was sent")
}

/// `admin` invites `member` to `group`, `relay` acknowledging the invite and
/// its Welcome, whose gift wrap is handed back.
async fn invite_of(
    admin: &CircleMember,
    group: &GroupId,
    member: &CircleMember,
    relay: &ScriptedRelay,
) -> Event {
    relay.on_publish(|_| Verdict::Keep);
    let package = package_of(member, relay).await;
    let before = gift_wraps(relay).len();
    let _ = admin
        .circle
        .add_members_driven(group, &[package])
        .await
        .expect("the invite is made");
    gift_wraps(relay)
        .split_off(before)
        .pop()
        .expect("premise: the Welcome was sent")
}

/// `member` holds the invitation `welcome` carries, unanswered.
async fn holds_invitation(member: &CircleMember, welcome: &Event) {
    member
        .circle
        .process_gift_wrapped_invitation(&member.keys, welcome)
        .await
        .expect("the invitation is held");
}

/// `member` presses Leave on `group`, whose one relay, `relay`, takes its
/// proposal and never answers, from here on. The proposal is handed back.
async fn leave_pressed(relay: &ScriptedRelay, member: &CircleMember, group: &GroupId) -> Event {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&sent);
    relay.on_publish(move |event| {
        log.lock().expect("the log").push(event.clone());
        Verdict::HangUp
    });
    let pressed = member
        .circle
        .leave_circle_driven(group, 0)
        .await
        .expect("the leave is accepted");
    assert_ne!(pressed.status, LeaveStatus::Completed, "premise");
    let last = sent.lock().expect("the log").pop();
    last.expect("premise: the proposal was sent")
}

/// `member`'s leave of `group`, pressed at 0, is carried on by the app in
/// front at `now_ms`.
async fn leave_carried_on(member: &CircleMember, group: &GroupId, now_ms: u64) -> LeaveStatus {
    member
        .circle
        .resume_leave_driven(group, now_ms, DriveHold::Foreground)
        .await
        .expect("the leave carries on")
        .status
}

/// A leave that ends at its bound, and the last member's leave of a circle
/// nobody else is in, each forget the circle's MLS group: the engine holds
/// nothing of it, its leave request and its records are gone, and the store
/// keeps no `OpenMLS` state of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_left_circle_leaves_no_mls_state_behind() {
    let _dials = NoOtherDial::armed().await;
    // A leave nobody commits, ended at its bound.
    let relay = ScriptedRelay::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let proposal = leave_pressed(&relay, &member, &group).await;
    assert!(
        owns_event(&proposal.id, proposal.kind) && leave_asked(&member, &group).await,
        "premise: the leave's proposal stands under its record",
    );
    assert_eq!(
        leave_carried_on(&member, &group, LEAVE_BOUND_MS).await,
        LeaveStatus::Completed
    );
    assert!(
        !holds(&member, &group),
        "a circle left at its bound kept its MLS group",
    );
    assert!(
        records_of(&member, &group).await.is_empty() && !owns_event(&proposal.id, proposal.kind),
        "a left circle's leave record outlived it",
    );
    assert!(
        !leave_asked(&member, &group).await,
        "a left circle's leave request outlived it",
    );
    assert_eq!(
        openmls_groups(member),
        0,
        "a left circle's OpenMLS state stayed on the device"
    );

    // The last member, abandoning the circle.
    let (admin, _, group) = split(setup_circle(1, &[relay.url()]).await);
    let left = admin
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the leave runs");
    assert_eq!(left.status, LeaveStatus::Completed);
    assert!(
        !holds(&admin, &group),
        "an abandoned circle kept its MLS group",
    );
    assert_eq!(
        openmls_groups(admin),
        0,
        "an abandoned circle's OpenMLS state stayed"
    );
}

/// A circle MDK holds unrecoverable can send nothing — the engine refuses
/// every outbound intent on a halted group — so no proposal and no admin
/// hand-over can ever leave for it. Its leave ends at once on this device,
/// as one at its bound does, for an admin and for a member alike: the leave
/// succeeds, the circle's row is gone, its MLS group is forgotten, and
/// nothing is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_an_unrecoverable_circle_ends_at_once_and_sends_nothing() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let leavers = [admin.halted(&group), others.remove(0).halted(&group)];
    for leaver in &leavers {
        let left = leaver
            .circle
            .leave_circle_driven(&group, 0)
            .await
            .expect("the leave of a halted circle succeeds");
        assert_eq!(
            left.status,
            LeaveStatus::Completed,
            "the leave of a halted circle did not end at once",
        );
        assert!(
            leaver.circle.get_circles().expect("read").is_empty(),
            "a halted circle's row outlived its leave",
        );
        assert!(
            !holds(leaver, &group),
            "a halted circle's MLS group outlived its leave",
        );
        assert_eq!(
            relay.offers(),
            0,
            "the leave of a halted circle sent something",
        );
    }
}

/// A leave a peer committed — this device's copy marked removed — forgets
/// the group with its records: none of the leave's is left to send, the
/// relay layer no longer refuses its event, and a Welcome to the group
/// written before the forget can no longer join it (MDK's reset cutoff).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forget_group_local_after_applied_leave_leaves_no_outstanding_fanout() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let proposal = leave_pressed(&relay, &member, &group).await;

    let removal = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    let _ = takes_in(&member, &group, &[removal]).await;
    assert!(
        removed(&member, &group),
        "premise: this device's copy is marked removed",
    );
    assert_eq!(
        leave_carried_on(&member, &group, HOUR_MS).await,
        LeaveStatus::Completed
    );
    assert!(!holds(&member, &group), "the removed copy was kept");
    assert!(
        records_of(&member, &group).await.is_empty() && !owns_event(&proposal.id, proposal.kind),
        "a record of the left circle outlived the forget",
    );
    holds_invitation(&member, &welcome).await;
    assert!(
        matches!(
            member.circle.accept_invitation(&welcome.id).await,
            Err(CircleError::NeedsNewInvite)
        ),
        "a Welcome written before the forget joined the forgotten group",
    );
}

/// A removal this device saw only after its admin had already invited it
/// back: the re-invite, held unanswered when the leave ends, keeps the
/// group from being forgotten, so accepting it joins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reinvite_written_before_the_removal_was_seen_still_joins() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let _proposal = leave_pressed(&relay, &member, &group).await;

    let removal = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    // One catch-up: the re-invite and the removal arrive together.
    holds_invitation(&member, &welcome).await;
    let _ = takes_in(&member, &group, &[removal]).await;
    assert_eq!(
        leave_carried_on(&member, &group, HOUR_MS).await,
        LeaveStatus::Completed
    );
    assert!(
        member.circle.get_circle(&group).expect("read").is_none(),
        "the leave did not end the circle at once",
    );

    let joined = member
        .circle
        .accept_invitation(&welcome.id)
        .await
        .expect("a re-invite written before the removal was seen joins");
    assert!(joined.circle.mls_group_id == group, "another circle joined");
    assert!(
        seals(&member, &group).await,
        "the circle joined again cannot be shared with",
    );
}

/// A leave that ended at its bound, then a fresh invite accepted: the join
/// carries none of the old leave. MDK's replacement join keeps a standing
/// `LeaveRequest`, so only the forget at the leave's end clears it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_after_a_completed_leave_carries_no_stale_leave_request() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let _proposal = leave_pressed(&relay, &member, &group).await;
    assert_eq!(
        leave_carried_on(&member, &group, LEAVE_BOUND_MS).await,
        LeaveStatus::Completed
    );

    // MDK refuses a Welcome whose rumor is not newer, in whole seconds, than
    // the forget.
    admin.clocks.advance(Duration::from_secs(2));
    let _ = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    joins(&member, &welcome).await;

    assert!(
        !leave_asked(&member, &group).await,
        "the joined circle still carries the old leave's request",
    );
    assert!(
        seals(&member, &group).await,
        "the joined circle's sends are held as if it were being left",
    );
    // The next commit this device accepts proposes no leave of it.
    let third = CircleMember::new();
    let package = package_of(&third, &relay).await;
    let _ = admin
        .circle
        .add_members_driven(&group, &[package])
        .await
        .expect("the invite is made");
    let commit = group_messages(&relay)
        .pop()
        .expect("premise: the invite was sent");
    let before = group_messages(&relay).len();
    member
        .circle
        .ingest_staging_for_test(&commit)
        .await
        .expect("the commit is taken in");
    member.clocks.pass_the_window();
    let drove = member.circle.drive_foreground(HOUR_MS).await;
    assert!(drove.is_ok(), "the foreground drives");
    assert!(
        epoch(&member, &group) == epoch(&admin, &group),
        "premise: the commit is applied",
    );
    assert!(!leave_asked(&member, &group).await);
    let sent = group_messages(&relay).split_off(before);
    let _ = takes_in(&admin, &group, &sent).await;
    assert!(
        eviction_due_in(&admin, &group).await.is_none()
            && roster(&admin, &group).contains(&member.pubkey_hex()),
        "a commit accepted after the rejoin proposed the old leave again",
    );
}

/// A process that died after the forget and before the circle's row went:
/// the next attempt finds no group to forget and ends the leave.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kill_between_the_forget_and_the_row_delete_completes_the_leave_at_the_next_resume() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let _ = leave_pressed(&relay, &member, &group).await;
    forgets_only(&member, &group).await;
    let member = member.reopen();
    assert!(
        listed(&member, &group) && !holds(&member, &group),
        "premise: the circle's row outlived the forget",
    );

    assert_eq!(
        leave_carried_on(&member, &group, HOUR_MS).await,
        LeaveStatus::Completed
    );
    assert!(member.circle.get_circle(&group).expect("read").is_none());
}

/// A circle `founder`'s engine founds on `relay`, alone in it, of which Haven
/// has no row: what a create that died before it saved one leaves. None of
/// Haven's own steps run, the sweep of a new session among them.
async fn a_rowless_group(founder: &CircleMember, relay: &ScriptedRelay) -> GroupId {
    let routing = NostrRoutingV1::new(
        Keys::generate().public_key().to_bytes(),
        vec![relay.url().to_owned()],
    )
    .expect("a routing component");
    let (group, _unread) = founder
        .host()
        .drive()
        .await
        .expect("a hold")
        .create_group(CreateGroupRequest {
            name: "Rowless".to_owned(),
            description: String::new(),
            members: Vec::new(),
            required_features: Vec::new(),
            app_components: vec![
                AppComponentData {
                    component_id: NOSTR_ROUTING_COMPONENT_ID,
                    data: encode_nostr_routing_v1(&routing).expect("the component encodes"),
                },
                AppComponentData {
                    component_id: GROUP_MESSAGE_RETENTION_COMPONENT_ID,
                    data: 228_u64.to_be_bytes().to_vec(),
                },
            ],
            initial_admins: Vec::new(),
        })
        .await
        .unwrap_or_else(|_| panic!("the group is founded"));
    assert!(
        !listed(founder, &group) && holds(founder, &group),
        "premise: a group no row names",
    );
    group
}

/// A group a dead process left behind with no circle — a create that never
/// saved its row — is forgotten by the first receive plane of the next
/// process. One whose row cannot be read is kept, and so is one made after
/// the open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orphaned_group_is_forgotten_at_the_next_open() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let founder = CircleMember::new();
    let orphan = a_rowless_group(&founder, &relay).await;
    let founder = founder.reopen();
    assert!(
        holds(&founder, &orphan),
        "premise: the orphan survived the restart"
    );

    // Its row unreadable: kept.
    store(&founder)
        .execute_batch("ALTER TABLE circles RENAME TO circles_unread;")
        .expect("the circles table is hidden");
    founder.circle.recover_owed_outputs().await;
    assert!(
        holds(&founder, &orphan),
        "a group was forgotten on an unread row"
    );
    store(&founder)
        .execute_batch("ALTER TABLE circles_unread RENAME TO circles;")
        .expect("the circles table is back");

    // Made before this session's sweep, which reads only what it opened with.
    let founder = founder.reopen();
    let made_after_open = a_rowless_group(&founder, &relay).await;
    assert!(
        holds(&founder, &orphan),
        "premise: the sweep has not run yet"
    );
    founder.circle.recover_owed_outputs().await;
    assert!(
        !holds(&founder, &orphan),
        "a group no circle names outlived the next open",
    );
    assert!(
        holds(&founder, &made_after_open),
        "a group made after the open was swept",
    );
}

/// A consented join whose circle could not be written is still owed by the
/// engine at the next open: the sweep keeps its group, and the join becomes
/// the circle once its row can be written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owed_consented_join_is_never_swept() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, _, group) = split(setup_circle(1, &[relay.url()]).await);
    let member = CircleMember::new();
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    holds_invitation(&member, &welcome).await;
    store(&member)
        .execute_batch(
            "CREATE TRIGGER memberships_refused BEFORE INSERT ON circle_memberships \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("the membership write is refused");
    assert!(
        member.circle.accept_invitation(&welcome.id).await.is_err(),
        "premise: the accept's rows were not written",
    );
    // Nothing held is remembered across the restart either, as once a
    // replacement `KeyPackage` has been acknowledged: only the owed join
    // keeps the group.
    let cleared = store(&member)
        .execute(
            "DELETE FROM user_settings WHERE key = 'kp_held_invitation_outstanding_v1'",
            [],
        )
        .expect("the marker is cleared");
    assert_eq!(cleared, 1, "premise: the marker stood");

    let member = member.reopen();
    member.circle.recover_owed_outputs().await;
    assert!(
        holds(&member, &group),
        "the sweep forgot a join the user consented to",
    );

    store(&member)
        .execute_batch("DROP TRIGGER memberships_refused;")
        .expect("the membership write is allowed again");
    let member = member.reopen();
    member.circle.recover_owed_outputs().await;
    assert!(
        member.circle.get_circle(&group).expect("read").is_some(),
        "the consented join never became its circle",
    );
}

/// [`co_admin`] in a circle on `one` and `two`. Only `one` is reached, here
/// and until `true` is sent on what is handed back: a change is confirmed on
/// the first acknowledgement, and a frame written to the other relay by then
/// could still be unread.
async fn co_admin_on(
    fx: &CircleFixture,
    one: &ScriptedRelay,
    two: &ScriptedRelay,
) -> watch::Sender<bool> {
    let (reachable, dials) = watch::channel(false);
    two.hold_dials(dials);
    co_admin(fx, one).await;
    reachable
}

/// `admin` commits a removal of `target` that `one` acknowledges while `two`
/// is not reached: it is applied, and its record still owes `two`. The commit
/// is handed back.
async fn a_removal_owing_a_relay(
    admin: &CircleMember,
    group: &GroupId,
    target: &CircleMember,
    [one, two]: [&ScriptedRelay; 2],
) -> Event {
    let commit = removal_of(admin, group, target, one).await;
    assert!(
        records_of(admin, group).await.len() == 1 && two.connections() == 0,
        "premise: the applied commit's record owes the relay not reached",
    );
    commit
}

/// A co-admin whose applied commit still owes a relay, then removed from
/// the circle: no later drive — in the same process, or after a restart —
/// sends anything of it, where the same drive of a device still in the circle
/// sends it, and the record goes with the group when the user leaves. A
/// quarantined circle's records are not touched: it is halted, and a retry
/// brings it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fanout_rows_of_a_group_this_device_was_removed_from_are_deleted() {
    let _dials = NoOtherDial::armed().await;
    for (removes, restart) in [(false, false), (true, false), (true, true)] {
        let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
        let fx = setup_circle(3, &[one.url(), two.url()]).await;
        let reachable = co_admin_on(&fx, &one, &two).await;
        let (admin, mut others, group) = split(fx);
        let target = others.remove(1);
        let co = others.remove(0);
        let commit = a_removal_owing_a_relay(&co, &group, &target, [&one, &two]).await;
        let _ = takes_in(&admin, &group, std::slice::from_ref(&commit)).await;
        if removes {
            let removal = removal_of(&admin, &group, &co, &one).await;
            let _ = takes_in(&co, &group, &[removal]).await;
        }
        assert_eq!(removed(&co, &group), removes, "premise");
        let offers = (one.offers(), two.offers());
        assert_eq!(
            two.connections(),
            0,
            "premise: the other relay was not reached"
        );
        reachable.send_replace(true);
        let co = if restart { co.reopen() } else { co };
        // Past the relay's retry wait.
        co.clocks.advance(Duration::from_millis(HOUR_MS));
        let drove = co.circle.drive_foreground(HOUR_MS).await;
        assert!(drove.is_ok(), "the foreground drives");
        if !removes {
            assert!(
                two.published().iter().any(|event| event.id == commit.id),
                "premise: the commit was due at the relay it is owed",
            );
            continue;
        }

        assert!(
            (one.offers(), two.offers()) == offers,
            "a commit of a circle this device was removed from was sent (restart: {restart})",
        );
        let left = co
            .circle
            .leave_circle_driven(&group, 0)
            .await
            .expect("the circle is left");
        assert_eq!(left.status, LeaveStatus::Completed);
        assert!(
            records_of(&co, &group).await.is_empty(),
            "the record of a circle this device was removed from outlived its leave (restart: {restart})",
        );
        assert!(
            (one.offers(), two.offers()) == offers,
            "leaving a circle this device was removed from sent something (restart: {restart})",
        );
    }

    // Quarantined at the open: its record stays as it is stored.
    let relay = ScriptedRelay::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let proposal = leave_pressed(&relay, &others[0], &group).await;
    let member = in_the_closed_store(others.remove(0), |db, key| {
        let keys = openmls_group_keys_for_test(db, key).expect("read");
        assert_eq!(keys.len(), 1, "premise: one group");
        delete_openmls_group_state_for_test(db, key, &keys[0])
            .expect("the group's OpenMLS state goes");
    });
    assert!(quarantined(&member, &group), "premise: quarantined");
    let drove = member.circle.drive_foreground(HOUR_MS).await;
    assert!(drove.is_ok(), "the foreground drives");
    assert_eq!(
        stored(
            &member,
            "SELECT COUNT(*) FROM cgka_outbound_fanout WHERE message_id = ?1",
            [proposal.id.as_bytes().as_slice()],
        ),
        1,
        "a quarantined circle's record was deleted",
    );
}

/// A Welcome accepted over this device's removed copy of its circle: the
/// copy's records — a leave proposal still standing — go with the join, so
/// nothing of the discarded branch is sent. So do those of a copy still
/// active when the user consents to the Welcome that replaces it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_deletes_the_groups_fanout_rows() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let proposal = leave_pressed(&relay, &member, &group).await;
    let removal = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    holds_invitation(&member, &welcome).await;
    let _ = takes_in(&member, &group, &[removal]).await;
    assert!(
        removed(&member, &group) && owns_event(&proposal.id, proposal.kind),
        "premise: the removed copy holds its leave's record",
    );

    member
        .circle
        .accept_invitation(&welcome.id)
        .await
        .expect("the Welcome joins over the removed copy");

    assert!(
        records_of(&member, &group).await.is_empty() && !owns_event(&proposal.id, proposal.kind),
        "a record of the replaced copy survived the join",
    );

    // The consent arm: a co-admin's still-active copy, whose applied commit
    // one relay is still owed, joined again on the user's press.
    let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
    let fx = setup_circle(3, &[one.url(), two.url()]).await;
    let _unreached = co_admin_on(&fx, &one, &two).await;
    let (admin, mut others, group) = split(fx);
    let target = others.remove(1);
    let member = others.remove(0);
    let commit = a_removal_owing_a_relay(&member, &group, &target, [&one, &two]).await;
    let welcome = an_offer(&admin, &group, &member, &one).await;
    assert!(
        owns_event(&commit.id, commit.kind),
        "premise: the commit's record stands",
    );
    let offers = member
        .circle
        .rejoin_offers_for_invitation(&welcome.id)
        .await
        .expect("the offer is shown");
    member
        .circle
        .confirm_group_rejoin(&welcome.id, &offers[0].local_state_token)
        .await
        .expect("the consent joins");
    assert!(
        records_of(&member, &group).await.is_empty() && !owns_event(&commit.id, commit.kind),
        "a record of the copy the consent discarded survived the join",
    );
}

/// `admin` removes `member`, who never sees it, and invites them back:
/// accepted, the Welcome would replace `member`'s still-active copy, which
/// MDK does only on consent. The gift wrap is handed back, held.
async fn an_offer(
    admin: &CircleMember,
    group: &GroupId,
    member: &CircleMember,
    relay: &ScriptedRelay,
) -> Event {
    let _ = removal_of(admin, group, member, relay).await;
    let welcome = invite_of(admin, group, member, relay).await;
    holds_invitation(member, &welcome).await;
    waits_for_consent(member, &welcome).await;
    welcome
}

/// Accepted, the held `welcome` is answered that the user must consent.
async fn waits_for_consent(member: &CircleMember, welcome: &Event) {
    assert!(
        matches!(
            member.circle.accept_invitation(&welcome.id).await,
            Err(CircleError::RejoinConfirmationRequired)
        ),
        "premise: the Welcome waits for consent",
    );
}

/// Whether a poll that fetches `welcome` again is told it was answered.
async fn answered_for_good(member: &CircleMember, welcome: &Event) -> bool {
    matches!(
        member
            .circle
            .process_gift_wrapped_invitation(&member.keys, welcome)
            .await,
        Err(CircleError::AlreadyProcessed)
    )
}

/// How many invitations `member` is shown.
fn invitations(member: &CircleMember) -> usize {
    member.circle.get_pending_invitations().expect("read").len()
}

/// A replacement Welcome is joined only on the user's consent, given to the
/// offer as it was shown: the offer names its inviter, a token from another
/// branch is refused with nothing changed, and the shown one joins — after a
/// restart between the offer and the press too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_welcome_requires_explicit_consent() {
    let _dials = NoOtherDial::armed().await;
    for restart in [false, true] {
        let relay = ScriptedRelay::start();
        let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
        let member = others.remove(0);
        let welcome = an_offer(&admin, &group, &member, &relay).await;
        let member = if restart {
            let member = member.reopen();
            // The invitation is polled back.
            holds_invitation(&member, &welcome).await;
            member
        } else {
            member
        };
        let offers = member
            .circle
            .rejoin_offers_for_invitation(&welcome.id)
            .await
            .expect("the offer is shown");
        let [offer] = <[_; 1]>::try_from(offers).unwrap_or_else(|_| panic!("one offer"));
        assert!(
            offer.group_id == group && hex::encode(offer.welcomer.as_slice()) == admin.pubkey_hex(),
            "the offer names another circle or another inviter",
        );
        let epoch_before = epoch(&member, &group);

        assert!(
            matches!(
                member
                    .circle
                    .confirm_group_rejoin(&welcome.id, &[0u8; 32])
                    .await,
                Err(CircleError::RejoinConfirmationRequired)
            ),
            "a token of another branch was taken as consent (restart: {restart})",
        );
        assert!(
            epoch(&member, &group) == epoch_before,
            "a refused consent changed the copy",
        );
        let joined = member
            .circle
            .confirm_group_rejoin(&welcome.id, &offer.local_state_token)
            .await
            .expect("the consent joins");
        assert!(joined.circle.mls_group_id == group, "another circle joined");
        assert!(
            epoch(&member, &group) == epoch(&admin, &group),
            "the consent did not put the member on the inviter's branch (restart: {restart})",
        );
        let from_admin = sealed_by(&admin, &group, 61.0).await;
        assert!(
            reads(&member, &from_admin).await,
            "the rejoined member does not read the circle (restart: {restart})",
        );
        assert_eq!(invitations(&member), 0);
    }
}

/// A declined replacement offer is never offered again: neither the offer
/// nor the invitation comes back, and the Welcome joins nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declined_rejoin_is_never_offered_again() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let welcome = an_offer(&admin, &group, &member, &relay).await;
    assert_eq!(offers_held(&member, &group).await, 1, "premise");

    member
        .circle
        .decline_group_rejoin(&welcome.id)
        .await
        .expect("declined");

    assert_eq!(invitations(&member), 0);
    assert_eq!(offers_held(&member, &group).await, 0);
    assert!(
        answered_for_good(&member, &welcome).await,
        "the declined invitation would be offered again",
    );
}

/// The card's own Decline, after the user opened the rejoin dialog and
/// cancelled it, takes the replacement offer with the invitation: MDK keeps
/// none of the replacement branch's state for a wrap nobody can answer any
/// more. Only that invitation's offer — another one from the same inviter
/// still stands, and can still be shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_decline_after_a_cancelled_rejoin_leaves_no_offer_and_spares_a_sibling() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let sibling = found_circle(&admin, &[&member], &[relay.url()]).await;
    let welcome = an_offer(&admin, &group, &member, &relay).await;
    let sibling_welcome = an_offer(&admin, &sibling, &member, &relay).await;
    let shown = member
        .circle
        .rejoin_offers_for_invitation(&welcome.id)
        .await
        .expect("the dialog shows the offer");
    assert_eq!(
        shown.len(),
        1,
        "premise: one offer, then the dialog is cancelled"
    );

    member
        .circle
        .decline_invitation(&welcome.id)
        .await
        .expect("declined");

    assert_eq!(
        offers_held(&member, &group).await,
        0,
        "the declined invitation's replacement offer is still held",
    );
    assert!(
        answered_for_good(&member, &welcome).await,
        "the declined invitation would be offered again",
    );
    assert_eq!(
        offers_held(&member, &sibling).await,
        1,
        "the decline took another invitation's offer from the same inviter",
    );
    let still = member
        .circle
        .rejoin_offers_for_invitation(&sibling_welcome.id)
        .await
        .expect("the sibling invitation is still held");
    assert_eq!(still.len(), 1, "the sibling's offer is no longer shown");
}

/// The catch-up pager holds a commit back for `member`'s copy of `group`.
fn pager_holds_a_commit(member: &CircleMember, group: &GroupId) {
    member
        .circle
        .receive_state()
        .hold_pager_commits(group, [&EventId::from_byte_array([0x11; 32])]);
}

/// Whether `member` seals nothing for `group` because a commit it fetched is
/// not yet taken in.
fn holds_unread(member: &CircleMember, group: &GroupId) -> bool {
    member
        .circle
        .receive_state()
        .holds_unread_input(member.host(), group)
}

/// A commit the catch-up pager held back for a copy of a circle this device
/// then joins anew — a Welcome accepted over its removed copy, or a
/// replacement offer consented to — holds nothing of the new copy: that
/// commit belongs to a branch the join discarded, and nothing would ever
/// take it in, so the hold would keep the circle from sharing until a
/// restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pager_hold_from_before_a_rejoin_does_not_hold_the_rejoined_circle() {
    let _dials = NoOtherDial::armed().await;
    // A Welcome accepted over the removed copy.
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let removal = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    holds_invitation(&member, &welcome).await;
    let _ = takes_in(&member, &group, &[removal]).await;
    pager_holds_a_commit(&member, &group);
    assert!(
        holds_unread(&member, &group),
        "premise: the pager holds a commit of the removed copy",
    );
    member
        .circle
        .accept_invitation(&welcome.id)
        .await
        .expect("the Welcome joins over the removed copy");
    assert!(
        !holds_unread(&member, &group),
        "a commit held back for the removed copy holds the joined one",
    );

    // A replacement offer, consented to.
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let welcome = an_offer(&admin, &group, &member, &relay).await;
    pager_holds_a_commit(&member, &group);
    let offers = member
        .circle
        .rejoin_offers_for_invitation(&welcome.id)
        .await
        .expect("the offer is shown");
    member
        .circle
        .confirm_group_rejoin(&welcome.id, &offers[0].local_state_token)
        .await
        .expect("the consent joins");
    assert!(
        !holds_unread(&member, &group),
        "a commit held back for the discarded copy holds the rejoined one",
    );
    assert!(
        seals(&member, &group).await,
        "the rejoined circle does not share",
    );
}

/// A commit the pager holds back for the rejoined copy after the consent is
/// that copy's own, and the join's own announcement, whichever batch of the
/// engine's carries it, must not let it go: the circle seals nothing while
/// it is held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_the_rejoined_copy_takes_survives_the_late_join_announcement() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let welcome = an_offer(&admin, &group, &member, &relay).await;
    let offers = member
        .circle
        .rejoin_offers_for_invitation(&welcome.id)
        .await
        .expect("the offer is shown");
    member
        .circle
        .confirm_group_rejoin(&welcome.id, &offers[0].local_state_token)
        .await
        .expect("the consent joins");
    pager_holds_a_commit(&member, &group);
    // The next engine batches, whatever they still announce.
    member.circle.recover_owed_outputs().await;
    let from_admin = sealed_by(&admin, &group, 61.0).await;
    let _ = takes_in(&member, &group, &[from_admin]).await;
    assert!(
        holds_unread(&member, &group),
        "the late join announcement let go of a commit the rejoined copy holds back",
    );
    assert!(
        !seals(&member, &group).await,
        "a location was sealed past a commit held back"
    );
}

/// How `member`'s circle read names the state of its engine's copy.
fn engine_state(member: &CircleMember, group: &GroupId) -> CircleEngineState {
    member
        .circle
        .get_circle(group)
        .expect("read")
        .expect("the circle")
        .engine_state
}

/// MDK repairs a halted circle in place when an admin adds this device again:
/// in the same session the circle reads live, the repair's gates no longer
/// call it terminal, and its roster is stamped again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoined_unrecoverable_circle_reads_live_again_in_the_same_session() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0).halted(&group);
    assert_eq!(
        engine_state(&member, &group),
        CircleEngineState::Unrecoverable,
        "premise: the circle reads halted"
    );
    let later = u64::try_from(haven_core::util::unix_now_secs()).expect("clock") + 25 * 60 * 60;
    let terminal = |answer: &RepairOutcome| {
        matches!(
            answer,
            RepairOutcome::Skipped(SkipReason::EpochUnrecoverable)
        )
    };
    let halted = member.circle.repair_epoch_rotation(&group, later).await;
    assert!(
        terminal(&halted.expect("the repair's answer")),
        "premise: the repair calls the halted circle terminal"
    );
    let _ = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    // A halted copy is not a branch the user could be asked to keep: the
    // Welcome replaces it with no consent asked.
    joins(&member, &welcome).await;

    assert_eq!(
        engine_state(&member, &group),
        CircleEngineState::Live,
        "a circle the rejoin repaired still reads halted in this session"
    );
    let repaired = member.circle.repair_epoch_rotation(&group, later).await;
    assert!(
        !terminal(&repaired.expect("the repair's answer")),
        "the repair still calls the rejoined circle terminal"
    );
    let now = haven_core::util::unix_now_secs();
    assert!(member
        .circle
        .reconcile_member_directory(DirectoryReconcile::Rewrite, now)
        .await
        .expect("the reconcile"));
    assert!(
        member
            .circle
            .ranked_directory_members(now)
            .expect("the directory")
            .iter()
            .any(|entry| entry.pubkey_hex == admin.pubkey_hex()
                && entry.tier == DirectoryTier::Current),
        "the rejoined circle's roster is not stamped"
    );
}

/// A replacement offer for a circle this device has asked to leave is
/// declined: the user's last word was to leave, and MDK's join would carry
/// the leave's request into the new branch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_offer_for_a_circle_being_left_is_declined() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let _ = leave_pressed(&relay, &member, &group).await;
    let welcome = an_offer(&admin, &group, &member, &relay).await;

    assert!(
        matches!(
            member
                .circle
                .rejoin_offers_for_invitation(&welcome.id)
                .await,
            Err(CircleError::NeedsNewInvite)
        ),
        "an offer for a circle being left was shown",
    );
    assert_eq!(offers_held(&member, &group).await, 0);
    assert_eq!(invitations(&member), 0);
}

/// `welcome`, opened with `invitee`'s keys and wrapped again by `sealer`:
/// the same MLS Welcome, from a seal author who did not write it.
fn rewrapped(welcome: &Event, invitee: &Keys, sealer: &Keys) -> Event {
    let rumor = extract_rumor(invitee, welcome)
        .expect("the wrap opens")
        .rumor;
    let forged = EventBuilder::new(rumor.kind, rumor.content)
        .tags(rumor.tags)
        .custom_created_at(rumor.created_at)
        .finalize_unsigned(sealer.public_key());
    GiftWrapBuilder::new(invitee.public_key(), forged)
        .finalize(sealer)
        .expect("wrapped again")
}

/// Where a join is first seen.
#[derive(Clone, Copy, Debug)]
enum Seen {
    /// At the accept.
    Accept,
    /// At an accept repeated after one that died.
    AcceptedAgain,
    /// At the open after a process that died.
    Restart,
}

/// `member` accepts the held `welcome` as `seen` says; what the accept
/// answered, `None` where a restart took its place.
async fn accepted(
    member: CircleMember,
    welcome: &Event,
    seen: Seen,
) -> (CircleMember, Option<Result<(), CircleError>>) {
    if !matches!(seen, Seen::Accept) {
        member
            .circle
            .accept_and_die_for_test(&welcome.id)
            .await
            .expect("the engine joins");
    }
    if matches!(seen, Seen::Restart) {
        let member = member.reopen();
        member.circle.recover_owed_outputs().await;
        return (member, None);
    }
    let answer = member.circle.accept_invitation(&welcome.id).await;
    (member, Some(answer.map(|_| ())))
}

/// A Welcome whose MLS-authenticated author is not the inviter the
/// invitation showed is undone wherever the join is first seen: at the
/// accept, at an accept repeated after one that died, and at the open after
/// a process that died. The group is forgotten, no circle is written and
/// the invitation is resolved; an honest Welcome through the same paths
/// joins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn welcomer_mismatch_forgets_group() {
    let _dials = NoOtherDial::armed().await;
    for seen in [Seen::Accept, Seen::AcceptedAgain, Seen::Restart] {
        for honest in [false, true] {
            let relay = ScriptedRelay::start();
            let (admin, _, group) = split(setup_circle(1, &[relay.url()]).await);
            let member = CircleMember::new();
            let welcome = invite_of(&admin, &group, &member, &relay).await;
            let stranger = Keys::generate();
            let (welcome, shown) = if honest {
                (welcome, admin.pubkey_hex())
            } else {
                (
                    rewrapped(&welcome, &member.keys, &stranger),
                    stranger.public_key().to_hex(),
                )
            };
            let invitation = member
                .circle
                .process_gift_wrapped_invitation(&member.keys, &welcome)
                .await
                .expect("the invitation is held");
            assert!(
                invitation.inviter_pubkey == shown,
                "premise: the seal author is shown"
            );

            let (member, answer) = accepted(member, &welcome, seen).await;

            let recorded = member.circle.get_circle(&group).expect("read").is_some();
            if honest {
                assert!(
                    matches!(answer, None | Some(Ok(()))) && recorded && holds(&member, &group),
                    "an honest Welcome did not join ({seen:?})",
                );
                continue;
            }
            assert!(
                matches!(answer, None | Some(Err(CircleError::NeedsNewInvite))),
                "a Welcome another author wrote was not refused ({seen:?})",
            );
            assert!(
                !recorded && !holds(&member, &group),
                "a Welcome another author wrote left a circle or its group ({seen:?})",
            );
            assert_eq!(
                invitations(&member),
                0,
                "the refused invitation is still offered ({seen:?})",
            );
            assert!(
                answered_for_good(&member, &welcome).await,
                "the refused invitation would be offered again ({seen:?})",
            );
        }
    }
}

/// The forget leaves no key of the group behind: MDK deletes a group's
/// `OpenMLS` values by group key alone, and at this pin no leaf key is held
/// outside its group — not a joined member's, and not the new one of an own
/// commit staged and never merged. All that stays outside any group is
/// account-level: the MLS signing key pair and `KeyPackage` bundles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_forget_leaves_no_key_of_the_group_behind() {
    let _dials = NoOtherDial::armed().await;
    let account_level = |labels: &[String]| {
        labels
            .iter()
            .all(|label| label == "SignatureKeyPair" || label == "KeyPackage")
    };
    let relay = ScriptedRelay::start();

    // An unjoined KeyPackage is read where it is kept: the read sees labels.
    let fresh = CircleMember::new();
    let _ = package_of(&fresh, &relay).await;
    let _fresh = in_the_closed_store(fresh, |db, key| {
        assert!(
            ungrouped(db, key)
                .expect("read")
                .contains(&"KeyPackage".to_string()),
            "premise: the read finds what is kept under no group",
        );
    });

    // Joined, then forgotten.
    let (_admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    forgets_only(&member, &group).await;
    let _member = in_the_closed_store(member, |db, key| {
        assert!(openmls_group_keys_for_test(db, key)
            .expect("read")
            .is_empty());
        assert!(
            account_level(&ungrouped(db, key).expect("read")),
            "a joined member's key outlived the forget"
        );
    });

    // A commit staged with a new leaf key, forgotten while it is pending.
    let (admin, _others, group) = split(setup_circle(2, &[relay.url()]).await);
    let package = package_of(&CircleMember::new(), &relay).await;
    relay.on_publish(|_| Verdict::HangUp);
    let made = admin
        .circle
        .add_members_driven(&group, &[package])
        .await
        .expect("the invite is staged");
    assert!(
        made.status == EvolutionStatus::Unresolved && staged(&admin, &group).await.is_some(),
        "premise: pending",
    );
    forgets_only(&admin, &group).await;
    let _admin = in_the_closed_store(admin, |db, key| {
        assert!(openmls_group_keys_for_test(db, key)
            .expect("read")
            .is_empty());
        assert!(
            account_level(&ungrouped(db, key).expect("read")),
            "a pending own commit's leaf key outlived the forget",
        );
    });
}

/// A disbanded circle is never forgotten: MDK's forget would delete the
/// tombstone that keeps it from being joined again. Leaving it ends the
/// circle's row and keeps the tombstone, and neither a later foreground
/// drive nor the next open's sweep forgets it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_a_disbanded_circle_keeps_its_tombstone() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, _others, group) = split(setup_circle(2, &[relay.url()]).await);
    let _ = disband(&admin, &group, &relay).await;

    let left = admin
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the circle is left");
    assert_eq!(left.status, LeaveStatus::Completed);
    assert!(admin.circle.get_circles().expect("read").is_empty());
    assert!(
        disbanded(&admin, &group),
        "leaving a disbanded circle forgot its tombstone"
    );
    let drove = admin.circle.drive_foreground(HOUR_MS).await;
    assert!(drove.is_ok(), "the foreground drives");
    assert!(
        disbanded(&admin, &group),
        "a later drive forgot a disbanded circle's tombstone",
    );
    let admin = admin.reopen();
    admin.circle.recover_owed_outputs().await;
    assert!(
        disbanded(&admin, &group),
        "the next open forgot a disbanded circle's tombstone",
    );
}

/// A Welcome another author wrote, accepted over this device's removed copy
/// of the circle it names: the join is undone, and the circle's row — kept
/// since the removal — goes as at a leave, for nothing of that circle is left
/// on the device to show; wherever the join is first seen — the accept, an
/// accept repeated after one that died, the open after a process that died.
/// An honest Welcome over the same copy joins through each, and the circle
/// stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcomer_mismatch_over_a_removed_copy_ends_its_circle() {
    let _dials = NoOtherDial::armed().await;
    for seen in [Seen::Accept, Seen::AcceptedAgain, Seen::Restart] {
        for honest in [false, true] {
            let relay = ScriptedRelay::start();
            let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
            let member = others.remove(0);
            let removal = removal_of(&admin, &group, &member, &relay).await;
            let welcome = invite_of(&admin, &group, &member, &relay).await;
            let welcome = if honest {
                welcome
            } else {
                rewrapped(&welcome, &member.keys, &Keys::generate())
            };
            let _ = takes_in(&member, &group, &[removal]).await;
            assert!(
                removed(&member, &group) && listed(&member, &group),
                "premise: a removed copy whose circle row is kept ({seen:?})",
            );
            holds_invitation(&member, &welcome).await;

            let (member, answer) = accepted(member, &welcome, seen).await;

            if honest {
                assert!(
                    matches!(answer, None | Some(Ok(())))
                        && holds(&member, &group)
                        && !removed(&member, &group)
                        && listed(&member, &group),
                    "an honest Welcome over a removed copy did not join ({seen:?})",
                );
                assert_eq!(
                    stored(
                        &member,
                        "SELECT COUNT(*) FROM pending_application_events",
                        []
                    ),
                    0,
                    "the honest join was left owed ({seen:?})",
                );
                continue;
            }
            assert!(
                matches!(answer, None | Some(Err(CircleError::NeedsNewInvite))),
                "a Welcome another author wrote was not refused ({seen:?})",
            );
            assert!(
                !holds(&member, &group) && !listed(&member, &group),
                "a Welcome another author wrote left the removed copy's circle or a group ({seen:?})",
            );
        }
    }
}

/// The one number `count` reads in `member`'s MLS store, beside the live
/// session.
fn stored(member: &CircleMember, count: &str, params: impl rusqlite::Params) -> i64 {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
        .query_row(count, params, |row| row.get(0))
        .expect("the rows are counted")
}

/// A left circle whose group could not be read when its leave ended — kept,
/// never forgotten on a guess — is asked about again after a restart: once a
/// retry brings the group back, the next foreground drive forgets it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_left_circle_kept_unreadable_is_forgotten_once_readable_after_a_restart() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (_admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = in_the_closed_store(others.remove(0), |db, key| {
        let keys = openmls_group_keys_for_test(db, key).expect("read");
        assert_eq!(keys.len(), 1, "premise: one group");
        stash_openmls_group_state_for_test(db, key, &keys[0]).expect("moved aside");
    });
    assert!(quarantined(&member, &group), "premise: quarantined");
    let left = member
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the leave runs");
    assert_eq!(left.status, LeaveStatus::Completed);
    assert!(
        !listed(&member, &group),
        "premise: the circle's row is gone"
    );

    let member = member.reopen();
    member.circle.recover_owed_outputs().await;
    let (db, key) = mls_db(member.dir.path());
    restore_openmls_group_state_for_test(&db, &key).expect("put back");
    assert!(
        member
            .circle
            .retry_quarantined_circle(&group)
            .await
            .expect("retried"),
        "premise: the group is readable again",
    );
    assert!(holds(&member, &group), "premise: the group was kept");
    let drove = member.circle.drive_foreground(HOUR_MS).await;
    assert!(drove.is_ok(), "the foreground drives");

    assert!(
        !holds(&member, &group),
        "a left circle kept while unreadable was never asked about again",
    );
}

/// `member`, removed by `admin` and invited back, holds that re-invite and
/// one of a stranger's circle: the removal, the re-invite and the stranger's.
async fn two_invitations_held(
    admin: &CircleMember,
    group: &GroupId,
    member: &CircleMember,
    relay: &ScriptedRelay,
) -> [Event; 3] {
    let removal = removal_of(admin, group, member, relay).await;
    let reinvite = invite_of(admin, group, member, relay).await;
    let (stranger, _, elsewhere) = split(setup_circle(1, &[relay.url()]).await);
    let unrelated = invite_of(&stranger, &elsewhere, member, relay).await;
    for invitation in [&reinvite, &unrelated] {
        holds_invitation(member, invitation).await;
    }
    [removal, reinvite, unrelated]
}

/// After a restart, invitations held before it come back one poll at a
/// time, and a second restart before all of them did changes nothing. A left
/// circle whose re-invite has not been polled back yet is kept while another
/// invitation already has: what is held in memory is not yet everything that
/// was held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reinvite_not_yet_polled_back_after_a_restart_still_keeps_the_left_group() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let mut member = others.remove(0);
    let [removal, reinvite, elsewhere] =
        two_invitations_held(&admin, &group, &member, &relay).await;
    // Two restarts, the stranger's invitation polled back after each: the
    // second still knows the re-invite was held.
    for _ in 0..2 {
        member = member.reopen();
        holds_invitation(&member, &elsewhere).await;
    }
    let _ = takes_in(&member, &group, &[removal]).await;

    let left = member
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the leave runs");
    assert_eq!(left.status, LeaveStatus::Completed);
    assert!(
        holds(&member, &group),
        "a left group was forgotten while its re-invite had not been polled back",
    );
    joins(&member, &reinvite).await;
    assert!(
        seals(&member, &group).await,
        "the re-invite did not join the circle anew",
    );
}

/// A key package replaced while nothing is held in memory ends the wait for
/// the invitations held before the restart, so a later, unrelated invitation
/// is all that is held: it neither brings the old count back nor keeps a
/// left group on a re-invite nothing waits for any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_package_replaced_after_a_restart_ends_the_wait_for_what_was_held_before_it() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let [removal, ..] = two_invitations_held(&admin, &group, &member, &relay).await;
    let member = member.reopen();
    member.circle.note_key_package_replaced(false);
    let (later, _, later_group) = split(setup_circle(1, &[relay.url()]).await);
    let unrelated = invite_of(&later, &later_group, &member, &relay).await;
    holds_invitation(&member, &unrelated).await;
    let _ = takes_in(&member, &group, &[removal]).await;

    let left = member
        .circle
        .leave_circle_driven(&group, 0)
        .await
        .expect("the leave runs");
    assert_eq!(left.status, LeaveStatus::Completed);
    assert!(
        !holds(&member, &group),
        "a left group was kept on an invitation held before a key package replacement",
    );
}

/// A replacement offer whose MLS-authenticated author is not the inviter
/// the invitation showed is never shown: it is declined with the invitation,
/// and nothing joins.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_offer_whose_author_is_not_the_inviter_is_declined() {
    let _dials = NoOtherDial::armed().await;
    let relay = ScriptedRelay::start();
    let (admin, mut others, group) = split(setup_circle(2, &[relay.url()]).await);
    let member = others.remove(0);
    let _ = removal_of(&admin, &group, &member, &relay).await;
    let welcome = invite_of(&admin, &group, &member, &relay).await;
    let welcome = rewrapped(&welcome, &member.keys, &Keys::generate());
    holds_invitation(&member, &welcome).await;
    waits_for_consent(&member, &welcome).await;
    let epoch_before = epoch(&member, &group);

    assert!(
        matches!(
            member
                .circle
                .rejoin_offers_for_invitation(&welcome.id)
                .await,
            Err(CircleError::NeedsNewInvite)
        ),
        "an offer another author wrote was shown",
    );
    assert_eq!(offers_held(&member, &group).await, 0);
    assert_eq!(invitations(&member), 0);
    assert!(epoch(&member, &group) == epoch_before, "the copy moved");
}

/// A consent given to an offer whose local branch moved after it was shown
/// — here by a commit this co-admin made meanwhile — is refused with nothing
/// changed: while that commit waits for its relay the user is told so, and
/// once it is applied the user is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consent_the_local_branch_moved_under_is_refused_with_nothing_changed() {
    let _dials = NoOtherDial::armed().await;
    for applied in [false, true] {
        let relay = ScriptedRelay::start();
        let fx = setup_circle(2, &[relay.url()]).await;
        // A co-admin, so the member can make a commit of its own.
        co_admin(&fx, &relay).await;
        let (admin, mut others, group) = split(fx);
        let member = others.remove(0);
        let welcome = an_offer(&admin, &group, &member, &relay).await;
        let offers = member
            .circle
            .rejoin_offers_for_invitation(&welcome.id)
            .await
            .expect("the offer is shown");
        let elsewhere = ScriptedRelay::start();
        if applied {
            let moved = member
                .circle
                .update_circle_relays_driven(&group, &[elsewhere.url().to_owned()])
                .await
                .expect("the change is made");
            assert_eq!(moved.status, EvolutionStatus::Confirmed, "premise: applied");
        } else {
            let _ = stage_relays(&member, &group, &relay, &[elsewhere.url()]).await;
        }
        let epoch_before = epoch(&member, &group);

        let answer = member
            .circle
            .confirm_group_rejoin(&welcome.id, &offers[0].local_state_token)
            .await;
        assert!(
            if applied {
                matches!(answer, Err(CircleError::RejoinConfirmationRequired))
            } else {
                matches!(answer, Err(CircleError::OwnChangeUnresolved))
            },
            "a consent to a branch that moved was taken (applied: {applied})",
        );
        assert!(epoch(&member, &group) == epoch_before, "the copy moved");
        assert_eq!(
            staged(&member, &group).await.is_some(),
            !applied,
            "the refused consent touched this device's own commit",
        );
        assert_eq!(
            offers_held(&member, &group).await,
            1,
            "the offer was lost with the refused consent (applied: {applied})",
        );
    }
}
