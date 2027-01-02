use crate::control_plane::{
    CommandEnvelope, CommitReceipt, ControlPlaneResult, EnqueueTask, ExecutionIndexPatch,
    LocalControlPlane, StartOutcome, StartTask, TaskControlPlane, TaskFilter, TaskIndexMutation,
};
use crate::db::SqliteStore;
use crate::model::{TaskCode, TaskEntry, TaskStatus};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone)]
pub struct ExecutionOrchestrator {
    control_plane: Arc<dyn TaskControlPlane>,
}

impl ExecutionOrchestrator {
    pub fn from_control_plane(control_plane: Arc<dyn TaskControlPlane>) -> Self {
        Self { control_plane }
    }

    pub fn dirs_match(a: &Path, b: &Path) -> bool {
        let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
        let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
        ca == cb
    }

    pub fn resolve_scoped(
        injected: Option<&Arc<dyn TaskControlPlane>>,
        serve_active_dir: Option<&Path>,
        target_dir: &Path,
        db: Option<&SqliteStore>,
    ) -> Self {
        match (injected, serve_active_dir) {
            (Some(cp), Some(serve_dir)) if Self::dirs_match(serve_dir, target_dir) => {
                Self::from_control_plane(Arc::clone(cp))
            }
            _ => Self::for_dir(target_dir, db),
        }
    }

    pub fn scoped_control_plane<'a>(
        injected: Option<&'a Arc<dyn TaskControlPlane>>,
        serve_active_dir: Option<&Path>,
        target_dir: &Path,
    ) -> Option<&'a Arc<dyn TaskControlPlane>> {
        match (injected, serve_active_dir) {
            (Some(cp), Some(serve_dir)) if Self::dirs_match(serve_dir, target_dir) => Some(cp),
            _ => None,
        }
    }

    pub fn for_request_context(
        control_plane: Option<&Arc<dyn TaskControlPlane>>,
        context_dir: &Path,
        db: Option<&SqliteStore>,
    ) -> Self {
        Self::resolve_scoped(control_plane, Some(context_dir), context_dir, db)
    }

    #[allow(dead_code)]
    #[deprecated(note = "use resolve_scoped or for_request_context in server")]
    pub fn resolve(
        control_plane: Option<&Arc<dyn TaskControlPlane>>,
        active_dir: &Path,
        db: Option<&SqliteStore>,
    ) -> Self {
        Self::resolve_scoped(control_plane, Some(active_dir), active_dir, db)
    }

    pub fn resolve_for_index(
        control_plane: Option<&Arc<dyn TaskControlPlane>>,
        index_path: &Path,
    ) -> Self {
        match control_plane {
            Some(cp) => Self::from_control_plane(Arc::clone(cp)),
            None => Self::for_index_path(index_path),
        }
    }

    pub fn for_dir(active_dir: &Path, db: Option<&SqliteStore>) -> Self {
        let cp: Arc<dyn TaskControlPlane> = Arc::new(LocalControlPlane::with_store(
            active_dir.to_path_buf(),
            active_dir.to_path_buf(),
            db.cloned(),
            None,
        ));
        Self { control_plane: cp }
    }

    pub fn for_index_path(index_path: &Path) -> Self {
        let active_dir = index_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let cp: Arc<dyn TaskControlPlane> = Arc::new(
            LocalControlPlane::new(active_dir.clone(), active_dir, None)
                .with_index_path(index_path.to_path_buf()),
        );
        Self { control_plane: cp }
    }

    pub fn control_plane(&self) -> &Arc<dyn TaskControlPlane> {
        &self.control_plane
    }

    pub fn load_all_tasks(&self) -> ControlPlaneResult<Vec<TaskEntry>> {
        self.control_plane.list_tasks(&TaskFilter {
            include_archived: true,
            include_deleted: true,
            status: None,
        })
    }

    pub fn load_existing_tasks(&self) -> ControlPlaneResult<Vec<TaskEntry>> {
        self.control_plane.list_existing_index_tasks()
    }

    pub fn unresolved_dependencies(
        &self,
        entry: &TaskEntry,
        all_tasks: &[TaskEntry],
    ) -> Vec<String> {
        self.control_plane.unresolved_dependencies(entry, all_tasks)
    }

    pub fn is_dependency_satisfied(&self, dep_code: &str, all_tasks: &[TaskEntry]) -> bool {
        self.control_plane
            .is_dependency_satisfied(dep_code, all_tasks)
    }

    pub fn is_entry_prerequisite_satisfied(&self, entry: &TaskEntry) -> bool {
        self.control_plane.is_entry_prerequisite_satisfied(entry)
    }

    pub fn enqueue_task(
        &self,
        task_code: TaskCode,
        repo_id: Option<String>,
    ) -> ControlPlaneResult<()> {
        self.enqueue_task_with_idempotency(task_code, repo_id, None)
            .map(|_| ())
    }

    pub fn enqueue_task_with_idempotency(
        &self,
        task_code: TaskCode,
        repo_id: Option<String>,
        command_id: Option<String>,
    ) -> ControlPlaneResult<CommitReceipt> {
        let mut env = CommandEnvelope::local(EnqueueTask { task_code, repo_id });
        if let Some(id) = command_id {
            env = env.with_idempotency(id, None);
        }
        self.control_plane.enqueue_execution_queue(env)
    }

    pub fn start_task(
        &self,
        task_code: TaskCode,
        queue_dependencies: bool,
    ) -> ControlPlaneResult<StartOutcome> {
        self.control_plane
            .start_task(CommandEnvelope::local(StartTask {
                task_code,
                queue_dependencies,
            }))
    }

    pub fn pause_task(&self, task_code: TaskCode) -> ControlPlaneResult<CommitReceipt> {
        self.control_plane
            .pause_task(CommandEnvelope::local(task_code))
    }

    pub fn record_launched(
        &self,
        task_code: TaskCode,
        pid: Option<u32>,
        started_at: Option<String>,
    ) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::RecordLaunched {
                task_code,
                pid,
                started_at,
            }))
            .map(|_| ())
    }

    pub fn clear_stale_pid(
        &self,
        task_code: TaskCode,
        expected_pid: u32,
    ) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::ClearStalePid {
                task_code,
                expected_pid,
            }))
            .map(|_| ())
    }

    pub fn set_execution_state(
        &self,
        task_code: TaskCode,
        status: Option<TaskStatus>,
        paused: Option<bool>,
        pid: Option<u32>,
    ) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(
                TaskIndexMutation::SetExecutionState {
                    task_code,
                    status,
                    paused,
                    pid,
                },
            ))
            .map(|_| ())
    }

    pub fn clear_paused(&self, task_code: TaskCode) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::ClearPaused {
                task_code,
            }))
            .map(|_| ())
    }

    pub fn record_started_at(
        &self,
        task_code: TaskCode,
        started_at: String,
    ) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::RecordStartedAt {
                task_code,
                started_at,
            }))
            .map(|_| ())
    }

    pub fn remove_from_index(&self, task_code: TaskCode) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::RemoveFromIndex {
                task_code,
            }))
            .map(|_| ())
    }

    pub fn upsert_if_missing(&self, entry: TaskEntry) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::UpsertIfMissing {
                entry: Box::new(entry),
            }))
            .map(|_| ())
    }

    pub fn apply_patches(
        &self,
        remove_codes: Vec<TaskCode>,
        patches: Vec<ExecutionIndexPatch>,
    ) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::ApplyPatches {
                remove_codes,
                patches,
            }))
            .map(|_| ())
    }

    pub fn record_high_water(&self, max_code: u32) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(TaskIndexMutation::RecordHighWater {
                max_code,
            }))
            .map(|_| ())
    }

    pub fn scrub_completed_wait_state(&self, task_code: TaskCode) -> ControlPlaneResult<()> {
        self.control_plane
            .mutate_task_index(CommandEnvelope::local(
                TaskIndexMutation::ScrubCompletedWaitState { task_code },
            ))
            .map(|_| ())
    }
}
