//! T320 — completion paths clear residual wait markers (FR-4 / AC-4).

use dusky_core::model::{TaskCode, TaskEntry, TaskStatus};
use dusky_core::queue::TaskQueue;
use std::fs;
use tempfile::tempdir;

fn sample(code: &str, status: TaskStatus, user_input: Option<&str>) -> TaskEntry {
    TaskEntry {
        code: TaskCode::new(code).unwrap(),
        slug: "fixture".to_string(),
        title: "Fixture".to_string(),
        status,
        priority: "HIGH".to_string(),
        created: "2026-12-22T00:00:00Z".to_string(),
        last_updated: "2026-12-22T00:00:00Z".to_string(),
        description: None,
        commit: None,
        user_input: user_input.map(|s| s.to_string()),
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
}

#[test]
fn test_complete_task_clears_wait_artifacts_and_user_input() {
    let tmp = tempdir().unwrap();
    let index = tmp.path().join("index.json");
    let task_dir = tmp.path().join("T320-clear-wait-state-on-completion");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join(".waiting-answer"), "Continue?").unwrap();
    fs::write(task_dir.join(".answer"), "yes").unwrap();
    fs::write(task_dir.join(".waiting-question-id"), "q-1").unwrap();

    let code = TaskCode::new("T320").unwrap();
    TaskQueue::save_index(
        &index,
        &[sample(
            "T320",
            TaskStatus::ImplementInProgress,
            Some("waiting"),
        )],
    )
    .unwrap();

    assert!(
        TaskQueue::complete_task(&index, &code, None, "2026-12-22T04:00:00Z", Some(&task_dir),)
            .unwrap()
    );

    assert!(!task_dir.join(".waiting-answer").exists());
    assert!(!task_dir.join(".answer").exists());
    assert!(!task_dir.join(".waiting-question-id").exists());

    let tasks = TaskQueue::load_index(&index).unwrap();
    assert_eq!(tasks[0].status, TaskStatus::TaskCompleted);
    assert_eq!(tasks[0].user_input, None);
}

#[test]
fn test_scrub_residual_wait_state_on_completed_entry() {
    let tmp = tempdir().unwrap();
    let task_dir = tmp.path().join("T1-fixture");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join(".waiting-answer"), "stale").unwrap();

    let mut entry = sample("T1", TaskStatus::Completed, Some("waiting"));
    TaskQueue::scrub_residual_wait_state_on_completed(&mut entry, &task_dir);
    assert_eq!(entry.user_input, None);
    assert!(!task_dir.join(".waiting-answer").exists());
}
