use crate::db::{
    AppSettings, FinOpsOverview, NewCommentaryParams, NewGateOverrideParams, PhaseLogRecord,
    RepositoryRecord,
};
use crate::error::OrchestratorError;
use crate::flow::FlowEngine;
use crate::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use crate::queue::{NewTaskParams, TaskQueue};
use crate::status_log::StatusLog;
use crate::task_writer::TaskWriter;
use crate::wwsd::{promote_to_wwsd_at, WwsdPromoteOutcome};

use super::envelope::CommandEnvelope;
use super::error::{ControlPlaneError, ControlPlaneResult};
use super::local::LocalControlPlane;
use super::r#trait::TaskControlPlane;
use super::types::{
    AddCommentary, BoardReconcileInput, BoardReconcileOutput, ClarificationAnswer, CommitReceipt,
    EnqueueTask, GateOverride, PromoteWwsd, RegisterProject, RerunOutcome, RerunStage,
    StageDecision, StartOutcome, StartTask, SubmitTask, TaskDetail, TaskFilter, TaskIndexMutation,
};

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
        self.list_existing_index_tasks_local()
    }

    fn unresolved_dependencies(&self, entry: &TaskEntry, all_tasks: &[TaskEntry]) -> Vec<String> {
        self.unresolved_dependencies_local(entry, all_tasks)
    }

    fn is_dependency_satisfied(&self, dep_code: &str, all_tasks: &[TaskEntry]) -> bool {
        self.is_dependency_satisfied_local(dep_code, all_tasks)
    }

    fn is_entry_prerequisite_satisfied(&self, entry: &TaskEntry) -> bool {
        self.is_entry_prerequisite_satisfied_local(entry)
    }

    fn enqueue_execution_queue(
        &self,
        cmd: CommandEnvelope<EnqueueTask>,
    ) -> ControlPlaneResult<CommitReceipt> {
        self.enqueue_execution_queue_local(cmd)
    }

    fn list_pending_execution_candidates(
        &self,
    ) -> ControlPlaneResult<Vec<(String, Option<String>)>> {
        self.list_pending_execution_candidates_local()
    }

    fn mutate_task_index(
        &self,
        cmd: CommandEnvelope<TaskIndexMutation>,
    ) -> ControlPlaneResult<CommitReceipt> {
        self.mutate_task_index_local(cmd)
    }

    fn reconcile_board_index(
        &self,
        input: &BoardReconcileInput,
    ) -> ControlPlaneResult<BoardReconcileOutput> {
        self.reconcile_board_index_local(input)
    }
}
