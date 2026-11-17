//! Default paths under the operator's Dusky home (`~/.dusky` by default).
//!
//! Queue artefacts (index, task folders, slots) live under
//! `{dusky_home}/{project}/{worktree}/agent-work/log`. The wall orchestration
//! database defaults to `{dusky_home}/dusky.db`.

use crate::error::{OrchestratorError, Result};
use crate::finops::canonical_project_identity;
use std::fs;
use std::path::{Path, PathBuf};

/// Override the Dusky home directory (default: `$HOME/.dusky`).
pub const DUSKY_HOME_ENV: &str = "DUSKY_HOME";
/// Override the wall orchestration SQLite database path (default: `{dusky_home}/dusky.db`).
pub const WALL_DB_PATH_ENV: &str = "DUSKY_WALL_DB_PATH";

/// Default worktree segment until repo→worktree mapping exists.
pub const DEFAULT_WORKTREE: &str = "main";

/// Resolve the Dusky home directory (`$DUSKY_HOME` or `$HOME/.dusky`).
pub fn resolve_dusky_home_dir() -> Option<PathBuf> {
    resolve_dusky_home_dir_with(None)
}

/// Resolve Dusky home using an explicit override (tests) or environment (production).
pub fn resolve_dusky_home_dir_with(override_home: Option<&Path>) -> Option<PathBuf> {
    if let Some(home) = override_home {
        return Some(home.to_path_buf());
    }
    if let Ok(raw) = std::env::var(DUSKY_HOME_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    home_dir().map(|home| home.join(".dusky"))
}

fn home_dir() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
    }
    None
}

/// Sanitize a single path component (project or worktree directory name).
pub fn sanitize_path_component(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "project".to_string();
    }
    let mut out = String::with_capacity(trimmed.len());
    for c in trimmed.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else {
            out.push('-');
        }
    }
    let collapsed = out.trim_matches('-');
    if collapsed.is_empty() {
        "project".to_string()
    } else {
        collapsed.to_string()
    }
}

fn default_active_dir_for_repo_unchecked(repo_root: &Path, dusky_home: Option<&Path>) -> PathBuf {
    let home = resolve_dusky_home_dir_with(dusky_home).unwrap_or_else(|| PathBuf::from("."));
    let (_, project_name) = canonical_project_identity(repo_root);
    let project = sanitize_path_component(&project_name);
    home.join(project)
        .join(DEFAULT_WORKTREE)
        .join("agent-work")
        .join("log")
}

fn queue_storage_initialized(active_dir: &Path) -> bool {
    active_dir.join("index.json").is_file() || active_dir.join("dusky.db").is_file()
}

fn local_agent_work_dir(repo_root: &Path) -> PathBuf {
    repo_root.join("agent-work")
}

fn local_queue_dir(repo_root: &Path) -> PathBuf {
    local_agent_work_dir(repo_root).join("log")
}

fn local_agent_work_has_dusky_artifacts(agent_work: &Path) -> bool {
    let Ok(entries) = fs::read_dir(agent_work) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("dusky") && entry.path().is_file() {
            return true;
        }
    }
    false
}

fn copy_file_and_sqlite_sidecars(src: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| OrchestratorError::Io {
            context: format!("creating parent directory for {}", dest.display()),
            source: e,
        })?;
    }
    fs::copy(src, dest).map_err(|e| OrchestratorError::Io {
        context: format!("copying {} to {}", src.display(), dest.display()),
        source: e,
    })?;
    if let Some(stem) = src.file_name().and_then(|s| s.to_str()) {
        for suffix in ["-wal", "-shm"] {
            let sidecar = src.with_file_name(format!("{stem}{suffix}"));
            if sidecar.is_file() {
                let dest_sidecar = dest.with_file_name(format!("{stem}{suffix}"));
                let _ = fs::copy(&sidecar, &dest_sidecar);
            }
        }
    }
    Ok(())
}

fn copy_directory_tree_no_symlinks(src: &Path, dest: &Path, depth: usize) -> Result<()> {
    if depth > 48 {
        return Err(OrchestratorError::Io {
            context: format!("directory copy depth exceeded at {}", src.display()),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "max depth"),
        });
    }
    let meta = fs::symlink_metadata(src).map_err(|e| OrchestratorError::Io {
        context: format!("inspecting {}", src.display()),
        source: e,
    })?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_file() {
        return copy_file_and_sqlite_sidecars(src, dest);
    }
    if !meta.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dest).map_err(|e| OrchestratorError::Io {
        context: format!("creating directory {}", dest.display()),
        source: e,
    })?;
    for entry in fs::read_dir(src).map_err(|e| OrchestratorError::Io {
        context: format!("reading directory {}", src.display()),
        source: e,
    })? {
        let entry = entry.map_err(|e| OrchestratorError::Io {
            context: format!("reading directory entry in {}", src.display()),
            source: e,
        })?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        copy_directory_tree_no_symlinks(&entry.path(), &dest.join(name), depth + 1)?;
    }
    Ok(())
}

/// Copy in-repo `agent-work` queue data and `dusky*` files into the Dusky home layout when
/// the external queue is still empty but the repository already has local state.
/// Returns `Ok(true)` when queue files or `dusky*` sidecars were copied into Dusky home.
pub fn migrate_local_agent_work_if_needed(repo_root: &Path) -> Result<bool> {
    migrate_local_agent_work_if_needed_with(repo_root, None)
}

pub fn migrate_local_agent_work_if_needed_with(
    repo_root: &Path,
    dusky_home: Option<&Path>,
) -> Result<bool> {
    let target_log = default_active_dir_for_repo_unchecked(repo_root, dusky_home);
    if queue_storage_initialized(&target_log) {
        return Ok(false);
    }

    let local_agent_work = local_agent_work_dir(repo_root);
    let local_log = local_queue_dir(repo_root);
    let local_log_has_entries =
        local_log.is_dir() && fs::read_dir(&local_log).is_ok_and(|mut it| it.next().is_some());
    let local_log_ready = queue_storage_initialized(&local_log) || local_log_has_entries;
    let has_dusky_files = local_agent_work_has_dusky_artifacts(&local_agent_work);

    if !local_log_ready && !has_dusky_files {
        return Ok(false);
    }

    let mut migrated = false;
    if local_log.is_dir() && !queue_storage_initialized(&target_log) {
        copy_directory_tree_no_symlinks(&local_log, &target_log, 0)?;
        migrated = true;
    }

    if has_dusky_files {
        let target_agent_work = target_log
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target_log.clone());
        fs::create_dir_all(&target_agent_work).map_err(|e| OrchestratorError::Io {
            context: format!("creating {}", target_agent_work.display()),
            source: e,
        })?;
        for entry in fs::read_dir(&local_agent_work).map_err(|e| OrchestratorError::Io {
            context: format!("reading {}", local_agent_work.display()),
            source: e,
        })? {
            let entry = entry.map_err(|e| OrchestratorError::Io {
                context: format!("reading entry in {}", local_agent_work.display()),
                source: e,
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("dusky") {
                continue;
            }
            copy_file_and_sqlite_sidecars(&path, &target_agent_work.join(name.as_ref()))?;
            migrated = true;
        }
    }

    Ok(migrated)
}

/// Copy a legacy wall database from in-repo `agent-work` when `~/.dusky/dusky.db` is absent.
pub fn migrate_wall_database_if_needed(repo_root: &Path, wall_db: &Path) -> Result<()> {
    if wall_db.is_file() {
        return Ok(());
    }
    let local_agent_work = local_agent_work_dir(repo_root);
    let candidates = [
        local_agent_work.join("dusky.db"),
        local_queue_dir(repo_root).join("dusky.db"),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return copy_file_and_sqlite_sidecars(&candidate, wall_db);
        }
    }
    Ok(())
}

/// Project segment under Dusky home (`~/.dusky/{project}`) for `repo_root`.
pub fn project_home_dir_for_repo(repo_root: &Path) -> PathBuf {
    project_home_dir_for_repo_with(repo_root, None)
}

/// Project segment under Dusky home with optional home override (avoids env mutation in tests).
pub fn project_home_dir_for_repo_with(repo_root: &Path, dusky_home: Option<&Path>) -> PathBuf {
    let home = resolve_dusky_home_dir_with(dusky_home).unwrap_or_else(|| PathBuf::from("."));
    let (_, project_name) = canonical_project_identity(repo_root);
    let project = sanitize_path_component(&project_name);
    home.join(project)
}

/// Queue log directory for a named worktree (`main` or a Git-linked worktree name).
pub fn log_dir_for_named_worktree(repo_root: &Path, worktree_name: &str) -> PathBuf {
    log_dir_for_named_worktree_with(repo_root, worktree_name, None)
}

/// Queue log directory with optional Dusky home override.
pub fn log_dir_for_named_worktree_with(
    repo_root: &Path,
    worktree_name: &str,
    dusky_home: Option<&Path>,
) -> PathBuf {
    let wt = sanitize_path_component(worktree_name);
    project_home_dir_for_repo_with(repo_root, dusky_home)
        .join(wt)
        .join("agent-work")
        .join("log")
}

/// In-repository queue path (`<repo>/agent-work/log`).
pub fn in_repo_queue_log_dir(repo_root: &Path) -> PathBuf {
    repo_root.join("agent-work").join("log")
}

/// Default active directory when the caller did not pass `--dir`.
///
/// Uses external Dusky home (`~/.dusky/{project}/main/agent-work/log`) and
/// copies an existing in-repo queue when the external layout is still empty.
/// Legacy repos with only `requirements/tasks` keep that path until they adopt
/// `agent-work/log`.
pub fn resolve_default_active_dir_for_repo(repo_root: &Path) -> PathBuf {
    if repo_root.join("requirements/tasks").is_dir() && !repo_root.join("agent-work/log").is_dir() {
        return repo_root.join("requirements/tasks");
    }
    default_active_dir_for_repo(repo_root)
}

/// External Dusky home queue path for `repo_root` (migrates local `agent-work` when empty).
pub fn default_active_dir_for_repo(repo_root: &Path) -> PathBuf {
    default_active_dir_for_repo_with(repo_root, None)
}

/// External queue path with optional Dusky home override (for tests).
pub fn default_active_dir_for_repo_with(repo_root: &Path, dusky_home: Option<&Path>) -> PathBuf {
    let target = default_active_dir_for_repo_unchecked(repo_root, dusky_home);
    let _ = migrate_local_agent_work_if_needed_with(repo_root, dusky_home);
    target
}

/// Resolve the wall orchestration database path (`$DUSKY_WALL_DB_PATH` or `{dusky_home}/dusky.db`).
pub fn resolve_wall_database_path() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var(WALL_DB_PATH_ENV) {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("disabled")
        {
            return None;
        }
        return Some(PathBuf::from(trimmed));
    }
    resolve_dusky_home_dir().map(|home| home.join("dusky.db"))
}

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// RAII restore for env vars mutated under [`TEST_ENV_LOCK`] (env parsing tests only).
#[cfg(test)]
pub(crate) struct EnvGuard {
    key: &'static str,
    prior: Option<std::ffi::OsString>,
}

#[cfg(test)]
impl EnvGuard {
    pub fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let prior = std::env::var_os(key);
        // SAFETY: caller must hold `TEST_ENV_LOCK` so no concurrent env mutation occurs.
        unsafe {
            std::env::set_var(key, value);
        }
        Self { key, prior }
    }

    pub fn unset(key: &'static str) -> Self {
        let prior = std::env::var_os(key);
        // SAFETY: caller must hold `TEST_ENV_LOCK` so no concurrent env mutation occurs.
        unsafe {
            std::env::remove_var(key);
        }
        Self { key, prior }
    }
}

#[cfg(test)]
impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: caller held `TEST_ENV_LOCK` for the guard's lifetime.
        unsafe {
            match &self.prior {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;

    fn env_lock() -> MutexGuard<'static, ()> {
        TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn test_default_active_dir_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repos").join("agent-orc");
        std::fs::create_dir_all(&repo).unwrap();
        let active = default_active_dir_for_repo_with(&repo, Some(tmp.path()));
        assert!(active.ends_with("agent-work/log"));
        assert!(active.to_string_lossy().contains("/agent-orc/"));
        assert!(active.to_string_lossy().contains("/main/"));
    }

    #[test]
    fn test_migrate_local_agent_work_copies_queue_and_dusky_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repos").join("sample");
        let local_log = repo.join("agent-work/log");
        fs::create_dir_all(&local_log).unwrap();
        fs::write(local_log.join("index.json"), "[]").unwrap();
        fs::write(local_log.join("dusky.db"), b"sqlite").unwrap();
        fs::write(repo.join("agent-work/dusky-serve.pid"), b"1").unwrap();

        assert!(migrate_local_agent_work_if_needed_with(&repo, Some(tmp.path())).unwrap());
        let target = default_active_dir_for_repo_unchecked(&repo, Some(tmp.path()));
        assert!(target.join("index.json").is_file());
        assert!(target.join("dusky.db").is_file());
        assert!(target.parent().unwrap().join("dusky-serve.pid").is_file());
    }

    #[test]
    fn test_migrate_skips_when_external_queue_already_initialized() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repos").join("sample");
        fs::create_dir_all(repo.join("agent-work/log")).unwrap();
        fs::write(repo.join("agent-work/log/index.json"), "[\"local\"]").unwrap();

        let target = default_active_dir_for_repo_unchecked(&repo, Some(tmp.path()));
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("index.json"), "[\"external\"]").unwrap();

        assert!(!migrate_local_agent_work_if_needed_with(&repo, Some(tmp.path())).unwrap());
        let content = fs::read_to_string(target.join("index.json")).unwrap();
        assert_eq!(content, "[\"external\"]");
    }

    #[test]
    fn test_resolve_default_active_dir_migrates_in_repo_queue_and_tasks() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repos").join("agent-orc");
        let local_log = repo.join("agent-work/log");
        fs::create_dir_all(local_log.join("T9-sample")).unwrap();
        fs::write(local_log.join("index.json"), r#"[{"code":"T9"}]"#).unwrap();

        let active = default_active_dir_for_repo_with(&repo, Some(tmp.path()));
        assert!(active.join("index.json").is_file());
        assert!(active.join("T9-sample").is_dir());
        assert!(
            !active.starts_with(&repo),
            "default queue must live under Dusky home, not in the repo"
        );
        assert!(
            active.to_string_lossy().contains("/agent-orc/"),
            "unexpected active_dir layout: {}",
            active.display()
        );
    }

    #[test]
    fn test_migrate_wall_database_from_local_log() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let local_db = repo.join("agent-work/log/dusky.db");
        fs::create_dir_all(local_db.parent().unwrap()).unwrap();
        fs::write(&local_db, b"sqlite-bytes").unwrap();
        let wall = tmp.path().join("dusky.db");
        migrate_wall_database_if_needed(&repo, &wall).unwrap();
        assert_eq!(fs::read(&wall).unwrap(), b"sqlite-bytes");
    }

    #[test]
    fn test_resolve_wall_database_path_under_home() {
        let _guard = env_lock();
        let tmp = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set(DUSKY_HOME_ENV, tmp.path());
        let _wall = EnvGuard::unset(WALL_DB_PATH_ENV);
        assert_eq!(
            resolve_wall_database_path(),
            Some(tmp.path().join("dusky.db"))
        );
    }
}
