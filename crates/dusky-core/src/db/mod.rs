//! SQLite persistence for Dusky (facade: [`SqliteStore`]).

pub mod finops;
mod queue_db;
pub mod repositories;
pub mod schedules;
mod schema;
mod store;
mod types;

pub use queue_db::{
    default_queue_database_path, prepare_default_queue_database, prepare_wall_database,
    QueueDatabaseError, QueueDatabaseResolution,
};
pub use store::{
    SqliteStore, MAX_ARTIFACT_CANDIDATE_BYTES, MAX_ARTIFACT_DIRECTORY_DEPTH,
    MAX_ARTIFACT_ENTRIES_EXAMINED, MAX_ARTIFACT_PATH_BYTES, MAX_ARTIFACT_RETAINED_CONTENT_BYTES,
    MAX_ARTIFACT_RETAINED_FILES, MAX_ARTIFACT_SCAN_BYTES,
};
pub use types::*;
