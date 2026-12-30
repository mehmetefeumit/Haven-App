//! The user's own kind-30443 `KeyPackage` as its relays serve it, and the
//! validation and ranking of another account's.
//!
//! MDK's runtime owns the package's lifecycle — it mints, signs once,
//! publishes, replaces, and deletes superseded private material — through
//! Haven's publisher (`crate::nostr::mls::HavenKeyPackagePublisher`). What
//! the runtime cannot see is what the relays serve. The maintenance tick
//! reads the account's own `KeyPackage` relays, and [`classify_own_slot`]
//! turns that read into what the runtime acts on
//! (`crate::nostr::mls::SlotRead`, handed to `Drive::note_own_slot_read`):
//!
//! * a slot for a store that has none, only from a read a relay answered;
//! * the relays whose read finished with nothing in the slot (`empty`);
//! * the relays that serve an older publication of this account (`stale`);
//! * this account's publications in the slot this device did not make
//!   (`foreign`).
//!
//! [`KpMaintenanceOutcome::of_tick`] reports the tick in counts only.
//!
//! # One slot
//!
//! Kind 30443 is NIP-33 addressable: `(kind, pubkey, d)` is the coordinate a
//! peer caches, and every replacement reuses it (`transports/nostr.md`). A
//! store is given its slot once: the slot this account's pre-migration self
//! published into ([`find_adoptable_kp_slot`]), else a fresh one. A slot
//! another live client of the account publishes into is never taken: a slot
//! belongs to the client that minted its `d` (`transports/nostr.md:310-314`),
//! and two clients writing one slot replace each other's package for ever.
//!
//! # Which publication a relay serves
//!
//! A relay keeps the newest event of a slot, the lower id on a `created_at`
//! tie (NIP-01), so each relay's answer is judged by that one event
//! ([`slot_winner`]). The own-relay board ([`super::own_board`]) judges a
//! relay by the same event and the same rule ([`InSlot`]).

use std::collections::{BTreeMap, HashMap};

use nostr::prelude::{Event, EventId, Kind, PublicKey};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use cgka_traits::app_components::PRIVATE_USE_APP_COMPONENT_ID_START;
use cgka_traits::engine::KeyPackage;
use cgka_traits::group::ProtocolProfile;
use cgka_traits::{MessageId, Timestamp, TransportEndpoint};
use marmot_session::ForeignSlotPublication;

use crate::nostr::mls::{is_conformant_slot_id, mint_slot_id, KeyPackageState, SlotRead};
use crate::nostr::NostrError;
use crate::relay::clock_skew::DeviceClockComplaint;
use crate::relay::RelayFetchOutcome;

/// The Marmot `KeyPackage` event kind (NIP-33 addressable).
pub const KIND_MARMOT_KEY_PACKAGE: u16 = 30443;

/// The NIP-33 slot tag of a kind-30443.
const D_TAG: &str = "d";

/// Whether a kind-30443's package carries the pre-migration (Legacy, MDK
/// v0.9.x) account-identity proof.
///
/// MDK derives the profile from the leaf's proof
/// (`account_identity_proof.rs:317-361`) and accepts a declared profile only
/// when it matches. A Haven install that published such a package is this
/// account's pre-reset self — no Current-profile client mints one, and none
/// can open it.
#[must_use]
pub fn kp_event_is_pre_migration(event: &nostr::prelude::Event) -> bool {
    BASE64.decode(&event.content).is_ok_and(|bytes| {
        cgka_engine::key_package_metadata(
            &KeyPackage::new(bytes).with_protocol_profile(ProtocolProfile::Legacy),
        )
        .is_ok_and(|meta| meta.protocol_profile == ProtocolProfile::Legacy)
    })
}

/// The engine's [`KeyPackage`] a kind-30443 carries.
///
/// Its base64 content, as a Current-profile package naming the event it came
/// from, so a Welcome can reference it. Nothing is validated here
/// ([`KeyPackageCandidate::validate`] is).
///
/// # Errors
///
/// [`NostrError::InvalidEvent`], in fixed text, when the content is not
/// base64.
pub fn key_package_from_event(event: &Event) -> Result<KeyPackage, NostrError> {
    let bytes = BASE64
        .decode(event.content.as_bytes())
        .map_err(|_| NostrError::InvalidEvent("key package content is not base64".to_owned()))?;
    let source = MessageId::new(event.id.to_bytes().to_vec());
    Ok(KeyPackage::with_source_event_id(bytes, source)
        .with_protocol_profile(ProtocolProfile::Current))
}

/// A fetched kind-30443 an inviter may rank: it passed every check Marmot
/// requires before selection (`foundation/key-packages.md:65-75,119-129`).
#[derive(Clone)]
pub(crate) struct KeyPackageCandidate {
    /// The event, as fetched.
    pub(crate) event: nostr::prelude::Event,
    /// The package it carries, for the target's admission rule.
    pub(crate) key_package: KeyPackage,
    last_resort: bool,
    /// Lowercase hex of the decoded `KeyPackageRef`.
    key_package_ref: String,
    /// The event carries a `client` tag: another app published it.
    client_tagged: bool,
}

impl KeyPackageCandidate {
    /// Validates a fetched kind-30443 of `account` the way MDK's receive side
    /// does (`marmot-app/src/key_package_records.rs:367-455`, which Haven
    /// cannot call — `docs/MDK_UPSTREAM_TRACKER.md` T-30443-VALIDATE): the
    /// package decodes as a current, unexpired Current-profile `KeyPackage`
    /// whose credential is its author, `i` is its decoded ref, and each
    /// capability tag equals, exactly and without repeats, what the package
    /// decodes to. Every one of the seven tags appears exactly once
    /// (`transports/nostr.md:63-65`).
    pub(crate) fn validate(
        event: &nostr::prelude::Event,
        account: &nostr::prelude::PublicKey,
    ) -> Option<Self> {
        if event.kind != Kind::Custom(KIND_MARMOT_KEY_PACKAGE) || event.pubkey != *account {
            return None;
        }
        let key_package = key_package_from_event(event).ok()?;
        let meta = cgka_engine::key_package::key_package_metadata(&key_package).ok()?;
        let last_resort =
            cgka_engine::key_package::is_last_resort_key_package(&key_package).ok()?;
        let hex_ids = |ids: &mut dyn Iterator<Item = u16>| -> Vec<String> {
            let mut ids: Vec<String> = ids.map(|id| format!("0x{id:04x}")).collect();
            ids.sort_unstable();
            ids
        };
        let list = |name: &str| -> Option<Vec<String>> {
            let mut values = only_tag(event, name)?.to_vec();
            values.sort_unstable();
            Some(values)
        };
        let valid = meta.credential_identity_hex == account.to_hex()
            && only_tag(event, D_TAG).is_some_and(|d| d.len() == 1 && !d[0].is_empty())
            && only_tag(event, "mls_protocol_version") == Some(&["1.0".to_owned()][..])
            && only_tag(event, "i") == Some(std::slice::from_ref(&meta.key_package_ref_hex))
            && only_tag(event, "mls_ciphersuite")
                == Some(&[format!("0x{:04x}", meta.ciphersuite)][..])
            && list("mls_extensions") == Some(hex_ids(&mut meta.mls_extensions.iter().copied()))
            && list("mls_proposals") == Some(hex_ids(&mut meta.mls_proposals.iter().copied()))
            && list("app_components")
                == Some(hex_ids(
                    &mut meta
                        .app_components
                        .iter()
                        .copied()
                        .filter(|id| *id >= PRIVATE_USE_APP_COMPONENT_ID_START),
                ));
        let client_tagged = event.tags.iter().any(|tag| {
            tag.as_slice().first().map(String::as_str) == Some(transport_nostr_adapter::CLIENT_TAG)
        });
        valid.then(|| Self {
            event: event.clone(),
            key_package,
            last_resort,
            key_package_ref: meta.key_package_ref_hex,
            client_tagged,
        })
    }

    /// The selection order between two admissible candidates of different
    /// slots. `Greater` is preferred.
    ///
    /// First, a package published WITHOUT a `client` tag before one with it.
    /// Haven publishes none (the tag would name the app on a public event),
    /// so a tagged package belongs to another app on the same account, and a
    /// Welcome built on it reaches that app: Haven shows the invitation and
    /// can never open it. This tier is Haven's own, ahead of the spec's order;
    /// MDK ranks by the same self-asserted label, also ahead of freshness
    /// (`marmot-app/src/key_package_records.rs:125-156,214-237`). It only
    /// orders packages that already passed admission and never revives an
    /// inadmissible one (`docs/MDK_UPSTREAM_TRACKER.md` T-KP-CLIENT-RANK).
    ///
    /// Then the spec's order: a non-last-resort package, then the more
    /// recently published, then the lower decoded `KeyPackageRef`
    /// (`foundation/key-packages.md:68-70`, `transports/nostr.md:316-318`).
    pub(crate) fn rank(&self, other: &Self) -> std::cmp::Ordering {
        other
            .client_tagged
            .cmp(&self.client_tagged)
            .then_with(|| other.last_resort.cmp(&self.last_resort))
            .then_with(|| self.event.created_at.cmp(&other.event.created_at))
            .then_with(|| other.key_package_ref.cmp(&self.key_package_ref))
    }
}

/// The values of the one tag named `name`, or `None` when the event carries
/// none or more than one.
fn only_tag<'a>(event: &'a nostr::prelude::Event, name: &str) -> Option<&'a [String]> {
    let mut tags = event
        .tags
        .iter()
        .map(nostr::prelude::Tag::as_slice)
        .filter(|tag| tag.first().map(String::as_str) == Some(name));
    let tag = tags.next()?;
    tags.next().is_none().then(|| &tag[1..])
}

/// Whether `event` is a kind-30443 of `account` carrying a pre-migration
/// (Legacy) package of that account: a peer who has not updated yet.
pub(crate) fn is_pre_migration_key_package_of(
    event: &nostr::prelude::Event,
    account: &nostr::prelude::PublicKey,
) -> bool {
    event.kind == Kind::Custom(KIND_MARMOT_KEY_PACKAGE)
        && event.pubkey == *account
        && BASE64.decode(&event.content).is_ok_and(|bytes| {
            cgka_engine::key_package_metadata(
                &KeyPackage::new(bytes).with_protocol_profile(ProtocolProfile::Legacy),
            )
            .is_ok_and(|meta| {
                meta.protocol_profile == ProtocolProfile::Legacy
                    && meta.credential_identity_hex == account.to_hex()
            })
        })
}

/// Reads a kind-30443's NIP-33 `d` tag value — the addressable slot id.
///
/// A `d` is a public Nostr identifier, but it is a per-account coordinate:
/// never log one (Security Rule 15).
#[must_use]
pub fn kp_event_d_tag(event: &nostr::prelude::Event) -> Option<String> {
    event.tags.iter().find_map(|t| {
        let s = t.as_slice();
        (s.len() >= 2 && s[0] == D_TAG).then(|| s[1].clone())
    })
}

/// The slot a store with none is given from `events`.
///
/// `events` are this account's own kind-30443s as its relays served them; the
/// slot is the byte-least conformant one in which every publication carries
/// the pre-migration proof ([`kp_event_is_pre_migration`]), i.e. one only this
/// account's pre-reset self published into. `None` when there is none; the
/// store then gets a fresh slot.
///
/// A slot holding any Current-profile publication is another live client's,
/// or this account's on another device, and is never taken.
#[must_use]
pub fn find_adoptable_kp_slot<'a>(events: impl IntoIterator<Item = &'a Event>) -> Option<String> {
    let mut slots: BTreeMap<String, bool> = BTreeMap::new();
    for event in events {
        if let Some(slot) = kp_event_d_tag(event).filter(|slot| is_conformant_slot_id(slot)) {
            *slots.entry(slot).or_insert(true) &= kp_event_is_pre_migration(event);
        }
    }
    slots
        .into_iter()
        .find_map(|(slot, pre_migration)| pre_migration.then_some(slot))
}

/// The publication a relay serving `events` serves in `slot`: of this
/// account's kind-30443s there, the newest, the lower id on a tie (NIP-01).
fn slot_winner<'a>(
    events: impl IntoIterator<Item = &'a Event>,
    own: &PublicKey,
    slot: &str,
) -> Option<&'a Event> {
    events
        .into_iter()
        .filter(|event| {
            event.pubkey == *own
                && event.kind == Kind::Custom(KIND_MARMOT_KEY_PACKAGE)
                && kp_event_d_tag(event).as_deref() == Some(slot)
        })
        .min_by_key(|event| (std::cmp::Reverse(event.created_at), event.id))
}

/// What a relay's publication in the slot is to this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InSlot {
    /// The current publication, or one this device holds that is not older.
    Current,
    /// A publication the current one supersedes.
    Older,
    /// A publication this device did not make that the current one does not
    /// supersede.
    Foreign,
}

impl InSlot {
    /// `winner`, judged against `state`.
    fn of(winner: &Event, state: &KeyPackageState) -> Self {
        let winner_at = winner.created_at.as_secs();
        if let Some((current, current_at)) = state.current {
            if winner.id == current {
                return Self::Current;
            }
            if supersedes((current_at, current), (winner_at, winner.id)) {
                return Self::Older;
            }
        }
        if state.held.contains(&winner.id) {
            Self::Current
        } else {
            Self::Foreign
        }
    }
}

/// Whether a relay keeping one event of a slot keeps `a` over `b`.
fn supersedes(a: (u64, EventId), b: (u64, EventId)) -> bool {
    a.0 > b.0 || (a.0 == b.0 && a.1 < b.1)
}

/// How a relay serving `mine`, this account's kind-30443s, serves `state`'s
/// slot: `None` when it serves nothing there.
pub(super) fn in_slot(mine: &[&Event], own: &PublicKey, state: &KeyPackageState) -> Option<InSlot> {
    let slot = state.slot.as_deref()?;
    slot_winner(mine.iter().copied(), own, slot).map(|winner| InSlot::of(winner, state))
}

/// What the account's own `KeyPackage` relays were found serving, as the
/// runtime acts on it (MAINTENANCE K-3).
///
/// `answers` is one read per own relay, of this account's kind-30443s, and
/// `state` the device's [`KeyPackageState`] when the read was made. A relay
/// answered when its read finished ([`RelayFetchOutcome::drained`]):
///
/// * `provision` — only for a store with no slot, and only when a relay
///   answered: [`find_adoptable_kp_slot`] over every relay's events, else a
///   fresh slot. Nothing below is judged without a slot.
/// * `empty` — relays that answered and serve nothing in the slot. The
///   runtime acts only on those that took the current publication.
/// * `stale` — relays that answered and serve a publication the current one
///   supersedes.
/// * `foreign` — what any relay serves in the slot that this device did not
///   make (not the current publication, none it holds) and that the current
///   one does not supersede; each once, however many relays serve it.
///
/// A relay is named by its `relay_url`, so the read must be of the relays
/// the publication targets, spelled as they are. Pure; logs nothing.
#[must_use]
pub fn classify_own_slot(
    answers: &[RelayFetchOutcome],
    own: &PublicKey,
    state: &KeyPackageState,
) -> SlotRead {
    let answered = answers.iter().any(|answer| answer.drained);
    let provision = (state.slot.is_none() && answered).then(|| {
        let events = answers
            .iter()
            .flat_map(|answer| &answer.events)
            .filter(|event| {
                event.pubkey == *own && event.kind == Kind::Custom(KIND_MARMOT_KEY_PACKAGE)
            });
        find_adoptable_kp_slot(events).unwrap_or_else(mint_slot_id)
    });
    let state = KeyPackageState {
        slot: state.slot.clone().or_else(|| provision.clone()),
        ..state.clone()
    };
    let mut read = SlotRead {
        provision,
        ..SlotRead::default()
    };
    let Some(slot) = state.slot.as_deref() else {
        return read;
    };
    for answer in answers {
        let endpoint = || TransportEndpoint(answer.relay_url.clone());
        let Some(winner) = slot_winner(&answer.events, own, slot) else {
            if answer.drained {
                read.empty.push(endpoint());
            }
            continue;
        };
        match InSlot::of(winner, &state) {
            InSlot::Current => {}
            InSlot::Older => {
                if answer.drained {
                    read.stale.push(endpoint());
                }
            }
            InSlot::Foreign => {
                let event_id = MessageId::new(winner.id.to_bytes().to_vec());
                if !read.foreign.iter().any(|seen| seen.event_id == event_id) {
                    read.foreign.push(ForeignSlotPublication {
                        event_id,
                        created_at: Timestamp(winner.created_at.as_secs()),
                    });
                }
            }
        }
    }
    read
}

/// What a `KeyPackage` maintenance tick changed.
///
/// Fieldless (Copy) and payload-free — no `d`, url, hex, or group id — so its
/// derived `Debug` cannot leak (Security Rule 15).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KpMaintenanceAction {
    /// No relay took anything new and the slot was already kept.
    #[default]
    AlreadyHealthy,
    /// The store was given its slot this tick; nothing was acknowledged.
    SeededD,
    /// The device's first publication was acknowledged, or a relay took the
    /// current one it had not held.
    RepublishedStableD,
    /// Never produced; the bridge drops it at its next regeneration.
    RepublishedFreshD,
    /// A relay acknowledged a publication replacing the current one.
    RotatedExpiringMaterial,
    /// Never produced; the bridge drops it at its next regeneration.
    RotatedUnreadableLifetime,
    /// Nothing was probed or published: the storage-reset notice has not been
    /// acknowledged, and a `KeyPackage` is discoverable only through the NIP-65
    /// list that waits for it (`crate::storage_reset`).
    AwaitingResetAcknowledgement,
}

/// Presence-only tally of a `KeyPackage` maintenance tick.
///
/// The action and the clock's word are fieldless enums and the remaining fields
/// are counts and flags — no urls, hex,
/// `d` values, or group ids — so the derived `Debug` is leak-free by
/// construction (Security Rule 15). This is the shape the FFI folds ticks into
/// and returns to Dart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KpMaintenanceOutcome {
    /// What the tick changed, read off what relays acknowledged.
    pub action: KpMaintenanceAction,
    /// Relays the read found serving the current publication.
    pub canonical_on_relays: usize,
    /// Own `KeyPackage` relays this tick TARGETED — the account's configured
    /// NIP-65 set after dedup, counted before any of them is contacted.
    ///
    /// This is the field that separates two situations the rest of the outcome
    /// reports identically, and whose remedies are opposite:
    ///
    /// * `relays_targeted == 0` — the account has **no `KeyPackage` relays
    ///   configured**. Nothing to retry; the user must add one.
    /// * `relays_targeted > 0` **and** `responders_probed == 0` — every
    ///   configured relay was **unreachable this tick**. Transient; retry.
    pub relays_targeted: usize,
    /// Responding own relays probed this tick (non-responders excluded).
    pub responders_probed: usize,
    /// Relays that acknowledged a publication of the current package this
    /// tick ([`Self::took`]).
    pub relays_healed: usize,
    /// Reads a reachable relay did not finish.
    pub relay_errors: usize,
    /// Whether the last package a relay took has ended and no relay has
    /// acknowledged another: MDK's record names its publication and holds neither
    /// it nor its key (tracker `T-KP-ENDED`). So at every tick while that
    /// lasts, whichever hold deleted the key; never where nothing was ever
    /// published.
    pub expired_init_key_purged: bool,
    /// Whether this tick completed the one-time retirement of a malformed
    /// slot. [`Self::of_tick`] never sets it.
    pub retired_malformed_slot: bool,
    /// Whether, after this tick, a relay has acknowledged the current
    /// publication, this device still holds its private material, and this
    /// tick read a relay serving it or saw one take it.
    pub published_current: bool,
    /// What the relays that refused a publication this tick said about this
    /// device's clock, where no relay has ever accepted that publication
    /// ([`Self::with_clocks`]).
    pub clock_rejected: Option<DeviceClockComplaint>,
}

impl KpMaintenanceOutcome {
    /// The outcome of a tick that read and published nothing.
    ///
    /// `relays_targeted` must be the configured own-relay count, so the caller
    /// can still tell "nothing configured" from "nothing reachable" (see
    /// [`Self::relays_targeted`]).
    #[must_use]
    pub const fn no_op(canonical_on_relays: usize, relays_targeted: usize) -> Self {
        Self {
            action: KpMaintenanceAction::AlreadyHealthy,
            canonical_on_relays,
            relays_targeted,
            responders_probed: 0,
            relays_healed: 0,
            relay_errors: 0,
            expired_init_key_purged: false,
            retired_malformed_slot: false,
            published_current: false,
            clock_rejected: None,
        }
    }

    /// This, with what refusals of the tick's publications said about this
    /// device's clock (`clocks`), but for one a relay has accepted, at this
    /// tick or an earlier one: the acceptance says the stamp is good.
    pub(crate) fn with_clocks(
        self,
        clocks: HashMap<EventId, DeviceClockComplaint>,
        before: &KeyPackageState,
        after: &KeyPackageState,
    ) -> Self {
        // MDK makes a publication current only once a relay took it.
        // `accepted` cannot say so: MDK takes a relay's acceptance back when
        // that relay no longer serves the event, which leaves its stamp good.
        let taken = [before.current, after.current];
        let clock_rejected = clocks
            .into_iter()
            .filter(|(publication, _)| !taken.iter().flatten().any(|(id, _)| id == publication))
            .map(|(_, complaint)| complaint)
            .reduce(DeviceClockComplaint::merge);
        Self {
            clock_rejected,
            ..self
        }
    }

    fn replaced(before: &KeyPackageState, after: &KeyPackageState) -> bool {
        after.current.is_some() && after.current != before.current
    }

    /// The relays that acknowledged the current package between `before` and
    /// `after`: every one that took it when it became current, else those
    /// `before` does not name.
    pub(crate) fn took<'a>(
        before: &'a KeyPackageState,
        after: &'a KeyPackageState,
    ) -> impl Iterator<Item = &'a TransportEndpoint> {
        let replaced = Self::replaced(before, after);
        after
            .accepted
            .iter()
            .filter(move |relay| replaced || !before.accepted.contains(relay))
    }

    /// The outcome of a tick that read `answers` (one per own relay) with
    /// the device at `before`, and left it at `after`, but for the clock's
    /// word ([`Self::with_clocks`]), which neither says. Pure.
    #[must_use]
    pub fn of_tick(
        answers: &[RelayFetchOutcome],
        before: &KeyPackageState,
        after: &KeyPackageState,
    ) -> Self {
        let replaced = Self::replaced(before, after);
        let relays_healed = Self::took(before, after).count();
        let action = if replaced && before.current.is_some() {
            KpMaintenanceAction::RotatedExpiringMaterial
        } else if relays_healed > 0 {
            KpMaintenanceAction::RepublishedStableD
        } else if before.slot.is_none() && after.slot.is_some() {
            KpMaintenanceAction::SeededD
        } else {
            KpMaintenanceAction::AlreadyHealthy
        };
        let canonical_on_relays = before.current.map_or(0, |(current, _)| {
            answers
                .iter()
                .filter(|answer| answer.events.iter().any(|event| event.id == current))
                .count()
        });
        let current_is_held = after
            .current
            .map(|(current, _)| after.held.contains(&current));
        Self {
            action,
            canonical_on_relays,
            relays_targeted: answers.len(),
            responders_probed: answers.iter().filter(|answer| answer.responded).count(),
            relays_healed,
            relay_errors: answers
                .iter()
                .filter(|answer| answer.responded && !answer.drained)
                .count(),
            expired_init_key_purged: current_is_held == Some(false),
            retired_malformed_slot: false,
            published_current: current_is_held == Some(true)
                && !after.accepted.is_empty()
                && (relays_healed > 0 || canonical_on_relays > 0),
            clock_rejected: None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use nostr::event::FinalizeEvent;
    use nostr::prelude::{EventBuilder, Keys, Tag};

    use super::*;
    use crate::nostr::mls::host_tests::Party;
    use crate::nostr::mls::{build_kp_maintenance_events, HavenIdentityProofSigner};

    const A: &str = "wss://a.example.com";
    const B: &str = "wss://b.example.com";
    const C: &str = "wss://c.example.com";
    const D: &str = "wss://d.example.com";

    fn slot(seed: u8) -> String {
        hex::encode([seed; 32])
    }

    /// A kind 30443 of `keys` in `slot` at `at`, distinct from every other one
    /// built; its content carries no pre-migration proof.
    fn kp(keys: &Keys, slot: &str, at: u64) -> Event {
        EventBuilder::new(Kind::Custom(KIND_MARMOT_KEY_PACKAGE), mint_slot_id())
            .tags([Tag::identifier(slot)])
            .custom_created_at(nostr::prelude::Timestamp::from_secs(at))
            .finalize(keys)
            .expect("a locally built event signs")
    }

    /// A kind 30443 of `keys` in `slot` carrying a package whose leaf binds
    /// the account with the pre-migration proof extension (0xF2F1), built the
    /// way a v0.9.x engine did.
    pub fn pre_migration_kp(keys: &Keys, slot: &str, at: u64) -> Event {
        use openmls::prelude::tls_codec::Serialize as _;
        use openmls::prelude::{
            BasicCredential, Capabilities, Ciphersuite, CredentialType, CredentialWithKey,
            ExtensionType, Extensions, KeyPackage as MlsKeyPackage, MlsMessageOut,
        };

        let ciphersuite = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
        let provider = openmls_rust_crypto::OpenMlsRustCrypto::default();
        let signer =
            openmls_basic_credential::SignatureKeyPair::new(ciphersuite.signature_algorithm())
                .expect("signer");
        let account = keys.public_key().to_bytes();
        let proof = cgka_engine::account_identity_proof::account_identity_proof_extension(
            &account,
            signer.public(),
            ciphersuite,
            ciphersuite.signature_algorithm(),
            &HavenIdentityProofSigner::new(keys),
        )
        .expect("legacy proof");
        let bundle = MlsKeyPackage::builder()
            .leaf_node_capabilities(Capabilities::new(
                None,
                Some(&[ciphersuite]),
                Some(&[ExtensionType::Unknown(0xF2F1)]),
                None,
                Some(&[CredentialType::Basic]),
            ))
            .leaf_node_extensions(Extensions::single(proof).expect("one extension"))
            .build(
                ciphersuite,
                &provider,
                &signer,
                CredentialWithKey {
                    credential: BasicCredential::new(account.to_vec()).into(),
                    signature_key: signer.public().into(),
                },
            )
            .expect("legacy key package");
        let message: MlsMessageOut = bundle.key_package().clone().into();
        let bytes = message.tls_serialize_detached().expect("serialize");
        let event = EventBuilder::new(Kind::Custom(KIND_MARMOT_KEY_PACKAGE), BASE64.encode(bytes))
            .tags([Tag::identifier(slot)])
            .custom_created_at(nostr::prelude::Timestamp::from_secs(at))
            .finalize(keys)
            .expect("sign");
        assert!(kp_event_is_pre_migration(&event), "the fixture is real");
        event
    }

    fn answered(relay: &str, events: Vec<Event>) -> RelayFetchOutcome {
        RelayFetchOutcome {
            relay_url: relay.to_owned(),
            responded: true,
            drained: true,
            refused: false,
            events,
        }
    }

    /// A read the relay did not finish: cut off, or ended by a `CLOSED`.
    fn unfinished(relay: &str, events: Vec<Event>) -> RelayFetchOutcome {
        RelayFetchOutcome {
            drained: false,
            ..answered(relay, events)
        }
    }

    fn unreached(relay: &str) -> RelayFetchOutcome {
        RelayFetchOutcome {
            responded: false,
            ..unfinished(relay, Vec::new())
        }
    }

    fn endpoints(relays: &[&str]) -> Vec<TransportEndpoint> {
        relays
            .iter()
            .map(|relay| TransportEndpoint((*relay).to_owned()))
            .collect()
    }

    fn state(slot: &str, current: Option<&Event>, held: &[&Event]) -> KeyPackageState {
        KeyPackageState {
            slot: Some(slot.to_owned()),
            current: current.map(|event| (event.id, event.created_at.as_secs())),
            accepted: Vec::new(),
            unacknowledged: Vec::new(),
            held: held.iter().map(|event| event.id).collect(),
        }
    }

    fn foreign(event: &Event) -> ForeignSlotPublication {
        ForeignSlotPublication {
            event_id: MessageId::new(event.id.to_bytes().to_vec()),
            created_at: Timestamp(event.created_at.as_secs()),
        }
    }

    fn assert_nothing(read: &SlotRead) {
        assert!(
            read.empty.is_empty() && read.stale.is_empty() && read.foreign.is_empty(),
            "{read:?}",
        );
    }

    // ── The slot a store is given ────────────────────────────────────────────

    #[test]
    fn no_relay_answered_provisions_nothing() {
        let own = Keys::generate();
        let served = kp(&own, &slot(1), 10);
        for answers in [
            vec![],
            vec![unreached(A)],
            vec![unreached(A), unfinished(B, vec![served])],
        ] {
            let read = classify_own_slot(&answers, &own.public_key(), &KeyPackageState::default());
            assert_eq!(read.provision, None);
            assert_nothing(&read);
        }
    }

    #[test]
    fn a_store_with_no_slot_is_given_a_fresh_one_once_a_relay_answered() {
        let own = Keys::generate();
        // The account's Current-profile package in a slot of its own: another
        // live client's, never taken.
        let another_clients = kp(&own, &slot(9), 10);
        let answers = [
            answered(A, vec![another_clients]),
            unreached(B),
            unfinished(C, vec![]),
        ];
        let read = classify_own_slot(&answers, &own.public_key(), &KeyPackageState::default());
        let given = read.provision.expect("a slot");
        assert!(is_conformant_slot_id(&given));
        assert_ne!(given, slot(9));
        assert_eq!(read.empty, endpoints(&[A]), "judged in the slot given");
        assert!(read.stale.is_empty() && read.foreign.is_empty());

        let again = classify_own_slot(&answers, &own.public_key(), &KeyPackageState::default());
        assert_ne!(again.provision, Some(given), "fresh, never derived");
    }

    #[test]
    fn a_store_with_a_slot_is_never_given_another() {
        let own = Keys::generate();
        let current = kp(&own, &slot(1), 1_000);
        let answers = [answered(A, vec![current.clone()]), answered(B, vec![])];
        let read = classify_own_slot(
            &answers,
            &own.public_key(),
            &state(&slot(1), Some(&current), &[&current]),
        );
        assert_eq!(read.provision, None);
        assert_eq!(read.empty, endpoints(&[B]));
    }

    #[test]
    fn only_a_slot_this_accounts_pre_migration_self_published_into_is_adopted() {
        let own = Keys::generate();
        let malformed = hex::encode([0x05; 16]);
        let mixed = slot(0x11);
        let adoptable = slot(0x22);
        let later = slot(0x33);
        let in_adoptable = pre_migration_kp(&own, &adoptable, 20);
        let answers = [
            // Byte-least, but not the slot shape: never adopted.
            answered(A, vec![pre_migration_kp(&own, &malformed, 10)]),
            // A Current-profile publication beside a pre-migration one: a
            // live client writes there.
            answered(
                B,
                vec![
                    pre_migration_kp(&own, &mixed, 10),
                    kp(&own, &mixed, 30),
                    pre_migration_kp(&own, &later, 10),
                ],
            ),
            unfinished(C, vec![pre_migration_kp(&own, &adoptable, 10)]),
            answered(D, vec![in_adoptable.clone()]),
        ];
        let read = classify_own_slot(&answers, &own.public_key(), &KeyPackageState::default());
        assert_eq!(read.provision.as_deref(), Some(adoptable.as_str()));
        // What is there is this device's to replace, and is not older than a
        // current publication it has none of.
        assert_eq!(read.foreign.len(), 2);
        assert!(read.foreign.contains(&foreign(&in_adoptable)));
        assert_eq!(read.empty, endpoints(&[A, B]));
        assert!(read.stale.is_empty());

        // Another author's package in that slot counts for nothing.
        let other = Keys::generate();
        let answers = [answered(A, vec![pre_migration_kp(&other, &adoptable, 10)])];
        let read = classify_own_slot(&answers, &own.public_key(), &KeyPackageState::default());
        assert_ne!(read.provision.as_deref(), Some(adoptable.as_str()));
    }

    // ── Empty, stale and foreign ─────────────────────────────────────────────

    #[test]
    fn a_relay_whose_read_finished_with_nothing_in_the_slot_is_empty() {
        let (own, other) = (Keys::generate(), Keys::generate());
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let answers = [
            answered(A, vec![kp(&own, &slot(2), 2_000)]),
            unfinished(B, vec![]),
            answered(C, vec![]),
            answered(D, vec![kp(&other, &s, 2_000)]),
            unreached("wss://e.example.com"),
        ];
        let read = classify_own_slot(
            &answers,
            &own.public_key(),
            &state(&s, Some(&current), &[&current]),
        );
        assert_eq!(read.empty, endpoints(&[A, C, D]));
        assert!(read.stale.is_empty() && read.foreign.is_empty());
    }

    #[test]
    fn a_relay_whose_read_finished_with_an_older_publication_is_stale() {
        let (own, other_device_key) = (Keys::generate(), Keys::generate());
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let retained = kp(&own, &s, 500);
        let not_made_here = kp(&own, &s, 400);
        let answers = [
            answered(A, vec![retained.clone()]),
            answered(B, vec![not_made_here]),
            unfinished(C, vec![retained.clone()]),
            answered(D, vec![kp(&other_device_key, &s, 2_000), retained.clone()]),
        ];
        let read = classify_own_slot(
            &answers,
            &own.public_key(),
            &state(&s, Some(&current), &[&current, &retained]),
        );
        assert_eq!(read.stale, endpoints(&[A, B, D]));
        assert!(read.empty.is_empty() && read.foreign.is_empty());
    }

    #[test]
    fn the_current_publication_or_a_newer_one_this_device_holds_is_left_alone() {
        let own = Keys::generate();
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let replacement = kp(&own, &s, 2_000);
        let not_made_here = kp(&own, &s, 300);
        let answers = [
            answered(A, vec![current.clone()]),
            answered(B, vec![replacement.clone()]),
            // The relay keeps the newest: the current one.
            answered(C, vec![not_made_here, current.clone()]),
        ];
        let read = classify_own_slot(
            &answers,
            &own.public_key(),
            &state(&s, Some(&current), &[&current, &replacement]),
        );
        assert_nothing(&read);
    }

    #[test]
    fn a_publication_this_device_did_not_make_is_foreign_once() {
        let own = Keys::generate();
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let not_made_here = kp(&own, &s, 2_000);
        let answers = [
            answered(A, vec![not_made_here.clone(), current.clone()]),
            // A relay that cut its answer still served it.
            unfinished(B, vec![not_made_here.clone()]),
            answered(C, vec![current.clone()]),
        ];
        let read = classify_own_slot(
            &answers,
            &own.public_key(),
            &state(&s, Some(&current), &[&current]),
        );
        assert_eq!(read.foreign, [foreign(&not_made_here)]);
        assert!(read.empty.is_empty() && read.stale.is_empty());

        // With no current publication, whatever is there and not held.
        let read = classify_own_slot(
            &[answered(A, vec![current.clone()])],
            &own.public_key(),
            &state(&s, None, &[]),
        );
        assert_eq!(read.foreign, [foreign(&current)]);
    }

    #[test]
    fn a_tie_goes_to_the_lower_id() {
        let own = Keys::generate();
        let s = slot(1);
        let (first, second) = (kp(&own, &s, 1_000), kp(&own, &s, 1_000));
        let (lower, higher) = if first.id < second.id {
            (first, second)
        } else {
            (second, first)
        };

        // The relay keeps the lower id, whatever order it sent them in.
        let read = classify_own_slot(
            &[answered(A, vec![higher.clone(), lower.clone()])],
            &own.public_key(),
            &state(&s, Some(&higher), &[&higher]),
        );
        assert_eq!(read.foreign, [foreign(&lower)]);

        let read = classify_own_slot(
            &[answered(A, vec![higher])],
            &own.public_key(),
            &state(&s, Some(&lower), &[&lower]),
        );
        assert_eq!(read.stale, endpoints(&[A]), "the current one supersedes it");
        assert!(read.foreign.is_empty());
    }

    // ── The outcome ──────────────────────────────────────────────────────────

    fn accepted(mut state: KeyPackageState, relays: &[&str]) -> KeyPackageState {
        state.accepted = endpoints(relays);
        state
    }

    #[test]
    fn the_first_acknowledged_publication_counts_every_relay_that_took_it() {
        let own = Keys::generate();
        let s = slot(1);
        let first = kp(&own, &s, 1_000);
        let before = state(&s, None, &[]);
        let after = accepted(state(&s, Some(&first), &[&first]), &[A, B]);
        let outcome = KpMaintenanceOutcome::of_tick(
            &[answered(A, vec![]), answered(B, vec![])],
            &before,
            &after,
        );
        assert_eq!(outcome.action, KpMaintenanceAction::RepublishedStableD);
        assert_eq!(outcome.relays_healed, 2);
        assert!(outcome.published_current);
        assert_eq!(outcome.canonical_on_relays, 0);
    }

    #[test]
    fn a_replacement_reports_a_rotation() {
        let own = Keys::generate();
        let s = slot(1);
        let (old, new) = (kp(&own, &s, 1_000), kp(&own, &s, 2_000));
        let before = accepted(state(&s, Some(&old), &[&old]), &[A, B]);
        let after = accepted(state(&s, Some(&new), &[&new, &old]), &[A]);
        let outcome = KpMaintenanceOutcome::of_tick(
            &[answered(A, vec![old.clone()]), answered(B, vec![old])],
            &before,
            &after,
        );
        assert_eq!(outcome.action, KpMaintenanceAction::RotatedExpiringMaterial);
        assert_eq!(outcome.relays_healed, 1, "the relay that took the new one");
        assert_eq!(outcome.canonical_on_relays, 2, "what the read found");
        assert!(outcome.published_current);
    }

    #[test]
    fn a_heal_counts_only_the_relays_newly_taking_the_current_publication() {
        let own = Keys::generate();
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let before = accepted(state(&s, Some(&current), &[&current]), &[A]);
        let after = accepted(before.clone(), &[A, B]);
        let outcome = KpMaintenanceOutcome::of_tick(
            &[answered(A, vec![current]), answered(B, vec![])],
            &before,
            &after,
        );
        assert_eq!(outcome.action, KpMaintenanceAction::RepublishedStableD);
        assert_eq!(outcome.relays_healed, 1);
        assert_eq!(outcome.canonical_on_relays, 1);
    }

    #[test]
    fn a_tick_no_relay_acknowledged_reports_no_publish() {
        let own = Keys::generate();
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let before = accepted(state(&s, Some(&current), &[&current]), &[A]);
        let outcome = KpMaintenanceOutcome::of_tick(&[answered(A, vec![])], &before, &before);
        assert_eq!(outcome.action, KpMaintenanceAction::AlreadyHealthy);
        assert_eq!(outcome.relays_healed, 0);
        assert!(!outcome.published_current);
    }

    /// A relay's acknowledgement is history; a tick reports the package
    /// published only on evidence of its own: a relay it read serving the
    /// current publication, or one that took it in this tick.
    #[test]
    fn a_tick_whose_reads_find_the_slot_empty_reports_no_publish() {
        let own = Keys::generate();
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        // Both own relays acknowledged it earlier; MDK's refill is not due.
        let before = accepted(state(&s, Some(&current), &[&current]), &[A, B]);
        let emptied = [answered(A, vec![]), answered(B, vec![])];
        let outcome = KpMaintenanceOutcome::of_tick(&emptied, &before, &before);
        assert_eq!(outcome.action, KpMaintenanceAction::AlreadyHealthy);
        assert_eq!(outcome.canonical_on_relays, 0);
        assert_eq!(outcome.responders_probed, 2);
        assert_eq!(outcome.relays_healed, 0);
        assert!(
            !outcome.published_current,
            "the tick that read the slot empty reported the package published",
        );

        let serving = [answered(A, vec![current]), answered(B, vec![])];
        let outcome = KpMaintenanceOutcome::of_tick(&serving, &before, &before);
        assert_eq!(outcome.canonical_on_relays, 1);
        assert!(outcome.published_current, "a relay read serving it");

        let only_a = accepted(before.clone(), &[A]);
        let outcome = KpMaintenanceOutcome::of_tick(&emptied, &only_a, &before);
        assert_eq!(outcome.relays_healed, 1);
        assert!(outcome.published_current, "a relay took it this tick");

        // As before the migration: nothing read and nothing taken is no publish.
        let unreached_all = [unreached(A), unreached(B)];
        let outcome = KpMaintenanceOutcome::of_tick(&unreached_all, &before, &before);
        assert_eq!(outcome.responders_probed, 0);
        assert!(!outcome.published_current);
    }

    #[test]
    fn a_slot_given_without_a_publication_reports_seeded() {
        let outcome = KpMaintenanceOutcome::of_tick(
            &[answered(A, vec![])],
            &KeyPackageState::default(),
            &state(&slot(1), None, &[]),
        );
        assert_eq!(outcome.action, KpMaintenanceAction::SeededD);
        assert!(!outcome.published_current);
    }

    #[test]
    fn the_outcome_counts_targets_responders_and_unfinished_reads() {
        let own = Keys::generate();
        let s = slot(1);
        let current = kp(&own, &s, 1_000);
        let held = accepted(state(&s, Some(&current), &[&current]), &[A]);
        let answers = [
            answered(A, vec![current.clone()]),
            unfinished(B, vec![current]),
            unreached(C),
        ];
        let outcome = KpMaintenanceOutcome::of_tick(&answers, &held, &held);
        assert_eq!(outcome.relays_targeted, 3);
        assert_eq!(outcome.responders_probed, 2);
        assert_eq!(outcome.relay_errors, 1, "a relay out of reach is no error");
        assert_eq!(outcome.canonical_on_relays, 2);
        assert!(outcome.published_current);

        // Private material gone: nothing current is published.
        let lost = KeyPackageState {
            held: Vec::new(),
            ..held.clone()
        };
        let ended = KpMaintenanceOutcome::of_tick(&answers, &held, &lost);
        assert!(!ended.published_current && ended.expired_init_key_purged);
        assert!(!outcome.expired_init_key_purged);
        let unacknowledged = accepted(held.clone(), &[]);
        assert!(!KpMaintenanceOutcome::of_tick(&answers, &held, &unacknowledged).published_current);
    }

    #[test]
    fn outcome_debug_has_no_relay_url() {
        let o = KpMaintenanceOutcome {
            action: KpMaintenanceAction::RepublishedStableD,
            canonical_on_relays: 2,
            relays_targeted: 3,
            responders_probed: 3,
            relays_healed: 2,
            relay_errors: 1,
            expired_init_key_purged: true,
            retired_malformed_slot: true,
            published_current: true,
            clock_rejected: Some(DeviceClockComplaint::Ahead),
        };
        let dbg = format!("{o:?}");
        assert!(
            !dbg.contains("wss://"),
            "outcome must not carry a relay url"
        );
        assert!(dbg.contains("responders_probed"));
        assert!(dbg.contains("relays_healed"));
        assert!(dbg.contains("expired_init_key_purged"));
        assert!(dbg.contains("retired_malformed_slot"));
    }

    #[test]
    fn outcome_no_op_constructor() {
        let o = KpMaintenanceOutcome::no_op(3, 2);
        assert_eq!(o.action, KpMaintenanceAction::AlreadyHealthy);
        assert_eq!(o.canonical_on_relays, 3);
        assert_eq!(o.relays_targeted, 2);
        assert_eq!(o.relays_healed, 0);
        assert!(!o.expired_init_key_purged);
        assert!(!o.retired_malformed_slot);
    }

    #[test]
    fn no_op_separates_nothing_configured_from_nothing_reachable() {
        // The two situations the rest of the outcome reports identically. Their
        // remedies are opposite — configure a relay vs. retry shortly — so the
        // ONLY thing telling them apart is `relays_targeted`.
        let nothing_configured = KpMaintenanceOutcome::no_op(0, 0);
        let all_unreachable = KpMaintenanceOutcome::no_op(0, 3);
        assert_eq!(nothing_configured.action, all_unreachable.action);
        assert_eq!(
            nothing_configured.responders_probed,
            all_unreachable.responders_probed
        );
        assert_eq!(
            nothing_configured.relay_errors,
            all_unreachable.relay_errors
        );
        assert_ne!(
            nothing_configured.relays_targeted, all_unreachable.relays_targeted,
            "without this field the two are indistinguishable to any consumer"
        );
        assert_eq!(nothing_configured.relays_targeted, 0);
        assert_eq!(all_unreachable.relays_targeted, 3);
    }

    // ── The slot's shape ─────────────────────────────────────────────────────

    #[test]
    fn slot_conformance_is_exactly_the_bindings_shape() {
        assert!(is_conformant_slot_id(&slot(0xab)));
        // A 16-byte slot is not a narrower legal slot: it is a malformed event.
        assert!(!is_conformant_slot_id(&hex::encode([0xab; 16])));
        assert!(!is_conformant_slot_id(""));
        // Slots are compared as exact bytes, and the binding says lowercase.
        assert!(!is_conformant_slot_id(&slot(0xab).to_uppercase()));
        assert!(!is_conformant_slot_id(&"a".repeat(63)));
        assert!(!is_conformant_slot_id(&"a".repeat(65)));
        assert!(!is_conformant_slot_id(&"g".repeat(64)));
    }

    #[test]
    fn every_minted_slot_id_is_conformant() {
        for _ in 0..8 {
            let d = mint_slot_id();
            assert!(is_conformant_slot_id(&d), "mint_slot_id produced {d}");
        }
    }

    // ── Another account's `KeyPackage` ───────────────────────────────────────

    /// A `KeyPackage` of a fresh account, minted by its runtime into a slot
    /// addressed to `relays` and never sent.
    async fn minted(relays: &[String]) -> (Keys, Event) {
        let party = Party::open();
        let minted = build_kp_maintenance_events(&party.host, &party.keys, relays, None, None)
            .await
            .expect("minted");
        (party.keys.clone(), minted.event)
    }

    fn own_relays() -> Vec<String> {
        vec!["wss://own.example.com".to_owned()]
    }

    fn tag_value<'a>(event: &'a Event, name: &str) -> Option<&'a str> {
        event
            .tags
            .iter()
            .find(|t| t.as_slice().first().map(String::as_str) == Some(name))
            .and_then(|t| t.as_slice().get(1))
            .map(String::as_str)
    }

    /// The values of the one tag named `name`, which must appear exactly once.
    fn multi_value_tag(event: &Event, name: &str) -> std::collections::BTreeSet<String> {
        let tags: Vec<_> = event
            .tags
            .iter()
            .filter(|t| t.as_slice().first().map(String::as_str) == Some(name))
            .collect();
        assert_eq!(tags.len(), 1, "exactly one {name} tag");
        let values = &tags[0].as_slice()[1..];
        let set: std::collections::BTreeSet<String> = values.iter().cloned().collect();
        assert_eq!(set.len(), values.len(), "{name} repeats a value");
        set
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_minted_key_package_lists_the_pinned_proposals_and_every_required_component() {
        let (keys, event) = minted(&own_relays()).await;
        assert_eq!(event.kind, Kind::Custom(KIND_MARMOT_KEY_PACKAGE));
        assert_eq!(event.pubkey, keys.public_key());
        assert!(kp_event_d_tag(&event).is_some_and(|d| is_conformant_slot_id(&d)));
        assert_eq!(tag_value(&event, "mls_protocol_version"), Some("1.0"));
        // `i` is the KeyPackage ref (64 hex chars).
        assert_eq!(tag_value(&event, "i").map(str::len), Some(64));
        // Every component a Haven circle requires, the identity proof 0x8009
        // included (Marmot `transports/nostr.md`: `app_components` MUST list it).
        let components = multi_value_tag(&event, "app_components");
        for id in ["0x8001", "0x8003", "0x8004", "0x8005", "0x8009", "0x800c"] {
            assert!(components.contains(id), "app_components lacks {id}");
        }
        // The values the wire oracle holds every lane's 30443 to
        // (`tooling/e2e/ci/check-wire-correlation.sh` C5.11; Marmot
        // `foundation/registries.md:41-46`): the two proposal types, and none
        // of the default or retired extension ids.
        assert_eq!(
            multi_value_tag(&event, "mls_proposals"),
            ["0x0008", "0x000a"].map(str::to_owned).into()
        );
        let extensions = multi_value_tag(&event, "mls_extensions");
        for id in ["0x0003", "0x000a", "0xf2f1"] {
            assert!(!extensions.contains(id), "mls_extensions lists {id}");
        }
    }

    /// A `client` tag would name the app on a public, identity-signed event,
    /// and neither `encoding` nor `relays` is part of the binding; the relay
    /// set the package is addressed to never reaches the event either.
    #[tokio::test(flavor = "multi_thread")]
    async fn kp_event_has_no_client_or_encoding_tag() {
        let (_, event) = minted(&["wss://secret-own-relay.example.com".to_owned()]).await;
        for absent in ["client", "encoding", "relays"] {
            assert_eq!(tag_value(&event, absent), None, "{absent} tag");
        }
        assert!(!event.as_json().contains("secret-own-relay"));
    }

    /// What Haven publishes passes what Haven requires of others: its own
    /// event is a valid candidate, and a copy whose tags say otherwise is not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_built_event_is_a_valid_candidate_and_a_retagged_copy_is_not() {
        type Retag<'a> = &'a dyn Fn(Vec<Vec<String>>) -> Vec<Vec<String>>;
        let (keys, event) = minted(&own_relays()).await;
        assert!(KeyPackageCandidate::validate(&event, &keys.public_key()).is_some());
        assert!(
            KeyPackageCandidate::validate(&event, &Keys::generate().public_key()).is_none(),
            "another account's"
        );

        let retagged = |edit: &dyn Fn(Vec<Vec<String>>) -> Vec<Vec<String>>| {
            let tags = edit(event.tags.iter().map(|t| t.as_slice().to_vec()).collect());
            EventBuilder::new(event.kind, event.content.clone())
                .tags(tags.into_iter().map(|t| Tag::parse(t).expect("tag")))
                .finalize(&keys)
                .expect("sign")
        };
        let named = |tags: &[Vec<String>], name: &str| -> usize {
            tags.iter().position(|t| t[0] == name).expect("tag present")
        };
        let cases: [(&str, Retag<'_>); 7] = [
            (
                "an extra capability the package does not carry",
                &|mut t| {
                    let i = named(&t, "app_components");
                    t[i].push("0x8fff".into());
                    t
                },
            ),
            ("a capability the package carries left out", &|mut t| {
                let i = named(&t, "app_components");
                t[i].pop();
                t
            }),
            ("a repeated value", &|mut t| {
                let i = named(&t, "mls_proposals");
                let repeat = t[i][1].clone();
                t[i].push(repeat);
                t
            }),
            ("an id-list split across two tags", &|mut t| {
                let i = named(&t, "mls_extensions");
                t.push(t[i].clone());
                t
            }),
            ("an `i` that is not the decoded ref", &|mut t| {
                let i = named(&t, "i");
                t[i][1] = "00".repeat(32);
                t
            }),
            ("no slot", &|mut t| {
                let i = named(&t, "d");
                t.remove(i);
                t
            }),
            ("another protocol version", &|mut t| {
                let i = named(&t, "mls_protocol_version");
                t[i][1] = "2.0".into();
                t
            }),
        ];
        for (what, edit) in cases {
            assert!(
                KeyPackageCandidate::validate(&retagged(edit), &keys.public_key()).is_none(),
                "{what} must not be a candidate"
            );
        }
    }

    #[test]
    fn a_key_package_is_read_off_its_events_base64_content_and_names_the_event() {
        let keys = Keys::generate();
        let event = EventBuilder::new(
            Kind::Custom(KIND_MARMOT_KEY_PACKAGE),
            BASE64.encode(b"kp-bytes"),
        )
        .finalize(&keys)
        .expect("sign");
        let package = key_package_from_event(&event).expect("parse");
        assert_eq!(package.bytes(), b"kp-bytes");
        assert_eq!(
            package.source.map(|source| source.event_id),
            Some(MessageId::new(event.id.to_bytes().to_vec()))
        );

        let unreadable = EventBuilder::new(Kind::Custom(KIND_MARMOT_KEY_PACKAGE), "%%not-base64%%")
            .finalize(&keys)
            .expect("sign");
        let err = key_package_from_event(&unreadable).expect_err("not base64");
        assert!(matches!(&err, NostrError::InvalidEvent(text) if !text.contains("not-base64%")));
    }
}
