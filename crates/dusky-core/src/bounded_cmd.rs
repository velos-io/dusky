use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{OrchestratorError, Result};

pub const DEFAULT_PS_TIMEOUT: Duration = Duration::from_secs(5);

pub const DEFAULT_GIT_READ_TIMEOUT: Duration = Duration::from_secs(15);

pub const DEFAULT_GIT_MUTATION_TIMEOUT: Duration = Duration::from_secs(60);

const POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(unix)]
fn kill_process_group(pid: u32) {
    const SIGKILL: i32 = 9;
    if let Some(unix_pid) = crate::unix_pid::UnixPid::new(pid) {
        let _ = unix_pid.signal_group(SIGKILL);
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(mut pipe: Option<R>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut stream) = pipe {
            let _ = stream.read_to_end(&mut buf);
        }
        buf
    })
}

fn terminate_and_drain(
    child: &mut std::process::Child,
    stdout_handle: thread::JoinHandle<Vec<u8>>,
    stderr_handle: thread::JoinHandle<Vec<u8>>,
) {
    let pid = child.id();
    #[cfg(unix)]
    kill_process_group(pid);
    let _ = child.kill();
    let reap_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < reap_deadline => {
                thread::sleep(POLL_INTERVAL);
            }
            _ => break,
        }
    }
    let _ = stdout_handle.join();
    let _ = stderr_handle.join();
}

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

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().map_err(|source| OrchestratorError::Io {
        context: match cwd {
            Some(dir) => format!("spawning '{program}' in {}", dir.display()),
            None => format!("spawning '{program}'"),
        },
        source,
    })?;

    let stdout_handle = spawn_pipe_reader(child.stdout.take());
    let stderr_handle = spawn_pipe_reader(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    terminate_and_drain(&mut child, stdout_handle, stderr_handle);
                    return Err(OrchestratorError::Timeout {
                        program: PathBuf::from(program),
                        timeout,
                    });
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                thread::sleep(remaining.min(POLL_INTERVAL));
            }
            Err(source) => {
                terminate_and_drain(&mut child, stdout_handle, stderr_handle);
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

pub fn git_timeout_for_args(args: &[&str]) -> Duration {
    match args.first().copied() {
        Some(
            "worktree" | "rebase" | "merge" | "branch" | "checkout" | "fetch" | "pull" | "push",
        ) => DEFAULT_GIT_MUTATION_TIMEOUT,
        _ => DEFAULT_GIT_READ_TIMEOUT,
    }
}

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
