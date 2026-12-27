#![cfg(all(feature = "libp2p-backend", not(target_arch = "wasm32")))]

mod common;

use std::time::Duration;

use streuen_chat::app::{ToApp, ToChat};
use streuen_chat::{ChatApp, ContactTicket, PairingTicket};
use streuen_storage::{ConversationId, MemoryStorage};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn end_to_end_multi_device_pairing_and_p2p_merkle_dag_sync() {
    let mut bob_desktop = ChatApp::with_storage(
        "Bob".into(),
        "Desktop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob_phone = ChatApp::with_storage(
        "NewPhone".into(),
        "Phone".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut alice = ChatApp::with_storage(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    bob_desktop.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    bob_phone.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));

    let _desktop_addr = common::wait_for_listen_addr(&mut bob_desktop).await;
    let _phone_addr = common::wait_for_listen_addr(&mut bob_phone).await;
    let _alice_addr = common::wait_for_listen_addr(&mut alice).await;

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
    assert_eq!(bob_desktop.messages_for(&dm_id), bob_phone.messages_for(&dm_id));
    let raw_desktop = bob_desktop.raw_messages_for(&dm_id);
    assert!(
        raw_desktop
            .iter()
            .all(|b| b.is_encrypted() && b.pq_signature.is_some())
    );
    let raw_json = serde_json::to_string(&raw_desktop).unwrap();
    assert!(!raw_json.contains("Hello Bob on desktop and phone!"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn end_to_end_channel_creation_and_dm_invite_over_libp2p() {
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

    let (chan_id, _) = alice.create_channel("engineering".into()).unwrap();
    alice
        .invite_user_to_channel(chan_id.clone(), "engineering".into(), bob_uid)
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
                && conversation_id == chan_id
                && channel_name == "engineering"
            {
                bob_joined = true;
            }
        }
        if bob_joined {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bob_joined, "Bob should receive and join #engineering invite");
    assert!(
        bob.channels()
            .iter()
            .any(|(id, name)| id == &chan_id && name == "engineering")
    );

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
    assert!(alice_got_chan_msg);
    let raw_chan = alice.raw_messages_for(&chan_id);
    let encrypted_blocks: Vec<_> = raw_chan.iter().filter(|b| b.is_encrypted()).collect();
    assert!(!encrypted_blocks.is_empty());
    assert!(encrypted_blocks.iter().all(|b| b.pq_signature.is_some()));
    let raw_json = serde_json::to_string(&raw_chan).unwrap();
    assert!(!raw_json.contains("Thanks for the invite!"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_name_update_and_multi_device_channel_pq_key_sync() {
    let mut alice = ChatApp::with_storage(
        "Alice".into(),
        "Laptop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob_desktop = ChatApp::with_storage(
        "Bob".into(),
        "Desktop".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();
    let mut bob_phone = ChatApp::with_storage(
        "Phone".into(),
        "Phone".into(),
        Box::new(MemoryStorage::new()),
    )
    .unwrap();

    alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    bob_desktop.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    bob_phone.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
    let _ = common::wait_for_listen_addr(&mut alice).await;
    let _ = common::wait_for_listen_addr(&mut bob_desktop).await;
    let _ = common::wait_for_listen_addr(&mut bob_phone).await;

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
    assert!(paired);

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
    assert!(alice_saw_new_name);

    let (chan_id, _) = alice.create_channel("team".into()).unwrap();
    alice
        .invite_user_to_channel(chan_id.clone(), "team".into(), bob_uid)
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
    assert!(desktop_decrypted);
    assert!(phone_decrypted);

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
    assert!(desktop_got_reply);
    assert!(alice_got_reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_dials_to_same_peer_are_deduplicated_without_errors() {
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
    let bob_addr = common::wait_for_listen_addr(&mut bob).await;

    let bob_peer = bob.device_peer_id();
    let bob_full_addr = bob_addr.with_peer_id(bob_peer);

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
    assert_eq!(alice_connected_count, 1);
    assert!(alice_errors.is_empty(), "unexpected errors: {alice_errors:?}");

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

    assert_eq!(alice_connected_count, 1);
    assert!(alice_errors.is_empty());
    assert_eq!(alice.connected_peer_count(), 1);
}
