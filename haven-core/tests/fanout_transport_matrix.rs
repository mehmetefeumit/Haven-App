//! What Haven's fanout transport returns about ONE relay, for every way a
//! relay can answer a publish — MDK's relay client on the publish pool, against
//! an in-process relay, and against a real one for NIP-42.
//!
//! This is the table the durable fanout's decisions are read from. `Accepted`
//! confirms. Two answers count towards "every relay proved it did not accept":
//! `TerminalRejected`, which the transport returns only when the relay's own
//! `OK` frames show it refused EVERY attempt MDK's client made in the call, and
//! `NotExposed`, Haven's own refusal before anything was handed over. Nothing
//! else may ever count towards rolling a commit back. Each case also records
//! how many `EVENT` frames the relay was sent in the one call, which is MDK's
//! to decide (`transport-nostr-adapter/src/sdk_client.rs` 733-790, v0.10.4).
//!
//! Four cases wait on timers nobody here can inject — the pool's 10 s wait for
//! an `OK` and the adapter's 20 s ceiling (`sdk_client.rs` 36-49). Their
//! outcome is fixed; only how long it takes is real: about 20 s each for the
//! withheld `OK` and the dropped socket, about 11 s for each of the two
//! timeouts that are then refused. Every other case is answered at once and
//! pays at most two 600 ms adapter backoffs.

mod cargo_graph;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use haven_core::nostr::mls::types::{
    TransportEndpointFailureKind, TransportEndpointRejectionCategory, TransportMessage,
};
use haven_core::nostr::mls::SessionManager;
use haven_core::relay::fanout::FanoutTargetOutcome;
use haven_core::relay::scripted_relay::{ScriptedRelay, Verdict};
use haven_core::relay::RelayManager;
use nostr::prelude::{EventBuilder, Filter, Keys, Kind, Tag};
use nostr_sdk::local_relay::{LocalRelay, RelayBuilder, RelayBuilderNip42, RelayBuilderNip42Mode};
use nostr_sdk::prelude::Client;
use nostr_sdk::ClientOptions;

/// A signed kind-445 event in the shape the engine's are, as the transport
/// message a fanout row freezes.
fn fanout_message() -> TransportMessage {
    fanout_message_signed_at(nostr::prelude::Timestamp::now())
}

/// [`fanout_message`], signed at `at`: a recorded commit sent again hours
/// after it was signed carries the instant it was signed.
fn fanout_message_signed_at(at: nostr::prelude::Timestamp) -> TransportMessage {
    let event = EventBuilder::new(Kind::Custom(445), "ciphertext")
        .tag(Tag::parse(["h", &"ab".repeat(32)]).expect("an h tag"))
        .custom_created_at(at)
        .sign_with_keys(&Keys::generate())
        .expect("a locally built event signs");
    SessionManager::event_to_transport_message(&event).expect("a kind-445 event converts")
}

async fn publish(target: &str, message: &TransportMessage) -> FanoutTargetOutcome {
    publish_through(&RelayManager::new(), target, message).await
}

/// [`publish`] through `manager`'s transport.
async fn publish_through(
    manager: &RelayManager,
    target: &str,
    message: &TransportMessage,
) -> FanoutTargetOutcome {
    let transport = manager.fanout_transport();
    let taken = transport.take(target).await.expect("the relay is free");
    transport.publish(target, message, taken).await
}

/// One publish to a relay that answers every `EVENT` with `OK false` and
/// `text`: the outcome, and how many frames the relay was sent.
async fn refused_with(text: &'static str) -> (FanoutTargetOutcome, usize) {
    let relay = ScriptedRelay::start();
    relay.on_publish(move |_| Verdict::Refuse(text.to_string()));
    let outcome = publish(relay.url(), &fanout_message()).await;
    assert!(
        relay.published().is_empty(),
        "a refusing relay keeps nothing"
    );
    (outcome, relay.offers())
}

const fn classified(
    outcome: &FanoutTargetOutcome,
) -> Option<(
    TransportEndpointFailureKind,
    Option<TransportEndpointRejectionCategory>,
)> {
    match outcome {
        FanoutTargetOutcome::Accepted => None,
        FanoutTargetOutcome::Failed(failure) => {
            Some((failure.kind(), failure.rejection_category()))
        }
    }
}

/// A machine-readable refusal that proves the relay did not take the event.
async fn assert_terminal(text: &'static str, category: TransportEndpointRejectionCategory) {
    let (outcome, frames) = refused_with(text).await;
    assert!(
        classified(&outcome)
            == Some((
                TransportEndpointFailureKind::TerminalRejected,
                Some(category)
            )),
        "this prefix is no longer a proven rejection in its own category",
    );
    // MDK's client re-sends after a classified refusal too; T-ADAPTER-ATTEMPTS.
    assert!(
        frames == 3,
        "the frames sent to a relay that refused have changed"
    );
}

/// The publish client holds no signer and never authenticates, so `auth-required:`
/// is an answer that cannot change: a refusal of the event, proven on every
/// attempt. Retrying it would only hand a relay that will not take the event
/// the device's address again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ok_false_auth_required_is_a_terminal_rejection() {
    let (outcome, frames) = refused_with("auth-required: we only accept events from members").await;
    assert!(
        classified(&outcome)
            == Some((
                TransportEndpointFailureKind::TerminalRejected,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            )),
        "a demand this client can never meet was left retryable",
    );
    assert!(
        frames == 3,
        "the frames sent to a relay that wants AUTH have changed"
    );
}

/// One publish to a relay that stores the first attempt in silence and answers
/// every later one `OK false` with `text`: MDK's client reports its LAST
/// attempt, a relay-spoken refusal of an event the relay holds.
///
/// About 11 s: the pool's 10 s wait for the first `OK`, then two refusals.
async fn stored_then_refused_with(text: &'static str) -> FanoutTargetOutcome {
    let relay = ScriptedRelay::start();
    let offered = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&offered);
    relay.on_publish(move |_| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            Verdict::KeepSilently
        } else {
            Verdict::Refuse(text.to_string())
        }
    });
    let message = fanout_message();
    let outcome = publish(relay.url(), &message).await;
    assert!(
        relay
            .published()
            .iter()
            .any(|event| event.id.as_bytes() == message.id.as_slice()),
        "the relay stored the first attempt: that is the case",
    );
    assert!(relay.offers() == 3, "MDK's client made its three attempts");
    outcome
}

/// A refusal is a relay's only when the relay answered EVERY attempt with one.
/// Here the first attempt was stored and never answered, so two `blocked:`
/// answers prove nothing about it: the event may be held, and a commit a relay
/// may hold is never rolled back (Security Rule 13).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timeout_then_blocked_inside_one_call_is_possibly_exposed() {
    let outcome = stored_then_refused_with("blocked: not any more").await;
    assert!(
        matches!(
            classified(&outcome),
            Some((TransportEndpointFailureKind::PossiblyExposed, _))
        ),
        "a refusal that followed an unanswered attempt was returned as proof \
         the relay does not hold the event",
    );
}

/// The same masking one class down: `rate-limited:` after an unanswered attempt
/// would read as "nothing was stored, try later", which the never-exposed
/// bound may roll back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timeout_then_rate_limited_inside_one_call_is_possibly_exposed() {
    let outcome = stored_then_refused_with("rate-limited: slow down").await;
    assert!(
        matches!(
            classified(&outcome),
            Some((TransportEndpointFailureKind::PossiblyExposed, _))
        ),
        "a rate limit that followed an unanswered attempt was returned as \
         proof nothing was stored",
    );
}

/// What Haven itself refuses before anything is handed to MDK's client is not
/// exposed, and says so: a row whose only answer were "possibly exposed" could
/// never end.
fn assert_not_exposed(outcome: &FanoutTargetOutcome, relay: &ScriptedRelay) {
    assert!(
        classified(outcome) == Some((TransportEndpointFailureKind::NotExposed, None)),
        "something Haven refused to hand over was not classified as unexposed",
    );
    assert!(relay.offers() == 0, "what Haven refused reached a relay");
    assert!(
        relay.connections() == 0,
        "what Haven refused got a relay dialled"
    );
}

/// The frozen bytes are sent only as the signed event they are: one whose
/// signature does not verify is not handed over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_whose_signature_does_not_verify_is_never_handed_over() {
    let relay = ScriptedRelay::start();
    let mut forged = fanout_message();
    let borrowed: serde_json::Value =
        serde_json::from_slice(&fanout_message().payload).expect("event json");
    let mut event: serde_json::Value = serde_json::from_slice(&forged.payload).expect("event json");
    event["sig"] = borrowed["sig"].clone();
    forged.payload = serde_json::to_vec(&event).expect("event json");

    assert_not_exposed(&publish(relay.url(), &forged).await, &relay);
}

/// The transport sends signed bytes and signs nothing. An event that arrives
/// unsigned is refused by Haven, before MDK's client — which signs an unsigned
/// event with whatever signer the client it holds has — ever sees it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsigned_event_is_never_handed_over() {
    let relay = ScriptedRelay::start();
    let mut unsigned = fanout_message();
    let mut event: serde_json::Value =
        serde_json::from_slice(&unsigned.payload).expect("event json");
    let fields = event.as_object_mut().expect("an event object");
    fields.remove("sig");
    // A gift wrap's kind: the one MDK's client would sign.
    fields.insert("kind".to_string(), serde_json::json!(1059));
    unsigned.payload = serde_json::to_vec(&event).expect("event json");

    assert_not_exposed(&publish(relay.url(), &unsigned).await, &relay);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payload_that_is_not_an_event_is_never_handed_over() {
    let relay = ScriptedRelay::start();
    let mut message = fanout_message();
    message.payload = b"not an event".to_vec();

    assert_not_exposed(&publish(relay.url(), &message).await, &relay);
}

/// The first fact "can never authenticate" rests on, against a real relay that
/// demands NIP-42 authentication to write: Haven's publish is refused on every
/// attempt and the relay keeps nothing — while a client that holds a key and
/// answers the challenge gets the SAME event stored, so the refusal was the
/// missing authentication and nothing else.
///
/// Answering would sign a relay's challenge with a key: on this client, the
/// only key there could ever be is the identity key, bound by that signature
/// to the group's routing id, the device's address and the time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_publish_client_never_answers_a_nip42_challenge() {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let relay = LocalRelay::new(RelayBuilder::default().nip42(RelayBuilderNip42 {
        mode: RelayBuilderNip42Mode::Write,
    }));
    relay.run().await.expect("the auth relay runs");
    let url = relay.url().await.to_string();
    let message = fanout_message();
    let event = SessionManager::transport_message_to_event(&message).expect("the frozen event");

    let outcome = publish(&url, &message).await;
    assert!(
        classified(&outcome)
            == Some((
                TransportEndpointFailureKind::TerminalRejected,
                Some(TransportEndpointRejectionCategory::AuthRequired)
            )),
        "the publish client was not refused for want of authentication: it \
         answered the challenge, or the relay never issued one",
    );

    let control = Client::builder()
        .signer(Keys::generate())
        .opts(ClientOptions::default().automatic_authentication(true))
        .build();
    control.add_relay(&url).await.expect("add the relay");
    control.connect().await;
    assert!(
        held_copies(&control, &url, event.id).await == 0,
        "the relay kept an event from a client that never authenticated",
    );
    let sent = control
        .send_event_to([url.clone()], &event)
        .await
        .expect("the control's publish completes");
    assert!(
        sent.success.len() == 1 && held_copies(&control, &url, event.id).await == 1,
        "the relay refused the same event from a client that DID authenticate: \
         the refusal above was not about authentication, so it proves nothing",
    );
    control.shutdown().await;
}

/// How many events with `id` the relay at `url` serves `client`.
async fn held_copies(client: &Client, url: &str, id: nostr::prelude::EventId) -> usize {
    client
        .fetch_events_from(
            [url],
            Filter::new().id(id),
            std::time::Duration::from_secs(30),
        )
        .await
        .expect("the fetch completes on the relay's EOSE")
        .len()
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

/// The cargo checkout of MDK's Nostr adapter this crate links.
fn mdk_relay_client_source() -> String {
    mdk_source("transport-nostr-adapter", "src/sdk_client.rs")
}

/// Why an invite's Welcomes can be released by a confirm alone, and what
/// that rests on at this pin — three things in three codebases, none of
/// which an API promises:
///
/// * MDK stages a plain invite with `OpenMLS`'s `add_members`, whose commit
///   carries an `UpdatePath`; only an invite that also grants an admin is
///   built without one;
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
        send.contains(
            "let (commit_out, welcome_out) = if granted_admin_ids.is_empty() {
            let (commit_out, welcome_out, _gi) = mls_group
                .add_members(&provider, &self.identity.signer, &parsed_kps)"
        ),
        "MDK no longer stages an invite that grants no admin with `add_members`",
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
    let membership = mdk_source("openmls", "src/group/mls_group/membership.rs");
    assert!(
        membership.contains("self.add_members_internal(provider, signer, key_packages, true)"),
        "`add_members` no longer forces the path its commit is refused by",
    );
    // An invite is built wherever `SendIntent::Invite` is followed by its
    // fields rather than matched: each such place grants no admin.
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
                    fields.contains("initial_admins:Vec::new(),"),
                    "{}: an invite grants an admin",
                    path.display()
                );
            }
        }
    }
    assert_eq!(built, 1, "Haven builds its invite in one place");
}
