use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error("I/O error at {context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Failed to parse JSON at {context}: {source}")]
    JsonParse {
        context: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("Failed to parse YAML status log at {path}: {detail}")]
    StatusLogParse { path: PathBuf, detail: String },

    #[error("Invalid MCP configuration at {path}: {reason}")]
    InvalidMcpConfig { path: PathBuf, reason: String },

    #[error("Invalid task code '{0}': must not be empty")]
    InvalidTaskCode(String),

    #[error("Invalid task input at {path}: {reason}")]
    TaskInputInvalid { path: PathBuf, reason: String },

    #[error("Task code allocation exhausted: numeric task-code limit reached at {max_code}")]
    TaskCodeAllocationExhausted { max_code: String },

    #[error("Invalid task directory root at {path}: {reason}")]
    InvalidTaskRoot { path: PathBuf, reason: String },

    #[error("Task artefact refresh exceeded resource limits: {reason}")]
    ArtifactRefreshExceeded { reason: String },

    #[error("Retained task artefacts exceeded resource limits: {reason}")]
    ArtifactRetentionExceeded { reason: String },

    #[error("Task '{0}' directory not found in {1}")]
    TaskNotFound(String, PathBuf),

    #[error("Gate validation rejected stage '{stage}': verdict is '{verdict}' (expected 'pass')")]
    GateRejected { stage: String, verdict: String },

    #[error("Commit evidence missing or unverified for task '{task_code}': {reason}")]
    MissingCommitEvidence { task_code: String, reason: String },

    #[error("Stage execution failed: {0}")]
    StageFailed(String),

    #[error("Command '{program}' timed out after {timeout:?}")]
    Timeout { program: PathBuf, timeout: Duration },

    #[error("Timed out acquiring task index lock at {path} after {timeout:?}: {detail}")]
    IndexLockTimeout {
        path: PathBuf,
        timeout: Duration,
        detail: String,
    },

    #[error("Task '{task}' is busy: {owner}; lock {path}; {remedy}")]
    TaskBusy {
        task: String,
        owner: String,
        path: PathBuf,
        remedy: String,
    },

    #[error("Task index update at {path} exceeded conflict retry limit ({attempts} attempts)")]
    IndexConflictLimit { path: PathBuf, attempts: u32 },

    #[error("task {task_code} deferred waiting for user input: {question}")]
    TaskInputDeferred { task_code: String, question: String },

    #[error("Telegram error: {0}")]
    Telegram(String),

    #[error("Server error: {0}")]
    Server(String),

    #[error("Failed to open run database at {path}: {source}")]
    RunDatabaseOpen {
        path: PathBuf,
        #[source]
        source: Box<OrchestratorError>,
    },

    #[error("Failed to register run '{run_id}' for task '{task_code}': {source}")]
    RunRegistration {
        run_id: String,
        task_code: String,
        #[source]
        source: Box<OrchestratorError>,
    },

    #[error("Database error: {0}")]
    Database(String),
}

pub type Result<T> = std::result::Result<T, OrchestratorError>;
