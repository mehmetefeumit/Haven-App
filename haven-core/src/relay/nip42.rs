//! The identity key's one relay-facing use: answering a NIP-42 challenge.
//!
//! Owner-directed (2026-11-16, narrowed 2026-12-19): Haven authenticates for
//! its own inbox reads and for nothing else; an event Haven sends that a relay
//! answers `auth-required:` is never sent as the identity. The pool hands a
//! relay's challenge to the authenticator its client holds and sends back the
//! event that returns, so the authenticator IS the scope: this one builds the
//! answer itself — kind 22242, empty content, exactly the `challenge` and `relay`
//! tags of `ClientAuthentication` — signs it under the identity key, and
//! implements none of the signing or encryption traits. A client holding it
//! cannot be made to sign a profile, a relay list, a gift wrap or a commit,
//! whatever code reaches it.
//!
//! Like `HavenIdentityProofSigner`, it keeps the 32 secret bytes in a
//! [`Zeroizing`] buffer and rebuilds the [`Keys`] for each signature only.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use nostr::prelude::{
    ClientAuthentication, Event, FinalizeEvent, Keys, PublicKey, RelayUrl, SecretKey,
};
use nostr_sdk::authenticator::Authenticator;
use nostr_sdk::error::{Error, ErrorKind};
use zeroize::{ZeroizeOnDrop, Zeroizing};

/// The answer could not be signed. Fixed text: it names no challenge, relay
/// or key, so it can reach a log or an error string as it is (Security Rule
/// 15).
const UNSIGNED: &str = "the NIP-42 signer could not sign its answer";

/// A once-answering signer's refusal of every answer after its first; fixed
/// text, as [`UNSIGNED`].
const ANSWERED: &str = "the NIP-42 signer has answered its connection's one challenge";

/// Signs the identity key's answer to a relay's NIP-42 challenge, and nothing
/// else.
///
/// Built by `CircleManager::new` from the session's identity keys and handed
/// out as `CircleManager::nip42_signer()`; only `relay::verified::identity_client`
/// installs it on a relay client (`check_engine_client_options.sh` check 11).
pub struct Nip42Signer {
    /// The identity public key: every answer is signed under it.
    public_key: PublicKey,
    /// Shared by every [`Self::answering_once`] signer, never copied.
    secret: Arc<Nip42Secret>,
    /// `Some` on an [`Self::answering_once`] signer: whether it has answered.
    answered: Option<AtomicBool>,
}

/// The identity's 32 secret bytes.
#[derive(ZeroizeOnDrop)]
struct Nip42Secret {
    bytes: Zeroizing<[u8; 32]>,
}

impl Nip42Signer {
    /// Copies the key material out of `keys`; the reference is not kept.
    pub(crate) fn new(keys: &Keys) -> Self {
        Self {
            public_key: keys.public_key(),
            secret: Arc::new(Nip42Secret {
                bytes: Zeroizing::new(keys.secret_key().to_secret_bytes()),
            }),
            answered: None,
        }
    }

    /// This key, for a connection that answers one challenge: the first answer
    /// is signed and every later one refused.
    ///
    /// The pool asks for an answer to every challenge a relay sends, reports
    /// `Authenticated` only after the relay accepted one, and resends an
    /// auto-closing REQ refused with `auth-required:` when `Authenticated`
    /// follows (`nostr-sdk 0.45.6 relay/inner.rs:1360-1395`, `:1832-1876`,
    /// `:2225-2251`). Refused here, inside the pool's own call, the bound
    /// holds whatever the scheduler does: one `Authenticated` on the
    /// connection, so at most one resend.
    #[must_use]
    pub(crate) fn answering_once(&self) -> Self {
        Self {
            public_key: self.public_key,
            secret: Arc::clone(&self.secret),
            answered: Some(AtomicBool::new(false)),
        }
    }

    /// The identity public key every answer is signed under.
    #[must_use]
    pub const fn public_key(&self) -> PublicKey {
        self.public_key
    }

    /// The answer to `challenge` from the relay registered as `relay`.
    fn answer(&self, relay: &RelayUrl, challenge: &str) -> Result<Event, Error> {
        if self
            .answered
            .as_ref()
            .is_some_and(|answered| answered.swap(true, Ordering::Relaxed))
        {
            return Err(Error::with_static_message(ErrorKind::Rejected, ANSWERED));
        }
        let unsigned = || Error::with_static_message(ErrorKind::Other, UNSIGNED);
        let secret = SecretKey::from_slice(self.secret.bytes.as_ref()).map_err(|_| unsigned())?;
        ClientAuthentication::new(challenge, relay.clone())
            .finalize(&Keys::new(secret))
            .map_err(|_| unsigned())
    }
}

impl std::fmt::Debug for Nip42Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Not even the public key: it would tie a log line to an identity.
        f.debug_struct("Nip42Signer").finish_non_exhaustive()
    }
}

impl Authenticator for Nip42Signer {
    fn make_auth_event<'a>(
        &'a self,
        relay_url: &'a RelayUrl,
        challenge: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Event, Error>> + Send + 'a>> {
        let answer = self.answer(relay_url, challenge);
        Box::pin(async move { answer })
    }
}

#[cfg(test)]
mod tests {
    use nostr::prelude::{
        is_valid_auth_event, AsyncGetPublicKey, AsyncNip04, AsyncNip44, AsyncSignEvent,
        GetPublicKey, Kind, Nip04, Nip44, SignEvent, Tag,
    };

    use super::*;

    const CHALLENGE: &str = "challenge-7f3a91c2e4b8";
    const RELAY: &str = "wss://inbox.relay.example.com";

    fn relay() -> RelayUrl {
        RelayUrl::parse(RELAY).expect("a relay url")
    }

    /// The answer exactly as the pool asks for it (`InnerRelay::auth`).
    async fn answer(signer: &Nip42Signer, challenge: &str) -> Result<Event, Error> {
        signer.make_auth_event(&relay(), challenge).await
    }

    #[tokio::test]
    async fn it_signs_the_answer_the_pool_asks_for_under_the_identity_key() {
        let keys = Keys::generate();
        let signer = Nip42Signer::new(&keys);
        let event = answer(&signer, CHALLENGE)
            .await
            .expect("the answer is signed");
        assert!(event.verify().is_ok(), "the id or signature is wrong");
        assert_eq!(event.pubkey, keys.public_key());
        assert_eq!(event.kind, Kind::Authentication);
        assert_eq!(event.content, "");
        assert_eq!(
            event.tags.iter().map(Tag::as_slice).collect::<Vec<_>>(),
            [["challenge", CHALLENGE], ["relay", RELAY]],
        );
        assert!(
            is_valid_auth_event(&event, &relay(), CHALLENGE),
            "the pool would not send this answer"
        );
        assert_eq!(signer.public_key(), keys.public_key());
    }

    /// The relay chooses the challenge, and nothing it chooses changes what is
    /// signed: an authentication event with no content and the two tags.
    #[tokio::test]
    async fn whatever_the_challenge_says_the_answer_is_an_authentication_event_and_nothing_else() {
        let keys = Keys::generate();
        let signer = Nip42Signer::new(&keys);
        let long = "c".repeat(4096);
        for challenge in [
            "",
            " ",
            "\"],[\"p\",\"00ff\"",
            "{\"kind\":1,\"content\":\"sign me\"}",
            "relay",
            "wss://another.relay.example.com",
            long.as_str(),
        ] {
            let event = answer(&signer, challenge)
                .await
                .expect("the answer is signed");
            assert!(event.verify().is_ok());
            assert_eq!(event.pubkey, keys.public_key());
            assert_eq!(event.kind, Kind::Authentication);
            assert_eq!(event.content, "");
            assert_eq!(
                event.tags.iter().map(Tag::as_slice).collect::<Vec<_>>(),
                [["challenge", challenge], ["relay", RELAY]],
            );
        }
    }

    /// The answer names the relay it was asked for, as that relay's URL is
    /// spelled, so it is no answer to any other relay.
    #[tokio::test]
    async fn the_answer_names_the_relay_it_was_asked_for() {
        let signer = Nip42Signer::new(&Keys::generate());
        let other = RelayUrl::parse("wss://other.relay.example.com").expect("a relay url");
        let event = signer
            .make_auth_event(&other, CHALLENGE)
            .await
            .expect("the answer is signed");
        assert!(is_valid_auth_event(&event, &other, CHALLENGE));
        assert!(!is_valid_auth_event(&event, &relay(), CHALLENGE));
    }

    /// Stops compiling once the signer implements a trait that would let a
    /// caller choose what it signs, encrypts or decrypts: each `Held<Is>` impl
    /// applies only to a type with the bound, and a second applicable impl
    /// leaves the `_` below ambiguous.
    #[test]
    fn it_is_no_signer_of_anything_else_and_no_cipher() {
        trait Held<Marker> {
            const NOT: () = ();
        }
        impl<T: ?Sized> Held<()> for T {}
        macro_rules! implements_none_of {
            ($($bound:path),+ $(,)?) => {$({
                struct Is;
                impl<T: ?Sized + $bound> Held<Is> for T {}
                let () = <Nip42Signer as Held<_>>::NOT;
            })+};
        }
        implements_none_of!(
            SignEvent,
            AsyncSignEvent,
            GetPublicKey,
            AsyncGetPublicKey,
            Nip04,
            AsyncNip04,
            Nip44,
            AsyncNip44,
        );
    }

    #[test]
    fn nip42_signer_debug_redacts_both_keys() {
        let keys = Keys::generate();
        let signer = Nip42Signer::new(&keys);
        crate::assert_debug_redacted!(
            &signer,
            "Nip42Signer",
            &[
                keys.public_key().to_hex().as_str(),
                keys.secret_key().to_secret_hex().as_str(),
            ]
        );
    }

    /// One answer per connection, over the one key buffer: what a relay
    /// asks after it is refused in fixed words, and the session's signer keeps
    /// answering.
    #[tokio::test]
    async fn a_once_answering_signer_signs_one_answer_over_the_same_key() {
        let keys = Keys::generate();
        let signer = Nip42Signer::new(&keys);
        let once = signer.answering_once();
        assert!(
            Arc::ptr_eq(&signer.secret, &once.secret),
            "the once-answering signer holds a copy of the key"
        );

        let first = answer(&once, CHALLENGE)
            .await
            .expect("the first answer is signed");
        assert!(first.verify().is_ok());
        assert_eq!(first.pubkey, keys.public_key());
        for challenge in [CHALLENGE, "another-challenge"] {
            assert!(
                answer(&once, challenge).await
                    == Err(Error::with_static_message(ErrorKind::Rejected, ANSWERED)),
                "a second answer was signed, or refused in words other than the fixed text"
            );
        }
        for _ in 0..2 {
            answer(&signer, CHALLENGE)
                .await
                .expect("the session's signer answers every challenge");
        }
        answer(&signer.answering_once(), CHALLENGE)
            .await
            .expect("another connection answers its own challenge");
    }

    #[test]
    fn its_key_zeroizes_on_drop() {
        const fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}
        assert_zeroize_on_drop::<Nip42Secret>();
    }
}
