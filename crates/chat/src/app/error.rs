#[derive(Debug, thiserror::Error)]
pub enum ChatAppError {
    #[error(transparent)]
    IoError(#[from] std::io::Error),
    #[error(transparent)]
    NetworkError(#[from] crate::network::NetworkError),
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
    #[error("missing engine sender.")]
    MissingSender,
}
