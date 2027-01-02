//! FFI-boundary input validation helpers.
//!
//! These functions exist as a single place to validate untrusted data
//! flowing from the Flutter/Dart side into `haven-core`. Keeping them
//! here (instead of in `rust_builder`) makes them unit-testable from
//! `cargo test -p haven-core`.
//!
//! The validators return `Result<T, String>` — the `String` error type
//! matches the FFI boundary convention (see the `*Ffi` wrappers in
//! `rust_builder::api`). Error messages never contain secret material.
//! The key readers return `None` for text that names no key.

use nostr::prelude::PublicKey;

/// Parses a byte slice as a 32-byte `nostr_group_id`.
///
/// # Errors
///
/// Returns `Err` with a descriptive message if the slice is not
/// exactly 32 bytes long.
pub fn parse_nostr_group_id(bytes: &[u8]) -> Result<[u8; 32], String> {
    <[u8; 32]>::try_from(bytes).map_err(|_| {
        format!(
            "Invalid nostr_group_id length: expected 32, got {}",
            bytes.len()
        )
    })
}

/// The public key `hex` spells, if it is exactly 64 characters.
///
/// The pinned nostr reads a longer string as its first 32 bytes (tracker
/// `T-HEX-LENGTH`), so text from outside is read through this or
/// [`parse_public_key`].
#[must_use]
pub fn public_key_from_hex(hex: &str) -> Option<PublicKey> {
    (hex.len() == 2 * PublicKey::LEN)
        .then(|| PublicKey::from_hex(hex).ok())
        .flatten()
}

/// The public key `text` names, as hex ([`public_key_from_hex`]), bech32 or
/// a NIP-21 URI.
#[must_use]
pub fn parse_public_key(text: &str) -> Option<PublicKey> {
    if PublicKey::from_hex(text).is_ok() {
        return public_key_from_hex(text);
    }
    PublicKey::parse(text).ok()
}

/// Validates a hex-encoded Nostr public key.
///
/// Accepts both upper- and lowercase hex so callers that happen to
/// normalize case upstream don't accidentally get rejected here.
/// Callers that need a canonical form should run [`normalize_pubkey_hex`]
/// on the validated input.
///
/// # Errors
///
/// Returns `Err` if `value` is not exactly 64 characters or contains
/// any non-hex byte.
pub fn validate_pubkey_hex(value: &str, field: &str) -> Result<(), String> {
    if value.len() != 64 {
        return Err(format!(
            "Invalid {field} length: expected 64 hex chars, got {}",
            value.len()
        ));
    }
    if !value.bytes().all(|b: u8| b.is_ascii_hexdigit()) {
        return Err(format!("Invalid {field}: must be hexadecimal"));
    }
    Ok(())
}

/// Returns the lowercase form of a validated hex pubkey.
///
/// Call [`validate_pubkey_hex`] first — this function does not
/// re-validate its input and will happily lowercase anything.
#[must_use]
pub fn normalize_pubkey_hex(value: &str) -> String {
    value.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_nostr_group_id() {
        let bytes = [0u8; 32];
        let parsed = parse_nostr_group_id(&bytes).expect("32 bytes is valid");
        assert_eq!(parsed, bytes);
    }

    #[test]
    fn rejects_wrong_length_nostr_group_id() {
        assert!(parse_nostr_group_id(&[0u8; 16]).is_err());
        assert!(parse_nostr_group_id(&[0u8; 33]).is_err());
        assert!(parse_nostr_group_id(&[]).is_err());
    }

    #[test]
    fn a_hex_public_key_is_read_at_exactly_64_characters() {
        let hex = "ab".repeat(32);
        let key = PublicKey::from_byte_array([0xab; 32]);
        for named in [hex.clone(), hex.to_uppercase()] {
            assert_eq!(public_key_from_hex(&named), Some(key));
            assert_eq!(parse_public_key(&named), Some(key));
        }
        for wrong in [
            String::new(),
            hex[1..].to_owned(),
            hex[2..].to_owned(),
            format!("{hex}a"),
            format!("{hex}ab"),
            format!("{hex}zz"),
            format!("{hex} "),
            hex.repeat(2),
            "zz".repeat(32),
        ] {
            assert_eq!(public_key_from_hex(&wrong), None, "{}", wrong.len());
            assert_eq!(parse_public_key(&wrong), None, "{}", wrong.len());
        }
    }

    #[test]
    fn a_public_key_is_read_in_every_spelling_it_has() {
        use nostr::prelude::ToBech32 as _;
        let key = PublicKey::from_byte_array([0xab; 32]);
        let npub = key.to_bech32().expect("an npub");

        assert_eq!(parse_public_key(&npub), Some(key));
        assert_eq!(parse_public_key(&format!("nostr:{npub}")), Some(key));
        assert_eq!(public_key_from_hex(&npub), None);
        assert_eq!(parse_public_key(&npub[..npub.len() - 1]), None);
        assert_eq!(parse_public_key(&format!("{npub}q")), None);
    }

    #[test]
    fn accepts_lowercase_pubkey_hex() {
        let pk = "a".repeat(64);
        assert!(validate_pubkey_hex(&pk, "pubkey").is_ok());
    }

    #[test]
    fn accepts_uppercase_pubkey_hex() {
        let pk = "A".repeat(64);
        assert!(validate_pubkey_hex(&pk, "pubkey").is_ok());
    }

    #[test]
    fn accepts_mixed_case_pubkey_hex() {
        let pk = format!("{}{}", "a".repeat(32), "A".repeat(32));
        assert!(validate_pubkey_hex(&pk, "pubkey").is_ok());
    }

    #[test]
    fn rejects_short_pubkey_hex() {
        let pk = "a".repeat(63);
        assert!(validate_pubkey_hex(&pk, "pubkey").is_err());
    }

    #[test]
    fn rejects_non_hex_pubkey() {
        let pk = "z".repeat(64);
        assert!(validate_pubkey_hex(&pk, "pubkey").is_err());
    }

    #[test]
    fn normalizes_pubkey_hex_to_lowercase() {
        let upper: String = "ABCD".repeat(16);
        assert_eq!(normalize_pubkey_hex(&upper), "abcd".repeat(16));
    }
}
