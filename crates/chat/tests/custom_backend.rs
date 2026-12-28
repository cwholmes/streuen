#![cfg(not(target_arch = "wasm32"))]

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use futures::{AsyncRead, AsyncWrite};
use futures_channel::mpsc::{self, UnboundedSender};
use streuen_chat::app::{ToApp, ToChat};
use streuen_chat::media::{encode_mulaw_f32, generate_test_pattern_frame};
use streuen_chat::{
    ChatApp, MediaLane, MediaStreamLifecycle, MediaStreamSinks, NetworkAddr, NetworkBackend,
    NetworkConfig, NetworkError, NetworkHandle, RequestId, StartedNetwork, TransportCommand,
    TransportEvent,
};
use streuen_storage::{ChannelKind, ConversationId, MemoryStorage, PeerId};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_non_libp2p_network_backend_runs_full_e2ee_chat_and_media_call() {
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
        screen_tx: UnboundedSender<MediaStreamLifecycle>,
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
                            MediaLane::Screen => &remote.screen_tx,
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
                            MediaLane::Screen => &local.screen_tx,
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
                    screen_tx: media_sinks.screen_tx,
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
        Box::new(InMemoryBackend { hub }),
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

    let bob_ticket = bob.create_contact_ticket().unwrap();
    alice.add_contact_ticket(bob_ticket).unwrap();
    let alice_uid = alice.user_id();
    let bob_uid = bob.user_id();

    let mut synced = false;
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        if alice.known_identity(&bob_uid).is_some() && bob.known_identity(&alice_uid).is_some() {
            synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(synced);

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
    assert!(bob_got_dm);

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

    let test_audio = encode_mulaw_f32(&vec![0.25f32; 160]);
    let test_frame = generate_test_pattern_frame(16, 12, 1, 50, false);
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
    assert!(got_audio);
    assert!(got_video);

    // Turning camera OFF must remove Alice's cached video frame on Bob (no frozen last frame).
    assert!(!alice.toggle_video().unwrap());
    let mut bob_cleared_camera = false;
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        let light = bob.active_call_light().unwrap();
        if !light.remote_video_gens.contains_key(&alice_uid)
            && !bob
                .active_call()
                .unwrap()
                .remote_video_frames
                .contains_key(&alice_uid)
        {
            bob_cleared_camera = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        bob_cleared_camera,
        "Bob must remove Alice's camera tile when Alice turns her camera off"
    );

    // Turning camera back ON restores Alice's video stream on Bob.
    assert!(alice.toggle_video().unwrap());
    let mut alice_cam_on_seen = false;
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        if bob
            .call_participants_for(&video_id)
            .iter()
            .any(|p| p.user_id == alice_uid && p.video_enabled)
        {
            alice_cam_on_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(alice_cam_on_seen);
    alice.push_external_video_frame(generate_test_pattern_frame(16, 12, 3, 60, false));
    let mut bob_restored_camera = false;
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        if bob
            .active_call()
            .unwrap()
            .remote_video_frames
            .contains_key(&alice_uid)
        {
            bob_restored_camera = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        bob_restored_camera,
        "Bob must see Alice's camera again when Alice re-enables it"
    );

    // -----------------------------------------------------------------------
    // Opt-in E2EE Screen Sharing (Video + Per-App Audio) alongside active Camera
    // -----------------------------------------------------------------------
    alice
        .start_external_screen_share("Firefox".into(), true)
        .unwrap();

    // Wait for Bob's roster to reflect Alice's screen share advertisement.
    let mut bob_saw_share = false;
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        if bob.call_participants_for(&video_id).iter().any(|p| {
            p.user_id == alice_uid
                && p.screen_sharing
                && p.screen_share_audio
                && p.screen_share_label.as_deref() == Some("Firefox")
        }) {
            bob_saw_share = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bob_saw_share, "Bob must see Alice's screen share in roster");

    // Before Bob clicks Watch, Alice sends zero screen packets over the wire.
    let screen_frame_1 = generate_test_pattern_frame(32, 18, 2, 40, false);
    let screen_audio_1 = encode_mulaw_f32(&vec![0.30f32; 160]);
    alice.push_external_screen_frame(screen_frame_1);
    alice.push_external_screen_audio_frame(screen_audio_1, 16_000);
    tokio::time::sleep(Duration::from_millis(40)).await;
    let _ = alice.drain_events();
    let _ = bob.drain_events();
    assert_eq!(alice.active_call().unwrap().tx_screen_frames, 0);
    assert!(
        !bob.active_call()
            .unwrap()
            .remote_screen_frames
            .contains_key(&alice_uid)
    );

    // Bob opts in to watch Alice's screen share.
    bob.watch_screen_share(alice_uid.clone()).unwrap();
    let mut alice_saw_watcher = false;
    let alice_peer = alice.device_peer_id();
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        if alice
            .call_participants_for(&video_id)
            .iter()
            .any(|p| p.user_id == bob_uid && p.watching_screen_shares.contains(&alice_peer))
        {
            alice_saw_watcher = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        alice_saw_watcher,
        "Alice must see Bob watching her screen share"
    );

    // Now Alice transmits screen video + app audio; Bob receives BOTH while camera stays intact!
    let screen_frame_2 = generate_test_pattern_frame(64, 36, 7, 65, false);
    let screen_audio_2 = encode_mulaw_f32(&vec![0.42f32; 160]);
    alice.push_external_screen_frame(screen_frame_2);
    alice.push_external_screen_audio_frame(screen_audio_2.clone(), 16_000);

    let mut bob_got_screen_video = false;
    let mut bob_got_screen_audio = false;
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
                && mulaw_bytes == screen_audio_2
            {
                bob_got_screen_audio = true;
            }
        }
        if let Some(snap) = bob.active_call()
            && let Some(sf) = snap.remote_screen_frames.get(&alice_uid)
            && (sf.width, sf.height) == (64, 36)
        {
            assert!(snap.remote_video_frames.contains_key(&alice_uid));
            bob_got_screen_video = true;
        }
        if bob_got_screen_video && bob_got_screen_audio {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(bob_got_screen_video, "Bob must receive E2EE screen video");
    assert!(
        bob_got_screen_audio,
        "Bob must receive E2EE shared app audio"
    );

    // Bob mutes stream audio independently -> subsequent screen audio is dropped locally.
    assert!(bob.toggle_screen_share_audio_mute(&alice_uid).unwrap());
    let muted_screen_audio = encode_mulaw_f32(&vec![0.55f32; 160]);
    alice.push_external_screen_audio_frame(muted_screen_audio.clone(), 16_000);
    tokio::time::sleep(Duration::from_millis(50)).await;
    for ev in bob.drain_events() {
        if let ToApp::AudioFrameReceived { mulaw_bytes, .. } = ev {
            assert_ne!(
                mulaw_bytes, muted_screen_audio,
                "muted stream audio must not play"
            );
        }
    }

    // Alice stops sharing -> Bob's watched/remote screen state prunes automatically.
    alice.stop_screen_share().unwrap();
    let mut bob_pruned = false;
    for _ in 0..80 {
        let _ = alice.drain_events();
        let _ = bob.drain_events();
        let snap = bob.active_call().unwrap();
        if !snap.watched_screen_shares.contains(&alice_uid)
            && !snap.remote_screen_frames.contains_key(&alice_uid)
        {
            bob_pruned = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        bob_pruned,
        "Bob's watched screen share should prune when sharer stops"
    );

    alice.drop_call().unwrap();
    bob.drop_call().unwrap();
}
