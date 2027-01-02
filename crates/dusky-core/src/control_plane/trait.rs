use crate::db::{AppSettings, FinOpsOverview, PhaseLogRecord, RepositoryRecord};
use crate::model::{TaskCode, TaskEntry};
use crate::wwsd::WwsdPromoteOutcome;

use super::envelope::CommandEnvelope;
use super::error::ControlPlaneResult;
use super::types::{
    AddCommentary, BoardReconcileInput, BoardReconcileOutput, ClarificationAnswer, CommitReceipt,
    EnqueueTask, GateOverride, PromoteWwsd, RegisterProject, RerunOutcome, RerunStage,
    StageDecision, StartOutcome, StartTask, SubmitTask, TaskDetail, TaskFilter, TaskIndexMutation,
};

pub trait TaskControlPlane: Send + Sync {
    fn submit_task(&self, cmd: CommandEnvelope<SubmitTask>) -> ControlPlaneResult<TaskEntry>;
    fn list_tasks(&self, filter: &TaskFilter) -> ControlPlaneResult<Vec<TaskEntry>>;
    fn list_pending_flow_codes(&self) -> ControlPlaneResult<Vec<TaskCode>>;
    fn get_task_detail(&self, code: &TaskCode) -> ControlPlaneResult<TaskDetail>;
    fn identify_next_stage(&self, code: &TaskCode) -> ControlPlaneResult<StageDecision>;
    fn next_task_code(&self) -> ControlPlaneResult<TaskCode>;
    fn delete_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt>;
    fn restore_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt>;

    fn start_task(&self, cmd: CommandEnvelope<StartTask>) -> ControlPlaneResult<StartOutcome>;
    fn rerun_stage(&self, cmd: CommandEnvelope<RerunStage>) -> ControlPlaneResult<RerunOutcome>;
    fn pause_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt>;
    fn resume_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt>;
    fn add_commentary(
        &self,
        cmd: CommandEnvelope<AddCommentary>,
    ) -> ControlPlaneResult<CommitReceipt>;
    fn override_gate(
        &self,
        cmd: CommandEnvelope<GateOverride>,
    ) -> ControlPlaneResult<CommitReceipt>;
    fn answer_clarification(
        &self,
        cmd: CommandEnvelope<ClarificationAnswer>,
    ) -> ControlPlaneResult<CommitReceipt>;

    fn list_projects(&self) -> ControlPlaneResult<Vec<RepositoryRecord>>;
    fn register_project(
        &self,
        cmd: CommandEnvelope<RegisterProject>,
    ) -> ControlPlaneResult<RepositoryRecord>;
    fn get_settings(&self) -> ControlPlaneResult<AppSettings>;
    fn update_settings(
        &self,
        cmd: CommandEnvelope<AppSettings>,
    ) -> ControlPlaneResult<CommitReceipt>;
    fn promote_wwsd(
        &self,
        cmd: CommandEnvelope<PromoteWwsd>,
    ) -> ControlPlaneResult<WwsdPromoteOutcome>;
    fn get_phase_logs(
        &self,
        code: &TaskCode,
        run_id: &str,
    ) -> ControlPlaneResult<Vec<PhaseLogRecord>>;
    fn get_finops_overview(&self) -> ControlPlaneResult<FinOpsOverview>;

    fn list_existing_index_tasks(&self) -> ControlPlaneResult<Vec<TaskEntry>>;
    fn unresolved_dependencies(&self, entry: &TaskEntry, all_tasks: &[TaskEntry]) -> Vec<String>;
    fn is_dependency_satisfied(&self, dep_code: &str, all_tasks: &[TaskEntry]) -> bool;
    fn is_entry_prerequisite_satisfied(&self, entry: &TaskEntry) -> bool;
    fn enqueue_execution_queue(
        &self,
        cmd: CommandEnvelope<EnqueueTask>,
    ) -> ControlPlaneResult<CommitReceipt>;
    fn list_pending_execution_candidates(
        &self,
    ) -> ControlPlaneResult<Vec<(String, Option<String>)>>;
    fn mutate_task_index(
        &self,
        cmd: CommandEnvelope<TaskIndexMutation>,
    ) -> ControlPlaneResult<CommitReceipt>;
    fn reconcile_board_index(
        &self,
        input: &BoardReconcileInput,
    ) -> ControlPlaneResult<BoardReconcileOutput>;
}
