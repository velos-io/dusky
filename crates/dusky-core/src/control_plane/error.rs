use crate::db::StoreMutationError;
use crate::error::OrchestratorError;

#[derive(Debug, thiserror::Error)]
pub enum ControlPlaneError {
    #[error(transparent)]
    Orchestrator(#[from] OrchestratorError),

    #[error("{entity} '{id}' not found")]
    NotFound { entity: &'static str, id: String },

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("control plane unavailable: {0}")]
    Unavailable(String),
}

impl From<StoreMutationError> for ControlPlaneError {
    fn from(err: StoreMutationError) -> Self {
        match err {
            StoreMutationError::InvalidInput(msg) => Self::InvalidInput(msg),
            StoreMutationError::Conflict(msg) => Self::Conflict(msg),
            StoreMutationError::Internal(msg) => {
                Self::Orchestrator(OrchestratorError::Database(msg))
            }
        }
    }
}

pub type ControlPlaneResult<T> = std::result::Result<T, ControlPlaneError>;
