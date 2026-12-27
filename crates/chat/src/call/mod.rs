//! Real-time voice & video call wire framing, loop-free E2EE relay routing, and session registry.

mod registry;
mod router;
mod wire;

pub use registry::{
    ActiveCallSnapshot, CallParticipant, CallReadHandle, CallRegistry, LocalCallSession, VideoFrame,
};
pub use router::{MediaRelayRouter, PacketOrderDecision};
pub use wire::{
    CallParticipantWire, CallSignalAction, DEFAULT_MEDIA_MAX_HOPS, EncryptedMediaKind,
    MAX_MEDIA_WIRE_FRAME_BYTES, MediaFrameWire, MediaLane, media_packet_aad,
};
