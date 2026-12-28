use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::task::{Context, Poll};

use futures::future;
use futures_channel::mpsc::UnboundedSender;
use libp2p::core::{Endpoint, InboundUpgrade, OutboundUpgrade, UpgradeInfo, transport::PortUse};
use libp2p::swarm::{
    ConnectionDenied, ConnectionHandler, ConnectionHandlerEvent, ConnectionId, FromSwarm,
    NetworkBehaviour, NotifyHandler, SubstreamProtocol, THandler, THandlerInEvent,
    THandlerOutEvent, ToSwarm, handler::ConnectionEvent,
};
use libp2p::{Multiaddr, PeerId as Libp2pPeerId, Stream, StreamProtocol};

use super::from_libp2p_peer_id;
use super::waker_queue::WakerQueue;
use crate::call::MediaLane;
use crate::network::MediaStreamLifecycle;

/// Persistent binary media stream protocol for low-latency voice and screen-share audio.
pub const MEDIA_AUDIO_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/media-audio/0.1.0");

/// Persistent binary media stream protocol for camera video frames (isolated from voice to prevent HOL blocking).
pub const MEDIA_VIDEO_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/media-video/0.1.0");

/// Persistent binary media stream protocol for screen-share video frames (isolated from camera & voice).
pub const MEDIA_SCREEN_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/media-screen/0.1.0");

fn protocol_for_lane(lane: MediaLane) -> StreamProtocol {
    match lane {
        MediaLane::Audio => MEDIA_AUDIO_PROTOCOL,
        MediaLane::Video => MEDIA_VIDEO_PROTOCOL,
        MediaLane::Screen => MEDIA_SCREEN_PROTOCOL,
    }
}

/// Inbound upgrade advertising audio, camera video, and screen-share persistent media protocols.
#[derive(Clone, Debug, Default)]
pub struct MediaInboundUpgrade;

impl UpgradeInfo for MediaInboundUpgrade {
    type Info = StreamProtocol;
    type InfoIter = [StreamProtocol; 3];

    fn protocol_info(&self) -> Self::InfoIter {
        [
            MEDIA_AUDIO_PROTOCOL,
            MEDIA_VIDEO_PROTOCOL,
            MEDIA_SCREEN_PROTOCOL,
        ]
    }
}

impl InboundUpgrade<Stream> for MediaInboundUpgrade {
    type Output = (MediaLane, Stream);
    type Error = Infallible;
    type Future = future::Ready<Result<Self::Output, Self::Error>>;

    fn upgrade_inbound(self, socket: Stream, info: Self::Info) -> Self::Future {
        let lane = if info == MEDIA_SCREEN_PROTOCOL {
            MediaLane::Screen
        } else if info == MEDIA_VIDEO_PROTOCOL {
            MediaLane::Video
        } else {
            MediaLane::Audio
        };
        future::ready(Ok((lane, socket)))
    }
}

/// Outbound upgrade opening one persistent substream for a single `MediaLane`.
#[derive(Clone, Copy, Debug)]
pub struct MediaOutboundUpgrade(pub MediaLane);

impl UpgradeInfo for MediaOutboundUpgrade {
    type Info = StreamProtocol;
    type InfoIter = std::iter::Once<StreamProtocol>;

    fn protocol_info(&self) -> Self::InfoIter {
        std::iter::once(protocol_for_lane(self.0))
    }
}

impl OutboundUpgrade<Stream> for MediaOutboundUpgrade {
    type Output = (MediaLane, Stream);
    type Error = Infallible;
    type Future = future::Ready<Result<Self::Output, Self::Error>>;

    fn upgrade_outbound(self, socket: Stream, _info: Self::Info) -> Self::Future {
        future::ready(Ok((self.0, socket)))
    }
}

/// Cloneable handle used by `Libp2pHandle::open_media_stream` to lazily request
/// outbound `/streuen/media-audio/0.1.0` or `/streuen/media-video/0.1.0` substreams.
#[derive(Clone, Default)]
pub struct MediaStreamOpener {
    queue: WakerQueue<(Libp2pPeerId, MediaLane)>,
}

impl MediaStreamOpener {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request_outbound(&self, peer_id: Libp2pPeerId, lane: MediaLane) {
        self.queue.push((peer_id, lane));
    }
}

/// Command sent from `MediaStreamBehaviour` to a peer's `MediaStreamHandler`.
#[derive(Clone, Copy, Debug)]
pub enum MediaHandlerIn {
    OpenOutbound(MediaLane),
}

/// Event sent from a peer's `MediaStreamHandler` back to `MediaStreamBehaviour`.
pub enum MediaHandlerOut {
    InboundOpened { lane: MediaLane, stream: Stream },
    OutboundOpened { lane: MediaLane, stream: Stream },
    OutboundFailed { lane: MediaLane },
}

impl std::fmt::Debug for MediaHandlerOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InboundOpened { lane, .. } => {
                f.debug_struct("InboundOpened").field("lane", lane).finish()
            }
            Self::OutboundOpened { lane, .. } => f
                .debug_struct("OutboundOpened")
                .field("lane", lane)
                .finish(),
            Self::OutboundFailed { lane } => f
                .debug_struct("OutboundFailed")
                .field("lane", lane)
                .finish(),
        }
    }
}

/// Thin per-connection handler that negotiates persistent audio, video, and screen-share substreams
/// and hands the raw `libp2p::Stream` immediately to the independent media loops.
pub struct MediaStreamHandler {
    audio_open_requested: bool,
    video_open_requested: bool,
    screen_open_requested: bool,
    audio_opening: bool,
    video_opening: bool,
    screen_opening: bool,
    outbound_events: VecDeque<MediaHandlerOut>,
}

impl MediaStreamHandler {
    fn new() -> Self {
        Self {
            audio_open_requested: false,
            video_open_requested: false,
            screen_open_requested: false,
            audio_opening: false,
            video_opening: false,
            screen_opening: false,
            outbound_events: VecDeque::new(),
        }
    }
}

impl ConnectionHandler for MediaStreamHandler {
    type FromBehaviour = MediaHandlerIn;
    type ToBehaviour = MediaHandlerOut;
    type InboundProtocol = MediaInboundUpgrade;
    type OutboundProtocol = MediaOutboundUpgrade;
    type InboundOpenInfo = ();
    type OutboundOpenInfo = MediaLane;

    fn listen_protocol(&self) -> SubstreamProtocol<Self::InboundProtocol, Self::InboundOpenInfo> {
        SubstreamProtocol::new(MediaInboundUpgrade, ())
    }

    fn on_behaviour_event(&mut self, event: Self::FromBehaviour) {
        match event {
            MediaHandlerIn::OpenOutbound(MediaLane::Audio) => {
                if !self.audio_opening {
                    self.audio_open_requested = true;
                }
            }
            MediaHandlerIn::OpenOutbound(MediaLane::Video) => {
                if !self.video_opening {
                    self.video_open_requested = true;
                }
            }
            MediaHandlerIn::OpenOutbound(MediaLane::Screen) => {
                if !self.screen_opening {
                    self.screen_open_requested = true;
                }
            }
        }
    }

    fn on_connection_event(
        &mut self,
        event: ConnectionEvent<
            Self::InboundProtocol,
            Self::OutboundProtocol,
            Self::InboundOpenInfo,
            Self::OutboundOpenInfo,
        >,
    ) {
        match event {
            ConnectionEvent::FullyNegotiatedInbound(inbound) => {
                let (lane, stream) = inbound.protocol;
                self.outbound_events
                    .push_back(MediaHandlerOut::InboundOpened { lane, stream });
            }
            ConnectionEvent::FullyNegotiatedOutbound(outbound) => {
                let (lane, stream) = outbound.protocol;
                match lane {
                    MediaLane::Audio => self.audio_opening = false,
                    MediaLane::Video => self.video_opening = false,
                    MediaLane::Screen => self.screen_opening = false,
                }
                self.outbound_events
                    .push_back(MediaHandlerOut::OutboundOpened { lane, stream });
            }
            ConnectionEvent::DialUpgradeError(err) => {
                let lane = err.info;
                match lane {
                    MediaLane::Audio => self.audio_opening = false,
                    MediaLane::Video => self.video_opening = false,
                    MediaLane::Screen => self.screen_opening = false,
                }
                self.outbound_events
                    .push_back(MediaHandlerOut::OutboundFailed { lane });
            }
            _ => {}
        }
    }

    fn poll(
        &mut self,
        _cx: &mut Context<'_>,
    ) -> Poll<
        ConnectionHandlerEvent<Self::OutboundProtocol, Self::OutboundOpenInfo, Self::ToBehaviour>,
    > {
        if let Some(ev) = self.outbound_events.pop_front() {
            return Poll::Ready(ConnectionHandlerEvent::NotifyBehaviour(ev));
        }

        // Prioritize opening audio substreams ahead of camera video and screen share.
        if self.audio_open_requested {
            self.audio_open_requested = false;
            self.audio_opening = true;
            return Poll::Ready(ConnectionHandlerEvent::OutboundSubstreamRequest {
                protocol: SubstreamProtocol::new(
                    MediaOutboundUpgrade(MediaLane::Audio),
                    MediaLane::Audio,
                ),
            });
        }
        if self.video_open_requested {
            self.video_open_requested = false;
            self.video_opening = true;
            return Poll::Ready(ConnectionHandlerEvent::OutboundSubstreamRequest {
                protocol: SubstreamProtocol::new(
                    MediaOutboundUpgrade(MediaLane::Video),
                    MediaLane::Video,
                ),
            });
        }
        if self.screen_open_requested {
            self.screen_open_requested = false;
            self.screen_opening = true;
            return Poll::Ready(ConnectionHandlerEvent::OutboundSubstreamRequest {
                protocol: SubstreamProtocol::new(
                    MediaOutboundUpgrade(MediaLane::Screen),
                    MediaLane::Screen,
                ),
            });
        }

        Poll::Pending
    }
}

/// `NetworkBehaviour` that negotiates persistent audio, video, and screen-share substreams
/// and immediately hands opened `libp2p::Stream` handles to independent media lane loops.
pub struct MediaStreamBehaviour {
    opener: MediaStreamOpener,
    audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    screen_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    connected_peers: HashMap<Libp2pPeerId, usize>,
}

impl MediaStreamBehaviour {
    pub fn new(
        opener: MediaStreamOpener,
        audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
        video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
        screen_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    ) -> Self {
        Self {
            opener,
            audio_lifecycle_tx,
            video_lifecycle_tx,
            screen_lifecycle_tx,
            connected_peers: HashMap::new(),
        }
    }

    fn lifecycle_tx(&self, lane: MediaLane) -> &UnboundedSender<MediaStreamLifecycle> {
        match lane {
            MediaLane::Audio => &self.audio_lifecycle_tx,
            MediaLane::Video => &self.video_lifecycle_tx,
            MediaLane::Screen => &self.screen_lifecycle_tx,
        }
    }
}

impl NetworkBehaviour for MediaStreamBehaviour {
    type ConnectionHandler = MediaStreamHandler;
    type ToSwarm = Infallible;

    fn handle_established_inbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: Libp2pPeerId,
        _local_addr: &Multiaddr,
        _remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(MediaStreamHandler::new())
    }

    fn handle_established_outbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: Libp2pPeerId,
        _addr: &Multiaddr,
        _role_override: Endpoint,
        _port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(MediaStreamHandler::new())
    }

    fn on_swarm_event(&mut self, event: FromSwarm) {
        match event {
            FromSwarm::ConnectionEstablished(ev) => {
                *self.connected_peers.entry(ev.peer_id).or_insert(0) += 1;
            }
            FromSwarm::ConnectionClosed(ev) => {
                if ev.remaining_established == 0 {
                    self.connected_peers.remove(&ev.peer_id);
                } else {
                    self.connected_peers
                        .insert(ev.peer_id, ev.remaining_established);
                }
            }
            _ => {}
        }
    }

    fn on_connection_handler_event(
        &mut self,
        peer_id: Libp2pPeerId,
        _connection_id: ConnectionId,
        event: THandlerOutEvent<Self>,
    ) {
        let Ok(app_peer) = from_libp2p_peer_id(peer_id) else {
            return;
        };
        match event {
            MediaHandlerOut::InboundOpened { lane, stream } => {
                let _ = self
                    .lifecycle_tx(lane)
                    .unbounded_send(MediaStreamLifecycle::InboundOpened {
                        peer_id: app_peer,
                        stream: Box::new(stream),
                    });
            }
            MediaHandlerOut::OutboundOpened { lane, stream } => {
                let _ = self
                    .lifecycle_tx(lane)
                    .unbounded_send(MediaStreamLifecycle::OutboundOpened {
                        peer_id: app_peer,
                        stream: Box::new(stream),
                    });
            }
            MediaHandlerOut::OutboundFailed { lane } => {
                let _ = self
                    .lifecycle_tx(lane)
                    .unbounded_send(MediaStreamLifecycle::OutboundFailed { peer_id: app_peer });
            }
        }
    }

    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        loop {
            match self.opener.queue.poll_pop(cx) {
                Poll::Ready((peer_id, lane)) => {
                    if self.connected_peers.get(&peer_id).copied().unwrap_or(0) > 0 {
                        return Poll::Ready(ToSwarm::NotifyHandler {
                            peer_id,
                            handler: NotifyHandler::Any,
                            event: MediaHandlerIn::OpenOutbound(lane),
                        });
                    }
                    // Peer disconnected before substream could open; immediately release
                    // the lane loop's `Opening` state so it never stalls.
                    if let Ok(app_peer) = from_libp2p_peer_id(peer_id) {
                        let _ = self
                            .lifecycle_tx(lane)
                            .unbounded_send(MediaStreamLifecycle::OutboundFailed {
                                peer_id: app_peer,
                            });
                    }
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}
