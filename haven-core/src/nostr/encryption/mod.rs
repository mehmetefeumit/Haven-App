//! NIP-44 encryption for Nostr events.
//!
//! This module implements NIP-44 encryption using the conversation key
//! derived from the MLS exporter secret.

use nostr::nips::nip44::v2::{self, ConversationKey};
use rand::{rngs::OsRng, RngCore};
use zeroize::Zeroizing;

use crate::nostr::error::{NostrError, Result};

// Interop: a NIP-44 v2 codec with only the two-byte length prefix encrypts no
// more than this, so this wrapper neither writes nor accepts more.
const MAX_PLAINTEXT_LEN: usize = 65_536 - 128;
// The base64 length of a payload carrying that much (version, nonce, two-byte
// length, NIP-44 padding, MAC): a longer input is refused before any work on it.
const MAX_CIPHERTEXT_LEN: usize = {
    let chunk = MAX_PLAINTEXT_LEN.next_power_of_two() / 8;
    (1 + 32 + 2 + MAX_PLAINTEXT_LEN.next_multiple_of(chunk) + 32).div_ceil(3) * 4
};
const TOO_LONG: &str = "past the NIP-44 v2 two-byte length ceiling";

/// Encrypts content using NIP-44 v2.
///
/// # Arguments
///
/// * `plaintext` - The content to encrypt
/// * `conversation_key` - 32-byte key derived from MLS exporter secret, wrapped in
///   `Zeroizing` so the caller's copy is wiped on drop
///
/// # Known Gap
///
/// `ConversationKey` from the `nostr` crate does **not** implement `Zeroize` /
/// `ZeroizeOnDrop`, so the internal copy it holds will not be scrubbed from memory.
/// This is tracked upstream and should be revisited when the crate adds support.
///
/// # Errors
///
/// Returns an error if encryption fails.
pub fn encrypt_nip44(plaintext: &str, conversation_key: &Zeroizing<[u8; 32]>) -> Result<String> {
    if plaintext.len() > MAX_PLAINTEXT_LEN {
        return Err(NostrError::Encryption(TOO_LONG.to_owned()));
    }
    // Zeroize the intermediate copy; ConversationKey internals remain a known gap
    let key_copy = Zeroizing::new(**conversation_key);
    // TODO(security): ConversationKey does not impl Zeroize — revisit when nostr crate adds support
    let conv_key = ConversationKey::new(*key_copy);
    // NIP-44 v2: a fresh 32-byte CSPRNG nonce for every message.
    let mut nonce = [0u8; 32];
    OsRng.fill_bytes(&mut nonce);
    let encrypted_bytes = v2::encrypt_to_bytes_with_nonce(&conv_key, plaintext.as_bytes(), nonce)
        .map_err(|e| NostrError::Encryption(e.to_string()))?;

    // Return as base64 encoded string (NIP-44 format)
    Ok(base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        &encrypted_bytes,
    ))
}

/// Decrypts NIP-44 v2 encrypted content.
///
/// # Arguments
///
/// * `ciphertext` - The encrypted content (base64 encoded)
/// * `conversation_key` - 32-byte key derived from MLS exporter secret, wrapped in
///   `Zeroizing` so the caller's copy is wiped on drop
///
/// # Known Gap
///
/// `ConversationKey` from the `nostr` crate does **not** implement `Zeroize` /
/// `ZeroizeOnDrop`, so the internal copy it holds will not be scrubbed from memory.
/// This is tracked upstream and should be revisited when the crate adds support.
///
/// # Errors
///
/// Returns an error if decryption fails.
pub fn decrypt_nip44(ciphertext: &str, conversation_key: &Zeroizing<[u8; 32]>) -> Result<String> {
    use base64::Engine;

    if ciphertext.len() > MAX_CIPHERTEXT_LEN {
        return Err(NostrError::Decryption(TOO_LONG.to_owned()));
    }
    // Zeroize the intermediate copy; ConversationKey internals remain a known gap
    let key_copy = Zeroizing::new(**conversation_key);
    // TODO(security): ConversationKey does not impl Zeroize — revisit when nostr crate adds support
    let conv_key = ConversationKey::new(*key_copy);

    // Decode base64
    let encrypted_bytes = base64::engine::general_purpose::STANDARD
        .decode(ciphertext)
        .map_err(|e| NostrError::Decryption(format!("Base64 decode error: {e}")))?;

    // Decrypt
    let decrypted_bytes = v2::decrypt_to_bytes(&conv_key, &encrypted_bytes)
        .map_err(|e| NostrError::Decryption(e.to_string()))?;
    if decrypted_bytes.len() > MAX_PLAINTEXT_LEN {
        return Err(NostrError::Decryption(TOO_LONG.to_owned()));
    }

    // Convert to string
    String::from_utf8(decrypted_bytes)
        .map_err(|e| NostrError::Decryption(format!("UTF-8 decode error: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> Zeroizing<[u8; 32]> {
        // A test conversation key (NOT for production use)
        let mut key = [0u8; 32];
        key[0] = 0x42;
        key[31] = 0x42;
        Zeroizing::new(key)
    }

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let key = test_key();
        let plaintext = "Hello, World!";

        let ciphertext = encrypt_nip44(plaintext, &key).unwrap();
        let decrypted = decrypt_nip44(&ciphertext, &key).unwrap();

        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn encrypt_produces_different_ciphertext_each_time() {
        let key = test_key();
        let plaintext = "Test message";

        let ct1 = encrypt_nip44(plaintext, &key).unwrap();
        let ct2 = encrypt_nip44(plaintext, &key).unwrap();

        // Due to random nonce, ciphertexts should be different
        assert_ne!(ct1, ct2);

        // But both should decrypt to the same plaintext
        assert_eq!(decrypt_nip44(&ct1, &key).unwrap(), plaintext);
        assert_eq!(decrypt_nip44(&ct2, &key).unwrap(), plaintext);
    }

    #[test]
    fn decrypt_with_wrong_key_fails() {
        let key1 = test_key();
        let mut key2 = test_key();
        key2[15] = 0xFF; // Different key (DerefMut on Zeroizing)

        let ciphertext = encrypt_nip44("secret", &key1).unwrap();
        let result = decrypt_nip44(&ciphertext, &key2);

        assert!(result.is_err());
    }

    #[test]
    fn encrypt_empty_string_fails() {
        // NIP-44 requires non-empty plaintext
        let key = test_key();
        let plaintext = "";

        let result = encrypt_nip44(plaintext, &key);
        assert!(result.is_err());
    }

    #[test]
    fn encrypt_long_message() {
        let key = test_key();
        let plaintext = "x".repeat(10000);

        let ciphertext = encrypt_nip44(&plaintext, &key).unwrap();
        let decrypted = decrypt_nip44(&ciphertext, &key).unwrap();

        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn encrypt_json_content() {
        let key = test_key();
        let plaintext = r#"{"latitude":37.7749,"longitude":-122.4194}"#;

        let ciphertext = encrypt_nip44(plaintext, &key).unwrap();
        let decrypted = decrypt_nip44(&ciphertext, &key).unwrap();

        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn decrypt_invalid_ciphertext_fails() {
        let key = test_key();
        let result = decrypt_nip44("not-valid-base64-ciphertext!!!", &key);

        assert!(result.is_err());
    }

    #[test]
    fn encrypt_unicode_content() {
        let key = test_key();
        let plaintext = "Hello 世界 🌍 مرحبا";

        let ciphertext = encrypt_nip44(plaintext, &key).unwrap();
        let decrypted = decrypt_nip44(&ciphertext, &key).unwrap();

        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn encrypt_single_character() {
        let key = test_key();
        let plaintext = "X";

        let ciphertext = encrypt_nip44(plaintext, &key).unwrap();
        let decrypted = decrypt_nip44(&ciphertext, &key).unwrap();

        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn decrypt_truncated_ciphertext_fails() {
        let key = test_key();
        let ciphertext = encrypt_nip44("test message", &key).unwrap();

        // Truncate the ciphertext
        let truncated = &ciphertext[..ciphertext.len() / 2];
        let result = decrypt_nip44(truncated, &key);

        assert!(result.is_err());
    }

    #[test]
    fn decrypt_corrupted_ciphertext_fails() {
        use base64::Engine;

        let key = test_key();
        let ciphertext = encrypt_nip44("test message", &key).unwrap();

        // Decode, corrupt, re-encode
        let mut bytes = base64::engine::general_purpose::STANDARD
            .decode(&ciphertext)
            .unwrap();
        if bytes.len() > 10 {
            bytes[10] ^= 0xFF; // Flip bits in the middle
        }
        let corrupted = base64::engine::general_purpose::STANDARD.encode(&bytes);

        let result = decrypt_nip44(&corrupted, &key);
        assert!(result.is_err());
    }

    /// The longest plaintext a two-byte-length NIP-44 v2 codec encrypts.
    const CEILING: usize = 65_536 - 128;

    /// What the dependency's own codec emits for `len` bytes, base64-encoded:
    /// the two-byte length form below 65 536 bytes, the six-byte form from there.
    fn dependency_payload(len: usize, key: &Zeroizing<[u8; 32]>) -> String {
        use base64::Engine;

        let bytes = v2::encrypt_to_bytes_with_nonce(
            &ConversationKey::new(**key),
            "x".repeat(len).as_bytes(),
            [7; 32],
        )
        .expect("the dependency encrypts this length");
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn a_plaintext_at_the_ceiling_encrypts_and_one_byte_past_it_is_refused() {
        let key = test_key();
        let at = "x".repeat(CEILING);

        let ciphertext = encrypt_nip44(&at, &key).expect("the ceiling itself encrypts");
        assert!(decrypt_nip44(&ciphertext, &key).is_ok_and(|plaintext| plaintext == at));

        let past = "x".repeat(CEILING + 1);
        assert!(matches!(
            encrypt_nip44(&past, &key),
            Err(NostrError::Encryption(_))
        ));
    }

    #[test]
    fn a_payload_past_the_ceiling_is_refused_on_decrypt_in_either_length_form() {
        let key = test_key();

        // The fixture is a payload this wrapper reads when it is not too long.
        assert!(decrypt_nip44(&dependency_payload(CEILING, &key), &key)
            .is_ok_and(|plaintext| plaintext.len() == CEILING));

        for len in [CEILING + 1, 65_535, 65_536, 100_000] {
            assert!(matches!(
                decrypt_nip44(&dependency_payload(len, &key), &key),
                Err(NostrError::Decryption(_))
            ));
        }
    }

    fn reason(result: Result<String>) -> String {
        match result {
            Err(NostrError::Encryption(reason) | NostrError::Decryption(reason)) => reason,
            _ => panic!("a refusal was expected"),
        }
    }

    #[test]
    fn a_ciphertext_longer_than_any_the_ceiling_encodes_to_is_refused_undecoded() {
        /// The base64 length of a payload carrying `CEILING` bytes.
        const LONGEST: usize = 87_472;
        let key = test_key();
        let too_long = reason(decrypt_nip44(&dependency_payload(CEILING + 1, &key), &key));

        let at = dependency_payload(CEILING, &key);
        assert_eq!(at.len(), LONGEST);
        assert!(decrypt_nip44(&at, &key).is_ok_and(|plaintext| plaintext.len() == CEILING));

        // Neither decodes to a payload this key authenticated, and the first is
        // not base64 at all: each is refused for its length alone.
        for longer in [LONGEST + 1, LONGEST + 4] {
            assert_eq!(reason(decrypt_nip44(&"A".repeat(longer), &key)), too_long);
        }
    }

    #[test]
    fn the_refusals_say_the_same_thing_whatever_was_refused() {
        let key = test_key();

        assert_eq!(
            reason(encrypt_nip44(&"x".repeat(CEILING + 1), &key)),
            reason(encrypt_nip44(&"y".repeat(70_000), &key)),
        );
        assert_eq!(
            reason(decrypt_nip44(&dependency_payload(CEILING + 1, &key), &key)),
            reason(decrypt_nip44(&dependency_payload(70_000, &key), &key)),
        );
    }

    // ====================================================================
    // D5: Multiple encryptions produce unique ciphertexts for location JSON
    // ====================================================================

    /// Encrypts the same location JSON 100 times with the same key and
    /// verifies every ciphertext is unique. NIP-44 uses a random 32-byte
    /// nonce per encryption, so collisions should be computationally
    /// impossible. A collision here would indicate a broken or
    /// deterministic RNG.
    #[test]
    fn d5_location_json_encryptions_are_unique() {
        use std::collections::HashSet;

        use crate::location::LocationMessage;

        let key = test_key();
        let location = LocationMessage::new(37.7749, -122.4194);
        let json = location.to_string().expect("serialization must succeed");

        let ciphertexts: HashSet<String> = (0..100)
            .map(|_| encrypt_nip44(&json, &key).expect("encryption must succeed"))
            .collect();

        assert_eq!(
            ciphertexts.len(),
            100,
            "All 100 ciphertexts must be unique (random nonce per encryption)"
        );
    }
}
