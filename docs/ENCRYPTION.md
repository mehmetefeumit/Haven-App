# Encryption in Haven

A factual inventory of the cryptography Haven uses and the open-source libraries
that provide it. All cryptography runs in the Rust core (`haven-core`) and is
exposed to the Flutter app via `flutter_rust_bridge`; the Dart side performs no
cryptography of its own (it only persists secrets through OS secure storage — see
§5). Versions below are taken from `haven-core/Cargo.lock`, with the app's
lockfile (`haven/rust_builder/Cargo.lock`) noted where it differs, and the Dart
package's from `haven/pubspec.yaml`.

---

## 1. End-to-end group messaging — MLS (Marmot)

Haven encrypts every location update and message to a group using **MLS
(Messaging Layer Security, [RFC 9420](https://www.rfc-editor.org/rfc/rfc9420))**,
as specified by the **Marmot protocol**. The MLS ciphersuite is **`0x0001` —
`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`**:

| Function | Algorithm | Provided by |
|---|---|---|
| Key encapsulation (KEM) | DHKEM(X25519, HKDF-SHA256) | `x25519-dalek`, `curve25519-dalek` |
| AEAD (message encryption) | AES-128-GCM | `aes-gcm`, `aes` |
| Hash / KDF | SHA-256, HKDF-SHA256 | `sha2`, `hkdf`, `hmac` |
| Signatures | Ed25519 | `ed25519-dalek` |
| Hybrid public-key encryption | HPKE ([RFC 9180](https://www.rfc-editor.org/rfc/rfc9180)) | `hpke-rs` |

- **MLS implementation:** OpenMLS, using its `openmls_rust_crypto` provider —
  https://github.com/openmls/openmls
- **Marmot SDK wrapper (MDK):** https://github.com/marmot-protocol/mdk
- **Marmot protocol spec:** https://github.com/marmot-protocol/marmot
- **Outer kind-445 layer:** each group event's content is
  `base64(nonce ‖ ciphertext)`, ChaCha20-Poly1305 under
  `group_event_key = MLS-Exporter("marmot", "group-event", 32)` with a random
  12-byte nonce and empty AAD — `chacha20poly1305`, through MDK's
  `transport-nostr-peeler`.

> Note: `openmls_rust_crypto` also bundles ChaCha20-Poly1305 and ML-KEM
> (post-quantum, via `libcrux-ml-kem`) for *other* MLS ciphersuites. Haven's
> selected ciphersuite is the classical `0x0001` above, so MLS itself exercises
> neither; ChaCha20-Poly1305 is used only by the outer kind-445 layer.

## 2. Nostr identity & encrypted events — secp256k1 + NIP-44 / NIP-59

- **Identity & signatures:** secp256k1 Schnorr signatures
  ([BIP-340](https://github.com/bitcoin/bips/blob/master/bip-0340.mediawiki)) —
  `secp256k1` (Rust bindings to Bitcoin Core's libsecp256k1), `bitcoin_hashes`.
- **Payload encryption ([NIP-44](https://github.com/nostr-protocol/nips/blob/master/44.md) v2):**
  ChaCha20 (256-bit) for confidentiality + HMAC-SHA256 for authentication, with the
  conversation key derived from a secp256k1 ECDH shared secret via HKDF-SHA256 —
  `chacha20`, `hmac`, `sha2`, `hkdf`.
- **Sealed delivery ([NIP-59](https://github.com/nostr-protocol/nips/blob/master/59.md)
  gift wrap, kind 1059):** events are wrapped with NIP-44 using single-use ephemeral
  keys.

Implementation: `nostr` / `nostr-sdk` (rust-nostr) — https://github.com/rust-nostr/nostr
· secp256k1 bindings — https://github.com/rust-bitcoin/rust-secp256k1 (wrapping
https://github.com/bitcoin-core/secp256k1).

## 3. Local database at rest — SQLCipher

The MLS group state, circle metadata and map-tile databases are encrypted with
**SQLCipher** (4.17, built by `libsqlite3-sys` from `rusqlite@5ae7fdf`).
SQLCipher's defaults are AES-256-CBC for page data, HMAC-SHA512 for per-page
authentication, and PBKDF2-HMAC-SHA512 for key derivation
([SQLCipher design](https://www.zetetic.net/sqlcipher/design/)); the circle and
tile databases pass a raw 256-bit key, which bypasses the KDF. The underlying
cipher primitives are provided by **OpenSSL** (statically vendored into the build).
Each database key is 32 random bytes Haven generates and holds in the OS keyring (§5).

- SQLCipher — https://github.com/sqlcipher/sqlcipher
- `rusqlite` (SQLite bindings) — https://github.com/rusqlite/rusqlite
- `libsqlite3-sys` with `bundled-sqlcipher-vendored-openssl` — https://github.com/rusqlite/rusqlite/tree/master/libsqlite3-sys
- OpenSSL — https://github.com/openssl/openssl · Rust `openssl-sys` — https://github.com/sfackler/rust-openssl

## 4. Transport — TLS (WebSocket to Nostr relays)

Connections to Nostr relays use WebSocket-over-TLS (`wss://`). TLS is provided by
**rustls** with the **ring** crypto backend; certificate verification uses
`rustls-webpki` with `webpki-roots`, over `tokio-tungstenite`.

- rustls — https://github.com/rustls/rustls
- ring — https://github.com/briansmith/ring
- tokio-tungstenite — https://github.com/snapview/tokio-tungstenite

## 5. Key storage & secret handling (OS-provided)

Haven does not implement its own at-rest key encryption for secrets; it relies on
platform secure storage:

- **SQLCipher database key (Rust core):** stored via platform keyring backends from
  the [keyring-rs](https://github.com/open-source-cooperative/keyring-rs) ecosystem
  — `apple-native-keyring-store` (iOS/macOS Keychain),
  `windows-native-keyring-store` (Windows Credential Manager),
  `android-native-keyring-store` (Android Keystore). Linux is not a supported
  platform: it has no store, and keyring setup there returns an error.
- **Nostr identity secret bytes (Flutter):**
  [`flutter_secure_storage`](https://github.com/juliansteenbakker/flutter_secure_storage)
  (iOS Keychain / Android Keystore / etc.).
- **In-memory secrets** are wiped with
  [`zeroize`](https://github.com/RustCrypto/utils/tree/master/zeroize).

## 6. Dependency reference (versions + sources)

| Crate | Version | Role | Source |
|---|---|---|---|
| `openmls` | 0.8.1, git `59e7d3b` (the fork MDK requires) | MLS protocol engine | https://github.com/erskingardner/openmls |
| `openmls_rust_crypto` | 0.5.1, same fork | MLS crypto provider | https://github.com/erskingardner/openmls |
| `hpke-rs` | 0.7.0 | HPKE (RFC 9180) | https://github.com/cryspen/hpke-rs |
| `cgka-session` / `cgka-engine` / `cgka-traits` / `storage-sqlite` / `transport-nostr-peeler` / `transport-nostr-adapter` | 0.10.4, git `fcc85edd` | Marmot SDK: MLS engine, session, encrypted storage, kind-445 wrap | https://github.com/marmot-protocol/mdk |
| `aes-gcm` | 0.10.3 | AES-GCM AEAD (MLS) | https://github.com/RustCrypto/AEADs |
| `aes` | 0.8.4 | AES block cipher | https://github.com/RustCrypto/block-ciphers |
| `chacha20` | 0.9.1, 0.10.1 (0.10.2 in the app's lockfile) | ChaCha20 stream cipher (NIP-44) | https://github.com/RustCrypto/stream-ciphers |
| `chacha20poly1305` | 0.10.1 | ChaCha20-Poly1305 AEAD (kind-445 outer layer) | https://github.com/RustCrypto/AEADs |
| `poly1305` | 0.8.0 | Poly1305 MAC | https://github.com/RustCrypto/universal-hashes |
| `ed25519-dalek` | 2.2.0 | Ed25519 signatures (MLS) | https://github.com/dalek-cryptography/curve25519-dalek |
| `x25519-dalek` | 2.0.1, 3.0.0 | X25519 ECDH (MLS) | https://github.com/dalek-cryptography/curve25519-dalek |
| `curve25519-dalek` | 4.1.3, 5.1.0 | Curve25519 field/group ops | https://github.com/dalek-cryptography/curve25519-dalek |
| `secp256k1` | 0.29.1 | secp256k1 Schnorr/ECDH (Nostr) | https://github.com/rust-bitcoin/rust-secp256k1 |
| `bitcoin_hashes` | 0.14.1 | Hashes for Nostr/secp256k1 | https://github.com/rust-bitcoin/rust-bitcoin |
| `sha2` | 0.10.9, 0.11.0 | SHA-256/512 | https://github.com/RustCrypto/hashes |
| `hkdf` | 0.12.4, 0.13.0 | HKDF key derivation | https://github.com/RustCrypto/KDFs |
| `hmac` | 0.12.1, 0.13.0 | HMAC | https://github.com/RustCrypto/MACs |
| `pbkdf2` | 0.12.2 | PBKDF2 (also used by SQLCipher via OpenSSL) | https://github.com/RustCrypto/password-hashes |
| `aead` | 0.5.2 | AEAD traits | https://github.com/RustCrypto/traits |
| `libcrux-ml-kem` | 0.0.10 | ML-KEM (post-quantum; alt MLS suites, unused) | https://github.com/cryspen/libcrux |
| `zeroize` | 1.9.0 (1.9.2 in the app's lockfile) | Secret zeroization | https://github.com/RustCrypto/utils/tree/master/zeroize |
| `rustls` | 0.23.49 | TLS for relay connections | https://github.com/rustls/rustls |
| `ring` | 0.17.14 | rustls crypto backend | https://github.com/briansmith/ring |
| `rusqlite` | 0.40.1 | SQLite bindings | https://github.com/rusqlite/rusqlite |
| `libsqlite3-sys` | 0.38.1, git `5ae7fdf` | SQLCipher 4.17 (bundled, vendored OpenSSL) | https://github.com/rusqlite/rusqlite |
| `nostr` / `nostr-sdk` | 0.44 | Nostr keys, NIP-44, NIP-59 | https://github.com/rust-nostr/nostr |
| `flutter_secure_storage` | 11.2.x (iOS implementation `flutter_secure_storage_darwin` ≥0.4.3) | OS-backed secret storage (Dart) | https://github.com/juliansteenbakker/flutter_secure_storage |

## 7. iOS export-compliance declaration

Haven declares **`ITSAppUsesNonExemptEncryption = false`** in
`haven/ios/Runner/Info.plist` (no `ITSEncryptionExportComplianceCode`). Basis: all
of the cryptography inventoried above is **open source** and uses only **standard,
published algorithms** — none proprietary or home-grown — so it is treated as
exempt on the publicly-available-source basis. This is the same declaration shipped
by other open-source apps that implement their own end-to-end / strong
cryptography (not just OS HTTPS):

| App | What it is | `ITSAppUsesNonExemptEncryption` | Source (Info.plist) |
|---|---|---|---|
| Signal | E2E messenger (Signal Protocol / double ratchet) | `false` | https://github.com/signalapp/Signal-iOS/blob/main/Signal/Signal-Info.plist |
| SimpleX Chat | E2E messenger, no user identifiers | `false` | https://github.com/simplex-chat/simplex-chat/blob/master/apps/ios/SimpleX--iOS--Info.plist |
| Session | E2E messenger (onion-routed) | `false` | https://github.com/oxen-io/session-ios/blob/dev/Session/Meta/Session-Info.plist |
| WireGuard | VPN with its own modern crypto (Curve25519/ChaCha20-Poly1305) | `false` | https://github.com/WireGuard/wireguard-apple/blob/master/Sources/WireGuardApp/UI/iOS/Info.plist |
| Tuta (Tutanota) | E2E encrypted email/calendar | `false` | https://github.com/tutao/tutanota/blob/master/app-ios/tutanota/Info.plist |
| BlueWallet | Open-source Bitcoin/Lightning wallet | `false` | https://github.com/BlueWallet/BlueWallet/blob/master/ios/BlueWallet/Info.plist |

(None of the above carry an `ITSEncryptionExportComplianceCode`, matching Haven's
declaration. For contrast, some apps instead declare `true` with a compliance code —
e.g. Element/Matrix and Bitwarden — which is the alternative, more conservative
posture.)

> This documents the technical declaration only; it is not legal advice. Confirm
> the export-compliance posture (and France/ANSSI, if distributing there) with a
> qualified attorney before a public (non-TestFlight) launch.
