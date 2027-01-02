//! MLS end-to-end SECURITY GATES over Haven's circle API.
//!
//! Haven's security black-box gates (security F2/F9): key separation (Rule 1),
//! fresh ephemeral authors on both the 445 and the 1059 welcome wrap (Rule 2),
//! 444-unsigned (Rule 3), group-id privacy (Rule 4), exporter retention
//! (Rule 5), error redaction (Rule 6). There is no public per-past-epoch
//! exporter query, so Rule 5 is asserted through the one observable it governs.
//!
//! Every circle here names one loopback relay of the test's own: a member's
//! send is the app's, and dials what the circle names.

mod helpers;

use haven_core::circle::{CircleConfig, MemberKeyPackage};
use haven_core::nostr::giftwrap::unwrap_welcome;
use haven_core::nostr::mls::redact_hex_sequences;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use haven_core::relay::catchup::ReceiveOnlyOutcome;
use haven_core::relay::runtime_transport::DriveMode;
use haven_core::relay::scripted_relay::ScriptedRelay;
use haven_core::relay::VerifiedEvent;
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Kind, Timestamp};

use helpers::drive::{epoch, gift_wraps, group_messages, has_fix, ngid, roster, sealed_by, settle};
use helpers::{
    assert_no_raw_mls_group_id_leak, create_key_package_event, invitable, joins,
    setup_two_party_group, CircleMember, TwoPartyGroup,
};

/// What `receiver` is handed when it takes `event` in and its convergence
/// window then ends.
///
/// Every event these gates feed here is a well-formed envelope, so the
/// receiver-side screen must let it through to the engine. Asserted rather than
/// folded into the answer: a silent pre-auth rejection would make each "must
/// not yield plaintext" gate below pass for the wrong reason.
async fn taken_in(
    receiver: &CircleMember,
    group: &GroupId,
    event: &Event,
) -> Vec<LocationMessageResult> {
    let event = VerifiedEvent::verify(event.clone()).expect("a validly signed event");
    let outcome = receiver
        .circle
        .ingest_polled(DriveMode::FinishOnly, &event)
        .await
        .expect("the ingest runs");
    assert_ne!(
        outcome.verdict,
        ReceiveOnlyOutcome::NoEvidence,
        "a well-formed 445 must reach the engine, not Haven's pre-auth screen"
    );
    let mut handed = outcome.replayed;
    handed.extend(settle(receiver, group).await);
    handed
}

/// Whether `results` carry any location at all.
fn any_location(results: &[LocationMessageResult]) -> bool {
    results
        .iter()
        .any(|result| matches!(result, LocationMessageResult::Location { .. }))
}

/// Moves the circle one epoch on by a relay-list commit of Alice's, which
/// `member` takes in; what that handed `member`. The circle stays on `relay`,
/// with `spare` beside it or not, so each commit is a change.
async fn advance(
    g: &TwoPartyGroup,
    member: &CircleMember,
    relay: &ScriptedRelay,
    spare: &ScriptedRelay,
) -> Vec<LocationMessageResult> {
    let mut relays = vec![relay.url().to_owned()];
    let (_, now) = g
        .alice
        .host()
        .read_groups(|groups| groups.group_routing(&g.group_id))
        .expect("the circle's routing");
    if now.len() == 1 {
        relays.push(spare.url().to_owned());
    }
    let commit = g
        .alice
        .circle
        .update_relays_for_test(&g.group_id, &relays)
        .await
        .expect("alice's relay-list commit");
    let before = epoch(member, &g.group_id);
    let handed = taken_in(member, &g.group_id, &commit).await;
    assert_eq!(
        epoch(member, &g.group_id),
        before + 1,
        "the member followed the commit"
    );
    handed
}

// ============================================================================
// G1 — harness validity
// ============================================================================

#[tokio::test]
async fn g1_test_harness_creates_valid_group() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let alice_members = roster(&g.alice, &g.group_id);
    assert_eq!(alice_members.len(), 2, "group has 2 members");
    assert!(alice_members.contains(&g.alice.pubkey_hex()));
    assert!(alice_members.contains(&g.bob.pubkey_hex()));

    assert!(
        ngid(&g.alice, &g.group_id) == ngid(&g.bob, &g.group_id),
        "both sides agree on the nostr_group_id"
    );
}

// ============================================================================
// G2 — encryption roundtrip
// ============================================================================

#[tokio::test]
async fn g2_location_encryption_roundtrip() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let event = sealed_by(&g.alice, &g.group_id, 37.7749).await;
    assert_eq!(event.kind, Kind::Custom(445), "outer event is kind 445");
    assert!(
        !event.content.contains("37.77"),
        "445 content must be ciphertext"
    );

    let handed = taken_in(&g.bob, &g.group_id, &event).await;
    assert!(has_fix(&handed, &g.alice, 37.7749), "bob decrypts");
}

#[tokio::test]
async fn g2_bidirectional_messaging_works() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let from_alice = sealed_by(&g.alice, &g.group_id, 1.0).await;
    let handed = taken_in(&g.bob, &g.group_id, &from_alice).await;
    assert!(has_fix(&handed, &g.alice, 1.0), "bob decrypts alice");
    let from_bob = sealed_by(&g.bob, &g.group_id, 3.0).await;
    let handed = taken_in(&g.alice, &g.group_id, &from_bob).await;
    assert!(has_fix(&handed, &g.bob, 3.0), "alice decrypts bob");
}

// ============================================================================
// G3 / RM7 — cross-group isolation (distinct ids + exporter secrets)
// ============================================================================

/// `event`'s ciphertext under the routing tag of the circle at `routing`,
/// signed by a key of its own as every kind-445 is.
fn rerouted(event: &Event, routing: &[u8; 32]) -> Event {
    let tags: Vec<_> = event
        .tags
        .iter()
        .map(|tag| {
            if tag.as_slice()[0] == "h" {
                nostr::prelude::Tag::parse(["h", &hex::encode(routing)]).expect("an h tag")
            } else {
                tag.clone()
            }
        })
        .collect();
    EventBuilder::new(event.kind, event.content.clone())
        .tags(tags)
        .custom_created_at(event.created_at)
        .finalize(&Keys::generate())
        .expect("a locally built event signs")
}

#[tokio::test]
async fn g3_cross_group_decryption_fails() {
    let relay = ScriptedRelay::start();
    let g1 = setup_two_party_group(&[relay.url()]).await;
    let g2 = setup_two_party_group(&[relay.url()]).await;

    let event = sealed_by(&g1.alice, &g1.group_id, 10.0).await;
    assert!(
        !any_location(&taken_in(&g2.bob, &g2.group_id, &event).await),
        "a message from group 1 must NOT decrypt for group 2 (cross-group isolation)"
    );
    // Its tag alone sends that one nowhere in Bob's session, so the same
    // ciphertext is handed to him as group 2's too: what refuses it is the key.
    let rerouted_here = rerouted(&event, &g2.nostr_group_id);
    assert!(
        !any_location(&taken_in(&g2.bob, &g2.group_id, &rerouted_here).await),
        "group 1's ciphertext must NOT open under group 2's keys"
    );
    // Control: a rerouted event is refused for its key and not for its wrapper.
    let own = sealed_by(&g2.alice, &g2.group_id, 11.0).await;
    let own = rerouted(&own, &g2.nostr_group_id);
    assert!(has_fix(
        &taken_in(&g2.bob, &g2.group_id, &own).await,
        &g2.alice,
        11.0
    ));
}

#[tokio::test]
async fn rm7_independent_groups_have_distinct_ids() {
    let relay = ScriptedRelay::start();
    let g1 = setup_two_party_group(&[relay.url()]).await;
    let g2 = setup_two_party_group(&[relay.url()]).await;
    assert!(
        g1.nostr_group_id != g2.nostr_group_id,
        "independent groups get distinct random nostr_group_ids"
    );
    assert!(
        g1.group_id.as_slice() != g2.group_id.as_slice(),
        "independent groups have distinct MLS group ids"
    );
}

// ============================================================================
// G4 — ephemeral-445 uniqueness + ≠ identity (Rule 2)
// ============================================================================

#[tokio::test]
async fn g4_unique_ephemeral_pubkeys_per_message() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let mut seen = std::collections::HashSet::new();
    for i in 0..8 {
        let event = sealed_by(&g.alice, &g.group_id, f64::from(i)).await;
        assert!(
            seen.insert(event.pubkey.to_hex()),
            "every kind-445 must carry a FRESH ephemeral pubkey (Rule 2)"
        );
    }
    assert_eq!(
        group_messages(&relay)
            .iter()
            .map(|event| event.pubkey.to_hex())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        8,
        "and the relay was sent each under its own"
    );
}

#[tokio::test]
async fn g4_ephemeral_pubkey_differs_from_sender_identity() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let event = sealed_by(&g.alice, &g.group_id, 5.0).await;
    assert!(
        event.pubkey != g.alice.keys.public_key(),
        "the 445 ephemeral pubkey MUST differ from the sender's Nostr identity key (Rule 2)"
    );
}

// ============================================================================
// Rule 4 — group-id privacy (h tag = nostr_group_id, never the MLS GroupId)
// ============================================================================

#[tokio::test]
async fn encrypted_event_has_h_tag_with_nostr_group_id_only() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let event = sealed_by(&g.alice, &g.group_id, 1.0).await;
    assert_no_raw_mls_group_id_leak(&event, g.group_id.as_slice(), &g.nostr_group_id);
}

// ============================================================================
// Rule 1 — key separation (MLS sig key ≠ Nostr identity key)
// ============================================================================

/// P3a (Rule 1, ON-WIRE half).
///
/// The complement of `p3a_leaf_signature_key_differs_from_nostr_identity_key`
/// below, which no leaf read can give: key separation as observed BY A RELAY.
/// It is also formalized ON-WIRE as the mandatory account-identity-proof leaf
/// component (0x8009): the engine REJECTS any leaf whose proof does not verify.
/// So (1) a genuine Haven `KeyPackage` — created with the identity key — is
/// ACCEPTED by the create (the two-party setup succeeds), so its identity-proof
/// is present + verifies; and (2) the Nostr identity key is NEVER used to sign a
/// kind-445 group message (an ephemeral key is), so the identity key and the MLS
/// message-signing key are distinct on every group message.
#[tokio::test]
async fn p3a_key_separation_identity_proof_enforced_and_identity_not_used_for_group_messages() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    assert_eq!(roster(&g.alice, &g.group_id).len(), 2);

    let event = sealed_by(&g.alice, &g.group_id, 9.0).await;
    assert!(
        event.pubkey != g.alice.keys.public_key(),
        "the Nostr identity key must never sign a kind-445 group message (key separation)"
    );
    event
        .verify()
        .expect("445 must be validly signed by its ephemeral key");
}

/// `member`'s view of the circle's leaves: each one's account identity and its
/// MLS signature key.
///
/// Despite the name, `Member::credential` carries the leaf's SIGNATURE key:
/// every engine write of `Group.members` projects it off a leaf node
/// (`marmot_members` → `OpenMLS` `Member::signature_key`). `Member::id` is the
/// `BasicCredential` identity — the 32-byte x-only Nostr account key. Read the
/// construction sites, not the doc comment on `Member`, which has the two
/// TRANSPOSED; a reader who trusts the doc writes this assertion backwards and
/// it still passes.
fn leaves(member: &CircleMember, group: &GroupId) -> Vec<(Vec<u8>, Vec<u8>)> {
    member
        .host()
        .read_groups(|groups| groups.stored_record(group))
        .expect("the member holds the circle")
        .members
        .into_iter()
        .map(|leaf| (leaf.id.as_slice().to_vec(), leaf.credential))
        .collect()
}

/// P3a-leaf (Rule 1, POSITIVE leaf-level gate).
///
/// The direct statement of key separation: a member's MLS leaf signature key
/// differs from that member's Nostr identity key. `p3a_…` above can only observe
/// an ABSENCE (the identity key did not sign one kind-445); this reads both keys
/// and compares them.
///
/// Catches the mutation that reuses the Nostr secret key as the MLS signer. The
/// account-identity-proof component does NOT catch it: the proof only binds the
/// account identity to the leaf key, it never requires them to differ, so it
/// verifies happily under that mutation.
#[tokio::test]
async fn p3a_leaf_signature_key_differs_from_nostr_identity_key() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;

    // Both views: Alice's tree is post-create, Bob's post-welcome-join, so a leaf
    // key that collapsed onto the identity key on only ONE path still fails.
    for (who, member) in [("alice", &g.alice), ("bob", &g.bob)] {
        let leaves = leaves(member, &g.group_id);
        assert_eq!(leaves.len(), 2, "{who} sees both leaves");
        for (identity, leaf_signature_key) in leaves {
            // Non-vacuity: an empty or truncated leaf key would satisfy the
            // inequality below while proving nothing. Both are 32 bytes —
            // Ed25519 (the ciphersuite's signature algorithm) and x-only
            // secp256k1 — so this is a real byte difference between equal-length
            // keys, never a length artifact.
            assert_eq!(identity.len(), 32, "{who}: identity key is 32 bytes");
            assert_eq!(
                leaf_signature_key.len(),
                32,
                "{who}: leaf signature key is 32 bytes"
            );
            assert!(
                leaf_signature_key != identity,
                "{who}: a leaf's MLS signature key MUST differ from that account's \
                 Nostr identity key (Rule 1)"
            );
        }
    }

    // Anchored on the harness's own keypairs, so the loop above cannot pass by
    // comparing two keys that both belong to somebody else.
    let leaves = leaves(&g.alice, &g.group_id);
    for member in [&g.alice, &g.bob] {
        let own = member.keys.public_key().to_bytes();
        let (_, leaf) = leaves
            .iter()
            .find(|(identity, _)| identity[..] == own)
            .expect("each harness identity holds a leaf");
        assert!(
            leaf[..] != own,
            "the MLS leaf signature key must never be the account's Nostr identity key"
        );
    }
}

// ============================================================================
// Rule 3 — 444 welcome rumor is UNSIGNED
// ============================================================================

#[tokio::test]
async fn rm1_welcome_rumor_is_unsigned_kind_444() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    // Peel the engine-produced 1059 gift wrap addressed to Bob; the inner welcome
    // rumor is returned as an `UnsignedEvent` (unsigned BY TYPE) and its kind is
    // validated as 444 by `unwrap_welcome` (Rule 3: only the 1059 seal is signed).
    let unwrapped = unwrap_welcome(&g.bob.keys, &g.bob_welcome_gift_wrap)
        .await
        .expect("peel the 1059 welcome gift wrap");
    assert_eq!(
        unwrapped.rumor.kind,
        Kind::Custom(444),
        "the welcome rumor must be kind 444"
    );
}

#[tokio::test]
async fn rm1b_welcome_gift_wrap_does_not_leak_raw_mls_group_id() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let raw_mls_hex = hex::encode(g.group_id.as_slice());
    assert!(
        !g.bob_welcome_gift_wrap.as_json().contains(&raw_mls_hex),
        "the raw MLS group id must NOT appear in the relay-visible 1059 gift wrap"
    );
}

// ============================================================================
// Rule 5 — exporter retention (DEFAULT_MAX_PAST_EPOCHS = 5)
// ============================================================================

/// P3b / RM8 (Rule 5).
///
/// The engine retains exactly `DEFAULT_MAX_PAST_EPOCHS = 5` past epochs' exporter
/// secrets (Haven does not override it). There is no PUBLIC per-past-epoch
/// exporter query, so the retention is asserted through the only observable it
/// governs: a kind-445 sealed at an OLD epoch still opens while the receiver is 5
/// epochs past it, and is UNDECRYPTABLE once it is 6 past.
#[tokio::test]
async fn p3b_old_epoch_ciphertext_is_undecryptable_after_retention_window() {
    let (relay, spare) = (ScriptedRelay::start(), ScriptedRelay::start());
    let g = setup_two_party_group(&[relay.url()]).await;
    let n = epoch(&g.alice, &g.group_id);

    // A message sealed at epoch N, decryptable at once (baseline).
    let within_event = sealed_by(&g.alice, &g.group_id, 12.0).await;
    assert!(
        has_fix(
            &taken_in(&g.bob, &g.group_id, &within_event).await,
            &g.alice,
            12.0
        ),
        "a same-epoch message decrypts (baseline)"
    );

    // Alice seals two more at N; both are held (Bob never sees them at N).
    let last_in_window = sealed_by(&g.alice, &g.group_id, 34.0).await;
    let held_event = sealed_by(&g.alice, &g.group_id, 56.0).await;

    for _ in 0..5 {
        let _ = advance(&g, &g.bob, &relay, &spare).await;
    }
    assert!(
        has_fix(
            &taken_in(&g.bob, &g.group_id, &last_in_window).await,
            &g.alice,
            34.0
        ),
        "5 epochs past it, an epoch-N ciphertext still decrypts: the refusal below \
         is the window's and not this event's age"
    );

    let _ = advance(&g, &g.bob, &relay, &spare).await;
    assert_eq!(
        epoch(&g.bob, &g.group_id),
        n + 6,
        "bob advanced beyond the 5-epoch retention window"
    );

    // The held epoch-N ciphertext must NOT yield plaintext to Bob at N+6: the N
    // exporter secret aged out of the 5-epoch window.
    assert!(
        !any_location(&taken_in(&g.bob, &g.group_id, &held_event).await),
        "a ciphertext from an epoch older than the 5-epoch retention window must not \
         yield plaintext after the window closes"
    );
}

// ============================================================================
// Joiner boundary — a member added at epoch N reads nothing sealed before it
// ============================================================================

/// The forward mirror of `circle_integration_test`'s
/// `removed_member_cannot_decrypt_post_removal_location`: that one proves an
/// evicted member loses the future, this one proves a fresh member never gets
/// the past. It backs the two user-facing promises that a joiner "can read what
/// is sent after they arrive, and nothing from before it", and that Haven "never
/// sends a new member any past locations".
///
/// The property falls out of MLS, so the test is written to fail for the RIGHT
/// reason: Carol is handed the actual pre-add kind-445 — the same bytes a relay
/// backfill or a catch-up sweep would hand her — while holding a live membership
/// in that exact group at the post-add epoch. Each assertion below names the
/// wrong-reason pass it rules out.
#[tokio::test]
async fn new_member_cannot_decrypt_location_sent_before_the_add() {
    let (relay, spare) = (ScriptedRelay::start(), ScriptedRelay::start());
    let g = setup_two_party_group(&[relay.url()]).await;
    let (l0, l1) = (12.5, 56.75);

    // L0, sealed while the group is Alice + Bob only.
    let l0_event = sealed_by(&g.alice, &g.group_id, l0).await;
    // Rules out "L0 was never decryptable by anybody": a member holding the
    // pre-add epoch's material recovers it exactly, so Carol's refusal below is
    // about her join epoch and not about a malformed or empty event.
    assert!(
        has_fix(
            &taken_in(&g.bob, &g.group_id, &l0_event).await,
            &g.alice,
            l0
        ),
        "a member at the pre-add epoch decrypts L0 (control: L0 is real location ciphertext)"
    );

    let carol = CircleMember::new();
    let epoch_before = epoch(&g.alice, &g.group_id);
    let (messages_before, wraps_before) = (group_messages(&relay).len(), gift_wraps(&relay).len());
    let _ = g
        .alice
        .circle
        .add_members_driven(
            &g.group_id,
            &[MemberKeyPackage {
                inbox_relays: vec![relay.url().to_owned()],
                ..invitable(&carol).await
            }],
        )
        .await
        .expect("alice adds carol");
    // The Haven-side half of the promise: an Add sends a commit and a welcome,
    // and nothing else. A location carries an `expiration` and a commit never
    // does, so one sent here would BE the re-send-on-join the copy says never
    // happens.
    let messages = group_messages(&relay).split_off(messages_before);
    let mut welcomes = gift_wraps(&relay).split_off(wraps_before);
    assert_eq!(messages.len(), 1, "adding one member sends one commit");
    assert!(
        messages[0].tags.expiration().is_none() && l0_event.tags.expiration().is_some(),
        "adding a member must publish a commit + welcome only, never a replayed location"
    );
    assert_eq!(welcomes.len(), 1, "adding one member emits one welcome");

    let epoch_after = epoch(&g.alice, &g.group_id);
    assert!(
        epoch_after > epoch_before,
        "an Add MUST advance the epoch: a joiner landing in L0's own epoch would hold \
         exactly the material L0 was sealed under"
    );

    joins(&carol, &welcomes.remove(0)).await;
    // The welcome is the one channel that could smuggle history in alongside the
    // keys — it must deliver the join and the epoch, never a past location.
    assert!(
        !any_location(&settle(&carol, &g.group_id).await)
            && carol
                .circle
                .snapshot_last_known_for_circle(
                    &g.nostr_group_id,
                    haven_core::util::unix_now_secs()
                )
                .expect("carol's store is read")
                .is_empty(),
        "the welcome must hand the joiner no past location"
    );
    assert_eq!(
        epoch(&carol, &g.group_id),
        epoch_after,
        "the joiner starts AT the post-add epoch, never inside an earlier one"
    );
    assert!(
        roster(&carol, &g.group_id).contains(&carol.pubkey_hex()),
        "carol holds a live membership in this exact group"
    );

    // Rules out "she was never handed the event": Carol ingests the very bytes
    // Alice published, through the receive path a relay backfill would use, as a
    // member in good standing, and `taken_in` asserts that Haven's local screen
    // let them through: the refusal below is the ENGINE's. The L1 control below
    // is what rules out a session that simply cannot ingest.
    assert!(
        !any_location(&taken_in(&carol, &g.group_id, &l0_event).await),
        "a member added at epoch N must NOT recover a location sealed before the add"
    );

    // Rules out the vacuous joiner who can decrypt nothing at all — the shape
    // that would make every assertion above pass on a broken session.
    let l1_event = sealed_by(&g.alice, &g.group_id, l1).await;
    assert!(
        has_fix(
            &taken_in(&carol, &g.group_id, &l1_event).await,
            &g.alice,
            l1
        ),
        "the joiner reads everything sent AFTER the add"
    );

    // Deferred release: an engine that had merely BUFFERED L0 rather than
    // refusing it would surface it on a later drain, once Carol's group moved.
    //
    // Moving her epoch is what makes this a test rather than a restatement of
    // the refusal above: a drain taken at the epoch the refusal happened in can
    // only re-observe an empty queue, and a buffered message is released when
    // the epoch it was waiting for arrives.
    let released = advance(&g, &carol, &relay, &spare).await;
    assert!(
        !any_location(&released),
        "no later convergence drain may release the pre-add location"
    );
}

// ============================================================================
// RM2 / RM6 — tampered / malformed ciphertext fails safely
// ============================================================================

#[tokio::test]
async fn rm2_tampered_ciphertext_does_not_yield_plaintext() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let event = sealed_by(&g.alice, &g.group_id, 1.0).await;

    // A well-formed but corrupt 445: same #h, garbage content, fresh ephemeral sig.
    let tampered = EventBuilder::new(Kind::Custom(445), "dGFtcGVyZWQtY2lwaGVydGV4dA==")
        .tags(event.tags.to_vec())
        .finalize(&Keys::generate())
        .unwrap();
    assert!(
        !any_location(&taken_in(&g.bob, &g.group_id, &tampered).await),
        "a tampered kind-445 must never yield plaintext"
    );
}

#[tokio::test]
async fn rm6_malformed_events_fail_gracefully() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let h = hex::encode(g.nostr_group_id);
    let big = "A".repeat(200_000);

    for content in ["", "!!!not-base64!!!", big.as_str()] {
        let ev = EventBuilder::new(Kind::Custom(445), content)
            .tags([nostr::prelude::Tag::parse(["h", &h]).unwrap()])
            .finalize(&Keys::generate())
            .unwrap();
        // Handed over twice, as two relays may: never plaintext, never a panic.
        for _ in 0..2 {
            assert!(!any_location(&taken_in(&g.bob, &g.group_id, &ev).await));
        }
    }
    // And none of it cost the circle its next genuine location.
    let event = sealed_by(&g.alice, &g.group_id, 1.0).await;
    assert!(has_fix(
        &taken_in(&g.bob, &g.group_id, &event).await,
        &g.alice,
        1.0
    ));
}

// ============================================================================
// Rule 6 — error redaction (no group-id hex in a boundary error Display)
// ============================================================================

#[test]
fn rm_error_redaction_strips_group_id_hex() {
    // Rule 6/8: the boundary redactor removes any long hex run (≥16 hex chars —
    // the class a raw MLS GroupId / exporter material falls into) from an error
    // string surfaced at the FFI / `CircleError` / `NostrError` boundary, over
    // MDK's EngineError/PeelerError text as much as any other.
    let raw = "ingest failed for group 0123456789abcdef0123456789abcdef while decrypting";
    let redacted = redact_hex_sequences(raw);
    assert!(
        !redacted.contains("0123456789abcdef0123456789abcdef"),
        "a group-id-length hex run must be redacted from a boundary error"
    );
    assert!(
        redacted.contains("ingest failed"),
        "non-hex prose is preserved"
    );
    // A short hex-ish token (< 16) is NOT a group id and is left intact.
    let short = redact_hex_sequences("epoch abc123 advanced");
    assert!(
        short.contains("abc123"),
        "short tokens are not over-redacted"
    );
}

/// Belt-and-suspenders privacy sweep over ALL relay-visible welcome bytes.
///
/// Every assertion here reads the wrap the ENGINE produced and Haven actually
/// publishes. The remaining property — a fresh ephemeral author per wrap —
/// takes more than one wrap to see, so it lives below.
#[tokio::test]
async fn rm_welcome_gift_wrap_privacy_sweep() {
    let relay = ScriptedRelay::start();
    let g = setup_two_party_group(&[relay.url()]).await;
    let wrap = &g.bob_welcome_gift_wrap;
    let json = wrap.as_json();

    let raw_mls_hex = hex::encode(g.group_id.as_slice());
    assert!(
        !json.contains(&raw_mls_hex),
        "no relay-visible welcome byte may carry the raw MLS group id"
    );
    assert!(
        !json.contains(&g.alice.pubkey_hex()),
        "the outer 1059 must not reveal the inviter's real pubkey — the seal exists to hide it"
    );
    assert!(
        !json.contains("\"kind\":444"),
        "the outer 1059 must not reveal that the rumor inside it is a Welcome"
    );

    // Backs the user-facing claim that invitations carry no expiry
    // (`privacyWhatOthersSeeDetailExpiry`). A NIP-40 tag here would not only
    // publish a retention claim in cleartext, it would single Haven's
    // invitations out of every other NIP-17 gift wrap on the relay, which carry
    // none.
    assert!(
        !wrap
            .tags
            .iter()
            .any(|t| t.as_slice().first().map(String::as_str) == Some("expiration")),
        "a welcome gift wrap must carry NO expiration tag"
    );
}

/// Rule 2's kind-1059 half: separate invitations must be UNLINKABLE.
///
/// NIP-59 requires a fresh ephemeral key per gift wrap. One wrap can only show
/// the inviter's identity key is absent (the sweep above); reuse is visible only
/// ACROSS wraps, and it hands any relay holding two of them the fact that one
/// inviter sent both. Sampled over both routes the engine emits a welcome on —
/// the batch of a single create, and a later add — because a key cached per
/// batch and a key cached per session are different bugs.
#[tokio::test]
async fn rm_each_welcome_gift_wrap_carries_a_fresh_ephemeral_author() {
    let relay = ScriptedRelay::start();
    let members: [CircleMember; 4] = std::array::from_fn(|_| CircleMember::new());
    let [alice, bob, carol, dave] = &members;

    let created = alice
        .circle
        .create_circle(
            &alice.keys,
            vec![invitable(bob).await, invitable(carol).await],
            &CircleConfig::new("Test Group").with_relays([relay.url().to_owned()]),
        )
        .await
        .expect("create group");
    let mut wraps: Vec<Event> = created
        .welcome_events
        .into_iter()
        .map(|welcome| welcome.event)
        .collect();
    assert_eq!(
        wraps.len(),
        2,
        "a create with two invitees must emit one welcome each"
    );

    // Dave's comes of a LATER commit, not of the create.
    let (_, later) = alice
        .circle
        .add_members_for_test(&created.circle.mls_group_id, &[invitable(dave).await])
        .await
        .expect("add the third invitee");
    assert_eq!(later.len(), 1, "adding one member must emit one welcome");
    wraps.extend(later);

    let mut authors = std::collections::HashSet::new();
    for wrap in &wraps {
        assert_eq!(
            wrap.kind,
            Kind::GiftWrap,
            "a welcome ships to the invitee in a kind-1059 gift wrap"
        );
        assert!(
            wrap.pubkey != alice.keys.public_key(),
            "a welcome gift wrap MUST NOT be authored by the inviter's identity key — \
             hiding it is the whole point of the seal (NIP-59)"
        );
        assert!(
            authors.insert(wrap.pubkey.to_hex()),
            "every welcome gift wrap MUST carry a FRESH ephemeral author (NIP-59): two \
             that share one let a relay link the invitations to a single inviter"
        );
    }
}

// ============================================================================
// KeyPackage kind (30443)
// ============================================================================

#[tokio::test]
async fn key_package_event_is_valid_kind_30443() {
    let member = CircleMember::new();
    let event = create_key_package_event(
        member.host(),
        &member.keys,
        &["wss://relay.test.com".to_string()],
    )
    .await;
    assert_eq!(event.kind.as_u16(), 30443, "KeyPackage event is kind 30443");
    assert!(
        event.pubkey == member.keys.public_key(),
        "signed by the identity key"
    );
    event.verify().expect("valid signature");
    assert!(event.created_at <= Timestamp::now());
}
