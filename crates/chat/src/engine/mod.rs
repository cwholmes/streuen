//! Transport-agnostic Streuen node protocol & synchronization engine.
//!
//! Coordinates all application-level P2P logic—hybrid PQ identity exchange, Merkle DAG head/block
//! synchronization, Hybrid KEM conversation key wrapping/recovery, multi-device pairing & CRDT
//! self-sync, channel invitations, call signaling, and blind mailboxes—strictly over the
//! pluggable [`NetworkBackend`] / [`NetworkHandle`] abstraction.
//!
//! ## Lock Ordering Invariant
//! Whenever multiple shared locks must be acquired simultaneously across `ChatApp`, `engine`,
//! and `media_plane`, always acquire in the strict order:
//! `connected_peers -> store -> calls -> audio_mixer` (and `store -> media_keys`).

mod commands;
mod requests;
mod responses;
mod sync;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use futures::{StreamExt, select};
use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use streuen_storage::{
    ChannelKind, ContentHash, ConversationId, HybridKemPublicKey, LocalStore, MailboxEnvelope,
    MailboxStore, MessageBlock, PeerId, SigningKeypair, UserId,
};

use crate::app::{ToApp, error::ChatAppError};
use crate::call::{CallRegistry, CallSignalAction};
use crate::discovery::{ContactTicket, PairingTicket};
use crate::media::AudioMixer;
use crate::media_plane::{MediaKeyCache, MediaPlaneDeps, MediaPlaneHandle, spawn_media_plane};
use crate::network::{
    MediaStreamSinks, NetworkAddr, NetworkBackend, NetworkConfig, NetworkHandle, RequestId,
    TransportCommand, TransportEvent,
};
use crate::protocol::{SyncRequest, SyncResponse};

/// Active one-time pairing secret held on the host device while waiting for a new device to scan/connect.
#[derive(Clone, Debug)]
pub(crate) struct ActivePairing {
    pub secret: [u8; 32],
    pub expires_at_ms: u64,
}

/// Shared state accessible from both `ChatApp` and the background protocol engine & media plane.
pub(crate) struct SharedNodeState {
    pub store: Arc<Mutex<LocalStore>>,
    pub media_keys: MediaKeyCache,
    pub listen_addrs: Arc<Mutex<Vec<NetworkAddr>>>,
    pub connected_peers: Arc<Mutex<HashSet<PeerId>>>,
    pub active_pairing: Arc<Mutex<Option<ActivePairing>>>,
    pub mailbox: Arc<Mutex<MailboxStore>>,
    pub calls: Arc<Mutex<CallRegistry>>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub app_tx: UnboundedSender<ToApp>,
}

/// Commands dispatched from UI / `ChatApp` to the background node protocol engine.
#[derive(Clone, Debug)]
pub enum ToChat {
    ListenOn(NetworkAddr),
    AddBootstrapPeers(Vec<NetworkAddr>),
    Connect(PeerId),
    DialAddr(NetworkAddr),
    DialPeerAddrs {
        peer_id: PeerId,
        addrs: Vec<NetworkAddr>,
    },
    ConnectContactTicket(ContactTicket),
    RedeemPairingTicket(PairingTicket),
    BroadcastBlock {
        conversation_id: ConversationId,
        block: Box<MessageBlock>,
        recipient_user: Option<UserId>,
    },
    BroadcastAccountState,
    BroadcastProfile {
        display_name: String,
    },
    SendChannelInvite {
        conversation_id: ConversationId,
        channel_name: String,
        channel_kind: ChannelKind,
        invitee_user_id: UserId,
    },
    SendCallSignal {
        conversation_id: ConversationId,
        action: CallSignalAction,
    },
    RequestMissingMediaKey {
        peer: PeerId,
        conversation_id: ConversationId,
        key_id: ContentHash,
    },
    SyncAllPeers,
    PublishPrivateDiscovery {
        rendezvous_peer: Option<PeerId>,
        shared_secret: [u8; 32],
    },
    StoreMailboxEnvelope {
        mailbox_peer: PeerId,
        envelope: MailboxEnvelope,
    },
    FetchMailboxEnvelopes {
        mailbox_peer: PeerId,
    },
    Shutdown,
}

/// Cloneable handle for sending high-level [`ToChat`] commands to the node engine.
#[derive(Clone)]
pub(crate) struct EngineCommandSender {
    tx: UnboundedSender<ToChat>,
}

impl EngineCommandSender {
    pub(crate) fn send(&self, cmd: ToChat) {
        let _ = self.tx.unbounded_send(cmd);
    }
}

/// Mutable state owned exclusively by the background node protocol engine task.
pub(super) struct EngineState {
    pub(super) transport: Arc<dyn NetworkHandle>,
    pub(super) shared: SharedNodeState,
    pub(super) media_plane: MediaPlaneHandle,
    pub(super) connected_peers: HashSet<PeerId>,
    pub(super) pending_pairings: HashMap<PeerId, PairingTicket>,
    pub(super) peer_kem_cache: HashMap<PeerId, HybridKemPublicKey>,
}

impl EngineState {
    pub(super) fn emit(&self, event: ToApp) {
        let _ = self.shared.app_tx.unbounded_send(event);
    }

    pub(super) fn send_request(&self, peer_id: PeerId, request: SyncRequest) {
        self.transport
            .send(TransportCommand::SendRequest { peer_id, request });
    }

    pub(super) fn send_response(&self, request_id: RequestId, response: SyncResponse) {
        self.transport.send(TransportCommand::SendResponse {
            request_id,
            response,
        });
    }

    fn handle_transport_event(&mut self, event: TransportEvent) {
        match event {
            TransportEvent::ListeningOn(address) => {
                tracing::info!("Listening on {address}");
                {
                    let mut addrs = self.shared.listen_addrs.lock().unwrap();
                    if !addrs.contains(&address) {
                        addrs.push(address.clone());
                    }
                }
                self.emit(ToApp::ListeningOn(address));
            }
            TransportEvent::PeerConnected(peer_id) => {
                if !self.connected_peers.insert(peer_id) {
                    return;
                }
                self.shared.connected_peers.lock().unwrap().insert(peer_id);
                self.emit(ToApp::PeerConnected(peer_id));

                if let Some(ticket) = self.pending_pairings.remove(&peer_id) {
                    let req = self.build_pair_device_request(ticket.pairing_secret);
                    self.send_request(peer_id, req);
                } else {
                    let (local_chain, display_name, kem_pub) = {
                        let store = self.shared.store.lock().unwrap();
                        (
                            store.identity_chain().clone(),
                            store.display_name(),
                            store.device_hybrid_kem_public_key().clone(),
                        )
                    };
                    self.send_request(
                        peer_id,
                        SyncRequest::ExchangeIdentity {
                            chain: local_chain,
                            display_name: Some(display_name),
                            sender_kem_public: Some(kem_pub),
                        },
                    );
                }
            }
            TransportEvent::PeerDisconnected(peer_id) => {
                self.connected_peers.remove(&peer_id);
                self.shared.connected_peers.lock().unwrap().remove(&peer_id);
                self.shared.audio_mixer.lock().unwrap().remove_peer(&peer_id);
                self.media_plane.peer_disconnected(peer_id);
                let affected_calls = self
                    .shared
                    .calls
                    .lock()
                    .unwrap()
                    .remove_peer_everywhere(&peer_id);
                for cid in affected_calls {
                    self.emit(ToApp::CallParticipantsUpdated {
                        conversation_id: cid,
                    });
                }
                self.emit(ToApp::PeerDisconnected(peer_id));
            }
            TransportEvent::RequestReceived {
                peer_id,
                request_id,
                request,
            } => {
                self.handle_sync_request(peer_id, request_id, request);
            }
            TransportEvent::ResponseReceived { peer_id, response } => {
                self.handle_sync_response(peer_id, response);
            }
            TransportEvent::Error(msg) => {
                self.emit(ToApp::Error(msg));
            }
        }
    }
}

/// Start a [`NetworkBackend`], the independent Audio & Video media plane loops, and the
/// transport-agnostic protocol & sync engine loop.
pub(crate) fn start_node_engine(
    keypair: SigningKeypair,
    backend: Box<dyn NetworkBackend>,
    shared: SharedNodeState,
) -> Result<(EngineCommandSender, MediaPlaneHandle), ChatAppError> {
    let local_peer_id = keypair.public().to_peer_id();
    let (audio_lifecycle_tx, audio_lifecycle_rx) = mpsc::unbounded();
    let (video_lifecycle_tx, video_lifecycle_rx) = mpsc::unbounded();
    let (screen_lifecycle_tx, screen_lifecycle_rx) = mpsc::unbounded();

    let started = backend.start(
        NetworkConfig {
            local_keypair: keypair,
        },
        MediaStreamSinks {
            audio_tx: audio_lifecycle_tx,
            video_tx: video_lifecycle_tx,
            screen_tx: screen_lifecycle_tx,
        },
    )?;

    let (cmd_tx, cmd_rx) = mpsc::unbounded::<ToChat>();
    let engine_sender = EngineCommandSender { tx: cmd_tx.clone() };

    let media_plane = spawn_media_plane(
        MediaPlaneDeps {
            local_peer_id,
            store: shared.store.clone(),
            media_keys: shared.media_keys.clone(),
            connected_peers: shared.connected_peers.clone(),
            calls: shared.calls.clone(),
            audio_mixer: shared.audio_mixer.clone(),
            app_tx: shared.app_tx.clone(),
            engine_tx: cmd_tx,
        },
        started.handle.clone(),
        audio_lifecycle_rx,
        video_lifecycle_rx,
        screen_lifecycle_rx,
    );

    let state = EngineState {
        transport: started.handle,
        shared,
        media_plane: media_plane.clone(),
        connected_peers: HashSet::new(),
        pending_pairings: HashMap::new(),
        peer_kem_cache: HashMap::new(),
    };

    spawn_engine_task(run_engine_loop(state, started.events, cmd_rx));

    Ok((engine_sender, media_plane))
}

async fn run_engine_loop(
    mut state: EngineState,
    mut transport_events: UnboundedReceiver<TransportEvent>,
    mut cmd_rx: UnboundedReceiver<ToChat>,
) {
    loop {
        select! {
            cmd = cmd_rx.next() => {
                let Some(cmd) = cmd else {
                    state.transport.send(TransportCommand::Shutdown);
                    state.media_plane.shutdown();
                    break;
                };
                if state.handle_command(cmd) {
                    state.transport.send(TransportCommand::Shutdown);
                    state.media_plane.shutdown();
                    break;
                }
            }
            ev = transport_events.next() => {
                let Some(ev) = ev else {
                    state.media_plane.shutdown();
                    break;
                };
                state.handle_transport_event(ev);
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn_engine_task<F: Future<Output = ()> + 'static>(future: F) {
    wasm_bindgen_futures::spawn_local(future);
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_engine_task<F: Future<Output = ()> + Send + 'static>(future: F) {
    tokio::task::spawn(future);
}
