//! Send-side publish-before-apply (Security Rule 13).
//!
//! A staged MLS commit is confirmed only once a relay has returned an OK-ack.
//! Confirming a merely-*sent* commit would advance the local epoch while every
//! peer is still at the old one, and no later message would decrypt on either
//! side. "Sent" and "acked" are different facts, and only the relay can supply
//! the second one.
//!
//! Two tiers, both over real sockets:
//!
//! 1. **The wire tells the truth** — [`RelayManager`], which publishes what
//!    has no durable record, reports success for an `OK true` and for nothing
//!    else.
//! 2. **The decision follows the truth** — the three commit-bearing changes,
//!    each crossed with every way its relay can answer, asserting what the
//!    engine actually did: an epoch, roster or relay list that moved only on
//!    an ack, a commit undone only when its relay proved it does not hold it,
//!    and one that may have landed, or never left, kept. The founding create
//!    is crossed with the same answers to pin the opposite promise: it has no
//!    commit to confirm, so no answer rolls it back.

mod helpers;

use std::collections::BTreeSet;

use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::{allow_ws_loopback_for_test, RelayManager};
use helpers::drive::{epoch, roster, staged};
use helpers::{invitable, setup_circle, CircleFixture, CircleMember};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind};

// ── Tier 1: the wire tells the truth ─────────────────────────────────────────

/// Whether the relay at `url` acknowledged a publish, as [`RelayManager`]
/// reports it: an unacknowledged one is an `Err`, never an `Ok` a caller that
/// only checks for a thrown error could read as sent.
async fn acknowledged(url: &str) -> bool {
    let event = EventBuilder::new(Kind::RelayList, "")
        .finalize(&Keys::generate())
        .expect("an event signs");
    let sent = RelayManager::new()
        .publish_event(&event, &[url.to_owned()])
        .await;
    sent.is_ok_and(|result| {
        assert_eq!(result.accepted_by.len(), 1, "an `Ok` nothing acknowledged");
        true
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_ok_acks_is_an_ack() {
    let relay = ScriptedRelay::start();
    assert!(acknowledged(relay.url()).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_returns_ok_false_is_not_an_ack() {
    let relay = ScriptedRelay::start();
    relay.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
    assert!(!acknowledged(relay.url()).await);
    assert!(relay.offers() > 0, "premise: the relay was asked");
}

/// The rule's core distinction: the relay took the event and stayed silent.
///
/// Costs the production publish budget, about half a minute: the wait is the
/// product's own and the outcome does not depend on how long it takes.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_takes_the_event_and_never_answers_is_not_an_ack() {
    let relay = ScriptedRelay::start();
    relay.on_publish(|_| Verdict::KeepSilently);
    assert!(!acknowledged(relay.url()).await);
    assert!(!relay.published().is_empty(), "premise: the relay took it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_transport_is_not_an_ack() {
    let _ = allow_ws_loopback_for_test();
    assert!(!acknowledged(&broken_transport().await).await);
}

/// A TCP endpoint that accepts every connection and drops it before the
/// `WebSocket` handshake. A closed port would do, but something else could
/// take it.
async fn broken_transport() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    format!("ws://{addr}")
}

// ── Tier 2: the decision follows the truth ───────────────────────────────────

/// How the relay an event is sent to behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wire {
    /// `OK true`.
    Acks,
    /// `OK false`, for a reason of the relay's own.
    Refuses,
    /// `OK false`, `auth-required:`.
    DemandsAuth,
    /// The event is written and the connection ends with no answer.
    NeverAnswers,
    /// No connection: the relay never gets the event.
    Unreachable,
}

const WIRES: [Wire; 5] = [
    Wire::Acks,
    Wire::Refuses,
    Wire::DemandsAuth,
    Wire::NeverAnswers,
    Wire::Unreachable,
];

impl Wire {
    /// Such a relay's address, and the relay where there is one.
    async fn relay(self) -> (String, Option<ScriptedRelay>) {
        let relay = ScriptedRelay::start();
        relay.on_publish(match self {
            Self::Acks => |_: &Event| Verdict::Keep,
            Self::Refuses => |_: &Event| Verdict::Refuse("blocked: not here".to_owned()),
            Self::DemandsAuth => |_: &Event| Verdict::Refuse("auth-required: who?".to_owned()),
            Self::NeverAnswers => |_: &Event| Verdict::HangUp,
            Self::Unreachable => return (broken_transport().await, None),
        });
        (relay.url().to_owned(), Some(relay))
    }

    const fn acks(self) -> bool {
        matches!(self, Self::Acks)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Invite,
    Removal,
    Relays,
}

/// A change `wire` answers for: applied if and only if the relay acknowledged
/// it, undone only when the relay proved it does not hold it, and otherwise
/// kept pending. For a removal only `auth-required:` is that proof.
fn expected(change: Change, wire: Wire) -> EvolutionStatus {
    match wire {
        Wire::Acks => EvolutionStatus::Confirmed,
        Wire::DemandsAuth => EvolutionStatus::RolledBack,
        Wire::Refuses if change != Change::Removal => EvolutionStatus::RolledBack,
        Wire::Refuses | Wire::NeverAnswers | Wire::Unreachable => EvolutionStatus::Unresolved,
    }
}

fn group_relays(member: &CircleMember, group: &GroupId) -> BTreeSet<String> {
    member
        .host()
        .read_groups(|groups| groups.group_routing(group))
        .expect("routing")
        .1
        .into_iter()
        .collect()
}

/// A circle of two whose one relay behaves as `wire`, and that relay.
async fn circle_on(wire: Wire) -> (CircleFixture, String, Option<ScriptedRelay>) {
    let (url, relay) = wire.relay().await;
    let fx = setup_circle(2, &[&url]).await;
    (fx, url, relay)
}

/// What every cell shares: the status, whether the commit is still pending,
/// and the epoch, which moves only past a commit a relay acknowledged.
async fn assert_resolved(
    fx: &CircleFixture,
    (change, wire): (Change, Wire),
    status: EvolutionStatus,
    before: u64,
    relay: Option<&ScriptedRelay>,
) {
    let expected = expected(change, wire);
    assert_eq!(status, expected, "{wire:?}");
    assert_eq!(
        staged(fx.admin(), &fx.group).await.is_some(),
        expected == EvolutionStatus::Unresolved,
        "{wire:?}: an unsettled commit was dropped, or a settled one kept"
    );
    assert_eq!(
        epoch(fx.admin(), &fx.group),
        before + u64::from(wire.acks()),
        "{wire:?}: the epoch"
    );
    assert!(
        relay.is_none_or(|relay| relay.offers() == 1),
        "{wire:?}: the commit was not put to its relay exactly once"
    );
}

/// The invitee joins the roster only at an epoch the group actually received.
#[tokio::test(flavor = "multi_thread")]
async fn add_members_confirms_only_on_an_ack() {
    for wire in WIRES {
        let inbox = ScriptedRelay::start();
        let (fx, _, relay) = circle_on(wire).await;
        let before = epoch(fx.admin(), &fx.group);
        let carol = CircleMember::new();
        let invited = invited_at(&carol, inbox.url()).await;

        let circle = &fx.admin().circle;
        let made = circle
            .add_members_driven(&fx.group, &[invited])
            .await
            .expect("the change is asked for");

        let cell = (Change::Invite, wire);
        assert_resolved(&fx, cell, made.status, before, relay.as_ref()).await;
        if made.status == EvolutionStatus::Unresolved {
            // The engine lists a pending commit's roster as if it had merged.
            continue;
        }
        assert_eq!(
            roster(fx.admin(), &fx.group).contains(&carol.pubkey_hex()),
            wire.acks(),
            "{wire:?}: the roster"
        );
    }
}

/// An eviction is applied only on an ack: a local epoch past one no peer
/// received would leave the removed member holding the key material every
/// remaining member is using.
#[tokio::test(flavor = "multi_thread")]
async fn remove_members_confirms_only_on_an_ack() {
    for wire in WIRES {
        let (fx, _, relay) = circle_on(wire).await;
        let before = epoch(fx.admin(), &fx.group);
        let bob = fx.members[1].pubkey_hex();

        let circle = &fx.admin().circle;
        let made = circle
            .remove_members_driven(&fx.group, std::slice::from_ref(&bob))
            .await
            .expect("the change is asked for");

        let cell = (Change::Removal, wire);
        assert_resolved(&fx, cell, made.status, before, relay.as_ref()).await;
        if made.status == EvolutionStatus::Unresolved {
            // The engine lists a pending commit's roster as if it had merged.
            continue;
        }
        assert_eq!(
            roster(fx.admin(), &fx.group).contains(&bob),
            !wire.acks(),
            "{wire:?}: the roster"
        );
    }
}

/// The group never starts publishing to a relay set its members were never
/// told about.
#[tokio::test(flavor = "multi_thread")]
async fn update_circle_relays_confirms_only_on_an_ack() {
    for wire in WIRES {
        let (fx, url, relay) = circle_on(wire).await;
        let before = epoch(fx.admin(), &fx.group);
        let relays_before = group_relays(fx.admin(), &fx.group);
        let moved = [url, "wss://moved.example.com".to_owned()];

        let circle = &fx.admin().circle;
        let made = circle
            .update_circle_relays_driven(&fx.group, &moved)
            .await
            .expect("the change is asked for");

        let cell = (Change::Relays, wire);
        assert_resolved(&fx, cell, made.status, before, relay.as_ref()).await;
        let expected = if wire.acks() {
            BTreeSet::from(moved)
        } else {
            relays_before
        };
        assert!(
            group_relays(fx.admin(), &fx.group) == expected,
            "{wire:?}: the routing set"
        );
    }
}

/// A founding create has no group message to send, so whatever becomes of its
/// Welcome the circle stands, its invitee on the roster, and nothing is
/// pending: it takes its next commit at once. A Welcome no relay took leaves
/// the invitee not yet joined, never the creator without its circle.
#[tokio::test(flavor = "multi_thread")]
async fn create_never_rolls_back() {
    for wire in WIRES {
        let circle_relay = ScriptedRelay::start();
        let (inbox, _relay) = wire.relay().await;
        let (alice, bob) = (CircleMember::new(), CircleMember::new());
        let invited = invited_at(&bob, &inbox).await;
        let config = CircleConfig::new("Founded").with_relays([circle_relay.url().to_owned()]);

        let created = alice
            .circle
            .create_circle_driven(&[invited], &config)
            .await
            .expect("the circle is created");
        let group = created.circle.mls_group_id;

        assert_eq!(
            created.outcome.welcomes_sent,
            usize::from(wire.acks()),
            "{wire:?}: a Welcome is delivered only on an ack"
        );
        assert!(
            alice
                .circle
                .get_circle(&group)
                .expect("the circle store is read")
                .is_some(),
            "{wire:?}: the circle is gone"
        );
        assert!(
            roster(&alice, &group).contains(&bob.pubkey_hex()),
            "{wire:?}: the invitee is not on the roster"
        );
        assert!(staged(&alice, &group).await.is_none(), "{wire:?}: pending");
        let moved = [
            circle_relay.url().to_owned(),
            "wss://moved.example.com".to_owned(),
        ];
        let next = alice
            .circle
            .update_circle_relays_driven(&group, &moved)
            .await
            .expect("the change is asked for");
        assert_eq!(next.status, EvolutionStatus::Confirmed, "{wire:?}: held");
    }
}

/// `member` as an inviter finds it, its one inbox relay at `inbox`.
async fn invited_at(member: &CircleMember, inbox: &str) -> MemberKeyPackage {
    MemberKeyPackage {
        inbox_relays: vec![inbox.to_owned()],
        ..invitable(member).await
    }
}
