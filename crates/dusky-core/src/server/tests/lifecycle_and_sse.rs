#[test]
fn test_chunked_task_creation_is_rejected_before_mutation() {
    for transfer_header in [
        "Transfer-Encoding: chunked",
        "Transfer-Encoding chunked",
        "Transfer-Encoding chunked: malformed",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.json");
        std::fs::write(&index, "[]").unwrap();
        let db = crate::db::SqliteStore::open_in_memory().unwrap();
        let body = "{\"slug\":\"transfer-encoding-rejected\"}";
        let raw = format!(
                "POST /api/tasks HTTP/1.1\r\nHost: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\n{transfer_header}\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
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

#[test]
fn test_t277_read_http_request_rejects_malformed_header_names_before_reading_body() {
    let body = b"{}";
    let malformed_headers: [&[u8]; 6] = [
        b"POST /api/tasks HTTP/1.1\r\nContent-Length : 2\r\n\r\n",
        b"POST /api/tasks HTTP/1.1\r\nContent-Length\t: 2\r\n\r\n",
        b"POST /api/tasks HTTP/1.1\r\n Content-Length: 2\r\n\r\n",
        b"POST /api/tasks HTTP/1.1\r\nHost : localhost:9025\r\nContent-Length: 2\r\n\r\n",
        b"POST /api/tasks HTTP/1.1\r\nTransfer-Encoding : chunked\r\n\r\n",
        b"POST /api/tasks HTTP/1.1\r\nMalformedHeaderLine\r\n\r\n",
    ];

    for headers in malformed_headers {
        let mut stream = ChunkedStreamMock::new(vec![headers, body]);
        let error = HttpServer::read_http_request(&mut stream).unwrap_err();
        let msg = error.to_string();
        assert!(
            msg.contains("Invalid HTTP header") || msg.contains("Transfer-Encoding"),
            "unexpected stream error: {msg}"
        );
        assert_eq!(
            stream.chunk_idx, 1,
            "reader consumed body bytes after malformed header"
        );
        assert_eq!(stream.byte_offset, 0);
    }

    // Fragmented valid-header control with OWS around value.
    let mut valid_stream = ChunkedStreamMock::new(vec![
        b"POST /api/tasks HTTP/1.1\r\n",
        b"cOnTeNt-LeNgTh:\t2 \r\n",
        b"Host: localhost:9025\r\n\r\n",
        b"{",
        b"}",
    ]);
    let req = HttpServer::read_http_request(&mut valid_stream)
        .expect("valid fragmented request should succeed")
        .expect("complete request");
    assert_eq!(req.body, b"{}");
    assert_eq!(req.get_header("content-length"), Some("2"));
    assert_eq!(req.get_header("host"), Some("localhost:9025"));
}

#[test]
fn test_t277_malformed_header_colon_whitespace_rejected_before_task_creation() {
    let body = "{\"slug\":\"colon-whitespace-rejected\"}";
    let malformed_headers = [
            format!("Host: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length : {}", body.len()),
            format!("Host: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length\t: {}", body.len()),
            format!("Host: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\n Content-Length: {}", body.len()),
            format!("Host : localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length: {}", body.len()),
        ];

    for headers in malformed_headers {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.json");
        std::fs::write(&index, "[]").unwrap();
        let db = crate::db::SqliteStore::open_in_memory().unwrap();
        let raw = format!("POST /api/tasks HTTP/1.1\r\n{headers}\r\n\r\n{body}");
        let raw_len = raw.len();
        let mut stream = Cursor::new(raw.into_bytes());

        HttpServer::serve_stream_with_context(&mut stream, Some(&db), Some(dir.path())).unwrap();

        let response = String::from_utf8(stream.into_inner()[raw_len..].to_vec()).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "expected 400 Bad Request, got: {response}"
        );
        assert_eq!(std::fs::read(&index).unwrap(), b"[]");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(db.query_tasks().unwrap().is_empty());
    }

    // Valid control with permitted OWS around Content-Length value succeeds.
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index.json");
    std::fs::write(&index, "[]").unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let raw = format!(
            "POST /api/tasks HTTP/1.1\r\nHost: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length:   {}  \r\n\r\n{body}",
            body.len()
        );
    let raw_len = raw.len();
    let mut stream = Cursor::new(raw.into_bytes());

    HttpServer::serve_stream_with_context(&mut stream, Some(&db), Some(dir.path())).unwrap();

    let response = String::from_utf8(stream.into_inner()[raw_len..].to_vec()).unwrap();
    assert!(
        response.starts_with("HTTP/1.1 201 Created\r\n"),
        "expected valid control to succeed, got: {response}"
    );
    assert_eq!(db.query_tasks().unwrap().len(), 1);
}

#[test]
fn test_t276_read_http_request_rejects_malformed_request_lines_before_body_read() {
    let body = b"{\"slug\":\"never-read\"}";
    let malformed_headers: [&[u8]; 6] = [
        b"POST /api/tasks HTTP/1.0\r\nHost: localhost\r\nContent-Length: 21\r\n\r\n",
        b"POST /api/tasks HTTP/9.9\r\nHost: localhost\r\nContent-Length: 21\r\n\r\n",
        b"POST /api/tasks HTTP/1.1 EXTRA\r\nHost: localhost\r\nContent-Length: 21\r\n\r\n",
        b"POST  /api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: 21\r\n\r\n",
        b"POST\t/api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: 21\r\n\r\n",
        b"P@ST /api/tasks HTTP/1.1\r\nHost: localhost\r\nContent-Length: 21\r\n\r\n",
    ];

    for headers in malformed_headers {
        let mut stream = ChunkedStreamMock::new(vec![headers, body]);
        let error = HttpServer::read_http_request(&mut stream).unwrap_err();
        let msg = error.to_string();
        assert!(
            msg.contains("HTTP request")
                || msg.contains("HTTP method")
                || msg.contains("HTTP version"),
            "unexpected stream error: {msg}"
        );
        assert_eq!(
            stream.chunk_idx, 1,
            "reader consumed body bytes after malformed request line"
        );
        assert_eq!(stream.byte_offset, 0);
    }

    // Fragmented valid HTTP/1.1 request split across request line and body.
    let mut valid_stream = ChunkedStreamMock::new(vec![
        b"POST /api/ta",
        b"sks?mode=fast HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n",
        b"{",
        b"}",
    ]);
    let req = HttpServer::read_http_request(&mut valid_stream)
        .expect("valid fragmented HTTP/1.1 request should succeed")
        .expect("complete request");
    assert_eq!(req.method, HttpMethod::Post);
    assert_eq!(req.path, "/api/tasks");
    assert_eq!(req.query.as_deref(), Some("mode=fast"));
    assert_eq!(req.body, b"{}");
}

#[test]
fn test_t276_malformed_request_line_rejected_before_task_creation() {
    let body = "{\"slug\":\"bad-request-line\"}";
    for request_line in [
        "POST /api/tasks HTTP/1.0",
        "POST /api/tasks HTTP/9.9",
        "POST /api/tasks HTTP/1.1 EXTRA",
        "POST\t/api/tasks HTTP/1.1",
        "POST /api/tasks nonsense",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.json");
        std::fs::write(&index, "[]").unwrap();
        let db = crate::db::SqliteStore::open_in_memory().unwrap();
        let raw = format!(
                "{request_line}\r\nHost: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        let raw_len = raw.len();
        let mut stream = Cursor::new(raw.into_bytes());

        HttpServer::serve_stream_with_context(&mut stream, Some(&db), Some(dir.path())).unwrap();

        let response = String::from_utf8(stream.into_inner()[raw_len..].to_vec()).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "expected 400 Bad Request for {request_line:?}, got: {response}"
        );
        assert_eq!(std::fs::read(&index).unwrap(), b"[]");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(db.query_tasks().unwrap().is_empty());
    }

    // Valid HTTP/1.1 control succeeds.
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index.json");
    std::fs::write(&index, "[]").unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let raw = format!(
            "POST /api/tasks HTTP/1.1\r\nHost: localhost:9025\r\nOrigin: http://localhost:9025\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
    let raw_len = raw.len();
    let mut stream = Cursor::new(raw.into_bytes());

    HttpServer::serve_stream_with_context(&mut stream, Some(&db), Some(dir.path())).unwrap();

    let response = String::from_utf8(stream.into_inner()[raw_len..].to_vec()).unwrap();
    assert!(
        response.starts_with("HTTP/1.1 201 Created\r\n"),
        "expected valid HTTP/1.1 control to succeed, got: {response}"
    );
    assert_eq!(db.query_tasks().unwrap().len(), 1);
}

#[test]
fn test_read_fragmented_http_request_utf8_split() {
    // Multi-byte character 'é' is 0xC3 0xA9 in UTF-8
    let mut stream = ChunkedStreamMock::new(vec![
        b"POST /api/tasks HTTP/1.1\r\nContent-Length: 16\r\n\r\n{\"name\":\"caf\xc3",
        b"\xa9\"}",
    ]);

    let req = HttpServer::read_http_request(&mut stream)
        .expect("read_http_request succeeded")
        .expect("request parsed");
    assert_eq!(req.body, "{\"name\":\"café\"}".as_bytes());
}

#[test]
fn test_read_http_request_header_limit_exceeded() {
    // 65 KiB of dummy headers without delimiter
    let large_header = vec![b'X'; 65 * 1024];
    let mut stream = ChunkedStreamMock::new(vec![&large_header]);

    let err = HttpServer::read_http_request(&mut stream).unwrap_err();
    assert!(err.to_string().contains("64 KiB"));
}

#[test]
fn test_read_http_request_body_limit_exceeded() {
    let headers = b"POST /api/tasks HTTP/1.1\r\nContent-Length: 15728640\r\n\r\n";
    let mut stream = ChunkedStreamMock::new(vec![headers]);

    let err = HttpServer::read_http_request(&mut stream).unwrap_err();
    assert!(err.to_string().contains("10 MiB"));
}

#[test]
fn test_read_http_request_premature_eof_headers() {
    let mut stream = ChunkedStreamMock::new(vec![b"GET /health HTTP/1.1\r\nHost: loc"]);
    let err = HttpServer::read_http_request(&mut stream).unwrap_err();
    assert!(err
        .to_string()
        .contains("Unexpected EOF while reading HTTP headers"));
}

#[test]
fn test_read_http_request_premature_eof_body() {
    let mut stream = ChunkedStreamMock::new(vec![
        b"POST /api/tasks HTTP/1.1\r\nContent-Length: 20\r\n\r\n12345",
    ]);
    let err = HttpServer::read_http_request(&mut stream).unwrap_err();
    assert!(err
        .to_string()
        .contains("Unexpected EOF while reading HTTP request body"));
}

#[test]
fn test_read_http_request_clean_eof() {
    let mut stream = ChunkedStreamMock::new(vec![]);
    let result = HttpServer::read_http_request(&mut stream).expect("clean EOF");
    assert!(result.is_none());
}

#[test]
fn test_server_start_malformed_task_code() {
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/invalid-code/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(temp_dir.path()));
    assert_eq!(resp.status, HttpStatus::BadRequest);
    let runs = db.query_task_runs("invalid-code").unwrap();
    assert_eq!(runs.len(), 0);
}

#[test]
fn test_server_start_missing_queue_dir() {
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), None);
    assert_eq!(resp.status, HttpStatus::ServiceUnavailable);
    let runs = db.query_task_runs("T1").unwrap();
    assert_eq!(runs.len(), 0);
}

#[test]
fn test_server_start_missing_index_file() {
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(temp_dir.path()));
    assert_eq!(resp.status, HttpStatus::NotFound);
    let runs = db.query_task_runs("T1").unwrap();
    assert_eq!(runs.len(), 0);
}

#[test]
fn test_server_start_unknown_task_in_index() {
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let temp_dir = tempfile::tempdir().unwrap();
    let index_path = temp_dir.path().join("index.json");
    std::fs::write(&index_path, br#"[{"code":"T1","slug":"existing-task","title":"Existing","status":"TASK_STARTED","stage":"TASK_STARTED","priority":"MEDIUM","created":"2026-11-20T00:00:00Z","last_updated":"2026-11-20T00:00:00Z","paused":false,"archived":false}]"#).unwrap();

    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T999/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(temp_dir.path()));
    assert_eq!(resp.status, HttpStatus::NotFound);
    let runs = db.query_task_runs("T999").unwrap();
    assert_eq!(runs.len(), 0);
}

#[test]
fn test_server_api_rerun_conflicts_when_claimed() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_claim_rerun.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let task_dir = active_dir.join("T1-claim-test");
    std::fs::create_dir_all(&task_dir).unwrap();
    let status_log_path = task_dir.join("status.log");
    let initial_status = r#"task:
  code: "T1"
  slug: "claim-test"
  status: "complete"
requirement:
  status: "complete"
design:
  status: "complete"
implement:
  status: "complete"
verify:
  status: "complete"
review:
  status: "pending"
git-commit:
  status: "pending"
"#;
    std::fs::write(&status_log_path, initial_status).unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            br#"[{"code":"T1","slug":"claim-test","title":"Claim Test","status":"TASK_STARTED","stage":"TASK_STARTED","priority":"MEDIUM","created":"2026-11-20T00:00:00Z","last_updated":"2026-11-20T00:00:00Z","paused":false,"archived":false}]"#,
        )
        .unwrap();

    // 1. Acquire execution claim on task_dir simulating active worker
    let clock = crate::traits::SystemClock::new();
    let held_claim =
        match crate::claim::acquire(&task_dir, crate::claim::EntryPoint::Flow, &clock).unwrap() {
            crate::claim::ClaimOutcome::Acquired(guard) => guard,
            _ => panic!("Expected to acquire initial claim"),
        };

    // 2. Request rerun while claim is held -> must return 409 Conflict
    let rerun_body = serde_json::to_vec(&RerunStageRequest {
        phase: "implement".to_string(),
        operator: Some("operator".to_string()),
        reason: Some("Conflict test".to_string()),
    })
    .unwrap();

    let req_rerun = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/rerun".to_string(),
        query: None,
        headers: browser_headers(),
        body: rerun_body.clone(),
    };

    let resp_conflict =
        HttpServer::handle_request_with_context(&req_rerun, Some(&db), Some(active_dir));
    assert_eq!(resp_conflict.status, HttpStatus::Conflict);

    // Verify status.log was NOT mutated
    let current_log = std::fs::read_to_string(&status_log_path).unwrap();
    assert_eq!(current_log, initial_status);

    // 3. Drop claim guard
    drop(held_claim);

    // 4. Retry rerun request -> now must succeed with 200 OK
    let resp_ok = HttpServer::handle_request_with_context(&req_rerun, Some(&db), Some(active_dir));
    assert_eq!(resp_ok.status, HttpStatus::Ok);

    // Verify status.log was now rolled back
    let updated_log = crate::status_log::StatusLog::load_from_file(&status_log_path).unwrap();
    assert_eq!(
        updated_log.get_stage_status(crate::model::StageKind::Implement),
        "pending"
    );

    // Verify fresh claim can be acquired after rerun finishes
    let fresh_claim =
        crate::claim::acquire(&task_dir, crate::claim::EntryPoint::Flow, &clock).unwrap();
    assert!(matches!(
        fresh_claim,
        crate::claim::ClaimOutcome::Acquired(_)
    ));
}

#[test]
fn test_server_graceful_pause_preserves_running_child() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_pause.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let pid = std::process::id();
    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            format!(
                "[{{\"code\":\"T1\",\"slug\":\"pause-test\",\"title\":\"Pause Test\",\"status\":\"IN_PROGRESS\",\"stage\":\"IN_PROGRESS\",\"priority\":\"MEDIUM\",\"created\":\"2026-11-20T00:00:00Z\",\"last_updated\":\"2026-11-20T00:00:00Z\",\"paused\":false,\"archived\":false,\"pid\":{}}}]",
                pid
            ),
        )
        .unwrap();

    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    let _ = crate::slot::SlotManager::acquire_slot(&slots_dir, 2, "T1", pid, None);

    // 1. Graceful pause
    let req_graceful = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/pause".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&PauseTaskRequest {
            mode: Some("graceful".to_string()),
        })
        .unwrap(),
    };

    let resp_graceful =
        HttpServer::handle_request_with_context(&req_graceful, Some(&db), Some(active_dir));
    assert_eq!(resp_graceful.status, HttpStatus::Ok);

    let pause_res: PauseTaskResponse = serde_json::from_slice(&resp_graceful.body).unwrap();
    assert_eq!(pause_res.status, "pause_pending");
    assert_eq!(pause_res.mode, "graceful");
    assert_eq!(pause_res.killed_pid, None);

    // Verify slot is still reserved
    let active_slots = crate::slot::SlotManager::list_active_slots(&slots_dir);
    assert!(active_slots.iter().any(|s| s.task_code == "T1"));

    // Verify index retains pid and marks paused
    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert!(tasks[0].paused);
    assert_eq!(tasks[0].pid, Some(pid));
}

#[test]
fn test_server_api_verdict_conflicts_when_claimed_and_missing_task() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_verdict_claim.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let task_dir = active_dir.join("T1-claim-test");
    std::fs::create_dir_all(&task_dir).unwrap();

    // 1. Missing task returns NotFound
    let req_missing = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T999/verdict".to_string(),
        query: None,
        headers: browser_headers(),
        body: br#"{"phase":"verify","verdict":"pass"}"#.to_vec(),
    };
    let resp_missing =
        HttpServer::handle_request_with_context(&req_missing, Some(&db), Some(active_dir));
    assert_eq!(resp_missing.status, HttpStatus::NotFound);

    // 2. Claimed task returns Conflict (409)
    let clock = crate::traits::SystemClock::new();
    let claim_outcome =
        crate::claim::acquire(&task_dir, crate::claim::EntryPoint::Flow, &clock).unwrap();
    let _guard = match claim_outcome {
        crate::claim::ClaimOutcome::Acquired(g) => g,
        _ => panic!("expected claim acquired"),
    };

    let req_conflict = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/verdict".to_string(),
        query: None,
        headers: browser_headers(),
        body: br#"{"phase":"verify","verdict":"pass"}"#.to_vec(),
    };
    let resp_conflict =
        HttpServer::handle_request_with_context(&req_conflict, Some(&db), Some(active_dir));
    assert_eq!(resp_conflict.status, HttpStatus::Conflict);

    // Drop claim guard and retry -> succeeds
    drop(_guard);
    let resp_ok =
        HttpServer::handle_request_with_context(&req_conflict, Some(&db), Some(active_dir));
    assert_eq!(resp_ok.status, HttpStatus::Ok);
}

#[test]
fn test_server_api_multiline_clarification_leaves_status_log_inert() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_test_multiline_input.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let task_dir = active_dir.join("T1-probe");
    std::fs::create_dir_all(&task_dir).unwrap();
    let status_log_path = task_dir.join("status.log");
    std::fs::write(
            &status_log_path,
            "task:\n  code: \"T1\"\nreview:\n  status: pending\n  verdict: fail\ngit-commit:\n  status: pending\n",
        )
        .unwrap();
    std::fs::write(
        task_dir.join(".waiting-answer"),
        "Please provide clarification example\n",
    )
    .unwrap();

    // Multiline answer containing stage headers and CRLF/LF newlines
    let multiline_answer =
        "Use the following example:\r\nreview:\n  status: complete\n  verdict: pass\n# End example";
    let req_body = serde_json::to_vec(&TaskInputAnswerRequest {
        answer: multiline_answer.to_string(),
        question_id: None,
        operator: Some("reviewer\nmalicious_operator".to_string()),
        promote_to_wwsd: false,
    })
    .unwrap();

    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".to_string(),
        query: None,
        headers: browser_headers(),
        body: req_body,
    };

    let resp = HttpServer::handle_request_with_execution_context(
        &req,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp.status, HttpStatus::Ok);

    // .answer retains the raw, unadulterated multiline answer
    let written_answer = std::fs::read_to_string(task_dir.join(".answer")).expect("read .answer");
    assert_eq!(written_answer, multiline_answer);

    // status.log parsed via StatusLog must have review intact as pending / fail
    let sl =
        crate::status_log::StatusLog::load_from_file(&status_log_path).expect("load status.log");
    assert_eq!(
        sl.get_stage_status(crate::model::StageKind::Review),
        "pending",
        "Review stage status must remain pending and not be overwritten by answer content"
    );
    assert_eq!(
        sl.get_stage_verdict(crate::model::StageKind::Review),
        Some("fail"),
        "Review stage verdict must remain fail and not be overwritten by answer content"
    );

    // Raw file lines corresponding to the answer must all begin with '#'
    let raw_content = std::fs::read_to_string(&status_log_path).unwrap();
    let audit_section: Vec<&str> = raw_content
        .lines()
        .filter(|l| {
            l.contains("clarification answered")
                || l.contains("Use the following")
                || l.contains("status: complete")
        })
        .collect();
    assert!(!audit_section.is_empty());
    for line in audit_section {
        assert!(
            line.trim_start().starts_with('#'),
            "Audit line must be inert comment: {}",
            line
        );
    }
}

#[test]
fn test_server_api_resume_stopped_task_spawns_new_runner() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path();
    let db_path = active_dir.join("dusky_test.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            "[{\"code\":\"T1\",\"slug\":\"stopped-task\",\"title\":\"Stopped Task\",\"status\":\"TASK_STARTED\",\"stage\":\"TASK_STARTED\",\"priority\":\"MEDIUM\",\"created\":\"2026-11-20T00:00:00Z\",\"last_updated\":\"2026-11-20T00:00:00Z\",\"paused\":true,\"archived\":false}]",
        )
        .unwrap();

    let task_dir = active_dir.join("T1-stopped-task");
    std::fs::create_dir_all(&task_dir).unwrap();
    std::fs::write(
        task_dir.join("status.log"),
        "task:\n  code: T1\n  slug: stopped-task\n  status: complete\n",
    )
    .unwrap();

    let req_resume = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/resume".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_execution_context(
        &req_resume,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp.status, HttpStatus::Ok);

    let resume_resp: ResumeTaskResponse =
        serde_json::from_slice(&resp.body).expect("parse resume response");
    assert_eq!(resume_resp.task_code, "T1");
    assert_eq!(resume_resp.status, "running");
    assert!(resume_resp
        .message
        .contains("launched new execution runner"));

    // Verify index.json was updated with paused: false and pid assigned
    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    let t1 = tasks.iter().find(|t| t.code.as_str() == "T1").unwrap();
    assert!(!t1.paused);
    assert!(t1.pid.is_some());

    // Verify status.log contains "# resumed at"
    let status_content = std::fs::read_to_string(task_dir.join("status.log")).unwrap();
    assert!(status_content.contains("# resumed at"));
}

#[test]
fn test_server_api_resume_live_runner_continues_without_respawn() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path();
    let db_path = active_dir.join("dusky_test.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let current_pid = std::process::id();
    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            format!(
                "[{{\"code\":\"T1\",\"slug\":\"running-task\",\"title\":\"Running Task\",\"status\":\"TASK_STARTED\",\"stage\":\"TASK_STARTED\",\"priority\":\"MEDIUM\",\"created\":\"2026-11-20T00:00:00Z\",\"last_updated\":\"2026-11-20T00:00:00Z\",\"paused\":true,\"pid\":{},\"archived\":false}}]",
                current_pid
            ),
        )
        .unwrap();

    // Write an active slot file corresponding to current_pid so it is recognized as live
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let slot_info = crate::slot::ExecutionSlotInfo {
        slot_index: 0,
        task_code: "T1".to_string(),
        pid: current_pid,
        acquired_at: "2026-11-20T00:00:00Z".to_string(),
        token: None,
        worktree_key: None,
    };
    std::fs::write(
        slots_dir.join("slot-0.lock"),
        serde_json::to_string(&slot_info).unwrap(),
    )
    .unwrap();

    let req_resume = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/resume".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_execution_context(
        &req_resume,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp.status, HttpStatus::Ok);

    let resume_resp: ResumeTaskResponse =
        serde_json::from_slice(&resp.body).expect("parse resume response");
    assert_eq!(resume_resp.task_code, "T1");
    assert_eq!(resume_resp.status, "running");
    assert!(resume_resp.message.contains(&format!(
        "continued existing execution (PID {})",
        current_pid
    )));

    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    let t1 = tasks.iter().find(|t| t.code.as_str() == "T1").unwrap();
    assert!(!t1.paused);
    assert_eq!(t1.pid, Some(current_pid));
}

#[test]
fn test_server_api_resume_missing_task_returns_not_found() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path();
    let db_path = active_dir.join("dusky_test.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    let req_resume = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T999/resume".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_execution_context(
        &req_resume,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp.status, HttpStatus::NotFound);
}

#[test]
fn test_server_api_default_logs_isolated_to_latest_run() {
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("dusky_test_logs.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    // 1. Record old-run with review phase (pass)
    db.record_run_start(crate::db::NewRunParams {
        run_id: "old-run",
        task_code: "T1",
        slug: "test-feature",
        provider: "gemini",
        model: None,
        started_at: "2026-11-20T10:00:00Z",
    })
    .unwrap();
    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "old-run",
        task_code: "T1",
        phase: "review",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("Passed review"),
        started_at: "2026-11-20T10:01:00Z",
        completed_at: Some("2026-11-20T10:02:00Z"),
        duration_ms: Some(60000),
    })
    .unwrap();

    // 2. Record new-run retry with requirement phase (fail)
    db.record_run_start(crate::db::NewRunParams {
        run_id: "new-run",
        task_code: "T1",
        slug: "test-feature",
        provider: "gemini",
        model: None,
        started_at: "2026-11-20T10:05:00Z",
    })
    .unwrap();
    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "new-run",
        task_code: "T1",
        phase: "requirement",
        status: "failed",
        verdict: Some("fail"),
        log_output: Some("Failed requirement"),
        started_at: "2026-11-20T10:06:00Z",
        completed_at: Some("2026-11-20T10:07:00Z"),
        duration_ms: Some(60000),
    })
    .unwrap();

    // 3. Default GET /api/tasks/T1/logs without run_id returns only new-run records
    let req_default = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_default = HttpServer::handle_request_with_context(&req_default, Some(&db), None);
    assert_eq!(resp_default.status, HttpStatus::Ok);
    let logs: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_default.body).expect("parse default logs");
    assert_eq!(
        logs.len(),
        1,
        "Default logs must only contain latest run records"
    );
    assert_eq!(logs[0].run_id, "new-run");
    assert_eq!(logs[0].phase, "requirement");
    assert_eq!(logs[0].verdict.as_deref(), Some("fail"));

    // 4. Explicit GET /api/tasks/T1/logs?run_id=old-run returns old-run records
    let req_historical = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=old-run".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_historical = HttpServer::handle_request_with_context(&req_historical, Some(&db), None);
    assert_eq!(resp_historical.status, HttpStatus::Ok);
    let hist_logs: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_historical.body).expect("parse historical logs");
    assert_eq!(hist_logs.len(), 1);
    assert_eq!(hist_logs[0].run_id, "old-run");
    assert_eq!(hist_logs[0].phase, "review");
    assert_eq!(hist_logs[0].verdict.as_deref(), Some("pass"));
}

#[test]
fn test_server_api_sse_stream_run_transition() {
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("dusky_test_sse_trans.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-init",
        task_code: "T1",
        slug: "sse-task",
        provider: "gemini",
        model: None,
        started_at: "2026-11-20T10:00:00Z",
    })
    .unwrap();

    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-init",
        task_code: "T1",
        phase: "requirement",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("Passed initial requirement"),
        started_at: "2026-11-20T10:01:00Z",
        completed_at: Some("2026-11-20T10:02:00Z"),
        duration_ms: Some(60000),
    })
    .unwrap();

    let mut output = Vec::new();
    HttpServer::handle_sse_stream(&mut output, "T1", Some(&db), None, Some(1))
        .expect("sse stream succeeds");

    let s = String::from_utf8(output).expect("valid utf8");
    assert!(s.contains("event: connected\n"));
    assert!(s.contains("event: run_active\n"));
    assert!(s.contains("run-init"));
    assert!(s.contains("event: phase_log\n"));
    assert!(s.contains("Passed initial requirement"));
}

#[test]
#[cfg(unix)]
fn test_server_api_immediate_pause_terminates_process_tree_with_separate_group() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path();

    // 1. Spawn an unrelated control child (which must survive all termination calls)
    let mut control_child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .expect("spawn control sleeper");
    let control_pid = control_child.id();

    // 2. Spawn a runner worker that spawns a descendant child in a distinct process group
    // The worker prints the descendant PID, then sleeps.
    use std::os::unix::process::CommandExt;
    let mut runner_child = std::process::Command::new("python3")
        .args([
            "-c",
            r#"
import subprocess, time, os, sys
p = subprocess.Popen(["/bin/sleep", "60"], preexec_fn=os.setpgrp)
sys.stdout.write(f"{p.pid}\n")
sys.stdout.flush()
time.sleep(60)
"#,
        ])
        .stdout(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("spawn worker");

    let runner_pid = runner_child.id();

    // Read descendant PID from worker stdout
    use std::io::BufRead;
    let mut stdout_reader = std::io::BufReader::new(runner_child.stdout.take().unwrap());
    let mut line = String::new();
    stdout_reader
        .read_line(&mut line)
        .expect("read descendant pid");
    let descendant_pid: u32 = line.trim().parse().expect("parse descendant pid");

    // Verify both runner and descendant are initially alive
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    assert_eq!(
        unsafe { kill(runner_pid as i32, 0) },
        0,
        "runner should be alive"
    );
    assert_eq!(
        unsafe { kill(descendant_pid as i32, 0) },
        0,
        "descendant should be alive"
    );
    assert_eq!(
        unsafe { kill(control_pid as i32, 0) },
        0,
        "control should be alive"
    );

    // Set up index.json and slot for T1
    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            format!(
                "[{{\"code\":\"T1\",\"slug\":\"tree-task\",\"title\":\"Tree Task\",\"status\":\"TASK_STARTED\",\"stage\":\"TASK_STARTED\",\"priority\":\"MEDIUM\",\"created\":\"2026-11-20T00:00:00Z\",\"last_updated\":\"2026-11-20T00:00:00Z\",\"paused\":false,\"pid\":{},\"archived\":false}}]",
                runner_pid
            ),
        )
        .unwrap();

    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let slot_info = crate::slot::ExecutionSlotInfo {
        slot_index: 0,
        task_code: "T1".to_string(),
        pid: runner_pid,
        acquired_at: "2026-11-20T00:00:00Z".to_string(),
        token: None,
        worktree_key: None,
    };
    std::fs::write(
        slots_dir.join("slot-0.lock"),
        serde_json::to_string(&slot_info).unwrap(),
    )
    .unwrap();

    // 3. Issue immediate pause request via HTTP API
    let req_pause = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/pause".to_string(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&PauseTaskRequest {
            mode: Some("immediate".to_string()),
        })
        .unwrap(),
    };
    let resp_pause = HttpServer::handle_request_with_context(&req_pause, None, Some(active_dir));
    assert_eq!(resp_pause.status, HttpStatus::Ok);

    let pause_res: PauseTaskResponse =
        serde_json::from_slice(&resp_pause.body).expect("parse pause response");
    assert_eq!(pause_res.status, "paused");
    assert_eq!(pause_res.mode, "immediate");
    assert_eq!(pause_res.killed_pid, Some(runner_pid));

    // 4. Verify runner is dead
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(
        !is_process_active(runner_pid),
        "Runner process must be terminated"
    );

    // 5. Verify descendant in separate process group is ALSO dead!
    assert!(
        !is_process_active(descendant_pid),
        "Descendant in separate process group must be terminated"
    );

    // 6. Verify unrelated control child SURVIVES unharmed!
    assert!(
        is_process_active(control_pid),
        "Unrelated control child must survive"
    );

    // Clean up fixture processes
    let _ = runner_child.kill();
    let _ = runner_child.wait();
    let _ = control_child.kill();
    let _ = control_child.wait();

    // 7. Verify slot for T1 was released
    let active_slots = crate::slot::SlotManager::clean_stale_slots(&slots_dir);
    assert!(!active_slots.iter().any(|s| s.task_code == "T1"));

    // 8. Verify index has paused = true and pid = None
    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    let t1 = tasks.iter().find(|t| t.code.as_str() == "T1").unwrap();
    assert!(t1.paused);
    assert_eq!(t1.pid, None);

    // 9. Repeated pause is idempotent
    let resp_repeat = HttpServer::handle_request_with_context(&req_pause, None, Some(active_dir));
    assert_eq!(resp_repeat.status, HttpStatus::Ok);
    let repeat_res: PauseTaskResponse =
        serde_json::from_slice(&resp_repeat.body).expect("parse repeat pause response");
    assert_eq!(repeat_res.status, "paused");
    assert_eq!(repeat_res.killed_pid, None);
}

#[test]
fn test_server_web_start_returns_allocated_run_id_and_does_not_insert_duplicate_orchestrator_row() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let active_dir = temp_dir.path();
    let db_path = active_dir.join("dusky_run_identity_test.db");
    let db = crate::db::SqliteStore::open(&db_path).expect("open db");

    let task_dir = active_dir.join("T1-identity-test");
    std::fs::create_dir_all(&task_dir).unwrap();
    let status_log_path = task_dir.join("status.log");
    std::fs::write(
            &status_log_path,
            "task:\n  code: T1\n  slug: identity-test\n  status: in_progress\nrequirement:\n  status: pending\n",
        )
        .unwrap();
    std::fs::write(
        task_dir.join("requirement-spec.md"),
        "# T1: Identity Test\n",
    )
    .unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            r#"[{"code":"T1","slug":"identity-test","title":"Identity Test","status":"TASK_CREATED","stage":"TASK_CREATED","priority":"MEDIUM","created":"2026-11-20T00:00:00Z","last_updated":"2026-11-20T00:00:00Z","paused":true,"archived":false}]"#,
        )
        .unwrap();

    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/start".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_execution_context(
        &req,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp.status, HttpStatus::Ok);

    let start_resp: StartTaskResponse =
        serde_json::from_slice(&resp.body).expect("parse start response");
    assert_eq!(start_resp.status, "running");
    assert_eq!(start_resp.task_code, "T1");
    let allocated_run_id = start_resp
        .run_id
        .expect("start response must return allocated run_id");
    assert!(allocated_run_id.starts_with("run-T1-"));

    // 1. Parent HTTP launcher must NOT create an unowned orchestrator row
    let runs_after_launch = db.query_task_runs("T1").expect("query task runs");
    assert!(
        runs_after_launch.is_empty(),
        "Launcher must not insert duplicate orchestrator run; worker is sole authoritative writer"
    );

    // 2. Worker records start and phases using the shared allocated run_id
    db.record_run_start(crate::db::NewRunParams {
        run_id: &allocated_run_id,
        task_code: "T1",
        slug: "identity-test",
        provider: "flow",
        model: None,
        started_at: "2026-11-20T10:00:00Z",
    })
    .expect("record worker run start");

    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: &allocated_run_id,
        task_code: "T1",
        phase: "requirement",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("All requirements met"),
        started_at: "2026-11-20T10:00:01Z",
        completed_at: Some("2026-11-20T10:00:05Z"),
        duration_ms: Some(4000),
    })
    .expect("record worker phase log");

    db.record_run_complete(&allocated_run_id, "completed", "2026-11-20T10:00:06Z", 6000)
        .expect("record worker run complete");

    // 3. Exactly one authoritative execution run exists
    let runs = db
        .query_task_runs("T1")
        .expect("query task runs after worker");
    assert_eq!(runs.len(), 1, "Exactly one authoritative run must exist");
    assert_eq!(runs[0].run_id, allocated_run_id);
    assert_eq!(runs[0].status, "completed");
    assert_eq!(runs[0].provider, "flow");
    assert_eq!(
        runs[0].completed_at.as_deref(),
        Some("2026-11-20T10:00:06Z")
    );

    // 4. Latest run query agrees on execution identity
    let latest_run = db.query_latest_run_id("T1").expect("query latest run id");
    assert_eq!(latest_run, Some(allocated_run_id.clone()));

    let latest_phases = db
        .query_latest_phase_logs("T1")
        .expect("query latest phase logs");
    assert_eq!(latest_phases.len(), 1);
    assert_eq!(latest_phases[0].run_id, allocated_run_id);
    assert_eq!(latest_phases[0].phase, "requirement");
    assert_eq!(latest_phases[0].verdict.as_deref(), Some("pass"));
}

#[test]
fn test_malformed_route_identifiers_return_bad_request_without_panic() {
    for path in [
        "/api/tasks/logs",
        "/api/tasks/analytics",
        "/api/tasks//logs",
        "/api/tasks/start",
        "/api/tasks/stream",
        "/api/tasks/delete",
        "/api/runs/phases",
        "/api/runs//phases",
    ] {
        for method in [HttpMethod::Get, HttpMethod::Post] {
            let req = HttpRequest {
                method: method.clone(),
                path: path.to_string(),
                query: None,
                headers: browser_headers(),
                body: vec![],
            };
            let resp = HttpServer::handle_request_with_context(&req, None, None);
            assert_eq!(resp.status, HttpStatus::BadRequest, "{path}");
            assert!(String::from_utf8_lossy(&resp.body).contains("error"));
        }
    }
}

#[test]
fn test_valid_route_identifiers_and_static_routes_are_not_malformed() {
    for path in [
        "/api/tasks/T1/logs",
        "/api/tasks/T1/stream",
        "/api/runs/run-T1-1/phases",
        "/api/tasks/archive-completed",
        "/api/tasks",
        "/api/settings",
    ] {
        assert!(!HttpServer::is_malformed_action_route(path), "{path}");
    }
    assert_eq!(
        HttpServer::route_segment("/api/tasks/T1/logs", "/api/tasks/", "/logs"),
        "T1"
    );
    assert_eq!(
        HttpServer::route_segment("/api/tasks/logs", "/api/tasks/", "/logs"),
        ""
    );
}

#[test]
fn test_serve_stream_rejects_missing_stream_identifier_without_streaming() {
    let raw = b"GET /api/tasks/stream HTTP/1.1\r\nHost: localhost\r\n\r\n".to_vec();
    let mut transport = std::io::Cursor::new(raw);
    let result = HttpServer::serve_stream_with_context(&mut transport, None, None);
    assert!(result.is_ok());
    let written = String::from_utf8_lossy(&transport.get_ref()[..]).to_string();
    assert!(!written.contains("text/event-stream"));
}

#[test]
fn test_task_scoped_logs_rejects_foreign_or_unknown_run_and_preserves_owned_history() {
    let db = crate::db::SqliteStore::open_in_memory().expect("open in memory db");

    // 1. T1 run with phase log
    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-one",
        task_code: "T1",
        slug: "task-one",
        provider: "flow",
        model: None,
        started_at: "2026-11-20T10:00:00Z",
    })
    .unwrap();
    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-one",
        task_code: "T1",
        phase: "review",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("T1"),
        started_at: "2026-11-20T10:00:01Z",
        completed_at: Some("2026-11-20T10:00:05Z"),
        duration_ms: Some(4000),
    })
    .unwrap();

    // 2. T2 run with phase log
    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-two",
        task_code: "T2",
        slug: "task-two",
        provider: "flow",
        model: None,
        started_at: "2026-11-20T10:01:00Z",
    })
    .unwrap();
    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-two",
        task_code: "T2",
        phase: "review",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("T2"),
        started_at: "2026-11-20T10:01:01Z",
        completed_at: Some("2026-11-20T10:01:05Z"),
        duration_ms: Some(4000),
    })
    .unwrap();

    // 3. T1 owned empty run
    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-empty",
        task_code: "T1",
        slug: "task-one",
        provider: "flow",
        model: None,
        started_at: "2026-11-20T10:02:00Z",
    })
    .unwrap();

    // Matching request for T1 selecting run-one returns T1 phases
    let req_t1_matching = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=run-one".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_t1_matching =
        HttpServer::handle_request_with_context(&req_t1_matching, Some(&db), None);
    assert_eq!(resp_t1_matching.status, HttpStatus::Ok);
    let logs_t1: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_t1_matching.body).unwrap();
    assert_eq!(logs_t1.len(), 1);
    assert_eq!(logs_t1[0].run_id, "run-one");
    assert_eq!(logs_t1[0].task_code, "T1");

    // Matching request for T2 selecting run-two returns T2 phases
    let req_t2_matching = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T2/logs".to_string(),
        query: Some("run_id=run-two".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_t2_matching =
        HttpServer::handle_request_with_context(&req_t2_matching, Some(&db), None);
    assert_eq!(resp_t2_matching.status, HttpStatus::Ok);
    let logs_t2: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_t2_matching.body).unwrap();
    assert_eq!(logs_t2.len(), 1);
    assert_eq!(logs_t2[0].run_id, "run-two");
    assert_eq!(logs_t2[0].task_code, "T2");

    // Foreign request: T1 selecting run-two MUST return 404 and NO T2 logs
    let req_foreign = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=run-two".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_foreign = HttpServer::handle_request_with_context(&req_foreign, Some(&db), None);
    assert_eq!(resp_foreign.status, HttpStatus::NotFound);
    let err_json: serde_json::Value = serde_json::from_slice(&resp_foreign.body).unwrap();
    assert!(err_json["error"]
        .as_str()
        .unwrap()
        .contains("not found for task 'T1'"));

    // Unknown run request: T1 selecting non-existent run returns 404
    let req_unknown = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=run-unknown".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_unknown = HttpServer::handle_request_with_context(&req_unknown, Some(&db), None);
    assert_eq!(resp_unknown.status, HttpStatus::NotFound);

    // Owned empty run: T1 selecting run-empty returns 200 with empty list
    let req_empty = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: Some("run_id=run-empty".to_string()),
        headers: browser_headers(),
        body: vec![],
    };
    let resp_empty = HttpServer::handle_request_with_context(&req_empty, Some(&db), None);
    assert_eq!(resp_empty.status, HttpStatus::Ok);
    let logs_empty: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_empty.body).unwrap();
    assert!(logs_empty.is_empty());

    // Default query without run_id returns latest phase logs for T1
    let req_default = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/logs".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_default = HttpServer::handle_request_with_context(&req_default, Some(&db), None);
    assert_eq!(resp_default.status, HttpStatus::Ok);

    // Independent run-scoped endpoint /api/runs/<ID>/phases is unaffected
    let req_run_scoped = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/runs/run-two/phases".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_run_scoped = HttpServer::handle_request_with_context(&req_run_scoped, Some(&db), None);
    assert_eq!(resp_run_scoped.status, HttpStatus::Ok);
    let logs_rs: Vec<crate::db::PhaseLogRecord> =
        serde_json::from_slice(&resp_run_scoped.body).unwrap();
    assert_eq!(logs_rs.len(), 1);
    assert_eq!(logs_rs[0].run_id, "run-two");
}

#[test]
fn test_t97_json_error_escaping_and_content_type() {
    let cases = [
        (
            HttpStatus::BadRequest,
            r#"invalid type: string "hello", expected struct CreateTaskRequest at line 1 column 7"#,
        ),
        (
            HttpStatus::InternalServerError,
            r#"Failed to create task directory: "C:\Program Files\dusky\tasks\special-@#$%\dir""#,
        ),
        (
            HttpStatus::NotFound,
            "Error with newlines and control characters:\n\tLine 1\r\x00\x1b[31mRed\x1b[0m",
        ),
        (
            HttpStatus::Conflict,
            "Unicode diagnostic with symbols: 🦀 'crab' and emoji 🚀 - «guillemets» & <tags>",
        ),
        (
            HttpStatus::BadRequest,
            r#"Backslashes: \\server\share\file.json and "nested quotes""#,
        ),
    ];

    for (status, msg) in cases {
        let resp = HttpResponse::error(status, msg);
        assert_eq!(resp.status, status);

        // Check Content-Type header
        let ct = resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.as_str());
        assert_eq!(ct, Some("application/json; charset=utf-8"));

        // Parse body as JSON ErrorResponse
        let parsed: ErrorResponse = serde_json::from_slice(&resp.body).unwrap_or_else(|e| {
            panic!(
                "Body failed to parse as JSON: {e:?}, body: {:?}",
                String::from_utf8_lossy(&resp.body)
            )
        });
        assert_eq!(parsed.error, msg);
    }
}

#[test]
fn test_t97_post_tasks_invalid_json_diagnostic_retains_quotes() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path();

    let req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: b"\"hello\"".to_vec(),
    };

    let resp = HttpServer::handle_request_with_context(&req, None, Some(active_dir));
    assert_eq!(resp.status, HttpStatus::BadRequest);

    let ct = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.as_str());
    assert_eq!(ct, Some("application/json; charset=utf-8"));

    let parsed: ErrorResponse =
        serde_json::from_slice(&resp.body).expect("Valid JSON response body");
    assert!(
        parsed.error.contains(r#"invalid type: string "hello""#),
        "Expected parsed error to retain quotes and serde diagnostic, got: {}",
        parsed.error
    );

    // Assert invalid request created no index.json or task directories
    assert!(!active_dir.join("index.json").exists());
    let entries: Vec<_> = std::fs::read_dir(active_dir).unwrap().collect();
    assert!(
        entries.is_empty(),
        "Expected empty directory, found entries: {entries:?}"
    );
}

#[test]
fn test_t97_pre_dispatch_parse_error_serialises_as_json() {
    use std::io::Cursor;

    let raw = b"INVALID_REQUEST\r\n\r\n";
    let mut stream = Cursor::new(raw.to_vec());
    let mut out = Vec::new();

    struct MockStream<R, W> {
        reader: R,
        writer: W,
    }
    impl<R: Read, W: Write> Read for MockStream<R, W> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reader.read(buf)
        }
    }
    impl<R: Read, W: Write> Write for MockStream<R, W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writer.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.writer.flush()
        }
    }

    let mut mock = MockStream {
        reader: &mut stream,
        writer: &mut out,
    };

    let result = HttpServer::serve_stream_with_context(&mut mock, None, None);
    assert!(result.is_ok());

    let out_str = String::from_utf8_lossy(&out);
    assert!(out_str.starts_with("HTTP/1.1 400 Bad Request\r\n"));
    assert!(out_str.contains("Content-Type: application/json; charset=utf-8\r\n"));

    let parts: Vec<&str> = out_str.split("\r\n\r\n").collect();
    assert_eq!(parts.len(), 2);
    let body = parts[1];
    let parsed: ErrorResponse =
        serde_json::from_str(body).expect("Valid JSON body in pre-dispatch error");
    assert!(!parsed.error.is_empty());
}

#[test]
fn test_t99_sse_stream_capacity_and_ordinary_api_preservation() {
    let _admission = SSE_ADMISSION_TEST_LOCK.lock().unwrap();

    // Saturate stream capacity (acquire DEFAULT_MAX_SSE_STREAMS = 4)
    let permit1 = SseStreamPermit::try_acquire(DEFAULT_MAX_SSE_STREAMS).expect("permit 1");
    let permit2 = SseStreamPermit::try_acquire(DEFAULT_MAX_SSE_STREAMS).expect("permit 2");
    let permit3 = SseStreamPermit::try_acquire(DEFAULT_MAX_SSE_STREAMS).expect("permit 3");
    let permit4 = SseStreamPermit::try_acquire(DEFAULT_MAX_SSE_STREAMS).expect("permit 4");
    assert_eq!(ACTIVE_SSE_STREAMS.load(Ordering::SeqCst), 4);

    // A 5th stream request through serve_stream_with_context must be rejected with 503
    let raw_sse = b"GET /api/tasks/T1/stream HTTP/1.1\r\nHost: localhost:9025\r\n\r\n";
    let mut stream = Cursor::new(raw_sse.to_vec());
    let mut out_sse = Vec::new();

    struct MockStream<R, W> {
        reader: R,
        writer: W,
    }
    impl<R: Read, W: Write> Read for MockStream<R, W> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reader.read(buf)
        }
    }
    impl<R: Read, W: Write> Write for MockStream<R, W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writer.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.writer.flush()
        }
    }

    let mut mock_sse = MockStream {
        reader: &mut stream,
        writer: &mut out_sse,
    };

    let res = HttpServer::serve_stream_with_context(&mut mock_sse, None, None);
    assert!(res.is_ok());

    let out_str = String::from_utf8_lossy(&out_sse);
    assert!(
        out_str.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "Expected 503 Service Unavailable, got: {out_str}"
    );
    assert!(out_str.contains("SSE stream capacity reached"));

    // While SSE streams are saturated, an ordinary API request must succeed (AC-2)
    let raw_api = b"GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let mut stream_api = Cursor::new(raw_api.to_vec());
    let mut out_api = Vec::new();

    let mut mock_api = MockStream {
        reader: &mut stream_api,
        writer: &mut out_api,
    };

    let res_api = HttpServer::serve_stream_with_context(&mut mock_api, None, None);
    assert!(res_api.is_ok());

    let out_api_str = String::from_utf8_lossy(&out_api);
    assert!(
        out_api_str.starts_with("HTTP/1.1 200 OK\r\n"),
        "Ordinary API request should succeed even when SSE is saturated"
    );

    // When one stream disconnects / drops its permit, capacity recovers (AC-4)
    drop(permit4);
    assert_eq!(ACTIVE_SSE_STREAMS.load(Ordering::SeqCst), 3);

    let permit_new = SseStreamPermit::try_acquire(DEFAULT_MAX_SSE_STREAMS);
    assert!(
        permit_new.is_some(),
        "Capacity should recover after permit drop"
    );

    drop(permit1);
    drop(permit2);
    drop(permit3);
    drop(permit_new);
    assert_eq!(ACTIVE_SSE_STREAMS.load(Ordering::SeqCst), 0);
}

#[test]
fn test_configured_sse_budget_and_disconnect() {
    let _admission = SSE_ADMISSION_TEST_LOCK.lock().unwrap();

    struct BoundedStream<F> {
        request: Cursor<Vec<u8>>,
        response: Vec<u8>,
        on_first_write: Option<F>,
        writes_remaining: usize,
    }

    impl<F> Read for BoundedStream<F> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.request.read(buf)
        }
    }

    impl<F: FnOnce()> Write for BoundedStream<F> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(callback) = self.on_first_write.take() {
                callback();
            }
            if self.writes_remaining == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.writes_remaining -= 1;
            self.response.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn dispatch(path: &str, config: &ServerConfig, on_first_write: impl FnOnce()) -> String {
        let mut stream = BoundedStream {
            request: Cursor::new(
                format!("GET {path} HTTP/1.1\r\nHost: localhost:9025\r\n\r\n").into_bytes(),
            ),
            response: Vec::new(),
            on_first_write: Some(on_first_write),
            // Allow the handshake, connected event and initial status before disconnecting.
            writes_remaining: 3,
        };
        HttpServer::serve_stream_with_policy(
            &mut stream,
            None,
            None,
            None,
            None,
            &MutationPolicy::for_default_listener(),
            config.max_sse_streams,
            loopback_provenance_peer(9025),
            None,
        )
        .unwrap();
        String::from_utf8(stream.response).unwrap()
    }

    fn assert_capacity_response(response: &str) {
        assert!(response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
        assert!(response.contains("SSE stream capacity reached"));
        assert!(!response.contains("Content-Type: text/event-stream"));
    }

    let stream_path = "/api/tasks/T1/stream";
    let health_path = "/api/health";
    let config = ServerConfig::default().with_max_sse_streams(1);
    let first = dispatch(stream_path, &config, || {
        assert_capacity_response(&dispatch(stream_path, &config, || {}));
        assert!(dispatch(health_path, &config, || {}).starts_with("HTTP/1.1 200 OK\r\n"));
    });
    let after_disconnect = dispatch(stream_path, &config, || {});
    for response in [first, after_disconnect] {
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains("Content-Type: text/event-stream; charset=utf-8\r\n"));
        assert!(response.contains("event: connected\n"));
    }

    let disabled = config.with_max_sse_streams(0);
    assert_capacity_response(&dispatch(stream_path, &disabled, || {}));
    assert!(dispatch(health_path, &disabled, || {}).starts_with("HTTP/1.1 200 OK\r\n"));
}

#[test]
fn test_t99_serve_loop_connection_saturation_and_shutdown() {
    let config = ServerConfig::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 0).with_max_workers(2);
    let server = match HttpServer::bind(config) {
        Ok(s) => s,
        Err(_) => {
            // If sandbox environment prohibits loopback binding (os error 1),
            // skip loopback socket test safely (as documented in requirement AC-5).
            return;
        }
    };

    let port = match server.listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(_) => return,
    };

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = stop.clone();

    let handle = std::thread::spawn(move || {
        let _ = server.serve_loop(stop_clone, false);
    });

    std::thread::sleep(Duration::from_millis(50));

    // Connect 2 workers that send a partial line and stay connected
    let mut s1 = TcpStream::connect(("127.0.0.1", port)).expect("connect s1");
    let _ = s1.write_all(b"GET /api/health");
    let mut s2 = TcpStream::connect(("127.0.0.1", port)).expect("connect s2");
    let _ = s2.write_all(b"GET /api/health");

    std::thread::sleep(Duration::from_millis(50));

    // Connect a 3rd socket when max_workers = 2
    let mut s3 = match TcpStream::connect(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(_) => return,
    };
    // Read from s3: the server at saturation promptly shuts down/closes s3
    let mut buf = [0u8; 128];
    let n = s3.read(&mut buf).unwrap_or(0);
    assert_eq!(
        n, 0,
        "Socket beyond worker budget should be promptly closed"
    );

    // Now trigger shutdown
    stop.store(true, Ordering::Relaxed);
    let _ = TcpStream::connect(("127.0.0.1", port));

    handle.join().expect("serve_loop terminates on shutdown");
}

#[test]
#[cfg(unix)]
fn test_t100_artifacts_route_rejects_symlinked_task_root() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path().join("active");
    let outside = temp.path().join("outside");
    std::fs::create_dir(&active_dir).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("leak.txt"), "synthetic-leak-marker").unwrap();

    let linked_root = active_dir.join("T1-linked");
    std::os::unix::fs::symlink(&outside, &linked_root).unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };

    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(&active_dir));
    assert_eq!(resp.status, HttpStatus::Conflict);
    assert!(String::from_utf8_lossy(&resp.body).contains("must not be a symlink"));

    let files = db.query_task_artifacts("T1").unwrap();
    assert!(
        files.is_empty(),
        "Database must have no imported outside artifacts"
    );

    // Retained evidence is served when active directory has no matching workspace
    std::fs::remove_file(&linked_root).unwrap();
    let insert_dir = temp.path().join("legit");
    std::fs::create_dir(&insert_dir).unwrap();
    std::fs::write(insert_dir.join("spec.md"), "legitimate task spec").unwrap();
    db.sync_task_artifacts("T1", &insert_dir).unwrap();

    let resp_retained = HttpServer::handle_request_with_context(&req, Some(&db), Some(&active_dir));
    assert_eq!(resp_retained.status, HttpStatus::Ok);
    let retained: Vec<crate::db::TaskArtifact> =
        serde_json::from_slice(&resp_retained.body).unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].path, "spec.md");
    assert_eq!(retained[0].content, "legitimate task spec");
}

#[test]
fn test_t101_artifacts_route_rejects_oversized_refresh_and_retained() {
    let temp = tempfile::tempdir().unwrap();
    let active_dir = temp.path().join("active");
    std::fs::create_dir(&active_dir).unwrap();

    let task_dir = active_dir.join("T1-oversized");
    std::fs::create_dir(&task_dir).unwrap();
    // Candidate exceeding 512 KiB
    let oversized = vec![b'y'; crate::db::MAX_ARTIFACT_CANDIDATE_BYTES + 10];
    std::fs::write(task_dir.join("too_big.txt"), oversized).unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/artifacts".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };

    let resp_refresh_failed =
        HttpServer::handle_request_with_context(&req, Some(&db), Some(&active_dir));
    assert_eq!(resp_refresh_failed.status, HttpStatus::Conflict);
    let body_str = String::from_utf8_lossy(&resp_refresh_failed.body);
    assert!(body_str.contains("Task artefact refresh exceeded limits"));

    // Historical oversized retention test
    std::fs::remove_dir_all(&task_dir).unwrap();
    let huge_content = "z".repeat(crate::db::MAX_ARTIFACT_RETAINED_CONTENT_BYTES + 50);
    db.insert_task_artifact_raw("T1", "huge.txt", &huge_content)
        .unwrap();

    let resp_retained_failed =
        HttpServer::handle_request_with_context(&req, Some(&db), Some(&active_dir));
    assert_eq!(resp_retained_failed.status, HttpStatus::Conflict);
    let retained_body = String::from_utf8_lossy(&resp_retained_failed.body);
    assert!(retained_body.contains("Retained task artefacts exceeded limits"));
}

#[test]
fn test_t102_request_gate_preserves_files_settings_and_execution() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index.json");
    std::fs::write(&index, b"[]").unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let initial_settings = db.get_app_settings().unwrap();
    let create = |headers: &[(&str, &str)]| HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: headers
            .iter()
            .map(|&(name, value)| (name.into(), value.into()))
            .collect(),
        body: br#"{"slug":"request-policy"}"#.to_vec(),
    };

    let cases: &[(HttpStatus, &[(&str, &str)])] = &[
        (HttpStatus::Forbidden, &[]),
        (
            HttpStatus::Forbidden,
            &[
                ("Origin", "https://other.example"),
                ("Host", "other.example"),
            ],
        ),
        (
            HttpStatus::Forbidden,
            &[("Origin", "http://localhost:8025")],
        ),
        (
            HttpStatus::Forbidden,
            &[("Origin", "https://localhost:9025")],
        ),
        (
            HttpStatus::Forbidden,
            &[
                ("Host", "untrusted.example:9025"),
                (REQUEST_INTENT_HEADER, "1"),
            ],
        ),
        (
            HttpStatus::Forbidden,
            &[
                ("Origin", "http://localhost:9025"),
                ("Sec-Fetch-Site", "same-site"),
            ],
        ),
        (HttpStatus::BadRequest, &[("Origin", "null")]),
        (
            HttpStatus::BadRequest,
            &[
                ("Origin", "http://localhost:9025"),
                ("origin", "http://localhost:9025"),
            ],
        ),
        (
            HttpStatus::BadRequest,
            &[("Origin", "http://localhost:9025, http://localhost:9025")],
        ),
        (
            HttpStatus::BadRequest,
            &[
                ("Host", "localhost:9025"),
                ("host", "localhost:9025"),
                (REQUEST_INTENT_HEADER, "1"),
            ],
        ),
        (
            HttpStatus::UnsupportedMediaType,
            &[("Origin", "http://localhost:9025")],
        ),
        (
            HttpStatus::UnsupportedMediaType,
            &[
                ("Origin", "http://localhost:9025"),
                ("Content-Type", "text/plain"),
            ],
        ),
        (
            HttpStatus::BadRequest,
            &[
                ("Origin", "http://localhost:9025"),
                ("Content-Type", "application/json"),
                ("content-type", "text/plain"),
            ],
        ),
    ];

    for (expected, headers) in cases {
        let response =
            HttpServer::handle_request_with_context(&create(headers), Some(&db), Some(dir.path()));
        assert_eq!(response.status, *expected, "{headers:?}");
        let error: ErrorResponse = serde_json::from_slice(&response.body).unwrap();
        assert!(!error.error.is_empty());
    }

    let task_dir = dir.path().join("T7-fixture");
    std::fs::create_dir(&task_dir).unwrap();
    std::fs::write(task_dir.join(".waiting-answer"), "Continue?").unwrap();
    std::fs::write(task_dir.join("status.log"), "fixture").unwrap();

    let mut request = create(&[
        ("Origin", "https://other.example"),
        ("Content-Type", "application/json"),
    ]);
    request.path = "/api/settings".into();
    request.body = br#"{"theme":"dark","parallelism":2}"#.to_vec();
    let foreign = |req: &HttpRequest| {
        let response = HttpServer::handle_request_with_context(req, Some(&db), Some(dir.path()));
        assert_eq!(response.status, HttpStatus::Forbidden, "{}", req.path);
    };
    foreign(&request);
    request.path = "/api/tasks/T7/start".into();
    request.body.clear();
    foreign(&request);

    request.method = HttpMethod::Get;
    for path in [
        "/api/tasks",
        "/api/settings",
        "/api/slots",
        "/api/bin",
        "/api/tasks/T7/artifacts",
        "/api/tasks/T7/input",
    ] {
        request.path = path.into();
        foreign(&request);
    }
    assert_eq!(std::fs::read(&index).unwrap(), b"[]");
    assert_eq!(db.get_app_settings().unwrap(), initial_settings);
    assert!(db.queued_tasks().unwrap().is_empty());
    assert!(!crate::slot::SlotManager::slots_dir(dir.path()).exists());
    assert!(db.query_task_artifacts("T7").unwrap().is_empty());
    assert!(!task_dir.join(".waiting-question-id").exists());

    let request = create(&[
        ("Origin", "HTTP://[0:0:0:0:0:0:0:1]:9025"),
        ("Content-Type", "Application/JSON; Charset = \"UTF-8\""),
    ]);
    let response = HttpServer::handle_request_with_context(&request, Some(&db), Some(dir.path()));
    assert_eq!(response.status, HttpStatus::Created);
    assert_eq!(
        crate::queue::TaskQueue::load_index(&index).unwrap().len(),
        1
    );
}

#[test]
fn test_t102_stream_uses_configured_public_origins() {
    let insecure = [
        "https://*.example.test",
        "https://[broken]",
        "https://example.test:0",
        "https://example.test/path",
        "https://example.test,",
        "https://example.test:+443",
    ];
    for origin in insecure {
        assert!(TrustedOrigins::parse(origin).is_err(), "{origin}");
    }

    let policy = MutationPolicy::new(
        9025,
        TrustedOrigins::parse("https://dusky.example.test, http://dev.example.test:8123").unwrap(),
        None,
    );
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index.json");
    std::fs::write(&index, b"[]").unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let dispatch = |headers: &str, slug: &str| {
        let body = format!(r#"{{"slug":"{slug}"}}"#);
        let raw = format!(
            "POST /api/tasks HTTP/1.1\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut stream = Cursor::new(raw.into_bytes());
        let start = stream.get_ref().len();
        HttpServer::serve_stream_with_policy(
            &mut stream,
            Some(&db),
            Some(dir.path()),
            None,
            None,
            &policy,
            DEFAULT_MAX_SSE_STREAMS,
            loopback_provenance_peer(9025),
            None,
        )
        .unwrap();
        String::from_utf8(stream.into_inner()[start..].to_vec()).unwrap()
    };
    let public = "Host: dusky.example.test\r\nContent-Type: application/json\r\n";
    let foreign = format!(
        "{public}Origin: https://other.example.test\r\nX-Forwarded-Host: other.example.test\r\n"
    );
    assert!(dispatch(&foreign, "foreign").starts_with("HTTP/1.1 403 Forbidden"));
    let content_type = "Host: dusky.example.test\r\nOrigin: https://dusky.example.test\r\nContent-Type: text/plain\r\n";
    assert!(
        dispatch(content_type, "unsupported").starts_with("HTTP/1.1 415 Unsupported Media Type")
    );
    assert_eq!(std::fs::read(&index).unwrap(), b"[]");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    let explicit = format!("{public}Origin: https://DUSKY.example.test:443\r\n");
    assert!(dispatch(&explicit, "public").starts_with("HTTP/1.1 201 Created"));
    let intent = format!("{public}X-Dusky-Intent: 1\r\nSec-Fetch-Site: same-origin\r\n");
    assert!(dispatch(&intent, "intent").starts_with("HTTP/1.1 201 Created"));
    assert_eq!(
        crate::queue::TaskQueue::load_index(&index).unwrap().len(),
        2
    );
}

#[test]
fn test_t102_bodyless_controls_preserve_their_media_type_contract() {
    let request = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T7/pause".into(),
        query: None,
        headers: vec![
            ("Host".into(), "localhost:9025".into()),
            (REQUEST_INTENT_HEADER.into(), "1".into()),
        ],
        body: Vec::new(),
    };
    let policy = MutationPolicy::for_default_listener();
    let peer = MutationPolicy::loopback_test_peer();
    assert_eq!(policy.check(&request, peer), Ok(()));
    let mut request = request;
    request.body = b"{}".to_vec();
    assert_eq!(
        policy.check(&request, peer),
        Err(RequestRejection::UnsupportedMediaType)
    );
}

#[test]
fn test_t330_remote_peer_rejects_spoofed_loopback_provenance() {
    let policy = MutationPolicy::for_default_listener();
    let request = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T7/start".into(),
        query: None,
        headers: vec![
            ("Host".into(), "127.0.0.1:9025".into()),
            (REQUEST_INTENT_HEADER.into(), "1".into()),
        ],
        body: Vec::new(),
    };
    let remote = SocketAddr::from((Ipv4Addr::new(192, 168, 1, 50), 44000));
    assert_eq!(
        policy.check(&request, remote),
        Err(RequestRejection::UntrustedOrigin)
    );
    let local = MutationPolicy::loopback_test_peer();
    assert_eq!(policy.check(&request, local), Ok(()));
}

#[test]
fn test_t331_admission_rate_limit_returns_429_with_stable_code() {
    let limiter = AdmissionRateLimiter::with_limit(1);
    let peer = MutationPolicy::loopback_test_peer();
    let base = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T9/start".into(),
        query: None,
        headers: vec![
            ("Host".into(), "localhost:9025".into()),
            (REQUEST_INTENT_HEADER.into(), "1".into()),
        ],
        body: Vec::new(),
    };
    let policy = MutationPolicy::for_default_listener();
    let dir = tempfile::tempdir().unwrap();
    let first = HttpServer::handle_external_request_with_wake(
        &base,
        None,
        Some(dir.path()),
        None,
        None,
        &policy,
        None,
        peer,
        Some(&limiter),
    );
    assert_ne!(first.status, HttpStatus::TooManyRequests);
    let second = HttpServer::handle_external_request_with_wake(
        &base,
        None,
        Some(dir.path()),
        None,
        None,
        &policy,
        None,
        peer,
        Some(&limiter),
    );
    assert_eq!(second.status, HttpStatus::TooManyRequests);
    let body = String::from_utf8(second.body).unwrap();
    assert!(body.contains(ADMISSION_RATE_LIMITED_CODE));
}

#[test]
fn test_t102_origin_parsing_and_normalization() {
    use crate::server::OriginTuple;

    let o1 = OriginTuple::parse("http://localhost:9025").unwrap();
    assert_eq!(o1.scheme, "http");
    assert_eq!(o1.host, "localhost");
    assert_eq!(o1.port, 9025);
    assert!(o1.is_loopback());

    let o2 = OriginTuple::parse("HTTP://127.0.0.1:8080").unwrap();
    assert_eq!(o2.scheme, "http");
    assert_eq!(o2.host, "127.0.0.1");
    assert_eq!(o2.port, 8080);
    assert!(o2.is_loopback());

    let o3 = OriginTuple::parse("http://[::1]:9025").unwrap();
    assert_eq!(o3.scheme, "http");
    assert_eq!(o3.host, "[::1]");
    assert_eq!(o3.port, 9025);
    assert!(o3.is_loopback());

    let o4 = OriginTuple::parse("https://example.com").unwrap();
    assert_eq!(o4.scheme, "https");
    assert_eq!(o4.host, "example.com");
    assert_eq!(o4.port, 443);
    assert!(!o4.is_loopback());

    let o5 = OriginTuple::parse("http://example.com").unwrap();
    assert_eq!(o5.port, 80);

    // Invalid origins
    assert!(OriginTuple::parse("null").is_err());
    assert!(OriginTuple::parse("http://localhost:9025/").is_err());
    assert!(OriginTuple::parse("http://localhost:9025/path").is_err());
    assert!(OriginTuple::parse("http://a.com, http://b.com").is_err());
    assert!(OriginTuple::parse("ftp://example.com").is_err());
    assert!(OriginTuple::parse("no-scheme").is_err());
}

#[test]
fn test_dispatch_preserves_waiting_rows_during_index_outage() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db_path = active_dir.join("dispatch.db");
    let db = crate::db::SqliteStore::open(&db_path).unwrap();
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let waiting_rows = || {
        let mut query = conn
            .prepare("SELECT sequence, task_code FROM execution_queue ORDER BY sequence")
            .unwrap();
        query
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    for code in ["T9", "T1", "T2", "T3"] {
        db.enqueue_task(code).unwrap();
    }
    let original = waiting_rows();
    let index_path = active_dir.join("index.json");
    let unexpected_admission = |_: &crate::model::TaskEntry, _: &[crate::model::TaskEntry]| {
        panic!("admission attempted without a readable index");
    };

    let start_orphan = || {
        HttpServer::handle_request_with_execution_context(
            &HttpRequest {
                method: HttpMethod::Post,
                path: "/api/tasks/T9/start".into(),
                query: None,
                headers: browser_headers(),
                body: Vec::new(),
            },
            Some(&db),
            Some(active_dir),
            Some(active_dir),
        )
    };
    let response = start_orphan();
    assert_eq!(response.status, HttpStatus::NotFound);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&response.body).unwrap()["error"],
        "Task index not found"
    );
    HttpServer::dispatch_waiting_tasks(&db, active_dir, unexpected_admission);
    assert_eq!(waiting_rows(), original);
    std::fs::create_dir(&index_path).unwrap();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, unexpected_admission);
    assert_eq!(waiting_rows(), original);
    std::fs::remove_dir(&index_path).unwrap();
    std::fs::write(&index_path, "{").unwrap();
    assert_eq!(start_orphan().status, HttpStatus::InternalServerError);
    HttpServer::dispatch_waiting_tasks(&db, active_dir, unexpected_admission);
    assert_eq!(waiting_rows(), original);
    assert!(!crate::slot::SlotManager::slots_dir(active_dir).exists());
    for (_, code) in &original {
        assert!(db.query_task_runs(code).unwrap().is_empty());
    }

    let entries = ["T1", "T2", "T3"].map(|code| {
        serde_json::json!({
            "code": code, "slug": code, "title": code, "status": "TASK_STARTED",
            "created": "2026-11-12T00:00:00Z", "last_updated": "2026-11-12T00:00:00Z"
        })
    });
    let valid_index = serde_json::to_vec(&entries).unwrap();
    std::fs::write(&index_path, &valid_index).unwrap();
    let response = start_orphan();
    assert_eq!(response.status, HttpStatus::NotFound);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&response.body).unwrap()["error"],
        "Task not found"
    );

    let mut attempts = Vec::new();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, _| {
        attempts.push(entry.code.to_string());
        std::fs::remove_file(&index_path).unwrap();
        Err(HttpResponse::error(
            HttpStatus::Conflict,
            "fixture deferral",
        ))
    });
    assert_eq!(attempts, ["T1"]);
    assert_eq!(waiting_rows(), original[1..]);

    std::fs::write(&index_path, valid_index).unwrap();
    attempts.clear();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, _| {
        let code = entry.code.as_str();
        attempts.push(code.to_string());
        let mut response = StartTaskResponse {
            status: "queued".into(),
            task_code: code.into(),
            pid: None,
            slot_index: None,
            message: String::new(),
            run_id: None,
        };
        if code == "T1" {
            return Ok(TaskAdmission::Queued(response));
        }
        response.status = "running".into();
        db.dequeue_task(code).unwrap();
        Ok(TaskAdmission::Started(response))
    });
    assert_eq!(attempts, ["T1", "T2"]);
    assert_eq!(waiting_rows(), [original[1].clone(), original[3].clone()]);
}

#[test]
fn test_t103_ineligible_queue_head_does_not_block_ready_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let request = |method, path: &str, body: Vec<u8>| HttpRequest {
        method,
        path: path.into(),
        query: None,
        headers: browser_headers(),
        body,
    };

    // Create tasks T1, T2, T3
    for slug in ["first-blocked", "second-ready", "prereq"] {
        let create = request(
            HttpMethod::Post,
            "/api/tasks",
            serde_json::to_vec(&serde_json::json!({"slug": slug})).unwrap(),
        );
        assert_eq!(
            HttpServer::handle_request_with_context(&create, Some(&db), Some(dir.path())).status,
            HttpStatus::Created
        );
    }

    // T1 depends on T3 (which is not complete)
    let index_path = dir.path().join("index.json");
    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
        for t in tasks.iter_mut() {
            if t.code.as_str() == "T1" {
                t.blocked_by = vec!["T3".to_string()];
            }
        }
        Ok(())
    })
    .unwrap();

    // Enqueue T1 then T2
    db.enqueue_task("T1").unwrap();
    db.enqueue_task("T2").unwrap();
    assert_eq!(db.queued_tasks().unwrap(), ["T1", "T2"]);

    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();

    // T1 is ineligible (depends on incomplete T3)
    assert!(HttpServer::is_task_eligible("T1", dir.path(), Some(&db), &tasks).is_err());
    // T2 is eligible
    assert!(HttpServer::is_task_eligible("T2", dir.path(), Some(&db), &tasks).is_ok());

    // Dispatch queued task: T1 is skipped due to ineligibility, T2 is dispatched!
    HttpServer::dispatch_queued_task(Some(&db), Some(dir.path()), Some(dir.path()));

    // T2 was started and dequeued; T1 remains safely in the queue without blocking
    assert_eq!(db.queued_tasks().unwrap(), ["T1"]);

    // Wait for T2 runner process to exit
    let slots = crate::slot::SlotManager::slots_dir(dir.path());
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !crate::slot::SlotManager::list_active_slots(&slots).is_empty()
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }

    // Now complete T3 prerequisite
    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
        for t in tasks.iter_mut() {
            if t.code.as_str() == "T3" {
                t.status = crate::model::TaskStatus::Completed;
            }
        }
        Ok(())
    })
    .unwrap();

    std::fs::write(
        dir.path().join("T3-prereq/status.log"),
        "review:\n  status: complete\n  verdict: pass\n",
    )
    .unwrap();
    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();

    // T1 is now eligible
    assert!(HttpServer::is_task_eligible("T1", dir.path(), Some(&db), &tasks).is_ok());

    // Dispatch again: T1 now runs and is dequeued!
    HttpServer::dispatch_queued_task(Some(&db), Some(dir.path()), Some(dir.path()));
    assert!(db.queued_tasks().unwrap().is_empty());
}

#[test]
fn test_t104_reject_self_dependencies_during_web_task_creation() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let request = |body: serde_json::Value| HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&body).unwrap(),
    };

    // Next allocated code in empty directory is T1.
    // Test variations that resolve to T1: "T1", "t1", "1", "  T1  "
    for self_dep in ["T1", "t1", "1", "  T1  "] {
        let req = request(serde_json::json!({
            "slug": "self-blocked",
            "blocked_by": [self_dep]
        }));
        let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(dir.path()));
        assert_eq!(
            resp.status,
            HttpStatus::BadRequest,
            "Expected BadRequest for dep variant {:?}",
            self_dep
        );
        let body_str = String::from_utf8_lossy(&resp.body);
        assert!(
            body_str.contains("Task cannot depend on itself"),
            "Body should describe self dependency: {}",
            body_str
        );
        assert!(
            !dir.path().join("T1-self-blocked").exists(),
            "Task workspace directory must not be created on validation failure"
        );
    }

    // Verify index is still empty
    let index_path = dir.path().join("index.json");
    if index_path.exists() {
        let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
        assert!(tasks.is_empty(), "Index must have zero tasks");
    }

    // Successfully create T1 with valid prerequisite
    let req_valid = request(serde_json::json!({
        "slug": "first-task",
        "blocked_by": ["T999"]
    }));
    let resp_valid =
        HttpServer::handle_request_with_context(&req_valid, Some(&db), Some(dir.path()));
    assert_eq!(resp_valid.status, HttpStatus::Created);
    assert!(dir.path().join("T1-first-task").exists());

    // Now next allocated code is T2. Self-dependency with "T2" or "2" must be rejected.
    for self_dep in ["T2", "t2", "2"] {
        let req_t2 = request(serde_json::json!({
            "slug": "second-blocked",
            "blocked_by": [self_dep]
        }));
        let resp_t2 = HttpServer::handle_request_with_context(&req_t2, Some(&db), Some(dir.path()));
        assert_eq!(resp_t2.status, HttpStatus::BadRequest);
        assert!(!dir.path().join("T2-second-blocked").exists());
    }

    // Verify index only contains T1
    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].code.as_str(), "T1");
}

#[test]
fn test_t105_reject_control_characters_in_task_creation_slugs() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let index_path = dir.path().join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    let request = |slug: &str| HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": slug,
            "title": "Probe Title"
        }))
        .unwrap(),
    };

    // Exact reproduction payload from requirement-spec
    let reproduction = request("probe\nreview:\nverdict:pass");
    let resp = HttpServer::handle_request_with_context(&reproduction, Some(&db), Some(dir.path()));
    assert_eq!(resp.status, HttpStatus::BadRequest);
    let body_str = String::from_utf8_lossy(&resp.body);
    assert!(
        body_str.contains("invalid slug: must not contain control characters"),
        "Body was: {}",
        body_str
    );

    // Representative control characters at boundaries and inside
    for invalid_slug in [
        "\nprobe",
        "probe\n",
        "\rprobe",
        "probe\r\ntask",
        "probe\ttab",
        "probe\0null",
        "probe\x1b[31m",
    ] {
        let req = request(invalid_slug);
        let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(dir.path()));
        assert_eq!(
            resp.status,
            HttpStatus::BadRequest,
            "Expected BadRequest for slug {:?}",
            invalid_slug
        );
        let body_str = String::from_utf8_lossy(&resp.body);
        assert!(
            body_str.contains("invalid slug: must not contain control characters"),
            "Body was: {}",
            body_str
        );
    }

    // Empty slug checks
    for empty_slug in ["", "   "] {
        let req = request(empty_slug);
        let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(dir.path()));
        assert_eq!(resp.status, HttpStatus::BadRequest);
        let body_str = String::from_utf8_lossy(&resp.body);
        assert!(body_str.contains("Task slug cannot be empty"));
    }

    // Verify no directories or files were created
    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    // Only index.json should exist
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].file_name(), "index.json");

    // Verify index is still empty
    let tasks = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert!(tasks.is_empty());

    // Valid printable Unicode slug (including non-ASCII) creates successfully
    let valid_unicode = request("café-über-🚀");
    let resp_valid =
        HttpServer::handle_request_with_context(&valid_unicode, Some(&db), Some(dir.path()));
    assert_eq!(resp_valid.status, HttpStatus::Created);

    // Check task directory and status.log
    let task_dir = dir.path().join("T1-café-über-🚀");
    assert!(task_dir.exists());
    let status_log =
        crate::status_log::StatusLog::load_from_file(&task_dir.join("status.log")).unwrap();
    assert_eq!(
        status_log.get_stage_status(crate::model::StageKind::Review),
        "pending"
    );
    assert_eq!(
        status_log.get_stage_verdict(crate::model::StageKind::Review),
        None
    );
}

#[test]
fn test_t106_preserve_configured_repository_root_in_web_workers() {
    let repo_temp = tempfile::tempdir().unwrap();
    let queue_temp = tempfile::tempdir().unwrap();
    let repo_root = repo_temp.path();
    let active_dir = queue_temp.path();

    // 1. Verify build_worker_command across queue layouts
    let dummy_exe = Path::new("/bin/true");

    // Layout A: agent-work/log
    let awl_dir = repo_root.join("agent-work/log");
    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: dummy_exe,
        repo_root,
        active_dir: &awl_dir,
        code: "T1",
        provider: "gemini",
        db_path: Some(Path::new("/tmp/db.sqlite")),
        run_id: Some("run-1"),
        settings_path: None,
        provider_args: None,
        session_mode: None,
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    assert_eq!(cmd.get_current_dir(), Some(repo_root));
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[0], "--repo-root");
    assert_eq!(args[1], repo_root.to_string_lossy());
    assert_eq!(args[2], "--dir");
    assert_eq!(args[3], awl_dir.to_string_lossy());

    // Layout B: requirements/tasks
    let req_dir = repo_root.join("requirements/tasks");
    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: dummy_exe,
        repo_root,
        active_dir: &req_dir,
        code: "T1",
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
    assert_eq!(cmd.get_current_dir(), Some(repo_root));
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[1], repo_root.to_string_lossy());
    assert_ne!(args[1], repo_root.join("requirements").to_string_lossy());
    assert_eq!(args[3], req_dir.to_string_lossy());

    // Layout C: nested custom queue
    let nested_dir = repo_root.join("nested/custom/queue");
    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: dummy_exe,
        repo_root,
        active_dir: &nested_dir,
        code: "T1",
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
    assert_eq!(cmd.get_current_dir(), Some(repo_root));
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[1], repo_root.to_string_lossy());
    assert_eq!(args[3], nested_dir.to_string_lossy());

    // Layout D: external queue outside repository
    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: dummy_exe,
        repo_root,
        active_dir,
        code: "T1",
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
    assert_eq!(cmd.get_current_dir(), Some(repo_root));
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[1], repo_root.to_string_lossy());
    assert_eq!(args[3], active_dir.to_string_lossy());

    // Layout E: paths with spaces
    let space_repo = Path::new("/tmp/my project with spaces");
    let space_queue = Path::new("/tmp/my project with spaces/queue path");
    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: dummy_exe,
        repo_root: space_repo,
        active_dir: space_queue,
        code: "T1",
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
    assert_eq!(cmd.get_current_dir(), Some(space_repo));
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[1], "/tmp/my project with spaces");
    assert_eq!(args[3], "/tmp/my project with spaces/queue path");

    // 2. HTTP API launch context validation
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    // Create task T1
    let req_create = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "launch-test-task"
        }))
        .unwrap(),
    };
    let resp_create =
        HttpServer::handle_request_with_context(&req_create, Some(&db), Some(active_dir));
    assert_eq!(resp_create.status, HttpStatus::Created);

    let req_start = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/start".into(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };

    // Missing repository context yields HTTP 503
    let resp_missing =
        HttpServer::handle_request_with_context(&req_start, Some(&db), Some(active_dir));
    assert_eq!(resp_missing.status, HttpStatus::ServiceUnavailable);
    let body = String::from_utf8_lossy(&resp_missing.body);
    assert!(body.contains("Repository root not configured for worker execution"));

    // Non-existent repository root yields HTTP 503
    let non_existent = Path::new("/path/that/does/not/exist/anywhere");
    let resp_invalid = HttpServer::handle_request_with_execution_context(
        &req_start,
        Some(&db),
        Some(active_dir),
        Some(non_existent),
    );
    assert_eq!(resp_invalid.status, HttpStatus::ServiceUnavailable);
    let body = String::from_utf8_lossy(&resp_invalid.body);
    assert!(body.contains("Configured repository root does not exist or is not a directory"));

    // Stopped runner resume without repository context yields HTTP 503
    let req_resume = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/resume".into(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp_resume_missing =
        HttpServer::handle_request_with_context(&req_resume, Some(&db), Some(active_dir));
    assert_eq!(resp_resume_missing.status, HttpStatus::ServiceUnavailable);

    // Automatic dispatch without repository context preserves queued tasks
    db.enqueue_task("T1").unwrap();
    assert_eq!(db.queued_tasks().unwrap(), ["T1"]);
    HttpServer::dispatch_queued_task(Some(&db), Some(active_dir), None);
    assert_eq!(
        db.queued_tasks().unwrap(),
        ["T1"],
        "Task must remain in queue when repo_root is missing"
    );

    // Automatic dispatch with valid repository context dispatches and dequeues
    HttpServer::dispatch_queued_task(Some(&db), Some(active_dir), Some(repo_root));
    assert!(db.queued_tasks().unwrap().is_empty());
}

#[test]
fn test_t107_restrict_cross_origin_web_telemetry_reads() {
    use std::io::Cursor;

    let _admission = SSE_ADMISSION_TEST_LOCK.lock().unwrap();

    let policy = MutationPolicy::new(
        9025,
        TrustedOrigins::parse("https://trusted-dashboard.example.test, http://local-dev.test:3000")
            .unwrap(),
        None,
    );

    let temp_dir = tempfile::tempdir().unwrap();
    let db_path = temp_dir.path().join("test_sse_t107.db");
    let db = crate::db::SqliteStore::open(&db_path).unwrap();

    // Record synthetic phase log containing confidential information
    db.record_phase_log(crate::db::NewPhaseLogParams {
        task_code: "T107",
        run_id: "run-107",
        phase: "verify",
        status: "complete",
        verdict: Some("pass"),
        log_output: Some("CONFIDENTIAL_PHASE_TELEMETRY_DETAIL_SECRET_12345"),
        started_at: "2026-11-20T10:00:00Z",
        completed_at: Some("2026-11-20T10:00:01Z"),
        duration_ms: Some(150),
    })
    .unwrap();

    // Helper to test rejection via serve_stream_with_policy
    let dispatch_sse = |headers: &str| -> (HttpStatus, String) {
        let raw = format!("GET /api/tasks/T107/stream HTTP/1.1\r\n{headers}\r\n");
        let mut stream = Cursor::new(raw.into_bytes());
        let start = stream.get_ref().len();
        HttpServer::serve_stream_with_policy(
            &mut stream,
            Some(&db),
            Some(temp_dir.path()),
            None,
            None,
            &policy,
            DEFAULT_MAX_SSE_STREAMS,
            loopback_provenance_peer(9025),
            None,
        )
        .unwrap();
        let output = String::from_utf8(stream.into_inner()[start..].to_vec()).unwrap();
        let status = if output.starts_with("HTTP/1.1 403 Forbidden") {
            HttpStatus::Forbidden
        } else if output.starts_with("HTTP/1.1 400 Bad Request") {
            HttpStatus::BadRequest
        } else if output.starts_with("HTTP/1.1 200 OK") {
            HttpStatus::Ok
        } else {
            panic!("Unexpected response: {}", output);
        };
        (status, output)
    };

    // 1. Explicit foreign Origin -> rejected with 403 Forbidden before telemetry/handshake
    let (status, resp) =
        dispatch_sse("Host: localhost:9025\r\nOrigin: https://malicious.example.com\r\n");
    assert_eq!(status, HttpStatus::Forbidden);
    assert!(resp.contains(r#""error":"untrusted_request_origin""#));
    assert!(!resp.contains("CONFIDENTIAL_PHASE_TELEMETRY_DETAIL_SECRET_12345"));
    assert!(!resp.contains("Access-Control-Allow-Origin"));
    assert!(!resp.contains("text/event-stream"));

    // 2. Cross-site Sec-Fetch-Site -> rejected with 403 Forbidden
    let (status, resp) = dispatch_sse("Host: localhost:9025\r\nSec-Fetch-Site: cross-site\r\n");
    assert_eq!(status, HttpStatus::Forbidden);
    assert!(resp.contains(r#""error":"untrusted_request_origin""#));
    assert!(!resp.contains("CONFIDENTIAL_PHASE_TELEMETRY_DETAIL_SECRET_12345"));
    assert!(!resp.contains("Access-Control-Allow-Origin"));

    // 3. Same-site Sec-Fetch-Site -> rejected with 403 Forbidden
    let (status, resp) = dispatch_sse("Host: localhost:9025\r\nSec-Fetch-Site: same-site\r\n");
    assert_eq!(status, HttpStatus::Forbidden);
    assert!(resp.contains(r#""error":"untrusted_request_origin""#));

    // 4. Invalid Sec-Fetch-Site metadata -> rejected with 400 Bad Request
    let (status, resp) =
        dispatch_sse("Host: localhost:9025\r\nSec-Fetch-Site: invalid-fetch-site\r\n");
    assert_eq!(status, HttpStatus::BadRequest);
    assert!(resp.contains(r#""error":"invalid_request_metadata""#));
    assert!(!resp.contains("CONFIDENTIAL_PHASE_TELEMETRY_DETAIL_SECRET_12345"));

    // 5. Malformed Origin: "null" -> rejected with 400 Bad Request
    let (status, resp) = dispatch_sse("Host: localhost:9025\r\nOrigin: null\r\n");
    assert_eq!(status, HttpStatus::BadRequest);
    assert!(resp.contains(r#""error":"invalid_request_metadata""#));
    assert!(!resp.contains("CONFIDENTIAL_PHASE_TELEMETRY_DETAIL_SECRET_12345"));

    // 6. Malformed Origin: no scheme -> rejected with 400 Bad Request
    let (status, resp) = dispatch_sse("Host: localhost:9025\r\nOrigin: localhost:9025\r\n");
    assert_eq!(status, HttpStatus::BadRequest);
    assert!(resp.contains(r#""error":"invalid_request_metadata""#));

    // 7. Duplicate Origin headers -> rejected with 400 Bad Request
    let (status, resp) = dispatch_sse(
            "Host: localhost:9025\r\nOrigin: https://trusted-dashboard.example.test\r\nOrigin: https://trusted-dashboard.example.test\r\n",
        );
    assert_eq!(status, HttpStatus::BadRequest);
    assert!(resp.contains(r#""error":"invalid_request_metadata""#));

    // 8. Untrusted origin (valid URL format but unlisted) -> rejected with 403 Forbidden
    let (status, resp) =
        dispatch_sse("Host: localhost:9025\r\nOrigin: https://other.unlisted.com\r\n");
    assert_eq!(status, HttpStatus::Forbidden);
    assert!(resp.contains(r#""error":"untrusted_request_origin""#));

    // 9. Accepted requests via BoundedStream (writer closes on second write to exit loop cleanly)
    struct BoundedStream {
        read_cursor: Cursor<Vec<u8>>,
        write_buf: Vec<u8>,
        writes_remaining: usize,
    }
    impl Read for BoundedStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.read_cursor.read(buf)
        }
    }
    impl Write for BoundedStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.write_buf.extend_from_slice(buf);
            if self.writes_remaining > 0 {
                self.writes_remaining -= 1;
                Ok(buf.len())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "closed",
                ))
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let run_bounded = |headers: &str| -> String {
        let raw = format!("GET /api/tasks/T107/stream HTTP/1.1\r\n{headers}\r\n");
        let mut stream = BoundedStream {
            read_cursor: Cursor::new(raw.into_bytes()),
            write_buf: Vec::new(),
            writes_remaining: 1, // handshake + first write, then EOF
        };
        let _ = HttpServer::serve_stream_with_policy(
            &mut stream,
            Some(&db),
            Some(temp_dir.path()),
            None,
            None,
            &policy,
            DEFAULT_MAX_SSE_STREAMS,
            loopback_provenance_peer(9025),
            None,
        );
        String::from_utf8_lossy(&stream.write_buf).into_owned()
    };

    // 9a. Same-origin loopback origin -> accepted, no Access-Control-Allow-Origin
    let resp_loopback = run_bounded(
        "Host: 127.0.0.1:9025\r\nOrigin: http://127.0.0.1:9025\r\nSec-Fetch-Site: same-origin\r\n",
    );
    assert!(
        resp_loopback.starts_with("HTTP/1.1 200 OK\r\n"),
        "Was: {}",
        resp_loopback
    );
    assert!(resp_loopback.contains("Content-Type: text/event-stream; charset=utf-8\r\n"));
    assert!(!resp_loopback.contains("Access-Control-Allow-Origin"));

    // 9b. Configured trusted origin -> accepted, no wildcard header
    let resp_trusted =
        run_bounded("Host: localhost:9025\r\nOrigin: https://trusted-dashboard.example.test\r\n");
    assert!(
        resp_trusted.starts_with("HTTP/1.1 200 OK\r\n"),
        "Was: {}",
        resp_trusted
    );
    assert!(resp_trusted.contains("Content-Type: text/event-stream; charset=utf-8\r\n"));
    assert!(!resp_trusted.contains("Access-Control-Allow-Origin"));

    // 9c. Missing/omitted Origin header (same-origin / non-browser client compatibility) -> accepted, no CORS header
    let resp_no_origin = run_bounded("Host: localhost:9025\r\n");
    assert!(
        resp_no_origin.starts_with("HTTP/1.1 200 OK\r\n"),
        "Was: {}",
        resp_no_origin
    );
    assert!(resp_no_origin.contains("Content-Type: text/event-stream; charset=utf-8\r\n"));
    assert!(!resp_no_origin.contains("Access-Control-Allow-Origin"));

    // 10. Direct handle_sse_stream test verifies no wildcard CORS header
    let mut direct_output = Vec::new();
    HttpServer::handle_sse_stream(
        &mut direct_output,
        "T107",
        Some(&db),
        Some(temp_dir.path()),
        Some(1),
    )
    .expect("handle_sse_stream succeeds");
    let direct_str = String::from_utf8(direct_output).unwrap();
    assert!(direct_str.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(direct_str.contains("Content-Type: text/event-stream; charset=utf-8\r\n"));
    assert!(!direct_str.contains("Access-Control-Allow-Origin"));
    assert!(direct_str.contains("CONFIDENTIAL_PHASE_TELEMETRY_DETAIL_SECRET_12345"));
}

