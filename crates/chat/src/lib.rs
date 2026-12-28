//! Core decentralized peer-to-peer chat, sync engine, and real-time voice/video media crate.
//!
//! Compiles across both native (`tokio` + `cpal` + OS cameras) and browser (`wasm32-unknown-unknown`)
//! targets. Uses [`network::NetworkBackend`] to decouple application sync and E2EE media streaming
//! from the underlying transport stack (defaulting to [`network::libp2p::Libp2pBackend`] when the
//! `libp2p-backend` feature is enabled).

pub mod app;
pub mod call;
pub mod discovery;
mod engine;
pub mod media;
pub mod media_plane;
pub mod network;
pub mod protocol;
#[cfg(all(not(target_arch = "wasm32"), feature = "client-runtime"))]
pub mod runtime;

pub use app::ChatApp;
pub use call::{
    ActiveCallLight, ActiveCallSnapshot, CallParticipant, CallReadHandle, CallSignalAction,
    DEFAULT_MEDIA_MAX_HOPS, EncryptedMediaKind, MediaFrameWire, MediaLane, MediaRelayRouter,
    MediaTrack, PacketOrderDecision, VideoFrame,
};
pub use discovery::{ContactTicket, PairingTicket};
pub use media::{
    AUDIO_FRAME_DURATION_MS, AppAudioSource, AudioTrack, DeviceInventory, JitterBufferStats,
    MediaDeviceInfo, MediaDeviceKind, ScreenCaptureError, ScreenPermissionStatus,
    ScreenShareConfig, ScreenShareSource, ScreenShareTargetKind,
};
#[cfg(feature = "libp2p-backend")]
pub use network::default_network_backend;
pub use network::{
    BoxedMediaStream, MediaByteStream, MediaStreamLifecycle, MediaStreamSinks, NetworkAddr,
    NetworkBackend, NetworkConfig, NetworkError, NetworkHandle, RequestId, StartedNetwork,
    TransportCommand, TransportEvent,
};
pub use protocol::{SyncRequest, SyncResponse};
pub use streuen_storage as storage;
