//! `KeyPackage` and component requirements, end to end through Haven's own
//! publish and invite paths.
//!
//! * MDK's `KeyPackage` constructors declare the Legacy profile unless told
//!   otherwise, and every create, invite and metadata read then refuses the
//!   package; Haven must declare Current wherever it constructs one.
//! * Every circle requires the lifecycle component 0x800c and the
//!   identity-proof component 0x8009: a Haven `KeyPackage` that did not
//!   advertise them could neither found nor join a circle.

mod helpers;

use std::collections::BTreeSet;

use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::nostr::mls::types::{GroupId, KeyPackageAdmission, ProtocolProfile};
use haven_core::relay::maintenance::key_package_from_event;
use haven_core::relay::VerifiedEvent;
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Kind};

use helpers::{drive, invitable, joins, CircleMember};

/// Every component a Haven circle requires: MDK's defaults (profile 0x8001,
/// admin policy 0x8003, lifecycle 0x800c), Haven's routing 0x8004 and
/// retention 0x8005, and the Current profile's identity proof 0x8009.
const HAVEN_CIRCLE_COMPONENTS: [u16; 6] = [0x8001, 0x8003, 0x8004, 0x8005, 0x8009, 0x800c];

/// What `inviter` answers for the `event` a relay served it.
async fn admission(
    inviter: &CircleMember,
    event: &Event,
    group: Option<&GroupId>,
) -> KeyPackageAdmission {
    let event = VerifiedEvent::verify(event.clone()).expect("a validly signed event");
    inviter.circle.key_package_admission(&event, group).await
}

/// A circle `founder` creates with the one `invitee`: its id, and the
/// Welcome the invitee was sent.
async fn create_with(founder: &CircleMember, invitee: MemberKeyPackage) -> (GroupId, Event) {
    let mut created = founder
        .circle
        .create_circle(
            &founder.keys,
            vec![invitee],
            &CircleConfig::new("Components").with_relays(["wss://relay.test.com".to_string()]),
        )
        .await
        .expect("a fetched Current package founds a circle");
    (
        created.circle.mls_group_id,
        created.welcome_events.remove(0).event,
    )
}

#[tokio::test]
async fn own_key_package_event_reads_back_as_current_profile() {
    let device = CircleMember::new();
    // Haven's real publish path; it reads the package back through MDK's
    // metadata parser, which refuses a Legacy-declared Current package.
    let event = invitable(&device).await.key_package_event;
    let package = key_package_from_event(&event).expect("parse own package");
    assert_eq!(package.protocol_profile, ProtocolProfile::Current);
    let meta = cgka_engine::key_package::key_package_metadata(&package)
        .expect("MDK reads Haven's own package");
    assert_eq!(meta.protocol_profile, ProtocolProfile::Current);
}

#[tokio::test]
async fn a_fetched_current_key_package_is_invitable() {
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    // What an inviter fetches from a relay: a signed 30443 event.
    let fetched = invitable(&bob).await;

    assert_eq!(
        admission(&alice, &fetched.key_package_event, None).await,
        KeyPackageAdmission::Admissible,
        "MDK's creation requirements admit it"
    );
    let (group, welcome) = create_with(&alice, fetched).await;
    assert!(
        drive::roster(&alice, &group).contains(&bob.pubkey_hex()),
        "the invitee is not on the roster"
    );
    joins(&bob, &welcome).await;
}

#[tokio::test]
async fn haven_kp_advertises_800c_and_create_invite_succeed() {
    let (alice, bob, carol) = (
        CircleMember::new(),
        CircleMember::new(),
        CircleMember::new(),
    );
    let (for_bob, for_carol) = (invitable(&bob).await, invitable(&carol).await);

    let meta = cgka_engine::key_package::key_package_metadata(
        &key_package_from_event(&for_bob.key_package_event).expect("parse"),
    )
    .expect("metadata");
    let advertised: BTreeSet<u16> = meta.app_components.into_iter().collect();
    for component in HAVEN_CIRCLE_COMPONENTS {
        assert!(
            advertised.contains(&component),
            "a Haven KeyPackage must advertise 0x{component:04x}: {advertised:04x?}"
        );
    }
    for never in [0x8006_u16, 0xF2D1, 0x800b] {
        assert!(
            !advertised.contains(&never),
            "Haven never advertises 0x{never:04x}"
        );
    }

    // Create with one invitee, then invite a second into the existing circle.
    let (group, _) = create_with(&alice, for_bob).await;
    assert_eq!(
        admission(&alice, &for_carol.key_package_event, Some(&group)).await,
        KeyPackageAdmission::Admissible
    );
    let (_commit, welcomes) = alice
        .circle
        .add_members_for_test(&group, &[for_carol])
        .await
        .expect("an invite into the circle succeeds");
    let [welcome] = welcomes.as_slice() else {
        panic!("one Welcome for the one invitee");
    };
    joins(&carol, welcome).await;
    assert!(
        drive::roster(&carol, &group).contains(&carol.pubkey_hex()),
        "the second invitee did not join"
    );
}

#[tokio::test]
async fn new_circle_requires_8001_8003_8004_8005_8009_800c() {
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    let (group, _) = create_with(&alice, invitable(&bob).await).await;
    let required: BTreeSet<u16> = alice
        .host()
        .reading()
        .await
        .expect("the session reads")
        .group_record(&group)
        .unwrap_or_else(|_| panic!("the circle's record is read"))
        .required_capabilities
        .app_components
        .ids;
    assert_eq!(
        required,
        HAVEN_CIRCLE_COMPONENTS
            .into_iter()
            .collect::<BTreeSet<u16>>(),
        "a Haven circle requires exactly these components"
    );
}

#[tokio::test]
async fn a_pre_migration_or_foreign_key_package_is_never_invitable() {
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    let fetched = invitable(&bob).await.key_package_event;
    let resigned = |kind: u16, content: &str| {
        EventBuilder::new(Kind::Custom(kind), content)
            .tags(fetched.tags.clone())
            .finalize(&bob.keys)
            .expect("sign")
    };

    assert_eq!(
        admission(&alice, &resigned(30443, &fetched.content), None).await,
        KeyPackageAdmission::Admissible,
        "control: the package signed again under its own kind is admitted"
    );
    assert_eq!(
        admission(&alice, &resigned(443, &fetched.content), None).await,
        KeyPackageAdmission::NeedsUpdate,
        "a kind-443 KeyPackage is a peer still on a pre-migration build"
    );
    assert_eq!(
        admission(&alice, &resigned(1, &fetched.content), None).await,
        KeyPackageAdmission::Unusable,
        "a KeyPackage under any other kind is not one"
    );
    assert_eq!(
        admission(&alice, &resigned(30443, "not a key package"), None).await,
        KeyPackageAdmission::Unusable,
        "a 30443 that does not decode is offered a retry, not an update prompt"
    );
}
