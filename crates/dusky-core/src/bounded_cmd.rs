use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{OrchestratorError, Result};

/// Default timeout for lightweight process inspection commands (`ps`).
pub const DEFAULT_PS_TIMEOUT: Duration = Duration::from_secs(5);

/// Default timeout for read-only Git queries (`status`, `diff`, `rev-parse`, `ls-files`, `show-ref`).
pub const DEFAULT_GIT_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Default timeout for mutating Git operations (`worktree`, `rebase`, `merge`, `branch`).
pub const DEFAULT_GIT_MUTATION_TIMEOUT: Duration = Duration::from_secs(60);

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Execute a subprocess with `stdin` closed (`/dev/null`), concurrent stdout/stderr draining
/// (preventing pipe-buffer deadlocks), and a strict wall-clock timeout.
///
/// If the child does not exit within `timeout`, it is killed and reaped before returning
/// [`OrchestratorError::Timeout`].
pub fn run_command_with_timeout<I, S>(
    program: &str,
    args: I,
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_command_with_env_and_timeout(program, args, cwd, &[], timeout)
}

/// Execute a subprocess with optional extra environment variables and a strict wall-clock timeout.
pub fn run_command_with_env_and_timeout<I, S>(
    program: &str,
    args: I,
    cwd: Option<&Path>,
    envs: &[(&str, &str)],
    timeout: Duration,
) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }

    let mut child = cmd.spawn().map_err(|source| OrchestratorError::Io {
        context: match cwd {
            Some(dir) => format!("spawning '{program}' in {}", dir.display()),
            None => format!("spawning '{program}'"),
        },
        source,
    })?;

    let mut child_stdout = child.stdout.take();
    let mut child_stderr = child.stderr.take();

    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = child_stdout {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = child_stderr {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(OrchestratorError::Timeout {
                        program: PathBuf::from(program),
                        timeout,
                    });
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                thread::sleep(remaining.min(POLL_INTERVAL));
            }
            Err(source) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(OrchestratorError::Io {
                    context: format!("waiting for '{program}'"),
                    source,
                });
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();

    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Choose an appropriate bounded timeout for a Git subcommand based on its first argument.
pub fn git_timeout_for_args(args: &[&str]) -> Duration {
    match args.first().copied() {
        Some(
            "worktree" | "rebase" | "merge" | "branch" | "checkout" | "fetch" | "pull" | "push",
        ) => DEFAULT_GIT_MUTATION_TIMEOUT,
        _ => DEFAULT_GIT_READ_TIMEOUT,
    }
}

/// Execute `git` with `GIT_TERMINAL_PROMPT=0`, closed stdin, and a bounded timeout.
pub fn run_git_bounded<I, S>(repo_root: &Path, args: I, timeout: Duration) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_command_with_env_and_timeout(
        "git",
        args,
        Some(repo_root),
        &[("GIT_TERMINAL_PROMPT", "0")],
        timeout,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_run_command_with_timeout_captures_stdout_and_stderr() {
        let out = run_command_with_timeout(
            "/bin/sh",
            ["-c", "printf 'hello'; printf 'err' >&2"],
            None,
            Duration::from_secs(5),
        )
        .expect("command should succeed");
        assert!(out.status.success());
        assert_eq!(out.stdout, b"hello");
        assert_eq!(out.stderr, b"err");
    }

    #[test]
    fn test_run_command_with_timeout_kills_hung_child_and_returns_timeout_error() {
        let start = Instant::now();
        let err = run_command_with_timeout(
            "/bin/sh",
            ["-c", "sleep 30"],
            None,
            Duration::from_millis(120),
        )
        .expect_err("hung child must time out");

        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "timeout must bound execution quickly; elapsed={elapsed:?}"
        );
        match err {
            OrchestratorError::Timeout { program, timeout } => {
                assert_eq!(program, PathBuf::from("/bin/sh"));
                assert_eq!(timeout, Duration::from_millis(120));
            }
            other => panic!("expected OrchestratorError::Timeout, got {other:?}"),
        }
    }

    #[test]
    fn test_git_timeout_classification() {
        assert_eq!(
            git_timeout_for_args(&["status", "--porcelain"]),
            DEFAULT_GIT_READ_TIMEOUT
        );
        assert_eq!(
            git_timeout_for_args(&["rebase", "main"]),
            DEFAULT_GIT_MUTATION_TIMEOUT
        );
        assert_eq!(
            git_timeout_for_args(&["worktree", "add"]),
            DEFAULT_GIT_MUTATION_TIMEOUT
        );
    }
}
