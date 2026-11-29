//! Retention cleanup for merged Git worktrees under `<repo>/.worktrees/`.

use crate::dusky_home::project_home_dir_for_repo_with;
use crate::error::{OrchestratorError, Result};
use crate::slot::SlotManager;
use crate::worktree::{
    is_managed_worktree, list_worktrees_for_repo, resolve_default_branch, run_git,
    scan_worktree_task_documents, WorktreeTaskDocument, MANAGED_WORKTREES_DIR,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Outcome counters for a merged-worktree retention sweep.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeCleanupReport {
    pub removed_count: usize,
    pub skipped_active_slot: usize,
    pub skipped_unmerged: usize,
    pub skipped_too_young: usize,
}

fn active_worktree_keys(slot_dirs: &[PathBuf]) -> HashSet<String> {
    let mut keys = HashSet::new();
    for slots_dir in slot_dirs {
        for slot in SlotManager::list_active_slots(slots_dir) {
            if let Some(k) = slot.worktree_key.filter(|s| !s.is_empty()) {
                keys.insert(k);
            }
        }
    }
    keys
}

fn branch_merged_into_default(repo_root: &Path, branch: &str, default_branch: &str) -> bool {
    run_git(
        repo_root,
        &["merge-base", "--is-ancestor", branch, default_branch],
    )
    .map(|o| o.status.success())
    .unwrap_or(false)
}

fn merged_timestamp_secs(doc: &WorktreeTaskDocument) -> Option<u64> {
    doc.merged_at
        .as_deref()
        .or(doc.task.merged_at.as_deref())
        .and_then(crate::traits::SystemClock::parse_iso8601_to_unix_secs)
}

fn last_commit_timestamp_secs(repo_root: &Path, branch: &str) -> Option<u64> {
    let out = run_git(repo_root, &["log", "-1", "--format=%cI", branch]).ok()?;
    if !out.status.success() {
        return None;
    }
    let iso = String::from_utf8_lossy(&out.stdout).trim().to_string();
    crate::traits::SystemClock::parse_iso8601_to_unix_secs(&iso)
}

fn retention_reference_secs(
    doc: Option<&WorktreeTaskDocument>,
    repo_root: &Path,
    branch: &str,
) -> Option<u64> {
    doc.and_then(merged_timestamp_secs)
        .or_else(|| last_commit_timestamp_secs(repo_root, branch))
}

fn worktree_key_for_entry(doc: Option<&WorktreeTaskDocument>, wt_path: &Path) -> String {
    if let Some(d) = doc {
        if let Some(k) = d.task.worktree_key.as_deref().filter(|s| !s.is_empty()) {
            return k.to_string();
        }
    }
    std::fs::canonicalize(wt_path)
        .unwrap_or_else(|_| wt_path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn remove_managed_worktree(repo_root: &Path, wt_path: &Path, branch: &str) -> Result<()> {
    if !is_managed_worktree(repo_root, wt_path) {
        return Err(OrchestratorError::TaskInputInvalid {
            path: wt_path.to_path_buf(),
            reason: "refusing to remove non-managed worktree path".to_string(),
        });
    }
    let path_str = wt_path
        .to_str()
        .ok_or_else(|| OrchestratorError::TaskInputInvalid {
            path: wt_path.to_path_buf(),
            reason: "worktree path is not UTF-8".to_string(),
        })?;
    let remove_out = run_git(repo_root, &["worktree", "remove", path_str, "--force"])?;
    if !remove_out.status.success() {
        return Err(OrchestratorError::TaskInputInvalid {
            path: wt_path.to_path_buf(),
            reason: format!(
                "git worktree remove failed: {}",
                String::from_utf8_lossy(&remove_out.stderr)
            ),
        });
    }
    if branch.starts_with("dusky/") {
        let _ = run_git(repo_root, &["branch", "-d", branch]);
    }
    Ok(())
}

/// Remove merged managed worktrees whose retention timestamp is older than `cleanup_days`.
///
/// Never deletes `~/.dusky/.../agent-work/log` history — only the Git checkout (and merged
/// `dusky/*` branch when safe).
pub fn sweep_merged_worktrees(
    repo_root: &Path,
    slot_dirs: &[PathBuf],
    cleanup_days: u32,
    now_secs: u64,
) -> Result<WorktreeCleanupReport> {
    sweep_merged_worktrees_with(repo_root, slot_dirs, cleanup_days, now_secs, None)
}

pub fn sweep_merged_worktrees_with(
    repo_root: &Path,
    slot_dirs: &[PathBuf],
    cleanup_days: u32,
    now_secs: u64,
    dusky_home_override: Option<&Path>,
) -> Result<WorktreeCleanupReport> {
    let mut report = WorktreeCleanupReport::default();
    if cleanup_days == 0 {
        return Ok(report);
    }
    let managed_root = repo_root.join(MANAGED_WORKTREES_DIR);
    if !managed_root.is_dir() {
        return Ok(report);
    }

    let default_branch = resolve_default_branch(repo_root)?;
    let cutoff_secs = (cleanup_days as u64).saturating_mul(86_400);
    let active_keys = active_worktree_keys(slot_dirs);
    let project_home = project_home_dir_for_repo_with(repo_root, dusky_home_override);
    let docs: HashMap<String, WorktreeTaskDocument> = scan_worktree_task_documents(&project_home)
        .into_iter()
        .map(|d| (d.worktree_name.clone(), d))
        .collect();

    for entry in list_worktrees_for_repo(repo_root)? {
        if !entry.managed {
            continue;
        }
        let wt_path = PathBuf::from(&entry.path);
        let Some(branch) = entry.branch.as_deref().filter(|b| !b.is_empty()) else {
            continue;
        };
        let doc = docs.get(&entry.name);
        let worktree_key = worktree_key_for_entry(doc, &wt_path);

        if active_keys.contains(&worktree_key) {
            report.skipped_active_slot += 1;
            continue;
        }
        if !branch_merged_into_default(repo_root, branch, &default_branch) {
            report.skipped_unmerged += 1;
            continue;
        }
        let Some(ref_secs) = retention_reference_secs(doc, repo_root, branch) else {
            report.skipped_too_young += 1;
            continue;
        };
        if now_secs.saturating_sub(ref_secs) < cutoff_secs {
            report.skipped_too_young += 1;
            continue;
        }
        remove_managed_worktree(repo_root, &wt_path, branch)?;
        report.removed_count += 1;
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dusky_home::log_dir_for_named_worktree_with;
    use crate::model::TaskStatus;
    use crate::queue::NewTaskParams;
    use crate::slot::SlotManager;
    use crate::worktree::{
        create_managed_worktree, create_worktree_task, read_worktree_task_document,
        write_worktree_task_document, CreateWorktreeTaskRequest,
    };
    use std::fs;
    use std::process::Command;

    fn init_git_repo(path: &Path) {
        Command::new("git")
            .args(["init", "-b", "main"])
            .current_dir(path)
            .status()
            .expect("git init");
        fs::write(path.join("README.md"), "hello").unwrap();
        Command::new("git")
            .args(["add", "README.md"])
            .current_dir(path)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "init"])
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .current_dir(path)
            .status()
            .unwrap();
    }

    fn commit_all(repo: &Path, message: &str) {
        Command::new("git")
            .args(["add", "-A"])
            .current_dir(repo)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", message])
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .current_dir(repo)
            .status()
            .unwrap();
    }

    fn merge_worktree_branch(repo: &Path, branch: &str) {
        Command::new("git")
            .args(["checkout", "main"])
            .current_dir(repo)
            .status()
            .unwrap();
        Command::new("git")
            .args(["merge", "--no-edit", branch])
            .current_dir(repo)
            .status()
            .unwrap();
    }

    fn iso_days_ago(now_secs: u64, days: u64) -> String {
        let secs = now_secs.saturating_sub(days * 86_400);
        crate::traits::SystemClock::format_unix_secs(secs)
    }

    struct WorktreeFixture {
        wt_path: PathBuf,
        log_dir: PathBuf,
    }

    fn scaffold_merged_worktree(
        repo: &Path,
        name: &str,
        merge: bool,
        dusky_home: &Path,
    ) -> WorktreeFixture {
        let wt_path = create_managed_worktree(repo, name).unwrap();
        fs::write(wt_path.join("feature.txt"), format!("{name}\n")).unwrap();
        let branch = format!("dusky/{name}");
        commit_all(&wt_path, &format!("work in {name}"));
        if merge {
            merge_worktree_branch(repo, &branch);
        }
        let now = "2026-06-01T12:00:00Z";
        let _entry = create_worktree_task(CreateWorktreeTaskRequest {
            repo_root: repo,
            worktree_name: name,
            worktree_path: &wt_path,
            branch: Some(branch.clone()),
            rebase_on_complete: false,
            merge_on_complete: true,
            params: NewTaskParams {
                slug: name,
                title: Some(name),
                description: None,
                priority: Some("LOW"),
                now_iso: now,
                initial_status: Some(TaskStatus::TaskCreated),
                paused: Some(true),
                blocked_by: None,
                mode: None,
            },
            target_repos: vec![repo.to_string_lossy().into_owned()],
            dusky_home: Some(dusky_home),
        })
        .unwrap();
        let log_dir = log_dir_for_named_worktree_with(repo, name, Some(dusky_home));
        WorktreeFixture { wt_path, log_dir }
    }

    fn set_merged_at(repo: &Path, name: &str, merged_at: &str, dusky_home: &Path) {
        let log_dir = log_dir_for_named_worktree_with(repo, name, Some(dusky_home));
        let mut doc = read_worktree_task_document(&log_dir).unwrap();
        doc.merged_at = Some(merged_at.to_string());
        doc.task.merged_at = Some(merged_at.to_string());
        write_worktree_task_document(&log_dir, &doc).unwrap();
    }

    fn write_marker_log(log_dir: &Path) {
        fs::write(log_dir.join("retention-marker.txt"), "keep-me").unwrap();
    }

    #[test]
    fn aged_merged_worktree_removed_logs_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);

        let fx = scaffold_merged_worktree(&repo, "oldmerge", true, home);
        write_marker_log(&fx.log_dir);
        let now_secs = 1_800_000_000u64;
        set_merged_at(&repo, "oldmerge", &iso_days_ago(now_secs, 5), home);

        let slots_dir = crate::slot::SlotManager::slots_dir(&fx.log_dir);
        let report =
            sweep_merged_worktrees_with(&repo, &[slots_dir], 3, now_secs, Some(home)).unwrap();
        assert_eq!(report.removed_count, 1);
        assert!(!fx.wt_path.exists());
        assert!(fx.log_dir.join("task.json").is_file());
        assert!(fx.log_dir.join("retention-marker.txt").is_file());
    }

    #[test]
    fn young_merged_worktree_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);

        let fx = scaffold_merged_worktree(&repo, "young", true, home);
        let now_secs = 1_800_000_000u64;
        set_merged_at(&repo, "young", &iso_days_ago(now_secs, 1), home);

        let slots_dir = crate::slot::SlotManager::slots_dir(&fx.log_dir);
        let report =
            sweep_merged_worktrees_with(&repo, &[slots_dir], 3, now_secs, Some(home)).unwrap();
        assert_eq!(report.removed_count, 0);
        assert!(fx.wt_path.is_dir());
    }

    #[test]
    fn unmerged_worktree_never_removed_even_when_old() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);

        let fx = scaffold_merged_worktree(&repo, "open", false, home);
        let now_secs = 1_800_000_000u64;
        set_merged_at(&repo, "open", &iso_days_ago(now_secs, 30), home);

        let slots_dir = crate::slot::SlotManager::slots_dir(&fx.log_dir);
        let report =
            sweep_merged_worktrees_with(&repo, &[slots_dir], 3, now_secs, Some(home)).unwrap();
        assert_eq!(report.removed_count, 0);
        assert_eq!(report.skipped_unmerged, 1);
        assert!(fx.wt_path.is_dir());
    }

    #[test]
    fn active_slot_blocks_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo);

        let fx = scaffold_merged_worktree(&repo, "busy", true, home);
        let now_secs = 1_800_000_000u64;
        set_merged_at(&repo, "busy", &iso_days_ago(now_secs, 10), home);
        let doc = read_worktree_task_document(&fx.log_dir).unwrap();
        let wt_key = doc.task.worktree_key.clone().expect("worktree_key");
        let main_log =
            log_dir_for_named_worktree_with(&repo, crate::dusky_home::DEFAULT_WORKTREE, Some(home));
        fs::create_dir_all(&main_log).unwrap();
        let slots_dir = SlotManager::slots_dir(&main_log);
        let _slot =
            SlotManager::acquire_slot(&slots_dir, 2, "T99", std::process::id(), Some(&wt_key))
                .unwrap();

        let report =
            sweep_merged_worktrees_with(&repo, &[slots_dir], 3, now_secs, Some(home)).unwrap();
        assert_eq!(report.removed_count, 0);
        assert_eq!(report.skipped_active_slot, 1);
        assert!(fx.wt_path.is_dir());
    }
}
