//! A drive finishes the leave cascade it started, and is bounded without
//! losing anything.
//!
//! Confirming a peer's eviction ends in the engine's replay, which can apply the
//! NEXT leaver's proposal and schedule the next eviction. Every eviction is made
//! by MDK's runtime under a durable record: the drive says when a relay that
//! did not answer is due again, and the next eviction is made at the next
//! drive after it falls due, so a cascade is finished by the foreground's
//! drives alone — no later event has to arrive to notice it. What bounds a drive is its wake's budget: a circle it
//! cannot see through is not begun, and its record stays stored, staged and
//! unattempted for the next drive. Nothing is ever rolled back to tidy up.
//!
//! # How a cascade is staged here
//!
//! A `SelfRemove` proposal is valid only in its source epoch, so leavers cannot
//! all propose up front: each one has to propose at the epoch the PREVIOUS
//! eviction produced. The circle's relay takes each eviction and withholds its
//! word the first time, so the eviction is pending while the remaining devices
//! apply it and the next leaver proposes off the back of it; that proposal
//! waits, unread, behind the pending eviction, and nothing is delivered after
//! it.

mod helpers;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cgka_traits::maintenance::WallClock;
use cgka_traits::OutboundFanout;
use haven_core::nostr::mls::types::{EpochState, GroupId};
use haven_core::relay::fanout::{FanoutClock, RESUME_BUDGET_MS, ROW_BUDGET_MS};
use haven_core::relay::live_sync::{EngineProcessor, EventBus, LiveDriver, LiveSyncEvent};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use helpers::drive::{
    epoch, is_at, leave_of, make_a_departure_due, ngid, records_of, roster, sealed_by, staged,
    stored_fix, takes_in, MemberClocks, HOUR_MS, MINUTE_MS,
};
use helpers::stranded::parks;
use helpers::{found_circle, setup_circle, CircleMember};
use nostr::prelude::{Event, EventId};

// ============================================================================
// Fixture
// ============================================================================

/// A member's wall clock as the live plane's drive reads it.
struct Wall(Arc<MemberClocks>);

impl FanoutClock for Wall {
    fn now_ms(&self) -> u64 {
        WallClock::now_ms(&*self.0)
    }
}

/// A live plane over `member` whose drive runs on its clocks.
fn plane(member: &CircleMember, bus: EventBus) -> EngineProcessor {
    EngineProcessor::with_driver(
        Arc::clone(&member.circle),
        bus,
        LiveDriver {
            clock: Arc::new(Wall(Arc::clone(&member.clocks))),
        },
    )
}

/// A circle's relay, and the changes it was handed, in order, each as often
/// as it was handed it. A location it takes.
struct Judge {
    relay: ScriptedRelay,
    handed: Arc<Mutex<Vec<Event>>>,
}

impl Judge {
    fn new() -> Self {
        let judge = Self {
            relay: ScriptedRelay::start(),
            handed: Arc::default(),
        };
        judge.decides(|_| Verdict::Keep);
        judge
    }

    /// Answers every change with `verdict`, told whether it was handed that
    /// event before.
    fn decides(&self, verdict: impl Fn(bool) -> Verdict + Send + Sync + 'static) {
        let handed = Arc::clone(&self.handed);
        self.relay.on_publish(move |event| {
            // Only a location expires.
            if event.tags.expiration().is_some() {
                return Verdict::Keep;
            }
            let mut handed = handed.lock().expect("the record");
            let again = handed.iter().any(|before| before.id == event.id);
            handed.push(event.clone());
            drop(handed);
            verdict(again)
        });
    }

    fn handed(&self) -> Vec<Event> {
        self.handed.lock().expect("the record").clone()
    }

    fn ids(&self) -> Vec<EventId> {
        self.handed().iter().map(|event| event.id).collect()
    }

    /// Forgets what it was handed so far.
    fn forget(&self) {
        self.handed.lock().expect("the record").clear();
    }
}

/// Whether `member`'s engine holds a commit of its own staged for `group`.
async fn holds_a_staged_commit(member: &CircleMember, group: &GroupId) -> bool {
    matches!(
        member
            .host()
            .reading()
            .await
            .expect("the session reads")
            .epoch_state(group),
        Some(EpochState::PendingPublish(_))
    )
}

/// The app comes to the front on `member`'s device: one full drive. How long
/// until it asks to be run again.
async fn drives(member: &CircleMember) -> Option<u64> {
    let drive = member.circle.drive_foreground(0).await.expect("a hold");
    assert!(!drive.resumed.errored, "the drive was refused");
    drive.resumed.retry_after_ms
}

/// Drives `member` until the drive asks for nothing more, passing each wait
/// the drive itself names.
async fn drive_until_settled(member: &CircleMember) {
    for _ in 0..24 {
        let Some(after) = drives(member).await else {
            return;
        };
        member
            .clocks
            .advance(Duration::from_millis(after.saturating_add(5)));
    }
    panic!("the drive never stopped asking to be run again");
}

/// One circle of Alice and one peer, who has left it.
struct Departed {
    group: GroupId,
    peer: CircleMember,
}

/// `count` circles of Alice's on `relay`, each one's only peer gone, and the
/// eviction each owes staged, recorded, sent once to a relay that withheld its
/// word, and due to be sent again. `relay` takes every change from here on.
async fn recorded_evictions(alice: &CircleMember, relay: &Judge, count: usize) -> Vec<Departed> {
    let mut departed = Vec::with_capacity(count);
    for _ in 0..count {
        let peer = CircleMember::new();
        let group = found_circle(alice, &[&peer], &[relay.relay.url()]).await;
        let leave = peer
            .circle
            .propose_leave(&group)
            .await
            .expect("the peer proposes its leave")
            .expect("a first leave in this epoch proposes");
        make_a_departure_due(alice, &group, &leave).await;
        departed.push(Departed { group, peer });
    }
    relay.decides(|_| Verdict::HangUp);
    let _ = drives(alice).await;
    assert!(
        relay.ids().len() == count && standing(alice, &departed).await.len() == count,
        "premise: each eviction is staged, recorded and sent once"
    );
    relay.forget();
    relay.decides(|_| Verdict::Keep);
    alice.clocks.advance(Duration::from_millis(HOUR_MS));
    departed
}

/// The records of the circles whose eviction is staged and recorded, neither
/// applied nor undone.
async fn standing(alice: &CircleMember, circles: &[Departed]) -> Vec<OutboundFanout> {
    let mut standing = Vec::new();
    for circle in circles {
        if holds_a_staged_commit(alice, &circle.group).await {
            let mut records = records_of(alice, &circle.group).await;
            assert!(records.len() == 1, "a staged eviction has one record");
            standing.append(&mut records);
        }
    }
    standing
}

/// Every one of `circles`' evictions is applied.
async fn assert_all_evicted(alice: &CircleMember, circles: &[Departed]) {
    for circle in circles {
        assert!(
            !holds_a_staged_commit(alice, &circle.group).await
                && !roster(alice, &circle.group).contains(&circle.peer.pubkey_hex()),
            "an eviction a relay acknowledged was not applied",
        );
    }
}

// ============================================================================
// The drive finishes the cascade it started
// ============================================================================

/// Three leavers, one after the other. Each eviction's CONFIRM is what applies
/// the next leaver's proposal and schedules the next eviction, so a foreground
/// whose drives made only what was due when the cascade began would leave two
/// leavers in the circle until some later event happened to arrive.
#[tokio::test(flavor = "multi_thread")]
async fn a_foregrounds_drives_finish_the_leave_cascade_they_started_with_no_event_arriving() {
    let relay = Judge::new();
    let fx = setup_circle(4, &[relay.relay.url()]).await;
    let (group, alice) = (fx.group.clone(), fx.admin());
    let peers = &fx.members[1..];
    relay.decides(|again| {
        if again {
            Verdict::Keep
        } else {
            Verdict::HangUp
        }
    });
    let mut leave = leave_of(&fx, 1).await;
    relay.forget();
    make_a_departure_due(alice, &group, &leave).await;
    let processor = plane(alice, EventBus::new());
    processor.for_test().set_background_burst(false);
    processor.for_test().drive_due().await;

    for generation in 0..peers.len() {
        let sent = relay.handed();
        assert!(
            sent.len() == 2 * generation + 1 && staged(alice, &group).await.is_some(),
            "every generation the cascade produced must be sent by the foreground's drives"
        );
        let remaining = &peers[generation + 1..];
        for peer in remaining {
            let before = epoch(peer, &group);
            takes_in(peer, &group, &[leave.clone(), sent[2 * generation].clone()]).await;
            assert!(
                epoch(peer, &group) == before + 1,
                "premise: the peers who remain applied it"
            );
        }
        if let Some(leaver) = remaining.first() {
            leave = leaver
                .circle
                .propose_leave(&group)
                .await
                .expect("the next leaver proposes")
                .expect("a first leave in this epoch proposes");
            assert!(
                parks(alice, &leave).await,
                "premise: the next proposal waits behind the pending eviction"
            );
        }
        // Nothing arrives from here on. The pending eviction is sent again
        // when the drive itself said; the next one, which that confirm
        // brings, is made at a wake the foreground has anyway.
        let next = 2 * (generation + 1) + usize::from(!remaining.is_empty());
        for _ in 0..4 {
            if relay.handed().len() == next {
                break;
            }
            let wait = processor.drive_retry_after_ms().unwrap_or(MINUTE_MS);
            alice
                .clocks
                .advance(Duration::from_millis(wait.saturating_add(5)));
            processor.for_test().drive_due().await;
        }
    }

    let sent = relay.ids();
    assert!(
        sent.len() == 2 * peers.len() && sent.chunks(2).all(|pair| pair[0] == pair[1]),
        "an eviction was made again instead of being sent again"
    );
    assert!(
        roster(alice, &group) == [alice.pubkey_hex()],
        "and applied: all three leavers are out, which only an applied commit does"
    );
    assert!(
        !holds_a_staged_commit(alice, &group).await,
        "no commit is left staged"
    );

    // A kill after the cascade: the same store opened again holds nothing a
    // next foreground would have to drive or report.
    drop(processor);
    let alice = fx.members.into_iter().next().expect("the admin").reopen();
    assert!(
        !holds_a_staged_commit(&alice, &group).await && records_of(&alice, &group).await.is_empty(),
        "a drive that finished its cascade left a record or a staged commit behind"
    );
}

// ============================================================================
// The location a drive's confirm replays reaches the plane
// ============================================================================

/// The eviction's publish-before-apply window holds whatever arrives behind
/// it unread. The drive's confirm replays that — and the plane has to be
/// handed the result, or the map shows nothing until the next delivery from
/// that peer.
#[tokio::test(flavor = "multi_thread")]
async fn a_location_replayed_by_a_drives_confirm_reaches_the_plane() {
    const CAROLS: f64 = 45.46;
    let relay = Judge::new();
    let fx = setup_circle(3, &[relay.relay.url()]).await;
    let (group, alice, carol) = (&fx.group, fx.admin(), &fx.members[2]);
    // Minted BEFORE the leave reaches her: a device holding a peer's pending
    // `SelfRemove` is send-gated, which is not this test's subject.
    let carol_fix = sealed_by(carol, group, CAROLS).await;
    let leave = leave_of(&fx, 1).await;
    make_a_departure_due(alice, group, &leave).await;
    relay.decides(|_| Verdict::HangUp);
    relay.forget();
    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    let processor = plane(alice, bus);
    processor.for_test().set_background_burst(false);
    processor.for_test().drive_due().await;
    assert!(
        holds_a_staged_commit(alice, group).await,
        "premise: Alice's eviction is staged"
    );
    let mut routed = || {
        let mut seen = false;
        while let Ok(event) = rx.try_recv() {
            if let LiveSyncEvent::Location {
                sender_pubkey,
                content,
                ..
            } = event
            {
                seen |= sender_pubkey == carol.pubkey_hex() && is_at(&content, CAROLS);
            }
        }
        seen
    };

    let _ = processor
        .process_group_event(&carol_fix, &ngid(alice, group))
        .await;
    assert!(
        !routed() && !stored_fix(alice, group, carol, CAROLS),
        "premise: her fix is held unread behind the eviction"
    );
    relay.decides(|_| Verdict::Keep);
    alice.clocks.advance(Duration::from_millis(HOUR_MS));
    processor.for_test().drive_due().await;

    let sent = relay.ids();
    assert!(
        sent.len() == 2 && sent[0] == sent[1] && routed(),
        "the plane was not handed the fix the drive's confirm replayed"
    );
    assert!(
        stored_fix(alice, group, carol, CAROLS),
        "and the core has persisted it, which is why no plane re-persists"
    );
}

// ============================================================================
// Every location is keyed off its OWN circle
// ============================================================================

/// A location reaches the bus under the circle its own event belongs to, never
/// under the subscription that happened to carry it: here another circle's
/// event, delivered on this circle's subscription.
#[tokio::test(flavor = "multi_thread")]
async fn a_location_reaches_the_bus_under_its_own_circle() {
    let relay = ScriptedRelay::start();
    let (alice, bob, dave) = (
        CircleMember::new(),
        CircleMember::new(),
        CircleMember::new(),
    );
    let home = found_circle(&alice, &[&bob], &[relay.url()]).await;
    let sibling = found_circle(&alice, &[&dave], &[relay.url()]).await;
    let dave_fix = sealed_by(&dave, &sibling, -22.9).await;

    let bus = EventBus::new();
    let mut rx = bus.subscribe();
    // Delivered on the HOME circle's subscription.
    let _ = EngineProcessor::new(Arc::clone(&alice.circle), bus)
        .process_group_event(&dave_fix, &ngid(&alice, &home))
        .await;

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
    assert!(
        routed.contains(&(ngid(&alice, &sibling).to_vec(), dave.pubkey_hex())),
        "a location must reach the bus under ITS OWN circle — the subscription \
         that carried it belongs to a circle that peer is not even in"
    );
    assert!(
        !routed
            .iter()
            .any(|(circle, _)| circle.as_slice() == ngid(&alice, &home).as_slice()),
        "and never under the circle whose subscription carried it"
    );
}

// ============================================================================
// What bounds a drive
// ============================================================================

/// A drive begins no circle it could not see through inside its wake: one
/// whose budget runs out after the first record sends that one alone. The
/// records it did not reach are stored, staged and unattempted — nothing is
/// rolled back, nothing dropped — and the next drive sends each exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn a_drive_stops_at_its_budget_and_every_record_it_did_not_reach_stands() {
    let (alice, relay) = (CircleMember::new(), Judge::new());
    let recorded = recorded_evictions(&alice, &relay, 3).await;
    let before = standing(&alice, &recorded).await;
    let processor = plane(&alice, EventBus::new());
    processor.for_test().set_background_burst(false);

    // Each send uses the whole of a drive's budget up.
    let clocks = Arc::clone(&alice.clocks);
    relay.decides(move |_| {
        clocks.advance(Duration::from_millis(RESUME_BUDGET_MS));
        Verdict::Keep
    });
    processor.for_test().drive_due().await;
    let first = relay.ids();
    assert_eq!(
        first.len(),
        1,
        "a drive began a circle its wake could not see through"
    );
    let after = standing(&alice, &recorded).await;
    assert!(
        after.len() == recorded.len() - 1 && after.iter().all(|record| before.contains(record)),
        "a record the drive did not reach was rolled back, dropped, ended or attempted",
    );

    relay.forget();
    relay.decides(|_| Verdict::Keep);
    processor.for_test().drive_due().await;
    let rest = relay.ids();
    assert!(
        rest.len() == recorded.len() - 1 && rest[0] != rest[1] && !rest.contains(&first[0]),
        "the next drive did not send each record it had not reached exactly once",
    );
    assert_all_evicted(&alice, &recorded).await;
}

/// A record driven again once its relay acknowledged it is not sent again:
/// one record, one send, and the second drive changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_driven_again_after_its_ack_is_sent_once() {
    let relay = Judge::new();
    let fx = setup_circle(3, &[relay.relay.url()]).await;
    let (group, alice) = (&fx.group, fx.admin());
    let leave = leave_of(&fx, 1).await;
    make_a_departure_due(alice, group, &leave).await;
    relay.forget();

    drive_until_settled(alice).await;
    let settled = epoch(alice, group);
    alice.clocks.advance(Duration::from_millis(HOUR_MS));
    drive_until_settled(alice).await;

    assert_eq!(
        relay.ids().len(),
        1,
        "one record, one send — a drive after the ack sent it again"
    );
    assert!(
        !roster(alice, group).contains(&fx.members[1].pubkey_hex())
            && epoch(alice, group) == settled,
        "the one resolution was not applied once and left as it was"
    );
}

/// A session that leaves the foreground — a pause, a stop, a logout — stops
/// its drive before it begins anything: no relay is called, and every record
/// stays as it was. The foreground that follows sends each, exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn a_teardown_stops_the_drive_without_losing_a_record() {
    let (alice, relay) = (CircleMember::new(), Judge::new());
    let recorded = recorded_evictions(&alice, &relay, 2).await;
    let before = standing(&alice, &recorded).await;
    let processor = plane(&alice, EventBus::new());

    processor.for_test().leave_foreground();
    processor.for_test().drive_due().await;
    assert!(
        relay.ids().is_empty(),
        "a drive ran after the session left the foreground"
    );
    assert!(
        standing(&alice, &recorded).await == before,
        "a teardown rolled back, ended or touched a record",
    );

    processor.for_test().set_background_burst(false);
    processor.for_test().drive_due().await;
    let sent = relay.ids();
    assert!(
        sent.len() == recorded.len() && sent[0] != sent[1],
        "the foreground did not send each record once"
    );
    assert_all_evicted(&alice, &recorded).await;
}

/// A background burst's drive is bounded by the burst's measured end: it
/// sends again the record that is due and fits, and begins none past it. What
/// it did not reach is stored and staged, and the next burst sends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_bursts_drive_stops_at_its_budget_with_every_record_still_standing() {
    let (alice, relay) = (CircleMember::new(), Judge::new());
    let recorded = recorded_evictions(&alice, &relay, 2).await;
    let before = standing(&alice, &recorded).await;
    let processor = plane(&alice, EventBus::new());

    let clocks = Arc::clone(&alice.clocks);
    relay.decides(move |_| {
        clocks.advance(Duration::from_millis(ROW_BUDGET_MS));
        Verdict::Keep
    });
    processor.for_test().set_background_burst(true);
    processor.for_test().set_burst_budget(Some(ROW_BUDGET_MS));
    processor.for_test().drive_due().await;
    assert_eq!(
        relay.ids().len(),
        1,
        "a burst's drive began a circle past its end"
    );
    let after = standing(&alice, &recorded).await;
    assert!(
        after.len() == 1 && before.contains(&after[0]),
        "a record the burst did not reach was rolled back, ended or attempted",
    );

    relay.forget();
    processor.for_test().set_background_burst(true);
    processor
        .for_test()
        .set_burst_budget(Some(4 * ROW_BUDGET_MS));
    processor.for_test().drive_due().await;
    assert_eq!(
        relay.ids().len(),
        1,
        "the next burst did not send the record the first one left once"
    );
    assert_all_evicted(&alice, &recorded).await;
}
