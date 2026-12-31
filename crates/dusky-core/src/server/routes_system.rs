use super::engine::HttpServer;
use super::http::*;
use super::ui::render_agentic_dev_ui;
use super::workspace::*;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl HttpServer {
    fn remove_bin_workspace_for_task(bin_dir: &Path, code: &str) {
        let Ok(entries) = std::fs::read_dir(bin_dir) else {
            return;
        };
        let prefix = format!("{}-", code.to_ascii_uppercase());
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.eq_ignore_ascii_case(code) || name.to_ascii_uppercase().starts_with(&prefix) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_system_routes(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) -> Option<HttpResponse> {
        let resp = match (req.method.clone(), req.path.as_str()) {
            (HttpMethod::Get, "/health") | (HttpMethod::Get, "/api/health") => {
                let health = HealthResponse::default();
                HttpResponse::json(HttpStatus::Ok, &health).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize health response",
                    )
                })
            }
            (HttpMethod::Get, "/docs") | (HttpMethod::Get, "/docs/") => {
                HttpResponse::html(HttpStatus::Ok, EMBEDDED_USER_GUIDE_HTML)
            }
            (HttpMethod::Get, "/")
            | (HttpMethod::Get, "/_")
            | (HttpMethod::Get, "/_/")
            | (HttpMethod::Get, "/_/index.html") => {
                HttpResponse::html(HttpStatus::Ok, render_agentic_dev_ui())
            }
            (HttpMethod::Get, "/assets/THIRD-PARTY-NOTICES.txt") => {
                let mut response = HttpResponse::new(
                    HttpStatus::Ok,
                    include_str!("../../assets/vendor/THIRD-PARTY-NOTICES.txt").as_bytes(),
                );
                response
                    .headers
                    .push(("Content-Type".into(), "text/plain; charset=utf-8".into()));
                response
            }
            (HttpMethod::Get, "/assets/marked.js") => {
                javascript_asset(include_str!("../../assets/vendor/marked.js"))
            }
            (HttpMethod::Get, "/assets/purify.js") => {
                javascript_asset(include_str!("../../assets/vendor/purify.js"))
            }
            (HttpMethod::Get, "/assets/mermaid.js") => {
                javascript_asset(include_str!("../../assets/vendor/mermaid.js"))
            }
            (HttpMethod::Get, "/api/repositories") => match db {
                Some(store) => {
                    if let Some(root) = repo_root {
                        let _ = store.ensure_repository_registered(root);
                    }
                    match store.list_repositories() {
                        Ok(repos) => {
                            HttpResponse::json(HttpStatus::Ok, &repos).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize repositories",
                                )
                            })
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to list repositories: {e}"),
                        ),
                    }
                }
                None => {
                    HttpResponse::json(HttpStatus::Ok, &Vec::<crate::db::RepositoryRecord>::new())
                        .unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize repositories",
                            )
                        })
                }
            },
            (HttpMethod::Post, "/api/repositories") => match db {
                Some(store) => match serde_json::from_slice::<CreateRepositoryRequest>(&req.body) {
                    Ok(create_repo) => match store.register_repository(
                        &create_repo.name,
                        &create_repo.path,
                        create_repo.selected.unwrap_or(true),
                    ) {
                        Ok(record) => HttpResponse::json(HttpStatus::Created, &record)
                            .unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize repository",
                                )
                            }),
                        Err(err) => Self::store_mutation_error_response(err),
                    },
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {e}"),
                    ),
                },
                None => HttpResponse::error(
                    HttpStatus::ServiceUnavailable,
                    "Database store not configured",
                ),
            },
            (HttpMethod::Get, p)
                if p.ends_with("/worktrees") && p.starts_with("/api/repositories/") =>
            {
                let id = p
                    .trim_start_matches("/api/repositories/")
                    .trim_end_matches("/worktrees")
                    .trim_end_matches('/')
                    .trim();
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid repository id",
                    ));
                }
                match db {
                    Some(store) => match store.get_repository(id) {
                        Ok(Some(repo)) => {
                            let repo_path = Path::new(&repo.path);
                            match crate::worktree::list_worktrees_for_repo(repo_path) {
                                Ok(entries) => HttpResponse::json(HttpStatus::Ok, &entries)
                                    .unwrap_or_else(|_| {
                                        HttpResponse::error(
                                            HttpStatus::InternalServerError,
                                            "Failed to serialize worktrees",
                                        )
                                    }),
                                Err(crate::error::OrchestratorError::TaskInputInvalid {
                                    reason,
                                    ..
                                }) => HttpResponse::error(HttpStatus::BadRequest, reason),
                                Err(e) => HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to list worktrees: {e}"),
                                ),
                            }
                        }
                        Ok(None) => HttpResponse::error(
                            HttpStatus::NotFound,
                            format!("Repository {id} not found"),
                        ),
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to resolve repository: {e}"),
                        ),
                    },
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (m, p)
                if (matches!(m, HttpMethod::Put)
                    || matches!(m, HttpMethod::Other(ref s) if s.eq_ignore_ascii_case("PATCH")))
                    && p.starts_with("/api/repositories/")
                    && !p.ends_with("/worktrees") =>
            {
                let id = p.trim_start_matches("/api/repositories/").trim();
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid repository id",
                    ));
                }
                match db {
                    Some(store) => {
                        match serde_json::from_slice::<UpdateRepositoryRequest>(&req.body) {
                            Ok(upd) => {
                                match store.update_repository(id, upd.name.as_deref(), upd.selected)
                                {
                                    Ok(Some(record)) => HttpResponse::json(HttpStatus::Ok, &record)
                                        .unwrap_or_else(|_| {
                                            HttpResponse::error(
                                                HttpStatus::InternalServerError,
                                                "Failed to serialize repository",
                                            )
                                        }),
                                    Ok(None) => HttpResponse::error(
                                        HttpStatus::NotFound,
                                        format!("Repository {id} not found"),
                                    ),
                                    Err(err) => Self::store_mutation_error_response(err),
                                }
                            }
                            Err(e) => HttpResponse::error(
                                HttpStatus::BadRequest,
                                format!("Invalid JSON request: {e}"),
                            ),
                        }
                    }
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Delete, p) if p.starts_with("/api/repositories/") => {
                let id = p.trim_start_matches("/api/repositories/").trim();
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid repository id",
                    ));
                }
                match db {
                    Some(store) => match store.delete_repository(id) {
                        Ok(true) => HttpResponse::json(
                            HttpStatus::Ok,
                            &serde_json::json!({ "status": "deleted", "id": id }),
                        )
                        .unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize delete response",
                            )
                        }),
                        Ok(false) => HttpResponse::error(
                            HttpStatus::NotFound,
                            format!("Repository {id} not found"),
                        ),
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to delete repository: {e}"),
                        ),
                    },
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Get, "/api/schedules") => match db {
                Some(store) => {
                    let clock = crate::traits::SystemClock::new();
                    use crate::traits::Clock;
                    let now_iso = clock.now_iso8601();
                    Self::bootstrap_all_scheduled_json(store, active_dir, repo_root, &now_iso);
                    match store.list_scheduled_tasks() {
                        Ok(list) => {
                            HttpResponse::json(HttpStatus::Ok, &list).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize schedules",
                                )
                            })
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to list schedules: {e}"),
                        ),
                    }
                }
                None => HttpResponse::error(
                    HttpStatus::ServiceUnavailable,
                    "Database store not configured",
                ),
            },
            (HttpMethod::Post, "/api/schedules") => match db {
                Some(store) => {
                    let body =
                        match serde_json::from_slice::<CreateOrUpdateScheduleRequest>(&req.body) {
                            Ok(r) => r,
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::BadRequest,
                                    format!("Invalid JSON request: {e}"),
                                ));
                            }
                        };
                    let mut repo_ids: Vec<String> = Vec::new();
                    let mut repo_paths: Vec<String> = Vec::new();
                    if let Some(ref ids) = body.repo_ids {
                        for raw in ids {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() || repo_ids.iter().any(|x| x == trimmed) {
                                continue;
                            }
                            match store.get_repository(trimmed) {
                                Ok(Some(repo)) => {
                                    repo_ids.push(repo.id);
                                    repo_paths.push(repo.path);
                                }
                                Ok(None) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::NotFound,
                                        format!("Repository not found: {trimmed}"),
                                    ));
                                }
                                Err(e) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to resolve repository: {e}"),
                                    ));
                                }
                            }
                        }
                    }
                    if repo_paths.is_empty() {
                        if let Some(rr) = repo_root {
                            repo_paths.push(rr.to_string_lossy().to_string());
                        }
                    }
                    let clock = crate::traits::SystemClock::new();
                    use crate::traits::Clock;
                    let now_iso = clock.now_iso8601();
                    let input = crate::db::UpsertScheduleInput {
                        title: body.title,
                        description: body.description.unwrap_or_default(),
                        priority: body.priority.unwrap_or_else(|| "HIGH".to_string()),
                        schedule: body.schedule,
                        repo_ids,
                        repo_paths,
                        enabled: body.enabled.unwrap_or(true),
                        auto_start: body.auto_start.unwrap_or(true),
                        skip_if_active: body.skip_if_active.unwrap_or(true),
                    };
                    match store.create_scheduled_task(&input, &now_iso) {
                        Ok(rec) => {
                            Self::sync_scheduled_json_files(store, active_dir, repo_root);
                            HttpResponse::json(HttpStatus::Created, &rec).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize schedule",
                                )
                            })
                        }
                        Err(err) => Self::store_mutation_error_response(err),
                    }
                }
                None => HttpResponse::error(
                    HttpStatus::ServiceUnavailable,
                    "Database store not configured",
                ),
            },
            (HttpMethod::Put, p) if p.starts_with("/api/schedules/") => {
                let id = p.trim_start_matches("/api/schedules/");
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid schedule ID",
                    ));
                }
                match db {
                    Some(store) => {
                        let body = match serde_json::from_slice::<CreateOrUpdateScheduleRequest>(
                            &req.body,
                        ) {
                            Ok(r) => r,
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::BadRequest,
                                    format!("Invalid JSON request: {e}"),
                                ));
                            }
                        };
                        let mut repo_ids: Vec<String> = Vec::new();
                        let mut repo_paths: Vec<String> = Vec::new();
                        if let Some(ref ids) = body.repo_ids {
                            for raw in ids {
                                let trimmed = raw.trim();
                                if trimmed.is_empty() || repo_ids.iter().any(|x| x == trimmed) {
                                    continue;
                                }
                                match store.get_repository(trimmed) {
                                    Ok(Some(repo)) => {
                                        repo_ids.push(repo.id);
                                        repo_paths.push(repo.path);
                                    }
                                    Ok(None) => {
                                        return Some(HttpResponse::error(
                                            HttpStatus::NotFound,
                                            format!("Repository not found: {trimmed}"),
                                        ));
                                    }
                                    Err(e) => {
                                        return Some(HttpResponse::error(
                                            HttpStatus::InternalServerError,
                                            format!("Failed to resolve repository: {e}"),
                                        ));
                                    }
                                }
                            }
                        }
                        if repo_paths.is_empty() {
                            if let Some(rr) = repo_root {
                                repo_paths.push(rr.to_string_lossy().to_string());
                            }
                        }
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let now_iso = clock.now_iso8601();
                        let input = crate::db::UpsertScheduleInput {
                            title: body.title,
                            description: body.description.unwrap_or_default(),
                            priority: body.priority.unwrap_or_else(|| "HIGH".to_string()),
                            schedule: body.schedule,
                            repo_ids,
                            repo_paths,
                            enabled: body.enabled.unwrap_or(true),
                            auto_start: body.auto_start.unwrap_or(true),
                            skip_if_active: body.skip_if_active.unwrap_or(true),
                        };
                        match store.update_scheduled_task(id, &input, &now_iso) {
                            Ok(Some(rec)) => {
                                Self::sync_scheduled_json_files(store, active_dir, repo_root);
                                HttpResponse::json(HttpStatus::Ok, &rec).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize schedule",
                                    )
                                })
                            }
                            Ok(None) => HttpResponse::error(
                                HttpStatus::NotFound,
                                "Scheduled task not found",
                            ),
                            Err(err) => Self::store_mutation_error_response(err),
                        }
                    }
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Post, p) if p.starts_with("/api/schedules/") && p.ends_with("/toggle") => {
                let id = Self::route_segment(p, "/api/schedules/", "/toggle");
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid schedule ID",
                    ));
                }
                match db {
                    Some(store) => {
                        let body = match serde_json::from_slice::<ToggleScheduleRequest>(&req.body)
                        {
                            Ok(r) => r,
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::BadRequest,
                                    format!("Invalid JSON request: {e}"),
                                ));
                            }
                        };
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let now_iso = clock.now_iso8601();
                        match store.toggle_scheduled_task(id, body.enabled, &now_iso) {
                            Ok(Some(rec)) => {
                                Self::sync_scheduled_json_files(store, active_dir, repo_root);
                                HttpResponse::json(HttpStatus::Ok, &rec).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize schedule",
                                    )
                                })
                            }
                            Ok(None) => HttpResponse::error(
                                HttpStatus::NotFound,
                                "Scheduled task not found",
                            ),
                            Err(err) => Self::store_mutation_error_response(err),
                        }
                    }
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Post, p) if p.starts_with("/api/schedules/") && p.ends_with("/run") => {
                let id = Self::route_segment(p, "/api/schedules/", "/run");
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid schedule ID",
                    ));
                }
                match db {
                    Some(store) => {
                        let schedule = match store.get_scheduled_task(id) {
                            Ok(Some(s)) => s,
                            Ok(None) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::NotFound,
                                    "Scheduled task not found",
                                ));
                            }
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to load schedule: {e}"),
                                ));
                            }
                        };
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let now_iso = clock.now_iso8601();
                        match Self::mint_task_from_schedule(
                            store, &schedule, active_dir, repo_root, &now_iso, true, queue_wake,
                        ) {
                            Ok(resp) => HttpResponse::json(HttpStatus::Created, &resp)
                                .unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize schedule run response",
                                    )
                                }),
                            Err(msg) => HttpResponse::error(HttpStatus::InternalServerError, msg),
                        }
                    }
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Delete, p) if p.starts_with("/api/schedules/") => {
                let id = p.trim_start_matches("/api/schedules/");
                if id.is_empty() || id.contains('/') {
                    return Some(HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Invalid schedule ID",
                    ));
                }
                match db {
                    Some(store) => match store.delete_scheduled_task(id) {
                        Ok(Some(_)) => {
                            Self::sync_scheduled_json_files(store, active_dir, repo_root);
                            HttpResponse::json(
                                HttpStatus::Ok,
                                &serde_json::json!({ "deleted": id }),
                            )
                            .unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize delete response",
                                )
                            })
                        }
                        Ok(None) => {
                            HttpResponse::error(HttpStatus::NotFound, "Scheduled task not found")
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to delete schedule: {e}"),
                        ),
                    },
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database store not configured",
                    ),
                }
            }
            (HttpMethod::Get, "/api/settings") => {
                let app_settings = if let Some(store) = db {
                    store.get_app_settings().unwrap_or_default()
                } else {
                    crate::db::AppSettings::default()
                };

                let slot_dirs = Self::collect_global_slot_dirs(db, active_dir, repo_root, None);
                let active_slots = Self::inspect_global_slots(&slot_dirs).active;

                let available_providers = crate::provider::detect_accessible_providers();

                let resp = SettingsResponse {
                    theme: app_settings.theme,
                    parallelism: app_settings.parallelism,
                    provider: app_settings.provider,
                    available_providers,
                    active_slots: active_slots.len(),
                    slots: active_slots,
                    provider_settings: app_settings.provider_settings,
                    provider_args: app_settings.provider_args,
                    archive_days: app_settings.archive_days,
                    auto_archive: app_settings.auto_archive,
                    auto_cleanup_worktrees: app_settings.auto_cleanup_worktrees,
                    worktree_cleanup_days: app_settings.worktree_cleanup_days,
                    session_mode: app_settings.session_mode,
                    mcp_all_phases: app_settings.mcp_all_phases,
                    observation_mode: app_settings.observation_mode,
                    auto_decompose: app_settings.auto_decompose,
                    auto_queue_dependencies: app_settings.auto_queue_dependencies,
                    quota_pause: app_settings.quota_pause,
                    quota_pause_latch: db
                        .and_then(|s| s.get_quota_pause_latch().ok())
                        .unwrap_or_default(),
                };

                HttpResponse::json(HttpStatus::Ok, &resp).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize settings",
                    )
                })
            }
            (HttpMethod::Post, "/api/settings") => match db {
                Some(store) => match serde_json::from_slice::<UpdateSettingsRequest>(&req.body) {
                    Ok(update_req) => {
                        let mut current = match store.get_app_settings() {
                            Ok(s) => s,
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    format!("Failed to load existing settings: {}", e),
                                ));
                            }
                        };
                        if let Some(th) = update_req.theme {
                            if th.eq_ignore_ascii_case("light") {
                                current.theme = "light".to_string();
                            } else {
                                current.theme = "dark".to_string();
                            }
                        }
                        let previous_parallelism = current.parallelism;
                        if let Some(p) = update_req.parallelism {
                            let requested = p.clamp(1, 32);
                            let occupied = active_dir
                                .map(|dir| {
                                    crate::slot::SlotManager::list_active_slots(
                                        &crate::slot::SlotManager::slots_dir(dir),
                                    )
                                    .iter()
                                    .map(|slot| slot.slot_index + 1)
                                    .max()
                                    .unwrap_or(0)
                                })
                                .unwrap_or(0);
                            if requested < occupied {
                                return Some(HttpResponse::json(HttpStatus::Conflict, &serde_json::json!({
                                    "error": format!("Cannot reduce capacity to {requested}: an occupied slot requires capacity of at least {occupied}")
                                })).unwrap_or_else(|_| HttpResponse::new(HttpStatus::InternalServerError, Vec::new())));
                            }
                            current.parallelism = requested;
                        }
                        if let Some(pr) = update_req.provider {
                            let trimmed = pr.trim();
                            if !crate::provider::is_provider_accessible(trimmed) {
                                return Some(HttpResponse::error(HttpStatus::BadRequest, format!("Agent CLI '{}' is not accessible on this system. Please select an installed provider.",
                                        trimmed
                                    )));
                            }
                            current.provider =
                                crate::provider::ProviderKind::from_str_relaxed(trimmed)
                                    .map(|k| k.canonical_name().to_string())
                                    .unwrap_or_else(|_| trimmed.to_ascii_lowercase());
                        }
                        if let Some(ps) = update_req.provider_settings {
                            current.provider_settings = ps;
                        }
                        if let Some(pa) = update_req.provider_args {
                            match crate::provider::validate_provider_args_map(&pa) {
                                Ok(cleaned) => current.provider_args = cleaned,
                                Err(err) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::BadRequest,
                                        err.to_string(),
                                    ));
                                }
                            }
                        }
                        if let Some(days) = update_req.archive_days {
                            current.archive_days = days.clamp(1, 365);
                        }
                        if let Some(auto) = update_req.auto_archive {
                            current.auto_archive = auto;
                        }
                        if let Some(auto) = update_req.auto_cleanup_worktrees {
                            current.auto_cleanup_worktrees = auto;
                        }
                        if let Some(days) = update_req.worktree_cleanup_days {
                            current.worktree_cleanup_days = days.clamp(1, 365);
                        }
                        if let Some(sm) = update_req.session_mode {
                            match crate::provider::SessionMode::from_str_strict(&sm) {
                                Ok(mode) => current.session_mode = mode.as_str().to_string(),
                                Err(err) => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::BadRequest,
                                        err.to_string(),
                                    ));
                                }
                            }
                        }
                        if let Some(flag) = update_req.mcp_all_phases {
                            current.mcp_all_phases = flag;
                        }
                        if let Some(obs) = update_req.observation_mode {
                            match crate::model::ObservationMode::from_str_strict(&obs) {
                                Ok(mode) => current.observation_mode = mode.as_str().to_string(),
                                Err(err) => {
                                    return Some(HttpResponse::error(HttpStatus::BadRequest, err));
                                }
                            }
                        }
                        if let Some(auto_dec) = update_req.auto_decompose {
                            current.auto_decompose = auto_dec;
                        }
                        if let Some(auto_q) = update_req.auto_queue_dependencies {
                            current.auto_queue_dependencies = auto_q;
                        }
                        if let Some(qp) = update_req.quota_pause {
                            match qp.validate_and_normalise() {
                                Ok(cleaned) => current.quota_pause = cleaned,
                                Err(err) => {
                                    return Some(HttpResponse::error(HttpStatus::BadRequest, err));
                                }
                            }
                        }
                        if let Err(e) = store.update_app_settings(&current) {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to save settings: {}", e),
                            ));
                        }
                        if current.parallelism > previous_parallelism {
                            if let Some(flag) = queue_wake {
                                flag.store(true, Ordering::Release);
                            }
                        }

                        let slot_dirs =
                            Self::collect_global_slot_dirs(db, active_dir, repo_root, None);
                        let active_slots = Self::inspect_global_slots(&slot_dirs).active;

                        let available_providers = crate::provider::detect_accessible_providers();

                        let resp = SettingsResponse {
                            theme: current.theme,
                            parallelism: current.parallelism,
                            provider: current.provider,
                            available_providers,
                            active_slots: active_slots.len(),
                            slots: active_slots,
                            provider_settings: current.provider_settings,
                            provider_args: current.provider_args,
                            archive_days: current.archive_days,
                            auto_archive: current.auto_archive,
                            auto_cleanup_worktrees: current.auto_cleanup_worktrees,
                            worktree_cleanup_days: current.worktree_cleanup_days,
                            session_mode: current.session_mode,
                            mcp_all_phases: current.mcp_all_phases,
                            observation_mode: current.observation_mode,
                            auto_decompose: current.auto_decompose,
                            auto_queue_dependencies: current.auto_queue_dependencies,
                            quota_pause: current.quota_pause.clone(),
                            quota_pause_latch: store.get_quota_pause_latch().unwrap_or_default(),
                        };

                        HttpResponse::json(HttpStatus::Ok, &resp).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize settings",
                            )
                        })
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {}", e),
                    ),
                },
                None => HttpResponse::error(
                    HttpStatus::ServiceUnavailable,
                    "Database store not configured",
                ),
            },
            (HttpMethod::Get, "/api/system/quota-status") => match db {
                Some(store) => {
                    let resp = QuotaStatusResponse {
                        latch: store.get_quota_pause_latch().unwrap_or_default(),
                        config: store.get_app_settings().unwrap_or_default().quota_pause,
                    };
                    HttpResponse::json(HttpStatus::Ok, &resp).unwrap_or_else(|_| {
                        HttpResponse::error(
                            HttpStatus::InternalServerError,
                            "Failed to serialize quota status",
                        )
                    })
                }
                None => {
                    HttpResponse::error(HttpStatus::ServiceUnavailable, "Database not configured")
                }
            },
            (HttpMethod::Post, "/api/system/quota-pause") => match db {
                Some(store) => {
                    let body = if req.body.is_empty() {
                        QuotaPauseRequest::default()
                    } else {
                        match serde_json::from_slice::<QuotaPauseRequest>(&req.body) {
                            Ok(r) => r,
                            Err(e) => {
                                return Some(HttpResponse::error(
                                    HttpStatus::BadRequest,
                                    format!("Invalid JSON request: {e}"),
                                ));
                            }
                        }
                    };
                    let providers = body.providers.unwrap_or_default();
                    if let Err(msg) = super::quota::normalise_pause_providers(&providers) {
                        return Some(HttpResponse::error(HttpStatus::BadRequest, msg));
                    }
                    let reason = body.reason.unwrap_or_default();
                    match Self::enter_quota_pause(
                        store, active_dir, repo_root, &providers, &reason, "manual", None,
                    ) {
                        Ok(latch) => {
                            let resp = QuotaStatusResponse {
                                latch,
                                config: store.get_app_settings().unwrap_or_default().quota_pause,
                            };
                            HttpResponse::json(HttpStatus::Ok, &resp).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize quota status",
                                )
                            })
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to enter quota pause: {e}"),
                        ),
                    }
                }
                None => {
                    HttpResponse::error(HttpStatus::ServiceUnavailable, "Database not configured")
                }
            },
            (HttpMethod::Post, "/api/system/quota-resume") => match db {
                Some(store) => {
                    match Self::exit_quota_pause(store, active_dir, repo_root, queue_wake) {
                        Ok((latch, resumed_tasks)) => {
                            let resp = QuotaResumeResponse {
                                status: "resumed".to_string(),
                                message: format!(
                                    "Quota pause lifted; {} task(s) re-queued",
                                    resumed_tasks.len()
                                ),
                                latch,
                                resumed_tasks,
                            };
                            HttpResponse::json(HttpStatus::Ok, &resp).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize quota resume response",
                                )
                            })
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to resume from quota pause: {e}"),
                        ),
                    }
                }
                None => {
                    HttpResponse::error(HttpStatus::ServiceUnavailable, "Database not configured")
                }
            },
            (HttpMethod::Get, "/api/slots") => {
                let slot_dirs = Self::collect_global_slot_dirs(db, active_dir, repo_root, None);
                if slot_dirs.is_empty() {
                    return Some(HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Active directory not configured",
                    ));
                }
                let active = Self::inspect_global_slots(&slot_dirs).active;
                HttpResponse::json(HttpStatus::Ok, &active).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize slots",
                    )
                })
            }
            (HttpMethod::Get, "/api/runs") => {
                let task_opt = req.query.as_deref().and_then(|q| {
                    for pair in q.split('&') {
                        if let Some((k, v)) = pair.split_once('=') {
                            if k == "task" {
                                return Some(v.to_string());
                            }
                        }
                    }
                    None
                });

                match (db, task_opt) {
                    (Some(store), Some(task)) => match store.query_task_runs(&task) {
                        Ok(runs) => {
                            HttpResponse::json(HttpStatus::Ok, &runs).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize runs",
                                )
                            })
                        }
                        Err(e) => {
                            HttpResponse::error(HttpStatus::InternalServerError, format!("{}", e))
                        }
                    },
                    (None, _) => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "Database not configured",
                    ),
                    (Some(_), None) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        "Missing required query parameter 'task'",
                    ),
                }
            }
            (HttpMethod::Get, p) if p.starts_with("/api/runs/") && p.ends_with("/phases") => {
                let run_id = Self::route_segment(p, "/api/runs/", "/phases");
                if run_id.is_empty() {
                    HttpResponse::error(HttpStatus::BadRequest, "Missing run_id in path")
                } else {
                    match db {
                        Some(store) => match store.query_phase_logs(run_id) {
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
                        None => HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "Database not configured",
                        ),
                    }
                }
            }
            (HttpMethod::Get, "/api/finops") => {
                let scope = Self::query_param(req.query.as_deref(), "scope");
                let project_param = Self::query_param(req.query.as_deref(), "project");
                let effective_repo_root =
                    Self::resolve_effective_project_root(repo_root, active_dir);

                if scope.as_deref() == Some("global") {
                    let global_res = crate::finops::GlobalFinOpsStore::open_default();
                    return Some(match global_res {
                        Ok(Some(global_store)) => {
                            if let (Some(local_db), Some(root)) =
                                (db, effective_repo_root.as_deref())
                            {
                                let _ = global_store.sync_from_project_db(root, local_db);
                            }
                            if let Some(proj_root) = project_param
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                match global_store.query_project_overview(proj_root) {
                                    Ok(overview) => HttpResponse::json(HttpStatus::Ok, &overview)
                                        .unwrap_or_else(|_| {
                                            HttpResponse::error(
                                                HttpStatus::InternalServerError,
                                                "Failed to serialize global project FinOps overview",
                                            )
                                        }),
                                    Err(e) => HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to load project FinOps overview: {}", e),
                                    ),
                                }
                            } else {
                                match global_store
                                    .query_global_overview(effective_repo_root.as_deref())
                                {
                                    Ok(overview) => HttpResponse::json(HttpStatus::Ok, &overview)
                                        .unwrap_or_else(|_| {
                                            HttpResponse::error(
                                                HttpStatus::InternalServerError,
                                                "Failed to serialize global FinOps overview",
                                            )
                                        }),
                                    Err(e) => HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        format!("Failed to load global FinOps overview: {}", e),
                                    ),
                                }
                            }
                        }
                        Ok(None) => {
                            let current = effective_repo_root
                                .as_deref()
                                .map(|p| crate::finops::canonical_project_identity(p).0);
                            if let Some(proj_root) = project_param
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                let empty = crate::db::FinOpsOverview {
                                    scope: Some("global".to_string()),
                                    project_root: Some(proj_root.to_string()),
                                    project_name: None,
                                    total_input_tokens: 0,
                                    total_output_tokens: 0,
                                    total_cache_read_tokens: 0,
                                    total_cache_write_tokens: 0,
                                    total_tokens: 0,
                                    total_cost_usd: 0.0,
                                    tracked_tasks: 0,
                                    tasks: Vec::new(),
                                };
                                HttpResponse::json(HttpStatus::Ok, &empty).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize empty global project FinOps overview",
                                    )
                                })
                            } else {
                                let empty = crate::finops::GlobalFinOpsOverview::empty(
                                    "~/.dusky/finops.db".to_string(),
                                    current,
                                );
                                HttpResponse::json(HttpStatus::Ok, &empty).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize empty global FinOps overview",
                                    )
                                })
                            }
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to open global FinOps store: {}", e),
                        ),
                    });
                }

                match db {
                    Some(store) => match store.query_finops_overview() {
                        Ok(mut overview) => {
                            if let Some(root) = effective_repo_root.as_deref() {
                                let (canon_root, proj_name) =
                                    crate::finops::canonical_project_identity(root);
                                overview.project_root = Some(canon_root);
                                overview.project_name = Some(proj_name);
                            }
                            HttpResponse::json(HttpStatus::Ok, &overview).unwrap_or_else(|_| {
                                HttpResponse::error(
                                    HttpStatus::InternalServerError,
                                    "Failed to serialize FinOps overview",
                                )
                            })
                        }
                        Err(e) => HttpResponse::error(
                            HttpStatus::InternalServerError,
                            format!("Failed to load FinOps overview: {}", e),
                        ),
                    },
                    None => HttpResponse::error(
                        HttpStatus::ServiceUnavailable,
                        "FinOps telemetry requires SQLite database storage",
                    ),
                }
            }
            (HttpMethod::Get, "/api/wwsd") => {
                let path = crate::wwsd::resolve_wwsd_path();
                let (path_str, exists, content, entries) = match path {
                    Some(ref p) => match crate::wwsd::read_wwsd_file(p) {
                        Ok(Some(raw)) => {
                            let parsed = crate::wwsd::parse_wwsd_entries(&raw);
                            (p.display().to_string(), true, raw, parsed)
                        }
                        Ok(None) => (p.display().to_string(), false, String::new(), Vec::new()),
                        Err(e) => {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to read WWSD file: {e}"),
                            ));
                        }
                    },
                    None => (String::new(), false, String::new(), Vec::new()),
                };
                let res = WwsdDocumentResponse {
                    path: path_str,
                    exists,
                    content,
                    entries,
                };
                HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize WWSD response",
                    )
                })
            }
            (HttpMethod::Post, "/api/wwsd/synthesize") => {
                match serde_json::from_slice::<crate::server::http::WwsdSynthesizeRequest>(
                    &req.body,
                ) {
                    Ok(body) => {
                        let decision = body.decision.trim();
                        if decision.is_empty() {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                "Decision must not be empty",
                            ));
                        }
                        let synth = crate::wwsd::synthesize_wwsd_principle(
                            body.question.as_deref().map(str::trim),
                            decision,
                            body.task_code.as_deref().map(str::trim),
                        );
                        let res = crate::server::http::WwsdSynthesizeResponse {
                            principle: synth.principle,
                            generalizable: synth.generalizable,
                            caution: synth.caution,
                        };
                        HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                            HttpResponse::error(
                                HttpStatus::InternalServerError,
                                "Failed to serialize WWSD synthesis response",
                            )
                        })
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {e}"),
                    ),
                }
            }
            (HttpMethod::Post, "/api/wwsd/promote") => {
                match serde_json::from_slice::<PromoteWwsdRequest>(&req.body) {
                    Ok(promote_req) => {
                        let decision = promote_req.decision.trim();
                        if decision.is_empty() {
                            return Some(HttpResponse::error(
                                HttpStatus::BadRequest,
                                "Decision must not be empty",
                            ));
                        }
                        let clock = crate::traits::SystemClock::new();
                        use crate::traits::Clock;
                        let timestamp = clock.now_iso8601();
                        let task_code = if promote_req.omit_task_code {
                            None
                        } else {
                            promote_req
                                .task_code
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                        };
                        let entry = crate::wwsd::WwsdEntry {
                            timestamp,
                            task_code,
                            question: promote_req
                                .question
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty()),
                            decision: decision.to_string(),
                        };
                        let scope = promote_req
                            .scope
                            .as_deref()
                            .unwrap_or("global")
                            .trim()
                            .to_ascii_lowercase();
                        let target_path = match scope.as_str() {
                            "repo" | "repository" | "local" => {
                                let dir = match active_dir {
                                    Some(d) => d,
                                    None => {
                                        return Some(HttpResponse::error(
                                            HttpStatus::BadRequest,
                                            "Repo-scoped WWSD requires an active project context",
                                        ));
                                    }
                                };
                                crate::wwsd::resolve_repo_wwsd_path(dir)
                            }
                            _ => match crate::wwsd::resolve_wwsd_path() {
                                Some(p) => p,
                                None => {
                                    return Some(HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Unable to resolve ~/.dusky/wwsd path (HOME is unset)",
                                    ));
                                }
                            },
                        };
                        match crate::wwsd::promote_to_wwsd_at(&target_path, &entry) {
                            Ok(outcome) => {
                                let res = PromoteWwsdResponse {
                                    status: if outcome.already_present {
                                        "already_promoted".to_string()
                                    } else {
                                        "promoted".to_string()
                                    },
                                    path: outcome.path.display().to_string(),
                                    already_present: outcome.already_present,
                                };
                                HttpResponse::json(HttpStatus::Ok, &res).unwrap_or_else(|_| {
                                    HttpResponse::error(
                                        HttpStatus::InternalServerError,
                                        "Failed to serialize WWSD promote response",
                                    )
                                })
                            }
                            Err(e) => HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to promote decision to WWSD: {e}"),
                            ),
                        }
                    }
                    Err(e) => HttpResponse::error(
                        HttpStatus::BadRequest,
                        format!("Invalid JSON request: {e}"),
                    ),
                }
            }
            (HttpMethod::Get, "/api/bin") => match db {
                Some(store) => match store.query_bin_tasks() {
                    Ok(tasks) => HttpResponse::json(HttpStatus::Ok, &tasks).unwrap_or_else(|_| {
                        HttpResponse::error(
                            HttpStatus::InternalServerError,
                            "Failed to serialize bin tasks",
                        )
                    }),
                    Err(e) => {
                        HttpResponse::error(HttpStatus::InternalServerError, format!("{}", e))
                    }
                },
                None => {
                    HttpResponse::error(HttpStatus::ServiceUnavailable, "Database not configured")
                }
            },
            (HttpMethod::Post, "/api/bin/empty") => match db {
                Some(store) => {
                    let clock = crate::traits::SystemClock::new();
                    use crate::traits::Clock;
                    let now_iso = clock.now_iso8601();
                    let now_secs = crate::traits::SystemClock::parse_iso8601_to_unix_secs(&now_iso)
                        .unwrap_or(0);
                    let report = match store
                        .purge_expired_bin_detailed(0, now_secs.saturating_add(1_000_000_000))
                    {
                        Ok(r) => r,
                        Err(e) => {
                            return Some(HttpResponse::error(
                                HttpStatus::InternalServerError,
                                format!("Failed to empty recycle bin: {e}"),
                            ));
                        }
                    };
                    if let Some(dir) = active_dir {
                        let bin_dir = dir.join(".bin");
                        if bin_dir.is_dir() {
                            if report.skipped_invalid.is_empty() {
                                let _ = std::fs::remove_dir_all(&bin_dir);
                                let _ = std::fs::create_dir_all(&bin_dir);
                            } else {
                                for (code, _) in &report.purged {
                                    Self::remove_bin_workspace_for_task(&bin_dir, code);
                                }
                            }
                        }
                    }
                    let payload = if report.skipped_invalid.is_empty() {
                        serde_json::json!({
                            "status": "ok",
                            "purged_count": report.purged.len(),
                            "message": "Recycle bin emptied"
                        })
                    } else {
                        serde_json::json!({
                            "status": "ok",
                            "purged_count": report.purged.len(),
                            "skipped_invalid": report.skipped_invalid,
                            "message": "Recycle bin partially emptied; tasks with invalid timestamps were preserved"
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

            _ => return None,
        };
        Some(resp)
    }
}
