pub mod app;
pub mod call;
pub mod discovery;
mod engine;
pub mod media;
pub mod media_plane;
pub mod network;
pub mod protocol;

pub use app::ChatApp;
pub use call::{
    ActiveCallSnapshot, CallParticipant, CallReadHandle, CallSignalAction, DEFAULT_MEDIA_MAX_HOPS,
    EncryptedMediaKind, MediaFrameWire, MediaLane, MediaRelayRouter, PacketOrderDecision,
    VideoFrame,
};
pub use discovery::{ContactTicket, PairingTicket};
pub use media::{
    AUDIO_FRAME_DURATION_MS, DeviceInventory, JitterBufferStats, MediaDeviceInfo, MediaDeviceKind,
};
pub use network::{
    BoxedMediaStream, MediaByteStream, MediaStreamLifecycle, MediaStreamSinks, NetworkAddr,
    NetworkBackend, NetworkConfig, NetworkError, NetworkHandle, RequestId, StartedNetwork,
    TransportCommand, TransportEvent,
};
#[cfg(feature = "libp2p-backend")]
pub use network::default_network_backend;
pub use protocol::{SyncRequest, SyncResponse};
pub use streuen_storage as storage;

#[cfg(test)]
mod tests {
    use streuen_storage::{ConversationId, PeerId, SigningKeypair};
    #[cfg(feature = "libp2p-backend")]
    use streuen_storage::MemoryStorage;

    use super::*;
    #[cfg(feature = "libp2p-backend")]
    use crate::app::{ToApp, ToChat};
    use crate::discovery::{
        derive_contact_shared_secret, derive_rendezvous_namespace, epoch_day,
    };

    #[test]
    fn contact_and_pairing_ticket_roundtrip() {
        let root = SigningKeypair::generate_ed25519();
        let dev = SigningKeypair::generate_ed25519();
        let uid = streuen_storage::UserId::from_root_keypair(&root);
        let addr: NetworkAddr = "/ip4/127.0.0.1/tcp/4001".parse().unwrap();

        let ct = ContactTicket::new(
            uid.clone(),
            dev.public().to_peer_id(),
            "Alice".into(),
            vec![addr.clone()],
        )
        .unwrap();
        let encoded = ct.encode().unwrap();
        assert!(encoded.starts_with("streuen://contact/"));
        let decoded = ContactTicket::decode(&encoded).unwrap();
        assert_eq!(decoded, ct);

        let pt = PairingTicket::new(uid, dev.public().to_peer_id(), vec![addr], 60_000).unwrap();
        let encoded_pt = pt.encode().unwrap();
        assert!(encoded_pt.starts_with("streuen://pair/"));
        let decoded_pt = PairingTicket::decode(&encoded_pt).unwrap();
        assert_eq!(decoded_pt, pt);
    }

    #[test]
    fn private_rotating_rendezvous_namespace_matches_and_rotates() {
        let alice =
            streuen_storage::UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let bob =
            streuen_storage::UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let invite = [9u8; 16];

        let secret_ab = derive_contact_shared_secret(&invite, &alice, &bob);
        let secret_ba = derive_contact_shared_secret(&invite, &bob, &alice);
        assert_eq!(secret_ab, secret_ba);

        let day1 = epoch_day(1_700_000_000_000);
        let day2 = day1 + 1;
        let ns_day1_a = derive_rendezvous_namespace(&secret_ab, day1);
        let ns_day1_b = derive_rendezvous_namespace(&secret_ba, day1);
        let ns_day2 = derive_rendezvous_namespace(&secret_ab, day2);

        assert_eq!(ns_day1_a, ns_day1_b);
        assert_ne!(ns_day1_a, ns_day2);
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_multi_device_pairing_and_p2p_merkle_dag_sync() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        // 1. Start Bob's Desktop, Bob's Phone (initially unlinked), and Friend Alice.
        let mut bob_desktop =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob_phone =
            ChatApp::with_storage("NewPhone".into(), "Phone".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        bob_desktop.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob_phone.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));

        let _desktop_addr = wait_for_listen_addr(&mut bob_desktop).await;
        let _phone_addr = wait_for_listen_addr(&mut bob_phone).await;
        let _alice_addr = wait_for_listen_addr(&mut alice).await;

        // 2. Pair Bob's Phone with Bob's Desktop using a PairingTicket!
        let pairing_ticket = bob_desktop.create_pairing_ticket().unwrap();
        let encoded_pair = pairing_ticket.encode().unwrap();
        let parsed_pair = PairingTicket::decode(&encoded_pair).unwrap();
        bob_phone.pair_with_ticket(parsed_pair);

        let mut phone_paired = false;
        for _ in 0..120 {
            let _ = bob_desktop.drain_events();
            for ev in bob_phone.drain_events() {
                if matches!(ev, ToApp::DevicePaired { .. }) {
                    phone_paired = true;
                }
            }
            if phone_paired {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(phone_paired, "Bob's phone should pair with Bob's desktop");
        assert_eq!(bob_phone.user_id(), bob_desktop.user_id());
        assert_ne!(bob_phone.device_peer_id(), bob_desktop.device_peer_id());
        assert_eq!(bob_desktop.identity_chain().active_devices().len(), 2);

        // 3. Alice adds Bob's Desktop using a ContactTicket!
        let bob_ticket = bob_desktop.create_contact_ticket().unwrap();
        let encoded_contact = bob_ticket.encode().unwrap();
        let parsed_contact = ContactTicket::decode(&encoded_contact).unwrap();
        alice.add_contact_ticket(parsed_contact).unwrap();

        let bob_uid = bob_desktop.user_id();
        let mut alice_synced_bob = false;
        for _ in 0..120 {
            let _ = bob_desktop.drain_events();
            let _ = bob_phone.drain_events();
            let _ = alice.drain_events();
            if alice.known_identity(&bob_uid).is_some()
                && bob_desktop.known_identity(&alice.user_id()).is_some()
            {
                alice_synced_bob = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(alice_synced_bob, "Alice and Bob should sync IdentityChains");

        // 4. Alice sends a signed message to Bob -> Desktop receives it and self-syncs it to Bob's Phone!
        let dm_id = ConversationId::direct(&alice.user_id(), &bob_desktop.user_id());
        alice
            .send_text_message(
                dm_id.clone(),
                "Hello Bob on desktop and phone!".into(),
                Some(bob_desktop.user_id()),
            )
            .unwrap();

        let mut desktop_got_msg = false;
        let mut phone_got_msg = false;
        for iter in 0..160 {
            let _ = alice.drain_events();
            let _ = bob_desktop.drain_events();
            let _ = bob_phone.drain_events();

            if bob_desktop
                .messages_for(&dm_id)
                .iter()
                .any(|b| b.text_body() == Some("Hello Bob on desktop and phone!"))
            {
                desktop_got_msg = true;
            }
            if bob_phone
                .messages_for(&dm_id)
                .iter()
                .any(|b| b.text_body() == Some("Hello Bob on desktop and phone!"))
            {
                phone_got_msg = true;
            }

            if desktop_got_msg && phone_got_msg {
                break;
            }
            if desktop_got_msg && !phone_got_msg && iter % 20 == 10 {
                bob_phone.chat_dispatch(ToChat::SyncAllPeers);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert!(desktop_got_msg, "Bob's Desktop should receive Alice's message");
        assert!(
            phone_got_msg,
            "Bob's Phone should receive Alice's message via multi-device sync"
        );
        assert_eq!(
            bob_desktop.messages_for(&dm_id),
            bob_phone.messages_for(&dm_id),
            "Desktop and Phone must converge to identical verified decrypted message history"
        );
        // Verify that the underlying replicated Merkle DAG blocks are actually encrypted ciphertext + PQ-signed!
        let raw_desktop = bob_desktop.raw_messages_for(&dm_id);
        assert!(raw_desktop.iter().all(|b| b.is_encrypted() && b.pq_signature.is_some()));
        let raw_json = serde_json::to_string(&raw_desktop).unwrap();
        assert!(!raw_json.contains("Hello Bob on desktop and phone!"));
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_channel_creation_and_dm_invite_over_libp2p() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let _ = wait_for_listen_addr(&mut bob).await;

        // 1. Alice adds Bob via ContactTicket (DM contact) and syncs identities.
        let bob_ticket = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();

        let bob_uid = bob.user_id();
        let alice_uid = alice.user_id();
        let mut synced = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.known_identity(&bob_uid).is_some() && bob.known_identity(&alice_uid).is_some() {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(synced, "Alice and Bob should exchange identities");

        // 2. Alice creates #engineering and invites Bob from her DM list.
        let (chan_id, _) = alice.create_channel("engineering".into()).unwrap();
        alice
            .invite_user_to_channel(chan_id.clone(), "engineering".into(), bob_uid.clone())
            .unwrap();

        let mut bob_joined = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            for ev in bob.drain_events() {
                if let ToApp::ChannelInvited {
                    conversation_id,
                    channel_name,
                    ..
                } = ev
                {
                    if conversation_id == chan_id && channel_name == "engineering" {
                        bob_joined = true;
                    }
                }
            }
            if bob_joined {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(bob_joined, "Bob should receive and join #engineering invite");
        assert!(bob.channels().iter().any(|(id, name)| id == &chan_id && name == "engineering"));

        // 3. Bob sends a message in #engineering and Alice receives it!
        bob.send_text_message(chan_id.clone(), "Thanks for the invite!".into(), None)
            .unwrap();

        let mut alice_got_chan_msg = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice
                .messages_for(&chan_id)
                .iter()
                .any(|b| b.text_body() == Some("Thanks for the invite!"))
            {
                alice_got_chan_msg = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            alice_got_chan_msg,
            "Alice should receive Bob's encrypted channel message in #engineering"
        );
        let raw_chan = alice.raw_messages_for(&chan_id);
        let encrypted_blocks: Vec<_> = raw_chan.iter().filter(|b| b.is_encrypted()).collect();
        assert!(!encrypted_blocks.is_empty(), "Channel text messages must be E2EE");
        assert!(encrypted_blocks.iter().all(|b| b.pq_signature.is_some()));
        let raw_json = serde_json::to_string(&raw_chan).unwrap();
        assert!(!raw_json.contains("Thanks for the invite!"));
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn display_name_update_and_multi_device_channel_pq_key_sync() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob_desktop =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob_phone =
            ChatApp::with_storage("Phone".into(), "Phone".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob_desktop.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob_phone.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let _ = wait_for_listen_addr(&mut bob_desktop).await;
        let _ = wait_for_listen_addr(&mut bob_phone).await;

        // 1. Pair Bob's Phone to Bob's Desktop.
        let pair_ticket = bob_desktop.create_pairing_ticket().unwrap();
        bob_phone.pair_with_ticket(pair_ticket);
        let mut paired = false;
        for _ in 0..120 {
            let _ = bob_desktop.drain_events();
            for ev in bob_phone.drain_events() {
                if matches!(ev, ToApp::DevicePaired { .. }) {
                    paired = true;
                }
            }
            if paired {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(paired, "Bob's phone must pair with Bob's desktop");

        // 2. Alice connects to Bob's Desktop via ContactTicket.
        let bob_ticket = bob_desktop.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();
        let bob_uid = bob_desktop.user_id();
        let alice_uid = alice.user_id();

        let mut connected = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob_desktop.drain_events();
            let _ = bob_phone.drain_events();
            if alice.known_identity(&bob_uid).is_some()
                && bob_desktop.known_identity(&alice_uid).is_some()
            {
                connected = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(connected);

        // 3. Bob updates his display name -> Alice's contact nickname updates automatically!
        bob_desktop.set_display_name("Bob Updated".into()).unwrap();
        let mut alice_saw_new_name = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob_desktop.drain_events();
            let _ = bob_phone.drain_events();
            if alice
                .contacts()
                .iter()
                .any(|c| c.user_id == bob_uid && c.nickname == "Bob Updated")
            {
                alice_saw_new_name = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            alice_saw_new_name,
            "Alice's contact list should reflect Bob's updated display name"
        );

        // 4. Alice creates #team, invites Bob, and sends an encrypted channel message.
        //    BOTH Bob's Desktop AND Bob's Phone must decrypt it (no 'awaiting PQ key')!
        let (chan_id, _) = alice.create_channel("team".into()).unwrap();
        alice
            .invite_user_to_channel(chan_id.clone(), "team".into(), bob_uid.clone())
            .unwrap();
        alice
            .send_text_message(chan_id.clone(), "Hello multi-device channel!".into(), None)
            .unwrap();

        let mut desktop_decrypted = false;
        let mut phone_decrypted = false;
        for _ in 0..160 {
            let _ = alice.drain_events();
            let _ = bob_desktop.drain_events();
            let _ = bob_phone.drain_events();

            if bob_desktop
                .messages_for(&chan_id)
                .iter()
                .any(|b| b.text_body() == Some("Hello multi-device channel!"))
            {
                desktop_decrypted = true;
            }
            if bob_phone
                .messages_for(&chan_id)
                .iter()
                .any(|b| b.text_body() == Some("Hello multi-device channel!"))
            {
                phone_decrypted = true;
            }
            if desktop_decrypted && phone_decrypted {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(desktop_decrypted, "Bob's Desktop must decrypt #team message");
        assert!(
            phone_decrypted,
            "Bob's Phone must receive PQ key and decrypt #team message (no 'awaiting PQ key')"
        );

        // 5. Bob's Phone replies in #team -> Bob's Desktop and Alice both decrypt it!
        bob_phone
            .send_text_message(chan_id.clone(), "Replying from phone!".into(), None)
            .unwrap();

        let mut desktop_got_reply = false;
        let mut alice_got_reply = false;
        for _ in 0..160 {
            let _ = alice.drain_events();
            let _ = bob_desktop.drain_events();
            let _ = bob_phone.drain_events();

            if bob_desktop
                .messages_for(&chan_id)
                .iter()
                .any(|b| b.text_body() == Some("Replying from phone!"))
            {
                desktop_got_reply = true;
            }
            if alice
                .messages_for(&chan_id)
                .iter()
                .any(|b| b.text_body() == Some("Replying from phone!"))
            {
                alice_got_reply = true;
            }
            if desktop_got_reply && alice_got_reply {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(desktop_got_reply, "Bob's Desktop must decrypt Phone's reply");
        assert!(alice_got_reply, "Alice must decrypt Phone's reply");
    }

    #[test]
    fn mulaw_codec_dsp_audio_mixer_and_video_pattern_roundtrip() {
        use crate::media::{
            AudioCaptureDsp, AudioMixer, decode_mulaw_f32, encode_mulaw_f32,
            generate_test_pattern_frame, mirror_video_frame,
        };
        use streuen_storage::MediaSettings;

        // 1. G.711 μ-law roundtrip preserves sine wave shape cleanly.
        let sine: Vec<f32> = (0..320)
            .map(|i| (i as f32 * 0.2).sin() * 0.4)
            .collect();
        let encoded = encode_mulaw_f32(&sine);
        assert_eq!(encoded.len(), sine.len());
        let decoded = decode_mulaw_f32(&encoded);
        assert_eq!(decoded.len(), sine.len());
        for (a, b) in sine.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 0.04, "mulaw drift too large: {a} vs {b}");
        }

        // 2. DSP respects mute, VAD, and gain.
        let mut dsp = AudioCaptureDsp::new();
        let settings = MediaSettings::default();
        let muted = dsp.process_frame(&sine, &settings, true, 0.0);
        assert!(!muted.transmit);
        assert_eq!(muted.level, 0);

        let loud = dsp.process_frame(&sine, &settings, false, 0.0);
        assert!(loud.transmit);
        assert!(loud.speaking);
        assert!(loud.level > 20);
        assert_eq!(loud.mulaw_bytes.len(), sine.len());

        // 3. Multi-peer AudioMixer mixes audio and respects deafen.
        let peer_a = PeerId::random();
        let mut mixer = AudioMixer::new(16_000);
        mixer.push_peer_audio(peer_a, &decoded, 16_000);
        let mut out = vec![0.0f32; 320];
        mixer.mix_into_interleaved(&mut out, 1, 100, false);
        assert!(out.iter().any(|s| s.abs() > 0.05));

        mixer.push_peer_audio(peer_a, &decoded, 16_000);
        let mut deaf_out = vec![1.0f32; 320];
        mixer.mix_into_interleaved(&mut deaf_out, 1, 100, true);
        assert!(deaf_out.iter().all(|&s| s == 0.0));

        // 4. Test pattern RGB24 frame, mirror check & JPEG roundtrip compression.
        let mut frame = generate_test_pattern_frame(320, 240, 5, 60, false);
        assert!(frame.is_valid());
        let top_left = frame.pixel(0, 0);
        mirror_video_frame(&mut frame);
        assert_eq!(frame.pixel(319, 0), top_left);

        let jpeg = crate::media::encode_video_frame_jpeg(&frame, 1000).unwrap();
        assert!(
            jpeg.len() < frame.rgb.len() / 5,
            "JPEG frame ({} bytes) should be much smaller than raw RGB24 ({} bytes)",
            jpeg.len(),
            frame.rgb.len()
        );
        let decoded_frame = crate::media::decode_video_frame_jpeg(&jpeg).unwrap();
        assert_eq!(decoded_frame.width, 320);
        assert_eq!(decoded_frame.height, 240);
        assert!(decoded_frame.is_valid());
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_voice_video_channel_invite_join_e2ee_media_and_drop() {
        use std::time::Duration;
        use streuen_storage::ChannelKind;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let _ = wait_for_listen_addr(&mut bob).await;

        // 1. Connect Alice & Bob via ContactTicket.
        let bob_ticket = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();
        let alice_uid = alice.user_id();
        let bob_uid = bob.user_id();

        let mut synced = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.known_identity(&bob_uid).is_some() && bob.known_identity(&alice_uid).is_some() {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(synced, "Alice and Bob should exchange identities");

        // 2. Alice creates a Video channel and invites Bob (just like text channels).
        let (video_id, _) = alice
            .create_channel_with_kind("standup".into(), ChannelKind::Video)
            .unwrap();
        alice
            .invite_user_to_channel(video_id.clone(), "standup".into(), bob_uid.clone())
            .unwrap();

        let mut bob_got_video_invite = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            for ev in bob.drain_events() {
                if let ToApp::ChannelInvited {
                    conversation_id,
                    channel_name,
                    channel_kind,
                    ..
                } = ev
                {
                    if conversation_id == video_id
                        && channel_name == "standup"
                        && channel_kind == ChannelKind::Video
                    {
                        bob_got_video_invite = true;
                    }
                }
            }
            if bob_got_video_invite {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            bob_got_video_invite,
            "Bob should receive Video channel invite with ChannelKind::Video"
        );
        assert_eq!(bob.channel_kind(&video_id), ChannelKind::Video);

        // 3. Both Alice and Bob join the video call.
        alice.join_call(video_id.clone()).unwrap();
        bob.join_call(video_id.clone()).unwrap();

        let mut both_in_call = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            let a_count = alice.call_participants_for(&video_id).len();
            let b_count = bob.call_participants_for(&video_id).len();
            if a_count == 2 && b_count == 2 {
                both_in_call = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(both_in_call, "Both Alice and Bob should see 2 participants in call");

        // 4. Alice pushes an E2EE audio packet & E2EE video frame -> Bob decrypts & receives both!
        let test_audio = crate::media::encode_mulaw_f32(&vec![0.25f32; 160]);
        let test_frame = crate::media::generate_test_pattern_frame(16, 12, 1, 50, false);
        alice.push_external_audio_frame(test_audio.clone(), 16_000, true, 75);
        alice.push_external_video_frame(test_frame.clone());

        let mut bob_got_audio = false;
        let mut bob_got_video = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            for ev in bob.drain_events() {
                if let ToApp::AudioFrameReceived {
                    conversation_id,
                    sender_user_id,
                    mulaw_bytes,
                    ..
                } = ev
                {
                    if conversation_id == video_id
                        && sender_user_id == alice_uid
                        && mulaw_bytes == test_audio
                    {
                        bob_got_audio = true;
                    }
                }
            }
            if let Some(snap) = bob.active_call() {
                if snap.remote_video_frames.contains_key(&alice_uid) {
                    bob_got_video = true;
                }
            }
            if bob_got_audio && bob_got_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(bob_got_audio, "Bob must decrypt Alice's E2EE audio packet");
        assert!(bob_got_video, "Bob must decrypt Alice's E2EE video frame");

        // 5. Alice toggles mute -> Bob sees Alice muted.
        assert!(alice.toggle_mute().unwrap());
        let mut bob_saw_muted = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if bob
                .call_participants_for(&video_id)
                .iter()
                .any(|p| p.user_id == alice_uid && p.muted)
            {
                bob_saw_muted = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(bob_saw_muted, "Bob should observe Alice's mute state update");

        // 6. Bob drops from the call -> Bob leaves the call but keeps channel membership,
        //    and Alice's call roster returns to 1 participant!
        bob.drop_call().unwrap();
        assert!(bob.active_call().is_none());
        assert!(bob
            .channels_with_info()
            .iter()
            .any(|c| c.conversation_id == video_id));

        let mut alice_saw_drop = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.call_participants_for(&video_id).len() == 1 {
                alice_saw_drop = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(alice_saw_drop, "Alice's roster should reflect Bob dropping from the call");

        alice.drop_call().unwrap();
        assert!(alice.active_call().is_none());
    }

    #[test]
    fn media_frame_wire_binary_codec_roundtrip() {
        let origin = SigningKeypair::generate_ed25519().public().to_peer_id();
        let kinds = [
            EncryptedMediaKind::AudioMulaw {
                sample_rate_hz: 16_000,
            },
            EncryptedMediaKind::VideoRgb {
                width: 320,
                height: 240,
            },
            EncryptedMediaKind::VideoJpeg {
                width: 640,
                height: 360,
            },
        ];

        for (i, kind) in kinds.into_iter().enumerate() {
            let wire = MediaFrameWire {
                conversation_id: ConversationId::from("chan:video:test-room".to_string()),
                origin_peer_id: origin,
                hop_count: 1,
                max_hops: DEFAULT_MEDIA_MAX_HOPS,
                media_kind: kind,
                sequence: 42 + i as u64,
                epoch: 3,
                key_id: streuen_storage::ContentHash::from_bytes([0xAB; 32]),
                nonce: [0x11; 12],
                salt: [0x22; 16],
                ciphertext: vec![1, 2, 3, 4, 5, 6, 7, 8],
            };
            let encoded = wire.encode_binary().unwrap();
            let decoded = MediaFrameWire::decode_binary(&encoded).unwrap();
            assert_eq!(decoded, wire);
        }

        // Truncated buffer is rejected cleanly.
        assert!(MediaFrameWire::decode_binary(&[1, 0, 0]).is_err());
    }

    #[test]
    fn media_relay_router_dedup_ordering_and_topology_selection() {
        use std::collections::HashSet;

        let conv = ConversationId::from("chan:video:mesh".to_string());
        let peer_a = SigningKeypair::generate_ed25519().public().to_peer_id();
        let peer_b = SigningKeypair::generate_ed25519().public().to_peer_id();
        let peer_c = SigningKeypair::generate_ed25519().public().to_peer_id();

        let mut router = MediaRelayRouter::new();
        // Fresh packets accepted; duplicates dropped.
        assert_eq!(
            router.accept_and_order(&conv, peer_a, MediaLane::Video, 10),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, peer_a, MediaLane::Video, 10),
            PacketOrderDecision::Duplicate
        );
        // Late video frame older than highest_seq is dropped as StaleVideo.
        assert_eq!(
            router.accept_and_order(&conv, peer_a, MediaLane::Video, 9),
            PacketOrderDecision::StaleVideo
        );
        // Slightly out-of-order audio packet is accepted for the jitter buffer.
        assert_eq!(
            router.accept_and_order(&conv, peer_a, MediaLane::Audio, 10),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, peer_a, MediaLane::Audio, 9),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, peer_a, MediaLane::Audio, 9),
            PacketOrderDecision::Duplicate
        );

        let uid_a = streuen_storage::UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let uid_b = streuen_storage::UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let uid_c = streuen_storage::UserId::from_root_keypair(&SigningKeypair::generate_ed25519());

        let mk = |uid: streuen_storage::UserId, pid: PeerId, direct: Vec<PeerId>| CallParticipant {
            user_id: uid,
            device_peer_id: pid,
            display_name: "p".into(),
            muted: false,
            deafened: false,
            video_enabled: true,
            speaking: false,
            audio_level: 0,
            joined_at_ms: 0,
            last_seen_ms: 0,
            direct_peers: direct,
        };

        // Chain topology A <-> B <-> C: B should relay A's packets to C.
        let b_connected: HashSet<_> = [peer_a, peer_c].into_iter().collect();
        let chain_roster = vec![
            mk(uid_a.clone(), peer_a, vec![peer_b]),
            mk(uid_b.clone(), peer_b, vec![peer_a, peer_c]),
            mk(uid_c.clone(), peer_c, vec![peer_b]),
        ];
        let targets = MediaRelayRouter::select_relay_targets(
            peer_a,
            peer_a,
            peer_b,
            0,
            DEFAULT_MEDIA_MAX_HOPS,
            &b_connected,
            &chain_roster,
        );
        assert_eq!(targets, vec![peer_c]);

        // Full mesh A <-> B <-> C <-> A: B must NOT redundantly relay A's packets to C.
        let mesh_roster = vec![
            mk(uid_a, peer_a, vec![peer_b, peer_c]),
            mk(uid_b, peer_b, vec![peer_a, peer_c]),
            mk(uid_c, peer_c, vec![peer_a, peer_b]),
        ];
        let mesh_targets = MediaRelayRouter::select_relay_targets(
            peer_a,
            peer_a,
            peer_b,
            0,
            DEFAULT_MEDIA_MAX_HOPS,
            &b_connected,
            &mesh_roster,
        );
        assert!(mesh_targets.is_empty());

        // Hop limit reached -> no further relaying.
        let capped = MediaRelayRouter::select_relay_targets(
            peer_a,
            peer_a,
            peer_b,
            DEFAULT_MEDIA_MAX_HOPS,
            DEFAULT_MEDIA_MAX_HOPS,
            &b_connected,
            &chain_roster,
        );
        assert!(capped.is_empty());
    }

    #[test]
    fn adaptive_audio_jitter_buffer_reorders_and_conceals_loss() {
        use crate::media::AudioMixer;

        let peer = SigningKeypair::generate_ed25519().public().to_peer_id();
        let rate = 16_000u32;
        let frame_len = (rate as usize * AUDIO_FRAME_DURATION_MS) / 1000; // 320 samples (20 ms)

        let f1 = vec![0.10f32; frame_len];
        let f2 = vec![0.25f32; frame_len];
        let f3 = vec![0.40f32; frame_len];

        let mut mixer = AudioMixer::new(rate);

        // Push only 1 frame (20 ms < 40 ms priming delay): buffer holds silence until primed.
        mixer.push_peer_audio_sequenced(peer, 1, &f1, rate);
        let mut primed_check = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut primed_check, 1, 100, false);
        assert!(primed_check.iter().all(|&s| s == 0.0));

        // Push frames 3 then 2 out of order -> now 60 ms buffered (>= 40 ms), plays in order 1, 2, 3!
        mixer.push_peer_audio_sequenced(peer, 3, &f3, rate);
        mixer.push_peer_audio_sequenced(peer, 2, &f2, rate);

        let mut out1 = vec![0.0f32; frame_len];
        let mut out2 = vec![0.0f32; frame_len];
        let mut out3 = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut out1, 1, 100, false);
        mixer.mix_into_interleaved(&mut out2, 1, 100, false);
        mixer.mix_into_interleaved(&mut out3, 1, 100, false);

        assert!((out1[0] - 0.10f32.tanh()).abs() < 0.01);
        assert!((out2[0] - 0.25f32.tanh()).abs() < 0.01);
        assert!((out3[0] - 0.40f32.tanh()).abs() < 0.01);

        // Late packet (seq 2 arriving after seq 3 played) must be dropped and counted.
        mixer.push_peer_audio_sequenced(peer, 2, &f2, rate);
        assert_eq!(mixer.jitter_stats_for(&peer).unwrap().dropped_late, 1);

        // Missing packet seq 4 while seq 5 is queued -> triggers smooth non-zero PLC concealment!
        let f5 = vec![0.35f32; frame_len];
        mixer.push_peer_audio_sequenced(peer, 5, &f5, rate);
        let mut plc_out = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut plc_out, 1, 100, false);
        assert!(plc_out.iter().any(|s| s.abs() > 0.05));
        assert!(mixer.jitter_stats_for(&peer).unwrap().concealed_frames >= 1);

        let mut out5 = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut out5, 1, 100, false);
        assert!((out5[0] - 0.35f32.tanh()).abs() < 0.01);
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_three_peer_relayed_encrypted_call_over_persistent_streams() {
        use std::time::Duration;
        use streuen_storage::ChannelKind;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        // Topology: Alice <-> Bob (Relay) <-> Carol. Alice and Carol NEVER connect directly!
        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob =
            ChatApp::with_storage("Bob".into(), "Relay".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut carol =
            ChatApp::with_storage("Carol".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        carol.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let _ = wait_for_listen_addr(&mut bob).await;
        let _ = wait_for_listen_addr(&mut carol).await;

        // Connect Alice <-> Bob and Carol <-> Bob ONLY.
        let bob_ticket_1 = bob.create_contact_ticket().unwrap();
        let bob_ticket_2 = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket_1).unwrap();
        carol.add_contact_ticket(bob_ticket_2).unwrap();

        let alice_uid = alice.user_id();
        let bob_uid = bob.user_id();
        let carol_uid = carol.user_id();

        let mut synced = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            let _ = carol.drain_events();
            if bob.known_identity(&alice_uid).is_some()
                && bob.known_identity(&carol_uid).is_some()
                && alice.known_identity(&bob_uid).is_some()
                && carol.known_identity(&bob_uid).is_some()
            {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(synced, "Alice and Carol should both sync identities with Bob");
        assert_eq!(alice.connected_peer_count(), 1, "Alice must only connect to Bob");
        assert_eq!(carol.connected_peer_count(), 1, "Carol must only connect to Bob");

        // Bob creates a Video channel and invites both Alice and Carol.
        let (chan_id, _) = bob
            .create_channel_with_kind("relay-room".into(), ChannelKind::Video)
            .unwrap();
        bob.invite_user_to_channel(chan_id.clone(), "relay-room".into(), alice_uid.clone())
            .unwrap();
        bob.invite_user_to_channel(chan_id.clone(), "relay-room".into(), carol_uid.clone())
            .unwrap();

        let mut both_invited = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            let _ = carol.drain_events();
            if alice.channels_with_info().iter().any(|c| c.conversation_id == chan_id)
                && carol.channels_with_info().iter().any(|c| c.conversation_id == chan_id)
            {
                both_invited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(both_invited, "Both Alice and Carol should receive the Video channel invite");

        // All 3 join the call; Bob propagates roster updates so all 3 see 3 participants!
        bob.join_call(chan_id.clone()).unwrap();
        alice.join_call(chan_id.clone()).unwrap();
        carol.join_call(chan_id.clone()).unwrap();

        let mut all_three_seen = false;
        for _ in 0..160 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            let _ = carol.drain_events();
            if alice.call_participants_for(&chan_id).len() == 3
                && bob.call_participants_for(&chan_id).len() == 3
                && carol.call_participants_for(&chan_id).len() == 3
            {
                all_three_seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            all_three_seen,
            "All 3 participants should converge on a 3-member roster via Bob's RosterSync"
        );

        // Alice transmits encrypted audio + video frames over persistent streams;
        // Bob relays the ciphertext untouched to Carol; Carol decrypts Alice's media!
        let test_audio = crate::media::encode_mulaw_f32(&vec![0.25f32; 320]);
        let test_frame = crate::media::generate_test_pattern_frame(160, 120, 3, 50, false);
        alice.push_external_audio_frame(test_audio.clone(), 16_000, true, 70);
        alice.push_external_video_frame(test_frame.clone());

        let mut carol_got_alice_audio = false;
        let mut carol_got_alice_video = false;
        for _ in 0..160 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            for ev in carol.drain_events() {
                if let ToApp::AudioFrameReceived {
                    conversation_id,
                    sender_user_id,
                    mulaw_bytes,
                    ..
                } = ev
                {
                    if conversation_id == chan_id
                        && sender_user_id == alice_uid
                        && mulaw_bytes == test_audio
                    {
                        carol_got_alice_audio = true;
                    }
                }
            }
            if let Some(snap) = carol.active_call() {
                if snap.remote_video_frames.contains_key(&alice_uid) {
                    carol_got_alice_video = true;
                }
            }
            if carol_got_alice_audio && carol_got_alice_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert!(
            carol_got_alice_audio,
            "Carol must receive & decrypt Alice's E2EE audio relayed through Bob"
        );
        assert!(
            carol_got_alice_video,
            "Carol must receive & decrypt Alice's E2EE video relayed through Bob"
        );

        let bob_snap = bob.active_call().unwrap();
        let carol_snap = carol.active_call().unwrap();
        assert!(
            bob_snap.relayed_tx_packets >= 2,
            "Bob should report relayed_tx_packets >= 2, got {}",
            bob_snap.relayed_tx_packets
        );
        assert!(
            carol_snap.relayed_rx_packets >= 2,
            "Carol should report relayed_rx_packets >= 2, got {}",
            carol_snap.relayed_rx_packets
        );

        alice.drop_call().unwrap();
        bob.drop_call().unwrap();
        carol.drop_call().unwrap();
    }

    #[test]
    fn media_key_cache_isolates_crypto_and_identity_from_local_store() {
        use crate::media_plane::MediaKeyCache;
        use streuen_storage::{ChannelKind, LocalStore, MemoryStorage};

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

        let (video_id, _) = alice
            .create_channel_with_kind("isolated-room".into(), ChannelKind::Video)
            .unwrap();
        alice
            .invite_to_channel(&video_id, "isolated-room".into(), bob.user_id().clone())
            .unwrap();
        let wrapped = alice
            .wrap_conversation_key_for_kem(&video_id, bob.device_hybrid_kem_public_key())
            .unwrap()
            .unwrap();
        bob.upsert_identity_chain(alice.identity_chain().clone())
            .unwrap();
        bob.unwrap_and_store_conversation_key(&wrapped).unwrap();

        let alice_cache = MediaKeyCache::from_store(&alice);
        let bob_cache = MediaKeyCache::from_store(&bob);

        assert_eq!(
            bob_cache.user_id_for_device(&alice.device_peer_id()),
            Some(alice.user_id().clone())
        );

        let aad = b"streuen-media-v1|isolated|1";
        let payload = b"low-latency voice frame";
        let (_epoch, key_id, nonce, salt, ciphertext) = alice_cache
            .encrypt_frame(&video_id, payload, aad)
            .expect("key ring should be cached")
            .expect("encryption should succeed");
        assert_ne!(ciphertext, payload);

        let decrypted = bob_cache
            .decrypt_frame(&video_id, &key_id, &nonce, &salt, &ciphertext, aad)
            .expect("decryption via RwLock cache should succeed");
        assert_eq!(decrypted, payload);

        assert!(
            bob_cache
                .decrypt_frame(&video_id, &key_id, &nonce, &salt, &ciphertext, b"wrong-aad")
                .is_err()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn inbound_video_decoder_decodes_off_loop_and_updates_call_registry() {
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use futures_channel::mpsc;
        use streuen_storage::{ChannelKind, UserId};

        use crate::app::ToApp;
        use crate::call::{CallRegistry, LocalCallSession};
        use crate::media_plane::{InboundVideoDecoder, PendingVideoDecode};

        let conv_id = ConversationId::channel_with_kind("decode-test", ChannelKind::Video);
        let sender_uid =
            UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let sender_peer = SigningKeypair::generate_ed25519().public().to_peer_id();

        let calls = Arc::new(Mutex::new(CallRegistry::new()));
        {
            let mut guard = calls.lock().unwrap();
            guard.active_session = Some(LocalCallSession {
                conversation_id: conv_id.clone(),
                channel_name: "decode-test".into(),
                channel_kind: ChannelKind::Video,
                muted: false,
                deafened: false,
                video_enabled: true,
                speaking: false,
                audio_level: 0,
                audio_engine_status: String::new(),
                video_engine_status: String::new(),
                local_video_frame: None,
                remote_video_frames: BTreeMap::new(),
                tx_audio_packets: 0,
                rx_audio_packets: 0,
                tx_video_frames: 0,
                rx_video_frames: 0,
                relayed_tx_packets: 0,
                relayed_rx_packets: 0,
                audio_seq: 0,
                video_seq: 0,
                local_video_gen: 0,
                remote_video_gens: BTreeMap::new(),
            });
        }

        let (app_tx, mut app_rx) = mpsc::unbounded();
        let decoder = InboundVideoDecoder::start(calls.clone(), app_tx);

        let frame = crate::media::generate_test_pattern_frame(160, 120, 7, 50, false);
        let jpeg = crate::media::encode_video_frame_jpeg(&frame, 800).unwrap();
        decoder.submit(PendingVideoDecode {
            conversation_id: conv_id.clone(),
            origin_peer: sender_peer,
            sender_uid: sender_uid.clone(),
            was_relayed: true,
            jpeg_bytes: jpeg,
        });

        let mut got_update = false;
        for _ in 0..80 {
            if let Ok(ToApp::CallMediaUpdated { conversation_id }) = app_rx.try_recv() {
                if conversation_id == conv_id {
                    got_update = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        decoder.shutdown();
        assert!(got_update, "off-loop decoder should emit CallMediaUpdated");
        let snap = calls.lock().unwrap().snapshot().unwrap();
        assert_eq!(snap.rx_video_frames, 1);
        assert_eq!(snap.relayed_rx_packets, 1);
        let decoded = snap.remote_video_frames.get(&sender_uid).unwrap();
        assert_eq!((decoded.width, decoded.height), (160, 120));
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn independent_media_loops_deliver_frames_while_local_store_is_locked() {
        use std::time::Duration;
        use streuen_storage::ChannelKind;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let _ = wait_for_listen_addr(&mut bob).await;

        let bob_ticket = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();
        let alice_uid = alice.user_id();
        let bob_uid = bob.user_id();

        let mut synced = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.known_identity(&bob_uid).is_some() && bob.known_identity(&alice_uid).is_some() {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(synced);

        let (video_id, _) = alice
            .create_channel_with_kind("fast-lane".into(), ChannelKind::Video)
            .unwrap();
        alice
            .invite_user_to_channel(video_id.clone(), "fast-lane".into(), bob_uid.clone())
            .unwrap();

        let mut invited = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if bob.channels_with_info().iter().any(|c| c.conversation_id == video_id) {
                invited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(invited);

        alice.join_call(video_id.clone()).unwrap();
        bob.join_call(video_id.clone()).unwrap();

        let mut both_in_call = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.call_participants_for(&video_id).len() == 2
                && bob.call_participants_for(&video_id).len() == 2
            {
                both_in_call = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(both_in_call);

        // Warm up persistent audio & video substreams once.
        let warmup_audio = crate::media::encode_mulaw_f32(&vec![0.15f32; 160]);
        let warmup_video = crate::media::generate_test_pattern_frame(160, 120, 1, 30, false);
        alice.push_external_audio_frame(warmup_audio, 16_000, true, 50);
        alice.push_external_video_frame(warmup_video);

        let mut warmed_audio = false;
        let mut warmed_video = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            for ev in bob.drain_events() {
                if matches!(ev, ToApp::AudioFrameReceived { .. }) {
                    warmed_audio = true;
                }
            }
            if bob
                .active_call()
                .map(|s| s.rx_video_frames >= 1)
                .unwrap_or(false)
            {
                warmed_video = true;
            }
            if warmed_audio && warmed_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(warmed_audio && warmed_video, "media substreams should warm up");

        // Now hold BOTH nodes' `LocalStore` mutexes (simulating a long disk save / Argon2id write)
        // and prove that independent Audio & Video loops STILL encrypt, stream, decrypt, and decode
        // directly without touching `LocalStore` or `run_swarm_loop`!
        let alice_store = alice.store_handle_for_test();
        let bob_store = bob.store_handle_for_test();
        let _alice_store_guard = alice_store.lock().unwrap();
        let _bob_store_guard = bob_store.lock().unwrap();

        let locked_audio = crate::media::encode_mulaw_f32(&vec![0.35f32; 160]);
        let locked_video = crate::media::generate_test_pattern_frame(160, 120, 9, 80, false);
        alice.push_external_audio_frame(locked_audio.clone(), 16_000, true, 80);
        alice.push_external_video_frame(locked_video);

        let mut got_locked_audio = false;
        let mut got_locked_video = false;
        for _ in 0..120 {
            for ev in bob.drain_events() {
                if let ToApp::AudioFrameReceived { mulaw_bytes, .. } = ev {
                    if mulaw_bytes == locked_audio {
                        got_locked_audio = true;
                    }
                }
            }
            if bob
                .active_call()
                .map(|s| s.rx_video_frames >= 2)
                .unwrap_or(false)
            {
                got_locked_video = true;
            }
            if got_locked_audio && got_locked_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        drop(_bob_store_guard);
        drop(_alice_store_guard);

        assert!(
            got_locked_audio,
            "Audio loop must deliver frames even while LocalStore mutex is held"
        );
        assert!(
            got_locked_video,
            "Video loop + off-loop decoder must deliver frames even while LocalStore mutex is held"
        );

        alice.drop_call().unwrap();
        bob.drop_call().unwrap();
    }

    #[cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn duplicate_dials_to_same_peer_are_deduplicated_without_errors() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
            for _ in 0..100 {
                for ev in app.drain_events() {
                    if let ToApp::ListeningOn(addr) = ev {
                        return addr;
                    }
                }
                if let Some(addr) = app.listen_addrs().first().cloned() {
                    return addr;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("timed out waiting for listen address");
        }

        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let bob_addr = wait_for_listen_addr(&mut bob).await;

        let bob_peer = bob.device_peer_id();
        let bob_full_addr = bob_addr.with_peer_id(bob_peer);

        // Establish initial connection via ContactTicket.
        let bob_ticket = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();

        let mut alice_connected_count = 0usize;
        let mut alice_errors = Vec::new();
        for _ in 0..100 {
            let _ = bob.drain_events();
            for ev in alice.drain_events() {
                match ev {
                    ToApp::PeerConnected(p) if p == bob_peer => alice_connected_count += 1,
                    ToApp::Error(e) => alice_errors.push(e),
                    _ => {}
                }
            }
            if alice_connected_count >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(alice_connected_count, 1, "expected initial PeerConnected");
        assert!(alice_errors.is_empty(), "unexpected errors: {alice_errors:?}");

        // Issue repeated redundant DialAddr / DialPeerAddrs / Connect calls to the same already-connected peer.
        for _ in 0..5 {
            alice.chat_dispatch(ToChat::DialAddr(bob_full_addr.clone()));
            alice.chat_dispatch(ToChat::DialPeerAddrs {
                peer_id: bob_peer,
                addrs: vec![bob_addr.clone()],
            });
            alice.chat_dispatch(ToChat::Connect(bob_peer));
        }

        for _ in 0..20 {
            let _ = bob.drain_events();
            for ev in alice.drain_events() {
                match ev {
                    ToApp::PeerConnected(p) if p == bob_peer => alice_connected_count += 1,
                    ToApp::Error(e) => alice_errors.push(e),
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert_eq!(
            alice_connected_count, 1,
            "redundant dials must not emit duplicate PeerConnected events"
        );
        assert!(
            alice_errors.is_empty(),
            "deduplicated dials must not surface DialPeerConditionFalse errors: {alice_errors:?}"
        );
        assert_eq!(alice.connected_peer_count(), 1);
    }

    #[cfg(feature = "libp2p-backend")]
    #[test]
    fn strip_p2p_preserves_relay_circuit_prefix() {
        let relay = ::libp2p::identity::Keypair::generate_ed25519()
            .public()
            .to_peer_id();
        let target = ::libp2p::identity::Keypair::generate_ed25519()
            .public()
            .to_peer_id();

        let direct: ::libp2p::Multiaddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{target}")
            .parse()
            .unwrap();
        assert_eq!(
            crate::network::libp2p::strip_p2p_for_test(&direct).to_string(),
            "/ip4/127.0.0.1/tcp/4001"
        );

        let relayed: ::libp2p::Multiaddr =
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{target}")
                .parse()
                .unwrap();
        assert_eq!(
            crate::network::libp2p::strip_p2p_for_test(&relayed).to_string(),
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit")
        );
    }

    #[cfg(feature = "libp2p-backend")]
    #[test]
    fn storage_identity_is_byte_compatible_with_libp2p() {
        use std::str::FromStr;

        // 1. Storage SigningKeypair -> libp2p Keypair roundtrip & exact PeerId match.
        let storage_kp = SigningKeypair::generate_ed25519();
        let storage_proto = storage_kp.to_protobuf_encoding().unwrap();
        let lp_kp = ::libp2p::identity::Keypair::from_protobuf_encoding(&storage_proto).unwrap();

        assert_eq!(
            storage_kp.public().encode_protobuf(),
            lp_kp.public().encode_protobuf()
        );
        assert_eq!(
            storage_kp.public().to_peer_id().to_bytes(),
            lp_kp.public().to_peer_id().to_bytes()
        );
        assert_eq!(
            storage_kp.public().to_peer_id().to_base58(),
            lp_kp.public().to_peer_id().to_base58()
        );

        // 2. libp2p Keypair -> storage SigningKeypair roundtrip & cross-signature verification.
        let lp_kp2 = ::libp2p::identity::Keypair::generate_ed25519();
        let lp_proto = lp_kp2.to_protobuf_encoding().unwrap();
        let storage_kp2 = SigningKeypair::from_protobuf_encoding(&lp_proto).unwrap();
        assert_eq!(
            storage_kp2.public().to_peer_id().to_base58(),
            lp_kp2.public().to_peer_id().to_base58()
        );

        let msg = b"cross-backend ed25519 compatibility check";
        let storage_sig = storage_kp2.sign(msg).unwrap();
        assert!(lp_kp2.public().verify(msg, &storage_sig));
        let lp_sig = lp_kp2.sign(msg).unwrap();
        assert!(storage_kp2.public().verify(msg, &lp_sig));

        // 3. JSON serialization of PeerId matches libp2p::PeerId identically.
        let sp = storage_kp.public().to_peer_id();
        let lp = lp_kp.public().to_peer_id();
        assert_eq!(
            serde_json::to_string(&sp).unwrap(),
            serde_json::to_string(&lp).unwrap()
        );
        assert_eq!(PeerId::from_str(&lp.to_base58()).unwrap(), sp);
    }

    #[test]
    fn network_addr_parsing_and_peer_id_extraction() {
        use std::str::FromStr;

        let relay = SigningKeypair::generate_ed25519().public().to_peer_id();
        let target = SigningKeypair::generate_ed25519().public().to_peer_id();

        let direct = NetworkAddr::from_str(&format!("/ip4/127.0.0.1/tcp/4001/p2p/{target}")).unwrap();
        assert_eq!(direct.embedded_peer_id(), Some(target));
        assert_eq!(
            direct.without_trailing_peer_id().as_str(),
            "/ip4/127.0.0.1/tcp/4001"
        );

        let relayed = NetworkAddr::from_str(&format!(
            "/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{target}"
        ))
        .unwrap();
        assert_eq!(relayed.embedded_peer_id(), Some(target));
        assert_eq!(
            relayed.without_trailing_peer_id().as_str(),
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit")
        );

        let uri = NetworkAddr::from_str(&format!("quic://127.0.0.1:4001?peer={target}")).unwrap();
        assert_eq!(uri.embedded_peer_id(), Some(target));

        // Bare PeerIds, whitespace, and Streuen tickets must not parse as NetworkAddr.
        assert!(NetworkAddr::from_str(&target.to_base58()).is_err());
        assert!(NetworkAddr::from_str("streuen://contact/abc").is_err());
        assert!(NetworkAddr::from_str("streuen://pair/abc").is_err());
        assert!(NetworkAddr::from_str("not an addr").is_err());
    }

    /// Test-only in-memory `NetworkBackend` verifying that the entire Streuen stack
    /// (storage, hybrid PQ E2EE messaging, channels, and independent audio/video media streams)
    /// operates cleanly without `libp2p`.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn custom_non_libp2p_network_backend_runs_full_e2ee_chat_and_media_call() {
        use std::collections::{HashMap, VecDeque};
        use std::pin::Pin;
        use std::sync::{Arc, Mutex};
        use std::task::{Context, Poll, Waker};
        use std::time::Duration;

        use futures::{AsyncRead, AsyncWrite};
        use futures_channel::mpsc::{self, UnboundedSender};
        use streuen_storage::{ChannelKind, MemoryStorage};

        use crate::app::{ToApp, ToChat};

        // Simple in-memory bidirectional async byte pipe implementing AsyncRead + AsyncWrite.
        struct PipeHalf {
            buf: VecDeque<u8>,
            closed: bool,
            read_waker: Option<Waker>,
        }
        struct InMemoryStream {
            rx: Arc<Mutex<PipeHalf>>,
            tx: Arc<Mutex<PipeHalf>>,
        }
        fn memory_duplex() -> (InMemoryStream, InMemoryStream) {
            let a = Arc::new(Mutex::new(PipeHalf {
                buf: VecDeque::new(),
                closed: false,
                read_waker: None,
            }));
            let b = Arc::new(Mutex::new(PipeHalf {
                buf: VecDeque::new(),
                closed: false,
                read_waker: None,
            }));
            (
                InMemoryStream {
                    rx: a.clone(),
                    tx: b.clone(),
                },
                InMemoryStream { rx: b, tx: a },
            )
        }
        impl AsyncRead for InMemoryStream {
            fn poll_read(
                self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut [u8],
            ) -> Poll<std::io::Result<usize>> {
                let mut rx = self.rx.lock().unwrap();
                if !rx.buf.is_empty() {
                    let mut n = 0;
                    while n < buf.len() {
                        if let Some(byte) = rx.buf.pop_front() {
                            buf[n] = byte;
                            n += 1;
                        } else {
                            break;
                        }
                    }
                    return Poll::Ready(Ok(n));
                }
                if rx.closed {
                    return Poll::Ready(Ok(0));
                }
                rx.read_waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
        impl AsyncWrite for InMemoryStream {
            fn poll_write(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
                buf: &[u8],
            ) -> Poll<std::io::Result<usize>> {
                let mut tx = self.tx.lock().unwrap();
                if tx.closed {
                    return Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()));
                }
                tx.buf.extend(buf);
                if let Some(w) = tx.read_waker.take() {
                    w.wake();
                }
                Poll::Ready(Ok(buf.len()))
            }
            fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
                Poll::Ready(Ok(()))
            }
            fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
                let mut tx = self.tx.lock().unwrap();
                tx.closed = true;
                if let Some(w) = tx.read_waker.take() {
                    w.wake();
                }
                Poll::Ready(Ok(()))
            }
        }
        impl Drop for InMemoryStream {
            fn drop(&mut self) {
                let mut tx = self.tx.lock().unwrap();
                tx.closed = true;
                if let Some(w) = tx.read_waker.take() {
                    w.wake();
                }
            }
        }

        struct PeerNodeEntry {
            event_tx: UnboundedSender<TransportEvent>,
            audio_tx: UnboundedSender<MediaStreamLifecycle>,
            video_tx: UnboundedSender<MediaStreamLifecycle>,
        }
        #[derive(Default)]
        struct InMemoryHub {
            nodes: HashMap<PeerId, PeerNodeEntry>,
            addrs: HashMap<NetworkAddr, PeerId>,
            next_req_id: u64,
            pending_reqs: HashMap<RequestId, PeerId>,
        }

        struct InMemoryBackend {
            hub: Arc<Mutex<InMemoryHub>>,
        }
        struct InMemoryHandle {
            local_peer: PeerId,
            hub: Arc<Mutex<InMemoryHub>>,
        }

        impl NetworkHandle for InMemoryHandle {
            fn send(&self, command: TransportCommand) {
                let mut hub = self.hub.lock().unwrap();
                match command {
                    TransportCommand::ListenOn(addr) => {
                        hub.addrs.insert(addr.clone(), self.local_peer);
                        if let Some(node) = hub.nodes.get(&self.local_peer) {
                            let _ = node
                                .event_tx
                                .unbounded_send(TransportEvent::ListeningOn(addr));
                        }
                    }
                    TransportCommand::DialPeerAddrs { peer_id, .. }
                    | TransportCommand::ConnectPeer(peer_id) => {
                        if hub.nodes.contains_key(&peer_id) {
                            if let Some(me) = hub.nodes.get(&self.local_peer) {
                                let _ = me
                                    .event_tx
                                    .unbounded_send(TransportEvent::PeerConnected(peer_id));
                            }
                            if let Some(them) = hub.nodes.get(&peer_id) {
                                let _ = them
                                    .event_tx
                                    .unbounded_send(TransportEvent::PeerConnected(self.local_peer));
                            }
                        }
                    }
                    TransportCommand::SendRequest { peer_id, request } => {
                        hub.next_req_id += 1;
                        let req_id = RequestId(hub.next_req_id);
                        hub.pending_reqs.insert(req_id, self.local_peer);
                        if let Some(target) = hub.nodes.get(&peer_id) {
                            let _ = target.event_tx.unbounded_send(
                                TransportEvent::RequestReceived {
                                    peer_id: self.local_peer,
                                    request_id: req_id,
                                    request,
                                },
                            );
                        }
                    }
                    TransportCommand::SendResponse {
                        request_id,
                        response,
                    } => {
                        if let Some(requester) = hub.pending_reqs.remove(&request_id)
                            && let Some(target) = hub.nodes.get(&requester)
                        {
                            let _ = target.event_tx.unbounded_send(
                                TransportEvent::ResponseReceived {
                                    peer_id: self.local_peer,
                                    response,
                                },
                            );
                        }
                    }
                    TransportCommand::OpenMediaStream { peer_id, lane } => {
                        let (local_stream, remote_stream) = memory_duplex();
                        if let Some(remote) = hub.nodes.get(&peer_id) {
                            let tx = match lane {
                                MediaLane::Audio => &remote.audio_tx,
                                MediaLane::Video => &remote.video_tx,
                            };
                            let _ = tx.unbounded_send(MediaStreamLifecycle::InboundOpened {
                                peer_id: self.local_peer,
                                stream: Box::new(remote_stream),
                            });
                        }
                        if let Some(local) = hub.nodes.get(&self.local_peer) {
                            let tx = match lane {
                                MediaLane::Audio => &local.audio_tx,
                                MediaLane::Video => &local.video_tx,
                            };
                            let _ = tx.unbounded_send(MediaStreamLifecycle::OutboundOpened {
                                peer_id,
                                stream: Box::new(local_stream),
                            });
                        }
                    }
                    TransportCommand::Shutdown => {
                        hub.nodes.remove(&self.local_peer);
                    }
                    _ => {}
                }
            }
        }

        impl NetworkBackend for InMemoryBackend {
            fn name(&self) -> &'static str {
                "in-memory-test"
            }

            fn start(
                self: Box<Self>,
                config: NetworkConfig,
                media_sinks: MediaStreamSinks,
            ) -> Result<StartedNetwork, NetworkError> {
                let local_peer = config.local_keypair.public().to_peer_id();
                let (event_tx, event_rx) = mpsc::unbounded();
                self.hub.lock().unwrap().nodes.insert(
                    local_peer,
                    PeerNodeEntry {
                        event_tx,
                        audio_tx: media_sinks.audio_tx,
                        video_tx: media_sinks.video_tx,
                    },
                );
                Ok(StartedNetwork {
                    handle: Arc::new(InMemoryHandle {
                        local_peer,
                        hub: self.hub,
                    }),
                    events: event_rx,
                })
            }
        }

        let hub = Arc::new(Mutex::new(InMemoryHub::default()));
        let mut alice = ChatApp::with_storage_and_backend(
            "Alice".into(),
            "Laptop".into(),
            Box::new(MemoryStorage::new()),
            Box::new(InMemoryBackend { hub: hub.clone() }),
        )
        .unwrap();
        let mut bob = ChatApp::with_storage_and_backend(
            "Bob".into(),
            "Desktop".into(),
            Box::new(MemoryStorage::new()),
            Box::new(InMemoryBackend { hub: hub.clone() }),
        )
        .unwrap();

        assert_eq!(alice.backend_name(), "in-memory-test");
        alice.chat_dispatch(ToChat::ListenOn("mem://alice".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("mem://bob".parse().unwrap()));

        for _ in 0..40 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if !alice.listen_addrs().is_empty() && !bob.listen_addrs().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(alice.listen_addrs()[0].as_str(), "mem://alice");

        // 1. Exchange identities via ContactTicket over the custom backend.
        let bob_ticket = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();
        let alice_uid = alice.user_id();
        let bob_uid = bob.user_id();

        let mut synced = false;
        for _ in 0..80 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.known_identity(&bob_uid).is_some() && bob.known_identity(&alice_uid).is_some()
            {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(synced, "custom backend must complete hybrid PQ identity sync");

        // 2. Send an E2EE DM message over the custom backend.
        let dm_id = ConversationId::direct(&alice_uid, &bob_uid);
        alice
            .send_text_message(
                dm_id.clone(),
                "Hello over pluggable backend!".into(),
                Some(bob_uid.clone()),
            )
            .unwrap();
        let mut bob_got_dm = false;
        for _ in 0..80 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if bob
                .messages_for(&dm_id)
                .iter()
                .any(|m| m.text_body() == Some("Hello over pluggable backend!"))
            {
                bob_got_dm = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(bob_got_dm, "Bob must decrypt DM over custom backend");

        // 3. Create a Video channel, invite Bob, join call, and stream E2EE audio + video over BoxedMediaStream!
        let (video_id, _) = alice
            .create_channel_with_kind("custom-call".into(), ChannelKind::Video)
            .unwrap();
        alice
            .invite_user_to_channel(video_id.clone(), "custom-call".into(), bob_uid.clone())
            .unwrap();
        let mut bob_invited = false;
        for _ in 0..80 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if bob
                .channels_with_info()
                .iter()
                .any(|c| c.conversation_id == video_id)
            {
                bob_invited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(bob_invited);

        alice.join_call(video_id.clone()).unwrap();
        bob.join_call(video_id.clone()).unwrap();
        let mut both_joined = false;
        for _ in 0..80 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.call_participants_for(&video_id).len() == 2
                && bob.call_participants_for(&video_id).len() == 2
            {
                both_joined = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(both_joined);

        let test_audio = crate::media::encode_mulaw_f32(&vec![0.25f32; 160]);
        let test_frame = crate::media::generate_test_pattern_frame(16, 12, 1, 50, false);
        alice.push_external_audio_frame(test_audio.clone(), 16_000, true, 75);
        alice.push_external_video_frame(test_frame);

        let mut got_audio = false;
        let mut got_video = false;
        for _ in 0..80 {
            let _ = alice.drain_events();
            for ev in bob.drain_events() {
                if let ToApp::AudioFrameReceived {
                    conversation_id,
                    sender_user_id,
                    mulaw_bytes,
                    ..
                } = ev
                    && conversation_id == video_id
                    && sender_user_id == alice_uid
                    && mulaw_bytes == test_audio
                {
                    got_audio = true;
                }
            }
            if let Some(snap) = bob.active_call()
                && snap.remote_video_frames.contains_key(&alice_uid)
            {
                got_video = true;
            }
            if got_audio && got_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(got_audio, "Bob must decrypt E2EE audio over custom BoxedMediaStream");
        assert!(got_video, "Bob must decrypt E2EE video over custom BoxedMediaStream");

        alice.drop_call().unwrap();
        bob.drop_call().unwrap();
    }
}
