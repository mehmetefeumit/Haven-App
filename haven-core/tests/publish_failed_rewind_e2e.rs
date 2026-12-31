//! A commit whose publish failed stays unapplied (Security Rule 13).
//!
//! MDK's rollback rewinds the staged commit and keeps the commit's own row,
//! which no convergence pass takes as input
//! (`docs/MDK_UPSTREAM_TRACKER.md` T-ROLLBACK-RESURRECT). This pins that none
//! afterwards, however long it is served and across a restart, applies the
//! commit: this device alone would stand at an epoch no peer can reach.

mod helpers;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use haven_core::nostr::mls::storage::{set_engine_write_fault_for_test, EngineWrite};
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::set_discovery_relays_for_test;
use helpers::drive::{
    epoch, has_fix, ngid, records_of, sealed_by, settle, staged, HOUR_MS, MINUTE_MS,
};
use helpers::stranded::{mls_db, newest_commit_row, parks, split};
use helpers::{
    assert_no_needles, capture_haven_log, haven_core_lines, setup_circle, CircleFixture,
    CircleMember,
};

/// The way to a relay: shut, every dial meets a closed socket, so nothing a
/// member sends can have been read.
struct Door {
    way: String,
    open: Arc<AtomicBool>,
}

impl Door {
    async fn to(relay: &ScriptedRelay) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let behind = relay.url().trim_start_matches("ws://").to_owned();
        let open = Arc::new(AtomicBool::new(true));
        let opened = Arc::clone(&open);
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                if !opened.load(Ordering::Acquire) {
                    continue;
                }
                let behind = behind.clone();
                tokio::spawn(async move {
                    if let Ok(mut relay) = tokio::net::TcpStream::connect(behind).await {
                        let _ = tokio::io::copy_bidirectional(&mut caller, &mut relay).await;
                    }
                });
            }
        });
        Self {
            way: format!("ws://127.0.0.1:{port}"),
            open,
        }
    }

    fn stands_open(&self, open: bool) {
        self.open.store(open, Ordering::Release);
    }
}

/// The process's discovery plane, a loopback relay: whatever a drive looks up,
/// it asks nobody else.
static DISCOVERY: LazyLock<ScriptedRelay> = LazyLock::new(|| {
    let relay = ScriptedRelay::start();
    relay.serve_kept();
    set_discovery_relays_for_test(vec![relay.url().to_owned()]).expect("installed once");
    relay
});

async fn circle_at(way: &str) -> CircleFixture {
    LazyLock::force(&DISCOVERY);
    setup_circle(2, &[way]).await
}

/// A circle of two on one relay, that relay, and another to move it to.
async fn on_a_relay() -> (CircleFixture, ScriptedRelay, ScriptedRelay) {
    let relay = ScriptedRelay::start();
    let fx = circle_at(relay.url()).await;
    (fx, relay, ScriptedRelay::start())
}

fn refusing(relay: &ScriptedRelay) {
    relay.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
}

fn relays_of(member: &CircleMember, group: &GroupId) -> Vec<String> {
    member
        .host()
        .read_groups(|groups| groups.group_routing(group))
        .expect("the routing is read")
        .1
}

/// Every convergence a receive plane and a drive in front could serve, more
/// often than any deadline the engine keeps.
async fn converge_for_long(member: &CircleMember, group: &GroupId) {
    for _ in 0..4 {
        let _ = settle(member, group).await;
        member.clocks.advance(Duration::from_millis(HOUR_MS));
        let drive = member.circle.drive_foreground(0).await.expect("a hold");
        assert!(!drive.resumed.errored, "the drive was refused");
    }
}

/// The circle stands where it stood before the change, and nothing is left
/// that a later pass could apply or send.
async fn is_as_it_was(member: &CircleMember, group: &GroupId, before: &(u64, Vec<String>)) {
    assert_eq!(
        epoch(member, group),
        before.0,
        "the rolled-back commit was merged: no relay has it, so no peer will \
         ever reach the epoch it moved this device to"
    );
    assert!(
        relays_of(member, group) == before.1,
        "the undone change took effect"
    );
    assert!(
        staged(member, group).await.is_none() && records_of(member, group).await.is_empty(),
        "something is left for a later pass"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rolled_back_commit_is_never_merged_by_a_later_convergence() {
    let (fx, relay, moved) = on_a_relay().await;
    let (admin, _, group) = split(fx);
    let before = (epoch(&admin, &group), relays_of(&admin, &group));
    let offers = relay.offers();
    refusing(&relay);

    let made = admin
        .circle
        .update_circle_relays_driven(&group, &[moved.url().to_owned()])
        .await
        .expect("the change is asked for");
    assert_eq!(made.status, EvolutionStatus::RolledBack);
    assert_eq!(relay.offers(), offers + 1, "premise: the relay refused it");
    assert!(
        newest_commit_row(&admin, &group).is_some(),
        "premise: the undone commit's own row is still stored",
    );
    is_as_it_was(&admin, &group, &before).await;

    converge_for_long(&admin, &group).await;
    is_as_it_was(&admin, &group, &before).await;
    let admin = admin.reopen();
    converge_for_long(&admin, &group).await;
    is_as_it_was(&admin, &group, &before).await;
    assert_eq!(
        relay.offers(),
        offers + 1,
        "the undone commit was sent again"
    );
}

/// A rollback the store refuses is not half made: the call fails, by a kind
/// alone, the commit stays staged and recorded, and the circle's next advance
/// undoes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_that_cannot_be_stored_says_so_without_an_identifier() {
    let (fx, relay, moved) = on_a_relay().await;
    let admin = fx.admin();
    let before = (epoch(admin, &fx.group), relays_of(admin, &fx.group));
    let (db, key) = mls_db(admin.dir.path());
    let offers = relay.offers();
    refusing(&relay);

    let write = EngineWrite::OwnCommitIntentDelete;
    set_engine_write_fault_for_test(&db, &key, write, true).expect("arm");
    let mut made = None;
    let lines = capture_haven_log(async {
        let asked = [moved.url().to_owned()];
        made = Some(
            admin
                .circle
                .update_circle_relays_driven(&fx.group, &asked)
                .await,
        );
    })
    .await;
    set_engine_write_fault_for_test(&db, &key, write, false).expect("disarm");

    let refused = made.expect("ran").expect_err("the call fails");
    let group = hex::encode(fx.group.as_slice());
    let ngid = hex::encode(ngid(admin, &fx.group));
    let needles = [
        group.as_str(),
        ngid.as_str(),
        &admin.pubkey_hex(),
        relay.url().trim_start_matches("ws://"),
        moved.url().trim_start_matches("ws://"),
    ];
    for said in [format!("{refused:?}"), refused.to_string()] {
        assert!(!needles.iter().any(|needle| said.contains(needle)));
    }
    assert_no_needles(&haven_core_lines(&lines), &needles);
    assert!(
        staged(admin, &fx.group).await.is_some() && records_of(admin, &fx.group).await.len() == 1,
        "a rollback that was not stored let go of the commit",
    );
    assert_eq!(epoch(admin, &fx.group), before.0);

    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let _ = settle(admin, &fx.group).await;
    is_as_it_was(admin, &fx.group, &before).await;
    assert_eq!(
        relay.offers(),
        offers + 1,
        "a final refusal was asked again"
    );
    assert_eq!(moved.offers(), 0);
}

/// The same when a later drive undoes the commit, from its record and in
/// another process, with a peer's location waiting behind it.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_rolled_back_through_its_fanout_is_never_merged_by_a_later_convergence() {
    let (relay, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
    let door = Door::to(&relay).await;
    let (admin, others, group) = split(circle_at(&door.way).await);
    let before = (epoch(&admin, &group), relays_of(&admin, &group));
    door.stands_open(false);
    let made = admin
        .circle
        .update_circle_relays_driven(&group, &[moved.url().to_owned()])
        .await
        .expect("the change is asked for");
    assert_eq!(made.status, EvolutionStatus::Unresolved);
    let sealed = sealed_by(&others[0], &group, 7.0).await;
    assert!(parks(&admin, &sealed).await, "premise: held unread");

    let admin = admin.reopen();
    refusing(&relay);
    door.stands_open(true);
    let offers = relay.offers();
    admin.clocks.advance(Duration::from_millis(5 * MINUTE_MS));
    let drive = admin.circle.drive_foreground(0).await.expect("a hold");
    assert_eq!(relay.offers(), offers + 1, "premise: the relay refused it");
    is_as_it_was(&admin, &group, &before).await;
    assert!(
        has_fix(&drive.resumed.replayed, &others[0], 7.0),
        "what waited behind the undone commit was not handed on",
    );

    converge_for_long(&admin, &group).await;
    is_as_it_was(&admin, &group, &before).await;
    let admin = admin.reopen();
    converge_for_long(&admin, &group).await;
    is_as_it_was(&admin, &group, &before).await;
    assert_eq!(
        relay.offers(),
        offers + 1,
        "the undone commit was sent again"
    );
    assert_eq!(moved.offers(), 0);
}
