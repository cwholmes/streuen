#![cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]

mod common;

use std::time::Duration;

use streuen_chat::ChatApp;
use streuen_chat::app::{ToApp, ToChat};
use streuen_chat::media::{encode_mulaw_f32, generate_test_pattern_frame};
use streuen_storage::{ChannelKind, MemoryStorage};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn end_to_end_voice_video_channel_invite_join_e2ee_media_and_drop() {
    let mut alice = ChatApp::with_storage(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob = ChatApp::with_storage(
        "Bob".into(),
        "Desktop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    let _ = common::wait_for_listen_addr(&mut alice).await;
    let _ = common::wait_for_listen_addr(&mut bob).await;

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
        .create_channel_with_kind("standup".into(), ChannelKind::Video)
        .unwrap();
    alice
        .invite_user_to_channel(video_id.clone(), "standup".into(), bob_uid)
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
                && conversation_id == video_id
                && channel_name == "standup"
                && channel_kind == ChannelKind::Video
            {
                bob_got_video_invite = true;
            }
        }
        if bob_got_video_invite {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bob_got_video_invite);
    assert_eq!(bob.channel_kind(&video_id), ChannelKind::Video);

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

    let test_audio = encode_mulaw_f32(&vec![0.25f32; 160]);
    let test_frame = generate_test_pattern_frame(16, 12, 1, 50, false);
    alice.push_external_audio_frame(test_audio.clone(), 16_000, true, 75);
    alice.push_external_video_frame(test_frame);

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
                && conversation_id == video_id
                && sender_user_id == alice_uid
                && mulaw_bytes == test_audio
            {
                bob_got_audio = true;
            }
        }
        if let Some(snap) = bob.active_call()
            && snap.remote_video_frames.contains_key(&alice_uid)
        {
            bob_got_video = true;
        }
        if bob_got_audio && bob_got_video {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bob_got_audio);
    assert!(bob_got_video);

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
    assert!(bob_saw_muted);

    bob.drop_call().unwrap();
    assert!(bob.active_call().is_none());
    assert!(
        bob.channels_with_info()
            .iter()
            .any(|c| c.conversation_id == video_id)
    );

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
    assert!(alice_saw_drop);

    alice.drop_call().unwrap();
    assert!(alice.active_call().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn end_to_end_three_peer_relayed_encrypted_call_over_persistent_streams() {
    // Topology: Alice <-> Bob (Relay) <-> Carol. Alice and Carol never connect directly.
    let mut alice = ChatApp::with_storage(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob = ChatApp::with_storage(
        "Bob".into(),
        "Relay".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut carol = ChatApp::with_storage(
        "Carol".into(),
        "Desktop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    carol.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    let _ = common::wait_for_listen_addr(&mut alice).await;
    let _ = common::wait_for_listen_addr(&mut bob).await;
    let _ = common::wait_for_listen_addr(&mut carol).await;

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
    assert!(synced);
    assert_eq!(alice.connected_peer_count(), 1);
    assert_eq!(carol.connected_peer_count(), 1);

    let (chan_id, _) = bob
        .create_channel_with_kind("relay-room".into(), ChannelKind::Video)
        .unwrap();
    bob.invite_user_to_channel(chan_id.clone(), "relay-room".into(), alice_uid.clone())
        .unwrap();
    bob.invite_user_to_channel(chan_id.clone(), "relay-room".into(), carol_uid)
        .unwrap();

    let mut both_invited = false;
    for _ in 0..120 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        let _ = carol.drain_events();
        if alice
            .channels_with_info()
            .iter()
            .any(|c| c.conversation_id == chan_id)
            && carol
                .channels_with_info()
                .iter()
                .any(|c| c.conversation_id == chan_id)
        {
            both_invited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(both_invited);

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
    assert!(all_three_seen);

    let test_audio = encode_mulaw_f32(&vec![0.25f32; 320]);
    let test_frame = generate_test_pattern_frame(160, 120, 3, 50, false);
    alice.push_external_audio_frame(test_audio.clone(), 16_000, true, 70);
    alice.push_external_video_frame(test_frame);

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
                && conversation_id == chan_id
                && sender_user_id == alice_uid
                && mulaw_bytes == test_audio
            {
                carol_got_alice_audio = true;
            }
        }
        if let Some(snap) = carol.active_call()
            && snap.remote_video_frames.contains_key(&alice_uid)
        {
            carol_got_alice_video = true;
        }
        if carol_got_alice_audio && carol_got_alice_video {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert!(carol_got_alice_audio);
    assert!(carol_got_alice_video);

    let bob_snap = bob.active_call().unwrap();
    let carol_snap = carol.active_call().unwrap();
    assert!(bob_snap.relayed_tx_packets >= 2);
    assert!(carol_snap.relayed_rx_packets >= 2);

    alice.drop_call().unwrap();
    bob.drop_call().unwrap();
    carol.drop_call().unwrap();
}
