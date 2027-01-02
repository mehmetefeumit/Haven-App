//! A device that missed two or more chained commits drains the backlog on its
//! own — without sending anything (C7, `docs/MDK_UPSTREAM_TRACKER.md` row C7).
//!
//! A relay serves newest first, and a kind-445 commit's outer layer is keyed at
//! its committer's PRE-commit epoch, so the newer commit of a pair cannot be
//! peeled by a device that has not applied the older one: the engine retains it
//! as a `PeelDeferred` row, and retries such rows only from inside an advance.
//! A member that receives without sending has no advance of its own, so Haven
//! makes one where MDK's own signals ask for it (tracker rows C7, T-SCHEDULER):
//!
//! * **in the pass that applies the older commit**: the advance that settles a
//!   convergence pass retries the deferred-peel sweep itself, and an epoch
//!   change leaves its group owing an advance (`groups_owing_advance`), which
//!   every receive plane serves in place;
//! * **at the open of a new session**: the engine's hydrate names every group
//!   holding deferred rows in its one-shot `pending_convergence`, which Haven
//!   keeps as the owed-advance set and the first plane drains — after the
//!   open's recovery, whose own drain usually collects those names — so a row
//!   deferred by an earlier process converges with no inbound event and no
//!   send, and a quiet circle costs no advance.
//!
//! The catch-up sweep's two edges are pinned in `catchup_sweep_e2e.rs`, the
//! poll path's in `live_sync_out_of_order_commit_e2e.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod catchup_world;
mod helpers;

use std::sync::Arc;
use std::time::Duration;

use catchup_world::{circle_of, only_loopback_was_dialled, resolve, strand, world};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::still_owes_advance;
use haven_core::nostr::mls::storage::slow_deferred_peel_writes_for_test;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{DriveMode, EvolutionStatus};
use haven_core::relay::live_sync::{
    CircleSpec, EngineProcessor, EventBus, GroupProcessOutcome, LiveSyncCore, LiveSyncEvent,
};
use haven_core::relay::retick::MAX_CONVERGENCE_RETICKS;
use haven_core::relay::scripted_relay::ScriptedRelay;
use helpers::drive::{epoch, group_messages, ngid, sealed_by, stored_fix};
use helpers::stranded::{mls_db, unopenable};
use helpers::{found_circle, CircleFixture, CircleMember};
use nostr::prelude::Event;
use tokio::sync::broadcast::Receiver;

/// Alice, the admin, and Bob, who will miss the chain: his convergence window
/// ends by itself, as a device's does. The circle is on `relays[0]`, and
/// Alice's changes move it onto both and back.
struct Circle {
    alice: CircleMember,
    bob: CircleMember,
    group: GroupId,
    relays: [ScriptedRelay; 2],
}

async fn build_circle() -> Circle {
    let relays = [ScriptedRelay::start(), ScriptedRelay::start()];
    let CircleFixture { members, group } = circle_of(
        vec![CircleMember::new(), CircleMember::running()],
        &[relays[0].url()],
    )
    .await;
    let [alice, bob] =
        <[CircleMember; 2]>::try_from(members).unwrap_or_else(|_| panic!("two members"));
    Circle {
        alice,
        bob,
        group,
        relays,
    }
}

/// One CONFIRMED admin relay-list commit (Rule 13), returned as the event a
/// relay would store.
async fn confirmed_commit(
    admin: &CircleMember,
    group: &GroupId,
    relays: &[&ScriptedRelay],
) -> Event {
    let relays: Vec<String> = relays.iter().map(|relay| relay.url().to_owned()).collect();
    admin
        .circle
        .update_relays_for_test(group, &relays)
        .await
        .expect("the admin makes a relay-list commit")
}

/// `member` is handed `events` and left there: each is taken in, and no
/// window passes.
async fn is_handed(member: &CircleMember, events: [&Event; 2]) {
    for event in events {
        let _ = member
            .circle
            .ingest_for_test(event)
            .await
            .expect("the engine takes the event");
    }
}

impl Circle {
    /// Alice lands a chain of two commits while Bob is away: `[older, newer]`.
    async fn chain_of_two(&self) -> [Event; 2] {
        let n = epoch(&self.alice, &self.group);
        let [first, second] = &self.relays;
        let older = confirmed_commit(&self.alice, &self.group, &[first, second]).await;
        let newer = confirmed_commit(&self.alice, &self.group, &[first]).await;
        assert_eq!(
            epoch(&self.alice, &self.group),
            n + 2,
            "precondition: both links applied on the committer"
        );
        [older, newer]
    }

    /// Bob stranded half way through the chain ([`strand`]) and his process
    /// started again, and the epoch he began at.
    async fn strand_bob_across_a_restart(self) -> (Self, u64) {
        let chain = self.chain_of_two().await;
        let n = strand(&self.bob, &self.group, &chain).await;
        let bob = self.bob.reopen();
        assert_eq!(
            epoch(&bob, &self.group),
            n + 1,
            "precondition: opening the session drains nothing by itself"
        );
        (Self { bob, ..self }, n)
    }
}

/// Every location the bus carried, as `(circle, sender)`.
fn routed_from(rx: &mut Receiver<LiveSyncEvent>) -> Vec<(Vec<u8>, String)> {
    let mut routed = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let LiveSyncEvent::Location {
            nostr_group_id,
            sender_pubkey,
            ..
        } = event
        {
            routed.push((nostr_group_id, sender_pubkey));
        }
    }
    routed
}

/// The in-pass drain on the live plane, the default receive path: the chain arrives
/// newest first, the newer commit is retained, and applying the older one drains
/// it in the same pass — Bob reaches Alice's epoch and decrypts her next fix
/// without ever sealing anything of his own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_receive_only_member_drains_a_chained_backlog_on_the_live_plane() {
    let fx = build_circle().await;
    let n = epoch(&fx.bob, &fx.group);
    let routing = ngid(&fx.bob, &fx.group);
    let [older, newer] = fx.chain_of_two().await;

    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let processor = EngineProcessor::new(Arc::clone(&fx.bob.circle), bus);

    let outcome = processor.process_group_event(&newer, &routing).await;
    assert_eq!(
        (outcome, epoch(&fx.bob, &fx.group)),
        (GroupProcessOutcome::Deferred, n),
        "precondition: the newer commit is sealed a whole epoch above Bob, so it \
         cannot peel and the engine retains it (`TransportDeferred`) rather than \
         applying it"
    );

    let _ = processor.process_group_event(&older, &routing).await;
    assert_eq!(
        epoch(&fx.bob, &fx.group),
        epoch(&fx.alice, &fx.group),
        "applying the older commit must drain the retained newer one in the same \
         pass: a member that receives without sending has nothing else that ever \
         would"
    );

    let fix = sealed_by(&fx.alice, &fx.group, 52.37).await;
    let _ = processor.process_group_event(&fix, &routing).await;
    assert!(
        routed_from(&mut rx).contains(&(routing.to_vec(), fx.alice.pubkey_hex())),
        "and the admin's next fix, sealed at the chain's tip, must reach the map"
    );
    only_loopback_was_dialled();
}

/// The open's drain on the live plane: a session opened over a retained row that the
/// previous process never drained converges when live sync starts — with no
/// inbound event and no send.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_sync_start_drains_a_backlog_an_earlier_process_retained() {
    let (fx, n) = build_circle().await.strand_bob_across_a_restart().await;

    let engine = LiveSyncCore::new_local(Arc::clone(&fx.bob.circle));
    engine
        .start(
            &[CircleSpec {
                group_id_hex: hex::encode(ngid(&fx.bob, &fx.group)),
                relays: vec![fx.relays[0].url().to_owned()],
            }],
            &[],
        )
        .await
        .expect("bob's engine starts over a relay that serves nothing");
    let reached = epoch(&fx.bob, &fx.group);
    let taken_in = engine.group_events_taken_in_for_test().len();
    let _ = engine.stop().await;

    assert_eq!(
        (reached, taken_in),
        (n + 2, 0),
        "the relay serves nothing, so the only thing that can move Bob is the \
         start's own advance over every circle the engine names"
    );
    only_loopback_was_dialled();
}

/// A proposal whose bytes are no event is not handed to a relay, and nothing
/// Haven says of it names anything (Rule 15): not the circle it was addressed
/// to, not its id, and none of its payload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unserializable_proposal_is_dropped_without_naming_anything() {
    use cgka_traits::maintenance::{MonotonicClock, WallClock};
    use cgka_traits::transport::{Timestamp, TransportEnvelope, TransportMessage, TransportSource};
    use cgka_traits::transport_adapter::{
        TransportAdapter as _, TransportEndpoint, TransportEndpointFailureKind,
        TransportPublishRequest, TransportPublishTarget,
    };
    use cgka_traits::{MemberId, MessageId};
    use haven_core::circle::{CircleStorage, CIRCLES_DB_FILENAME};
    use haven_core::nostr::mls::{CommitNotes, StorageConfig};
    use haven_core::relay::runtime_transport::runtime_transport;

    const GROUP: &str = "c7a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f";
    const ID: &str = "5eed0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2";
    let _ = world();
    let relay = ScriptedRelay::start();
    let dir = tempfile::tempdir().expect("a directory");
    let notes = CircleStorage::new(&dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("the circle store opens");
    let clocks = helpers::drive::MemberClocks::held();
    let transport = runtime_transport(
        nostr_sdk::prelude::Client::default(), // test witness: it dials nothing
        StorageConfig::in_memory_storage().expect("a store"),
        Arc::new(notes) as Arc<dyn CommitNotes>,
        Arc::clone(&clocks) as Arc<dyn WallClock>,
        clocks as Arc<dyn MonotonicClock>,
        Arc::default(),
    );
    transport.gate.set(DriveMode::Full);
    let routing = hex::decode(GROUP).expect("hex");
    let request = TransportPublishRequest {
        account_id: MemberId::new(vec![1; 32]),
        message: TransportMessage {
            id: MessageId::new(hex::decode(ID).expect("hex")),
            payload: format!("not json {GROUP} {ID}").into_bytes(),
            timestamp: Timestamp(0),
            causal_deps: Vec::new(),
            source: TransportSource(GROUP.to_string()),
            envelope: TransportEnvelope::GroupMessage {
                transport_group_id: routing.clone(),
            },
        },
        target: TransportPublishTarget::Group {
            group_id: GroupId::new(routing.clone()),
            transport_group_id: routing,
            endpoints: vec![TransportEndpoint(relay.url().to_owned())],
        },
        required_acks: 1,
    };

    let mut said = String::new();
    let lines = helpers::capture_haven_log(async {
        let refused = transport
            .adapter
            .publish(request)
            .await
            .expect_err("it is not sent");
        let failures = refused.publish_endpoint_failures();
        assert!(
            failures.len() == 1 && failures[0].kind == TransportEndpointFailureKind::NotExposed,
            "precondition: what is no event is refused before a byte is written"
        );
        said.clone_from(&failures[0].reason);
    })
    .await;

    assert_eq!(relay.offers(), 0, "a relay was handed what is no event");
    for needle in [GROUP, ID, relay.url()] {
        assert!(!said.contains(needle), "the refusal names something");
    }
    helpers::assert_no_needles(
        &helpers::haven_core_lines(&lines),
        &[GROUP, ID, relay.url()],
    );
}

/// A fix the open-time advance releases — retained unpeeled behind its circle's
/// commit — must reach the map under the circle it belongs to, never under
/// another circle the same plane is serving.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fix_the_open_advance_releases_is_routed_to_its_own_circle() {
    let fx = build_circle().await;
    // Circle B: Dave's, with Bob in it.
    let dave = CircleMember::new();
    let circle_b = found_circle(&dave, &[&fx.bob], &[fx.relays[0].url()]).await;
    let ngid_b = ngid(&fx.bob, &circle_b);

    // Circle A: Alice's fix is retained unpeeled behind her commit, which is
    // ingested but left to the plane's own advance.
    let [first, second] = &fx.relays;
    let commit = confirmed_commit(&fx.alice, &fx.group, &[first, second]).await;
    let stranded = sealed_by(&fx.alice, &fx.group, 52.37).await;
    is_handed(&fx.bob, [&stranded, &commit]).await;

    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let processor = EngineProcessor::new(Arc::clone(&fx.bob.circle), bus);
    processor.drain_open_advance().await;

    let dave_fix = sealed_by(&dave, &circle_b, 1.0).await;
    let _ = processor.process_group_event(&dave_fix, &ngid_b).await;

    let routed = routed_from(&mut rx);
    let alice = fx.alice.pubkey_hex();
    assert!(
        routed.contains(&(ngid(&fx.bob, &fx.group).to_vec(), alice.clone())),
        "the stranded fix must reach the map, under circle A; routed: {} line(s)",
        routed.len()
    );
    assert!(
        routed.contains(&(ngid_b.to_vec(), dave.pubkey_hex())),
        "premise: the same plane serves circle B"
    );
    assert!(
        !routed.contains(&(ngid_b.to_vec(), alice)),
        "and never under circle B, which the same plane serves"
    );
    only_loopback_was_dialled();
}

/// An advance made for another reason — a receive's, or a seal's pre-send
/// drain — never takes a circle out of the advances the engine named: only a
/// plane that drains them takes them, so an advance that left the circle
/// unfinished cannot leave it to nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_advance_made_for_another_reason_never_takes_a_circle_out_of_the_owed_set() {
    let fx = build_circle().await;
    let (bob, state) = (&fx.bob, fx.bob.circle.receive_state());
    let [older, newer] = fx.chain_of_two().await;
    for (commit, by_a_seal) in [(older, false), (newer, true)] {
        // A commit whose window has passed, so that the advance shows.
        let _ = bob
            .circle
            .ingest_for_test(&commit)
            .await
            .expect("the engine takes the commit");
        bob.clocks.pass_the_window();
        let _ = state.take_owed_advance();
        state.owe_advance(std::slice::from_ref(&fx.group));
        let before = epoch(bob, &fx.group);

        if by_a_seal {
            let _ = bob
                .circle
                .seal_location_driven(
                    &fx.group,
                    &LocationMessage::new(1.0, 2.0),
                    DriveMode::FinishOnly,
                    0,
                )
                .await
                .expect("the send runs");
        } else {
            advances_once(bob, &fx.group).await;
        }

        assert_eq!(
            epoch(bob, &fx.group),
            before + 1,
            "premise: the circle was advanced (by a seal: {by_a_seal})"
        );
        assert!(
            state.take_owed_advance().contains(&fx.group),
            "an incidental advance took the circle out of the owed set (by a seal: {by_a_seal})"
        );
    }
    only_loopback_was_dialled();
}

/// Before the first plane of a reopened session, in each arm: nothing, a seal
/// on the quiet circle, or a seal on the backlog circle itself.
#[derive(Clone, Copy, Debug)]
enum BeforeThePlane {
    Nothing,
    SealOnQuiet,
    SealOnBacklog,
}

/// A reopened session advances exactly the circles the engine names at its
/// open. Circle A holds, from an earlier process, a commit buffered with the
/// admin's fix retained unpeeled behind it — and no relay holds anything for
/// A — while circle B is quiet. The first plane drains A to the admin's
/// epoch and the fix reaches the store, and gives B no advance: whether that
/// plane comes first, comes after a seal on B has collected the engine's
/// one-shot names, or after a seal on A advanced A for its own reasons.
///
/// An advance of B would show: B is given a commit whose window has passed,
/// which the next advance of B, whoever makes it, applies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_session_advances_exactly_the_circles_the_engine_names_at_its_open() {
    for arm in [
        BeforeThePlane::Nothing,
        BeforeThePlane::SealOnQuiet,
        BeforeThePlane::SealOnBacklog,
    ] {
        let fx = build_circle().await;
        let [first, second] = &fx.relays;
        let dave = CircleMember::new();
        let quiet = found_circle(&dave, &[&fx.bob], &[first.url()]).await;

        let commit = confirmed_commit(&fx.alice, &fx.group, &[first, second]).await;
        let retained = sealed_by(&fx.alice, &fx.group, 52.37).await;
        is_handed(&fx.bob, [&retained, &commit]).await;
        let behind = epoch(&fx.bob, &fx.group);
        let bob = fx.bob.reopen();
        assert!(
            epoch(&bob, &fx.group) == behind,
            "premise: opening the session drains nothing by itself ({arm:?})",
        );

        let sealed_on = match arm {
            BeforeThePlane::Nothing => None,
            BeforeThePlane::SealOnQuiet => Some(&quiet),
            BeforeThePlane::SealOnBacklog => Some(&fx.group),
        };
        if let Some(group) = sealed_on {
            let _ = bob
                .circle
                .seal_location_driven(
                    group,
                    &LocationMessage::new(1.0, 2.0),
                    DriveMode::FinishOnly,
                    0,
                )
                .await
                .expect("the send runs");
        }

        // What the engine named at the open, set aside while B is given its
        // commit, which names B.
        bob.circle.recover_owed_outputs().await;
        let state = bob.circle.receive_state();
        let named = state.take_owed_advance();
        assert!(
            named == [fx.group.clone()],
            "the engine named another set of circles than the backlog alone ({arm:?})"
        );
        let bait = confirmed_commit(&dave, &quiet, &[first, second]).await;
        let _ = bob
            .circle
            .ingest_for_test(&bait)
            .await
            .expect("the engine takes the commit");
        bob.clocks.pass_the_window();
        let quiet_stood = epoch(&bob, &quiet);
        let _ = state.take_owed_advance();
        state.owe_advance(&named);

        let processor = EngineProcessor::new(Arc::clone(&bob.circle), EventBus::new());
        processor.drain_open_advance().await;

        assert_eq!(
            epoch(&bob, &fx.group),
            epoch(&fx.alice, &fx.group),
            "the first plane did not drain the circle the engine named ({arm:?})",
        );
        assert!(
            stored_fix(&bob, &fx.group, &fx.alice, 52.37),
            "the fix retained behind the commit never reached the store ({arm:?})",
        );
        assert_eq!(
            epoch(&bob, &quiet),
            quiet_stood,
            "the first plane advanced a circle nobody named ({arm:?})",
        );
        resolve(&bob, &quiet).await;
        assert_eq!(
            epoch(&bob, &quiet),
            quiet_stood + 1,
            "premise: an advance of the quiet circle would have shown ({arm:?})"
        );
    }
    only_loopback_was_dialled();
}

/// How long until MDK next tries a deferred peel of `group`'s: 0 when one is
/// untried at the circle's epoch.
async fn next_peel_try(member: &CircleMember, group: &GroupId) -> Option<u64> {
    member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold")
        .local(Some(group), |rt| rt.deferred_peel_cutoff_delay_ms(group))
        .unwrap_or_else(|_| panic!("the schedule is read"))
}

async fn owes_an_advance(member: &CircleMember, group: &GroupId) -> bool {
    let mut rx = member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold");
    still_owes_advance(&mut rx, group)
}

/// One advance of `group`, and no more.
async fn advances_once(member: &CircleMember, group: &GroupId) {
    let mut rx = member
        .host()
        .receive(DriveMode::FinishOnly)
        .await
        .expect("a hold");
    let advanced = member
        .circle
        .receive_state()
        .advance(&mut rx, member.host(), group, Duration::ZERO)
        .await;
    drop(rx);
    assert!(matches!(advanced, Ok(Ok(_))), "the advance runs");
}

/// A deferred peel owes its circle an advance only while it is due to be
/// tried again — re-armed by a new epoch. One that has had its try at the
/// current epoch answers only its remaining residence (up to 30 days), and
/// owes nothing: an undecryptable envelope anyone with the public tag can
/// publish must not make every claim point re-advance the circle for a
/// month.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tried_deferred_peel_owes_no_advance_and_a_rearmed_one_does() {
    let relay = ScriptedRelay::start();
    let fx = circle_of(
        (0..3).map(|_| CircleMember::new()).collect(),
        &[relay.url()],
    )
    .await;
    let (admin, member) = (fx.admin(), &fx.members[1]);
    let like = sealed_by(admin, &fx.group, 1.0).await;
    for index in 0..3 {
        let _ = member
            .circle
            .ingest_for_test(&unopenable(&like, index))
            .await
            .expect("the envelope is deferred");
    }
    resolve(member, &fx.group).await;
    assert!(
        next_peel_try(member, &fx.group)
            .await
            .is_some_and(|wait| wait > 0)
            && !owes_an_advance(member, &fx.group).await,
        "rows that have had their try at the epoch they arrived in owe the circle nothing"
    );

    let sent = group_messages(&relay).len();
    let removed = admin
        .circle
        .remove_members_driven(&fx.group, &[fx.members[2].pubkey_hex()])
        .await
        .expect("the removal is asked for");
    assert!(removed.status == EvolutionStatus::Confirmed, "premise");
    let removal = group_messages(&relay).remove(sent);
    let before = epoch(member, &fx.group);
    let _ = member
        .circle
        .ingest_for_test(&removal)
        .await
        .expect("the engine takes the removal");
    // The advance that applies the removal is cut after one try, so the new
    // epoch leaves the others untried.
    let (db, key) = mls_db(member.dir.path());
    slow_deferred_peel_writes_for_test(&db, &key, 1).expect("arm the slow try");
    member.clocks.pass_the_window();
    for _ in 0..MAX_CONVERGENCE_RETICKS {
        if epoch(member, &fx.group) > before {
            break;
        }
        advances_once(member, &fx.group).await;
    }
    assert_eq!(epoch(member, &fx.group), before + 1, "premise: applied");
    assert_eq!(
        next_peel_try(member, &fx.group).await,
        Some(0),
        "premise: the new epoch re-armed the rows"
    );
    assert!(
        owes_an_advance(member, &fx.group).await,
        "a deferred peel the new epoch re-armed is owed an advance"
    );

    while next_peel_try(member, &fx.group).await == Some(0) {
        advances_once(member, &fx.group).await;
    }
    assert!(
        next_peel_try(member, &fx.group).await.is_some(),
        "premise: the rows are still kept, every row tried at this epoch"
    );
    assert!(
        !owes_an_advance(member, &fx.group).await,
        "rows that only wait out their residence owe the circle nothing"
    );
    only_loopback_was_dialled();
}
