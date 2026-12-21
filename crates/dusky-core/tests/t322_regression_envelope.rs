//! T322 — queue admission edge-case regression envelope (NFR-4).
//!
//! | Edge | Coverage |
//! |------|----------|
//! | 1. Ready behind blocked head | `server::tests::test_t322_dependency_ready_bypasses_blocked_head` |
//! | 2. Parallelism > 1, global cap binds | `server::tests::test_t322_parallelism_two_global_cap_binds_third_launch` |
//! | 3. Multi-repo queues | `server::tests::test_t319_unified_admission_policy_mixed_and_two_repo_isolation` |
//! | 4. Stale dead-PID slot reaped | this file + `t279` phase 2 |
//! | 5. Rapid complete → requeue | `server::tests::test_t322_rapid_completion_requeue_without_double_admission` |
//! | 6. Partial index fail-closed | `server::tests::test_t322_partial_index_fails_closed_then_recovers` |
//!
//! Sibling envelope: `t279_single_slot_queue_drain`, `t80_reap_slots`, `index_lock_recovery`.

use dusky_core::slot::{ExecutionSlotInfo, SlotManager};
use std::fs;
use tempfile::tempdir;

#[test]
fn test_stale_dead_pid_slot_reaped_on_inspection_and_not_recounted() {
    let tmp = tempdir().unwrap();
    let slots_dir = SlotManager::slots_dir(tmp.path());
    fs::create_dir_all(&slots_dir).unwrap();
    let lock = slots_dir.join("slot-0.lock");
    fs::write(
        &lock,
        serde_json::to_string_pretty(&ExecutionSlotInfo {
            slot_index: 0,
            task_code: "T99".to_string(),
            pid: 99_999_999,
            acquired_at: "2026-12-22T00:00:00Z".to_string(),
            token: Some("stale-t322".to_string()),
            worktree_key: None,
        })
        .unwrap(),
    )
    .unwrap();

    let first = SlotManager::inspect_slots(&slots_dir);
    assert!(first.active.is_empty(), "dead owner must be reaped");
    assert_eq!(first.occupied_count, 0);
    assert!(!lock.exists(), "stale lock file must be removed");

    let second = SlotManager::inspect_slots(&slots_dir);
    assert_eq!(
        second.occupied_count, 0,
        "reaped slot must not count on re-inspection"
    );
}
