use streuen_storage::*;

#[test]
fn encrypted_merkle_dag_blocks_hide_plaintext_and_bind_aad() {
    let mut alice = LocalStore::load_or_init(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob = LocalStore::load_or_init(
        "Bob".into(),
        "Phone".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    let conv_id = ConversationId::direct(alice.user_id(), bob.user_id());
    let block = alice
        .append_encrypted_message(
            conv_id.clone(),
            MessagePayload::Text {
                body: "Top secret post-quantum message!".into(),
            },
        )
        .unwrap();

    // Wire block payload MUST be encrypted ciphertext, NOT plaintext.
    assert!(block.is_encrypted());
    assert!(block.pq_signature.is_some());
    let wire_json = serde_json::to_string(&block).unwrap();
    assert!(!wire_json.contains("Top secret post-quantum message!"));

    // Alice wraps the conversation key to Bob's Hybrid X25519 + ML-KEM-1024 public key.
    let wrapped = alice
        .wrap_conversation_key_for_kem(&conv_id, bob.device_hybrid_kem_public_key())
        .unwrap()
        .unwrap();

    // Bob imports Alice's IdentityChain, unwraps the PQ key, verifies & decrypts the block.
    bob.upsert_identity_chain(alice.identity_chain().clone())
        .unwrap();
    bob.unwrap_and_store_conversation_key(&wrapped).unwrap();
    assert!(bob.insert_remote_block(block.clone()).unwrap());

    let decrypted = bob.decrypted_messages_for(&conv_id);
    assert_eq!(
        decrypted[0].text_body(),
        Some("Top secret post-quantum message!")
    );

    // Transplanting ciphertext to a different lamport_clock breaks AAD authentication.
    let mut forged = block;
    forged.lamport_clock += 1;
    assert!(
        forged
            .decrypt_payload(bob.conversation_key_ring(&conv_id))
            .is_err()
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn encrypted_file_storage_protects_state_at_rest_with_argon2id() {
    let tmp_dir = std::env::temp_dir().join(format!("streuen_enc_store_test_{}", now_ms()));
    let conv_id = ConversationId::channel("secret");

    let (orig_uid, orig_peer, msg_id) = {
        let mut store = LocalStore::load_or_init(
            "Cody".into(),
            "Workstation".into(),
            Box::new(FileStorage::with_passphrase(
                &tmp_dir,
                "correct-horse-battery-staple".into(),
            )),
        )
        .unwrap();
        let block = store
            .append_encrypted_message(
                conv_id.clone(),
                MessagePayload::Text {
                    body: "Classified on-disk text!".into(),
                },
            )
            .unwrap();
        (store.user_id().clone(), store.device_peer_id(), block.id)
    };

    // Raw file on disk must NOT contain plaintext display name or message.
    let disk_raw = std::fs::read_to_string(tmp_dir.join("streuen_state.json")).unwrap();
    assert!(disk_raw.contains("streuen-argon2id-aes256gcm-v1"));
    assert!(!disk_raw.contains("Classified on-disk text!"));
    assert!(!disk_raw.contains("Workstation"));

    // Wrong passphrase must fail to unlock.
    let wrong = LocalStore::load_or_init(
        "Ignored".into(),
        "Ignored".into(),
        Box::new(FileStorage::with_passphrase(&tmp_dir, "wrong-pass".into())),
    );
    assert!(wrong.is_err());

    // Correct passphrase unlocks identity, keys, and decrypts the message.
    let reloaded = LocalStore::load_or_init(
        "Ignored".into(),
        "Ignored".into(),
        Box::new(FileStorage::with_passphrase(
            &tmp_dir,
            "correct-horse-battery-staple".into(),
        )),
    )
    .unwrap();
    assert_eq!(reloaded.user_id(), &orig_uid);
    assert_eq!(reloaded.device_peer_id(), orig_peer);
    let msgs = reloaded.decrypted_messages_for(&conv_id);
    assert_eq!(msgs[0].id, msg_id);
    assert_eq!(msgs[0].text_body(), Some("Classified on-disk text!"));

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn channel_creation_and_member_invite_verification() {
    let mut alice = LocalStore::load_or_init(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob = LocalStore::load_or_init(
        "Bob".into(),
        "Desktop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    let (chan_id, _genesis) = alice.create_channel("#engineering".into()).unwrap();
    alice
        .invite_to_channel(&chan_id, "engineering".into(), bob.user_id().clone())
        .unwrap();
    alice
        .append_encrypted_message(
            chan_id.clone(),
            MessagePayload::Text {
                body: "Welcome to encrypted #engineering!".into(),
            },
        )
        .unwrap();

    let wrapped = alice
        .wrap_conversation_key_for_kem(&chan_id, bob.device_hybrid_kem_public_key())
        .unwrap()
        .unwrap();
    let blocks: Vec<MessageBlock> = alice
        .conversation(&chan_id)
        .unwrap()
        .ordered_blocks()
        .into_iter()
        .cloned()
        .collect();
    let added = bob
        .accept_channel_invite(
            chan_id.clone(),
            "engineering".into(),
            alice.identity_chain().clone(),
            vec![wrapped],
            blocks,
            vec![alice.identity_chain().clone()],
        )
        .unwrap();
    assert_eq!(added, 3);
    let decrypted = bob.decrypted_messages_for(&chan_id);
    assert_eq!(
        decrypted.last().unwrap().text_body(),
        Some("Welcome to encrypted #engineering!")
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn migrates_legacy_state_missing_pq_keypairs_on_startup() {
    let tmp_dir = std::env::temp_dir().join(format!("streuen_legacy_mig_{}", now_ms()));
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let root_kp = SigningKeypair::generate_ed25519();
    let dev_kp = SigningKeypair::generate_ed25519();
    let legacy_ts = 1_700_000_000_000u64;
    let orig_uid = UserId::from_root_keypair(&root_kp);
    let orig_peer = dev_kp.public().to_peer_id();

    #[derive(serde::Serialize)]
    enum LegacyIdentityAction {
        Genesis {
            root_public_key: Vec<u8>,
            initial_device_peer_id: PeerId,
            initial_device_public_key: Vec<u8>,
            device_name: String,
        },
    }
    #[derive(serde::Serialize)]
    struct LegacyEntryBody<'a> {
        seq: u64,
        prev: Option<ContentHash>,
        timestamp_ms: u64,
        action: &'a LegacyIdentityAction,
        signer_public_key: &'a [u8],
    }

    let root_pub_bytes = root_kp.public().encode_protobuf();
    let dev_pub_bytes = dev_kp.public().encode_protobuf();
    let legacy_action = LegacyIdentityAction::Genesis {
        root_public_key: root_pub_bytes.clone(),
        initial_device_peer_id: orig_peer,
        initial_device_public_key: dev_pub_bytes,
        device_name: "OldCLI".into(),
    };
    let legacy_body = LegacyEntryBody {
        seq: 0,
        prev: None,
        timestamp_ms: legacy_ts,
        action: &legacy_action,
        signer_public_key: &root_pub_bytes,
    };
    let canonical = serde_json::to_vec(&legacy_body).unwrap();
    let legacy_entry_id = ContentHash::digest(&canonical);
    let legacy_sig = root_kp.sign(&canonical).unwrap();
    let legacy_chain_json = serde_json::json!({
        "user_id": orig_uid,
        "root_public_key": root_pub_bytes,
        "entries": [{
            "id": legacy_entry_id,
            "seq": 0u64,
            "prev": serde_json::Value::Null,
            "timestamp_ms": legacy_ts,
            "action": legacy_action,
            "signer_public_key": root_pub_bytes,
            "signature": legacy_sig,
        }]
    });

    let conv_id = ConversationId::channel("general");
    let mut legacy_log = ConversationLog::new(conv_id.clone());
    let old_msg = legacy_log
        .append_local(
            orig_uid.clone(),
            &dev_kp,
            legacy_ts + 10,
            MessagePayload::Text {
                body: "Pre-PQ message".into(),
            },
        )
        .unwrap();

    let mut legacy_account = AccountStateLog::new();
    legacy_account
        .append_local(
            &dev_kp,
            legacy_ts,
            AccountStateOp::SetDisplayName {
                name: "LegacyUser".into(),
                updated_at_ms: legacy_ts,
            },
        )
        .unwrap();

    let mut known_identities = serde_json::Map::new();
    known_identities.insert(orig_uid.to_string(), legacy_chain_json.clone());
    let mut conversations = std::collections::BTreeMap::new();
    conversations.insert(conv_id.clone(), legacy_log);

    let legacy_json = serde_json::json!({
        "display_name": "LegacyUser",
        "device_name": "OldCLI",
        "root_keypair_protobuf": root_kp.to_protobuf_encoding().unwrap(),
        "device_keypair_protobuf": dev_kp.to_protobuf_encoding().unwrap(),
        "identity_chain": legacy_chain_json,
        "known_identities": known_identities,
        "conversations": conversations,
        "account_state": legacy_account,
    });
    std::fs::write(
        tmp_dir.join("streuen_state.json"),
        serde_json::to_vec_pretty(&legacy_json).unwrap(),
    )
    .unwrap();

    // 1. Startup must succeed and automatically migrate PQ + Hybrid KEM keys.
    let mut migrated = LocalStore::load_or_init(
        "Me".into(),
        "CLI".into(),
        Box::new(FileStorage::new(&tmp_dir)),
    )
    .unwrap();

    assert_eq!(migrated.user_id(), &orig_uid);
    assert_eq!(migrated.device_peer_id(), orig_peer);
    assert_eq!(migrated.display_name(), "LegacyUser");
    assert!(migrated.identity_chain().verify().is_ok());
    assert!(
        migrated
            .identity_chain()
            .device_pq_signing_key(&orig_peer)
            .is_some()
    );
    assert!(
        migrated
            .identity_chain()
            .device_kem_public_key(&orig_peer)
            .is_some()
    );
    assert!(migrated.conversation_key_ring(&conv_id).is_some());

    // Legacy pre-upgrade block still verifies and reads cleanly.
    old_msg.verify(migrated.identity_chain()).unwrap();

    // 2. Sending a new message after migration uses full E2EE + ML-DSA-65 signature.
    let new_block = migrated
        .append_encrypted_message(
            conv_id.clone(),
            MessagePayload::Text {
                body: "Post-upgrade PQ message".into(),
            },
        )
        .unwrap();
    assert!(new_block.is_encrypted());
    assert!(new_block.pq_signature.is_some());
    new_block.verify(migrated.identity_chain()).unwrap();

    let chain_len_after_mig = migrated.identity_chain().entries.len();

    // 3. Reloading a second time succeeds without appending another migration entry.
    let reloaded = LocalStore::load_or_init(
        "Me".into(),
        "CLI".into(),
        Box::new(FileStorage::new(&tmp_dir)),
    )
    .unwrap();
    assert_eq!(
        reloaded.identity_chain().entries.len(),
        chain_len_after_mig
    );
    let msgs = reloaded.decrypted_messages_for(&conv_id);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].text_body(), Some("Pre-PQ message"));
    assert_eq!(msgs[1].text_body(), Some("Post-upgrade PQ message"));

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn voice_video_channel_creation_invites_media_settings_and_frame_crypto() {
    let mut alice = LocalStore::load_or_init(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob = LocalStore::load_or_init(
        "Bob".into(),
        "Desktop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    let (voice_id, _) = alice
        .create_channel_with_kind("lounge".into(), ChannelKind::Voice)
        .unwrap();
    let (video_id, _) = alice
        .create_channel_with_kind("standup".into(), ChannelKind::Video)
        .unwrap();

    assert!(voice_id.is_channel());
    assert_eq!(voice_id.channel_kind(), Some(ChannelKind::Voice));
    assert_eq!(alice.channel_kind(&voice_id), ChannelKind::Voice);
    assert_eq!(video_id.channel_kind(), Some(ChannelKind::Video));
    assert_eq!(alice.channel_kind(&video_id), ChannelKind::Video);

    alice
        .invite_to_channel(&video_id, "standup".into(), bob.user_id().clone())
        .unwrap();
    let wrapped = alice
        .wrap_conversation_key_for_kem(&video_id, bob.device_hybrid_kem_public_key())
        .unwrap()
        .unwrap();
    let blocks: Vec<MessageBlock> = alice
        .conversation(&video_id)
        .unwrap()
        .ordered_blocks()
        .into_iter()
        .cloned()
        .collect();
    bob.accept_channel_invite_with_kind(
        video_id.clone(),
        "standup".into(),
        Some(ChannelKind::Video),
        alice.identity_chain().clone(),
        vec![wrapped],
        blocks,
        vec![alice.identity_chain().clone()],
    )
    .unwrap();
    assert_eq!(bob.channel_kind(&video_id), ChannelKind::Video);
    assert!(
        bob.channels_with_kind()
            .iter()
            .any(|c| c.conversation_id == video_id && c.kind == ChannelKind::Video)
    );

    // Verify E2EE media frame encryption/decryption and AAD binding.
    let aad = b"streuen-media-v1|video:standup|seq-1";
    let frame_bytes = vec![12u8, 34, 56, 78, 90];
    let (_epoch, key_id, nonce, salt, ciphertext) = alice
        .encrypt_media_frame(&video_id, &frame_bytes, aad)
        .unwrap();
    assert_ne!(ciphertext, frame_bytes);
    let decrypted = bob
        .decrypt_media_frame(&video_id, &key_id, &nonce, &salt, &ciphertext, aad)
        .unwrap();
    assert_eq!(decrypted, frame_bytes);
    assert!(
        bob.decrypt_media_frame(&video_id, &key_id, &nonce, &salt, &ciphertext, b"tampered-aad")
            .is_err()
    );

    // Verify MediaSettings sanitization and update.
    let settings = MediaSettings {
        input_device: Some("Studio Mic".into()),
        output_device: Some("Studio Monitors".into()),
        video_device: Some("FaceTime HD".into()),
        input_volume: 250,
        vad_threshold_db: -90,
        video_resolution: VideoResolution::Hd640x360,
        video_fps: 24,
        ..Default::default()
    };
    let saved = alice.update_media_settings(settings).unwrap();
    assert_eq!(saved.input_volume, 200);
    assert_eq!(saved.vad_threshold_db, -60);
    assert_eq!(
        alice.media_settings().input_device.as_deref(),
        Some("Studio Mic")
    );
    assert_eq!(
        alice.media_settings().video_resolution,
        VideoResolution::Hd640x360
    );
}
