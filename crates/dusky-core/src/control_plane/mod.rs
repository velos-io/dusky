mod envelope;
mod error;
mod idempotency;
mod local;
mod local_commands;
mod local_index;
#[path = "trait.rs"]
mod r#trait;
mod types;

#[cfg(test)]
mod tests;

pub use envelope::CommandEnvelope;
pub use error::{ControlPlaneError, ControlPlaneResult};
pub use local::LocalControlPlane;
pub use r#trait::TaskControlPlane;
pub use types::{
    AddCommentary, BoardReconcileInput, BoardReconcileOutput, ClarificationAnswer, CommitReceipt,
    EnqueueTask, ExecutionIndexPatch, GateOverride, PromoteWwsd, RegisterProject, RerunOutcome,
    RerunStage, StageDecision, StartOutcome, StartTask, SubmitTask, TaskDetail, TaskFilter,
    TaskIndexMutation,
};
