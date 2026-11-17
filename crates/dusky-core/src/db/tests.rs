#![allow(unused_imports)]

use crate::db::queue_db::canonical_or_original;
use crate::db::*;
use crate::model::TaskStatus;
#[test]
fn test_task_stage_and_detailed_status_persist_through_database_and_bin() {
    let db = SqliteStore::open_in_memory().unwrap();
    let task: crate::model::TaskEntry = serde_json::from_value(serde_json::json!({
        "code":"T1", "slug":"sample", "stage":"IN_PROGRESS", "status":"VERIFY_FAIL"
    }))
    .unwrap();
    db.upsert_task(&task).unwrap();
    let stored_stage: String = db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT stage FROM tasks WHERE code = 'T1'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored_stage, "IN_PROGRESS");
    assert_eq!(
        db.query_tasks().unwrap()[0].status,
        crate::model::TaskStatus::VerifyFail
    );
    db.soft_delete_task("T1", "2026-11-13T00:00:00Z").unwrap();
    let bin = db.query_bin_tasks().unwrap();
    let json = serde_json::to_value(&bin[0]).unwrap();
    assert_eq!(json["status"], "VERIFY_FAIL");
    assert_eq!(json["stage"], "IN_PROGRESS");
}

#[test]
fn test_existing_database_backfills_stage_from_detailed_status() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dusky.db");
    let db = SqliteStore::open(&path).unwrap();
    let task: crate::model::TaskEntry = serde_json::from_value(serde_json::json!({
        "code":"T1", "slug":"sample", "status":"CLOSED"
    }))
    .unwrap();
    db.upsert_task(&task).unwrap();
    // Recreate the pre-stage schema while retaining the existing task.
    db.conn
        .lock()
        .unwrap()
        .execute("ALTER TABLE tasks DROP COLUMN stage", [])
        .unwrap();
    drop(db);
    let migrated = SqliteStore::open(path).unwrap();
    let stage: String = migrated
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT stage FROM tasks WHERE code = 'T1'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stage, "TASK_COMPLETED");
    assert_eq!(
        migrated.query_tasks().unwrap()[0].status,
        crate::model::TaskStatus::Closed
    );
}

#[test]
fn test_task_stage_migration_rolls_back_column_and_writes_before_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dusky.db");
    let store = SqliteStore::open(&path).unwrap();
    // Abort the second update regardless of which task SQLite returns first.
    store
        .execute_raw_for_test(
            "ALTER TABLE tasks DROP COLUMN stage;
                 INSERT INTO tasks (code, slug, title, status, priority, created, last_updated)
                 VALUES
                     ('T1', 'closed', 'Closed', 'CLOSED', 'HIGH', '2026-01-01T00:00:00Z', ''),
                     ('T2', 'running', 'Running', 'Running', 'MEDIUM', '2026-01-01T00:00:00Z', '');
                 CREATE TABLE backfill_writes (code TEXT);
                 CREATE TRIGGER fail_second_stage_update AFTER UPDATE ON tasks
                 BEGIN
                     INSERT INTO backfill_writes VALUES (NEW.code);
                     SELECT CASE WHEN (SELECT count(*) FROM backfill_writes) = 2
                         THEN RAISE(ABORT, 'injected second backfill write failure') END;
                 END;",
        )
        .unwrap();
    drop(store);

    let err = SqliteStore::open(&path)
        .err()
        .expect("stage migration fails");
    let message = err.to_string();
    assert!(message.contains("Failed to migrate SQLite task stages"));
    assert!(message.contains("injected second backfill write failure"));

    let conn = Connection::open(&path).unwrap();
    let stage_columns: i64 = conn
        .query_row(
            "SELECT count(*) FROM pragma_table_info('tasks') WHERE name = 'stage'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stage_columns, 0);
    let backfill_writes: i64 = conn
        .query_row("SELECT count(*) FROM backfill_writes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(backfill_writes, 0);
    conn.execute_batch("DROP TRIGGER fail_second_stage_update; DROP TABLE backfill_writes;")
        .unwrap();
    drop(conn);

    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(
        stored_task_status_and_stages(&store),
        [
            ("CLOSED".to_string(), "TASK_COMPLETED".to_string()),
            ("Running".to_string(), "TASK_STARTED".to_string()),
        ]
    );
}

#[test]
fn test_task_stage_migration_repairs_partial_backfill_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dusky.db");
    let store = SqliteStore::open(&path).unwrap();
    store
            .execute_raw_for_test(
                "INSERT INTO tasks (code, slug, title, status, stage, priority, created, last_updated)
                 VALUES
                     ('T1', 'closed', 'Closed', 'CLOSED', 'PENDING', 'HIGH', '2026-01-01T00:00:00Z', ''),
                     ('T2', 'done', 'Done', 'DONE', 'TASK_COMPLETED', 'MEDIUM', '2026-01-01T00:00:00Z', ''),
                     ('T3', 'unknown', 'Unknown', 'LEGACY_UNKNOWN', 'IN_PROGRESS', 'MEDIUM',
                         '2026-01-01T00:00:00Z', '');
                 UPDATE tasks
                 SET archived = 1, archived_at = '2026-01-02T00:00:00Z', deleted_at = '2026-01-03T00:00:00Z'
                 WHERE code = 'T2';
                 CREATE TRIGGER reject_redundant_stage_update BEFORE UPDATE OF stage ON tasks
                 WHEN OLD.stage = NEW.stage
                 BEGIN
                     SELECT RAISE(ABORT, 'redundant stage update');
                 END;",
            )
            .unwrap();
    drop(store);

    for _ in 0..2 {
        let repaired = SqliteStore::open(&path).unwrap();
        assert_eq!(
            stored_task_status_and_stages(&repaired),
            [
                ("CLOSED".to_string(), "TASK_COMPLETED".to_string()),
                ("DONE".to_string(), "TASK_COMPLETED".to_string()),
                ("LEGACY_UNKNOWN".to_string(), "PENDING".to_string()),
            ]
        );
        let deleted = repaired.query_bin_tasks().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].code.as_str(), "T2");
        assert!(deleted[0].archived);
        assert_eq!(
            deleted[0].archived_at.as_deref(),
            Some("2026-01-02T00:00:00Z")
        );
        assert_eq!(
            deleted[0].deleted_at.as_deref(),
            Some("2026-01-03T00:00:00Z")
        );
    }

    let repaired = SqliteStore::open(&path).unwrap();
    let now = "2026-02-01T00:00:00Z";
    let now_secs = crate::traits::SystemClock::parse_iso8601_strict(now).unwrap();
    assert_eq!(
        repaired
            .archive_completed_tasks_older_than(7, now_secs, now)
            .unwrap(),
        1
    );
    let archived_at: String = repaired
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT archived_at FROM tasks WHERE code = 'T1' AND archived = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(archived_at, now);
}

fn stored_task_status_and_stages(store: &SqliteStore) -> Vec<(String, String)> {
    let conn = store.conn.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT status, stage FROM tasks ORDER BY code")
        .unwrap();
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

use super::*;

#[test]
fn test_migrate_tasks_from_index_populates_sqlite_table() {
    let dir = tempfile::tempdir().unwrap();
    let index_path = dir.path().join("index.json");
    let task_json = r#"[
            {
                "code": "T1",
                "slug": "sample-one",
                "title": "First Sample",
                "status": "COMPLETED",
                "priority": "HIGH",
                "created": "2026-11-12T00:00:00Z",
                "last_updated": "2026-11-12T01:00:00Z",
                "paused": false,
                "commit": "abc1234"
            },
            {
                "code": "T2",
                "slug": "sample-two",
                "title": "Second Sample",
                "status": "IN_PROGRESS",
                "priority": "MEDIUM",
                "created": "2026-11-12T02:00:00Z",
                "last_updated": "2026-11-12T02:30:00Z",
                "paused": true,
                "blocked_by": ["T1"]
            }
        ]"#;
    std::fs::write(&index_path, task_json).unwrap();
    let db = SqliteStore::open_in_memory().unwrap();
    let count = db.migrate_tasks_from_index(&index_path).unwrap();
    assert_eq!(count, 2);
    let tasks = db.query_tasks().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].code.as_str(), "T1");
    assert_eq!(
        tasks[0].status.lifecycle(),
        crate::model::TaskStatus::Completed
    );
    assert_eq!(tasks[0].commit.as_deref(), Some("abc1234"));
    assert!(!tasks[0].paused);
    assert_eq!(tasks[1].code.as_str(), "T2");
    assert_eq!(tasks[1].blocked_by, vec!["T1"]);
    assert!(tasks[1].paused);
}

#[test]
fn test_execution_queue_survives_restart_and_keeps_original_fifo_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.sqlite");
    {
        let db = SqliteStore::open(&path).unwrap();
        db.enqueue_task("T2").unwrap();
        db.enqueue_task("T1").unwrap();
        db.enqueue_task("T2").unwrap();
    }
    let db = SqliteStore::open(&path).unwrap();
    assert_eq!(db.queued_tasks().unwrap(), ["T2", "T1"]);
    db.dequeue_task("T2").unwrap();
    db.enqueue_task("T2").unwrap();
    assert_eq!(db.queued_tasks().unwrap(), ["T1", "T2"]);
}

#[test]
fn test_task_artifacts_persist_full_content_and_refresh_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let db = SqliteStore::open_in_memory().unwrap();
    let full_response = "response line\n".repeat(20_000);
    std::fs::write(dir.path().join("response.txt"), &full_response).unwrap();
    std::fs::create_dir(dir.path().join("design-components")).unwrap();
    std::fs::write(
        dir.path().join("design-components/detail.md"),
        "<script>evidence</script>",
    )
    .unwrap();
    std::fs::write(dir.path().join("binary"), [0, 255]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", dir.path().join("external.txt")).unwrap();
    db.sync_task_artifacts("T1", dir.path()).unwrap();
    let files = db.query_task_artifacts("T1").unwrap();
    assert_eq!(files.len(), 2);
    let resp = files.iter().find(|f| f.path == "response.txt").unwrap();
    assert_eq!(resp.content, full_response);
    std::fs::write(dir.path().join("response.txt"), "updated").unwrap();
    db.sync_task_artifacts("T1", dir.path()).unwrap();
    dir.close().unwrap();
    let files = db.query_task_artifacts("T1").unwrap();
    assert_eq!(files.len(), 2);
    let resp_updated = files.iter().find(|f| f.path == "response.txt").unwrap();
    assert_eq!(resp_updated.content, "updated");
    assert!(db.query_task_artifacts("T2").unwrap().is_empty());
}

#[test]
#[cfg(unix)]
fn test_t100_sync_task_artifacts_rejects_symlinked_root() {
    let temp = tempfile::tempdir().unwrap();
    let outside = temp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "outside-marker-data").unwrap();

    let linked_root = temp.path().join("T1-linked");
    std::os::unix::fs::symlink(&outside, &linked_root).unwrap();

    let db = SqliteStore::open_in_memory().unwrap();
    let err = db.sync_task_artifacts("T1", &linked_root);
    assert!(err.is_err(), "Expected error when task root is a symlink");
    match err.unwrap_err() {
        OrchestratorError::InvalidTaskRoot { reason, .. } => {
            assert!(reason.contains("must not be a symlink"));
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }

    let files = db.query_task_artifacts("T1").unwrap();
    assert!(
        files.is_empty(),
        "Outside files must not be imported into SQLite"
    );
}

#[test]
fn test_t101_sync_task_artifacts_rejects_oversized_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let task_dir = temp.path().join("T1-task");
    std::fs::create_dir(&task_dir).unwrap();

    // 512 KiB + 1 byte
    let oversized = vec![b'a'; MAX_ARTIFACT_CANDIDATE_BYTES + 1];
    std::fs::write(task_dir.join("large.txt"), oversized).unwrap();

    let db = SqliteStore::open_in_memory().unwrap();
    let err = db.sync_task_artifacts("T1", &task_dir);
    assert!(err.is_err(), "Expected error for oversized candidate");
    match err.unwrap_err() {
        OrchestratorError::ArtifactRefreshExceeded { reason } => {
            assert!(reason.contains("exceeds limit"));
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn test_t101_sync_task_artifacts_counts_binary_and_enforces_scan_budget() {
    let temp = tempfile::tempdir().unwrap();
    let task_dir = temp.path().join("T1-task");
    std::fs::create_dir(&task_dir).unwrap();

    // Candidate limit is 512 KiB. Let's make 9 binary files of 500 KiB each = 4.5 MiB > 4 MiB scan budget
    for i in 0..9 {
        let mut data = vec![b'x'; 500 * 1024];
        data[0] = 0; // mark as binary
        std::fs::write(task_dir.join(format!("bin_{i}.dat")), data).unwrap();
    }

    let db = SqliteStore::open_in_memory().unwrap();
    let err = db.sync_task_artifacts("T1", &task_dir);
    assert!(err.is_err(), "Expected error when scan budget is exceeded");
    match err.unwrap_err() {
        OrchestratorError::ArtifactRefreshExceeded { reason } => {
            assert!(reason.contains("scan budget") || reason.contains("exceeds limit"));
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn test_t101_sync_task_artifacts_rejects_excessive_directory_depth() {
    let temp = tempfile::tempdir().unwrap();
    let mut curr = temp.path().join("T1-task");
    std::fs::create_dir(&curr).unwrap();
    let root = curr.clone();

    for i in 1..=17 {
        curr = curr.join(format!("d{i}"));
        std::fs::create_dir(&curr).unwrap();
    }
    std::fs::write(curr.join("deep.txt"), "too deep").unwrap();

    let db = SqliteStore::open_in_memory().unwrap();
    let err = db.sync_task_artifacts("T1", &root);
    assert!(err.is_err(), "Expected error for directory depth > 16");
    match err.unwrap_err() {
        OrchestratorError::ArtifactRefreshExceeded { reason } => {
            assert!(reason.contains("Directory depth"));
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn test_t101_sync_task_artifacts_atomic_rollback_on_retained_limit() {
    let temp = tempfile::tempdir().unwrap();
    let initial_dir = temp.path().join("T1-initial");
    std::fs::create_dir(&initial_dir).unwrap();
    std::fs::write(initial_dir.join("preserved.txt"), "original evidence").unwrap();

    let db = SqliteStore::open_in_memory().unwrap();
    db.sync_task_artifacts("T1", &initial_dir).unwrap();
    let files = db.query_task_artifacts("T1").unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "preserved.txt");

    // Now attempt a sync with 129 files (exceeding 128 retained limit)
    let second_dir = temp.path().join("T1-second");
    std::fs::create_dir(&second_dir).unwrap();
    for i in 0..129 {
        std::fs::write(
            second_dir.join(format!("file_{i}.txt")),
            format!("content {i}"),
        )
        .unwrap();
    }

    let err = db.sync_task_artifacts("T1", &second_dir);
    assert!(
        err.is_err(),
        "Expected error exceeding MAX_ARTIFACT_RETAINED_FILES"
    );
    match err.unwrap_err() {
        OrchestratorError::ArtifactRefreshExceeded { reason } => {
            assert!(reason.contains("Retained file count"));
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }

    // Verify original evidence is preserved through atomic rollback
    let files_after = db.query_task_artifacts("T1").unwrap();
    assert_eq!(files_after.len(), 1);
    assert_eq!(files_after[0].path, "preserved.txt");
    assert_eq!(files_after[0].content, "original evidence");
}

#[test]
fn test_t101_query_task_artifacts_preflight_rejects_historical_oversized_record() {
    let db = SqliteStore::open_in_memory().unwrap();

    // Directly insert historical row with 2.1 MiB content
    let oversized = "x".repeat(2 * 1024 * 1024 + 100);
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
                "INSERT INTO task_artifacts (task_code, path, content, modified_ms) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params!["T1", "historical.txt", oversized, 1000i64],
            )
            .unwrap();
    }

    let err = db.query_task_artifacts("T1");
    assert!(
        err.is_err(),
        "Expected preflight rejection for oversized historical record"
    );
    match err.unwrap_err() {
        OrchestratorError::ArtifactRetentionExceeded { reason } => {
            assert!(reason.contains("content size") || reason.contains("exceeds limit"));
        }
        other => panic!("Unexpected error variant: {other:?}"),
    }
}

#[test]
fn test_sqlite_in_memory_lifecycle() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    let run_id = "run-test-001";
    let params = NewRunParams {
        run_id,
        task_code: "T70",
        slug: "test-slug",
        provider: "gemini",
        model: Some("gemini-2.5-pro"),
        started_at: "2026-11-09T09:00:00Z",
    };
    store.record_run_start(params).expect("record run start");

    // Record a couple of phases
    store
        .record_phase_log(NewPhaseLogParams {
            run_id,
            task_code: "T70",
            phase: "requirement",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("Elaborated 4 requirements"),
            started_at: "2026-11-09T09:00:01Z",
            completed_at: Some("2026-11-09T09:00:05Z"),
            duration_ms: Some(4000),
        })
        .expect("record requirement phase");

    store
        .record_phase_log(NewPhaseLogParams {
            run_id,
            task_code: "T70",
            phase: "design",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("Drafted SQLite architecture"),
            started_at: "2026-11-09T09:00:06Z",
            completed_at: Some("2026-11-09T09:00:10Z"),
            duration_ms: Some(4000),
        })
        .expect("record design phase");

    // Complete the run
    store
        .record_run_complete(run_id, "completed", "2026-11-09T09:00:12Z", 12000)
        .expect("record run complete");

    // Verify runs
    let runs = store.query_task_runs("T70").expect("query task runs");
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.run_id, run_id);
    assert_eq!(run.status, "completed");
    assert_eq!(run.duration_ms, Some(12000));
    assert_eq!(run.provider, "gemini");

    // Verify phases
    let phases = store.query_phase_logs(run_id).expect("query phase logs");
    assert_eq!(phases.len(), 2);
    assert_eq!(phases[0].phase, "requirement");
    assert_eq!(phases[0].verdict.as_deref(), Some("pass"));
    assert_eq!(phases[1].phase, "design");
    assert_eq!(phases[1].duration_ms, Some(4000));

    // Verify latest phase logs query
    let latest = store
        .query_latest_phase_logs("T70")
        .expect("query latest phase logs");
    assert_eq!(latest.len(), 2);
}

#[test]
fn test_sqlite_commentary_lifecycle() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    let id1 = store
        .record_commentary(NewCommentaryParams {
            task_code: "T72",
            target_phase: "implement",
            commentary: "Use tokio select instead of loops",
            author: "architect",
            created_at: "2026-11-09T10:00:00Z",
        })
        .expect("record commentary");

    let _id2 = store
        .record_commentary(NewCommentaryParams {
            task_code: "T72",
            target_phase: "any",
            commentary: "Maintain strict types",
            author: "reviewer",
            created_at: "2026-11-09T10:01:00Z",
        })
        .expect("record commentary");

    // Query all commentary
    let all = store.query_commentary("T72").expect("query commentary");
    assert_eq!(all.len(), 2);
    assert!(!all[0].consumed);

    // Query unconsumed for "implement"
    let unconsumed = store
        .query_unconsumed_commentary("T72", "implement")
        .expect("query unconsumed");
    assert_eq!(unconsumed.len(), 2);

    // Mark first consumed
    store.mark_commentary_consumed(id1).expect("mark consumed");
    let unconsumed_after = store
        .query_unconsumed_commentary("T72", "implement")
        .expect("query unconsumed after");
    assert_eq!(unconsumed_after.len(), 1);
    assert_eq!(unconsumed_after[0].commentary, "Maintain strict types");

    // Mark all consumed
    store
        .mark_all_commentary_consumed("T72")
        .expect("mark all consumed");
    let unconsumed_none = store
        .query_unconsumed_commentary("T72", "implement")
        .expect("query unconsumed none");
    assert!(unconsumed_none.is_empty());

    // Reset consumed (e.g. on rerun)
    store
        .reset_commentary_consumed("T72")
        .expect("reset consumed");
    let unconsumed_reset = store
        .query_unconsumed_commentary("T72", "implement")
        .expect("query unconsumed reset");
    assert_eq!(unconsumed_reset.len(), 2);
}

#[test]
fn test_sqlite_task_analytics() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    // Empty analytics for non-existent task
    let empty_analytics = store
        .query_task_analytics("T999")
        .expect("query empty analytics");
    assert_eq!(empty_analytics.total_runs, 0);
    assert_eq!(empty_analytics.total_duration_ms, 0);
    assert!(empty_analytics.phase_timings.is_empty());

    let run_id = "run-T73-1";
    store
        .record_run_start(NewRunParams {
            run_id,
            task_code: "T73",
            slug: "support-phase-log-inspector-and-execution-analysis-ui",
            provider: "gemini",
            model: None,
            started_at: "2026-11-09T10:00:00Z",
        })
        .expect("record run start");

    store
        .record_phase_log(NewPhaseLogParams {
            run_id,
            task_code: "T73",
            phase: "requirement",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("Spec elaborated cleanly"),
            started_at: "2026-11-09T10:00:01Z",
            completed_at: Some("2026-11-09T10:00:05Z"),
            duration_ms: Some(4000),
        })
        .expect("record phase log");

    store
        .record_run_complete(run_id, "completed", "2026-11-09T10:00:10Z", 10000)
        .expect("record run complete");

    let analytics = store.query_task_analytics("T73").expect("query analytics");
    assert_eq!(analytics.total_runs, 1);
    assert_eq!(analytics.total_duration_ms, 10000);
    assert_eq!(analytics.latest_status.as_deref(), Some("completed"));
    assert_eq!(analytics.phase_timings.len(), 1);
    assert_eq!(analytics.phase_timings[0].phase, "requirement");
    assert_eq!(analytics.phase_timings[0].verdict.as_deref(), Some("pass"));
    assert_eq!(analytics.phase_timings[0].duration_ms, Some(4000));
}

#[test]
fn test_analytics_reads_legacy_phase_metadata_without_decoding_transcripts() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");
    for (run_id, phase) in [
        ("older-legacy-run", "design"),
        ("latest-legacy-run", "implement"),
        ("latest-legacy-run", "verify"),
    ] {
        store
            .record_phase_log(NewPhaseLogParams {
                run_id,
                task_code: "T268",
                phase,
                status: "started",
                verdict: None,
                log_output: None,
                started_at: "2026-12-08T06:00:00Z",
                completed_at: None,
                duration_ms: None,
            })
            .expect("record legacy phase");
    }

    let expected = store
        .query_task_analytics("T268")
        .expect("empty transcripts");
    assert_eq!(expected.total_runs, 0);
    assert_eq!(expected.total_duration_ms, 0);
    assert_eq!(expected.latest_status, None);
    assert_eq!(
        expected.phase_timings,
        ["implement", "verify"].map(|phase| PhaseTimingSummary {
            phase: phase.into(),
            status: "started".into(),
            verdict: None,
            duration_ms: None,
            started_at: "2026-12-08T06:00:00Z".into(),
            completed_at: None,
        })
    );

    // A BLOB catches accidental materialisation of the transcript as text.
    store
        .conn
        .lock()
        .expect("lock connection")
        .execute(
            "UPDATE phase_logs SET log_output = X'FF' WHERE run_id = ?1",
            ["latest-legacy-run"],
        )
        .expect("write non-text legacy transcripts");
    assert!(store.query_phase_logs("latest-legacy-run").is_err());
    assert_eq!(
        store.query_task_analytics("T268").expect("metadata only"),
        expected
    );
}

#[test]
fn test_sqlite_gate_overrides() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    let id1 = store
        .record_gate_override(NewGateOverrideParams {
            task_code: "T75",
            phase: "verify",
            verdict: "pass",
            reason: Some("Flaky port collision; verified manually"),
            reviewer: "tech-lead",
            created_at: "2026-11-09T11:20:00Z",
        })
        .expect("record gate override");
    assert!(id1 > 0);

    let overrides = store
        .query_gate_overrides("T75")
        .expect("query gate overrides");
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].task_code, "T75");
    assert_eq!(overrides[0].phase, "verify");
    assert_eq!(overrides[0].verdict, "pass");
    assert_eq!(
        overrides[0].reason.as_deref(),
        Some("Flaky port collision; verified manually")
    );
    assert_eq!(overrides[0].reviewer, "tech-lead");

    let empty = store
        .query_gate_overrides("T999")
        .expect("query empty overrides");
    assert!(empty.is_empty());
}

#[test]
fn test_app_settings_lifecycle() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    // Defaults when empty
    let defaults = store.get_app_settings().expect("get defaults");
    assert_eq!(defaults.theme, "light");
    assert_eq!(defaults.parallelism, 1);
    assert_eq!(defaults.provider, "gemini");

    // Update settings
    let mut prov_settings = BTreeMap::new();
    prov_settings.insert("claude".to_string(), "/etc/claude.json".to_string());
    prov_settings.insert("gemini".to_string(), "/etc/agy.json".to_string());

    let mut prov_args = BTreeMap::new();
    prov_args.insert(
        "claude".to_string(),
        r#"--effort high --tag "dev""#.to_string(),
    );

    let updated = AppSettings {
        theme: "dark".to_string(),
        parallelism: 4,
        provider: "claude".to_string(),
        provider_settings: prov_settings.clone(),
        provider_args: prov_args.clone(),
        archive_days: 5,
        auto_archive: false,
        auto_cleanup_worktrees: false,
        worktree_cleanup_days: 7,
        session_mode: "plan-build".to_string(),
        mcp_all_phases: true,
        observation_mode: "create-tasks".to_string(),
        auto_decompose: false,
        auto_queue_dependencies: true,
    };
    store
        .update_app_settings(&updated)
        .expect("update settings");

    let reloaded = store.get_app_settings().expect("reload settings");
    assert_eq!(reloaded.theme, "dark");
    assert_eq!(reloaded.parallelism, 4);
    assert_eq!(reloaded.provider, "claude");
    assert_eq!(reloaded.archive_days, 5);
    assert!(!reloaded.auto_archive);
    assert!(!reloaded.auto_cleanup_worktrees);
    assert_eq!(reloaded.worktree_cleanup_days, 7);
    assert_eq!(
        reloaded.provider_settings.get("claude").map(|s| s.as_str()),
        Some("/etc/claude.json")
    );
    assert_eq!(
        reloaded.provider_settings.get("gemini").map(|s| s.as_str()),
        Some("/etc/agy.json")
    );
    assert_eq!(
        reloaded.provider_args.get("claude").map(|s| s.as_str()),
        Some(r#"--effort high --tag "dev""#)
    );

    // Direct get/set verification
    let val = store.get_setting("parallelism").expect("get setting");
    assert_eq!(val.as_deref(), Some("4"));
    let prov = store.get_setting("provider").expect("get setting");
    assert_eq!(prov.as_deref(), Some("claude"));
}

#[test]
fn test_task_cli_override_lifecycle() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    // Initial state is None
    assert_eq!(store.get_task_cli_override("T10").unwrap(), None);

    // Set override
    store
        .set_task_cli_override("T10", Some("claude"))
        .expect("set override");
    assert_eq!(
        store.get_task_cli_override("T10").unwrap().as_deref(),
        Some("claude")
    );

    // Set another override
    store
        .set_task_cli_override("T11", Some("openai"))
        .expect("set override");

    let all = store.query_all_task_cli_overrides().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all.get("T10").map(|s| s.as_str()), Some("claude"));
    assert_eq!(all.get("T11").map(|s| s.as_str()), Some("openai"));

    // Clear override with "default" or None
    store
        .set_task_cli_override("T10", Some("default"))
        .expect("clear override");
    assert_eq!(store.get_task_cli_override("T10").unwrap(), None);

    store
        .set_task_cli_override("T11", None)
        .expect("clear override");
    assert_eq!(store.get_task_cli_override("T11").unwrap(), None);
    assert!(store.query_all_task_cli_overrides().unwrap().is_empty());
}

#[test]
fn test_task_archive_and_bin_lifecycle() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    // Current simulated time: 2026-11-12T12:00:00Z (unix secs: 1794484800)
    let now_secs: u64 = 1_794_484_800;
    let now_iso = "2026-11-12T12:00:00Z";

    // T1: Completed 4 days ago (2026-11-08T12:00:00Z)
    let t1 = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T1").unwrap(),
        slug: "task-one".to_string(),
        title: "Task One".to_string(),
        status: crate::model::TaskStatus::Completed,
        priority: "HIGH".to_string(),
        created: "2026-11-08T10:00:00Z".to_string(),
        last_updated: "2026-11-08T12:00:00Z".to_string(),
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

    // T2: Completed 1 day ago (2026-11-11T12:00:00Z)
    let t2 = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T2").unwrap(),
        slug: "task-two".to_string(),
        title: "Task Two".to_string(),
        status: crate::model::TaskStatus::Completed,
        priority: "HIGH".to_string(),
        created: "2026-11-11T10:00:00Z".to_string(),
        last_updated: "2026-11-11T12:00:00Z".to_string(),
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

    // T3: Pending task
    let t3 = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T3").unwrap(),
        slug: "task-three".to_string(),
        title: "Task Three".to_string(),
        status: crate::model::TaskStatus::Pending,
        priority: "MEDIUM".to_string(),
        created: "2026-11-05T10:00:00Z".to_string(),
        last_updated: "2026-11-05T12:00:00Z".to_string(),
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
    };

    store.upsert_task(&t1).unwrap();
    store.upsert_task(&t2).unwrap();
    store.upsert_task(&t3).unwrap();

    // 1. Test auto-archiving tasks completed > 3 days ago
    let archived_count = store
        .archive_completed_tasks_older_than(3, now_secs, now_iso)
        .unwrap();
    assert_eq!(archived_count, 1);

    let active_tasks = store.query_tasks().unwrap();
    let t1_loaded = active_tasks
        .iter()
        .find(|t| t.code.as_str() == "T1")
        .unwrap();
    let t2_loaded = active_tasks
        .iter()
        .find(|t| t.code.as_str() == "T2")
        .unwrap();
    let t3_loaded = active_tasks
        .iter()
        .find(|t| t.code.as_str() == "T3")
        .unwrap();

    assert!(t1_loaded.archived);
    assert_eq!(t1_loaded.archived_at.as_deref(), Some(now_iso));
    assert!(!t2_loaded.archived);
    assert!(!t3_loaded.archived);

    // 2. Test soft deleting T2 (moves to bin)
    store
        .soft_delete_task("T2", "2026-11-12T12:00:00Z")
        .unwrap();
    let active_after_del = store.query_tasks().unwrap();
    assert_eq!(active_after_del.len(), 2);
    assert!(!active_after_del.iter().any(|t| t.code.as_str() == "T2"));

    let bin_tasks = store.query_bin_tasks().unwrap();
    assert_eq!(bin_tasks.len(), 1);
    assert_eq!(bin_tasks[0].code.as_str(), "T2");

    // 3. Test restoring T2 from bin
    store.restore_task("T2").unwrap();
    let active_after_restore = store.query_tasks().unwrap();
    assert_eq!(active_after_restore.len(), 3);
    assert!(store.query_bin_tasks().unwrap().is_empty());

    // 4. Test 7-day retention purge
    // Delete T1 with timestamp 8 days ago (2026-11-04T12:00:00Z)
    store
        .soft_delete_task("T1", "2026-11-04T12:00:00Z")
        .unwrap();
    // Delete T3 with timestamp 2 days ago (2026-11-10T12:00:00Z)
    store
        .soft_delete_task("T3", "2026-11-10T12:00:00Z")
        .unwrap();

    assert_eq!(store.query_bin_tasks().unwrap().len(), 2);

    let purged = store.purge_expired_bin(7, now_secs).unwrap();
    assert_eq!(purged.len(), 1);
    assert_eq!(purged[0].0, "T1");

    // T1 is completely purged; T3 is still in bin (< 7 days)
    let remaining_bin = store.query_bin_tasks().unwrap();
    assert_eq!(remaining_bin.len(), 1);
    assert_eq!(remaining_bin[0].code.as_str(), "T3");
}

#[test]
fn test_sqlite_latest_phase_logs_isolated_to_latest_run() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    // 1. Record old-run with review phase (pass)
    store
        .record_run_start(NewRunParams {
            run_id: "old-run",
            task_code: "T1",
            slug: "isolate-logs",
            provider: "gemini",
            model: None,
            started_at: "2026-11-20T10:00:00Z",
        })
        .expect("record old-run");
    store
        .record_phase_log(NewPhaseLogParams {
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
        .expect("record review phase");

    // 2. Record new-run with same timestamp (deterministic tie-breaker via id DESC)
    store
        .record_run_start(NewRunParams {
            run_id: "new-run",
            task_code: "T1",
            slug: "isolate-logs",
            provider: "gemini",
            model: None,
            started_at: "2026-11-20T10:00:00Z",
        })
        .expect("record new-run");
    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "new-run",
            task_code: "T1",
            phase: "requirement",
            status: "failed",
            verdict: Some("fail"),
            log_output: Some("Failed requirement check"),
            started_at: "2026-11-20T10:03:00Z",
            completed_at: Some("2026-11-20T10:04:00Z"),
            duration_ms: Some(60000),
        })
        .expect("record requirement phase");

    // 3. Query latest phase logs for T1: must only return new-run requirement phase
    let latest = store.query_latest_phase_logs("T1").expect("query latest");
    assert_eq!(
        latest.len(),
        1,
        "Must contain exactly 1 phase from latest run"
    );
    assert_eq!(latest[0].run_id, "new-run");
    assert_eq!(latest[0].phase, "requirement");
    assert_eq!(latest[0].verdict.as_deref(), Some("fail"));

    // 4. Record empty-run: latest run with no phase rows yet
    store
        .record_run_start(NewRunParams {
            run_id: "empty-run",
            task_code: "T1",
            slug: "isolate-logs",
            provider: "gemini",
            model: None,
            started_at: "2026-11-20T10:05:00Z",
        })
        .expect("record empty-run");

    // Must return empty vector and NOT fall back to new-run or old-run
    let empty_latest = store
        .query_latest_phase_logs("T1")
        .expect("query empty latest");
    assert!(
        empty_latest.is_empty(),
        "Empty latest run must return empty phase list"
    );

    // 5. Verify analytics agrees on execution identity
    let analytics = store.query_task_analytics("T1").expect("query analytics");
    assert_eq!(analytics.total_runs, 3);
    assert_eq!(analytics.latest_status, Some("running".into()));
    assert!(
        analytics.phase_timings.is_empty(),
        "Analytics phase timings must match latest run"
    );

    // 6. Explicit historical query returns old-run without alteration
    let historical = store.query_phase_logs("old-run").expect("query historical");
    assert_eq!(historical.len(), 1);
    assert_eq!(historical[0].run_id, "old-run");
    assert_eq!(historical[0].phase, "review");
    assert_eq!(historical[0].verdict.as_deref(), Some("pass"));
}

#[test]
fn test_sqlite_reconciles_legacy_orphaned_orchestrator_runs() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let db_path = temp_dir.path().join("reconcile_test.db");

    {
        let store = SqliteStore::open(&db_path).expect("open db");
        // 1. Insert valid completed flow run
        store
            .record_run_start(NewRunParams {
                run_id: "run-flow-1",
                task_code: "T1",
                slug: "test-task",
                provider: "flow",
                model: None,
                started_at: "2026-11-20T10:00:00Z",
            })
            .expect("record flow run start");
        store
            .record_phase_log(NewPhaseLogParams {
                run_id: "run-flow-1",
                task_code: "T1",
                phase: "requirement",
                status: "complete",
                verdict: Some("pass"),
                log_output: Some("ok"),
                started_at: "2026-11-20T10:00:01Z",
                completed_at: Some("2026-11-20T10:00:05Z"),
                duration_ms: Some(4000),
            })
            .expect("record phase log");
        store
            .record_run_complete("run-flow-1", "completed", "2026-11-20T10:00:06Z", 6000)
            .expect("record flow run complete");

        // 2. Insert orphaned legacy orchestrator run with status 'running' and no phases
        store
            .record_run_start(NewRunParams {
                run_id: "run-orchestrator-phantom",
                task_code: "T1",
                slug: "test-task",
                provider: "orchestrator",
                model: None,
                started_at: "2026-11-20T10:00:00Z",
            })
            .expect("record phantom run start");

        let runs_before = store.query_task_runs("T1").expect("query runs before");
        assert_eq!(runs_before.len(), 2);
    }

    // 3. Re-open store to trigger configure_and_migrate reconciliation
    let reopened_store = SqliteStore::open(&db_path).expect("reopen db");
    let runs_after = reopened_store
        .query_task_runs("T1")
        .expect("query runs after");
    assert_eq!(
        runs_after.len(),
        1,
        "Phantom orchestrator run should be purged"
    );
    assert_eq!(runs_after[0].run_id, "run-flow-1");
    assert_eq!(runs_after[0].status, "completed");

    let latest_run_id = reopened_store
        .query_latest_run_id("T1")
        .expect("query latest run id");
    assert_eq!(latest_run_id, Some("run-flow-1".to_string()));
}

#[test]
fn test_sqlite_query_task_phase_logs_by_run() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    // 1. T1 run with phase log
    store
        .record_run_start(NewRunParams {
            run_id: "run-T1-1",
            task_code: "T1",
            slug: "task-one",
            provider: "flow",
            model: None,
            started_at: "2026-11-20T10:00:00Z",
        })
        .expect("record run T1");
    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "run-T1-1",
            task_code: "T1",
            phase: "requirement",
            status: "complete",
            verdict: Some("pass"),
            log_output: Some("T1 requirement passed"),
            started_at: "2026-11-20T10:00:01Z",
            completed_at: Some("2026-11-20T10:00:05Z"),
            duration_ms: Some(4000),
        })
        .expect("record phase T1");

    // 2. T2 run with phase log
    store
        .record_run_start(NewRunParams {
            run_id: "run-T2-1",
            task_code: "T2",
            slug: "task-two",
            provider: "flow",
            model: None,
            started_at: "2026-11-20T10:01:00Z",
        })
        .expect("record run T2");
    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "run-T2-1",
            task_code: "T2",
            phase: "requirement",
            status: "failed",
            verdict: Some("fail"),
            log_output: Some("T2 requirement failed"),
            started_at: "2026-11-20T10:01:01Z",
            completed_at: Some("2026-11-20T10:01:05Z"),
            duration_ms: Some(4000),
        })
        .expect("record phase T2");

    // 3. T1 owned empty run (no phases)
    store
        .record_run_start(NewRunParams {
            run_id: "run-T1-empty",
            task_code: "T1",
            slug: "task-one",
            provider: "flow",
            model: None,
            started_at: "2026-11-20T10:02:00Z",
        })
        .expect("record empty run T1");

    // Querying T1 with owned run-T1-1 returns phase logs
    let t1_phases = store
        .query_task_phase_logs_by_run("T1", "run-T1-1")
        .expect("query T1")
        .expect("run exists for T1");
    assert_eq!(t1_phases.len(), 1);
    assert_eq!(t1_phases[0].task_code, "T1");
    assert_eq!(t1_phases[0].run_id, "run-T1-1");

    // Querying T2 with owned run-T2-1 returns phase logs
    let t2_phases = store
        .query_task_phase_logs_by_run("T2", "run-T2-1")
        .expect("query T2")
        .expect("run exists for T2");
    assert_eq!(t2_phases.len(), 1);
    assert_eq!(t2_phases[0].task_code, "T2");
    assert_eq!(t2_phases[0].run_id, "run-T2-1");

    // Querying T1 with foreign run-T2-1 returns None!
    let foreign_result = store
        .query_task_phase_logs_by_run("T1", "run-T2-1")
        .expect("query foreign run");
    assert!(foreign_result.is_none(), "Foreign run must return None");

    // Querying T1 with unknown run returns None!
    let unknown_result = store
        .query_task_phase_logs_by_run("T1", "non-existent-run")
        .expect("query unknown run");
    assert!(unknown_result.is_none(), "Unknown run must return None");

    // Querying T1 with owned empty run returns Some(empty vector)
    let empty_result = store
        .query_task_phase_logs_by_run("T1", "run-T1-empty")
        .expect("query empty run")
        .expect("empty run exists for T1");
    assert!(
        empty_result.is_empty(),
        "Owned empty run must return empty vector"
    );
}

#[test]
fn test_t110_save_web_application_settings_atomically() {
    let store = SqliteStore::open_in_memory().unwrap();

    // 1. Initial complete configuration
    let initial = AppSettings {
        theme: "light".to_string(),
        parallelism: 2,
        provider: "gemini".to_string(),
        provider_settings: BTreeMap::new(),
        provider_args: BTreeMap::new(),
        archive_days: 7,
        auto_archive: true,
        auto_cleanup_worktrees: true,
        worktree_cleanup_days: 3,
        session_mode: "build".to_string(),
        mcp_all_phases: false,
        observation_mode: "off".to_string(),
        auto_decompose: true,
        auto_queue_dependencies: false,
    };
    store.update_app_settings(&initial).unwrap();
    assert_eq!(store.get_app_settings().unwrap(), initial);

    // 2. Install fault trigger on late field 'provider'
    {
        let conn = store.conn.lock().unwrap();
        conn.execute_batch(
            r#"
                CREATE TRIGGER fail_provider BEFORE INSERT ON app_settings
                WHEN NEW.key = 'provider'
                BEGIN
                    SELECT RAISE(ABORT, 'injected provider write failure');
                END;
                "#,
        )
        .unwrap();
    }

    // 3. Attempt update with theme: dark, parallelism: 8, provider: codex
    let mut target = initial.clone();
    target.theme = "dark".to_string();
    target.parallelism = 8;
    target.provider = "codex".to_string();

    let err = store.update_app_settings(&target).unwrap_err();
    assert!(
        err.to_string().contains("injected provider write failure"),
        "Expected failure from trigger, got: {err}"
    );

    // 4. Verification: EVERY value and its metadata must remain at previous state
    let current = store.get_app_settings().unwrap();
    assert_eq!(current, initial);
    assert_eq!(current.theme, "light");
    assert_eq!(current.parallelism, 2);
    assert_eq!(current.provider, "gemini");

    // 5. Remove trigger and update again -> succeeds completely
    {
        let conn = store.conn.lock().unwrap();
        conn.execute_batch("DROP TRIGGER fail_provider;").unwrap();
    }

    store.update_app_settings(&target).unwrap();
    let updated = store.get_app_settings().unwrap();
    assert_eq!(updated, target);
    assert_eq!(updated.theme, "dark");
    assert_eq!(updated.parallelism, 8);
    assert_eq!(updated.provider, "codex");
}

#[test]
fn test_t114_db_phase_replay_and_after_queries() {
    let store = SqliteStore::open_in_memory().unwrap();

    // 0 records initially
    assert_eq!(
        store
            .query_initial_phase_replay("T1", "run-1", 50)
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        store
            .query_phase_logs_after("T1", "run-1", 0, 50)
            .unwrap()
            .len(),
        0
    );

    // Insert 60 records for T1 / run-1
    for i in 1..=60 {
        store
            .record_phase_log(NewPhaseLogParams {
                run_id: "run-1",
                task_code: "T1",
                phase: "implement",
                status: "running",
                verdict: None,
                log_output: Some(&format!("output {i}")),
                started_at: "2026-11-20T10:00:00Z",
                completed_at: None,
                duration_ms: None,
            })
            .unwrap();
    }

    // Insert 5 records for T2 / run-1 (different task)
    for i in 1..=5 {
        store
            .record_phase_log(NewPhaseLogParams {
                run_id: "run-1",
                task_code: "T2",
                phase: "implement",
                status: "running",
                verdict: None,
                log_output: Some(&format!("t2 output {i}")),
                started_at: "2026-11-20T10:00:00Z",
                completed_at: None,
                duration_ms: None,
            })
            .unwrap();
    }

    // Initial replay with limit 50 -> returns the 50 most recent records in ASC order
    let replay = store.query_initial_phase_replay("T1", "run-1", 50).unwrap();
    assert_eq!(replay.len(), 50);
    assert_eq!(
        replay.first().unwrap().log_output.as_deref(),
        Some("output 11")
    );
    assert_eq!(
        replay.last().unwrap().log_output.as_deref(),
        Some("output 60")
    );

    // Incremental after query with limit 50 starting at after_id: 0
    let batch1 = store.query_phase_logs_after("T1", "run-1", 0, 50).unwrap();
    assert_eq!(batch1.len(), 50);
    assert_eq!(
        batch1.first().unwrap().log_output.as_deref(),
        Some("output 1")
    );
    assert_eq!(
        batch1.last().unwrap().log_output.as_deref(),
        Some("output 50")
    );
    let last_id = batch1.last().unwrap().id;

    // Next page from last_id with limit 50
    let batch2 = store
        .query_phase_logs_after("T1", "run-1", last_id, 50)
        .unwrap();
    assert_eq!(batch2.len(), 10);
    assert_eq!(
        batch2.first().unwrap().log_output.as_deref(),
        Some("output 51")
    );
    assert_eq!(
        batch2.last().unwrap().log_output.as_deref(),
        Some("output 60")
    );

    // Subsequent query with highest id -> empty
    let batch3 = store
        .query_phase_logs_after("T1", "run-1", batch2.last().unwrap().id, 50)
        .unwrap();
    assert!(batch3.is_empty());
}

#[test]
fn test_t117_hard_delete_purges_transcripts_overrides_and_preserves_unrelated() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::Completed,
        priority: "HIGH".to_string(),
        created: "2026-11-20T10:00:00Z".to_string(),
        last_updated: "2026-11-20T12:00:00Z".to_string(),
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

    // 1. Create T1 and T2
    store.upsert_task(&make_task("T1", "task-one")).unwrap();
    store.upsert_task(&make_task("T2", "task-two")).unwrap();

    // 2. Populate T1 execution data
    store
        .record_run_start(NewRunParams {
            run_id: "run-t1-1",
            task_code: "T1",
            slug: "task-one",
            provider: "gemini",
            model: None,
            started_at: "2026-11-20T10:00:00Z",
        })
        .unwrap();

    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "run-t1-1",
            task_code: "T1",
            phase: "implement",
            status: "success",
            verdict: Some("pass"),
            log_output: Some("t1 execution transcript"),
            started_at: "2026-11-20T10:01:00Z",
            completed_at: Some("2026-11-20T10:02:00Z"),
            duration_ms: Some(60000),
        })
        .unwrap();

    // Orphan phase log for T1 with no run row
    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "run-t1-orphan",
            task_code: "T1",
            phase: "review",
            status: "success",
            verdict: Some("pass"),
            log_output: Some("t1 orphan transcript"),
            started_at: "2026-11-20T10:03:00Z",
            completed_at: Some("2026-11-20T10:04:00Z"),
            duration_ms: Some(60000),
        })
        .unwrap();

    store.set_task_cli_override("T1", Some("openai")).unwrap();

    store
        .record_commentary(NewCommentaryParams {
            task_code: "T1",
            target_phase: "design",
            commentary: "steer t1",
            author: "reviewer",
            created_at: "2026-11-20T10:01:00Z",
        })
        .unwrap();

    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
                "INSERT INTO task_artifacts (task_code, path, content, modified_ms) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params!["T1", "spec.md", "spec content", 1000i64],
            )
            .unwrap();
    }

    // 3. Populate T2 execution data and control settings
    store
        .record_run_start(NewRunParams {
            run_id: "run-t2-1",
            task_code: "T2",
            slug: "task-two",
            provider: "claude",
            model: None,
            started_at: "2026-11-20T11:00:00Z",
        })
        .unwrap();

    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "run-t2-1",
            task_code: "T2",
            phase: "implement",
            status: "success",
            verdict: Some("pass"),
            log_output: Some("t2 preserved transcript"),
            started_at: "2026-11-20T11:01:00Z",
            completed_at: Some("2026-11-20T11:02:00Z"),
            duration_ms: Some(60000),
        })
        .unwrap();

    store.set_task_cli_override("T2", Some("claude")).unwrap();

    let initial_settings = AppSettings {
        theme: "light".to_string(),
        ..Default::default()
    };
    store.update_app_settings(&initial_settings).unwrap();

    // 4. Soft-delete T1 and verify history preserved before hard purge
    store
        .soft_delete_task("T1", "2026-11-20T12:00:00Z")
        .unwrap();
    assert_eq!(store.query_phase_logs("run-t1-1").unwrap().len(), 1);
    assert_eq!(
        store.get_task_cli_override("T1").unwrap().as_deref(),
        Some("openai")
    );

    // 5. Hard delete T1
    store.hard_delete_task("T1").expect("hard delete T1");

    // 6. Verify T1 records are completely purged
    assert!(!store
        .query_tasks()
        .unwrap()
        .iter()
        .any(|t| t.code.as_str() == "T1"));
    assert!(!store
        .query_bin_tasks()
        .unwrap()
        .iter()
        .any(|t| t.code.as_str() == "T1"));
    assert!(store.query_phase_logs("run-t1-1").unwrap().is_empty());
    assert!(store.query_phase_logs("run-t1-orphan").unwrap().is_empty());
    assert!(store.query_latest_phase_logs("T1").unwrap().is_empty());
    assert!(store.get_task_cli_override("T1").unwrap().is_none());
    assert!(store.query_task_runs("T1").unwrap().is_empty());
    assert!(store.query_task_artifacts("T1").unwrap().is_empty());
    assert!(store.query_commentary("T1").unwrap().is_empty());

    // 7. Verify T2 and app settings remain untouched
    assert!(store
        .query_tasks()
        .unwrap()
        .iter()
        .any(|t| t.code.as_str() == "T2"));
    assert_eq!(store.query_phase_logs("run-t2-1").unwrap().len(), 1);
    assert_eq!(
        store.get_task_cli_override("T2").unwrap().as_deref(),
        Some("claude")
    );
    let settings = store.get_app_settings().unwrap();
    assert_eq!(settings.theme, "light");
}

#[test]
fn test_t117_hard_delete_atomic_rollback_on_failure() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    let make_task = |code: &str, slug: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::InProgress,
        priority: "MEDIUM".to_string(),
        created: "2026-11-21T10:00:00Z".to_string(),
        last_updated: "2026-11-21T12:00:00Z".to_string(),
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

    store.upsert_task(&make_task("T3", "task-three")).unwrap();
    store
        .record_run_start(NewRunParams {
            run_id: "run-t3-1",
            task_code: "T3",
            slug: "task-three",
            provider: "gemini",
            model: None,
            started_at: "2026-11-21T10:00:00Z",
        })
        .unwrap();

    store
        .record_phase_log(NewPhaseLogParams {
            run_id: "run-t3-1",
            task_code: "T3",
            phase: "implement",
            status: "in_progress",
            verdict: None,
            log_output: Some("t3 sensitive output"),
            started_at: "2026-11-21T10:01:00Z",
            completed_at: None,
            duration_ms: None,
        })
        .unwrap();

    store.set_task_cli_override("T3", Some("qwen")).unwrap();

    // Install aborting trigger on tasks table
    {
        let conn = store.conn.lock().unwrap();
        conn.execute_batch(
                "CREATE TRIGGER abort_delete_on_tasks BEFORE DELETE ON tasks BEGIN SELECT RAISE(ABORT, 'forced test abort'); END;",
            )
            .unwrap();
    }

    // Hard delete should fail
    let result = store.hard_delete_task("T3");
    assert!(
        result.is_err(),
        "hard delete must propagate trigger failure"
    );

    // Verify atomic rollback preserved all T3 records
    assert!(store
        .query_tasks()
        .unwrap()
        .iter()
        .any(|t| t.code.as_str() == "T3"));
    assert_eq!(store.query_phase_logs("run-t3-1").unwrap().len(), 1);
    assert_eq!(
        store.get_task_cli_override("T3").unwrap().as_deref(),
        Some("qwen")
    );

    // Remove trigger and retry
    {
        let conn = store.conn.lock().unwrap();
        conn.execute_batch("DROP TRIGGER abort_delete_on_tasks;")
            .unwrap();
    }

    store
        .hard_delete_task("T3")
        .expect("successful retry after trigger removal");
    assert!(!store
        .query_tasks()
        .unwrap()
        .iter()
        .any(|t| t.code.as_str() == "T3"));
    assert!(store.query_phase_logs("run-t3-1").unwrap().is_empty());
    assert!(store.get_task_cli_override("T3").unwrap().is_none());
}

#[test]
fn test_t118_retention_and_archive_validate_offsets_and_report_invalid_timestamps() {
    let store = SqliteStore::open_in_memory().expect("open in memory db");

    let make_task = |code: &str, slug: &str, last_updated: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code}"),
        status: crate::model::TaskStatus::Completed,
        priority: "HIGH".to_string(),
        created: "2026-11-01T00:00:00Z".to_string(),
        last_updated: last_updated.to_string(),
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

    // 1. Recycle-bin retention with offset and invalid timestamps
    // T1: soft deleted at 2026-11-01T00:00:00-11:00 == 2026-11-01T11:00:00Z
    store
        .upsert_task(&make_task("T1", "offset-bin", "2026-11-01T00:00:00Z"))
        .unwrap();
    store
        .soft_delete_task("T1", "2026-11-01T00:00:00-11:00")
        .unwrap();

    // T2: impossible calendar date
    store
        .upsert_task(&make_task("T2", "bad-date-bin", "2026-11-01T00:00:00Z"))
        .unwrap();
    store
        .soft_delete_task("T2", "2026-02-31T00:00:00Z")
        .unwrap();

    // T3: malformed separators / trailing garbage
    store
        .upsert_task(&make_task("T3", "garbage-bin", "2026-11-01T00:00:00Z"))
        .unwrap();
    store
        .soft_delete_task("T3", "2026/11/01X00:00:00garbage")
        .unwrap();

    // At 2026-11-08T00:00:00Z only 157 hours elapsed for T1 (< 168h / 7 days)
    let now_157h =
        crate::traits::SystemClock::parse_iso8601_strict("2026-11-08T00:00:00Z").unwrap();
    let report_157 = store.purge_expired_bin_detailed(7, now_157h).unwrap();
    assert!(
        report_157.purged.is_empty(),
        "T1 must not purge before 7 full days; T2 and T3 must be skipped"
    );
    assert_eq!(report_157.skipped_invalid.len(), 2);
    assert!(report_157
        .skipped_invalid
        .iter()
        .any(|d| d.task_code == "T2" && d.field == "deleted_at"));
    assert!(report_157
        .skipped_invalid
        .iter()
        .any(|d| d.task_code == "T3" && d.field == "deleted_at"));

    // At 2026-11-08T10:59:59Z still 1 second short of 7 full days
    let now_almost =
        crate::traits::SystemClock::parse_iso8601_strict("2026-11-08T10:59:59Z").unwrap();
    let report_almost = store.purge_expired_bin_detailed(7, now_almost).unwrap();
    assert!(report_almost.purged.is_empty());

    // At 2026-11-08T11:00:00Z exactly 168 hours elapsed -> T1 purges, T2 & T3 preserved
    let now_168h =
        crate::traits::SystemClock::parse_iso8601_strict("2026-11-08T11:00:00Z").unwrap();
    let report_168 = store.purge_expired_bin_detailed(7, now_168h).unwrap();
    assert_eq!(report_168.purged.len(), 1);
    assert_eq!(report_168.purged[0].0, "T1");
    assert_eq!(report_168.skipped_invalid.len(), 2);

    let remaining_bin = store.query_bin_tasks().unwrap();
    assert_eq!(remaining_bin.len(), 2);

    // 2. Automatic archival respects offset timestamps and skips invalid ones with diagnostics
    // T4: completed at 2026-11-05T00:00:00-11:00 == 2026-11-05T11:00:00Z (at 11-08T00:00Z only 61h < 72h)
    store
        .upsert_task(&make_task("T4", "offset-arch", "2026-11-05T00:00:00-11:00"))
        .unwrap();
    // T5: invalid naive timestamp (missing timezone)
    store
        .upsert_task(&make_task("T5", "naive-arch", "2026-11-01T00:00:00"))
        .unwrap();

    let arch_early = store
        .archive_completed_tasks_older_than_detailed(3, now_157h, "2026-11-08T00:00:00Z")
        .unwrap();
    assert_eq!(arch_early.archived_count, 0);
    assert_eq!(arch_early.skipped_invalid.len(), 1);
    assert_eq!(arch_early.skipped_invalid[0].task_code, "T5");
    assert_eq!(arch_early.skipped_invalid[0].field, "last_updated");

    // At 2026-11-08T11:00:00Z exactly 72h elapsed for T4 -> T4 archived, T5 still untouched
    let arch_due = store
        .archive_completed_tasks_older_than_detailed(3, now_168h, "2026-11-08T11:00:00Z")
        .unwrap();
    assert_eq!(arch_due.archived_count, 1);
    assert_eq!(arch_due.skipped_invalid.len(), 1);

    let tasks_after = store.query_tasks().unwrap();
    let t4 = tasks_after
        .iter()
        .find(|t| t.code.as_str() == "T4")
        .unwrap();
    let t5 = tasks_after
        .iter()
        .find(|t| t.code.as_str() == "T5")
        .unwrap();
    assert!(t4.archived, "T4 should be archived at 72h UTC boundary");
    assert!(!t5.archived, "T5 with invalid timestamp must not archive");
}

#[test]
fn test_t221_import_tasks_rolls_back_all_changes_on_row_failure_and_recovers_on_retry() {
    let store = SqliteStore::open_in_memory().unwrap();

    let make_task = |code: &str, slug: &str, title: &str, created: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: title.to_string(),
        status: TaskStatus::TaskStarted,
        priority: "MEDIUM".to_string(),
        created: created.to_string(),
        last_updated: "2026-10-02T00:00:00Z".to_string(),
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

    // Empty slice is a no-op
    assert_eq!(store.import_tasks(&[]).unwrap(), 0);

    // Seed existing T1 (archived with lifecycle timestamp) and soft-deleted T4
    let mut t1_initial = make_task("T1", "existing-one", "Original T1", "2026-10-01T00:00:00Z");
    t1_initial.archived = true;
    t1_initial.archived_at = Some("2026-10-05T00:00:00Z".to_string());
    store.upsert_task(&t1_initial).unwrap();

    let t4_initial = make_task("T4", "binned-four", "Original T4", "2026-10-01T00:00:00Z");
    store.upsert_task(&t4_initial).unwrap();
    store
        .soft_delete_task("T4", "2026-10-06T00:00:00Z")
        .unwrap();

    // Inject a failure on T3 insertion after T1 (update) and T2 (insert)
    {
        let conn = store.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_t3_insert
                 BEFORE INSERT ON tasks
                 WHEN NEW.code = 'T3'
                 BEGIN
                     SELECT RAISE(ABORT, 'injected T3 failure');
                 END;",
        )
        .unwrap();
    }

    let mut t1_updated = make_task("T1", "existing-one", "Updated T1", "2026-12-01T00:00:00Z");
    t1_updated.last_updated = "2026-12-08T00:00:00Z".to_string();
    let t2_new = make_task("T2", "new-two", "New T2", "2026-12-08T00:00:00Z");
    let t3_fail = make_task("T3", "failing-three", "Failing T3", "2026-12-08T00:00:00Z");
    let t4_without_deleted = make_task("T4", "binned-four", "Updated T4", "2026-12-01T00:00:00Z");

    let batch = vec![t1_updated, t2_new, t3_fail, t4_without_deleted];

    // 1. Direct slice import fails on T3 and rolls back T1 update and T2 insert
    let err = store.import_tasks(&batch).unwrap_err().to_string();
    assert!(
        err.contains("T3") && err.contains("injected T3 failure"),
        "error must identify failing task code and cause, got: {err}"
    );

    let tasks_after_fail = store.query_tasks().unwrap();
    assert_eq!(
        tasks_after_fail.len(),
        1,
        "neither T2 nor T3 should commit after rollback"
    );
    assert_eq!(tasks_after_fail[0].code.as_str(), "T1");
    assert_eq!(tasks_after_fail[0].title, "Original T1");
    assert_eq!(tasks_after_fail[0].created, "2026-10-01T00:00:00Z");
    assert!(tasks_after_fail[0].archived);
    assert_eq!(
        tasks_after_fail[0].archived_at.as_deref(),
        Some("2026-10-05T00:00:00Z")
    );

    let bin_after_fail = store.query_bin_tasks().unwrap();
    assert_eq!(bin_after_fail.len(), 1);
    assert_eq!(bin_after_fail[0].title, "Original T4");
    assert_eq!(
        bin_after_fail[0].deleted_at.as_deref(),
        Some("2026-10-06T00:00:00Z")
    );

    // 2. Path-based migrate_tasks_from_index shares the same atomic rollback
    let tmp = tempfile::tempdir().unwrap();
    let index_path = tmp.path().join("index.json");
    crate::queue::TaskQueue::save_index(&index_path, &batch).unwrap();
    let migrate_err = store
        .migrate_tasks_from_index(&index_path)
        .unwrap_err()
        .to_string();
    assert!(migrate_err.contains("T3"));
    assert_eq!(store.query_tasks().unwrap().len(), 1);

    // 3. Drop the trigger and retry against the same store
    {
        let conn = store.conn.lock().unwrap();
        conn.execute_batch("DROP TRIGGER fail_t3_insert;").unwrap();
    }
    assert_eq!(store.import_tasks(&batch).unwrap(), 4);

    let tasks_after_retry = store.query_tasks().unwrap();
    assert_eq!(tasks_after_retry.len(), 3);
    let t1_after = tasks_after_retry
        .iter()
        .find(|t| t.code.as_str() == "T1")
        .unwrap();
    assert_eq!(t1_after.title, "Updated T1");
    assert_eq!(
        t1_after.created, "2026-10-01T00:00:00Z",
        "ON CONFLICT must preserve original creation timestamp"
    );
    assert!(!t1_after.archived);
    assert!(tasks_after_retry.iter().any(|t| t.code.as_str() == "T2"));
    assert!(tasks_after_retry.iter().any(|t| t.code.as_str() == "T3"));

    // T4 preserved its SQLite deleted_at via COALESCE while accepting title update
    let bin_after_retry = store.query_bin_tasks().unwrap();
    assert_eq!(bin_after_retry.len(), 1);
    assert_eq!(bin_after_retry[0].code.as_str(), "T4");
    assert_eq!(bin_after_retry[0].title, "Updated T4");
    assert_eq!(
        bin_after_retry[0].deleted_at.as_deref(),
        Some("2026-10-06T00:00:00Z")
    );
}

#[test]
fn test_t255_legacy_adoption_proven_single_queue_including_wal_and_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path();
    let alpha = parent.join("alpha");
    std::fs::create_dir_all(&alpha).unwrap();

    let t1_alpha = crate::model::TaskEntry {
        code: crate::model::TaskCode::new("T1").unwrap(),
        slug: "alpha-feature".to_string(),
        title: "Alpha Task".to_string(),
        status: TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: "2026-11-01T00:00:00Z".to_string(),
        last_updated: "2026-11-02T00:00:00Z".to_string(),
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
    crate::queue::TaskQueue::save_index(&alpha.join("index.json"), std::slice::from_ref(&t1_alpha))
        .unwrap();

    // Seed legacy <parent>/dusky.db in WAL mode with an open connection so WAL frames remain active
    let legacy_db = parent.join("dusky.db");
    let legacy_store = SqliteStore::open(&legacy_db).unwrap();
    legacy_store.upsert_task(&t1_alpha).unwrap();
    legacy_store
        .record_run_start(NewRunParams {
            run_id: "run-alpha-legacy-1",
            task_code: "T1",
            slug: "T1-alpha-feature",
            provider: "gemini",
            model: None,
            started_at: "2026-11-02T01:00:00Z",
        })
        .unwrap();

    // Concurrent startup against the same queue must converge deterministically
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let alpha_clone = alpha.clone();
        let barrier_clone = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier_clone.wait();
            prepare_default_queue_database(&alpha_clone)
        }));
    }
    for handle in handles {
        let res = handle
            .join()
            .unwrap()
            .expect("concurrent adoption must succeed");
        assert_eq!(res.db_path(), alpha.join("dusky.db").as_path());
    }
    drop(legacy_store);

    // Adopted queue DB contains all historical tasks and runs; legacy DB is preserved untouched
    let alpha_db = alpha.join("dusky.db");
    assert!(alpha_db.is_file());
    assert!(legacy_db.is_file());
    let adopted = SqliteStore::open(&alpha_db).unwrap();
    let tasks = adopted.query_tasks().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].slug, "alpha-feature");
    let runs = adopted.query_task_runs("T1").unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, "run-alpha-legacy-1");

    // No leftover staging directories
    for entry in std::fs::read_dir(&alpha).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        assert!(
            !name.starts_with(".dusky-adopt-"),
            "staging dir leaked: {name}"
        );
    }

    // Reopening alpha deterministically uses ExistingQueueDb
    assert_eq!(
        prepare_default_queue_database(&alpha).unwrap(),
        QueueDatabaseResolution::ExistingQueueDb(alpha_db)
    );

    // Adding a new sibling beta after alpha has already adopted legacy DB starts fresh cleanly
    let beta = parent.join("beta");
    std::fs::create_dir_all(&beta).unwrap();
    let mut t1_beta = t1_alpha;
    t1_beta.slug = "beta-feature".to_string();
    t1_beta.title = "Beta Task".to_string();
    crate::queue::TaskQueue::save_index(&beta.join("index.json"), &[t1_beta]).unwrap();

    match prepare_default_queue_database(&beta).unwrap() {
        QueueDatabaseResolution::FreshQueueDbPreservingSiblingLegacy {
            queue_db,
            legacy_db: preserved,
            owner_dir,
        } => {
            assert_eq!(queue_db, beta.join("dusky.db"));
            assert_eq!(preserved, legacy_db);
            assert_eq!(
                canonical_or_original(&owner_dir),
                canonical_or_original(&alpha)
            );
        }
        other => panic!("expected FreshQueueDbPreservingSiblingLegacy, got: {other:?}"),
    }
}

#[test]
fn test_t255_legacy_attribution_rejects_ambiguous_unproven_and_code_only_stores() {
    let make_task = |code: &str, slug: &str, created: &str| crate::model::TaskEntry {
        code: crate::model::TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: format!("Task {code} {slug}"),
        status: TaskStatus::TaskStarted,
        priority: "MEDIUM".to_string(),
        created: created.to_string(),
        last_updated: created.to_string(),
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

    // 1. Merely matching task code (T1) with different slug must NOT adopt
    {
        let dir = tempfile::tempdir().unwrap();
        let alpha = dir.path().join("alpha");
        std::fs::create_dir_all(&alpha).unwrap();
        crate::queue::TaskQueue::save_index(
            &alpha.join("index.json"),
            &[make_task("T1", "alpha-slug", "2026-11-01T00:00:00Z")],
        )
        .unwrap();
        let legacy_db = dir.path().join("dusky.db");
        let legacy = SqliteStore::open(&legacy_db).unwrap();
        legacy
            .upsert_task(&make_task("T1", "different-slug", "2026-11-01T00:00:00Z"))
            .unwrap();
        drop(legacy);

        let err = prepare_default_queue_database(&alpha).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains(&legacy_db.display().to_string()),
            "error must report exact preserved legacy path: {msg}"
        );
        assert!(legacy_db.is_file());
        assert!(!alpha.join("dusky.db").exists());
    }

    // 2. Bare code-only run without distinguishing slug must NOT adopt
    {
        let dir = tempfile::tempdir().unwrap();
        let alpha = dir.path().join("alpha");
        std::fs::create_dir_all(&alpha).unwrap();
        crate::queue::TaskQueue::save_index(
            &alpha.join("index.json"),
            &[make_task("T1", "alpha-slug", "2026-11-01T00:00:00Z")],
        )
        .unwrap();
        let legacy_db = dir.path().join("dusky.db");
        let legacy = SqliteStore::open(&legacy_db).unwrap();
        legacy
            .record_run_start(NewRunParams {
                run_id: "run-bare-1",
                task_code: "T1",
                slug: "T1",
                provider: "gemini",
                model: None,
                started_at: "2026-11-01T00:00:00Z",
            })
            .unwrap();
        drop(legacy);

        let err = prepare_default_queue_database(&alpha).unwrap_err();
        assert!(err.to_string().contains(&legacy_db.display().to_string()));
        assert!(!alpha.join("dusky.db").exists());
    }

    // 3. Mixed multi-queue legacy database is ambiguous for both queues
    {
        let dir = tempfile::tempdir().unwrap();
        let alpha = dir.path().join("alpha");
        let beta = dir.path().join("beta");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::create_dir_all(&beta).unwrap();
        let t_alpha = make_task("T1", "alpha-only", "2026-11-01T00:00:00Z");
        let t_beta = make_task("T2", "beta-only", "2026-11-01T00:00:00Z");
        crate::queue::TaskQueue::save_index(
            &alpha.join("index.json"),
            std::slice::from_ref(&t_alpha),
        )
        .unwrap();
        crate::queue::TaskQueue::save_index(
            &beta.join("index.json"),
            std::slice::from_ref(&t_beta),
        )
        .unwrap();

        let legacy_db = dir.path().join("dusky.db");
        let legacy = SqliteStore::open(&legacy_db).unwrap();
        legacy.upsert_task(&t_alpha).unwrap();
        legacy.upsert_task(&t_beta).unwrap();
        drop(legacy);

        assert!(prepare_default_queue_database(&alpha).is_err());
        assert!(prepare_default_queue_database(&beta).is_err());
        assert!(!alpha.join("dusky.db").exists());
        assert!(!beta.join("dusky.db").exists());
    }

    // 4. Two sibling queues sharing identical (T1, shared-slug) are ambiguous
    {
        let dir = tempfile::tempdir().unwrap();
        let alpha = dir.path().join("alpha");
        let beta = dir.path().join("beta");
        std::fs::create_dir_all(&alpha).unwrap();
        std::fs::create_dir_all(&beta).unwrap();
        let shared = make_task("T1", "shared-slug", "2026-11-01T00:00:00Z");
        crate::queue::TaskQueue::save_index(
            &alpha.join("index.json"),
            std::slice::from_ref(&shared),
        )
        .unwrap();
        crate::queue::TaskQueue::save_index(
            &beta.join("index.json"),
            std::slice::from_ref(&shared),
        )
        .unwrap();

        let legacy_db = dir.path().join("dusky.db");
        let legacy = SqliteStore::open(&legacy_db).unwrap();
        legacy.upsert_task(&shared).unwrap();
        drop(legacy);

        let err_alpha = prepare_default_queue_database(&alpha).unwrap_err();
        assert!(err_alpha
            .to_string()
            .contains(&legacy_db.display().to_string()));
        assert!(prepare_default_queue_database(&beta).is_err());
        assert!(!alpha.join("dusky.db").exists());
    }

    // 5. Empty legacy DB (no provenance) and corrupt legacy DB are preserved untouched
    {
        let dir = tempfile::tempdir().unwrap();
        let alpha = dir.path().join("alpha");
        std::fs::create_dir_all(&alpha).unwrap();
        let legacy_db = dir.path().join("dusky.db");
        let legacy = SqliteStore::open(&legacy_db).unwrap();
        drop(legacy);
        let err_empty = prepare_default_queue_database(&alpha).unwrap_err();
        assert!(err_empty
            .to_string()
            .contains(&legacy_db.display().to_string()));
        assert!(!alpha.join("dusky.db").exists());

        std::fs::write(&legacy_db, b"corrupt-legacy-bytes").unwrap();
        let err_corrupt = prepare_default_queue_database(&alpha).unwrap_err();
        assert!(err_corrupt
            .to_string()
            .contains(&legacy_db.display().to_string()));
        assert_eq!(std::fs::read(&legacy_db).unwrap(), b"corrupt-legacy-bytes");
        assert!(!alpha.join("dusky.db").exists());
    }
}

#[test]
fn test_t281_sqlite_migration_adds_started_at_and_preserves_initial_value() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy-no-started-at.db");

    // Build a pre-T281 SQLite database whose `tasks` table omits `started_at`.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
                r#"
                CREATE TABLE tasks (
                    code TEXT PRIMARY KEY,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    status TEXT NOT NULL,
                    priority TEXT NOT NULL,
                    created TEXT NOT NULL,
                    last_updated TEXT NOT NULL,
                    description TEXT,
                    commit_hash TEXT,
                    user_input TEXT,
                    paused INTEGER NOT NULL DEFAULT 1,
                    pid INTEGER,
                    blocked_by TEXT,
                    mode TEXT,
                    cli_override TEXT,
                    archived INTEGER NOT NULL DEFAULT 0,
                    archived_at TEXT,
                    deleted_at TEXT,
                    stage TEXT NOT NULL DEFAULT 'PENDING'
                );
                INSERT INTO tasks (
                    code, slug, title, status, priority, created, last_updated, paused, archived, stage
                ) VALUES (
                    'T1', 'legacy-task', 'Legacy Task', 'TASK_STARTED', 'HIGH',
                    '2026-12-01T00:00:00Z', '2026-12-01T01:00:00Z', 1, 0, 'TASK_STARTED'
                );
                "#,
            )
            .unwrap();
    }

    // Opening with SqliteStore must migrate `tasks.started_at` cleanly without data loss.
    let store = SqliteStore::open(&db_path).expect("migrate legacy DB cleanly");
    let loaded = store.query_tasks().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].code.as_str(), "T1");
    assert_eq!(
        loaded[0].started_at, None,
        "legacy TASK_STARTED row without slot assignment must keep started_at = None"
    );

    // Recording slot assignment sets started_at once.
    let first_start = "2026-12-16T08:30:00Z";
    store.record_task_started_at("T1", first_start).unwrap();
    assert_eq!(
        store.query_tasks().unwrap()[0].started_at.as_deref(),
        Some(first_start)
    );

    // Subsequent record_task_started_at calls or upserts (with None or a later timestamp)
    // must preserve the initial slot-assignment timestamp.
    store
        .record_task_started_at("T1", "2026-12-16T09:45:00Z")
        .unwrap();
    assert_eq!(
        store.query_tasks().unwrap()[0].started_at.as_deref(),
        Some(first_start)
    );

    let mut reimport_none = loaded[0].clone();
    reimport_none.started_at = None;
    store.upsert_task(&reimport_none).unwrap();
    assert_eq!(
        store.query_tasks().unwrap()[0].started_at.as_deref(),
        Some(first_start),
        "re-importing a snapshot without started_at must not erase recorded started_at"
    );

    let mut reimport_later = loaded[0].clone();
    reimport_later.started_at = Some("2026-12-16T11:00:00Z".to_string());
    store.upsert_task(&reimport_later).unwrap();
    assert_eq!(
        store.query_tasks().unwrap()[0].started_at.as_deref(),
        Some(first_start),
        "re-importing a later started_at must preserve the original initial start date"
    );
}

#[test]
fn test_t293_finops_migration_adds_columns_to_legacy_phase_logs() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy-no-finops.db");

    // Build a pre-T293 SQLite database whose `phase_logs` table lacks FinOps columns.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
                r#"
                CREATE TABLE task_runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    run_id TEXT UNIQUE NOT NULL,
                    task_code TEXT NOT NULL,
                    slug TEXT NOT NULL,
                    status TEXT NOT NULL,
                    provider TEXT NOT NULL,
                    model TEXT,
                    started_at TEXT NOT NULL,
                    completed_at TEXT,
                    duration_ms INTEGER
                );
                CREATE TABLE phase_logs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    run_id TEXT NOT NULL,
                    task_code TEXT NOT NULL,
                    phase TEXT NOT NULL,
                    status TEXT NOT NULL,
                    verdict TEXT,
                    log_output TEXT,
                    started_at TEXT NOT NULL,
                    completed_at TEXT,
                    duration_ms INTEGER
                );
                INSERT INTO task_runs (run_id, task_code, slug, status, provider, started_at)
                VALUES ('run-legacy', 'T10', 'legacy', 'completed', 'claude', '2026-12-01T00:00:00Z');
                INSERT INTO phase_logs (run_id, task_code, phase, status, started_at, duration_ms)
                VALUES ('run-legacy', 'T10', 'requirement', 'complete', '2026-12-01T00:00:00Z', 1200);
                "#,
            )
            .unwrap();
    }

    // Opening with SqliteStore must migrate `phase_logs` cleanly and preserve legacy rows.
    let store = SqliteStore::open(&db_path).expect("migrate legacy phase_logs cleanly");
    let legacy_detail = store.query_task_finops("T10").expect("query legacy task");
    assert_eq!(legacy_detail.phases.len(), 1);
    assert_eq!(legacy_detail.summary.total_tokens, 0);
    assert_eq!(legacy_detail.summary.cost_usd, 0.0);

    // Recording new FinOps usage works alongside the migrated legacy row.
    let usage = crate::provider::TokenUsage {
        input_tokens: Some(4000),
        output_tokens: Some(1000),
        cache_read_tokens: Some(2000),
        cache_write_tokens: Some(0),
        model: Some("claude-sonnet-4-6".to_string()),
        reported_cost_usd: Some(0.028),
    };
    store
        .record_phase_log_with_usage(
            NewPhaseLogParams {
                run_id: "run-legacy",
                task_code: "T10",
                phase: "implement",
                status: "complete",
                verdict: None,
                log_output: Some("implemented"),
                started_at: "2026-12-01T00:01:00Z",
                completed_at: Some("2026-12-01T00:02:00Z"),
                duration_ms: Some(60_000),
            },
            Some(&usage),
        )
        .expect("record finops phase log");

    let detail = store.query_task_finops("T10").expect("query migrated task");
    assert_eq!(detail.phases.len(), 2);
    assert_eq!(detail.summary.input_tokens, 4000);
    assert_eq!(detail.summary.output_tokens, 1000);
    assert_eq!(detail.summary.cache_read_tokens, 2000);
    assert_eq!(detail.summary.total_tokens, 7000);
    assert!((detail.summary.cost_usd - 0.028).abs() < 1e-9);
    assert_eq!(detail.phases[1].model.as_deref(), Some("claude-sonnet-4-6"));
}

#[test]
fn test_t301_sqlite_decomposition_migration_and_auto_decompose_default() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("legacy-pre-t301.db");

    // Build a legacy tasks table omitting parent_code and scope.
    {
        let conn = Connection::open(&db_path).expect("open raw sqlite");
        conn.execute_batch(
                r#"
                CREATE TABLE tasks (
                    code TEXT PRIMARY KEY,
                    slug TEXT NOT NULL,
                    title TEXT NOT NULL,
                    status TEXT NOT NULL,
                    priority TEXT NOT NULL,
                    created TEXT NOT NULL,
                    last_updated TEXT NOT NULL,
                    description TEXT,
                    commit_hash TEXT,
                    user_input TEXT,
                    paused INTEGER NOT NULL DEFAULT 1,
                    pid INTEGER,
                    blocked_by TEXT,
                    mode TEXT,
                    cli_override TEXT,
                    archived INTEGER NOT NULL DEFAULT 0,
                    started_at TEXT,
                    archived_at TEXT,
                    deleted_at TEXT
                );
                INSERT INTO tasks (code, slug, title, status, priority, created, last_updated, paused)
                VALUES ('T1', 'legacy-task', 'Legacy Task', 'PENDING', 'HIGH', '2026-12-16', '2026-12-16', 1);
                "#,
            )
            .expect("seed legacy schema");
    }

    let store = SqliteStore::open(&db_path).expect("migrate legacy db");
    let defaults = store.get_app_settings().expect("default settings");
    assert!(
        defaults.auto_decompose,
        "auto_decompose must default to true"
    );

    store
        .set_task_decomposition_meta("T1", Some("single"), Some("T300"))
        .expect("persist decomposition meta");
    let meta = store
        .query_task_decomposition_meta()
        .expect("query decomposition meta");
    assert_eq!(
        meta.get("T1"),
        Some(&TaskDecompositionMeta {
            parent_code: Some("T300".to_string()),
            scope: Some("single".to_string()),
        })
    );

    let mut updated = defaults;
    updated.auto_decompose = false;
    store
        .update_app_settings(&updated)
        .expect("save auto_decompose=false");
    let reloaded = store.get_app_settings().expect("reload settings");
    assert!(!reloaded.auto_decompose);
}

#[test]
fn test_t307_repositories_registry_and_slug_derivation() {
    assert_eq!(
        derive_slug_from_title("Add OAuth2 Login & Refresh!").unwrap(),
        "add-oauth2-login-refresh"
    );
    assert!(derive_slug_from_title("   !!!   ").is_err());

    let tmp = tempfile::tempdir().expect("tempdir");
    let non_git = tmp.path().join("plain-folder");
    std::fs::create_dir_all(&non_git).unwrap();

    let store = SqliteStore::open_in_memory().expect("in-memory sqlite");
    // Non-Git directory must be rejected.
    assert!(matches!(
        store.register_repository("Plain", &non_git.to_string_lossy(), true),
        Err(StoreMutationError::InvalidInput(_))
    ));

    // Register 8 Git repos to verify 7-colour pastel recycling (index 7 wraps back to 0).
    let mut ids = Vec::new();
    for i in 0..8 {
        let repo_dir = tmp.path().join(format!("repo-{i}"));
        std::fs::create_dir_all(repo_dir.join(".git")).unwrap();
        let rec = store
            .register_repository(&format!("Repo {i}"), &repo_dir.to_string_lossy(), true)
            .expect("register git repo");
        assert_eq!(rec.color_index, (i % REPO_PASTEL_PALETTE_LEN) as u8);
        ids.push(rec.id);
    }

    // Duplicate registration returns typed Conflict error.
    let dup = store.register_repository("Dup", &tmp.path().join("repo-0").to_string_lossy(), true);
    assert!(matches!(dup, Err(StoreMutationError::Conflict(_))));

    // Update friendly name and selected flag.
    let updated = store
        .update_repository(&ids[0], Some("Payments API"), Some(false))
        .unwrap()
        .expect("updated record");
    assert_eq!(updated.name, "Payments API");
    assert!(!updated.selected);

    // Delete unregisters without touching files on disk.
    assert!(store.delete_repository(&ids[0]).unwrap());
    assert!(tmp.path().join("repo-0/.git").is_dir());
}

#[test]
fn test_expand_leading_tilde_and_validate_git_repo_dir() {
    let home = std::env::var_os("HOME").expect("HOME env var");
    let expanded = expand_leading_tilde("~/dev/sample").expect("expand ~/");
    assert_eq!(expanded, PathBuf::from(&home).join("dev/sample"));
    assert_eq!(expand_leading_tilde("~").unwrap(), PathBuf::from(&home));
    assert_eq!(
        expand_leading_tilde("/abs/path").unwrap(),
        PathBuf::from("/abs/path")
    );
}
