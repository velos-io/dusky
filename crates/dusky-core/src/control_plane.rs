use crate::db::{
    AppSettings, FinOpsOverview, NewCommentaryParams, NewGateOverrideParams, PhaseLogRecord,
    RepositoryRecord, SqliteStore, StoreMutationError,
};
use crate::error::OrchestratorError;
use crate::flow::FlowEngine;
use crate::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use crate::queue::{NewTaskParams, TaskQueue};
use crate::status_log::StatusLog;
use crate::task_writer::TaskWriter;
use crate::traits::{Clock, SystemClock};
use crate::wwsd::{promote_to_wwsd_at, WwsdEntry, WwsdPromoteOutcome};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandEnvelope<T> {
    pub command_id: Option<String>,
    pub expected_version: Option<u64>,
    pub actor_id: Option<String>,
    pub payload: T,
}

impl<T> CommandEnvelope<T> {
    pub fn local(payload: T) -> Self {
        Self {
            command_id: None,
            expected_version: None,
            actor_id: None,
            payload,
        }
    }

    pub fn with_idempotency(
        mut self,
        command_id: impl Into<String>,
        expected_version: Option<u64>,
    ) -> Self {
        self.command_id = Some(command_id.into());
        self.expected_version = expected_version;
        self
    }

    pub fn with_actor(mut self, actor_id: impl Into<String>) -> Self {
        self.actor_id = Some(actor_id.into());
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitTask {
    pub slug: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<String>,
    pub initial_status: Option<TaskStatus>,
    pub paused: Option<bool>,
    pub blocked_by: Option<Vec<String>>,
    pub mode: Option<String>,
    pub target_repos: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFilter {
    pub include_archived: bool,
    pub include_deleted: bool,
    pub status: Option<TaskStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDetail {
    pub entry: TaskEntry,
    pub status_log: Option<StatusLog>,
    pub unresolved_dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageDecision {
    pub task_code: TaskCode,
    pub next_stage: Option<StageKind>,
    pub eligible: bool,
    pub hold_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub entity_id: String,
    pub committed_at: String,
    pub version: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTask {
    pub task_code: TaskCode,
    pub queue_dependencies: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartOutcome {
    pub task_code: TaskCode,
    pub status: TaskStatus,
    pub unresolved_dependencies: Vec<String>,
    pub receipt: CommitReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnqueueTask {
    pub task_code: TaskCode,
    pub repo_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionIndexPatch {
    pub task_code: TaskCode,
    pub status: Option<TaskStatus>,
    pub paused: Option<bool>,
    pub pid: Option<Option<u32>>,
    pub clear_user_input: bool,
    pub set_user_input: Option<Option<String>>,
    pub started_at: Option<String>,
    pub archived: Option<(bool, Option<String>)>,
    pub last_updated: Option<String>,
    pub clear_wait_artifacts: bool,
}

impl ExecutionIndexPatch {
    pub fn for_task(task_code: TaskCode) -> Self {
        Self {
            task_code,
            status: None,
            paused: None,
            pid: None,
            clear_user_input: false,
            set_user_input: None,
            started_at: None,
            archived: None,
            last_updated: None,
            clear_wait_artifacts: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskIndexMutation {
    RecordLaunched {
        task_code: TaskCode,
        pid: Option<u32>,
        started_at: Option<String>,
    },
    ClearStalePid {
        task_code: TaskCode,
        expected_pid: u32,
    },
    SetExecutionState {
        task_code: TaskCode,
        status: Option<TaskStatus>,
        paused: Option<bool>,
        pid: Option<u32>,
    },
    ClearPaused {
        task_code: TaskCode,
    },
    RecordStartedAt {
        task_code: TaskCode,
        started_at: String,
    },
    RemoveFromIndex {
        task_code: TaskCode,
    },
    UpsertIfMissing {
        entry: Box<TaskEntry>,
    },
    ApplyPatches {
        remove_codes: Vec<TaskCode>,
        patches: Vec<ExecutionIndexPatch>,
    },
    RecordHighWater {
        max_code: u32,
    },
    ScrubCompletedWaitState {
        task_code: TaskCode,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerunStage {
    pub task_code: TaskCode,
    pub stage: StageKind,
    pub operator: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerunOutcome {
    pub task_code: TaskCode,
    pub stage: StageKind,
    pub reset_phases: Vec<String>,
    pub receipt: CommitReceipt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateOverride {
    pub task_code: TaskCode,
    pub stage: StageKind,
    pub verdict: String,
    pub reason: Option<String>,
    pub reviewer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddCommentary {
    pub task_code: TaskCode,
    pub target_phase: String,
    pub commentary: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClarificationAnswer {
    pub task_code: TaskCode,
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterProject {
    pub name: String,
    pub raw_path: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromoteWwsd {
    pub target_path: PathBuf,
    pub entry: WwsdEntry,
}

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
    fn is_entry_prerequisite_satisfied(&self, entry: &TaskEntry) -> bool {
        TaskQueue::is_entry_prerequisite_satisfied(entry)
    }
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
}

pub struct LocalControlPlane {
    repo_root: PathBuf,
    active_dir: PathBuf,
    index_path: Option<PathBuf>,
    db_path: Option<PathBuf>,
    store: Option<SqliteStore>,
    clock: Arc<dyn Clock>,
}

impl LocalControlPlane {
    pub fn new(
        repo_root: impl Into<PathBuf>,
        active_dir: impl Into<PathBuf>,
        db_path: Option<PathBuf>,
    ) -> Self {
        Self::with_clock(repo_root, active_dir, db_path, Arc::new(SystemClock::new()))
    }

    pub fn with_index_path(mut self, index_path: impl Into<PathBuf>) -> Self {
        self.index_path = Some(index_path.into());
        self
    }

    pub fn with_store(
        repo_root: impl Into<PathBuf>,
        active_dir: impl Into<PathBuf>,
        store: Option<SqliteStore>,
        db_path: Option<PathBuf>,
    ) -> Self {
        Self {
            repo_root: repo_root.into(),
            active_dir: active_dir.into(),
            index_path: None,
            db_path,
            store,
            clock: Arc::new(SystemClock::new()),
        }
    }

    pub fn with_clock(
        repo_root: impl Into<PathBuf>,
        active_dir: impl Into<PathBuf>,
        db_path: Option<PathBuf>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            repo_root: repo_root.into(),
            active_dir: active_dir.into(),
            index_path: None,
            db_path,
            store: None,
            clock,
        }
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    pub fn active_dir(&self) -> &Path {
        &self.active_dir
    }

    fn index_path(&self) -> PathBuf {
        self.index_path
            .clone()
            .unwrap_or_else(|| self.active_dir.join("index.json"))
    }

    fn open_store(&self) -> ControlPlaneResult<SqliteStore> {
        if let Some(ref store) = self.store {
            return Ok(store.clone());
        }
        let path = self
            .db_path
            .clone()
            .unwrap_or_else(|| self.active_dir.join("dusky.db"));
        Ok(SqliteStore::open(&path)?)
    }

    fn configured_store(&self) -> Option<SqliteStore> {
        if let Some(ref store) = self.store {
            return Some(store.clone());
        }
        self.db_path
            .as_ref()
            .and_then(|path| SqliteStore::open(path).ok())
    }

    fn check_command_replay<T: serde::de::DeserializeOwned>(
        &self,
        command_id: Option<&str>,
    ) -> ControlPlaneResult<Option<T>> {
        let Some(cmd_id) = command_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let store = self.open_store()?;
        let Some((_entity_id, raw_json)) = store.get_command_receipt(cmd_id)? else {
            return Ok(None);
        };
        let parsed = serde_json::from_str::<T>(&raw_json).map_err(|e| {
            ControlPlaneError::Conflict(format!(
                "command_id '{cmd_id}' already committed with incompatible payload: {e}"
            ))
        })?;
        Ok(Some(parsed))
    }

    fn record_command_receipt<T: Serialize>(
        &self,
        command_id: Option<&str>,
        entity_id: &str,
        value: &T,
        now_iso: &str,
    ) {
        let Some(cmd_id) = command_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if let Ok(store) = self.open_store() {
            if let Ok(json) = serde_json::to_string(value) {
                let _ = store.save_command_receipt(cmd_id, entity_id, &json, now_iso);
            }
        }
    }

    fn entry_version(entry: &TaskEntry) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in entry
            .code
            .as_str()
            .bytes()
            .chain(entry.status.as_str().bytes())
            .chain(entry.last_updated.bytes())
            .chain(std::iter::once(u8::from(entry.paused)))
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash
    }

    fn check_expected_version(
        expected: Option<u64>,
        actual: u64,
        entity_id: &str,
    ) -> ControlPlaneResult<()> {
        if let Some(exp) = expected {
            if exp != actual {
                return Err(ControlPlaneError::Conflict(format!(
                    "expected version {exp} for {entity_id}, current version is {actual}"
                )));
            }
        }
        Ok(())
    }

    fn load_status_log(&self, code: &TaskCode) -> Option<StatusLog> {
        let normalized = FlowEngine::normalize_code(code.as_str());
        let task_dir = FlowEngine::find_task_dir(&self.active_dir, &normalized)?;
        StatusLog::load_from_file(&task_dir.join("status.log")).ok()
    }

    fn set_task_paused(&self, code: &TaskCode, paused: bool) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let target = FlowEngine::normalize_code(code.as_str());
        let mut found = false;
        TaskQueue::update_index(&self.index_path(), |tasks| {
            for entry in tasks.iter_mut() {
                if FlowEngine::normalize_code(entry.code.as_str()) == target {
                    entry.paused = paused;
                    entry.last_updated = now_iso.clone();
                    found = true;
                    break;
                }
            }
            Ok(())
        })?;
        if !found {
            return Err(ControlPlaneError::NotFound {
                entity: "task",
                id: code.as_str().to_string(),
            });
        }
        Ok(CommitReceipt {
            entity_id: code.as_str().to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    fn next_pending_stage(log: Option<&StatusLog>) -> Option<StageKind> {
        const ORDERED_STAGES: [StageKind; 9] = [
            StageKind::Task,
            StageKind::Requirement,
            StageKind::Research,
            StageKind::Design,
            StageKind::Implement,
            StageKind::Verify,
            StageKind::Review,
            StageKind::Observation,
            StageKind::Commit,
        ];
        let Some(log) = log else {
            return Some(StageKind::Task);
        };
        for stage in ORDERED_STAGES {
            let st = log.get_stage_status(stage);
            if st != "complete" && st != "skipped" {
                return Some(stage);
            }
        }
        None
    }

    fn stage_phase_key(stage: StageKind) -> &'static str {
        match stage {
            StageKind::Task => "task",
            StageKind::Requirement => "requirement",
            StageKind::Research => "research",
            StageKind::Design => "design",
            StageKind::Implement => "implement",
            StageKind::Verify => "verify",
            StageKind::Review => "review",
            StageKind::Observation => "observation",
            StageKind::Commit => "git-commit",
        }
    }
}

impl TaskControlPlane for LocalControlPlane {
    fn submit_task(&self, cmd: CommandEnvelope<SubmitTask>) -> ControlPlaneResult<TaskEntry> {
        if let Some(replayed) = self.check_command_replay::<TaskEntry>(cmd.command_id.as_deref())? {
            return Ok(replayed);
        }
        let now_iso = self.clock.now_iso8601();
        let payload = cmd.payload;
        let entry = TaskWriter::create_indexed(
            &self.index_path(),
            &self.active_dir,
            NewTaskParams {
                slug: &payload.slug,
                title: payload.title.as_deref(),
                description: payload.description.as_deref(),
                priority: payload.priority.as_deref(),
                now_iso: &now_iso,
                initial_status: payload.initial_status,
                paused: payload.paused,
                blocked_by: payload.blocked_by,
                mode: payload.mode.as_deref(),
            },
            payload.target_repos,
        )?;
        self.record_command_receipt(
            cmd.command_id.as_deref(),
            entry.code.as_str(),
            &entry,
            &now_iso,
        );
        Ok(entry)
    }

    fn list_tasks(&self, filter: &TaskFilter) -> ControlPlaneResult<Vec<TaskEntry>> {
        let tasks = TaskQueue::load_index(&self.index_path())?;
        Ok(tasks
            .into_iter()
            .filter(|entry| filter.include_archived || !entry.archived)
            .filter(|entry| filter.include_deleted || entry.deleted_at.is_none())
            .filter(|entry| match filter.status {
                Some(wanted) => entry.status == wanted,
                None => true,
            })
            .collect())
    }

    fn list_pending_flow_codes(&self) -> ControlPlaneResult<Vec<TaskCode>> {
        let tasks = TaskQueue::load_index(&self.index_path())?;
        Ok(TaskQueue::list_pending_flow_codes(&tasks))
    }

    fn get_task_detail(&self, code: &TaskCode) -> ControlPlaneResult<TaskDetail> {
        let tasks = TaskQueue::load_index(&self.index_path())?;
        let normalized = FlowEngine::normalize_code(code.as_str());
        let entry = tasks
            .iter()
            .find(|t| FlowEngine::normalize_code(t.code.as_str()) == normalized)
            .cloned()
            .ok_or_else(|| ControlPlaneError::NotFound {
                entity: "task",
                id: code.as_str().to_string(),
            })?;
        let unresolved_dependencies =
            TaskQueue::get_unresolved_dependencies(&entry, &tasks, Some(&self.active_dir));
        let status_log = self.load_status_log(&entry.code);
        Ok(TaskDetail {
            entry,
            status_log,
            unresolved_dependencies,
        })
    }

    fn identify_next_stage(&self, code: &TaskCode) -> ControlPlaneResult<StageDecision> {
        let detail = self.get_task_detail(code)?;
        let next_stage = Self::next_pending_stage(detail.status_log.as_ref());
        let (eligible, hold_reason) = if detail.entry.paused {
            (false, Some("Task is paused".to_string()))
        } else if !detail.unresolved_dependencies.is_empty() {
            (
                false,
                Some(format!(
                    "Blocked by incomplete dependencies: {}",
                    detail.unresolved_dependencies.join(", ")
                )),
            )
        } else {
            (next_stage.is_some(), None)
        };
        Ok(StageDecision {
            task_code: detail.entry.code,
            next_stage,
            eligible,
            hold_reason,
        })
    }

    fn next_task_code(&self) -> ControlPlaneResult<TaskCode> {
        Ok(TaskQueue::next_task_code(&self.index_path())?)
    }

    fn delete_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let store = self.open_store()?;
        store.soft_delete_task(cmd.payload.as_str(), &now_iso)?;
        Ok(CommitReceipt {
            entity_id: cmd.payload.as_str().to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    fn restore_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let store = self.open_store()?;
        store.restore_task(cmd.payload.as_str())?;
        Ok(CommitReceipt {
            entity_id: cmd.payload.as_str().to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    fn start_task(&self, cmd: CommandEnvelope<StartTask>) -> ControlPlaneResult<StartOutcome> {
        if let Some(replayed) =
            self.check_command_replay::<StartOutcome>(cmd.command_id.as_deref())?
        {
            return Ok(replayed);
        }
        let detail = self.get_task_detail(&cmd.payload.task_code)?;
        let current_ver = Self::entry_version(&detail.entry);
        Self::check_expected_version(
            cmd.expected_version,
            current_ver,
            detail.entry.code.as_str(),
        )?;
        let now_iso = self.clock.now_iso8601();
        let target = FlowEngine::normalize_code(detail.entry.code.as_str());
        let mut resulting_status = detail.entry.status;
        let mut next_ver = current_ver;

        TaskQueue::update_index(&self.index_path(), |tasks| {
            for entry in tasks.iter_mut() {
                if FlowEngine::normalize_code(entry.code.as_str()) == target {
                    entry.paused = false;
                    if entry.status == TaskStatus::TaskCreated {
                        entry.status = TaskStatus::Backlog;
                    }
                    entry.last_updated = now_iso.clone();
                    resulting_status = entry.status;
                    next_ver = Self::entry_version(entry);
                    break;
                }
            }
            Ok(())
        })?;

        let outcome = StartOutcome {
            task_code: detail.entry.code.clone(),
            status: resulting_status,
            unresolved_dependencies: detail.unresolved_dependencies,
            receipt: CommitReceipt {
                entity_id: detail.entry.code.as_str().to_string(),
                committed_at: now_iso.clone(),
                version: Some(next_ver),
            },
        };
        self.record_command_receipt(
            cmd.command_id.as_deref(),
            outcome.task_code.as_str(),
            &outcome,
            &now_iso,
        );
        Ok(outcome)
    }

    fn rerun_stage(&self, cmd: CommandEnvelope<RerunStage>) -> ControlPlaneResult<RerunOutcome> {
        let payload = cmd.payload;
        if payload.stage == StageKind::Task {
            return Err(ControlPlaneError::InvalidInput(
                "Invalid stage 'task'. Expected one of: requirement, design, implement, verify, review, git-commit"
                    .to_string(),
            ));
        }

        let code = payload.task_code.as_str();
        let normalized = FlowEngine::normalize_code(code);
        let task_dir =
            FlowEngine::find_task_dir(&self.active_dir, &normalized).ok_or_else(|| {
                ControlPlaneError::NotFound {
                    entity: "task",
                    id: code.to_string(),
                }
            })?;

        let _claim_guard = match crate::claim::acquire(
            &task_dir,
            crate::claim::EntryPoint::Flow,
            self.clock.as_ref(),
        )? {
            crate::claim::ClaimOutcome::Acquired(guard) => guard,
            crate::claim::ClaimOutcome::Busy(info) => {
                return Err(ControlPlaneError::Conflict(format!(
                    "Task {} is currently being executed ({}); cannot perform stage rollback. Retry after execution finishes.",
                    code,
                    info.describe_owner()
                )));
            }
        };

        let operator = if payload.operator.trim().is_empty() {
            "operator"
        } else {
            payload.operator.trim()
        };
        let reason = payload
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let created_at = self.clock.now_iso8601();
        let phase_key = Self::stage_phase_key(payload.stage);
        let mut reset_phases: Vec<String> = Vec::new();

        let status_log_path = task_dir.join("status.log");
        if status_log_path.exists() {
            if let Ok(mut status_log) = StatusLog::load_from_file(&status_log_path) {
                let reset_kinds = status_log.rollback_from_stage(payload.stage);
                reset_phases = reset_kinds.iter().map(|k| k.as_str().to_string()).collect();
                let _ = status_log.save_to_file(&status_log_path);

                use std::io::Write;
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&status_log_path)
                {
                    let sanitized_operator = operator.replace(['\r', '\n'], " ");
                    let reason_str = reason.unwrap_or("none");
                    let mut lines = reason_str.lines();
                    if let Some(first_line) = lines.next() {
                        let _ = writeln!(
                            file,
                            "# manual stage rollback to {} by {}: {} at {}",
                            phase_key, sanitized_operator, first_line, created_at
                        );
                        for line in lines {
                            let _ = writeln!(file, "#   {line}");
                        }
                    }
                }
            }
        }

        let index_path = self.index_path();
        if index_path.is_file() {
            let _ = TaskQueue::update_index(&index_path, |tasks| {
                for entry in tasks.iter_mut() {
                    if FlowEngine::normalize_code(entry.code.as_str()) == normalized {
                        entry.status = TaskStatus::TaskStarted;
                        entry.paused = false;
                        entry.last_updated = created_at.clone();
                        break;
                    }
                }
                Ok(())
            });
        }

        let reason_str = reason.unwrap_or("selective rerun requested");
        let commentary_msg = format!(
            "Stage rollback to {} by {}: {}",
            phase_key, operator, reason_str
        );

        if let Some(store) = self.configured_store() {
            if index_path.is_file() {
                let _ = store.migrate_tasks_from_index(&index_path);
            }
            let _ = store.reset_commentary_consumed(code);
            let _ = store.record_commentary(NewCommentaryParams {
                task_code: code,
                target_phase: phase_key,
                commentary: &commentary_msg,
                author: operator,
                created_at: &created_at,
            });
        }

        let commentary_file = task_dir.join("commentary.md");
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&commentary_file)
        {
            let _ = writeln!(
                file,
                "### [{}] Target: {} (by {})\n{}\n",
                created_at, phase_key, operator, commentary_msg
            );
        }

        let entity_id = code.to_string();
        Ok(RerunOutcome {
            task_code: payload.task_code,
            stage: payload.stage,
            reset_phases,
            receipt: CommitReceipt {
                entity_id,
                committed_at: created_at,
                version: None,
            },
        })
    }

    fn pause_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
        self.set_task_paused(&cmd.payload, true)
    }

    fn resume_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
        self.set_task_paused(&cmd.payload, false)
    }

    fn add_commentary(
        &self,
        cmd: CommandEnvelope<AddCommentary>,
    ) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let store = self.open_store()?;
        store.record_commentary(NewCommentaryParams {
            task_code: cmd.payload.task_code.as_str(),
            target_phase: &cmd.payload.target_phase,
            commentary: &cmd.payload.commentary,
            author: &cmd.payload.author,
            created_at: &now_iso,
        })?;
        Ok(CommitReceipt {
            entity_id: cmd.payload.task_code.as_str().to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    fn override_gate(
        &self,
        cmd: CommandEnvelope<GateOverride>,
    ) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let store = self.open_store()?;
        store.record_gate_override(NewGateOverrideParams {
            task_code: cmd.payload.task_code.as_str(),
            phase: Self::stage_phase_key(cmd.payload.stage),
            verdict: &cmd.payload.verdict,
            reason: cmd.payload.reason.as_deref(),
            reviewer: &cmd.payload.reviewer,
            created_at: &now_iso,
        })?;
        Ok(CommitReceipt {
            entity_id: cmd.payload.task_code.as_str().to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    fn answer_clarification(
        &self,
        cmd: CommandEnvelope<ClarificationAnswer>,
    ) -> ControlPlaneResult<CommitReceipt> {
        let trimmed = cmd.payload.answer.trim();
        if trimmed.is_empty() {
            return Err(ControlPlaneError::InvalidInput(
                "clarification answer must not be empty".to_string(),
            ));
        }
        let normalized = FlowEngine::normalize_code(cmd.payload.task_code.as_str());
        let task_dir =
            FlowEngine::find_task_dir(&self.active_dir, &normalized).ok_or_else(|| {
                ControlPlaneError::NotFound {
                    entity: "task_dir",
                    id: cmd.payload.task_code.as_str().to_string(),
                }
            })?;
        let answer_path = task_dir.join(".user_input_answer");
        std::fs::write(&answer_path, trimmed).map_err(|source| OrchestratorError::Io {
            context: format!("writing clarification answer to {}", answer_path.display()),
            source,
        })?;
        Ok(CommitReceipt {
            entity_id: cmd.payload.task_code.as_str().to_string(),
            committed_at: self.clock.now_iso8601(),
            version: None,
        })
    }

    fn list_projects(&self) -> ControlPlaneResult<Vec<RepositoryRecord>> {
        let store = self.open_store()?;
        Ok(store.list_repositories()?)
    }

    fn register_project(
        &self,
        cmd: CommandEnvelope<RegisterProject>,
    ) -> ControlPlaneResult<RepositoryRecord> {
        let store = self.open_store()?;
        Ok(store.register_repository(
            &cmd.payload.name,
            &cmd.payload.raw_path,
            cmd.payload.selected,
        )?)
    }

    fn get_settings(&self) -> ControlPlaneResult<AppSettings> {
        let store = self.open_store()?;
        Ok(store.get_app_settings()?)
    }

    fn update_settings(
        &self,
        cmd: CommandEnvelope<AppSettings>,
    ) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let store = self.open_store()?;
        store.update_app_settings(&cmd.payload)?;
        Ok(CommitReceipt {
            entity_id: "app_settings".to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    fn promote_wwsd(
        &self,
        cmd: CommandEnvelope<PromoteWwsd>,
    ) -> ControlPlaneResult<WwsdPromoteOutcome> {
        Ok(promote_to_wwsd_at(
            &cmd.payload.target_path,
            &cmd.payload.entry,
        )?)
    }

    fn get_phase_logs(
        &self,
        code: &TaskCode,
        run_id: &str,
    ) -> ControlPlaneResult<Vec<PhaseLogRecord>> {
        let store = self.open_store()?;
        let logs = store
            .query_task_phase_logs_by_run(code.as_str(), run_id)?
            .ok_or_else(|| ControlPlaneError::NotFound {
                entity: "run",
                id: format!("{}:{}", code.as_str(), run_id),
            })?;
        Ok(logs)
    }

    fn get_finops_overview(&self) -> ControlPlaneResult<FinOpsOverview> {
        let store = self.open_store()?;
        Ok(store.query_finops_overview()?)
    }

    fn list_existing_index_tasks(&self) -> ControlPlaneResult<Vec<TaskEntry>> {
        let path = self.index_path();
        match TaskQueue::load_existing_index(&path) {
            Ok(tasks) => Ok(tasks),
            Err(OrchestratorError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Err(ControlPlaneError::NotFound {
                    entity: "index",
                    id: path.display().to_string(),
                })
            }
            Err(err) => Err(ControlPlaneError::Orchestrator(err)),
        }
    }

    fn unresolved_dependencies(&self, entry: &TaskEntry, all_tasks: &[TaskEntry]) -> Vec<String> {
        TaskQueue::get_unresolved_dependencies(entry, all_tasks, Some(&self.active_dir))
    }

    fn is_dependency_satisfied(&self, dep_code: &str, all_tasks: &[TaskEntry]) -> bool {
        TaskQueue::is_task_dependency_satisfied(dep_code, all_tasks, Some(&self.active_dir))
    }

    fn enqueue_execution_queue(
        &self,
        cmd: CommandEnvelope<EnqueueTask>,
    ) -> ControlPlaneResult<CommitReceipt> {
        if let Some(replayed) =
            self.check_command_replay::<CommitReceipt>(cmd.command_id.as_deref())?
        {
            return Ok(replayed);
        }
        let now_iso = self.clock.now_iso8601();
        let store = self.open_store()?;
        store.enqueue_task_for_repo(
            cmd.payload.task_code.as_str(),
            cmd.payload.repo_id.as_deref(),
        )?;
        let receipt = CommitReceipt {
            entity_id: cmd.payload.task_code.as_str().to_string(),
            committed_at: now_iso.clone(),
            version: None,
        };
        self.record_command_receipt(
            cmd.command_id.as_deref(),
            &receipt.entity_id,
            &receipt,
            &now_iso,
        );
        Ok(receipt)
    }

    fn list_pending_execution_candidates(
        &self,
    ) -> ControlPlaneResult<Vec<(String, Option<String>)>> {
        let store = self.open_store()?;
        Ok(store.queued_tasks_with_repos()?)
    }

    fn mutate_task_index(
        &self,
        cmd: CommandEnvelope<TaskIndexMutation>,
    ) -> ControlPlaneResult<CommitReceipt> {
        if let Some(replayed) =
            self.check_command_replay::<CommitReceipt>(cmd.command_id.as_deref())?
        {
            return Ok(replayed);
        }
        let now_iso = self.clock.now_iso8601();
        let index_path = self.index_path();
        let entity_id = match cmd.payload {
            TaskIndexMutation::RecordLaunched {
                task_code,
                pid,
                started_at,
            } => {
                TaskQueue::record_task_launched(
                    &index_path,
                    &task_code,
                    pid,
                    started_at.as_deref(),
                )?;
                if let Some(ref ts) = started_at {
                    if let Some(store) = self.configured_store() {
                        let _ = store.record_task_started_at(task_code.as_str(), ts);
                    }
                }
                task_code.as_str().to_string()
            }
            TaskIndexMutation::ClearStalePid {
                task_code,
                expected_pid,
            } => {
                TaskQueue::clear_stale_task_pid(&index_path, &task_code, expected_pid)?;
                task_code.as_str().to_string()
            }
            TaskIndexMutation::SetExecutionState {
                task_code,
                status,
                paused,
                pid,
            } => {
                TaskQueue::update_task_execution_state(
                    &index_path,
                    &task_code,
                    status,
                    paused,
                    pid,
                )?;
                task_code.as_str().to_string()
            }
            TaskIndexMutation::ClearPaused { task_code } => {
                TaskQueue::clear_task_paused(&index_path, &task_code)?;
                task_code.as_str().to_string()
            }
            TaskIndexMutation::RecordStartedAt {
                task_code,
                started_at,
            } => {
                if index_path.is_file() {
                    TaskQueue::update_index(&index_path, |live_tasks| {
                        if let Some(t) = live_tasks.iter_mut().find(|t| t.code == task_code) {
                            if t.started_at.is_none() {
                                t.started_at = Some(started_at.clone());
                            }
                        }
                        Ok(())
                    })?;
                }
                if let Some(store) = self.configured_store() {
                    let _ = store.record_task_started_at(task_code.as_str(), &started_at);
                }
                task_code.as_str().to_string()
            }
            TaskIndexMutation::RemoveFromIndex { task_code } => {
                TaskQueue::update_index(&index_path, |tasks| {
                    tasks.retain(|t| t.code != task_code);
                    Ok(())
                })?;
                task_code.as_str().to_string()
            }
            TaskIndexMutation::UpsertIfMissing { entry } => {
                let code = entry.code.as_str().to_string();
                TaskQueue::update_index(&index_path, |tasks| {
                    if !tasks.iter().any(|t| t.code == entry.code) {
                        tasks.push((*entry).clone());
                    }
                    Ok(())
                })?;
                code
            }
            TaskIndexMutation::ApplyPatches {
                remove_codes,
                patches,
            } => {
                let remove_set: std::collections::HashSet<TaskCode> =
                    remove_codes.into_iter().collect();
                let mut patch_map: std::collections::HashMap<TaskCode, ExecutionIndexPatch> =
                    std::collections::HashMap::with_capacity(patches.len());
                for p in patches {
                    if p.clear_wait_artifacts {
                        if let Some(task_dir) = FlowEngine::find_task_dir(
                            &self.active_dir,
                            &FlowEngine::normalize_code(p.task_code.as_str()),
                        ) {
                            TaskQueue::clear_task_wait_artifacts(&task_dir);
                        }
                    }
                    patch_map.insert(p.task_code.clone(), p);
                }
                TaskQueue::update_index(&index_path, |live_tasks| {
                    if !remove_set.is_empty() {
                        live_tasks.retain(|t| !remove_set.contains(&t.code));
                    }
                    for live in live_tasks.iter_mut() {
                        if let Some(patch) = patch_map.get(&live.code) {
                            if let Some(status) = patch.status {
                                live.status = status;
                            }
                            if let Some(paused) = patch.paused {
                                live.paused = paused;
                            }
                            if let Some(pid) = patch.pid {
                                live.pid = pid;
                            }
                            if patch.clear_user_input {
                                live.user_input = None;
                            }
                            if let Some(ref ui) = patch.set_user_input {
                                live.user_input = ui.clone();
                            }
                            if live.started_at.is_none() {
                                if let Some(ref ts) = patch.started_at {
                                    live.started_at = Some(ts.clone());
                                }
                            }
                            if let Some((archived, ref archived_at)) = patch.archived {
                                live.archived = archived;
                                live.archived_at = archived_at.clone();
                            }
                            if let Some(ref ts) = patch.last_updated {
                                live.last_updated = ts.clone();
                            }
                        }
                    }
                    Ok(())
                })?;
                "batch".to_string()
            }
            TaskIndexMutation::RecordHighWater { max_code } => {
                TaskQueue::record_high_water_code(&self.active_dir, max_code)?;
                format!("T{max_code}")
            }
            TaskIndexMutation::ScrubCompletedWaitState { task_code } => {
                if let Some(task_dir) = FlowEngine::find_task_dir(
                    &self.active_dir,
                    &FlowEngine::normalize_code(task_code.as_str()),
                ) {
                    TaskQueue::update_index(&index_path, |tasks| {
                        if let Some(entry) = tasks.iter_mut().find(|t| t.code == task_code) {
                            TaskQueue::scrub_residual_wait_state_on_completed(entry, &task_dir);
                        }
                        Ok(())
                    })?;
                }
                task_code.as_str().to_string()
            }
        };
        let receipt = CommitReceipt {
            entity_id,
            committed_at: now_iso.clone(),
            version: None,
        };
        self.record_command_receipt(
            cmd.command_id.as_deref(),
            &receipt.entity_id,
            &receipt,
            &now_iso,
        );
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::FixedClock;
    use std::sync::Mutex;

    fn test_plane(tmp: &tempfile::TempDir) -> LocalControlPlane {
        let active_dir = tmp.path().join("log");
        std::fs::create_dir_all(&active_dir).unwrap();
        let db_path = tmp.path().join("dusky.db");
        LocalControlPlane::with_clock(
            tmp.path(),
            active_dir,
            Some(db_path),
            Arc::new(FixedClock::new("2026-12-29T12:00:00Z")),
        )
    }

    #[test]
    fn test_local_control_plane_task_lifecycle_and_stage_identification() {
        let tmp = tempfile::tempdir().unwrap();
        let plane = test_plane(&tmp);

        assert_eq!(plane.next_task_code().unwrap().as_str(), "T1");

        let created = plane
            .submit_task(CommandEnvelope::local(SubmitTask {
                slug: "extract-control-plane".to_string(),
                title: Some("Extract Control Plane".to_string()),
                priority: Some("HIGH".to_string()),
                ..Default::default()
            }))
            .unwrap();
        assert_eq!(created.code.as_str(), "T1");
        assert_eq!(plane.next_task_code().unwrap().as_str(), "T2");

        let listed = plane.list_tasks(&TaskFilter::default()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].code.as_str(), "T1");

        let pending = plane.list_pending_flow_codes().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].as_str(), "T1");

        let decision = plane.identify_next_stage(&created.code).unwrap();
        assert_eq!(decision.next_stage, Some(StageKind::Requirement));
        assert!(decision.eligible);
        assert!(decision.hold_reason.is_none());

        plane
            .pause_task(CommandEnvelope::local(created.code.clone()))
            .unwrap();
        let paused = plane.identify_next_stage(&created.code).unwrap();
        assert!(!paused.eligible);
        assert_eq!(paused.hold_reason.as_deref(), Some("Task is paused"));

        plane
            .resume_task(CommandEnvelope::local(created.code.clone()))
            .unwrap();
        let resumed = plane.identify_next_stage(&created.code).unwrap();
        assert!(resumed.eligible);
    }

    #[test]
    fn test_local_control_plane_settings_commentary_override_and_clarification() {
        let tmp = tempfile::tempdir().unwrap();
        let plane = test_plane(&tmp);

        let created = plane
            .submit_task(CommandEnvelope::local(SubmitTask {
                slug: "clarification-test".to_string(),
                ..Default::default()
            }))
            .unwrap();

        let mut settings = plane.get_settings().unwrap();
        settings.parallelism = 3;
        plane
            .update_settings(CommandEnvelope::local(settings))
            .unwrap();
        assert_eq!(plane.get_settings().unwrap().parallelism, 3);

        plane
            .add_commentary(CommandEnvelope::local(AddCommentary {
                task_code: created.code.clone(),
                target_phase: "implement".to_string(),
                commentary: "Keep trait coarse-grained".to_string(),
                author: "operator".to_string(),
            }))
            .unwrap();

        plane
            .override_gate(CommandEnvelope::local(GateOverride {
                task_code: created.code.clone(),
                stage: StageKind::Review,
                verdict: "pass".to_string(),
                reason: Some("Manual sign-off".to_string()),
                reviewer: "operator".to_string(),
            }))
            .unwrap();

        let err = plane
            .answer_clarification(CommandEnvelope::local(ClarificationAnswer {
                task_code: created.code.clone(),
                answer: "   ".to_string(),
            }))
            .unwrap_err();
        assert!(matches!(err, ControlPlaneError::InvalidInput(_)));

        plane
            .answer_clarification(CommandEnvelope::local(ClarificationAnswer {
                task_code: created.code.clone(),
                answer: "Use Option A".to_string(),
            }))
            .unwrap();
        let answer_file = plane
            .active_dir()
            .join("T1-clarification-test")
            .join(".user_input_answer");
        assert_eq!(
            std::fs::read_to_string(answer_file).unwrap(),
            "Use Option A"
        );

        let finops = plane.get_finops_overview().unwrap();
        assert_eq!(finops.total_tokens, 0);
    }

    struct InMemoryMockControlPlane {
        codes: Mutex<Vec<TaskCode>>,
    }

    impl TaskControlPlane for InMemoryMockControlPlane {
        fn submit_task(&self, cmd: CommandEnvelope<SubmitTask>) -> ControlPlaneResult<TaskEntry> {
            let mut guard = self.codes.lock().unwrap();
            let code = TaskCode::new(format!("T{}", guard.len() + 1))?;
            guard.push(code.clone());
            let title = cmd
                .payload
                .title
                .unwrap_or_else(|| cmd.payload.slug.clone());
            Ok(TaskEntry {
                code,
                slug: cmd.payload.slug,
                title,
                description: cmd.payload.description,
                status: TaskStatus::Pending,
                priority: "MEDIUM".to_string(),
                created: "2026-12-29T12:00:00Z".to_string(),
                last_updated: "2026-12-29T12:00:00Z".to_string(),
                commit: None,
                user_input: None,
                archived: false,
                paused: false,
                pid: None,
                deleted_at: None,
                archived_at: None,
                cli_override: None,
                target_repos: Vec::new(),
                blocked_by: Vec::new(),
                mode: None,
                worktree_name: None,
                worktree_path: None,
                worktree_key: None,
                branch: None,
                rebase_on_complete: None,
                merge_on_complete: None,
                merged_at: None,
                started_at: None,
            })
        }

        fn list_tasks(&self, _filter: &TaskFilter) -> ControlPlaneResult<Vec<TaskEntry>> {
            Ok(Vec::new())
        }

        fn list_pending_flow_codes(&self) -> ControlPlaneResult<Vec<TaskCode>> {
            Ok(self.codes.lock().unwrap().clone())
        }

        fn get_task_detail(&self, code: &TaskCode) -> ControlPlaneResult<TaskDetail> {
            Err(ControlPlaneError::NotFound {
                entity: "task",
                id: code.as_str().to_string(),
            })
        }

        fn identify_next_stage(&self, code: &TaskCode) -> ControlPlaneResult<StageDecision> {
            Ok(StageDecision {
                task_code: code.clone(),
                next_stage: Some(StageKind::Requirement),
                eligible: true,
                hold_reason: None,
            })
        }

        fn next_task_code(&self) -> ControlPlaneResult<TaskCode> {
            let len = self.codes.lock().unwrap().len();
            Ok(TaskCode::new(format!("T{}", len + 1))?)
        }

        fn delete_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn restore_task(
            &self,
            cmd: CommandEnvelope<TaskCode>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn start_task(&self, cmd: CommandEnvelope<StartTask>) -> ControlPlaneResult<StartOutcome> {
            Ok(StartOutcome {
                task_code: cmd.payload.task_code.clone(),
                status: TaskStatus::Backlog,
                unresolved_dependencies: Vec::new(),
                receipt: CommitReceipt {
                    entity_id: cmd.payload.task_code.as_str().to_string(),
                    committed_at: "2026-12-29T12:00:00Z".to_string(),
                    version: None,
                },
            })
        }

        fn rerun_stage(
            &self,
            cmd: CommandEnvelope<RerunStage>,
        ) -> ControlPlaneResult<RerunOutcome> {
            Ok(RerunOutcome {
                task_code: cmd.payload.task_code.clone(),
                stage: cmd.payload.stage,
                reset_phases: vec![cmd.payload.stage.as_str().to_string()],
                receipt: CommitReceipt {
                    entity_id: cmd.payload.task_code.as_str().to_string(),
                    committed_at: "2026-12-29T12:00:00Z".to_string(),
                    version: None,
                },
            })
        }

        fn pause_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn resume_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn add_commentary(
            &self,
            cmd: CommandEnvelope<AddCommentary>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.task_code.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn override_gate(
            &self,
            cmd: CommandEnvelope<GateOverride>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.task_code.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn answer_clarification(
            &self,
            cmd: CommandEnvelope<ClarificationAnswer>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.task_code.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn list_projects(&self) -> ControlPlaneResult<Vec<RepositoryRecord>> {
            Ok(Vec::new())
        }

        fn register_project(
            &self,
            _cmd: CommandEnvelope<RegisterProject>,
        ) -> ControlPlaneResult<RepositoryRecord> {
            Err(ControlPlaneError::Unavailable("mock".to_string()))
        }

        fn get_settings(&self) -> ControlPlaneResult<AppSettings> {
            Ok(AppSettings::default())
        }

        fn update_settings(
            &self,
            _cmd: CommandEnvelope<AppSettings>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: "app_settings".to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn promote_wwsd(
            &self,
            _cmd: CommandEnvelope<PromoteWwsd>,
        ) -> ControlPlaneResult<WwsdPromoteOutcome> {
            Err(ControlPlaneError::Unavailable("mock".to_string()))
        }

        fn get_phase_logs(
            &self,
            code: &TaskCode,
            run_id: &str,
        ) -> ControlPlaneResult<Vec<PhaseLogRecord>> {
            Err(ControlPlaneError::NotFound {
                entity: "run",
                id: format!("{}:{}", code.as_str(), run_id),
            })
        }

        fn get_finops_overview(&self) -> ControlPlaneResult<FinOpsOverview> {
            Err(ControlPlaneError::Unavailable("mock".to_string()))
        }

        fn list_existing_index_tasks(&self) -> ControlPlaneResult<Vec<TaskEntry>> {
            Ok(Vec::new())
        }

        fn unresolved_dependencies(
            &self,
            _entry: &TaskEntry,
            _all_tasks: &[TaskEntry],
        ) -> Vec<String> {
            Vec::new()
        }

        fn is_dependency_satisfied(&self, _dep_code: &str, _all_tasks: &[TaskEntry]) -> bool {
            true
        }

        fn enqueue_execution_queue(
            &self,
            cmd: CommandEnvelope<EnqueueTask>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: cmd.payload.task_code.as_str().to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }

        fn list_pending_execution_candidates(
            &self,
        ) -> ControlPlaneResult<Vec<(String, Option<String>)>> {
            Ok(Vec::new())
        }

        fn mutate_task_index(
            &self,
            _cmd: CommandEnvelope<TaskIndexMutation>,
        ) -> ControlPlaneResult<CommitReceipt> {
            Ok(CommitReceipt {
                entity_id: "index".to_string(),
                committed_at: "2026-12-29T12:00:00Z".to_string(),
                version: None,
            })
        }
    }

    #[test]
    fn test_task_control_plane_trait_object_decouples_callers() {
        let plane: Arc<dyn TaskControlPlane> = Arc::new(InMemoryMockControlPlane {
            codes: Mutex::new(Vec::new()),
        });
        let entry = plane
            .submit_task(
                CommandEnvelope::local(SubmitTask {
                    slug: "mock-task".to_string(),
                    ..Default::default()
                })
                .with_idempotency("cmd-1", Some(0))
                .with_actor("cli"),
            )
            .unwrap();
        assert_eq!(entry.code.as_str(), "T1");
        assert_eq!(plane.list_pending_flow_codes().unwrap().len(), 1);
        assert_eq!(plane.next_task_code().unwrap().as_str(), "T2");
        let start = plane
            .start_task(CommandEnvelope::local(StartTask {
                task_code: entry.code.clone(),
                queue_dependencies: false,
            }))
            .unwrap();
        assert_eq!(start.status, TaskStatus::Backlog);
        let rerun = plane
            .rerun_stage(CommandEnvelope::local(RerunStage {
                task_code: entry.code,
                stage: StageKind::Design,
                operator: "operator".to_string(),
                reason: Some("retry".to_string()),
            }))
            .unwrap();
        assert_eq!(rerun.stage, StageKind::Design);
    }

    #[test]
    fn test_local_control_plane_start_task_and_rerun_stage() {
        let tmp = tempfile::tempdir().unwrap();
        let plane = test_plane(&tmp);

        let created = plane
            .submit_task(CommandEnvelope::local(SubmitTask {
                slug: "start-and-rerun".to_string(),
                initial_status: Some(TaskStatus::TaskCreated),
                paused: Some(true),
                ..Default::default()
            }))
            .unwrap();
        assert_eq!(created.status, TaskStatus::TaskCreated);
        assert!(created.paused);

        let started = plane
            .start_task(CommandEnvelope::local(StartTask {
                task_code: created.code.clone(),
                queue_dependencies: false,
            }))
            .unwrap();
        assert_eq!(started.status, TaskStatus::Backlog);
        let detail = plane.get_task_detail(&created.code).unwrap();
        assert_eq!(detail.entry.status, TaskStatus::Backlog);
        assert!(!detail.entry.paused);

        let task_dir = plane.active_dir().join("T1-start-and-rerun");
        let status_log_path = task_dir.join("status.log");
        let mut log = StatusLog::load_from_file(&status_log_path).unwrap();
        log.set_stage_status(StageKind::Requirement, "complete", None, None, None);
        log.set_stage_status(StageKind::Design, "complete", None, None, None);
        log.set_stage_status(StageKind::Implement, "complete", None, None, None);
        log.save_to_file(&status_log_path).unwrap();

        let invalid = plane
            .rerun_stage(CommandEnvelope::local(RerunStage {
                task_code: created.code.clone(),
                stage: StageKind::Task,
                operator: "tester".to_string(),
                reason: None,
            }))
            .unwrap_err();
        assert!(matches!(invalid, ControlPlaneError::InvalidInput(_)));

        let rerun = plane
            .rerun_stage(CommandEnvelope::local(RerunStage {
                task_code: created.code.clone(),
                stage: StageKind::Design,
                operator: "tester".to_string(),
                reason: Some("revisit architecture".to_string()),
            }))
            .unwrap();
        assert_eq!(rerun.stage, StageKind::Design);
        assert!(rerun.reset_phases.iter().any(|p| p == "design"));
        assert!(rerun.reset_phases.iter().any(|p| p == "implement"));

        let after_detail = plane.get_task_detail(&created.code).unwrap();
        assert_eq!(after_detail.entry.status, TaskStatus::TaskStarted);
        assert!(!after_detail.entry.paused);
        let commentary = std::fs::read_to_string(task_dir.join("commentary.md")).unwrap();
        assert!(commentary.contains("revisit architecture"));
    }

    #[test]
    fn test_t17_command_id_replay_on_submit_and_start() {
        let tmp = tempfile::tempdir().unwrap();
        let plane = test_plane(&tmp);

        let submit_cmd = CommandEnvelope::local(SubmitTask {
            slug: "idempotent-task".to_string(),
            title: Some("Idempotent Task".to_string()),
            priority: Some("HIGH".to_string()),
            ..Default::default()
        })
        .with_idempotency("cmd-submit-001", None);
        let first = plane.submit_task(submit_cmd.clone()).unwrap();
        let replayed = plane.submit_task(submit_cmd).unwrap();
        assert_eq!(first.code, replayed.code);
        assert_eq!(first.slug, replayed.slug);
        assert_eq!(
            plane.list_tasks(&TaskFilter::default()).unwrap().len(),
            1,
            "replaying submit_task with the same command_id must not mint a second task"
        );

        let start_cmd = CommandEnvelope::local(StartTask {
            task_code: first.code.clone(),
            queue_dependencies: false,
        })
        .with_idempotency("cmd-start-001", None);
        let started_first = plane.start_task(start_cmd.clone()).unwrap();
        let started_replayed = plane.start_task(start_cmd).unwrap();
        assert_eq!(started_first, started_replayed);
    }

    #[test]
    fn test_t17_expected_version_conflict_on_start() {
        let tmp = tempfile::tempdir().unwrap();
        let plane = test_plane(&tmp);

        let created = plane
            .submit_task(CommandEnvelope::local(SubmitTask {
                slug: "conflict-check".to_string(),
                title: Some("Conflict Check".to_string()),
                ..Default::default()
            }))
            .unwrap();

        let err = plane
            .start_task(
                CommandEnvelope::local(StartTask {
                    task_code: created.code.clone(),
                    queue_dependencies: false,
                })
                .with_idempotency("cmd-start-stale", Some(999_999)),
            )
            .unwrap_err();
        assert!(
            matches!(err, ControlPlaneError::Conflict(_)),
            "stale expected_version must return ControlPlaneError::Conflict, got: {err:?}"
        );

        let ok = plane
            .start_task(
                CommandEnvelope::local(StartTask {
                    task_code: created.code,
                    queue_dependencies: false,
                })
                .with_idempotency("cmd-start-fresh", None),
            )
            .unwrap();
        assert_eq!(ok.status, TaskStatus::Backlog);
    }

    #[test]
    fn test_t18_command_id_replay_on_enqueue_execution_queue() {
        let tmp = tempfile::tempdir().unwrap();
        let plane = test_plane(&tmp);

        let created = plane
            .submit_task(CommandEnvelope::local(SubmitTask {
                slug: "enqueue-replay".to_string(),
                title: Some("Enqueue Replay".to_string()),
                ..Default::default()
            }))
            .unwrap();

        let cmd = CommandEnvelope::local(EnqueueTask {
            task_code: created.code.clone(),
            repo_id: None,
        })
        .with_idempotency("cmd-enqueue-001", None);

        let first = plane.enqueue_execution_queue(cmd.clone()).unwrap();
        let replayed = plane.enqueue_execution_queue(cmd).unwrap();
        assert_eq!(first, replayed);
        assert_eq!(first.entity_id, created.code.as_str());

        let candidates = plane.list_pending_execution_candidates().unwrap();
        assert_eq!(
            candidates.len(),
            1,
            "replaying enqueue_execution_queue with the same command_id must not duplicate queue rows"
        );
        assert_eq!(candidates[0].0, created.code.as_str());
    }
}
