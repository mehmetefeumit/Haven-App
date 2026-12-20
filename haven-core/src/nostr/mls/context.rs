//! MLS group context for location sharing.
//!
//! This module provides [`MlsGroupContext`], a thin holder pairing a
//! [`SessionHost`] with one group's identifiers. It exposes the group's
//! transport (Nostr) id for h-tag routing and the group's epoch as the
//! session last read it.

use std::sync::Arc;

use super::host::SessionHost;
use super::types::GroupId;
use crate::log_alias::{self, LogAliasClass};
use crate::nostr::error::{NostrError, Result};

/// Context for an MLS group used for location sharing.
///
/// Holds an `Arc<SessionHost>` plus the MLS `GroupId` and the transport
/// `nostr_group_id`.
///
/// # Security
///
/// - Exporter secrets are managed internally by the engine (never exposed).
/// - Each epoch has a unique exporter secret; forward secrecy is maintained by
///   the engine when it applies commits.
/// - The real MLS `GroupId` is `pub(crate)` and Debug-redacted; downstream /
///   FFI code uses [`Self::nostr_group_id`] instead (Rule 4).
pub struct MlsGroupContext {
    /// The Nostr group ID (used in the h tag for routing).
    nostr_group_id: String,
    /// The session.
    host: Arc<SessionHost>,
    /// The MLS group ID.
    group_id: GroupId,
}

impl MlsGroupContext {
    /// Creates a new MLS group context.
    #[must_use]
    pub fn new(host: Arc<SessionHost>, group_id: GroupId, nostr_group_id: &str) -> Self {
        Self {
            nostr_group_id: nostr_group_id.to_string(),
            host,
            group_id,
        }
    }

    /// Returns the Nostr group ID for the h tag.
    #[must_use]
    pub fn nostr_group_id(&self) -> &str {
        &self.nostr_group_id
    }

    /// Returns the MLS group ID.
    ///
    /// `pub(crate)` to prevent downstream code (including FFI) from accessing the
    /// real MLS group ID. Use [`Self::nostr_group_id`] for external identifiers.
    // Only the context unit test exercises it in the current lib build.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn mls_group_id(&self) -> &GroupId {
        &self.group_id
    }

    /// Returns a reference to the session.
    #[must_use]
    pub const fn host(&self) -> &Arc<SessionHost> {
        &self.host
    }

    /// Returns the group's epoch as the session last read it.
    ///
    /// # Errors
    ///
    /// Returns an error if the group cannot be found.
    pub fn epoch(&self) -> Result<u64> {
        self.host.read_groups(|groups| groups.epoch(&self.group_id))
    }

    /// Validates that this context can be used for the given epoch.
    ///
    /// # Errors
    ///
    /// Returns an error if the epoch doesn't match or the group is not found.
    pub fn validate_epoch(&self, expected_epoch: u64) -> Result<()> {
        let current = self.epoch()?;
        if current != expected_epoch {
            return Err(NostrError::ExporterSecretUnavailable(expected_epoch));
        }
        Ok(())
    }
}

impl std::fmt::Debug for MlsGroupContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The `nostr_group_id` is the `#h` every relay serving this circle
        // sees, so it is aliased, not printed (Rule 15); the MLS group id never
        // renders at all (Rule 4).
        // The generic entry rather than `log_alias::circle`, because the id is
        // in hand as hex here: `log_alias` normalises both spellings to the same
        // canonical bytes, so the handle equals the one minted from the array.
        f.debug_struct("MlsGroupContext")
            .field(
                "circle",
                &log_alias::alias(LogAliasClass::Circle, self.nostr_group_id.as_bytes()),
            )
            .field("group_id", &"<redacted>")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nostr::prelude::Keys;

    fn test_host() -> (Arc<SessionHost>, tempfile::TempDir) {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let host = SessionHost::open_unencrypted(
            dir.path(),
            &Keys::generate(),
            crate::nostr::mls::host::tests::client(),
        )
        .expect("the session opens");
        (Arc::new(host), dir)
    }

    #[test]
    fn new_creates_context() {
        let (host, _dir) = test_host();
        let group_id = GroupId::new(vec![1, 2, 3]);
        let ctx = MlsGroupContext::new(host, group_id, "test-group");
        assert_eq!(ctx.nostr_group_id(), "test-group");
        assert_eq!(ctx.mls_group_id().as_slice(), &[1, 2, 3]);
    }

    #[test]
    fn host_returns_reference() {
        let (host, _dir) = test_host();
        let group_id = GroupId::new(vec![1, 2, 3]);
        let ctx = MlsGroupContext::new(host.clone(), group_id, "test");
        assert!(Arc::ptr_eq(ctx.host(), &host));
    }

    #[test]
    fn debug_redacts_both_group_ids() {
        let (host, _dir) = test_host();
        let group_hex = "a".repeat(64);
        let ctx = MlsGroupContext::new(host, GroupId::new(vec![1, 2, 3]), &group_hex);
        let out = format!("{ctx:?}");
        assert!(out.contains("circle#"), "expected an alias handle: {out}");
        assert!(!out.contains("010203"));
        crate::assert_debug_redacted!(ctx, "MlsGroupContext", &[&group_hex]);
    }

    #[test]
    fn epoch_fails_for_nonexistent_group() {
        let (host, _dir) = test_host();
        let ctx = MlsGroupContext::new(host, GroupId::new(vec![99, 99, 99]), "test");
        assert!(ctx.epoch().is_err());
    }

    #[test]
    fn validate_epoch_fails_for_nonexistent_group() {
        let (host, _dir) = test_host();
        let ctx = MlsGroupContext::new(host, GroupId::new(vec![99, 99, 99]), "test");
        assert!(ctx.validate_epoch(1).is_err());
    }
}
