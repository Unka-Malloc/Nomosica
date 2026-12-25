pub mod efficiency;
pub mod model;
pub mod observability;
pub mod prompt_envelope;
pub mod protocol;
pub mod regulator;
pub mod store;
pub mod synthesizer;
pub mod vector;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum NomosicaError {
    #[error("pinned_item_immutable: {0}")]
    PinnedImmutable(String),
    #[error("invalid_lifecycle_transition: cannot apply {op} from {from}")]
    InvalidTransition { from: String, op: String },
    #[error("vector_dimension_mismatch: expected {expected}, got {actual}")]
    DimensionMismatch { expected: usize, actual: usize },
    #[error("not_found: {0}")]
    NotFound(String),
    #[error("invalid_argument: {0}")]
    InvalidArgument(String),
    #[error("storage_error: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("serialization_error: {0}")]
    Serialization(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, NomosicaError>;
