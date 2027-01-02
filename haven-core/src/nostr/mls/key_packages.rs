//! The account's `KeyPackage` on MDK's runtime: the publisher the runtime
//! signs and sends its kind-30443 events through, the slot they go into, and
//! the one-time rewrite of the lifecycle record an earlier build kept.
//!
//! MDK owns the lifecycle: when a package is minted, replaced, retried and
//! deleted. Haven signs, sends one relay at a time under the maintenance
//! pass's permit, and provisions the slot.

use std::sync::Arc;

use async_trait::async_trait;
use cgka_traits::app_components::PRIVATE_USE_APP_COMPONENT_ID_START;
use cgka_traits::group::ProtocolProfile;
use cgka_traits::maintenance::{
    KeyPackageLifecycleState, RetainedKeyPackagePrivateMaterial, SignedPublicationArtifact,
};
use cgka_traits::storage::{MaintenanceStorage, StorageResult};
use cgka_traits::types::MessageId;
use cgka_traits::{
    SystemWallClock, Timestamp, TransportEndpoint, TransportFanoutAttemptState, WallClock,
};
use marmot_session::{
    KeyPackageEventDeletion, KeyPackagePublication, KeyPackagePublishError,
    KeyPackagePublishReceipt, KeyPackagePublisher,
};
use nostr::prelude::{
    Event, EventBuilder, EventId, FinalizeEvent, Keys, Kind, PublicKey, SecretKey, Tag,
};
use rand::rngs::OsRng;
use rand::RngCore;
use storage_sqlite::SqliteAccountStorage;
use transport_nostr_adapter::{
    key_package_event_deletion_event, NostrKeyPackagePublication, KIND_MARMOT_KEY_PACKAGE,
};
use transport_nostr_peeler::NostrTransportEvent;
use zeroize::Zeroizing;

use crate::relay::runtime_transport::{OneRelay, PublishGate};
use crate::relay::SendAck;

/// A slot id's normative width: 64 lowercase hex characters, 32 bytes
/// (`transports/nostr.md`).
const SLOT_ID_BYTES: usize = 32;

const NOT_PERMITTED: &str = "no maintenance pass may publish now";
const UNREADABLE: &str = "the KeyPackage cannot be read";
const NOT_OURS: &str = "the KeyPackage is not this account's";
const UNBUILDABLE: &str = "the KeyPackage event cannot be built";
const UNSIGNABLE: &str = "the event cannot be signed";
const ARTIFACT_UNREADABLE: &str = "the stored KeyPackage event cannot be read";
const ARTIFACT_NOT_RECORDED: &str = "the stored KeyPackage event is not the one recorded";
const ARTIFACT_STALE: &str = "the stored KeyPackage event no longer matches its publication";

/// Signs this account's kind-30443 events and the kind-5 requests that name
/// one of them, and nothing else. The custody of
/// [`super::signer::HavenIdentityProofSigner`]: the secret bytes only, a
/// keypair rebuilt for each signature and dropped with it.
struct KeyPackageSigner {
    public_key: PublicKey,
    secret: Zeroizing<[u8; 32]>,
}

impl KeyPackageSigner {
    fn new(keys: &Keys) -> Self {
        Self {
            public_key: keys.public_key(),
            secret: Zeroizing::new(keys.secret_key().to_secret_bytes()),
        }
    }

    /// `template` signed, if it is this account's and of a kind this signer
    /// signs.
    fn sign(&self, template: &NostrTransportEvent) -> Option<Event> {
        let kind = u16::try_from(template.kind).ok()?;
        let signs = u64::from(kind) == KIND_MARMOT_KEY_PACKAGE
            || (Kind::from(kind) == Kind::EventDeletion && names_one_key_package(template));
        if !signs || template.pubkey != self.public_key.to_hex() {
            return None;
        }
        let tags = template
            .tags
            .iter()
            .map(|tag| Tag::parse(tag.clone()))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let keys = Keys::new(SecretKey::from_slice(self.secret.as_ref()).ok()?);
        EventBuilder::new(Kind::from(kind), template.content.clone())
            .tags(tags)
            .custom_created_at(nostr::prelude::Timestamp::from(template.created_at))
            .finalize(&keys)
            .ok()
    }
}

/// Whether a deletion request names exactly one event, of kind 30443: the
/// shape MDK's by-id request has.
fn names_one_key_package(template: &NostrTransportEvent) -> bool {
    matches!(template.tags.as_slice(), [e, k] if e.len() == 2 && e[0] == "e" && k[..] == ["k", "30443"])
}

/// The runtime's `KeyPackage` publisher.
pub struct HavenKeyPackagePublisher {
    signer: KeyPackageSigner,
    gate: Arc<PublishGate>,
    relay: Arc<OneRelay>,
}

impl HavenKeyPackagePublisher {
    pub(super) fn new(keys: &Keys, gate: Arc<PublishGate>, relay: Arc<OneRelay>) -> Self {
        Self {
            signer: KeyPackageSigner::new(keys),
            gate,
            relay,
        }
    }

    /// MDK's kind-30443 template for `publication`, every capability value
    /// read off the package's own decoded metadata: a receiver refuses a
    /// package whose tags differ from what it decodes to. No `client` tag, so
    /// the identity-signed event does not name the app.
    fn template(
        &self,
        publication: &KeyPackagePublication,
    ) -> Result<NostrKeyPackagePublication, KeyPackagePublishError> {
        let meta = marmot_session::key_package_metadata(&publication.key_package)
            .map_err(|_| KeyPackagePublishError::unexposed(UNREADABLE))?;
        // MDK's builder refuses empty id-lists, never a package of another
        // profile (tracker T-KP-PROFILE-AT-PUBLISH).
        if meta.protocol_profile != ProtocolProfile::Current {
            return Err(KeyPackagePublishError::unexposed(UNREADABLE));
        }
        let ours = self.signer.public_key.to_hex();
        if meta.credential_identity_hex != ours
            || publication.account_id.as_slice() != self.signer.public_key.to_bytes()
        {
            return Err(KeyPackagePublishError::unexposed(NOT_OURS));
        }
        let ids = |ids: &mut dyn Iterator<Item = u16>| -> Vec<String> {
            ids.map(|id| format!("0x{id:04x}")).collect()
        };
        Ok(NostrKeyPackagePublication {
            client_name: None,
            account_id: publication.account_id.clone(),
            key_package: publication.key_package.clone(),
            key_package_slot_id: publication.slot_id.clone(),
            key_package_ref: meta.key_package_ref_hex,
            mls_ciphersuite: format!("0x{:04x}", meta.ciphersuite),
            mls_extensions: ids(&mut meta.mls_extensions.iter().copied()),
            mls_proposals: ids(&mut meta.mls_proposals.iter().copied()),
            app_components: ids(&mut meta
                .app_components
                .iter()
                .copied()
                .filter(|id| *id >= PRIVATE_USE_APP_COMPONENT_ID_START)),
            publish_endpoints: publication.endpoints.clone(),
        })
    }
}

#[async_trait]
impl KeyPackagePublisher for HavenKeyPackagePublisher {
    // `legacy_slot_id` is the trait's: a store with no lifecycle row has no
    // slot until the own-relay read provisions one ([`provision_slot`]).

    async fn prepare_key_package(
        &self,
        publication: KeyPackagePublication,
    ) -> Result<SignedPublicationArtifact, KeyPackagePublishError> {
        let template = self
            .template(&publication)?
            .to_event_at(publication.created_at.0)
            .map_err(|_| KeyPackagePublishError::unexposed(UNBUILDABLE))?;
        let signed = self
            .signer
            .sign(&template)
            .ok_or_else(|| KeyPackagePublishError::unexposed(UNSIGNABLE))?;
        let stored = NostrTransportEvent::from_nostr_event(&signed)
            .map_err(|_| KeyPackagePublishError::unexposed(UNBUILDABLE))?;
        Ok(SignedPublicationArtifact {
            id: MessageId::new(signed.id.to_bytes().to_vec()),
            created_at: publication.created_at,
            bytes: serde_json::to_vec(&stored)
                .map_err(|_| KeyPackagePublishError::unexposed(UNBUILDABLE))?,
        })
    }

    async fn publish_prepared_key_package(
        &self,
        publication: &KeyPackagePublication,
        artifact: &SignedPublicationArtifact,
    ) -> Result<KeyPackagePublishReceipt, KeyPackagePublishError> {
        if !self.gate.key_packages_may_publish() {
            return Err(KeyPackagePublishError::unexposed(NOT_PERMITTED));
        }
        let template = self.template(publication)?;
        let stored: NostrTransportEvent = serde_json::from_slice(&artifact.bytes)
            .map_err(|_| KeyPackagePublishError::unexposed(ARTIFACT_UNREADABLE))?;
        if stored.id != hex::encode(artifact.id.as_slice())
            || stored.created_at != artifact.created_at.0
        {
            return Err(KeyPackagePublishError::unexposed(ARTIFACT_NOT_RECORDED));
        }
        // Signed by an earlier build under rules this one no longer accepts:
        // never sent, and MDK replaces it with one signed now.
        if !template.matches_prepared_event(&stored).unwrap_or(false) {
            return Err(KeyPackagePublishError::unusable_artifact(ARTIFACT_STALE));
        }
        let event = stored
            .to_verified_nostr_event()
            .map_err(|_| KeyPackagePublishError::unusable_artifact(ARTIFACT_STALE))?;
        self.relay
            .publish_in_pass(&publication.endpoints, &event)
            .await
    }

    /// The receipt whatever the relays answered, as MDK's own host returns
    /// it: MDK replaces the package only when one accepted. A slot that a
    /// deletion whose `OK` was lost left empty is filled by MDK's refill
    /// (`refill_emptied_slot`, tracker `T-KP-DELETION`).
    async fn delete_key_package_event(
        &self,
        deletion: &KeyPackageEventDeletion,
    ) -> Result<KeyPackagePublishReceipt, KeyPackagePublishError> {
        if !self.gate.key_packages_may_publish() {
            return Err(KeyPackagePublishError::unexposed(NOT_PERMITTED));
        }
        if deletion.account_id.as_slice() != self.signer.public_key.to_bytes() {
            return Err(KeyPackagePublishError::unexposed(NOT_OURS));
        }
        let request = key_package_event_deletion_event(
            &deletion.account_id,
            &hex::encode(deletion.event_id.as_slice()),
            deletion.created_at.0,
        );
        let event = self
            .signer
            .sign(&request)
            .ok_or_else(|| KeyPackagePublishError::unexposed(UNSIGNABLE))?;
        self.relay
            .publish_in_pass(&deletion.endpoints, &event)
            .await
    }
}

/// A fresh slot id: 32 `OsRng` bytes, never derived from a key, a
/// `KeyPackageRef` or a device label (`transports/nostr.md`).
#[must_use]
pub fn mint_slot_id() -> String {
    let mut bytes = [0u8; SLOT_ID_BYTES];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Whether `slot` has the slot id's normative shape: an event whose `d` is
/// any other width is malformed to a conformant reader.
#[must_use]
pub fn is_conformant_slot_id(slot: &str) -> bool {
    slot.len() == SLOT_ID_BYTES * 2 && slot.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Gives a store with no slot the slot `slot`, as MDK's own host provisions
/// one; returns whether it did. A slot already kept stays: every replacement
/// reuses it. Written through the runtime's own store, so only with a hold.
///
/// # Errors
///
/// When the record cannot be read or written, or `slot` is not conformant.
pub(super) fn provision_slot(store: &SqliteAccountStorage, slot: &str) -> StorageResult<bool> {
    if !is_conformant_slot_id(slot) {
        return Err(cgka_traits::storage::StorageError::Backend(
            "a slot id of the wrong shape".to_owned(),
        ));
    }
    let suite = cgka_traits::DEFAULT_CIPHERSUITE_ID;
    let record = match store.key_package_lifecycle(suite)? {
        None => KeyPackageLifecycleState::slot_only(slot.to_owned()),
        Some(mut record) if record.stable_slot_id.is_empty() => {
            slot.clone_into(&mut record.stable_slot_id);
            record
        }
        Some(_) => return Ok(false),
    };
    store.put_key_package_lifecycle(suite, &record)?;
    Ok(true)
}

/// The one-time rewrite of the lifecycle record an earlier build kept, so
/// each package it retained is deleted on the schedule it was retained under.
///
/// That build wrote no `awaiting_confirmed_replacement`, which MDK reads as
/// set on an unconsumed package and then bounds by `not_after` alone: every
/// retained package's replacement was acknowledged when it was retained, so
/// it is cleared and the 24 h grace counts from `replaced_at`. A package a
/// Welcome consumed is marked consumed and deleted at the first pass: one
/// marked by `replaced_at` 0, and one the consumption marker names. So is one
/// replaced later than the clock reads now, whose grace no instant can start.
///
/// A slot that is not conformant is given up, and nothing published into it
/// retracted: the next own-relay read provisions one ([`provision_slot`]),
/// and MDK retains the current package through its grace when the replacement
/// published there is acknowledged.
///
/// # Errors
///
/// When a record cannot be read or written; nothing after it is rewritten.
pub(super) fn upgrade_lifecycle_record(store: &SqliteAccountStorage) -> StorageResult<()> {
    // Read before the runtime exists: a shipped runtime reads this clock.
    let now = SystemWallClock.now();
    for (suite, mut record) in store.list_key_package_lifecycles()? {
        let named = record.last_consumed_key_package_ref.clone();
        let mut moved = false;
        for kept in &mut record.retained_private_material {
            kept.awaiting_confirmed_replacement = false;
            let named_here = named.as_deref() == Some(kept.key_package_ref.as_slice());
            moved |= named_here;
            if named_here || kept.replaced_at == Timestamp(0) || kept.replaced_at > now {
                end_grace(kept);
            }
        }
        if moved {
            record.last_consumed_key_package_ref = None;
            record.last_consumed_at = None;
        }
        if !is_conformant_slot_id(&record.stable_slot_id) {
            record.stable_slot_id.clear();
        }
        store.put_key_package_lifecycle(suite, &record)?;
    }
    Ok(())
}

/// Marks `kept` as a consumed package whose grace is over.
const fn end_grace(kept: &mut RetainedKeyPackagePrivateMaterial) {
    kept.consumed = true;
    kept.replaced_at = Timestamp(0);
}

/// Ends each grace in `record` that started later than `now`, so MDK's next
/// sweep deletes that package: no clock measures a grace from an instant
/// still to come (tracker `T-KP-CLOCK-BACK`). Returns whether any did.
pub(super) fn end_graces_started_after(
    record: &mut KeyPackageLifecycleState,
    now: Timestamp,
) -> bool {
    let mut ended = false;
    for kept in &mut record.retained_private_material {
        // Before a replacement is acknowledged, `replaced_at` starts nothing.
        let started = kept.consumed || !kept.awaiting_confirmed_replacement;
        if started && kept.replaced_at > now {
            end_grace(kept);
            // A clock in 1970's first day reads earlier than 0 + 24 h.
            kept.not_after = Timestamp(0);
            ended = true;
        }
    }
    ended
}

/// What the account's own relays were found serving in its slot, for
/// [`super::host::Drive::note_own_slot_read`].
#[derive(Clone, Default)]
pub struct SlotRead {
    /// The slot to give a store that has none: one found on the relays, else
    /// a fresh one. `None` unless a relay answered the read.
    pub provision: Option<String>,
    /// Relays that took the current publication and serve nothing in the
    /// slot now.
    pub empty: Vec<TransportEndpoint>,
    /// Relays that serve an older publication of this account's.
    pub stale: Vec<TransportEndpoint>,
    /// This account's publications in the slot this device did not make.
    pub foreign: Vec<marmot_session::ForeignSlotPublication>,
}

impl std::fmt::Debug for SlotRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlotRead")
            .field("provision", &self.provision.is_some())
            .field("empty", &crate::log_alias::bucket(self.empty.len()))
            .field("stale", &crate::log_alias::bucket(self.stale.len()))
            .field("foreign", &crate::log_alias::bucket(self.foreign.len()))
            .finish()
    }
}

/// MDK's `failure_code` for a relay the receipt named as failed.
const TRANSPORT_REJECTED: &str = "transport_rejected";
/// And for one it named neither as failed nor as accepted.
const PUBLISH_FAILED: &str = "publish_failed";

/// The account's `KeyPackage` as its own relays are judged against.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct KeyPackageState {
    /// The slot every publication goes into; `None` until provisioned.
    pub slot: Option<String>,
    /// The current publication and its `created_at`.
    pub current: Option<(EventId, u64)>,
    /// The relays that acknowledged the current publication.
    pub accepted: Vec<TransportEndpoint>,
    /// The relays that were due the publication and have not acknowledged it,
    /// each with what became of its last offer; of the package waiting to be
    /// first, while no relay has taken any. MDK's record, so it holds what
    /// any pass met, before a restart too (tracker `T-KP-ANSWERS`).
    pub unacknowledged: Vec<(TransportEndpoint, SendAck)>,
    /// Every publication of this device whose private material it still
    /// holds: the current one, a signed replacement, each retained one.
    pub held: Vec<EventId>,
}

impl KeyPackageState {
    pub(super) fn of(record: Option<&KeyPackageLifecycleState>) -> Self {
        let Some(record) = record else {
            return Self::default();
        };
        let event = |id: &MessageId| EventId::from_slice(id.as_slice()).ok();
        let judged = match &record.pending_replacement {
            Some(first) if record.authored_event_id.is_none() => &first.targets,
            _ => &record.publication_targets,
        };
        Self {
            slot: Some(record.stable_slot_id.clone()).filter(|slot| !slot.is_empty()),
            current: record
                .authored_event_id
                .as_ref()
                .and_then(event)
                .zip(record.authored_event_created_at.map(|at| at.0)),
            accepted: record
                .publication_targets
                .iter()
                .filter(|target| target.state == TransportFanoutAttemptState::Accepted)
                .map(|target| target.endpoint.clone())
                .collect(),
            unacknowledged: judged
                .iter()
                .filter_map(|target| {
                    let sent = match target.failure_code.as_deref()? {
                        TRANSPORT_REJECTED => SendAck::Refused { clock: None },
                        PUBLISH_FAILED => SendAck::Unanswered,
                        _ => return None,
                    };
                    Some((target.endpoint.clone(), sent))
                })
                .collect(),
            held: record
                .held_publications()
                .filter_map(|(id, _)| event(id))
                .collect(),
        }
    }
}

impl std::fmt::Debug for KeyPackageState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPackageState")
            .field("slot", &self.slot.is_some())
            .field("current", &self.current.is_some())
            .field("accepted", &crate::log_alias::bucket(self.accepted.len()))
            .field(
                "unacknowledged",
                &crate::log_alias::bucket(self.unacknowledged.len()),
            )
            .field("held", &crate::log_alias::bucket(self.held.len()))
            .finish()
    }
}

/// Test support for the packages whose tests mint a `KeyPackage` through the
/// runtime: a slot for a store that has none, and the pass's permit.
#[cfg(test)]
pub fn ready_to_publish(
    drive: &super::host::Drive<'_>,
) -> crate::relay::runtime_transport::PassPermit {
    let host = drive.host();
    provision_slot(host.store(), &mint_slot_id()).expect("a slot");
    host.gate().open_for_pass().expect("a full hold")
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use cgka_engine::account_identity_proof::account_identity_proof_extension;
    use cgka_traits::app_components::{encode_components_list, APP_COMPONENTS_COMPONENT_ID};
    use cgka_traits::engine::KeyPackage;
    use cgka_traits::types::MemberId;
    use openmls::prelude::tls_codec::Serialize as _;
    use openmls::prelude::{
        AppDataDictionary, AppDataDictionaryExtension, BasicCredential, Capabilities, Ciphersuite,
        CredentialType, CredentialWithKey, Extension, ExtensionType, Extensions,
        KeyPackage as MlsKeyPackage, MlsMessageOut, ProposalType,
    };
    use openmls_basic_credential::SignatureKeyPair;
    use openmls_rust_crypto::OpenMlsRustCrypto;

    use super::super::host::tests::{client, Party};
    use super::super::signer::HavenIdentityProofSigner;
    use super::super::storage::StorageConfig;
    use super::*;
    use crate::relay::fanout::DriveMode;
    use crate::relay::runtime_transport::runtime_transport;
    use crate::relay::scripted_relay::{ScriptedRelay, Verdict};

    fn endpoints(relays: &[&ScriptedRelay]) -> Vec<TransportEndpoint> {
        relays
            .iter()
            .map(|relay| TransportEndpoint(relay.url().to_owned()))
            .collect()
    }

    /// `party`'s `KeyPackage` published to `relay` in a pass, and the event
    /// the relay took.
    async fn published(party: &Party, relay: &ScriptedRelay) -> Event {
        let own = endpoints(&[relay]);
        party.host.routing().set_own(own.clone(), own);
        let mut drive = party.host.drive().await.expect("a hold");
        let _pass = ready_to_publish(&drive);
        drive
            .publish_fresh_key_package()
            .await
            .unwrap_or_else(|_| panic!("the KeyPackage is published"));
        drop(drive);
        relay
            .published()
            .last()
            .cloned()
            .expect("the relay took it")
    }

    /// The runtime's record of `party`'s `KeyPackage`.
    async fn record(party: &Party) -> KeyPackageLifecycleState {
        party
            .host
            .reading()
            .await
            .expect("a runtime")
            .key_package_maintenance_status()
            .ok()
            .flatten()
            .expect("a record")
    }

    fn ids(values: &[String]) -> Vec<u16> {
        values
            .iter()
            .map(|value| {
                assert_eq!(value.len(), 6, "{value} is 0x and four hex digits");
                assert_eq!(value, &value.to_ascii_lowercase());
                u16::from_str_radix(value.strip_prefix("0x").expect("0x"), 16).expect("hex")
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_published_key_package_carries_exactly_the_tags_the_transport_binding_fixes() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let event = published(&party, &relay).await;

        assert_eq!(event.kind.as_u16(), 30443);
        assert_eq!(event.pubkey, party.keys.public_key());
        event.verify().expect("signed by the identity key");
        let tags: Vec<Vec<String>> = event.tags.iter().map(|tag| tag.clone().to_vec()).collect();
        let names: Vec<&str> = tags.iter().map(|tag| tag[0].as_str()).collect();
        assert_eq!(
            names,
            [
                "d",
                "mls_protocol_version",
                "i",
                "mls_ciphersuite",
                "mls_extensions",
                "mls_proposals",
                "app_components"
            ],
            "each exactly once, and no client, encoding or relays tag"
        );

        let state = party.host.key_package_state().await.expect("a state");
        let slot = state.slot.expect("the slot");
        assert!(is_conformant_slot_id(&slot));
        assert_eq!(tags[0], ["d".to_owned(), slot]);
        assert_eq!(tags[1], ["mls_protocol_version", "1.0"]);

        let package = KeyPackage::new(
            base64::engine::general_purpose::STANDARD
                .decode(&event.content)
                .expect("base64 content"),
        )
        .with_protocol_profile(ProtocolProfile::Current);
        let meta = marmot_session::key_package_metadata(&package).expect("the package decodes");
        assert_eq!(meta.credential_identity_hex, party.hex());
        assert_eq!(tags[2], ["i".to_owned(), meta.key_package_ref_hex.clone()]);
        assert_eq!(tags[3].len(), 2);
        assert_eq!(ids(&tags[3][1..]), [meta.ciphersuite]);

        let extensions = ids(&tags[4][1..]);
        assert_eq!(extensions, meta.mls_extensions, "read off the package");
        for never in [0x0003, 0x000a, 0xf2f1] {
            assert!(!extensions.contains(&never), "{never:#06x} is never listed");
        }
        assert_eq!(
            ids(&tags[5][1..]),
            meta.mls_proposals,
            "read off the package"
        );
        let components = ids(&tags[6][1..]);
        assert!(components.iter().all(|id| *id >= 0x8000));
        assert!(components.contains(&0x8009) && components.contains(&0x800c));
        let private: Vec<u16> = meta
            .app_components
            .iter()
            .copied()
            .filter(|id| *id >= 0x8000)
            .collect();
        assert_eq!(components, private, "read off the package");
        assert_eq!(state.current.map(|(id, _)| id), Some(event.id));
        assert_eq!(state.accepted, endpoints(&[&relay]));
    }

    /// Signing is not sending: outside a pass the event is signed and kept,
    /// no relay is written, and the pass that follows sends those bytes.
    #[tokio::test(flavor = "multi_thread")]
    async fn outside_a_pass_nothing_is_written_and_the_pass_sends_the_bytes_signed_before_it() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let own = endpoints(&[&relay]);
        party.host.routing().set_own(own.clone(), own);

        let mut drive = party.host.drive().await.expect("a hold");
        assert!(provision_slot(drive.host().store(), &mint_slot_id()).expect("a slot"));
        assert!(drive.publish_fresh_key_package().await.is_err());
        drop(drive);
        assert_eq!((relay.offers(), relay.connections()), (0, 0));
        let signed = record(&party)
            .await
            .pending_replacement
            .and_then(|pending| pending.signed_event)
            .expect("the signed event is kept");

        let mut drive = party.host.drive().await.expect("a hold");
        let pass = drive.host().gate().open_for_pass().expect("a full hold");
        assert!(matches!(
            drive.publish_prepared_key_package().await,
            Ok(Some(_))
        ));
        drop((pass, drive));
        let sent = relay.published();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id.to_bytes().as_slice(), signed.id.as_slice());
    }

    /// A publisher over its own transport, as the open builds it, and its
    /// gate.
    fn publisher(keys: &Keys) -> (HavenKeyPackagePublisher, Arc<PublishGate>) {
        let transport = runtime_transport(
            client(),
            StorageConfig::in_memory_storage().expect("a store"),
            Arc::new(crate::nostr::mls::InMemoryCommitNotes::default()),
            Arc::new(SystemWallClock),
            Arc::new(marmot_session::SystemMonotonicClock::default()),
            Arc::default(),
        );
        let gate = Arc::clone(&transport.gate);
        (
            HavenKeyPackagePublisher::new(keys, Arc::clone(&gate), transport.relay),
            gate,
        )
    }

    /// The publication of `party`'s current package, and its stored event.
    async fn current(
        party: &Party,
        relay: &ScriptedRelay,
    ) -> (KeyPackagePublication, SignedPublicationArtifact) {
        let record = record(party).await;
        (
            KeyPackagePublication {
                account_id: party.id(),
                key_package: record.current_key_package.expect("a package"),
                slot_id: record.stable_slot_id,
                created_at: record.authored_event_created_at.expect("a stamp"),
                endpoints: endpoints(&[relay]),
            },
            record.authored_signed_event.expect("the stored event"),
        )
    }

    /// `artifact`'s event with `edit` applied, re-signed by `keys`.
    fn re_signed(
        keys: &Keys,
        artifact: &SignedPublicationArtifact,
        edit: impl FnOnce(&mut NostrTransportEvent),
    ) -> SignedPublicationArtifact {
        let mut stored: NostrTransportEvent =
            serde_json::from_slice(&artifact.bytes).expect("stored");
        edit(&mut stored);
        let signed = KeyPackageSigner::new(keys).sign(&stored).expect("signed");
        SignedPublicationArtifact {
            id: MessageId::new(signed.id.to_bytes().to_vec()),
            created_at: artifact.created_at,
            bytes: serde_json::to_vec(
                &NostrTransportEvent::from_nostr_event(&signed).expect("dto"),
            )
            .expect("bytes"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stored_event_is_sent_only_as_recorded_matching_its_publication_and_in_a_pass() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        published(&party, &relay).await;
        let (publication, artifact) = current(&party, &relay).await;
        let (publisher, gate) = publisher(&party.keys);
        let offers = relay.offers();

        // No pass: nothing is written.
        gate.set(DriveMode::Full);
        let refused = publisher
            .publish_prepared_key_package(&publication, &artifact)
            .await
            .expect_err("no pass");
        assert!(!refused.externally_exposed && !refused.artifact_unusable);
        assert_eq!(refused.message, NOT_PERMITTED);

        let _pass = gate.open_for_pass().expect("a full hold");
        // A tag the publication would not carry: never sent, and replaced.
        let tagged = re_signed(&party.keys, &artifact, |event| {
            event
                .tags
                .push(vec!["client".to_owned(), "haven".to_owned()]);
        });
        let stale = publisher
            .publish_prepared_key_package(&publication, &tagged)
            .await
            .expect_err("stale");
        assert!(stale.artifact_unusable && !stale.externally_exposed);
        // Signed by another key: never sent, and replaced.
        let stranger = Keys::generate();
        let foreign = re_signed(&stranger, &artifact, |event| {
            event.pubkey = stranger.public_key().to_hex();
        });
        let not_ours = publisher
            .publish_prepared_key_package(&publication, &foreign)
            .await
            .expect_err("not ours");
        assert!(not_ours.artifact_unusable && !not_ours.externally_exposed);
        // Not the event the record names.
        let mut renamed = artifact.clone();
        renamed.id = MessageId::new(vec![0x11; 32]);
        let other = publisher
            .publish_prepared_key_package(&publication, &renamed)
            .await
            .expect_err("not recorded");
        assert_eq!(other.message, ARTIFACT_NOT_RECORDED);
        assert_eq!(relay.offers(), offers, "nothing was written");

        // As recorded: sent again, byte for byte.
        let receipt = publisher
            .publish_prepared_key_package(&publication, &artifact)
            .await
            .expect("sent");
        assert_eq!(receipt.accepted, publication.endpoints);
        assert_eq!(relay.offers(), offers + 1);
        assert_eq!(
            relay
                .published()
                .last()
                .map(|event| event.id.to_bytes().to_vec()),
            Some(artifact.id.as_slice().to_vec())
        );

        // Refused by the relay: written, so a receipt that says who refused.
        relay.on_publish(|_| Verdict::Refuse("blocked: no".to_owned()));
        let receipt = publisher
            .publish_prepared_key_package(&publication, &artifact)
            .await
            .expect("written");
        assert_eq!(receipt.accepted, []);
        assert_eq!(receipt.failed, publication.endpoints);
        assert_eq!(
            [refused, stale, not_ours, other].map(|error| error.message),
            [
                NOT_PERMITTED,
                ARTIFACT_STALE,
                ARTIFACT_STALE,
                ARTIFACT_NOT_RECORDED
            ],
            "fixed text, naming nothing"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_of_another_account_is_not_signed() {
        let (alice, bob) = (Party::open(), Party::open());
        let relay = ScriptedRelay::start();
        published(&bob, &relay).await;
        let (mut publication, _) = current(&bob, &relay).await;
        let (publisher, _gate) = publisher(&alice.keys);

        let theirs = publisher
            .prepare_key_package(publication.clone())
            .await
            .expect_err("bob's package");
        assert_eq!(theirs.message, NOT_OURS);
        publication.account_id = alice.id();
        let named_ours = publisher
            .prepare_key_package(publication)
            .await
            .expect_err("still bob's package");
        assert_eq!(named_ours.message, NOT_OURS);
        let rendered = format!("{theirs} {named_ours:?}");
        assert!(!rendered.contains(&alice.hex()) && !rendered.contains(&bob.hex()));
    }

    /// A valid package of `keys`'s account under the Legacy profile, listing a
    /// proposal and an app component, so no other check refuses it.
    fn legacy_package(keys: &Keys) -> KeyPackage {
        let suite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
        let signer = SignatureKeyPair::new(suite.signature_algorithm()).expect("an MLS signer");
        let account = keys.public_key().to_bytes();
        let proof = account_identity_proof_extension(
            &account,
            signer.public(),
            suite,
            suite.signature_algorithm(),
            &HavenIdentityProofSigner::new(keys),
        )
        .expect("a proof");
        let mut components = AppDataDictionary::new();
        components.insert(
            APP_COMPONENTS_COMPONENT_ID,
            encode_components_list(&[0x8001].into()),
        );
        let mut extensions = Extensions::single(proof).expect("one extension");
        extensions
            .add(Extension::AppDataDictionary(
                AppDataDictionaryExtension::new(components),
            ))
            .expect("a second");
        let bundle = MlsKeyPackage::builder()
            .leaf_node_capabilities(Capabilities::new(
                None,
                Some(&[suite]),
                Some(&[
                    ExtensionType::Unknown(0xF2F1),
                    ExtensionType::AppDataDictionary,
                ]),
                Some(&[ProposalType::SelfRemove]),
                Some(&[CredentialType::Basic]),
            ))
            .leaf_node_extensions(extensions)
            .build(
                suite,
                &OpenMlsRustCrypto::default(),
                &signer,
                CredentialWithKey {
                    credential: BasicCredential::new(account.to_vec()).into(),
                    signature_key: signer.public().into(),
                },
            )
            .expect("a package");
        KeyPackage::new(
            MlsMessageOut::from(bundle.key_package().clone())
                .tls_serialize_detached()
                .expect("the package's bytes"),
        )
        .with_protocol_profile(ProtocolProfile::Legacy)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_of_another_profile_is_not_signed() {
        let party = Party::open();
        let key_package = legacy_package(&party.keys);
        let meta = marmot_session::key_package_metadata(&key_package).expect("it decodes");
        assert_eq!(meta.protocol_profile, ProtocolProfile::Legacy);
        let (publisher, _gate) = publisher(&party.keys);

        let prepared = publisher
            .prepare_key_package(KeyPackagePublication {
                account_id: party.id(),
                key_package,
                slot_id: mint_slot_id(),
                created_at: Timestamp(1),
                endpoints: vec![TransportEndpoint("wss://relay.example".to_owned())],
            })
            .await;
        // Not `expect_err`, which would print the event it signed.
        let Err(refused) = prepared else {
            panic!("a package of another profile was signed")
        };
        assert_eq!(refused.message, UNREADABLE);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_deletion_names_one_key_package_of_this_account_and_is_sent_only_in_a_pass() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let event = published(&party, &relay).await;
        let (publisher, gate) = publisher(&party.keys);
        let deletion = KeyPackageEventDeletion {
            account_id: party.id(),
            event_id: MessageId::new(event.id.to_bytes().to_vec()),
            created_at: Timestamp(event.created_at.as_secs() + 1),
            endpoints: endpoints(&[&relay]),
        };
        let offers = relay.offers();
        gate.set(DriveMode::Full);
        let unsent = publisher
            .delete_key_package_event(&deletion)
            .await
            .expect_err("no pass");
        assert_eq!(unsent.message, NOT_PERMITTED);
        assert_eq!(relay.offers(), offers);

        let pass = gate.open_for_pass().expect("a full hold");
        let mut theirs = deletion.clone();
        theirs.account_id = MemberId::new(Keys::generate().public_key().to_bytes().to_vec());
        let refused = publisher
            .delete_key_package_event(&theirs)
            .await
            .expect_err("another account");
        assert_eq!(refused.message, NOT_OURS);
        publisher
            .delete_key_package_event(&deletion)
            .await
            .expect("sent");
        drop(pass);
        let request = relay.published().last().cloned().expect("the request");
        assert_eq!(request.kind, Kind::EventDeletion);
        assert_eq!(request.pubkey, party.keys.public_key());
        request.verify().expect("signed");
        let tags: Vec<Vec<String>> = request
            .tags
            .iter()
            .map(|tag| tag.clone().to_vec())
            .collect();
        assert_eq!(
            tags,
            [
                vec!["e".to_owned(), event.id.to_hex()],
                vec!["k".to_owned(), "30443".to_owned()]
            ]
        );
    }

    /// A deletion's outcome is told to MDK as it happened: who accepted, who
    /// refused, and `unexposed` only when no relay was sent it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_deletions_outcome_is_told_as_it_happened() {
        let party = Party::open();
        let relay = ScriptedRelay::start();
        let event = published(&party, &relay).await;
        let (publisher, gate) = publisher(&party.keys);
        gate.set(DriveMode::Full);
        let _pass = gate.open_for_pass().expect("a full hold");
        let (no, silent, took) = (
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        );
        no.refuse(|_| true);
        silent.on_publish(|_| Verdict::HangUp);
        // A port nothing listens on.
        let gone = endpoints(&[&ScriptedRelay::start()]);
        let deletion = |relays: Vec<TransportEndpoint>, after| KeyPackageEventDeletion {
            account_id: party.id(),
            event_id: MessageId::new(event.id.to_bytes().to_vec()),
            created_at: Timestamp(event.created_at.as_secs() + after),
            endpoints: relays,
        };

        for (after, sent_to, accepted) in [
            (1, vec![&no, &silent], vec![]),
            (2, vec![&no, &took], vec![&took]),
        ] {
            let told = publisher
                .delete_key_package_event(&deletion(endpoints(&sent_to), after))
                .await
                .expect("a receipt");
            assert_eq!(told.accepted, endpoints(&accepted));
            assert_eq!(told.failed, endpoints(&[&no]));
        }
        let unsent = publisher
            .delete_key_package_event(&deletion(gone, 3))
            .await
            .expect_err("no relay was reached");
        assert!(!unsent.externally_exposed);
    }

    /// What MDK's record keeps of a relay that refused the package, and of
    /// one that never answered, is what the state reads out of it: for the
    /// package one relay took, and for a first one none did.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_state_tells_a_relay_that_refused_from_one_that_never_answered() {
        for taken in [true, false] {
            let party = Party::open();
            let (own, no, silent) = (
                ScriptedRelay::start(),
                ScriptedRelay::start(),
                ScriptedRelay::start(),
            );
            if !taken {
                own.refuse(|_| true);
            }
            no.refuse(|_| true);
            silent.on_publish(|_| Verdict::HangUp);
            let relays = endpoints(&[&own, &no, &silent]);
            party.host.routing().set_own(relays.clone(), relays);

            let mut drive = party.host.drive().await.expect("a hold");
            let pass = ready_to_publish(&drive);
            assert_eq!(drive.publish_fresh_key_package().await.is_ok(), taken);
            drop((pass, drive));

            let state = party.host.key_package_state().await.expect("a state");
            assert_eq!(state.current.is_some(), taken);
            let refused = SendAck::Refused { clock: None };
            let mut expected = vec![(no.url(), refused), (silent.url(), SendAck::Unanswered)];
            if !taken {
                expected.insert(0, (own.url(), refused));
            }
            let read: Vec<_> = state
                .unacknowledged
                .iter()
                .map(|(relay, sent)| (relay.0.as_str(), *sent))
                .collect();
            assert!(read == expected, "taken by one: {taken}");
        }
    }

    #[test]
    fn the_signer_signs_this_accounts_key_packages_and_their_deletions_only() {
        let keys = Keys::generate();
        let signer = KeyPackageSigner::new(&keys);
        let me = keys.public_key().to_hex();
        let template = |kind: u64, author: &str, tags: Vec<Vec<String>>| {
            NostrTransportEvent::new_unsigned_at(author.to_owned(), kind, tags, String::new(), 1)
        };
        let e = || vec!["e".to_owned(), "ab".repeat(32)];
        let k = || vec!["k".to_owned(), "30443".to_owned()];
        assert!(signer.sign(&template(30443, &me, vec![])).is_some());
        assert!(signer.sign(&template(5, &me, vec![e(), k()])).is_some());

        let other = Keys::generate().public_key().to_hex();
        for refused in [
            template(30443, &other, vec![]),
            template(5, &other, vec![e(), k()]),
            template(1, &me, vec![]),
            template(445, &me, vec![]),
            template(22242, &me, vec![]),
            template(5, &me, vec![e(), e(), k()]),
            template(5, &me, vec![e()]),
            template(5, &me, vec![e(), vec!["k".to_owned(), "1".to_owned()]]),
            template(5, &me, vec![vec!["a".to_owned(), "x".to_owned()], k()]),
        ] {
            assert!(
                signer.sign(&refused).is_none(),
                "{:?}",
                (refused.kind, refused.tags.len())
            );
        }
    }

    #[test]
    fn a_slot_is_provisioned_once_and_only_in_the_shape_the_binding_fixes() {
        let store = StorageConfig::in_memory_storage().expect("a store");
        for malformed in ["", "ab", &"AB".repeat(32), &"a".repeat(63), &"g".repeat(64)] {
            assert!(provision_slot(&store, malformed).is_err());
        }
        assert!(store
            .key_package_lifecycle(cgka_traits::DEFAULT_CIPHERSUITE_ID)
            .expect("read")
            .is_none());

        let slot = mint_slot_id();
        assert!(is_conformant_slot_id(&slot));
        assert_ne!(slot, mint_slot_id());
        assert!(provision_slot(&store, &slot).expect("provisioned"));
        assert!(!provision_slot(&store, &mint_slot_id()).expect("kept"));
        let kept = store
            .key_package_lifecycle(cgka_traits::DEFAULT_CIPHERSUITE_ID)
            .expect("read")
            .expect("a record");
        assert_eq!(kept.stable_slot_id, slot);
    }

    fn retained(id: u8, replaced_at: u64, awaiting: bool) -> RetainedKeyPackagePrivateMaterial {
        RetainedKeyPackagePrivateMaterial {
            key_package: KeyPackage::new(vec![id]),
            key_package_ref: vec![id; 4],
            not_after: Timestamp(10_000_000),
            replaced_at: Timestamp(replaced_at),
            consumed: false,
            authored_event_id: None,
            awaiting_confirmed_replacement: awaiting,
        }
    }

    /// A record as an earlier build wrote it reads back with every retained
    /// package unconsumed and awaiting (MDK's reading of the missing flag):
    /// planted in that decoded form.
    #[test]
    fn the_upgrade_puts_each_retained_package_back_on_the_schedule_it_was_retained_under() {
        let store = StorageConfig::in_memory_storage().expect("a store");
        let mut record = KeyPackageLifecycleState::slot_only(mint_slot_id());
        record.current_key_package_ref = Some(vec![9; 4]);
        record.retained_private_material = vec![
            retained(1, 5_000, true),
            retained(2, 0, true),
            retained(3, 6_000, true),
        ];
        record.last_consumed_key_package_ref = Some(vec![3; 4]);
        record.last_consumed_at = Some(Timestamp(6_500));
        let suite = cgka_traits::DEFAULT_CIPHERSUITE_ID;
        store
            .put_key_package_lifecycle(suite, &record)
            .expect("planted");

        upgrade_lifecycle_record(&store).expect("upgraded");
        let upgraded = store
            .key_package_lifecycle(suite)
            .expect("read")
            .expect("kept");
        let schedule: Vec<(bool, bool, u64, u64)> = upgraded
            .retained_private_material
            .iter()
            .map(|kept| {
                (
                    kept.awaiting_confirmed_replacement,
                    kept.consumed,
                    kept.replaced_at.0,
                    kept.delete_at().0,
                )
            })
            .collect();
        assert_eq!(
            schedule,
            [
                (false, false, 5_000, 5_000 + 86_400),
                (false, true, 0, 86_400),
                (false, true, 0, 86_400),
            ]
        );
        assert_eq!(upgraded.last_consumed_key_package_ref, None);
        assert_eq!(upgraded.last_consumed_at, None);

        upgrade_lifecycle_record(&store).expect("again");
        assert_eq!(
            store.key_package_lifecycle(suite).expect("read"),
            Some(upgraded)
        );
    }

    /// The upgrade gives up a slot of any shape but the conformant one, and
    /// nothing else of the record; a store it left with no slot is
    /// provisioned one, and a second upgrade changes nothing.
    #[test]
    fn the_upgrade_gives_up_only_a_slot_that_is_not_conformant() {
        let suite = cgka_traits::DEFAULT_CIPHERSUITE_ID;
        let upgraded = |slot: String| {
            let store = StorageConfig::in_memory_storage().expect("a store");
            let mut planted = KeyPackageLifecycleState::slot_only(slot);
            planted.current_key_package_ref = Some(vec![9; 4]);
            planted.retained_private_material = vec![retained(1, 5_000, false)];
            store
                .put_key_package_lifecycle(suite, &planted)
                .expect("planted");
            upgrade_lifecycle_record(&store).expect("upgraded");
            let kept = store.key_package_lifecycle(suite).expect("read");
            upgrade_lifecycle_record(&store).expect("again");
            assert_eq!(store.key_package_lifecycle(suite).expect("read"), kept);
            (store, planted, kept.expect("kept"))
        };

        for other in [
            "ab".repeat(16),
            "AB".repeat(32),
            "ab".repeat(33),
            "zz".repeat(32),
        ] {
            let (store, mut planted, kept) = upgraded(other);
            planted.stable_slot_id.clear();
            assert_eq!(kept, planted, "more or less than the slot was given up");
            let next = mint_slot_id();
            assert!(provision_slot(&store, &next).expect("provisioned"));
            planted.stable_slot_id = next;
            assert_eq!(
                store.key_package_lifecycle(suite).expect("read"),
                Some(planted)
            );
        }
        for stays in [mint_slot_id(), String::new()] {
            let (_, planted, kept) = upgraded(stays);
            assert_eq!(kept, planted);
        }
    }

    /// A retained package replaced later than the clock reads at the
    /// upgrade is deleted at the first pass; one replaced before keeps its
    /// grace from its replacement.
    #[test]
    fn the_upgrade_deletes_at_the_first_pass_a_package_replaced_after_now() {
        let store = StorageConfig::in_memory_storage().expect("a store");
        let mut record = KeyPackageLifecycleState::slot_only(mint_slot_id());
        record.retained_private_material =
            vec![retained(1, 5_000, true), retained(2, u64::MAX / 2, true)];
        let suite = cgka_traits::DEFAULT_CIPHERSUITE_ID;
        store
            .put_key_package_lifecycle(suite, &record)
            .expect("planted");

        upgrade_lifecycle_record(&store).expect("upgraded");
        let schedule: Vec<(bool, u64, u64)> = store
            .key_package_lifecycle(suite)
            .expect("read")
            .expect("kept")
            .retained_private_material
            .iter()
            .map(|kept| (kept.consumed, kept.replaced_at.0, kept.delete_at().0))
            .collect();
        assert_eq!(
            schedule,
            [(false, 5_000, 5_000 + 86_400), (true, 0, 86_400)]
        );
    }

    /// Only a grace that has started, and later than the clock reads, is
    /// ended; its package is due at whatever any clock reads.
    #[test]
    fn only_a_grace_started_after_now_is_ended() {
        let now = Timestamp(5_000);
        for (replaced_at, awaiting, consumed, ends) in [
            (4_999, false, false, false),
            (5_000, false, false, false),
            (5_001, false, false, true),
            (5_001, false, true, true),
            (5_001, true, false, false),
        ] {
            let mut record = KeyPackageLifecycleState::slot_only(mint_slot_id());
            record.retained_private_material = vec![RetainedKeyPackagePrivateMaterial {
                consumed,
                ..retained(1, replaced_at, awaiting)
            }];
            let before = record.clone();
            assert_eq!(end_graces_started_after(&mut record, now), ends);
            if ends {
                let due = record.retained_private_material[0].delete_at();
                assert_eq!(due, Timestamp(0));
                assert!(!end_graces_started_after(&mut record, now), "ended twice");
            } else {
                assert!(record == before, "a running grace was changed");
            }
        }
    }

    #[test]
    fn the_upgrade_leaves_a_consumption_of_the_current_package_for_its_replacement() {
        let store = StorageConfig::in_memory_storage().expect("a store");
        let mut record = KeyPackageLifecycleState::slot_only(mint_slot_id());
        record.current_key_package_ref = Some(vec![9; 4]);
        record.retained_private_material = vec![retained(1, 5_000, true)];
        record.last_consumed_key_package_ref = Some(vec![9; 4]);
        record.last_consumed_at = Some(Timestamp(7_000));
        let suite = cgka_traits::DEFAULT_CIPHERSUITE_ID;
        store
            .put_key_package_lifecycle(suite, &record)
            .expect("planted");

        upgrade_lifecycle_record(&store).expect("upgraded");
        let upgraded = store
            .key_package_lifecycle(suite)
            .expect("read")
            .expect("kept");
        assert_eq!(upgraded.last_consumed_key_package_ref, Some(vec![9; 4]));
        assert_eq!(upgraded.last_consumed_at, Some(Timestamp(7_000)));
        assert!(!upgraded.retained_private_material[0].consumed);
        // A store with no record is left with none.
        let empty = StorageConfig::in_memory_storage().expect("a store");
        upgrade_lifecycle_record(&empty).expect("nothing to do");
        assert!(empty.key_package_lifecycle(suite).expect("read").is_none());
    }

    #[test]
    fn slot_read_and_key_package_state_debug_redacts_slots_relays_and_ids() {
        let slot = mint_slot_id();
        let relay = "wss://relay.example.org".to_owned();
        let id = EventId::from_slice(&[0xcd; 32]).expect("an id");
        let read = SlotRead {
            provision: Some(slot.clone()),
            empty: vec![TransportEndpoint(relay.clone())],
            stale: vec![TransportEndpoint(relay.clone())],
            foreign: vec![marmot_session::ForeignSlotPublication {
                event_id: MessageId::new(id.to_bytes().to_vec()),
                created_at: Timestamp(1_700_000_123),
            }],
        };
        crate::assert_debug_redacted!(
            read,
            "SlotRead",
            &[&slot, &relay, &id.to_hex(), "1700000123"]
        );
        let state = KeyPackageState {
            slot: Some(slot.clone()),
            current: Some((id, 1_700_000_123)),
            accepted: vec![TransportEndpoint(relay.clone())],
            unacknowledged: vec![(TransportEndpoint(relay.clone()), SendAck::Unanswered)],
            held: vec![id],
        };
        crate::assert_debug_redacted!(
            state,
            "KeyPackageState",
            &[&slot, &relay, &id.to_hex(), "1700000123"]
        );
    }
}
