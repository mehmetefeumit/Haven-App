//! A relay another client's admin wrote into a circle's routing component, and
//! which Haven may not dial, costs the circle that one relay and nothing else.
//!
//! MDK admits any URL that parses to `ws` or `wss` into the component. An entry
//! Haven may not dial is dropped where the circle's own relay list and its
//! route are derived from the component; the component is never rewritten. A
//! routing id another client's admin rotates is followed, except onto one
//! another circle on the device holds.
//!
//! Real engines. Every relay a circle can use here is a loopback one the test
//! scripts. The entries Haven may not dial are only written and compared:
//! [`NoOtherDial`] ends each test by asserting that none was dialled.

mod catchup_world;
mod helpers;

use std::sync::Arc;
use std::time::Duration;

use cgka_traits::app_components::{
    encode_nostr_routing_v1, NostrRoutingV1, NOSTR_ROUTING_COMPONENT_ID,
};
use haven_core::circle::{
    set_location_relays_for_test, CircleConfig, CircleError, CircleHealth, DriveHold,
    LastKnownLocation, MemberKeyPackage, RepairOutcome,
};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{AppComponentData, GroupId, SendIntent};
use haven_core::relay::catchup::run_catchup_in_background;
use haven_core::relay::fanout::{
    EvolutionStatus, LeaveStatus, LocationPublish, LocationSeal, RecoveryCause, SendHeld,
    LEAVE_BOUND_MS,
};
use haven_core::relay::live_sync::{group_cursor_stream, CircleSpec, LiveSyncCore};
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::RelayManager;
use nostr::prelude::{
    Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind, RelayUrl, Tag, Timestamp,
};

use helpers::drive::{epoch, group_messages, ngid, records_of, staged, takes_in, HOUR_MS};
use helpers::removals::store;
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log, found_circle, haven_core_lines,
    invitable, joins, CircleMember,
};

/// A plaintext relay on a host that never resolves.
const REFUSED: &str = "ws://refused-entry.invalid";

/// An encrypted relay on a public host: one Haven may dial, so no circle here
/// that sends anything names it.
const PUBLIC: &str = "wss://public-entry.invalid";

/// Encrypted relays on hosts another client's admin may name and Haven may not
/// dial: loopback, private and link-local literals, and the loopback name.
const NON_PUBLIC: [&str; 6] = [
    "wss://127.0.0.1",
    "wss://10.0.0.1",
    "wss://192.168.1.1",
    "wss://[fe80::1]",
    "wss://[::1]",
    "wss://localhost",
];

/// What of [`NON_PUBLIC`] no log line may carry: each URL and each host that is
/// not also the loopback relays' own.
const NON_PUBLIC_NEEDLES: [&str; 10] = [
    "wss://127.0.0.1",
    "wss://10.0.0.1",
    "wss://192.168.1.1",
    "wss://[fe80::1]",
    "wss://[::1]",
    "wss://localhost",
    "10.0.0.1",
    "192.168.1.1",
    "fe80::1",
    "localhost",
];

// ── What is dialled ──────────────────────────────────────────────────────────

/// Asserts, when dropped, that this binary has dialled nothing but plaintext
/// relays on `127.0.0.1`: each is one a test started, or the refusing inbox of
/// [`invitable`], and none is an entry a component here names beside them.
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

// ── Another client's admin ───────────────────────────────────────────────────

/// A circle another client's admin founded, and that admin: what it writes
/// into the routing component goes straight to its engine, past what Haven
/// checks of its own.
struct Foreign {
    admin: CircleMember,
    group: GroupId,
}

impl Foreign {
    async fn founded_on(relay: &ScriptedRelay) -> Self {
        let admin = CircleMember::new();
        let group = found_circle(&admin, &[], &[relay.url()]).await;
        Self { admin, group }
    }

    /// The circle founded on `relay`, and `device` joined to it.
    async fn joined_by(device: &CircleMember, relay: &ScriptedRelay) -> Self {
        let foreign = Self::founded_on(relay).await;
        foreign.invites(&[device]).await;
        foreign
    }

    /// Invites `joiners` in one commit, and each joins.
    async fn invites(&self, joiners: &[&CircleMember]) {
        let welcomes = self.welcomes(joiners).await;
        for (joiner, welcome) in joiners.iter().zip(&welcomes) {
            joins(joiner, welcome).await;
        }
    }

    /// Invites `joiners` in one commit: each one's Welcome, in their order.
    async fn welcomes(&self, joiners: &[&CircleMember]) -> Vec<Event> {
        let mut packages: Vec<MemberKeyPackage> = Vec::new();
        for joiner in joiners {
            packages.push(invitable(joiner).await);
        }
        self.admin.clocks.pass_the_window();
        let (_, sent) = self
            .admin
            .circle
            .add_members_for_test(&self.group, &packages)
            .await
            .expect("the foreign admin invites");
        joiners
            .iter()
            .map(|joiner| {
                sent.iter()
                    .find(|welcome| {
                        welcome
                            .tags
                            .public_keys()
                            .any(|to| to == joiner.keys.public_key())
                    })
                    .expect("a welcome for each joiner")
                    .clone()
            })
            .collect()
    }

    /// Writes the routing component: the circle's traffic goes under `id` to
    /// `relays` from here on. The commit as `via`, the relay the circle had,
    /// was sent it, under the id it leaves.
    async fn routes(&self, id: [u8; 32], relays: &[&str], via: &ScriptedRelay) -> Event {
        writes_routing(&self.admin, &self.group, id, relays, via).await
    }

    /// [`Self::routes`] under the id the circle has.
    async fn names(&self, relays: &[&str], via: &ScriptedRelay) -> Event {
        let (id, _) = component_of(&self.admin, &self.group);
        self.routes(id, relays, via).await
    }

    /// [`Self::routes`] on the relays the circle has.
    async fn rotates(&self, to: [u8; 32], via: &ScriptedRelay) -> Event {
        self.routes(to, &[via.url()], via).await
    }
}

/// `by` writes `group`'s routing component straight to its engine; `via`, a
/// relay the circle had, acknowledges the commit.
async fn writes_routing(
    by: &CircleMember,
    group: &GroupId,
    id: [u8; 32],
    relays: &[&str],
    via: &ScriptedRelay,
) -> Event {
    let mut relays: Vec<String> = relays.iter().map(ToString::to_string).collect();
    relays.sort();
    let routing = NostrRoutingV1::new(id, relays).expect("MDK admits ws and wss");
    by.clocks.pass_the_window();
    let (sent_before, at) = (group_messages(via).len(), epoch(by, group));
    let made = by
        .host()
        .drive()
        .await
        .expect("a hold")
        .send_host_change(SendIntent::UpdateAppComponents {
            group_id: group.clone(),
            updates: vec![AppComponentData {
                component_id: NOSTR_ROUTING_COMPONENT_ID,
                data: encode_nostr_routing_v1(&routing).expect("the component encodes"),
            }],
        })
        .await;
    assert!(
        matches!(made, Ok(Ok(_))) && epoch(by, group) == at + 1,
        "premise: the routing change is applied where it was made",
    );
    let mut sent = group_messages(via).split_off(sent_before);
    assert_eq!(sent.len(), 1, "premise: the change was sent once");
    sent.remove(0)
}

// ── What the device holds ────────────────────────────────────────────────────

/// The routing id and the relays `group`'s component names, as the engine of
/// `member` holds them.
fn component_of(member: &CircleMember, group: &GroupId) -> ([u8; 32], Vec<String>) {
    let (id, mut relays) = member
        .host()
        .read_groups(|groups| groups.group_routing(group))
        .expect("the component is read");
    relays.sort();
    (id, relays)
}

/// The relays `group`'s own row lists.
fn relays_of(device: &CircleMember, group: &GroupId) -> Vec<String> {
    device
        .circle
        .get_circle(group)
        .expect("read the circle")
        .expect("the circle exists")
        .circle
        .relays
}

/// Every circle the device holds, each on the relay list its row carries:
/// what Dart hands the live session.
fn specs(device: &CircleMember) -> Vec<CircleSpec> {
    device
        .circle
        .get_circles()
        .expect("the circles are read")
        .into_iter()
        .map(|held| CircleSpec {
            group_id_hex: hex::encode(held.circle.nostr_group_id),
            relays: held.circle.relays,
        })
        .collect()
}

fn sorted(urls: &[&str]) -> Vec<String> {
    let mut urls: Vec<String> = urls.iter().map(ToString::to_string).collect();
    urls.sort();
    urls
}

/// What a location asked of `device` by the app in front is answered.
async fn seal(device: &CircleMember, group: &GroupId) -> Result<LocationSeal, CircleError> {
    device
        .circle
        .seal_location_driven(group, &LocationMessage::new(1.0, 2.0), DriveMode::Full, 0)
        .await
        .map(|sealed| sealed.seal)
}

/// Whether a location asked of `device` now is sent to, and taken by, `to`.
async fn shares_at(device: &CircleMember, group: &GroupId, to: &ScriptedRelay) -> bool {
    let before = to.published().len();
    let sealed = seal(device, group).await;
    let Ok(LocationSeal::Sealed {
        event: Some(event),
        publish: LocationPublish::Accepted,
        ..
    }) = sealed
    else {
        return false;
    };
    let arrived = to.published().split_off(before);
    arrived.iter().any(|kept| kept.id == event.id)
}

/// Whether a location asked of `device` now reaches no relay, is not answered
/// as taken by one, and is owed to none.
async fn shares_nowhere(device: &CircleMember, group: &GroupId, relays: &[&ScriptedRelay]) -> bool {
    let offers = || relays.iter().map(|relay| relay.offers()).sum::<usize>();
    let before = offers();
    let sealed = seal(device, group).await;
    !matches!(
        sealed,
        Ok(LocationSeal::Sealed {
            publish: LocationPublish::Accepted,
            ..
        })
    ) && offers() == before
        && records_of(device, group).await.is_empty()
}

/// Whether every one of `groups` is held as a routing collision, read and
/// asked by the app in front, and none of `relays` is sent anything.
async fn held_as_collided(
    device: &CircleMember,
    groups: &[&GroupId],
    relays: &[&ScriptedRelay],
) -> bool {
    let offers = || relays.iter().map(|relay| relay.offers()).sum::<usize>();
    let before = offers();
    for group in groups {
        let cause = device
            .circle
            .circle_recovery_for_test(group, true)
            .await
            .expect("the circle is read");
        if cause != Some(RecoveryCause::RoutingCollision)
            || !matches!(
                seal(device, group).await,
                Ok(LocationSeal::Deferred(SendHeld::RoutingCollision))
            )
        {
            return false;
        }
    }
    offers() == before
}

/// The app in front drives `device`'s session, the engine's window and every
/// relay's wait past.
async fn driven(device: &CircleMember, now_ms: u64) {
    device.clocks.advance(Duration::from_millis(HOUR_MS));
    device.clocks.pass_the_window();
    let _ = device
        .circle
        .drive_foreground(now_ms)
        .await
        .expect("the foreground drives");
}

/// `device`'s leave, asked for at 0, is carried on at `now_ms` by the app in
/// front.
async fn carried_on(device: &CircleMember, group: &GroupId, now_ms: u64) -> LeaveStatus {
    device
        .circle
        .resume_leave_driven(group, now_ms, DriveHold::Foreground)
        .await
        .expect("the leave carries on")
        .status
}

/// `device` leaves `group` from a press at 0 until a relay took the proposal,
/// or the bounded drives run out: the caller asserts which.
async fn leaves(device: &CircleMember, group: &GroupId) -> LeaveStatus {
    let mut status = device
        .circle
        .leave_circle_driven(group, 0)
        .await
        .expect("the leave is accepted")
        .status;
    for _ in 0..6 {
        if status == LeaveStatus::Proposed {
            break;
        }
        driven(device, HOUR_MS).await;
        status = carried_on(device, group, HOUR_MS).await;
    }
    status
}

/// `device`'s leave of `group` ends at its bound.
async fn leave_ends(device: &CircleMember, group: &GroupId) {
    assert!(
        carried_on(device, group, LEAVE_BOUND_MS).await == LeaveStatus::Completed
            && device.circle.get_circle(group).expect("read").is_none(),
        "premise: the leave ended",
    );
}

/// `device`'s own circle on `relay`, with one more member: its leave of it
/// starts with a hand-over, the admin step a leave takes under a hold.
async fn own_circle_with_a_member(
    device: &CircleMember,
    relay: &ScriptedRelay,
) -> (GroupId, [u8; 32], CircleMember) {
    let friend = CircleMember::new();
    let own = found_circle(device, &[&friend], &[relay.url()]).await;
    device.clocks.pass_the_window();
    let id = ngid(device, &own);
    (own, id, friend)
}

// ── An entry Haven may not dial ──────────────────────────────────────────────

/// A circle a foreign admin founded on `good`, whose routing component then
/// names `component`, joined by `device` and a third member.
async fn joined_foreign_circle(
    good: &ScriptedRelay,
    component: &[&str],
) -> (CircleMember, CircleMember, Foreign) {
    let foreign = Foreign::founded_on(good).await;
    let _ = foreign.names(component, good).await;
    let (device, third) = (CircleMember::new(), CircleMember::new());
    foreign.invites(&[&device, &third]).await;
    // The join derives the list on its own, before any later commit does.
    let usable: Vec<&str> = component
        .iter()
        .copied()
        .filter(|relay| *relay == good.url())
        .collect();
    assert!(
        relays_of(&device, &foreign.group) == sorted(&usable),
        "the join gave the circle a relay Haven may not dial",
    );
    assert!(
        component_of(&device, &foreign.group).1 == sorted(component),
        "premise: the component names every entry, and Haven never rewrites it",
    );
    (device, third, foreign)
}

/// The foreign admin makes `device` an admin too: the commit, as `good` was
/// sent it, which re-derives the device's relay list.
async fn promoted(foreign: &Foreign, device: &CircleMember, good: &ScriptedRelay) {
    let before = group_messages(good).len();
    foreign.admin.clocks.pass_the_window();
    let made = foreign
        .admin
        .circle
        .admin_handoff_driven(&foreign.group, &device.keys.public_key())
        .await
        .expect("the foreign admin promotes the device");
    assert_eq!(made.status, EvolutionStatus::Confirmed, "premise");
    let at = epoch(device, &foreign.group);
    let commit = group_messages(good).split_off(before);
    let _ = takes_in(device, &foreign.group, &commit).await;
    assert!(
        epoch(device, &foreign.group) == at + 1,
        "premise: the device applied the promotion",
    );
}

/// The live session starts over every circle the device holds, listening at
/// `relay`.
async fn live_session_listens_at(device: &CircleMember, circles: usize, relay: Option<&str>) {
    let specs = specs(device);
    assert_eq!(
        specs.len(),
        circles,
        "premise: every circle is in the session"
    );
    let engine = LiveSyncCore::new_local(Arc::clone(&device.circle));
    let started = engine.start(&specs, &[]).await.is_ok();
    let pooled = pooled_by(&engine).await;
    let _ = engine.stop().await;
    assert!(
        started
            && pooled.len() == usize::from(relay.is_some())
            && relay.is_none_or(|relay| pooled.iter().all(|held| held.starts_with(relay))),
        "one circle's refused relay stopped receiving for every circle on the device, or was \
         listened at",
    );
}

/// The live session starts over every circle the device holds, and stops: the
/// plane whose own lines tell a capture around it that it hears the device.
async fn listens_a_while(device: &CircleMember) {
    let engine = LiveSyncCore::new_local(Arc::clone(&device.circle));
    engine
        .start(&specs(device), &[])
        .await
        .expect("the engine starts");
    let _ = engine.stop().await;
}

/// The relays `engine`'s pool holds.
async fn pooled_by(engine: &LiveSyncCore) -> Vec<String> {
    engine
        .relays_in_pool_for_test()
        .await
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_routing_entry_costs_the_circle_that_relay_and_nothing_else() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let (device, third, foreign) = joined_foreign_circle(&good, &[good.url(), REFUSED]).await;
    let group = &foreign.group;
    promoted(&foreign, &device, &good).await;
    let second = found_circle(&device, &[], &[good.url()]).await;
    assert!(
        relays_of(&device, group) == [good.url()],
        "the circle's own relay list holds the entry Haven may dial and not the other",
    );

    // Receiving: one session for BOTH circles, on what the lists name.
    live_session_listens_at(&device, 2, Some(good.url())).await;

    // Sending: a location, a removal, and the relay update that repairs it.
    // The full drive the app in front makes first lifts the hold a change
    // taken in by a call that may send nothing leaves.
    driven(&device, HOUR_MS).await;
    assert!(
        shares_at(&device, group, &good).await,
        "the circle's location was not acknowledged by its one usable relay",
    );
    assert!(
        shares_at(&device, &second, &good).await,
        "the device's other circle was affected",
    );
    let removal = device
        .circle
        .remove_members_driven(group, &[third.pubkey_hex()])
        .await
        .expect("the removal is made");
    assert_eq!(
        removal.status,
        EvolutionStatus::Confirmed,
        "the removal was not acknowledged"
    );
    device.clocks.pass_the_window();
    let repair = device
        .circle
        .update_circle_relays_driven(group, &[good.url().to_string()])
        .await
        .expect("the repairing relay update is made");
    assert_eq!(
        repair.status,
        EvolutionStatus::Confirmed,
        "the repair was not acknowledged"
    );
    assert!(
        component_of(&device, group).1 == [good.url()],
        "the repair did not take the refused entry out of the component",
    );
}

/// When no entry of the component is one Haven may dial, the circle has no
/// relay, and says so: nothing is published anywhere else in its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_circle_whose_every_routing_entry_is_refused_has_no_relay() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let (device, _third, foreign) = joined_foreign_circle(&good, &[REFUSED]).await;
    let before = good.offers();
    assert!(
        shares_nowhere(&device, &foreign.group, &[&good]).await,
        "a location for a circle with no relay went somewhere, or was said to be taken",
    );
    driven(&device, HOUR_MS).await;
    assert!(
        shares_nowhere(&device, &foreign.group, &[&good]).await,
        "a location for a circle with no relay went somewhere, or was said to be taken",
    );
    assert!(
        good.offers() == before && relays_of(&device, &foreign.group).is_empty(),
        "a circle none of whose relays may be dialled was given one",
    );

    // The session still starts, for this circle on no relay at all.
    live_session_listens_at(&device, 1, None).await;
}

/// A routing entry on a loopback, private or link-local host costs the circle
/// that relay, on every path that takes the circle's relays from its routing
/// component — the join, a later commit's re-derivation and the route a send
/// takes — and no line about it names the host. The component itself is never
/// rewritten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routing_entry_on_a_non_public_host_is_dropped_on_every_read_path() {
    let _dials = NoOtherDial::armed().await;
    let lines = Box::pin(capture_haven_log(async {
        let (good, moved) = (ScriptedRelay::start(), ScriptedRelay::start());
        let and = |relay| {
            let mut component = NON_PUBLIC.to_vec();
            component.push(relay);
            component
        };
        // The join derives the list (the helper asserts it), and the commit
        // that promotes the device re-derives it.
        let (device, _third, joined) = joined_foreign_circle(&good, &and(good.url())).await;
        promoted(&joined, &device, &good).await;
        assert!(
            relays_of(&device, &joined.group) == [good.url()]
                && component_of(&device, &joined.group).1 == sorted(&and(good.url())),
            "a later commit gave the circle a relay on a non-public host, or rewrote the component",
        );
        driven(&device, HOUR_MS).await;
        assert!(
            shares_at(&device, &joined.group, &good).await,
            "the circle did not share at its one relay on a host Haven may dial",
        );

        // A circle the device joined clean, then routed at the same hosts.
        let foreign = Foreign::joined_by(&device, &good).await;
        let commit = foreign.names(&and(moved.url()), &good).await;
        let _ = takes_in(&device, &foreign.group, &[commit]).await;
        assert!(
            relays_of(&device, &foreign.group) == [moved.url()],
            "the re-derived list holds a relay on a non-public host",
        );
        driven(&device, HOUR_MS).await;
        assert!(
            shares_at(&device, &foreign.group, &moved).await,
            "the circle did not share at the one relay it was moved to that Haven may dial",
        );

        // Every entry on a non-public host: the circle has no relay.
        let commit = foreign.names(&NON_PUBLIC, &good).await;
        let _ = takes_in(&device, &foreign.group, &[commit]).await;
        driven(&device, HOUR_MS).await;
        assert!(
            relays_of(&device, &foreign.group).is_empty()
                && component_of(&device, &foreign.group).1 == sorted(&NON_PUBLIC),
            "a circle none of whose relays is on a public host was given a relay list",
        );
        assert!(
            shares_nowhere(&device, &foreign.group, &[&good, &moved]).await,
            "a location for a circle with no relay on a public host went somewhere",
        );

        // A domain is admitted unresolved. Nothing is sent from here on.
        let named = Foreign::joined_by(&device, &good).await;
        let commit = named.names(&and(PUBLIC), &good).await;
        let _ = takes_in(&device, &named.group, &[commit]).await;
        assert!(
            relays_of(&device, &named.group) == [PUBLIC],
            "the one entry on a public host is not the circle's relay list",
        );
    }))
    .await;
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(&lines, &NON_PUBLIC_NEEDLES);
}

/// Asserts a relay update of `own` and a create naming `host` beside `good`
/// are each refused typed, in text that names no host.
async fn refuses_to_write(device: &CircleMember, own: &GroupId, good: &str, host: &str) {
    let refused_naming_nothing = |refused: &CircleError| {
        let rendered = format!("{refused} {refused:?}");
        matches!(refused, CircleError::InvalidData(_) | CircleError::Mls(_))
            && NON_PUBLIC_NEEDLES
                .iter()
                .all(|needle| !rendered.contains(needle))
    };
    let set = [good.to_string(), host.to_string()];
    let update = device.circle.update_circle_relays_driven(own, &set).await;
    assert!(
        update.is_err_and(|refused| refused_naming_nothing(&refused)),
        "a relay update naming a non-public host was made, or its refusal names the host",
    );
    let create = device
        .circle
        .create_circle(
            &device.keys,
            Vec::new(),
            &CircleConfig::new("Refused").with_relays(set),
        )
        .await;
    assert!(
        create.is_err_and(|refused| refused_naming_nothing(&refused)),
        "a circle was founded on a non-public host, or its refusal names the host",
    );
}

/// Haven never writes a relay on a non-public host into a routing component:
/// a relay update or a create naming one is refused, typed and in fixed text
/// that names no host, before anything is recorded or staged, and no line
/// about it names the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn haven_never_writes_a_routing_relay_on_a_non_public_host() {
    let _dials = NoOtherDial::armed().await;
    let lines = Box::pin(capture_haven_log(async {
        let good = ScriptedRelay::start();
        let device = CircleMember::new();
        let own = found_circle(&device, &[], &[good.url()]).await;
        device.clocks.pass_the_window();
        let ledger = || {
            device
                .circle
                .list_contaminated_relays()
                .expect("the ledger")
        };
        let circles = || device.circle.get_circles().expect("the circles").len();
        let before = (epoch(&device, &own), ledger(), circles(), good.offers());
        for host in NON_PUBLIC {
            refuses_to_write(&device, &own, good.url(), host).await;
        }
        assert!(
            epoch(&device, &own) == before.0,
            "a refused relay set moved the circle's epoch",
        );
        assert!(
            staged(&device, &own).await.is_none()
                && records_of(&device, &own).await.is_empty()
                && good.offers() == before.3,
            "a refused relay set staged or sent a commit",
        );
        assert!(
            ledger() == before.1,
            "a refused relay set was recorded as carrying group traffic",
        );
        assert!(
            relays_of(&device, &own) == [good.url()]
                && component_of(&device, &own).1 == [good.url()],
            "a refused relay set changed the circle's relays",
        );
        assert!(
            circles() == before.2,
            "a circle was founded on a non-public host",
        );
        // A set it may write is made: the refusals above are the hosts'.
        let other = ScriptedRelay::start();
        let made = device
            .circle
            .update_circle_relays_driven(&own, &[other.url().to_string()])
            .await
            .expect("the relay update is made");
        assert_eq!(made.status, EvolutionStatus::Confirmed, "control");
    }))
    .await;
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(&lines, &NON_PUBLIC_NEEDLES);
}

// ── A routing id another client's admin rotates ──────────────────────────────

/// Gives the circle routed by `id` what a circle keeps under its routing id:
/// a last-known location of `peer`'s, a delivery stamp at `now` and a sync
/// cursor at `cursor_ms`.
fn keep_under(device: &CircleMember, id: [u8; 32], peer: &str, now: i64, cursor_ms: i64) {
    device
        .circle
        .upsert_last_known_location(&LastKnownLocation {
            nostr_group_id: id,
            sender_pubkey: peer.to_string(),
            latitude: 1.5,
            longitude: 2.5,
            geohash: "s00twy01".to_string(),
            display_name: None,
            timestamp: now,
            expires_at: now + 300,
            purge_after: 0,
            updated_at: now,
        })
        .expect("a peer's last-known location");
    device
        .circle
        .note_publish_acked(&id, now * 1000)
        .expect("a delivery stamp");
    device
        .circle
        .advance_sync_cursor(&group_cursor_stream(&hex::encode(id)), cursor_ms)
        .expect("the circle's cursor");
}

fn cursor_of(device: &CircleMember, id: &[u8; 32]) -> Option<i64> {
    device
        .circle
        .read_sync_cursor(&group_cursor_stream(&hex::encode(id)))
        .expect("read")
}

/// Another client's admin rotates the circle's `nostr_group_id`: Haven
/// applies the commit and follows it. The row, the circle's last-known
/// locations and its delivery health move to the new id; the new id's
/// cursor starts no later than the rotating commit and the prior id's cursor,
/// so what was sent under it since the commit is asked for; the prior id still
/// routes what was sent under it to the circle; and a leave takes the prior
/// id's sync state with the circle. No line about it names either id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routing_rotation_another_client_makes_is_followed_with_what_the_circle_keeps() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let group = &foreign.group;
    let joined = ngid(&device, group);
    let now = haven_core::util::unix_now_secs();
    // The circle shows the fixes of those on its roster.
    let peer = foreign.admin.pubkey_hex();
    let prior_cursor = now * 1000 - 5_000;
    keep_under(&device, joined, &peer, now, prior_cursor);

    let rotated: [u8; 32] = rand::random();
    let rotation = foreign.rotates(rotated, &good).await;
    let mut started = None;
    let lines = Box::pin(capture_haven_log(async {
        let _ = takes_in(&device, group, std::slice::from_ref(&rotation)).await;
        // Before the session below moves it.
        started = cursor_of(&device, &rotated);
        listens_a_while(&device).await;
    }))
    .await;
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(
        &haven_core_lines(&lines),
        &[&hex::encode(joined), &hex::encode(rotated)],
    );

    assert!(ngid(&device, group) == rotated, "the row did not follow");
    let kept = |id| {
        device
            .circle
            .snapshot_last_known_for_circle(id, now)
            .expect("snapshot")
    };
    let moved = kept(&rotated);
    assert!(
        moved.len() == 1 && moved[0].sender_pubkey == peer,
        "the circle's last-known locations did not move with it",
    );
    assert!(
        rows_under(&device, &joined) == 0,
        "a last-known location or the health stayed under the prior id",
    );
    assert!(
        device
            .circle
            .circle_health(&rotated)
            .expect("health")
            .last_publish_acked_at_ms
            == Some(now * 1000),
        "the circle's delivery health did not move with it",
    );
    let started = started.expect("the new id's cursor is seeded");
    assert!(
        started <= prior_cursor
            && started <= i64::try_from(rotation.created_at.as_secs()).expect("fits") * 1000,
        "the new id's cursor starts after the rotating commit or the prior id's cursor",
    );
    assert!(
        cursor_of(&device, &joined) == Some(prior_cursor),
        "the prior id's cursor went while it stands",
    );
    assert!(
        device.circle.relays_for_commit_event(&rotation) == Some(vec![good.url().to_string()]),
        "what was sent under the prior id is not the circle's",
    );

    assert_eq!(
        leaves(&device, group).await,
        LeaveStatus::Proposed,
        "premise"
    );
    leave_ends(&device, group).await;
    for id in [&joined, &rotated] {
        assert!(
            cursor_of(&device, id).is_none(),
            "a routing id's cursor outlived the circle",
        );
    }
}

/// How many last-known locations and health rows the circle store of `device`
/// keeps under the routing id `id`.
fn rows_under(device: &CircleMember, id: &[u8; 32]) -> i64 {
    ["last_known_locations", "circle_health"]
        .iter()
        .map(|table| {
            store(device)
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE nostr_group_id = ?1"),
                    [&id[..]],
                    |row| row.get::<_, i64>(0),
                )
                .expect("counted")
        })
        .sum()
}

/// A rotation onto the routing id another circle on the device holds is not
/// followed, and both circles are held: MDK has given that id's route to the
/// rotated group, so the other circle hears none of its commits, removals
/// included. Neither circle seals — not even for the app in front — the hold
/// survives a reopen, each circle's card says why, and no line about it names
/// either circle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routing_rotation_onto_another_circles_id_holds_both_circles() {
    let _dials = NoOtherDial::armed().await;
    // Each circle at a relay of its own: what one circle's traffic reaches
    // tells which circle it was sent for.
    let (good, home) = (ScriptedRelay::start(), ScriptedRelay::start());
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let joined = ngid(&device, &foreign.group);
    let (own, own_id, _friend) = own_circle_with_a_member(&device, &home).await;
    driven(&device, 0).await;
    assert!(
        shares_at(&device, &foreign.group, &good).await && shares_at(&device, &own, &home).await,
        "premise: both circles share before the rotation",
    );

    let rotation = foreign.rotates(own_id, &good).await;
    let lines = Box::pin(capture_haven_log(async {
        let _ = takes_in(&device, &foreign.group, &[rotation]).await;
        listens_a_while(&device).await;
    }))
    .await;
    assert!(
        component_of(&device, &foreign.group).0 == own_id,
        "premise: the engine applied the rotation",
    );
    assert!(
        ngid(&device, &foreign.group) == joined,
        "a rotation onto another circle's routing id was followed",
    );
    assert!(
        ngid(&device, &own) == own_id,
        "the other circle's row changed",
    );
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(
        &haven_core_lines(&lines),
        &[&hex::encode(joined), &hex::encode(own_id)],
    );

    // Traffic addressed to the shared id is MDK's to give to either circle:
    // it is routed to neither, so none reaches the other circle's relays.
    let addressed = EventBuilder::new(Kind::MlsGroupMessage, "ciphertext")
        .tag(Tag::parse(["h", &hex::encode(own_id)]).expect("an h tag"))
        .finalize(&Keys::generate())
        .expect("signed");
    assert!(
        device.circle.relays_for_commit_event(&addressed).is_none(),
        "traffic addressed to a shared routing id was routed to one of the circles",
    );
    let both = [&foreign.group, &own];
    assert!(
        held_as_collided(&device, &both, &[&good, &home]).await,
        "a circle of the two sealed, or was held for another reason",
    );
    let device = device.reopen();
    assert!(
        held_as_collided(&device, &both, &[&good, &home]).await,
        "the hold did not survive a reopen",
    );

    only_the_leave_is_made(&device, &own, &home).await;
    each_leave_goes_to_its_own_relays(&device, (&foreign.group, &good), (&own, &home)).await;
}

/// The relays a rotation onto another circle's routing id names are in the
/// contamination ledger though the row follows nothing: the circle's leave is
/// sent to them from then on, so the profile pool must never use them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotation_onto_another_circles_id_records_the_relays_it_names() {
    let _dials = NoOtherDial::armed().await;
    let (good, home, moved) = (
        ScriptedRelay::start(),
        ScriptedRelay::start(),
        ScriptedRelay::start(),
    );
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let joined = ngid(&device, &foreign.group);
    let (_own, own_id, _friend) = own_circle_with_a_member(&device, &home).await;
    let recorded = || {
        device
            .circle
            .list_contaminated_relays()
            .expect("the ledger reads")
            .iter()
            .any(|relay| relay.trim_end_matches('/') == moved.url())
    };
    assert!(!recorded(), "premise: the relay is new to the device");
    let rotation = foreign
        .routes(own_id, &[good.url(), moved.url()], &good)
        .await;
    let _ = takes_in(&device, &foreign.group, &[rotation]).await;
    assert!(
        ngid(&device, &foreign.group) == joined
            && component_of(&device, &foreign.group).0 == own_id,
        "premise: a rotation onto another circle's routing id was applied and not followed",
    );
    assert!(
        recorded(),
        "a relay a held circle's traffic may be sent to is missing from the ledger",
    );
}

/// Nothing but the leave is made for a collided circle: an invite, a relay
/// change, an admin change, a removal or the rotation repair would be made at
/// an epoch the engine may not be at.
async fn only_the_leave_is_made(device: &CircleMember, own: &GroupId, relay: &ScriptedRelay) {
    let (at, before) = (epoch(device, own), relay.offers());
    let refused =
        |answer: Result<_, CircleError>| matches!(answer, Err(CircleError::RoutingCollision));
    let circle = &device.circle;
    let newcomer = invitable(&CircleMember::new()).await;
    let friend = Keys::generate().public_key();
    let now = u64::try_from(haven_core::util::unix_now_secs()).expect("fits");
    assert!(
        refused(circle.add_members_driven(own, &[newcomer]).await)
            && refused(
                circle
                    .update_circle_relays_driven(own, &[relay.url().to_string()])
                    .await
            )
            && refused(circle.admin_handoff_driven(own, &friend).await)
            // Its one admin: refused as that first.
            && matches!(
                circle.self_demote_driven(own).await,
                Err(CircleError::AdminSelfDemoteRequired)
            )
            && refused(circle.remove_members_driven(own, &[friend.to_hex()]).await)
            && matches!(
                circle.repair_epoch_rotation(own, now).await,
                Ok(RepairOutcome::Deferred)
            ),
        "a change other than the leave was taken for a circle whose routing id is shared",
    );
    driven(device, HOUR_MS).await;
    assert!(
        epoch(device, own) == at && relay.offers() == before,
        "a change other than the leave was made for a circle whose routing id is shared",
    );
}

/// Each leave of two collided circles goes to its own circle's relays and
/// never the other's: the member's of `member` (at its relay) is recorded and
/// proposed, and the admin's of `admin` (at its relay) hands the circle over
/// there first and is then proposed there. A leave sent to the other circle's
/// relays would tell them of a circle they do not carry.
async fn each_leave_goes_to_its_own_relays(
    device: &CircleMember,
    (member, member_relay): (&GroupId, &ScriptedRelay),
    (admin, admin_relay): (&GroupId, &ScriptedRelay),
) {
    let sent = || {
        (
            member_relay.published().len(),
            admin_relay.published().len(),
        )
    };
    let start = sent();
    assert!(
        leaves(device, member).await == LeaveStatus::Proposed && sent() == (start.0 + 1, start.1),
        "a member's leave of a held circle was not proposed once, at its own relays alone",
    );
    assert!(
        leaves(device, admin).await == LeaveStatus::Proposed,
        "an admin's leave of a held circle was not proposed",
    );
    // Three events: the hand-over, the step-down, then the proposal.
    assert!(
        sent() == (start.0 + 1, start.1 + 3),
        "an admin's leave of a held circle did not hand it over and propose at its own relays \
         alone",
    );
}

/// A rotation whose follow a kill between the engine's commit and Haven's
/// persist missed is not missed for good: the row still names the prior id,
/// and after a reopen the next catch-up sweep follows it before it reads the
/// circles.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotation_whose_follow_a_kill_missed_is_followed_by_the_next_sweep_after_a_reopen() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let joined = ngid(&device, &foreign.group);
    let rotated: [u8; 32] = rand::random();
    let rotation = foreign.rotates(rotated, &good).await;
    // The row's move is written in one transaction, which does not land.
    store(&device)
        .execute_batch(
            "CREATE TRIGGER no_follow BEFORE INSERT ON routing_history \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("the trigger is made");
    let lines = Box::pin(capture_haven_log(async {
        let _ = takes_in(&device, &foreign.group, &[rotation]).await;
    }))
    .await;
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(
        &haven_core_lines(&lines),
        &[&hex::encode(joined), &hex::encode(rotated), good.url()],
    );
    let missed = |device: &CircleMember| {
        ngid(device, &foreign.group) == joined && component_of(device, &foreign.group).0 == rotated
    };
    assert!(missed(&device), "premise: the follow was missed");
    store(&device)
        .execute_batch("DROP TRIGGER no_follow;")
        .expect("the trigger is dropped");
    let device = device.reopen();
    assert!(
        missed(&device),
        "premise: the reopen alone did not follow it"
    );
    let _ = run_catchup_in_background(
        &device.circle,
        &RelayManager::new(),
        catchup_world::AMPLE_SECS,
        catchup_world::MAY_NOT_SEND,
    )
    .await;
    assert!(
        ngid(&device, &foreign.group) == rotated,
        "a missed follow was not made by the next sweep",
    );
}

// ── A Welcome naming a routing id another circle holds ───────────────────────

/// `device` holds the invitation `welcome` carries, unanswered.
async fn holds(device: &CircleMember, welcome: &Event) -> EventId {
    device
        .circle
        .process_gift_wrapped_invitation(&device.keys, welcome)
        .await
        .expect("the invitation is held");
    welcome.id
}

async fn accepts(device: &CircleMember, welcome: &EventId) {
    device
        .circle
        .accept_invitation(welcome)
        .await
        .expect("the device joins");
}

/// The circle store of `device` cannot say who held a routing id, or can
/// again.
fn history_reads(device: &CircleMember, reads: bool) {
    let sql = if reads {
        "ALTER TABLE routing_history_unread RENAME TO routing_history;"
    } else {
        "ALTER TABLE routing_history RENAME TO routing_history_unread;"
    };
    store(device)
        .execute_batch(sql)
        .expect("the history is moved");
}

/// A Welcome whose routing id the store cannot check against the circles it
/// holds is joined and its circle held, as for a collision: MDK has given the
/// id's route to the joined group already, and a store that cannot say whose
/// the id was cannot name the circle it may have taken it from. The line that
/// says so names nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_whose_routing_id_the_store_cannot_check_is_joined_and_held() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let device = CircleMember::new();
    let foreign = Foreign::founded_on(&good).await;
    let welcome = foreign.welcomes(&[&device]).await.remove(0);
    let welcome = holds(&device, &welcome).await;
    history_reads(&device, false);
    let lines = Box::pin(capture_haven_log(accepts(&device, &welcome))).await;
    let core_lines = haven_core_lines(&lines);
    assert!(
        core_lines
            .iter()
            .any(|line| line.message.contains("routing id was not checked")),
        "a Welcome whose routing id was not checked was not said",
    );
    assert_no_needles(
        &core_lines,
        &[&hex::encode(ngid(&device, &foreign.group)), good.url()],
    );
    assert!(
        held_as_collided(&device, &[&foreign.group], &[&good]).await,
        "a circle joined under a routing id nobody could check shares",
    );
}

/// A circle at `good` another client's admin founded and rotated onto `id`
/// before it invited `device`, and the Welcome `device` holds, unanswered.
async fn invited_onto(
    device: &CircleMember,
    id: [u8; 32],
    good: &ScriptedRelay,
) -> (Foreign, EventId) {
    let foreign = Foreign::founded_on(good).await;
    let _ = foreign.rotates(id, good).await;
    let welcome = foreign.welcomes(&[device]).await.remove(0);
    let welcome = holds(device, &welcome).await;
    (foreign, welcome)
}

/// A Welcome to a circle whose routing id another circle on the device
/// already holds — another client's admin rotated its circle onto it before
/// inviting — holds both circles, as a rotation onto it does: MDK has given
/// the id's route to the joined group.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_naming_another_circles_routing_id_holds_both_circles() {
    let _dials = NoOtherDial::armed().await;
    let (good, home) = (ScriptedRelay::start(), ScriptedRelay::start());
    let device = CircleMember::new();
    let (own, own_id, _friend) = own_circle_with_a_member(&device, &home).await;
    let (foreign, welcome) = invited_onto(&device, own_id, &good).await;
    let lines = Box::pin(capture_haven_log(async {
        accepts(&device, &welcome).await;
        listens_a_while(&device).await;
    }))
    .await;
    assert_some_line_from(&lines, "haven_core");
    assert_no_needles(&haven_core_lines(&lines), &[&hex::encode(own_id)]);
    assert!(
        held_as_collided(&device, &[&foreign.group, &own], &[&good, &home]).await,
        "a circle of the two was not held after a Welcome named the other's routing id",
    );
    each_leave_goes_to_its_own_relays(&device, (&foreign.group, &good), (&own, &home)).await;
    a_shared_id_is_nobodys(&device, &foreign.group, &own, own_id).await;
}

/// With two rows naming one routing id — `joined`'s and `other`'s — a write
/// made with the id is attributed to neither circle, the health read under it
/// carries no instant, and the end of `joined`'s leave drops the rows under
/// the id, whose owner neither circle can be told to be, and leaves the other
/// circle routed by it.
async fn a_shared_id_is_nobodys(
    device: &CircleMember,
    joined: &GroupId,
    other: &GroupId,
    shared: [u8; 32],
) {
    assert!(
        ngid(device, joined) == shared && ngid(device, other) == shared,
        "premise: both rows name the id",
    );
    let health = || device.circle.circle_health(&shared).expect("health");
    device
        .circle
        .note_peer_event(&shared, haven_core::util::unix_now_secs() * 1000)
        .expect("the stamp is taken");
    assert!(
        health().last_peer_event_at_ms.is_none(),
        "a write made with a routing id two circles name was given to one of them",
    );
    store(device)
        .execute(
            "INSERT INTO circle_health (nostr_group_id, last_publish_acked_at_ms) VALUES (?1, 1) \
             ON CONFLICT (nostr_group_id) DO UPDATE SET last_publish_acked_at_ms = 1",
            [&shared[..]],
        )
        .expect("the other circle's row under the id");
    // That row is either circle's to have written: neither is shown its
    // instants, and a held circle's health is unknown, not stale.
    assert!(
        health() == CircleHealth::default(),
        "a circle held for a collision was shown instants another circle may have written",
    );
    leave_ends(device, joined).await;
    assert!(
        rows_under(device, &shared) == 0,
        "leaving one of two circles that name a routing id kept a row under it that either \
         may have written",
    );
    assert!(
        ngid(device, other) == shared,
        "leaving one of two circles that name a routing id took the other circle with it",
    );
}

/// A Welcome naming another circle's routing id, joined while the store could
/// not say whose the id was, holds both circles — the joined one and the one
/// MDK took the route from: while the store cannot say, and, once it can,
/// after the next routing reconcile and a reopen. No line about it names
/// either circle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_welcome_joined_under_a_store_error_holds_the_other_circle_at_the_next_reconcile() {
    let _dials = NoOtherDial::armed().await;
    let (good, home) = (ScriptedRelay::start(), ScriptedRelay::start());
    let device = CircleMember::new();
    let (own, own_id, friend) = own_circle_with_a_member(&device, &home).await;
    let shared_admin = device
        .circle
        .admin_handoff_driven(&own, &friend.keys.public_key())
        .await
        .expect("the friend is made an admin");
    assert_eq!(shared_admin.status, EvolutionStatus::Confirmed, "premise");
    let (foreign, welcome) = invited_onto(&device, own_id, &good).await;
    let both = [&foreign.group, &own];
    let wires = [&good, &home];
    history_reads(&device, false);
    accepts(&device, &welcome).await;
    assert!(
        held_as_collided(&device, &both, &wires).await,
        "a circle shared while nobody could say whose its routing id is",
    );
    history_reads(&device, true);
    let lines = Box::pin(capture_haven_log(async {
        device.circle.reconcile_routing().await;
        listens_a_while(&device).await;
    }))
    .await;
    assert_some_line_from(&lines, "haven_core");
    assert!(
        held_as_collided(&device, &both, &wires).await,
        "the circle whose routing id a Welcome took under a store error was not held by the next \
         reconcile",
    );
    assert_no_needles(
        &haven_core_lines(&lines),
        &[
            &hex::encode(own_id),
            &hex::encode(own.as_slice()),
            &hex::encode(foreign.group.as_slice()),
            good.url(),
            home.url(),
        ],
    );
    let device = device.reopen();
    assert!(
        held_as_collided(&device, &both, &wires).await,
        "the hold did not survive a reopen",
    );
    assert!(
        matches!(
            device.circle.self_demote_driven(&own).await,
            Err(CircleError::RoutingCollision)
        ),
        "a step-down was made for a circle whose routing id is shared",
    );
}

/// In a circle whose routing id another circle on the device holds too, the
/// leave the engine mints again for a later epoch is recorded — for the circle
/// MDK's own record of the proposal names, not the one its shared address
/// would name — and sent to that circle's relays alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_collided_circles_later_leave_proposal_is_recorded_for_its_own_relays() {
    let _dials = NoOtherDial::armed().await;
    let (good, home) = (ScriptedRelay::start(), ScriptedRelay::start());
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let group = &foreign.group;
    let (own, _, _friend) = own_circle_with_a_member(&device, &home).await;
    assert_eq!(
        leaves(&device, group).await,
        LeaveStatus::Proposed,
        "premise: the first epoch's leave"
    );
    let first = group_messages(&good).pop().expect("premise: sent");

    // The foreign admin, who has not read it, moves the circle on.
    let (foreign_id, _) = component_of(&device, group);
    let other = ScriptedRelay::start();
    let commit = foreign.names(&[good.url(), other.url()], &good).await;
    let at = epoch(&device, group);
    let _ = takes_in(&device, group, &[commit]).await;
    assert!(
        epoch(&device, group) == at + 1,
        "premise: the circle moved on"
    );
    // The device's own circle comes to name the same routing id, as a
    // collision leaves two groups: the address names both.
    let _ = writes_routing(&device, &own, foreign_id, &[home.url()], &home).await;
    assert!(
        component_of(&device, &own).0 == foreign_id,
        "premise: two circles share the id",
    );

    let (at_good, at_home) = (group_messages(&good).len(), home.offers());
    for _ in 0..3 {
        driven(&device, HOUR_MS).await;
        let _ = carried_on(&device, group, HOUR_MS).await;
    }
    let sent = group_messages(&good).split_off(at_good);
    assert!(
        !sent.is_empty()
            && sent.iter().all(|event| event.id != first.id)
            && home.offers() == at_home
            && carried_on(&device, group, HOUR_MS).await == LeaveStatus::Proposed,
        "a collided circle's later leave proposal was not recorded and sent to its own relays \
         alone",
    );
}

/// A routing id two rows name — a Welcome named another circle's — on
/// distinct relays is listened for once, at both rows' relays, from the
/// start's own REQ: no follow moves it. A listing per row would move its REQ
/// from one row's relays to the other's at every follow, and a start that
/// listed it per row would ask the second row's relays from a cursor the
/// first row's end of stored events may have moved (Security Rule 12). A
/// follow that owes the id a move — one of the rows comes to stand on
/// another relay too — moves it once, not once per row that names it, and
/// the next follow moves nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_routing_id_two_rows_name_is_listed_once_at_both_rows_relays() {
    let _dials = NoOtherDial::armed().await;
    let (good, home, left) = (
        ScriptedRelay::start(),
        ScriptedRelay::start(),
        ScriptedRelay::start(),
    );
    let device = CircleMember::new();
    let (own, own_id, _friend) = own_circle_with_a_member(&device, &home).await;
    let (_foreign, welcome) = invited_onto(&device, own_id, &good).await;
    accepts(&device, &welcome).await;
    let listens_at = |pooled: &[String], relays: &[&ScriptedRelay]| {
        relays
            .iter()
            .all(|relay| pooled.iter().any(|held| held.starts_with(relay.url())))
    };
    let engine = LiveSyncCore::new_local(Arc::clone(&device.circle));
    engine
        .start(&specs(&device), &[])
        .await
        .expect("the engine starts");
    let first = engine.follow_routing().await.expect("followed");
    let again = engine.follow_routing().await.expect("followed again");
    assert!(
        first == 0 && again == 0 && listens_at(&pooled_by(&engine).await, &[&good, &home]),
        "a routing id two rows name was not listed once at both rows' relays by the start: a \
         follow moved it, or it is not listened for at both ({first} then {again} moved)",
    );

    // The own circle comes to stand on a relay it left within the day,
    // written straight to the store: nothing wakes the session's own follow,
    // so the follow that makes the move is the one counted here. Both rows
    // then ask for the id's move, each from what was listed before it.
    store(&device)
        .execute(
            "INSERT INTO routing_history
             (mls_group_id, until_epoch, nostr_group_id, relays, written_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                own.as_slice(),
                i64::try_from(epoch(&device, &own)).expect("an epoch"),
                &own_id[..],
                serde_json::to_string(&[left.url()]).expect("the relays encode"),
                haven_core::util::unix_now_secs(),
            ],
        )
        .expect("the prior routing is kept");
    let owed = engine.follow_routing().await.expect("followed the move");
    let after = engine.follow_routing().await.expect("followed once more");
    let pooled = pooled_by(&engine).await;
    let _ = engine.stop().await;
    assert!(
        owed == 1 && after == 0 && listens_at(&pooled, &[&good, &home, &left]),
        "a routing id two rows name, owed one move, was not moved once by the follow that owed \
         it and left alone by the next, or is not listened for at the relay it moved onto \
         ({owed} then {after} moved)",
    );
}

// ── A rotation applied late, and what is written under the prior id ──────────

/// The outer layer of `event` re-signed by a fresh throwaway key with
/// `created_at` set: a relay's copy of a kind-445 whose envelope says it was
/// authored then. The inner MLS message — what the engine authenticates — is
/// untouched.
fn dated(event: &Event, created_at: u64) -> Event {
    EventBuilder::new(event.kind, event.content.clone())
        .tags(event.tags.clone())
        .custom_created_at(Timestamp::from(created_at))
        .finalize(&Keys::generate())
        .expect("signed")
}

/// A rotation applied more than a day after it was authored — taken in while
/// this device's own commit was pending, and applied once that commit was
/// undone — has its new id asked for from no later than the rotating commit,
/// not from a day back: everything sent under the new id since the rotation is
/// asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rotation_applied_days_after_it_was_made_asks_the_new_id_from_the_rotation() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let group = &foreign.group;
    let rotated: [u8; 32] = rand::random();
    let made_at = Timestamp::now().as_secs() - 3 * 86_400;
    let rotation = dated(&foreign.rotates(rotated, &good).await, made_at);

    // The relay does not finish a handshake: the commit never reaches it.
    device.clocks.pass_the_window();
    let (open, shut) = tokio::sync::watch::channel(false);
    good.hold_dials(shut);
    let asked = device
        .host()
        .drive()
        .await
        .expect("a hold")
        .send_host_change(SendIntent::SelfUpdate {
            group_id: group.clone(),
        })
        .await;
    assert!(
        matches!(asked, Ok(Ok(_))) && staged(&device, group).await.is_some(),
        "premise: a commit of the device's own is pending",
    );
    let _ = takes_in(&device, group, &[rotation]).await;
    assert!(
        staged(&device, group).await.is_some() && component_of(&device, group).0 != rotated,
        "premise: nothing is applied behind the pending commit",
    );
    good.on_publish(|_| Verdict::Refuse("blocked: not here".to_owned()));
    open.send(true).expect("the relay accepts");
    driven(&device, HOUR_MS).await;
    assert!(
        staged(&device, group).await.is_none(),
        "premise: the device's own commit is undone",
    );
    catchup_world::resolve(&device, group).await;
    assert!(
        ngid(&device, group) == rotated,
        "premise: the rotation was applied and the row followed",
    );
    let started = cursor_of(&device, &rotated).expect("the new id's cursor is seeded");
    assert!(
        started <= i64::try_from(made_at).expect("fits") * 1000,
        "the new id is asked for from later than the rotation: what was sent under it since \
         is never asked for",
    );
}

/// What a caller writes with the routing id a circle had before a rotation —
/// a last-known location, a delivery stamp, read from a row read before the
/// move — lands on the circle under the id its row names now, never on an
/// orphan row; and a leave takes every row under every id the circle used,
/// a residue row under its prior id included.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_made_with_a_rotated_circles_prior_id_land_on_it_and_go_with_it() {
    let _dials = NoOtherDial::armed().await;
    let good = ScriptedRelay::start();
    let device = CircleMember::new();
    let foreign = Foreign::joined_by(&device, &good).await;
    let group = &foreign.group;
    let prior = ngid(&device, group);
    let rotated: [u8; 32] = rand::random();
    let rotation = foreign.rotates(rotated, &good).await;
    let _ = takes_in(&device, group, &[rotation]).await;
    assert!(ngid(&device, group) == rotated, "premise: followed");

    let now = haven_core::util::unix_now_secs();
    let peer = foreign.admin.pubkey_hex();
    keep_under(&device, prior, &peer, now, now * 1000);
    device
        .circle
        .note_peer_event(&prior, now * 1000)
        .expect("a peer stamp");
    assert!(
        rows_under(&device, &prior) == 0,
        "a write with the prior id left an orphan row"
    );
    let kept = device
        .circle
        .snapshot_last_known_for_circle(&rotated, now)
        .expect("snapshot");
    let health = device.circle.circle_health(&rotated).expect("health");
    assert!(
        kept.iter().any(|row| row.sender_pubkey == peer)
            && health.last_publish_acked_at_ms == Some(now * 1000)
            && health.last_peer_event_at_ms == Some(now * 1000),
        "a write with the prior id did not land on the circle",
    );

    // Residue under the prior id, which nothing writes now.
    store(&device)
        .execute(
            "INSERT INTO circle_health (nostr_group_id, last_publish_acked_at_ms) VALUES (?1, 1)",
            [&prior[..]],
        )
        .expect("residue planted");
    assert_eq!(
        leaves(&device, group).await,
        LeaveStatus::Proposed,
        "premise"
    );
    leave_ends(&device, group).await;
    assert!(
        rows_under(&device, &prior) == 0 && rows_under(&device, &rotated) == 0,
        "a row under an id the circle used outlived the leave",
    );
}
