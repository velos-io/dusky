use dusky_core::db::SqliteStore;
use dusky_core::model::{TaskCode, TaskEntry, TaskStatus};
use dusky_core::queue::TaskQueue;
use dusky_core::server::{HttpMethod, HttpRequest, HttpServer};
use std::fs;
use tempfile::tempdir;

fn sample(code: &str, slug: &str, status: TaskStatus) -> TaskEntry {
    TaskEntry {
        code: TaskCode::new(code).unwrap(),
        slug: slug.to_string(),
        title: "Fixture".to_string(),
        status,
        priority: "HIGH".to_string(),
        created: "2026-12-22T00:00:00Z".to_string(),
        last_updated: "2026-12-22T00:00:00Z".to_string(),
        description: None,
        commit: None,
        user_input: None,
        paused: false,
        pid: None,
        blocked_by: vec!["T9".to_string()],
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
}

fn browser_headers() -> Vec<(String, String)> {
    vec![
        ("Origin".into(), "http://localhost:9025".into()),
        ("Content-Type".into(), "application/json".into()),
    ]
}

#[test]
fn test_t321_board_surfaces_queue_hold_reason_for_blocked_head() {
    let tmp = tempdir().unwrap();
    let active = tmp.path();
    fs::write(active.join("index.json"), "[]").unwrap();
    let db = SqliteStore::open_in_memory().unwrap();
    TaskQueue::save_index(
        &active.join("index.json"),
        &[
            sample("T9", "blocker", TaskStatus::TaskStarted),
            sample("T10", "queued-head", TaskStatus::Pending),
        ],
    )
    .unwrap();
    fs::create_dir_all(active.join("T9-blocker")).unwrap();
    fs::create_dir_all(active.join("T10-queued-head")).unwrap();
    db.enqueue_task("T10").unwrap();

    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(active));
    assert_eq!(
        resp.status.code(),
        200,
        "{}",
        String::from_utf8_lossy(&resp.body)
    );
    let body = String::from_utf8_lossy(&resp.body);
    assert!(
        body.contains("queue_hold_reason"),
        "board payload must include queue_hold_reason: {body}"
    );
    assert!(
        body.contains("T9") || body.contains("prerequisite") || body.contains("depends"),
        "hold reason should mention dependency or blocker: {body}"
    );
}

#[test]
fn test_t371_hold_reasons_distinguish_dependency_wait_from_slot_and_fifo_holds() {
    let tmp = tempdir().unwrap();
    let active = tmp.path();
    fs::write(active.join("index.json"), "[]").unwrap();
    let db = SqliteStore::open_in_memory().unwrap();

    let mut t1 = sample("T1", "running-prereq", TaskStatus::TaskStarted);
    t1.blocked_by.clear();
    let mut t2 = sample("T2", "dep-waiting", TaskStatus::Pending);
    t2.blocked_by = vec!["T1".to_string()];
    let mut t3 = sample("T3", "ready-head", TaskStatus::Pending);
    t3.blocked_by.clear();
    let mut t4 = sample("T4", "ready-tail", TaskStatus::Pending);
    t4.blocked_by.clear();

    TaskQueue::save_index(&active.join("index.json"), &[t1, t2, t3, t4]).unwrap();
    for name in [
        "T1-running-prereq",
        "T2-dep-waiting",
        "T3-ready-head",
        "T4-ready-tail",
    ] {
        fs::create_dir_all(active.join(name)).unwrap();
    }

    let slots_dir = dusky_core::slot::SlotManager::slots_dir(active);
    dusky_core::slot::SlotManager::acquire_slot(&slots_dir, 1, "T1", std::process::id(), None)
        .unwrap();
    db.enqueue_task("T2").unwrap();
    db.enqueue_task("T3").unwrap();

    let req = HttpRequest {
        method: HttpMethod::Get,
        path: "/api/tasks".into(),
        query: None,
        headers: browser_headers(),
        body: Vec::new(),
    };
    let resp = HttpServer::handle_request_with_context(&req, Some(&db), Some(active));
    assert_eq!(resp.status.code(), 200);
    let board: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
    let arr = board.as_array().unwrap();
    let find_hold = |code: &str| -> String {
        arr.iter()
            .find(|v| v["code"].as_str() == Some(code))
            .and_then(|v| v["queue_hold_reason"].as_str())
            .unwrap_or("")
            .to_string()
    };

    let t2_hold = find_hold("T2");
    let t3_hold = find_hold("T3");
    assert!(
        t2_hold.contains("incomplete prerequisite(s): T1"),
        "T2 must surface dependency wait even when T1 occupies the sole slot: {t2_hold}"
    );
    assert!(
        t3_hold.contains("execution slot(s) are in use"),
        "T3 (no deps) must surface slot-occupancy hold: {t3_hold}"
    );
    assert_ne!(t2_hold, t3_hold);

    dusky_core::slot::SlotManager::release_slot_for_task(&slots_dir, "T1").unwrap();
    let bin_dir = tmp.path().join("fake-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_claude = bin_dir.join("claude");
    fs::write(&fake_claude, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_claude).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_claude, perms).unwrap();
    }
    let prev_path = std::env::var_os("PATH");
    let mut joined = std::ffi::OsString::from(bin_dir.as_os_str());
    if let Some(ref existing) = prev_path {
        joined.push(":");
        joined.push(existing);
    }
    std::env::set_var("PATH", &joined);
    let mut settings = db.get_app_settings().unwrap();
    settings.provider = "claude".into();
    db.update_app_settings(&settings).unwrap();
    db.enqueue_task("T4").unwrap();

    let resp_fifo = HttpServer::handle_request_with_context(&req, Some(&db), Some(active));
    match prev_path {
        Some(v) => std::env::set_var("PATH", v),
        None => std::env::remove_var("PATH"),
    }
    let board_fifo: serde_json::Value = serde_json::from_slice(&resp_fifo.body).unwrap();
    let t4_hold = board_fifo
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["code"].as_str() == Some("T4"))
        .and_then(|v| v["queue_hold_reason"].as_str())
        .unwrap_or("");
    assert!(
        t4_hold.contains("FIFO queue behind earlier eligible task T3"),
        "T4 must surface FIFO hold behind T3 when slots are free: {t4_hold}"
    );
}
