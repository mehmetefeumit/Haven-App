//! What a relay's answer to a send of Haven's does, where one classification
//! alone does not say it: a refusal that follows an attempt the relay never
//! answered, what Haven itself refuses to hand over, and a real relay that
//! demands NIP-42. Each single answer's class is the table in
//! `relay/runtime_transport.rs` (`every_ok_is_classified_as_the_table_says`).
//!
//! Two answers count towards "no relay can hold it": a relay's own final
//! refusal and `NotExposed`, Haven's refusal before anything was written.
//! Nothing else may ever roll a commit back (Security Rule 13).

mod cargo_graph;
mod helpers;

use std::sync::Arc;
use std::time::Duration;

use cgka_traits::maintenance::{MonotonicClock, WallClock};
use cgka_traits::transport::{TransportEnvelope, TransportMessage, TransportSource};
use cgka_traits::transport_adapter::{
    TransportAdapter as _, TransportAdapterError, TransportEndpoint, TransportEndpointFailureKind,
    TransportPublishReport, TransportPublishRequest, TransportPublishTarget,
};
use cgka_traits::{GroupId, MemberId, MessageId, Timestamp};
use futures::StreamExt as _;
use haven_core::circle::{CircleStorage, CIRCLES_DB_FILENAME};
use haven_core::nostr::mls::{CommitNotes, StorageConfig};
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::recording_front::RecordingFront;
use haven_core::relay::runtime_transport::{runtime_transport, DriveMode, RuntimeTransport};
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use helpers::drive::{
    epoch, group_messages, records_of, stage_relays, staged, MemberClocks, HOUR_MS,
};
use helpers::setup_circle;
use helpers::signals::within;
use nostr::prelude::{Event, EventBuilder, EventId, Filter, FinalizeEvent as _, Keys, Kind, Tag};
use nostr_sdk::authenticator::SignerAuthenticator;
use nostr_sdk::local_relay::{LocalRelay, LocalRelayBuilderNip42};
use nostr_sdk::prelude::{Client, ReqTarget};
use tempfile::TempDir;

/// A relay change whose one relay took the commit and never answered, then
/// answers every later send of it with `text`: it stays the pending commit,
/// byte for byte, for as long as that lasts, and is confirmed by the relay's
/// first acknowledgement.
async fn a_refusal_after_silence_ends_nothing(text: &'static str) {
    let relay = ScriptedRelay::start();
    let fx = setup_circle(2, &[relay.url()]).await;
    let admin = fx.admin();
    let before = epoch(admin, &fx.group);
    let moved = [relay.url(), "wss://moved.example.com"];
    let pending = stage_relays(admin, &fx.group, &relay, &moved).await;

    relay.on_publish(move |_| Verdict::Refuse(text.to_owned()));
    for _ in 0..3 {
        let asked = relay.offers();
        admin.clocks.advance(Duration::from_millis(HOUR_MS));
        let _ = admin.circle.drive_foreground(0).await.expect("a drive");
        assert!(relay.offers() > asked, "premise: the relay was asked again");
        let kept = staged(admin, &fx.group).await;
        assert!(
            kept.is_some_and(|kept| kept.message_id == pending.message_id),
            "a refusal that followed an unanswered send ended the commit",
        );
        let records = records_of(admin, &fx.group).await;
        assert!(
            records.len() == 1 && records[0].target_may_hold_event(0),
            "the relay that may hold the commit was recorded as not holding it",
        );
        assert_eq!(epoch(admin, &fx.group), before, "applied unconfirmed");
    }

    relay.on_publish(|_| Verdict::KeepSaying("duplicate: already have it".to_owned()));
    admin.clocks.advance(Duration::from_millis(HOUR_MS));
    let _ = admin.circle.drive_foreground(0).await.expect("a drive");
    assert!(staged(admin, &fx.group).await.is_none(), "still pending");
    assert_eq!(epoch(admin, &fx.group), before + 1, "not confirmed");
    let kept = group_messages(&relay);
    assert!(
        kept.len() == 1 && kept[0].id.as_bytes() == pending.message_id.as_slice(),
        "another commit than the pending one was sent",
    );
}

/// A refusal proves a relay does not hold an event only where no earlier send
/// of it went unanswered: `blocked:` afterwards says nothing about the first.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_blocked_after_an_unanswered_send_stays_pending() {
    a_refusal_after_silence_ends_nothing("blocked: not any more").await;
}

/// The same one class down: `rate-limited:` alone reads as "nothing was
/// stored, try later".
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_rate_limited_after_an_unanswered_send_stays_pending() {
    a_refusal_after_silence_ends_nothing("rate-limited: slow down").await;
}

const ROUTE: [u8; 32] = [0xab; 32];

/// A signed kind-445 event in the shape the engine's are.
fn group_event() -> Event {
    EventBuilder::new(Kind::MlsGroupMessage, "ciphertext")
        .tag(Tag::parse(["h", &hex::encode(ROUTE)]).expect("an h tag"))
        .finalize(&Keys::generate())
        .expect("a locally built event signs")
}

fn json(event: &Event) -> serde_json::Value {
    serde_json::to_value(event).expect("event json")
}

/// The transport a session's runtime sends through, open for a full hold, on
/// a store of its own and over the notes of a circle store that holds no
/// circle, so none is one the user left. The directory is the notes' own.
fn transport() -> (RuntimeTransport, TempDir) {
    let store = StorageConfig::in_memory_storage().expect("a store");
    let dir = tempfile::tempdir().expect("a directory");
    let notes = CircleStorage::new(&dir.path().join(CIRCLES_DB_FILENAME), None)
        .expect("the circle store opens");
    let clocks = MemberClocks::held();
    let transport = runtime_transport(
        Client::default(),
        store,
        Arc::new(notes) as Arc<dyn CommitNotes>,
        Arc::clone(&clocks) as Arc<dyn WallClock>,
        clocks as Arc<dyn MonotonicClock>,
        Arc::default(),
    );
    transport.gate.set(DriveMode::Full);
    (transport, dir)
}

/// `payload` handed to the transport for `relay` as the frozen message `id`.
async fn hand_over(
    transport: &RuntimeTransport,
    relay: &ScriptedRelay,
    id: EventId,
    payload: Vec<u8>,
) -> Result<TransportPublishReport, TransportAdapterError> {
    let request = TransportPublishRequest {
        account_id: MemberId::new(vec![1; 32]),
        message: TransportMessage {
            id: MessageId::new(id.as_bytes().to_vec()),
            payload,
            timestamp: Timestamp(nostr::prelude::Timestamp::now().as_secs()),
            causal_deps: Vec::new(),
            source: TransportSource("nostr".to_owned()),
            envelope: TransportEnvelope::GroupMessage {
                transport_group_id: ROUTE.to_vec(),
            },
        },
        target: TransportPublishTarget::Group {
            group_id: GroupId::new(vec![7; 32]),
            transport_group_id: ROUTE.to_vec(),
            endpoints: vec![TransportEndpoint(relay.url().to_owned())],
        },
        required_acks: 1,
    };
    transport.adapter.publish(request).await
}

/// `payload` is refused before a relay is dialled, and said to be exposed to
/// none; the genuine `event` it was made of is then taken, so the refusal was
/// the payload's.
async fn assert_never_handed_over(event: &Event, payload: Vec<u8>) {
    let (relay, (transport, _notes_dir)) = (ScriptedRelay::start(), transport());
    let refused = hand_over(&transport, &relay, event.id, payload)
        .await
        .expect_err("it is refused");
    let failures = refused.publish_endpoint_failures();
    assert!(
        failures.len() == 1 && failures[0].kind == TransportEndpointFailureKind::NotExposed,
        "something Haven refused to hand over was not classified as unexposed",
    );
    assert_eq!(relay.connections(), 0, "a relay was dialled for it");

    let genuine = serde_json::to_vec(event).expect("event json");
    let taken = hand_over(&transport, &relay, event.id, genuine).await;
    assert!(
        taken.is_ok_and(|report| report.accepted_count() == 1)
            && relay.published() == [event.clone()],
        "premise: the genuine event is taken",
    );
}

/// The frozen bytes are sent only as the signed event they are: one that
/// carries another event's signature is not handed over.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_whose_signature_does_not_verify_is_never_handed_over() {
    let event = group_event();
    let mut forged = json(&event);
    forged["sig"] = json(&group_event())["sig"].clone();
    assert_never_handed_over(&event, forged.to_string().into_bytes()).await;
}

/// The transport sends signed bytes and signs nothing.
#[tokio::test(flavor = "multi_thread")]
async fn an_unsigned_event_is_never_handed_over() {
    let event = group_event();
    let mut unsigned = json(&event);
    unsigned.as_object_mut().expect("an object").remove("sig");
    assert_never_handed_over(&event, unsigned.to_string().into_bytes()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payload_that_is_not_an_event_is_never_handed_over() {
    assert_never_handed_over(&group_event(), b"not an event".to_vec()).await;
}

/// Against a real relay that demands NIP-42 authentication to write: Haven
/// writes its commit and nothing else, which is refused and undone, while a
/// client that holds a key and answers the challenge gets an event of the same
/// kind stored, so the refusal was the missing authentication and nothing
/// else. The refusal alone would not show that no answer was made: an event is
/// written once, whatever the relay is told after it.
///
/// Answering would sign a relay's challenge with the identity key, bound by
/// that signature to the group's routing id, the device's address and the
/// time.
#[tokio::test(flavor = "multi_thread")]
async fn the_publish_client_never_answers_a_nip42_challenge() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = LocalRelay::builder()
        .nip42(LocalRelayBuilderNip42::write())
        .build();
    relay.run().await.expect("the auth relay runs");
    let url = relay.url().await.to_string();
    let front = RecordingFront::start(&url);
    let fx = setup_circle(2, &[front.url()]).await;
    let admin = fx.admin();

    let moved = [front.url().to_owned(), "wss://moved.example.com".to_owned()];
    let made = admin
        .circle
        .update_circle_relays_driven(&fx.group, &moved)
        .await
        .expect("the change is asked for");
    assert_eq!(
        made.status,
        EvolutionStatus::RolledBack,
        "premise: the relay did not refuse the commit",
    );
    drop(fx);
    within("the device's connection's end", front.wait_closed(1)).await;
    let wrote: Vec<bool> = front
        .frames()
        .iter()
        .map(|frame| frame.text.starts_with(r#"["EVENT""#))
        .collect();
    assert_eq!(
        wrote,
        [true],
        "something besides the one commit was written"
    );

    let control = Client::builder()
        .authenticator(SignerAuthenticator::new(Keys::generate()))
        .build();
    control.add_relay(&url).await.expect("add the relay");
    control.connect().await;
    assert_eq!(
        group_events_held(&control, &url).await,
        0,
        "the relay kept an event from a client that never authenticated",
    );
    let sent = control
        .send_event(&group_event())
        .await
        .expect("the control's publish completes");
    assert!(
        sent.success.len() == 1 && group_events_held(&control, &url).await == 1,
        "the relay refused a client that DID authenticate: the refusal above \
         was not about authentication, so it proves nothing",
    );
    control.shutdown().await;
}

/// How many kind-445 events the relay at `url` serves `client`.
async fn group_events_held(client: &Client, url: &str) -> usize {
    let held = Filter::new().kind(Kind::MlsGroupMessage);
    let mut served = client
        .stream_events(ReqTarget::single(url, [held]))
        .timeout(Duration::from_secs(30))
        .await
        .expect("the relay is asked");
    let mut count = 0;
    while let Some((_, event)) = served.next().await {
        event.expect("the relay serves its events");
        count += 1;
    }
    count
}

/// `file` of the MDK crate `package`, from the checkout cargo resolved for
/// this crate.
fn mdk_source(package: &str, file: &str) -> String {
    let metadata = cargo_graph::host_metadata();
    let manifest = metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|candidate| candidate["name"] == package)
        .and_then(|candidate| candidate["manifest_path"].as_str())
        .expect("the crate is in the graph");
    std::fs::read_to_string(std::path::Path::new(manifest).with_file_name(file))
        .expect("read MDK's source")
}

/// Why an invite's Welcomes can be released by a confirm alone, and what
/// that rests on at this pin — four things in three codebases, none of
/// which an API promises:
///
/// * MDK stages an invite that grants no admin with a forced `UpdatePath`,
///   on every suite but a post-quantum one;
/// * Haven's circles are classical, and are held there;
/// * Haven's invite grants no admin, anywhere;
/// * the `OpenMLS` fork refuses to stage an own commit that carries a path
///   and is not the pending one, so the engine cannot apply such a commit
///   from its own stored row — a commit WITHOUT a path it can
///   (`docs/MDK_UPSTREAM_TRACKER.md` T-ROLLBACK-RESURRECT).
///
/// Were any of them to change, an invite could be applied with its Welcomes
/// never promoted: the invitee on the roster with no way in.
#[test]
fn an_invites_commit_is_applied_only_through_a_confirm_at_this_pin() {
    let send = mdk_source("cgka-engine", "src/message_processor/send.rs");
    assert!(
        send.contains("!crate::provider::is_post_quantum_ciphersuite(mls_group.ciphersuite())"),
        "MDK no longer forces a path on every classical invite",
    );
    // The staged invite, and the measured one that is never sent.
    assert_eq!(
        send.matches("= add_forces_update_path(&mls_group);")
            .count(),
        2,
        "MDK stages an invite somewhere this does not know",
    );
    assert_eq!(
        send.matches(".force_self_update(force_update_path)")
            .count(),
        2,
        "an invite's path is no longer the one its suite decides",
    );
    assert_eq!(
        cgka_traits::DEFAULT_CIPHERSUITE_ID,
        1,
        "circles are founded on another suite than RFC 9420's 0x0001",
    );
    let fork = mdk_source("openmls", "src/group/mls_group/processing.rs");
    assert!(
        fork.contains(
            "if is_own_commit && commit.path.is_some() {
                    return Err(StageCommitError::OwnCommitMismatch.into());
                }"
        ),
        "the fork no longer refuses an own commit that carries a path",
    );
    // An invite is built wherever `SendIntent::Invite` is followed by its
    // fields rather than matched, in a test as in the product: each such
    // place grants no admin.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the repository");
    let mut built = 0;
    for dir in ["haven-core/src", "haven/rust_builder/src"] {
        let mut files = vec![root.join(dir)];
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(
                    std::fs::read_dir(&path)
                        .expect("read a source directory")
                        .map(|entry| entry.expect("a directory entry").path()),
                );
                continue;
            }
            if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read Haven's source");
            for (at, _) in source.match_indices("SendIntent::Invite {") {
                let fields: String = source[at..]
                    .chars()
                    .take_while(|c| *c != '}')
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if fields.contains("..") {
                    continue;
                }
                built += 1;
                assert!(
                    fields.contains("initial_admins:Vec::new(),")
                        || fields.contains("initial_admins:vec![],"),
                    "{}: an invite grants an admin",
                    path.display()
                );
            }
        }
    }
    assert!(built > 0, "the scan found no invite at all");
}
