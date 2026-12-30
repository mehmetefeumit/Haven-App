//! Send-side bound on the NIP-40 `expiration` of Haven's own kind-445
//! application messages.
//!
//! # The hole this closes
//!
//! The engine derives the expiration from the group's
//! `marmot.group.message-retention.v1` component (`0x8005`) and hands the result
//! to the transport peeler as `GroupMessageMetadata::Application`'s
//! `retention_seconds`. Haven supplies that component at exactly one place —
//! where it creates a circle — so it is present in every circle THIS device
//! created and absent from a circle created by anything else: an older Haven
//! build, or another Marmot client. Upstream, absent (and zero) mean "transport
//! expiration disabled", and the peeler then stamps **no expiration tag at
//! all**.
//!
//! Two halves of `privacyWhatOthersSeeDetailExpiry` invert together in that
//! case, in opposite directions:
//!
//! 1. "Haven asks relays to drop location messages after about four minutes"
//!    becomes false — the location ciphertext may sit on a relay indefinitely.
//! 2. Because commits and proposals are the only 445s that are never stamped,
//!    the *absence* of an expiration is how a relay observer separates group
//!    control traffic from location traffic. An unstamped location update is
//!    therefore not merely long-lived, it is **misclassified**: it announces a
//!    membership change, on the wire, where any relay can see it, when nothing
//!    structural happened.
//!
//! # What this does
//!
//! [`RetentionBoundPeeler`] delegates every peeler operation to the real Nostr
//! peeler, and bounds an APPLICATION message's retention on the way through
//! ([`bounded_retention_secs`]). It is the peeler the session is constructed
//! with, and the engine holds exactly one — so every send path reaches the wire
//! through this wrapper's [`wrap_group_message_with_metadata`], inside which
//! the real peeler mints the ephemeral key, builds the tag set and signs the
//! kind-445. There is no second handle an application 445 could leave by.
//!
//! Commits and proposals pass through untouched: they carry
//! `GroupMessageMetadata::CommitOrProposal`, which stamps nothing, and group
//! history must outlive any TTL or a NIP-40-honouring relay would strand late
//! joiners.
//!
//! A peeler handles group messages only. Welcomes are sealed and opened by the
//! session's inbox sealer, which this type neither wraps nor holds.
//!
//! # Why here, and not an `UpdateAppComponents` repair of the joined group
//!
//! Writing `0x8005` into a group that lacks it is admin-gated upstream
//! (`require_admin` on the `UpdateAppComponents` path) and a joiner is not an
//! admin, so the repair cannot fire at the moment the gap appears. Worse, it
//! would stage an epoch-advancing commit inside the join path, whose failure
//! mode — a commit staged but never published — pins the group in
//! `PendingPublish` and buffers every inbound message forever, i.e. silently
//! loses the circle. Bounding at the wrap boundary needs no group state, no
//! admin rights, no commit and no publish, and it holds unconditionally for the
//! traffic this device authors, which is the traffic Haven makes promises
//! about. The residue it cannot reach is another member's own unstamped 445s in
//! such a circle; that is recorded in `SECURITY.md` and in the privacy manifest
//! rather than papered over.
//!
//! [`wrap_group_message_with_metadata`]: TransportPeeler::wrap_group_message_with_metadata

use cgka_traits::error::PeelerError;
use cgka_traits::group_context::GroupContextSnapshot;
use cgka_traits::ingest::PeeledMessage;
use cgka_traits::peeler::{GroupMessageMetadata, PreparedGroupMessage, TransportPeeler};
use cgka_traits::transport::{EncryptedPayload, TransportMessage};
use transport_nostr_peeler::NostrMlsPeeler;

use crate::location::ttl::LOCATION_MESSAGE_RETENTION_SECS;

/// The retention Haven requests for one of its own application messages, given
/// the group's declared policy.
///
/// A group that declares nothing, or declares zero (upstream: "expiration
/// disabled"), and a group whose policy is LONGER than Haven's own window both
/// collapse to [`LOCATION_MESSAGE_RETENTION_SECS`]: "about four minutes" is a
/// claim about this device's location data, and a thirty-day group policy
/// falsifies it exactly as an absent one does. A SHORTER group policy is
/// honoured as declared — shorter is strictly more data-minimizing, and the
/// window is the group's to narrow. Haven deliberately does NOT floor it: see
/// `SECURITY.md` "The no-gap invariant" for why a floor would ask relays to
/// hold location ciphertext longer than the circle asked, without restoring
/// what a too-short window costs.
///
/// `Some(0)` is upstream's "expiration disabled" encoding, documented as
/// equivalent to `None` on `GroupMessageMetadata::Application`. At the pinned
/// MDK rev it cannot reach here: `message_retention_seconds_of_group` collapses
/// a zero component to `None` before the engine builds that metadata. The zero
/// arm is therefore a guard against a pin bump that stops collapsing it, not a
/// state today's engine produces — kept because the type's contract admits the
/// value and the resulting unstamped 445 would be silent.
#[must_use]
pub fn bounded_retention_secs(declared: Option<u64>) -> u64 {
    declared
        .filter(|secs| *secs > 0)
        .map_or(LOCATION_MESSAGE_RETENTION_SECS, |secs| {
            secs.min(LOCATION_MESSAGE_RETENTION_SECS)
        })
}

/// The bounded metadata to hand the real peeler.
///
/// Exhaustive on purpose: an upstream variant added here must be a decision,
/// not a silent passthrough that could carry an application payload.
fn bounded(metadata: &GroupMessageMetadata) -> GroupMessageMetadata {
    match *metadata {
        GroupMessageMetadata::Application {
            inner_created_at,
            retention_seconds,
        } => GroupMessageMetadata::application(
            inner_created_at,
            Some(bounded_retention_secs(retention_seconds)),
        ),
        GroupMessageMetadata::CommitOrProposal => GroupMessageMetadata::CommitOrProposal,
    }
}

/// The [`TransportPeeler`] Haven installs on its session.
///
/// The real Nostr peeler with `bounded_retention_secs` applied to every
/// outbound application message. See the module docs for what breaks without
/// it (tracker T-RETENTION-DEVIATION).
///
/// The engine calls its peeler synchronously while it holds group state, so
/// this holds no state and no lock of its own and does no I/O: the declared
/// retention arrives in each wrap's metadata.
pub struct RetentionBoundPeeler {
    inner: NostrMlsPeeler,
}

impl Default for RetentionBoundPeeler {
    /// Over the Nostr peeler as it builds itself: the operating system's
    /// entropy for each message's one-time key and nonce, and the spec's
    /// exporter label. The only constructor, so the session's peeler cannot be
    /// built over a replayable entropy source or another label (Security
    /// Rules 2 and 11).
    fn default() -> Self {
        Self {
            inner: NostrMlsPeeler::default(),
        }
    }
}

// A provided method an MDK bump adds must be a decision here, not a default
// that goes round the bound.
#[deny(clippy::missing_trait_methods)]
impl TransportPeeler for RetentionBoundPeeler {
    /// Delegated explicitly, not left to the trait default: the default hands
    /// on the raw payload, and the Nostr peeler peels only what its own
    /// preparation decoded.
    fn prepare_group_message<'a>(
        &self,
        msg: &'a TransportMessage,
    ) -> Result<PreparedGroupMessage<'a>, PeelerError> {
        self.inner.prepare_group_message(msg)
    }

    fn peel_group_message(
        &self,
        msg: &PreparedGroupMessage<'_>,
        ctx: &GroupContextSnapshot,
    ) -> Result<PeeledMessage, PeelerError> {
        self.inner.peel_group_message(msg, ctx)
    }

    /// Metadata-less wrap: commits and proposals only (the engine routes every
    /// application message through [`Self::wrap_group_message_with_metadata`]).
    /// Nothing to bound — this path stamps no expiration by construction.
    fn wrap_group_message(
        &self,
        payload: &EncryptedPayload,
        ctx: &GroupContextSnapshot,
    ) -> Result<TransportMessage, PeelerError> {
        self.inner.wrap_group_message(payload, ctx)
    }

    fn wrap_group_message_with_metadata(
        &self,
        payload: &EncryptedPayload,
        ctx: &GroupContextSnapshot,
        metadata: &GroupMessageMetadata,
    ) -> Result<TransportMessage, PeelerError> {
        self.inner
            .wrap_group_message_with_metadata(payload, ctx, &bounded(metadata))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;
    use std::sync::Arc;

    use base64::Engine as _;
    use cgka_traits::ingest::PeeledContent;
    use cgka_traits::transport::Timestamp;
    use cgka_traits::types::EpochId;
    use cgka_traits::{OsEntropy, WallClock};
    use proptest::prelude::*;
    use transport_nostr_peeler::{NostrTransportEvent, DEFAULT_EXPORTER_LABEL};

    /// What the peeler's clock reads: the `created_at` of a commit or proposal.
    const WRAP_TIME: u64 = 1_700_000_321;
    /// An application message's own `created_at`, apart from the wrap time.
    const SENT_AT: u64 = 1_700_000_000;
    const ROUTE: [u8; 32] = [0x99; 32];
    const EPOCH_KEY: u8 = 0x7a;

    struct FixedClock;

    impl WallClock for FixedClock {
        fn now(&self) -> Timestamp {
            Timestamp(WRAP_TIME)
        }

        fn now_ms(&self) -> u64 {
            WRAP_TIME * 1_000
        }
    }

    /// MDK's own peeler, as a session without Haven's bound would hold it,
    /// on a clock the tests can read.
    fn mdk_peeler() -> NostrMlsPeeler {
        NostrMlsPeeler::new(Arc::new(OsEntropy), Arc::new(FixedClock))
    }

    fn haven_peeler() -> RetentionBoundPeeler {
        RetentionBoundPeeler {
            inner: mdk_peeler(),
        }
    }

    fn context(key: u8) -> GroupContextSnapshot {
        context_under(DEFAULT_EXPORTER_LABEL, key)
    }

    fn context_under(label: &str, key: u8) -> GroupContextSnapshot {
        GroupContextSnapshot::new(
            EpochId(9),
            HashMap::from([(label.to_owned(), vec![key; 32])]),
            Some(ROUTE.to_vec()),
        )
    }

    fn payload() -> EncryptedPayload {
        EncryptedPayload {
            ciphertext: b"inner mls bytes".to_vec(),
            aad: Vec::new(),
        }
    }

    fn event_of(wrapped: &TransportMessage) -> NostrTransportEvent {
        NostrTransportEvent::from_transport_message(wrapped)
            .expect("a wrapped group message carries its Nostr event")
    }

    /// Every tag as (name, value); a tag of any other shape fails the test.
    fn tags_of(event: &NostrTransportEvent) -> Vec<(&str, &str)> {
        event
            .tags
            .iter()
            .map(|tag| match tag.as_slice() {
                [name, value] => (name.as_str(), value.as_str()),
                _ => panic!("a kind-445 tag is exactly a name and a value"),
            })
            .collect()
    }

    fn expiration_of(event: &NostrTransportEvent) -> u64 {
        event
            .tag_value("expiration")
            .expect("an application message carries an expiration")
            .parse()
            .expect("an expiration is a Unix timestamp")
    }

    fn peel(
        peeler: &dyn TransportPeeler,
        wrapped: &TransportMessage,
        ctx: &GroupContextSnapshot,
    ) -> Result<Vec<u8>, PeelerError> {
        let prepared = peeler.prepare_group_message(wrapped)?;
        let PeeledContent::MlsMessage { bytes } =
            peeler.peel_group_message(&prepared, ctx)?.content
        else {
            panic!("a kind-445 peels to an MLS message");
        };
        Ok(bytes)
    }

    #[test]
    fn an_application_message_carries_h_then_expiration_and_nothing_else() {
        let wrapped = haven_peeler()
            .wrap_group_message_with_metadata(
                &payload(),
                &context(EPOCH_KEY),
                &GroupMessageMetadata::application(SENT_AT, None),
            )
            .expect("wrap");
        let event = event_of(&wrapped);

        assert_eq!(event.kind, 445);
        assert_eq!(event.created_at, SENT_AT);
        let expiration = (SENT_AT + LOCATION_MESSAGE_RETENTION_SECS).to_string();
        assert!(
            tags_of(&event)
                == [
                    ("h", hex::encode(ROUTE).as_str()),
                    ("expiration", &expiration)
                ],
            "an application 445 carries exactly its routing tag, then its expiration"
        );
        assert!(
            event.to_verified_nostr_event().is_ok(),
            "the id and the one-time key's signature cover the tags Haven bounded"
        );
    }

    #[test]
    fn a_commit_or_proposal_carries_h_only() {
        let peeler = haven_peeler();
        let ctx = context(EPOCH_KEY);
        let wraps = [
            peeler.wrap_group_message(&payload(), &ctx),
            peeler.wrap_group_message_with_metadata(
                &payload(),
                &ctx,
                &GroupMessageMetadata::CommitOrProposal,
            ),
        ];
        for wrapped in wraps {
            let event = event_of(&wrapped.expect("wrap"));
            assert_eq!(event.kind, 445);
            assert_eq!(event.created_at, WRAP_TIME);
            assert!(
                tags_of(&event) == [("h", hex::encode(ROUTE).as_str())],
                "group history carries its routing tag and no expiration"
            );
            assert!(event.to_verified_nostr_event().is_ok());
        }
    }

    #[test]
    fn each_declared_policy_stamps_its_window_on_the_wire() {
        let peeler = haven_peeler();
        for (declared, window) in [
            (None, 228),
            (Some(0), 228),
            (Some(1), 1),
            (Some(227), 227),
            (Some(228), 228),
            (Some(229), 228),
            (Some(u64::MAX), 228),
        ] {
            let wrapped = peeler
                .wrap_group_message_with_metadata(
                    &payload(),
                    &context(EPOCH_KEY),
                    &GroupMessageMetadata::application(SENT_AT, declared),
                )
                .expect("wrap");
            let event = event_of(&wrapped);
            assert_eq!(
                expiration_of(&event) - event.created_at,
                window,
                "declared {declared:?}"
            );
        }
    }

    #[test]
    fn what_haven_wraps_peels_on_mdks_own_peeler() {
        let haven = haven_peeler();
        let ctx = context(EPOCH_KEY);
        let wraps = [
            haven.wrap_group_message(&payload(), &ctx),
            haven.wrap_group_message_with_metadata(
                &payload(),
                &ctx,
                &GroupMessageMetadata::application(SENT_AT, None),
            ),
        ];
        for wrapped in wraps {
            let peeled = peel(&mdk_peeler(), &wrapped.expect("wrap"), &ctx);
            assert!(peeled.is_ok_and(|bytes| bytes == payload().ciphertext));
        }
    }

    #[test]
    fn what_mdks_own_peeler_wraps_peels_through_havens() {
        // A peer that follows the group's declaration to the letter: no
        // expiration where none is declared, a day where a day is.
        let mdk = mdk_peeler();
        let ctx = context(EPOCH_KEY);
        let wraps = [
            mdk.wrap_group_message(&payload(), &ctx),
            mdk.wrap_group_message_with_metadata(
                &payload(),
                &ctx,
                &GroupMessageMetadata::application(SENT_AT, None),
            ),
            mdk.wrap_group_message_with_metadata(
                &payload(),
                &ctx,
                &GroupMessageMetadata::application(SENT_AT, Some(86_400)),
            ),
        ];
        for wrapped in wraps {
            let peeled = peel(&haven_peeler(), &wrapped.expect("wrap"), &ctx);
            assert!(peeled.is_ok_and(|bytes| bytes == payload().ciphertext));
        }
    }

    #[test]
    fn another_epochs_key_fails_as_the_peelers_own_decrypt_failure() {
        // The engine defers, rather than drops, on exactly this variant.
        let haven = haven_peeler();
        let wrapped = haven
            .wrap_group_message(&payload(), &context(EPOCH_KEY))
            .expect("wrap");
        assert!(matches!(
            peel(&haven, &wrapped, &context(EPOCH_KEY ^ 0xff)),
            Err(PeelerError::DecryptFailed)
        ));
    }

    #[test]
    fn a_refusal_at_preparation_is_the_peelers_own() {
        // The engine drops an event on `Malformed` or `InvalidSignature` and
        // keeps one on `DecryptFailed`; a refusal flattened here would change
        // which.
        let wrapped = mdk_peeler()
            .wrap_group_message(&payload(), &context(EPOCH_KEY))
            .expect("wrap");
        let event = event_of(&wrapped);

        // Too short to hold a nonce and a tag, under an id that matches.
        let truncated = NostrTransportEvent::new_unsigned(
            event.pubkey.clone(),
            event.kind,
            event.tags.clone(),
            "AAAA".to_owned(),
            &FixedClock,
        )
        .to_transport_message()
        .expect("the event's id and routing tag hold");

        // Content changed after the id was fixed.
        let mut altered = wrapped;
        let mut altered_event = event;
        altered_event.content.push_str("AAAA");
        altered.payload = serde_json::to_vec(&altered_event).expect("an event serializes");

        let refusal = |peeler: &dyn TransportPeeler, msg: &TransportMessage| {
            peeler
                .prepare_group_message(msg)
                .err()
                .map(|err| std::mem::discriminant(&err))
        };
        for (msg, expected) in [
            (&truncated, PeelerError::Malformed(String::new())),
            (&altered, PeelerError::InvalidSignature),
        ] {
            let expected = Some(std::mem::discriminant(&expected));
            assert_eq!(refusal(&mdk_peeler(), msg), expected);
            assert_eq!(refusal(&haven_peeler(), msg), expected);
        }
    }

    /// The one-time key and the nonce of one application wrap.
    fn key_and_nonce_of_a_wrap(peeler: &RetentionBoundPeeler) -> (String, Vec<u8>) {
        let wrapped = peeler
            .wrap_group_message_with_metadata(
                &payload(),
                &context(EPOCH_KEY),
                &GroupMessageMetadata::application(SENT_AT, None),
            )
            .expect("wrap");
        let event = event_of(&wrapped);
        let sealed = base64::engine::general_purpose::STANDARD
            .decode(&event.content)
            .expect("kind-445 content is base64");
        (event.pubkey, sealed[..12].to_vec())
    }

    #[test]
    fn the_installed_peeler_draws_a_key_and_a_nonce_for_every_wrap() {
        // Security Rules 2 and 11: both are the real peeler's, drawn per call;
        // nothing here may hold a wrapped event and hand it out again.
        let installed = RetentionBoundPeeler::default();
        let (first_key, first_nonce) = key_and_nonce_of_a_wrap(&installed);
        let (second_key, second_nonce) = key_and_nonce_of_a_wrap(&installed);
        assert!(first_key != second_key, "one signing key per group message");
        assert!(first_nonce != second_nonce, "one nonce per sealing");
    }

    #[test]
    fn two_installed_peelers_start_from_different_keys_and_nonces() {
        // Each stands for a process start: a source that begins the same
        // stream at every start would seal again under a nonce already used
        // with the epoch's key.
        let (first_key, first_nonce) = key_and_nonce_of_a_wrap(&RetentionBoundPeeler::default());
        let (second_key, second_nonce) = key_and_nonce_of_a_wrap(&RetentionBoundPeeler::default());
        assert!(first_key != second_key, "no signing key outlives a restart");
        assert!(
            first_nonce != second_nonce,
            "no nonce is drawn again after one"
        );
    }

    #[test]
    fn the_installed_peeler_seals_under_the_spec_exporter_label_only() {
        // Spelled out, not read from MDK's constant: the label is the wire
        // promise, and a bump that moved the default must fail here.
        let installed = RetentionBoundPeeler::default();
        let metadata = GroupMessageMetadata::application(SENT_AT, None);
        let spec = context_under("marmot/group-event", EPOCH_KEY);
        let wrapped = installed
            .wrap_group_message_with_metadata(&payload(), &spec, &metadata)
            .expect("wrap");
        assert!(peel(&installed, &wrapped, &spec).is_ok_and(|bytes| bytes == payload().ciphertext));

        let other = context_under("nostr", EPOCH_KEY);
        assert!(matches!(
            installed.wrap_group_message_with_metadata(&payload(), &other, &metadata),
            Err(PeelerError::MissingContext { .. })
        ));
        assert!(matches!(
            peel(&installed, &wrapped, &other),
            Err(PeelerError::MissingContext { .. })
        ));
    }

    #[test]
    fn an_undeclared_policy_takes_havens_own_window() {
        // The joined-circle case: the engine reports `None` for a group whose
        // creator never declared 0x8005, which upstream means "stamp nothing".
        assert_eq!(
            bounded_retention_secs(None),
            LOCATION_MESSAGE_RETENTION_SECS
        );
    }

    #[test]
    fn an_explicitly_disabled_policy_takes_havens_own_window() {
        // Zero is upstream's "expiration disabled" encoding. At the pinned rev
        // the engine collapses a zero component to `None` before this boundary,
        // so this pins the arm for a pin bump that stops collapsing it — not a
        // value today's engine hands down.
        assert_eq!(
            bounded_retention_secs(Some(0)),
            LOCATION_MESSAGE_RETENTION_SECS
        );
    }

    #[test]
    fn a_longer_policy_is_capped_to_havens_own_window() {
        // A group asking relays to hold location ciphertext for a day would
        // falsify "about four minutes" just as an absent component does.
        assert_eq!(
            bounded_retention_secs(Some(86_400)),
            LOCATION_MESSAGE_RETENTION_SECS
        );
        assert_eq!(
            bounded_retention_secs(Some(LOCATION_MESSAGE_RETENTION_SECS + 1)),
            LOCATION_MESSAGE_RETENTION_SECS
        );
    }

    #[test]
    fn a_shorter_policy_is_honoured_as_declared() {
        // Shorter is strictly more data-minimizing; never widen a group's own
        // narrower window.
        assert_eq!(bounded_retention_secs(Some(60)), 60);
        assert_eq!(
            bounded_retention_secs(Some(LOCATION_MESSAGE_RETENTION_SECS - 1)),
            LOCATION_MESSAGE_RETENTION_SECS - 1
        );
        assert_eq!(
            bounded_retention_secs(Some(LOCATION_MESSAGE_RETENTION_SECS)),
            LOCATION_MESSAGE_RETENTION_SECS
        );
    }

    #[test]
    fn control_messages_are_never_given_a_retention() {
        // Group history must outlive any TTL: a NIP-40-honouring relay that
        // dropped a commit would strand every late joiner. The bound must not
        // manufacture an expiration for one.
        let bounded = bounded(&GroupMessageMetadata::CommitOrProposal);
        assert_eq!(bounded, GroupMessageMetadata::CommitOrProposal);
        assert_eq!(
            bounded.expiration_timestamp(),
            None,
            "a commit or proposal must resolve to no expiration timestamp"
        );
    }

    #[test]
    fn an_unstamped_application_message_becomes_stamped() {
        // The whole finding, at the value level: what the engine hands down for
        // a circle created without 0x8005, and what leaves instead.
        let unstamped = GroupMessageMetadata::application(1_000, None);
        assert_eq!(
            unstamped.expiration_timestamp(),
            None,
            "the engine's own metadata for such a circle stamps nothing"
        );
        assert_eq!(
            bounded(&unstamped).expiration_timestamp(),
            Some(1_000 + LOCATION_MESSAGE_RETENTION_SECS)
        );
    }

    proptest! {
        /// The recorded deviation (T-RETENTION-DEVIATION) has an exact
        /// boundary: where a group declares a window no longer than Haven's —
        /// every Haven-created circle declares exactly Haven's — the wrapper
        /// hands MDK's own metadata through unchanged, so the 445 carries
        /// MDK's `expiration_timestamp()`. It differs only where the group
        /// declares nothing, zero, or longer.
        #[test]
        fn retention_wrapper_is_identity_in_haven_circles(
            inner_created_at in any::<u64>(),
            declared in prop_oneof![
                Just(None),
                Just(Some(0)),
                Just(Some(LOCATION_MESSAGE_RETENTION_SECS)),
                (1..=LOCATION_MESSAGE_RETENTION_SECS).prop_map(Some),
                (LOCATION_MESSAGE_RETENTION_SECS + 1..).prop_map(Some),
            ],
        ) {
            let engine = GroupMessageMetadata::application(inner_created_at, declared);
            let wrapped = bounded(&engine);
            let within_havens_window =
                declared.is_some_and(|secs| (1..=LOCATION_MESSAGE_RETENTION_SECS).contains(&secs));
            prop_assert_eq!(wrapped == engine, within_havens_window);
            prop_assert_eq!(wrapped.outer_created_at(), engine.outer_created_at());
            if within_havens_window {
                prop_assert_eq!(wrapped.expiration_timestamp(), engine.expiration_timestamp());
            }
        }
    }

    proptest! {
        /// Whatever metadata the engine hands down, the 445 that leaves
        /// carries `h`, an application message `expiration` after it, and no
        /// other tag. `inner_created_at` stops where the sum stops being a
        /// `u64`; no clock reads that far.
        #[test]
        fn nothing_but_h_and_expiration_can_appear(
            metadata in prop_oneof![
                Just(GroupMessageMetadata::CommitOrProposal),
                (
                    0..=u64::MAX - LOCATION_MESSAGE_RETENTION_SECS,
                    proptest::option::of(any::<u64>()),
                )
                    .prop_map(|(at, declared)| GroupMessageMetadata::application(at, declared)),
            ],
        ) {
            let wrapped = haven_peeler()
                .wrap_group_message_with_metadata(&payload(), &context(EPOCH_KEY), &metadata)
                .expect("wrap");
            let event = event_of(&wrapped);
            let tags = tags_of(&event);
            let names: Vec<&str> = tags.iter().map(|(name, _)| *name).collect();
            match metadata {
                GroupMessageMetadata::CommitOrProposal => prop_assert_eq!(names, ["h"]),
                GroupMessageMetadata::Application { inner_created_at, .. } => {
                    prop_assert_eq!(names, ["h", "expiration"]);
                    prop_assert_eq!(event.created_at, inner_created_at);
                    let window = expiration_of(&event) - inner_created_at;
                    prop_assert!((1..=LOCATION_MESSAGE_RETENTION_SECS).contains(&window));
                }
            }
        }
    }

    #[test]
    fn the_inner_created_at_binding_survives_the_bound() {
        // The outer `created_at` is bound to the inner app event's, and the
        // expiration is measured from it; rewriting the retention must not
        // disturb either (upstream #630 cross-client ordering).
        let bounded = bounded(&GroupMessageMetadata::application(12_345, Some(86_400)));
        assert_eq!(bounded.outer_created_at(), Some(12_345));
        assert_eq!(
            bounded.expiration_timestamp(),
            Some(12_345 + LOCATION_MESSAGE_RETENTION_SECS)
        );
    }
}
