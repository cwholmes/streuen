# Security & Post-Quantum End-to-End Encryption

- **Scope:** Hybrid post-quantum KEM/signatures, per-message and per-packet AEAD, at-rest encryption, memory hygiene, and threat model.
- **Primary sources:** [`crates/storage/src/crypto/`](../crates/storage/src/crypto/), [`crates/storage/src/identity/`](../crates/storage/src/identity/), [`crates/storage/src/store/keys.rs`](../crates/storage/src/store/keys.rs), [`crates/storage/src/store/backend.rs`](../crates/storage/src/store/backend.rs)
- **Related docs:** [Index](./README.md) · [Identity & Multi-Device](./identity-and-multi-device.md) · [Voice & Video Calls](./voice-and-video-calls.md)

---

## Cryptographic Suite

| Layer | Algorithms | Post-Quantum Status | Source |
| :--- | :--- | :--- | :--- |
| **Hybrid KEM** | X25519 + ML-KEM-1024 (FIPS 203) + HKDF-SHA512 | Hybrid PQ-safe (NIST Cat. 5; secure if *either* holds) | [`crypto/kem.rs`](../crates/storage/src/crypto/kem.rs) |
| **Hybrid Signatures** | Ed25519 + ML-DSA-65 (FIPS 204, ctx `streuen-ml-dsa-65-v1`) | Hybrid PQ-safe (NIST Cat. 3; attacker must break *both*) | [`crypto/pq_sig.rs`](../crates/storage/src/crypto/pq_sig.rs), [`identity/chain.rs`](../crates/storage/src/identity/chain.rs) |
| **Message & Media AEAD** | AES-256-GCM + random 16 B salt + HKDF-SHA512 subkey + bound AAD | PQ-safe (~128-bit vs. Grover) | [`crypto/conversation.rs`](../crates/storage/src/crypto/conversation.rs) |
| **Content Hashing** | SHA-256 (`ContentHash`) | ~128-bit PQ preimage resistance | [`hash.rs`](../crates/storage/src/hash.rs) |
| **Blind Mailboxes** | AES-256-GCM | PQ-safe | [`mailbox.rs`](../crates/storage/src/mailbox.rs) |
| **At-Rest Storage** | Argon2id (32 MiB, `t=3`, `p=1`) + AES-256-GCM + `0600` perms | PQ-safe symmetric | [`crypto/at_rest.rs`](../crates/storage/src/crypto/at_rest.rs), [`store/backend.rs`](../crates/storage/src/store/backend.rs) |
| **Transport (Outer)** | libp2p Noise XX / QUIC TLS 1.3 / WebRTC DTLS | Classical outer layer | [`crates/chat/src/network/libp2p/mod.rs`](../crates/chat/src/network/libp2p/mod.rs) |
| **Memory Hygiene** | `Zeroizing` / `ZeroizeOnDrop` + redacted `Debug` on all secret types | Minimizes secret exposure in RAM & logs | [`crypto/`](../crates/storage/src/crypto/), [`store/backend.rs`](../crates/storage/src/store/backend.rs) |

---

## Key Distribution & Message Encryption

Every device generates three persisted keypairs bound into its user's hybrid-signed `IdentityChain`:
1. `SigningKeypair` (Ed25519 — `PeerId` & classical signature)
2. `PqSigningKeypair` (ML-DSA-65 — PQ signature)
3. `HybridKemKeypair` (X25519 + ML-KEM-1024 — PQ key agreement)

```mermaid
sequenceDiagram
    participant S as Sender Device
    participant N as P2P Network / Relay
    participant R as Recipient Device

    S->>S: Ephemeral X25519 DH + ML-KEM-1024 Encaps -> HKDF-SHA512 -> wrap_key
    S->>S: AES-256-GCM(wrap_key, AAD, ConversationKey) -> WrappedConversationKey
    S->>N: DeliverConversationKey + Encrypted MessageBlock
    N->>R: Deliver over Noise / QUIC / WebRTC
    R->>R: Decapsulate X25519 + ML-KEM-1024 -> unwrap ConversationKey
    R->>R: Verify Ed25519 + ML-DSA-65 + SHA-256 -> decrypt with per-message key + AAD
```

### Per-Message & Per-Packet Key Derivation

- **Messages (`store/channels.rs`):** Each `MessagePayload::Encrypted` generates a fresh 16-byte `salt` and 12-byte `nonce`, derives a one-time AES-256-GCM key via `HKDF-SHA512(salt, key.secret, "streuen-msg-aead-key-v1" || epoch)`, and binds `(conversation_id, parents, author_user_id, author_device, lamport_clock, timestamp_ms)` as AAD.
- **Call media (`media_plane/key_cache.rs`):** Each audio/video packet derives its own per-packet key with `media_packet_aad = "streuen-media-v1|<conv>|<origin_peer>|<kind>|<seq>"`, leaving `hop_count` outside the AAD so authorized call relays can forward ciphertext without decrypting or forging sender/sequence metadata.
- **Revocation & rotation (`store/identity.rs`):** Revoking a device appends `IdentityAction::RevokeDevice` and rotates every `ConversationKeyRing` to `epoch + 1` (retaining historical epoch keys on active devices for past messages).

---

## Local Storage At Rest

On native platforms, `FileStorage` writes `streuen_state.json` atomically (`tmp` + `rename`) with Unix mode `0600`. Setting `STREUEN_PASSPHRASE` wraps the entire file in an `EncryptedAtRestEnvelope` (Argon2id + AES-256-GCM):

```sh
STREUEN_PASSPHRASE="your-strong-passphrase" cargo run --bin streuen-chat-gui
```

---

## Threat Model

| Threat | Current Protection |
| :--- | :--- |
| **Passive eavesdropper / Harvest-Now-Decrypt-Later** | **Protected** — Hybrid X25519 + ML-KEM-1024 + AES-256-GCM protects wrapped keys, messages, and call media. |
| **Compromised relay, peer-relay, or blind mailbox** | **Protected against content disclosure** — Relays/mailboxes only observe ciphertext. |
| **Message tampering / history forgery / rogue device** | **Protected** — Content hashes, dual Ed25519 + ML-DSA-65 signatures, `IdentityChain` verification, and AAD binding. |
| **Lost / stolen secondary device** | **Mitigated** — `revoke_device` updates the `IdentityChain` and rotates conversation key epochs for future traffic. |
| **Traffic / metadata analysis (IPs, `PeerId`s, timing)** | **Not hidden** from direct peers/relays (rotating rendezvous namespaces hide discovery relationships only). |
| **Per-message asymmetric ratcheting (Double Ratchet / MLS)** | **Not yet implemented** — see [Future Improvements](./future-improvements.md). |
| **Compromised unlocked endpoint OS** | **Out of scope** (at-rest encryption protects powered-off/stolen disks, not live memory). |
