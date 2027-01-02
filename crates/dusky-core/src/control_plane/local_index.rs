use crate::error::OrchestratorError;
use crate::flow::FlowEngine;
use crate::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use crate::queue::TaskQueue;
use crate::status_log::StatusLog;
use std::collections::{HashMap, HashSet};

use super::envelope::CommandEnvelope;
use super::error::{ControlPlaneError, ControlPlaneResult};
use super::local::LocalControlPlane;
use super::types::{
    BoardReconcileInput, BoardReconcileOutput, CommitReceipt, EnqueueTask, ExecutionIndexPatch,
    TaskIndexMutation,
};

impl LocalControlPlane {
    pub(super) fn list_existing_index_tasks_local(&self) -> ControlPlaneResult<Vec<TaskEntry>> {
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

    pub(super) fn unresolved_dependencies_local(
        &self,
        entry: &TaskEntry,
        all_tasks: &[TaskEntry],
    ) -> Vec<String> {
        TaskQueue::get_unresolved_dependencies(entry, all_tasks, Some(&self.active_dir))
    }

    pub(super) fn is_dependency_satisfied_local(
        &self,
        dep_code: &str,
        all_tasks: &[TaskEntry],
    ) -> bool {
        TaskQueue::is_task_dependency_satisfied(dep_code, all_tasks, Some(&self.active_dir))
    }

    pub(super) fn is_entry_prerequisite_satisfied_local(&self, entry: &TaskEntry) -> bool {
        TaskQueue::is_entry_prerequisite_satisfied(entry)
    }

    pub(super) fn reconcile_board_index_local(
        &self,
        input: &BoardReconcileInput,
    ) -> ControlPlaneResult<BoardReconcileOutput> {
        let mut tasks = TaskQueue::load_index(&self.index_path())?;
        let configured_store = if input.sync_db {
            self.configured_store()
        } else {
            None
        };
        if let Some(ref store) = configured_store {
            store.import_tasks(&tasks)?;
        }

        let mut index_changed = false;
        let mut patches: HashMap<TaskCode, ExecutionIndexPatch> = HashMap::new();
        let mut removed_bin_codes: HashSet<TaskCode> = HashSet::new();

        for t in tasks.iter_mut() {
            let orig_status = t.status;
            let orig_paused = t.paused;
            let orig_pid = t.pid;
            let orig_started_at = t.started_at.clone();
            let code_str = t.code.as_str();
            let active_slot = input
                .slot_occupancy
                .iter()
                .find(|s| s.task_code == code_str && crate::slot::is_pid_alive(s.pid));
            let is_slot_active = active_slot.is_some();

            let skip_status_log = t.status.lifecycle() == TaskStatus::Completed
                && !is_slot_active
                && t.pid.is_none()
                && t.user_input.is_none();

            if !skip_status_log {
                if let Some(task_dir) = input.task_dirs.get(&code_str.to_ascii_uppercase()) {
                    let status_log_path = task_dir.join("status.log");
                    if status_log_path.is_file() {
                        if let Ok(log) = StatusLog::load_from_file(&status_log_path) {
                            if !t.status.is_detailed()
                                || log.get_stage_status(StageKind::Commit) == "complete"
                            {
                                let commit_st = log.get_stage_status(StageKind::Commit);
                                let review_st = log.get_stage_status(StageKind::Review);
                                let review_vd = log.get_stage_verdict(StageKind::Review);

                                if commit_st == "complete" {
                                    let before_user_input = t.user_input.clone();
                                    let had_wait_file = task_dir.join(".waiting-answer").is_file();
                                    if t.status.lifecycle() != TaskStatus::Completed {
                                        t.status = TaskStatus::Completed;
                                        t.paused = false;
                                        t.pid = None;
                                        index_changed = true;
                                    }
                                    if t.user_input.is_some() || had_wait_file {
                                        t.user_input = None;
                                        let _ =
                                            self.mutate_task_index_local(CommandEnvelope::local(
                                                TaskIndexMutation::ScrubCompletedWaitState {
                                                    task_code: t.code.clone(),
                                                },
                                            ));
                                    }
                                    if (t.user_input != before_user_input || had_wait_file)
                                        && t.status.lifecycle() == TaskStatus::Completed
                                    {
                                        index_changed = true;
                                    }
                                } else if !is_slot_active
                                    && StatusLog::ALL_STAGES
                                        .iter()
                                        .any(|stage| log.get_stage_status(*stage) == "failed")
                                {
                                    if t.status.lifecycle() != TaskStatus::Failed {
                                        t.status = TaskStatus::Failed;
                                        t.paused = true;
                                        index_changed = true;
                                    }
                                } else if review_st == "complete" && review_vd == Some("pass") {
                                    if t.status.lifecycle() != TaskStatus::ReviewDone
                                        && t.status.lifecycle() != TaskStatus::Completed
                                    {
                                        t.status = TaskStatus::ReviewDone;
                                        index_changed = true;
                                    }
                                } else if is_slot_active
                                    && (t.status.lifecycle() != TaskStatus::TaskStarted || t.paused)
                                {
                                    t.status = TaskStatus::TaskStarted;
                                    t.paused = false;
                                    index_changed = true;
                                }
                            }
                        }
                    }
                }
            }

            if let Some(s) = active_slot {
                if t.pid != Some(s.pid) || t.paused {
                    t.pid = Some(s.pid);
                    t.paused = false;
                    index_changed = true;
                }
                if t.started_at.is_none() && !s.acquired_at.trim().is_empty() {
                    t.started_at = Some(s.acquired_at.clone());
                    index_changed = true;
                }
            } else if t.pid.is_some() {
                t.pid = None;
                t.paused = t.status.lifecycle() != TaskStatus::Completed;
                index_changed = true;
            }

            if matches!(
                t.status,
                TaskStatus::Completed | TaskStatus::Closed | TaskStatus::TaskCompleted
            ) && t.paused
            {
                t.paused = false;
                index_changed = true;
            }

            if t.status != orig_status
                || t.paused != orig_paused
                || t.pid != orig_pid
                || t.started_at != orig_started_at
            {
                let patch = patches
                    .entry(t.code.clone())
                    .or_insert_with(|| ExecutionIndexPatch::for_task(t.code.clone()));
                if t.status != orig_status {
                    patch.status = Some(t.status);
                }
                if t.paused != orig_paused {
                    patch.paused = Some(t.paused);
                }
                if t.pid != orig_pid {
                    patch.pid = Some(t.pid);
                }
                if t.started_at != orig_started_at {
                    patch.started_at = t.started_at.clone();
                }
            }
        }

        if let Some(ref store) = configured_store {
            let now_iso = self.clock.now_iso8601();
            let now_secs =
                crate::traits::SystemClock::parse_iso8601_to_unix_secs(&now_iso).unwrap_or(0);
            let app_settings = store.get_app_settings().unwrap_or_default();
            if app_settings.auto_archive && app_settings.archive_days > 0 {
                let _ = store.archive_completed_tasks_older_than(
                    app_settings.archive_days,
                    now_secs,
                    &now_iso,
                );
            }

            if let Ok(bin_tasks) = store.query_bin_tasks() {
                let bin_set: HashSet<_> = bin_tasks.into_iter().map(|t| t.code).collect();
                let before_len = tasks.len();
                tasks.retain(|t| !bin_set.contains(&t.code));
                if tasks.len() != before_len {
                    index_changed = true;
                    removed_bin_codes = bin_set;
                }
            }

            if let Ok(db_tasks) = store.query_tasks() {
                let synced_map: HashMap<_, _> = db_tasks
                    .into_iter()
                    .map(|t| (t.code.clone(), (t.archived, t.archived_at, t.started_at)))
                    .collect();
                for t in tasks.iter_mut() {
                    if let Some((archived, archived_at, db_started_at)) = synced_map.get(&t.code) {
                        if t.archived != *archived {
                            t.archived = *archived;
                            t.archived_at = archived_at.clone();
                            index_changed = true;
                            patches
                                .entry(t.code.clone())
                                .or_insert_with(|| ExecutionIndexPatch::for_task(t.code.clone()))
                                .archived = Some((*archived, archived_at.clone()));
                        }
                        if t.started_at.is_none() {
                            if let Some(ts) = db_started_at {
                                t.started_at = Some(ts.clone());
                                index_changed = true;
                                patches
                                    .entry(t.code.clone())
                                    .or_insert_with(|| {
                                        ExecutionIndexPatch::for_task(t.code.clone())
                                    })
                                    .started_at = Some(ts.clone());
                            }
                        }
                    }
                }
            }
        }

        if index_changed {
            let remove_codes: Vec<_> = removed_bin_codes.into_iter().collect();
            let exec_patches: Vec<_> = patches.into_values().collect();
            let _ = self.mutate_task_index_local(CommandEnvelope::local(
                TaskIndexMutation::ApplyPatches {
                    remove_codes,
                    patches: exec_patches,
                },
            ));
        }

        Ok(BoardReconcileOutput { entries: tasks })
    }

    pub(super) fn enqueue_execution_queue_local(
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

    pub(super) fn list_pending_execution_candidates_local(
        &self,
    ) -> ControlPlaneResult<Vec<(String, Option<String>)>> {
        let store = self.open_store()?;
        Ok(store.queued_tasks_with_repos()?)
    }

    pub(super) fn mutate_task_index_local(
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
