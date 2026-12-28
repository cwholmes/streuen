//! Default (and currently only) Streuen networking backend powered by `rust-libp2p`.
//!
//! Translates purely between Streuen's transport-agnostic [`TransportCommand`] / [`TransportEvent`]
//! / [`MediaStreamLifecycle`] interface and a `libp2p::Swarm<ChatBehaviour>`, encapsulating
//! TCP/QUIC/WebRTC/WebSocket transports, Noise/TLS/Yamux, Kademlia DHT, mDNS, UPnP, AutoNAT,
//! Circuit Relay v2, DCUtR hole-punching, connection limits, and deduplicated dialing.

pub(crate) mod behaviour;
pub(crate) mod media_stream;
mod waker_queue;

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures_channel::mpsc::{self, UnboundedSender};
#[cfg(not(target_arch = "wasm32"))]
use libp2p::mdns;
use libp2p::{
    Multiaddr, PeerId as Libp2pPeerId, StreamProtocol, Swarm, SwarmBuilder, kad, multiaddr, noise,
    rendezvous, request_response,
    swarm::{
        DialError, SwarmEvent,
        dial_opts::{DialOpts, PeerCondition},
    },
    yamux,
};
use streuen_storage::{PeerId, SigningKeypair};

use crate::call::MediaLane;
use crate::network::libp2p::behaviour::{ChatBehaviour, ChatBehaviourEvent, TransportCommandBridge};
use crate::network::libp2p::media_stream::MediaStreamOpener;
use crate::network::{
    MediaStreamLifecycle, MediaStreamSinks, NetworkAddr, NetworkBackend, NetworkConfig,
    NetworkError, NetworkHandle, RequestId, StartedNetwork, TransportCommand, TransportEvent,
};
use crate::protocol::SyncResponse;

pub const SYNC_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/sync/0.1.0");

/// Idle timeout after which connections with no active substreams (e.g. transient DHT peers)
/// are automatically closed to keep connection counts bounded.
pub const IDLE_CONNECTION_TIMEOUT: Duration = Duration::from_secs(30);

/// Default public libp2p bootstrap peers used on native platforms.
#[cfg(not(target_arch = "wasm32"))]
const DEFAULT_BOOTSTRAP_PEERS: [&str; 4] = [
    "QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN",
    "QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa",
    "QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb",
    "QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt",
];

/// Default [`NetworkBackend`] implementation powered by `rust-libp2p`.
#[derive(Clone, Debug, Default)]
pub struct Libp2pBackend;

impl Libp2pBackend {
    pub fn new() -> Self {
        Self
    }
}

impl NetworkBackend for Libp2pBackend {
    fn name(&self) -> &'static str {
        "libp2p"
    }

    fn default_listen_addrs(&self) -> Vec<NetworkAddr> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            [
                "/ip4/0.0.0.0/udp/0/quic-v1",
                "/ip4/0.0.0.0/tcp/0",
            ]
            .into_iter()
            .filter_map(|s| s.parse().ok())
            .collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            Vec::new()
        }
    }

    fn default_bootstrap_addrs(&self) -> Vec<NetworkAddr> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            DEFAULT_BOOTSTRAP_PEERS
                .iter()
                .filter_map(|peer| format!("/dnsaddr/bootstrap.libp2p.io/p2p/{peer}").parse().ok())
                .collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            Vec::new()
        }
    }

    fn start(
        self: Box<Self>,
        config: NetworkConfig,
        media_sinks: MediaStreamSinks,
    ) -> Result<StartedNetwork, NetworkError> {
        let keypair = to_libp2p_keypair(&config.local_keypair)?;
        let media_opener = MediaStreamOpener::new();

        let swarm = build_swarm(
            keypair,
            media_opener.clone(),
            media_sinks.audio_tx,
            media_sinks.video_tx,
            media_sinks.screen_tx,
        )?;
        let commands = swarm.behaviour().commands.clone();
        let (event_tx, event_rx) = mpsc::unbounded();

        spawn_swarm_loop(run_swarm_loop(swarm, event_tx));

        let handle: Arc<dyn NetworkHandle> = Arc::new(Libp2pHandle {
            commands,
            media_opener,
        });

        Ok(StartedNetwork {
            handle,
            events: event_rx,
        })
    }
}

struct Libp2pHandle {
    commands: TransportCommandBridge,
    media_opener: MediaStreamOpener,
}

impl NetworkHandle for Libp2pHandle {
    fn send(&self, command: TransportCommand) {
        self.commands.send(command);
    }

    fn open_media_stream(&self, peer_id: PeerId, lane: MediaLane) {
        if let Ok(lp_peer) = to_libp2p_peer_id(peer_id) {
            self.media_opener.request_outbound(lp_peer, lane);
        }
    }
}

pub(crate) fn to_libp2p_peer_id(peer_id: PeerId) -> Result<Libp2pPeerId, NetworkError> {
    Libp2pPeerId::from_bytes(peer_id.as_bytes())
        .map_err(|e| NetworkError::InvalidIdentity(format!("invalid peer id: {e}")))
}

pub(crate) fn from_libp2p_peer_id(peer_id: Libp2pPeerId) -> Result<PeerId, NetworkError> {
    PeerId::from_bytes(&peer_id.to_bytes())
        .map_err(|e| NetworkError::InvalidIdentity(format!("invalid libp2p peer id: {e}")))
}

pub(crate) fn to_libp2p_keypair(
    keypair: &SigningKeypair,
) -> Result<libp2p::identity::Keypair, NetworkError> {
    let mut secret = keypair.secret_bytes();
    libp2p::identity::Keypair::ed25519_from_bytes(&mut secret)
        .map_err(|e| NetworkError::InvalidIdentity(format!("invalid ed25519 keypair: {e}")))
}

fn to_libp2p_multiaddr(addr: &NetworkAddr) -> Result<Multiaddr, NetworkError> {
    addr.as_str()
        .parse::<Multiaddr>()
        .map_err(|e| NetworkError::InvalidAddress(format!("{addr}: {e}")))
}

fn from_libp2p_multiaddr(addr: &Multiaddr) -> NetworkAddr {
    NetworkAddr::new(addr.to_string()).expect("libp2p Multiaddr string is always a valid NetworkAddr")
}

/// Strip only a trailing `/p2p/<peer_id>` component while preserving intermediate relay `/p2p/<relay>/p2p-circuit` segments.
fn strip_p2p(addr: &Multiaddr) -> Multiaddr {
    let mut out = addr.clone();
    if matches!(out.iter().last(), Some(multiaddr::Protocol::P2p(_))) {
        let _ = out.pop();
    }
    out
}

/// Extract the target `Libp2pPeerId` from the trailing `/p2p/<peer_id>` component of a multiaddr, if present.
fn trailing_peer_id(addr: &Multiaddr) -> Option<Libp2pPeerId> {
    match addr.iter().last() {
        Some(multiaddr::Protocol::P2p(peer_id)) => Some(peer_id),
        _ => None,
    }
}

/// Dial `peer_id` (optionally seeding `addrs`) only if we are neither connected to nor already
/// dialing `peer_id`. Benign `DialError::DialPeerConditionFalse` results are treated as `Ok(())`.
fn dial_peer_dedup(
    swarm: &mut Swarm<ChatBehaviour>,
    peer_id: Libp2pPeerId,
    addrs: Vec<Multiaddr>,
) -> Result<(), DialError> {
    let mut clean_addrs = Vec::with_capacity(addrs.len());
    for addr in addrs {
        let clean = strip_p2p(&addr);
        if clean.is_empty() {
            continue;
        }
        swarm.add_peer_address(peer_id, clean.clone());
        if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
            k.add_address(&peer_id, clean.clone());
        }
        if !clean_addrs.contains(&clean) {
            clean_addrs.push(clean);
        }
    }

    let opts = if clean_addrs.is_empty() {
        DialOpts::peer_id(peer_id)
            .condition(PeerCondition::DisconnectedAndNotDialing)
            .build()
    } else {
        DialOpts::peer_id(peer_id)
            .addresses(clean_addrs)
            .condition(PeerCondition::DisconnectedAndNotDialing)
            .build()
    };

    match swarm.dial(opts) {
        Ok(()) => Ok(()),
        Err(DialError::DialPeerConditionFalse(_)) => Ok(()),
        Err(err) => Err(err),
    }
}

fn emit(event_tx: &UnboundedSender<TransportEvent>, event: TransportEvent) {
    let _ = event_tx.unbounded_send(event);
}

async fn run_swarm_loop(
    mut swarm: Swarm<ChatBehaviour>,
    event_tx: UnboundedSender<TransportEvent>,
) {
    use libp2p::futures::StreamExt;

    let mut kad_bootstrapped = false;
    let mut next_request_id = 1u64;
    let mut pending_channels: HashMap<RequestId, request_response::ResponseChannel<SyncResponse>> =
        HashMap::new();

    loop {
        let Some(event) = swarm.next().await else {
            break;
        };

        match event {
            SwarmEvent::NewListenAddr { address, .. } => {
                emit(&event_tx, TransportEvent::ListeningOn(from_libp2p_multiaddr(&address)));
            }
            SwarmEvent::ConnectionEstablished {
                peer_id,
                num_established,
                ..
            } => {
                tracing::debug!(
                    "Connected to peer: {peer_id} (established connections: {num_established})"
                );
                if num_established.get() > 1 {
                    // Additional concurrent connection to an already-connected peer (e.g. DCUtR
                    // upgrade overlap): skip duplicate PeerConnected events & identity handshakes.
                    continue;
                }
                if let Ok(app_peer) = from_libp2p_peer_id(peer_id) {
                    emit(&event_tx, TransportEvent::PeerConnected(app_peer));
                }
            }
            SwarmEvent::ConnectionClosed {
                peer_id,
                num_established,
                ..
            } => {
                if num_established == 0
                    && let Ok(app_peer) = from_libp2p_peer_id(peer_id)
                {
                    emit(&event_tx, TransportEvent::PeerDisconnected(app_peer));
                }
            }
            SwarmEvent::Behaviour(behavior_event) => match behavior_event {
                ChatBehaviourEvent::Commands(cmd) => match cmd {
                    TransportCommand::ListenOn(addr) => match to_libp2p_multiaddr(&addr) {
                        Ok(ma) => {
                            if let Err(err) = swarm.listen_on(ma) {
                                tracing::error!("Error listening to address [{addr}]: {err:?}");
                                emit(
                                    &event_tx,
                                    TransportEvent::Error(format!(
                                        "Failed to listen on {addr}: {err}"
                                    )),
                                );
                            }
                        }
                        Err(err) => {
                            emit(&event_tx, TransportEvent::Error(err.to_string()));
                        }
                    },
                    TransportCommand::AddBootstrapPeers(addrs) => {
                        let mut added_any = false;
                        for addr in addrs {
                            match to_libp2p_multiaddr(&addr) {
                                Ok(ma) => {
                                    if let Some(peer_id) = trailing_peer_id(&ma) {
                                        let dial_addr = strip_p2p(&ma);
                                        if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
                                            let _ = k.add_address(&peer_id, dial_addr);
                                            added_any = true;
                                        }
                                    } else {
                                        tracing::error!("Invalid bootstrap address: {addr}");
                                    }
                                }
                                Err(err) => {
                                    tracing::error!("Invalid bootstrap address [{addr}]: {err}");
                                }
                            }
                        }
                        if added_any
                            && !kad_bootstrapped
                            && let Some(k) = swarm.behaviour_mut().kad.as_mut()
                            && k.bootstrap().is_ok()
                        {
                            kad_bootstrapped = true;
                        }
                    }
                    TransportCommand::ConnectPeer(peer_id) => match to_libp2p_peer_id(peer_id) {
                        Ok(lp_peer) => {
                            if let Err(err) = dial_peer_dedup(&mut swarm, lp_peer, Vec::new()) {
                                tracing::error!("Error connecting to peer {peer_id}: {err:?}");
                                emit(
                                    &event_tx,
                                    TransportEvent::Error(format!(
                                        "Failed to connect to {peer_id}: {err}"
                                    )),
                                );
                            }
                        }
                        Err(err) => emit(&event_tx, TransportEvent::Error(err.to_string())),
                    },
                    TransportCommand::DialAddr(addr) => match to_libp2p_multiaddr(&addr) {
                        Ok(ma) => {
                            let dial_res = if let Some(peer_id) = trailing_peer_id(&ma) {
                                dial_peer_dedup(&mut swarm, peer_id, vec![ma])
                            } else {
                                swarm.dial(ma)
                            };
                            if let Err(err) = dial_res {
                                tracing::error!("Error dialing [{addr}]: {err:?}");
                                emit(
                                    &event_tx,
                                    TransportEvent::Error(format!("Dial failed ({addr}): {err}")),
                                );
                            }
                        }
                        Err(err) => emit(&event_tx, TransportEvent::Error(err.to_string())),
                    },
                    TransportCommand::DialPeerAddrs { peer_id, addrs } => {
                        match to_libp2p_peer_id(peer_id) {
                            Ok(lp_peer) => {
                                let multiaddrs: Vec<Multiaddr> = addrs
                                    .iter()
                                    .filter_map(|a| to_libp2p_multiaddr(a).ok())
                                    .collect();
                                if let Err(err) = dial_peer_dedup(&mut swarm, lp_peer, multiaddrs) {
                                    tracing::error!("Error dialing peer {peer_id}: {err:?}");
                                    emit(
                                        &event_tx,
                                        TransportEvent::Error(format!(
                                            "Failed to dial peer {peer_id}: {err}"
                                        )),
                                    );
                                }
                            }
                            Err(err) => emit(&event_tx, TransportEvent::Error(err.to_string())),
                        }
                    }
                    TransportCommand::SendRequest { peer_id, request } => {
                        if let Ok(lp_peer) = to_libp2p_peer_id(peer_id) {
                            swarm
                                .behaviour_mut()
                                .request_response
                                .send_request(&lp_peer, request);
                        }
                    }
                    TransportCommand::SendResponse {
                        request_id,
                        response,
                    } => {
                        if let Some(channel) = pending_channels.remove(&request_id) {
                            let _ = swarm
                                .behaviour_mut()
                                .request_response
                                .send_response(channel, response);
                        }
                    }
                    TransportCommand::OpenMediaStream { .. } => {
                        // Handled directly via `Libp2pHandle::open_media_stream` -> `MediaStreamOpener`.
                    }
                    TransportCommand::PublishPrivateDiscovery {
                        rendezvous_peer,
                        namespace,
                        provider_key,
                    } => {
                        let kad_key = kad::RecordKey::new(&provider_key);
                        if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
                            let _ = k.start_providing(kad_key.clone());
                            let _ = k.get_providers(kad_key);
                        }
                        if let Some(rdv_peer) = rendezvous_peer
                            && let Ok(lp_rdv) = to_libp2p_peer_id(rdv_peer)
                            && let Ok(ns) = rendezvous::Namespace::new(namespace)
                        {
                            let _ =
                                swarm
                                    .behaviour_mut()
                                    .rendezvous
                                    .register(ns.clone(), lp_rdv, None);
                            swarm.behaviour_mut().rendezvous.discover(
                                Some(ns),
                                None,
                                None,
                                lp_rdv,
                            );
                        }
                    }
                    TransportCommand::Shutdown => {
                        tracing::info!("Shutting down libp2p swarm loop");
                        break;
                    }
                },
                ChatBehaviourEvent::RequestResponse(request_response::Event::Message {
                    peer,
                    message,
                    ..
                }) => {
                    let Ok(app_peer) = from_libp2p_peer_id(peer) else {
                        continue;
                    };
                    match message {
                        request_response::Message::Request {
                            request, channel, ..
                        } => {
                            let request_id = RequestId(next_request_id);
                            next_request_id = next_request_id.wrapping_add(1);
                            pending_channels.insert(request_id, channel);
                            emit(
                                &event_tx,
                                TransportEvent::RequestReceived {
                                    peer_id: app_peer,
                                    request_id,
                                    request,
                                },
                            );
                        }
                        request_response::Message::Response { response, .. } => {
                            emit(
                                &event_tx,
                                TransportEvent::ResponseReceived {
                                    peer_id: app_peer,
                                    response,
                                },
                            );
                        }
                    }
                }
                ChatBehaviourEvent::Rendezvous(rendezvous::client::Event::Discovered {
                    registrations,
                    ..
                }) => {
                    for reg in registrations {
                        let peer_id = reg.record.peer_id();
                        let addrs: Vec<Multiaddr> = reg.record.addresses().to_vec();
                        let _ = dial_peer_dedup(&mut swarm, peer_id, addrs);
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                ChatBehaviourEvent::Mdns(mdns::Event::Discovered(peers)) => {
                    let mut by_peer: HashMap<Libp2pPeerId, Vec<Multiaddr>> = HashMap::new();
                    for (peer_id, addr) in peers {
                        by_peer.entry(peer_id).or_default().push(addr);
                    }
                    for (peer_id, addrs) in by_peer {
                        tracing::info!("Peer discovered from mDNS: {peer_id}");
                        let _ = dial_peer_dedup(&mut swarm, peer_id, addrs);
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                ChatBehaviourEvent::Mdns(mdns::Event::Expired(peers)) => {
                    for (peer_id, _addr) in peers {
                        tracing::debug!("mDNS peer expired: {peer_id}");
                    }
                }
                other => tracing::debug!("Behaviour event: {other:?}"),
            },
            other => tracing::debug!("Swarm Event: {other:?}"),
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn build_swarm(
    keypair: libp2p::identity::Keypair,
    media_opener: MediaStreamOpener,
    audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    screen_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
) -> Result<Swarm<ChatBehaviour>, NetworkError> {
    use libp2p::Transport;
    use libp2p::webrtc_websys;
    use libp2p::websocket_websys;

    let builder = SwarmBuilder::with_existing_identity(keypair)
        .with_wasm_bindgen()
        .with_other_transport(|key| webrtc_websys::Transport::new(webrtc_websys::Config::new(key)))
        .expect("webrtc transport setup is infallible")
        .with_other_transport(|key| {
            let noise_cfg = noise::Config::new(key).expect("noise config");
            websocket_websys::Transport::default()
                .upgrade(libp2p::core::upgrade::Version::V1)
                .authenticate(noise_cfg)
                .multiplex(yamux::Config::default())
                .boxed()
        })
        .expect("websocket transport setup is infallible")
        .with_relay_client(noise::Config::new, yamux::Config::default)
        .map_err(|e| NetworkError::InitializationFailed(e.to_string()))?
        .with_behaviour(move |keypair, relay| {
            ChatBehaviour::new(
                keypair,
                Some(relay),
                media_opener,
                audio_lifecycle_tx,
                video_lifecycle_tx,
                screen_lifecycle_tx,
            )
        })
        .map_err(|e| NetworkError::InitializationFailed(e.to_string()))?
        .with_swarm_config(|cfg| cfg.with_idle_connection_timeout(IDLE_CONNECTION_TIMEOUT));

    Ok(builder.build())
}

#[cfg(target_arch = "wasm32")]
fn spawn_swarm_loop<F: Future<Output = ()> + 'static>(future: F) {
    wasm_bindgen_futures::spawn_local(future);
}

#[cfg(not(target_arch = "wasm32"))]
fn build_swarm(
    keypair: libp2p::identity::Keypair,
    media_opener: MediaStreamOpener,
    audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    screen_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
) -> Result<Swarm<ChatBehaviour>, NetworkError> {
    let builder = SwarmBuilder::with_existing_identity(keypair)
        .with_tokio()
        .with_tcp(
            libp2p::tcp::Config::new(),
            noise::Config::new,
            yamux::Config::default,
        )
        .map_err(|e| NetworkError::InitializationFailed(e.to_string()))?
        .with_quic()
        .with_dns()
        .map_err(|e| NetworkError::InitializationFailed(e.to_string()))?
        .with_relay_client(noise::Config::new, yamux::Config::default)
        .map_err(|e| NetworkError::InitializationFailed(e.to_string()))?
        .with_behaviour(move |keypair, relay| {
            ChatBehaviour::new(
                keypair,
                Some(relay),
                media_opener,
                audio_lifecycle_tx,
                video_lifecycle_tx,
                screen_lifecycle_tx,
            )
        })
        .map_err(|e| NetworkError::InitializationFailed(e.to_string()))?
        .with_swarm_config(|cfg| cfg.with_idle_connection_timeout(IDLE_CONNECTION_TIMEOUT));

    Ok(builder.build())
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_swarm_loop<F: Future<Output = ()> + Send + 'static>(future: F) {
    tokio::task::spawn(future);
}

#[cfg(test)]
mod tests {
    use super::behaviour::{
        MAX_ESTABLISHED_CONNECTIONS_PER_PEER, MAX_ESTABLISHED_CONNECTIONS_TOTAL,
        MAX_ESTABLISHED_INCOMING_CONNECTIONS, MAX_ESTABLISHED_OUTGOING_CONNECTIONS,
        MAX_PENDING_INCOMING_PER_SOURCE, MAX_PENDING_OUTGOING_CONNECTIONS,
        default_connection_limits,
    };
    use super::*;

    #[test]
    fn strip_p2p_preserves_circuit_relay_hops() {
        let relay = Libp2pPeerId::random();
        let target = Libp2pPeerId::random();

        let direct: Multiaddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{target}")
            .parse()
            .unwrap();
        assert_eq!(strip_p2p(&direct).to_string(), "/ip4/127.0.0.1/tcp/4001");

        let relayed: Multiaddr =
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{target}")
                .parse()
                .unwrap();
        assert_eq!(
            strip_p2p(&relayed).to_string(),
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit")
        );

        let plain: Multiaddr = "/ip4/127.0.0.1/udp/5000/quic-v1".parse().unwrap();
        assert_eq!(strip_p2p(&plain), plain);
    }

    #[test]
    fn connection_limits_defaults_are_bounded() {
        let _limits = default_connection_limits();
        const {
            assert!(MAX_PENDING_INCOMING_PER_SOURCE > 0);
            assert!(MAX_PENDING_OUTGOING_CONNECTIONS > 0);
            assert!(MAX_ESTABLISHED_INCOMING_CONNECTIONS <= MAX_ESTABLISHED_CONNECTIONS_TOTAL);
            assert!(MAX_ESTABLISHED_OUTGOING_CONNECTIONS <= MAX_ESTABLISHED_CONNECTIONS_TOTAL);
            assert!(MAX_ESTABLISHED_CONNECTIONS_PER_PEER <= MAX_ESTABLISHED_CONNECTIONS_TOTAL);
        }
    }

    #[test]
    fn storage_identity_is_byte_compatible_with_libp2p() {
        use std::str::FromStr;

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

        let sp = storage_kp.public().to_peer_id();
        let lp = lp_kp.public().to_peer_id();
        assert_eq!(
            serde_json::to_string(&sp).unwrap(),
            serde_json::to_string(&lp).unwrap()
        );
        assert_eq!(PeerId::from_str(&lp.to_base58()).unwrap(), sp);
    }
}
