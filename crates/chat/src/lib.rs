pub mod app;
pub mod call;
pub mod discovery;
mod libp2p;
pub mod media;

pub use app::ChatApp;
pub use call::{ActiveCallSnapshot, CallParticipant, CallSignalAction, EncryptedMediaKind, VideoFrame};
pub use discovery::{ContactTicket, PairingTicket};
pub use media::{DeviceInventory, MediaDeviceInfo, MediaDeviceKind};
pub use streuen_storage as storage;

#[cfg(test)]
mod tests {
    use ::libp2p::Multiaddr;
    use streuen_storage::{ConversationId, MemoryStorage};

    use super::*;
    use crate::app::{ToApp, ToChat};
    use crate::discovery::{
        derive_contact_shared_secret, derive_rendezvous_namespace, epoch_day,
    };

    #[test]
    fn contact_and_pairing_ticket_roundtrip() {
        let root = ::libp2p::identity::Keypair::generate_ed25519();
        let dev = ::libp2p::identity::Keypair::generate_ed25519();
        let uid = streuen_storage::UserId::from_root_keypair(&root);
        let addr: Multiaddr = "/ip4/127.0.0.1/tcp/4001".parse().unwrap();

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
            streuen_storage::UserId::from_root_keypair(&::libp2p::identity::Keypair::generate_ed25519());
        let bob =
            streuen_storage::UserId::from_root_keypair(&::libp2p::identity::Keypair::generate_ed25519());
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

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_multi_device_pairing_and_p2p_merkle_dag_sync() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> Multiaddr {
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

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_channel_creation_and_dm_invite_over_libp2p() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> Multiaddr {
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

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn display_name_update_and_multi_device_channel_pq_key_sync() {
        use std::time::Duration;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> Multiaddr {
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
        let peer_a = ::libp2p::identity::Keypair::generate_ed25519()
            .public()
            .to_peer_id();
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

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn end_to_end_voice_video_channel_invite_join_e2ee_media_and_drop() {
        use std::time::Duration;
        use streuen_storage::ChannelKind;

        async fn wait_for_listen_addr(app: &mut ChatApp) -> Multiaddr {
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
}
