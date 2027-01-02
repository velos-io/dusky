#[test]
fn test_t290_settings_api_validates_persists_and_forwards_session_mode() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open(dir.path().join("dusky.db")).unwrap();

    let req_get = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/settings".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_get = HttpServer::handle_request_with_context(&req_get, Some(&db), Some(dir.path()));
    assert_eq!(resp_get.status, HttpStatus::Ok);
    let initial: SettingsResponse = serde_json::from_slice(&resp_get.body).unwrap();
    assert_eq!(initial.session_mode, "build");

    let req_ok = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&UpdateSettingsRequest {
            session_mode: Some("plan-build".to_string()),
            ..Default::default()
        })
        .unwrap(),
    };
    let resp_ok = HttpServer::handle_request_with_context(&req_ok, Some(&db), Some(dir.path()));
    assert_eq!(resp_ok.status, HttpStatus::Ok);
    let saved: SettingsResponse = serde_json::from_slice(&resp_ok.body).unwrap();
    assert_eq!(saved.session_mode, "plan-build");
    assert_eq!(db.get_app_settings().unwrap().session_mode, "plan-build");

    let req_bad = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&UpdateSettingsRequest {
            session_mode: Some("invalid-mode".to_string()),
            ..Default::default()
        })
        .unwrap(),
    };
    let resp_bad = HttpServer::handle_request_with_context(&req_bad, Some(&db), Some(dir.path()));
    assert_eq!(resp_bad.status, HttpStatus::BadRequest);

    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: dir.path(),
        active_dir: dir.path(),
        code: "T290",
        provider: "claude",
        db_path: None,
        run_id: Some("run-t290"),
        settings_path: None,
        provider_args: None,
        session_mode: Some("plan-build"),
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let idx = args.iter().position(|a| a == "--session-mode").unwrap();
    assert_eq!(args[idx + 1], "plan-build");

    let resp_html = HttpServer::handle_request(&HttpRequest {
        method: HttpMethod::Get,
        path: "/".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    });
    let html = String::from_utf8(resp_html.body).unwrap();
    assert!(html.contains(r#"id="setting-session-mode""#));
    assert!(html.contains(r#"value="plan-build""#));
}

#[test]
fn test_t293_finops_api_overview_task_detail_and_ui_overlay() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open(dir.path().join("dusky.db")).unwrap();

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-t293-1",
        task_code: "T293",
        slug: "finops-telemetry",
        provider: "claude",
        model: Some("claude-sonnet-4-5"),
        started_at: "2026-12-17T00:00:00Z",
    })
    .unwrap();

    let u1 = crate::provider::TokenUsage {
        model: Some("claude-sonnet-4-5".to_string()),
        input_tokens: Some(1500),
        output_tokens: Some(400),
        cache_read_tokens: Some(6000),
        cache_write_tokens: Some(500),
        reported_cost_usd: Some(0.025),
    };
    let u2 = crate::provider::TokenUsage {
        model: Some("claude-sonnet-4-5".to_string()),
        input_tokens: Some(2500),
        output_tokens: Some(900),
        cache_read_tokens: Some(14000),
        cache_write_tokens: Some(0),
        reported_cost_usd: Some(0.035),
    };

    db.record_phase_log_with_usage(
        crate::db::NewPhaseLogParams {
            run_id: "run-t293-1",
            task_code: "T293",
            phase: "requirement",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("req ok"),
            started_at: "2026-12-17T00:00:01Z",
            completed_at: Some("2026-12-17T00:00:05Z"),
            duration_ms: Some(4000),
        },
        Some(&u1),
    )
    .unwrap();
    db.record_phase_log_with_usage(
        crate::db::NewPhaseLogParams {
            run_id: "run-t293-1",
            task_code: "T293",
            phase: "implement",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("impl ok"),
            started_at: "2026-12-17T00:00:06Z",
            completed_at: Some("2026-12-17T00:00:20Z"),
            duration_ms: Some(14000),
        },
        Some(&u2),
    )
    .unwrap();

    let denied = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/finops".into(),
            query: None,
            headers: vec![],
            body: vec![],
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(denied.status, HttpStatus::Forbidden);

    let resp_ov = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/finops".into(),
            query: None,
            headers: browser_headers(),
            body: vec![],
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(resp_ov.status, HttpStatus::Ok);
    let ov: crate::db::FinOpsOverview = serde_json::from_slice(&resp_ov.body).unwrap();
    assert_eq!(ov.tracked_tasks, 1);
    assert_eq!(ov.total_input_tokens, 4000);
    assert_eq!(ov.total_output_tokens, 1300);
    assert_eq!(ov.total_cache_read_tokens, 20000);
    assert_eq!(ov.total_cache_write_tokens, 500);
    assert!((ov.total_cost_usd - 0.06).abs() < 1e-6);

    let resp_task = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/tasks/T293/finops".into(),
            query: None,
            headers: browser_headers(),
            body: vec![],
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(resp_task.status, HttpStatus::Ok);
    let detail: crate::db::FinOpsTaskDetail = serde_json::from_slice(&resp_task.body).unwrap();
    assert_eq!(detail.phases.len(), 2);
    assert_eq!(detail.phases[0].phase, "requirement");
    assert_eq!(detail.phases[1].phase, "implement");
    assert_eq!(detail.summary.total_tokens, 25800);

    let resp_html = HttpServer::handle_request(&HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: vec![],
        body: vec![],
    });
    let html = String::from_utf8(resp_html.body).unwrap();
    assert!(html.contains(r#"id="finops-btn""#));
    assert!(html.contains(r#"id="finops-modal""#));
    assert!(html.contains(r#"id="finops-scope-project""#));
    assert!(html.contains(r#"id="finops-scope-global""#));
    assert!(html.contains(r#"id="inspector-finops-btn""#));
    assert!(html.contains(r#"data-card-action="finops""#));
    assert!(html.contains("function openFinOpsModal("));
    assert!(html.contains("function setFinOpsScope("));
}

#[test]
fn test_t293_global_finops_api_aggregates_projects_and_drills_down() {
    static GLOBAL_FINOPS_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = GLOBAL_FINOPS_ENV_LOCK.lock().unwrap();

    struct EnvRestore(Option<std::ffi::OsString>);
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.0 {
                Some(v) => std::env::set_var(crate::finops::FINOPS_DB_PATH_ENV, v),
                None => std::env::remove_var(crate::finops::FINOPS_DB_PATH_ENV),
            }
        }
    }
    let _restore = EnvRestore(std::env::var_os(crate::finops::FINOPS_DB_PATH_ENV));

    let dir = tempfile::tempdir().unwrap();
    let global_db_path = dir.path().join(".dusky/finops.db");
    let current_repo = dir.path().join("current-repo");
    let current_active = current_repo.join("agent-work/log");
    let other_repo = dir.path().join("other-service");
    std::fs::create_dir_all(&current_active).unwrap();
    std::fs::create_dir_all(&other_repo).unwrap();

    std::env::set_var(crate::finops::FINOPS_DB_PATH_ENV, &global_db_path);

    let global_store = crate::finops::GlobalFinOpsStore::open(&global_db_path).unwrap();
    let other_usage = crate::provider::TokenUsage {
        input_tokens: Some(3000),
        output_tokens: Some(700),
        cache_read_tokens: Some(1000),
        cache_write_tokens: Some(0),
        model: Some("gpt-5.4".to_string()),
        reported_cost_usd: Some(0.032),
    };
    global_store
        .record_usage(
            &other_repo,
            "run-other-1",
            "T77",
            "implement",
            "complete",
            Some(8000),
            "2026-12-17T03:00:00Z",
            Some("2026-12-17T03:00:08Z"),
            &other_usage,
        )
        .unwrap();

    let local_db = crate::db::SqliteStore::open_in_memory().unwrap();
    let cur_usage = crate::provider::TokenUsage {
        input_tokens: Some(5000),
        output_tokens: Some(1200),
        cache_read_tokens: Some(8000),
        cache_write_tokens: Some(200),
        model: Some("claude-sonnet-4-6".to_string()),
        reported_cost_usd: Some(0.055),
    };
    local_db
        .record_phase_log_with_usage(
            crate::db::NewPhaseLogParams {
                run_id: "run-cur-1",
                task_code: "T293",
                phase: "design",
                status: "complete",
                verdict: Some("pass"),
                log_output: None,
                started_at: "2026-12-17T04:00:00Z",
                completed_at: Some("2026-12-17T04:00:06Z"),
                duration_ms: Some(6000),
            },
            Some(&cur_usage),
        )
        .unwrap();

    let resp_global = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/finops".into(),
            query: Some("scope=global".into()),
            headers: browser_headers(),
            body: vec![],
        },
        Some(&local_db),
        Some(&current_active),
    );
    assert_eq!(resp_global.status, HttpStatus::Ok);
    let global_ov: crate::finops::GlobalFinOpsOverview =
        serde_json::from_slice(&resp_global.body).unwrap();
    assert_eq!(global_ov.scope, "global");
    assert_eq!(global_ov.tracked_projects, 2);
    assert_eq!(global_ov.tracked_tasks, 2);
    assert_eq!(global_ov.total_input_tokens, 8000);
    assert_eq!(global_ov.total_output_tokens, 1900);
    assert!((global_ov.total_cost_usd - 0.087).abs() < 1e-6);

    let cur_proj = global_ov
        .projects
        .iter()
        .find(|p| p.project_name == "current-repo")
        .expect("current-repo present");
    assert!(cur_proj.is_current_project);

    let other_proj = global_ov
        .projects
        .iter()
        .find(|p| p.project_name == "other-service")
        .expect("other-service present");
    assert!(!other_proj.is_current_project);

    let encoded_other = other_proj.project_root.replace('/', "%2F");
    let resp_other_tasks = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/finops".into(),
            query: Some(format!("scope=global&project={encoded_other}")),
            headers: browser_headers(),
            body: vec![],
        },
        Some(&local_db),
        Some(&current_active),
    );
    assert_eq!(resp_other_tasks.status, HttpStatus::Ok);
    let other_ov: crate::db::FinOpsOverview =
        serde_json::from_slice(&resp_other_tasks.body).unwrap();
    assert_eq!(other_ov.tasks.len(), 1);
    assert_eq!(other_ov.tasks[0].task_code, "T77");

    let resp_t77 = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/tasks/T77/finops".into(),
            query: Some(format!("scope=global&project={encoded_other}")),
            headers: browser_headers(),
            body: vec![],
        },
        Some(&local_db),
        Some(&current_active),
    );
    assert_eq!(resp_t77.status, HttpStatus::Ok);
    let t77_detail: crate::db::FinOpsTaskDetail = serde_json::from_slice(&resp_t77.body).unwrap();
    assert_eq!(t77_detail.phases.len(), 1);
    assert_eq!(t77_detail.phases[0].phase, "implement");
    assert_eq!(t77_detail.phases[0].model.as_deref(), Some("gpt-5.4"));
}

#[test]
#[ignore = "requires node and playwright chromium"]
fn test_t293_finops_icon_and_overlay_modal_in_browser() {
    let resp_html = HttpServer::handle_request(&HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: vec![],
        body: vec![],
    });
    let html = String::from_utf8(resp_html.body).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let html_path = tmp.path().join("dashboard.html");
    std::fs::write(&html_path, &html).unwrap();

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("t293_finops_modal_fixture.js");
    let output = std::process::Command::new("node")
        .arg(&fixture)
        .arg(&html_path)
        .output()
        .expect("run t293_finops_modal_fixture.js");
    assert!(
        output.status.success(),
        "T293 browser fixture failed:
stdout: {}
stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t291_settings_api_persists_and_forwards_mcp_all_phases() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let resp_get = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/settings".into(),
            query: None,
            headers: browser_headers(),
            body: vec![],
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(resp_get.status, HttpStatus::Ok);
    let initial: SettingsResponse = serde_json::from_slice(&resp_get.body).unwrap();
    assert!(!initial.mcp_all_phases);

    let resp_post = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Post,
            path: "/api/settings".into(),
            query: None,
            headers: browser_headers(),
            body: serde_json::to_vec(&UpdateSettingsRequest {
                mcp_all_phases: Some(true),
                ..Default::default()
            })
            .unwrap(),
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(resp_post.status, HttpStatus::Ok);
    let updated: SettingsResponse = serde_json::from_slice(&resp_post.body).unwrap();
    assert!(updated.mcp_all_phases);
    assert!(db.get_app_settings().unwrap().mcp_all_phases);

    let cmd_on = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: dir.path(),
        active_dir: dir.path(),
        code: "T291",
        provider: "claude",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: Some("build"),
        mcp_all_phases: true,
        observation_mode: None,
        auto_decompose: true,
    });
    let args_on: Vec<String> = cmd_on
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(
        args_on.contains(&"--mcp-all-phases".to_string()),
        "{args_on:?}"
    );

    let cmd_off = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: dir.path(),
        active_dir: dir.path(),
        code: "T291",
        provider: "claude",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: Some("build"),
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args_off: Vec<String> = cmd_off
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(
        !args_off.contains(&"--mcp-all-phases".to_string()),
        "{args_off:?}"
    );

    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="setting-mcp-all-phases""#));
}

fn started_task_admission(code: &str, pid: u32) -> TaskAdmission {
    TaskAdmission::Started(StartTaskResponse {
        status: "running".to_string(),
        task_code: code.to_string(),
        pid: Some(pid),
        slot_index: Some(0),
        message: "started".to_string(),
        run_id: None,
        ..Default::default()
    })
}

fn setup_single_repo_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, crate::db::SqliteStore) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let dir = repo.join("agent-work/log");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    (tmp, repo, dir, db)
}

#[test]
fn test_t296_single_slot_holds_when_active_task_is_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 1;
    db.update_app_settings(&settings).unwrap();

    let make_task = |code: &str, status: &str, paused: bool, user_input: Option<&str>| {
        serde_json::json!({
            "code": code,
            "slug": format!("task-{}", code.to_lowercase()),
            "title": format!("Task {code}"),
            "stage": if status == "FAILED" { "FAILED" } else if status == "TIMED_OUT" { "TIMED_OUT" } else { "IN_PROGRESS" },
            "status": status,
            "priority": "HIGH",
            "created": "2026-12-17T00:00:00Z",
            "last_updated": "2026-12-17T00:00:00Z",
            "paused": paused,
            "userInput": user_input
        })
    };

    std::fs::write(
        active_dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", "IMPLEMENT_IN_PROGRESS", false, Some("waiting")),
            make_task("T2", "PENDING", false, None),
        ]))
        .unwrap(),
    )
    .unwrap();
    db.enqueue_task("T2").unwrap();

    let mut launched: Vec<String> = Vec::new();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 42000))
    });
    assert!(
        launched.is_empty(),
        "queued T2 must not launch while T1 is waiting: {launched:?}"
    );
    assert_eq!(db.queued_tasks().unwrap(), vec!["T2".to_string()]);

    std::fs::write(
        active_dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", "FAILED", false, None),
            make_task("T2", "PENDING", false, None),
        ]))
        .unwrap(),
    )
    .unwrap();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 42001))
    });
    assert!(
        launched.is_empty(),
        "queued T2 must not launch while unpaused T1 is FAILED: {launched:?}"
    );

    std::fs::write(
        active_dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", "FAILED", true, None),
            make_task("T2", "PENDING", false, None),
        ]))
        .unwrap(),
    )
    .unwrap();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 42002))
    });
    assert_eq!(
        launched,
        vec!["T2".to_string()],
        "pausing FAILED T1 must release the single slot and launch T2"
    );
    launched.clear();

    std::fs::write(
        active_dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", "COMPLETED", false, Some("waiting")),
            make_task("T2", "PENDING", false, None),
        ]))
        .unwrap(),
    )
    .unwrap();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 42002))
    });
    assert_eq!(launched, vec!["T2".to_string()]);
}

#[test]
fn test_t297_completed_card_green_border_and_wider_settings_modal() {
    let html = render_agentic_dev_ui();
    assert!(
        html.contains(
            ".task-card.completed-card {
            background-color: var(--bg-surface);
            border-color: var(--swimlane-completed);"
        ),
        "completed card must use default var(--bg-surface) interior with green border"
    );
    assert!(
        html.contains("max-width: 1080px;"),
        "settings modal must be widened to 1080px"
    );
    assert!(
        html.contains("grid-template-columns: minmax(340px, 0.9fr) minmax(460px, 1.35fr);"),
        "settings grid must allocate generous width to settings file & CLI args column"
    );
}

#[test]
fn test_lateral_finops_modal_custom_session_select_and_docs_dialog() {
    let docs_resp = HttpServer::handle_request(&HttpRequest {
        method: HttpMethod::Get,
        path: "/docs".into(),
        query: None,
        headers: vec![],
        body: vec![],
    });
    assert_eq!(docs_resp.status, HttpStatus::Ok);
    let docs_html = String::from_utf8(docs_resp.body).unwrap();
    assert!(docs_html.contains("User Guide"));
    assert!(docs_html.contains("Zero-Proxy FinOps"));
    assert!(docs_html.contains("Smart Per-Stage MCP Policy"));

    let ui_html = render_agentic_dev_ui();
    assert!(ui_html.contains(
        ".finops-modal-card {
            max-width: 1080px;
            width: 95vw;"
    ));
    assert!(ui_html.contains(r#"id="finops-refresh-btn""#));
    assert!(ui_html.contains(r#"id="setting-session-mode-dropdown""#));
    assert!(ui_html.contains(r#"id="setting-session-mode-trigger""#));
    assert!(ui_html.contains(r#"id="docs-btn""#));
    assert!(ui_html.contains(r#"id="docs-modal""#));
    assert!(ui_html.contains(r#"id="docs-modal-frame""#));
}

#[test]
fn test_observation_mode_settings_and_error_attn_labels() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let resp_get = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Get,
            path: "/api/settings".into(),
            query: None,
            headers: browser_headers(),
            body: vec![],
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(resp_get.status, HttpStatus::Ok);
    let initial: SettingsResponse = serde_json::from_slice(&resp_get.body).unwrap();
    assert_eq!(initial.observation_mode, "off");

    let resp_post = HttpServer::handle_request_with_context(
        &HttpRequest {
            method: HttpMethod::Post,
            path: "/api/settings".into(),
            query: None,
            headers: browser_headers(),
            body: serde_json::to_vec(&UpdateSettingsRequest {
                observation_mode: Some("create-tasks".to_string()),
                ..Default::default()
            })
            .unwrap(),
        },
        Some(&db),
        Some(dir.path()),
    );
    assert_eq!(resp_post.status, HttpStatus::Ok);
    let updated: SettingsResponse = serde_json::from_slice(&resp_post.body).unwrap();
    assert_eq!(updated.observation_mode, "create-tasks");
    assert_eq!(
        db.get_app_settings().unwrap().observation_mode,
        "create-tasks"
    );

    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: dir.path(),
        active_dir: dir.path(),
        code: "T300",
        provider: "claude",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: Some("build"),
        mcp_all_phases: false,
        observation_mode: Some("create-tasks"),
        auto_decompose: true,
    });
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    let pos = args
        .iter()
        .position(|a| a == "--observation-mode")
        .expect("flag present");
    assert_eq!(args[pos + 1], "create-tasks");

    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="setting-observation-mode-dropdown""#));
    assert!(html.contains(r#"class="callout-pill callout-pill-error">ERROR</span>"#));
    assert!(html.contains(r#"class="callout-pill callout-pill-attn">ATTN</span>"#));
    assert!(html.contains(r#"id="inspector-error-banner""#));
}

#[test]
fn test_lifecycle_metrics_inspector_tabs_and_custom_dropdowns() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let active_dir = tmp.path();
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");

    let create_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: br#"{"slug":"lifecycle-check","title":"Lifecycle Check","priority":"HIGH"}"#.to_vec(),
    };
    let create_resp =
        HttpServer::handle_request_with_context(&create_req, Some(&db), Some(active_dir));
    assert_eq!(create_resp.status, HttpStatus::Created);

    db.update_task_blocked_state("T1", true, "2026-12-17T06:00:00Z")
        .unwrap();
    db.update_task_blocked_state("T1", false, "2026-12-17T06:05:00Z")
        .unwrap();
    let metrics = db.query_task_lifecycle_metrics().unwrap();
    let m = metrics.get("T1").expect("T1 lifecycle metrics");
    assert!(m.created_at.as_deref().is_some());
    assert_eq!(m.blocked_since, None);
    assert_eq!(m.blocked_duration_ms, 300_000);

    let list_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let list_resp = HttpServer::handle_request_with_context(&list_req, Some(&db), Some(active_dir));
    assert_eq!(list_resp.status, HttpStatus::Ok);
    let cards: Vec<serde_json::Value> = serde_json::from_slice(&list_resp.body).unwrap();
    assert_eq!(cards.len(), 1);
    assert!(cards[0]["created_at"].as_str().is_some());
    assert!(cards[0]["backlog_duration_ms"].as_u64().is_some());
    assert_eq!(cards[0]["blocked_duration_ms"].as_u64(), Some(300_000));

    let ui_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let ui_resp = HttpServer::handle_request_with_context(&ui_req, Some(&db), Some(active_dir));
    assert_eq!(ui_resp.status, HttpStatus::Ok);
    let html = String::from_utf8(ui_resp.body).unwrap();
    assert!(html.contains(r#"id="finops-refresh-btn""#));
    assert!(!html.contains(r#"</svg><span>Refresh</span></button>"#));
    assert!(html.contains(r#"id="setting-theme-dropdown""#));
    assert!(html.contains(r#"id="setting-provider-dropdown""#));
    assert!(html.contains(r#"id="inspector-created-at""#));
    assert!(html.contains(r#"id="inspector-backlog-time""#));
    assert!(html.contains(r#"id="inspector-blocked-time""#));
    assert!(html.contains("function getInspectorPhaseEntries()"));
    assert!(html.contains("row.verdictVal = 'PASS';"));
}

#[test]
fn test_t301_settings_auto_decompose_and_worker_forwarding() {
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");

    let get_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/settings".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let get_resp = HttpServer::handle_request_with_context(&get_req, Some(&db), None);
    assert_eq!(get_resp.status, HttpStatus::Ok);
    let initial: SettingsResponse = serde_json::from_slice(&get_resp.body).unwrap();
    assert!(initial.auto_decompose);

    let post_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&UpdateSettingsRequest {
            theme: Some("light".to_string()),
            parallelism: Some(1),
            provider: Some("gemini".to_string()),
            auto_decompose: Some(false),
            ..Default::default()
        })
        .unwrap(),
    };
    let post_resp = HttpServer::handle_request_with_context(&post_req, Some(&db), None);
    assert_eq!(post_resp.status, HttpStatus::Ok);
    let updated: SettingsResponse = serde_json::from_slice(&post_resp.body).unwrap();
    assert!(!updated.auto_decompose);
    assert!(!db.get_app_settings().unwrap().auto_decompose);

    let tmp = tempfile::tempdir().unwrap();
    let cmd_disabled = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: tmp.path(),
        active_dir: tmp.path(),
        code: "T301",
        provider: "gemini",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: Some("build"),
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: false,
    });
    let args_disabled: Vec<String> = cmd_disabled
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(args_disabled.iter().any(|a| a == "--no-auto-decompose"));

    let cmd_enabled = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: tmp.path(),
        active_dir: tmp.path(),
        code: "T301",
        provider: "gemini",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: Some("build"),
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args_enabled: Vec<String> = cmd_enabled
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert!(args_enabled.iter().any(|a| a == "--auto-decompose"));
    assert!(!args_enabled.iter().any(|a| a == "--no-auto-decompose"));
}

#[test]
fn test_t303_new_task_scope_ui_controls_and_parent_auto_completion() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let active_dir = tmp.path();
    let index_path = active_dir.join("index.json");
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");

    let create_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: br#"{"slug":"epic-parent","title":"Epic Parent","priority":"HIGH","scope":"epic"}"#
            .to_vec(),
    };
    let create_resp =
        HttpServer::handle_request_with_context(&create_req, Some(&db), Some(active_dir));
    assert_eq!(create_resp.status, HttpStatus::Created);
    let meta = db.query_task_decomposition_meta().unwrap();
    assert_eq!(meta.get("T1").unwrap().scope.as_deref(), Some("epic"));

    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
        tasks[0].blocked_by = vec!["T2".into(), "T3".into()];
        tasks.push(crate::model::TaskEntry {
            code: crate::model::TaskCode::new("T2").unwrap(),
            slug: "child-impl".into(),
            title: "Child Impl".into(),
            status: crate::model::TaskStatus::TaskCompleted,
            priority: "HIGH".into(),
            created: "2026-12-17T00:00:00Z".into(),
            last_updated: "2026-12-17T00:05:00Z".into(),
            description: None,
            commit: Some("abc1234".into()),
            user_input: None,
            paused: false,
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
        });
        tasks.push(crate::model::TaskEntry {
            code: crate::model::TaskCode::new("T3").unwrap(),
            slug: "child-verify".into(),
            title: "Child Verify".into(),
            status: crate::model::TaskStatus::ReviewDone,
            priority: "HIGH".into(),
            created: "2026-12-17T00:00:00Z".into(),
            last_updated: "2026-12-17T00:10:00Z".into(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: vec!["T2".into()],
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
        });
        Ok(())
    })
    .unwrap();
    db.migrate_tasks_from_index(&index_path).unwrap();
    db.set_task_decomposition_meta("T2", Some("single"), Some("T1"))
        .unwrap();
    db.set_task_decomposition_meta("T3", Some("single"), Some("T1"))
        .unwrap();

    let list_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let list_resp = HttpServer::handle_request_with_context(&list_req, Some(&db), Some(active_dir));
    assert_eq!(list_resp.status, HttpStatus::Ok);
    let cards: Vec<serde_json::Value> = serde_json::from_slice(&list_resp.body).unwrap();
    let t1 = cards.iter().find(|c| c["code"] == "T1").unwrap();
    let t2 = cards.iter().find(|c| c["code"] == "T2").unwrap();
    assert_eq!(t1["status"], "TASK_COMPLETED");
    assert_eq!(t1["scope"], "epic");
    assert_eq!(t2["parent_code"], "T1");
    assert_eq!(t2["scope"], "single");

    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="setting-auto-decompose""#));
    assert!(html.contains(r#"id="setting-auto-decompose""#));
    assert!(html.contains("parent-epic-badge"));
    assert!(html.contains("epic-progress-wrap"));
}

#[test]
fn test_t305_todo_lane_dep_overflow_and_auto_queue_dependencies() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let active_dir = tmp.path();
    let index_path = active_dir.join("index.json");
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");

    let defaults = db.get_app_settings().unwrap();
    assert!(!defaults.auto_queue_dependencies);

    std::fs::write(
            &index_path,
            r#"[
  {"code":"T1","slug":"root-task","title":"Root","status":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z","paused":true},
  {"code":"T2","slug":"mid-task","title":"Mid","status":"PENDING","priority":"HIGH","created":"2026-12-17T00:01:00Z","last_updated":"2026-12-17T00:01:00Z","paused":true,"blocked_by":["T1"]},
  {"code":"T3","slug":"leaf-task","title":"Leaf","status":"PENDING","priority":"HIGH","created":"2026-12-17T00:02:00Z","last_updated":"2026-12-17T00:02:00Z","paused":true,"blocked_by":["T2"]}
]"#,
        )
        .unwrap();
    db.migrate_tasks_from_index(&index_path).unwrap();

    let req_reject = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T3/start".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_reject = HttpServer::handle_request_with_execution_context(
        &req_reject,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp_reject.status, HttpStatus::BadRequest);

    let req_chain = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T3/start".into(),
        query: None,
        headers: browser_headers(),
        body: br#"{"queue_dependencies":true}"#.to_vec(),
    };
    let resp_chain =
        HttpServer::handle_request_with_context(&req_chain, Some(&db), Some(active_dir));
    assert_eq!(resp_chain.status, HttpStatus::Ok);
    assert_eq!(
        db.queued_tasks().unwrap(),
        vec!["T1".to_string(), "T2".to_string(), "T3".to_string()]
    );

    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
        tasks[0].status = crate::model::TaskStatus::Failed;
        Ok(())
    })
    .unwrap();
    let resp_failed_dep =
        HttpServer::handle_request_with_context(&req_chain, Some(&db), Some(active_dir));
    assert_eq!(resp_failed_dep.status, HttpStatus::BadRequest);
    let err_body = String::from_utf8(resp_failed_dep.body).unwrap();
    assert!(err_body.contains("T1"));

    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="setting-auto-queue-dependencies""#));
    assert!(html.contains(r#"id="dep-queue-modal""#));
    assert!(html.contains(r#"id="dep-queue-task-only-btn""#));
    assert!(html.contains("confirmDepQueueTaskOnly"));
    assert!(html.contains("queued_awaiting_prerequisites"));
    assert!(html.contains("dep-pill-overflow"));
    assert!(html.contains("const isAttnRequired = t.userInput === 'REQUIRED';"));
}

#[test]
fn test_t11_quota_pause_ui_controls_present() {
    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="quota-pause-banner""#));
    assert!(html.contains(r#"id="quota-resume-btn""#));
    assert!(html.contains(r#"id="setting-quota-pause-enabled""#));
    assert!(html.contains(r#"id="setting-quota-gemini-mode""#));
    assert!(html.contains(r#"id="setting-quota-cursor-min-pct""#));
    assert!(html.contains("/api/system/quota-resume"));
    assert!(html.contains("/api/system/quota-status"));
    assert!(html.contains("collectQuotaPauseSettings"));
}

#[test]
fn test_t12_board_loading_skeleton_cached_hydration_and_housekeeping_tick() {
    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"class="swimlane-container board-loading""#));
    assert!(html.contains(r#"class="skeleton-card""#));
    assert!(html.contains("board-refreshing-cache"));
    assert!(html.contains("hydrateCachedBoard"));
    assert!(html.contains("BOARD_CACHE_KEY"));
    assert!(html.contains("dusky-skeleton-shimmer"));

    let refresh_pos = html
        .find("function refreshBoard() {\n            fetchTasks().finally(refreshBoardSecondaryMetadata);")
        .expect("refreshBoard must prioritise fetchTasks() before secondary metadata");
    assert!(refresh_pos > 0);
    assert!(html.contains(r#"id="jump-provider-settings-btn""#));
    assert!(html.contains(r#"id="provider-settings-section""#));
    assert!(html.contains("function focusProviderSettingsSection()"));
    assert!(html.contains("DEFAULT_PROVIDER_OPTIONS.map"));

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let store = crate::db::SqliteStore::open(dir.join("dusky.db")).unwrap();
    let mut settings = store.get_app_settings().unwrap();
    settings.auto_archive = true;
    settings.archive_days = 1;
    store.update_app_settings(&settings).unwrap();

    let old_task = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T1").unwrap(),
        slug: "old-done".to_string(),
        title: "Old done task".to_string(),
        status: crate::model::TaskStatus::TaskCompleted,
        priority: "MEDIUM".to_string(),
        created: "2020-01-01T00:00:00Z".to_string(),
        last_updated: "2020-01-01T00:00:00Z".to_string(),
        description: None,
        commit: None,
        user_input: None,
        paused: false,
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
    };
    crate::queue::TaskQueue::save_index(&dir.join("index.json"), std::slice::from_ref(&old_task))
        .unwrap();
    store.import_tasks(&[old_task]).unwrap();

    HttpServer::tick_board_housekeeping(Some(&store), Some(dir), None);
    let after_tick = store.query_tasks().unwrap();
    assert!(
        after_tick[0].archived,
        "background tick_board_housekeeping must archive expired completed tasks"
    );

    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&store), Some(dir));
    assert_eq!(resp.status, HttpStatus::Ok);
    let board: Vec<serde_json::Value> = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(board[0]["archived"], true);
}

#[test]
fn test_t13_ui_uses_server_unresolved_prerequisites_and_docs_explain_contract() {
    let html = render_agentic_dev_ui();
    assert!(html.contains("function getTaskUnresolvedDeps(task, allTasks)"));
    assert!(html.contains("isDepSatisfied(depStr, tasks, t)"));
    assert!(html.contains("OBSERVATION_DONE"));
    assert!(crate::server::http::EMBEDDED_USER_GUIDE_HTML
        .contains("TaskQueue::is_task_dependency_satisfied"));
}

#[test]
fn test_t15_tasks_etag_304_and_decoupled_polling() {
    let html = render_agentic_dev_ui();
    assert!(html.contains("setInterval(pollTasksOnly, 5000)"));
    assert!(html.contains("setInterval(refreshBoardSecondaryMetadata, 30000)"));
    assert!(html.contains("If-None-Match"));
    assert!(html.contains("r.status === 304"));
    assert!(html.contains("hasLiveTickingTasks"));

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let store = crate::db::SqliteStore::open(dir.join("dusky.db")).unwrap();
    crate::queue::TaskQueue::save_index(&dir.join("index.json"), &[]).unwrap();

    let req1 = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp1 = HttpServer::handle_request_with_context(&req1, Some(&store), Some(dir));
    assert_eq!(resp1.status, HttpStatus::Ok);
    let etag = resp1
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
        .map(|(_, v)| v.clone())
        .expect("GET /api/tasks must emit ETag");

    let mut headers2 = browser_headers();
    headers2.push(("If-None-Match".to_string(), etag.clone()));
    let req2 = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: headers2,
        body: Vec::new(),
    };
    let resp2 = HttpServer::handle_request_with_context(&req2, Some(&store), Some(dir));
    assert_eq!(resp2.status, HttpStatus::NotModified);
    assert!(resp2.body.is_empty());
}

#[test]
fn test_t307_repositories_api_and_title_only_task_creation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_a = tmp.path().join("repo-alpha");
    let repo_b = tmp.path().join("repo-beta");
    let not_git = tmp.path().join("not-a-git-repo");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(&not_git).unwrap();

    let active_dir = repo_a.join("agent-work/log");
    std::fs::create_dir_all(&active_dir).unwrap();
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");

    let get_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/repositories".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let get_resp = HttpServer::handle_request_with_execution_context(
        &get_req,
        Some(&db),
        Some(&active_dir),
        Some(&repo_a),
    );
    assert_eq!(get_resp.status, HttpStatus::Ok);
    let initial: Vec<crate::db::RepositoryRecord> = serde_json::from_slice(&get_resp.body).unwrap();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].name, "repo-alpha");
    assert_eq!(initial[0].color_index, 0);
    assert!(initial[0].selected);

    let bad_post = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/repositories".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&CreateRepositoryRequest {
            name: "NotGit".into(),
            path: not_git.to_string_lossy().to_string(),
            selected: None,
        })
        .unwrap(),
    };
    assert_eq!(
        HttpServer::handle_request_with_context(&bad_post, Some(&db), Some(&active_dir)).status,
        HttpStatus::BadRequest
    );

    let ok_post = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/repositories".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&CreateRepositoryRequest {
            name: "Beta Service".into(),
            path: repo_b.to_string_lossy().to_string(),
            selected: Some(true),
        })
        .unwrap(),
    };
    let ok_resp = HttpServer::handle_request_with_context(&ok_post, Some(&db), Some(&active_dir));
    assert_eq!(ok_resp.status, HttpStatus::Created);
    let rec_b: crate::db::RepositoryRecord = serde_json::from_slice(&ok_resp.body).unwrap();
    assert_eq!(rec_b.name, "Beta Service");
    assert_eq!(rec_b.color_index, 1);

    let patch_req = HttpRequest {
        method: HttpMethod::from("PATCH"),
        path: format!("/api/repositories/{}", rec_b.id),
        query: None,
        headers: browser_headers(),
        body: br#"{"name":"Beta API","selected":false}"#.to_vec(),
    };
    let patch_resp =
        HttpServer::handle_request_with_context(&patch_req, Some(&db), Some(&active_dir));
    assert_eq!(patch_resp.status, HttpStatus::Ok);
    let patched: crate::db::RepositoryRecord = serde_json::from_slice(&patch_resp.body).unwrap();
    assert_eq!(patched.name, "Beta API");
    assert!(!patched.selected);

    let del_req = HttpRequest {
        method: HttpMethod::Delete,
        path: format!("/api/repositories/{}", rec_b.id),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    assert_eq!(
        HttpServer::handle_request_with_context(&del_req, Some(&db), Some(&active_dir)).status,
        HttpStatus::Ok
    );
    assert!(repo_b.join(".git").is_dir());

    let title_only = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: br#"{"title":"Add Multi-Repo Support!","priority":"HIGH"}"#.to_vec(),
    };
    let created_resp =
        HttpServer::handle_request_with_context(&title_only, Some(&db), Some(&active_dir));
    assert_eq!(created_resp.status, HttpStatus::Created);
    let created_json: serde_json::Value = serde_json::from_slice(&created_resp.body).unwrap();
    assert_eq!(created_json["slug"], "add-multi-repo-support");
    assert_eq!(created_json["title"], "Add Multi-Repo Support!");
}

#[test]
fn test_t308_multi_repo_aggregation_routing_and_worker_dispatch() {
    let _env_lock = crate::dusky_home::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().expect("tempdir");
    let _dusky_home =
        crate::dusky_home::EnvGuard::set(crate::dusky_home::DUSKY_HOME_ENV, tmp.path());
    let repo_a = tmp.path().join("repo-alpha");
    let repo_b = tmp.path().join("repo-beta");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();

    let active_dir_a = crate::dusky_home::default_active_dir_for_repo(&repo_a);
    std::fs::create_dir_all(&active_dir_a).unwrap();
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");

    let rec_a = db
        .register_repository("Alpha Service", repo_a.to_str().unwrap(), true)
        .expect("register alpha");
    let rec_b = db
        .register_repository("Beta Portal", repo_b.to_str().unwrap(), true)
        .expect("register beta");
    assert_eq!(rec_a.color_index, 0);
    assert_eq!(rec_b.color_index, 1);

    let create_a = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Alpha Init",
            "priority": "HIGH",
            "repo_id": rec_a.id
        }))
        .unwrap(),
    };
    let resp_a = HttpServer::handle_request_with_execution_context(
        &create_a,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_a.status, HttpStatus::Created);
    let json_a: serde_json::Value = serde_json::from_slice(&resp_a.body).unwrap();
    assert_eq!(json_a["code"], "T1");
    assert_eq!(json_a["repo_id"], rec_a.id);
    assert_eq!(json_a["repo_name"], "Alpha Service");
    assert_eq!(json_a["repo_color_index"], 0);

    let create_b = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Beta Init",
            "priority": "MEDIUM",
            "repo_id": rec_b.id
        }))
        .unwrap(),
    };
    let resp_b = HttpServer::handle_request_with_execution_context(
        &create_b,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_b.status, HttpStatus::Created);
    let json_b: serde_json::Value = serde_json::from_slice(&resp_b.body).unwrap();
    assert_eq!(json_b["code"], "T1");
    assert_eq!(json_b["repo_id"], rec_b.id);
    assert_eq!(json_b["repo_name"], "Beta Portal");
    assert_eq!(json_b["repo_color_index"], 1);
    let beta_active = crate::dusky_home::default_active_dir_for_repo(&repo_b);
    assert!(beta_active.join("index.json").is_file());

    let create_unknown = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Orphan Task",
            "repo_id": "nonexistent-repo"
        }))
        .unwrap(),
    };
    let resp_unknown = HttpServer::handle_request_with_execution_context(
        &create_unknown,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_unknown.status, HttpStatus::NotFound);

    let get_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_all = HttpServer::handle_request_with_execution_context(
        &get_tasks,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_all.status, HttpStatus::Ok);
    let all_tasks: Vec<serde_json::Value> = serde_json::from_slice(&resp_all.body).unwrap();
    assert_eq!(all_tasks.len(), 2);
    assert!(all_tasks.iter().any(|t| t["repo_id"] == rec_a.id
        && t["repo_color_index"] == 0
        && t["slug"] == "alpha-init"));
    assert!(all_tasks.iter().any(|t| t["repo_id"] == rec_b.id
        && t["repo_color_index"] == 1
        && t["slug"] == "beta-init"));

    db.update_repository(&rec_b.id, None, Some(false)).unwrap();
    let resp_filtered = HttpServer::handle_request_with_execution_context(
        &get_tasks,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_filtered.status, HttpStatus::Ok);
    let filtered: Vec<serde_json::Value> = serde_json::from_slice(&resp_filtered.body).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0]["repo_id"], rec_a.id);

    db.update_repository(&rec_a.id, None, Some(false)).unwrap();
    let resp_empty = HttpServer::handle_request_with_execution_context(
        &get_tasks,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_empty.status, HttpStatus::Ok);
    let empty: Vec<serde_json::Value> = serde_json::from_slice(&resp_empty.body).unwrap();
    assert!(empty.is_empty());

    let alpha_task_dir = active_dir_a.join("T1-alpha-init");
    let beta_active = crate::dusky_home::default_active_dir_for_repo(&repo_b);
    let beta_task_dir = beta_active.join("T1-beta-init");
    std::fs::create_dir_all(&alpha_task_dir).unwrap();
    std::fs::create_dir_all(&beta_task_dir).unwrap();
    std::fs::write(alpha_task_dir.join("alpha-note.md"), "# Alpha Only").unwrap();
    std::fs::write(beta_task_dir.join("beta-note.md"), "# Beta Only").unwrap();

    let art_beta_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".into(),
        query: Some(format!("repo={}", rec_b.id)),
        headers: browser_headers(),
        body: Vec::new(),
    };
    let art_beta_resp = HttpServer::handle_request_with_execution_context(
        &art_beta_req,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(art_beta_resp.status, HttpStatus::Ok);
    let art_beta_body = String::from_utf8_lossy(&art_beta_resp.body);
    assert!(art_beta_body.contains("beta-note.md"));
    assert!(!art_beta_body.contains("alpha-note.md"));

    let art_missing_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".into(),
        query: Some("repo=unknown-repo".into()),
        headers: browser_headers(),
        body: Vec::new(),
    };
    let art_missing_resp = HttpServer::handle_request_with_execution_context(
        &art_missing_req,
        Some(&db),
        Some(&active_dir_a),
        Some(&repo_a),
    );
    assert_eq!(art_missing_resp.status, HttpStatus::NotFound);

    let beta_active_dir = crate::dusky_home::default_active_dir_for_repo(&repo_b);
    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("/usr/local/bin/dusky"),
        repo_root: &repo_b,
        active_dir: &beta_active_dir,
        code: "T1",
        provider: "claude",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: None,
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert_eq!(args[0], "--repo-root");
    assert_eq!(Path::new(&args[1]), repo_b.as_path());
    assert_eq!(args[2], "--dir");
    assert_eq!(Path::new(&args[3]), beta_active_dir.as_path());
}

#[test]
fn test_t309_repositories_modal_pastel_accents_and_simplified_new_task_ui() {
    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="repos-btn""#));
    assert!(html.contains(r#"id="repos-modal""#));
    assert!(html.contains(r#"id="add-repo-form""#));
    assert!(html.contains(r#"id="repo-form-error""#));
    assert!(html.contains("function openReposModal()"));
    assert!(html.contains("function toggleRepositorySelected("));

    for idx in 0..7 {
        assert!(
            html.contains(&format!("--repo-pastel-{idx}:")),
            "missing --repo-pastel-{idx}"
        );
        assert!(
            html.contains(&format!(".task-card.repo-accent-{idx}")),
            "missing .task-card.repo-accent-{idx}"
        );
    }
    assert!(html.contains("class=\"repo-badge\""));
    assert!(html.contains("function taskApiUrl("));

    assert!(!html.contains(r#"id="task-slug""#));
    assert!(!html.contains(r#"id="task-scope""#));
    assert!(!html.contains(r#"id="task-scope-dropdown""#));
    assert!(html.contains(r#"id="task-title" required"#));
    assert!(html.contains(r#"id="task-mode""#));
    assert!(html.contains(r#"id="commentary-btn-add-only""#));
    assert!(html.contains("Add & Retry"));
    assert!(html.contains("taskNeedsCommentaryRetryDefault"));
    assert!(!html.contains(r#"id="lane-blocked""#));
    assert!(html.contains(r#"id="attention-drawer""#));
    assert!(html.contains(r#"id="attention-tab""#));
    assert!(html.contains("function toggleAttentionDrawer()"));
    assert!(html.contains(r#"id="task-repo-group" hidden"#));
    assert!(html.contains(r#"id="task-repo-dropdown""#));
    assert!(html.contains("function syncNewTaskRepoPicker()"));

    assert!(EMBEDDED_USER_GUIDE_HTML.contains("Multi-Repository Management"));
}

#[test]
fn test_t311_global_slot_cap_enforced_across_repositories_and_retries() {
    let _env_lock = crate::dusky_home::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().expect("tempdir");
    let _dusky_home =
        crate::dusky_home::EnvGuard::set(crate::dusky_home::DUSKY_HOME_ENV, tmp.path());
    let repo_a = tmp.path().join("repo-alpha");
    let repo_b = tmp.path().join("repo-beta");
    let dir_a = crate::dusky_home::default_active_dir_for_repo(&repo_a);
    let dir_b = crate::dusky_home::default_active_dir_for_repo(&repo_b);
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::write(dir_a.join("index.json"), "[]").unwrap();
    std::fs::write(dir_b.join("index.json"), "[]").unwrap();

    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");
    let mut settings = db.get_app_settings().unwrap_or_default();
    settings.parallelism = 1;
    db.update_app_settings(&settings).unwrap();

    let rec_a = db
        .register_repository("Alpha", repo_a.to_str().unwrap(), true)
        .expect("register alpha");
    let rec_b = db
        .register_repository("Beta", repo_b.to_str().unwrap(), true)
        .expect("register beta");

    for (rid, title) in [(&rec_a.id, "Alpha Task"), (&rec_b.id, "Beta Task")] {
        let create_req = HttpRequest {
            method: HttpMethod::Post,
            path: "/api/tasks".into(),
            query: None,
            headers: browser_headers(),
            body: serde_json::to_vec(&serde_json::json!({
                "title": title,
                "repo_id": rid
            }))
            .unwrap(),
        };
        let resp = HttpServer::handle_request_with_execution_context(
            &create_req,
            Some(&db),
            Some(&dir_a),
            Some(&repo_a),
        );
        assert_eq!(resp.status, HttpStatus::Created);
    }

    let slots_a = crate::slot::SlotManager::slots_dir(&dir_a);
    crate::slot::SlotManager::acquire_slot(&slots_a, 1, "T1", std::process::id(), None)
        .expect("acquire slot in alpha");

    let slots_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/slots".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let slots_resp = HttpServer::handle_request_with_execution_context(
        &slots_req,
        Some(&db),
        Some(&dir_b),
        Some(&repo_b),
    );
    assert_eq!(slots_resp.status, HttpStatus::Ok);
    let active_slots: Vec<serde_json::Value> = serde_json::from_slice(&slots_resp.body).unwrap();
    assert_eq!(active_slots.len(), 1);
    assert_eq!(active_slots[0]["task_code"], "T1");

    let mut launch_attempts = 0usize;
    let tasks_b = crate::queue::TaskQueue::load_index(&dir_b.join("index.json")).unwrap();
    for attempt in 1..=2 {
        let result = HttpServer::admit_indexed_task_with_launcher(
            &tasks_b[0],
            &tasks_b,
            &dir_b,
            Some(&repo_b),
            Some(&db),
            None,
            AdmissionSource::DirectStart,
            |_| true,
            |_, _, _| {
                launch_attempts += 1;
                Ok(LaunchedWorker {
                    pid: Some(999999),
                    slot_index: Some(0),
                    slot_acquired_at: Some("2026-12-18T00:00:00Z".into()),
                })
            },
        );
        match result {
            Ok(TaskAdmission::Queued(resp)) => {
                assert_eq!(resp.status, "queued", "attempt {attempt} must queue");
            }
            _ => panic!("attempt {attempt} bypassed global slot cap"),
        }
    }
    assert_eq!(
        launch_attempts, 0,
        "must never spawn while global slot is occupied"
    );

    crate::slot::SlotManager::release_slot_for_task(&slots_a, "T1").unwrap();
    let after_release = HttpServer::admit_indexed_task_with_launcher(
        &tasks_b[0],
        &tasks_b,
        &dir_b,
        Some(&repo_b),
        Some(&db),
        None,
        AdmissionSource::DirectStart,
        |_| true,
        |_, _, effective_limit| {
            assert_eq!(effective_limit, 1);
            launch_attempts += 1;
            Ok(LaunchedWorker {
                pid: Some(std::process::id()),
                slot_index: Some(0),
                slot_acquired_at: Some("2026-12-18T00:00:00Z".into()),
            })
        },
    );
    assert!(matches!(after_release, Ok(TaskAdmission::Started(_))));
    assert_eq!(launch_attempts, 1);
}

#[test]
fn test_t312_multi_repo_task_scope_spec_prompt_and_add_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_a = tmp.path().join("repo-api");
    let repo_b = tmp.path().join("repo-web");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    let dir_a = repo_a.join("agent-work/log");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::write(dir_a.join("index.json"), "[]").unwrap();

    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");
    let mut settings = db.get_app_settings().unwrap_or_default();
    settings.provider = "claude".to_string();
    db.update_app_settings(&settings).unwrap();

    let rec_a = db
        .register_repository("API Service", repo_a.to_str().unwrap(), true)
        .expect("register api");
    let rec_b = db
        .register_repository("Web App", repo_b.to_str().unwrap(), true)
        .expect("register web");

    let create_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Sync Checkout Contract",
            "repo_ids": [rec_a.id, rec_b.id, rec_a.id]
        }))
        .unwrap(),
    };
    let resp = HttpServer::handle_request_with_execution_context(
        &create_req,
        Some(&db),
        Some(&dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp.status, HttpStatus::Created);
    let created: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(created["code"], "T1");
    assert_eq!(created["repo_id"], rec_a.id);
    let scoped = created["scoped_repos"].as_array().unwrap();
    assert_eq!(scoped.len(), 2);
    assert_eq!(scoped[0]["name"], "API Service");
    assert_eq!(scoped[1]["name"], "Web App");

    let spec_text =
        std::fs::read_to_string(dir_a.join("T1-sync-checkout-contract/requirement-spec.md"))
            .unwrap();
    assert!(spec_text.contains("## Authorised Repository Scope"));
    assert!(spec_text.contains(&rec_a.path));
    assert!(spec_text.contains(&rec_b.path));

    let mut stage_prompt = String::from("Base prompt");
    crate::prompts::PromptBuilder::append_repository_scope(
        &mut stage_prompt,
        Path::new(&rec_a.path),
        &[rec_a.path.clone(), rec_b.path.clone()],
    );
    assert!(stage_prompt.contains("## Authorised Repository Scope"));
    assert!(stage_prompt.contains(&rec_a.path));
    assert!(stage_prompt.contains(&rec_b.path));
    assert!(stage_prompt.contains("commit changes cleanly in each modified scoped repository"));

    db.update_repository(&rec_a.id, None, Some(false)).unwrap();
    let get_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let list_resp = HttpServer::handle_request_with_execution_context(
        &get_tasks,
        Some(&db),
        Some(&dir_a),
        Some(&repo_a),
    );
    assert_eq!(list_resp.status, HttpStatus::Ok);
    let board_tasks: Vec<serde_json::Value> = serde_json::from_slice(&list_resp.body).unwrap();
    assert_eq!(board_tasks.len(), 1);
    assert_eq!(board_tasks[0]["scoped_repos"].as_array().unwrap().len(), 2);

    let tasks_a = crate::queue::TaskQueue::load_index(&dir_a.join("index.json")).unwrap();
    let mut captured_provider_args: Option<String> = None;
    let admit = HttpServer::admit_indexed_task_with_launcher(
        &tasks_a[0],
        &tasks_a,
        &dir_a,
        Some(&repo_a),
        Some(&db),
        None,
        AdmissionSource::DirectStart,
        |_| true,
        |params, _, _| {
            captured_provider_args = params.provider_args.map(str::to_string);
            Ok(LaunchedWorker {
                pid: Some(std::process::id()),
                slot_index: Some(0),
                slot_acquired_at: Some("2026-12-18T00:00:00Z".into()),
            })
        },
    );
    assert!(matches!(admit, Ok(TaskAdmission::Started(_))));
    let pa = captured_provider_args.expect("expected --add-dir provider_args");
    assert!(pa.contains("--add-dir"), "provider_args was: {pa}");
    assert!(pa.contains(&rec_b.path), "provider_args was: {pa}");
    assert!(
        !pa.contains(&rec_a.path),
        "primary repo should not be duplicated in --add-dir: {pa}"
    );
}

#[test]
fn test_t325_worktree_task_api_create_list_and_aggregate() {
    use std::process::Command;

    let _guard = crate::dusky_home::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().expect("tempdir");
    let _dusky_home =
        crate::dusky_home::EnvGuard::set(crate::dusky_home::DUSKY_HOME_ENV, tmp.path());
    let repo = tmp.path().join("service");
    std::fs::create_dir_all(&repo).unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(&repo)
        .status()
        .expect("git init");
    std::fs::write(repo.join("README.md"), "x").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(&repo)
        .status()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t.com")
        .current_dir(&repo)
        .status()
        .unwrap();

    let active_dir = crate::dusky_home::default_active_dir_for_repo_with(&repo, Some(tmp.path()));
    std::fs::create_dir_all(&active_dir).unwrap();
    let db = crate::db::SqliteStore::open_in_memory().expect("in-memory sqlite");
    let rec = db
        .register_repository("Service", repo.to_str().unwrap(), true)
        .expect("register");

    let create_wt = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Worktree Feature",
            "priority": "HIGH",
            "repo_id": rec.id,
            "worktree_mode": "new",
            "worktree_name": "feature-x"
        }))
        .unwrap(),
    };
    let create_resp = HttpServer::handle_request_with_execution_context(
        &create_wt,
        Some(&db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(create_resp.status, HttpStatus::Created);
    let created: serde_json::Value = serde_json::from_slice(&create_resp.body).unwrap();
    assert_eq!(created["code"], "T1");
    assert_eq!(created["worktree_name"], "feature-x");

    let list_wt = HttpRequest {
        method: HttpMethod::Get,
        path: format!("/api/repositories/{}/worktrees", rec.id),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let list_resp = HttpServer::handle_request_with_execution_context(
        &list_wt,
        Some(&db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(list_resp.status, HttpStatus::Ok);
    let worktrees: Vec<serde_json::Value> = serde_json::from_slice(&list_resp.body).unwrap();
    assert!(worktrees
        .iter()
        .any(|w| w["name"] == "feature-x" && w["managed"] == true));

    let get_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let board_resp = HttpServer::handle_request_with_execution_context(
        &get_tasks,
        Some(&db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(board_resp.status, HttpStatus::Ok);
    let board: Vec<serde_json::Value> = serde_json::from_slice(&board_resp.body).unwrap();
    assert_eq!(board.len(), 1);
    assert_eq!(board[0]["code"], "T1");
    assert_eq!(board[0]["worktree_name"], "feature-x");
}

#[test]
fn test_t329_worktree_modal_card_badge_and_inspector_ui() {
    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="task-worktree-mode""#));
    assert!(html.contains(r#"value="new""#));
    assert!(html.contains(r#"id="task-worktree-existing""#));
    assert!(html.contains(r#"id="task-integrate-main-on-complete""#));
    assert!(html.contains("Integrate into main when the task completes"));
    assert!(html.contains("function syncNewTaskWorktreePicker()"));
    assert!(html.contains("function renderWorktreeBadgeHtml("));
    assert!(html.contains("function updateNewTaskWorktreeVisibility()"));
    assert!(html.contains("payload.worktree_mode = worktree_mode"));
    assert!(html.contains(".worktree-badge"));
    assert!(html.contains(r#"id="inspector-worktree-panel""#));
    assert!(html.contains(r#"id="inspector-wt-branch""#));
    assert!(html.contains(r#"id="inspector-wt-integrate""#));
    assert!(html.contains("openDeletedTaskInspector"));
    assert!(html.contains(r#"id="inspector-restore-btn""#));
    assert!(html.contains("data-view-code"));
}

#[test]
fn test_t313_multi_repo_tag_picker_and_badges_ui() {
    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="task-repo-tags""#));
    assert!(html.contains("function renderNewTaskRepoTags()"));
    assert!(html.contains("function handleAddTaskRepoFromSelect("));
    assert!(html.contains("function removeNewTaskRepoTag("));
    assert!(html.contains("repo-tag-chip"));
    assert!(html.contains("repo-badge-group"));
    assert!(html.contains("repo_ids: repoIds.length > 0 ? repoIds : null"));
}

#[test]
fn test_cross_repo_artifacts_logs_prompt_and_queue_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_a = tmp.path().join("repo-alpha");
    let repo_b = tmp.path().join("repo-beta");
    let dir_a = repo_a.join("agent-work/log");
    let dir_b = repo_b.join("agent-work/log");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(dir_a.join("T1-alpha-service")).unwrap();
    std::fs::create_dir_all(dir_b.join("T1-beta-portal")).unwrap();

    std::fs::write(
        dir_a.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "tasks": [{
                "code": "T1",
                "slug": "alpha-service",
                "title": "Alpha Service",
                "folder": "T1-alpha-service",
                "stage": "design",
                "status": "DESIGN_COMPLETE",
                "priority": "MEDIUM"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir_a.join("T1-alpha-service/design-T1.md"),
        "# Alpha Design\n```mermaid\ngraph TD; AlphaDB-->AlphaAPI;\n```\n",
    )
    .unwrap();
    std::fs::write(
        dir_a.join("T1-alpha-service/arch-diagram.mmd"),
        "graph TD; AlphaDB-->AlphaAPI;\n",
    )
    .unwrap();

    std::fs::write(
        dir_b.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "tasks": [{
                "code": "T1",
                "slug": "beta-portal",
                "title": "Beta Portal",
                "folder": "T1-beta-portal",
                "stage": "requirement",
                "status": "REQUIREMENT_COMPLETE",
                "priority": "MEDIUM"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir_b.join("T1-beta-portal/requirement-spec.md"),
        "# Beta Portal Spec\nStandalone frontend portal.\n",
    )
    .unwrap();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let rec_a = db
        .register_repository("Alpha", repo_a.to_str().unwrap(), true)
        .unwrap();
    let rec_b = db
        .register_repository("Beta", repo_b.to_str().unwrap(), true)
        .unwrap();

    let req_a = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".into(),
        query: Some(format!("repo={}", rec_a.id)),
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_a = HttpServer::handle_request_with_execution_context(
        &req_a,
        Some(&db),
        Some(&dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_a.status, HttpStatus::Ok);
    let arts_a: Vec<serde_json::Value> = serde_json::from_slice(&resp_a.body).unwrap();
    let names_a: Vec<String> = arts_a
        .iter()
        .filter_map(|v| v["path"].as_str().map(str::to_string))
        .collect();
    assert!(names_a.contains(&"design-T1.md".to_string()));
    assert!(names_a.contains(&"arch-diagram.mmd".to_string()));

    let req_b = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".into(),
        query: Some(format!("repo={}", rec_b.id)),
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_b = HttpServer::handle_request_with_execution_context(
        &req_b,
        Some(&db),
        Some(&dir_a),
        Some(&repo_a),
    );
    assert_eq!(resp_b.status, HttpStatus::Ok);
    let arts_b: Vec<serde_json::Value> = serde_json::from_slice(&resp_b.body).unwrap();
    let names_b: Vec<String> = arts_b
        .iter()
        .filter_map(|v| v["path"].as_str().map(str::to_string))
        .collect();
    assert!(names_b.contains(&"requirement-spec.md".to_string()));
    assert!(!names_b.contains(&"design-T1.md".to_string()));
    assert!(!names_b.contains(&"arch-diagram.mmd".to_string()));

    let mut prompt = String::from("Stage instructions for design.");
    crate::prompts::PromptBuilder::append_repository_scope(
        &mut prompt,
        &repo_b,
        &[repo_b.to_string_lossy().to_string()],
    );
    assert!(prompt.starts_with("## Authorised Repository Scope\n"));
    assert!(prompt.contains(&format!(
        "Working Directory: `{}`",
        repo_b.to_string_lossy()
    )));
    assert!(prompt.contains("Do NOT read, reference, or reuse design documents, diagrams, or code from any other repository on disk"));
    assert!(prompt.ends_with("Stage instructions for design."));

    db.enqueue_task_for_repo("T1", Some(&rec_b.id)).unwrap();
    let queued = db.queued_tasks_with_repos().unwrap();
    assert_eq!(queued, vec![("T1".to_string(), Some(rec_b.id.clone()))]);
}

#[test]
fn test_scheduled_tasks_lifecycle_bootstrap_and_min_interval() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo-sched");
    let active_dir = repo.join("agent-work/log");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&active_dir).unwrap();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let rec = db
        .register_repository("SchedRepo", repo.to_str().unwrap(), true)
        .unwrap();

    let bad_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/schedules".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Too Fast",
            "schedule": { "kind": "interval", "interval_minutes": 10 }
        }))
        .unwrap(),
    };
    let bad_resp = HttpServer::handle_request_with_execution_context(
        &bad_req,
        Some(&db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(bad_resp.status, HttpStatus::BadRequest);
    let bad_body = String::from_utf8_lossy(&bad_resp.body);
    assert!(bad_body.contains("at least 15 minutes"), "body: {bad_body}");

    let create_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/schedules".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "title": "Improve Unit Tests",
            "description": "Find untested branches and add unit tests.",
            "priority": "MEDIUM",
            "repo_ids": [rec.id],
            "schedule": {
                "kind": "daily",
                "time_of_day": "09:30",
                "utc_offset_minutes": 660
            },
            "auto_start": true,
            "skip_if_active": true
        }))
        .unwrap(),
    };
    let create_resp = HttpServer::handle_request_with_execution_context(
        &create_req,
        Some(&db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(create_resp.status, HttpStatus::Created);
    let created: crate::db::ScheduledTaskRecord =
        serde_json::from_slice(&create_resp.body).unwrap();
    assert_eq!(created.title, "Improve Unit Tests");
    assert_eq!(created.schedule.kind, "daily");
    assert_eq!(created.schedule.time_of_day, "09:30");

    let scheduled_json_path = active_dir.join("scheduled.json");
    assert!(scheduled_json_path.is_file(), "scheduled.json must exist");
    let parsed_json: crate::db::ScheduledJsonFile =
        serde_json::from_str(&std::fs::read_to_string(&scheduled_json_path).unwrap()).unwrap();
    assert_eq!(parsed_json.schedules.len(), 1);
    assert_eq!(parsed_json.schedules[0].id, created.id);

    let fresh_db = crate::db::SqliteStore::open(tmp.path().join("fresh.db")).unwrap();
    fresh_db
        .register_repository("SchedRepo", repo.to_str().unwrap(), true)
        .unwrap();
    let list_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/schedules".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let list_resp = HttpServer::handle_request_with_execution_context(
        &list_req,
        Some(&fresh_db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(list_resp.status, HttpStatus::Ok);
    let restored: Vec<crate::db::ScheduledTaskRecord> =
        serde_json::from_slice(&list_resp.body).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].id, created.id);
    assert_eq!(restored[0].title, "Improve Unit Tests");

    let run_req = HttpRequest {
        method: HttpMethod::Post,
        path: format!("/api/schedules/{}/run", created.id),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let run_resp = HttpServer::handle_request_with_execution_context(
        &run_req,
        Some(&fresh_db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(run_resp.status, HttpStatus::Created);
    let run_out: RunScheduleNowResponse = serde_json::from_slice(&run_resp.body).unwrap();
    assert!(run_out.minted);
    assert_eq!(run_out.task_code.as_deref(), Some("T1"));
    assert!(run_out.queued);
    assert_eq!(run_out.schedule.run_count, 1);
    assert_eq!(run_out.schedule.last_task_code.as_deref(), Some("T1"));
    assert!(active_dir
        .join("T1-improve-unit-tests/requirement-spec.md")
        .is_file());
    let tasks = crate::queue::TaskQueue::load_index(&active_dir.join("index.json")).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].code.as_str(), "T1");
    assert_eq!(fresh_db.queued_tasks().unwrap(), vec!["T1".to_string()]);

    let toggle_req = HttpRequest {
        method: HttpMethod::Post,
        path: format!("/api/schedules/{}/toggle", created.id),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({ "enabled": false })).unwrap(),
    };
    let toggle_resp = HttpServer::handle_request_with_execution_context(
        &toggle_req,
        Some(&fresh_db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(toggle_resp.status, HttpStatus::Ok);
    let paused: crate::db::ScheduledTaskRecord = serde_json::from_slice(&toggle_resp.body).unwrap();
    assert!(!paused.enabled);
    let paused_json: crate::db::ScheduledJsonFile =
        serde_json::from_str(&std::fs::read_to_string(&scheduled_json_path).unwrap()).unwrap();
    assert!(!paused_json.schedules[0].enabled);

    let resume_req = HttpRequest {
        method: HttpMethod::Post,
        path: format!("/api/schedules/{}/toggle", created.id),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({ "enabled": true })).unwrap(),
    };
    let resume_resp = HttpServer::handle_request_with_execution_context(
        &resume_req,
        Some(&fresh_db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(resume_resp.status, HttpStatus::Ok);

    let skipped = HttpServer::mint_task_from_schedule(
        &fresh_db,
        &run_out.schedule,
        Some(&active_dir),
        Some(&repo),
        "2026-12-20T00:00:00Z",
        false,
        None,
    )
    .unwrap();
    assert!(!skipped.minted);
    let tasks_after_skip =
        crate::queue::TaskQueue::load_index(&active_dir.join("index.json")).unwrap();
    assert_eq!(tasks_after_skip.len(), 1);

    let del_req = HttpRequest {
        method: HttpMethod::Delete,
        path: format!("/api/schedules/{}", created.id),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let del_resp = HttpServer::handle_request_with_execution_context(
        &del_req,
        Some(&fresh_db),
        Some(&active_dir),
        Some(&repo),
    );
    assert_eq!(del_resp.status, HttpStatus::Ok);
    let after_del: crate::db::ScheduledJsonFile =
        serde_json::from_str(&std::fs::read_to_string(&scheduled_json_path).unwrap()).unwrap();
    assert!(after_del.schedules.is_empty());

    let html = render_agentic_dev_ui();
    assert!(html.contains(r#"id="tab-new-task-scheduled""#));
    assert!(html.contains(r#"id="schedule-config-group""#));
    assert!(html.contains(r#"min="15""#));
    assert!(html.contains(r#"id="schedules-btn""#));
    assert!(html.contains(r#"id="schedules-modal""#));
    assert!(html.contains("function switchNewTaskTab("));
    assert!(html.contains("function openSchedulesModal()"));
    assert!(html.contains("function runScheduleNow("));
    assert!(html.contains("function renderSchedulesList("));
    assert!(
        !html.contains("formatLocalDateTime"),
        "renderSchedulesList must use formatIsoTimestamp, not undefined formatLocalDateTime"
    );
    assert!(html.contains("formatIsoTimestamp(s.next_run_at)"));
}

#[test]
#[ignore = "requires Node.js to execute the shipped board schedules script"]
fn test_t359_schedules_list_renders_without_undefined_helpers() {
    let fixture = tempfile::tempdir().expect("create schedules list fixture");
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    std::fs::write(fixture.path().join("board.html"), response.body).unwrap();

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t359_schedules_list_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run schedules list fixture with Node.js");
    assert!(
        output.status.success(),
        "schedules list fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t319_unified_admission_policy_mixed_and_two_repo_isolation() {
    let _env_lock = crate::dusky_home::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _dusky_home =
        crate::dusky_home::EnvGuard::set(crate::dusky_home::DUSKY_HOME_ENV, tmp.path());
    let repo_a = tmp.path().join("repo-a");
    let repo_b = tmp.path().join("repo-b");
    let dir_a = crate::dusky_home::default_active_dir_for_repo(&repo_a);
    let dir_b = crate::dusky_home::default_active_dir_for_repo(&repo_b);
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 1;
    db.update_app_settings(&settings).unwrap();

    let rec_a = db
        .register_repository("RepoA", repo_a.to_str().unwrap(), true)
        .unwrap();
    let rec_b = db
        .register_repository("RepoB", repo_b.to_str().unwrap(), true)
        .unwrap();

    let make_task = |code: &str, status: &str, paused: bool| {
        serde_json::json!({
            "code": code,
            "slug": format!("task-{}", code.to_lowercase()),
            "title": format!("Task {code}"),
            "stage": status,
            "status": status,
            "priority": "HIGH",
            "created": "2026-12-20T00:00:00Z",
            "last_updated": "2026-12-20T00:00:00Z",
            "paused": paused
        })
    };

    std::fs::write(
        dir_a.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", "FAILED", false),
            make_task("T2", "PENDING", false),
            make_task("T3", "PENDING", false),
        ]))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir_b.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T10", "PENDING", false),
            make_task("T11", "PENDING", false),
        ]))
        .unwrap(),
    )
    .unwrap();

    db.enqueue_task_for_repo("T2", Some(&rec_a.id)).unwrap();
    db.enqueue_task_for_repo("T3", None).unwrap();
    let mut launched: Vec<(String, PathBuf)> = Vec::new();
    HttpServer::dispatch_queued_pairs_with_admit(
        &db,
        &dir_a,
        &repo_a,
        None,
        |entry, _, target_dir, _, _| {
            launched.push((entry.code.as_str().to_string(), target_dir.to_path_buf()));
            Ok(started_task_admission(entry.code.as_str(), 43001))
        },
    );
    assert!(
        launched.is_empty(),
        "both scoped and unscoped Repo A tasks must be deferred by Repo A blocker: {launched:?}"
    );

    db.enqueue_task_for_repo("T10", Some(&rec_b.id)).unwrap();
    db.enqueue_task_for_repo("T11", Some(&rec_b.id)).unwrap();
    HttpServer::dispatch_queued_pairs_with_admit(
        &db,
        &dir_a,
        &repo_a,
        None,
        |entry, _, target_dir, _, _| {
            launched.push((entry.code.as_str().to_string(), target_dir.to_path_buf()));
            Ok(started_task_admission(entry.code.as_str(), 43002))
        },
    );
    assert_eq!(launched.len(), 1);
    assert_eq!(launched[0].0, "T10");
    assert_eq!(
        std::fs::canonicalize(&launched[0].1).unwrap(),
        std::fs::canonicalize(&dir_b).unwrap()
    );
    launched.clear();

    std::fs::write(
        dir_a.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", "FAILED", true),
            make_task("T2", "PENDING", false),
            make_task("T3", "PENDING", false),
        ]))
        .unwrap(),
    )
    .unwrap();
    let slots_b = crate::slot::SlotManager::slots_dir(&dir_b);
    crate::slot::SlotManager::acquire_slot(&slots_b, 1, "T10", std::process::id(), None)
        .expect("acquire slot in repo B");
    HttpServer::dispatch_queued_pairs_with_admit(
        &db,
        &dir_a,
        &repo_a,
        None,
        |entry, _, target_dir, _, _| {
            launched.push((entry.code.as_str().to_string(), target_dir.to_path_buf()));
            Ok(started_task_admission(entry.code.as_str(), 43003))
        },
    );
    assert!(
        launched.is_empty(),
        "global slot cap must bind across repositories while Repo B holds slot 0: {launched:?}"
    );

    crate::slot::SlotManager::release_slot_for_task(&slots_b, "T10").unwrap();
    HttpServer::dispatch_queued_pairs_with_admit(
        &db,
        &dir_a,
        &repo_a,
        None,
        |entry, _, target_dir, _, _| {
            launched.push((entry.code.as_str().to_string(), target_dir.to_path_buf()));
            Ok(started_task_admission(entry.code.as_str(), 43004))
        },
    );
    assert_eq!(launched.len(), 1);
    assert_eq!(launched[0].0, "T2");
    assert_eq!(
        std::fs::canonicalize(&launched[0].1).unwrap(),
        std::fs::canonicalize(&dir_a).unwrap()
    );
}

#[test]
fn test_t322_dependency_ready_bypasses_blocked_head() {
    let (_tmp, repo, dir, db) = setup_single_repo_fixture();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 1;
    db.update_app_settings(&settings).unwrap();

    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            {
                "code": "T6",
                "slug": "prereq",
                "title": "Prereq",
                "status": "TASK_STARTED",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z",
                "blocked_by": []
            },
            {
                "code": "T7",
                "slug": "blocked-head",
                "title": "Blocked head",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z",
                "blocked_by": ["T6"]
            },
            {
                "code": "T8",
                "slug": "ready",
                "title": "Ready",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z",
                "blocked_by": []
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("T6-prereq")).unwrap();
    std::fs::create_dir_all(dir.join("T7-blocked-head")).unwrap();
    std::fs::create_dir_all(dir.join("T8-ready")).unwrap();
    db.enqueue_task("T7").unwrap();
    db.enqueue_task("T8").unwrap();

    let mut launched = Vec::new();
    HttpServer::dispatch_queued_pairs_with_admit(
        &db,
        &dir,
        &repo,
        None,
        |entry, tasks, target_dir, _, _| {
            if let Err(reason) = HttpServer::is_task_eligible_with_provider(
                entry.code.as_str(),
                target_dir,
                Some(&db),
                tasks,
                crate::provider::is_provider_accessible,
            ) {
                return Err(HttpResponse::error(HttpStatus::BadRequest, reason));
            }
            launched.push(entry.code.as_str().to_string());
            Ok(started_task_admission(entry.code.as_str(), 44_001))
        },
    );
    assert_eq!(
        launched,
        vec!["T8".to_string()],
        "ready T8 must bypass blocked head T7 with unresolved T6 dependency"
    );
    let remaining = db.queued_tasks().unwrap();
    assert!(
        remaining.iter().any(|c| c == "T7"),
        "blocked head T7 must remain queued: {remaining:?}"
    );
}

#[test]
fn test_t322_parallelism_two_global_cap_binds_third_launch() {
    let (_tmp, repo, dir, db) = setup_single_repo_fixture();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 2;
    db.update_app_settings(&settings).unwrap();

    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            {
                "code": "T1",
                "slug": "one",
                "title": "One",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z"
            },
            {
                "code": "T2",
                "slug": "two",
                "title": "Two",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z"
            },
            {
                "code": "T3",
                "slug": "three",
                "title": "Three",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z"
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    for (code, slug) in [("T1", "one"), ("T2", "two"), ("T3", "three")] {
        std::fs::create_dir_all(dir.join(format!("{code}-{slug}"))).unwrap();
    }

    let slots = crate::slot::SlotManager::slots_dir(&dir);
    crate::slot::SlotManager::acquire_slot(&slots, 2, "HOLD0", std::process::id(), None).unwrap();
    crate::slot::SlotManager::acquire_slot(&slots, 2, "HOLD1", std::process::id(), None).unwrap();

    for code in ["T1", "T2", "T3"] {
        db.enqueue_task(code).unwrap();
    }

    let mut launched = Vec::new();
    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 44_002))
    });
    assert!(
            launched.is_empty(),
            "with two slots already occupied at parallelism=2, dispatch must not admit a third: {launched:?}"
        );
    crate::slot::SlotManager::release_slot_for_task(&slots, "HOLD0").unwrap();
    crate::slot::SlotManager::release_slot_for_task(&slots, "HOLD1").unwrap();
}

#[test]
fn test_t322_rapid_completion_requeue_without_double_admission() {
    let (_tmp, repo, dir, db) = setup_single_repo_fixture();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 1;
    db.update_app_settings(&settings).unwrap();

    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            {
                "code": "T1",
                "slug": "first",
                "title": "First",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z"
            },
            {
                "code": "T2",
                "slug": "second",
                "title": "Second",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-22T00:00:00Z",
                "last_updated": "2026-12-22T00:00:00Z"
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("T1-first")).unwrap();
    std::fs::create_dir_all(dir.join("T2-second")).unwrap();
    db.enqueue_task("T1").unwrap();
    db.enqueue_task("T2").unwrap();

    let slots = crate::slot::SlotManager::slots_dir(&dir);
    let mut launched = Vec::new();
    let mut max_in_flight = 0usize;

    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        crate::slot::SlotManager::acquire_slot(
            &slots,
            1,
            entry.code.as_str(),
            std::process::id(),
            None,
        )
        .unwrap();
        max_in_flight =
            max_in_flight.max(crate::slot::SlotManager::inspect_slots(&slots).occupied_count);
        Ok(started_task_admission(entry.code.as_str(), 44_003))
    });
    assert_eq!(launched, vec!["T1".to_string()]);
    crate::slot::SlotManager::release_slot_for_task(&slots, "T1").unwrap();
    let _ = db.dequeue_task("T1");
    launched.clear();

    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        crate::slot::SlotManager::acquire_slot(
            &slots,
            1,
            entry.code.as_str(),
            std::process::id(),
            None,
        )
        .unwrap();
        max_in_flight =
            max_in_flight.max(crate::slot::SlotManager::inspect_slots(&slots).occupied_count);
        Ok(started_task_admission(entry.code.as_str(), 44_004))
    });
    assert_eq!(launched, vec!["T2".to_string()]);
    assert!(
        max_in_flight <= 1,
        "parallelism=1 must never admit more than one in-flight slot (saw {max_in_flight})"
    );
}

#[test]
fn test_t322_partial_index_fails_closed_then_recovers() {
    let (_tmp, repo, dir, db) = setup_single_repo_fixture();

    let good = serde_json::to_string_pretty(&serde_json::json!([{
        "code": "T1",
        "slug": "recover",
        "title": "Recover",
        "status": "PENDING",
        "priority": "HIGH",
        "created": "2026-12-22T00:00:00Z",
        "last_updated": "2026-12-22T00:00:00Z"
    }]))
    .unwrap();
    std::fs::write(dir.join("index.json"), &good).unwrap();
    std::fs::create_dir_all(dir.join("T1-recover")).unwrap();
    db.enqueue_task("T1").unwrap();

    std::fs::write(dir.join("index.json"), b"[{\"code\": \"T1\"").unwrap();

    let mut launched = Vec::new();
    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 44_005))
    });
    assert!(launched.is_empty(), "corrupt index must not admit tasks");

    std::fs::write(dir.join("index.json"), good).unwrap();
    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(started_task_admission(entry.code.as_str(), 44_006))
    });
    assert_eq!(launched, vec!["T1".to_string()]);
}

#[test]
fn test_t326_parallel_distinct_worktrees_at_parallelism_two() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let dir = repo.join("agent-work/log");
    let wt_a = repo.join("wt-a");
    let wt_b = repo.join("wt-b");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&wt_a).unwrap();
    std::fs::create_dir_all(&wt_b).unwrap();
    let key_a = std::fs::canonicalize(&wt_a)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let key_b = std::fs::canonicalize(&wt_b)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 2;
    db.update_app_settings(&settings).unwrap();

    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            {
                "code": "T1",
                "slug": "a",
                "title": "A",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-23T00:00:00Z",
                "last_updated": "2026-12-23T00:00:00Z",
                "worktree_key": key_a,
            },
            {
                "code": "T2",
                "slug": "b",
                "title": "B",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-23T00:00:00Z",
                "last_updated": "2026-12-23T00:00:00Z",
                "worktree_key": key_b,
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    for (code, slug) in [("T1", "a"), ("T2", "b")] {
        std::fs::create_dir_all(dir.join(format!("{code}-{slug}"))).unwrap();
    }
    db.enqueue_task("T1").unwrap();
    db.enqueue_task("T2").unwrap();

    let mut launched = Vec::new();
    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(TaskAdmission::Started(StartTaskResponse {
            status: "running".into(),
            task_code: entry.code.as_str().to_string(),
            pid: Some(45_001),
            slot_index: Some(0),
            message: "started".into(),
            run_id: None,
            ..Default::default()
        }))
    });
    assert_eq!(
        launched.len(),
        2,
        "distinct worktree keys must run in parallel at parallelism=2: {launched:?}"
    );
}

#[test]
fn test_t326_same_worktree_key_serializes_at_parallelism_two() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let dir = repo.join("agent-work/log");
    let wt = repo.join("shared-wt");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    let shared_key = std::fs::canonicalize(&wt)
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 2;
    db.update_app_settings(&settings).unwrap();

    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            {
                "code": "T1",
                "slug": "hold",
                "title": "Hold",
                "status": "TASK_STARTED",
                "priority": "HIGH",
                "created": "2026-12-23T00:00:00Z",
                "last_updated": "2026-12-23T00:00:00Z",
                "worktree_key": shared_key,
            },
            {
                "code": "T2",
                "slug": "wait-a",
                "title": "Wait A",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-23T00:00:00Z",
                "last_updated": "2026-12-23T00:00:00Z",
                "worktree_key": shared_key,
            },
            {
                "code": "T3",
                "slug": "wait-b",
                "title": "Wait B",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-12-23T00:00:00Z",
                "last_updated": "2026-12-23T00:00:00Z",
                "worktree_key": shared_key,
            }
        ]))
        .unwrap(),
    )
    .unwrap();

    let slots = crate::slot::SlotManager::slots_dir(&dir);
    crate::slot::SlotManager::acquire_slot(
        &slots,
        2,
        "T1",
        std::process::id(),
        Some(shared_key.as_str()),
    )
    .unwrap();

    for code in ["T2", "T3"] {
        db.enqueue_task(code).unwrap();
    }

    let mut launched = Vec::new();
    HttpServer::dispatch_queued_pairs_with_admit(&db, &dir, &repo, None, |entry, _, _, _, _| {
        launched.push(entry.code.as_str().to_string());
        Ok(TaskAdmission::Started(StartTaskResponse {
            status: "running".into(),
            task_code: entry.code.as_str().to_string(),
            pid: Some(45_002),
            slot_index: Some(1),
            message: "started".into(),
            run_id: None,
            ..Default::default()
        }))
    });
    assert!(
        launched.is_empty(),
        "second task on occupied worktree_key must stay queued at parallelism=2: {launched:?}"
    );
}

#[test]
fn test_t326_worker_command_uses_worktree_checkout_paths() {
    let repo = tempfile::tempdir().unwrap();
    let repo_root = repo.path().join("service");
    std::fs::create_dir_all(&repo_root).unwrap();
    let wt_path = repo_root.join(".worktrees").join("feature");
    std::fs::create_dir_all(&wt_path).unwrap();
    let entry = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T9").unwrap(),
        slug: "feature".into(),
        title: "Feature".into(),
        status: crate::model::TaskStatus::Pending,
        priority: "HIGH".into(),
        created: "2026-12-23T00:00:00Z".into(),
        last_updated: "2026-12-23T00:00:00Z".into(),
        description: None,
        commit: None,
        user_input: None,
        paused: false,
        pid: None,
        blocked_by: vec![],
        mode: None,
        cli_override: None,
        archived: false,
        started_at: None,
        archived_at: None,
        deleted_at: None,
        target_repos: vec![repo_root.to_string_lossy().into_owned()],
        worktree_name: Some("feature".into()),
        worktree_path: Some(wt_path.to_string_lossy().into_owned()),
        worktree_key: Some(wt_path.to_string_lossy().into_owned()),
        branch: None,
        rebase_on_complete: None,
        merge_on_complete: None,
        merged_at: None,
    };
    let log_dir = repo.path().join("queue");
    let (worker_root, worker_dir) = resolve_worker_execution_paths(&entry, &repo_root, &log_dir);
    let expected_dir = crate::dusky_home::log_dir_for_named_worktree(&repo_root, "feature");
    assert_eq!(worker_root, wt_path);
    assert_eq!(worker_dir, expected_dir);

    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("/bin/true"),
        repo_root: &worker_root,
        active_dir: &worker_dir,
        code: "T9",
        provider: "gemini",
        db_path: None,
        run_id: None,
        settings_path: None,
        provider_args: None,
        session_mode: None,
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    assert_eq!(cmd.get_current_dir(), Some(worker_root.as_path()));
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[1], wt_path.to_string_lossy());
    assert_eq!(args[3], expected_dir.to_string_lossy());
}

#[test]
fn test_execution_inspector_surfaces_agent_history_across_sqlite_and_status_log() {
    let html = render_agentic_dev_ui();
    assert!(html.contains("id=\"inspector-agents-pill\""));
    assert!(html.contains("id=\"inspector-agent-history-panel\""));
    assert!(html.contains("Agent Execution History"));
    assert!(html.contains("<th>Agent</th>"));

    let tmp = tempfile::tempdir().unwrap();
    let active_dir = tmp.path().join("log");
    let task_dir = active_dir.join("T10-agent-history");
    std::fs::create_dir_all(&task_dir).unwrap();

    let mut status_log = crate::status_log::StatusLog::default();
    status_log.set_stage_status(crate::model::StageKind::Task, "complete", None, None, None);
    status_log.append_historical_agent("requirement:cursor@claude-3.7-sonnet");
    status_log.set_stage_status(
        crate::model::StageKind::Review,
        "complete",
        Some("pass"),
        None,
        Some("2026-12-30T03:00:00Z"),
    );
    status_log.set_stage_agent(
        crate::model::StageKind::Review,
        Some("gemini"),
        Some("gemini-2.5-pro"),
    );
    status_log
        .save_to_file(&task_dir.join("status.log"))
        .unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-1",
        task_code: "T10",
        slug: "agent-history",
        provider: "claude",
        model: Some("claude-sonnet-4"),
        started_at: "2026-12-30T01:00:00Z",
    })
    .unwrap();
    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-1",
        task_code: "T10",
        phase: "design",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("design transcript"),
        started_at: "2026-12-30T01:00:00Z",
        completed_at: Some("2026-12-30T01:02:00Z"),
        duration_ms: Some(120000),
    })
    .unwrap();
    db.record_phase_log_with_agent_and_usage(
        crate::db::NewPhaseLogParams {
            run_id: "run-1",
            task_code: "T10",
            phase: "implement",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("fallback transcript"),
            started_at: "2026-12-30T01:02:00Z",
            completed_at: Some("2026-12-30T01:06:00Z"),
            duration_ms: Some(240000),
        },
        Some("openai"),
        Some("gpt-5"),
        None,
    )
    .unwrap();
    db.record_run_complete("run-1", "completed", "2026-12-30T01:06:00Z", 360000)
        .unwrap();

    let analytics_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T10/analytics".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let analytics_resp =
        HttpServer::handle_request_with_context(&analytics_req, Some(&db), Some(&active_dir));
    assert_eq!(analytics_resp.status, HttpStatus::Ok);
    let analytics: crate::db::TaskExecutionAnalytics =
        serde_json::from_slice(&analytics_resp.body).unwrap();
    assert_eq!(
        analytics.agents,
        vec![
            "cursor (claude-3.7-sonnet)".to_string(),
            "claude (claude-sonnet-4)".to_string(),
            "openai (gpt-5)".to_string(),
            "gemini (gemini-2.5-pro)".to_string(),
        ]
    );
    assert_eq!(analytics.agent_history.len(), 4);
    assert!(analytics
        .phase_timings
        .iter()
        .any(|pt| pt.phase == "implement" && pt.provider.as_deref() == Some("openai")));
    assert!(analytics
        .phase_timings
        .iter()
        .any(|pt| pt.phase == "review" && pt.provider.as_deref() == Some("gemini")));

    let logs_req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T10/logs".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let logs_resp =
        HttpServer::handle_request_with_context(&logs_req, Some(&db), Some(&active_dir));
    assert_eq!(logs_resp.status, HttpStatus::Ok);
    let logs: Vec<crate::db::PhaseLogRecord> = serde_json::from_slice(&logs_resp.body).unwrap();
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0].provider.as_deref(), Some("claude"));
    assert_eq!(logs[1].provider.as_deref(), Some("openai"));
    assert_eq!(logs[1].model.as_deref(), Some("gpt-5"));
}

#[test]
fn test_t17_no_direct_task_queue_calls_in_server_production_code() {
    let server_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server");
    let mut violations = Vec::new();
    for entry in std::fs::read_dir(&server_dir).unwrap().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let prod_slice = match source.find("#[cfg(test)]") {
            Some(idx) => &source[..idx],
            None => source.as_str(),
        };
        for (line_idx, line) in prod_slice.lines().enumerate() {
            if line.contains("TaskQueue::") {
                violations.push(format!(
                    "{}:{}: {}",
                    path.file_name().unwrap().to_string_lossy(),
                    line_idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "production server/*.rs must route backlog I/O through TaskControlPlane/ExecutionOrchestrator, found direct TaskQueue:: calls:\n{}",
        violations.join("\n")
    );
}

#[test]
fn test_t18_no_direct_enqueue_task_for_repo_in_server_production_code() {
    let server_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server");
    let mut violations = Vec::new();
    for entry in std::fs::read_dir(&server_dir).unwrap().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let prod_slice = match source.find("#[cfg(test)]") {
            Some(idx) => &source[..idx],
            None => source.as_str(),
        };
        for (line_idx, line) in prod_slice.lines().enumerate() {
            if line.contains("enqueue_task_for_repo") {
                violations.push(format!(
                    "{}:{}: {}",
                    path.file_name().unwrap().to_string_lossy(),
                    line_idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "production server/*.rs must route execution queue enqueues through TaskControlPlane, found direct enqueue_task_for_repo calls:\n{}",
        violations.join("\n")
    );
}

#[test]
fn test_t18_http_start_invokes_injected_control_plane_start_task_and_enqueue() {
    use crate::control_plane::{
        AddCommentary, ClarificationAnswer, CommandEnvelope, CommitReceipt, ControlPlaneResult,
        EnqueueTask, GateOverride, LocalControlPlane, PromoteWwsd, RegisterProject, RerunOutcome,
        RerunStage, StageDecision, StartOutcome, StartTask, SubmitTask, TaskControlPlane,
        TaskDetail, TaskFilter, TaskIndexMutation,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SpyControlPlane {
        inner: LocalControlPlane,
        start_calls: Arc<AtomicUsize>,
        enqueue_calls: Arc<AtomicUsize>,
    }

    impl TaskControlPlane for SpyControlPlane {
        fn submit_task(
            &self,
            cmd: CommandEnvelope<SubmitTask>,
        ) -> ControlPlaneResult<crate::model::TaskEntry> {
            self.inner.submit_task(cmd)
        }
        fn list_tasks(
            &self,
            filter: &TaskFilter,
        ) -> ControlPlaneResult<Vec<crate::model::TaskEntry>> {
            self.inner.list_tasks(filter)
        }
        fn list_pending_flow_codes(&self) -> ControlPlaneResult<Vec<crate::model::TaskCode>> {
            self.inner.list_pending_flow_codes()
        }
        fn get_task_detail(&self, code: &crate::model::TaskCode) -> ControlPlaneResult<TaskDetail> {
            self.inner.get_task_detail(code)
        }
        fn identify_next_stage(
            &self,
            code: &crate::model::TaskCode,
        ) -> ControlPlaneResult<StageDecision> {
            self.inner.identify_next_stage(code)
        }
        fn next_task_code(&self) -> ControlPlaneResult<crate::model::TaskCode> {
            self.inner.next_task_code()
        }
        fn delete_task(
            &self,
            cmd: CommandEnvelope<crate::model::TaskCode>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.delete_task(cmd)
        }
        fn restore_task(
            &self,
            cmd: CommandEnvelope<crate::model::TaskCode>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.restore_task(cmd)
        }
        fn start_task(&self, cmd: CommandEnvelope<StartTask>) -> ControlPlaneResult<StartOutcome> {
            self.start_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.start_task(cmd)
        }
        fn rerun_stage(
            &self,
            cmd: CommandEnvelope<RerunStage>,
        ) -> ControlPlaneResult<RerunOutcome> {
            self.inner.rerun_stage(cmd)
        }
        fn pause_task(
            &self,
            cmd: CommandEnvelope<crate::model::TaskCode>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.pause_task(cmd)
        }
        fn resume_task(
            &self,
            cmd: CommandEnvelope<crate::model::TaskCode>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.resume_task(cmd)
        }
        fn add_commentary(
            &self,
            cmd: CommandEnvelope<AddCommentary>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.add_commentary(cmd)
        }
        fn override_gate(
            &self,
            cmd: CommandEnvelope<GateOverride>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.override_gate(cmd)
        }
        fn answer_clarification(
            &self,
            cmd: CommandEnvelope<ClarificationAnswer>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.answer_clarification(cmd)
        }
        fn list_projects(&self) -> ControlPlaneResult<Vec<crate::db::RepositoryRecord>> {
            self.inner.list_projects()
        }
        fn register_project(
            &self,
            cmd: CommandEnvelope<RegisterProject>,
        ) -> ControlPlaneResult<crate::db::RepositoryRecord> {
            self.inner.register_project(cmd)
        }
        fn get_settings(&self) -> ControlPlaneResult<crate::db::AppSettings> {
            self.inner.get_settings()
        }
        fn update_settings(
            &self,
            cmd: CommandEnvelope<crate::db::AppSettings>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.update_settings(cmd)
        }
        fn promote_wwsd(
            &self,
            cmd: CommandEnvelope<PromoteWwsd>,
        ) -> ControlPlaneResult<crate::wwsd::WwsdPromoteOutcome> {
            self.inner.promote_wwsd(cmd)
        }
        fn get_phase_logs(
            &self,
            code: &crate::model::TaskCode,
            run_id: &str,
        ) -> ControlPlaneResult<Vec<crate::db::PhaseLogRecord>> {
            self.inner.get_phase_logs(code, run_id)
        }
        fn get_finops_overview(&self) -> ControlPlaneResult<crate::db::FinOpsOverview> {
            self.inner.get_finops_overview()
        }
        fn list_existing_index_tasks(&self) -> ControlPlaneResult<Vec<crate::model::TaskEntry>> {
            self.inner.list_existing_index_tasks()
        }
        fn unresolved_dependencies(
            &self,
            entry: &crate::model::TaskEntry,
            all_tasks: &[crate::model::TaskEntry],
        ) -> Vec<String> {
            self.inner.unresolved_dependencies(entry, all_tasks)
        }
        fn is_dependency_satisfied(
            &self,
            dep_code: &str,
            all_tasks: &[crate::model::TaskEntry],
        ) -> bool {
            self.inner.is_dependency_satisfied(dep_code, all_tasks)
        }
        fn is_entry_prerequisite_satisfied(&self, entry: &crate::model::TaskEntry) -> bool {
            self.inner.is_entry_prerequisite_satisfied(entry)
        }
        fn enqueue_execution_queue(
            &self,
            cmd: CommandEnvelope<EnqueueTask>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.enqueue_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.enqueue_execution_queue(cmd)
        }
        fn list_pending_execution_candidates(
            &self,
        ) -> ControlPlaneResult<Vec<(String, Option<String>)>> {
            self.inner.list_pending_execution_candidates()
        }
        fn mutate_task_index(
            &self,
            cmd: CommandEnvelope<TaskIndexMutation>,
        ) -> ControlPlaneResult<CommitReceipt> {
            self.inner.mutate_task_index(cmd)
        }
        fn reconcile_board_index(
            &self,
            input: &crate::control_plane::BoardReconcileInput,
        ) -> ControlPlaneResult<crate::control_plane::BoardReconcileOutput> {
            self.inner.reconcile_board_index(input)
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("log");
    std::fs::create_dir_all(&dir).unwrap();
    let store = crate::db::SqliteStore::open(dir.join("dusky.db")).unwrap();
    let inner = LocalControlPlane::with_store(
        tmp.path().to_path_buf(),
        dir.clone(),
        Some(store.clone()),
        None,
    );
    let created = inner
        .submit_task(CommandEnvelope::local(SubmitTask {
            slug: "http-start-bridge".to_string(),
            title: Some("HTTP Start Bridge".to_string()),
            ..Default::default()
        }))
        .unwrap();

    let start_calls = Arc::new(AtomicUsize::new(0));
    let enqueue_calls = Arc::new(AtomicUsize::new(0));
    let spy: Arc<dyn TaskControlPlane> = Arc::new(SpyControlPlane {
        inner,
        start_calls: Arc::clone(&start_calls),
        enqueue_calls: Arc::clone(&enqueue_calls),
    });

    let req = HttpRequest {
        method: HttpMethod::Post,
        path: format!("/api/tasks/{}/start", created.code.as_str()),
        query: None,
        headers: browser_headers(),
        body: br#"{"queue_only": true}"#.to_vec(),
    };
    let resp = HttpServer::handle_external_request_with_wake(
        &req,
        Some(&store),
        Some(&dir),
        Some(tmp.path()),
        None,
        &MutationPolicy::for_default_listener(),
        None,
        loopback_provenance_peer(ServerConfig::default().port),
        None,
        Some(&spy),
    );
    assert_eq!(resp.status, HttpStatus::Ok);
    assert_eq!(
        start_calls.load(Ordering::SeqCst),
        1,
        "HTTP POST /api/tasks/{{code}}/start must invoke injected control_plane.start_task"
    );
    assert_eq!(
        enqueue_calls.load(Ordering::SeqCst),
        1,
        "HTTP POST /api/tasks/{{code}}/start queue_only must invoke injected control_plane.enqueue_execution_queue"
    );
    assert_eq!(store.queued_tasks().unwrap(), vec![created.code.as_str()]);
}

#[test]
fn test_t19_no_direct_record_task_started_at_in_server_production_code() {
    let server_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server");
    let mut violations = Vec::new();
    for entry in std::fs::read_dir(&server_dir).unwrap().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let prod_slice = match source.find("#[cfg(test)]") {
            Some(idx) => &source[..idx],
            None => source.as_str(),
        };
        for (line_idx, line) in prod_slice.lines().enumerate() {
            if line.contains("record_task_started_at") {
                violations.push(format!(
                    "{}:{}: {}",
                    path.file_name().unwrap().to_string_lossy(),
                    line_idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "production server/*.rs must route started_at telemetry through TaskControlPlane/ExecutionOrchestrator, found direct record_task_started_at calls:\n{}",
        violations.join("\n")
    );
}

#[test]
fn test_t19_resolve_scoped_uses_injected_only_when_dirs_match() {
    use crate::control_plane::{LocalControlPlane, TaskControlPlane};
    use crate::server::orchestrator::ExecutionOrchestrator;

    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("primary");
    let secondary = tmp.path().join("secondary");
    std::fs::create_dir_all(&primary).unwrap();
    std::fs::create_dir_all(&secondary).unwrap();

    let cp: Arc<dyn TaskControlPlane> = Arc::new(LocalControlPlane::new(
        tmp.path().to_path_buf(),
        primary.clone(),
        None,
    ));

    let matched = ExecutionOrchestrator::resolve_scoped(Some(&cp), Some(&primary), &primary, None);
    assert!(
        Arc::ptr_eq(matched.control_plane(), &cp),
        "matching canonical serve_active_dir and target_dir must reuse injected Arc"
    );

    let mismatched =
        ExecutionOrchestrator::resolve_scoped(Some(&cp), Some(&primary), &secondary, None);
    assert!(
        !Arc::ptr_eq(mismatched.control_plane(), &cp),
        "secondary target_dir must never reuse primary injected Arc"
    );

    let unscoped = ExecutionOrchestrator::resolve_scoped(Some(&cp), None, &primary, None);
    assert!(
        !Arc::ptr_eq(unscoped.control_plane(), &cp),
        "missing serve_active_dir must fall back to for_dir"
    );
}

#[cfg(test)]
struct T19DispatchSpyControlPlane {
    inner: crate::control_plane::LocalControlPlane,
    list_existing_calls: Arc<std::sync::atomic::AtomicUsize>,
    unresolved_dep_calls: Arc<std::sync::atomic::AtomicUsize>,
    mutate_calls: Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(test)]
impl crate::control_plane::TaskControlPlane for T19DispatchSpyControlPlane {
    fn submit_task(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::SubmitTask>,
    ) -> crate::control_plane::ControlPlaneResult<crate::model::TaskEntry> {
        self.inner.submit_task(cmd)
    }
    fn list_tasks(
        &self,
        filter: &crate::control_plane::TaskFilter,
    ) -> crate::control_plane::ControlPlaneResult<Vec<crate::model::TaskEntry>> {
        self.inner.list_tasks(filter)
    }
    fn list_pending_flow_codes(
        &self,
    ) -> crate::control_plane::ControlPlaneResult<Vec<crate::model::TaskCode>> {
        self.inner.list_pending_flow_codes()
    }
    fn get_task_detail(
        &self,
        code: &crate::model::TaskCode,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::TaskDetail> {
        self.inner.get_task_detail(code)
    }
    fn identify_next_stage(
        &self,
        code: &crate::model::TaskCode,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::StageDecision> {
        self.inner.identify_next_stage(code)
    }
    fn next_task_code(&self) -> crate::control_plane::ControlPlaneResult<crate::model::TaskCode> {
        self.inner.next_task_code()
    }
    fn delete_task(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::model::TaskCode>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.delete_task(cmd)
    }
    fn restore_task(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::model::TaskCode>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.restore_task(cmd)
    }
    fn start_task(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::StartTask>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::StartOutcome> {
        self.inner.start_task(cmd)
    }
    fn rerun_stage(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::RerunStage>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::RerunOutcome> {
        self.inner.rerun_stage(cmd)
    }
    fn pause_task(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::model::TaskCode>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.pause_task(cmd)
    }
    fn resume_task(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::model::TaskCode>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.resume_task(cmd)
    }
    fn add_commentary(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::AddCommentary>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.add_commentary(cmd)
    }
    fn override_gate(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::GateOverride>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.override_gate(cmd)
    }
    fn answer_clarification(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::ClarificationAnswer>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.answer_clarification(cmd)
    }
    fn list_projects(
        &self,
    ) -> crate::control_plane::ControlPlaneResult<Vec<crate::db::RepositoryRecord>> {
        self.inner.list_projects()
    }
    fn register_project(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::RegisterProject>,
    ) -> crate::control_plane::ControlPlaneResult<crate::db::RepositoryRecord> {
        self.inner.register_project(cmd)
    }
    fn get_settings(&self) -> crate::control_plane::ControlPlaneResult<crate::db::AppSettings> {
        self.inner.get_settings()
    }
    fn update_settings(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::db::AppSettings>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.update_settings(cmd)
    }
    fn promote_wwsd(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::PromoteWwsd>,
    ) -> crate::control_plane::ControlPlaneResult<crate::wwsd::WwsdPromoteOutcome> {
        self.inner.promote_wwsd(cmd)
    }
    fn get_phase_logs(
        &self,
        code: &crate::model::TaskCode,
        run_id: &str,
    ) -> crate::control_plane::ControlPlaneResult<Vec<crate::db::PhaseLogRecord>> {
        self.inner.get_phase_logs(code, run_id)
    }
    fn get_finops_overview(
        &self,
    ) -> crate::control_plane::ControlPlaneResult<crate::db::FinOpsOverview> {
        self.inner.get_finops_overview()
    }
    fn list_existing_index_tasks(
        &self,
    ) -> crate::control_plane::ControlPlaneResult<Vec<crate::model::TaskEntry>> {
        self.list_existing_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.list_existing_index_tasks()
    }
    fn unresolved_dependencies(
        &self,
        entry: &crate::model::TaskEntry,
        all_tasks: &[crate::model::TaskEntry],
    ) -> Vec<String> {
        self.unresolved_dep_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.unresolved_dependencies(entry, all_tasks)
    }
    fn is_dependency_satisfied(
        &self,
        dep_code: &str,
        all_tasks: &[crate::model::TaskEntry],
    ) -> bool {
        self.inner.is_dependency_satisfied(dep_code, all_tasks)
    }
    fn is_entry_prerequisite_satisfied(&self, entry: &crate::model::TaskEntry) -> bool {
        self.inner.is_entry_prerequisite_satisfied(entry)
    }
    fn enqueue_execution_queue(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::EnqueueTask>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.inner.enqueue_execution_queue(cmd)
    }
    fn list_pending_execution_candidates(
        &self,
    ) -> crate::control_plane::ControlPlaneResult<Vec<(String, Option<String>)>> {
        self.inner.list_pending_execution_candidates()
    }
    fn mutate_task_index(
        &self,
        cmd: crate::control_plane::CommandEnvelope<crate::control_plane::TaskIndexMutation>,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::CommitReceipt> {
        self.mutate_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.mutate_task_index(cmd)
    }
    fn reconcile_board_index(
        &self,
        input: &crate::control_plane::BoardReconcileInput,
    ) -> crate::control_plane::ControlPlaneResult<crate::control_plane::BoardReconcileOutput> {
        self.inner.reconcile_board_index(input)
    }
}

#[test]
fn test_t19_dispatch_queued_pairs_uses_injected_cp_on_primary_dir() {
    use crate::control_plane::{
        CommandEnvelope, EnqueueTask, LocalControlPlane, SubmitTask, TaskControlPlane,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let repo_a = tmp.path().join("repo-a");
    let dir_a = tmp.path().join("log-a");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(&dir_a).unwrap();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let inner =
        LocalControlPlane::with_store(repo_a.clone(), dir_a.clone(), Some(db.clone()), None);
    let created = inner
        .submit_task(CommandEnvelope::local(SubmitTask {
            slug: "primary-dispatch".to_string(),
            title: Some("Primary Dispatch".to_string()),
            ..Default::default()
        }))
        .unwrap();
    inner
        .enqueue_execution_queue(CommandEnvelope::local(EnqueueTask {
            task_code: created.code.clone(),
            repo_id: None,
        }))
        .unwrap();

    let list_existing_calls = Arc::new(AtomicUsize::new(0));
    let unresolved_dep_calls = Arc::new(AtomicUsize::new(0));
    let mutate_calls = Arc::new(AtomicUsize::new(0));
    let spy: Arc<dyn TaskControlPlane> = Arc::new(T19DispatchSpyControlPlane {
        inner,
        list_existing_calls: Arc::clone(&list_existing_calls),
        unresolved_dep_calls: Arc::clone(&unresolved_dep_calls),
        mutate_calls: Arc::clone(&mutate_calls),
    });

    let mut observed_same_arc = false;
    HttpServer::dispatch_queued_pairs_with_admit_and_cp(
        &db,
        &dir_a,
        &repo_a,
        None,
        Some(&dir_a),
        Some(&spy),
        |entry, _, _, _, _, scoped_cp| {
            observed_same_arc = scoped_cp.is_some_and(|cp| Arc::ptr_eq(cp, &spy));
            Ok(started_task_admission(entry.code.as_str(), 49001))
        },
    );

    assert!(
        observed_same_arc,
        "primary dir dispatch must pass the exact injected Arc into admit"
    );
    assert_eq!(list_existing_calls.load(Ordering::SeqCst), 1);
    assert_eq!(unresolved_dep_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn test_t19_dispatch_queued_pairs_skips_injected_cp_on_secondary_dir() {
    use crate::control_plane::{LocalControlPlane, TaskControlPlane};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let repo_a = tmp.path().join("repo-a");
    let repo_b = tmp.path().join("repo-b");
    let dir_a = crate::dusky_home::default_active_dir_for_repo(&repo_a);
    let dir_b = crate::dusky_home::default_active_dir_for_repo(&repo_b);
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let _rec_a = db
        .register_repository("RepoA", repo_a.to_str().unwrap(), true)
        .unwrap();
    let rec_b = db
        .register_repository("RepoB", repo_b.to_str().unwrap(), true)
        .unwrap();

    std::fs::write(dir_a.join("index.json"), "[]").unwrap();
    std::fs::write(
        dir_b.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([{
            "code": "T10",
            "slug": "secondary-task",
            "title": "Secondary Task",
            "stage": "PENDING",
            "status": "PENDING",
            "priority": "HIGH",
            "created": "2026-12-20T00:00:00Z",
            "last_updated": "2026-12-20T00:00:00Z",
            "paused": false
        }]))
        .unwrap(),
    )
    .unwrap();
    db.enqueue_task_for_repo("T10", Some(&rec_b.id)).unwrap();

    let list_existing_calls = Arc::new(AtomicUsize::new(0));
    let unresolved_dep_calls = Arc::new(AtomicUsize::new(0));
    let mutate_calls = Arc::new(AtomicUsize::new(0));
    let spy: Arc<dyn TaskControlPlane> = Arc::new(T19DispatchSpyControlPlane {
        inner: LocalControlPlane::with_store(repo_a.clone(), dir_a.clone(), Some(db.clone()), None),
        list_existing_calls: Arc::clone(&list_existing_calls),
        unresolved_dep_calls: Arc::clone(&unresolved_dep_calls),
        mutate_calls: Arc::clone(&mutate_calls),
    });

    let mut launched_codes = Vec::new();
    let mut saw_injected_cp = false;
    HttpServer::dispatch_queued_pairs_with_admit_and_cp(
        &db,
        &dir_a,
        &repo_a,
        None,
        Some(&dir_a),
        Some(&spy),
        |entry, _, _, _, _, scoped_cp| {
            launched_codes.push(entry.code.as_str().to_string());
            if scoped_cp.is_some() {
                saw_injected_cp = true;
            }
            Ok(started_task_admission(entry.code.as_str(), 49002))
        },
    );

    assert_eq!(launched_codes, vec!["T10"]);
    assert!(
        !saw_injected_cp,
        "secondary repo target_dir must receive None for scoped_cp"
    );
    assert_eq!(
        list_existing_calls.load(Ordering::SeqCst),
        0,
        "primary injected spy must not be called for secondary repo tasks"
    );
    assert_eq!(unresolved_dep_calls.load(Ordering::SeqCst), 0);
    assert_eq!(mutate_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn test_t19_dispatch_queued_task_with_wake_threads_control_plane() {
    use crate::control_plane::{
        CommandEnvelope, EnqueueTask, LocalControlPlane, SubmitTask, TaskControlPlane,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let repo_a = tmp.path().join("repo-a");
    let dir_a = tmp.path().join("log-a");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(&dir_a).unwrap();

    let db = crate::db::SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let inner =
        LocalControlPlane::with_store(repo_a.clone(), dir_a.clone(), Some(db.clone()), None);
    let created = inner
        .submit_task(CommandEnvelope::local(SubmitTask {
            slug: "wake-dispatch".to_string(),
            title: Some("Wake Dispatch".to_string()),
            blocked_by: Some(vec!["T99".to_string()]),
            ..Default::default()
        }))
        .unwrap();
    inner
        .enqueue_execution_queue(CommandEnvelope::local(EnqueueTask {
            task_code: created.code.clone(),
            repo_id: None,
        }))
        .unwrap();

    let list_existing_calls = Arc::new(AtomicUsize::new(0));
    let unresolved_dep_calls = Arc::new(AtomicUsize::new(0));
    let mutate_calls = Arc::new(AtomicUsize::new(0));
    let spy: Arc<dyn TaskControlPlane> = Arc::new(T19DispatchSpyControlPlane {
        inner,
        list_existing_calls: Arc::clone(&list_existing_calls),
        unresolved_dep_calls: Arc::clone(&unresolved_dep_calls),
        mutate_calls: Arc::clone(&mutate_calls),
    });

    HttpServer::dispatch_queued_task_with_wake(
        Some(&db),
        Some(&dir_a),
        Some(&repo_a),
        None,
        None,
        Some(&spy),
    );

    assert_eq!(
        list_existing_calls.load(Ordering::SeqCst),
        1,
        "dispatch_queued_task_with_wake must thread injected CP into index load"
    );
    assert_eq!(
        unresolved_dep_calls.load(Ordering::SeqCst),
        1,
        "dispatch_queued_task_with_wake must thread injected CP into dependency evaluation"
    );
}

#[test]
fn test_t20_server_uses_resolve_scoped_and_board_module_owns_collect() {
    let server_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server");
    let mut violations = Vec::new();
    for entry in std::fs::read_dir(&server_dir).unwrap().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let prod_slice = match source.find("#[cfg(test)]") {
            Some(idx) => &source[..idx],
            None => source.as_str(),
        };
        for (line_idx, line) in prod_slice.lines().enumerate() {
            if line.contains("ExecutionOrchestrator::resolve(") {
                violations.push(format!(
                    "{}:{}: {}",
                    path.file_name().unwrap().to_string_lossy(),
                    line_idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "production server/*.rs must use resolve_scoped or for_request_context, found ExecutionOrchestrator::resolve(:\n{}",
        violations.join("\n")
    );

    let routes_src = std::fs::read_to_string(server_dir.join("routes_tasks_core.rs")).unwrap();
    assert!(
        !routes_src.contains("fn collect_board_tasks_for_dir"),
        "collect_board_tasks_for_dir must live in server/board.rs, not routes_tasks_core.rs"
    );
    let board_src = std::fs::read_to_string(server_dir.join("board.rs")).unwrap();
    assert!(
        board_src.contains("fn collect_board_tasks_for_dir"),
        "server/board.rs must define collect_board_tasks_for_dir"
    );
}
