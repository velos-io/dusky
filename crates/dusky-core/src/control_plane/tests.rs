use super::*;
use crate::db::{AppSettings, FinOpsOverview, PhaseLogRecord, RepositoryRecord};
use crate::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use crate::status_log::StatusLog;
use crate::traits::FixedClock;
use crate::wwsd::WwsdPromoteOutcome;
use std::sync::Arc;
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

    fn restore_task(&self, cmd: CommandEnvelope<TaskCode>) -> ControlPlaneResult<CommitReceipt> {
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

    fn rerun_stage(&self, cmd: CommandEnvelope<RerunStage>) -> ControlPlaneResult<RerunOutcome> {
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

    fn unresolved_dependencies(&self, _entry: &TaskEntry, _all_tasks: &[TaskEntry]) -> Vec<String> {
        Vec::new()
    }

    fn is_dependency_satisfied(&self, _dep_code: &str, _all_tasks: &[TaskEntry]) -> bool {
        true
    }

    fn is_entry_prerequisite_satisfied(&self, _entry: &TaskEntry) -> bool {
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

    fn reconcile_board_index(
        &self,
        _input: &BoardReconcileInput,
    ) -> ControlPlaneResult<BoardReconcileOutput> {
        Ok(BoardReconcileOutput {
            entries: Vec::new(),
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

#[test]
fn test_t20_reconcile_board_index_updates_completed_via_control_plane() {
    let tmp = tempfile::tempdir().unwrap();
    let plane = test_plane(&tmp);

    let created = plane
        .submit_task(CommandEnvelope::local(SubmitTask {
            slug: "board-reconcile".to_string(),
            title: Some("Board Reconcile".to_string()),
            ..Default::default()
        }))
        .unwrap();

    let task_dir = plane.active_dir().join("T1-board-reconcile");
    let status_log_path = task_dir.join("status.log");
    let mut log = StatusLog::load_from_file(&status_log_path).unwrap();
    log.set_stage_status(StageKind::Commit, "complete", None, None, None);
    log.save_to_file(&status_log_path).unwrap();

    let mut task_dirs = std::collections::HashMap::new();
    task_dirs.insert("T1".to_string(), task_dir);

    let output = plane
        .reconcile_board_index(&BoardReconcileInput {
            sync_db: true,
            slot_occupancy: Vec::new(),
            task_dirs,
        })
        .unwrap();
    assert_eq!(output.entries.len(), 1);
    assert_eq!(output.entries[0].code, created.code);
    assert_eq!(output.entries[0].status, TaskStatus::Completed);
    assert!(!output.entries[0].paused);

    let persisted = plane.list_existing_index_tasks().unwrap();
    assert_eq!(persisted[0].status, TaskStatus::Completed);
}
