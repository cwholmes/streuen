//! Pluggable peer-to-peer networking backend abstraction.
//!
//! Streuen separates its **application protocol & sync engine** (`crate::engine`) and
//! **real-time E2EE media plane** (`crate::media_plane`) from the underlying peer-to-peer
//! transport stack via [`NetworkBackend`], [`NetworkHandle`], [`TransportCommand`], and
//! [`TransportEvent`].
//!
//! By default, `streuen-chat` compiles and runs with [`libp2p::Libp2pBackend`] (enabled via the
//! default `libp2p-backend` Cargo feature). Alternate networking backends (e.g., raw QUIC, Iroh,
//! custom relays, or in-memory test transports) can be plugged into
//! [`crate::ChatApp::with_storage_and_backend`] without modifying storage, protocol sync, media
//! encryption, or any UI frontend.

#[cfg(feature = "libp2p-backend")]
pub mod libp2p;

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use futures::{AsyncRead, AsyncWrite};
use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender};
use serde::{Deserialize, Serialize};
use streuen_storage::{PeerId, SigningKeypair};
use thiserror::Error;

use crate::call::MediaLane;
use crate::discovery::{CONTACT_TICKET_PREFIX, PAIRING_TICKET_PREFIX};
use crate::protocol::{SyncRequest, SyncResponse};

/// Backend-agnostic network address string (e.g. a libp2p multiaddr like `/ip4/127.0.0.1/tcp/4001`
/// or a URI-style transport endpoint like `quic://127.0.0.1:4001`).
///
/// Serializes transparently as a plain string so existing `ContactTicket`s, `PairingTicket`s,
/// and persisted `ContactRecord.hint_addrs` remain 100% wire- and disk-compatible.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NetworkAddr(String);

impl NetworkAddr {
    /// Construct a `NetworkAddr` after validating its syntax.
    pub fn new(raw: impl Into<String>) -> Result<Self, NetworkError> {
        let s = raw.into();
        let trimmed = s.trim();
        validate_network_addr(trimmed)?;
        Ok(Self(trimmed.to_string()))
    }

    /// Return the underlying address string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Extract the target [`PeerId`] embedded in this address, if any.
    ///
    /// Supports multiaddr `/p2p/<peer_id>` segments (returning the trailing target peer when
    /// intermediate `/p2p/<relay>/p2p-circuit/p2p/<target>` relay hops are present) as well as
    /// URI `?peer=<peer_id>` / `#<peer_id>` suffixes.
    pub fn embedded_peer_id(&self) -> Option<PeerId> {
        let s = self.0.as_str();
        if s.starts_with('/') {
            let parts: Vec<&str> = s.split('/').collect();
            let mut last_peer = None;
            let mut i = 1;
            while i + 1 < parts.len() {
                if parts[i] == "p2p" || parts[i] == "ipfs" {
                    if let Ok(pid) = PeerId::from_str(parts[i + 1]) {
                        last_peer = Some(pid);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            return last_peer;
        }
        if let Some((_, query)) = s.split_once('?') {
            for pair in query.split('&') {
                if let Some(val) = pair.strip_prefix("peer=")
                    && let Ok(pid) = PeerId::from_str(val)
                {
                    return Some(pid);
                }
            }
        }
        None
    }

    /// Return a copy of this address with any trailing `/p2p/<peer_id>` segment stripped,
    /// while preserving intermediate relay `/p2p/<relay>/p2p-circuit` segments.
    pub fn without_trailing_peer_id(&self) -> Self {
        if let Some(idx) = self.0.rfind("/p2p/") {
            let tail = &self.0[idx + 5..];
            if !tail.contains('/') && PeerId::from_str(tail).is_ok() {
                return Self(self.0[..idx].to_string());
            }
        }
        self.clone()
    }

    /// Append a `/p2p/<peer_id>` segment to a multiaddr-style `NetworkAddr`.
    pub fn with_peer_id(&self, peer_id: PeerId) -> Self {
        if self.0.starts_with('/') {
            let base = self.0.trim_end_matches('/');
            Self(format!("{base}/p2p/{}", peer_id.to_base58()))
        } else if self.0.contains('?') {
            Self(format!("{}&peer={}", self.0, peer_id.to_base58()))
        } else {
            Self(format!("{}?peer={}", self.0, peer_id.to_base58()))
        }
    }
}

fn validate_network_addr(s: &str) -> Result<(), NetworkError> {
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(NetworkError::InvalidAddress(format!(
            "address cannot be empty or contain whitespace: {s:?}"
        )));
    }
    if s.starts_with(CONTACT_TICKET_PREFIX) || s.starts_with(PAIRING_TICKET_PREFIX) {
        return Err(NetworkError::InvalidAddress(
            "expected network address, not Streuen ticket".into(),
        ));
    }
    // Multiaddr format (e.g., `/ip4/127.0.0.1/tcp/4001`, `/dnsaddr/...`, `/memory/1`)
    if let Some(rest) = s.strip_prefix('/') {
        if rest.is_empty() || rest.starts_with('/') {
            return Err(NetworkError::InvalidAddress(format!(
                "invalid multiaddr syntax: {s}"
            )));
        }
        return Ok(());
    }
    // URI format (e.g., `quic://127.0.0.1:4001`, `iroh://<node-id>`, `mem://node-1`)
    if let Some((scheme, authority)) = s.split_once("://") {
        let valid_scheme = !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        if valid_scheme && !authority.is_empty() {
            return Ok(());
        }
    }
    Err(NetworkError::InvalidAddress(format!(
        "unrecognized network address format: {s}"
    )))
}

impl fmt::Display for NetworkAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for NetworkAddr {
    type Err = NetworkError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// Errors produced by a [`NetworkBackend`] during initialization or address validation.
#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("invalid network address: {0}")]
    InvalidAddress(String),
    #[error("invalid identity keypair: {0}")]
    InvalidIdentity(String),
    #[error("transport initialization failed: {0}")]
    InitializationFailed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Opaque correlation identifier tying an inbound [`TransportEvent::RequestReceived`]
/// to its corresponding [`TransportCommand::SendResponse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequestId(pub u64);

/// Async bidirectional byte stream used by the real-time E2EE media plane.
#[cfg(not(target_arch = "wasm32"))]
pub trait MediaByteStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

#[cfg(not(target_arch = "wasm32"))]
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> MediaByteStream for T {}

/// Async bidirectional byte stream used by the real-time E2EE media plane (`wasm32`).
#[cfg(target_arch = "wasm32")]
pub trait MediaByteStream: AsyncRead + AsyncWrite + Unpin + 'static {}

#[cfg(target_arch = "wasm32")]
impl<T: AsyncRead + AsyncWrite + Unpin + 'static> MediaByteStream for T {}

/// Boxed, backend-agnostic bidirectional byte stream handed off to the independent
/// Audio and Video media plane loops.
pub type BoxedMediaStream = Box<dyn MediaByteStream>;

/// Stream handoff event pushed directly from a [`NetworkBackend`] to the independent
/// Audio or Video lane loop—bypassing the control-plane sync engine for the lifetime of a call.
pub enum MediaStreamLifecycle {
    InboundOpened {
        peer_id: PeerId,
        stream: BoxedMediaStream,
    },
    OutboundOpened {
        peer_id: PeerId,
        stream: BoxedMediaStream,
    },
    OutboundFailed {
        peer_id: PeerId,
    },
}

/// Dedicated media-stream sinks passed to [`NetworkBackend::start`] so real-time audio, camera
/// video, and screen-share streams bypass the control-plane event queue completely.
pub struct MediaStreamSinks {
    pub audio_tx: UnboundedSender<MediaStreamLifecycle>,
    pub video_tx: UnboundedSender<MediaStreamLifecycle>,
    pub screen_tx: UnboundedSender<MediaStreamLifecycle>,
}

/// Low-level commands sent from the transport-agnostic `SyncEngine` / `MediaPlane` to a [`NetworkBackend`].
#[derive(Debug)]
pub enum TransportCommand {
    /// Start listening for incoming connections on `addr`.
    ListenOn(NetworkAddr),
    /// Seed bootstrap / DHT / rendezvous peers for network discovery.
    AddBootstrapPeers(Vec<NetworkAddr>),
    /// Connect to a known peer by its [`PeerId`].
    ConnectPeer(PeerId),
    /// Dial an explicit [`NetworkAddr`].
    DialAddr(NetworkAddr),
    /// Seed hint addresses for `peer_id` and dial (deduplicated if already connected/dialing).
    DialPeerAddrs {
        peer_id: PeerId,
        addrs: Vec<NetworkAddr>,
    },
    /// Send a control/sync RPC request to `peer_id`.
    SendRequest {
        peer_id: PeerId,
        request: SyncRequest,
    },
    /// Send the RPC response corresponding to an inbound `request_id`.
    SendResponse {
        request_id: RequestId,
        response: SyncResponse,
    },
    /// Open a persistent outbound binary media stream to `peer_id` on `lane`.
    OpenMediaStream {
        peer_id: PeerId,
        lane: MediaLane,
    },
    /// Advertise and query a privacy-preserving rotating discovery token (e.g., DHT/Rendezvous).
    PublishPrivateDiscovery {
        rendezvous_peer: Option<PeerId>,
        namespace: String,
        provider_key: Vec<u8>,
    },
    /// Gracefully stop the background transport task.
    Shutdown,
}

/// Low-level control-plane events delivered from a [`NetworkBackend`] to the transport-agnostic `SyncEngine`.
#[derive(Debug)]
pub enum TransportEvent {
    /// Local transport is now listening on `addr`.
    ListeningOn(NetworkAddr),
    /// A peer established its first active connection to this node.
    PeerConnected(PeerId),
    /// A peer's last active connection closed.
    PeerDisconnected(PeerId),
    /// An inbound control/sync RPC request arrived from `peer_id`.
    RequestReceived {
        peer_id: PeerId,
        request_id: RequestId,
        request: SyncRequest,
    },
    /// An inbound control/sync RPC response arrived from `peer_id`.
    ResponseReceived {
        peer_id: PeerId,
        response: SyncResponse,
    },
    /// Non-fatal transport error (e.g., dial or listen failure) to surface to the application.
    Error(String),
}

/// Thread-safe handle for dispatching [`TransportCommand`]s into a running [`NetworkBackend`].
pub trait NetworkHandle: Send + Sync + 'static {
    /// Dispatch a transport command asynchronously to the backend loop.
    fn send(&self, command: TransportCommand);

    /// Request opening an outbound persistent binary media stream for `(peer_id, lane)`.
    ///
    /// Backends can override this to route media stream opens via a dedicated lock-free / fast-path
    /// opener without passing through the general control command queue.
    fn open_media_stream(&self, peer_id: PeerId, lane: MediaLane) {
        self.send(TransportCommand::OpenMediaStream { peer_id, lane });
    }
}

/// Startup configuration supplied to [`NetworkBackend::start`].
pub struct NetworkConfig {
    /// Classical Ed25519 device identity keypair used to authenticate transport connections.
    pub local_keypair: SigningKeypair,
}

/// Active transport handles returned by [`NetworkBackend::start`].
pub struct StartedNetwork {
    /// Command handle used by `SyncEngine` and `MediaPlane`.
    pub handle: Arc<dyn NetworkHandle>,
    /// Control-plane event receiver consumed by `SyncEngine`.
    pub events: UnboundedReceiver<TransportEvent>,
}

/// Core pluggable networking backend trait.
///
/// Implement this trait to run Streuen's entire hybrid post-quantum E2EE sync protocol and
/// real-time voice/video media plane over any peer-to-peer transport stack.
pub trait NetworkBackend: Send + 'static {
    /// Human-readable name of this networking backend (e.g., `"libp2p"`).
    fn name(&self) -> &'static str;

    /// Default listen addresses for this backend on the current platform.
    fn default_listen_addrs(&self) -> Vec<NetworkAddr> {
        Vec::new()
    }

    /// Default bootstrap peer addresses for this backend on the current platform.
    fn default_bootstrap_addrs(&self) -> Vec<NetworkAddr> {
        Vec::new()
    }

    /// Start the backend's background I/O loop and return its command handle and event stream.
    fn start(
        self: Box<Self>,
        config: NetworkConfig,
        media_sinks: MediaStreamSinks,
    ) -> Result<StartedNetwork, NetworkError>;
}

/// Instantiate the default networking backend (`libp2p`).
#[cfg(feature = "libp2p-backend")]
pub fn default_network_backend() -> Box<dyn NetworkBackend> {
    Box::new(libp2p::Libp2pBackend)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_addr_parses_multiaddr_and_uri_forms() {
        let peer = PeerId::random();
        let ma: NetworkAddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{peer}")
            .parse()
            .unwrap();
        assert_eq!(ma.embedded_peer_id(), Some(peer));
        assert_eq!(
            ma.without_trailing_peer_id().as_str(),
            "/ip4/127.0.0.1/tcp/4001"
        );

        let relay = PeerId::random();
        let relayed: NetworkAddr =
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit/p2p/{peer}")
                .parse()
                .unwrap();
        assert_eq!(relayed.embedded_peer_id(), Some(peer));
        assert_eq!(
            relayed.without_trailing_peer_id().as_str(),
            format!("/ip4/1.2.3.4/tcp/4001/p2p/{relay}/p2p-circuit")
        );

        let uri: NetworkAddr = format!("quic://127.0.0.1:5000?peer={peer}")
            .parse()
            .unwrap();
        assert_eq!(uri.embedded_peer_id(), Some(peer));

        assert!("".parse::<NetworkAddr>().is_err());
        assert!("streuen://contact/abc".parse::<NetworkAddr>().is_err());
        assert!("not an address".parse::<NetworkAddr>().is_err());
    }
}
