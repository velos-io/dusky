use dusky_core::error::{OrchestratorError, Result};
use dusky_core::traits::GitProvider;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_MAX_CAPTURE_BYTES: usize = 512 * 1024;

const PIPE_READ_CHUNK_BYTES: usize = 8 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StreamCapture {
    pub bytes: Vec<u8>,
    pub discarded_bytes: u64,
}

#[allow(dead_code)]
impl StreamCapture {
    pub fn is_truncated(&self) -> bool {
        self.discarded_bytes > 0
    }
}

#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_discarded_bytes: u64,
    pub stderr_discarded_bytes: u64,
}

#[allow(dead_code)]
impl ProcessOutput {
    pub fn stdout_truncated(&self) -> bool {
        self.stdout_discarded_bytes > 0
    }

    pub fn stderr_truncated(&self) -> bool {
        self.stderr_discarded_bytes > 0
    }

    pub fn is_truncated(&self) -> bool {
        self.stdout_truncated() || self.stderr_truncated()
    }
}

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<OsString>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) envs: Vec<(OsString, OsString)>,
    pub(crate) stdin: Option<Vec<u8>>,
    pub(crate) timeout: Option<Duration>,
    pub(crate) max_output_bytes: usize,
}

#[allow(dead_code)]
impl CommandSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            envs: Vec::new(),
            stdin: None,
            timeout: None,
            max_output_bytes: DEFAULT_MAX_CAPTURE_BYTES,
        }
    }

    pub fn arg(&mut self, arg: impl Into<OsString>) -> &mut Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        for a in args {
            self.args.push(a.into());
        }
        self
    }

    pub fn cwd(&mut self, dir: impl Into<PathBuf>) -> &mut Self {
        self.cwd = Some(dir.into());
        self
    }

    pub fn env(&mut self, key: impl Into<OsString>, val: impl Into<OsString>) -> &mut Self {
        self.envs.push((key.into(), val.into()));
        self
    }

    pub fn stdin(&mut self, data: impl Into<Vec<u8>>) -> &mut Self {
        self.stdin = Some(data.into());
        self
    }

    pub fn stdin_bytes(&self) -> Option<&[u8]> {
        self.stdin.as_deref()
    }

    pub fn timeout(&mut self, duration: Duration) -> &mut Self {
        self.timeout = Some(duration);
        self
    }

    pub fn max_output_bytes(&mut self, limit: usize) -> &mut Self {
        self.max_output_bytes = limit;
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn args_slice(&self) -> &[OsString] {
        &self.args
    }
}

pub struct ProcessRunner;

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
fn kill_process_group(pgid: u32) {
    if pgid <= 1 || pgid > (i32::MAX as u32) {
        return;
    }
    // SAFETY: pgid is verified to be strictly greater than 1 and <= i32::MAX.
    // Negating it produces a valid negative process group ID strictly less than -1,
    // ensuring we never send signals to PID 0 (caller's own process group) or PID -1
    // (all system processes). POSIX kill is thread-safe and re-entrant.
    unsafe {
        let _ = kill(-(pgid as i32), 9);
    }
}

#[cfg(not(unix))]
fn kill_process_group(_pgid: u32) {}

fn read_bounded_pipe<R: Read>(mut reader: R, limit: usize) -> std::io::Result<StreamCapture> {
    let mut bytes = Vec::new();
    let mut discarded_bytes = 0u64;
    let mut chunk = [0u8; PIPE_READ_CHUNK_BYTES];

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = limit.saturating_sub(bytes.len());
                let keep = n.min(remaining);
                if keep > 0 {
                    let needed = bytes.len() + keep;
                    if needed > bytes.capacity() {
                        let target = bytes.capacity().saturating_mul(2).max(needed).min(limit);
                        bytes.reserve_exact(target - bytes.len());
                    }
                    bytes.extend_from_slice(&chunk[..keep]);
                }
                let dropped = n - keep;
                if dropped > 0 {
                    discarded_bytes = discarded_bytes.saturating_add(dropped as u64);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }

    Ok(StreamCapture {
        bytes,
        discarded_bytes,
    })
}

fn build_command(spec: &CommandSpec) -> Result<(Command, Option<(Duration, Instant)>)> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    if let Some(ref cwd) = spec.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &spec.envs {
        cmd.env(k, v);
    }

    if spec.stdin.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let deadline_info = match spec.timeout {
        Some(timeout_duration) => {
            let Some(deadline) = Instant::now().checked_add(timeout_duration) else {
                return Err(OrchestratorError::StageFailed(format!(
                    "provider timeout duration ({:?}) exceeds monotonic clock limit",
                    timeout_duration
                )));
            };
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            Some((timeout_duration, deadline))
        }
        None => None,
    };

    Ok((cmd, deadline_info))
}

fn wait_for_child_exit(
    child: &mut std::process::Child,
    child_id: u32,
    program: &Path,
    deadline_info: Option<(Duration, Instant)>,
) -> Result<ExitStatus> {
    match deadline_info {
        Some((timeout_duration, deadline)) => loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        kill_process_group(child_id);
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(OrchestratorError::Timeout {
                            program: program.to_path_buf(),
                            timeout: timeout_duration,
                        });
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    kill_process_group(child_id);
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(OrchestratorError::Io {
                        context: format!("waiting on command {:?}", program),
                        source: e,
                    });
                }
            }
        },
        None => child.wait().map_err(|e| OrchestratorError::Io {
            context: format!("waiting on command {:?}", program),
            source: e,
        }),
    }
}

fn wait_for_pipes_to_drain(
    child_id: u32,
    program: &Path,
    deadline_info: Option<(Duration, Instant)>,
    pipes_finished: impl Fn() -> bool,
) -> Result<()> {
    match deadline_info {
        Some((timeout_duration, deadline)) => loop {
            if pipes_finished() {
                break Ok(());
            }

            if Instant::now() >= deadline {
                kill_process_group(child_id);
                break Err(OrchestratorError::Timeout {
                    program: program.to_path_buf(),
                    timeout: timeout_duration,
                });
            }

            std::thread::sleep(Duration::from_millis(10));
        },
        None => Ok(()),
    }
}

impl ProcessRunner {
    pub fn run(spec: &CommandSpec) -> Result<ProcessOutput> {
        let (mut cmd, deadline_info) = build_command(spec)?;

        let mut child = cmd.spawn().map_err(|e| OrchestratorError::Io {
            context: format!("spawning command {:?}", spec.program),
            source: e,
        })?;

        let child_id = child.id();
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let stdin_data = spec.stdin.as_deref();
        let max_bytes = spec.max_output_bytes;

        std::thread::scope(|s| {
            let stdin_handle = stdin_pipe.zip(stdin_data).map(|(mut pipe, bytes)| {
                s.spawn(move || -> std::io::Result<()> {
                    match pipe.write_all(bytes) {
                        Ok(()) => Ok(()),
                        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
                        Err(e) => Err(e),
                    }
                })
            });
            let out_handle = s.spawn(move || match stdout_pipe {
                Some(out) => read_bounded_pipe(out, max_bytes),
                None => Ok(StreamCapture::default()),
            });
            let err_handle = s.spawn(move || match stderr_pipe {
                Some(err) => read_bounded_pipe(err, max_bytes),
                None => Ok(StreamCapture::default()),
            });

            let status = wait_for_child_exit(&mut child, child_id, &spec.program, deadline_info)?;
            let drain_result =
                wait_for_pipes_to_drain(child_id, &spec.program, deadline_info, || {
                    out_handle.is_finished() && err_handle.is_finished()
                });

            let stdin_res = stdin_handle.map(|handle| {
                handle.join().map_err(|_| {
                    OrchestratorError::StageFailed(format!(
                        "stdin writer thread panicked for command {:?}",
                        spec.program
                    ))
                })
            });
            let stdout_res = out_handle.join().map_err(|_| {
                OrchestratorError::StageFailed(format!(
                    "stdout reader thread panicked for command {:?}",
                    spec.program
                ))
            });
            let stderr_res = err_handle.join().map_err(|_| {
                OrchestratorError::StageFailed(format!(
                    "stderr reader thread panicked for command {:?}",
                    spec.program
                ))
            });

            drain_result?;
            if let Some(res) = stdin_res {
                res?.map_err(|e| OrchestratorError::Io {
                    context: format!("writing stdin to command {:?}", spec.program),
                    source: e,
                })?;
            }

            let stdout = stdout_res?.map_err(|e| OrchestratorError::Io {
                context: format!("reading stdout from command {:?}", spec.program),
                source: e,
            })?;
            let stderr = stderr_res?.map_err(|e| OrchestratorError::Io {
                context: format!("reading stderr from command {:?}", spec.program),
                source: e,
            })?;

            Ok(ProcessOutput {
                status,
                stdout: stdout.bytes,
                stderr: stderr.bytes,
                stdout_discarded_bytes: stdout.discarded_bytes,
                stderr_discarded_bytes: stderr.discarded_bytes,
            })
        })
    }

    pub fn run_git_rev_parse(repo_root: &Path, args: &[&str]) -> Result<Option<String>> {
        let mut spec = CommandSpec::new("git");
        spec.args(args);
        spec.cwd(repo_root);

        let output = Self::run(&spec)?;
        if output.status.success() {
            let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !s.is_empty() {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }

    pub fn verify_commit_exists(repo_root: &Path, commit_hash: &str) -> bool {
        let mut spec = CommandSpec::new("git");
        spec.args(["cat-file", "-e", &format!("{}^{{commit}}", commit_hash)]);
        spec.cwd(repo_root);

        if let Ok(output) = Self::run(&spec) {
            output.status.success()
        } else {
            false
        }
    }
}

impl GitProvider for ProcessRunner {
    fn current_short_head(&self, repo_root: &Path) -> Result<Option<String>> {
        Self::run_git_rev_parse(repo_root, &["rev-parse", "--short", "HEAD"])
    }

    fn commit_exists(&self, repo_root: &Path, commit_hash: &str) -> bool {
        Self::verify_commit_exists(repo_root, commit_hash)
    }

    fn workspace_tree_fingerprint(
        &self,
        repo_root: &Path,
        exclude_dirs: &[&Path],
    ) -> Result<Option<String>> {
        dusky_core::traits::compute_git_workspace_tree_fingerprint(repo_root, exclude_dirs)
    }

    fn has_working_tree_changes(
        &self,
        repo_root: &Path,
        exclude_dirs: &[&Path],
    ) -> Result<Option<bool>> {
        dusky_core::traits::git_has_working_tree_changes(repo_root, exclude_dirs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_spec_builder() {
        let mut spec = CommandSpec::new("echo");
        spec.arg("hello")
            .env("TEST_VAR", "1")
            .timeout(Duration::from_secs(5));

        assert_eq!(spec.args.len(), 1);
        assert_eq!(spec.envs.len(), 1);
        assert_eq!(spec.timeout, Some(Duration::from_secs(5)));
    }

    #[test]
    fn test_process_runner_enforces_timeout() {
        let mut spec = CommandSpec::new("sleep");
        spec.arg("2").timeout(Duration::from_millis(50));

        let start = Instant::now();
        let res = ProcessRunner::run(&spec);
        let elapsed = start.elapsed();

        assert!(matches!(res, Err(OrchestratorError::Timeout { .. })));
        assert!(elapsed < Duration::from_secs(1));
    }

    #[test]
    fn test_process_runner_completes_within_timeout() {
        let mut spec = CommandSpec::new("echo");
        spec.arg("fast").timeout(Duration::from_secs(2));

        let output = ProcessRunner::run(&spec).unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "fast");
    }

    #[test]
    fn test_process_runner_rejects_overflowing_timeout() {
        let mut spec = CommandSpec::new("echo");
        spec.arg("test").timeout(Duration::from_secs(u64::MAX));

        let res = ProcessRunner::run(&spec);
        assert!(matches!(res, Err(OrchestratorError::StageFailed(_))));
        if let Err(OrchestratorError::StageFailed(msg)) = res {
            assert!(msg.contains("exceeds monotonic clock limit"));
        }
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_bounds_descendant_pipe_timeout_parent_waiting() {
        let mut spec = CommandSpec::new("sh");
        spec.args(["-c", "sleep 10 & wait"])
            .timeout(Duration::from_millis(50));

        let start = Instant::now();
        let res = ProcessRunner::run(&spec);
        let elapsed = start.elapsed();

        assert!(matches!(res, Err(OrchestratorError::Timeout { .. })));
        assert!(
            elapsed < Duration::from_millis(500),
            "expected timeout return within 500ms, elapsed: {:?}",
            elapsed
        );
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_bounds_descendant_pipe_timeout_parent_exited() {
        let mut spec = CommandSpec::new("sh");
        spec.args(["-c", "sleep 10 & exit 0"])
            .timeout(Duration::from_millis(50));

        let start = Instant::now();
        let res = ProcessRunner::run(&spec);
        let elapsed = start.elapsed();

        assert!(matches!(res, Err(OrchestratorError::Timeout { .. })));
        assert!(
            elapsed < Duration::from_millis(500),
            "expected timeout return within 500ms, elapsed: {:?}",
            elapsed
        );
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_completes_with_short_lived_descendant() {
        let mut spec = CommandSpec::new("sh");
        spec.args(["-c", "echo before; sleep 0.01 & wait; echo after"])
            .timeout(Duration::from_secs(2));

        let output = ProcessRunner::run(&spec).unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("before"));
        assert!(stdout.contains("after"));
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_preserves_non_zero_exit_code() {
        let mut spec = CommandSpec::new("sh");
        spec.args(["-c", "echo failure_msg >&2; exit 42"])
            .timeout(Duration::from_secs(2));

        let output = ProcessRunner::run(&spec).unwrap();
        assert!(!output.status.success());
        assert_eq!(output.status.code(), Some(42));
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            "failure_msg"
        );
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_stdin_is_null_for_timed_and_untimed() {
        let mut spec_untimed = CommandSpec::new("sh");
        spec_untimed.args(["-c", "cat"]);
        let out_untimed = ProcessRunner::run(&spec_untimed).unwrap();
        assert!(out_untimed.status.success());
        assert!(out_untimed.stdout.is_empty());

        let mut spec_timed = CommandSpec::new("sh");
        spec_timed
            .args(["-c", "cat"])
            .timeout(Duration::from_secs(2));
        let out_timed = ProcessRunner::run(&spec_timed).unwrap();
        assert!(out_timed.status.success());
        assert!(out_timed.stdout.is_empty());
    }

    #[test]
    fn test_t278_read_bounded_pipe_exact_limit_limit_plus_one_empty_and_invalid_utf8() {
        let empty = read_bounded_pipe(std::io::Cursor::new(b""), 64).unwrap();
        assert!(empty.bytes.is_empty());
        assert_eq!(empty.discarded_bytes, 0);
        assert!(!empty.is_truncated());

        let exact_payload = vec![b'a'; 64];
        let exact = read_bounded_pipe(std::io::Cursor::new(&exact_payload), 64).unwrap();
        assert_eq!(exact.bytes, exact_payload);
        assert_eq!(exact.discarded_bytes, 0);
        assert!(!exact.is_truncated());
        assert!(exact.bytes.capacity() <= 64);

        let mut plus_one_payload = vec![b'a'; 64];
        plus_one_payload.push(b'z');
        let plus_one = read_bounded_pipe(std::io::Cursor::new(&plus_one_payload), 64).unwrap();
        assert_eq!(plus_one.bytes, vec![b'a'; 64]);
        assert_eq!(plus_one.discarded_bytes, 1);
        assert!(plus_one.is_truncated());
        assert!(plus_one.bytes.capacity() <= 64);

        let zero_cap = read_bounded_pipe(std::io::Cursor::new(b"discarded"), 0).unwrap();
        assert!(zero_cap.bytes.is_empty());
        assert_eq!(zero_cap.bytes.capacity(), 0);
        assert_eq!(zero_cap.discarded_bytes, 9);
        assert!(zero_cap.is_truncated());

        let raw_invalid = [0xFFu8, 0xFE, 0xC3, 0x28, 0x80, 0x81];
        let invalid = read_bounded_pipe(std::io::Cursor::new(raw_invalid), 4).unwrap();
        assert_eq!(invalid.bytes, vec![0xFF, 0xFE, 0xC3, 0x28]);
        assert_eq!(invalid.discarded_bytes, 2);
        assert!(invalid.is_truncated());
    }

    #[test]
    fn test_t278_read_bounded_pipe_propagates_io_error_and_retries_eintr() {
        struct FlakyReader {
            step: usize,
        }
        impl Read for FlakyReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.step += 1;
                match self.step {
                    1 => Err(std::io::Error::new(ErrorKind::Interrupted, "eintr")),
                    2 => {
                        let data = b"hello";
                        buf[..data.len()].copy_from_slice(data);
                        Ok(data.len())
                    }
                    _ => Err(std::io::Error::new(
                        ErrorKind::BrokenPipe,
                        "synthetic pipe fault",
                    )),
                }
            }
        }

        let err = read_bounded_pipe(FlakyReader { step: 0 }, 16).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
        assert!(err.to_string().contains("synthetic pipe fault"));
    }

    #[test]
    #[cfg(unix)]
    fn test_t278_process_runner_bounds_noisy_streams_without_pipe_deadlock() {
        let script = r#"
            head -c 131072 /dev/zero | tr '\0' 'A'
            head -c 131072 /dev/zero | tr '\0' 'E' >&2
            exit 7
        "#;

        for timeout in [None, Some(Duration::from_secs(5))] {
            let mut spec = CommandSpec::new("sh");
            spec.args(["-c", script]).max_output_bytes(64);
            if let Some(t) = timeout {
                spec.timeout(t);
            }

            let out = ProcessRunner::run(&spec).expect("noisy child should exit without deadlock");
            assert_eq!(out.status.code(), Some(7));
            assert_eq!(out.stdout, vec![b'A'; 64]);
            assert_eq!(out.stderr, vec![b'E'; 64]);
            assert!(out.stdout.capacity() <= 64);
            assert!(out.stderr.capacity() <= 64);
            assert_eq!(out.stdout_discarded_bytes, 131_072 - 64);
            assert_eq!(out.stderr_discarded_bytes, 131_072 - 64);
            assert!(out.stdout_truncated());
            assert!(out.stderr_truncated());
            assert!(out.is_truncated());
        }

        let mut single = CommandSpec::new("sh");
        single
            .args([
                "-c",
                "head -c 1024 /dev/zero | tr '\\0' 'X'; printf 'small-err' >&2",
            ])
            .max_output_bytes(128)
            .timeout(Duration::from_secs(5));
        let out = ProcessRunner::run(&single).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 128);
        assert_eq!(out.stdout_discarded_bytes, 1024 - 128);
        assert!(out.stdout_truncated());
        assert_eq!(out.stderr, b"small-err");
        assert_eq!(out.stderr_discarded_bytes, 0);
        assert!(!out.stderr_truncated());
    }

    #[test]
    #[cfg(unix)]
    fn test_t278_process_runner_enforces_default_capture_cap() {
        let total = DEFAULT_MAX_CAPTURE_BYTES + 4096;
        let cmd = format!("head -c {total} /dev/zero | tr '\\0' 'B'");
        let mut spec = CommandSpec::new("sh");
        spec.args(["-c", &cmd]).timeout(Duration::from_secs(5));

        let out = ProcessRunner::run(&spec).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), DEFAULT_MAX_CAPTURE_BYTES);
        assert!(out.stdout.capacity() <= DEFAULT_MAX_CAPTURE_BYTES);
        assert_eq!(out.stdout_discarded_bytes, 4096);
        assert!(out.stdout_truncated());
        assert!(out.stderr.is_empty());
        assert!(!out.stderr_truncated());
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_delivers_piped_stdin_and_closes_eof() {
        let mut spec = CommandSpec::new("cat");
        spec.stdin(b"url = \"https://example.invalid/test\"\n".to_vec())
            .timeout(Duration::from_secs(2));

        let out = ProcessRunner::run(&spec).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"url = \"https://example.invalid/test\"\n");
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_ignores_broken_pipe_on_early_child_exit() {
        let mut spec = CommandSpec::new("sh");
        spec.args(["-c", "echo early-fail >&2; exit 22"])
            .stdin(vec![b'x'; 131_072])
            .timeout(Duration::from_secs(2));

        let out = ProcessRunner::run(&spec).unwrap();
        assert_eq!(out.status.code(), Some(22));
        assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "early-fail");
    }

    #[test]
    #[cfg(unix)]
    fn test_process_runner_timeout_unblocks_piped_stdin() {
        let mut spec = CommandSpec::new("sleep");
        spec.arg("5")
            .stdin(vec![b'y'; 262_144])
            .timeout(Duration::from_millis(50));

        let start = Instant::now();
        let res = ProcessRunner::run(&spec);
        assert!(matches!(res, Err(OrchestratorError::Timeout { .. })));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
