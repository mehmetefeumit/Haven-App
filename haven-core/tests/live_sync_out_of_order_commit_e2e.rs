//! Security finding F2's gate: what reaches a member out of order is kept and
//! released, never lost and never poisoned.
//!
//! MDK keeps a message of an epoch the member has not reached, durably, and
//! hands it on once stored convergence reaches that epoch. Haven does nothing
//! to recover one, so these tests go through the circle API alone and never
//! hand the early event in a second time: a device one epoch behind may never
//! be sent it again.
//!
//! - A location of epoch N+1 arrives before the commit that makes the epoch,
//!   and the process restarts in between.
//! - Commit C2 (N+1 to N+2) arrives before C1 (N to N+1).

mod helpers;

use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::scripted_relay::ScriptedRelay;
use helpers::drive::{epoch, has_fix, sealed_by, settle};
use helpers::{setup_circle, CircleMember};
use nostr::prelude::Event;

/// How many convergence passes a member is given to apply what it holds: one
/// pass is not promised to be enough, and a passing run needs fewer.
const PASSES: usize = 8;

/// A commit of `admin`'s that moves the circle onto `relay` and its epoch on
/// by one.
async fn admin_commit(admin: &CircleMember, group: &GroupId, relay: &ScriptedRelay) -> Event {
    let before = epoch(admin, group);
    let commit = admin
        .circle
        .update_relays_for_test(group, &[relay.url().to_owned()])
        .await
        .expect("the admin moves the circle");
    assert!(
        epoch(admin, group) == before + 1,
        "premise: the admin stands on its own commit"
    );
    commit
}

/// `member` takes `commit` in, and nothing after it: passes convergence until
/// it stands at `target`. Everything handed on.
async fn converges_to(
    member: &CircleMember,
    group: &GroupId,
    commit: &Event,
    target: u64,
) -> Vec<LocationMessageResult> {
    let mut handed = member
        .circle
        .ingest_for_test(commit)
        .await
        .expect("the commit is taken in");
    for _ in 0..PASSES {
        if epoch(member, group) == target {
            break;
        }
        handed.extend(settle(member, group).await);
    }
    assert!(
        epoch(member, group) == target,
        "the member did not converge on what it holds"
    );
    handed
}

/// Where the first location among `results` is.
fn first_location(results: &[LocationMessageResult]) -> Option<(f64, f64)> {
    results.iter().find_map(|result| match result {
        LocationMessageResult::Location { content, .. } => LocationMessage::from_string(content)
            .ok()
            .map(|at| (at.latitude, at.longitude)),
        _ => None,
    })
}

/// Whether `reader` reads a location `sender` seals now: what tells a twin
/// fork, whose members stand on one epoch number and hold different secrets.
async fn cross_decrypts(sender: &CircleMember, reader: &CircleMember, group: &GroupId) -> bool {
    let sealed = sealed_by(sender, group, 40.12).await;
    let handed = reader
        .circle
        .ingest_for_test(&sealed)
        .await
        .expect("the location is taken in");
    has_fix(&handed, sender, 40.12)
}

/// A location of an epoch its reader has not reached is kept across a restart
/// of the process, and handed on, whole, once the epoch's commit arrives.
#[tokio::test]
async fn future_epoch_app_message_buffers_then_releases_across_a_restart() {
    let (first, second) = (ScriptedRelay::start(), ScriptedRelay::start());
    let mut fx = setup_circle(2, &[first.url()]).await;
    let bob = fx.members.pop().expect("two members");
    let (alice, group) = (fx.admin(), &fx.group);
    let n = epoch(alice, group);
    assert!(epoch(&bob, group) == n, "premise: both start at N");

    let commit = admin_commit(alice, group, &second).await;
    let at = (48.85, 2.35);
    let (early, _, _) = alice
        .circle
        .seal_location_for_test(group, &LocationMessage::new(at.0, at.1))
        .await
        .expect("Alice seals at N+1");

    let mut handed = bob
        .circle
        .ingest_for_test(&early)
        .await
        .expect("the early location is taken in");
    handed.extend(settle(&bob, group).await);
    assert!(
        first_location(&handed).is_none(),
        "a location was handed on before its epoch exists here"
    );
    assert!(
        epoch(&bob, group) == n,
        "a message of a later epoch moved the member"
    );

    let bob = bob.reopen();
    assert!(epoch(&bob, group) == n, "the restart moved the member");

    let mut released = converges_to(&bob, group, &commit, n + 1).await;
    for _ in 0..PASSES {
        if first_location(&released).is_some() {
            break;
        }
        released.extend(settle(&bob, group).await);
    }
    let (latitude, longitude) =
        first_location(&released).expect("the kept location is handed on at N+1");
    assert!(
        (latitude - at.0).abs() < 1e-9 && (longitude - at.1).abs() < 1e-9,
        "the released location is not the one that was sealed"
    );
    assert!(
        cross_decrypts(alice, &bob, group).await,
        "the restarted member does not read a location sealed at N+1"
    );
}

/// A commit whose predecessor has not arrived is kept and does not apply; the
/// predecessor's arrival alone takes the member through both.
#[tokio::test]
async fn out_of_order_commit_recovers_when_predecessor_arrives() {
    let (first, second, third) = (
        ScriptedRelay::start(),
        ScriptedRelay::start(),
        ScriptedRelay::start(),
    );
    let fx = setup_circle(2, &[first.url()]).await;
    let (alice, bob, group) = (&fx.members[0], &fx.members[1], &fx.group);
    let n = epoch(alice, group);
    assert!(epoch(bob, group) == n, "premise: both start at N");

    let c1 = admin_commit(alice, group, &second).await;
    let c2 = admin_commit(alice, group, &third).await;

    let _ = bob
        .circle
        .ingest_for_test(&c2)
        .await
        .expect("the successor is taken in");
    let _ = settle(bob, group).await;
    assert!(
        epoch(bob, group) == n,
        "a commit applied ahead of its predecessor"
    );

    let _ = converges_to(bob, group, &c1, n + 2).await;
    assert!(
        cross_decrypts(alice, bob, group).await,
        "the member does not read a location sealed at N+2"
    );
}
