//! O5's taxonomy, produced through the rig, and an explicit account of the arms
//! that have no case.
//!
//! Every receive-side arm below is reached by ingesting a REAL event on a REAL
//! device: no arm is "reached" by writing the state it describes into the store
//! and calling that a case. The engine's outcome-to-verdict table is pinned
//! beside the rig cases, one constructed outcome per variant.
//!
//! # The arms with no case here, and why
//!
//! Saying "one case per reachable arm" without saying which arms are
//! unreachable is a coverage claim nobody can check. At this pin the taxonomy
//! has exactly four arms this file does not produce through the rig:
//!
//! * **`ForwardDistance`** — the short-circuit that reports a stored
//!   `Retryable` row at an epoch at or below the tip. Reaching it needs a row
//!   staged as `Retryable` for content the device can now apply AND a fresh
//!   ingest of that same content, and the engine answers the second ingest of
//!   one MLS message from its recorded outcome instead. Phase 2, with the
//!   engine's own retry tick.
//! * **`SelfEvicted`** — this device's own leaf removed. It needs a removal
//!   commit, which is scenario S02/S21's machinery and not in this phase.
//! * **`PeelDeferredCapped`** — `ResourceRefused` once the per-group
//!   `PeelDeferred` store holds `MAX_PEEL_DEFERRED_ROWS_PER_GROUP` rows.
//!   Reaching it costs a flood of that size, which S16's `outsider-flood`
//!   (`scenarios/s16_storage_growth.rs`) already feeds through this same
//!   [`classify`]; it is not repeated here.
//! * **`RejoinPending`** — a validated replacement Welcome awaiting the user's
//!   consent. The rig drives no re-join.
//!
//! Everything else in [`Verdict`] has a case below, and the enumeration test at
//! the bottom is what keeps that sentence true.
//!
//! # Rule 15
//!
//! Nothing here formats a `haven_core` / `cgka_*` / `nostr` / `openmls` value.
//! The needle test at the bottom is the proof that the classifier's own output
//! carries nothing either — including in a PANIC message, which is where a
//! `{:?}` of a verdict would land.

#![allow(clippy::missing_panics_doc)]

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use haven_core::circle::CircleError;
use haven_core::location::LocationMessage;
use haven_core::nostr::mls::storage::{
    delete_openmls_group_state_for_test, is_session_live, openmls_group_keys_for_test,
    StorageConfig,
};
use haven_core::nostr::mls::types::{
    AccountDeviceEffects, AccountIngestEffects, DeferralLineage, EpochId, GroupId,
    InboundResourceLimit, IngestOutcome, InputRejectionCategory, LocalIngestState, MessageState,
    OpenMlsContentKind, ProposalRejectionCategory, ScreenedIngest, StaleReason,
};
use haven_core::nostr::NostrError;
use haven_core::relay::fanout::{DriveMode, EvolutionStatus, LocationSeal, SendHeld};
use haven_core::test_seams::SILENT_RESEND_BASE;
use haven_soak::nemesis::types::DropClass;
use haven_soak::oracle::undecryptable::{
    classify, classify_ingest, classify_send, classify_session_send, classify_settled_sibling,
    Cause, Probe, StoredRow, Verdict,
};
use haven_soak::rig::circle::{build_circle, PAST_THE_WINDOW};
use haven_soak::rig::{
    install_process_globals, no_pending_fanout, poll_until, CircleTag, DeviceTag, RigError,
    SimCircle, SimDevice, Step,
};
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Tag, Timestamp};
use nostr_sdk::local_relay::{LocalRelay, LocalRelayBuilder, WritePolicy, WritePolicyResult};
use tokio::sync::watch;

// ── A fault-free relay ──────────────────────────────────────────────────────

/// Keeps every event it is sent, in order, and answers once `open` is true: a
/// relay that has the event and has not said so yet.
#[derive(Debug)]
struct Answers {
    open: watch::Receiver<bool>,
    sent: Arc<Mutex<Vec<Event>>>,
}

impl WritePolicy for Answers {
    fn admit_event<'a>(
        &'a self,
        event: &'a Event,
        _addr: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = WritePolicyResult> + Send + 'a>> {
        self.sent.lock().expect("unpoisoned").push(event.clone());
        let mut open = self.open.clone();
        Box::pin(async move {
            let _ = open.wait_for(|open| *open).await;
            WritePolicyResult::Accept
        })
    }
}

/// The plainest possible relay: a real in-process relay that breaks in no way
/// at all, and answers when it is told to.
///
/// Deliberately NOT the rig's own `SimRelay`: these tests assert the
/// classifier, and a classifier case must not fail because a fault layer it
/// never uses changed.
struct PlainRelay {
    url: String,
    answers: watch::Sender<bool>,
    sent: Arc<Mutex<Vec<Event>>>,
    _relay: LocalRelay,
}

impl PlainRelay {
    async fn start() -> Self {
        let (answers, open) = watch::channel(true);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let relay = LocalRelayBuilder::default()
            .addr(IpAddr::V4(Ipv4Addr::LOCALHOST))
            .write_policy(Answers {
                open,
                sent: Arc::clone(&sent),
            })
            .build();
        relay.run().await.expect("the relay binds");
        let url = relay.url().await.to_string();
        Self {
            url,
            answers,
            sent,
            _relay: relay,
        }
    }
}

// ── Fixture ─────────────────────────────────────────────────────────────────

/// Two devices, one relay, one real circle. No live plane runs, so nothing but
/// a case's own ingest ever hands a device an event.
struct World {
    devices: Vec<SimDevice>,
    circle: SimCircle,
    relay: PlainRelay,
}

impl World {
    async fn build(members: usize) -> Self {
        install_process_globals().expect("the ws:// loopback opt-in");
        let relay = PlainRelay::start().await;
        let urls = vec![relay.url.clone()];
        let devices: Vec<SimDevice> = (0..members)
            .map(|ordinal| {
                SimDevice::open(
                    DeviceTag::new(u32::try_from(ordinal).expect("small")),
                    &urls,
                )
                .expect("open a device")
            })
            .collect();
        let circle = build_circle(CircleTag::new(0), &devices, &urls)
            .await
            .expect("build a circle");
        Self {
            devices,
            circle,
            relay,
        }
    }

    fn admin(&self) -> &SimDevice {
        &self.devices[0]
    }

    fn peer(&self) -> &SimDevice {
        &self.devices[1]
    }

    fn peer_mut(&mut self) -> &mut SimDevice {
        &mut self.devices[1]
    }

    const fn group(&self) -> &GroupId {
        self.circle.mls_group_id()
    }

    /// Moves both devices' session clocks forward, together.
    fn step_clocks(&self, by: Duration) {
        for device in &self.devices {
            device.clocks().step(by);
        }
    }

    /// The routing tag a kind 445 of this circle carries.
    fn routing_tag(&self) -> Tag {
        Tag::custom("h", [hex::encode(self.circle.nostr_group_id())])
    }
}

/// One real, routable location event from `device`.
async fn location(device: &SimDevice, group: &GroupId) -> Event {
    device
        .manager()
        .expect("manager")
        .seal_location_for_test(group, &LocationMessage::new(48.85, 2.35))
        .await
        .unwrap_or_else(|_| panic!("a location is sealed"))
        .0
}

// ── Haven's own pre-authentication screen ───────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_expired_location_is_not_screened_and_applies() {
    // Fed to the seam directly, and that is not a shortcut: the relay pool
    // drops an expired event before it notifies a client, so no delivery path
    // carries one. Haven's own judgement is the subject: the NIP-40 tag is not
    // a validity signal (Marmot `transports/nostr.md:190-192`).
    let world = World::build(2).await;
    let sent = location(world.admin(), world.group()).await;
    let expired = EventBuilder::new(Kind::Custom(445), sent.content.clone())
        .tags([world.routing_tag(), Tag::expiration(Timestamp::from(1))])
        .finalize(&Keys::generate())
        .expect("sign");

    assert!(
        classify(world.peer(), &expired, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::Applied,
        "a co-member's location past its NIP-40 expiration reaches the engine and applies"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unparseable_envelope_is_a_pre_auth_rejection() {
    let world = World::build(2).await;
    let unroutable = EventBuilder::new(Kind::Custom(445), "no routing tag")
        .finalize(&Keys::generate())
        .expect("sign");

    assert!(
        classify(world.peer(), &unroutable, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::PreAuth,
        "an unparseable envelope is a pre-authentication rejection"
    );
}

// ── The engine's own outcomes ───────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_for_an_unheld_group_is_routing() {
    let world = World::build(2).await;
    let foreign = EventBuilder::new(Kind::Custom(445), "for a circle this device does not hold")
        .tags([Tag::custom("h", [hex::encode([7u8; 32])])])
        .finalize(&Keys::generate())
        .expect("sign");

    assert!(
        classify(world.peer(), &foreign, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::Routing,
        "an event for a group this device does not hold is a routing outcome"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_co_members_location_applies_and_a_second_look_is_a_duplicate() {
    let world = World::build(2).await;
    let sent = location(world.admin(), world.group()).await;

    assert!(
        classify(world.peer(), &sent, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::Applied,
        "a co-member's real location must apply"
    );
    // The duplicate is the SUBJECT here, not an accident: re-delivery is what a
    // relay does, and the classifier must call it a duplicate rather than
    // re-classifying the content.
    assert!(
        classify(world.peer(), &sent, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::Duplicate,
        "a re-delivery of the same content is a duplicate, never a re-classification"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_devices_own_publication_is_an_own_echo() {
    let world = World::build(2).await;
    let sent = location(world.admin(), world.group()).await;

    assert!(
        classify(world.admin(), &sent, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::OwnEcho,
        "a device's own publication echoed back is an own echo"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_ingested_during_a_publish_before_apply_transition_is_a_commit_gap() {
    // Rule 12's shape, at the smallest scale that produces it. NOT a message
    // from a higher epoch: the kind-445 outer layer is keyed by the sender's
    // epoch exporter, so a device an epoch behind cannot even peel one (see the
    // peel-failure case below). The engine's buffering outcome is the
    // publish-before-apply transition — a commit sent here and not yet
    // resolved — and a caller that read that as junk would drop a message the
    // group is about to apply.
    let world = World::build(2).await;
    let sent = location(world.peer(), world.group()).await;
    // The relay takes the commit and does not say so, so the change stays
    // pending: neither applied nor undone.
    world.relay.answers.send_replace(false);
    assert!(
        change_relays(world.admin(), world.group(), "wss://gap.example.com").await
            == EvolutionStatus::Unresolved,
        "premise: a commit was sent and no relay acknowledged it"
    );

    let got = classify(world.admin(), &sent, StoredRow::Unknown)
        .await
        .expect("classify");
    assert!(
        got == Verdict::CommitGap,
        "an event the engine may not apply yet is a named gap, never a drop"
    );

    // Left pending on purpose until here, and resolved now by the product's
    // own drive: the relay answers, the same bytes go again once their wait is
    // over, and the acknowledgement confirms the commit.
    world.relay.answers.send_replace(true);
    world.step_clocks(SILENT_RESEND_BASE * 2);
    world
        .admin()
        .manager()
        .expect("manager")
        .drive_foreground(world.admin().now_ms())
        .await
        .unwrap_or_else(|_| panic!("the drive runs"));
    assert!(
        no_pending_fanout(world.admin())
            .await
            .expect("the records are read"),
        "the window's commit was not driven to its confirm"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_group_whose_state_was_deleted_quarantines_and_answers_quarantined() {
    // The induction S13 uses, at unit scale: the store is CLOSED, the group's
    // OpenMLS rows are removed, and the session is reopened. Both halves are
    // asserted: the quarantine really is set, and the ingest says so
    // (`LocalState { Quarantined }`).
    let mut world = World::build(2).await;
    let sealed = location(world.admin(), world.group()).await;

    let db = world.peer().session_db_path();
    let key = StorageConfig::test_sqlcipher_key().expect("the test store key");
    drop(world.peer_mut().take_manager());
    assert!(
        wait_until_released(&db).await,
        "the store must really be closed: a live session holds its own \
         connection and its own hydrated state"
    );

    let group_keys = openmls_group_keys_for_test(&db, &key).expect("the store's group keys");
    let [only] = group_keys.as_slice() else {
        panic!("one circle must add exactly one group key, or the induction no longer aims");
    };
    let removed = delete_openmls_group_state_for_test(&db, &key, only).expect("the delete runs");
    assert!(removed > 0, "a delete that matched nothing induces nothing");

    world
        .peer_mut()
        .reopen_manager()
        .expect("the store reopens");

    assert!(
        world
            .peer()
            .manager()
            .expect("manager")
            .host()
            .read_groups(|groups| !groups.quarantined_group_ids().is_empty()),
        "the reopen must really have frozen a group, or the induction no longer \
         reaches the state S13 grades"
    );
    let got = classify(world.peer(), &sealed, StoredRow::Unknown)
        .await
        .expect("classify");
    assert!(
        got == Verdict::Quarantined,
        "a group frozen at hydration answers as quarantined, which is what tells \
         a scenario its input is retained rather than misrouted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_kind_445_for_a_held_group_fails_to_peel() {
    // P-L2. Everything about this envelope is well formed — kind 445, exactly
    // one `h` naming a circle this device really holds, a fresh ephemeral
    // author, and a base64 payload long enough to carry a nonce and a tag — so
    // the pre-authentication screens pass it and the rejection happens where it
    // should: at the exporter-keyed AEAD, which no forger can satisfy.
    //
    // A FIXED payload rather than a sampled one: the verdict must not depend on
    // a draw, and no 33-byte string decrypts under a key the forger never had.
    let world = World::build(2).await;
    let forged = EventBuilder::new(Kind::Custom(445), FORGED_445_PAYLOAD)
        .tags([world.routing_tag()])
        .finalize(&Keys::generate())
        .expect("sign");

    assert!(
        classify(world.peer(), &forged, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::PeelFailed,
        "a well-formed envelope this device cannot open is a peel failure, which \
         is what tells a scenario the ciphertext was foreign rather than the \
         envelope malformed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_envelope_that_is_not_base64_is_invalid() {
    // The engine proves non-base64 content invalid before any key is tried
    // (`Ignored { InvalidEncoding }`): a terminal verdict, unlike a payload
    // that decodes and then fails the AEAD.
    let world = World::build(2).await;
    let invalid = EventBuilder::new(Kind::Custom(445), "not base64!")
        .tags([world.routing_tag()])
        .finalize(&Keys::generate())
        .expect("sign");

    assert!(
        classify(world.peer(), &invalid, StoredRow::Unknown)
            .await
            .expect("classify")
            == Verdict::Invalid,
        "content no key could ever open is the engine's terminal verdict"
    );
}

/// The engine's outcome-to-verdict table, one constructed outcome per row.
fn assert_classified(cases: &[(IngestOutcome, Verdict)]) {
    for (outcome, expected) in cases {
        let got = classify_ingest(Some(&ingested(outcome.clone())), Probe::Unnamed);
        assert!(
            got == *expected,
            "an outcome classified as the wrong verdict"
        );
    }
}

#[test]
fn every_pre_convergence_exclusion_has_its_verdict() {
    use InputRejectionCategory as C;
    let ignored = |category| IngestOutcome::Ignored { category };
    assert_classified(&[
        (IngestOutcome::Processed, Verdict::Applied),
        (ignored(C::Duplicate), Verdict::Duplicate),
        (ignored(C::OwnEcho), Verdict::OwnEcho),
        (ignored(C::WrongRecipient), Verdict::Routing),
        (ignored(C::UnknownGroup), Verdict::Routing),
        (ignored(C::NotAddressedToThisDevice), Verdict::Routing),
        (ignored(C::InvalidEncoding), Verdict::Invalid),
        (ignored(C::InvalidSignature), Verdict::Invalid),
        (ignored(C::UnsupportedRequiredFeature), Verdict::Invalid),
        (ignored(C::AuthorizationFailed), Verdict::Invalid),
        (ignored(C::MissingWelcomeKeyPackage), Verdict::Invalid),
        (
            IngestOutcome::Rejected {
                category: ProposalRejectionCategory::InvalidSelfRemove,
            },
            Verdict::Invalid,
        ),
    ]);
}

#[test]
fn every_local_state_deferral_and_refusal_has_its_verdict() {
    let group = || GroupId::new(vec![0x5A; 32]);
    let local = |state| IngestOutcome::LocalState { state };
    assert_classified(&[
        (local(LocalIngestState::Removed), Verdict::SelfEvicted),
        (local(LocalIngestState::Quarantined), Verdict::Quarantined),
        (
            local(LocalIngestState::RejoinConfirmationRequired),
            Verdict::RejoinPending,
        ),
        (
            IngestOutcome::TransportDeferred {
                group_id: group(),
                lineage: DeferralLineage::Uncontested,
            },
            Verdict::PeelFailed,
        ),
        (
            IngestOutcome::TransportDeferred {
                group_id: group(),
                lineage: DeferralLineage::ContestedFork,
            },
            Verdict::PeelFailed,
        ),
        (
            IngestOutcome::ResourceRefused {
                group_id: group(),
                resource: InboundResourceLimit::TransportDeferredCapacity,
            },
            Verdict::PeelDeferredCapped,
        ),
    ]);
}

#[test]
fn every_convergence_exclusion_has_its_verdict() {
    let stale = |reason| IngestOutcome::Stale { reason };
    assert_classified(&[
        (
            stale(StaleReason::LosingBranch),
            Verdict::PastEpochOrBranchLoss { branch_loss: true },
        ),
        (
            stale(StaleReason::BeyondAppRetention),
            Verdict::PastEpochOrBranchLoss { branch_loss: false },
        ),
        (
            stale(StaleReason::PredatesLocalCopy),
            Verdict::PastEpochOrBranchLoss { branch_loss: false },
        ),
        (
            stale(StaleReason::InvalidAgainstCanonicalState),
            Verdict::Invalid,
        ),
    ]);
}

/// 44 base64 characters — 33 bytes, enough for a 12-byte nonce, a 16-byte tag
/// and a few bytes of ciphertext, so the peel reaches the AEAD instead of
/// stopping at a length check.
const FORGED_445_PAYLOAD: &str = "c29ha0ZvcmdlZDQ0NVBheWxvYWRUaGF0V2lsbE5ldmVy";

/// Waits, bounded, for a closed store to release its Rule-14 guard.
async fn wait_until_released(db: &std::path::Path) -> bool {
    poll_until(RELEASE_BOUND, RELEASE_POLL, || async {
        is_session_live(db)
            .map(|live| !live)
            .map_err(|_| RigError::Core(Step::ReadSessionLiveness))
    })
    .await
    .expect("the liveness read")
    .is_some()
}

/// The same bound the rig's own restart uses: the guard goes when the last task
/// holding a manager handle finishes, which is not instantaneous.
const RELEASE_BOUND: Duration = Duration::from_secs(30);

/// How often that is re-read.
const RELEASE_POLL: Duration = Duration::from_millis(20);

// ── P-M1: the branch-loss controls come from a genuine race ─────────────────

/// Both co-admins commit from one epoch; the loser's branch is discarded, and
/// only the stored row says so.
///
/// Produced by a REAL same-epoch commit race — never by planting a row, which
/// would assert the fixture rather than the engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_same_epoch_race_is_classified_as_a_branch_loss() {
    let world = World::build(2).await;
    promote_to_admin(&world).await;

    let (admin_commit, admin_row) =
        commit_relay_update(&world, world.admin(), "wss://admin.example.com").await;
    let (peer_commit, peer_row) =
        commit_relay_update(&world, world.peer(), "wss://peer.example.com").await;

    let mut verdicts = Vec::new();
    for (device, commit, row) in [
        (world.admin(), &peer_commit, peer_row),
        (world.peer(), &admin_commit, admin_row),
    ] {
        // Both siblings are held for the convergence pass that adjudicates
        // them; the branch is decided when it closes.
        let held = classify(device, commit, StoredRow::Unknown)
            .await
            .expect("classify");
        assert!(
            held == Verdict::CommitGap,
            "a race's sibling is held, not judged"
        );
        close_the_window(&world, device).await;
        // The row is NAMED by its author's own copy, not guessed: the engine
        // keys it on the peeled MLS content, which no holder of the signed
        // event can compute.
        let read = device
            .stored_reads(world.group(), &[row])
            .await
            .expect("the store reads");
        let state = read
            .ids
            .first()
            .and_then(|read| read.row.as_ref())
            .map(|row| row.state);
        assert!(state.is_some(), "the device holds the row its ingest wrote");
        verdicts.push(classify_settled_sibling(Probe::Read(state)));
    }

    assert!(
        verdicts
            .iter()
            .filter(|v| **v == Verdict::PastEpochOrBranchLoss { branch_loss: true })
            .count()
            == 1,
        "a same-epoch race costs exactly one branch, and the probe is what says which"
    );
    assert!(
        verdicts.iter().filter(|v| **v == Verdict::Applied).count() == 1,
        "and the other device applies the surviving branch"
    );
}

/// An `AlreadyAtEpoch` whose row the caller cannot name must never read as
/// "no branch was lost".
#[test]
fn an_unnamed_row_refuses_to_guess_the_branch_loss() {
    assert!(
        classify_ingest(Some(&stale_at_epoch()), Probe::Unnamed)
            == Verdict::Defect(Cause::BranchLossUndetermined),
        "an unnamed row leaves the branch-loss bit undetermined, never false"
    );
    assert!(
        classify_ingest(Some(&stale_at_epoch()), Probe::Unreadable)
            == Verdict::Defect(Cause::ProbeUnreadable),
        "and a row the store refused is reported as such"
    );
}

// ── An ingest that errs, and Rule 15 over the classifier's own output ───────

#[test]
fn an_ingest_that_erred_is_a_defect_and_never_a_verdict_about_the_event() {
    for probe in [
        Probe::Unnamed,
        Probe::Unreadable,
        Probe::Read(Some(MessageState::EpochInvalidated)),
    ] {
        assert!(
            classify_ingest(None, probe) == Verdict::Defect(Cause::EngineFailure),
            "an engine failure is a defect, whatever the stored row says: a \
             fork reported that did not happen would send a scenario looking \
             for a divergence nothing produced"
        );
    }
}

/// Acceptance 3b: a needle-shaped group id and absolute epochs are carried into
/// the classifier by the outcomes that hold them, and neither the verdict's
/// rendering nor the PANIC message a failed assertion on it produces carries
/// any of them.
///
/// The panic half is the point. An outcome's own `Debug` prints its group id
/// and its epochs, so any classifier that carried the outcome into its verdict
/// would put them into the next assertion failure, i.e. into a CI log. A
/// verdict with no payload cannot.
#[test]
fn a_verdict_leaks_no_identifier_of_the_outcome_it_classifies() {
    const NEEDLE: [u8; 32] = [0x5a; 32];
    const CURRENT: u64 = 987_654_321;
    const MESSAGE: u64 = 123_456_789;
    let group = || GroupId::new(NEEDLE.to_vec());
    for (outcome, name) in [
        (
            IngestOutcome::Buffered {
                group_id: group(),
                epoch: EpochId(CURRENT),
            },
            "CommitGap",
        ),
        (
            IngestOutcome::Stale {
                reason: StaleReason::AlreadyAtEpoch {
                    current: EpochId(CURRENT),
                    msg_epoch: EpochId(MESSAGE),
                },
            },
            "BranchLossUndetermined",
        ),
        (
            IngestOutcome::TransportDeferred {
                group_id: group(),
                lineage: DeferralLineage::ContestedFork,
            },
            "PeelFailed",
        ),
        (
            IngestOutcome::ResourceRefused {
                group_id: group(),
                resource: InboundResourceLimit::TransportDeferredCapacity,
            },
            "PeelDeferredCapped",
        ),
    ] {
        let verdict = classify_ingest(Some(&ingested(outcome)), Probe::Unnamed);
        assert_carries_nothing(
            verdict,
            name,
            &[
                hex::encode(NEEDLE),
                hex::encode(NEEDLE).to_uppercase(),
                format!("{NEEDLE:?}"),
                CURRENT.to_string(),
                MESSAGE.to_string(),
            ],
        );
    }
}

/// Asserts that neither `verdict`'s rendering nor a panic that renders it holds
/// any of `needles`, and that both really name the verdict.
fn assert_carries_nothing(verdict: Verdict, name: &str, needles: &[String]) {
    let rendered = format!("{verdict:?}");
    assert!(
        rendered.contains(name),
        "an empty rendering would pass every absence below trivially"
    );
    // The panic text a failed assertion on this verdict would emit. Deliberately
    // provoked and caught: this IS the leak surface acceptance 3b is about, and
    // the assertions below are what protect it.
    // log-scan-ok: the panic is the subject — it renders a value-free Verdict on
    // purpose, and the needle assertions below prove it carries nothing.
    let panicked = std::panic::catch_unwind(|| {
        assert_eq!(
            verdict,
            Verdict::PreAuth,
            "deliberate: capture the panic text"
        );
    })
    .expect_err("the assertion must fail so there is a panic to read");
    let panic_text = panicked
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(
        panic_text.contains(name),
        "the captured panic must really render the verdict"
    );

    for needle in needles {
        for text in [&rendered, &panic_text] {
            assert!(
                !text.contains(needle.as_str()),
                "the classifier's output carries a planted identifier or an \
                 absolute epoch (Security Rule 15)"
            );
        }
    }
}

// ── The send side ───────────────────────────────────────────────────────────

/// A REAL deferral: one stored row gating the circle stops the engine
/// encrypting, and the send's own answer says so, typed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gated_send_is_answered_as_deferred() {
    let world = World::build(2).await;
    change_confirmed(world.admin(), world.group(), "wss://gate.example.com").await;
    let commit = world
        .admin()
        .manager()
        .expect("manager")
        .stored_input_for_test(world.group(), OpenMlsContentKind::Commit, 0)
        .await
        .unwrap_or_else(|_| panic!("the admin holds the commit it just made"));
    // The peer as it is when it took the commit in and stopped there.
    let manager = world.peer().manager().expect("manager");
    manager
        .stage_stored_input_for_test(&commit, MessageState::Retryable, 0)
        .await
        .unwrap_or_else(|_| panic!("it is staged as a gating row"));

    let answer = manager
        .seal_location_driven(
            world.group(),
            &LocationMessage::new(51.5, -0.12),
            DriveMode::Full,
            world.peer().sends_epoch(),
        )
        .await
        .unwrap_or_else(|_| panic!("a hold is an answer, never an error"));
    assert!(
        matches!(answer.seal, LocationSeal::Deferred(SendHeld::StoredInput)),
        "a gated send is a named deferral, not an opaque failure"
    );
    assert!(
        classify_send(&CircleError::EngineHeld) == Verdict::SendDeferred,
        "and a session that refuses its lock holds the send the same way"
    );
}

#[test]
fn the_two_epoch_state_refusals_stay_apart() {
    // Opposite handling: one clears on its own, the other never does, so
    // folding them together would put a caller in a retry loop that cannot
    // succeed.
    assert!(
        classify_session_send(&NostrError::EpochNotStable) == Verdict::EpochNotStable,
        "a group state that will settle on its own invites a retry"
    );
    assert!(
        classify_session_send(&NostrError::EpochUnrecoverable) == Verdict::EpochUnrecoverable,
        "and one that never will must not, or the caller loops forever"
    );
    assert!(
        classify_send(&CircleError::NotFound("<redacted>".into()))
            == Verdict::Defect(Cause::OpaqueSendError),
        "a send failure the product expresses only as prose stops here; Haven \
         forbids classifying error text, which interpolates remote-authored \
         strings"
    );
}

// ── The enumeration ─────────────────────────────────────────────────────────

/// Which of the two things the module header says an arm is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coverage {
    /// A case above reaches it through the rig.
    Produced,
    /// The header says why the rig cannot reach it at this pin.
    DeclaredUnreachable,
}

/// An exhaustive match, which is the point: a variant added to [`Verdict`] does
/// not COMPILE here until somebody has decided which of the two it is, so the
/// header's account of this file cannot go stale in silence.
const fn coverage(verdict: Verdict) -> Coverage {
    match verdict {
        Verdict::PreAuth
        | Verdict::Applied
        | Verdict::CommitGap
        | Verdict::Duplicate
        | Verdict::PastEpochOrBranchLoss { .. }
        | Verdict::OwnEcho
        | Verdict::Routing
        | Verdict::PeelFailed
        | Verdict::SendDeferred
        | Verdict::EpochNotStable
        | Verdict::EpochUnrecoverable
        | Verdict::Invalid
        | Verdict::Quarantined
        | Verdict::Defect(_) => Coverage::Produced,
        Verdict::ForwardDistance
        | Verdict::SelfEvicted
        | Verdict::PeelDeferredCapped
        | Verdict::RejoinPending => Coverage::DeclaredUnreachable,
    }
}

#[test]
fn every_verdict_arm_is_produced_above_or_named_unreachable_in_the_header() {
    // The whole taxonomy, written out so the set this file leaves unproduced
    // and the set the header EXPLAINS are compared rather than assumed to
    // agree. The match above is what stops an arm being forgotten; this is
    // what stops one joining the unreachable side without its paragraph.
    const EVERY_ARM: [Verdict; 18] = [
        Verdict::PreAuth,
        Verdict::Applied,
        Verdict::CommitGap,
        Verdict::ForwardDistance,
        Verdict::Duplicate,
        Verdict::PastEpochOrBranchLoss { branch_loss: true },
        Verdict::OwnEcho,
        Verdict::SelfEvicted,
        Verdict::Quarantined,
        Verdict::PeelDeferredCapped,
        Verdict::Invalid,
        Verdict::RejoinPending,
        Verdict::Routing,
        Verdict::PeelFailed,
        Verdict::SendDeferred,
        Verdict::EpochNotStable,
        Verdict::EpochUnrecoverable,
        Verdict::Defect(Cause::EngineFailure),
    ];
    const NAMED_IN_THE_HEADER: [Verdict; 4] = [
        Verdict::ForwardDistance,
        Verdict::SelfEvicted,
        Verdict::PeelDeferredCapped,
        Verdict::RejoinPending,
    ];

    let unreachable: Vec<Verdict> = EVERY_ARM
        .into_iter()
        .filter(|verdict| coverage(*verdict) == Coverage::DeclaredUnreachable)
        .collect();
    assert!(
        unreachable == NAMED_IN_THE_HEADER,
        "the arms with no case in this file must be exactly the ones the module \
         header names and explains, in its own order"
    );
    // Anti-vacuity: a `coverage` that answered `DeclaredUnreachable` for
    // everything would satisfy nothing above, and one that answered `Produced`
    // for everything would empty the list rather than disagree with it.
    assert!(
        EVERY_ARM.len() - unreachable.len() >= 10,
        "most of the taxonomy is reached by a case here, and a run where it is \
         not means the enumeration stopped describing this file"
    );
}

// ── Helpers ─────────────────────────────────────────────────────────────────

/// The engine's own "you are past this epoch" outcome, restated.
fn stale_at_epoch() -> ScreenedIngest {
    ingested(IngestOutcome::Stale {
        reason: StaleReason::AlreadyAtEpoch {
            current: EpochId(0),
            msg_epoch: EpochId(0),
        },
    })
}

/// `outcome` as an ingest that emitted nothing else.
fn ingested(outcome: IngestOutcome) -> ScreenedIngest {
    ScreenedIngest::Ingested(Box::new(AccountIngestEffects {
        outcome,
        left_object_unpersisted: false,
        effects: AccountDeviceEffects::default(),
        deferred_ratchet_tree_welcome: None,
    }))
}

/// Has `device` change the circle's relays to `relay` through the app's own
/// entry, and answers how the change stands.
async fn change_relays(device: &SimDevice, group: &GroupId, relay: &str) -> EvolutionStatus {
    device
        .manager()
        .expect("manager")
        .update_circle_relays_driven(group, &[relay.to_string()])
        .await
        .unwrap_or_else(|_| panic!("the change is made"))
        .status
}

/// [`change_relays`], confirmed on a relay's `OK`.
async fn change_confirmed(device: &SimDevice, group: &GroupId, relay: &str) {
    assert!(
        change_relays(device, group, relay).await == EvolutionStatus::Confirmed,
        "Rule 13: a commit is merged only after a relay acknowledged it"
    );
}

/// Steps the clocks past the convergence window and has `device` make the
/// advance its ingest left owed.
async fn close_the_window(world: &World, device: &SimDevice) {
    world.step_clocks(PAST_THE_WINDOW);
    let manager = device.manager().expect("manager");
    manager
        .receive_state()
        .owe_advance(std::slice::from_ref(world.group()));
    manager
        .drive_foreground(device.now_ms())
        .await
        .unwrap_or_else(|_| panic!("the pass closes"));
}

/// Makes the second device an admin so both can commit from one epoch, through
/// the app's own hand-over, confirmed only on a relay's `OK` (Rule 13).
async fn promote_to_admin(world: &World) {
    let manager = world.admin().manager().expect("manager");
    let outcome = manager
        .admin_handoff_driven(world.group(), &world.peer().keys.public_key())
        .await
        .unwrap_or_else(|_| panic!("the admin bit is handed over"));
    assert!(
        outcome.status == EvolutionStatus::Confirmed,
        "a commit is confirmed only on an acknowledgement that reached us"
    );
    let commit = last_commit(world);
    world
        .peer()
        .manager()
        .expect("manager")
        .ingest_and_settle_for_test(&commit, || world.step_clocks(PAST_THE_WINDOW))
        .await
        .unwrap_or_else(|_| panic!("the peer applies the handoff"));
    assert!(
        world.peer().epoch(world.group()).expect("epoch")
            == world.admin().epoch(world.group()).expect("epoch"),
        "premise: both commit from one epoch"
    );
}

/// The last commit the relay was sent.
fn last_commit(world: &World) -> Event {
    world
        .relay
        .sent
        .lock()
        .expect("unpoisoned")
        .iter()
        .rfind(|event| DropClass::of(event) == Some(DropClass::Handshake))
        .expect("a commit was sent")
        .clone()
}

/// A relay-list commit `device` makes through the app's own entry, and the id
/// a device that opens it keeps it under.
async fn commit_relay_update(world: &World, device: &SimDevice, relay: &str) -> (Event, [u8; 32]) {
    change_confirmed(device, world.group(), relay).await;
    let row = device
        .manager()
        .expect("manager")
        .stored_input_for_test(world.group(), OpenMlsContentKind::Commit, 1)
        .await
        .unwrap_or_else(|_| panic!("its author stores the commit"))
        .received_id();
    (last_commit(world), row)
}
