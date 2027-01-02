//! What the soak rig reads, stages and times the product by.
//!
//! Compiled only with `test-utils`: none of it exists in a shipped build. A
//! read here answers plain values and nothing here renders one, so no type of
//! this module derives `Debug` (Security Rule 15); the two stagers write
//! either a row a device really stored or an event a device really signed;
//! and nothing opens a session or builds a relay client (Security Rules 14
//! and 16).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use cgka_engine::openmls_projection::project_mls_message;
use cgka_traits::group_context::GroupContextSnapshot;
use cgka_traits::ingest::PeeledContent;
use cgka_traits::message::{MessageRecord, StoredMessagePayload};
use cgka_traits::peeler::{GroupMessageMetadata, TransportPeeler};
use cgka_traits::storage::{
    GroupStorage as _, MessageStorage as _, OutboundFanoutStorage as _, OutboundIntentStorage as _,
    StorageError,
};
use cgka_traits::transport::{EncryptedPayload, TransportMessage};
use cgka_traits::transport_adapter::{FanoutMlsState, FanoutTargetStatus, OutboundFanout};
use cgka_traits::MessageId;
use nostr::prelude::Event;
use sha2::{Digest as _, Sha256};
use transport_nostr_peeler::NostrTransportEvent;

use crate::circle::{pending_proposal_in_window, CircleError, CircleManager, Result};
use crate::nostr::mls::types::{EpochId, GroupId, LocationMessageResult, MdkErrorKind as _};
use crate::nostr::mls::{
    event_to_transport_message, Held, RetentionBoundPeeler, ScreenedIngest, DEFAULT_EXPORTER_LABEL,
};
use crate::relay::fanout::{DriveMode, Publishing};
use crate::relay::runtime_transport as transport;
use crate::relay::VerifiedEvent;

// ── The clocks a session is opened on ────────────────────────────────────────

pub use cgka_engine::openmls_projection::OpenMlsContentKind;
pub use cgka_engine::{ConvergenceClock, ConvergenceTime};
pub use cgka_traits::message::MessageState;
pub use cgka_traits::{SystemWallClock, Timestamp, WallClock};
pub use marmot_session::{MonotonicClock, SystemMonotonicClock};

/// Where a session's sends dial a relay, by the address the circle, the inbox
/// or the account names it by.
///
/// The shape the live plane's map has
/// ([`LiveSyncCore::new_local_with_relay_map_for_test`](crate::relay::live_sync::LiveSyncCore::new_local_with_relay_map_for_test)),
/// so one closure can serve both.
///
/// Each address needs a target of its own: two dialled at one socket would
/// share one relay object, and dropping either would drop it for both.
pub type RelayMap = Arc<dyn Fn(&str) -> String + Send + Sync>;

// ── What bounds are priced from ──────────────────────────────────────────────

/// How long a change's send waits for one relay to connect.
pub const CHANGE_DIAL: Duration = transport::CHANGE_BUDGET.dial;
/// How long a change's send waits for one relay's answer once connected.
pub const CHANGE_ANSWER: Duration = transport::CHANGE_BUDGET.answer;
/// How long a location's send waits for one relay to connect.
pub const LOCATION_DIAL: Duration = transport::LOCATION_BUDGET.dial;
/// How long a location's send waits for one relay's answer once connected.
pub const LOCATION_ANSWER: Duration = transport::LOCATION_BUDGET.answer;
/// How long a location's send waits for the other relays once one accepted.
pub const LOCATION_GRACE: Duration = transport::LOCATION_BUDGET.grace;
/// The wait after a relay could not be reached, for the first
/// [`UNREACHABLE_PROMPT_CALLS`] calls in a row.
pub const UNREACHABLE_RESEND: Duration = transport::UNAVAILABLE_RETRY;
/// See [`UNREACHABLE_RESEND`]; from the next call on, [`SILENT_RESEND_BASE`]
/// doubles.
pub const UNREACHABLE_PROMPT_CALLS: u32 = transport::UNAVAILABLE_PROMPT_CALLS;
/// The first wait after a send no answer settled; it doubles to
/// [`RESEND_MAX`].
pub const SILENT_RESEND_BASE: Duration = transport::AMBIGUOUS_RETRY_BASE;
/// The first wait after a relay said it limits rates; it doubles to
/// [`RESEND_MAX`], and up to one part in [`RATE_LIMITED_JITTER_DIVISOR`] is
/// added.
pub const RATE_LIMITED_RESEND_BASE: Duration = transport::RATE_LIMITED_RETRY_BASE;
/// See [`RATE_LIMITED_RESEND_BASE`].
pub const RATE_LIMITED_JITTER_DIVISOR: u32 = transport::RATE_LIMITED_JITTER_DIVISOR;
/// The longest wait between two sends of one event to one relay.
pub const RESEND_MAX: Duration = transport::RETRY_MAX;
/// The least time a joiner leaves between two tries of the self-update it
/// owes.
pub const SELF_UPDATE_GAP_MIN_MS: u64 = crate::nostr::mls::SELF_UPDATE_GAP_MIN_MS;
/// The most time a joiner leaves between two tries of the self-update it owes.
pub const SELF_UPDATE_GAP_MAX_MS: u64 = crate::nostr::mls::SELF_UPDATE_GAP_MAX_MS;

// ── The stored state ─────────────────────────────────────────────────────────

/// Where a durable record's change stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FanoutStanding {
    /// The record carries no change: a location, a proposal or a Welcome.
    NoChange,
    /// The change is neither confirmed nor rolled back.
    Pending,
    /// The change is applied.
    Confirmed,
    /// The change was undone.
    RolledBack,
}

/// One durable record of something being sent.
pub struct FanoutRead {
    /// The signed event the record holds.
    pub event: Event,
    /// Where its change stands.
    pub standing: FanoutStanding,
    /// Each relay it goes to, by the address the record keeps, and whether
    /// that relay accepted it.
    pub relays: Vec<(String, bool)>,
}

/// One stored message's row.
pub struct RowRead {
    /// The engine's state for it.
    pub state: MessageState,
    /// Whether it is kept as it arrived, its outer layer unopened.
    pub raw: bool,
}

/// What the store holds under one id.
pub struct IdRead {
    /// Its row, when it has one.
    pub row: Option<RowRead>,
    /// Whether the engine recorded it as an event it processed.
    pub processed: bool,
}

/// What the store holds of one circle, read in one hold of the session.
pub struct StoredReads {
    /// The records of what is being sent for it, in staging order.
    pub fanouts: Vec<FanoutRead>,
    /// How many changes and locations wait queued.
    pub queued_intents: usize,
    /// How many opened messages are kept from epochs above the circle's own:
    /// the engine's uncapped buffer (Security Rule 12).
    pub buffered_inputs: usize,
    /// Whether the current epoch's group-event secret can be derived. `false`
    /// only of a circle the engine loaded: one it does not answer for is an
    /// error of the whole read.
    pub holds_group_secret: bool,
    /// Whether a proposal waits for a commit to carry it.
    pub proposal_pending: bool,
    /// What it holds under each id asked about, in the order asked.
    pub ids: Vec<IdRead>,
}

/// A row one device stored, to be staged in another's store
/// ([`CircleManager::stage_stored_input_for_test`]).
pub struct StoredInput {
    row: MessageRecord,
    received_id: [u8; 32],
}

impl StoredInput {
    /// The id its own device keeps it under: the event's, when it sent it.
    #[must_use]
    pub fn id(&self) -> &[u8] {
        self.row.id.as_slice()
    }

    /// The id a device that opens it keeps it under: the hash of its MLS
    /// bytes, which no new envelope around the same message changes.
    #[must_use]
    pub const fn received_id(&self) -> [u8; 32] {
        self.received_id
    }
}

/// What one ingest answered, and what it and the advance after it handed on.
pub struct Settled {
    /// The engine's own answer, or the screen's; `None` when the ingest erred
    /// after something had been handed on.
    pub ingest: Option<ScreenedIngest>,
    /// What a plane would have been handed.
    pub replayed: Vec<LocationMessageResult>,
    /// See [`PollOutcome::errored`](crate::relay::fanout::PollOutcome::errored).
    pub errored: bool,
}

/// The kind and the source epoch of an opened message's row; `None` for any
/// other.
fn projected(record: &MessageRecord) -> Option<(OpenMlsContentKind, Option<u64>)> {
    let payload = StoredMessagePayload::decode(&record.payload).ok()?;
    let projection = project_mls_message(&payload.as_openmls_wire()?.payload).ok()?;
    Some((projection.kind, projection.source_epoch))
}

/// The error of a store, by its kind.
// By value: it is a `map_err` argument.
#[allow(clippy::needless_pass_by_value)]
fn unread(error: StorageError) -> CircleError {
    CircleError::Storage(error.kind().to_owned())
}

fn seam(why: &'static str) -> CircleError {
    CircleError::Mls(why.to_owned())
}

fn signed(message: &TransportMessage) -> Option<Event> {
    NostrTransportEvent::from_transport_message(message)
        .ok()?
        .to_verified_nostr_event()
        .ok()
}

impl FanoutRead {
    fn of(record: &OutboundFanout) -> Option<Self> {
        let request = record.request();
        Some(Self {
            event: signed(&request.message)?,
            standing: match record.mls_state() {
                FanoutMlsState::NotApplicable => FanoutStanding::NoChange,
                FanoutMlsState::Pending(_) => FanoutStanding::Pending,
                FanoutMlsState::Confirmed => FanoutStanding::Confirmed,
                FanoutMlsState::RolledBack => FanoutStanding::RolledBack,
            },
            relays: request
                .target
                .endpoints()
                .iter()
                .zip(record.target_statuses())
                .map(|(relay, status)| {
                    let accepted = matches!(status, FanoutTargetStatus::Accepted);
                    (relay.as_str().to_owned(), accepted)
                })
                .collect(),
        })
    }
}

impl CircleManager {
    /// What the store holds of `group`, and under each of `ids`: an event's,
    /// for one this device sent or keeps unopened, or
    /// [`StoredInput::received_id`] for one it opened.
    ///
    /// Takes the session's lock for reads: it sends, advances and drains
    /// nothing.
    ///
    /// # Errors
    ///
    /// When the store cannot say, no session is open, or the engine does not
    /// answer for the circle: not hydrated, quarantined, disbanded.
    pub async fn stored_reads_for_test(
        &self,
        group: &GroupId,
        ids: &[[u8; 32]],
    ) -> Result<StoredReads> {
        let reading = self
            .host()
            .reading()
            .await
            .map_err(|Held| CircleError::EngineHeld)?;
        let store = self.host().store();
        let epoch = store.get_group(group).map_err(unread)?.epoch.0;
        let ids = ids
            .iter()
            .map(|id| {
                let id = MessageId::new(id.to_vec());
                let row = match store.get_message(&id) {
                    Ok(record) => Some(RowRead {
                        state: record.state,
                        raw: StoredMessagePayload::decode(&record.payload)
                            .is_ok_and(|payload| payload.as_raw_transport().is_some()),
                    }),
                    Err(StorageError::NotFound) => None,
                    Err(e) => return Err(unread(e)),
                };
                let processed = store.has_processed_transport_id(&id).map_err(unread)?;
                Ok(IdRead { row, processed })
            })
            .collect::<Result<_>>()?;
        Ok(StoredReads {
            fanouts: store
                .list_outbound_fanouts_for_group(group)
                .map_err(unread)?
                .iter()
                .map(|record| {
                    FanoutRead::of(record).ok_or_else(|| seam("a record holds no signed event"))
                })
                .collect::<Result<_>>()?,
            queued_intents: store
                .list_queued_outbound_intents(group)
                .map_err(unread)?
                .len(),
            buffered_inputs: store
                .list_messages(group, EpochId(epoch))
                .map_err(unread)?
                .iter()
                .filter_map(projected)
                .filter(|(_, source)| source.is_some_and(|source| source > epoch))
                .count(),
            holds_group_secret: reading
                .group_secret_for_test(group)
                .map_err(seam)?
                .is_some(),
            proposal_pending: pending_proposal_in_window(store, group).map_err(unread)?,
            ids,
        })
    }

    /// Takes `event` in as a poll that only finishes does
    /// ([`Publishing::ingest_for_poll`]), calling `step` — where a test moves
    /// MDK's convergence clock past its window — before it advances the
    /// circles the ingest left owing it, all in one hold.
    ///
    /// Nothing is waited for: what the one advance leaves collecting is owed
    /// to the next plane, as a plane leaves it. Like
    /// [`Self::ingest_for_test`] it does not verify `event`: a forged one has
    /// to come through a relay, where `Event::verify()` admits what is handed
    /// on (Security Rule 16).
    ///
    /// # Errors
    ///
    /// As [`Publishing::ingest_for_poll`].
    pub async fn ingest_and_settle_for_test(
        &self,
        event: &Event,
        step: impl FnOnce() + Send,
    ) -> Result<Settled> {
        let event = VerifiedEvent::from_pool(event.clone());
        let (outcome, ingest) = Publishing {
            host: self.host(),
            state: self.receive_state(),
            circles: self,
        }
        .poll_one(DriveMode::FinishOnly, &event, step)
        .await?;
        Ok(Settled {
            ingest,
            replayed: outcome.replayed,
            errored: outcome.errored,
        })
    }

    /// The newest message of `kind` this device stored opened for `group`,
    /// from the epoch `source_epoch_at_least` or a later one.
    ///
    /// # Errors
    ///
    /// When it stored none, or the store cannot be read.
    pub async fn stored_input_for_test(
        &self,
        group: &GroupId,
        kind: OpenMlsContentKind,
        source_epoch_at_least: u64,
    ) -> Result<StoredInput> {
        let _reading = self
            .host()
            .reading()
            .await
            .map_err(|Held| CircleError::EngineHeld)?;
        self.host()
            .store()
            .list_messages(group, EpochId(0))
            .map_err(unread)?
            .into_iter()
            .rev()
            .find(|record| {
                projected(record).is_some_and(|(found, source)| {
                    found == kind && source.is_some_and(|source| source >= source_epoch_at_least)
                })
            })
            .and_then(|row| {
                let payload = StoredMessagePayload::decode(&row.payload).ok()?;
                let received_id = Sha256::digest(&payload.as_openmls_wire()?.payload).into();
                Some(StoredInput { row, received_id })
            })
            .ok_or_else(|| seam("no such message is stored"))
    }

    /// Stores `input` in this device's store in `state`, dated `older_by`
    /// seconds before it was, as this device would hold it had it taken it in
    /// and stopped there.
    ///
    /// The row's id, which the engine resolves it by, is the one this device
    /// keeps the message under already, else [`StoredInput::received_id`].
    /// Only the author of a commit keeps the note its confirm left on the row:
    /// to any other device the commit is a peer's.
    ///
    /// The event is recorded processed too, as an ingest records it, so a
    /// later copy of it is a duplicate — when `input` is the sender's own row:
    /// a receiver's does not name its event, and one staged from it leaves
    /// that event unprocessed.
    ///
    /// # Errors
    ///
    /// When `input` is not an opened message, is a receiver's row of a
    /// message this device sent, or the store cannot be written.
    pub async fn stage_stored_input_for_test(
        &self,
        input: &StoredInput,
        state: MessageState,
        older_by: u64,
    ) -> Result<()> {
        let reading = self
            .host()
            .reading()
            .await
            .map_err(|Held| CircleError::EngineHeld)?;
        let source = &input.row;
        let not_opened = || seam("the row holds no opened message");
        let (_, epoch) = projected(source).ok_or_else(not_opened)?;
        let payload = StoredMessagePayload::decode(&source.payload).map_err(|_| not_opened())?;
        let own = payload
            .own_commit_stamp()
            .filter(|stamp| stamp.committer == reading.self_id())
            .cloned();
        let mut message = payload.as_openmls_wire().ok_or_else(not_opened)?.clone();
        let store = self.host().store();
        let received_id = MessageId::new(input.received_id.to_vec());
        let mut arrived_as = None;
        match store.get_message(&source.id) {
            Ok(row) if projected(&row).is_some() => {}
            // The sender's own marker: its row is under the event's id.
            Ok(_) if source.id == received_id => {
                return Err(seam("this device sent it: stage its own row"));
            }
            Ok(_) | Err(StorageError::NotFound) => {
                arrived_as = (source.id != received_id).then_some(&source.id);
                message.id = received_id;
            }
            Err(e) => return Err(unread(e)),
        }
        let id = message.id.clone();
        message.timestamp = Timestamp(message.timestamp.0.saturating_sub(older_by));
        let payload = match own {
            Some(stamp) => StoredMessagePayload::own_commit_wire(message, stamp),
            None => StoredMessagePayload::openmls_wire(message),
        };
        store
            .put_message(&MessageRecord {
                id,
                group_id: source.group_id.clone(),
                epoch: epoch.map_or(source.epoch, EpochId),
                state,
                payload: payload.encode().map_err(|_| not_opened())?,
                deferred_peel: None,
            })
            .map_err(unread)?;
        arrived_as.map_or(Ok(()), |event| {
            store
                .put_processed_transport_id(&source.group_id, event)
                .map_err(unread)
        })
    }

    /// `sealed`, a location of `group` signed at this device's current epoch,
    /// signed again with the clear header of its inner message naming
    /// `inner_epoch`: what a member can make a peer keep in its uncapped
    /// buffer (Security Rule 12). Nothing is stored or sent.
    ///
    /// The outer layer is sealed under the same epoch key by the peeler the
    /// session seals with, so under a key and nonce of its own (Security
    /// Rules 2 and 11), and keeps the location's date and expiration.
    ///
    /// # Errors
    ///
    /// When no hold can be taken, or `sealed` does not open at this device's
    /// epoch.
    pub async fn forge_future_epoch_for_test(
        &self,
        group: &GroupId,
        sealed: &Event,
        inner_epoch: u64,
    ) -> Result<Event> {
        let ctx = {
            let (epoch, secret) = self
                .host()
                .reading()
                .await
                .map_err(|Held| CircleError::EngineHeld)?
                .group_secret_for_test(group)
                .map_err(seam)?
                .ok_or_else(|| seam("the circle has no group secret"))?;
            let route = self.nostr_group_id_for(group).map(|id| id.to_vec());
            GroupContextSnapshot::new(
                epoch,
                HashMap::from([(
                    DEFAULT_EXPORTER_LABEL.to_owned(),
                    secret.as_slice().to_vec(),
                )]),
                route,
            )
        };
        let unopened = || seam("the event does not open at this epoch");
        let peeler = RetentionBoundPeeler::default();
        let message = event_to_transport_message(sealed).map_err(|_| unopened())?;
        let prepared = peeler
            .prepare_group_message(&message)
            .map_err(|_| unopened())?;
        let opened = peeler
            .peel_group_message(&prepared, &ctx)
            .map_err(|_| unopened())?;
        let PeeledContent::MlsMessage { bytes: mut inner } = opened.content else {
            return Err(unopened());
        };
        name_epoch(&mut inner, inner_epoch).ok_or_else(unopened)?;
        let sent_at = sealed.created_at.as_secs();
        let kept_for = sealed
            .tags
            .expiration()
            .map(|ends| ends.as_secs().saturating_sub(sent_at));
        let wrapped = peeler
            .wrap_group_message_with_metadata(
                &EncryptedPayload {
                    ciphertext: inner,
                    aad: Vec::new(),
                },
                &ctx,
                &GroupMessageMetadata::application(sent_at, kept_for),
            )
            .map_err(|_| unopened())?;
        signed(&wrapped).ok_or_else(unopened)
    }
}

/// Writes `epoch` over the clear epoch of the serialized `PrivateMessage`
/// `wire`; `None`, with nothing written, when it is not one.
///
/// RFC 9420 §6: `version(u16) || wire_format(u16) || group_id<V> ||
/// epoch(u64)`, a `PrivateMessage` being wire format 2.
fn name_epoch(wire: &mut [u8], epoch: u64) -> Option<()> {
    const GROUP_ID: usize = 4;
    if wire.get(2..GROUP_ID)? != [0, 2] {
        return None;
    }
    // RFC 9420 §2.1.2: the first byte's high two bits give the length's own
    // length. A group id never needs the 8-byte form.
    let first = *wire.get(GROUP_ID)?;
    let width = 1_usize << (first >> 6);
    if width > 4 {
        return None;
    }
    let id_len = wire
        .get(GROUP_ID + 1..GROUP_ID + width)?
        .iter()
        .fold(usize::from(first & 0x3f), |len, byte| {
            (len << 8) | usize::from(*byte)
        });
    let at = GROUP_ID + width + id_len;
    wire.get_mut(at..at + 8)?
        .copy_from_slice(&epoch.to_be_bytes());
    Some(())
}

#[cfg(test)]
mod tests;
