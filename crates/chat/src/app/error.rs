#[derive(Debug, thiserror::Error)]
pub enum ChatAppError {
    #[error(transparent)]
    IoError(#[from] std::io::Error),
    #[error(transparent)]
    NoiseError(#[from] libp2p::noise::Error),
    #[error(transparent)]
    BehaviorError(#[from] libp2p::BehaviourBuilderError),
    #[error(transparent)]
    SenderError(#[from] futures_channel::mpsc::SendError),
    #[error(transparent)]
    StorageError(#[from] streuen_storage::StorageError),
    #[error(transparent)]
    SerializationError(#[from] serde_json::Error),
    #[error("invalid ticket: {0}")]
    TicketError(String),
    #[error("call error: {0}")]
    CallError(String),
    #[error("missing swarm sender.")]
    MissingSender,
}
