#[test]
fn test_worker_command_keeps_explicit_database_without_open_store() {
    let directory = tempfile::tempdir().unwrap();
    let repo = directory.path().join("repository");
    let queue = repo.join("queue");
    let selected = directory
        .path()
        .join("caller")
        .join("selected history.sqlite");
    let default = directory.path().join("dusky.db");
    let store = crate::db::SqliteStore::open(&default).unwrap();

    for (store, explicit, expected) in [
        (None, Some(selected.as_path()), selected.as_path()),
        (Some(&store), Some(selected.as_path()), selected.as_path()),
        (Some(&store), None, default.as_path()),
    ] {
        let command = HttpServer::build_worker_command(WorkerCommandParams {
            exe: Path::new("dusky"),
            repo_root: &repo,
            active_dir: &queue,
            code: "T1",
            provider: "local",
            db_path: HttpServer::worker_database_path(store, explicit),
            run_id: None,
            settings_path: None,
            provider_args: None,
            session_mode: None,
            mcp_all_phases: false,
            observation_mode: None,
            auto_decompose: true,
        });
        let args: Vec<_> = command.get_args().collect();
        let option = args.iter().position(|arg| *arg == "--db").unwrap();
        assert_eq!(args[option + 1], expected.as_os_str());
        assert_eq!(command.get_current_dir(), Some(repo.as_path()));
    }
    assert_eq!(HttpServer::worker_database_path(None, None), None);
}
use std::io::Cursor;
use std::net::TcpStream;

// Admission uses a process-wide counter shared by dispatcher tests.
static SSE_ADMISSION_TEST_LOCK: Mutex<()> = Mutex::new(());

fn browser_headers() -> Vec<(String, String)> {
    vec![
        ("Origin".into(), "http://localhost:9025".into()),
        ("Content-Type".into(), "application/json".into()),
    ]
}

#[test]
fn test_capacity_rejects_removing_occupied_slot_and_preserves_settings() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 4;
    db.update_app_settings(&settings).unwrap();
    let slots = crate::slot::SlotManager::slots_dir(dir.path());
    std::fs::create_dir(&slots).unwrap();
    let info = crate::slot::ExecutionSlotInfo {
        slot_index: 3,
        task_code: "T99".into(),
        pid: std::process::id(),
        acquired_at: "now".into(),
        token: None,
        worktree_key: None,
    };
    std::fs::write(
        slots.join("slot-3.lock"),
        serde_json::to_vec(&info).unwrap(),
    )
    .unwrap();
    let request = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".into(),
        query: None,
        headers: browser_headers(),
        body: br#"{"parallelism":2,"theme":"dark"}"#.to_vec(),
    };
    let response = HttpServer::handle_request_with_context(&request, Some(&db), Some(dir.path()));
    assert_eq!(response.status, HttpStatus::Conflict);
    assert_eq!(db.get_app_settings().unwrap(), settings);
    std::fs::remove_file(slots.join("slot-3.lock")).unwrap();
    let response = HttpServer::handle_request_with_context(&request, Some(&db), Some(dir.path()));
    assert_eq!(response.status, HttpStatus::Ok);
    assert_eq!(db.get_app_settings().unwrap().parallelism, 2);
}

#[test]
fn test_busy_starts_queue_fifo_cancel_and_dispatch_after_process_exit() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let Some(provider) = crate::provider::detect_accessible_providers()
        .into_iter()
        .find(|p| p.accessible)
    else {
        return;
    };
    let mut settings = db.get_app_settings().unwrap();
    settings.provider = provider.id;
    db.update_app_settings(&settings).unwrap();
    let request = |method, path: &str, body: Vec<u8>| HttpRequest {
        method,
        path: path.into(),
        query: None,
        headers: browser_headers(),
        body,
    };
    for slug in ["first", "second", "cancelled"] {
        let create = request(
            HttpMethod::Post,
            "/api/tasks",
            serde_json::to_vec(&serde_json::json!({"slug":slug})).unwrap(),
        );
        assert_eq!(
            HttpServer::handle_request_with_context(&create, Some(&db), Some(dir.path())).status,
            HttpStatus::Created
        );
    }
    let slots = crate::slot::SlotManager::slots_dir(dir.path());
    crate::slot::SlotManager::acquire_slot(&slots, 1, "T99", std::process::id(), None).unwrap();
    for code in ["T1", "T2", "T1", "T3"] {
        let start = request(
            HttpMethod::Post,
            &format!("/api/tasks/{code}/start"),
            vec![],
        );
        let response = HttpServer::handle_request_with_execution_context(
            &start,
            Some(&db),
            Some(dir.path()),
            Some(dir.path()),
        );
        assert_eq!(response.status, HttpStatus::Ok);
        let response: StartTaskResponse = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, "queued");
        assert_eq!(response.pid, None);
    }
    assert_eq!(db.queued_tasks().unwrap(), ["T1", "T2", "T3"]);
    assert!(db.query_task_runs("T1").unwrap().is_empty());
    let pause = request(HttpMethod::Post, "/api/tasks/T3/pause", vec![]);
    assert_eq!(
        HttpServer::handle_request_with_context(&pause, Some(&db), Some(dir.path())).status,
        HttpStatus::Ok
    );
    assert_eq!(db.queued_tasks().unwrap(), ["T1", "T2"]);
    let list = request(HttpMethod::Get, "/api/tasks", vec![]);
    let response = HttpServer::handle_request_with_context(&list, Some(&db), Some(dir.path()));
    let cards: Vec<serde_json::Value> = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(cards[0]["queue_position"], 1);
    assert_eq!(cards[1]["queue_position"], 2);
    crate::slot::SlotManager::release_slot_for_task(&slots, "T99");
    HttpServer::dispatch_queued_task(Some(&db), Some(dir.path()), Some(dir.path()));
    assert_eq!(db.queued_tasks().unwrap(), ["T2"]);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !crate::slot::SlotManager::list_active_slots(&slots).is_empty()
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(crate::slot::SlotManager::list_active_slots(&slots).is_empty());
    HttpServer::dispatch_queued_task(Some(&db), Some(dir.path()), Some(dir.path()));
    assert!(db.queued_tasks().unwrap().is_empty());
}

#[test]
fn test_artifacts_endpoint_backfills_and_serves_persisted_files() {
    let dir = tempfile::tempdir().unwrap();
    let task_dir = dir.path().join("T1-example");
    std::fs::create_dir(&task_dir).unwrap();
    std::fs::write(
        task_dir.join("verify-results.md"),
        "Verification failed: evidence",
    )
    .unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, Some(&db), Some(dir.path()));
    assert_eq!(response.status, HttpStatus::Ok);
    let files: Vec<crate::db::TaskArtifact> = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(files[0].path, "verify-results.md");
    assert_eq!(files[0].content, "Verification failed: evidence");
    std::fs::remove_dir_all(task_dir).unwrap();
    let response = HttpServer::handle_request_with_context(&request, Some(&db), Some(dir.path()));
    let persisted: Vec<crate::db::TaskArtifact> = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(files, persisted);
}

#[test]
fn test_parse_http_get_request() {
    let raw = b"GET /health HTTP/1.1\r\nHost: localhost:8080\r\nUser-Agent: test\r\n\r\n";
    let parsed = HttpRequest::parse(raw).expect("parse failed");
    assert!(parsed.is_some());
    let (req, len) = parsed.unwrap();
    assert_eq!(len, raw.len());
    assert_eq!(req.method, HttpMethod::Get);
    assert_eq!(req.path, "/health");
    assert_eq!(req.query, None);
    assert_eq!(req.headers.len(), 2);
    assert!(req.body.is_empty());
}

#[test]
fn test_parse_http_get_with_query() {
    let raw = b"GET /api/health?foo=bar&baz=1 HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let (req, _) = HttpRequest::parse(raw).unwrap().unwrap();
    assert_eq!(req.path, "/api/health");
    assert_eq!(req.query.as_deref(), Some("foo=bar&baz=1"));
}

#[test]
fn test_parse_http_post_with_body() {
    let body = b"{\"key\":\"value\"}";
    let raw = format!(
        "POST /api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        std::str::from_utf8(body).unwrap()
    );
    let (req, _) = HttpRequest::parse(raw.as_bytes()).unwrap().unwrap();
    assert_eq!(req.method, HttpMethod::Post);
    assert_eq!(req.path, "/api/tasks");
    assert_eq!(req.body, body);
}

#[test]
fn test_parse_rejects_conflicting_invalid_and_overflowing_content_lengths() {
    let body = b"{}";
    for (first, second) in [(2, 3), (3, 2)] {
        let raw = format!(
                "POST /api/tasks HTTP/1.1\r\nContent-Length: {first}\r\nContent-Length: {second}\r\n\r\n{{}}"
            );
        let error = HttpRequest::parse(raw.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("Conflicting Content-Length"));
    }

    for value in ["invalid", "+2", "184467440737095516160"] {
        let raw = format!(
            "POST /api/tasks HTTP/1.1\r\nContent-Length: {value}\r\n\r\n{}",
            std::str::from_utf8(body).unwrap()
        );
        let error = HttpRequest::parse(raw.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("Content-Length"));
    }

    let oversized = format!(
        "POST /api/tasks HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        HttpServer::MAX_HTTP_BODY_SIZE + 1
    );
    let error = HttpRequest::parse(oversized.as_bytes()).unwrap_err();
    assert!(error.to_string().contains("10 MiB"));
}

#[test]
fn test_parse_accepts_equivalent_content_lengths_and_zero_body() {
    let raw = b"POST /api/tasks HTTP/1.1\r\nContent-Length: 0\r\nContent-Length: 00\r\n\r\n";
    let (request, consumed) = HttpRequest::parse(raw).unwrap().unwrap();
    assert!(request.body.is_empty());
    assert_eq!(consumed, raw.len());

    let raw = b"POST /api/tasks HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 02\r\n\r\n{}";
    let (request, consumed) = HttpRequest::parse(raw).unwrap().unwrap();
    assert_eq!(request.body, b"{}");
    assert_eq!(consumed, raw.len());
}

#[test]
fn test_parse_rejects_transfer_encoding_values_and_content_length_combinations() {
    for headers in [
        "Transfer-Encoding: chunked",
        "tRaNsFeR-EnCoDiNg: gzip",
        "Transfer-Encoding chunked",
        "Transfer-Encoding chunked: malformed",
        "Transfer-Encoding:",
        "Transfer-Encoding: chunked, gzip",
        "Transfer-Encoding: chunked\r\nTransfer-Encoding: gzip",
        "Transfer-Encoding: chunked\r\nContent-Length: 0",
        "Transfer-Encoding: chunked\r\nContent-Length: invalid",
        "Transfer-Encoding: chunked\r\nContent-Length: 2\r\nContent-Length: 3",
    ] {
        let raw = format!("POST /api/tasks HTTP/1.1\r\n{headers}\r\n\r\n");
        let error = HttpRequest::parse(raw.as_bytes()).unwrap_err();
        assert!(
            error.to_string().contains("Transfer-Encoding"),
            "unexpected error for {headers:?}: {error}"
        );
    }
}

#[test]
fn test_t277_parse_rejects_whitespace_before_header_colon_and_malformed_names() {
    for malformed in [
        "Content-Length : 2",
        "Content-Length\t: 2",
        " Content-Length: 2",
        "\tContent-Length: 2",
        "Content Length: 2",
        "Content-Length: 2\r\nContent-Length : 2",
        "Content-Length: 2\r\nHost : localhost:9025",
        "Origin\t: http://localhost:9025",
        ": 2",
        "Malformed-Header-Without-Colon",
        "X-Smuggle: ok\nContent-Length: 2",
        "Transfer-Encoding : chunked",
    ] {
        let raw = format!("POST /api/tasks HTTP/1.1\r\n{malformed}\r\n\r\n{{}}");
        let error = HttpRequest::parse(raw.as_bytes()).unwrap_err();
        let msg = error.to_string();
        assert!(
            msg.contains("Invalid HTTP header") || msg.contains("Transfer-Encoding"),
            "unexpected error for {malformed:?}: {msg}"
        );
    }

    // Valid controls: case-insensitive field names, OWS around values, equivalent duplicates,
    // and RFC 9110 tchar punctuation with colons inside the value.
    for valid in [
        "Content-Length: 2",
        "cOnTeNt-LeNgTh:   2  ",
        "CONTENT-LENGTH:\t2\t",
        "Content-Length: 2\r\nContent-Length: 02",
        "X-Custom_Header.1: a:b:c\r\nContent-Length: 2",
    ] {
        let raw = format!("POST /api/tasks HTTP/1.1\r\n{valid}\r\n\r\n{{}}");
        let (req, consumed) = match HttpRequest::parse(raw.as_bytes()) {
            Ok(Some(parsed)) => parsed,
            other => panic!("valid header rejected for {valid:?}: {other:?}"),
        };
        assert_eq!(req.body, b"{}");
        assert_eq!(consumed, raw.len());
    }
}

#[test]
fn test_t276_parse_validates_request_line_grammar_and_http11_version() {
    for malformed_line in [
        "GET /health HTTP/1.0",
        "GET /health HTTP/2.0",
        "GET /health HTTP/9.9",
        "GET /health http/1.1",
        "GET /health nonsense",
        "GET /health HTTP/1.10",
        "GET /health HTTP/1.1 EXTRA",
        "GET /health HTTP/1.1 ",
        " GET /health HTTP/1.1",
        "GET  /health HTTP/1.1",
        "GET /health  HTTP/1.1",
        "GET\t/health HTTP/1.1",
        "GET /health\tHTTP/1.1",
        "GET /health",
        "GET",
        "",
        "G@T /health HTTP/1.1",
        "GET/1 /health HTTP/1.1",
        "GET: /health HTTP/1.1",
        "GET /health\x07 HTTP/1.1",
        "GET /bad\tpath HTTP/1.1",
        "GET /health HTTP/1.1\nX-Injected: 1",
    ] {
        let raw = format!("{malformed_line}\r\nHost: localhost\r\n\r\n");
        let error = HttpRequest::parse(raw.as_bytes()).unwrap_err();
        let msg = error.to_string();
        assert!(
            msg.contains("HTTP request")
                || msg.contains("HTTP method")
                || msg.contains("HTTP version"),
            "unexpected error for {malformed_line:?}: {msg}"
        );
    }

    // Valid HTTP/1.1 controls: query, body, and syntactically valid unknown method token.
    let get_raw = b"GET /api/tasks?status=pending&limit=5 HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let (get_req, consumed) = HttpRequest::parse(get_raw).unwrap().unwrap();
    assert_eq!(get_req.method, HttpMethod::Get);
    assert_eq!(get_req.path, "/api/tasks");
    assert_eq!(get_req.query.as_deref(), Some("status=pending&limit=5"));
    assert_eq!(consumed, get_raw.len());

    let post_raw = b"POST /api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}";
    let (post_req, consumed) = HttpRequest::parse(post_raw).unwrap().unwrap();
    assert_eq!(post_req.method, HttpMethod::Post);
    assert_eq!(post_req.body, b"{}");
    assert_eq!(consumed, post_raw.len());

    let patch_raw = b"PATCH /api/tasks HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let (patch_req, consumed) = HttpRequest::parse(patch_raw).unwrap().unwrap();
    assert_eq!(patch_req.method, HttpMethod::Other("PATCH".to_string()));
    assert_eq!(patch_req.path, "/api/tasks");
    assert_eq!(consumed, patch_raw.len());
}

#[test]
fn test_handle_health_endpoint() {
    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/health".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    };
    let resp = HttpServer::handle_request(&req);
    assert_eq!(resp.status, HttpStatus::Ok);

    let parsed: HealthResponse = serde_json::from_slice(&resp.body).expect("valid health json");
    assert_eq!(parsed.status, "ok");
    assert_eq!(parsed.service, "dusky");
    assert_eq!(parsed.version, env!("CARGO_PKG_VERSION"));
}

#[test]
fn test_handle_api_health_endpoint() {
    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/health".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    };
    let resp = HttpServer::handle_request(&req);
    assert_eq!(resp.status, HttpStatus::Ok);
}

#[test]
fn test_handle_ui_endpoint() {
    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/_/".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    };
    let resp = HttpServer::handle_request(&req);
    assert_eq!(resp.status, HttpStatus::Ok);
    let body_str = String::from_utf8(resp.body).unwrap();
    assert!(body_str.contains("dusky | Agentic Dev UI"));
    assert!(body_str.contains("Agentic Pipeline Board"));
    assert!(body_str.contains("new-task-modal"));
}

#[test]
fn test_handle_not_found() {
    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/random/nonexistent".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    };
    let resp = HttpServer::handle_request(&req);
    assert_eq!(resp.status, HttpStatus::NotFound);
    let body_str = String::from_utf8(resp.body).unwrap();
    assert!(body_str.contains("Not Found"));
}

#[test]
fn test_serve_stream_mock() {
    let request_bytes = b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let mut cursor = Cursor::new(request_bytes.to_vec());
    HttpServer::serve_stream(&mut cursor).expect("serve_stream succeeded");
    let output = cursor.into_inner();
    let output_str = String::from_utf8_lossy(&output);
    assert!(output_str.contains("HTTP/1.1 200 OK"));
    assert!(output_str.contains("\"service\":\"dusky\""));
}

#[test]
fn test_http_server_bind_and_oneshot() {
    // Ephemeral port on 127.0.0.1
    let config = ServerConfig::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 0);
    let server = HttpServer::bind(config).expect("bind succeeded");
    let local_addr = server.local_addr().expect("local addr");
    assert_ne!(local_addr.port(), 0);

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);

    let server_thread = std::thread::spawn(move || {
        server.serve_loop(stop_clone, true).expect("serve_loop");
    });

    // Send a GET /health request via TcpStream
    let mut client = TcpStream::connect(local_addr).expect("connect to server");
    client
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .expect("write request");
    let mut response_buf = Vec::new();
    client
        .read_to_end(&mut response_buf)
        .expect("read response");

    let response_str = String::from_utf8_lossy(&response_buf);
    assert!(response_str.contains("200 OK"));
    assert!(response_str.contains("\"status\":\"ok\""));

    server_thread.join().expect("join server thread");
}

#[test]
fn test_server_api_runs_and_phases_with_db() {
    let db = crate::db::SqliteStore::open_in_memory().expect("in memory db");
    let run_id = "run-api-test-01";
    db.record_run_start(crate::db::NewRunParams {
        run_id,
        task_code: "T70",
        slug: "test-slug",
        provider: "gemini",
        model: None,
        started_at: "2026-11-09T09:00:00Z",
    })
    .expect("record run start");

    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id,
        task_code: "T70",
        phase: "requirement",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("Requirements verified"),
        started_at: "2026-11-09T09:00:01Z",
        completed_at: Some("2026-11-09T09:00:05Z"),
        duration_ms: Some(4000),
    })
    .expect("record phase log");

    // 1. Query /api/runs?task=T70
    let req_runs = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/runs".to_string(),
        query: Some("task=T70".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_runs = HttpServer::handle_request_with_db(&req_runs, Some(&db));
    assert_eq!(resp_runs.status, HttpStatus::Ok);
    let runs: Vec<crate::db::TaskRunRecord> =
        serde_json::from_slice(&resp_runs.body).expect("parse runs json");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].task_code, "T70");

    // 2. Query /api/runs/run-api-test-01/phases
    let req_phases = HttpRequest {
        method: HttpMethod::Get,
        path: format!("/api/runs/{run_id}/phases"),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_phases = HttpServer::handle_request_with_db(&req_phases, Some(&db));
    assert_eq!(resp_phases.status, HttpStatus::Ok);
    let phases: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_phases.body).expect("parse phases json");
    assert_eq!(phases.len(), 1);
    assert_eq!(phases[0].phase, "requirement");
    assert_eq!(phases[0].verdict.as_deref(), Some("pass"));

    // 3. Query /api/tasks/T70/logs
    let req_logs = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T70/logs".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_logs = HttpServer::handle_request_with_db(&req_logs, Some(&db));
    assert_eq!(resp_logs.status, HttpStatus::Ok);

    // 4. Query /api/runs without db returns ServiceUnavailable
    let resp_no_db = HttpServer::handle_request_with_db(&req_runs, None);
    assert_eq!(resp_no_db.status, HttpStatus::ServiceUnavailable);
}

#[test]
fn test_server_api_tasks_and_create() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").expect("write empty index");

    // 1. GET /api/tasks
    let req_list = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_list = HttpServer::handle_request_with_context(&req_list, None, Some(active_dir));
    assert_eq!(resp_list.status, HttpStatus::Ok);
    let tasks: Vec<crate::model::TaskEntry> =
        serde_json::from_slice(&resp_list.body).expect("parse empty list");
    assert!(tasks.is_empty());

    // 2. POST /api/tasks (create task)
    let create_body = serde_json::to_vec(&CreateTaskRequest {
        slug: Some("test-new-feature".to_string()),
        title: Some("Test New Feature".to_string()),
        description: Some("Description here".to_string()),
        priority: Some("HIGH".to_string()),
        blocked_by: None,
        mode: None,
        scope: None,
        repo_id: None,
        repo_ids: None,
        ..Default::default()
    })
    .unwrap();

    let req_create = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: create_body,
    };
    let resp_create = HttpServer::handle_request_with_context(&req_create, None, Some(active_dir));
    assert_eq!(resp_create.status, HttpStatus::Created);
    let created_task: crate::model::TaskEntry =
        serde_json::from_slice(&resp_create.body).expect("parse created task");
    assert_eq!(created_task.code.as_str(), "T1");
    assert_eq!(created_task.slug, "test-new-feature");
    assert_eq!(created_task.status, crate::model::TaskStatus::TaskCreated);
    assert!(created_task.paused);

    // 3. POST /api/tasks/T1/start
    let req_start = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_start = HttpServer::handle_request_with_execution_context(
        &req_start,
        None,
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp_start.status, HttpStatus::Ok);
    let start_resp: StartTaskResponse =
        serde_json::from_slice(&resp_start.body).expect("parse start response");
    assert_eq!(start_resp.status, "running");
    assert_eq!(start_resp.task_code, "T1");

    let tasks_after_start = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert!(!tasks_after_start[0].paused);
}

#[test]
fn test_server_api_pause_resume_and_commentary() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            "[{\"code\":\"T1\",\"slug\":\"test-feature\",\"title\":\"Test Feature\",\"status\":\"TASK_STARTED\",\"stage\":\"TASK_STARTED\",\"priority\":\"MEDIUM\",\"created\":\"2026-11-20T00:00:00Z\",\"last_updated\":\"2026-11-20T00:00:00Z\",\"paused\":true,\"archived\":false}]",
        )
        .unwrap();

    // 1. POST /api/tasks/T1/pause (graceful default)
    let req_pause_graceful = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/pause".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_pause_graceful =
        HttpServer::handle_request_with_context(&req_pause_graceful, Some(&db), Some(active_dir));
    assert_eq!(resp_pause_graceful.status, HttpStatus::Ok);
    let pause_res: PauseTaskResponse =
        serde_json::from_slice(&resp_pause_graceful.body).expect("parse pause response");
    assert_eq!(pause_res.status, "pause_pending");
    assert_eq!(pause_res.mode, "graceful");
    assert_eq!(pause_res.task_code, "T1");

    // 2. POST /api/tasks/T1/pause (immediate)
    let req_pause_imm = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/pause".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&PauseTaskRequest {
            mode: Some("immediate".to_string()),
        })
        .unwrap(),
    };
    let resp_pause_imm =
        HttpServer::handle_request_with_context(&req_pause_imm, Some(&db), Some(active_dir));
    assert_eq!(resp_pause_imm.status, HttpStatus::Ok);
    let pause_res_imm: PauseTaskResponse =
        serde_json::from_slice(&resp_pause_imm.body).expect("parse pause immediate response");
    assert_eq!(pause_res_imm.status, "paused");
    assert_eq!(pause_res_imm.mode, "immediate");

    // 3. POST /api/tasks/T1/resume
    let req_resume = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/resume".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_resume = HttpServer::handle_request_with_execution_context(
        &req_resume,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp_resume.status, HttpStatus::Ok);
    let resume_res: ResumeTaskResponse =
        serde_json::from_slice(&resp_resume.body).expect("parse resume response");
    assert_eq!(resume_res.status, "running");
    assert_eq!(resume_res.task_code, "T1");

    // 4. POST /api/tasks/T1/commentary
    let comm_body = serde_json::to_vec(&CreateCommentaryRequest {
        target_phase: Some("implement".to_string()),
        commentary: "Refactor async loop to tokio select".to_string(),
        author: Some("architect".to_string()),
    })
    .unwrap();
    let req_comm = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/commentary".to_string(),
        query: None,
        headers: browser_headers(),
        body: comm_body,
    };
    let resp_comm = HttpServer::handle_request_with_context(&req_comm, Some(&db), Some(active_dir));
    assert_eq!(resp_comm.status, HttpStatus::Created);
    let comm_rec: crate::db::PhaseCommentaryRecord =
        serde_json::from_slice(&resp_comm.body).expect("parse commentary record");
    assert_eq!(comm_rec.task_code, "T1");
    assert_eq!(comm_rec.target_phase, "implement");
    assert_eq!(comm_rec.commentary, "Refactor async loop to tokio select");
    assert_eq!(comm_rec.author, "architect");

    // 5. GET /api/tasks/T1/commentary
    let req_get_comm = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/commentary".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_get_comm =
        HttpServer::handle_request_with_context(&req_get_comm, Some(&db), Some(active_dir));
    assert_eq!(resp_get_comm.status, HttpStatus::Ok);
    let comm_list: Vec<crate::db::PhaseCommentaryRecord> =
        serde_json::from_slice(&resp_get_comm.body).expect("parse commentary list");
    assert_eq!(comm_list.len(), 1);
    assert_eq!(comm_list[0].task_code, "T1");
    assert_eq!(
        comm_list[0].commentary,
        "Refactor async loop to tokio select"
    );

    // 6. Validation: Empty commentary returns BadRequest
    let empty_comm_body = serde_json::to_vec(&CreateCommentaryRequest {
        target_phase: None,
        commentary: "   ".to_string(),
        author: None,
    })
    .unwrap();
    let req_empty_comm = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/commentary".to_string(),
        query: None,
        headers: browser_headers(),
        body: empty_comm_body,
    };
    let resp_empty_comm =
        HttpServer::handle_request_with_context(&req_empty_comm, Some(&db), Some(active_dir));
    assert_eq!(resp_empty_comm.status, HttpStatus::BadRequest);

    // 7. GET /api/tasks/T1/analytics
    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-T1-test-01",
        task_code: "T1",
        slug: "test-feature",
        provider: "flow",
        model: None,
        started_at: "2026-11-20T10:00:00Z",
    })
    .unwrap();

    let req_analytics = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/analytics".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_analytics =
        HttpServer::handle_request_with_context(&req_analytics, Some(&db), Some(active_dir));
    assert_eq!(resp_analytics.status, HttpStatus::Ok);
    let analytics: crate::db::TaskExecutionAnalytics =
        serde_json::from_slice(&resp_analytics.body).expect("parse task analytics");
    assert_eq!(analytics.task_code, "T1");
    assert_eq!(analytics.total_runs, 1);

    // 8. GET /api/tasks/T1/logs with run_id query param
    let req_logs_run = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=run-T1-test-01".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_logs_run =
        HttpServer::handle_request_with_context(&req_logs_run, Some(&db), Some(active_dir));
    assert_eq!(resp_logs_run.status, HttpStatus::Ok);
    let logs_run: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_logs_run.body).expect("parse phase logs");
    assert!(logs_run.is_empty());

    let req_logs_nonexistent = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=non-existent-run".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_logs_nonexistent =
        HttpServer::handle_request_with_context(&req_logs_nonexistent, Some(&db), Some(active_dir));
    assert_eq!(resp_logs_nonexistent.status, HttpStatus::NotFound);
}

#[test]
fn test_sse_event_serialization() {
    let ev = SseEvent::new("status_update", "line1\nline2").with_id("ev-42");
    let bytes = ev.to_bytes();
    let s = String::from_utf8(bytes).expect("valid utf8");
    assert!(s.contains("id: ev-42\n"));
    assert!(s.contains("event: status_update\n"));
    assert!(s.contains("data: line1\n"));
    assert!(s.contains("data: line2\n"));
    assert!(s.ends_with("\n\n"));
}

#[test]
fn test_handle_sse_stream_burst() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let db_path = temp_dir.path().join("test_sse.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-sse-1",
        task_code: "T74",
        phase: "implement",
        status: "running",
        verdict: None,
        log_output: Some("Streaming log chunk"),
        started_at: "2026-11-09T11:00:00Z",
        completed_at: None,
        duration_ms: None,
    })
    .expect("record phase log");

    let mut output = Vec::new();
    HttpServer::handle_sse_stream(&mut output, "T74", Some(&db), None, Some(1))
        .expect("sse stream succeeds");

    let s = String::from_utf8(output).expect("valid utf8");
    assert!(s.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(s.contains("Content-Type: text/event-stream; charset=utf-8\r\n"));
    assert!(s.contains("event: connected\n"));
    assert!(s.contains("event: phase_log\n"));
    assert!(s.contains("Streaming log chunk"));
    assert!(s.contains(": keep-alive\n\n"));
}

#[test]
fn test_sse_stream_emits_status_on_terminal_transition_without_phase_rows() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let db_path = temp_dir.path().join("test_sse_status.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-1",
        task_code: "T1",
        slug: "test-task",
        provider: "gemini",
        model: Some("flash"),
        started_at: "2026-11-20T10:00:00Z",
    })
    .expect("record run start");

    struct ModifyingSink<'a> {
        output: Vec<u8>,
        db: &'a crate::db::SqliteStore,
        transitioned: bool,
    }

    impl<'a> std::io::Write for ModifyingSink<'a> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.extend_from_slice(buf);
            let current_str = String::from_utf8_lossy(&self.output);
            if !self.transitioned && current_str.contains(": keep-alive\n\n") {
                self.transitioned = true;
                let _ =
                    self.db
                        .record_run_complete("run-1", "failed", "2026-11-20T10:05:00Z", 5000);
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut sink = ModifyingSink {
        output: Vec::new(),
        db: &db,
        transitioned: false,
    };

    HttpServer::handle_sse_stream(&mut sink, "T1", Some(&db), None, Some(2))
        .expect("sse stream succeeds");

    let s = String::from_utf8(sink.output).expect("valid utf8");
    assert!(s.contains("event: connected\n"));
    assert!(s.contains("event: run_active\n"));

    // Count status events
    let status_count = s.matches("event: status\n").count();
    assert_eq!(
        status_count, 2,
        "Expected initial running and changed failed status events"
    );

    // Verify initial and terminal payloads
    assert!(s.contains("{\"task_code\":\"T1\",\"run_id\":\"run-1\",\"status\":\"running\"}"));
    assert!(s.contains("{\"task_code\":\"T1\",\"run_id\":\"run-1\",\"status\":\"failed\"}"));
}

#[test]
fn test_t114_sse_preserves_phase_backlog_across_polling_bursts() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let db_path = temp_dir.path().join("test_sse_t114.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-burst-1",
        task_code: "T1",
        slug: "burst-task",
        provider: "gemini",
        model: Some("flash"),
        started_at: "2026-11-20T10:00:00Z",
    })
    .expect("record run start");

    // Insert unrelated task and older run records to verify strict isolation
    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-unrelated",
        task_code: "T2",
        phase: "requirement",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("Unrelated task record"),
        started_at: "2026-11-20T10:01:00Z",
        completed_at: None,
        duration_ms: None,
    })
    .expect("record unrelated task log");

    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-old-0",
        task_code: "T1",
        phase: "requirement",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("Old run record"),
        started_at: "2026-11-20T09:00:00Z",
        completed_at: None,
        duration_ms: None,
    })
    .expect("record old run log");

    struct BurstSink<'a> {
        output: Vec<u8>,
        db: &'a crate::db::SqliteStore,
        inserted: bool,
    }

    impl<'a> std::io::Write for BurstSink<'a> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.extend_from_slice(buf);
            let current_str = String::from_utf8_lossy(&self.output);
            // On first keepalive, insert a backlog of 65 records (> 50 batch size)
            if !self.inserted && current_str.contains(": keep-alive\n\n") {
                self.inserted = true;
                for i in 1..=65 {
                    let _ = self.db.record_phase_log(crate::db::NewPhaseLogParams {
                        run_id: "run-burst-1",
                        task_code: "T1",
                        phase: "implement",
                        status: "running",
                        verdict: None,
                        log_output: Some(&format!("Log chunk #{i}")),
                        started_at: "2026-11-20T10:02:00Z",
                        completed_at: None,
                        duration_ms: None,
                    });
                }
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut sink = BurstSink {
        output: Vec::new(),
        db: &db,
        inserted: false,
    };

    // 2 iterations: iteration 1 writes keep-alive and triggers insertion;
    // iteration 2 drains batches and outputs all 65 records.
    HttpServer::handle_sse_stream(&mut sink, "T1", Some(&db), None, Some(2))
        .expect("sse stream succeeds");

    let s = String::from_utf8(sink.output).expect("valid utf8");
    assert!(s.contains("event: connected\n"));
    assert!(s.contains("event: run_active\n"));

    // Extract and deserialize all phase_log events
    let mut emitted_ids = Vec::new();
    let mut emitted_chunks = Vec::new();
    for block in s.split("\n\n") {
        if block.contains("event: phase_log") {
            for line in block.lines() {
                if let Some(json_str) = line.strip_prefix("data: ") {
                    let log: crate::db::PhaseLogRecord = serde_json::from_str(json_str).unwrap();
                    assert_eq!(log.task_code, "T1");
                    assert_eq!(log.run_id, "run-burst-1");
                    emitted_ids.push(log.id);
                    if let Some(out) = log.log_output {
                        emitted_chunks.push(out);
                    }
                }
            }
        }
    }

    // All 65 records must be observed without omission or duplication
    assert_eq!(
        emitted_ids.len(),
        65,
        "Expected 65 phase records to be emitted"
    );
    assert_eq!(
        emitted_chunks.first().map(|s| s.as_str()),
        Some("Log chunk #1")
    );
    assert_eq!(
        emitted_chunks.last().map(|s| s.as_str()),
        Some("Log chunk #65")
    );

    // Verify IDs are strictly monotonically increasing
    for window in emitted_ids.windows(2) {
        assert!(
            window[0] < window[1],
            "IDs must strictly increase: {} < {}",
            window[0],
            window[1]
        );
    }
}

#[test]
fn test_sse_stream_pause_and_duplicate_suppression() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            r#"[{"code":"T1","slug":"test","title":"Test","status":"IN_PROGRESS","stage":"IN_PROGRESS","priority":"MEDIUM","created":"2026-11-20T00:00:00Z","last_updated":"2026-11-20T00:00:00Z","paused":false,"archived":false}]"#,
        )
        .unwrap();

    let db_path = active_dir.join("test_sse_pause.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-pause-1",
        task_code: "T1",
        slug: "test",
        provider: "gemini",
        model: Some("flash"),
        started_at: "2026-11-20T10:00:00Z",
    })
    .expect("record run start");

    // Run 3 iterations with no state change: verify status event emitted exactly once
    let mut output = Vec::new();
    HttpServer::handle_sse_stream(&mut output, "T1", Some(&db), Some(active_dir), Some(3))
        .expect("sse stream succeeds");

    let s = String::from_utf8(output).expect("valid utf8");
    let status_count = s.matches("event: status\n").count();
    assert_eq!(
        status_count, 1,
        "Unchanged stream must suppress duplicate status events"
    );
    assert!(s.contains(
        "{\"task_code\":\"T1\",\"run_id\":\"run-pause-1\",\"status\":\"running\",\"paused\":false}"
    ));

    // Now update index to paused: true and stream again
    std::fs::write(
            &index_path,
            r#"[{"code":"T1","slug":"test","title":"Test","status":"IN_PROGRESS","stage":"IN_PROGRESS","priority":"MEDIUM","created":"2026-11-20T00:00:00Z","last_updated":"2026-11-20T00:00:00Z","paused":true,"archived":false}]"#,
        )
        .unwrap();

    let mut output_paused = Vec::new();
    HttpServer::handle_sse_stream(
        &mut output_paused,
        "T1",
        Some(&db),
        Some(active_dir),
        Some(1),
    )
    .expect("sse stream succeeds");
    let s_paused = String::from_utf8(output_paused).expect("valid utf8");
    assert!(s_paused.contains(
        "{\"task_code\":\"T1\",\"run_id\":\"run-pause-1\",\"status\":\"running\",\"paused\":true}"
    ));
}

#[test]
fn test_sse_stream_task_isolation() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let db_path = temp_dir.path().join("test_sse_isolation.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-t1",
        task_code: "T1",
        slug: "t1-slug",
        provider: "gemini",
        model: Some("flash"),
        started_at: "2026-11-20T10:00:00Z",
    })
    .expect("record run start T1");

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-t2",
        task_code: "T2",
        slug: "t2-slug",
        provider: "gemini",
        model: Some("flash"),
        started_at: "2026-11-20T10:01:00Z",
    })
    .expect("record run start T2");

    let mut output = Vec::new();
    HttpServer::handle_sse_stream(&mut output, "T1", Some(&db), None, Some(1))
        .expect("sse stream succeeds");

    let s = String::from_utf8(output).expect("valid utf8");
    assert!(s.contains("run-t1"));
    assert!(!s.contains("run-t2"));
}

#[test]
fn test_server_api_gate_verdict_override() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_verdict.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");
    let _ = std::fs::create_dir_all(active_dir.join("T1-sample-task"));

    // 1. POST /api/tasks/T1/verdict (pass)
    let override_body = serde_json::to_vec(&GateOverrideRequest {
        phase: "verify".to_string(),
        verdict: "pass".to_string(),
        reason: Some("Verified manually".to_string()),
        reviewer: Some("lead-reviewer".to_string()),
    })
    .unwrap();

    let req_override = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/verdict".to_string(),
        query: None,
        headers: browser_headers(),
        body: override_body,
    };
    let resp_override =
        HttpServer::handle_request_with_context(&req_override, Some(&db), Some(active_dir));
    assert_eq!(resp_override.status, HttpStatus::Ok);
    let override_res: GateOverrideResponse =
        serde_json::from_slice(&resp_override.body).expect("parse override response");
    assert_eq!(override_res.task_code, "T1");
    assert_eq!(override_res.phase, "verify");
    assert_eq!(override_res.verdict, "pass");
    assert_eq!(override_res.status, "applied");

    // 2. GET /api/tasks/T1/overrides
    let req_get_overrides = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/overrides".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_get_overrides =
        HttpServer::handle_request_with_context(&req_get_overrides, Some(&db), Some(active_dir));
    assert_eq!(resp_get_overrides.status, HttpStatus::Ok);
    let overrides: Vec<crate::db::GateOverrideRecord> =
        serde_json::from_slice(&resp_get_overrides.body).expect("parse overrides list");
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].task_code, "T1");
    assert_eq!(overrides[0].phase, "verify");
    assert_eq!(overrides[0].verdict, "pass");
    assert_eq!(overrides[0].reviewer, "lead-reviewer");

    // 3. Validation: Invalid phase returns BadRequest
    let invalid_phase_body = serde_json::to_vec(&GateOverrideRequest {
        phase: "non-existent-phase".to_string(),
        verdict: "pass".to_string(),
        reason: None,
        reviewer: None,
    })
    .unwrap();
    let req_invalid_phase = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/verdict".to_string(),
        query: None,
        headers: browser_headers(),
        body: invalid_phase_body,
    };
    let resp_invalid_phase =
        HttpServer::handle_request_with_context(&req_invalid_phase, Some(&db), Some(active_dir));
    assert_eq!(resp_invalid_phase.status, HttpStatus::BadRequest);

    // 4. Validation: Invalid verdict returns BadRequest
    let invalid_verdict_body = serde_json::to_vec(&GateOverrideRequest {
        phase: "verify".to_string(),
        verdict: "maybe".to_string(),
        reason: None,
        reviewer: None,
    })
    .unwrap();
    let req_invalid_verdict = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/verdict".to_string(),
        query: None,
        headers: browser_headers(),
        body: invalid_verdict_body,
    };
    let resp_invalid_verdict =
        HttpServer::handle_request_with_context(&req_invalid_verdict, Some(&db), Some(active_dir));
    assert_eq!(resp_invalid_verdict.status, HttpStatus::BadRequest);
}

#[test]
fn test_server_api_rerun_stage_rollback() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_rerun.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    // Set up task folder with completed stages in status.log
    let task_dir = active_dir.join("T1-sample-task");
    std::fs::create_dir_all(&task_dir).unwrap();
    let status_log_path = task_dir.join("status.log");
    let initial_status = r#"task:
  code: "T1"
  slug: "sample-task"
  status: "complete"
requirement:
  status: "complete"
design:
  status: "complete"
implement:
  status: "complete"
verify:
  status: "complete"
  verdict: "pass"
review:
  status: "complete"
  verdict: "pass"
git-commit:
  status: "complete"
  commit: "deadbeef"
"#;
    std::fs::write(&status_log_path, initial_status).unwrap();

    // 1. POST /api/tasks/T1/rerun with phase: implement
    let rerun_body = serde_json::to_vec(&RerunStageRequest {
        phase: "implement".to_string(),
        operator: Some("test-operator".to_string()),
        reason: Some("Refactoring architecture".to_string()),
    })
    .unwrap();

    let req_rerun = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/rerun".to_string(),
        query: None,
        headers: browser_headers(),
        body: rerun_body,
    };
    let resp_rerun =
        HttpServer::handle_request_with_context(&req_rerun, Some(&db), Some(active_dir));
    assert_eq!(resp_rerun.status, HttpStatus::Ok);

    let rerun_res: RerunStageResponse =
        serde_json::from_slice(&resp_rerun.body).expect("parse rerun response");
    assert_eq!(rerun_res.task_code, "T1");
    assert_eq!(rerun_res.target_phase, "implement");
    assert_eq!(rerun_res.status, "rolled_back");
    assert_eq!(
        rerun_res.reset_phases,
        vec!["implement", "verify", "review", "git-commit"]
    );

    // 2. Verify status.log was rolled back properly
    let updated_log =
        crate::status_log::StatusLog::load_from_file(&status_log_path).expect("load status log");
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Requirement),
        "complete"
    );
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Design),
        "complete"
    );
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Implement),
        "pending"
    );
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Verify),
        "pending"
    );
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Review),
        "pending"
    );
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Commit),
        "pending"
    );

    // Verify commentary was persisted in SQLite
    let commentary = db.query_commentary("T1").expect("query commentary");
    assert_eq!(commentary.len(), 1);
    assert!(commentary[0]
        .commentary
        .contains("Stage rollback to implement"));

    // 3. Validation: Invalid phase returns BadRequest
    let invalid_phase_body = serde_json::to_vec(&RerunStageRequest {
        phase: "invalid-stage".to_string(),
        operator: None,
        reason: None,
    })
    .unwrap();
    let req_invalid = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/rerun".to_string(),
        query: None,
        headers: browser_headers(),
        body: invalid_phase_body,
    };
    let resp_invalid =
        HttpServer::handle_request_with_context(&req_invalid, Some(&db), Some(active_dir));
    assert_eq!(resp_invalid.status, HttpStatus::BadRequest);
}

#[test]
#[ignore = "requires Node.js to execute the shipped board script"]
fn test_clarification_card_uses_board_response() {
    let fixture = tempfile::tempdir().expect("create board fixture");
    let active_dir = fixture.path();
    let task_dir = active_dir.join("T1-pending-input");
    std::fs::create_dir(&task_dir).unwrap();
    let waiting = task_dir.join(".waiting-answer");
    std::fs::write(&waiting, "Which database engine should be used?").unwrap();
    let index = active_dir.join("index.json");
    std::fs::write(
        &index,
        br#"[
                {"code":"T1","slug":"pending-input","status":"BACKLOG","userInput":"REQUIRED"},
                {"code":"T2","slug":"no-input","status":"BACKLOG"},
                {"code":"T3","slug":"resolved-input","status":"BACKLOG","userInput":"ANSWERED"}
            ]"#,
    )
    .unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let capture = |path: &str, filename: &str| {
        let request = HttpRequest {
            method: HttpMethod::Get,
            path: path.into(),
            query: None,
            headers: browser_headers(),
            body: Vec::new(),
        };
        let response =
            HttpServer::handle_request_with_context(&request, Some(&db), Some(active_dir));
        assert_eq!(response.status, HttpStatus::Ok, "GET {path}");
        std::fs::write(active_dir.join(filename), response.body).unwrap();
    };
    capture("/", "board.html");
    capture("/api/tasks", "pending.json");
    capture("/api/tasks/T1/input", "question.json");

    crate::queue::TaskQueue::update_index(&index, |tasks| {
        tasks
            .iter_mut()
            .find(|task| task.code.as_str() == "T1")
            .expect("find pending task")
            .user_input = None;
        Ok(())
    })
    .unwrap();
    std::fs::remove_file(waiting).unwrap();
    capture("/api/tasks", "cleared.json");

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t223_card_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(active_dir)
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run clarification card fixture with Node.js");
    assert!(
        output.status.success(),
        "clarification card fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires Node.js to execute the shipped board script"]
fn test_t262_priority_filter_uses_served_board() {
    let fixture = tempfile::tempdir().expect("create board fixture");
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

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t262_priority_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run priority filter fixture with Node.js");
    assert!(
        output.status.success(),
        "priority filter fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires Node.js, Playwright and Chromium to exercise keyboard focus"]
fn test_t265_focus_survives_served_board_refresh() {
    let fixture = tempfile::tempdir().expect("create board fixture");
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

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t265_focus_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run board focus fixture with Node.js");
    assert!(
        output.status.success(),
        "board focus fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t266_board_tasks_project_sole_live_slot_acquired_timestamp() {
    let dir = tempfile::tempdir().expect("create temp queue");
    let active_dir = dir.path();
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let db = crate::db::SqliteStore::open_in_memory().expect("open db");
    let live_pid = std::process::id();

    let make_task = |code: &str, paused: bool, pid: Option<u32>| {
        serde_json::json!({
            "code": code,
            "slug": format!("task-{}", code.to_lowercase()),
            "title": format!("Task {code}"),
            "stage": "IN_PROGRESS",
            "status": "IMPLEMENT_IN_PROGRESS",
            "priority": "HIGH",
            "created": "2026-12-10T09:00:00Z",
            "last_updated": "2026-12-10T09:00:00Z",
            "paused": paused,
            "pid": pid
        })
    };
    std::fs::write(
        active_dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([
            make_task("T1", false, Some(live_pid)),
            make_task("T2", false, Some(live_pid)),
            make_task("T3", true, None),
            make_task("T4", false, Some(999_999)),
            make_task("T5", false, Some(live_pid)),
            make_task("T6", false, Some(live_pid)),
        ]))
        .unwrap(),
    )
    .unwrap();

    let write_slot = |idx: usize, code: &str, pid: u32, acquired_at: &str| {
        let info = crate::slot::ExecutionSlotInfo {
            slot_index: idx,
            task_code: code.to_string(),
            pid,
            acquired_at: acquired_at.to_string(),
            token: None,
            worktree_key: None,
        };
        std::fs::write(
            slots_dir.join(format!("slot-{idx}.lock")),
            serde_json::to_string(&info).unwrap(),
        )
        .unwrap();
    };

    let t1_ts = "2026-12-10T10:00:00Z";
    let t2_ts = "2026-12-10T10:05:30Z";
    write_slot(0, "T1", live_pid, t1_ts);
    write_slot(1, "T2", live_pid, t2_ts);
    // Ambiguous duplicate live slots for T5
    write_slot(2, "T5", live_pid, t1_ts);
    write_slot(3, "T5", live_pid, t2_ts);
    // Malformed timestamp for T6
    write_slot(4, "T6", live_pid, "not-a-valid-utc-timestamp");

    db.enqueue_task("T3").expect("enqueue T3");

    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let fetch_cards = || -> Vec<serde_json::Value> {
        let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(active_dir));
        assert_eq!(resp.status, HttpStatus::Ok);
        serde_json::from_slice(&resp.body).expect("parse board tasks JSON")
    };
    fn card_for<'a>(cards: &'a [serde_json::Value], code: &str) -> &'a serde_json::Value {
        cards
            .iter()
            .find(|c| c["code"].as_str() == Some(code))
            .expect("card present")
    }

    let cards = fetch_cards();
    assert_eq!(
        card_for(&cards, "T1")["slot_acquired_at_unix_secs"].as_u64(),
        crate::traits::SystemClock::parse_iso8601_to_unix_secs(t1_ts)
    );
    assert_eq!(
        card_for(&cards, "T2")["slot_acquired_at_unix_secs"].as_u64(),
        crate::traits::SystemClock::parse_iso8601_to_unix_secs(t2_ts)
    );
    assert!(card_for(&cards, "T3")
        .get("slot_acquired_at_unix_secs")
        .is_none());
    assert!(card_for(&cards, "T4")
        .get("slot_acquired_at_unix_secs")
        .is_none());
    assert!(card_for(&cards, "T5")
        .get("slot_acquired_at_unix_secs")
        .is_none());
    assert!(card_for(&cards, "T6")
        .get("slot_acquired_at_unix_secs")
        .is_none());

    // Release T1 slot -> age clears
    std::fs::remove_file(slots_dir.join("slot-0.lock")).unwrap();
    let after_release = fetch_cards();
    assert!(card_for(&after_release, "T1")
        .get("slot_acquired_at_unix_secs")
        .is_none());

    // Reacquire T1 slot with the same PID and a newer timestamp -> fresh measurement
    let t1_reacquired_ts = "2026-12-10T11:00:00Z";
    write_slot(0, "T1", live_pid, t1_reacquired_ts);
    let after_reacquire = fetch_cards();
    assert_eq!(
        card_for(&after_reacquire, "T1")["slot_acquired_at_unix_secs"].as_u64(),
        crate::traits::SystemClock::parse_iso8601_to_unix_secs(t1_reacquired_ts)
    );
}

#[test]
#[ignore = "requires Node.js to execute the shipped board script"]
fn test_t266_slot_age_renders_and_advances_on_served_board() {
    let fixture = tempfile::tempdir().expect("create board fixture");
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

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t266_slot_age_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run slot age fixture with Node.js");
    assert!(
        output.status.success(),
        "slot age fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t271_served_ui_includes_workflow_status_filter() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).expect("valid UTF-8 board HTML");

    assert!(html.contains("for=\"board-status-filter\""));
    assert!(html.contains("id=\"board-status-filter\""));
    assert!(html.contains("All statuses"));
    assert!(html.contains("function boardTaskStatus("));
    assert!(html.contains("function syncBoardStatusFilterOptions("));
}

#[test]
#[ignore = "requires Node.js to execute the shipped board script"]
fn test_t271_status_filter_uses_served_board() {
    let fixture = tempfile::tempdir().expect("create board fixture");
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

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t271_status_filter_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run workflow status filter fixture with Node.js");
    assert!(
        output.status.success(),
        "workflow status filter fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t282_served_ui_replaces_queued_checkbox_with_custom_themed_dropdowns() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).expect("valid UTF-8 board HTML");

    assert!(!html.contains("board-queued-filter"));
    assert!(!html.contains("Queued only"));
    assert!(html.contains("id=\"board-priority-trigger\""));
    assert!(html.contains("id=\"board-priority-menu\""));
    assert!(html.contains("id=\"board-status-trigger\""));
    assert!(html.contains("id=\"board-status-menu\""));
    assert!(html.contains(".dusky-select-trigger"));
    assert!(html.contains(".dusky-select-menu"));
}

#[test]
#[ignore = "requires Node.js and Playwright to test custom dropdown interactions"]
fn test_t282_custom_themed_dropdowns_operate_via_click_and_keyboard() {
    let fixture = tempfile::tempdir().expect("create custom dropdown fixture");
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

    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t282_custom_dropdowns_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run custom dropdown fixture with Node.js");
    assert!(
        output.status.success(),
        "custom dropdown fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t275_served_ui_escapes_card_metadata_and_delegates_actions() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).expect("valid UTF-8 board HTML");

    assert!(html.contains(".replace(/'/g, '&#39;')"));
    assert!(html.contains("function safeTaskCode("));
    assert!(html.contains("function handleBoardDelegatedClick("));
    assert!(html.contains("<div class=\"card-title\">${escapedDisplayTitle}</div>"));
    assert!(html.contains("<div class=\"card-slug\">${escapedSlug}</div>"));
    assert!(html.contains("<span class=\"card-code\">${escapedCodeAttr}</span>"));
    assert!(html.contains("data-card-action=\"delete\""));
    assert!(html.contains("data-card-action=\"scroll-dependency\""));
    assert!(html.contains("data-card-action=\"set-provider\""));
    assert!(html.contains("data-card-action=\"toggle-agent-menu\""));
    assert!(!html.contains("onclick=\"openDeleteTaskModal(\\'"));
    assert!(!html.contains("onclick=\"openDeleteTaskModal('"));
    assert!(!html.contains("onclick=\"scrollToTask("));
    assert!(!html.contains("onclick=\"setTaskCli("));
    assert!(!html.contains("onclick=\"toggleAgentMenu("));
    assert!(!html.contains("<div class=\"card-title\">${displayTitle}</div>"));
    assert!(!html.contains("<div class=\"card-slug\">${t.slug}</div>"));
}

#[test]
#[ignore = "requires Node.js, Playwright and Chromium to verify browser DOM escaping"]
fn test_t275_task_metadata_renders_as_inert_text_in_served_board() {
    let fixture = tempfile::tempdir().expect("create board fixture");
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

    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t275_metadata_escaping_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run metadata escaping fixture with Node.js");
    assert!(
        output.status.success(),
        "metadata escaping fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_server_api_task_input_status_and_answer() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_input.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let task_dir = active_dir.join("T1-sample-task");
    std::fs::create_dir_all(&task_dir).unwrap();
    let status_log_path = task_dir.join("status.log");
    std::fs::write(&status_log_path, "task:\n  code: \"T1\"\n").unwrap();

    // 1. GET /api/tasks/T1/input when no question is pending
    let req_status_none = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_none =
        HttpServer::handle_request_with_context(&req_status_none, Some(&db), Some(active_dir));
    assert_eq!(resp_none.status, HttpStatus::Ok);
    let status_none: TaskInputStatusResponse =
        serde_json::from_slice(&resp_none.body).expect("parse input status");
    assert_eq!(status_none.task_code, "T1");
    assert!(!status_none.waiting);
    assert_eq!(status_none.question, None);
    assert_eq!(status_none.question_id, None);

    // AC 1: POST when no question is pending returns Conflict (409) and creates no .answer
    let unsolicited_body = serde_json::to_vec(&TaskInputAnswerRequest {
        answer: "Unsolicited answer".to_string(),
        question_id: None,
        operator: Some("rogue".to_string()),
        promote_to_wwsd: false,
    })
    .unwrap();
    let req_unsolicited = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: unsolicited_body,
    };
    let resp_unsolicited =
        HttpServer::handle_request_with_context(&req_unsolicited, Some(&db), Some(active_dir));
    assert_eq!(resp_unsolicited.status, HttpStatus::Conflict);
    assert!(!task_dir.join(".answer").exists());

    // 2. Deposit .waiting-answer file
    std::fs::write(
        task_dir.join(".waiting-answer"),
        "Which database engine should be used?",
    )
    .unwrap();

    let resp_waiting =
        HttpServer::handle_request_with_context(&req_status_none, Some(&db), Some(active_dir));
    assert_eq!(resp_waiting.status, HttpStatus::Ok);
    let status_waiting: TaskInputStatusResponse =
        serde_json::from_slice(&resp_waiting.body).expect("parse input status waiting");
    assert_eq!(status_waiting.task_code, "T1");
    assert!(status_waiting.waiting);
    assert_eq!(
        status_waiting.question.as_deref(),
        Some("Which database engine should be used?")
    );
    assert!(status_waiting.question_id.is_some());
    let current_qid = status_waiting.question_id.unwrap();

    // 3. Validation: POST with empty answer returns BadRequest
    let empty_body = serde_json::to_vec(&TaskInputAnswerRequest {
        answer: "   ".to_string(),
        question_id: Some(current_qid.clone()),
        operator: None,
        promote_to_wwsd: false,
    })
    .unwrap();
    let req_empty = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: empty_body,
    };
    let resp_empty =
        HttpServer::handle_request_with_context(&req_empty, Some(&db), Some(active_dir));
    assert_eq!(resp_empty.status, HttpStatus::BadRequest);

    // AC 2: POST with stale/superseded question_id returns Conflict (409)
    let stale_body = serde_json::to_vec(&TaskInputAnswerRequest {
        answer: "Answer to yesterday's question".to_string(),
        question_id: Some("qid-stale-superseded-123".to_string()),
        operator: None,
        promote_to_wwsd: false,
    })
    .unwrap();
    let req_stale = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: stale_body,
    };
    let resp_stale =
        HttpServer::handle_request_with_context(&req_stale, Some(&db), Some(active_dir));
    assert_eq!(resp_stale.status, HttpStatus::Conflict);
    assert!(!task_dir.join(".answer").exists());

    // 4. POST /api/tasks/T1/input with valid answer and matching question_id
    let answer_body = serde_json::to_vec(&TaskInputAnswerRequest {
        answer: "Use SQLite with WAL mode".to_string(),
        question_id: Some(current_qid.clone()),
        operator: Some("lead-dev".to_string()),
        promote_to_wwsd: false,
    })
    .unwrap();
    let req_answer = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: answer_body,
    };
    let resp_answer =
        HttpServer::handle_request_with_context(&req_answer, Some(&db), Some(active_dir));
    assert_eq!(resp_answer.status, HttpStatus::Ok);
    let answer_res: TaskInputAnswerResponse =
        serde_json::from_slice(&resp_answer.body).expect("parse answer response");
    assert_eq!(answer_res.task_code, "T1");
    assert_eq!(answer_res.status, "delivered");

    // 5. Verify .answer was created
    let written_answer = std::fs::read_to_string(task_dir.join(".answer")).expect("read .answer");
    assert_eq!(written_answer, "Use SQLite with WAL mode");

    // AC 3: Idempotent duplicate submission with identical answer returns Ok
    let req_idempotent = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&TaskInputAnswerRequest {
            answer: "Use SQLite with WAL mode".to_string(),
            question_id: Some(current_qid.clone()),
            operator: Some("lead-dev".to_string()),
            promote_to_wwsd: false,
        })
        .unwrap(),
    };
    let resp_idempotent =
        HttpServer::handle_request_with_context(&req_idempotent, Some(&db), Some(active_dir));
    assert_eq!(resp_idempotent.status, HttpStatus::Ok);

    // AC 3: Conflicting submission with different answer returns Conflict (409)
    let req_conflict = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&TaskInputAnswerRequest {
            answer: "Actually use Postgres".to_string(),
            question_id: Some(current_qid),
            operator: Some("second-operator".to_string()),
            promote_to_wwsd: false,
        })
        .unwrap(),
    };
    let resp_conflict =
        HttpServer::handle_request_with_context(&req_conflict, Some(&db), Some(active_dir));
    assert_eq!(resp_conflict.status, HttpStatus::Conflict);
    // Original answer was NOT overwritten
    let preserved_answer = std::fs::read_to_string(task_dir.join(".answer")).expect("read .answer");
    assert_eq!(preserved_answer, "Use SQLite with WAL mode");

    // 6. Verify status.log contains exactly one audit entry (idempotent retry produced no extra audit)
    let updated_status_log = std::fs::read_to_string(&status_log_path).unwrap();
    let audit_count = updated_status_log
        .matches("# operator clarification answered by lead-dev")
        .count();
    assert_eq!(audit_count, 1);

    // 7. Verify SQLite commentary
    let comms = db.query_commentary("T1").expect("query commentary");
    assert_eq!(comms.len(), 1);
    assert!(comms[0]
        .commentary
        .contains("Clarification provided by lead-dev"));
}

#[test]
fn test_server_api_settings_and_providers() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_settings.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    // 1. GET /api/settings initial defaults
    let req_get = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/settings".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_get = HttpServer::handle_request_with_context(&req_get, Some(&db), Some(active_dir));
    assert_eq!(resp_get.status, HttpStatus::Ok);
    let settings: SettingsResponse =
        serde_json::from_slice(&resp_get.body).expect("parse settings response");
    assert_eq!(settings.theme, "light");
    assert_eq!(settings.parallelism, 1);
    assert!(settings.auto_cleanup_worktrees);
    assert_eq!(settings.worktree_cleanup_days, 3);
    assert!(!settings.available_providers.is_empty());

    // 2. POST /api/settings update valid provider and theme
    let accessible_p = settings
        .available_providers
        .iter()
        .find(|p| p.accessible)
        .map(|p| p.id.clone())
        .unwrap_or_else(|| "gemini".to_string());

    let mut custom_ps = std::collections::BTreeMap::new();
    custom_ps.insert("claude".to_string(), "./settings/claude.json".to_string());

    let update_body = serde_json::to_vec(&UpdateSettingsRequest {
        theme: Some("dark".to_string()),
        parallelism: Some(4),
        provider: Some(accessible_p.clone()),
        provider_settings: Some(custom_ps),
        provider_args: None,
        archive_days: Some(7),
        auto_archive: Some(false),
        auto_cleanup_worktrees: Some(false),
        worktree_cleanup_days: Some(5),
        session_mode: None,
        mcp_all_phases: None,
        observation_mode: None,
        auto_decompose: None,
        auto_queue_dependencies: None,
    })
    .unwrap();

    let req_post = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".to_string(),
        query: None,
        headers: browser_headers(),
        body: update_body,
    };
    let resp_post = HttpServer::handle_request_with_context(&req_post, Some(&db), Some(active_dir));
    assert_eq!(resp_post.status, HttpStatus::Ok);
    let updated: SettingsResponse =
        serde_json::from_slice(&resp_post.body).expect("parse updated settings");
    assert_eq!(updated.theme, "dark");
    assert_eq!(updated.parallelism, 4);
    assert_eq!(updated.provider, accessible_p);
    assert_eq!(updated.archive_days, 7);
    assert!(!updated.auto_archive);
    assert!(!updated.auto_cleanup_worktrees);
    assert_eq!(updated.worktree_cleanup_days, 5);
    assert_eq!(
        updated.provider_settings.get("claude").map(|s| s.as_str()),
        Some("./settings/claude.json")
    );

    // 3. POST /api/settings with an inaccessible/fake provider returns BadRequest
    let fake_body = serde_json::to_vec(&UpdateSettingsRequest {
        provider: Some("nonexistent_agent_cli_12345".to_string()),
        ..Default::default()
    })
    .unwrap();
    let req_fake = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".to_string(),
        query: None,
        headers: browser_headers(),
        body: fake_body,
    };
    let resp_fake = HttpServer::handle_request_with_context(&req_fake, Some(&db), Some(active_dir));
    assert_eq!(resp_fake.status, HttpStatus::BadRequest);
}

#[test]
fn test_task_provider_override_endpoint_and_enrichment() {
    let tmp = tempfile::tempdir().unwrap();
    let active_dir = tmp.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    // 1. Create a task T1
    let clock = crate::traits::SystemClock::new();
    use crate::traits::Clock;
    let now_iso = clock.now_iso8601();
    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "override-feature",
            title: Some("Override Feature"),
            description: None,
            priority: Some("HIGH"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::TaskCreated),
            paused: Some(true),
            blocked_by: None,
            mode: None,
        },
    )
    .expect("create task");

    // 2. GET /api/tasks before override -> cli_override is None
    let req_list = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_list = HttpServer::handle_request_with_context(&req_list, Some(&db), Some(active_dir));
    assert_eq!(resp_list.status, HttpStatus::Ok);
    let tasks: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp_list.body).unwrap();
    assert_eq!(tasks[0].cli_override, None);

    // Find an accessible provider for testing
    let accessible_p = crate::provider::detect_accessible_providers()
        .into_iter()
        .find(|p| p.accessible)
        .map(|p| p.id)
        .unwrap_or_else(|| "gemini".to_string());

    // 3. POST /api/tasks/T1/provider with accessible provider
    let body_prov = serde_json::to_vec(&SetTaskProviderRequest {
        provider: Some(accessible_p.clone()),
    })
    .unwrap();
    let req_prov = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/provider".to_string(),
        query: None,
        headers: browser_headers(),
        body: body_prov,
    };
    let resp_prov = HttpServer::handle_request_with_context(&req_prov, Some(&db), Some(active_dir));
    assert_eq!(resp_prov.status, HttpStatus::Ok);
    let prov_data: TaskProviderResponse = serde_json::from_slice(&resp_prov.body).unwrap();
    assert_eq!(prov_data.provider_override, Some(accessible_p.clone()));
    assert_eq!(prov_data.effective_provider, accessible_p);

    // 4. GET /api/tasks verifies T1 now has cli_override set
    let resp_list2 =
        HttpServer::handle_request_with_context(&req_list, Some(&db), Some(active_dir));
    let tasks2: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp_list2.body).unwrap();
    assert_eq!(tasks2[0].cli_override, Some(accessible_p.clone()));

    // 5. POST with invalid provider returns BadRequest
    let body_bad = serde_json::to_vec(&SetTaskProviderRequest {
        provider: Some("invalid_cli_xyz".to_string()),
    })
    .unwrap();
    let req_bad = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/provider".to_string(),
        query: None,
        headers: browser_headers(),
        body: body_bad,
    };
    let resp_bad = HttpServer::handle_request_with_context(&req_bad, Some(&db), Some(active_dir));
    assert_eq!(resp_bad.status, HttpStatus::BadRequest);

    // 6. POST with null / default clears the override
    let body_clear = serde_json::to_vec(&SetTaskProviderRequest { provider: None }).unwrap();
    let req_clear = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/provider".to_string(),
        query: None,
        headers: browser_headers(),
        body: body_clear,
    };
    let resp_clear =
        HttpServer::handle_request_with_context(&req_clear, Some(&db), Some(active_dir));
    assert_eq!(resp_clear.status, HttpStatus::Ok);
    let clear_data: TaskProviderResponse = serde_json::from_slice(&resp_clear.body).unwrap();
    assert_eq!(clear_data.provider_override, None);

    let resp_list3 =
        HttpServer::handle_request_with_context(&req_list, Some(&db), Some(active_dir));
    let tasks3: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp_list3.body).unwrap();
    assert_eq!(tasks3[0].cli_override, None);
}

#[test]
fn test_task_blocked_by_dependency_check_on_start() {
    let tmp = tempfile::tempdir().unwrap();
    let active_dir = tmp.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    let clock = crate::traits::SystemClock::new();
    use crate::traits::Clock;
    let now_iso = clock.now_iso8601();

    // Create T1 (pending prerequisite)
    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "prereq-task",
            title: Some("Prerequisite Task"),
            description: None,
            priority: Some("HIGH"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::Pending),
            paused: Some(true),
            blocked_by: None,
            mode: None,
        },
    )
    .expect("create T1");

    // Create T2 (blocked by T1)
    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "dependent-task",
            title: Some("Dependent Task"),
            description: None,
            priority: Some("HIGH"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::TaskCreated),
            paused: Some(true),
            blocked_by: Some(vec!["T1".to_string()]),
            mode: None,
        },
    )
    .expect("create T2");

    // 1. POST /api/tasks/T2/start -> must fail because T1 is still Pending
    let req_start_blocked = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T2/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_blocked = HttpServer::handle_request_with_execution_context(
        &req_start_blocked,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp_blocked.status, HttpStatus::BadRequest);
    let err_body = String::from_utf8_lossy(&resp_blocked.body);
    assert!(err_body.contains("depends on incomplete task(s): T1"));
    assert!(err_body.contains("Each prerequisite must reach REVIEW_DONE or COMPLETED first"));

    // 2. Mark T1 as REVIEW_DONE
    crate::queue::TaskQueue::update_task_execution_state(
        &index_path,
        &crate::model::TaskCode::new("T1").unwrap(),
        Some(crate::model::TaskStatus::ReviewDone),
        Some(true),
        None,
    )
    .expect("update T1 to ReviewDone");

    // Publish the review evidence consumed by admission.
    std::fs::write(
        active_dir.join("T1-prereq-task/status.log"),
        "review:\n  status: complete\n  verdict: pass\n",
    )
    .unwrap();

    // 3. POST /api/tasks/T2/start succeeds after a passing review.
    let resp_start_ok = HttpServer::handle_request_with_execution_context(
        &req_start_blocked,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp_start_ok.status, HttpStatus::Ok);
    let start_data: StartTaskResponse = serde_json::from_slice(&resp_start_ok.body).unwrap();
    assert_eq!(start_data.task_code, "T2");
    assert_eq!(start_data.status, "running");
}

#[test]
fn test_api_tasks_reconciles_status_log_and_persists_index() {
    let tmp = tempfile::tempdir().unwrap();
    let active_dir = tmp.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    let clock = crate::traits::SystemClock::new();
    use crate::traits::Clock;
    let now_iso = clock.now_iso8601();

    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "reconcile-task",
            title: Some("Reconcile Task"),
            description: None,
            priority: Some("HIGH"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::Pending),
            paused: Some(true),
            blocked_by: None,
            mode: None,
        },
    )
    .expect("create T1");

    let task_dir = active_dir.join("T1-reconcile-task");
    let status_log_path = task_dir.join("status.log");

    // Failed verification must not leave a stopped task in the active lane.
    std::fs::write(
        &status_log_path,
        "verify:\n  status: failed\n  verdict: fail\n",
    )
    .unwrap();
    let failed_request = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let failed_response =
        HttpServer::handle_request_with_context(&failed_request, Some(&db), Some(active_dir));
    let failed_tasks: Vec<crate::model::TaskEntry> =
        serde_json::from_slice(&failed_response.body).unwrap();
    assert_eq!(failed_tasks[0].status, crate::model::TaskStatus::Failed);
    assert!(failed_tasks[0].paused);
    std::fs::write(&status_log_path, "").unwrap();

    // 1. Simulate review stage completing in status.log while index.json is still Pending
    let mut status_log = crate::status_log::StatusLog::load_from_file(&status_log_path).unwrap();
    status_log.set_stage_status(
        crate::model::StageKind::Review,
        "complete",
        Some("pass"),
        None,
        Some(&now_iso),
    );
    status_log.save_to_file(&status_log_path).unwrap();

    let req_list = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_list = HttpServer::handle_request_with_context(&req_list, Some(&db), Some(active_dir));
    assert_eq!(resp_list.status, HttpStatus::Ok);
    let tasks: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp_list.body).unwrap();
    assert_eq!(tasks[0].status, crate::model::TaskStatus::ReviewDone);

    // Verify index.json on disk was also updated
    let on_disk = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(on_disk[0].status, crate::model::TaskStatus::ReviewDone);

    // 2. Simulate commit stage completing in status.log
    status_log.set_stage_status(
        crate::model::StageKind::Commit,
        "complete",
        Some("pass"),
        Some("abc1234"),
        Some(&now_iso),
    );
    status_log.save_to_file(&status_log_path).unwrap();

    let resp_list2 =
        HttpServer::handle_request_with_context(&req_list, Some(&db), Some(active_dir));
    let tasks2: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp_list2.body).unwrap();
    assert_eq!(
        tasks2[0].status.lifecycle(),
        crate::model::TaskStatus::Completed
    );

    let on_disk2 = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        on_disk2[0].status.lifecycle(),
        crate::model::TaskStatus::Completed
    );
    assert!(!on_disk2[0].paused);
}

#[test]
fn test_api_tasks_clears_stale_paused_on_completed_index_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let active_dir = tmp.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            r#"[{"code":"T1","slug":"done","title":"Done","status":"TASK_COMPLETED","stage":"COMPLETED","priority":"HIGH","created":"2026-12-08T00:00:00Z","last_updated":"2026-12-08T00:00:00Z","paused":true,"archived":false}]"#,
        )
        .unwrap();
    std::fs::create_dir_all(active_dir.join("T1-done")).unwrap();
    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(active_dir));
    assert_eq!(resp.status, HttpStatus::Ok);
    let tasks: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp.body).unwrap();
    assert!(!tasks[0].paused);
    let on_disk = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert!(!on_disk[0].paused);
}

#[test]
fn test_server_task_delete_bin_and_archive_endpoints() {
    let tmp = tempfile::tempdir().unwrap();
    let active_dir = tmp.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    let clock = crate::traits::SystemClock::new();
    use crate::traits::Clock;
    let now_iso = clock.now_iso8601();

    // 1. Create tasks T1 and T2
    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "first-feature",
            title: Some("First Feature"),
            description: None,
            priority: Some("HIGH"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::Completed),
            paused: Some(false),
            blocked_by: None,
            mode: None,
        },
    )
    .expect("create T1");

    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "second-feature",
            title: Some("Second Feature"),
            description: None,
            priority: Some("MEDIUM"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::TaskCreated),
            paused: Some(true),
            blocked_by: None,
            mode: None,
        },
    )
    .expect("create T2");

    // Verify task folder exists for T2
    let t2_dir = active_dir.join("T2-second-feature");
    assert!(t2_dir.is_dir());

    // 2. Test Archive endpoint for T1
    let req_arch = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/archive".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_arch = HttpServer::handle_request_with_context(&req_arch, Some(&db), Some(active_dir));
    assert_eq!(resp_arch.status, HttpStatus::Ok);

    // Verify T1 is marked archived in SQLite and index.json
    let on_disk_arch = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert!(
        on_disk_arch
            .iter()
            .find(|t| t.code.as_str() == "T1")
            .unwrap()
            .archived
    );

    // 3. Test Unarchive endpoint for T1
    let req_unarch = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/unarchive".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_unarch =
        HttpServer::handle_request_with_context(&req_unarch, Some(&db), Some(active_dir));
    assert_eq!(resp_unarch.status, HttpStatus::Ok);

    let on_disk_unarch = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert!(
        !on_disk_unarch
            .iter()
            .find(|t| t.code.as_str() == "T1")
            .unwrap()
            .archived
    );

    // 4. Test Soft Delete endpoint for T2 (moves to .bin)
    let req_del = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T2/delete".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_del = HttpServer::handle_request_with_context(&req_del, Some(&db), Some(active_dir));
    assert_eq!(resp_del.status, HttpStatus::Ok);

    // T2 directory is moved to .bin/
    assert!(!t2_dir.exists());
    let bin_t2_dir = active_dir.join(".bin").join("T2-second-feature");
    assert!(bin_t2_dir.is_dir());

    // Active index.json no longer lists T2
    let on_disk_after_del = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(on_disk_after_del.len(), 1);
    assert_eq!(on_disk_after_del[0].code.as_str(), "T1");

    // GET /api/bin returns T2
    let req_bin = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/bin".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_bin = HttpServer::handle_request_with_context(&req_bin, Some(&db), Some(active_dir));
    assert_eq!(resp_bin.status, HttpStatus::Ok);
    let bin_tasks: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp_bin.body).unwrap();
    assert_eq!(bin_tasks.len(), 1);
    assert_eq!(bin_tasks[0].code.as_str(), "T2");

    // 5. Test Restore endpoint for T2
    let req_restore = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T2/restore".to_string(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_restore =
        HttpServer::handle_request_with_context(&req_restore, Some(&db), Some(active_dir));
    assert_eq!(resp_restore.status, HttpStatus::Ok);

    // T2 directory is restored to root
    assert!(t2_dir.is_dir());
    assert!(!bin_t2_dir.exists());

    // Active index.json lists both tasks
    let on_disk_restored = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(on_disk_restored.len(), 2);

    // GET /api/bin is now empty
    let resp_bin_empty =
        HttpServer::handle_request_with_context(&req_bin, Some(&db), Some(active_dir));
    let bin_tasks_empty: Vec<crate::model::TaskEntry> =
        serde_json::from_slice(&resp_bin_empty.body).unwrap();
    assert!(bin_tasks_empty.is_empty());
}

#[test]
fn test_server_verdict_review_promote_and_reject_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    // UI must have custom CSS modals for verdict, rerun, and answer, and zero native prompt()/confirm() calls
    let req_ui = HttpRequest {
        method: HttpMethod::Get,
        path: "/".to_string(),
        query: None,
        headers: Vec::new(),
        body: Vec::new(),
    };
    let resp_ui = HttpServer::handle_request_with_context(&req_ui, Some(&db), Some(active_dir));
    assert_eq!(resp_ui.status, HttpStatus::Ok);
    let ui = String::from_utf8_lossy(&resp_ui.body);
    assert!(ui.contains("id=\"verdict-modal\""));
    assert!(ui.contains("id=\"rerun-modal\""));
    assert!(ui.contains("id=\"answer-modal\""));
    assert!(ui.contains("handleCardClick("));
    assert!(ui.contains(".task-card.in-progress-card"));
    assert!(ui.contains("max-width: 1180px"));
    assert!(ui.contains(".modal-card.log-modal.fullscreen"));
    assert!(ui.contains("toggleInspectorFullscreen("));
    assert!(ui.contains("class=\"inspector-summary-panel\""));
    assert!(ui.contains("id=\"inspector-steps-table-container\""));
    assert!(ui.contains("renderInspectorStepsTable("));
    assert!(ui.contains("isTaskCodeInProgress("));
    assert!(ui.contains("id=\"artifact-sort-order\""));
    assert!(ui.contains(".artifact-card.collapsed"));
    assert!(ui.contains("artifact-accordion-chevron"));
    assert!(ui.contains("toggleAllArtifactsAccordion("));
    assert!(ui.contains("id=\"btn-toggle-all-artifacts\""));
    let del_idx = ui.find("id=\"inspector-delete-btn\"").unwrap();
    let ref_idx = ui.find("id=\"inspector-refresh-btn\"").unwrap();
    let fs_idx = ui.find("id=\"inspector-fullscreen-btn\"").unwrap();
    assert!(del_idx < ref_idx && ref_idx < fs_idx);
    assert!(!ui.contains("prompt("));
    assert!(!ui.contains("confirm("));

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    let clock = crate::traits::SystemClock::new();
    use crate::traits::Clock;
    let now_iso = clock.now_iso8601();

    crate::queue::TaskQueue::create_task(
        &index_path,
        active_dir,
        crate::queue::NewTaskParams {
            slug: "review-test",
            title: Some("Review Test"),
            description: None,
            priority: Some("HIGH"),
            now_iso: &now_iso,
            initial_status: Some(crate::model::TaskStatus::ReviewDone),
            paused: Some(true),
            blocked_by: None,
            mode: None,
        },
    )
    .expect("create T1");

    let t1_dir = active_dir.join("T1-review-test");
    let status_log_path = t1_dir.join("status.log");
    let mut sl = crate::status_log::StatusLog::load_from_file(&status_log_path).unwrap_or_default();
    for sk in [
        crate::model::StageKind::Task,
        crate::model::StageKind::Requirement,
        crate::model::StageKind::Design,
        crate::model::StageKind::Implement,
        crate::model::StageKind::Verify,
        crate::model::StageKind::Review,
    ] {
        sl.set_stage_status(sk, "complete", Some("pass"), None, Some(&now_iso));
    }
    sl.save_to_file(&status_log_path).unwrap();

    // 1. Reject review with rollback to implement
    let req_reject = HttpRequest {
            method: HttpMethod::Post,
            path: "/api/tasks/T1/verdict".to_string(),
            query: None,
            headers: browser_headers(),
            body: br#"{"phase":"review","verdict":"fail","action":"rollback","rollback_to":"implement","reason":"Fix edge case in validation"}"#.to_vec(),
        };
    let resp_reject = HttpServer::handle_request_with_execution_context(
        &req_reject,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp_reject.status, HttpStatus::Ok);

    // Task status should now be QualityGateFail and paused
    let tasks_after_reject = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        tasks_after_reject[0].status,
        crate::model::TaskStatus::QualityGateFail
    );
    assert!(tasks_after_reject[0].paused);

    // status.log should have implement and verify rolled back to pending, and review marked failed
    let sl_after_reject = crate::status_log::StatusLog::load_from_file(&status_log_path).unwrap();
    assert_eq!(
        sl_after_reject.get_stage_status(crate::model::StageKind::Implement),
        "pending"
    );
    assert_eq!(
        sl_after_reject.get_stage_status(crate::model::StageKind::Verify),
        "pending"
    );
    assert_eq!(
        sl_after_reject.get_stage_status(crate::model::StageKind::Review),
        "failed"
    );

    // Commentary should be recorded for next agent run
    let comms = db.query_commentary("T1").unwrap();
    assert_eq!(comms.len(), 1);
    assert!(comms[0].commentary.contains("Fix edge case in validation"));

    // 2. Approve review with promote action -> moves to Completed and completes git-commit
    let req_approve = HttpRequest {
            method: HttpMethod::Post,
            path: "/api/tasks/T1/verdict".to_string(),
            query: None,
            headers: browser_headers(),
            body: br#"{"phase":"review","verdict":"pass","action":"promote","reason":"Approved by operator"}"#.to_vec(),
        };
    let resp_approve =
        HttpServer::handle_request_with_context(&req_approve, Some(&db), Some(active_dir));
    assert_eq!(resp_approve.status, HttpStatus::Ok);

    let tasks_after_approve = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        tasks_after_approve[0].status,
        crate::model::TaskStatus::Completed
    );
    assert_eq!(
        tasks_after_approve[0].status.lifecycle(),
        crate::model::TaskStatus::Completed
    );

    let sl_after_approve = crate::status_log::StatusLog::load_from_file(&status_log_path).unwrap();
    assert_eq!(
        sl_after_approve.get_stage_status(crate::model::StageKind::Review),
        "complete"
    );
    assert_eq!(
        sl_after_approve.get_stage_status(crate::model::StageKind::Commit),
        "complete"
    );
}

struct ChunkedStreamMock {
    chunks: Vec<Vec<u8>>,
    chunk_idx: usize,
    byte_offset: usize,
    written: Vec<u8>,
}

impl ChunkedStreamMock {
    fn new(chunks: Vec<&[u8]>) -> Self {
        Self {
            chunks: chunks.into_iter().map(|c| c.to_vec()).collect(),
            chunk_idx: 0,
            byte_offset: 0,
            written: Vec::new(),
        }
    }
}

impl Read for ChunkedStreamMock {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.chunk_idx < self.chunks.len() {
            let chunk = &self.chunks[self.chunk_idx];
            let remaining = &chunk[self.byte_offset..];
            if remaining.is_empty() {
                self.chunk_idx += 1;
                self.byte_offset = 0;
                continue;
            }
            let to_copy = std::cmp::min(buf.len(), remaining.len());
            buf[..to_copy].copy_from_slice(&remaining[..to_copy]);
            self.byte_offset += to_copy;
            if self.byte_offset >= chunk.len() {
                self.chunk_idx += 1;
                self.byte_offset = 0;
            }
            return Ok(to_copy);
        }
        Ok(0)
    }
}

impl Write for ChunkedStreamMock {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.written.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn test_read_fragmented_http_request_get() {
    let mut stream = ChunkedStreamMock::new(vec![
        b"GET /health HTTP/1.1\r\n",
        b"Host: localhost\r\n\r\n",
    ]);

    let req = HttpServer::read_http_request(&mut stream)
        .expect("read_http_request succeeded")
        .expect("request parsed");
    assert_eq!(req.method, HttpMethod::Get);
    assert_eq!(req.path, "/health");

    // Also test through serve_stream
    let mut serve_stream_mock = ChunkedStreamMock::new(vec![
        b"GET /health HTTP/1.1\r\n",
        b"Host: localhost\r\n\r\n",
    ]);
    HttpServer::serve_stream(&mut serve_stream_mock).expect("serve_stream succeeded");
    let resp_str = String::from_utf8_lossy(&serve_stream_mock.written);
    assert!(resp_str.starts_with("HTTP/1.1 200 OK"));
}

#[test]
fn test_read_fragmented_http_request_post() {
    let body = b"{\"slug\":\"task-xyz\"}";
    let headers = format!(
        "POST /api/tasks HTTP/1.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut stream = ChunkedStreamMock::new(vec![
        &headers.as_bytes()[..15],
        &headers.as_bytes()[15..35],
        &headers.as_bytes()[35..],
        b"{\"slug\":",
        b"\"task-xyz\"}",
    ]);

    let req = HttpServer::read_http_request(&mut stream)
        .expect("read_http_request succeeded")
        .expect("request parsed");
    assert_eq!(req.method, HttpMethod::Post);
    assert_eq!(req.path, "/api/tasks");
    assert_eq!(req.body, body);
}

#[test]
fn test_read_http_request_rejects_conflicting_content_lengths_in_either_order() {
    for (first, second) in [(2, 12), (12, 2)] {
        let raw = format!(
                "POST /api/tasks HTTP/1.1\r\nContent-Length: {first}\r\nContent-Length: {second}\r\n\r\n{{\"slug\":\"x\"}}"
            );
        let mut stream = Cursor::new(raw.into_bytes());
        let error = HttpServer::read_http_request(&mut stream).unwrap_err();
        assert!(error.to_string().contains("Conflicting Content-Length"));
    }
}

#[test]
fn test_read_http_request_rejects_transfer_encoding_before_reading_body() {
    let body = b"4\r\n{}\r\n0\r\n\r\n";
    let header_cases: [&[u8]; 3] = [
            b"POST /api/tasks HTTP/1.1\r\nTransfer-Encoding: chunked\r\nContent-Length: 999999999999\r\n\r\n",
            b"POST /api/tasks HTTP/1.1\r\nTransfer-Encoding chunked\r\n\r\n",
            b"POST /api/tasks HTTP/1.1\r\nTransfer-Encoding chunked: malformed\r\n\r\n",
        ];
    for headers in header_cases {
        let mut stream = ChunkedStreamMock::new(vec![headers, body]);

        let error = HttpServer::read_http_request(&mut stream).unwrap_err();

        assert!(error.to_string().contains("Transfer-Encoding"));
        assert_eq!(stream.chunk_idx, 1, "reader consumed bytes after headers");
        assert_eq!(stream.byte_offset, 0);
    }
}

#[test]
fn test_read_http_request_accepts_equal_lengths_and_rejects_invalid_values() {
    let mut zero = Cursor::new(b"POST /api/tasks HTTP/1.1\r\nContent-Length: 0\r\n\r\n".to_vec());
    let request = HttpServer::read_http_request(&mut zero).unwrap().unwrap();
    assert!(request.body.is_empty());

    let mut equal = Cursor::new(
        b"POST /api/tasks HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 02\r\n\r\n{}".to_vec(),
    );
    let request = HttpServer::read_http_request(&mut equal).unwrap().unwrap();
    assert_eq!(request.body, b"{}");

    for value in ["", "invalid", "+2", "184467440737095516160"] {
        let raw = format!("POST /api/tasks HTTP/1.1\r\nContent-Length: {value}\r\n\r\n");
        let mut stream = Cursor::new(raw.into_bytes());
        let error = HttpServer::read_http_request(&mut stream).unwrap_err();
        assert!(error.to_string().contains("Content-Length"));
    }
}

#[test]
fn test_conflicting_content_lengths_are_rejected_before_task_creation() {
    let body = "{\"slug\":\"framing-conflict\"} ";
    let shorter = body.trim_end().len();
    let full = body.len();

    for (first, second) in [(shorter, full), (full, shorter)] {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.json");
        std::fs::write(&index, "[]").unwrap();
        let db = crate::db::SqliteStore::open_in_memory().unwrap();
        let raw = format!(
                "POST /api/tasks HTTP/1.1\r\nHost: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length: {first}\r\nContent-Length: {second}\r\n\r\n{body}"
            );
        let raw_len = raw.len();
        let mut stream = Cursor::new(raw.into_bytes());

        HttpServer::serve_stream_with_context(&mut stream, Some(&db), Some(dir.path())).unwrap();

        let response = String::from_utf8(stream.into_inner()[raw_len..].to_vec()).unwrap();
        assert!(response.starts_with("HTTP/1.1 400 Bad Request\r\n"));
        assert_eq!(std::fs::read(&index).unwrap(), b"[]");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(db.query_tasks().unwrap().is_empty());
    }
}

