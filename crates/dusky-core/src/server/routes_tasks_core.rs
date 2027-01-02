use super::engine::HttpServer;
use super::http::*;
use super::process_tree::terminate_process_tree;
use super::workspace::*;
use crate::error::OrchestratorError;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl HttpServer {
    fn enrich_analytics_from_status_log(
        analytics: &mut crate::db::TaskExecutionAnalytics,
        active_dir: Option<&Path>,
        task_code: &str,
    ) {
        let Some(dir) = active_dir else {
            return;
        };
        let Some(task_dir) = find_task_dir(dir, task_code) else {
            return;
        };
        let Ok(status_log) =
            crate::status_log::StatusLog::load_from_file(&task_dir.join("status.log"))
        else {
            return;
        };

        let mut prior_entries: Vec<crate::db::TaskAgentHistoryEntry> = Vec::new();
        for token in status_log.historical_agents() {
            let Some((phase_part, agent_part)) = token.split_once(':') else {
                continue;
            };
            let phase = phase_part.trim();
            let (provider_raw, model_opt) = match agent_part.split_once('@') {
                Some((p, m)) => (
                    p.trim(),
                    Some(m.trim().to_string()).filter(|s| !s.is_empty()),
                ),
                None => (agent_part.trim(), None),
            };
            if phase.is_empty() || provider_raw.is_empty() {
                continue;
            }
            let already_recorded = analytics.agent_history.iter().any(|entry| {
                entry.provider.eq_ignore_ascii_case(provider_raw)
                    && entry.model == model_opt
                    && entry.phases.iter().any(|p| p.eq_ignore_ascii_case(phase))
            });
            if already_recorded {
                continue;
            }
            if let Some(last) = prior_entries
                .last_mut()
                .filter(|e| e.provider.eq_ignore_ascii_case(provider_raw) && e.model == model_opt)
            {
                if !last.phases.iter().any(|p| p.eq_ignore_ascii_case(phase)) {
                    last.phases.push(phase.to_string());
                }
            } else {
                prior_entries.push(crate::db::TaskAgentHistoryEntry {
                    run_id: "prior-cli-run".to_string(),
                    provider: provider_raw.to_string(),
                    model: model_opt,
                    status: "rolled_back".to_string(),
                    started_at: String::new(),
                    completed_at: None,
                    duration_ms: None,
                    phases: vec![phase.to_string()],
                });
            }
        }

        let mut cli_current_entries: Vec<crate::db::TaskAgentHistoryEntry> = Vec::new();
        for stage in crate::status_log::StatusLog::ALL_STAGES {
            let Some(agent) = status_log.get_stage_agent(stage) else {
                continue;
            };
            let model = status_log.get_stage_model(stage).map(str::to_string);
            let phase_name = stage.as_str();

            if let Some(pt) = analytics
                .phase_timings
                .iter_mut()
                .find(|pt| pt.phase.eq_ignore_ascii_case(phase_name))
            {
                if pt.provider.is_none() {
                    pt.provider = Some(agent.to_string());
                }
                if pt.model.is_none() {
                    pt.model = model.clone();
                }
            } else {
                let completed = status_log
                    .get_stage_field(stage, "completed")
                    .map(str::to_string);
                let started = status_log
                    .get_stage_field(stage, "started")
                    .map(str::to_string)
                    .or_else(|| completed.clone())
                    .unwrap_or_default();
                analytics.phase_timings.push(crate::db::PhaseTimingSummary {
                    phase: phase_name.to_string(),
                    status: status_log.get_stage_status(stage).to_string(),
                    verdict: status_log.get_stage_verdict(stage).map(str::to_string),
                    duration_ms: None,
                    started_at: started,
                    completed_at: completed,
                    provider: Some(agent.to_string()),
                    model: model.clone(),
                });
            }

            let covered_in_sqlite = analytics.agent_history.iter().any(|entry| {
                entry.provider.eq_ignore_ascii_case(agent)
                    && entry
                        .phases
                        .iter()
                        .any(|p| p.eq_ignore_ascii_case(phase_name))
            });
            if !covered_in_sqlite {
                let completed = status_log
                    .get_stage_field(stage, "completed")
                    .map(str::to_string);
                if let Some(last) = cli_current_entries
                    .last_mut()
                    .filter(|e| e.provider.eq_ignore_ascii_case(agent) && e.model == model)
                {
                    if !last
                        .phases
                        .iter()
                        .any(|p| p.eq_ignore_ascii_case(phase_name))
                    {
                        last.phases.push(phase_name.to_string());
                    }
                    if completed.is_some() {
                        last.completed_at = completed;
                    }
                } else {
                    cli_current_entries.push(crate::db::TaskAgentHistoryEntry {
                        run_id: "status-log".to_string(),
                        provider: agent.to_string(),
                        model,
                        status: status_log.get_stage_status(stage).to_string(),
                        started_at: completed.clone().unwrap_or_default(),
                        completed_at: completed,
                        duration_ms: None,
                        phases: vec![phase_name.to_string()],
                    });
                }
            }
        }

        if !prior_entries.is_empty() || !cli_current_entries.is_empty() {
            prior_entries.append(&mut analytics.agent_history);
            prior_entries.append(&mut cli_current_entries);
            analytics.agent_history = prior_entries;
        }

        let mut agents: Vec<String> = Vec::new();
        for entry in &analytics.agent_history {
            let label =
                crate::db::format_agent_display_label(&entry.provider, entry.model.as_deref());
            if !label.is_empty() && !agents.iter().any(|existing| existing == &label) {
                agents.push(label);
            }
        }
        analytics.agents = agents;
    }

    fn parse_clarification_commentary(raw: &str) -> (Option<String>, String) {
        if let Some((_, rest)) = raw.split_once("| Question:") {
            if let Some((q, a)) = rest.split_once("| Answer:") {
                let q_trim = q.trim();
                let a_trim = a.trim();
                return (
                    if q_trim.is_empty() {
                        None
                    } else {
                        Some(q_trim.to_string())
                    },
                    a_trim.to_string(),
                );
            }
        }
        if let Some(after) = raw.strip_prefix("Clarification provided by ") {
            if let Some((_, answer)) = after.split_once(": ") {
                return (None, answer.trim().to_string());
            }
        }
        (None, raw.trim().to_string())
    }

    fn parse_spec_inflight_clarifications(spec_content: &str) -> Vec<(String, String, String)> {
        let mut results = Vec::new();
        let mut parts = spec_content.split("### In-Flight Clarification (");
        let _ = parts.next();
        for block in parts {
            let Some((ts, body)) = block.split_once(')') else {
                continue;
            };
            let timestamp = ts.trim().to_string();
            let scoped = body.split("\n### ").next().unwrap_or(body);
            let Some((_, after_q)) = scoped.split_once("**Question:**") else {
                continue;
            };
            let Some((q_raw, after_a)) = after_q.split_once("**User Answer:**") else {
                continue;
            };
            let question = q_raw.trim().to_string();
            let answer = after_a.trim().to_string();
            if !answer.is_empty() {
                results.push((timestamp, question, answer));
            }
        }
        results
    }

    pub(super) fn collect_task_chat_history(
        code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
    ) -> Vec<ChatAuditEntry> {
        let wwsd_entries = crate::wwsd::load_default_wwsd_entries();
        let mut history: Vec<ChatAuditEntry> = Vec::new();
        let mut seen_answers: Vec<String> = Vec::new();

        if let Some(store) = db {
            if let Ok(records) = store.query_commentary(code) {
                for rec in records {
                    let is_clarification = rec.target_phase.eq_ignore_ascii_case("clarification");
                    let (question, message) = if is_clarification {
                        Self::parse_clarification_commentary(&rec.commentary)
                    } else {
                        (None, rec.commentary.trim().to_string())
                    };
                    if is_clarification {
                        seen_answers.push(
                            message
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ")
                                .to_ascii_lowercase(),
                        );
                    }
                    let promoted = crate::wwsd::is_decision_promoted(
                        &wwsd_entries,
                        question.as_deref(),
                        &message,
                    );
                    history.push(ChatAuditEntry {
                        id: format!("commentary-{}", rec.id),
                        timestamp: rec.created_at,
                        kind: if is_clarification {
                            "qa".to_string()
                        } else {
                            "commentary".to_string()
                        },
                        phase: rec.target_phase,
                        author: rec.author,
                        question,
                        message,
                        status: if is_clarification {
                            "answered".to_string()
                        } else if rec.consumed {
                            "consumed".to_string()
                        } else {
                            "active".to_string()
                        },
                        promoted_to_wwsd: promoted,
                    });
                }
            }
        }

        if let Some(dir) = active_dir {
            if let Some(task_dir) = find_task_dir(dir, code) {
                let spec_path = task_dir.join("requirement-spec.md");
                if spec_path.is_file() {
                    if let Ok(spec_content) = std::fs::read_to_string(&spec_path) {
                        for (idx, (timestamp, question, answer)) in
                            Self::parse_spec_inflight_clarifications(&spec_content)
                                .into_iter()
                                .enumerate()
                        {
                            let norm_ans = answer
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ")
                                .to_ascii_lowercase();
                            if seen_answers.iter().any(|s| s == &norm_ans) {
                                continue;
                            }
                            let q_opt = if question.is_empty() {
                                None
                            } else {
                                Some(question)
                            };
                            let promoted = crate::wwsd::is_decision_promoted(
                                &wwsd_entries,
                                q_opt.as_deref(),
                                &answer,
                            );
                            history.push(ChatAuditEntry {
                                id: format!("spec-clarification-{idx}"),
                                timestamp,
                                kind: "qa".to_string(),
                                phase: "clarification".to_string(),
                                author: "operator".to_string(),
                                question: q_opt,
                                message: answer,
                                status: "answered".to_string(),
                                promoted_to_wwsd: promoted,
                            });
                        }
                    }
                }

                history.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));

                let waiting_file = task_dir.join(".waiting-answer");
                let answer_file = task_dir.join(".answer");
                if waiting_file.is_file() && !answer_file.is_file() {
                    if let Ok(q_raw) = std::fs::read_to_string(&waiting_file) {
                        let q_trimmed = q_raw.trim().to_string();
                        if !q_trimmed.is_empty() {
                            let clock = crate::traits::SystemClock::new();
                            use crate::traits::Clock;
                            let ts = clock.now_iso8601();
                            history.push(ChatAuditEntry {
                                id: "pending-question".to_string(),
                                timestamp: ts,
                                kind: "question".to_string(),
                                phase: "clarification".to_string(),
                                author: "agent".to_string(),
                                question: Some(q_trimmed.clone()),
                                message: q_trimmed,
                                status: "pending".to_string(),
                                promoted_to_wwsd: false,
                            });
                        }
                    }
                }
            }
        } else {
            history.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
        }

        history
    }

    pub(super) fn purge_expired_recycle_bin(
        store: &crate::db::SqliteStore,
        active_dir: &Path,
        now_secs: u64,
    ) {
        let Ok(purged) = store.purge_expired_bin(7, now_secs) else {
            return;
        };
        let bin_dir = active_dir.join(".bin");
        for (code, _) in purged {
            let prefix = format!("{}-", code.to_ascii_uppercase());
            if let Ok(entries) = std::fs::read_dir(&bin_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.eq_ignore_ascii_case(&code)
                        || name.to_ascii_uppercase().starts_with(&prefix)
                    {
                        let _ = std::fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
    }

    fn run_fast_db_housekeeping(
        store: &crate::db::SqliteStore,
        active_dir: &Path,
        now_secs: u64,
        now_iso: &str,
    ) {
        Self::purge_expired_recycle_bin(store, active_dir, now_secs);
        let app_settings = store.get_app_settings().unwrap_or_default();
        if app_settings.auto_archive && app_settings.archive_days > 0 {
            let _ = store.archive_completed_tasks_older_than(
                app_settings.archive_days,
                now_secs,
                now_iso,
            );
        }
    }

    fn sweep_repo_worktrees_if_enabled(
        store: &crate::db::SqliteStore,
        active_dir: &Path,
        repo_meta: Option<&crate::db::RepositoryRecord>,
        now_secs: u64,
    ) {
        let app_settings = store.get_app_settings().unwrap_or_default();
        if app_settings.auto_cleanup_worktrees && app_settings.worktree_cleanup_days > 0 {
            if let Some(repo) = repo_meta {
                let repo_path = Path::new(&repo.path);
                let slot_dirs = Self::collect_global_slot_dirs(
                    Some(store),
                    Some(active_dir),
                    Some(repo_path),
                    None,
                );
                let _ = crate::worktree_cleanup::sweep_merged_worktrees(
                    repo_path,
                    &slot_dirs,
                    app_settings.worktree_cleanup_days,
                    now_secs,
                );
            }
        }
    }

    pub(crate) fn tick_board_housekeeping(
        db: Option<&crate::db::SqliteStore>,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
    ) {
        let Some(store) = db else {
            return;
        };
        let clock = crate::traits::SystemClock::new();
        use crate::traits::Clock;
        let now_iso = clock.now_iso8601();
        let now_secs =
            crate::traits::SystemClock::parse_iso8601_to_unix_secs(&now_iso).unwrap_or(0);

        let repos = store.list_repositories().unwrap_or_default();
        if repos.is_empty() {
            if let Some(dir) = default_active_dir {
                Self::run_fast_db_housekeeping(store, dir, now_secs, &now_iso);
            }
            return;
        }

        let mut seen_dirs: std::collections::HashSet<std::path::PathBuf> =
            std::collections::HashSet::new();
        for repo in &repos {
            let repo_path = Path::new(&repo.path);
            let r_dir = resolve_repo_active_dir(repo_path, default_repo_root, default_active_dir);
            let canon = std::fs::canonicalize(&r_dir).unwrap_or_else(|_| r_dir.clone());
            if seen_dirs.insert(canon) {
                Self::run_fast_db_housekeeping(store, &r_dir, now_secs, &now_iso);
                Self::sweep_repo_worktrees_if_enabled(store, &r_dir, Some(repo), now_secs);
            }
        }
    }

    fn board_tasks_response_with_etag(req: &HttpRequest, tasks: &[BoardTask]) -> HttpResponse {
        let Ok(json_bytes) = serde_json::to_vec(tasks) else {
            return HttpResponse::error(
                HttpStatus::InternalServerError,
                "Failed to serialize tasks",
            );
        };
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in &json_bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        let etag = format!("W/\"{hash:016x}\"");
        let if_none_match = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
            .map(|(_, v)| v.trim());
        if if_none_match == Some(etag.as_str()) {
            let mut resp = HttpResponse::new(HttpStatus::NotModified, Vec::new());
            resp.headers.push(("ETag".to_string(), etag));
            resp.headers
                .push(("Cache-Control".to_string(), "no-cache".to_string()));
            return resp;
        }
        let mut resp = HttpResponse::new(HttpStatus::Ok, json_bytes);
        resp.headers.push((
            "Content-Type".to_string(),
            "application/json; charset=utf-8".to_string(),
        ));
        resp.headers.push(("ETag".to_string(), etag));
        resp.headers
            .push(("Cache-Control".to_string(), "no-cache".to_string()));
        resp
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_task_core_routes(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        task_db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
        control_plane: Option<&Arc<dyn crate::control_plane::TaskControlPlane>>,
    ) -> Option<HttpResponse> {
        let resp = match (req.method.clone(), req.path.as_str()) {
            (HttpMethod::Get, "/api/tasks") => {
                let registered_repos = db
                    .and_then(|store| store.list_repositories().ok())
                    .unwrap_or_default();
                if !registered_repos.is_empty() {
                    let selected_paths: std::collections::HashSet<String> = registered_repos
                        .iter()
                        .filter(|r| r.selected)
                        .map(|r| r.path.clone())
                        .collect();
                    if selected_paths.is_empty() {
                        return Some(Self::board_tasks_response_with_etag(req, &[]));
                    }
                    let sync_db = selected_paths.len() == 1 && registered_repos.len() == 1;
                    let mut aggregated: Vec<BoardTask> = Vec::new();
                    for repo in &registered_repos {
                        let r_dir =
                            resolve_repo_active_dir(Path::new(&repo.path), repo_root, active_dir);
                        let mut repo_tasks: Vec<BoardTask> = Vec::new();
                        if r_dir.join("index.json").is_file() {
                            let repo_cp =
                                super::orchestrator::ExecutionOrchestrator::scoped_control_plane(
                                    control_plane,
                                    active_dir,
                                    &r_dir,
                                );
                            match super::board::collect_board_tasks_for_dir(
                                &r_dir,
                                db,
                                Some(repo),
                                sync_db,
                                repo_cp,
                            ) {
                                Ok(index_tasks) => repo_tasks = index_tasks,
                                Err(err) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        err,
                                    ));
                                }
                            }
                        }
                        match collect_worktree_board_tasks_for_repo(repo) {
                            Ok(wt_tasks) => repo_tasks.extend(wt_tasks),
                            Err(err) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    err,
                                ));
                            }
                        }
                        if repo_tasks.is_empty() {
                            continue;
                        }
                        if repo.selected {
                            aggregated.extend(repo_tasks);
                        } else {
                            aggregated.extend(repo_tasks.into_iter().filter(|bt| {
                                bt.task
                                    .target_repos
                                    .iter()
                                    .any(|tp| selected_paths.contains(tp))
                            }));
                        }
                    }
                    Self::board_tasks_response_with_etag(req, &aggregated)
                } else {
                    match active_dir {
                        Some(dir) => match super::board::collect_board_tasks_for_dir(
                            dir,
                            db,
                            None,
                            true,
                            control_plane,
                        ) {
                            Ok(board_tasks) => {
                                Self::board_tasks_response_with_etag(req, &board_tasks)
                            }
                            Err(err) => HttpResponse::error(HttpStatus::InternalServerError, err),
                        },
                        None => HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Task directory not configured",
                        ),
                    }
                }
            }
            (HttpMethod::Post, "/api/tasks") => {
                let create_req = match serde_json::from_slice::<CreateTaskRequest>(&req.body) {
                    Ok(r) => r,
                    Err(e) => {
                        return Some(HttpResponse::error(
                            HttpStatus::BadRequest,
                            format!("Invalid JSON request: {}", e),
                        ));
                    }
                };
                let mut requested_repo_ids: Vec<String> = Vec::new();
                if let Some(ref ids) = create_req.repo_ids {
                    for raw in ids {
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() && !requested_repo_ids.iter().any(|x| x == trimmed) {
                            requested_repo_ids.push(trimmed.to_string());
                        }
                    }
                }
                if requested_repo_ids.is_empty() {
                    if let Some(rid) = create_req
                        .repo_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        requested_repo_ids.push(rid.to_string());
                    }
                }
                let mut resolved_repos: Vec<crate::db::RepositoryRecord> = Vec::new();
                if !requested_repo_ids.is_empty() {
                    let Some(store) = db else {
                        return Some(HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Database store not configured",
                        ));
                    };
                    for rid in &requested_repo_ids {
                        match store.get_repository(rid) {
                            Ok(Some(repo)) => resolved_repos.push(repo),
                            Ok(None) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::NotFound,
                                    "Repository not found",
                                ));
                            }
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to resolve repository: {}", e),
                                ));
                            }
                        }
                    }
                }
                let target_repo = resolved_repos.first().cloned();
                let target_repo_paths: Vec<String> =
                    resolved_repos.iter().map(|r| r.path.clone()).collect();
                let target_dir_buf = target_repo.as_ref().map(|repo| {
                    resolve_repo_active_dir(Path::new(&repo.path), repo_root, active_dir)
                });
                let Some(dir) = target_dir_buf.as_deref().or(active_dir) else {
                    return Some(HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Task directory not configured",
                    ));
                };
                let index_path = dir.join("index.json");
                if target_repo.is_some() {
                    if let Err(e) = std::fs::create_dir_all(dir) {
                        return Some(HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to prepare repository task directory: {}", e),
                        ));
                    }
                    if !index_path.is_file() {
                        if let Err(e) = std::fs::write(&index_path, "[]") {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to initialise repository task index: {}", e),
                            ));
                        }
                    }
                }
                let clock = crate::traits::SystemClock::new();
                use crate::traits::Clock;
                let now_iso = clock.now_iso8601();
                let validated_scope = match create_req.scope.as_deref() {
                    Some(raw) if !raw.trim().is_empty() => {
                        match crate::model::TaskScope::from_str_strict(raw) {
                            Ok(s) => Some(s),
                            Err(err) => {
                                return Some(HttpResponse::error(HttpStatus::BadRequest, err));
                            }
                        }
                    }
                    _ => None,
                };
                let priority_str = create_req.priority.as_deref().unwrap_or("HIGH");

                let sync_high_water =
                    target_repo.is_none() || active_dir.is_some_and(|ad| ad == dir);
                if sync_high_water {
                    if let Some(store) = db {
                        if let Ok(db_max) = store.query_max_task_code_number() {
                            if db_max > 0 {
                                let _ = super::orchestrator::ExecutionOrchestrator::resolve_scoped(
                                    control_plane,
                                    active_dir,
                                    dir,
                                    Some(store),
                                )
                                .record_high_water(db_max);
                            }
                        }
                    }
                }

                let derived_slug = match create_req.slug.as_deref() {
                    Some(explicit) => explicit.to_string(),
                    None => match create_req
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                    {
                        Some(title) => match crate::db::derive_slug_from_title(title) {
                            Ok(s) => s,
                            Err(err) => {
                                return Some(HttpResponse::error(HttpStatus::BadRequest, err));
                            }
                        },
                        None => {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                "Task title (or slug) is required",
                            ));
                        }
                    },
                };

                let worktree_mode =
                    match crate::worktree::WorktreeMode::parse(create_req.worktree_mode.as_deref())
                    {
                        Ok(mode) => mode,
                        Err(crate::error::OrchestratorError::TaskInputInvalid {
                            reason, ..
                        }) => {
                            return Some(HttpResponse::error(HttpStatus::BadRequest, reason));
                        }
                        Err(e) => {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to parse worktree mode: {e}"),
                            ));
                        }
                    };

                if worktree_mode != crate::worktree::WorktreeMode::Main {
                    let Some(repo) = target_repo.as_ref() else {
                        return Some(HttpResponse::error(
                            HttpStatus::BadRequest,
                            "repo_id is required when worktree_mode is new or existing",
                        ));
                    };
                    let repo_path = Path::new(&repo.path);
                    if let Err(e) = crate::db::validate_git_repo_dir(&repo.path) {
                        return Some(HttpResponse::error(
                            HttpStatus::BadRequest,
                            format!("Repository path is not a valid git work tree: {e}"),
                        ));
                    }
                    let merge_on_complete = create_req.merge_on_complete.unwrap_or(true);
                    let rebase_on_complete =
                        create_req.rebase_on_complete.unwrap_or(merge_on_complete);

                    let (worktree_name, worktree_path, branch) = match worktree_mode {
                        crate::worktree::WorktreeMode::New => {
                            let raw_name = match create_req
                                .worktree_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                Some(name) => name,
                                None => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::BadRequest,
                                        "worktree_name is required when worktree_mode is new",
                                    ));
                                }
                            };
                            match crate::worktree::create_managed_worktree(repo_path, raw_name) {
                                Ok(path) => {
                                    let sanitized =
                                        crate::dusky_home::sanitize_path_component(raw_name);
                                    (
                                        sanitized,
                                        path,
                                        Some(crate::worktree::dusky_branch_for_name(raw_name)),
                                    )
                                }
                                Err(crate::error::OrchestratorError::TaskInputInvalid {
                                    reason,
                                    ..
                                }) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::BadRequest,
                                        reason,
                                    ));
                                }
                                Err(e) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to create worktree: {e}"),
                                    ));
                                }
                            }
                        }
                        crate::worktree::WorktreeMode::Existing => {
                            match crate::worktree::resolve_existing_worktree_path(
                                repo_path,
                                create_req.worktree_name.as_deref(),
                                create_req.worktree_path.as_deref(),
                            ) {
                                Ok(resolved) => resolved,
                                Err(crate::error::OrchestratorError::TaskInputInvalid {
                                    reason,
                                    ..
                                }) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::BadRequest,
                                        reason,
                                    ));
                                }
                                Err(e) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to resolve worktree: {e}"),
                                    ));
                                }
                            }
                        }
                        crate::worktree::WorktreeMode::Main => unreachable!(),
                    };

                    match crate::worktree::create_worktree_task(
                        crate::worktree::CreateWorktreeTaskRequest {
                            repo_root: repo_path,
                            worktree_name: &worktree_name,
                            worktree_path: &worktree_path,
                            branch,
                            rebase_on_complete,
                            merge_on_complete,
                            params: crate::queue::NewTaskParams {
                                slug: &derived_slug,
                                title: create_req.title.as_deref(),
                                description: create_req.description.as_deref(),
                                priority: Some(priority_str),
                                now_iso: &now_iso,
                                initial_status: Some(crate::model::TaskStatus::TaskCreated),
                                paused: Some(true),
                                blocked_by: create_req.blocked_by.clone(),
                                mode: create_req.mode.as_deref(),
                            },
                            target_repos: target_repo_paths.clone(),
                            dusky_home: None,
                        },
                    ) {
                        Ok(created_entry) => {
                            let response_payload = CreatedTaskResponse {
                                task: created_entry,
                                repo_id: Some(repo.id.clone()),
                                repo_name: Some(repo.name.clone()),
                                repo_color_index: Some(repo.color_index),
                                scoped_repos: resolved_repos
                                    .iter()
                                    .map(|r| ScopedRepoSummary {
                                        id: r.id.clone(),
                                        name: r.name.clone(),
                                        path: r.path.clone(),
                                        color_index: r.color_index,
                                    })
                                    .collect(),
                            };
                            return Some(
                                HttpResponse::json(HttpStatus::Created, &response_payload)
                                    .unwrap_or_else(|_| {
                                        HttpResponse::error(
                                            HttpStatus::InternalServerError,
                                            "Failed to serialize created task",
                                        )
                                    }),
                            );
                        }
                        Err(crate::error::OrchestratorError::TaskInputInvalid {
                            reason, ..
                        }) => {
                            return Some(HttpResponse::error(HttpStatus::BadRequest, reason));
                        }
                        Err(crate::error::OrchestratorError::TaskCodeAllocationExhausted {
                            max_code,
                        }) => {
                            return Some(HttpResponse::error(
                                HttpStatus::Conflict,
                                format!(
                                    "Task code allocation exhausted: numeric limit reached at {}",
                                    max_code
                                ),
                            ));
                        }
                        Err(e) => {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to create worktree task: {e}"),
                            ));
                        }
                    }
                }

                let scoped_cp: Arc<dyn crate::control_plane::TaskControlPlane> = if sync_high_water
                {
                    if let Some(cp) = control_plane {
                        Arc::clone(cp)
                    } else {
                        let root = Self::resolve_effective_project_root(repo_root, Some(dir))
                            .unwrap_or_else(|| dir.to_path_buf());
                        Arc::new(crate::control_plane::LocalControlPlane::with_store(
                            root,
                            dir,
                            db.cloned(),
                            worker_db_path.map(Path::to_path_buf),
                        ))
                    }
                } else {
                    let root = target_repo
                        .as_ref()
                        .map(|r| std::path::PathBuf::from(&r.path))
                        .unwrap_or_else(|| dir.to_path_buf());
                    Arc::new(crate::control_plane::LocalControlPlane::new(
                        root, dir, None,
                    ))
                };

                match scoped_cp.submit_task(crate::control_plane::CommandEnvelope::local(
                    crate::control_plane::SubmitTask {
                        slug: derived_slug,
                        title: create_req.title,
                        description: create_req.description,
                        priority: Some(priority_str.to_string()),
                        initial_status: Some(crate::model::TaskStatus::TaskCreated),
                        paused: Some(true),
                        blocked_by: create_req.blocked_by,
                        mode: create_req.mode,
                        target_repos: target_repo_paths,
                    },
                )) {
                    Ok(created_entry) => {
                        if sync_high_water {
                            if let Some(store) = db {
                                crate::task_writer::TaskWriter::sync_sqlite_after_create(
                                    store,
                                    &created_entry,
                                    &now_iso,
                                    validated_scope.map(crate::model::TaskScope::as_str),
                                    None,
                                    false,
                                );
                            }
                        }
                        let response_payload = CreatedTaskResponse {
                            task: created_entry,
                            repo_id: target_repo.as_ref().map(|r| r.id.clone()),
                            repo_name: target_repo.as_ref().map(|r| r.name.clone()),
                            repo_color_index: target_repo.as_ref().map(|r| r.color_index),
                            scoped_repos: resolved_repos
                                .iter()
                                .map(|r| ScopedRepoSummary {
                                    id: r.id.clone(),
                                    name: r.name.clone(),
                                    path: r.path.clone(),
                                    color_index: r.color_index,
                                })
                                .collect(),
                        };
                        HttpResponse::json(HttpStatus::Created, &response_payload).unwrap_or_else(
                            |_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize created task",
                                )
                            },
                        )
                    }
                    Err(crate::control_plane::ControlPlaneError::Orchestrator(
                        crate::error::OrchestratorError::TaskInputInvalid { reason, .. },
                    )) => HttpResponse::error(HttpStatus::BadRequest, reason),
                    Err(crate::control_plane::ControlPlaneError::InvalidInput(reason)) => {
                        HttpResponse::error(HttpStatus::BadRequest, reason)
                    }
                    Err(crate::control_plane::ControlPlaneError::Orchestrator(
                        crate::error::OrchestratorError::TaskCodeAllocationExhausted { max_code },
                    )) => HttpResponse::error(
                        HttpStatus::Conflict,
                        format!(
                            "Task code allocation exhausted: numeric limit reached at {}",
                            max_code
                        ),
                    ),
                    Err(e) => HttpResponse::error(
                        HttpStatus::InternalServerError,
                        format!("Failed to create task: {}", e),
                    ),
                }
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/provider") => {
                let code = Self::route_segment(p, "/api/tasks/", "/provider");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                match db {
                    Some(store) => {
                        match serde_json::from_slice::<SetTaskProviderRequest>(&req.body) {
                            Ok(set_req) => {
                                let prov_override = match set_req
                                    .provider
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    Some(pr) => {
                                        if !crate::provider::is_provider_accessible(pr) {
                                            return Some(HttpResponse::error(HttpStatus::BadRequest, format!("Agent CLI '{}' is not accessible on this system.",
                                                pr
                                            )));
                                        }
                                        Some(pr.to_ascii_lowercase())
                                    }
                                    None => None,
                                };

                                if let Err(e) =
                                    store.set_task_cli_override(code, prov_override.as_deref())
                                {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to save provider override: {}", e),
                                    ));
                                }

                                let app_settings = store.get_app_settings().unwrap_or_default();
                                let effective =
                                    prov_override.clone().unwrap_or(app_settings.provider);

                                let resp = TaskProviderResponse {
                                    task_code: code.to_string(),
                                    provider_override: prov_override,
                                    effective_provider: effective,
                                };

                                HttpResponse::json(HttpStatus::Ok, &resp).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize provider override response",
                                    )
                                })
                            }
                            Err(e) => HttpResponse::error(
                                HttpStatus::BadRequest,
                                format!("Invalid JSON request: {}", e),
                            ),
                        }
                    }
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/start") => {
                let code = Self::route_segment(p, "/api/tasks/", "/start");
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

                let start_req = if req.body.is_empty() {
                    StartTaskRequest::default()
                } else {
                    match serde_json::from_slice::<StartTaskRequest>(&req.body) {
                        Ok(r) => r,
                        Err(e) => {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                format!("Invalid JSON request: {}", e),
                            ));
                        }
                    }
                };
                let allow_auto_chain = start_req.queue_dependencies
                    || db
                        .and_then(|s| s.get_app_settings().ok())
                        .map(|s| s.auto_queue_dependencies)
                        .unwrap_or(false);

                if let Some(dep_resp) = Self::try_start_dependency_queue_paths(
                    super::start_route::StartDependencyQueueParams {
                        code,
                        dir,
                        repo_root,
                        db,
                        control_plane,
                        allow_auto_chain,
                        queue_only: start_req.queue_only,
                        queue_wake,
                    },
                ) {
                    return Some(dep_resp);
                }

                match Self::dispatch_task_runner_with_wake(
                    code,
                    dir,
                    repo_root,
                    db,
                    worker_db_path,
                    queue_wake,
                    control_plane,
                ) {
                    Ok(response) => {
                        HttpResponse::json(HttpStatus::Ok, &response).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize start response",
                            )
                        })
                    }
                    Err(err_resp) => err_resp,
                }
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/pause") => {
                let code = Self::route_segment(p, "/api/tasks/", "/pause");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                let pause_req = if req.body.is_empty() {
                    PauseTaskRequest { mode: None }
                } else {
                    match serde_json::from_slice::<PauseTaskRequest>(&req.body) {
                        Ok(r) => r,
                        Err(e) => {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                format!("Invalid JSON request: {}", e),
                            ));
                        }
                    }
                };

                let mode = match pause_req.mode.as_deref() {
                    Some(m) if m.eq_ignore_ascii_case("immediate") => "immediate",
                    _ => "graceful",
                };

                let mut status = if mode == "immediate" {
                    "paused"
                } else {
                    "pause_pending"
                };

                if let Some(store) = db {
                    let _ = store.dequeue_task(code);
                }
                let mut killed_pid: Option<u32> = None;
                let mut termination_confirmed = true;

                if let Some(dir) = active_dir {
                    let slots_dir = crate::slot::SlotManager::slots_dir(dir);
                    let index_path = dir.join("index.json");

                    if mode == "immediate" {
                        let active_slot = crate::slot::SlotManager::list_active_slots(&slots_dir)
                            .into_iter()
                            .find(|s| s.task_code == code);

                        let candidate_pid = active_slot.as_ref().map(|s| s.pid).or_else(|| {
                            if index_path.is_file() {
                                if let Ok(tc) = crate::model::TaskCode::new(code) {
                                    if let Ok(tasks) =
                                        super::orchestrator::ExecutionOrchestrator::resolve_for_index(
                                            control_plane,
                                            &index_path,
                                        )
                                        .load_all_tasks()
                                    {
                                        return tasks
                                            .iter()
                                            .find(|t| t.code == tc)
                                            .and_then(|t| t.pid);
                                    }
                                }
                            }
                            None
                        });

                        if let Some(pid) = candidate_pid {
                            let term = terminate_process_tree(pid);
                            killed_pid = Some(pid);
                            if !term.success {
                                termination_confirmed = false;
                                status = "terminating";
                            } else {
                                if crate::slot::SlotManager::release_slot_for_task(&slots_dir, code)
                                    .is_some()
                                {
                                    if let Some(flag) = queue_wake {
                                        flag.store(true, Ordering::Release);
                                    }
                                }
                            }
                        }
                    }

                    if index_path.is_file() {
                        if let Ok(tc) = crate::model::TaskCode::new(code) {
                            let orch =
                                super::orchestrator::ExecutionOrchestrator::for_request_context(
                                    control_plane,
                                    dir,
                                    db,
                                );
                            if mode == "immediate" && termination_confirmed {
                                let _ = orch.set_execution_state(tc, None, Some(true), None);
                            } else {
                                let _ = orch.pause_task(tc);
                            }
                        }
                    }

                    if let Ok(entries) = std::fs::read_dir(dir) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            if path.is_dir() {
                                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                                    if name == code || name.starts_with(&format!("{code}-")) {
                                        let status_log = path.join("status.log");
                                        if status_log.exists() {
                                            use std::io::Write;
                                            if let Ok(mut file) = std::fs::OpenOptions::new()
                                                .append(true)
                                                .open(&status_log)
                                            {
                                                use crate::traits::Clock;
                                                let _ = writeln!(
                                                    file,
                                                    "# pause requested ({mode}) at {}",
                                                    crate::traits::SystemClock::new().now_iso8601()
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let message = if mode == "immediate" {
                    if let Some(pid) = killed_pid {
                        if termination_confirmed {
                            format!("Task {code} pause mode set to immediate; terminated PID {pid}")
                        } else {
                            format!("Task {code} immediate termination in progress; some processes are still exiting (PID {pid})")
                        }
                    } else {
                        format!("Task {code} pause mode set to immediate")
                    }
                } else {
                    format!("Task {code} pause mode set to graceful")
                };

                let response = PauseTaskResponse {
                    status: status.to_string(),
                    task_code: code.to_string(),
                    mode: mode.to_string(),
                    killed_pid,
                    message,
                };
                HttpResponse::json(HttpStatus::Ok, &response).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize pause response",
                    )
                })
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/resume") => {
                let code = Self::route_segment(p, "/api/tasks/", "/resume");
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

                let index_path = dir.join("index.json");
                let tc = match crate::model::TaskCode::new(code) {
                    Ok(tc) => tc,
                    Err(_) => {
                        return Some(HttpResponse::error(
                            HttpStatus::BadRequest,
                            "Invalid task code format",
                        ));
                    }
                };

                if !index_path.is_file() {
                    return Some(HttpResponse::error(
                        HttpStatus::NotFound,
                        "Task index not found",
                    ));
                }

                let orch = super::orchestrator::ExecutionOrchestrator::for_request_context(
                    control_plane,
                    dir,
                    db,
                );
                match orch.control_plane().get_task_detail(&tc) {
                    Ok(_) => {}
                    Err(crate::control_plane::ControlPlaneError::NotFound { .. }) => {
                        return Some(HttpResponse::error(HttpStatus::NotFound, "Task not found"));
                    }
                    Err(e) => {
                        return Some(HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to load task index: {}", e),
                        ));
                    }
                }

                let slots_dir = crate::slot::SlotManager::slots_dir(dir);
                let active_slots = crate::slot::SlotManager::clean_stale_slots(&slots_dir);
                let live_runner = active_slots
                    .into_iter()
                    .find(|s| s.task_code == code && crate::slot::is_pid_alive(s.pid));

                let (status_str, message_str) = if let Some(slot) = live_runner {
                    let _ = orch.set_execution_state(tc, None, Some(false), Some(slot.pid));
                    (
                        "running".to_string(),
                        format!(
                            "Task {code} resumed; continued existing execution (PID {})",
                            slot.pid
                        ),
                    )
                } else {
                    match Self::dispatch_task_runner_with_wake(
                        code,
                        dir,
                        repo_root,
                        db,
                        worker_db_path,
                        queue_wake,
                        control_plane,
                    ) {
                        Ok(start_resp) => {
                            let pid_info = start_resp
                                .pid
                                .map(|p| format!(" (PID {p})"))
                                .unwrap_or_default();
                            (
                                start_resp.status,
                                format!(
                                    "Task {code} resumed; launched new execution runner{pid_info}"
                                ),
                            )
                        }
                        Err(err_resp) => return Some(err_resp),
                    }
                };

                if let Some(task_dir) = find_task_dir(dir, code) {
                    let status_log_path = task_dir.join("status.log");
                    if status_log_path.exists() {
                        use std::io::Write;
                        if let Ok(mut file) = std::fs::OpenOptions::new()
                            .append(true)
                            .open(&status_log_path)
                        {
                            use crate::traits::Clock;
                            let _ = writeln!(
                                file,
                                "# resumed at {}",
                                crate::traits::SystemClock::new().now_iso8601()
                            );
                        }
                    }
                }

                let response = ResumeTaskResponse {
                    status: status_str,
                    task_code: code.to_string(),
                    message: message_str,
                };
                HttpResponse::json(HttpStatus::Ok, &response).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize resume response",
                    )
                })
            }
            (HttpMethod::Post, p) if p.starts_with("/api/tasks/") && p.ends_with("/commentary") => {
                let code = Self::route_segment(p, "/api/tasks/", "/commentary");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }

                match serde_json::from_slice::<CreateCommentaryRequest>(&req.body) {
                    Ok(comm_req) => {
                        let trimmed_text = comm_req.commentary.trim();
                        if trimmed_text.is_empty() {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                "Commentary cannot be empty",
                            ));
                        }
                        let target_phase = comm_req.target_phase.as_deref().unwrap_or("any");
                        let author = comm_req.author.as_deref().unwrap_or("operator");
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let created_at = clock.now_iso8601();

                        let record_id = if let Some(store) = db {
                            match store.record_commentary(crate::db::NewCommentaryParams {
                                task_code: code,
                                target_phase,
                                commentary: trimmed_text,
                                author,
                                created_at: &created_at,
                            }) {
                                Ok(id) => id,
                                Err(e) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to record commentary: {}", e),
                                    ));
                                }
                            }
                        } else {
                            1
                        };

                        if let Some(dir) = active_dir {
                            if let Ok(entries) = std::fs::read_dir(dir) {
                                for entry in entries.flatten() {
                                    let path = entry.path();
                                    if path.is_dir() {
                                        if let Some(name) =
                                            path.file_name().and_then(|n| n.to_str())
                                        {
                                            if name == code || name.starts_with(&format!("{code}-"))
                                            {
                                                let commentary_file = path.join("commentary.md");
                                                use std::io::Write;
                                                if let Ok(mut file) = std::fs::OpenOptions::new()
                                                    .create(true)
                                                    .append(true)
                                                    .open(&commentary_file)
                                                {
                                                    let _ = writeln!(
                                                        file,
                                                        "### [{}] Target: {} (by {})\n{}\n",
                                                        created_at,
                                                        target_phase,
                                                        author,
                                                        trimmed_text
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        let record = crate::db::PhaseCommentaryRecord {
                            id: record_id,
                            task_code: code.to_string(),
                            target_phase: target_phase.to_string(),
                            commentary: trimmed_text.to_string(),
                            author: author.to_string(),
                            created_at,
                            consumed: false,
                        };

                        HttpResponse::json(HttpStatus::Created, &record).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize commentary record",
                            )
                        })
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {}", e),
                    ),
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/commentary") => {
                let code = Self::route_segment(p, "/api/tasks/", "/commentary");
                if code.is_empty() {
                    HttpResponse::error(HttpStatus::BadRequest, "Missing task code in path")
                } else {
                    match db {
                        Some(store) => match store.query_commentary(code) {
                            Ok(items) => {
                                HttpResponse::json(HttpStatus::Ok, &items).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize commentary list",
                                    )
                                })
                            }
                            Err(e) => HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("{}", e),
                            ),
                        },
                        None => HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Database not configured",
                        ),
                    }
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/artifacts") => {
                let code = Self::route_segment(p, "/api/tasks/", "/artifacts");
                if crate::model::TaskCode::new(code).is_err() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid task code",
                    ));
                }
                match task_db {
                    Some(store) => {
                        if let Some(dir) = active_dir {
                            if let Ok(entries) = std::fs::read_dir(dir) {
                                for entry in entries.flatten() {
                                    let path = entry.path();
                                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                                        if name == code || name.starts_with(&format!("{code}-")) {
                                            if let Ok(ft) = entry.file_type() {
                                                if ft.is_symlink() {
                                                    return Some(HttpResponse::error(
                                                        HttpStatus::Conflict,
                                                        "Task directory root must not be a symlink",
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        let result = (|| {
                            if let Some(dir) = active_dir {
                                if let Some(task_dir) = find_task_dir_in_queue_or_bin(dir, code) {
                                    store.sync_task_artifacts(code, &task_dir)?;
                                }
                            }
                            store.query_task_artifacts(code)
                        })();
                        match result {
                            Ok(files) => {
                                HttpResponse::json(HttpStatus::Ok, &files).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize artifacts",
                                    )
                                })
                            }
                            Err(OrchestratorError::InvalidTaskRoot { reason, .. }) => {
                                HttpResponse::error(HttpStatus::Conflict, reason)
                            }
                            Err(OrchestratorError::ArtifactRefreshExceeded { reason }) => {
                                HttpResponse::error(
                                    HttpStatus::Conflict,
                                    format!("Task artefact refresh exceeded limits: {reason}"),
                                )
                            }
                            Err(OrchestratorError::ArtifactRetentionExceeded { reason }) => {
                                HttpResponse::error(
                                    HttpStatus::Conflict,
                                    format!("Retained task artefacts exceeded limits: {reason}"),
                                )
                            }
                            Err(_) => HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to load task artifacts",
                            ),
                        }
                    }
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database not configured",
                    ),
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/logs") => {
                let task_code = Self::route_segment(p, "/api/tasks/", "/logs");
                if task_code.is_empty() {
                    HttpResponse::error(HttpStatus::BadRequest, "Missing task_code in path")
                } else {
                    let run_id_opt = req.query.as_deref().and_then(|q| {
                        for pair in q.split('&') {
                            if let Some((k, v)) = pair.split_once('=') {
                                if k == "run_id" {
                                    return Some(v.to_string());
                                }
                            }
                        }
                        None
                    });

                    match task_db {
                        Some(store) => match run_id_opt {
                            Some(ref run_id) => {
                                match store.query_task_phase_logs_by_run(task_code, run_id) {
                                    Ok(Some(phases)) => HttpResponse::json(HttpStatus::Ok, &phases)
                                        .unwrap_or_else(|_| {
                                            HttpResponse::error(
                                                HttpStatus::InternalServerError,
                                                "Failed to serialize phase logs",
                                            )
                                        }),
                                    Ok(None) => HttpResponse::error(
                                        HttpStatus::NotFound,
                                        format!(
                                            "Run '{}' not found for task '{}'",
                                            run_id, task_code
                                        ),
                                    ),
                                    Err(e) => HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("{}", e),
                                    ),
                                }
                            }
                            None => match store.query_latest_phase_logs(task_code) {
                                Ok(phases) => HttpResponse::json(HttpStatus::Ok, &phases)
                                    .unwrap_or_else(|_| {
                                        HttpResponse::error(
                                            HttpStatus::InternalServerError,
                                            "Failed to serialize phase logs",
                                        )
                                    }),
                                Err(e) => HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("{}", e),
                                ),
                            },
                        },
                        None => HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Database not configured",
                        ),
                    }
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/analytics") => {
                let task_code = Self::route_segment(p, "/api/tasks/", "/analytics");
                if task_code.is_empty() {
                    HttpResponse::error(HttpStatus::BadRequest, "Missing task_code in path")
                } else {
                    match task_db {
                        Some(store) => match store.query_task_analytics(task_code) {
                            Ok(mut analytics) => {
                                Self::enrich_analytics_from_status_log(
                                    &mut analytics,
                                    active_dir,
                                    task_code,
                                );
                                HttpResponse::json(HttpStatus::Ok, &analytics).unwrap_or_else(
                                    |_| {
                                        HttpResponse::error(
                                            HttpStatus::InternalServerError,
                                            "Failed to serialize task analytics",
                                        )
                                    },
                                )
                            }
                            Err(e) => HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("{}", e),
                            ),
                        },
                        None => HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Database not configured",
                        ),
                    }
                }
            }
            (HttpMethod::Get, p)
                if p.starts_with("/api/tasks/") && p.ends_with("/chat-history") =>
            {
                let code = Self::route_segment(p, "/api/tasks/", "/chat-history");
                if code.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing task code in path",
                    ));
                }
                let entries = Self::collect_task_chat_history(code, db, active_dir);
                HttpResponse::json(HttpStatus::Ok, &entries).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize chat history",
                    )
                })
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/finops") => {
                let code = Self::route_segment(p, "/api/tasks/", "/finops");
                if code.is_empty() || crate::model::TaskCode::new(code).is_err() {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid or missing task code in path",
                    ));
                }
                let scope = Self::query_param(req.query.as_deref(), "scope");
                let project_param = Self::query_param(req.query.as_deref(), "project");
                if scope.as_deref() == Some("global") {
                    if let Some(proj_root) = project_param
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        return Some(match crate::finops::GlobalFinOpsStore::open_default() {
                            Ok(Some(global_store)) => {
                                match global_store.query_project_task_detail(proj_root, code) {
                                    Ok(detail) => HttpResponse::json(HttpStatus::Ok, &detail)
                                        .unwrap_or_else(|_| {
                                            HttpResponse::error(
                                                HttpStatus::InternalServerError,
                                                "Failed to serialize global task FinOps detail",
                                            )
                                        }),
                                    Err(e) => HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!(
                                            "Failed to load global task FinOps telemetry: {}",
                                            e
                                        ),
                                    ),
                                }
                            }
                            Ok(None) => HttpResponse::error(
                                HttpStatus::ServiceUnavailable,
                                "Global FinOps store is not configured",
                            ),
                            Err(e) => HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to open global FinOps store: {}", e),
                            ),
                        });
                    }
                }
                match db {
                    Some(store) => match store.query_task_finops(code) {
                        Ok(detail) => {
                            HttpResponse::json(HttpStatus::Ok, &detail).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize task FinOps detail",
                                )
                            })
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to load task FinOps telemetry: {}", e),
                        ),
                    },
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "FinOps telemetry requires SQLite database storage",
                    ),
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/tasks/") && p.ends_with("/overrides") => {
                let code = Self::route_segment(p, "/api/tasks/", "/overrides");
                if code.is_empty() {
                    HttpResponse::error(HttpStatus::BadRequest, "Missing task code in path")
                } else {
                    match db {
                        Some(store) => match store.query_gate_overrides(code) {
                            Ok(overrides) => HttpResponse::json(HttpStatus::Ok, &overrides)
                                .unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize gate overrides list",
                                    )
                                }),
                            Err(e) => HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("{}", e),
                            ),
                        },
                        None => HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Database not configured",
                        ),
                    }
                }
            }

            _ => return None,
        };
        Some(resp)
    }
}
