use dusky_core::error::OrchestratorError;
use std::fs;
use std::path::{Path, PathBuf};

/// Exit status for a task that another worker owns (`EX_TEMPFAIL`: retry later).
pub(crate) const EXIT_TASK_BUSY: i32 = 75;

#[cfg(unix)]
pub(crate) fn is_process_alive(pid: u32) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 {
        return false;
    }
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: `pid` is validated in `2..=i32::MAX`, so it never targets process groups (`<= 0`)
    // or init (`1`); signal 0 checks existence without delivering a signal.
    unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(not(unix))]
fn is_process_alive(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
pub(crate) fn stop_process_by_pid(pid: u32) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 {
        return false;
    }
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if !is_process_alive(pid) {
        return false;
    }
    // SIGTERM (15)
    // SAFETY: `pid` is validated in `2..=i32::MAX` (never a process-group target).
    let sent = unsafe { kill(pid as i32, 15) == 0 };
    if !sent {
        return false;
    }
    for _ in 0..20 {
        if !is_process_alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    // Escalate to SIGKILL (9) if still running
    // SAFETY: `pid` is validated in `2..=i32::MAX`.
    unsafe {
        let _ = kill(pid as i32, 9);
    }
    true
}

#[cfg(not(unix))]
fn stop_process_by_pid(_pid: u32) -> bool {
    false
}

pub(crate) fn is_busy(err: &OrchestratorError) -> bool {
    matches!(err, OrchestratorError::TaskBusy { .. })
}

pub(crate) fn exit_for(err: &OrchestratorError) -> i32 {
    if is_busy(err) {
        EXIT_TASK_BUSY
    } else if matches!(err, OrchestratorError::TaskInputDeferred { .. }) {
        2
    } else {
        1
    }
}

pub(crate) fn to_absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    }
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub(crate) fn resolve_repo_root(explicit: Option<PathBuf>) -> std::result::Result<PathBuf, String> {
    if let Some(r) = explicit {
        let abs = to_absolute_path(&r);
        return fs::canonicalize(&abs)
            .map_err(|_| format!("repository root not found: {}", r.display()));
    }
    if let Ok(dir) = std::env::var("AGENT_REPO_ROOT") {
        if !dir.is_empty() {
            let abs = to_absolute_path(Path::new(&dir));
            if let Ok(canon) = fs::canonicalize(&abs) {
                return Ok(canon);
            }
        }
    }
    if let Ok(dir) = std::env::var("AGENT_PROJECT_ROOT") {
        if !dir.is_empty() {
            let abs = to_absolute_path(Path::new(&dir));
            if let Ok(canon) = fs::canonicalize(&abs) {
                return Ok(canon);
            }
        }
    }
    if let Ok(dir) = std::env::current_dir() {
        if let Ok(canon) = fs::canonicalize(&dir) {
            return Ok(canon);
        }
        return Ok(normalize_path(&dir));
    }
    if let Ok(canon) = fs::canonicalize(".") {
        return Ok(canon);
    }
    Ok(normalize_path(&to_absolute_path(Path::new("."))))
}

include!("util_tests.inc.rs");
