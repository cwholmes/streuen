#![allow(unreachable_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use futures_channel::mpsc::UnboundedSender;
use libp2p::{
    Multiaddr, PeerId as Libp2pPeerId, autonat, connection_limits,
    core::{Endpoint, transport::PortUse},
    dcutr, gossipsub, identify,
    identity::Keypair,
    kad, relay, rendezvous, request_response,
    swarm::{
        ConnectionDenied, ConnectionId, FromSwarm, NetworkBehaviour, THandler, THandlerInEvent,
        THandlerOutEvent, ToSwarm, behaviour::toggle::Toggle, dummy,
    },
};
#[cfg(not(target_arch = "wasm32"))]
use libp2p::{mdns, upnp};

use crate::network::libp2p::media_stream::{MediaStreamBehaviour, MediaStreamOpener};
use crate::network::{MediaStreamLifecycle, TransportCommand};
use crate::protocol::{SyncRequest, SyncResponse};

/// Maximum concurrent pending inbound connections allowed from a single remote source address.
pub const MAX_PENDING_INCOMING_PER_SOURCE: u32 = 4;
/// Maximum concurrent pending outbound dial attempts across the swarm.
pub const MAX_PENDING_OUTGOING_CONNECTIONS: u32 = 16;
/// Maximum concurrent established inbound connections across the swarm.
pub const MAX_ESTABLISHED_INCOMING_CONNECTIONS: u32 = 32;
/// Maximum concurrent established outbound connections across the swarm.
pub const MAX_ESTABLISHED_OUTGOING_CONNECTIONS: u32 = 32;
/// Maximum total concurrent established connections (inbound + outbound).
pub const MAX_ESTABLISHED_CONNECTIONS_TOTAL: u32 = 48;
/// Maximum concurrent established connections to any single peer.
///
/// Set to `2` so brief transport upgrades (e.g. DCUtR hole-punching from a relayed link to a
/// direct link) can overlap cleanly without allowing unbounded duplicate connections per peer.
pub const MAX_ESTABLISHED_CONNECTIONS_PER_PEER: u32 = 2;

/// Default connection limits enforced by [`ChatBehaviour`].
pub fn default_connection_limits() -> connection_limits::ConnectionLimits {
    connection_limits::ConnectionLimits::default()
        .with_max_pending_incoming_per_source(Some(MAX_PENDING_INCOMING_PER_SOURCE))
        .with_max_pending_outgoing(Some(MAX_PENDING_OUTGOING_CONNECTIONS))
        .with_max_established_incoming(Some(MAX_ESTABLISHED_INCOMING_CONNECTIONS))
        .with_max_established_outgoing(Some(MAX_ESTABLISHED_OUTGOING_CONNECTIONS))
        .with_max_established(Some(MAX_ESTABLISHED_CONNECTIONS_TOTAL))
        .with_max_established_per_peer(Some(MAX_ESTABLISHED_CONNECTIONS_PER_PEER))
}

#[derive(NetworkBehaviour)]
pub struct ChatBehaviour {
    pub connection_limits: connection_limits::Behaviour,
    pub request_response: request_response::cbor::Behaviour<SyncRequest, SyncResponse>,
    pub media_stream: MediaStreamBehaviour,
    relay_client: Toggle<relay::client::Behaviour>,
    pub kad: Toggle<kad::Behaviour<kad::store::MemoryStore>>,
    pub rendezvous: rendezvous::client::Behaviour,
    pub gossipsub: gossipsub::Behaviour,
    identify: identify::Behaviour,
    dcutr: dcutr::Behaviour,
    autonat: autonat::Behaviour,
    #[cfg(not(target_arch = "wasm32"))]
    upnp: upnp::tokio::Behaviour,
    #[cfg(not(target_arch = "wasm32"))]
    mdns: Toggle<mdns::tokio::Behaviour>,
    pub commands: TransportCommandBridge,
}

impl ChatBehaviour {
    pub fn new(
        keypair: &Keypair,
        relay_client: Option<relay::client::Behaviour>,
        media_opener: MediaStreamOpener,
        audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
        video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let local_peer_id = keypair.public().to_peer_id();

        let protocols = [(super::SYNC_PROTOCOL, request_response::ProtocolSupport::Full)];

        let request_response = request_response::cbor::Behaviour::<SyncRequest, SyncResponse>::new(
            protocols,
            request_response::Config::default().with_max_concurrent_streams(256),
        );

        let kad = kad::Behaviour::new(local_peer_id, kad::store::MemoryStore::new(local_peer_id));

        let rendezvous = rendezvous::client::Behaviour::new(keypair.clone());

        let mut gossipsub = gossipsub::Behaviour::new(
            gossipsub::MessageAuthenticity::Signed(keypair.clone()),
            gossipsub::Config::default(),
        )?;

        let streuen_topic = gossipsub::IdentTopic::new("streuen-topic-123");
        let _ = gossipsub.subscribe(&streuen_topic)?;

        let identify = identify::Behaviour::new(identify::Config::new(
            "streuen/chat/0.1.0".to_string(),
            keypair.public(),
        ));

        let dcutr = dcutr::Behaviour::new(local_peer_id);

        let autonat = autonat::Behaviour::new(local_peer_id, autonat::Config::default());

        #[cfg(not(target_arch = "wasm32"))]
        let upnp = upnp::tokio::Behaviour::default();
        #[cfg(not(target_arch = "wasm32"))]
        let mdns = match mdns::tokio::Behaviour::new(Default::default(), local_peer_id) {
            Ok(behaviour) => Some(behaviour).into(),
            Err(err) => {
                tracing::warn!("mDNS disabled (interface discovery unavailable): {err}");
                None.into()
            }
        };

        Ok(Self {
            connection_limits: connection_limits::Behaviour::new(default_connection_limits()),
            request_response,
            media_stream: MediaStreamBehaviour::new(
                media_opener,
                audio_lifecycle_tx,
                video_lifecycle_tx,
            ),
            relay_client: relay_client.into(),
            kad: Some(kad).into(),
            rendezvous,
            gossipsub,
            identify,
            dcutr,
            autonat,
            #[cfg(not(target_arch = "wasm32"))]
            upnp,
            #[cfg(not(target_arch = "wasm32"))]
            mdns,
            commands: TransportCommandBridge::new(),
        })
    }
}

/// Custom `NetworkBehaviour` waking the libp2p swarm whenever a [`TransportCommand`] is enqueued.
#[derive(Clone, Default)]
pub struct TransportCommandBridge {
    queue: Arc<Mutex<VecDeque<TransportCommand>>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl TransportCommandBridge {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn send(&self, cmd: TransportCommand) {
        self.queue.lock().unwrap().push_back(cmd);
        let waker = self.waker.lock().unwrap().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl NetworkBehaviour for TransportCommandBridge {
    type ConnectionHandler = dummy::ConnectionHandler;
    type ToSwarm = TransportCommand;

    fn handle_established_inbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: Libp2pPeerId,
        _local_addr: &Multiaddr,
        _remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(dummy::ConnectionHandler)
    }

    fn handle_established_outbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: Libp2pPeerId,
        _addr: &Multiaddr,
        _role_override: Endpoint,
        _port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(dummy::ConnectionHandler)
    }

    fn on_swarm_event(&mut self, _event: FromSwarm) {}

    fn on_connection_handler_event(
        &mut self,
        _peer_id: Libp2pPeerId,
        _connection_id: ConnectionId,
        _event: THandlerOutEvent<Self>,
    ) {
    }

    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        let mut queue = self.queue.lock().unwrap();
        if let Some(cmd) = queue.pop_front() {
            return Poll::Ready(ToSwarm::GenerateEvent(cmd));
        }
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        Poll::Pending
    }
}
