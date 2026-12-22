#![allow(unreachable_code)]

use futures_channel::mpsc::UnboundedSender;
use libp2p::{
    Multiaddr, PeerId, autonat,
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
use streuen_storage::{
    ChannelKind, ContentHash, ConversationId, MailboxEnvelope, MessageBlock, UserId,
};

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

use crate::call::{CallSignalAction, EncryptedMediaKind};
use crate::discovery::{ContactTicket, PairingTicket};
use crate::libp2p::media_stream::{
    MediaStreamBehaviour, MediaStreamLifecycle, MediaStreamOpener,
};
use crate::libp2p::protocol::{SyncRequest, SyncResponse};

#[derive(NetworkBehaviour)]
pub struct ChatBehaviour {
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
    mdns: mdns::tokio::Behaviour,
    pub inner: InnerChatBehavior,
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
        let mdns = mdns::tokio::Behaviour::new(Default::default(), local_peer_id)?;

        Ok(Self {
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
            inner: InnerChatBehavior::new(),
        })
    }
}

/// Commands dispatched from UI / `ChatApp` to the background libp2p swarm loop.
#[derive(Clone, Debug)]
pub enum ToChat {
    ListenOn(Multiaddr),
    AddBoostrapPeer(Multiaddr),
    Connect(PeerId),
    DialAddr(Multiaddr),
    ConnectContactTicket(ContactTicket),
    RedeemPairingTicket(PairingTicket),
    BroadcastBlock {
        conversation_id: ConversationId,
        block: MessageBlock,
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
    SendMediaPacket {
        conversation_id: ConversationId,
        media_kind: EncryptedMediaKind,
        payload: Vec<u8>,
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
    SendMessage(PeerId, String),
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum ChatToSwarm {
    ListenOn(Multiaddr),
    AddBoostrapPeer(Multiaddr),
    DialAddr(Multiaddr),
    ConnectContactTicket(ContactTicket),
    RedeemPairingTicket(PairingTicket),
    BroadcastBlock {
        conversation_id: ConversationId,
        block: MessageBlock,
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
    SendMediaPacket {
        conversation_id: ConversationId,
        media_kind: EncryptedMediaKind,
        payload: Vec<u8>,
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
    SendMessage(PeerId, String),
    Shutdown,
}

#[derive(Clone)]
pub struct InnerChatBehavior {
    queue: Arc<Mutex<VecDeque<ToChat>>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl InnerChatBehavior {
    pub fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            waker: Arc::new(Mutex::new(None)),
        }
    }

    pub fn send(&self, event: ToChat) {
        self.queue.lock().unwrap().push_back(event);
        let waker = self.waker.lock().unwrap().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Default for InnerChatBehavior {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkBehaviour for InnerChatBehavior {
    type ConnectionHandler = dummy::ConnectionHandler;
    type ToSwarm = ChatToSwarm;

    fn handle_established_inbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: PeerId,
        _local_addr: &Multiaddr,
        _remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(dummy::ConnectionHandler)
    }

    fn handle_established_outbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: PeerId,
        _addr: &Multiaddr,
        _role_override: Endpoint,
        _port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(dummy::ConnectionHandler)
    }

    fn on_swarm_event(&mut self, _event: FromSwarm) {}

    fn on_connection_handler_event(
        &mut self,
        _peer_id: PeerId,
        _connection_id: ConnectionId,
        _event: THandlerOutEvent<Self>,
    ) {
    }

    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        let mut queue = self.queue.lock().unwrap();
        if let Some(event) = queue.pop_front() {
            let to_swarm = match event {
                ToChat::ListenOn(addr) => ToSwarm::GenerateEvent(ChatToSwarm::ListenOn(addr)),
                ToChat::AddBoostrapPeer(addr) => {
                    ToSwarm::GenerateEvent(ChatToSwarm::AddBoostrapPeer(addr))
                }
                ToChat::Connect(peer_id) => ToSwarm::Dial {
                    opts: peer_id.into(),
                },
                ToChat::DialAddr(addr) => ToSwarm::GenerateEvent(ChatToSwarm::DialAddr(addr)),
                ToChat::ConnectContactTicket(ticket) => {
                    ToSwarm::GenerateEvent(ChatToSwarm::ConnectContactTicket(ticket))
                }
                ToChat::RedeemPairingTicket(ticket) => {
                    ToSwarm::GenerateEvent(ChatToSwarm::RedeemPairingTicket(ticket))
                }
                ToChat::BroadcastBlock {
                    conversation_id,
                    block,
                    recipient_user,
                } => ToSwarm::GenerateEvent(ChatToSwarm::BroadcastBlock {
                    conversation_id,
                    block,
                    recipient_user,
                }),
                ToChat::BroadcastAccountState => {
                    ToSwarm::GenerateEvent(ChatToSwarm::BroadcastAccountState)
                }
                ToChat::BroadcastProfile { display_name } => {
                    ToSwarm::GenerateEvent(ChatToSwarm::BroadcastProfile { display_name })
                }
                ToChat::SendChannelInvite {
                    conversation_id,
                    channel_name,
                    channel_kind,
                    invitee_user_id,
                } => ToSwarm::GenerateEvent(ChatToSwarm::SendChannelInvite {
                    conversation_id,
                    channel_name,
                    channel_kind,
                    invitee_user_id,
                }),
                ToChat::SendCallSignal {
                    conversation_id,
                    action,
                } => ToSwarm::GenerateEvent(ChatToSwarm::SendCallSignal {
                    conversation_id,
                    action,
                }),
                ToChat::SendMediaPacket {
                    conversation_id,
                    media_kind,
                    payload,
                } => ToSwarm::GenerateEvent(ChatToSwarm::SendMediaPacket {
                    conversation_id,
                    media_kind,
                    payload,
                }),
                ToChat::RequestMissingMediaKey {
                    peer,
                    conversation_id,
                    key_id,
                } => ToSwarm::GenerateEvent(ChatToSwarm::RequestMissingMediaKey {
                    peer,
                    conversation_id,
                    key_id,
                }),
                ToChat::SyncAllPeers => ToSwarm::GenerateEvent(ChatToSwarm::SyncAllPeers),
                ToChat::PublishPrivateDiscovery {
                    rendezvous_peer,
                    shared_secret,
                } => ToSwarm::GenerateEvent(ChatToSwarm::PublishPrivateDiscovery {
                    rendezvous_peer,
                    shared_secret,
                }),
                ToChat::StoreMailboxEnvelope {
                    mailbox_peer,
                    envelope,
                } => ToSwarm::GenerateEvent(ChatToSwarm::StoreMailboxEnvelope {
                    mailbox_peer,
                    envelope,
                }),
                ToChat::FetchMailboxEnvelopes { mailbox_peer } => {
                    ToSwarm::GenerateEvent(ChatToSwarm::FetchMailboxEnvelopes { mailbox_peer })
                }
                ToChat::SendMessage(peer_id, message) => {
                    ToSwarm::GenerateEvent(ChatToSwarm::SendMessage(peer_id, message))
                }
                ToChat::Shutdown => ToSwarm::GenerateEvent(ChatToSwarm::Shutdown),
            };
            return Poll::Ready(to_swarm);
        }
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        Poll::Pending
    }
}
