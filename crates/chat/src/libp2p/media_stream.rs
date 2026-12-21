use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::{AsyncReadExt, AsyncWriteExt, future};
use libp2p::core::{Endpoint, InboundUpgrade, OutboundUpgrade, UpgradeInfo, transport::PortUse};
use libp2p::swarm::{
    ConnectionDenied, ConnectionHandler, ConnectionHandlerEvent, ConnectionId, FromSwarm,
    NetworkBehaviour, NotifyHandler, SubstreamProtocol, THandler, THandlerInEvent,
    THandlerOutEvent, ToSwarm, handler::ConnectionEvent,
};
use libp2p::{Multiaddr, PeerId, Stream, StreamProtocol};

use crate::call::{MAX_MEDIA_WIRE_FRAME_BYTES, MediaFrameWire, MediaLane};

/// Persistent unidirectional/bidirectional binary media stream protocol for low-latency voice.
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

/// Event emitted from `MediaStreamBehaviour` to the swarm loop when an encrypted frame arrives.
#[derive(Clone, Debug)]
pub enum MediaStreamEvent {
    FrameReceived {
        from_peer: PeerId,
        frame: MediaFrameWire,
    },
}

/// Command sent from `MediaStreamBehaviour` to a peer's `MediaStreamHandler`.
#[derive(Clone, Debug)]
pub enum MediaHandlerIn {
    SendEncoded {
        lane: MediaLane,
        encoded: Vec<u8>,
    },
}

/// Event sent from a peer's `MediaStreamHandler` back to `MediaStreamBehaviour`.
#[derive(Clone, Debug)]
pub enum MediaHandlerOut {
    FrameReceived {
        frame: MediaFrameWire,
    },
}

type WriteFuture = Pin<Box<dyn Future<Output = io::Result<Stream>> + Send>>;
type ReadFuture = Pin<Box<dyn Future<Output = (MediaLane, io::Result<(Vec<u8>, Stream)>)> + Send>>;

enum OutboundLaneState {
    /// No substream open yet; opened lazily when the first frame is queued.
    Idle,
    /// Outbound substream negotiation in progress.
    Opening,
    /// Persistent substream open and ready for the next write.
    Ready(Stream),
    /// Currently writing a length-prefixed binary frame onto the persistent substream.
    Writing(WriteFuture),
}

struct OutboundLane {
    lane: MediaLane,
    queue: VecDeque<Vec<u8>>,
    state: OutboundLaneState,
}

impl OutboundLane {
    fn new(lane: MediaLane) -> Self {
        Self {
            lane,
            queue: VecDeque::with_capacity(lane.max_outbound_queue() + 1),
            state: OutboundLaneState::Idle,
        }
    }

    /// Enqueue a binary-encoded frame, dropping the oldest frame if the bounded queue is full.
    fn enqueue(&mut self, encoded: Vec<u8>) {
        let cap = self.lane.max_outbound_queue();
        while self.queue.len() >= cap {
            self.queue.pop_front();
        }
        self.queue.push_back(encoded);
    }

    fn on_stream_opened(&mut self, stream: Stream) {
        self.state = OutboundLaneState::Ready(stream);
    }

    fn on_dial_upgrade_error(&mut self) {
        self.state = OutboundLaneState::Idle;
        self.queue.clear();
    }

    /// Drive pending writes or request a persistent outbound substream if needed.
    /// Returns `true` if a new `OutboundSubstreamRequest` should be emitted for this lane.
    fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        loop {
            match &mut self.state {
                OutboundLaneState::Idle => {
                    if !self.queue.is_empty() {
                        self.state = OutboundLaneState::Opening;
                        return true;
                    }
                    return false;
                }
                OutboundLaneState::Opening => return false,
                OutboundLaneState::Ready(_) => {
                    let Some(payload) = self.queue.pop_front() else {
                        return false;
                    };
                    let OutboundLaneState::Ready(mut stream) =
                        std::mem::replace(&mut self.state, OutboundLaneState::Idle)
                    else {
                        unreachable!();
                    };
                    let fut: WriteFuture = Box::pin(async move {
                        let len_prefix = (payload.len() as u32).to_be_bytes();
                        stream.write_all(&len_prefix).await?;
                        stream.write_all(&payload).await?;
                        stream.flush().await?;
                        Ok(stream)
                    });
                    self.state = OutboundLaneState::Writing(fut);
                }
                OutboundLaneState::Writing(fut) => match fut.as_mut().poll(cx) {
                    Poll::Pending => return false,
                    Poll::Ready(Ok(stream)) => {
                        self.state = OutboundLaneState::Ready(stream);
                    }
                    Poll::Ready(Err(_err)) => {
                        // Stream broke or peer closed it; drop stale backlog and reopen lazily on next frame.
                        self.state = OutboundLaneState::Idle;
                        self.queue.clear();
                        return false;
                    }
                },
            }
        }
    }
}

fn spawn_inbound_frame_read(lane: MediaLane, mut stream: Stream) -> ReadFuture {
    Box::pin(async move {
        let mut len_buf = [0u8; 4];
        if let Err(e) = stream.read_exact(&mut len_buf).await {
            return (lane, Err(e));
        }
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > MAX_MEDIA_WIRE_FRAME_BYTES {
            return (
                lane,
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid media frame length {len}"),
                )),
            );
        }
        let mut payload = vec![0u8; len];
        if let Err(e) = stream.read_exact(&mut payload).await {
            return (lane, Err(e));
        }
        (lane, Ok((payload, stream)))
    })
}

/// Per-connection handler maintaining persistent audio & video substreams.
pub struct MediaStreamHandler {
    audio_out: OutboundLane,
    video_out: OutboundLane,
    inbound_readers: Vec<ReadFuture>,
}

impl MediaStreamHandler {
    fn new() -> Self {
        Self {
            audio_out: OutboundLane::new(MediaLane::Audio),
            video_out: OutboundLane::new(MediaLane::Video),
            inbound_readers: Vec::new(),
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
            MediaHandlerIn::SendEncoded { lane, encoded } => match lane {
                MediaLane::Audio => self.audio_out.enqueue(encoded),
                MediaLane::Video => self.video_out.enqueue(encoded),
            },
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
                // Cap simultaneous inbound streams per connection to prevent resource exhaustion.
                if self.inbound_readers.len() < 8 {
                    self.inbound_readers
                        .push(spawn_inbound_frame_read(lane, stream));
                }
            }
            ConnectionEvent::FullyNegotiatedOutbound(outbound) => {
                let (lane, stream) = outbound.protocol;
                match lane {
                    MediaLane::Audio => self.audio_out.on_stream_opened(stream),
                    MediaLane::Video => self.video_out.on_stream_opened(stream),
                }
            }
            ConnectionEvent::DialUpgradeError(err) => match err.info {
                MediaLane::Audio => self.audio_out.on_dial_upgrade_error(),
                MediaLane::Video => self.video_out.on_dial_upgrade_error(),
            },
            _ => {}
        }
    }

    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<
        ConnectionHandlerEvent<Self::OutboundProtocol, Self::OutboundOpenInfo, Self::ToBehaviour>,
    > {
        // 1. Poll outbound audio lane first (prioritize voice latency over video).
        if self.audio_out.poll(cx) {
            return Poll::Ready(ConnectionHandlerEvent::OutboundSubstreamRequest {
                protocol: SubstreamProtocol::new(
                    MediaOutboundUpgrade(MediaLane::Audio),
                    MediaLane::Audio,
                ),
            });
        }
        if self.video_out.poll(cx) {
            return Poll::Ready(ConnectionHandlerEvent::OutboundSubstreamRequest {
                protocol: SubstreamProtocol::new(
                    MediaOutboundUpgrade(MediaLane::Video),
                    MediaLane::Video,
                ),
            });
        }

        // 2. Poll all active persistent inbound readers.
        let mut idx = 0;
        while idx < self.inbound_readers.len() {
            match self.inbound_readers[idx].as_mut().poll(cx) {
                Poll::Pending => {
                    idx += 1;
                }
                Poll::Ready((lane, Ok((payload, stream)))) => {
                    // Re-arm reader immediately on the same persistent substream.
                    self.inbound_readers[idx] = spawn_inbound_frame_read(lane, stream);
                    if let Ok(frame) = MediaFrameWire::decode_binary(&payload) {
                        return Poll::Ready(ConnectionHandlerEvent::NotifyBehaviour(
                            MediaHandlerOut::FrameReceived { frame },
                        ));
                    }
                    idx += 1;
                }
                Poll::Ready((_lane, Err(_eof))) => {
                    // Peer closed stream or reset connection; drop this reader.
                    let _ = self.inbound_readers.swap_remove(idx);
                }
            }
        }

        Poll::Pending
    }
}

/// `NetworkBehaviour` managing persistent low-latency binary audio & video streams across call peers.
#[derive(Default)]
pub struct MediaStreamBehaviour {
    pending: VecDeque<ToSwarm<MediaStreamEvent, MediaHandlerIn>>,
}

impl MediaStreamBehaviour {
    pub fn new() -> Self {
        Self::default()
    }

    /// Encode `frame` once and enqueue it onto the matching persistent stream lane for every peer in `targets`.
    pub fn send_frame_to_peers(&mut self, targets: &[PeerId], frame: &MediaFrameWire) {
        if targets.is_empty() {
            return;
        }
        let Ok(encoded) = frame.encode_binary() else {
            return;
        };
        let lane = frame.lane();
        for &peer_id in targets {
            self.pending.push_back(ToSwarm::NotifyHandler {
                peer_id,
                handler: NotifyHandler::Any,
                event: MediaHandlerIn::SendEncoded {
                    lane,
                    encoded: encoded.clone(),
                },
            });
        }
    }
}

impl NetworkBehaviour for MediaStreamBehaviour {
    type ConnectionHandler = MediaStreamHandler;
    type ToSwarm = MediaStreamEvent;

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

    fn on_swarm_event(&mut self, _event: FromSwarm) {}

    fn on_connection_handler_event(
        &mut self,
        peer_id: PeerId,
        _connection_id: ConnectionId,
        event: THandlerOutEvent<Self>,
    ) {
        match event {
            MediaHandlerOut::FrameReceived { frame } => {
                self.pending
                    .push_back(ToSwarm::GenerateEvent(MediaStreamEvent::FrameReceived {
                        from_peer: peer_id,
                        frame,
                    }));
            }
        }
    }

    fn poll(
        &mut self,
        _cx: &mut Context<'_>,
    ) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        if let Some(ev) = self.pending.pop_front() {
            return Poll::Ready(ev);
        }
        Poll::Pending
    }
}
