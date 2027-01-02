//! What length of plaintext NIP-44 v2 takes, on the two paths Haven has.
//!
//! Every Welcome crosses the codec twice (the NIP-59 seal and wrap are each a
//! NIP-44 layer), and `nostr`'s writes the four-byte length prefix from 65,536
//! bytes up, so a Welcome is bounded by Haven's and the relays' size limits
//! and never by the codec. Haven's own `encrypt_nip44` stays below the
//! two-byte prefix's ceiling, for a reader that knows no other. A dependency
//! bump that moves either edge fails here.
//!
//! Rule 15: no plaintext, key or length is rendered by any assertion.

use haven_core::nostr::encryption::{decrypt_nip44, encrypt_nip44};
use haven_core::nostr::NostrError;
use nostr::nips::nip44::{self, Version};
use nostr::prelude::Keys;
use zeroize::Zeroizing;

/// The most a codec that knows only the two-byte length prefix encrypts.
const TWO_BYTE_CEILING: usize = 65_536 - 128;

/// Both sides of that ceiling and of the four-byte prefix's threshold, and a
/// layer as large as a circle's largest commit would make.
#[test]
fn a_welcome_layer_of_any_length_haven_sends_is_encrypted_and_read_back() {
    let (sender, receiver) = (Keys::generate(), Keys::generate());
    for len in [
        TWO_BYTE_CEILING,
        TWO_BYTE_CEILING + 1,
        65_535,
        65_536,
        256 * 1024,
    ] {
        let plaintext = "x".repeat(len);
        let sealed = nip44::encrypt(
            sender.secret_key(),
            &receiver.public_key(),
            &plaintext,
            Version::V2,
        );
        let sealed = sealed.unwrap_or_else(|_| panic!("a layer was refused"));
        let read = nip44::decrypt(receiver.secret_key(), &sender.public_key(), &sealed);
        assert!(
            read.is_ok_and(|read| read == plaintext),
            "a layer was not read back as it was sealed"
        );
    }
}

#[test]
fn a_plaintext_one_byte_past_the_ceiling_is_refused_and_one_at_it_is_not() {
    let key = Zeroizing::new([0x42_u8; 32]);
    let at = "x".repeat(TWO_BYTE_CEILING);
    let sealed = encrypt_nip44(&at, &key).unwrap_or_else(|_| panic!("refused at the ceiling"));
    assert!(
        decrypt_nip44(&sealed, &key).is_ok_and(|read| read == at),
        "a plaintext exactly at the ceiling was not read back"
    );
    let past = "x".repeat(TWO_BYTE_CEILING + 1);
    assert!(
        matches!(encrypt_nip44(&past, &key), Err(NostrError::Encryption(_))),
        "one byte past the ceiling must be refused as an encryption failure"
    );
}
