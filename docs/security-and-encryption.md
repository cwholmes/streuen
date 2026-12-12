# Security & Post-Quantum End-to-End Encryption

Because **Streuen** operates over a decentralized peer-to-peer network (including relays, Kademlia DHT nodes, and optional offline blind mailboxes), security cannot depend on trusting network intermediaries—or solely on classical transport encryption.

Streuen protects conversations using **defense in depth**: classical transport security at the libp2p layer **plus** a **Hybrid Post-Quantum End-to-End Encryption (E2EE) and Hybrid Signature** layer inside `streuen-storage` and `streuen-chat`, along with optional **Argon2id + AES-256-GCM** encryption at rest.

---

## Cryptographic Suite Summary

| Layer | Algorithm / Standard | Post-Quantum Status | Implementation |
| :--- | :--- | :--- | :--- |
| **Hybrid Key Encapsulation (KEM)** | **X25519** + **ML-KEM-1024** (NIST FIPS 203) combined via **HKDF-SHA512** | **Hybrid PQ-Safe** (NIST Category 5; remains secure if *either* X25519 or ML-KEM-1024 holds) | `crates/storage/src/crypto.rs` (`HybridKemKeypair`, `WrappedConversationKey`) |
| **Message Payload AEAD** | **AES-256-GCM** with random 96-bit nonce, per-message 16-byte salt + **HKDF-SHA512** derived key, and block-metadata **AAD** | **PQ-Safe** (~128-bit post-quantum security against Grover's algorithm) | `crates/storage/src/crypto.rs` (`ConversationKey`) & `crates/storage/src/dag.rs` |
| **Hybrid Signatures (Identity & Blocks)** | **Ed25519** + **ML-DSA-65** (NIST FIPS 204, domain context `streuen-ml-dsa-65-v1`) | **Hybrid PQ-Safe** (NIST Category 3; an attacker must break *both* Ed25519 and ML-DSA-65 to forge) | `crates/storage/src/identity.rs` & `crates/storage/src/dag.rs` |
| **Content Addressing** | **SHA-256** (`ContentHash`) | ~128-bit PQ preimage resistance | `crates/storage/src/hash.rs` |
| **Blind Mailbox Envelopes** | **AES-256-GCM** | **PQ-Safe** | `crates/storage/src/mailbox.rs` |
| **Local Storage at Rest** | **Argon2id** (32 MiB, `t=3`, `p=1`) + **AES-256-GCM** + Unix `0600` permissions | **PQ-Safe** symmetric protection | `crates/storage/src/crypto.rs` (`EncryptedAtRestEnvelope`) & `crates/storage/src/store.rs` |
| **Transport Encryption (libp2p)** | Noise XX (X25519 + ChaCha20-Poly1305), QUIC TLS 1.3, WebRTC DTLS | Classical only (defense-in-depth outer layer; app-layer E2EE protects against Harvest-Now-Decrypt-Later) | `crates/chat/src/libp2p/mod.rs` |
| **Memory Hygiene** | `zeroize` / `ZeroizeOnDrop` on KEM secrets, PQ signing keys, conversation keys, and temporary HKDF outputs | Reduces secret lifetime in RAM | `crates/storage/src/crypto.rs` |

---

## How End-to-End Message Encryption Works

### 1. Hybrid Key Encapsulation (Mitigating "Harvest Now, Decrypt Later")

Every Streuen device generates three distinct keypairs on initialization (persisted locally):
1. **Ed25519 (`libp2p::identity::Keypair`)** — libp2p `PeerId` & classical signature.
2. **ML-DSA-65 (`PqSigningKeypair`, FIPS 204)** — post-quantum digital signature.
3. **Hybrid KEM (`HybridKemKeypair`: X25519 + ML-KEM-1024, FIPS 203)** — post-quantum key agreement.

All three public keys are bound into the user's **hybrid-signed `IdentityChain`**. Whenever peers connect, they exchange and cryptographically verify each other's `IdentityChain` (checking both Ed25519 and ML-DSA-65 signatures back to Genesis).

To distribute a conversation's 256-bit `ConversationKey` to a contact's device (or to a newly paired sibling device):

```mermaid
sequenceDiagram
    participant Sender as Sender Device
    participant Net as libp2p Network (Noise / QUIC / Relay)
    participant Recip as Recipient Device

    Note over Sender: Look up Recipient's verified HybridKemPublicKey<br/>(X25519_pk + ML-KEM-1024_pk) from IdentityChain
    Sender->>Sender: 1. Ephemeral X25519 DH -> ss_x25519
    Sender->>Sender: 2. ML-KEM-1024 Encaps -> (ct_mlkem, ss_mlkem)
    Sender->>Sender: 3. HKDF-SHA512(ss_x25519 || ss_mlkem || context) -> wrap_key
    Sender->>Sender: 4. AES-256-GCM(wrap_key, AAD, conv_key) -> WrappedConversationKey
    Sender->>Net: Send WrappedConversationKey + Encrypted MessageBlock
    Net->>Recip: Deliver over encrypted libp2p stream
    Recip->>Recip: 5. Decapsulate X25519 + ML-KEM-1024 -> wrap_key
    Recip->>Recip: 6. Unwrap AES-256-GCM -> conv_key
    Recip->>Recip: 7. Verify Ed25519 + ML-DSA-65 + SHA-256 hash
    Recip->>Recip: 8. Decrypt MessageBlock with per-message key + AAD
```

Because the conversation key is wrapped with **both** X25519 and ML-KEM-1024, even an adversary who records all encrypted libp2p traffic today and later builds a quantum computer capable of breaking Noise's X25519 handshake still cannot unwrap the `ConversationKey` or decrypt the stored Merkle DAG blocks.

### 2. Per-Message Key Derivation & AAD Binding

When authoring a message (`LocalStore::append_encrypted_message`):
1. A fresh random **16-byte salt** and **12-byte nonce** are generated via the OS/Web CSPRNG (`getrandom`).
2. A unique one-time **AES-256-GCM message key** is derived via `HKDF-SHA512(salt, conversation_key.secret, "streuen-msg-aead-key-v1" || epoch)`. Two messages never encrypt under the same AES key.
3. **Additional Authenticated Data (AAD)** binds the ciphertext to the exact Merkle DAG metadata:
   `(conversation_id, parents, author_user_id, author_device, lamport_clock, timestamp_ms)`.
   If anyone attempts to transplant a valid ciphertext into another conversation, forge a different author, or replay it at a different DAG position, AES-256-GCM authentication fails.
4. The encrypted `MessagePayload::Encrypted` is placed inside the `MessageBlock`, hashed (`ContentHash`), and **dual-signed with Ed25519 + ML-DSA-65**.

### 3. Device Pairing & Multi-Device Key Transfer

When pairing a second device (e.g., linking a phone to a desktop):
- The new device sends its Ed25519, ML-DSA-65, and Hybrid X25519 + ML-KEM-1024 public keys in `SyncRequest::PairDevice` authenticated with the one-time 256-bit `pairing_secret`.
- The host device authorizes all three public keys on the `IdentityChain` (hybrid-signed), wraps every retained conversation epoch key to the new device's `HybridKemPublicKey`, and sends them in `SyncResponse::PairAccepted`.
- Thereafter, newly received encrypted messages and keys are automatically fanned out and wrapped to connected sibling devices.

### 4. Device Revocation & Epoch Key Rotation

When `ChatApp::revoke_device` revokes a lost or stolen device:
1. A hybrid-signed `IdentityAction::RevokeDevice` entry is appended to the `IdentityChain`.
2. Every `ConversationKeyRing` rotates to a fresh 256-bit key (`epoch + 1`) so future messages cannot be decrypted by the revoked device, while older epoch keys remain in the ring of active devices so historical messages stay readable.

---

## Encryption at Rest (`FileStorage`)

On native platforms (`streuen-chat-cli`), `FileStorage` protects `streuen_state.json` (which contains private keys, conversation keys, contacts, and synced DAGs):
- **Restrictive permissions:** Always writes atomically (`tmp` + `rename`) and enforces Unix mode `0600` (owner read/write only).
- **Passphrase encryption (`STREUEN_PASSPHRASE`):** When `STREUEN_PASSPHRASE` is set in the environment, `FileStorage` derives a 256-bit key with **Argon2id** (`m=32 MiB`, `t=3`, `p=1`, random 16-byte salt) and wraps the entire state file in an **AES-256-GCM** `EncryptedAtRestEnvelope`.

```sh
STREUEN_PASSPHRASE="your-strong-passphrase" cargo run --bin streuen-chat-cli
```

---

## Threat Model & Honest Security Boundaries

| Threat | Protection Status |
| :--- | :--- |
| **Passive network eavesdropper (classical or future quantum "Harvest Now, Decrypt Later")** | **Protected.** Message payloads and wrapped conversation keys use Hybrid X25519 + ML-KEM-1024 + AES-256-GCM. |
| **Compromised Circuit Relay or Blind Mailbox node** | **Protected against content disclosure.** Relays see Noise ciphertext; mailboxes see AES-256-GCM envelopes; stored blocks contain AES-256-GCM ciphertext. |
| **Message tampering / history forgery / rogue device injection** | **Protected.** Content hashes + dual Ed25519 & ML-DSA-65 signatures + `IdentityChain` authorization + AAD binding detect any modification. |
| **Lost / stolen secondary device** | **Mitigated.** Revoking the device updates the hybrid-signed `IdentityChain` and rotates conversation key epochs for future messages. |
| **Traffic / metadata analysis (IP addresses, `PeerId`s, message timing, DAG graph shape)** | **Not hidden from relays/peers.** Private rotating rendezvous namespaces hide *who* is searching for *whom*, but relays still observe IP/PeerId metadata and message sizes. |
| **Dynamic per-message asymmetric ratcheting (Double Ratchet / PQ-MLS)** | **Planned future hardening.** Currently conversation keys use per-message HKDF derivation + epoch rotation on revocation; adding a full Double Ratchet (DMs) and MLS (large channels) will further strengthen continuous forward secrecy and post-compromise security. |
| **Compromised local OS / malware on an unlocked endpoint** | **Out of scope** (standard for E2EE messaging—encrypting at rest with `STREUEN_PASSPHRASE` protects powered-off/stolen disks, not live memory on a compromised OS). |
