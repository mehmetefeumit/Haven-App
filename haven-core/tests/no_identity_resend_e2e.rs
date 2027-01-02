//! What Haven publishes is never sent as the identity (owner-directed
//! 2026-12-19): a relay's `auth-required:` draws no `AUTH`, for a change of a
//! circle, a Welcome and a location (Security Rules 13 and 16). It ends a
//! change and a location, which are sent there once; a Welcome stays owed and
//! only its own one-time-signed wrap ever goes again. Nothing logged about it
//! names the relay, the challenge or the identity (Rule 15).
//!
//! Each relay here challenges and would accept any answer, behind a front that
//! records every frame this device sent it.

mod helpers;

use std::time::Duration;

use cgka_traits::maintenance::WallClock as _;
use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::{EvolutionStatus, LocationPublish, LocationSeal, SealOutcome};
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::runtime_transport::{BackgroundSends, DriveMode};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use helpers::drive::{epoch, gift_wraps, roster, staged, HOUR_MS};
use helpers::{
    assert_no_needles, assert_some_line_from, capture_haven_log_here, haven_core_lines, invitable,
    setup_circle, CircleMember,
};
use nostr::prelude::{Event, Kind};

const HOUR: Duration = Duration::from_millis(HOUR_MS);
const CHALLENGE: &str = "scripted-challenge-5f0e";

/// A relay that answers every event with a challenge and `auth-required:`,
/// and any `AUTH` with `OK true`, and the front it is reached through.
fn demanding_auth() -> (ScriptedRelay, RecordingFront) {
    let relay = ScriptedRelay::start();
    relay.accept_auth();
    relay.on_publish(|event| {
        Verdict::Frames(vec![
            serde_json::json!(["AUTH", CHALLENGE]).to_string(),
            serde_json::json!(["OK", event.id, false, "auth-required: members only"]).to_string(),
        ])
    });
    let front = RecordingFront::start(relay.url());
    (relay, front)
}

/// Every `EVENT` this device sent through `front`; fails when it sent
/// anything else, an `AUTH` among it.
fn sent_anonymously(front: &RecordingFront) -> Vec<Event> {
    front
        .frames()
        .into_iter()
        .map(|frame| {
            assert!(!frame.binary, "a binary frame was sent");
            let frame: serde_json::Value =
                serde_json::from_str(&frame.text).expect("a client frame is JSON");
            assert!(frame[0] != "AUTH", "the relay's challenge was answered");
            assert!(frame[0] == "EVENT", "a send connection carried no EVENT");
            Event::from_json(frame[1].to_string()).expect("an event")
        })
        .collect()
}

/// A drive that may send, `by` later.
async fn drive_after(member: &CircleMember, by: Duration) {
    member.clocks.advance(by);
    let sends = BackgroundSends {
        permitted: true,
        window: None,
        epoch: 0,
    };
    let resumed = member.circle.drive_background(sends).await.expect("a hold");
    assert!(!resumed.errored, "a drive failed");
}

/// Three hourly drives that may send: what is still owed goes out again.
async fn hours_of_drives(member: &CircleMember) {
    for _ in 0..3 {
        drive_after(member, HOUR).await;
    }
}

async fn invited_at(member: &CircleMember, inboxes: &[&str]) -> MemberKeyPackage {
    MemberKeyPackage {
        inbox_relays: inboxes.iter().map(ToString::to_string).collect(),
        ..invitable(member).await
    }
}

async fn seal(member: &CircleMember, group: &GroupId) -> SealOutcome {
    let fix = LocationMessage::new(48.2, 16.3);
    member
        .circle
        .seal_location_driven(group, &fix, DriveMode::Full, 0)
        .await
        .expect("the seal is asked")
}

/// An invite, a removal and a relay change: each is sent once, undone, and
/// told as undone, in place of being sent again as the identity.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_refused_for_authentication_is_undone_and_never_sent_as_the_identity() {
    for change in ["an invite", "a removal", "a relay change"] {
        let (relay, front) = demanding_auth();
        let inbox = ScriptedRelay::start();
        let fx = setup_circle(2, &[front.url()]).await;
        let (admin, bob) = (fx.admin(), &fx.members[1]);
        let before = (epoch(admin, &fx.group), roster(admin, &fx.group));

        let made = match change {
            "an invite" => {
                let carol = CircleMember::new();
                let invited = [invited_at(&carol, &[inbox.url()]).await];
                admin.circle.add_members_driven(&fx.group, &invited).await
            }
            "a removal" => {
                let named = [bob.pubkey_hex()];
                admin.circle.remove_members_driven(&fx.group, &named).await
            }
            _ => {
                let moved = [inbox.url().to_owned()];
                let circle = &admin.circle;
                circle.update_circle_relays_driven(&fx.group, &moved).await
            }
        }
        .expect("the change is asked for");
        assert_eq!(made.status, EvolutionStatus::RolledBack, "{change}");
        hours_of_drives(admin).await;

        assert_eq!(
            sent_anonymously(&front).len(),
            1,
            "{change}: not sent exactly once"
        );
        assert_eq!(inbox.offers(), 0, "{change}: sent elsewhere");
        assert!(relay.published().is_empty(), "premise: it took nothing");
        assert!(staged(admin, &fx.group).await.is_none(), "{change}");
        assert!(
            (epoch(admin, &fx.group), roster(admin, &fx.group)) == before,
            "{change}: a change no relay took was applied"
        );
    }
}

/// A Welcome an inbox relay refuses with `auth-required:` is not delivered and
/// stays owed. No `AUTH` is ever written, so no connection that answered a
/// challenge carries it, and each later offer is the stored wrap, byte for
/// byte. A relay is offered it once in a drive, and not before its wait is
/// over: after eight refusals that is an hour.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_refused_for_authentication_is_offered_again_only_as_the_same_anonymous_wrap() {
    let circle = ScriptedRelay::start();
    let (first, second) = (demanding_auth(), demanding_auth());
    let (founder, carol) = (CircleMember::new(), CircleMember::new());
    let invited = [invited_at(&carol, &[first.1.url(), second.1.url()]).await];
    let config = CircleConfig::new("Invite").with_relays([circle.url().to_owned()]);

    let created = founder
        .circle
        .create_circle_driven(&invited, &config)
        .await
        .expect("the circle is created");
    assert_eq!(created.outcome.welcomes_sent, 0, "a refusal was a delivery");
    let sent = || [&first.1, &second.1].map(sent_anonymously);
    let offers = || sent().map(|sent| sent.len());
    assert_eq!(offers(), [1, 1], "not offered to each relay once");
    for drives in 1..8 {
        drive_after(&founder, HOUR).await;
        assert_eq!(offers(), [drives + 1; 2], "not once in a drive");
    }
    drive_after(&founder, HOUR / 2).await;
    assert_eq!(offers(), [8, 8], "offered before the relay's wait was over");
    // Past the hour by a margin, so the clocks' real-time part decides nothing.
    drive_after(&founder, HOUR / 2 + Duration::from_secs(60)).await;
    assert_eq!(offers(), [9, 9], "no longer owed");

    let sent = sent().concat();
    assert!(
        sent[0].kind == Kind::GiftWrap && sent.iter().all(|wrap| *wrap == sent[0]),
        "something besides the one Welcome was sent"
    );
    assert!(
        sent[0].pubkey != founder.keys.public_key(),
        "the wrap names the inviter"
    );
}

/// The offers end 95 hours after the wrap's stamp, Haven's own cut, though
/// the relay's wait is over and MDK would go on for seven days.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_refused_for_authentication_is_offered_until_95_hours_after_its_stamp() {
    let (circle, (inbox, front)) = (ScriptedRelay::start(), demanding_auth());
    let (founder, carol) = (CircleMember::new(), CircleMember::new());
    let invited = [invited_at(&carol, &[front.url()]).await];
    let config = CircleConfig::new("Invite").with_relays([circle.url().to_owned()]);
    founder
        .circle
        .create_circle_driven(&invited, &config)
        .await
        .expect("the circle is created");
    let offered = sent_anonymously(&front);
    assert_eq!(offered.len(), 1, "premise: the relay was asked");
    assert!(inbox.published().is_empty(), "premise: it refused");

    // NIP-59 dates the stamp up to two days back, so it is counted from.
    let end = offered[0].created_at.as_secs() + 95 * 3_600;
    let left = end - founder.clocks.now().0;
    drive_after(&founder, Duration::from_secs(left - 1_800)).await;
    assert_eq!(sent_anonymously(&front).len(), 2, "ended too soon");
    drive_after(&founder, HOUR).await;
    let sent = sent_anonymously(&front);
    assert_eq!(sent.len(), 2, "offered past its end");
    assert!(sent[1] == sent[0], "another wrap was sent");
}

/// An inbox relay that never asks is never signed in to.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_an_inbox_relay_takes_anonymously_draws_no_authentication() {
    let (circle, inbox) = (ScriptedRelay::start(), ScriptedRelay::start());
    let front = RecordingFront::start(inbox.url());
    let (founder, carol) = (CircleMember::new(), CircleMember::new());
    let invited = [invited_at(&carol, &[front.url()]).await];
    let config = CircleConfig::new("Invite").with_relays([circle.url().to_owned()]);

    let created = founder
        .circle
        .create_circle_driven(&invited, &config)
        .await
        .expect("the circle is created");

    assert_eq!(created.outcome.welcomes_sent, 1, "not delivered");
    assert!(
        sent_anonymously(&front) == gift_wraps(&inbox),
        "the Welcome"
    );
}

/// A location is told as refused, and neither that call nor a later drive
/// sends it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_location_refused_for_authentication_is_never_sent_as_the_identity() {
    let (_relay, front) = demanding_auth();
    let fx = setup_circle(2, &[front.url()]).await;

    let sealed = seal(fx.admin(), &fx.group).await.seal;
    assert!(
        matches!(
            sealed,
            LocationSeal::Sealed {
                publish: LocationPublish::Refused,
                ..
            }
        ),
        "not told as refused: {sealed:?}"
    );
    hours_of_drives(fx.admin()).await;

    let sent = sent_anonymously(&front);
    assert!(
        sent.len() == 1 && sent[0].kind == Kind::MlsGroupMessage,
        "the location was not sent exactly once"
    );
    assert!(
        sent[0].pubkey != fx.admin().keys.public_key(),
        "the location names its sender"
    );
}

/// The refusal of a change and of a location leaves a log that names neither
/// the relay, nor its challenge, nor its words, nor who was refused what.
#[tokio::test(flavor = "current_thread")]
async fn a_refusal_for_authentication_leaves_no_identifier_in_a_log() {
    let (relay, front) = demanding_auth();
    let fx = setup_circle(2, &[front.url()]).await;
    let admin = fx.admin();

    let lines = capture_haven_log_here(async {
        let _ = seal(admin, &fx.group).await;
        let moved = [relay.url().to_owned()];
        let made = admin
            .circle
            .update_circle_relays_driven(&fx.group, &moved)
            .await
            .expect("the change is asked for");
        assert_eq!(made.status, EvolutionStatus::RolledBack);
        hours_of_drives(admin).await;
    })
    .await;

    let sent = sent_anonymously(&front);
    assert_eq!(sent.len(), 2, "premise: both were refused");
    let lines = haven_core_lines(&lines);
    assert_some_line_from(&lines, "haven_core");
    let (location, change) = (sent[0].id.to_hex(), sent[1].id.to_hex());
    assert_no_needles(
        &lines,
        &[
            CHALLENGE,
            "members only",
            front.url(),
            relay.url(),
            &admin.pubkey_hex(),
            &location,
            &change,
        ],
    );
}
