//! Repository/worktree path resolution, board task DTOs, and task workspace scaffolding.

use super::http::{HttpResponse, HttpStatus};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

#[derive(Serialize)]
pub(super) struct BoardTask {
    #[serde(flatten)]
    pub(super) task: crate::model::TaskEntry,
    pub(super) queued: bool,
    pub(super) queue_position: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) slot_acquired_at_unix_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pending_question: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) blocked_since: Option<String>,
    pub(super) blocked_duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) backlog_duration_ms: Option<u64>,
    /// Why a queued task is not executing yet (computed at board read time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) queue_hold_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parent_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repo_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repo_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repo_color_index: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) scoped_repos: Vec<ScopedRepoSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ScopedRepoSummary {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) path: String,
    pub(super) color_index: u8,
}

#[derive(Serialize)]
pub(super) struct CreatedTaskResponse {
    #[serde(flatten)]
    pub(super) task: crate::model::TaskEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repo_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repo_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) repo_color_index: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) scoped_repos: Vec<ScopedRepoSummary>,
}

pub(super) fn resolve_repo_active_dir(
    repo_path: &Path,
    default_repo_root: Option<&Path>,
    default_active_dir: Option<&Path>,
) -> std::path::PathBuf {
    if let (Some(def_root), Some(def_dir)) = (default_repo_root, default_active_dir) {
        let same_root = match (
            std::fs::canonicalize(repo_path),
            std::fs::canonicalize(def_root),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => repo_path == def_root,
        };
        if same_root {
            return def_dir.to_path_buf();
        }
    }
    crate::dusky_home::resolve_default_active_dir_for_repo(repo_path)
}

pub(super) fn resolve_execution_worktree_key(
    entry: &crate::model::TaskEntry,
    repo_root: Option<&Path>,
    log_dir: &Path,
) -> String {
    if let Some(k) = entry.worktree_key.as_deref().filter(|s| !s.is_empty()) {
        return k.to_string();
    }
    if let Some(p) = entry.worktree_path.as_deref().filter(|s| !s.is_empty()) {
        let path = Path::new(p);
        return std::fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .into_owned();
    }
    if let Some(r) = repo_root {
        return std::fs::canonicalize(r)
            .unwrap_or_else(|_| r.to_path_buf())
            .to_string_lossy()
            .into_owned();
    }
    if let Some(first) = entry.target_repos.first() {
        let p = Path::new(first.trim());
        if p.is_dir() {
            return std::fs::canonicalize(p)
                .unwrap_or_else(|_| p.to_path_buf())
                .to_string_lossy()
                .into_owned();
        }
    }
    std::fs::canonicalize(log_dir)
        .unwrap_or_else(|_| log_dir.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn resolve_worker_execution_paths(
    entry: &crate::model::TaskEntry,
    repo_root: &Path,
    log_dir: &Path,
) -> (std::path::PathBuf, std::path::PathBuf) {
    if let (Some(name), Some(wt_path)) = (
        entry.worktree_name.as_deref().filter(|s| !s.is_empty()),
        entry.worktree_path.as_deref().filter(|s| !s.is_empty()),
    ) {
        let root = std::path::PathBuf::from(wt_path);
        let dir = crate::dusky_home::log_dir_for_named_worktree(repo_root, name);
        return (root, dir);
    }
    (repo_root.to_path_buf(), log_dir.to_path_buf())
}

pub(super) fn collect_worktree_board_tasks_for_repo(
    repo: &crate::db::RepositoryRecord,
) -> std::result::Result<Vec<BoardTask>, String> {
    let repo_path = Path::new(&repo.path);
    let now_iso = {
        use crate::traits::Clock;
        crate::traits::SystemClock::new().now_iso8601()
    };
    let docs = crate::worktree_merge::reconcile_worktree_tasks_for_repo(repo_path, &now_iso)
        .map_err(|e| format!("worktree post-commit reconcile failed: {e}"))?;
    let scoped = vec![ScopedRepoSummary {
        id: repo.id.clone(),
        name: repo.name.clone(),
        path: repo.path.clone(),
        color_index: repo.color_index,
    }];
    let board: Vec<BoardTask> = docs
        .into_iter()
        .map(|doc| BoardTask {
            task: doc.task,
            queued: false,
            queue_position: None,
            slot_acquired_at_unix_secs: None,
            pending_question: None,
            created_at: None,
            blocked_since: None,
            blocked_duration_ms: 0,
            backlog_duration_ms: None,
            queue_hold_reason: None,
            parent_code: None,
            scope: None,
            repo_id: Some(repo.id.clone()),
            repo_name: Some(repo.name.clone()),
            repo_color_index: Some(repo.color_index),
            scoped_repos: scoped.clone(),
        })
        .collect();
    Ok(board)
}

/// Returns the strict UTC acquisition timestamp for `task` only when `active_slots`
/// contains a single live reservation for `task.code` matching `task.pid`, the task is
/// active (not paused or queued), and `acquired_at` is a valid strict UTC timestamp.
pub(super) fn sole_live_slot_acquired_at_unix_secs(
    active_slots: &[crate::slot::ExecutionSlotInfo],
    task: &crate::model::TaskEntry,
    queued: bool,
) -> Option<u64> {
    if queued || task.paused {
        return None;
    }
    let task_pid = task.pid?;
    let mut matching = active_slots
        .iter()
        .filter(|s| s.task_code == task.code.as_str() && crate::slot::is_pid_alive(s.pid));
    let sole = matching.next()?;
    if matching.next().is_some() || sole.pid != task_pid {
        return None;
    }
    crate::traits::SystemClock::parse_iso8601_to_unix_secs(&sole.acquired_at)
}
pub(super) fn javascript_asset(source: &'static str) -> HttpResponse {
    let mut response = HttpResponse::new(HttpStatus::Ok, source.as_bytes());
    response.headers.push((
        "Content-Type".into(),
        "application/javascript; charset=utf-8".into(),
    ));
    response
}
/// Helper to resolve a task directory matching a code (e.g. "T1" -> ".../T1-slug").
pub(super) fn find_task_dir(active_dir: &Path, code: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(active_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name == code || name.starts_with(&format!("{code}-")) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Active queue first, then recycle-bin workspace under `<log>/.bin/`.
pub(super) fn find_task_dir_in_queue_or_bin(log_dir: &Path, code: &str) -> Option<PathBuf> {
    if let Some(path) = find_task_dir(log_dir, code) {
        return Some(path);
    }
    let bin_dir = log_dir.join(".bin");
    if bin_dir.is_dir() {
        return find_task_dir(&bin_dir, code);
    }
    None
}

static SCAFFOLD_STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct StagingFileGuard(PathBuf);

impl Drop for StagingFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) fn name_matches_task_code(name: &str, code: &str) -> bool {
    name.starts_with(code) && (name.len() == code.len() || name[code.len()..].starts_with('-'))
}

pub(super) fn is_single_path_component(name: &str) -> bool {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(std::path::Component::Normal(_)), None)
    )
}

fn describe_file_type(ft: &std::fs::FileType) -> &'static str {
    if ft.is_symlink() {
        "symbolic link"
    } else if ft.is_dir() {
        "directory"
    } else if ft.is_file() {
        "regular file"
    } else {
        "non-regular filesystem entry"
    }
}

pub(super) fn resolve_or_create_task_workspace(
    active_dir: &Path,
    entry: &crate::model::TaskEntry,
) -> std::result::Result<PathBuf, String> {
    let code = entry.code.as_str();
    let entries = std::fs::read_dir(active_dir).map_err(|e| {
        format!(
            "Task {code}: failed to read task workspace root {}: {e}",
            active_dir.display()
        )
    })?;

    let mut real_dirs = Vec::new();
    for dir_entry in entries {
        let dir_entry = dir_entry.map_err(|e| {
            format!(
                "Task {code}: failed to inspect entry in task workspace root {}: {e}",
                active_dir.display()
            )
        })?;
        let name = dir_entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_matches_task_code(&name_str, code) {
            continue;
        }
        let file_type = dir_entry.file_type().map_err(|e| {
            format!(
                "Task {code}: failed to inspect workspace entry {}: {e}",
                dir_entry.path().display()
            )
        })?;
        if file_type.is_dir() {
            real_dirs.push(dir_entry.path());
        }
    }

    real_dirs.sort();
    if real_dirs.len() > 1 {
        let matches = real_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "Task {code}: ambiguous workspace directories in {}: found multiple matching directories ({matches}) — remove or rename duplicates before launch",
            active_dir.display()
        ));
    }
    if let Some(existing) = real_dirs.into_iter().next() {
        return Ok(existing);
    }

    let folder_name = if entry.slug.is_empty() {
        code.to_string()
    } else {
        format!("{code}-{}", entry.slug)
    };
    if !is_single_path_component(&folder_name) || !name_matches_task_code(&folder_name, code) {
        return Err(format!(
            "Task {code}: cannot prepare workspace directory for invalid directory name '{folder_name}' (must be a single path component)"
        ));
    }

    let task_dir = active_dir.join(&folder_name);
    match std::fs::symlink_metadata(&task_dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(task_dir),
        Ok(meta) => Err(format!(
            "Task {code}: cannot prepare workspace directory at {}: path exists as a {} rather than a directory",
            task_dir.display(),
            describe_file_type(&meta.file_type())
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::create_dir(&task_dir) {
                Ok(()) => Ok(task_dir),
                Err(create_err) if create_err.kind() == std::io::ErrorKind::AlreadyExists => {
                    match std::fs::symlink_metadata(&task_dir) {
                        Ok(meta) if meta.file_type().is_dir() => Ok(task_dir),
                        Ok(meta) => Err(format!(
                            "Task {code}: cannot prepare workspace directory at {}: path exists as a {} rather than a directory",
                            task_dir.display(),
                            describe_file_type(&meta.file_type())
                        )),
                        Err(meta_err) => Err(format!(
                            "Task {code}: failed to inspect workspace directory {}: {meta_err}",
                            task_dir.display()
                        )),
                    }
                }
                Err(create_err) => Err(format!(
                    "Task {code}: failed to create workspace directory {}: {create_err}",
                    task_dir.display()
                )),
            }
        }
        Err(e) => Err(format!(
            "Task {code}: failed to inspect workspace directory {}: {e}",
            task_dir.display()
        )),
    }
}

fn validate_existing_scaffold_file(code: &str, target: &Path) -> std::result::Result<(), String> {
    let link_meta = std::fs::symlink_metadata(target).map_err(|e| {
        format!(
            "Task {code}: failed to inspect required scaffold file {}: {e}",
            target.display()
        )
    })?;
    if !link_meta.file_type().is_file() {
        return Err(format!(
            "Task {code}: required scaffold file {} is unusable: expected a regular file, found a {}",
            target.display(),
            describe_file_type(&link_meta.file_type())
        ));
    }

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .open(target)
        .map_err(|e| {
            format!(
                "Task {code}: failed to open required scaffold file {}: {e}",
                target.display()
            )
        })?;
    let fd_meta = file.metadata().map_err(|e| {
        format!(
            "Task {code}: failed to inspect opened scaffold file {}: {e}",
            target.display()
        )
    })?;
    if !fd_meta.file_type().is_file() {
        return Err(format!(
            "Task {code}: required scaffold file {} is unusable: expected a regular file, found a {}",
            target.display(),
            describe_file_type(&fd_meta.file_type())
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fd_meta.dev() != link_meta.dev() || fd_meta.ino() != link_meta.ino() {
            return Err(format!(
                "Task {code}: required scaffold file {} changed during validation",
                target.display()
            ));
        }
    }

    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|e| {
        format!(
            "Task {code}: failed to read required scaffold file {}: {e}",
            target.display()
        )
    })?;
    std::str::from_utf8(&bytes).map_err(|e| {
        format!(
            "Task {code}: required scaffold file {} is not valid UTF-8: {e}",
            target.display()
        )
    })?;
    Ok(())
}

fn ensure_scaffold_file(
    code: &str,
    task_dir: &Path,
    file_name: &str,
    default_content: &str,
) -> std::result::Result<(), String> {
    let target = task_dir.join(file_name);
    match std::fs::symlink_metadata(&target) {
        Ok(_) => return validate_existing_scaffold_file(code, &target),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "Task {code}: failed to inspect required scaffold file {}: {e}",
                target.display()
            ));
        }
    }

    let seq = SCAFFOLD_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let staging_path = task_dir.join(format!(
        ".{file_name}.dusky-tmp-{}-{seq}",
        std::process::id()
    ));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut staging_file = opts.open(&staging_path).map_err(|e| {
        format!(
            "Task {code}: failed to create staging file {} for {}: {e}",
            staging_path.display(),
            target.display()
        )
    })?;
    let _staging_guard = StagingFileGuard(staging_path.clone());

    staging_file
        .write_all(default_content.as_bytes())
        .and_then(|()| staging_file.flush())
        .map_err(|e| {
            format!(
                "Task {code}: failed to write staged scaffold file {} for {}: {e}",
                staging_path.display(),
                target.display()
            )
        })?;
    drop(staging_file);

    #[cfg(unix)]
    let publish_res = std::fs::hard_link(&staging_path, &target);
    #[cfg(not(unix))]
    let publish_res = std::fs::rename(&staging_path, &target);

    match publish_res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            validate_existing_scaffold_file(code, &target)
        }
        Err(e) => Err(format!(
            "Task {code}: failed to publish required scaffold file {}: {e}",
            target.display()
        )),
    }
}

/// Resolve (or create) the worker-compatible task workspace directory and ensure
/// both required startup inputs (`requirement-spec.md` and `status.log`) are usable
/// regular UTF-8 files without overwriting existing content.
pub(crate) fn prepare_task_workspace(
    active_dir: &Path,
    entry: &crate::model::TaskEntry,
) -> std::result::Result<PathBuf, String> {
    let task_dir = resolve_or_create_task_workspace(active_dir, entry)?;
    let desc = entry
        .description
        .as_deref()
        .unwrap_or("Understand problem space, constraints, and acceptance criteria.");
    let spec = format!(
        "# {}: {}\n\n## Overview & Background\n{}\n\n## Objectives\n- {}\n",
        entry.code, entry.title, desc, entry.title
    );
    let initial_status = format!(
        "task:\n  code: {}\n  slug: {}\n  status: complete\n  created: \"{}\"\n  completed: \"{}\"\n\
requirement:\n  status: pending\n\
design:\n  status: pending\n\
implement:\n  status: pending\n\
verify:\n  status: pending\n\
review:\n  status: pending\n\
git-commit:\n  status: pending\n",
        entry.code, entry.slug, entry.created, entry.last_updated
    );

    let code = entry.code.as_str();
    ensure_scaffold_file(code, &task_dir, "requirement-spec.md", &spec)?;
    ensure_scaffold_file(code, &task_dir, "status.log", &initial_status)?;
    Ok(task_dir)
}
