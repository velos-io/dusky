use crate::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use crate::slot::ExecutionSlotInfo;
use crate::status_log::StatusLog;
use crate::wwsd::WwsdEntry;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct BoardReconcileInput {
    pub sync_db: bool,
    pub slot_occupancy: Vec<ExecutionSlotInfo>,
    pub task_dirs: HashMap<String, PathBuf>,
}

#[derive(Debug, Clone)]
pub struct BoardReconcileOutput {
    pub entries: Vec<TaskEntry>,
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
