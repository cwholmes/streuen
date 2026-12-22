use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use futures::future;
use futures_channel::mpsc::UnboundedSender;
use libp2p::core::{Endpoint, InboundUpgrade, OutboundUpgrade, UpgradeInfo, transport::PortUse};
use libp2p::swarm::{
    ConnectionDenied, ConnectionHandler, ConnectionHandlerEvent, ConnectionId, FromSwarm,
    NetworkBehaviour, NotifyHandler, SubstreamProtocol, THandler, THandlerInEvent,
    THandlerOutEvent, ToSwarm, handler::ConnectionEvent,
};
use libp2p::{Multiaddr, PeerId, Stream, StreamProtocol};

use crate::call::MediaLane;

/// Persistent binary media stream protocol for low-latency voice.
pub const MEDIA_AUDIO_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/media-audio/0.1.0");

/// Persistent binary media stream protocol for video frames (isolated from voice to prevent HOL blocking).
pub const MEDIA_VIDEO_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/media-video/0.1.0");

/// Maximum outbound audio frames buffered per peer before dropping the oldest frame (~80 ms at 20 ms/frame).
pub const MAX_AUDIO_QUEUE_FRAMES: usize = 4;

/// Maximum outbound video frames buffered per peer before dropping the oldest frame (keeps video fresh).
pub const MAX_VIDEO_QUEUE_FRAMES: usize = 2;

impl MediaLane {
    pub fn protocol(self) -> StreamProtocol {
        match self {
            Self::Audio => MEDIA_AUDIO_PROTOCOL,
            Self::Video => MEDIA_VIDEO_PROTOCOL,
        }
    }

    pub fn max_outbound_queue(self) -> usize {
        match self {
            Self::Audio => MAX_AUDIO_QUEUE_FRAMES,
            Self::Video => MAX_VIDEO_QUEUE_FRAMES,
        }
    }
}

/// Inbound upgrade advertising both `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0`.
#[derive(Clone, Debug, Default)]
pub struct MediaInboundUpgrade;

impl UpgradeInfo for MediaInboundUpgrade {
    type Info = StreamProtocol;
    type InfoIter = [StreamProtocol; 2];

    fn protocol_info(&self) -> Self::InfoIter {
        [MEDIA_AUDIO_PROTOCOL, MEDIA_VIDEO_PROTOCOL]
    }
}

impl InboundUpgrade<Stream> for MediaInboundUpgrade {
    type Output = (MediaLane, Stream);
    type Error = Infallible;
    type Future = future::Ready<Result<Self::Output, Self::Error>>;

    fn upgrade_inbound(self, socket: Stream, info: Self::Info) -> Self::Future {
        let lane = if info == MEDIA_VIDEO_PROTOCOL {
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
        std::iter::once(self.0.protocol())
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

/// Stream handoff event pushed directly from `MediaStreamBehaviour` to the independent
/// Audio or Video lane loop—bypassing `run_swarm_loop` for the entire lifetime of the call.
pub enum MediaStreamLifecycle {
    InboundOpened { peer_id: PeerId, stream: Stream },
    OutboundOpened { peer_id: PeerId, stream: Stream },
    OutboundFailed { peer_id: PeerId },
}

/// Cloneable handle used by the independent Audio and Video loops to lazily request
/// outbound `/streuen/media-audio/0.1.0` or `/streuen/media-video/0.1.0` substreams.
#[derive(Clone, Default)]
pub struct MediaStreamOpener {
    queue: Arc<Mutex<VecDeque<(PeerId, MediaLane)>>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl MediaStreamOpener {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request_outbound(&self, peer_id: PeerId, lane: MediaLane) {
        self.queue.lock().unwrap().push_back((peer_id, lane));
        let waker = self.waker.lock().unwrap().take();
        if let Some(waker) = waker {
            waker.wake();
        }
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

/// Thin per-connection handler that negotiates persistent audio & video substreams
/// and hands the raw `libp2p::Stream` immediately to the independent media loops.
pub struct MediaStreamHandler {
    audio_open_requested: bool,
    video_open_requested: bool,
    audio_opening: bool,
    video_opening: bool,
    outbound_events: VecDeque<MediaHandlerOut>,
}

impl MediaStreamHandler {
    fn new() -> Self {
        Self {
            audio_open_requested: false,
            video_open_requested: false,
            audio_opening: false,
            video_opening: false,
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
                }
                self.outbound_events
                    .push_back(MediaHandlerOut::OutboundOpened { lane, stream });
            }
            ConnectionEvent::DialUpgradeError(err) => {
                let lane = err.info;
                match lane {
                    MediaLane::Audio => self.audio_opening = false,
                    MediaLane::Video => self.video_opening = false,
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

        // Prioritize opening audio substreams ahead of video.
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

        Poll::Pending
    }
}

/// `NetworkBehaviour` that negotiates persistent `/streuen/media-audio/0.1.0` and
/// `/streuen/media-video/0.1.0` substreams and immediately hands the opened `libp2p::Stream`
/// handles to independent Audio and Video async event loops.
pub struct MediaStreamBehaviour {
    opener: MediaStreamOpener,
    audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    connected_peers: HashMap<PeerId, usize>,
}

impl MediaStreamBehaviour {
    pub fn new(
        opener: MediaStreamOpener,
        audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
        video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    ) -> Self {
        Self {
            opener,
            audio_lifecycle_tx,
            video_lifecycle_tx,
            connected_peers: HashMap::new(),
        }
    }

    fn lifecycle_tx(&self, lane: MediaLane) -> &UnboundedSender<MediaStreamLifecycle> {
        match lane {
            MediaLane::Audio => &self.audio_lifecycle_tx,
            MediaLane::Video => &self.video_lifecycle_tx,
        }
    }
}

impl NetworkBehaviour for MediaStreamBehaviour {
    type ConnectionHandler = MediaStreamHandler;
    type ToSwarm = Infallible;

    fn handle_established_inbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: PeerId,
        _local_addr: &Multiaddr,
        _remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        Ok(MediaStreamHandler::new())
    }

    fn handle_established_outbound_connection(
        &mut self,
        _connection_id: ConnectionId,
        _peer: PeerId,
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
        peer_id: PeerId,
        _connection_id: ConnectionId,
        event: THandlerOutEvent<Self>,
    ) {
        match event {
            MediaHandlerOut::InboundOpened { lane, stream } => {
                let _ = self
                    .lifecycle_tx(lane)
                    .unbounded_send(MediaStreamLifecycle::InboundOpened { peer_id, stream });
            }
            MediaHandlerOut::OutboundOpened { lane, stream } => {
                let _ = self
                    .lifecycle_tx(lane)
                    .unbounded_send(MediaStreamLifecycle::OutboundOpened { peer_id, stream });
            }
            MediaHandlerOut::OutboundFailed { lane } => {
                let _ = self
                    .lifecycle_tx(lane)
                    .unbounded_send(MediaStreamLifecycle::OutboundFailed { peer_id });
            }
        }
    }

    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        loop {
            let next_req = self.opener.queue.lock().unwrap().pop_front();
            match next_req {
                Some((peer_id, lane)) => {
                    if self.connected_peers.get(&peer_id).copied().unwrap_or(0) > 0 {
                        return Poll::Ready(ToSwarm::NotifyHandler {
                            peer_id,
                            handler: NotifyHandler::Any,
                            event: MediaHandlerIn::OpenOutbound(lane),
                        });
                    }
                    // Peer disconnected before substream could open; immediately release
                    // the lane loop's `Opening` state so it never stalls.
                    let _ = self
                        .lifecycle_tx(lane)
                        .unbounded_send(MediaStreamLifecycle::OutboundFailed { peer_id });
                }
                None => {
                    *self.opener.waker.lock().unwrap() = Some(cx.waker().clone());
                    return Poll::Pending;
                }
            }
        }
    }
}
