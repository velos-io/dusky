//! T321 — queue dispatch rejections are logged; queued tasks expose hold reasons on the board API.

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
