use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Errors arising from execution slot allocation and concurrency control.
#[derive(Debug, Error)]
pub enum SlotError {
    #[error("All execution slots busy ({active}/{limit})")]
    AllSlotsBusy { limit: usize, active: usize },

    #[error("Task {0} already holds an active execution slot")]
    TaskAlreadyRunning(String),

    #[error("I/O error managing execution slot: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Metadata recorded within a filesystem semaphore lock file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionSlotInfo {
    pub slot_index: usize,
    pub task_code: String,
    pub pid: u32,
    pub acquired_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Canonical checkout path for mutual exclusion (main repo root or worktree path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_key: Option<String>,
}

/// RAII guard for cross-process slot coordination using an advisory descriptor lock.
pub struct SlotDirectoryGuard {
    #[allow(dead_code)]
    _lock: crate::file_lock::FileLockGuard,
}

impl SlotDirectoryGuard {
    pub const COORDINATOR_LOCK_NAME: &'static str = ".coordinator.lock";

    pub fn acquire(slots_dir: &Path) -> std::io::Result<Self> {
        let lock_path = slots_dir.join(Self::COORDINATOR_LOCK_NAME);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        let _lock = crate::file_lock::FileLockGuard::acquire_exclusive(
            file,
            std::time::Duration::from_secs(5),
            std::time::Duration::from_millis(5),
        )?;
        Ok(Self { _lock })
    }
}

/// Check whether an operating system process identifier is currently running.
///
/// Reports unreaped zombies as alive. Use only to recover slot files from
/// previous server instances; intra-instance release must go through `reaper`.
#[cfg(unix)]
pub fn is_pid_alive(pid: u32) -> bool {
    crate::unix_pid::UnixPid::new(pid)
        .map(|p| p.probe_alive())
        .unwrap_or(false)
}

#[cfg(not(unix))]
pub fn is_pid_alive(_pid: u32) -> bool {
    true
}

/// Snapshot of execution slot occupancy after reaping definitively dead owners.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SlotOccupancy {
    /// Live, parseable execution slots (`pid != 0`).
    pub active: Vec<ExecutionSlotInfo>,
    /// Total occupied slots, including in-flight/unparseable lock reservations
    /// that must count against capacity (T98).
    pub occupied_count: usize,
}

/// Slot semaphore manager coordinating concurrent task execution slots.
pub struct SlotManager;

impl SlotManager {
    /// Directory name used for semaphore lock files.
    pub const SLOTS_DIR_NAME: &'static str = ".slots";

    /// Resolve the slots directory path within an active task storage directory.
    pub fn slots_dir(active_dir: &Path) -> PathBuf {
        active_dir.join(Self::SLOTS_DIR_NAME)
    }

    /// Read and validate an individual slot file, returning the metadata if valid.
    pub fn read_slot_file(path: &Path) -> Option<ExecutionSlotInfo> {
        let content = fs::read_to_string(path).ok()?;
        serde_json::from_str::<ExecutionSlotInfo>(&content).ok()
    }

    /// Internal implementation of stale slot cleaning, run under coordinator lock.
    fn clean_stale_slots_inner(slots_dir: &Path) -> Vec<ExecutionSlotInfo> {
        if !slots_dir.is_dir() {
            return Vec::new();
        }

        // Clean any abandoned scratch files
        if let Ok(entries) = fs::read_dir(slots_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with(".slot-") && name.contains(".scratch.") {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }

        let mut active = Vec::new();
        if let Ok(entries) = fs::read_dir(slots_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = match path.file_name().and_then(|s| s.to_str()) {
                    Some(n) => n,
                    None => continue,
                };
                if name.starts_with("slot-") && name.ends_with(".lock") {
                    if let Some(info) = Self::read_slot_file(&path) {
                        if is_pid_alive(info.pid) {
                            active.push(info);
                        } else {
                            // Definitively dead owner: reap stale slot file
                            let _ = fs::remove_file(&path);
                        }
                    } else {
                        // Unparseable / in-flight lock file:
                        // Do NOT remove on sight (AC 1, AC 4).
                        // Treat as occupied capacity to prevent races.
                        let slot_idx = name
                            .trim_start_matches("slot-")
                            .trim_end_matches(".lock")
                            .parse::<usize>()
                            .unwrap_or(usize::MAX);
                        if slot_idx != usize::MAX {
                            active.push(ExecutionSlotInfo {
                                slot_index: slot_idx,
                                task_code: "unknown".to_string(),
                                pid: 0,
                                acquired_at: String::new(),
                                token: None,
                                worktree_key: None,
                            });
                        }
                    }
                }
            }
        }
        active.sort_by_key(|s| s.slot_index);
        active
    }

    /// Inspect all slot lock files under coordinator guard, remove dead owners,
    /// and return both live execution slots and total occupied slot count
    /// (including in-flight/unparseable reservations).
    pub fn inspect_slots(slots_dir: &Path) -> SlotOccupancy {
        if !slots_dir.is_dir() {
            return SlotOccupancy::default();
        }
        let _guard = SlotDirectoryGuard::acquire(slots_dir).ok();
        let all = Self::clean_stale_slots_inner(slots_dir);
        let occupied_count = all.len();
        let active = all.into_iter().filter(|s| s.pid != 0).collect();
        SlotOccupancy {
            active,
            occupied_count,
        }
    }

    /// Count all currently occupied slots after reaping definitively dead owners,
    /// including in-flight/unparseable reservations (matching [`Self::acquire_slot`]).
    pub fn occupied_slot_count(slots_dir: &Path) -> usize {
        Self::inspect_slots(slots_dir).occupied_count
    }

    /// Inspect all slot lock files under coordinator guard, remove dead owners,
    /// and return the currently active execution slots.
    pub fn clean_stale_slots(slots_dir: &Path) -> Vec<ExecutionSlotInfo> {
        Self::inspect_slots(slots_dir).active
    }

    /// List currently active execution slots after cleaning stale ones.
    pub fn list_active_slots(slots_dir: &Path) -> Vec<ExecutionSlotInfo> {
        Self::clean_stale_slots(slots_dir)
    }

    /// Acquire an execution slot for `task_code` mapped to `pid` within `0..max_parallelism`.
    /// Returns a live slot that holds `worktree_key`, if any.
    pub fn find_worktree_key_blocker(
        slots_dir: &Path,
        worktree_key: &str,
    ) -> Option<ExecutionSlotInfo> {
        Self::list_active_slots(slots_dir)
            .into_iter()
            .find(|slot| slot.worktree_key.as_deref() == Some(worktree_key))
    }

    pub fn acquire_slot(
        slots_dir: &Path,
        max_parallelism: usize,
        task_code: &str,
        pid: u32,
        worktree_key: Option<&str>,
    ) -> Result<ExecutionSlotInfo, SlotError> {
        if !slots_dir.exists() {
            fs::create_dir_all(slots_dir)?;
        }

        let _guard = SlotDirectoryGuard::acquire(slots_dir)?;
        let active = Self::clean_stale_slots_inner(slots_dir);

        // Check if task is already running in an active slot
        if let Some(existing) = active
            .iter()
            .find(|s| s.task_code == task_code && s.pid != 0)
        {
            if is_pid_alive(existing.pid) {
                return Err(SlotError::TaskAlreadyRunning(task_code.to_string()));
            }
        }

        if active.len() >= max_parallelism {
            return Err(SlotError::AllSlotsBusy {
                limit: max_parallelism,
                active: active.len(),
            });
        }

        let clock = crate::traits::SystemClock::new();
        use crate::traits::Clock;
        let acquired_at = clock.now_iso8601();
        let timestamp_nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let token = format!("{pid}-{timestamp_nanos}-{task_code}");

        // Search for the lowest unoccupied slot index in 0..max_parallelism
        for slot_index in 0..max_parallelism {
            if active.iter().any(|s| s.slot_index == slot_index) {
                continue;
            }
            let slot_filename = format!("slot-{slot_index}.lock");
            let slot_path = slots_dir.join(&slot_filename);

            if slot_path.exists() {
                continue;
            }

            // Prepare complete metadata in scratch file first
            let scratch_filename = format!(".slot-{slot_index}.scratch.{pid}.{timestamp_nanos}");
            let scratch_path = slots_dir.join(&scratch_filename);

            let info = ExecutionSlotInfo {
                slot_index,
                task_code: task_code.to_string(),
                pid,
                acquired_at: acquired_at.clone(),
                token: Some(token.clone()),
                worktree_key: worktree_key.map(str::to_string),
            };

            let mut scratch_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&scratch_path)?;

            let json = serde_json::to_string_pretty(&info)?;
            scratch_file.write_all(json.as_bytes())?;
            scratch_file.flush()?;

            // Atomic publication with no replacement of an existing slot
            #[cfg(unix)]
            let publish_res = fs::hard_link(&scratch_path, &slot_path);
            #[cfg(not(unix))]
            let publish_res = fs::rename(&scratch_path, &slot_path);

            let _ = fs::remove_file(&scratch_path);

            match publish_res {
                Ok(()) => return Ok(info),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    continue;
                }
                Err(e) => return Err(SlotError::Io(e)),
            }
        }

        Err(SlotError::AllSlotsBusy {
            limit: max_parallelism,
            active: active.len(),
        })
    }

    /// Release the execution slot held by `task_code`, unlinking the semaphore lock file.
    pub fn release_slot_for_task(slots_dir: &Path, task_code: &str) -> Option<ExecutionSlotInfo> {
        Self::release_slot_with_token(slots_dir, task_code, None)
    }

    /// Release the execution slot held by `task_code`, verifying the optional owner token.
    pub fn release_slot_with_token(
        slots_dir: &Path,
        task_code: &str,
        expected_token: Option<&str>,
    ) -> Option<ExecutionSlotInfo> {
        if !slots_dir.is_dir() {
            return None;
        }

        let _guard = SlotDirectoryGuard::acquire(slots_dir).ok()?;

        if let Ok(entries) = fs::read_dir(slots_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = match path.file_name().and_then(|s| s.to_str()) {
                    Some(n) => n,
                    None => continue,
                };
                if name.starts_with("slot-") && name.ends_with(".lock") {
                    if let Some(info) = Self::read_slot_file(&path) {
                        if info.task_code == task_code {
                            if let Some(token) = expected_token {
                                if info.token.as_deref() != Some(token) {
                                    // Token mismatch: do not unlink replacement reservation
                                    return None;
                                }
                            }
                            let _ = fs::remove_file(&path);
                            return Some(info);
                        }
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_slot_acquisition_and_release() {
        let tmp = tempdir().expect("tempdir");
        let slots_dir = tmp.path().join(".slots");

        let current_pid = std::process::id();

        // Acquire slot 0
        let slot0 = SlotManager::acquire_slot(&slots_dir, 2, "T1", current_pid, None)
            .expect("acquire slot 0");
        assert_eq!(slot0.slot_index, 0);
        assert_eq!(slot0.task_code, "T1");

        // Acquire slot 1
        let slot1 = SlotManager::acquire_slot(&slots_dir, 2, "T2", current_pid, None)
            .expect("acquire slot 1");
        assert_eq!(slot1.slot_index, 1);
        assert_eq!(slot1.task_code, "T2");

        // Attempting a third task exceeds parallelism limit of 2
        let err = SlotManager::acquire_slot(&slots_dir, 2, "T3", current_pid, None);
        assert!(matches!(err, Err(SlotError::AllSlotsBusy { limit: 2, .. })));

        // Active slots list
        let active = SlotManager::list_active_slots(&slots_dir);
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].task_code, "T1");
        assert_eq!(active[1].task_code, "T2");

        // Release T1
        let released = SlotManager::release_slot_for_task(&slots_dir, "T1");
        assert!(released.is_some());
        assert_eq!(released.unwrap().task_code, "T1");

        // Now T3 can acquire a slot
        let slot_t3 = SlotManager::acquire_slot(&slots_dir, 2, "T3", current_pid, None)
            .expect("acquire slot for T3");
        assert_eq!(slot_t3.task_code, "T3");
        assert_eq!(slot_t3.slot_index, 0); // Re-used freed slot 0
    }

    #[test]
    fn test_stale_slot_recovery() {
        let tmp = tempdir().expect("tempdir");
        let slots_dir = tmp.path().join(".slots");
        fs::create_dir_all(&slots_dir).unwrap();

        // Create a slot with an inactive PID (e.g. 99999999)
        let stale_info = ExecutionSlotInfo {
            slot_index: 0,
            task_code: "T_DEAD".to_string(),
            pid: 99_999_999,
            acquired_at: "2026-11-09T00:00:00Z".to_string(),
            token: None,
            worktree_key: None,
        };
        let stale_path = slots_dir.join("slot-0.lock");
        fs::write(
            &stale_path,
            serde_json::to_string_pretty(&stale_info).unwrap(),
        )
        .unwrap();

        // Cleaning stale slots should reap it
        let active = SlotManager::clean_stale_slots(&slots_dir);
        assert!(active.is_empty());
        assert!(!stale_path.exists());
    }

    #[test]
    #[cfg(unix)]
    fn test_is_pid_alive_reports_unreaped_zombie_as_alive() {
        let mut child = std::process::Command::new("/usr/bin/true")
            .spawn()
            .expect("spawn /usr/bin/true");
        let pid = child.id();
        std::thread::sleep(std::time::Duration::from_millis(200));

        // While unreaped, the exited child is a zombie and kill(pid, 0)
        // still succeeds (T80 G4 / AC-7).
        assert!(
            is_pid_alive(pid),
            "is_pid_alive is zombie-blind and reports an unreaped exited child as alive"
        );

        child.wait().expect("reap zombie");
        assert!(
            !is_pid_alive(pid),
            "after wait() collects the exit, is_pid_alive must report false"
        );
    }

    #[test]
    fn test_t98_in_flight_slot_reservation_not_erased_by_inspection() {
        let tmp = tempdir().expect("tempdir");
        let slots_dir = tmp.path().join(".slots");
        fs::create_dir_all(&slots_dir).unwrap();

        let pid = std::process::id();

        // 1. Writer A starts preparing slot-0 (simulating partial / unparseable or in-flight reservation)
        let slot0_path = slots_dir.join("slot-0.lock");
        let _empty_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&slot0_path)
            .unwrap();

        // 2. Concurrent inspection calls list_active_slots / clean_stale_slots
        let _active = SlotManager::list_active_slots(&slots_dir);
        // The in-flight reservation must NOT have been unlinked!
        assert!(
            slot0_path.exists(),
            "Inspection must not erase in-flight slot reservation!"
        );

        // 3. A second acquisition (Writer B) at capacity 1 must be rejected (cannot claim slot 0)
        let res_b = SlotManager::acquire_slot(&slots_dir, 1, "T2", pid, None);
        assert!(
            res_b.is_err(),
            "Writer B must not acquire slot 0 while slot 0 is reserved!"
        );
    }

    #[test]
    fn test_t98_replacement_reservation_not_unlinked_by_stale_token() {
        let tmp = tempdir().expect("tempdir");
        let slots_dir = tmp.path().join(".slots");

        let pid = std::process::id();

        // Initial acquisition
        let slot_old = SlotManager::acquire_slot(&slots_dir, 1, "T1", pid, None).unwrap();
        let old_token = slot_old.token.clone().unwrap();

        // Simulate that slot was released and re-acquired with a fresh token
        SlotManager::release_slot_for_task(&slots_dir, "T1");
        let slot_new = SlotManager::acquire_slot(&slots_dir, 1, "T1", pid, None).unwrap();
        let new_token = slot_new.token.clone().unwrap();
        assert_ne!(old_token, new_token);

        // Attempting to release with the OLD stale token must fail and NOT unlink the replacement
        let released = SlotManager::release_slot_with_token(&slots_dir, "T1", Some(&old_token));
        assert!(released.is_none());
        assert!(slots_dir.join("slot-0.lock").exists());

        // Releasing with the matching token succeeds
        let released_valid =
            SlotManager::release_slot_with_token(&slots_dir, "T1", Some(&new_token));
        assert!(released_valid.is_some());
        assert!(!slots_dir.join("slot-0.lock").exists());
    }

    #[test]
    fn test_find_worktree_key_blocker_matches_live_slot() {
        let tmp = tempdir().expect("tempdir");
        let slots_dir = tmp.path().join(".slots");
        let pid = std::process::id();
        SlotManager::acquire_slot(&slots_dir, 2, "T1", pid, Some("/wt/a"))
            .expect("acquire with worktree key");
        assert!(SlotManager::find_worktree_key_blocker(&slots_dir, "/wt/a").is_some());
        assert!(SlotManager::find_worktree_key_blocker(&slots_dir, "/wt/b").is_none());
    }
}
