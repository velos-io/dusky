use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionSlotInfo {
    pub slot_index: usize,
    pub task_code: String,
    pub pid: u32,
    pub acquired_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_key: Option<String>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SlotOccupancy {
    pub active: Vec<ExecutionSlotInfo>,
    pub occupied_count: usize,
}

pub struct SlotManager;

impl SlotManager {
    pub const SLOTS_DIR_NAME: &'static str = ".slots";

    pub fn slots_dir(active_dir: &Path) -> PathBuf {
        active_dir.join(Self::SLOTS_DIR_NAME)
    }

    pub fn read_slot_file(path: &Path) -> Option<ExecutionSlotInfo> {
        let content = fs::read_to_string(path).ok()?;
        serde_json::from_str::<ExecutionSlotInfo>(&content).ok()
    }

    fn is_slot_lock_filename(name: &str) -> bool {
        name.starts_with("slot-") && name.ends_with(".lock")
    }

    fn remove_abandoned_scratch_files(slots_dir: &Path) {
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
    }

    fn in_flight_slot_placeholder(name: &str) -> Option<ExecutionSlotInfo> {
        let slot_index = name
            .trim_start_matches("slot-")
            .trim_end_matches(".lock")
            .parse::<usize>()
            .ok()?;
        if slot_index == usize::MAX {
            return None;
        }
        Some(ExecutionSlotInfo {
            slot_index,
            task_code: "unknown".to_string(),
            pid: 0,
            acquired_at: String::new(),
            token: None,
            worktree_key: None,
        })
    }

    fn clean_stale_slots_inner(slots_dir: &Path) -> Vec<ExecutionSlotInfo> {
        if !slots_dir.is_dir() {
            return Vec::new();
        }

        Self::remove_abandoned_scratch_files(slots_dir);

        let mut active = Vec::new();
        if let Ok(entries) = fs::read_dir(slots_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !Self::is_slot_lock_filename(name) {
                    continue;
                }
                if let Some(info) = Self::read_slot_file(&path) {
                    if is_pid_alive(info.pid) {
                        active.push(info);
                    } else {
                        let _ = fs::remove_file(&path);
                    }
                } else if let Some(placeholder) = Self::in_flight_slot_placeholder(name) {
                    active.push(placeholder);
                }
            }
        }
        active.sort_by_key(|s| s.slot_index);
        active
    }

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

    pub fn occupied_slot_count(slots_dir: &Path) -> usize {
        Self::inspect_slots(slots_dir).occupied_count
    }

    pub fn clean_stale_slots(slots_dir: &Path) -> Vec<ExecutionSlotInfo> {
        Self::inspect_slots(slots_dir).active
    }

    pub fn list_active_slots(slots_dir: &Path) -> Vec<ExecutionSlotInfo> {
        Self::clean_stale_slots(slots_dir)
    }

    pub fn find_worktree_key_blocker(
        slots_dir: &Path,
        worktree_key: &str,
    ) -> Option<ExecutionSlotInfo> {
        Self::list_active_slots(slots_dir)
            .into_iter()
            .find(|slot| slot.worktree_key.as_deref() == Some(worktree_key))
    }

    fn ensure_task_not_running(
        active: &[ExecutionSlotInfo],
        task_code: &str,
    ) -> Result<(), SlotError> {
        if let Some(existing) = active
            .iter()
            .find(|s| s.task_code == task_code && s.pid != 0)
        {
            if is_pid_alive(existing.pid) {
                return Err(SlotError::TaskAlreadyRunning(task_code.to_string()));
            }
        }
        Ok(())
    }

    fn publish_slot_atomically(
        slots_dir: &Path,
        slot_path: &Path,
        info: &ExecutionSlotInfo,
        timestamp_nanos: u128,
    ) -> Result<bool, SlotError> {
        let scratch_filename = format!(
            ".slot-{}.scratch.{}.{}",
            info.slot_index, info.pid, timestamp_nanos
        );
        let scratch_path = slots_dir.join(&scratch_filename);

        let mut scratch_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&scratch_path)?;

        let json = serde_json::to_string_pretty(info)?;
        scratch_file.write_all(json.as_bytes())?;
        scratch_file.flush()?;

        #[cfg(unix)]
        let publish_res = fs::hard_link(&scratch_path, slot_path);
        #[cfg(not(unix))]
        let publish_res = fs::rename(&scratch_path, slot_path);

        let _ = fs::remove_file(&scratch_path);

        match publish_res {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(SlotError::Io(e)),
        }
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

        Self::ensure_task_not_running(&active, task_code)?;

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

        for slot_index in 0..max_parallelism {
            if active.iter().any(|s| s.slot_index == slot_index) {
                continue;
            }
            let slot_path = slots_dir.join(format!("slot-{slot_index}.lock"));
            if slot_path.exists() {
                continue;
            }

            let info = ExecutionSlotInfo {
                slot_index,
                task_code: task_code.to_string(),
                pid,
                acquired_at: acquired_at.clone(),
                token: Some(token.clone()),
                worktree_key: worktree_key.map(str::to_string),
            };

            if Self::publish_slot_atomically(slots_dir, &slot_path, &info, timestamp_nanos)? {
                return Ok(info);
            }
        }

        Err(SlotError::AllSlotsBusy {
            limit: max_parallelism,
            active: active.len(),
        })
    }

    pub fn release_slot_for_task(slots_dir: &Path, task_code: &str) -> Option<ExecutionSlotInfo> {
        Self::release_slot_with_token(slots_dir, task_code, None)
    }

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
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !Self::is_slot_lock_filename(name) {
                    continue;
                }
                if let Some(info) = Self::read_slot_file(&path) {
                    if info.task_code == task_code {
                        if let Some(token) = expected_token {
                            if info.token.as_deref() != Some(token) {
                                return None;
                            }
                        }
                        let _ = fs::remove_file(&path);
                        return Some(info);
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

        let slot0 = SlotManager::acquire_slot(&slots_dir, 2, "T1", current_pid, None)
            .expect("acquire slot 0");
        assert_eq!(slot0.slot_index, 0);
        assert_eq!(slot0.task_code, "T1");

        let slot1 = SlotManager::acquire_slot(&slots_dir, 2, "T2", current_pid, None)
            .expect("acquire slot 1");
        assert_eq!(slot1.slot_index, 1);
        assert_eq!(slot1.task_code, "T2");

        let err = SlotManager::acquire_slot(&slots_dir, 2, "T3", current_pid, None);
        assert!(matches!(err, Err(SlotError::AllSlotsBusy { limit: 2, .. })));

        let active = SlotManager::list_active_slots(&slots_dir);
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].task_code, "T1");
        assert_eq!(active[1].task_code, "T2");

        let released = SlotManager::release_slot_for_task(&slots_dir, "T1");
        assert!(released.is_some());
        assert_eq!(released.unwrap().task_code, "T1");

        let slot_t3 = SlotManager::acquire_slot(&slots_dir, 2, "T3", current_pid, None)
            .expect("acquire slot for T3");
        assert_eq!(slot_t3.task_code, "T3");
        assert_eq!(slot_t3.slot_index, 0);
    }

    #[test]
    fn test_stale_slot_recovery() {
        let tmp = tempdir().expect("tempdir");
        let slots_dir = tmp.path().join(".slots");
        fs::create_dir_all(&slots_dir).unwrap();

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

        let slot0_path = slots_dir.join("slot-0.lock");
        let _empty_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&slot0_path)
            .unwrap();

        let _active = SlotManager::list_active_slots(&slots_dir);
        assert!(
            slot0_path.exists(),
            "Inspection must not erase in-flight slot reservation!"
        );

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

        let slot_old = SlotManager::acquire_slot(&slots_dir, 1, "T1", pid, None).unwrap();
        let old_token = slot_old.token.clone().unwrap();

        SlotManager::release_slot_for_task(&slots_dir, "T1");
        let slot_new = SlotManager::acquire_slot(&slots_dir, 1, "T1", pid, None).unwrap();
        let new_token = slot_new.token.clone().unwrap();
        assert_ne!(old_token, new_token);

        let released = SlotManager::release_slot_with_token(&slots_dir, "T1", Some(&old_token));
        assert!(released.is_none());
        assert!(slots_dir.join("slot-0.lock").exists());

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
