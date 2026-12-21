#[test]
fn test_t109_web_start_rejects_prerequisite_with_non_passing_review() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    // 1. Create T1 (prerequisite) and T2 (dependent on T1)
    let req_create_t1 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "prerequisite-task"
        }))
        .unwrap(),
    };
    assert_eq!(
        HttpServer::handle_request_with_context(&req_create_t1, Some(&db), Some(active_dir)).status,
        HttpStatus::Created
    );

    let req_create_t2 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "dependent-task",
            "blocked_by": ["T1"]
        }))
        .unwrap(),
    };
    assert_eq!(
        HttpServer::handle_request_with_context(&req_create_t2, Some(&db), Some(active_dir)).status,
        HttpStatus::Created
    );

    // 2. Set T1 status.log to review complete, but verdict fail
    let t1_dir = active_dir.join("T1-prerequisite-task");
    std::fs::write(
        t1_dir.join("status.log"),
        "review:\n  status: complete\n  verdict: fail\ncommit:\n  status: pending\n",
    )
    .unwrap();

    let req_start_t2 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T2/start".into(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };

    let resp = HttpServer::handle_request_with_execution_context(
        &req_start_t2,
        Some(&db),
        Some(active_dir),
        Some(active_dir),
    );
    assert_eq!(resp.status, HttpStatus::BadRequest);
    let body_str = String::from_utf8_lossy(&resp.body);
    assert!(
        body_str.contains("Task T2 cannot be started because it depends on incomplete task(s): T1"),
        "Expected dependency rejection, got: {}",
        body_str
    );

    // Verify zero slots created, zero execution runs started
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    let active_slots = crate::slot::SlotManager::list_active_slots(&slots_dir);
    assert!(
        active_slots.is_empty(),
        "No slots should be reserved on blocked start"
    );
    assert_eq!(
        db.query_task_runs("T2").unwrap().len(),
        0,
        "No execution runs should be recorded"
    );

    // 3. Now update T1 status.log to review complete with verdict pass
    std::fs::write(
        t1_dir.join("status.log"),
        "review:\n  status: complete\n  verdict: pass\ncommit:\n  status: pending\n",
    )
    .unwrap();

    // T2 is now eligible!
    let tasks = crate::queue::TaskQueue::load_index(&active_dir.join("index.json")).unwrap();
    assert!(HttpServer::is_task_eligible("T2", active_dir, Some(&db), &tasks).is_ok());
}

#[test]
fn test_t111_web_creation_allocation_exhaustion() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(
            &index_path,
            r#"[{"code":"T4294967295","slug":"max-task","title":"Max Task","status":"PENDING","priority":"HIGH","created":"2026-11-20T00:00:00Z","last_updated":"2026-11-20T00:00:00Z","paused":false,"archived":false}]"#,
        )
        .unwrap();
    let initial_bytes = std::fs::read(&index_path).unwrap();

    let req_create = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "overflow-attempt"
        }))
        .unwrap(),
    };

    let resp = HttpServer::handle_request_with_context(&req_create, Some(&db), Some(active_dir));
    assert_eq!(resp.status, HttpStatus::Conflict);
    let body_str = String::from_utf8_lossy(&resp.body);
    assert!(
        body_str.contains("Task code allocation exhausted"),
        "Expected allocation exhausted conflict, got: {}",
        body_str
    );

    // Index remains intact and unmodified
    let final_bytes = std::fs::read(&index_path).unwrap();
    assert_eq!(initial_bytes, final_bytes);

    // No workspace scaffolding created
    let entries: Vec<_> = std::fs::read_dir(active_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1); // only index.json
}

#[test]
fn test_t113_web_creation_rejects_dependency_cycle() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    // 1. Create T1 with forward reference to T2 -> Created
    let req_t1 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "first",
            "blocked_by": ["T2"]
        }))
        .unwrap(),
    };
    let resp_t1 = HttpServer::handle_request_with_context(&req_t1, Some(&db), Some(active_dir));
    assert_eq!(resp_t1.status, HttpStatus::Created);
    let index_snapshot = std::fs::read(&index_path).unwrap();

    // 2. Create T2 with prerequisite T1 -> BadRequest with cycle diagnostic
    let req_t2 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "second",
            "blocked_by": ["T1"]
        }))
        .unwrap(),
    };
    let resp_t2 = HttpServer::handle_request_with_context(&req_t2, Some(&db), Some(active_dir));
    assert_eq!(resp_t2.status, HttpStatus::BadRequest);
    let body_str = String::from_utf8_lossy(&resp_t2.body);
    assert!(
        body_str.contains("Dependency cycle detected: T2 -> T1 -> T2"),
        "Expected cycle error, got: {}",
        body_str
    );

    // Index remains unchanged
    assert_eq!(std::fs::read(&index_path).unwrap(), index_snapshot);
    // T2 directory must not exist
    assert!(!active_dir.join("T2-second").exists());
}

#[test]
fn test_t115_preserve_task_identities_after_web_deletion() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    // 1. Create T1 ("original") via POST /api/tasks
    let req_create1 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "original"
        }))
        .unwrap(),
    };
    let resp_create1 =
        HttpServer::handle_request_with_context(&req_create1, Some(&db), Some(active_dir));
    assert_eq!(resp_create1.status, HttpStatus::Created);
    let created1: crate::model::TaskEntry = serde_json::from_slice(&resp_create1.body).unwrap();
    assert_eq!(created1.code.as_str(), "T1");

    // Verify T1 directory created
    assert!(active_dir.join("T1-original").exists());

    // 2. Delete T1 via POST /api/tasks/T1/delete
    let req_del = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/delete".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_del = HttpServer::handle_request_with_context(&req_del, Some(&db), Some(active_dir));
    assert_eq!(resp_del.status, HttpStatus::Ok);

    // Verify T1 moved to .bin/T1-original and removed from active_dir
    assert!(!active_dir.join("T1-original").exists());
    assert!(active_dir.join(".bin").join("T1-original").exists());

    // 3. Create replacement task ("replacement") via POST /api/tasks
    let req_create2 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "replacement"
        }))
        .unwrap(),
    };
    let resp_create2 =
        HttpServer::handle_request_with_context(&req_create2, Some(&db), Some(active_dir));
    assert_eq!(resp_create2.status, HttpStatus::Created);
    let created2: crate::model::TaskEntry = serde_json::from_slice(&resp_create2.body).unwrap();
    assert_eq!(
        created2.code.as_str(),
        "T2",
        "Replacement must allocate fresh code T2 rather than reusing T1"
    );

    // Verify both .bin/T1-original and T2-replacement exist simultaneously
    assert!(active_dir.join(".bin").join("T1-original").exists());
    assert!(active_dir.join("T2-replacement").exists());

    // 4. GET /api/tasks returns T2 (not empty or hidden)
    let req_get = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_get = HttpServer::handle_request_with_context(&req_get, Some(&db), Some(active_dir));
    assert_eq!(resp_get.status, HttpStatus::Ok);
    let active_tasks: Vec<crate::model::TaskEntry> =
        serde_json::from_slice(&resp_get.body).unwrap();
    assert_eq!(active_tasks.len(), 1);
    assert_eq!(active_tasks[0].code.as_str(), "T2");
    assert_eq!(active_tasks[0].slug, "replacement");

    // 5. Query bin tasks retains T1 with original slug "original"
    let bin_tasks = db.query_bin_tasks().unwrap();
    assert_eq!(bin_tasks.len(), 1);
    assert_eq!(bin_tasks[0].code.as_str(), "T1");
    assert_eq!(bin_tasks[0].slug, "original");

    // 6. Purge recycle bin and create T3
    let req_purge = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/bin/empty".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_purge =
        HttpServer::handle_request_with_context(&req_purge, Some(&db), Some(active_dir));
    assert_eq!(resp_purge.status, HttpStatus::Ok);

    let req_create3 = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "third"
        }))
        .unwrap(),
    };
    let resp_create3 =
        HttpServer::handle_request_with_context(&req_create3, Some(&db), Some(active_dir));
    assert_eq!(resp_create3.status, HttpStatus::Created);
    let created3: crate::model::TaskEntry = serde_json::from_slice(&resp_create3.body).unwrap();
    assert_eq!(
        created3.code.as_str(),
        "T3",
        "Purging bin must not reset allocation sequence to T1 or T2"
    );
}

#[test]
fn test_t116_recycle_bin_move_failure_reporting_and_recovery() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let index_path = active_dir.join("index.json");
    std::fs::write(&index_path, "[]").unwrap();

    // 1. Create T1 ("original") via POST /api/tasks
    let req_create = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "original"
        }))
        .unwrap(),
    };
    let resp_create =
        HttpServer::handle_request_with_context(&req_create, Some(&db), Some(active_dir));
    assert_eq!(resp_create.status, HttpStatus::Created);
    let task_dir = active_dir.join("T1-original");
    assert!(task_dir.is_dir());
    let spec_file = task_dir.join("requirement-spec.md");
    std::fs::write(&spec_file, "# T1 Original Spec\n").unwrap();

    // 2. Block .bin path with a regular file
    let bin_path = active_dir.join(".bin");
    std::fs::write(&bin_path, "blocking regular file").unwrap();

    // 3. Attempt POST /api/tasks/T1/delete -> must fail with error, NOT 200 OK
    let req_del = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/delete".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_del = HttpServer::handle_request_with_context(&req_del, Some(&db), Some(active_dir));
    assert_eq!(resp_del.status, HttpStatus::InternalServerError);

    // Verification: task workspace, spec, index.json, and SQLite state must remain active and intact
    assert!(
        task_dir.is_dir(),
        "Workspace must remain in active_dir on failed delete"
    );
    assert!(spec_file.is_file(), "Specification must remain intact");
    let active_tasks: Vec<crate::model::TaskEntry> =
        crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        active_tasks.len(),
        1,
        "Task must remain in index.json on failed delete"
    );
    assert_eq!(active_tasks[0].code.as_str(), "T1");
    let db_tasks = db.query_tasks().unwrap();
    assert_eq!(
        db_tasks.len(),
        1,
        "Task must remain active in database on failed delete"
    );

    // 4. Same assertion for DELETE route
    let req_del_http = HttpRequest {
        method: HttpMethod::Delete,
        path: "/api/tasks/T1".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_del_http =
        HttpServer::handle_request_with_context(&req_del_http, Some(&db), Some(active_dir));
    assert_eq!(resp_del_http.status, HttpStatus::InternalServerError);
    assert!(task_dir.is_dir());

    // 5. Unblock .bin: remove regular file and create valid .bin directory
    std::fs::remove_file(&bin_path).unwrap();
    std::fs::create_dir_all(&bin_path).unwrap();

    // 6. Delete T1 -> now succeeds
    let resp_del_ok =
        HttpServer::handle_request_with_context(&req_del, Some(&db), Some(active_dir));
    assert_eq!(resp_del_ok.status, HttpStatus::Ok);
    assert!(!task_dir.exists(), "Workspace moved out of active_dir");
    let binned_dir = bin_path.join("T1-original");
    assert!(binned_dir.is_dir(), "Workspace moved into .bin");
    assert!(binned_dir.join("requirement-spec.md").is_file());

    // 7. Create a conflicting destination file in active_dir
    std::fs::write(&task_dir, "conflicting destination file").unwrap();

    // 8. Attempt restore -> must fail with Conflict (409) rather than overwriting
    let req_restore = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/restore".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_restore_conflict =
        HttpServer::handle_request_with_context(&req_restore, Some(&db), Some(active_dir));
    assert_eq!(resp_restore_conflict.status, HttpStatus::Conflict);

    // Verification: conflicting destination untouched, binned workspace preserved, db remains deleted
    assert_eq!(
        std::fs::read_to_string(&task_dir).unwrap(),
        "conflicting destination file"
    );
    assert!(binned_dir.is_dir());
    let bin_tasks = db.query_bin_tasks().unwrap();
    assert_eq!(
        bin_tasks.len(),
        1,
        "Task must remain in recycle bin on failed restore"
    );

    // 9. Remove conflicting destination and retry restore -> succeeds completely
    std::fs::remove_file(&task_dir).unwrap();
    let resp_restore_ok =
        HttpServer::handle_request_with_context(&req_restore, Some(&db), Some(active_dir));
    assert_eq!(resp_restore_ok.status, HttpStatus::Ok);

    // Verification: task workspace restored, index updated, db restored
    assert!(task_dir.is_dir());
    assert!(spec_file.is_file());
    let restored_index: Vec<crate::model::TaskEntry> =
        crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(restored_index.len(), 1);
    assert_eq!(restored_index[0].code.as_str(), "T1");
    assert_eq!(db.query_bin_tasks().unwrap().len(), 0);
    assert_eq!(db.query_tasks().unwrap().len(), 1);
}

#[test]
fn test_t117_bin_empty_purges_transcripts_overrides_and_handles_db_failure() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let bin_path = active_dir.join(".bin");
    std::fs::create_dir_all(&bin_path).unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    // Create T1
    let req_create = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&serde_json::json!({
            "slug": "task-purge",
            "title": "Task Purge",
            "priority": "HIGH"
        }))
        .unwrap(),
    };
    let resp_create =
        HttpServer::handle_request_with_context(&req_create, Some(&db), Some(active_dir));
    assert_eq!(resp_create.status, HttpStatus::Created);

    // Record run, phase log, and CLI override
    db.record_run_start(crate::db::NewRunParams {
        run_id: "run-purge-1",
        task_code: "T1",
        slug: "task-purge",
        provider: "gemini",
        model: None,
        started_at: "2026-11-20T10:00:00Z",
    })
    .unwrap();

    db.record_phase_log(crate::db::NewPhaseLogParams {
        run_id: "run-purge-1",
        task_code: "T1",
        phase: "implement",
        status: "success",
        verdict: Some("pass"),
        log_output: Some("sensitive task transcript"),
        started_at: "2026-11-20T10:01:00Z",
        completed_at: Some("2026-11-20T10:02:00Z"),
        duration_ms: Some(60000),
    })
    .unwrap();

    db.set_task_cli_override("T1", Some("claude")).unwrap();

    // Delete T1 to move to bin
    let req_del = HttpRequest {
        method: HttpMethod::Delete,
        path: "/api/tasks/T1".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_del = HttpServer::handle_request_with_context(&req_del, Some(&db), Some(active_dir));
    assert_eq!(resp_del.status, HttpStatus::Ok);
    assert_eq!(db.query_bin_tasks().unwrap().len(), 1);

    // Install failure trigger on tasks table to simulate DB failure during bin empty
    db.execute_raw_for_test(
            "CREATE TRIGGER abort_delete_on_tasks BEFORE DELETE ON tasks BEGIN SELECT RAISE(ABORT, 'db failure simulation'); END;",
        )
        .unwrap();

    let req_empty = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/bin/empty".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };

    // When DB hard delete fails, /api/bin/empty must return 500 and preserve bin contents
    let resp_empty_err =
        HttpServer::handle_request_with_context(&req_empty, Some(&db), Some(active_dir));
    assert_eq!(resp_empty_err.status, HttpStatus::InternalServerError);
    assert_eq!(db.query_bin_tasks().unwrap().len(), 1);
    assert_eq!(db.query_phase_logs("run-purge-1").unwrap().len(), 1);
    assert_eq!(
        db.get_task_cli_override("T1").unwrap().as_deref(),
        Some("claude")
    );
    let binned_entry = bin_path.join("T1-task-purge");
    assert!(
        binned_entry.exists(),
        "Workspace in .bin must survive failed DB purge"
    );

    // Remove trigger and retry
    db.execute_raw_for_test("DROP TRIGGER abort_delete_on_tasks;")
        .unwrap();

    let resp_empty_ok =
        HttpServer::handle_request_with_context(&req_empty, Some(&db), Some(active_dir));
    assert_eq!(resp_empty_ok.status, HttpStatus::Ok);

    // Verification: bin is empty, SQLite transcripts and overrides are purged, workspace in .bin removed
    assert_eq!(db.query_bin_tasks().unwrap().len(), 0);
    assert!(db.query_phase_logs("run-purge-1").unwrap().is_empty());
    assert!(db.query_latest_phase_logs("T1").unwrap().is_empty());
    assert!(db.get_task_cli_override("T1").unwrap().is_none());
    assert!(!binned_entry.exists());
}

#[test]
fn test_t118_bin_empty_preserves_workspace_and_reports_invalid_timestamp() {
    let temp_dir = tempfile::tempdir().unwrap();
    let active_dir = temp_dir.path();
    let bin_path = active_dir.join(".bin");
    std::fs::create_dir_all(&bin_path).unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::Completed,
        priority: "MEDIUM".to_string(),
        created: "2026-11-01T00:00:00Z".to_string(),
        last_updated: "2026-11-01T00:00:00Z".to_string(),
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

    // T1 has valid UTC timestamp; T2 has invalid calendar date
    db.upsert_task(&make_task("T1", "valid-binned")).unwrap();
    db.soft_delete_task("T1", "2026-11-01T00:00:00Z").unwrap();
    let t1_bin = bin_path.join("T1-valid-binned");
    std::fs::create_dir_all(&t1_bin).unwrap();

    db.upsert_task(&make_task("T2", "invalid-binned")).unwrap();
    db.soft_delete_task("T2", "2026-02-31T00:00:00Z").unwrap();
    let t2_bin = bin_path.join("T2-invalid-binned");
    std::fs::create_dir_all(&t2_bin).unwrap();

    let req_empty = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/bin/empty".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp = HttpServer::handle_request_with_context(&req_empty, Some(&db), Some(active_dir));
    assert_eq!(resp.status, HttpStatus::Ok);

    let body: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(body["purged_count"], 1);
    assert_eq!(body["skipped_invalid"].as_array().unwrap().len(), 1);
    assert_eq!(body["skipped_invalid"][0]["task_code"], "T2");

    // T1 workspace purged, T2 workspace and DB record preserved
    assert!(!t1_bin.exists());
    assert!(
        t2_bin.is_dir(),
        "skipped invalid task workspace must survive"
    );
    let bin_after = db.query_bin_tasks().unwrap();
    assert_eq!(bin_after.len(), 1);
    assert_eq!(bin_after[0].code.as_str(), "T2");
}

#[test]
fn test_t221_board_refresh_fails_atomically_before_lifecycle_and_recovers_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db_path = active_dir.join("board.db");
    let db = crate::db::SqliteStore::open(&db_path).unwrap();

    let make_task =
        |code: &str, slug: &str, title: &str, status: crate::model::TaskStatus, updated: &str| {
            crate::model::TaskEntry {
                code: crate::model::TaskCode::new(code).unwrap(),
                slug: slug.to_string(),
                title: title.to_string(),
                status,
                priority: "MEDIUM".to_string(),
                created: "2026-10-01T00:00:00Z".to_string(),
                last_updated: updated.to_string(),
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
            }
        };

    // Seed existing T1 (archived), recent soft-deleted T4 (COALESCE check),
    // expired soft-deleted sentinel T99 (retention purge check), and old completed T98 (auto-archive check)
    let mut t1_initial = make_task(
        "T1",
        "existing-one",
        "Original T1",
        crate::model::TaskStatus::TaskStarted,
        "2026-10-02T00:00:00Z",
    );
    t1_initial.archived = true;
    t1_initial.archived_at = Some("2026-10-05T00:00:00Z".to_string());
    db.upsert_task(&t1_initial).unwrap();

    let t4_initial = make_task(
        "T4",
        "binned-recent",
        "Original T4",
        crate::model::TaskStatus::TaskStarted,
        "2026-12-07T00:00:00Z",
    );
    db.upsert_task(&t4_initial).unwrap();
    // Use a far-future timestamp so T4 is guaranteed never to expire during retention purge
    db.soft_delete_task("T4", "2099-01-01T00:00:00Z").unwrap();

    let t99_expired = make_task(
        "T99",
        "expired-sentinel",
        "Expired Sentinel",
        crate::model::TaskStatus::Completed,
        "2026-01-01T00:00:00Z",
    );
    db.upsert_task(&t99_expired).unwrap();
    db.soft_delete_task("T99", "2020-01-01T00:00:00Z").unwrap();
    let t99_bin_dir = active_dir.join(".bin").join("T99-expired-sentinel");
    std::fs::create_dir_all(&t99_bin_dir).unwrap();
    let t99_sentinel_file = t99_bin_dir.join("sentinel.txt");
    std::fs::write(&t99_sentinel_file, "preserve-on-sync-failure").unwrap();

    let t98_old_completed = make_task(
        "T98",
        "old-completed",
        "Old Completed",
        crate::model::TaskStatus::Completed,
        "2020-01-01T00:00:00Z",
    );
    db.upsert_task(&t98_old_completed).unwrap();

    // Seed a stale execution slot file to verify cleanup does not run before sync succeeds
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let stale_slot_path = slots_dir.join("slot-0.json");
    std::fs::write(
        &stale_slot_path,
        r#"{"slot":0,"pid":999999999,"task_code":"T1","acquired_at":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();

    // Write index.json in deterministic order: T1 (update) -> T2 (new) -> T3 (fails) -> T4 -> T98
    let mut t1_updated = make_task(
        "T1",
        "existing-one",
        "Updated T1",
        crate::model::TaskStatus::TaskStarted,
        "2026-12-08T00:00:00Z",
    );
    t1_updated.created = "2026-12-08T00:00:00Z".to_string();
    let t2_new = make_task(
        "T2",
        "new-two",
        "New T2",
        crate::model::TaskStatus::TaskStarted,
        "2026-12-08T00:00:00Z",
    );
    let t3_fail = make_task(
        "T3",
        "failing-three",
        "Failing T3",
        crate::model::TaskStatus::TaskStarted,
        "2026-12-08T00:00:00Z",
    );
    let t4_index = make_task(
        "T4",
        "binned-recent",
        "Updated T4",
        crate::model::TaskStatus::TaskStarted,
        "2026-12-08T00:00:00Z",
    );
    let index_path = active_dir.join("index.json");
    crate::queue::TaskQueue::save_index(
        &index_path,
        &[t1_updated, t2_new, t3_fail, t4_index, t98_old_completed],
    )
    .unwrap();

    // Install a SQLite trigger that aborts T3 insertion
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_board_t3
                 BEFORE INSERT ON tasks
                 WHEN NEW.code = 'T3'
                 BEGIN
                     SELECT RAISE(ABORT, 'simulated board sync failure');
                 END;",
        )
        .unwrap();
    }

    let req_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };

    // 1. Failing refresh returns structured HTTP 500 and aborts before lifecycle processing
    let resp_fail =
        HttpServer::handle_request_with_context(&req_tasks, Some(&db), Some(active_dir));
    assert_eq!(resp_fail.status, HttpStatus::InternalServerError);
    let err_body: serde_json::Value = serde_json::from_slice(&resp_fail.body).unwrap();
    let err_msg = err_body["error"].as_str().unwrap_or_default();
    assert!(
        err_msg.contains("synchronise") && err_msg.contains("T3"),
        "structured error must identify sync operation and failing task, got: {err_msg}"
    );

    // SQLite state rolled back completely
    let db_tasks_after_fail = db.query_tasks().unwrap();
    let t1_after_fail = db_tasks_after_fail
        .iter()
        .find(|t| t.code.as_str() == "T1")
        .unwrap();
    assert_eq!(t1_after_fail.title, "Original T1");
    assert!(t1_after_fail.archived);
    assert_eq!(
        t1_after_fail.archived_at.as_deref(),
        Some("2026-10-05T00:00:00Z")
    );
    assert!(
        !db_tasks_after_fail.iter().any(|t| t.code.as_str() == "T2"),
        "T2 must have rolled back"
    );
    assert!(
        !db_tasks_after_fail.iter().any(|t| t.code.as_str() == "T3"),
        "T3 must not have been inserted"
    );

    // Lifecycle operations did not run: expired sentinel T99 and its workspace survive,
    // old completed T98 remains unarchived, and stale slot file was not touched
    let bin_after_fail = db.query_bin_tasks().unwrap();
    assert!(
        bin_after_fail.iter().any(|t| t.code.as_str() == "T99"),
        "expired bin sentinel must survive failed sync"
    );
    assert!(
        t99_sentinel_file.is_file(),
        "expired bin workspace must survive failed sync"
    );
    let t98_after_fail = db_tasks_after_fail
        .iter()
        .find(|t| t.code.as_str() == "T98")
        .unwrap();
    assert!(
        !t98_after_fail.archived,
        "auto-archive must not run on failed sync"
    );
    assert!(
        stale_slot_path.is_file(),
        "stale slot cleanup must not run before sync succeeds"
    );

    // 2. Clear the fault and retry against the same SqliteStore
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("DROP TRIGGER fail_board_t3;").unwrap();
    }

    let resp_ok = HttpServer::handle_request_with_context(&req_tasks, Some(&db), Some(active_dir));
    assert_eq!(resp_ok.status, HttpStatus::Ok);
    let board: Vec<serde_json::Value> = serde_json::from_slice(&resp_ok.body).unwrap();
    let codes: Vec<&str> = board
        .iter()
        .filter_map(|item| item["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["T1", "T2", "T3", "T98"]);

    let t1_board = board.iter().find(|item| item["code"] == "T1").unwrap();
    assert_eq!(t1_board["title"], "Updated T1");
    let t98_board = board.iter().find(|item| item["code"] == "T98").unwrap();
    assert_eq!(
        t98_board["archived"], true,
        "auto-archive should run once sync succeeds"
    );

    // SQLite reflects the full snapshot and preserves original created / deleted_at metadata
    let db_tasks_after_ok = db.query_tasks().unwrap();
    let t1_db_ok = db_tasks_after_ok
        .iter()
        .find(|t| t.code.as_str() == "T1")
        .unwrap();
    assert_eq!(t1_db_ok.title, "Updated T1");
    assert_eq!(t1_db_ok.created, "2026-10-01T00:00:00Z");
    assert!(db_tasks_after_ok.iter().any(|t| t.code.as_str() == "T2"));
    assert!(db_tasks_after_ok.iter().any(|t| t.code.as_str() == "T3"));

    // T4 retained its SQLite deletion timestamp via COALESCE; T99 was purged normally
    let bin_after_ok = db.query_bin_tasks().unwrap();
    assert_eq!(bin_after_ok.len(), 1);
    assert_eq!(bin_after_ok[0].code.as_str(), "T4");
    assert_eq!(bin_after_ok[0].title, "Updated T4");
    assert_eq!(
        bin_after_ok[0].deleted_at.as_deref(),
        Some("2099-01-01T00:00:00Z")
    );
    assert!(
        !t99_bin_dir.exists(),
        "expired sentinel workspace should be purged after successful retry"
    );
}

#[test]
fn test_t221_board_refresh_without_sqlite_and_with_absent_index() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let req_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };

    // Absent index returns empty board both with and without SQLite
    let resp_absent_with_db =
        HttpServer::handle_request_with_context(&req_tasks, Some(&db), Some(active_dir));
    assert_eq!(resp_absent_with_db.status, HttpStatus::Ok);
    let empty_with_db: Vec<serde_json::Value> =
        serde_json::from_slice(&resp_absent_with_db.body).unwrap();
    assert!(empty_with_db.is_empty());

    let resp_absent_no_db =
        HttpServer::handle_request_with_context(&req_tasks, None, Some(active_dir));
    assert_eq!(resp_absent_no_db.status, HttpStatus::Ok);
    let empty_no_db: Vec<serde_json::Value> =
        serde_json::from_slice(&resp_absent_no_db.body).unwrap();
    assert!(empty_no_db.is_empty());

    // Populated index still renders cleanly when SQLite is unconfigured
    let t1 = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T1").unwrap(),
        slug: "index-only".to_string(),
        title: "Index Only Task".to_string(),
        status: crate::model::TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: "2026-12-08T00:00:00Z".to_string(),
        last_updated: "2026-12-08T00:00:00Z".to_string(),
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
    crate::queue::TaskQueue::save_index(&active_dir.join("index.json"), &[t1]).unwrap();

    let resp_no_db = HttpServer::handle_request_with_context(&req_tasks, None, Some(active_dir));
    assert_eq!(resp_no_db.status, HttpStatus::Ok);
    let board_no_db: Vec<serde_json::Value> = serde_json::from_slice(&resp_no_db.body).unwrap();
    assert_eq!(board_no_db.len(), 1);
    assert_eq!(board_no_db[0]["code"], "T1");
    assert_eq!(board_no_db[0]["title"], "Index Only Task");
}

#[test]
fn test_t222_prepare_workspace_handles_collisions_repairs_and_preserves_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();

    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::TaskStarted,
        priority: "MEDIUM".to_string(),
        created: "2026-12-08T00:00:00Z".to_string(),
        last_updated: "2026-12-08T00:00:00Z".to_string(),
        description: Some("Workspace preparation test".to_string()),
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

    // 1. Regular-file collision at canonical path fails and preserves original bytes
    let t1 = make_task("T1", "collision");
    let t1_file = active_dir.join("T1-collision");
    std::fs::write(&t1_file, b"keep-me-intact").unwrap();
    let err = prepare_task_workspace(active_dir, &t1).unwrap_err();
    assert!(
        err.contains("T1") && err.contains("T1-collision") && err.contains("regular file"),
        "unexpected collision error: {err}"
    );
    assert_eq!(std::fs::read(&t1_file).unwrap(), b"keep-me-intact");

    // 2. Symlink at canonical workspace path is rejected (even when pointing at a real directory)
    #[cfg(unix)]
    {
        let target_dir = active_dir.join("external-target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let t2_link = active_dir.join("T2-linked");
        std::os::unix::fs::symlink(&target_dir, &t2_link).unwrap();
        let t2 = make_task("T2", "linked");
        let err = prepare_task_workspace(active_dir, &t2).unwrap_err();
        assert!(
            err.contains("T2") && err.contains("symbolic link"),
            "unexpected symlink dir error: {err}"
        );
    }

    // 3. Ambiguous existing real directories matching the same task code are rejected
    std::fs::create_dir_all(active_dir.join("T3-alpha")).unwrap();
    std::fs::create_dir_all(active_dir.join("T3-beta")).unwrap();
    let t3 = make_task("T3", "alpha");
    let err = prepare_task_workspace(active_dir, &t3).unwrap_err();
    assert!(
        err.contains("T3") && err.contains("ambiguous"),
        "unexpected ambiguous error: {err}"
    );

    // 4. Legacy invalid slug with path separator or control character is rejected
    let t4_slash = make_task("T4", "nested/escape");
    let err = prepare_task_workspace(active_dir, &t4_slash).unwrap_err();
    assert!(
        err.contains("T4") && err.contains("single path component"),
        "unexpected invalid slug error: {err}"
    );
    let t4_ctrl = make_task("T4", "bad\nslug");
    assert!(prepare_task_workspace(active_dir, &t4_ctrl).is_err());

    // 5. Partial creation failure retains published requirement-spec.md, cleans staging files,
    //    and succeeds cleanly on retry after the conflicting status.log directory is removed
    let t5 = make_task("T5", "partial-retry");
    let t5_dir = active_dir.join("T5-partial-retry");
    std::fs::create_dir_all(t5_dir.join("status.log")).unwrap();
    let err = prepare_task_workspace(active_dir, &t5).unwrap_err();
    assert!(
        err.contains("T5") && err.contains("status.log") && err.contains("directory"),
        "unexpected status.log collision error: {err}"
    );
    let t5_spec_bytes = std::fs::read(t5_dir.join("requirement-spec.md")).unwrap();
    assert!(!t5_spec_bytes.is_empty());
    // No leftover staging files
    for entry in std::fs::read_dir(&t5_dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        assert!(
            !name.contains(".dusky-tmp-"),
            "staging file must be cleaned up: {name}"
        );
    }
    std::fs::remove_dir(t5_dir.join("status.log")).unwrap();
    let prepared_t5 = prepare_task_workspace(active_dir, &t5).unwrap();
    assert_eq!(prepared_t5, t5_dir);
    assert_eq!(
        std::fs::read(t5_dir.join("requirement-spec.md")).unwrap(),
        t5_spec_bytes,
        "retry must preserve previously published requirement-spec.md bytes"
    );
    assert!(t5_dir.join("status.log").is_file());

    // 6. Symlink or non-UTF-8 scaffold file is rejected
    let t6 = make_task("T6", "bad-scaffold");
    let t6_dir = active_dir.join("T6-bad-scaffold");
    std::fs::create_dir_all(&t6_dir).unwrap();
    std::fs::write(t6_dir.join("requirement-spec.md"), [0xff, 0xfe, 0xfd]).unwrap();
    let err = prepare_task_workspace(active_dir, &t6).unwrap_err();
    assert!(
        err.contains("T6") && err.contains("UTF-8"),
        "non-UTF-8 scaffold must fail: {err}"
    );
    #[cfg(unix)]
    {
        std::fs::remove_file(t6_dir.join("requirement-spec.md")).unwrap();
        let outside = active_dir.join("outside.md");
        std::fs::write(&outside, "# Outside").unwrap();
        std::os::unix::fs::symlink(&outside, t6_dir.join("requirement-spec.md")).unwrap();
        let err = prepare_task_workspace(active_dir, &t6).unwrap_err();
        assert!(
            err.contains("T6") && err.contains("symbolic link"),
            "symlink scaffold must fail: {err}"
        );
    }

    // 7. Existing sole code-named directory preserves custom bytes and repairs missing status.log
    let t7 = make_task("T7", "ignored-slug");
    let t7_dir = active_dir.join("T7");
    std::fs::create_dir_all(&t7_dir).unwrap();
    let custom_spec = b"# Custom T7 Spec\nExact bytes preserved!\n";
    std::fs::write(t7_dir.join("requirement-spec.md"), custom_spec).unwrap();
    let prepared_t7 = prepare_task_workspace(active_dir, &t7).unwrap();
    assert_eq!(prepared_t7, t7_dir);
    assert!(!active_dir.join("T7-ignored-slug").exists());
    assert_eq!(
        std::fs::read(t7_dir.join("requirement-spec.md")).unwrap(),
        custom_spec
    );
    assert_eq!(
        crate::flow::FlowEngine::find_task_dir(active_dir, "T7"),
        Some(t7_dir.clone())
    );
    let parsed_log =
        crate::status_log::StatusLog::load_from_file(&t7_dir.join("status.log")).unwrap();
    assert_eq!(
        parsed_log.get_stage_status(crate::model::StageKind::Requirement),
        "pending"
    );

    // 8. Fresh preparation for an indexed task without a workspace
    let t8 = make_task("T8", "fresh-task");
    let prepared_t8 = prepare_task_workspace(active_dir, &t8).unwrap();
    assert_eq!(prepared_t8, active_dir.join("T8-fresh-task"));
    assert_eq!(
        crate::flow::FlowEngine::find_task_dir(active_dir, "T8"),
        Some(prepared_t8.clone())
    );
    assert!(prepared_t8.join("requirement-spec.md").is_file());
    let parsed_t8_log =
        crate::status_log::StatusLog::load_from_file(&prepared_t8.join("status.log")).unwrap();
    assert_eq!(
        parsed_t8_log.get_stage_status(crate::model::StageKind::Requirement),
        "pending"
    );
}

#[test]
fn test_t222_direct_start_blocks_launch_on_workspace_errors_and_succeeds_after_repair() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let repo_root = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: "2026-12-08T00:00:00Z".to_string(),
        last_updated: "2026-12-08T00:00:00Z".to_string(),
        description: Some("Direct start test".to_string()),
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

    let t1 = make_task("T1", "collision");
    let t2 = make_task("T2", "bad-spec");
    let t3 = make_task("T3", "bad-status");
    let tasks = vec![t1.clone(), t2.clone(), t3.clone()];
    let index_path = active_dir.join("index.json");
    crate::queue::TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Seed three distinct filesystem collisions
    let t1_file = active_dir.join("T1-collision");
    std::fs::write(&t1_file, b"regular-file-blocker").unwrap();
    std::fs::create_dir_all(active_dir.join("T2-bad-spec/requirement-spec.md")).unwrap();
    std::fs::create_dir_all(active_dir.join("T3-bad-status/status.log")).unwrap();

    let mut launched: Vec<String> = Vec::new();
    for entry in &tasks {
        let err_resp = HttpServer::admit_indexed_task_with_launcher(
            entry,
            &tasks,
            active_dir,
            Some(repo_root),
            Some(&db),
            None,
            AdmissionSource::DirectStart,
            |_| true,
            |params, _, _| {
                launched.push(params.code.to_string());
                Ok(LaunchedWorker {
                    pid: Some(42_000),
                    slot_index: Some(0),
                    slot_acquired_at: Some("2026-12-16T12:00:00Z".into()),
                })
            },
        )
        .err()
        .expect("broken workspace must fail before launch");

        assert_eq!(err_resp.status, HttpStatus::InternalServerError);
        let body: serde_json::Value = serde_json::from_slice(&err_resp.body).unwrap();
        let err_msg = body["error"].as_str().unwrap_or_default();
        assert!(
            err_msg.contains(entry.code.as_str()),
            "error must identify task {}: {err_msg}",
            entry.code
        );
    }

    // Zero launch attempts and zero state mutations on failure
    assert!(
        launched.is_empty(),
        "launch double must record zero attempts"
    );
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    assert!(crate::slot::SlotManager::list_active_slots(&slots_dir).is_empty());
    let saved = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    for task in &saved {
        assert_eq!(
            task.pid, None,
            "failed prep must not publish PID for {}",
            task.code
        );
        assert!(db.query_task_runs(task.code.as_str()).unwrap().is_empty());
    }
    assert_eq!(std::fs::read(&t1_file).unwrap(), b"regular-file-blocker");

    // Repair T1 and retry DirectStart -> prepares workspace and launches once
    std::fs::remove_file(&t1_file).unwrap();
    let admission = HttpServer::admit_indexed_task_with_launcher(
        &t1,
        &tasks,
        active_dir,
        Some(repo_root),
        Some(&db),
        None,
        AdmissionSource::DirectStart,
        |_| true,
        |params, _, _| {
            // Verify worker resolver sees the prepared directory and valid inputs at spawn time
            let resolved = crate::flow::FlowEngine::find_task_dir(params.active_dir, params.code)
                .expect("worker must resolve prepared directory");
            assert!(resolved.join("requirement-spec.md").is_file());
            assert!(
                crate::status_log::StatusLog::load_from_file(&resolved.join("status.log")).is_ok()
            );
            launched.push(params.code.to_string());
            Ok(LaunchedWorker {
                pid: Some(42_100),
                slot_index: Some(0),
                slot_acquired_at: Some("2026-12-16T12:00:01Z".into()),
            })
        },
    )
    .expect("repaired workspace must launch");

    match admission {
        TaskAdmission::Started(resp) => {
            assert_eq!(resp.status, "running");
            assert_eq!(resp.task_code, "T1");
            assert_eq!(resp.pid, Some(42_100));
            assert_eq!(resp.slot_index, Some(0));
        }
        TaskAdmission::Queued(_) => panic!("expected direct start to launch repaired T1"),
    }
    assert_eq!(launched, vec!["T1"]);
    let saved_after = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    let t1_after = saved_after
        .iter()
        .find(|t| t.code.as_str() == "T1")
        .unwrap();
    assert_eq!(t1_after.pid, Some(42_100));
}

#[test]
fn test_t222_queued_dispatch_preserves_failed_head_allows_next_task_and_retries_repaired_head() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let repo_root = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: "2026-12-08T00:00:00Z".to_string(),
        last_updated: "2026-12-08T00:00:00Z".to_string(),
        description: Some("Queued dispatch test".to_string()),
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

    let t1 = make_task("T1", "head-collision");
    let t2 = make_task("T2", "next-ready");
    let index_path = active_dir.join("index.json");
    crate::queue::TaskQueue::save_index(&index_path, &[t1, t2]).unwrap();

    // Enqueue T1 ahead of T2 with parallelism = 1
    db.enqueue_task("T1").unwrap();
    db.enqueue_task("T2").unwrap();

    // Induce workspace preparation failure on queue head T1
    let t1_blocker = active_dir.join("T1-head-collision");
    std::fs::write(&t1_blocker, b"blocker").unwrap();

    let mut launched: Vec<String> = Vec::new();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, tasks| {
        HttpServer::admit_indexed_task_with_launcher(
            entry,
            tasks,
            active_dir,
            Some(repo_root),
            Some(&db),
            None,
            AdmissionSource::QueueDispatcher,
            |_| true,
            |params, _, _| {
                let resolved =
                    crate::flow::FlowEngine::find_task_dir(params.active_dir, params.code)
                        .expect("worker must resolve prepared directory");
                assert!(resolved.join("requirement-spec.md").is_file());
                assert!(
                    crate::status_log::StatusLog::load_from_file(&resolved.join("status.log"))
                        .is_ok()
                );
                launched.push(params.code.to_string());
                Ok(LaunchedWorker {
                    pid: Some(50_000 + launched.len() as u32),
                    slot_index: Some(0),
                    slot_acquired_at: Some("2026-12-16T12:00:02Z".into()),
                })
            },
        )
    });

    // T1 failed prep and kept its queue admission; T2 used the free capacity and launched
    assert_eq!(launched, vec!["T2"]);
    assert_eq!(
        db.queued_tasks().unwrap(),
        vec!["T1".to_string()],
        "failed head T1 must remain queued while T2 is dequeued"
    );
    let tasks_mid = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        tasks_mid
            .iter()
            .find(|t| t.code.as_str() == "T1")
            .unwrap()
            .pid,
        None
    );
    assert_eq!(
        tasks_mid
            .iter()
            .find(|t| t.code.as_str() == "T2")
            .unwrap()
            .pid,
        Some(50_001)
    );

    // Repair T1's workspace and dispatch again -> T1 launches on retry and drains queue
    std::fs::remove_file(&t1_blocker).unwrap();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, tasks| {
        HttpServer::admit_indexed_task_with_launcher(
            entry,
            tasks,
            active_dir,
            Some(repo_root),
            Some(&db),
            None,
            AdmissionSource::QueueDispatcher,
            |_| true,
            |params, _, _| {
                let resolved =
                    crate::flow::FlowEngine::find_task_dir(params.active_dir, params.code)
                        .expect("worker must resolve repaired T1 directory");
                assert!(resolved.join("requirement-spec.md").is_file());
                assert!(
                    crate::status_log::StatusLog::load_from_file(&resolved.join("status.log"))
                        .is_ok()
                );
                launched.push(params.code.to_string());
                Ok(LaunchedWorker {
                    pid: Some(50_000 + launched.len() as u32),
                    slot_index: Some(0),
                    slot_acquired_at: Some("2026-12-16T12:00:02Z".into()),
                })
            },
        )
    });

    assert_eq!(launched, vec!["T2", "T1"]);
    assert!(
        db.queued_tasks().unwrap().is_empty(),
        "T1 must dequeue after successful launch"
    );
    let tasks_end = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        tasks_end
            .iter()
            .find(|t| t.code.as_str() == "T1")
            .unwrap()
            .pid,
        Some(50_002)
    );
}

#[test]
fn test_t255_sibling_queues_isolate_board_refresh_retained_runs_and_worker_db_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path();
    let alpha = parent.join("alpha");
    let beta = parent.join("beta");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();

    let make_t1 = |slug: &str, title: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T1").unwrap(),
        slug: slug.to_string(),
        title: title.to_string(),
        status: crate::model::TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: "2026-12-08T00:00:00Z".to_string(),
        last_updated: "2026-12-08T00:00:00Z".to_string(),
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

    crate::queue::TaskQueue::save_index(
        &alpha.join("index.json"),
        &[make_t1("alpha-task", "Alpha T1")],
    )
    .unwrap();
    crate::queue::TaskQueue::save_index(
        &beta.join("index.json"),
        &[make_t1("beta-task", "Beta T1")],
    )
    .unwrap();

    let res_alpha = crate::db::prepare_default_queue_database(&alpha).unwrap();
    let res_beta = crate::db::prepare_default_queue_database(&beta).unwrap();
    assert_eq!(res_alpha.db_path(), alpha.join("dusky.db").as_path());
    assert_eq!(res_beta.db_path(), beta.join("dusky.db").as_path());

    let db_alpha = crate::db::SqliteStore::open(res_alpha.db_path()).unwrap();
    let db_beta = crate::db::SqliteStore::open(res_beta.db_path()).unwrap();
    assert!(!parent.join("dusky.db").exists());

    db_alpha
        .record_run_start(crate::db::NewRunParams {
            run_id: "run-alpha-only",
            task_code: "T1",
            slug: "T1-alpha-task",
            provider: "gemini",
            model: None,
            started_at: "2026-12-08T01:00:00Z",
        })
        .unwrap();
    db_beta
        .record_run_start(crate::db::NewRunParams {
            run_id: "run-beta-only",
            task_code: "T1",
            slug: "T1-beta-task",
            provider: "gemini",
            model: None,
            started_at: "2026-12-08T02:00:00Z",
        })
        .unwrap();

    // Refresh both boards and inspect /api/runs?task=T1
    let req_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let req_runs = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/runs".into(),
        query: Some("task=T1".into()),
        headers: browser_headers(),
        body: Vec::new(),
    };

    let resp_alpha_tasks =
        HttpServer::handle_request_with_context(&req_tasks, Some(&db_alpha), Some(&alpha));
    assert_eq!(resp_alpha_tasks.status, HttpStatus::Ok);
    let resp_beta_tasks =
        HttpServer::handle_request_with_context(&req_tasks, Some(&db_beta), Some(&beta));
    assert_eq!(resp_beta_tasks.status, HttpStatus::Ok);

    let alpha_tasks = db_alpha.query_tasks().unwrap();
    let beta_tasks = db_beta.query_tasks().unwrap();
    assert_eq!(alpha_tasks[0].slug, "alpha-task");
    assert_eq!(alpha_tasks[0].title, "Alpha T1");
    assert_eq!(beta_tasks[0].slug, "beta-task");
    assert_eq!(beta_tasks[0].title, "Beta T1");

    let resp_alpha_runs =
        HttpServer::handle_request_with_context(&req_runs, Some(&db_alpha), Some(&alpha));
    let alpha_runs_json: serde_json::Value = serde_json::from_slice(&resp_alpha_runs.body).unwrap();
    let alpha_run_ids: Vec<&str> = alpha_runs_json
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["run_id"].as_str())
        .collect();
    assert_eq!(alpha_run_ids, vec!["run-alpha-only"]);

    let resp_beta_runs =
        HttpServer::handle_request_with_context(&req_runs, Some(&db_beta), Some(&beta));
    let beta_runs_json: serde_json::Value = serde_json::from_slice(&resp_beta_runs.body).unwrap();
    let beta_run_ids: Vec<&str> = beta_runs_json
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["run_id"].as_str())
        .collect();
    assert_eq!(beta_run_ids, vec!["run-beta-only"]);

    // Worker database hand-off forwards each queue's own SQLite path
    let cmd_alpha = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: parent,
        active_dir: &alpha,
        code: "T1",
        provider: "gemini",
        db_path: HttpServer::worker_database_path(Some(&db_alpha), None),
        run_id: Some("run-alpha-worker"),
        settings_path: None,
        provider_args: None,
        session_mode: None,
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args_alpha: Vec<String> = cmd_alpha
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    let db_idx_alpha = args_alpha.iter().position(|a| a == "--db").unwrap();
    assert_eq!(
        Path::new(&args_alpha[db_idx_alpha + 1]),
        alpha.join("dusky.db")
    );

    let cmd_beta = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: parent,
        active_dir: &beta,
        code: "T1",
        provider: "gemini",
        db_path: HttpServer::worker_database_path(Some(&db_beta), None),
        run_id: Some("run-beta-worker"),
        settings_path: None,
        provider_args: None,
        session_mode: None,
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args_beta: Vec<String> = cmd_beta
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    let db_idx_beta = args_beta.iter().position(|a| a == "--db").unwrap();
    assert_eq!(
        Path::new(&args_beta[db_idx_beta + 1]),
        beta.join("dusky.db")
    );

    // Reopening both queues retains their independent associations
    drop(db_alpha);
    drop(db_beta);
    assert_eq!(
        crate::db::prepare_default_queue_database(&alpha).unwrap(),
        crate::db::QueueDatabaseResolution::ExistingQueueDb(alpha.join("dusky.db"))
    );
    assert_eq!(
        crate::db::prepare_default_queue_database(&beta).unwrap(),
        crate::db::QueueDatabaseResolution::ExistingQueueDb(beta.join("dusky.db"))
    );
    let reopened_alpha = crate::db::SqliteStore::open(alpha.join("dusky.db")).unwrap();
    let reopened_beta = crate::db::SqliteStore::open(beta.join("dusky.db")).unwrap();
    assert_eq!(reopened_alpha.query_tasks().unwrap()[0].slug, "alpha-task");
    assert_eq!(reopened_beta.query_tasks().unwrap()[0].slug, "beta-task");
    assert_eq!(
        reopened_alpha.query_task_runs("T1").unwrap()[0].run_id,
        "run-alpha-only"
    );
    assert_eq!(
        reopened_beta.query_task_runs("T1").unwrap()[0].run_id,
        "run-beta-only"
    );
}

#[test]
fn test_t267_served_ui_includes_session_bound_inspector_guards() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("function isCurrentInspectorSession(sessionId, code)"));
    assert!(html.contains("function isCurrentInspectorRefresh(sessionId, refreshSeq, code)"));
    assert!(html.contains("function resetInspectorViewState(code)"));
    assert!(html.contains("if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;"));
    assert!(html.contains("connectLiveStream(code, sessionId);"));
}

#[test]
#[ignore = "requires Node.js to execute the shipped inspector script"]
fn test_t267_inspector_responses_stay_bound_to_active_session() {
    let fixture = tempfile::tempdir().expect("create inspector fixture");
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
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t267_inspector_session_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run inspector session fixture with Node.js");
    assert!(
        output.status.success(),
        "inspector session fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t279_dispatch_reaps_stale_dead_slot_and_drains_queue() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let now = "2026-12-16T12:00:00Z";
    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: slug.to_string(),
        status: crate::model::TaskStatus::Backlog,
        priority: "HIGH".to_string(),
        created: now.to_string(),
        last_updated: now.to_string(),
        description: Some("T279 stale slot drain".to_string()),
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
    let index_path = active_dir.join("index.json");
    crate::queue::TaskQueue::save_index(
        &index_path,
        &[make_task("T1", "first"), make_task("T2", "second")],
    )
    .unwrap();
    db.enqueue_task("T1").unwrap();
    db.enqueue_task("T2").unwrap();

    // Plant a stale slot lock owned by a definitively dead PID.
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let stale = crate::slot::ExecutionSlotInfo {
        slot_index: 0,
        task_code: "T99".to_string(),
        pid: 99_999_999,
        acquired_at: now.to_string(),
        token: Some("stale-token".to_string()),
        worktree_key: None,
    };
    std::fs::write(
        slots_dir.join("slot-0.lock"),
        serde_json::to_string_pretty(&stale).unwrap(),
    )
    .unwrap();

    let mut launched = Vec::new();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, tasks| {
        HttpServer::admit_indexed_task_with_launcher(
            entry,
            tasks,
            active_dir,
            Some(active_dir),
            Some(&db),
            None,
            AdmissionSource::QueueDispatcher,
            |_| true,
            |params, _, _| {
                launched.push(params.code.to_string());
                Ok(LaunchedWorker {
                    pid: Some(61_000 + launched.len() as u32),
                    slot_index: Some(0),
                    slot_acquired_at: Some("2026-12-16T12:00:03Z".into()),
                })
            },
        )
    });

    assert!(
        !slots_dir.join("slot-0.lock").exists(),
        "stale dead-PID slot lock must be reaped before counting capacity"
    );
    assert_eq!(
        launched,
        vec!["T1"],
        "single-slot dispatch must launch exactly the FIFO head once stale slot is reaped"
    );
    assert_eq!(db.queued_tasks().unwrap(), vec!["T2".to_string()]);
}

#[test]
fn test_t279_in_flight_unparseable_slot_prevents_doomed_spawns() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let now = "2026-12-16T12:00:00Z";
    let t1 = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T1").unwrap(),
        slug: "waiting".to_string(),
        title: "Waiting".to_string(),
        status: crate::model::TaskStatus::Backlog,
        priority: "HIGH".to_string(),
        created: now.to_string(),
        last_updated: now.to_string(),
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
    crate::queue::TaskQueue::save_index(&active_dir.join("index.json"), &[t1]).unwrap();
    db.enqueue_task("T1").unwrap();

    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let in_flight = slots_dir.join("slot-0.lock");
    std::fs::write(&in_flight, b"").unwrap();

    let mut admit_calls = 0usize;
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |_entry, _tasks| {
        admit_calls += 1;
        Err(HttpResponse::error(
            HttpStatus::TooManyRequests,
            "should not be called while slot is reserved",
        ))
    });

    assert_eq!(
        admit_calls, 0,
        "occupied in-flight reservation must prevent doomed dispatch attempts"
    );
    assert!(
        in_flight.exists(),
        "T98 invariant: in-flight reservation file must not be removed"
    );
    assert_eq!(db.queued_tasks().unwrap(), vec!["T1".to_string()]);
}

#[test]
fn test_t279_dispatch_dequeues_completed_and_archived_tasks_without_relaunch() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let now = "2026-12-16T12:00:00Z";
    let make_task =
        |code: &str, status: crate::model::TaskStatus, archived: bool| crate::model::TaskEntry {
            code: crate::model::TaskCode::new(code).unwrap(),
            slug: format!("task-{code}"),
            title: format!("Task {code}"),
            status,
            priority: "HIGH".to_string(),
            created: now.to_string(),
            last_updated: now.to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived,
            started_at: None,
            archived_at: archived.then(|| now.to_string()),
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
    crate::queue::TaskQueue::save_index(
        &active_dir.join("index.json"),
        &[
            make_task("T1", crate::model::TaskStatus::TaskCompleted, false),
            make_task("T2", crate::model::TaskStatus::Backlog, true),
            make_task("T3", crate::model::TaskStatus::Backlog, false),
        ],
    )
    .unwrap();
    db.enqueue_task("T1").unwrap();
    db.enqueue_task("T2").unwrap();
    db.enqueue_task("T3").unwrap();

    let mut launched = Vec::new();
    HttpServer::dispatch_waiting_tasks(&db, active_dir, |entry, tasks| {
        HttpServer::admit_indexed_task_with_launcher(
            entry,
            tasks,
            active_dir,
            Some(active_dir),
            Some(&db),
            None,
            AdmissionSource::QueueDispatcher,
            |_| true,
            |params, _, _| {
                launched.push(params.code.to_string());
                Ok(LaunchedWorker {
                    pid: Some(62_000),
                    slot_index: Some(0),
                    slot_acquired_at: Some("2026-12-16T12:00:04Z".into()),
                })
            },
        )
    });

    assert_eq!(
        launched,
        vec!["T3"],
        "completed and archived queue entries must be skipped and dequeued so T3 starts"
    );
    assert!(
        db.queued_tasks().unwrap().is_empty(),
        "T1, T2 (stale terminal/archived) and T3 (started) must all leave execution_queue"
    );
}

#[test]
fn test_t279_completion_and_launch_state_prevent_stale_pid_and_status_regression() {
    let dir = tempfile::tempdir().unwrap();
    let index_path = dir.path().join("index.json");
    let now = "2026-12-16T12:00:00Z";
    let code = crate::model::TaskCode::new("T1").unwrap();
    let entry = crate::model::TaskEntry {
        code: code.clone(),
        slug: "fast-task".to_string(),
        title: "Fast task".to_string(),
        status: crate::model::TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: now.to_string(),
        last_updated: now.to_string(),
        description: None,
        commit: None,
        user_input: Some("REQUIRED".to_string()),
        paused: true,
        pid: Some(42_424),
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
    crate::queue::TaskQueue::save_index(&index_path, &[entry]).unwrap();

    // Completing the task must clear pid, paused, and user_input.
    assert!(crate::queue::TaskQueue::complete_task(
        &index_path,
        &code,
        Some("abc1234".into()),
        now,
        None,
    )
    .unwrap());
    let after_complete = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_complete[0].status,
        crate::model::TaskStatus::TaskCompleted
    );
    assert_eq!(after_complete[0].pid, None);
    assert!(!after_complete[0].paused);
    assert_eq!(after_complete[0].user_input, None);

    // Late post-spawn launch recording must never regress TASK_COMPLETED back to TASK_STARTED.
    crate::queue::TaskQueue::record_task_launched(
        &index_path,
        &code,
        Some(42_424),
        Some("2026-12-16T12:01:00Z"),
    )
    .unwrap();
    let after_late_record = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_late_record[0].status,
        crate::model::TaskStatus::TaskCompleted
    );
    assert_eq!(after_late_record[0].pid, None);
}

#[test]
fn test_t281_started_at_unset_before_slot_and_recorded_once_on_slot_assignment() {
    let dir = tempfile::tempdir().unwrap();
    let active_dir = dir.path();
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let request = |method, path: &str, body: Vec<u8>| HttpRequest {
        method,
        path: path.into(),
        query: None,
        headers: browser_headers(),
        body,
    };

    // 1. Creating tasks leaves started_at unset.
    for slug in ["slot-target", "queued-only"] {
        let create = request(
            HttpMethod::Post,
            "/api/tasks",
            serde_json::to_vec(&serde_json::json!({ "slug": slug })).unwrap(),
        );
        assert_eq!(
            HttpServer::handle_request_with_context(&create, Some(&db), Some(active_dir)).status,
            HttpStatus::Created
        );
    }

    let index_path = active_dir.join("index.json");
    let after_create = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(after_create[0].started_at, None);
    assert_eq!(after_create[1].started_at, None);

    // 2. Transitioning status metadata to TASK_STARTED without assigning a slot leaves started_at unset.
    let t1_code = crate::model::TaskCode::new("T1").unwrap();
    crate::queue::TaskQueue::update_task_execution_state(
        &index_path,
        &t1_code,
        Some(crate::model::TaskStatus::TaskStarted),
        Some(true),
        None,
    )
    .unwrap();
    let after_meta_transition = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_meta_transition[0].status,
        crate::model::TaskStatus::TaskStarted
    );
    assert_eq!(
        after_meta_transition[0].started_at, None,
        "metadata transition to TASK_STARTED without a slot must not set started_at"
    );

    // 3. Pressing Start on T2 while slot 0 is occupied queues T2 and immediately records started_at.
    let slots_dir = crate::slot::SlotManager::slots_dir(active_dir);
    crate::slot::SlotManager::acquire_slot(&slots_dir, 1, "T99", std::process::id(), None).unwrap();
    let tasks_snap = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    let t2_entry = tasks_snap.iter().find(|t| t.code.as_str() == "T2").unwrap();
    let queued = HttpServer::admit_indexed_task_with_launcher(
        t2_entry,
        &tasks_snap,
        active_dir,
        Some(active_dir),
        Some(&db),
        None,
        AdmissionSource::DirectStart,
        |_| true,
        |_, _, _| panic!("queued admission must not spawn worker"),
    )
    .expect("T2 must queue when slot is full");
    assert!(matches!(queued, TaskAdmission::Queued(_)));
    let after_queue = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    let t2_started = after_queue
        .iter()
        .find(|t| t.code.as_str() == "T2")
        .unwrap()
        .started_at
        .clone();
    assert!(
        t2_started.is_some(),
        "pressing Start on T2 must record started_at immediately even when queued"
    );

    // 4. Assigning a slot to T1 records started_at in both index.json and SQLite.
    crate::slot::SlotManager::release_slot_for_task(&slots_dir, "T99");
    let first_slot_ts = "2026-12-16T10:15:30Z";
    let t1_entry = tasks_snap.iter().find(|t| t.code.as_str() == "T1").unwrap();
    let started = HttpServer::admit_indexed_task_with_launcher(
        t1_entry,
        &tasks_snap,
        active_dir,
        Some(active_dir),
        Some(&db),
        None,
        AdmissionSource::QueueDispatcher,
        |_| true,
        |_, _, _| {
            Ok(LaunchedWorker {
                pid: Some(71_001),
                slot_index: Some(0),
                slot_acquired_at: Some(first_slot_ts.to_string()),
            })
        },
    )
    .expect("T1 admission must succeed");
    assert!(matches!(started, TaskAdmission::Started(_)));

    let after_first_slot = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_first_slot[0].started_at.as_deref(),
        Some(first_slot_ts),
        "slot assignment must record started_at in index.json"
    );
    assert_eq!(
        db.query_tasks()
            .unwrap()
            .iter()
            .find(|t| t.code.as_str() == "T1")
            .unwrap()
            .started_at
            .as_deref(),
        Some(first_slot_ts),
        "slot assignment must record started_at in SQLite"
    );

    // 5. Re-assigning a slot on retry/restart preserves the original initial started_at.
    let second_slot_ts = "2026-12-16T11:45:00Z";
    let _ = HttpServer::admit_indexed_task_with_launcher(
        &after_first_slot[0],
        &after_first_slot,
        active_dir,
        Some(active_dir),
        Some(&db),
        None,
        AdmissionSource::QueueDispatcher,
        |_| true,
        |_, _, _| {
            Ok(LaunchedWorker {
                pid: Some(71_002),
                slot_index: Some(0),
                slot_acquired_at: Some(second_slot_ts.to_string()),
            })
        },
    )
    .expect("second T1 admission must succeed");
    let after_second_slot = crate::queue::TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_second_slot[0].started_at.as_deref(),
        Some(first_slot_ts),
        "re-assigning a slot must preserve the initial started_at timestamp"
    );

    // 6. GET /api/tasks restores durable started_at from SQLite if index.json omits it.
    crate::queue::TaskQueue::update_index(&index_path, |tasks| {
        tasks[0].started_at = None;
        Ok(())
    })
    .unwrap();
    let list_req = request(HttpMethod::Get, "/api/tasks", vec![]);
    let list_resp = HttpServer::handle_request_with_context(&list_req, Some(&db), Some(active_dir));
    assert_eq!(list_resp.status, HttpStatus::Ok);
    let cards: Vec<serde_json::Value> = serde_json::from_slice(&list_resp.body).unwrap();
    assert_eq!(cards[0]["started_at"], first_slot_ts);
    assert_eq!(cards[1]["started_at"].as_str(), t2_started.as_deref());
    assert!(cards[0]["created_at"].as_str().is_some());
    assert!(cards[0]["backlog_duration_ms"].as_u64().is_some());
}

#[test]
fn test_t281_served_ui_renders_started_at_controls() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("id=\"inspector-started-at\""));
    assert!(html.contains("function updateInspectorStartDate(code)"));
    assert!(html.contains("class=\"card-time\""));
    assert!(html.contains("Started: "));
    assert!(html.contains("Not started"));
}

#[test]
#[ignore = "requires Node.js to execute the shipped board and inspector script"]
fn test_t281_board_and_inspector_display_slot_started_at() {
    let fixture = tempfile::tempdir().expect("create started_at fixture");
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

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t281_started_at_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run started_at fixture with Node.js");
    assert!(
        output.status.success(),
        "started_at fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t280_served_ui_includes_card_order_state_classes_and_retry_height() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains(".task-card.queued-card"));
    assert!(html.contains(".task-card.completed-card"));
    assert!(html.contains(".btn-card-action.btn-card-retry"));
    assert!(html.contains("height: 28px;"));
    assert!(html.contains("function compareTasksByLastUpdatedDesc(a, b)"));
}

#[test]
#[ignore = "requires Node.js to execute the shipped board script"]
fn test_t280_board_orders_by_last_updated_and_applies_state_styling() {
    let fixture = tempfile::tempdir().expect("create board order/styling fixture");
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
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t280_board_order_and_styling_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run board order/styling fixture with Node.js");
    assert!(
        output.status.success(),
        "board order/styling fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t283_served_ui_includes_duration_column_action_policy_and_live_sync() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("<th>Duration</th>"));
    assert!(html.contains("function formatStepDuration("));
    assert!(html.contains("function getStageActionPolicy("));
    assert!(html.contains("function computeInspectorStepRows()"));
    assert!(html.contains("liveInspectorPhaseUpdates[normPhase] = log;"));
}

#[test]
#[ignore = "requires Node.js to execute the shipped inspector script"]
fn test_t283_inspector_live_step_sync_duration_and_action_rules() {
    let fixture = tempfile::tempdir().expect("create inspector steps fixture");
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
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/t283_inspector_steps_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run inspector steps fixture with Node.js");
    assert!(
        output.status.success(),
        "inspector steps fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t284_served_ui_supports_phase_tab_markdown_preview() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains(".phase-markdown-preview"));
    assert!(html.contains("function setInspectorPhaseViewMode(mode)"));
    assert!(html.contains("id=\"active-phase-preview\""));
    assert!(html.contains("id=\"phase-view-preview-btn\""));
    assert!(html.contains("id=\"phase-view-source-btn\""));
    assert!(html.contains("renderMarkdown(previewEl, rawOutput);"));
}

#[test]
#[ignore = "requires Node.js and Playwright to verify Markdown preview in phase tabs"]
fn test_t284_phase_tabs_render_sanitised_markdown_preview_with_source_toggle() {
    let fixture = tempfile::tempdir().expect("create phase markdown fixture");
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

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::copy(
        manifest_dir.join("assets/vendor/marked.js"),
        fixture.path().join("marked.js"),
    )
    .unwrap();
    std::fs::copy(
        manifest_dir.join("assets/vendor/purify.js"),
        fixture.path().join("purify.js"),
    )
    .unwrap();

    let script = manifest_dir.join("tests/t284_phase_markdown_preview_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run phase markdown preview fixture with Node.js");
    assert!(
        output.status.success(),
        "phase markdown preview fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t285_served_ui_supports_modal_escape_and_backdrop_dismissal() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("function isInspectorFullscreen()"));
    assert!(html.contains("const MODAL_DISMISS_REGISTRY = ["));
    assert!(html.contains("function handleModalBackdropClick(event)"));
    assert!(html.contains("function handleModalEscapeKeydown(event)"));
}

#[test]
#[ignore = "requires Node.js and Playwright to verify modal Escape and backdrop dismissal"]
fn test_t285_modals_dismiss_on_escape_and_backdrop_except_fullscreen_inspector() {
    let fixture = tempfile::tempdir().expect("create modal dismiss fixture");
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

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = manifest_dir.join("tests/t285_modal_dismiss_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run modal dismiss fixture with Node.js");
    assert!(
        output.status.success(),
        "modal dismiss fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t286_served_ui_includes_question_callouts_audit_table_and_wwsd_controls() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("card-question-callout"));
    assert!(html.contains("id=\"inspector-question-banner\""));
    assert!(html.contains("id=\"inspector-chat-history-container\""));
    assert!(html.contains("id=\"answer-promote-wwsd\""));
    assert!(html.contains("What Would Self Do? (WWSD)"));
    assert!(html.contains("function promoteAuditEntryToWwsd(idx)"));
    assert!(html.contains("/api/wwsd/promote"));
    assert!(html.contains("/api/wwsd/synthesize"));
    assert!(html.contains(r#"id="wwsd-preview-modal""#));
    assert!(html.contains("function openWwsdPreviewModal("));
}

#[test]
fn test_t286_chat_history_pending_question_and_wwsd_promotion_api() {
    static WWSD_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    struct WwsdEnvGuard(Option<String>);
    impl Drop for WwsdEnvGuard {
        fn drop(&mut self) {
            match self.0.as_ref() {
                Some(val) => std::env::set_var(crate::wwsd::WWSD_PATH_ENV, val),
                None => std::env::remove_var(crate::wwsd::WWSD_PATH_ENV),
            }
        }
    }
    let _lock = WWSD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_env = std::env::var(crate::wwsd::WWSD_PATH_ENV).ok();
    let _guard = WwsdEnvGuard(prev_env);

    let fixture = tempfile::tempdir().expect("create t286 api fixture");
    let active_dir = fixture.path();
    let wwsd_path = active_dir.join("isolated-wwsd");
    std::env::set_var(crate::wwsd::WWSD_PATH_ENV, &wwsd_path);

    let task_dir = active_dir.join("T1-wwsd-api");
    std::fs::create_dir(&task_dir).unwrap();
    std::fs::write(
        task_dir.join(".waiting-answer"),
        "Should API errors return structured JSON?",
    )
    .unwrap();
    std::fs::write(
            active_dir.join("index.json"),
            br#"[{"code":"T1","slug":"wwsd-api","title":"WWSD API","status":"DESIGN_IN_PROGRESS","priority":"HIGH","created":"2026-12-16T09:00:00Z","last_updated":"2026-12-16T09:00:00Z","userInput":"REQUIRED"}]"#,
        )
        .unwrap();

    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    db.record_commentary(crate::db::NewCommentaryParams {
        task_code: "T1",
        target_phase: "design",
        commentary: "Prefer Australian English in user-facing copy.",
        author: "operator",
        created_at: "2026-12-16T09:01:00Z",
    })
    .unwrap();

    // 1. GET /api/tasks includes pending_question
    let req_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_tasks =
        HttpServer::handle_request_with_context(&req_tasks, Some(&db), Some(active_dir));
    assert_eq!(resp_tasks.status, HttpStatus::Ok);
    let tasks_json: serde_json::Value = serde_json::from_slice(&resp_tasks.body).unwrap();
    assert_eq!(
        tasks_json[0]["pending_question"].as_str(),
        Some("Should API errors return structured JSON?")
    );

    // 2. GET /api/tasks/T1/chat-history lists steering commentary followed by pending question
    let req_history = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/chat-history".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_hist =
        HttpServer::handle_request_with_context(&req_history, Some(&db), Some(active_dir));
    assert_eq!(resp_hist.status, HttpStatus::Ok);
    let hist: Vec<ChatAuditEntry> = serde_json::from_slice(&resp_hist.body).unwrap();
    assert_eq!(hist.len(), 2);
    assert_eq!(hist[0].kind, "commentary");
    assert!(!hist[0].promoted_to_wwsd);
    assert_eq!(hist[1].kind, "question");
    assert_eq!(hist[1].status, "pending");
    assert_eq!(hist[1].message, "Should API errors return structured JSON?");

    // 3. POST /api/tasks/T1/input records answer; WWSD uses synthesised preview + promote
    let req_answer = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/input".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&TaskInputAnswerRequest {
            answer: "Always return structured JSON error objects.".to_string(),
            question_id: None,
            operator: Some("lead".to_string()),
            promote_to_wwsd: false,
        })
        .unwrap(),
    };
    let resp_ans =
        HttpServer::handle_request_with_context(&req_answer, Some(&db), Some(active_dir));
    assert_eq!(resp_ans.status, HttpStatus::Ok);
    assert!(!wwsd_path.is_file());

    let req_synth = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/wwsd/synthesize".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&crate::server::http::WwsdSynthesizeRequest {
            task_code: Some("T1".to_string()),
            question: Some("Should API errors return structured JSON?".to_string()),
            decision: "Always return structured JSON error objects.".to_string(),
        })
        .unwrap(),
    };
    let resp_synth =
        HttpServer::handle_request_with_context(&req_synth, Some(&db), Some(active_dir));
    assert_eq!(resp_synth.status, HttpStatus::Ok);
    let synth: crate::server::http::WwsdSynthesizeResponse =
        serde_json::from_slice(&resp_synth.body).unwrap();
    assert!(synth.generalizable);

    let req_promote_answer = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/wwsd/promote".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&PromoteWwsdRequest {
            task_code: Some("T1".to_string()),
            question: Some("Should API errors return structured JSON?".to_string()),
            decision: synth.principle,
            scope: Some("global".to_string()),
            omit_task_code: true,
        })
        .unwrap(),
    };
    let resp_promote_answer =
        HttpServer::handle_request_with_context(&req_promote_answer, Some(&db), Some(active_dir));
    assert_eq!(resp_promote_answer.status, HttpStatus::Ok);
    assert!(wwsd_path.is_file());

    // 4. POST /api/wwsd/promote promotes steering commentary entry & GET /api/wwsd returns both
    let req_promote = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/wwsd/promote".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&PromoteWwsdRequest {
            task_code: Some("T1".to_string()),
            question: None,
            decision: "Prefer Australian English in user-facing copy.".to_string(),
            scope: Some("global".to_string()),
            omit_task_code: false,
        })
        .unwrap(),
    };
    let resp_promote =
        HttpServer::handle_request_with_context(&req_promote, Some(&db), Some(active_dir));
    assert_eq!(resp_promote.status, HttpStatus::Ok);
    let promote_res: PromoteWwsdResponse = serde_json::from_slice(&resp_promote.body).unwrap();
    assert_eq!(promote_res.status, "promoted");
    assert!(!promote_res.already_present);

    let req_wwsd = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/wwsd".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp_wwsd = HttpServer::handle_request_with_context(&req_wwsd, Some(&db), Some(active_dir));
    assert_eq!(resp_wwsd.status, HttpStatus::Ok);
    let wwsd_doc: WwsdDocumentResponse = serde_json::from_slice(&resp_wwsd.body).unwrap();
    assert!(wwsd_doc.exists);
    assert_eq!(wwsd_doc.entries.len(), 2);

    // 5. Chat history now reflects promoted_to_wwsd: true on both rows and drops answered pending row
    let resp_hist_after =
        HttpServer::handle_request_with_context(&req_history, Some(&db), Some(active_dir));
    assert_eq!(resp_hist_after.status, HttpStatus::Ok);
    let hist_after: Vec<ChatAuditEntry> = serde_json::from_slice(&resp_hist_after.body).unwrap();
    assert_eq!(hist_after.len(), 2);
    assert!(hist_after.iter().all(|e| e.promoted_to_wwsd));
    assert_eq!(hist_after[1].kind, "qa");
    assert_eq!(
        hist_after[1].question.as_deref(),
        Some("Should API errors return structured JSON?")
    );
    assert_eq!(
        hist_after[1].message,
        "Always return structured JSON error objects."
    );
}

#[test]
#[ignore = "requires Node.js and Playwright to verify prominent questions, audit table, and WWSD UI"]
fn test_t286_questions_audit_table_and_wwsd_promotion_in_browser() {
    let fixture = tempfile::tempdir().expect("create t286 browser fixture");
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

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = manifest_dir.join("tests/t286_questions_audit_wwsd_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run T286 browser fixture with Node.js");
    assert!(
        output.status.success(),
        "T286 browser fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t287_settings_api_validates_persists_and_forwards_provider_args() {
    let dir = tempfile::tempdir().expect("create t287 api fixture");
    let db = crate::db::SqliteStore::open_in_memory().unwrap();

    let mut valid_args = BTreeMap::new();
    valid_args.insert(
        "claude".to_string(),
        r#"--effort high --label "strict mode""#.to_string(),
    );
    valid_args.insert("openai".to_string(), r#"-c effort="high""#.to_string());
    valid_args.insert("gemini".to_string(), "   ".to_string());

    let req_save = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&UpdateSettingsRequest {
            provider_args: Some(valid_args),
            ..Default::default()
        })
        .unwrap(),
    };
    let resp_save = HttpServer::handle_request_with_context(&req_save, Some(&db), Some(dir.path()));
    assert_eq!(resp_save.status, HttpStatus::Ok);
    let saved: SettingsResponse = serde_json::from_slice(&resp_save.body).unwrap();
    assert_eq!(
        saved.provider_args.get("claude").map(|s| s.as_str()),
        Some(r#"--effort high --label "strict mode""#)
    );
    assert_eq!(
        saved.provider_args.get("openai").map(|s| s.as_str()),
        Some(r#"-c effort="high""#)
    );
    assert!(!saved.provider_args.contains_key("gemini"));

    let mut bad_args = BTreeMap::new();
    bad_args.insert("claude".to_string(), r#"--label "unclosed"#.to_string());
    let req_bad = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/settings".into(),
        query: None,
        headers: browser_headers(),
        body: serde_json::to_vec(&UpdateSettingsRequest {
            theme: Some("dark".to_string()),
            provider_args: Some(bad_args),
            ..Default::default()
        })
        .unwrap(),
    };
    let resp_bad = HttpServer::handle_request_with_context(&req_bad, Some(&db), Some(dir.path()));
    assert_eq!(resp_bad.status, HttpStatus::BadRequest);
    let err_body = String::from_utf8(resp_bad.body).unwrap();
    assert!(err_body.contains("unclosed double quote"));

    let persisted = db.get_app_settings().unwrap();
    assert_eq!(
        persisted.provider_args.get("claude").map(|s| s.as_str()),
        Some(r#"--effort high --label "strict mode""#)
    );

    let cmd = HttpServer::build_worker_command(WorkerCommandParams {
        exe: Path::new("dusky"),
        repo_root: dir.path(),
        active_dir: dir.path(),
        code: "T1",
        provider: "claude",
        db_path: None,
        run_id: Some("run-t287"),
        settings_path: None,
        provider_args: persisted.provider_args.get("claude").map(|s| s.as_str()),
        session_mode: None,
        mcp_all_phases: false,
        observation_mode: None,
        auto_decompose: true,
    });
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let idx = args
        .iter()
        .position(|a| a == "--provider-args")
        .expect("--provider-args passed");
    assert_eq!(args[idx + 1], r#"--effort high --label "strict mode""#);
}

#[test]
fn test_t287_served_ui_exposes_provider_args_inputs_and_error_banner() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("id=\"provider-args-container\""));
    assert!(html.contains("class=\"provider-arg-input\""));
    assert!(html.contains("id=\"settings-error-banner\""));
    assert!(html.contains("Additional Provider CLI Arguments"));
}

#[test]
#[ignore = "requires Node.js and Playwright to verify provider CLI arguments in Settings UI"]
fn test_t287_settings_ui_saves_and_validates_provider_cli_args() {
    let fixture = tempfile::tempdir().expect("create t287 browser fixture");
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

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = manifest_dir.join("tests/t287_provider_args_settings_fixture.js");
    let output = std::process::Command::new("node")
        .arg(script)
        .current_dir(fixture.path())
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("run T287 browser fixture with Node.js");
    assert!(
        output.status.success(),
        "T287 browser fixture failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_t288_served_ui_orders_optional_research_stage_before_design() {
    let request = HttpRequest {
        method: HttpMethod::Get,
        path: "/".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let response = HttpServer::handle_request_with_context(&request, None, None);
    assert_eq!(response.status, HttpStatus::Ok);
    let html = String::from_utf8(response.body).unwrap();
    assert!(html.contains("if (hasResearch) standardOrder.push('research');"));
    assert!(html.contains("standardOrder.push('design', 'implement', 'verify', 'review');"));
    assert!(html.contains("if (hasObservation) standardOrder.push('observation');"));
}

#[test]
fn test_wave1_failed_research_reconciles_and_get_api_provenance_enforced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let active_dir = tmp.path();
    let index_path = active_dir.join("index.json");
    let task_dir = active_dir.join("T1-research-fail");
    std::fs::create_dir_all(&task_dir).unwrap();
    std::fs::write(
            task_dir.join("status.log"),
            "task:\n  status: complete\nrequirement:\n  status: complete\nresearch:\n  status: failed\ndesign:\n  status: pending\nimplement:\n  status: pending\nverify:\n  status: pending\nreview:\n  status: pending\ngit-commit:\n  status: pending\n",
        )
        .unwrap();
    std::fs::write(
            &index_path,
            r#"[{"code":"T1","slug":"research-fail","status":"IN_PROGRESS","stage":"IN_PROGRESS","priority":"HIGH","created":"2026-12-16T00:00:00Z","last_updated":"2026-12-16T00:00:00Z"}]"#,
        )
        .unwrap();

    // 1. H3: GET /api/tasks reconciles failed `research` stage to Failed
    let req_tasks = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".to_string(),
        query: None,
        headers: browser_headers(),
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_context(&req_tasks, None, Some(active_dir));
    assert_eq!(resp.status, HttpStatus::Ok);
    let tasks: Vec<crate::model::TaskEntry> = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(tasks[0].status, crate::model::TaskStatus::Failed);

    // 2. H6: Unprotected GET /api/tasks/T1/commentary without provenance headers is rejected
    let req_unprotected = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/commentary".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    };
    let resp_denied =
        HttpServer::handle_request_with_context(&req_unprotected, None, Some(active_dir));
    assert_eq!(resp_denied.status, HttpStatus::Forbidden);

    // 3. H6: SSE request with untrusted Host (and no Origin) is rejected against DNS rebinding
    let policy = MutationPolicy::for_default_listener();
    let req_sse_rebind = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks/T1/stream".to_string(),
        query: None,
        headers: vec![("Host".to_string(), "evil.rebind.test:9025".to_string())],
        body: vec![],
    };
    let remote = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 5), 1234));
    assert!(policy
        .check_stream_request(&req_sse_rebind, remote)
        .is_err());

    // 4. H5: Served HTML escapes log.phase and avoids inline onclick JS interpolation in inspector/bin
    let resp_html = HttpServer::handle_request(&HttpRequest {
        method: HttpMethod::Get,
        path: "/".to_string(),
        query: None,
        headers: vec![],
        body: vec![],
    });
    assert_eq!(resp_html.status, HttpStatus::Ok);
    let html = String::from_utf8(resp_html.body).unwrap();
    assert!(html.contains("${escapeHtml(log.phase)}"));
    assert!(!html.contains("onclick=\"restoreTask('"));
    assert!(!html.contains("onclick=\"overrideVerdict('"));
    assert!(html.contains(r#"<option value="research">Research</option>"#));
}

