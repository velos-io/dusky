use super::engine::HttpServer;
use super::http::*;
use super::process_tree::terminate_pid;
use super::workspace::*;
use serde::Deserialize;
use std::path::{Path, PathBuf};

impl HttpServer {
    fn find_matching_task_dirs(
        parent_dir: &Path,
        code: &str,
        skip_bin: bool,
    ) -> Vec<std::fs::DirEntry> {
        let mut matching = Vec::new();
        let prefix = format!("{}-", code.to_ascii_uppercase());
        if let Ok(entries) = std::fs::read_dir(parent_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let allowed = !skip_bin || name != ".bin";
                if allowed
                    && (name.eq_ignore_ascii_case(code)
                        || name.to_ascii_uppercase().starts_with(&prefix))
                    && entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false)
                {
                    matching.push(entry);
                }
            }
        }
        matching
    }

    fn ensure_task_not_running_and_release_slots(
        active_dir: &Path,
        code: &str,
    ) -> std::result::Result<(), HttpResponse> {
        let index_path = active_dir.join("index.json");
        if index_path.is_file() {
            if let Ok(tasks) = crate::queue::TaskQueue::load_index(&index_path) {
                if let Some(entry) = tasks
                    .iter()
                    .find(|t| t.code.as_str().eq_ignore_ascii_case(code))
                {
                    if !entry.paused && entry.pid.is_some() {
                        return Err(HttpResponse::error(
                            HttpStatus::Conflict,
                            "Cannot delete a task while it is currently running",
                        ));
                    }
                }
            }
        }

        let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
        for slot in crate::slot::SlotManager::list_active_slots(&slots_dir) {
            if slot.task_code.eq_ignore_ascii_case(code) {
                terminate_pid(slot.pid);
                let _ = crate::slot::SlotManager::release_slot_for_task(&slots_dir, code);
            }
        }
        Ok(())
    }

    fn move_task_workspaces_to_bin(
        active_dir: &Path,
        code: &str,
    ) -> std::result::Result<Option<(PathBuf, PathBuf)>, HttpResponse> {
        let matching_entries = Self::find_matching_task_dirs(active_dir, code, true);
        if matching_entries.is_empty() {
            return Ok(None);
        }

        let bin_dir = active_dir.join(".bin");
        if bin_dir.exists() && !bin_dir.is_dir() {
            return Err(HttpResponse::error(
                HttpStatus::InternalServerError,
                format!(
                    "Cannot move workspace to recycle bin: {} is not a directory",
                    bin_dir.display()
                ),
            ));
        }
        if let Err(e) = std::fs::create_dir_all(&bin_dir) {
            return Err(HttpResponse::error(
                HttpStatus::InternalServerError,
                format!("Failed to create recycle bin directory: {}", e),
            ));
        }

        let mut moved_workspace = None;
        for entry in matching_entries {
            let dest = bin_dir.join(entry.file_name());
            if dest.exists() {
                return Err(HttpResponse::error(
                    HttpStatus::Conflict,
                    format!(
                        "Cannot delete task: destination already exists in recycle bin at {}",
                        dest.display()
                    ),
                ));
            }
            let src = entry.path();
            if let Err(e) = std::fs::rename(&src, &dest) {
                return Err(HttpResponse::error(
                    HttpStatus::InternalServerError,
                    format!("Failed to move task workspace to recycle bin: {}", e),
                ));
            }
            moved_workspace = Some((src, dest));
        }
        Ok(moved_workspace)
    }

    fn rollback_workspace_move(moved_workspace: &Option<(PathBuf, PathBuf)>) {
        if let Some((ref src, ref dest)) = moved_workspace {
            let _ = std::fs::rename(dest, src);
        }
    }

    fn sync_index_entry_to_db(active_dir: &Path, store: &crate::db::SqliteStore, code: &str) {
        let index_path = active_dir.join("index.json");
        if index_path.is_file() {
            if let Ok(tasks) = crate::queue::TaskQueue::load_index(&index_path) {
                if let Some(entry) = tasks
                    .iter()
                    .find(|t| t.code.as_str().eq_ignore_ascii_case(code))
                {
                    let _ = store.upsert_task(entry);
                }
            }
        }
    }

    fn restore_task_workspaces_from_bin(
        active_dir: &Path,
        code: &str,
    ) -> std::result::Result<Option<(PathBuf, PathBuf)>, HttpResponse> {
        let bin_dir = active_dir.join(".bin");
        if !bin_dir.is_dir() {
            return Ok(None);
        }

        let mut restored_workspace = None;
        for entry in Self::find_matching_task_dirs(&bin_dir, code, false) {
            let dest = active_dir.join(entry.file_name());
            if dest.exists() {
                return Err(HttpResponse::error(
                    HttpStatus::Conflict,
                    format!(
                        "Cannot restore task: destination already exists at {}",
                        dest.display()
                    ),
                ));
            }
            let src = entry.path();
            if let Err(e) = std::fs::rename(&src, &dest) {
                return Err(HttpResponse::error(
                    HttpStatus::InternalServerError,
                    format!("Failed to restore task workspace from recycle bin: {}", e),
                ));
            }
            restored_workspace = Some((src, dest));
        }
        Ok(restored_workspace)
    }

    fn build_restored_task_entry(
        code: &str,
        db: Option<&crate::db::SqliteStore>,
        restored_workspace: Option<&(PathBuf, PathBuf)>,
    ) -> Option<crate::model::TaskEntry> {
        if let Some(store) = db {
            return store.query_tasks().ok().and_then(|all| {
                all.into_iter()
                    .find(|t| t.code.as_str().eq_ignore_ascii_case(code))
            });
        }
        let (_, dest) = restored_workspace?;
        let dir_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let slug = match dir_name.split_once('-') {
            Some((_, suffix)) => suffix.to_string(),
            None => code.to_string(),
        };
        crate::model::TaskCode::new(code)
            .ok()
            .map(|task_code| crate::model::TaskEntry {
                code: task_code,
                slug: slug.clone(),
                title: slug,
                status: crate::model::TaskStatus::TaskCreated,
                priority: "HIGH".to_string(),
                created: "".to_string(),
                last_updated: "".to_string(),
                description: None,
                commit: None,
                user_input: None,
                paused: true,
                pid: None,
                blocked_by: Vec::new(),
                mode: None,
                cli_override: None,
                archived: false,
                started_at: None,
                archived_at: None,
                deleted_at: None,
                target_repos: Vec::new(),
                worktree_name: None,
                worktree_path: None,
                worktree_key: None,
                branch: None,
                rebase_on_complete: None,
                merge_on_complete: None,
                merged_at: None,
            })
    }

    fn locate_or_scaffold_task_dir(
        active_dir: &Path,
        index_path: &Path,
        code: &str,
    ) -> Option<PathBuf> {
        find_task_dir(active_dir, code).or_else(|| {
            if index_path.is_file() {
                if let Ok(tasks) = crate::queue::TaskQueue::load_index(index_path) {
                    if let Some(entry) = tasks
                        .iter()
                        .find(|t| t.code.as_str().eq_ignore_ascii_case(code))
                    {
                        let task_dir = active_dir.join(format!("{}-{}", entry.code, entry.slug));
                        let _ = std::fs::create_dir_all(&task_dir);
                        return Some(task_dir);
                    }
                }
            }
            None
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_verdict_commentary_if_needed(
        store: &crate::db::SqliteStore,
        code: &str,
        phase_trimmed: &str,
        verdict_trimmed: &str,
        is_pass: bool,
        reason: Option<&str>,
        reviewer: &str,
        rollback_to: Option<&str>,
        created_at: &str,
    ) {
        let should_record = !is_pass
            || reason.is_some_and(|r| {
                !r.eq_ignore_ascii_case("Operator review override")
                    && !r.eq_ignore_ascii_case("Approved by operator")
            });
        if !should_record {
            return;
        }
        let target_phase = if !is_pass {
            rollback_to.unwrap_or(phase_trimmed)
        } else {
            "any"
        };
        let note_text = reason.unwrap_or(if is_pass {
            "Gate approved by operator"
        } else {
            "Gate rejected by operator; rework required"
        });
        let commentary_msg = format!(
            "Gate {} ({}) by {}: {}",
            phase_trimmed,
            verdict_trimmed.to_uppercase(),
            reviewer,
            note_text
        );
        let _ = store.reset_commentary_consumed(code);
        let _ = store.record_commentary(crate::db::NewCommentaryParams {
            task_code: code,
            target_phase,
            commentary: &commentary_msg,
            author: reviewer,
            created_at,
        });
    }

    fn is_task_in_review_done(index_path: &Path, code: &str) -> bool {
        if !index_path.is_file() {
            return false;
        }
        crate::queue::TaskQueue::load_index(index_path)
            .ok()
            .and_then(|tasks| {
                tasks
                    .into_iter()
                    .find(|t| t.code.as_str().eq_ignore_ascii_case(code))
            })
            .is_some_and(|t| t.status.lifecycle() == crate::model::TaskStatus::ReviewDone)
    }

    fn apply_verdict_to_status_log(
        status_log_path: &Path,
        stage_kind: crate::model::StageKind,
        is_pass: bool,
        verdict_trimmed: &str,
        promote_to_completed: bool,
        rollback_to: Option<&str>,
        created_at: &str,
    ) {
        let mut status_log_state = if status_log_path.exists() {
            crate::status_log::StatusLog::load_from_file(status_log_path).unwrap_or_default()
        } else {
            crate::status_log::StatusLog::default()
        };

        if is_pass {
            for stage in crate::status_log::StatusLog::ALL_STAGES {
                if stage <= stage_kind && status_log_state.get_stage_status(stage) == "failed" {
                    status_log_state.set_stage_status(
                        stage,
                        "complete",
                        Some("pass"),
                        None,
                        Some(created_at),
                    );
                }
            }
            status_log_state.set_stage_status(
                stage_kind,
                "complete",
                Some(verdict_trimmed),
                None,
                Some(created_at),
            );
            if promote_to_completed {
                for stage in crate::status_log::StatusLog::SDLC_STAGES {
                    status_log_state.set_stage_status(
                        stage,
                        "complete",
                        Some("pass"),
                        None,
                        Some(created_at),
                    );
                }
            }
        } else {
            let rollback_stage = rollback_to
                .and_then(crate::model::StageKind::from_str_relaxed)
                .unwrap_or(stage_kind);
            status_log_state.rollback_from_stage(rollback_stage);
            status_log_state.set_stage_status(
                stage_kind,
                "failed",
                Some(verdict_trimmed),
                None,
                Some(created_at),
            );
        }
        let _ = status_log_state.save_to_file(status_log_path);
    }

    fn resolve_or_create_question_id(
        task_dir: &Path,
        waiting_file: &Path,
        code: &str,
        question_raw: &str,
    ) -> String {
        let qid_file = task_dir.join(".waiting-question-id");
        if qid_file.is_file() {
            if let Some(existing) = std::fs::read_to_string(&qid_file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                return existing;
            }
        }
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        code.hash(&mut hasher);
        question_raw.hash(&mut hasher);
        let mtime = std::fs::metadata(waiting_file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        mtime.hash(&mut hasher);
        let id = format!("qid-{:016x}", hasher.finish());
        let _ = std::fs::write(&qid_file, &id);
        id
    }

    fn publish_answer_atomically(
        task_dir: &Path,
        answer_file: &Path,
        answer: &str,
    ) -> std::io::Result<()> {
        static ANSWER_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tmp_seq = ANSWER_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_answer = task_dir.join(format!(".answer.tmp.{}.{}", std::process::id(), tmp_seq));
        let publish_result = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp_answer)?;
            file.write_all(answer.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp_answer, answer_file)?;
            Ok(())
        })();
        if publish_result.is_err() {
            let _ = std::fs::remove_file(&tmp_answer);
        }
        publish_result
    }

    fn handle_delete_task(
        code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
    ) -> HttpResponse {
        if code.is_empty() {
            return HttpResponse::error(HttpStatus::BadRequest, "Missing task code in path");
        }

        let clock = crate::traits::SystemClock::new();
        use crate::traits::Clock;
        let now_iso = clock.now_iso8601();

        let moved_workspace = if let Some(dir) = active_dir {
            if let Err(err_resp) = Self::ensure_task_not_running_and_release_slots(dir, code) {
                return err_resp;
            }
            match Self::move_task_workspaces_to_bin(dir, code) {
                Ok(moved) => moved,
                Err(err_resp) => return err_resp,
            }
        } else {
            None
        };

        if let Some(store) = db {
            if let Some(dir) = active_dir {
                Self::sync_index_entry_to_db(dir, store, code);
            }

            if let Err(e) = store.soft_delete_task(code, &now_iso) {
                Self::rollback_workspace_move(&moved_workspace);
                return HttpResponse::error(
                    HttpStatus::InternalServerError,
                    format!("Failed to soft delete task in database: {}", e),
                );
            }
        }

        if let Some(dir) = active_dir {
            let index_path = dir.join("index.json");
            if index_path.is_file() {
                if let Ok(task_code_obj) = crate::model::TaskCode::new(code) {
                    if let Err(e) = crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                        tasks.retain(|t| t.code != task_code_obj);
                        Ok(())
                    }) {
                        if let Some(store) = db {
                            let _ = store.restore_task(code);
                        }
                        Self::rollback_workspace_move(&moved_workspace);
                        return HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to remove task from index.json: {}", e),
                        );
                    }
                }
            }
        }

        HttpResponse::json(
            HttpStatus::Ok,
            &serde_json::json!({
                "status": "deleted",
                "task_code": code,
                "message": "Task moved to recycle bin"
            }),
        )
        .unwrap_or_else(|_| HttpResponse::new(HttpStatus::InternalServerError, Vec::new()))
    }

    fn handle_restore_task(
        code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
    ) -> HttpResponse {
        if code.is_empty() {
            return HttpResponse::error(HttpStatus::BadRequest, "Missing task code in path");
        }

        let restored_workspace = if let Some(dir) = active_dir {
            match Self::restore_task_workspaces_from_bin(dir, code) {
                Ok(restored) => restored,
                Err(err_resp) => return err_resp,
            }
        } else {
            None
        };

        if let Some(store) = db {
            if let Err(e) = store.restore_task(code) {
                Self::rollback_workspace_move(&restored_workspace);
                return HttpResponse::error(
                    HttpStatus::InternalServerError,
                    format!("Failed to restore task in database: {}", e),
                );
            }
        }

        if let Some(dir) = active_dir {
            let index_path = dir.join("index.json");
            if index_path.is_file() {
                let task_to_restore =
                    Self::build_restored_task_entry(code, db, restored_workspace.as_ref());

                if let Some(restored_task) = task_to_restore {
                    if let Err(e) = crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                        if !tasks.iter().any(|t| t.code == restored_task.code) {
                            tasks.push(restored_task.clone());
                        }
                        Ok(())
                    }) {
                        if let Some(store) = db {
                            let clock = crate::traits::SystemClock::new();
                            use crate::traits::Clock;
                            let _ = store.soft_delete_task(code, &clock.now_iso8601());
                        }
                        Self::rollback_workspace_move(&restored_workspace);
                        return HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to restore task in index.json: {}", e),
                        );
                    }
                }
            }
        }

        HttpResponse::json(
            HttpStatus::Ok,
            &serde_json::json!({
                "status": "restored",
                "task_code": code,
                "message": "Task restored from recycle bin"
            }),
        )
        .unwrap_or_else(|_| HttpResponse::new(HttpStatus::InternalServerError, Vec::new()))
    }

    pub(super) fn handle_task_action_routes(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
    ) -> Option<HttpResponse> {
        let resp = match (req.method.clone(), req.path.as_str()) {
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/verdict") => {
                let code = Self::route_segment(p, "/api/tasks/", "/verdict");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                #[derive(Deserialize)]
                struct GateOverridePayload {
                    phase: String,
                    verdict: String,
                    #[serde(default)]
                    reason: Option<String>,
                    #[serde(default)]
                    reviewer: Option<String>,
                    #[serde(default)]
                    action: Option<String>,
                    #[serde(default)]
                    rollback_to: Option<String>,
                }

                match serde_json::from_slice::<GateOverridePayload>(&req.body) {
                    Ok(override_req) => {
                        let phase_trimmed = override_req.phase.trim().to_lowercase();
                        let valid_phases = [
                            "requirement",
                            "design",
                            "implement",
                            "verify",
                            "review",
                            "git-commit",
                            "commit",
                        ];
                        if !valid_phases.contains(&phase_trimmed.as_str()) {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                format!(
                                    "Invalid phase '{}'. Expected one of: {}",
                                    override_req.phase,
                                    valid_phases.join(", ")
                                ),
                            ));
                        }

                        let verdict_trimmed = override_req.verdict.trim().to_lowercase();
                        if verdict_trimmed != "pass" && verdict_trimmed != "fail" {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                "Invalid verdict. Expected 'pass' or 'fail'",
                            ));
                        }

                        let reviewer = override_req.reviewer.as_deref().unwrap_or("operator");
                        let reason = override_req
                            .reason
                            .as_deref()
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty());
                        let action_opt = override_req
                            .action
                            .as_deref()
                            .map(|s| s.trim().to_lowercase());
                        let rollback_to_opt = override_req
                            .rollback_to
                            .as_deref()
                            .map(|s| s.trim().to_lowercase());
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let created_at = clock.now_iso8601();
                        let is_pass = crate::flow::FlowEngine::is_pass_verdict(&verdict_trimmed);

                        let dir = match active_dir {
                            Some(d) => d,
                            None => {
                                return Some(HttpResponse::error(
                                    HttpStatus::BadRequest,
                                    "Active queue directory not configured",
                                ));
                            }
                        };

                        let index_path = dir.join("index.json");
                        let stage_kind = crate::model::StageKind::from_str_relaxed(&phase_trimmed);

                        let path = match Self::locate_or_scaffold_task_dir(dir, &index_path, code) {
                            Some(p) => p,
                            None => {
                                return Some(HttpResponse::error(
                                    HttpStatus::NotFound,
                                    "Task not found",
                                ));
                            }
                        };

                        let _claim_guard = match crate::claim::acquire(
                            &path,
                            crate::claim::EntryPoint::Flow,
                            &clock,
                        ) {
                            Ok(crate::claim::ClaimOutcome::Acquired(g)) => g,
                            Ok(crate::claim::ClaimOutcome::Busy(b)) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::Conflict,
                                    format!(
                                        "Task {} is currently locked: {}",
                                        code,
                                        b.describe_owner()
                                    ),
                                ));
                            }
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to acquire claim: {}", e),
                                ));
                            }
                        };

                        if let Some(store) = db {
                            if let Err(e) =
                                store.record_gate_override(crate::db::NewGateOverrideParams {
                                    task_code: code,
                                    phase: &phase_trimmed,
                                    verdict: &verdict_trimmed,
                                    reason,
                                    reviewer,
                                    created_at: &created_at,
                                })
                            {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to persist gate override: {}", e),
                                ));
                            }

                            Self::record_verdict_commentary_if_needed(
                                store,
                                code,
                                &phase_trimmed,
                                &verdict_trimmed,
                                is_pass,
                                reason,
                                reviewer,
                                rollback_to_opt.as_deref(),
                                &created_at,
                            );
                        }

                        let mut applied_status_label = "applied".to_string();

                        let existing_in_review = Self::is_task_in_review_done(&index_path, code);

                        let promote_to_completed = is_pass
                            && (action_opt.as_deref() == Some("promote")
                                || stage_kind == Some(crate::model::StageKind::Commit)
                                || (stage_kind == Some(crate::model::StageKind::Review)
                                    && action_opt.as_deref() != Some("pass_only")
                                    && action_opt.as_deref() != Some("advance_and_run")
                                    && existing_in_review));

                        let status_log = path.join("status.log");
                        if let Some(stage) = stage_kind {
                            Self::apply_verdict_to_status_log(
                                &status_log,
                                stage,
                                is_pass,
                                &verdict_trimmed,
                                promote_to_completed,
                                rollback_to_opt.as_deref(),
                                &created_at,
                            );
                        }

                        use std::io::Write;
                        if let Ok(mut file) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&status_log)
                        {
                            let sanitized_reviewer = reviewer.replace(['\r', '\n'], " ");
                            let reason_str = reason.unwrap_or("none");
                            let mut lines = reason_str.lines();
                            if let Some(first_line) = lines.next() {
                                let _ = writeln!(
                                    file,
                                    "# manual gate verdict override: {} -> {} by {}: {} at {}",
                                    phase_trimmed,
                                    verdict_trimmed,
                                    sanitized_reviewer,
                                    first_line,
                                    created_at
                                );
                                for line in lines {
                                    let _ = writeln!(file, "#   {line}");
                                }
                            }
                        }

                        if !is_pass {
                            let commentary_file = path.join("commentary.md");
                            if let Ok(mut file) = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(&commentary_file)
                            {
                                let target_phase =
                                    rollback_to_opt.as_deref().unwrap_or(&phase_trimmed);
                                let note_text =
                                    reason.unwrap_or("Gate rejected by operator; rework required");
                                let _ = writeln!(
                                    file,
                                    "### [{}] Target: {} (by {})\nGate {} rejected: {}\n",
                                    created_at, target_phase, reviewer, phase_trimmed, note_text
                                );
                            }
                        }

                        if index_path.is_file() {
                            if let Ok(task_code_obj) = crate::model::TaskCode::new(code) {
                                let mut updated_status_opt: Option<crate::model::TaskStatus> = None;
                                let _ = crate::queue::TaskQueue::update_index(
                                    &index_path,
                                    |tasks| {
                                        for t in tasks.iter_mut() {
                                            if t.code
                                                .as_str()
                                                .eq_ignore_ascii_case(task_code_obj.as_str())
                                            {
                                                if is_pass {
                                                    if promote_to_completed {
                                                        t.status =
                                                            crate::model::TaskStatus::Completed;
                                                        t.paused = false;
                                                        t.pid = None;
                                                        t.user_input = None;
                                                        crate::queue::TaskQueue::clear_task_wait_artifacts(&path);
                                                    } else if let Some(phase) = stage_kind {
                                                        t.status = phase.task_status(false);
                                                        t.paused = action_opt.as_deref()
                                                            == Some("pass_only");
                                                    }
                                                } else {
                                                    t.status = stage_kind
                                                        .map(|phase| phase.failure_status())
                                                        .unwrap_or(
                                                            crate::model::TaskStatus::Failed,
                                                        );
                                                    t.paused = true;
                                                    t.pid = None;
                                                }
                                                t.last_updated = created_at.clone();
                                                updated_status_opt = Some(t.status);
                                                break;
                                            }
                                        }
                                        Ok(())
                                    },
                                );
                                if let Some(new_status) = updated_status_opt {
                                    applied_status_label = new_status.as_str().to_string();
                                    if let Some(store) = db {
                                        let _ = store.migrate_tasks_from_index(&index_path);
                                    }
                                }
                            }
                        }

                        let res = GateOverrideResponse {
                            task_code: code.to_string(),
                            phase: phase_trimmed,
                            verdict: verdict_trimmed,
                            status: "applied".to_string(),
                            message: format!(
                                "Gate verdict override recorded for task {code} ({applied_status_label})"
                            ),
                        };

                        HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize verdict override response",
                            )
                        })
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {}", e),
                    ),
                }
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/rerun") => {
                let code = Self::route_segment(p, "/api/tasks/", "/rerun");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                let dir = match active_dir {
                    Some(dir) => dir,
                    None => {
                        return Some(HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Active queue directory not configured",
                        ));
                    }
                };

                let task_dir = match find_task_dir(dir, code) {
                    Some(p) => p,
                    None => {
                        return Some(HttpResponse::error(
                            HttpStatus::NotFound,
                            format!("Task {} not found", code),
                        ));
                    }
                };

                match serde_json::from_slice::<RerunStageRequest>(&req.body) {
                    Ok(rerun_req) => {
                        let phase_trimmed = rerun_req.phase.trim().to_lowercase();
                        let target_stage = match crate::model::StageKind::from_str_relaxed(
                            &phase_trimmed,
                        ) {
                            Some(s) if s != crate::model::StageKind::Task => s,
                            _ => {
                                return Some(HttpResponse::error(HttpStatus::BadRequest, format!("Invalid stage '{}'. Expected one of: requirement, design, implement, verify, review, git-commit",
                                        rerun_req.phase
                                    )));
                            }
                        };

                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let _claim_guard = match crate::claim::acquire(
                            &task_dir,
                            crate::claim::EntryPoint::Flow,
                            &clock,
                        ) {
                            Ok(crate::claim::ClaimOutcome::Acquired(guard)) => guard,
                            Ok(crate::claim::ClaimOutcome::Busy(info)) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::Conflict,
                                    format!(
                                        "Task {} is currently being executed ({}); cannot perform stage rollback. Retry after execution finishes.",
                                        code,
                                        info.describe_owner()
                                    ),
                                ));
                            }
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to acquire task execution claim: {}", e),
                                ));
                            }
                        };

                        let operator = rerun_req.operator.as_deref().unwrap_or("operator");
                        let reason = rerun_req
                            .reason
                            .as_deref()
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty());
                        let created_at = clock.now_iso8601();

                        let mut reset_phases: Vec<String> = Vec::new();

                        let status_log_path = task_dir.join("status.log");
                        if status_log_path.exists() {
                            if let Ok(mut status_log) =
                                crate::status_log::StatusLog::load_from_file(&status_log_path)
                            {
                                let reset_kinds = status_log.rollback_from_stage(target_stage);
                                reset_phases =
                                    reset_kinds.iter().map(|k| k.as_str().to_string()).collect();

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
                                            phase_trimmed,
                                            sanitized_operator,
                                            first_line,
                                            created_at
                                        );
                                        for line in lines {
                                            let _ = writeln!(file, "#   {line}");
                                        }
                                    }
                                }
                            }
                        }

                        let index_path = dir.join("index.json");
                        if index_path.is_file() {
                            if let Ok(task_code_obj) = crate::model::TaskCode::new(code) {
                                let _ =
                                    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                                        for t in tasks.iter_mut() {
                                            if t.code
                                                .as_str()
                                                .eq_ignore_ascii_case(task_code_obj.as_str())
                                            {
                                                t.status = crate::model::TaskStatus::TaskStarted;
                                                t.paused = false;
                                                t.last_updated = created_at.clone();
                                                break;
                                            }
                                        }
                                        Ok(())
                                    });
                                if let Some(store) = db {
                                    let _ = store.migrate_tasks_from_index(&index_path);
                                }
                            }
                        }

                        let reason_str = reason.unwrap_or("selective rerun requested");
                        let commentary_msg = format!(
                            "Stage rollback to {} by {}: {}",
                            phase_trimmed, operator, reason_str
                        );

                        if let Some(store) = db {
                            let _ = store.reset_commentary_consumed(code);
                            let _ = store.record_commentary(crate::db::NewCommentaryParams {
                                task_code: code,
                                target_phase: &phase_trimmed,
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
                                created_at, phase_trimmed, operator, commentary_msg
                            );
                        }

                        let res = RerunStageResponse {
                            task_code: code.to_string(),
                            target_phase: phase_trimmed.clone(),
                            status: "rolled_back".to_string(),
                            reset_phases: reset_phases.clone(),
                            message: format!(
                                "Pipeline rolled back to {} for task {code}",
                                phase_trimmed
                            ),
                        };

                        HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize rerun response",
                            )
                        })
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {}", e),
                    ),
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/input") => {
                let code = Self::route_segment(p, "/api/tasks/", "/input");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                let mut waiting = false;
                let mut question = None;
                let mut question_id = None;
                let mut updated_at = None;

                if let Some(dir) = active_dir {
                    if let Some(task_dir) = find_task_dir(dir, code) {
                        let waiting_file = task_dir.join(".waiting-answer");
                        if waiting_file.is_file() {
                            if let Ok(question_raw) = std::fs::read_to_string(&waiting_file) {
                                waiting = true;
                                question = Some(question_raw.trim().to_string());
                                question_id = Some(Self::resolve_or_create_question_id(
                                    &task_dir,
                                    &waiting_file,
                                    code,
                                    &question_raw,
                                ));
                                let clock = crate::traits::SystemClock::new();
                                use crate::traits::Clock;
                                updated_at = Some(clock.now_iso8601());
                            }
                        }
                    }
                }

                let res = TaskInputStatusResponse {
                    task_code: code.to_string(),
                    waiting,
                    question,
                    question_id,
                    updated_at,
                };

                HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize input status response",
                    )
                })
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/input") => {
                let code = Self::route_segment(p, "/api/tasks/", "/input");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                match serde_json::from_slice::<TaskInputAnswerRequest>(&req.body) {
                    Ok(input_req) => {
                        let answer = input_req.answer.trim();
                        if answer.is_empty() {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                "Answer must not be empty",
                            ));
                        }

                        let Some(dir) = active_dir else {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Active directory unavailable",
                            ));
                        };

                        let Some(task_dir) = find_task_dir(dir, code) else {
                            return Some(HttpResponse::error(
                                HttpStatus::NotFound,
                                "Task directory not found",
                            ));
                        };

                        static TASK_INPUT_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
                            std::sync::OnceLock::new();
                        let _input_guard = TASK_INPUT_LOCK
                            .get_or_init(|| std::sync::Mutex::new(()))
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());

                        let waiting_file = task_dir.join(".waiting-answer");
                        if !waiting_file.is_file() {
                            return Some(HttpResponse::error(
                                HttpStatus::Conflict,
                                "No pending clarification question for task",
                            ));
                        }

                        let waiting_raw = std::fs::read_to_string(&waiting_file).ok();
                        let current_qid = waiting_raw.as_deref().map(|q| {
                            Self::resolve_or_create_question_id(&task_dir, &waiting_file, code, q)
                        });

                        if let Some(ref req_qid) = input_req.question_id {
                            if let Some(ref disk_qid) = current_qid {
                                if req_qid.trim() != disk_qid {
                                    return Some(HttpResponse::error(
                                        HttpStatus::Conflict,
                                        "Question identifier is stale or superseded",
                                    ));
                                }
                            }
                        }

                        let pending_question_text = waiting_raw
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());

                        let answer_file = task_dir.join(".answer");

                        if answer_file.is_file() {
                            if let Ok(existing) = std::fs::read_to_string(&answer_file) {
                                if existing.trim() == answer {
                                    let res = TaskInputAnswerResponse {
                                        task_code: code.to_string(),
                                        status: "delivered".to_string(),
                                        message: "Answer already accepted".to_string(),
                                        promoted_to_wwsd: None,
                                    };
                                    return Some(
                                        HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(
                                            |_| {
                                                HttpResponse::new(
                                                    HttpStatus::Ok,
                                                    b"{\"status\":\"delivered\"}".to_vec(),
                                                )
                                            },
                                        ),
                                    );
                                } else {
                                    return Some(HttpResponse::error(
                                        HttpStatus::Conflict,
                                        "Conflicting answer already submitted for this question",
                                    ));
                                }
                            }
                        }

                        let operator = input_req.operator.as_deref().unwrap_or("operator");
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let created_at = clock.now_iso8601();

                        if Self::publish_answer_atomically(&task_dir, &answer_file, answer).is_err()
                        {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to persist answer",
                            ));
                        }
                        drop(_input_guard);

                        let status_log_path = task_dir.join("status.log");
                        if status_log_path.exists() {
                            use std::io::Write;
                            if let Ok(mut file) = std::fs::OpenOptions::new()
                                .append(true)
                                .open(&status_log_path)
                            {
                                let sanitized_operator = operator.replace(['\r', '\n'], " ");
                                let mut lines = answer.lines();
                                if let Some(first_line) = lines.next() {
                                    let _ = writeln!(
                                        file,
                                        "# operator clarification answered by {}: {} at {}",
                                        sanitized_operator, first_line, created_at
                                    );
                                    for line in lines {
                                        let _ = writeln!(file, "#   {line}");
                                    }
                                }
                            }
                        }

                        let index_path = dir.join("index.json");
                        if index_path.is_file() {
                            if let Ok(task_code_obj) = crate::model::TaskCode::new(code) {
                                let _ =
                                    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                                        for t in tasks.iter_mut() {
                                            if t.code == task_code_obj {
                                                t.status = crate::model::TaskStatus::TaskStarted;
                                                t.paused = false;
                                                t.last_updated = created_at.clone();
                                                break;
                                            }
                                        }
                                        Ok(())
                                    });
                            }
                        }

                        if let Some(store) = db {
                            let commentary_msg = match pending_question_text.as_deref() {
                                Some(q) => {
                                    let q_inline =
                                        q.split_whitespace().collect::<Vec<_>>().join(" ");
                                    format!(
                                        "Clarification provided by {operator} | Question: {q_inline} | Answer: {answer}"
                                    )
                                }
                                None => format!("Clarification provided by {operator}: {answer}"),
                            };
                            let _ = store.record_commentary(crate::db::NewCommentaryParams {
                                task_code: code,
                                target_phase: "clarification",
                                commentary: &commentary_msg,
                                author: operator,
                                created_at: &created_at,
                            });
                        }

                        let promoted_to_wwsd = None;

                        let res = TaskInputAnswerResponse {
                            task_code: code.to_string(),
                            status: "delivered".to_string(),
                            message: format!("Clarification answer recorded for task {code}"),
                            promoted_to_wwsd,
                        };

                        HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize answer response",
                            )
                        })
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {}", e),
                    ),
                }
            }
            (HttpMethod::Post, "/api/tasks/archive-completed") => match db {
                Some(store) => {
                    let clock = crate::traits::SystemClock::new();
                    use crate::traits::Clock;
                    let now_iso = clock.now_iso8601();
                    let now_secs = crate::traits::SystemClock::parse_iso8601_to_unix_secs(&now_iso)
                        .unwrap_or(0);
                    let app_settings = store.get_app_settings().unwrap_or_default();
                    let report = store
                        .archive_completed_tasks_older_than_detailed(
                            app_settings.archive_days,
                            now_secs,
                            &now_iso,
                        )
                        .unwrap_or_default();

                    if let Some(dir) = active_dir {
                        let index_path = dir.join("index.json");
                        if index_path.is_file() {
                            if let Ok(db_tasks) = store.query_tasks() {
                                let archived_set: std::collections::HashSet<_> = db_tasks
                                    .into_iter()
                                    .filter(|t| t.archived)
                                    .map(|t| t.code)
                                    .collect();
                                let _ =
                                    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                                        for t in tasks.iter_mut() {
                                            if archived_set.contains(&t.code) {
                                                t.archived = true;
                                            }
                                        }
                                        Ok(())
                                    });
                            }
                        }
                    }

                    let payload = if report.skipped_invalid.is_empty() {
                        serde_json::json!({
                            "status": "ok",
                            "archived_count": report.archived_count
                        })
                    } else {
                        serde_json::json!({
                            "status": "ok",
                            "archived_count": report.archived_count,
                            "skipped_invalid": report.skipped_invalid
                        })
                    };
                    HttpResponse::json(HttpStatus::Ok, &payload).unwrap_or_else(|_| {
                        HttpResponse::new(HttpStatus::InternalServerError, Vec::new())
                    })
                }
                None => {
                    HttpResponse::error(HttpStatus::ServiceUnavailable, "Database not configured")
                }
            },
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/delete") => {
                let code = Self::route_segment(p, "/api/tasks/", "/delete");
                Self::handle_delete_task(code, db, active_dir)
            }
            (HttpMethod::Delete, p) if p.starts_with("/api/tasks/") => {
                let code = &p["/api/tasks/".len()..];
                Self::handle_delete_task(code, db, active_dir)
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/restore") => {
                let code = Self::route_segment(p, "/api/tasks/", "/restore");
                Self::handle_restore_task(code, db, active_dir)
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/archive") => {
                let code = Self::route_segment(p, "/api/tasks/", "/archive");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                let clock = crate::traits::SystemClock::new();
                use crate::traits::Clock;
                let now_iso = clock.now_iso8601();

                if let Some(dir) = active_dir {
                    let index_path = dir.join("index.json");
                    if index_path.is_file() {
                        if let Ok(tasks) = crate::queue::TaskQueue::load_index(&index_path) {
                            if let Some(entry) = tasks
                                .iter()
                                .find(|t| t.code.as_str().eq_ignore_ascii_case(code))
                            {
                                if let Some(store) = db {
                                    let _ = store.upsert_task(entry);
                                }
                            }
                        }
                    }
                }

                if let Some(store) = db {
                    let _ = store.archive_task(code, true, Some(&now_iso));
                }

                if let Some(dir) = active_dir {
                    let index_path = dir.join("index.json");
                    if index_path.is_file() {
                        if let Ok(task_code_obj) = crate::model::TaskCode::new(code) {
                            let _ = crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                                for t in tasks.iter_mut() {
                                    if t.code == task_code_obj {
                                        t.archived = true;
                                        t.archived_at = Some(now_iso.clone());
                                        break;
                                    }
                                }
                                Ok(())
                            });
                        }
                    }
                }

                HttpResponse::json(
                    HttpStatus::Ok,
                    &serde_json::json!({
                        "status": "ok",
                        "task_code": code,
                        "archived": true
                    }),
                )
                .unwrap_or_else(|_| HttpResponse::new(HttpStatus::InternalServerError, Vec::new()))
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/unarchive") => {
                let code = Self::route_segment(p, "/api/tasks/", "/unarchive");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                if let Some(store) = db {
                    let _ = store.archive_task(code, false, None);
                }

                if let Some(dir) = active_dir {
                    let index_path = dir.join("index.json");
                    if index_path.is_file() {
                        if let Ok(task_code_obj) = crate::model::TaskCode::new(code) {
                            let _ = crate::queue::TaskQueue::update_index(&index_path, |tasks| {
                                for t in tasks.iter_mut() {
                                    if t.code == task_code_obj {
                                        t.archived = false;
                                        t.archived_at = None;
                                        break;
                                    }
                                }
                                Ok(())
                            });
                        }
                    }
                }

                HttpResponse::json(
                    HttpStatus::Ok,
                    &serde_json::json!({
                        "status": "ok",
                        "task_code": code,
                        "archived": false
                    }),
                )
                .unwrap_or_else(|_| HttpResponse::new(HttpStatus::InternalServerError, Vec::new()))
            }

            _ => return None,
        };
        Some(resp)
    }
}
