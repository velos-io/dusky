//! Task eligibility, global/worktree slot admission, and FIFO queue dispatching.

use super::coordinator::ExecutionCoordinator;
use super::engine::{HttpServer, LaunchedWorker, WorkerCommandParams};
use super::http::*;
use super::workspace::*;
use crate::error::OrchestratorError;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl HttpServer {
    #[cfg(test)]
    pub(super) fn is_task_eligible(
        code: &str,
        dir: &Path,
        db: Option<&crate::db::SqliteStore>,
        tasks: &[crate::model::TaskEntry],
    ) -> std::result::Result<(), String> {
        Self::is_task_eligible_with_provider(
            code,
            dir,
            db,
            tasks,
            crate::provider::is_provider_accessible,
        )
    }

    pub(super) fn is_task_eligible_with_provider(
        code: &str,
        dir: &Path,
        db: Option<&crate::db::SqliteStore>,
        tasks: &[crate::model::TaskEntry],
        is_provider_accessible: impl Fn(&str) -> bool,
    ) -> std::result::Result<(), String> {
        let entry = tasks
            .iter()
            .find(|t| t.code.as_str() == code)
            .ok_or_else(|| "Task not found in index".to_string())?;

        let unresolved =
            crate::queue::TaskQueue::get_unresolved_dependencies(entry, tasks, Some(dir));
        if !unresolved.is_empty() {
            return Err(format!(
                "Task {} cannot be started because it depends on incomplete task(s): {}. Each prerequisite must reach REVIEW_DONE or COMPLETED first.",
                code,
                unresolved.join(", ")
            ));
        }

        let slots_dir = crate::slot::SlotManager::slots_dir(dir);
        let active_slots = crate::slot::SlotManager::clean_stale_slots(&slots_dir);
        if active_slots
            .iter()
            .any(|s| s.task_code == code && crate::slot::is_pid_alive(s.pid))
        {
            return Err(format!(
                "Task {} is already running in an active execution slot",
                code
            ));
        }

        let raw_provider = db
            .and_then(|store| store.get_task_cli_override(code).ok().flatten())
            .or_else(|| {
                db.and_then(|store| store.get_app_settings().ok())
                    .map(|s| s.provider)
            })
            .unwrap_or_else(|| "gemini".into());
        let provider = crate::provider::ProviderKind::from_str_relaxed(&raw_provider)
            .map(|k| k.canonical_name().to_string())
            .unwrap_or_else(|_| raw_provider.trim().to_ascii_lowercase());
        if !is_provider_accessible(&provider) {
            return Err(format!("Selected agent CLI '{provider}' is not accessible"));
        }

        Ok(())
    }

    /// Build the command for launching a worker runner with explicit repository and queue paths.
    pub fn build_worker_command(params: WorkerCommandParams<'_>) -> std::process::Command {
        let mut cmd = std::process::Command::new(params.exe);
        cmd.arg("--repo-root")
            .arg(params.repo_root)
            .arg("--dir")
            .arg(params.active_dir)
            .arg("--flow")
            .arg(params.code)
            .arg("--provider")
            .arg(params.provider);

        if let Some(path) = params.db_path {
            cmd.arg("--db").arg(path);
        }
        if let Some(id) = params.run_id {
            cmd.arg("--run-id").arg(id);
        }
        if let Some(settings) = params.settings_path {
            let trimmed = settings.trim();
            if !trimmed.is_empty() {
                cmd.arg("--settings").arg(trimmed);
            }
        }
        if let Some(extra_args) = params.provider_args {
            let trimmed = extra_args.trim();
            if !trimmed.is_empty() {
                cmd.arg("--provider-args").arg(trimmed);
            }
        }
        if let Some(session_mode) = params.session_mode {
            let trimmed = session_mode.trim();
            if !trimmed.is_empty() {
                cmd.arg("--session-mode").arg(trimmed);
            }
        }
        if params.mcp_all_phases {
            cmd.arg("--mcp-all-phases");
        }
        if let Some(obs_mode) = params.observation_mode {
            let trimmed = obs_mode.trim();
            if !trimmed.is_empty() {
                cmd.arg("--observation-mode").arg(trimmed);
            }
        }
        if params.auto_decompose {
            cmd.arg("--auto-decompose");
        } else {
            cmd.arg("--no-auto-decompose");
        }
        cmd.current_dir(params.repo_root);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        cmd
    }

    pub(super) fn is_start_task_code(code: &str) -> bool {
        code.strip_prefix('T')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
    }

    pub(super) fn worker_database_path<'a>(
        store: Option<&'a crate::db::SqliteStore>,
        explicit_path: Option<&'a Path>,
    ) -> Option<&'a Path> {
        explicit_path.or_else(|| store.and_then(crate::db::SqliteStore::path))
    }

    /// Launch or queue a supervised task execution runner for a given task code.
    pub(super) fn dispatch_task_runner_with_wake(
        code: &str,
        dir: &Path,
        repo_root: Option<&Path>,
        db: Option<&crate::db::SqliteStore>,
        worker_db_path: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) -> std::result::Result<StartTaskResponse, HttpResponse> {
        if !Self::is_start_task_code(code) {
            return Err(HttpResponse::error(
                HttpStatus::BadRequest,
                "Invalid task code format",
            ));
        }

        let index_path = dir.join("index.json");
        if !index_path.is_file() {
            return Err(HttpResponse::error(
                HttpStatus::NotFound,
                "Task index not found",
            ));
        }
        let tasks = match crate::queue::TaskQueue::load_existing_index(&index_path) {
            Ok(tasks) => tasks,
            Err(OrchestratorError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                return Err(HttpResponse::error(
                    HttpStatus::NotFound,
                    "Task index not found",
                ));
            }
            Err(error) => {
                return Err(HttpResponse::error(
                    HttpStatus::InternalServerError,
                    format!("Failed to load task index: {error}"),
                ));
            }
        };
        let entry = tasks
            .iter()
            .find(|entry| entry.code.as_str() == code)
            .ok_or_else(|| HttpResponse::error(HttpStatus::NotFound, "Task not found"))?;
        Self::admit_indexed_task(
            entry,
            &tasks,
            dir,
            repo_root,
            db,
            worker_db_path,
            AdmissionSource::DirectStart,
            queue_wake,
        )
        .map(TaskAdmission::into_response)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn admit_indexed_task(
        entry: &crate::model::TaskEntry,
        tasks: &[crate::model::TaskEntry],
        dir: &Path,
        repo_root: Option<&Path>,
        db: Option<&crate::db::SqliteStore>,
        worker_db_path: Option<&Path>,
        source: AdmissionSource,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) -> std::result::Result<TaskAdmission, HttpResponse> {
        let index_path_for_reaper = dir.join("index.json");
        let task_code_for_reaper = entry.code.clone();
        let wake_for_reaper = queue_wake.map(Arc::clone);
        let worktree_key_for_slot = resolve_execution_worktree_key(entry, repo_root, dir);
        Self::admit_indexed_task_with_launcher(
            entry,
            tasks,
            dir,
            repo_root,
            db,
            worker_db_path,
            source,
            crate::provider::is_provider_accessible,
            |params, slots_dir, parallelism_limit| {
                let task_code = params.code;
                let mut cmd = Self::build_worker_command(params);
                match cmd.spawn() {
                    Ok(child) => {
                        let pid = child.id();
                        let index_path = index_path_for_reaper.clone();
                        let code_obj = task_code_for_reaper.clone();
                        let wake = wake_for_reaper.clone();
                        match crate::reaper::admit_runner_with_on_release(
                            child,
                            slots_dir,
                            parallelism_limit,
                            task_code,
                            Some(worktree_key_for_slot.as_str()),
                            super::coordinator::ExecutionCoordinator::default_shared().as_mutex(),
                            move |release| {
                                if index_path.is_file() {
                                    let _ = crate::queue::TaskQueue::clear_stale_task_pid(
                                        &index_path,
                                        &code_obj,
                                        pid,
                                    );
                                }
                                if matches!(
                                    release,
                                    crate::reaper::ReleaseOutcome::Released
                                        | crate::reaper::ReleaseOutcome::AlreadyGone
                                ) {
                                    if let Some(flag) = wake {
                                        flag.store(true, Ordering::Release);
                                    }
                                }
                            },
                        ) {
                            Ok(info) => Ok(LaunchedWorker {
                                pid: Some(pid),
                                slot_index: Some(info.slot_index),
                                slot_acquired_at: Some(info.acquired_at),
                            }),
                            Err(crate::reaper::AdmitError::Slot(e)) => Err(HttpResponse::error(
                                HttpStatus::TooManyRequests,
                                format!("Failed to acquire slot: {}", e),
                            )),
                            Err(crate::reaper::AdmitError::ReaperUnavailable(e)) => {
                                Err(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to supervise task runner: {}", e),
                                ))
                            }
                        }
                    }
                    Err(e) => Err(HttpResponse::error(
                        HttpStatus::InternalServerError,
                        format!("Failed to spawn task runner: {}", e),
                    )),
                }
            },
        )
    }

    pub(super) fn collect_global_slot_dirs(
        db: Option<&crate::db::SqliteStore>,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
        extra_active_dir: Option<&Path>,
    ) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let mut push_active_dir = |ad: &Path| {
            let sdir = crate::slot::SlotManager::slots_dir(ad);
            let key = std::fs::canonicalize(&sdir).unwrap_or_else(|_| sdir.clone());
            if seen.insert(key) {
                dirs.push(sdir);
            }
        };
        if let Some(ad) = extra_active_dir {
            push_active_dir(ad);
        }
        if let Some(ad) = default_active_dir {
            push_active_dir(ad);
        }
        if let Some(store) = db {
            if let Ok(repos) = store.list_repositories() {
                for r in repos {
                    let r_dir = resolve_repo_active_dir(
                        Path::new(&r.path),
                        default_repo_root,
                        default_active_dir,
                    );
                    push_active_dir(&r_dir);
                    let project_home =
                        crate::dusky_home::project_home_dir_for_repo(Path::new(&r.path));
                    for doc in crate::worktree::scan_worktree_task_documents(&project_home) {
                        let wt_log = crate::dusky_home::log_dir_for_named_worktree(
                            Path::new(&r.path),
                            &doc.worktree_name,
                        );
                        push_active_dir(&wt_log);
                    }
                }
            }
        }
        dirs
    }

    pub(super) fn find_global_worktree_key_blocker(
        global_slot_dirs: &[PathBuf],
        worktree_key: &str,
    ) -> Option<crate::slot::ExecutionSlotInfo> {
        for slots_dir in global_slot_dirs {
            if let Some(blocker) =
                crate::slot::SlotManager::find_worktree_key_blocker(slots_dir, worktree_key)
            {
                return Some(blocker);
            }
        }
        None
    }

    pub(super) fn inspect_global_slots(slot_dirs: &[PathBuf]) -> crate::slot::SlotOccupancy {
        let mut active: Vec<crate::slot::ExecutionSlotInfo> = Vec::new();
        let mut seen_pids: std::collections::HashSet<(u32, String)> =
            std::collections::HashSet::new();
        let mut total_occupied: usize = 0;
        for sdir in slot_dirs {
            let occ = crate::slot::SlotManager::inspect_slots(sdir);
            total_occupied = total_occupied.saturating_add(occ.occupied_count);
            for slot in occ.active {
                if seen_pids.insert((slot.pid, slot.task_code.clone())) {
                    active.push(slot);
                }
            }
        }
        crate::slot::SlotOccupancy {
            active,
            occupied_count: total_occupied,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn admit_indexed_task_with_launcher<P, L>(
        entry: &crate::model::TaskEntry,
        tasks: &[crate::model::TaskEntry],
        dir: &Path,
        repo_root: Option<&Path>,
        db: Option<&crate::db::SqliteStore>,
        worker_db_path: Option<&Path>,
        source: AdmissionSource,
        is_provider_accessible: P,
        mut launch_worker: L,
    ) -> std::result::Result<TaskAdmission, HttpResponse>
    where
        P: Fn(&str) -> bool,
        L: FnMut(
            WorkerCommandParams<'_>,
            &Path,
            usize,
        ) -> std::result::Result<LaunchedWorker, HttpResponse>,
    {
        let code = entry.code.as_str();
        let repo_root = match repo_root {
            Some(r) => {
                if !r.is_dir() {
                    return Err(HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Configured repository root does not exist or is not a directory",
                    ));
                }
                r
            }
            None => {
                return Err(HttpResponse::error(
                    HttpStatus::ServiceUnavailable,
                    "Repository root not configured for worker execution",
                ));
            }
        };

        let parallelism_limit = if let Some(store) = db {
            store.get_app_settings().map(|s| s.parallelism).unwrap_or(1)
        } else {
            1
        };

        let unresolved =
            crate::queue::TaskQueue::get_unresolved_dependencies(entry, tasks, Some(dir));
        if !unresolved.is_empty() {
            return Err(HttpResponse::error(HttpStatus::BadRequest, format!("Task {} cannot be started because it depends on incomplete task(s): {}. Each prerequisite must reach REVIEW_DONE or COMPLETED first.",
                    code,
                    unresolved.join(", ")
                )));
        }

        let slots_dir = crate::slot::SlotManager::slots_dir(dir);
        let local_occupancy = crate::slot::SlotManager::inspect_slots(&slots_dir);
        let global_slot_dirs = Self::collect_global_slot_dirs(db, Some(dir), Some(repo_root), None);
        let global_occupancy = Self::inspect_global_slots(&global_slot_dirs);
        let other_repos_occupied = global_occupancy
            .occupied_count
            .saturating_sub(local_occupancy.occupied_count);
        let occupancy = local_occupancy;
        if occupancy
            .active
            .iter()
            .any(|s| s.task_code == code && crate::slot::is_pid_alive(s.pid))
        {
            return Err(HttpResponse::error(
                HttpStatus::Conflict,
                format!(
                    "Task {} is already running in an active execution slot",
                    code
                ),
            ));
        }

        let raw_provider = db
            .and_then(|store| store.get_task_cli_override(code).ok().flatten())
            .or_else(|| {
                db.and_then(|store| store.get_app_settings().ok())
                    .map(|s| s.provider)
            })
            .unwrap_or_else(|| "gemini".into());
        let provider = crate::provider::ProviderKind::from_str_relaxed(&raw_provider)
            .map(|k| k.canonical_name().to_string())
            .unwrap_or_else(|_| raw_provider.trim().to_ascii_lowercase());
        if !is_provider_accessible(&provider) {
            return Err(HttpResponse::json(
                HttpStatus::BadRequest,
                &serde_json::json!({
                    "error": format!("Selected agent CLI '{provider}' is not accessible")
                }),
            )
            .unwrap_or_else(|_| HttpResponse::new(HttpStatus::InternalServerError, Vec::new())));
        }

        if source == AdmissionSource::DirectStart {
            use crate::traits::Clock;
            let start_pressed_at = crate::traits::SystemClock::new().now_iso8601();
            if let Some(store) = db {
                let _ = store.record_task_started_at(code, &start_pressed_at);
            }
            let _ = crate::queue::TaskQueue::update_index(&dir.join("index.json"), |live_tasks| {
                if let Some(t) = live_tasks.iter_mut().find(|t| t.code == entry.code) {
                    if t.started_at.is_none() {
                        t.started_at = Some(start_pressed_at.clone());
                    }
                }
                Ok(())
            });
        }

        let has_eligible_earlier_task = if source == AdmissionSource::DirectStart {
            let queue = db
                .and_then(|store| store.queued_tasks().ok())
                .unwrap_or_default();
            queue.iter().take_while(|&c| c != code).any(|earlier_code| {
                Self::is_task_eligible_with_provider(
                    earlier_code,
                    dir,
                    db,
                    tasks,
                    &is_provider_accessible,
                )
                .is_ok()
            })
        } else {
            false
        };
        let execution_worktree_key = resolve_execution_worktree_key(entry, Some(repo_root), dir);
        let worktree_blocked =
            Self::find_global_worktree_key_blocker(&global_slot_dirs, &execution_worktree_key);
        if worktree_blocked.is_some() && source == AdmissionSource::QueueDispatcher {
            return Ok(TaskAdmission::Queued(StartTaskResponse {
                status: "queued".into(),
                task_code: code.into(),
                pid: None,
                slot_index: None,
                message: format!(
                    "Task {code} queued; worktree checkout is held by another active task"
                ),
                run_id: None,
            }));
        }
        if global_occupancy.occupied_count >= parallelism_limit
            || has_eligible_earlier_task
            || (worktree_blocked.is_some() && source == AdmissionSource::DirectStart)
        {
            let Some(store) = db else {
                return Err(HttpResponse::error(
                    HttpStatus::ServiceUnavailable,
                    "Queue requires database storage",
                ));
            };
            let repo_canon =
                std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
            let matched_repo_id = store
                .list_repositories()
                .ok()
                .and_then(|repos| {
                    repos.into_iter().find(|r| {
                        let rp = std::fs::canonicalize(&r.path)
                            .unwrap_or_else(|_| PathBuf::from(&r.path));
                        rp == repo_canon
                    })
                })
                .map(|r| r.id);
            if store
                .enqueue_task_for_repo(code, matched_repo_id.as_deref())
                .is_err()
            {
                return Err(HttpResponse::error(
                    HttpStatus::InternalServerError,
                    "Failed to queue task",
                ));
            }
            let response = StartTaskResponse {
                status: "queued".into(),
                task_code: code.into(),
                pid: None,
                slot_index: None,
                message: format!(
                    "Task {code} queued; it will start when an execution slot is free"
                ),
                run_id: None,
            };
            return Ok(TaskAdmission::Queued(response));
        }

        // Prepare and validate the worker-compatible task workspace before constructing or spawning a runner.
        if let Err(err_msg) = prepare_task_workspace(dir, entry) {
            return Err(HttpResponse::error(
                HttpStatus::InternalServerError,
                err_msg,
            ));
        }

        let exe = std::env::var("DUSKY_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let cur = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("dusky"));
                if cfg!(test) || cur.to_string_lossy().contains("/deps/") {
                    PathBuf::from("true")
                } else {
                    cur
                }
            });

        let allocated_run_id = format!(
            "run-{}-{}",
            code,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
        );

        let db_path = Self::worker_database_path(db, worker_db_path);
        let mut settings_buf = None;
        let mut provider_args_buf = None;
        let mut session_mode_buf = None;
        let mut mcp_all_phases_flag = false;
        let mut observation_mode_buf = None;
        let mut auto_decompose_flag = crate::db::default_auto_decompose();
        if let Some(store) = db {
            if let Ok(app_settings) = store.get_app_settings() {
                session_mode_buf = Some(app_settings.session_mode.clone());
                mcp_all_phases_flag = app_settings.mcp_all_phases;
                observation_mode_buf = Some(app_settings.observation_mode.clone());
                auto_decompose_flag = app_settings.auto_decompose;
                if let Some(settings_path) =
                    app_settings.provider_settings.get(&provider).or_else(|| {
                        app_settings
                            .provider_settings
                            .iter()
                            .find(|(k, _)| {
                                crate::provider::ProviderKind::from_str_relaxed(k)
                                    .map(|pk| pk.canonical_name() == provider)
                                    .unwrap_or(false)
                            })
                            .map(|(_, v)| v)
                    })
                {
                    settings_buf = Some(settings_path.clone());
                }
                if let Some(extra_args) = app_settings.provider_args.get(&provider).or_else(|| {
                    app_settings
                        .provider_args
                        .iter()
                        .find(|(k, _)| {
                            crate::provider::ProviderKind::from_str_relaxed(k)
                                .map(|pk| pk.canonical_name() == provider)
                                .unwrap_or(false)
                        })
                        .map(|(_, v)| v)
                }) {
                    provider_args_buf = Some(extra_args.clone());
                }
            }
        }

        if provider == "claude" && entry.target_repos.len() > 1 {
            let primary_canon =
                std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
            let mut extra_dirs: Vec<String> = Vec::new();
            for raw_path in &entry.target_repos {
                let p = Path::new(raw_path.trim());
                if raw_path.trim().is_empty() || !p.is_dir() {
                    continue;
                }
                let p_canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
                if p_canon != primary_canon {
                    let escaped = raw_path.trim().replace('"', "\\\"");
                    extra_dirs.push(format!("--add-dir \"{escaped}\""));
                }
            }
            if !extra_dirs.is_empty() {
                let joined = extra_dirs.join(" ");
                provider_args_buf = Some(match provider_args_buf {
                    Some(existing) if !existing.trim().is_empty() => format!("{existing} {joined}"),
                    _ => joined,
                });
            }
        }

        if entry.paused {
            let _ =
                crate::queue::TaskQueue::clear_task_paused(&dir.join("index.json"), &entry.code);
        }

        let (worker_repo_root, worker_active_dir) =
            resolve_worker_execution_paths(entry, repo_root, dir);

        let launched = launch_worker(
            WorkerCommandParams {
                exe: &exe,
                repo_root: &worker_repo_root,
                active_dir: &worker_active_dir,
                code,
                provider: &provider,
                db_path,
                run_id: Some(&allocated_run_id),
                settings_path: settings_buf.as_deref(),
                provider_args: provider_args_buf.as_deref(),
                session_mode: session_mode_buf.as_deref(),
                mcp_all_phases: mcp_all_phases_flag,
                observation_mode: observation_mode_buf.as_deref(),
                auto_decompose: auto_decompose_flag,
            },
            &slots_dir,
            parallelism_limit.saturating_sub(other_repos_occupied),
        )?;
        let child_pid = launched.pid;
        let allocated_slot = launched.slot_index;

        let _ = crate::queue::TaskQueue::record_task_launched(
            &dir.join("index.json"),
            &entry.code,
            child_pid,
            launched.slot_acquired_at.as_deref(),
        );

        if let Some(store) = db {
            if let Some(ref started_at) = launched.slot_acquired_at {
                let _ = store.record_task_started_at(code, started_at);
            }
            let _ = store.dequeue_task(code);
        }

        let response = StartTaskResponse {
            status: "running".to_string(),
            task_code: code.to_string(),
            pid: child_pid,
            slot_index: allocated_slot,
            message: match (child_pid, allocated_slot) {
                (Some(pid), Some(slot)) => {
                    format!("Task {code} run initiated on slot #{slot} with PID {pid}")
                }
                (Some(pid), None) => {
                    format!("Task {code} run initiated with PID {pid}")
                }
                _ => format!("Task {code} run initiated"),
            },
            run_id: if db.is_some() {
                Some(allocated_run_id)
            } else {
                None
            },
        };

        Ok(TaskAdmission::Started(response))
    }

    #[cfg(test)]
    pub(crate) fn dispatch_queued_task(
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
    ) {
        Self::dispatch_queued_task_with_wake(db, active_dir, repo_root, None, None);
    }

    fn log_queue_dispatch_skip(task_code: &str, summary: &str) {
        crate::diagnostics::emit(&format!(
            "dusky: queue dispatch skip task={task_code}: {summary}"
        ));
    }

    fn log_queue_dispatch_defer(summary: &str) {
        crate::diagnostics::emit(&format!("dusky: queue dispatch defer: {summary}"));
    }

    /// Best-effort explanation for why a task remains queued (FR-6 board/API surfacing).
    pub(super) fn explain_queue_hold(
        entry: &crate::model::TaskEntry,
        tasks: &[crate::model::TaskEntry],
        dir: &Path,
        db: Option<&crate::db::SqliteStore>,
        queued: &[String],
        limit: usize,
        repo_root: Option<&Path>,
    ) -> Option<String> {
        let code = entry.code.as_str();
        if !queued.iter().any(|c| c == code) {
            return None;
        }
        let global_dirs = Self::collect_global_slot_dirs(db, Some(dir), repo_root, None);
        let global_occupied = Self::inspect_global_slots(&global_dirs).occupied_count;
        if global_occupied >= limit {
            return Some(format!(
                "All {limit} execution slot(s) are in use ({global_occupied} occupied globally)"
            ));
        }
        let worktree_key = resolve_execution_worktree_key(entry, repo_root, dir);
        if let Some(holder) = Self::find_global_worktree_key_blocker(&global_dirs, &worktree_key) {
            return Some(format!(
                "Worktree checkout in use by task {} until that run completes",
                holder.task_code.as_str()
            ));
        }
        if let Some(blocker) = Self::find_single_slot_blocker(limit, tasks, dir) {
            return Some(format!(
                "Execution slot held by task {} (status {}) until operator resolves or task completes",
                blocker.code.as_str(),
                blocker.status.as_str()
            ));
        }
        if let Some(pos) = queued.iter().position(|c| c == code) {
            for earlier in queued.iter().take(pos) {
                if Self::is_task_eligible_with_provider(
                    earlier,
                    dir,
                    db,
                    tasks,
                    crate::provider::is_provider_accessible,
                )
                .is_ok()
                {
                    return Some(format!(
                        "Waiting in FIFO queue behind earlier eligible task {earlier}"
                    ));
                }
            }
        }
        if let Err(reason) = Self::is_task_eligible_with_provider(
            code,
            dir,
            db,
            tasks,
            crate::provider::is_provider_accessible,
        ) {
            return Some(reason);
        }
        Some("Queued; waiting for an execution slot".to_string())
    }

    /// Unified queue dispatcher for repo-scoped, unscoped, and mixed `execution_queue` entries.
    ///
    /// Enforces a single admission policy across all entries at a given `parallelism`:
    /// - Cross-repository global slot cap (`inspect_global_slots`) binds across all repositories.
    /// - At `parallelism == 1`, `find_single_slot_blocker` is evaluated per target repository
    ///   directory so a blocked task in repository A defers repository A's queued tasks without
    ///   stalling repository B.
    pub(super) fn dispatch_queued_pairs_with_admit(
        store: &crate::db::SqliteStore,
        default_dir: &Path,
        default_repo: &Path,
        worker_db_path: Option<&Path>,
        mut admit: impl FnMut(
            &crate::model::TaskEntry,
            &[crate::model::TaskEntry],
            &Path,
            &Path,
            Option<&Path>,
        ) -> std::result::Result<TaskAdmission, HttpResponse>,
    ) {
        let _control = super::coordinator::ExecutionCoordinator::default_shared().lock();
        let Ok(queued_pairs) = store.queued_tasks_with_repos() else {
            return;
        };
        if queued_pairs.is_empty() {
            return;
        }
        let limit = store.get_app_settings().map(|s| s.parallelism).unwrap_or(1);
        let global_slot_dirs = Self::collect_global_slot_dirs(
            Some(store),
            Some(default_dir),
            Some(default_repo),
            None,
        );
        let occupied = Self::inspect_global_slots(&global_slot_dirs).occupied_count;
        if occupied >= limit {
            Self::log_queue_dispatch_defer(&format!(
                "all {limit} execution slot(s) occupied ({occupied} in use globally)"
            ));
            return;
        }
        let mut available = limit - occupied;
        for (code, rid_opt) in queued_pairs {
            if available == 0 {
                break;
            }
            if !Self::is_start_task_code(&code) {
                continue;
            }
            let (target_dir, target_repo, target_wdb) = match rid_opt.as_deref() {
                Some(rid) => match store.get_repository(rid) {
                    Ok(Some(r)) => {
                        let rr = PathBuf::from(&r.path);
                        let rd =
                            resolve_repo_active_dir(&rr, Some(default_repo), Some(default_dir));
                        let wdb = if rd != default_dir {
                            Some(rd.join("dusky.db"))
                        } else {
                            worker_db_path.map(Path::to_path_buf)
                        };
                        (rd, rr, wdb)
                    }
                    _ => {
                        let _ = store.dequeue_task(&code);
                        continue;
                    }
                },
                None => (
                    default_dir.to_path_buf(),
                    default_repo.to_path_buf(),
                    worker_db_path.map(Path::to_path_buf),
                ),
            };
            let idx_path = target_dir.join("index.json");
            if !idx_path.is_file() {
                continue;
            }
            let Ok(tasks) = crate::queue::TaskQueue::load_existing_index(&idx_path) else {
                continue;
            };
            let Some(entry) = tasks.iter().find(|e| e.code.as_str() == code) else {
                let _ = store.dequeue_task(&code);
                continue;
            };
            if entry.archived
                || entry.deleted_at.is_some()
                || entry.status.lifecycle() == crate::model::TaskStatus::Completed
            {
                let _ = store.dequeue_task(&code);
                continue;
            }
            let worktree_key =
                resolve_execution_worktree_key(entry, Some(&target_repo), &target_dir);
            if let Some(holder) =
                Self::find_global_worktree_key_blocker(&global_slot_dirs, &worktree_key)
            {
                Self::log_queue_dispatch_skip(
                    &code,
                    &format!(
                        "worktree {} held by task {}; deferring",
                        worktree_key,
                        holder.task_code.as_str()
                    ),
                );
                continue;
            }
            if let Some(blocker) = Self::find_single_slot_blocker(limit, &tasks, &target_dir) {
                Self::log_queue_dispatch_skip(
                    &code,
                    &format!(
                        "single slot held by blocked task {} (status {}) in {}; deferring",
                        blocker.code.as_str(),
                        blocker.status.as_str(),
                        target_dir.display()
                    ),
                );
                continue;
            }
            match admit(
                entry,
                &tasks,
                &target_dir,
                &target_repo,
                target_wdb.as_deref(),
            ) {
                Ok(TaskAdmission::Started(_)) => {
                    available -= 1;
                }
                Ok(TaskAdmission::Queued(_)) => {}
                Err(resp) => {
                    let detail = String::from_utf8_lossy(&resp.body);
                    Self::log_queue_dispatch_skip(
                        &code,
                        &format!(
                            "admission rejected status={} detail={}",
                            resp.status.code(),
                            detail.trim()
                        ),
                    );
                }
            }
        }
    }

    pub(super) fn dispatch_queued_task_with_wake(
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) {
        let (Some(store), Some(dir)) = (db, active_dir) else {
            return;
        };
        let Some(repo) = repo_root else {
            return;
        };
        if !repo.is_dir() {
            return;
        }
        Self::dispatch_queued_pairs_with_admit(
            store,
            dir,
            repo,
            worker_db_path,
            |entry, tasks, target_dir, target_repo, target_wdb| {
                Self::admit_indexed_task(
                    entry,
                    tasks,
                    target_dir,
                    Some(target_repo),
                    Some(store),
                    target_wdb,
                    AdmissionSource::QueueDispatcher,
                    queue_wake,
                )
            },
        );
    }

    /// Returns the first active, non-terminal, unpaused task holding the single execution slot
    /// for `active_dir` when `limit == 1`.
    fn find_single_slot_blocker<'a>(
        limit: usize,
        tasks: &'a [crate::model::TaskEntry],
        active_dir: &Path,
    ) -> Option<&'a crate::model::TaskEntry> {
        if limit != 1 {
            return None;
        }
        tasks
            .iter()
            .find(|t| Self::is_task_holding_single_slot_blocked(t, active_dir))
    }

    /// Returns `true` when an active, non-terminal, unpaused task is blocked on user input,
    /// gate failure, execution failure, or timeout — holding the single execution slot
    /// until the operator resolves, pauses, completes, archives, or deletes it.
    fn is_task_holding_single_slot_blocked(
        entry: &crate::model::TaskEntry,
        active_dir: &Path,
    ) -> bool {
        if entry.archived
            || entry.deleted_at.is_some()
            || entry.paused
            || entry.status.lifecycle() == crate::model::TaskStatus::Completed
        {
            return false;
        }
        if entry
            .user_input
            .as_deref()
            .is_some_and(|u| u.eq_ignore_ascii_case("waiting"))
        {
            return true;
        }
        if matches!(
            entry.status,
            crate::model::TaskStatus::Failed
                | crate::model::TaskStatus::TimedOut
                | crate::model::TaskStatus::VerifyFail
                | crate::model::TaskStatus::QualityGateFail
        ) {
            return true;
        }
        let task_dir = active_dir.join(format!("{}-{}", entry.code.as_str(), entry.slug));
        task_dir.join(".waiting-answer").is_file()
    }

    #[cfg(test)]
    pub(super) fn dispatch_waiting_tasks(
        store: &crate::db::SqliteStore,
        dir: &Path,
        mut admit: impl FnMut(
            &crate::model::TaskEntry,
            &[crate::model::TaskEntry],
        ) -> std::result::Result<TaskAdmission, HttpResponse>,
    ) {
        // Serialise selection and launch with cancellation, Start, Resume, Settings and reaper release.
        let _control = super::coordinator::ExecutionCoordinator::default_shared().lock();
        let Ok(queue) = store.queued_tasks() else {
            return;
        };
        if queue.is_empty() {
            return;
        }
        let limit = store.get_app_settings().map(|s| s.parallelism).unwrap_or(1);
        let global_slot_dirs = Self::collect_global_slot_dirs(Some(store), Some(dir), None, None);
        let occupied_count = Self::inspect_global_slots(&global_slot_dirs).occupied_count;
        if occupied_count >= limit {
            return;
        }

        let index_path = dir.join("index.json");
        if limit == 1 && index_path.is_file() {
            if let Ok(snapshot) = crate::queue::TaskQueue::load_existing_index(&index_path) {
                if let Some(blocker) = Self::find_single_slot_blocker(limit, &snapshot, dir) {
                    Self::log_queue_dispatch_defer(&format!(
                        "single slot held by blocked task {} (status {}); deferring queued tasks",
                        blocker.code.as_str(),
                        blocker.status.as_str()
                    ));
                    return;
                }
            }
        }
        let mut available_slots = limit - occupied_count;
        for code in queue {
            if available_slots == 0 {
                break;
            }
            if !Self::is_start_task_code(&code) {
                continue;
            }
            // Reject special files before reading, then require a complete snapshot.
            // If the path disappears between operations, the read still fails closed.
            if !index_path.is_file() {
                break;
            }
            let Ok(tasks) = crate::queue::TaskQueue::load_existing_index(&index_path) else {
                break;
            };
            let Some(entry) = tasks.iter().find(|entry| entry.code.as_str() == code) else {
                let _ = store.dequeue_task(&code);
                continue;
            };
            if entry.archived
                || entry.deleted_at.is_some()
                || entry.status.lifecycle() == crate::model::TaskStatus::Completed
            {
                let _ = store.dequeue_task(&code);
                continue;
            }
            match admit(entry, &tasks) {
                Ok(TaskAdmission::Started(_)) => {
                    available_slots -= 1;
                }
                Ok(TaskAdmission::Queued(_)) => {
                    if Self::inspect_global_slots(&global_slot_dirs).occupied_count >= limit {
                        break;
                    }
                }
                Err(resp) if resp.status == HttpStatus::TooManyRequests => {
                    break;
                }
                Err(resp) => {
                    let detail = String::from_utf8_lossy(&resp.body);
                    Self::log_queue_dispatch_skip(
                        &code,
                        &format!(
                            "admission rejected status={} detail={}",
                            resp.status.code(),
                            detail.trim()
                        ),
                    );
                }
            }
        }
    }

    pub(super) fn dispatch_queued_task_with_coordinator(
        coordinator: &ExecutionCoordinator,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) {
        let _guard = coordinator.lock();
        Self::dispatch_queued_task_with_wake(db, active_dir, repo_root, worker_db_path, queue_wake);
    }
}
