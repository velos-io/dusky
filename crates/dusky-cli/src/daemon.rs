use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub(crate) const DAEMON_CHILD_ENV: &str = "DUSKY_SERVE_DAEMON_CHILD";
pub(crate) const READINESS_DIR_ENV: &str = "DUSKY_SERVE_READINESS_DIR";
pub(crate) const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(3);

const READINESS_FILE_NAME: &str = "readiness.json";
const INSTANCE_RECORD_NAME: &str = "dusky-serve.instance.json";
const LAUNCH_LOCK_NAME: &str = ".dusky-serve-launch.lock";
const CONTROL_SOCKET_NAME: &str = "c.sock";
const INSTANCE_RECORD_VERSION: u32 = 1;
const MAX_READINESS_BYTES: usize = 4096;
const MAX_CONTROL_BYTES: usize = 4096;
const CONTROL_IO_TIMEOUT: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

static SEQ: AtomicU64 = AtomicU64::new(1);

/// Versioned workspace-scoped server ownership record stored at `<base_dir>/dusky-serve.instance.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerInstanceRecord {
    pub(crate) version: u32,
    pub(crate) pid: u32,
    pub(crate) active_dir: PathBuf,
    pub(crate) token: String,
    pub(crate) control_socket: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ControlRequest {
    action: String,
    token: String,
    pid: u32,
    active_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum ControlResponse {
    Stopping { pid: u32 },
    Rejected { reason: String },
}

/// Outcome of a workspace-scoped `dusky stop` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StopOutcome {
    Stopped { pid: u32 },
    NotRunning { reason: String },
}

/// Typed readiness payload published atomically by the daemon child into its invocation-private
/// readiness directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum DaemonReadiness {
    Ready {
        pid: u32,
        addr: SocketAddr,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        control_socket: Option<PathBuf>,
    },
    Failed {
        pid: u32,
        error: String,
    },
}

struct ConfirmedReady {
    addr: SocketAddr,
    token: Option<String>,
    control_socket: Option<PathBuf>,
}

/// Successful outcome of a background `dusky serve` launch attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LaunchOutcome {
    AlreadyRunning { pid: u32 },
    Started { pid: u32, addr: SocketAddr },
}

/// Actionable errors returned when a background `dusky serve` launch cannot confirm startup.
#[derive(Debug, Error)]
pub(crate) enum DaemonStartupError {
    #[error("timed out waiting for workspace server launch lock at {path} after {timeout:?}")]
    LaunchLockTimeout { path: PathBuf, timeout: Duration },

    #[error("I/O error while {context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("background server (PID {pid}) failed to start: {reason} (see log: {log_file})")]
    ChildReportedFailure {
        pid: u32,
        reason: String,
        log_file: PathBuf,
    },

    #[error("background server (PID {pid}) exited before confirming startup ({exit_desc}); see log: {log_file}")]
    ChildExitedBeforeReady {
        pid: u32,
        exit_desc: String,
        log_file: PathBuf,
    },

    #[error("background server (PID {pid}) reported invalid startup confirmation ({detail}); see log: {log_file}")]
    MalformedReadiness {
        pid: u32,
        detail: String,
        log_file: PathBuf,
    },

    #[error("timed out after {timeout:?} waiting for background server (PID {pid}) to confirm startup; see log: {log_file}")]
    StartupTimeout {
        pid: u32,
        timeout: Duration,
        log_file: PathBuf,
    },

    #[error("background server (PID {pid}) confirmed startup but PID file publication at {path} failed: {source}")]
    PidPublishFailed {
        pid: u32,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Format an IP address for display in an HTTP URL, translating wildcard addresses into their
/// address-family loopback equivalent and bracketing IPv6 literals.
pub(crate) fn format_listen_host(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) if v4.is_unspecified() => "127.0.0.1".to_string(),
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) if v6.is_unspecified() => "[::1]".to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

/// Canonicalize a workspace directory path for consistent cross-invocation comparison.
pub(crate) fn canonicalize_workspace_dir(active_dir: &Path) -> PathBuf {
    fs::canonicalize(active_dir).unwrap_or_else(|_| active_dir.to_path_buf())
}

pub(crate) fn instance_record_path(base_dir: &Path) -> PathBuf {
    base_dir.join(INSTANCE_RECORD_NAME)
}

fn generate_instance_token() -> String {
    let mut raw = [0u8; 16];
    let filled = File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .is_ok();
    if filled {
        let mut hex = String::with_capacity(32);
        for b in raw {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        return hex;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:032x}-{}-{seq:x}", std::process::id())
}

fn write_json_file_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("record.json");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp_path)?;
        f.write_all(&bytes)?;
        f.flush()?;
        drop(f);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

fn read_instance_record(path: &Path) -> Result<Option<ServerInstanceRecord>, String> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not open instance record: {e}")),
    };
    let mut buf = Vec::with_capacity(256);
    let mut limited = file.take((MAX_CONTROL_BYTES + 1) as u64);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return Err(format!("failed reading instance record: {e}"));
    }
    if buf.len() > MAX_CONTROL_BYTES {
        return Err(format!(
            "instance record exceeded {MAX_CONTROL_BYTES} bytes"
        ));
    }
    let rec: ServerInstanceRecord =
        serde_json::from_slice(&buf).map_err(|e| format!("malformed instance record JSON: {e}"))?;
    if rec.version != INSTANCE_RECORD_VERSION
        || rec.pid <= 1
        || rec.pid > i32::MAX as u32
        || rec.token.trim().is_empty()
        || rec.active_dir.as_os_str().is_empty()
        || rec.control_socket.as_os_str().is_empty()
    {
        return Err("instance record failed ownership validation".to_string());
    }
    Ok(Some(rec))
}

/// Publish foreground server PID and workspace ownership record atomically under the launch lock.
pub(crate) fn publish_foreground_instance_record(
    base_dir: &Path,
    pid_file: &Path,
    record: &ServerInstanceRecord,
) -> std::io::Result<()> {
    let _lock = ServeLaunchLock::acquire(base_dir, Instant::now(), DEFAULT_STOP_TIMEOUT).ok();
    write_pid_file_atomic(pid_file, record.pid)?;
    write_json_file_atomic(&instance_record_path(base_dir), record)
}

/// Remove `dusky-serve.instance.json` and `dusky-serve.pid` only when the on-disk instance record
/// still matches `expected_token`, preventing an older generation from clobbering a newer server.
pub(crate) fn cleanup_instance_record_if_matching(
    base_dir: &Path,
    pid_file: &Path,
    expected_token: &str,
    expected_pid: u32,
) {
    let _lock = ServeLaunchLock::acquire(base_dir, Instant::now(), DEFAULT_STOP_TIMEOUT).ok();
    let rec_path = instance_record_path(base_dir);
    match read_instance_record(&rec_path) {
        Ok(Some(rec)) if rec.token == expected_token => {
            let _ = fs::remove_file(&rec_path);
            if let Ok(raw) = fs::read_to_string(pid_file) {
                if raw.trim().parse::<u32>().ok() == Some(expected_pid) {
                    let _ = fs::remove_file(pid_file);
                }
            }
        }
        Ok(None) => {
            if let Ok(raw) = fs::read_to_string(pid_file) {
                if raw.trim().parse::<u32>().ok() == Some(expected_pid) {
                    let _ = fs::remove_file(pid_file);
                }
            }
        }
        _ => {}
    }
}

/// Private per-launch Unix control socket listener allowing verified workspace-scoped shutdown
/// without sending blind signals to potentially reused PIDs.
pub(crate) struct ControlServerGuard {
    token: String,
    socket_path: PathBuf,
    dir: PathBuf,
    ctrl_stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ControlServerGuard {
    #[cfg(unix)]
    pub(crate) fn start(active_dir: &Path, stop_signal: Arc<AtomicBool>) -> std::io::Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        use std::os::unix::net::UnixListener;

        let canonical_active = canonicalize_workspace_dir(active_dir);
        let token = generate_instance_token();
        let pid = std::process::id();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let short_tok = &token[..token.len().min(8)];

        // Keep Unix domain socket path well below macOS's 104-byte SUN_LEN limit.
        let root_candidates = [PathBuf::from("/tmp"), std::env::temp_dir()];
        let mut last_err = None;
        let mut created_dir = None;
        for root in root_candidates {
            let candidate = root.join(format!("dsky-{pid}-{seq}-{short_tok}"));
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&candidate) {
                Ok(()) => {
                    created_dir = Some(candidate);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let dir = match created_dir {
            Some(d) => d,
            None => {
                return Err(last_err.unwrap_or_else(|| {
                    std::io::Error::other("could not create control socket directory")
                }));
            }
        };

        let socket_path = dir.join(CONTROL_SOCKET_NAME);
        let listener = match UnixListener::bind(&socket_path) {
            Ok(l) => l,
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));
        let _ = listener.set_nonblocking(true);

        let ctrl_stop = Arc::new(AtomicBool::new(false));
        let ctrl_stop_thread = Arc::clone(&ctrl_stop);
        let expected_token = token.clone();
        let expected_active = canonical_active;

        let thread = std::thread::Builder::new()
            .name("dusky-serve-ctrl".into())
            .spawn(move || {
                while !ctrl_stop_thread.load(Ordering::Relaxed)
                    && !stop_signal.load(Ordering::Relaxed)
                {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(CONTROL_IO_TIMEOUT));
                            let _ = stream.set_write_timeout(Some(CONTROL_IO_TIMEOUT));

                            let mut buf = Vec::with_capacity(256);
                            let read_ok = (&stream)
                                .take((MAX_CONTROL_BYTES + 1) as u64)
                                .read_to_end(&mut buf)
                                .is_ok();
                            if !read_ok || buf.len() > MAX_CONTROL_BYTES {
                                let resp = ControlResponse::Rejected {
                                    reason: "oversized or unreadable control request".to_string(),
                                };
                                if let Ok(bytes) = serde_json::to_vec(&resp) {
                                    let _ = stream.write_all(&bytes);
                                    let _ = stream.flush();
                                }
                                continue;
                            }

                            match serde_json::from_slice::<ControlRequest>(&buf) {
                                Ok(req)
                                    if req.action == "stop"
                                        && req.token == expected_token
                                        && req.pid == pid
                                        && req.active_dir == expected_active =>
                                {
                                    stop_signal.store(true, Ordering::SeqCst);
                                    let resp = ControlResponse::Stopping { pid };
                                    if let Ok(bytes) = serde_json::to_vec(&resp) {
                                        let _ = stream.write_all(&bytes);
                                        let _ = stream.flush();
                                    }
                                    break;
                                }
                                _ => {
                                    let resp = ControlResponse::Rejected {
                                        reason: "workspace, PID, or token mismatch".to_string(),
                                    };
                                    if let Ok(bytes) = serde_json::to_vec(&resp) {
                                        let _ = stream.write_all(&bytes);
                                        let _ = stream.flush();
                                    }
                                }
                            }
                        }
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(_) => break,
                    }
                }
            })?;

        Ok(Self {
            token,
            socket_path,
            dir,
            ctrl_stop,
            thread: Some(thread),
        })
    }

    #[cfg(not(unix))]
    pub(crate) fn start(
        _active_dir: &Path,
        _stop_signal: Arc<AtomicBool>,
    ) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            ErrorKind::Unsupported,
            "control socket unsupported on non-Unix platforms",
        ))
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub(crate) fn instance_record(&self, active_dir: &Path) -> ServerInstanceRecord {
        ServerInstanceRecord {
            version: INSTANCE_RECORD_VERSION,
            pid: std::process::id(),
            active_dir: canonicalize_workspace_dir(active_dir),
            token: self.token.clone(),
            control_socket: self.socket_path.clone(),
        }
    }
}

impl Drop for ControlServerGuard {
    fn drop(&mut self) {
        self.ctrl_stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
fn send_verified_stop_request(
    record: &ServerInstanceRecord,
    selected_active_dir: &Path,
) -> Result<u32, String> {
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(&record.control_socket)
        .map_err(|e| format!("could not reach server control socket: {e}"))?;
    let _ = stream.set_read_timeout(Some(CONTROL_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONTROL_IO_TIMEOUT));

    let req = ControlRequest {
        action: "stop".to_string(),
        token: record.token.clone(),
        pid: record.pid,
        active_dir: selected_active_dir.to_path_buf(),
    };
    let req_bytes =
        serde_json::to_vec(&req).map_err(|e| format!("failed serialising control request: {e}"))?;
    stream
        .write_all(&req_bytes)
        .and_then(|_| stream.flush())
        .map_err(|e| format!("failed sending stop request: {e}"))?;
    let _ = stream.shutdown(std::net::Shutdown::Write);

    let mut resp_buf = Vec::with_capacity(256);
    (&stream)
        .take((MAX_CONTROL_BYTES + 1) as u64)
        .read_to_end(&mut resp_buf)
        .map_err(|e| format!("failed reading stop acknowledgement: {e}"))?;
    if resp_buf.len() > MAX_CONTROL_BYTES {
        return Err("control acknowledgement exceeded size bound".to_string());
    }

    match serde_json::from_slice::<ControlResponse>(&resp_buf) {
        Ok(ControlResponse::Stopping { pid }) if pid == record.pid => Ok(pid),
        Ok(ControlResponse::Stopping { pid }) => {
            Err(format!("control socket returned mismatched PID {pid}"))
        }
        Ok(ControlResponse::Rejected { reason }) => Err(format!("server rejected stop: {reason}")),
        Err(e) => Err(format!("invalid control response: {e}")),
    }
}

#[cfg(not(unix))]
fn send_verified_stop_request(
    _record: &ServerInstanceRecord,
    _selected_active_dir: &Path,
) -> Result<u32, String> {
    Err("workspace-scoped control sockets are unsupported on this platform".to_string())
}

/// Stop ONLY the verified Dusky web server owned by `active_dir`.
///
/// Never runs a global process-name sweep and never sends blind signals to unverified, stale,
/// malformed, legacy numeric-only, or workspace-mismatched records.
pub(crate) fn stop_workspace_server<P>(
    base_dir: &Path,
    active_dir: &Path,
    pid_file: &Path,
    timeout: Duration,
    is_alive: P,
) -> StopOutcome
where
    P: Fn(u32) -> bool,
{
    let selected_active = canonicalize_workspace_dir(active_dir);
    let rec_path = instance_record_path(base_dir);
    let self_pid = std::process::id();

    let record = match read_instance_record(&rec_path) {
        Ok(Some(rec)) => rec,
        Ok(None) => {
            if pid_file.exists() {
                return StopOutcome::NotRunning {
                    reason: format!(
                        "no verified Dusky server record for workspace {} (found unverified legacy PID file {}; stop that legacy process manually if it belongs to this workspace)",
                        selected_active.display(),
                        pid_file.display()
                    ),
                };
            }
            return StopOutcome::NotRunning {
                reason: format!(
                    "no verified Dusky server running for workspace {}",
                    selected_active.display()
                ),
            };
        }
        Err(detail) => {
            return StopOutcome::NotRunning {
                reason: format!(
                    "no verified Dusky server running for workspace {} ({detail})",
                    selected_active.display()
                ),
            };
        }
    };

    if record.active_dir != selected_active {
        return StopOutcome::NotRunning {
            reason: format!(
                "no verified Dusky server running for workspace {} (recorded server belongs to {})",
                selected_active.display(),
                record.active_dir.display()
            ),
        };
    }

    if record.pid == self_pid {
        return StopOutcome::NotRunning {
            reason: "refusing to stop current CLI process".to_string(),
        };
    }

    match send_verified_stop_request(&record, &selected_active) {
        Ok(stopped_pid) => {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if !is_alive(stopped_pid) {
                    cleanup_instance_record_if_matching(
                        base_dir,
                        pid_file,
                        &record.token,
                        stopped_pid,
                    );
                    return StopOutcome::Stopped { pid: stopped_pid };
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            // The server verified our workspace token and acknowledged shutdown; if it is still
            // lingering past the graceful window, re-verify the record token still matches before
            // escalating to SIGTERM.
            if let Ok(Some(current)) = read_instance_record(&rec_path) {
                if current.token == record.token && current.pid == stopped_pid {
                    let _ = crate::stop_process_by_pid(stopped_pid);
                }
            }
            if !is_alive(stopped_pid) {
                cleanup_instance_record_if_matching(base_dir, pid_file, &record.token, stopped_pid);
            }
            StopOutcome::Stopped { pid: stopped_pid }
        }
        Err(err) => {
            // Do NOT send any signal to record.pid: the process may have exited and its PID may
            // have been reused by an unrelated program. Clean up the stale record only if the PID
            // is demonstrably dead and still matches this exact token.
            if !is_alive(record.pid) {
                cleanup_instance_record_if_matching(base_dir, pid_file, &record.token, record.pid);
            }
            StopOutcome::NotRunning {
                reason: format!(
                    "no verified Dusky server running for workspace {} ({err})",
                    selected_active.display()
                ),
            }
        }
    }
}

/// Atomically write `pid` into `pid_file` using a sibling temp file + rename.
/// Preserves any existing file at `pid_file` if staging or replacement fails.
pub(crate) fn write_pid_file_atomic(pid_file: &Path, pid: u32) -> std::io::Result<()> {
    let parent = pid_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".dusky-serve.pid.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp_path)?;
        writeln!(f, "{pid}")?;
        f.flush()?;
        drop(f);
        fs::rename(&tmp_path, pid_file)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Child-side helper: atomically publish a [`DaemonReadiness`] payload into the directory specified
/// by [`READINESS_DIR_ENV`], if present.
pub(crate) fn publish_readiness_from_env(payload: &DaemonReadiness) {
    let Some(dir) = std::env::var_os(READINESS_DIR_ENV) else {
        return;
    };
    let dir_path = PathBuf::from(dir);
    let _ = publish_readiness_in_dir(&dir_path, payload);
}

fn publish_readiness_in_dir(dir: &Path, payload: &DaemonReadiness) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(payload)
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".readiness.tmp.{}.{seq}", std::process::id()));
    let final_path = dir.join(READINESS_FILE_NAME);

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(&bytes)?;
        file.flush()?;
        drop(file);
        fs::rename(&tmp_path, &final_path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Invocation-private owner-only temporary directory that removes itself automatically on drop.
struct ReadinessDir {
    path: PathBuf,
}

impl ReadinessDir {
    fn create_in(base_dir: &Path) -> Result<Self, DaemonStartupError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = base_dir.join(format!(
            ".dusky-serve-ready-{}-{nanos:x}-{seq}",
            std::process::id()
        ));

        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).map_err(|e| DaemonStartupError::Io {
            context: format!("creating readiness directory {}", path.display()),
            source: e,
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn readiness_file(&self) -> PathBuf {
        self.path.join(READINESS_FILE_NAME)
    }
}

impl Drop for ReadinessDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Stable per-workspace advisory launch lock (`flock(2)` on Unix) that is never unlinked and is
/// automatically released by the OS kernel if the launcher exits abruptly.
struct ServeLaunchLock {
    #[allow(dead_code)]
    file: File,
}

impl ServeLaunchLock {
    #[cfg(unix)]
    fn acquire(
        base_dir: &Path,
        start: Instant,
        timeout: Duration,
    ) -> Result<Self, DaemonStartupError> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;

        let lock_path = base_dir.join(LAUNCH_LOCK_NAME);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|e| DaemonStartupError::Io {
                context: format!("opening server launch lock {}", lock_path.display()),
                source: e,
            })?;
        let fd = file.as_raw_fd();

        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;

        loop {
            // SAFETY: `fd` is owned by the live `file` handle for the duration of this call,
            // and `LOCK_EX | LOCK_NB` is a valid non-blocking exclusive `flock(2)` operation.
            let res = unsafe { flock(fd, LOCK_EX | LOCK_NB) };
            if res == 0 {
                return Ok(Self { file });
            }
            let err = std::io::Error::last_os_error();
            if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::Interrupted {
                if start.elapsed() >= timeout {
                    return Err(DaemonStartupError::LaunchLockTimeout {
                        path: lock_path,
                        timeout,
                    });
                }
                std::thread::sleep(POLL_INTERVAL);
                continue;
            }
            return Err(DaemonStartupError::Io {
                context: format!("acquiring server launch lock {}", lock_path.display()),
                source: err,
            });
        }
    }

    #[cfg(not(unix))]
    fn acquire(
        base_dir: &Path,
        _start: Instant,
        _timeout: Duration,
    ) -> Result<Self, DaemonStartupError> {
        let lock_path = base_dir.join(LAUNCH_LOCK_NAME);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| DaemonStartupError::Io {
                context: format!("opening server launch lock {}", lock_path.display()),
                source: e,
            })?;
        Ok(Self { file })
    }
}

#[cfg(unix)]
impl Drop for ServeLaunchLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        let fd = self.file.as_raw_fd();
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        const LOCK_UN: i32 = 8;
        // SAFETY: `fd` remains owned by `self.file` until after `drop` finishes; `LOCK_UN`
        // releases the advisory lock on this open file description.
        unsafe {
            let _ = flock(fd, LOCK_UN);
        }
    }
}

/// Kill (if still running) and reap only the child process owned by this invocation.
fn cleanup_failed_child(child: &mut Child) {
    match child.try_wait() {
        Ok(Some(_)) => {}
        _ => {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

enum ReadinessPoll {
    Pending,
    Parsed(DaemonReadiness),
    Invalid(String),
}

fn read_bounded_readiness(path: &Path) -> ReadinessPoll {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return ReadinessPoll::Pending,
        Err(e) => return ReadinessPoll::Invalid(format!("could not read readiness file: {e}")),
    };

    let mut buf = Vec::with_capacity(256);
    let mut limited = file.take((MAX_READINESS_BYTES + 1) as u64);
    if let Err(e) = limited.read_to_end(&mut buf) {
        return ReadinessPoll::Invalid(format!("failed reading readiness payload: {e}"));
    }
    if buf.len() > MAX_READINESS_BYTES {
        return ReadinessPoll::Invalid(format!(
            "readiness payload exceeded {MAX_READINESS_BYTES} bytes"
        ));
    }

    match serde_json::from_slice::<DaemonReadiness>(&buf) {
        Ok(payload) => ReadinessPoll::Parsed(payload),
        Err(e) => ReadinessPoll::Invalid(format!("malformed readiness JSON: {e}")),
    }
}

fn validate_readiness(
    poll: ReadinessPoll,
    child: &mut Child,
    child_pid: u32,
    log_file: &Path,
) -> Option<Result<ConfirmedReady, DaemonStartupError>> {
    match poll {
        ReadinessPoll::Pending => None,
        ReadinessPoll::Invalid(detail) => {
            cleanup_failed_child(child);
            Some(Err(DaemonStartupError::MalformedReadiness {
                pid: child_pid,
                detail,
                log_file: log_file.to_path_buf(),
            }))
        }
        ReadinessPoll::Parsed(DaemonReadiness::Failed { pid, error }) => {
            cleanup_failed_child(child);
            if pid != child_pid {
                return Some(Err(DaemonStartupError::MalformedReadiness {
                    pid: child_pid,
                    detail: format!("failure report PID {pid} did not match child PID {child_pid}"),
                    log_file: log_file.to_path_buf(),
                }));
            }
            Some(Err(DaemonStartupError::ChildReportedFailure {
                pid: child_pid,
                reason: error,
                log_file: log_file.to_path_buf(),
            }))
        }
        ReadinessPoll::Parsed(DaemonReadiness::Ready {
            pid,
            addr,
            token,
            control_socket,
        }) => {
            if pid != child_pid {
                cleanup_failed_child(child);
                return Some(Err(DaemonStartupError::MalformedReadiness {
                    pid: child_pid,
                    detail: format!(
                        "readiness PID {pid} did not match spawned child PID {child_pid}"
                    ),
                    log_file: log_file.to_path_buf(),
                }));
            }
            if addr.port() == 0 {
                cleanup_failed_child(child);
                return Some(Err(DaemonStartupError::MalformedReadiness {
                    pid: child_pid,
                    detail: "readiness reported unbound port 0".to_string(),
                    log_file: log_file.to_path_buf(),
                }));
            }
            // Confirm the child did not exit immediately after writing readiness.
            match child.try_wait() {
                Ok(Some(status)) => {
                    let exit_desc = status
                        .code()
                        .map(|c| format!("exit code {c}"))
                        .unwrap_or_else(|| "terminated by signal".to_string());
                    Some(Err(DaemonStartupError::ChildExitedBeforeReady {
                        pid: child_pid,
                        exit_desc,
                        log_file: log_file.to_path_buf(),
                    }))
                }
                Ok(None) => Some(Ok(ConfirmedReady {
                    addr,
                    token,
                    control_socket,
                })),
                Err(e) => {
                    cleanup_failed_child(child);
                    Some(Err(DaemonStartupError::Io {
                        context: format!("checking status of background server PID {child_pid}"),
                        source: e,
                    }))
                }
            }
        }
    }
}

/// Coordinates per-workspace background daemon launch under an advisory lock:
/// 1. Migrates legacy PID files and detects any already-running instance.
/// 2. Spawns the daemon child with an invocation-private readiness directory.
/// 3. Polls readiness and child exit within a single monotonic deadline.
/// 4. Atomically publishes the confirmed PID and instance ownership record before releasing the lock.
/// 5. On any failure, kills and reaps only its own child, removes temporary artefacts,
///    and preserves any unrelated existing PID file.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn launch_background_daemon<P, F>(
    base_dir: &Path,
    log_file: &Path,
    timeout: Duration,
    is_alive: P,
    spawn_child: F,
) -> Result<LaunchOutcome, DaemonStartupError>
where
    P: Fn(u32) -> bool,
    F: FnMut(&Path, File, File) -> std::io::Result<Child>,
{
    launch_background_daemon_for_workspace(
        base_dir,
        base_dir,
        log_file,
        timeout,
        is_alive,
        spawn_child,
    )
}

pub(crate) fn launch_background_daemon_for_workspace<P, F>(
    base_dir: &Path,
    active_dir: &Path,
    log_file: &Path,
    timeout: Duration,
    is_alive: P,
    mut spawn_child: F,
) -> Result<LaunchOutcome, DaemonStartupError>
where
    P: Fn(u32) -> bool,
    F: FnMut(&Path, File, File) -> std::io::Result<Child>,
{
    fs::create_dir_all(base_dir).map_err(|e| DaemonStartupError::Io {
        context: format!("creating workspace base directory {}", base_dir.display()),
        source: e,
    })?;

    let start = Instant::now();
    let _launch_lock = ServeLaunchLock::acquire(base_dir, start, timeout)?;

    let pid_file = crate::server_pid_path(base_dir).map_err(|e| DaemonStartupError::Io {
        context: format!("resolving server PID file in {}", base_dir.display()),
        source: e,
    })?;

    if let Ok(raw) = fs::read_to_string(&pid_file) {
        if let Ok(existing_pid) = raw.trim().parse::<u32>() {
            if is_alive(existing_pid) {
                return Ok(LaunchOutcome::AlreadyRunning { pid: existing_pid });
            }
        }
    }

    let log_out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file)
        .map_err(|e| DaemonStartupError::Io {
            context: format!("opening daemon log file {}", log_file.display()),
            source: e,
        })?;
    let log_err = log_out.try_clone().map_err(|e| DaemonStartupError::Io {
        context: format!("cloning daemon log handle {}", log_file.display()),
        source: e,
    })?;

    let readiness_dir = ReadinessDir::create_in(base_dir)?;
    let readiness_file = readiness_dir.readiness_file();

    let mut child = spawn_child(readiness_dir.path(), log_out, log_err).map_err(|e| {
        DaemonStartupError::Io {
            context: "spawning background server process".to_string(),
            source: e,
        }
    })?;
    let child_pid = child.id();

    let confirmed = loop {
        if let Some(result) = validate_readiness(
            read_bounded_readiness(&readiness_file),
            &mut child,
            child_pid,
            log_file,
        ) {
            break result?;
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                // Re-check readiness once in case the child wrote a Failed payload right before exiting.
                if let Some(result) = validate_readiness(
                    read_bounded_readiness(&readiness_file),
                    &mut child,
                    child_pid,
                    log_file,
                ) {
                    break result?;
                }
                let exit_desc = status
                    .code()
                    .map(|c| format!("exit code {c}"))
                    .unwrap_or_else(|| "terminated by signal".to_string());
                return Err(DaemonStartupError::ChildExitedBeforeReady {
                    pid: child_pid,
                    exit_desc,
                    log_file: log_file.to_path_buf(),
                });
            }
            Ok(None) => {}
            Err(e) => {
                cleanup_failed_child(&mut child);
                return Err(DaemonStartupError::Io {
                    context: format!("polling background server PID {child_pid}"),
                    source: e,
                });
            }
        }

        if start.elapsed() >= timeout {
            cleanup_failed_child(&mut child);
            return Err(DaemonStartupError::StartupTimeout {
                pid: child_pid,
                timeout,
                log_file: log_file.to_path_buf(),
            });
        }

        std::thread::sleep(POLL_INTERVAL);
    };

    if let Err(source) = write_pid_file_atomic(&pid_file, child_pid) {
        cleanup_failed_child(&mut child);
        return Err(DaemonStartupError::PidPublishFailed {
            pid: child_pid,
            path: pid_file,
            source,
        });
    }

    if let (Some(token), Some(control_socket)) = (confirmed.token, confirmed.control_socket) {
        let record = ServerInstanceRecord {
            version: INSTANCE_RECORD_VERSION,
            pid: child_pid,
            active_dir: canonicalize_workspace_dir(active_dir),
            token,
            control_socket,
        };
        let rec_path = instance_record_path(base_dir);
        if let Err(source) = write_json_file_atomic(&rec_path, &record) {
            cleanup_failed_child(&mut child);
            let _ = fs::remove_file(&pid_file);
            return Err(DaemonStartupError::PidPublishFailed {
                pid: child_pid,
                path: rec_path,
                source,
            });
        }
    }

    Ok(LaunchOutcome::Started {
        pid: child_pid,
        addr: confirmed.addr,
    })
}

/// Parameters describing the background `dusky serve` child invocation.
pub(crate) struct DaemonLaunchSpec<'a> {
    pub(crate) exe: &'a Path,
    pub(crate) repo_root: &'a Path,
    pub(crate) active_dir: &'a Path,
    pub(crate) db_path: Option<&'a Path>,
    pub(crate) bind_ip: IpAddr,
    pub(crate) requested_port: u16,
}

fn serve_daemon_child_command(spec: &DaemonLaunchSpec<'_>) -> Command {
    let mut command = Command::new(spec.exe);
    command
        .arg("--repo-root")
        .arg(spec.repo_root)
        .arg("--dir")
        .arg(spec.active_dir);
    if let Some(db_path) = spec.db_path {
        command.arg("--db").arg(db_path);
    }
    command
        .arg("serve")
        .arg("-i")
        .arg("--bind")
        .arg(spec.bind_ip.to_string())
        .arg("--port")
        .arg(spec.requested_port.to_string());
    command
}

/// Spawn the background `dusky serve` daemon with the selected paths.
pub(crate) fn spawn_serve_daemon_child(
    spec: &DaemonLaunchSpec<'_>,
    readiness_dir: &Path,
    log_out: File,
    log_err: File,
) -> std::io::Result<Child> {
    serve_daemon_child_command(spec)
        .env(DAEMON_CHILD_ENV, "1")
        .env(READINESS_DIR_ENV, readiness_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err))
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn test_serve_daemon_command_forwards_explicit_database() {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().join("repository");
        let queue = repo.join("queue");
        let selected = directory
            .path()
            .join("caller")
            .join("selected history.sqlite");
        let mut spec = DaemonLaunchSpec {
            exe: Path::new("dusky"),
            repo_root: &repo,
            active_dir: &queue,
            db_path: Some(&selected),
            bind_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            requested_port: 0,
        };

        let command = serve_daemon_child_command(&spec);
        let args: Vec<_> = command.get_args().collect();
        let option = args.iter().position(|arg| *arg == "--db").unwrap();
        assert_eq!(args[option + 1], selected.as_os_str());
        assert_eq!(args[option + 2], "serve");

        spec.db_path = None;
        assert!(!serve_daemon_child_command(&spec)
            .get_args()
            .any(|arg| arg == "--db"));
    }

    fn list_readiness_dirs(base_dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(base_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with(".dusky-serve-ready-"))
                    .unwrap_or(false)
            })
            .collect()
    }

    #[test]
    fn test_t166_format_listen_host_ipv4_ipv6_wildcards() {
        assert_eq!(
            format_listen_host(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
            "127.0.0.1"
        );
        assert_eq!(
            format_listen_host(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            "127.0.0.1"
        );
        assert_eq!(
            format_listen_host(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))),
            "10.0.0.5"
        );
        assert_eq!(
            format_listen_host(IpAddr::V6(Ipv6Addr::UNSPECIFIED)),
            "[::1]"
        );
        assert_eq!(format_listen_host(IpAddr::V6(Ipv6Addr::LOCALHOST)), "[::1]");
        assert_eq!(
            format_listen_host("fe80::1".parse::<IpAddr>().unwrap()),
            "[fe80::1]"
        );
    }

    #[test]
    #[cfg(unix)]
    fn test_t166_controlled_child_success_publishes_pid_and_cleans_readiness_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let log_file = base_dir.join("dusky-serve.log");

        let outcome = launch_background_daemon(
            base_dir,
            &log_file,
            Duration::from_secs(3),
            crate::is_process_alive,
            |ready_dir, log_out, log_err| {
                let script = format!(
                    "printf '{{\"status\":\"ready\",\"pid\":%s,\"addr\":\"127.0.0.1:41234\"}}' \"$$\" > \"{}/readiness.json\"\nsleep 10\n",
                    ready_dir.display()
                );
                Command::new("/bin/sh")
                    .args(["-c", &script])
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(log_out))
                    .stderr(Stdio::from(log_err))
                    .spawn()
            },
        )
        .expect("controlled child should report ready");

        let (pid, addr) = match outcome {
            LaunchOutcome::Started { pid, addr } => (pid, addr),
            other => panic!("expected Started, got {other:?}"),
        };
        assert_eq!(addr, "127.0.0.1:41234".parse::<SocketAddr>().unwrap());
        assert_eq!(
            fs::read_to_string(base_dir.join("dusky-serve.pid"))
                .unwrap()
                .trim(),
            pid.to_string()
        );
        assert!(
            list_readiness_dirs(base_dir).is_empty(),
            "temporary readiness dir must be removed after confirmation"
        );

        // Clean up background test sleep child
        let _ = crate::stop_process_by_pid(pid);
    }

    #[test]
    #[cfg(unix)]
    fn test_t166_controlled_child_reported_failure_cleans_up_and_preserves_pid() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let log_file = base_dir.join("dusky-serve.log");

        let err = launch_background_daemon(
            base_dir,
            &log_file,
            Duration::from_secs(3),
            crate::is_process_alive,
            |ready_dir, log_out, log_err| {
                let script = format!(
                    "printf '{{\"status\":\"failed\",\"pid\":%s,\"error\":\"Address already in use\"}}' \"$$\" > \"{}/readiness.json\"\nexit 1\n",
                    ready_dir.display()
                );
                Command::new("/bin/sh")
                    .args(["-c", &script])
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(log_out))
                    .stderr(Stdio::from(log_err))
                    .spawn()
            },
        )
        .unwrap_err();

        match &err {
            DaemonStartupError::ChildReportedFailure { reason, .. } => {
                assert!(reason.contains("Address already in use"));
            }
            other => panic!("expected ChildReportedFailure, got {other:?}"),
        }
        assert!(err.to_string().contains("dusky-serve.log"));
        assert!(!base_dir.join("dusky-serve.pid").exists());
        assert!(list_readiness_dirs(base_dir).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn test_t166_controlled_child_exit_before_readiness_reports_error() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let log_file = base_dir.join("dusky-serve.log");

        let err = launch_background_daemon(
            base_dir,
            &log_file,
            Duration::from_secs(3),
            crate::is_process_alive,
            |_ready_dir, log_out, log_err| {
                Command::new("/bin/sh")
                    .args(["-c", "exit 42"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(log_out))
                    .stderr(Stdio::from(log_err))
                    .spawn()
            },
        )
        .unwrap_err();

        match &err {
            DaemonStartupError::ChildExitedBeforeReady { exit_desc, .. } => {
                assert!(exit_desc.contains("42"));
            }
            other => panic!("expected ChildExitedBeforeReady, got {other:?}"),
        }
        assert!(!base_dir.join("dusky-serve.pid").exists());
        assert!(list_readiness_dirs(base_dir).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn test_t166_controlled_child_malformed_and_mismatched_pid_rejected() {
        let cases = [
            "not valid json".to_string(),
            "{\"status\":\"ready\",\"pid\":99999999,\"addr\":\"127.0.0.1:41234\"}".to_string(),
            "{\"status\":\"ready\",\"pid\":$$,\"addr\":\"127.0.0.1:0\"}".to_string(),
            "x".repeat(MAX_READINESS_BYTES + 128),
        ];

        for body in cases {
            let tmp = tempfile::tempdir().unwrap();
            let base_dir = tmp.path();
            let log_file = base_dir.join("dusky-serve.log");

            let body_clone = body.clone();
            let err = launch_background_daemon(
                base_dir,
                &log_file,
                Duration::from_secs(3),
                crate::is_process_alive,
                move |ready_dir, log_out, log_err| {
                    let script = if body_clone.contains("$$") {
                        format!(
                            "printf '{{\"status\":\"ready\",\"pid\":%s,\"addr\":\"127.0.0.1:0\"}}' \"$$\" > \"{}/readiness.json\"\nsleep 10\n",
                            ready_dir.display()
                        )
                    } else {
                        fs::write(ready_dir.join(READINESS_FILE_NAME), &body_clone)?;
                        "sleep 10".to_string()
                    };
                    Command::new("/bin/sh")
                        .args(["-c", &script])
                        .stdin(Stdio::null())
                        .stdout(Stdio::from(log_out))
                        .stderr(Stdio::from(log_err))
                        .spawn()
                },
            )
            .unwrap_err();

            match err {
                DaemonStartupError::MalformedReadiness { pid, .. } => {
                    assert!(
                        !crate::is_process_alive(pid),
                        "malformed readiness child PID {pid} must be killed and reaped"
                    );
                }
                other => panic!("expected MalformedReadiness, got {other:?}"),
            }
            assert!(!base_dir.join("dusky-serve.pid").exists());
            assert!(list_readiness_dirs(base_dir).is_empty());
        }
    }

    #[test]
    #[cfg(unix)]
    fn test_t166_controlled_child_timeout_kills_and_reaps_silent_child() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let log_file = base_dir.join("dusky-serve.log");

        let err = launch_background_daemon(
            base_dir,
            &log_file,
            Duration::from_millis(120),
            crate::is_process_alive,
            |_ready_dir, log_out, log_err| {
                Command::new("/bin/sh")
                    .args(["-c", "sleep 10"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(log_out))
                    .stderr(Stdio::from(log_err))
                    .spawn()
            },
        )
        .unwrap_err();

        match err {
            DaemonStartupError::StartupTimeout { pid, .. } => {
                assert!(
                    !crate::is_process_alive(pid),
                    "timed-out child PID {pid} must be killed and reaped"
                );
            }
            other => panic!("expected StartupTimeout, got {other:?}"),
        }
        assert!(!base_dir.join("dusky-serve.pid").exists());
        assert!(list_readiness_dirs(base_dir).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn test_t166_pid_publication_failure_kills_child_and_preserves_existing_path() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let log_file = base_dir.join("dusky-serve.log");

        // Block dusky-serve.pid with a directory so atomic rename fails.
        let pid_dir = base_dir.join("dusky-serve.pid");
        fs::create_dir(&pid_dir).unwrap();

        let err = launch_background_daemon(
            base_dir,
            &log_file,
            Duration::from_secs(3),
            crate::is_process_alive,
            |ready_dir, log_out, log_err| {
                let script = format!(
                    "printf '{{\"status\":\"ready\",\"pid\":%s,\"addr\":\"127.0.0.1:41235\"}}' \"$$\" > \"{}/readiness.json\"\nsleep 10\n",
                    ready_dir.display()
                );
                Command::new("/bin/sh")
                    .args(["-c", &script])
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(log_out))
                    .stderr(Stdio::from(log_err))
                    .spawn()
            },
        )
        .unwrap_err();

        match err {
            DaemonStartupError::PidPublishFailed { pid, .. } => {
                assert!(
                    !crate::is_process_alive(pid),
                    "child PID {pid} must be killed and reaped after PID publication failure"
                );
            }
            other => panic!("expected PidPublishFailed, got {other:?}"),
        }
        assert!(
            pid_dir.is_dir(),
            "existing path at PID location must remain intact"
        );
        assert!(list_readiness_dirs(base_dir).is_empty());
    }

    #[test]
    fn test_t166_live_pid_short_circuits_without_spawning() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let log_file = base_dir.join("dusky-serve.log");

        let current_pid = std::process::id();
        fs::write(base_dir.join("dusky-serve.pid"), format!("{current_pid}\n")).unwrap();

        let outcome = launch_background_daemon(
            base_dir,
            &log_file,
            Duration::from_secs(2),
            |pid| pid == current_pid,
            |_ready_dir, _log_out, _log_err| {
                panic!("spawn must not be invoked when an existing server PID is live");
            },
        )
        .unwrap();

        assert_eq!(outcome, LaunchOutcome::AlreadyRunning { pid: current_pid });
    }

    #[test]
    #[cfg(unix)]
    fn test_t254_control_socket_accepts_matching_workspace_and_rejects_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let ws1 = tmp.path().join("ws1");
        let ws2 = tmp.path().join("ws2");
        fs::create_dir_all(&ws1).unwrap();
        fs::create_dir_all(&ws2).unwrap();

        let stop_signal = Arc::new(AtomicBool::new(false));
        let ctrl = ControlServerGuard::start(&ws1, Arc::clone(&stop_signal)).unwrap();
        let rec = ctrl.instance_record(&ws1);

        // Wrong workspace must be rejected and leave stop_signal false
        let err = send_verified_stop_request(&rec, &canonicalize_workspace_dir(&ws2)).unwrap_err();
        assert!(err.contains("rejected"), "got: {err}");
        assert!(!stop_signal.load(Ordering::SeqCst));

        // Wrong token must be rejected
        let mut wrong_tok = rec.clone();
        wrong_tok.token = "wrong-token".to_string();
        let err_tok =
            send_verified_stop_request(&wrong_tok, &canonicalize_workspace_dir(&ws1)).unwrap_err();
        assert!(err_tok.contains("rejected"), "got: {err_tok}");
        assert!(!stop_signal.load(Ordering::SeqCst));

        // Exact matching workspace + token + pid flips stop_signal
        let stopped_pid =
            send_verified_stop_request(&rec, &canonicalize_workspace_dir(&ws1)).unwrap();
        assert_eq!(stopped_pid, std::process::id());
        assert!(stop_signal.load(Ordering::SeqCst));

        let sock_path = ctrl.socket_path().to_path_buf();
        drop(ctrl);
        assert!(
            !sock_path.exists(),
            "control socket directory must be cleaned on drop"
        );
    }

    #[test]
    fn test_t254_generation_matched_cleanup_preserves_newer_server_record() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let pid_file = base_dir.join("dusky-serve.pid");

        let newer = ServerInstanceRecord {
            version: INSTANCE_RECORD_VERSION,
            pid: 55555,
            active_dir: base_dir.join("log"),
            token: "gen-2-token".to_string(),
            control_socket: base_dir.join("c.sock"),
        };
        write_pid_file_atomic(&pid_file, 55555).unwrap();
        write_json_file_atomic(&instance_record_path(base_dir), &newer).unwrap();

        // Older generation attempts cleanup -> must preserve gen-2 record and PID
        cleanup_instance_record_if_matching(base_dir, &pid_file, "gen-1-token", 44444);
        assert!(instance_record_path(base_dir).is_file());
        assert_eq!(fs::read_to_string(&pid_file).unwrap().trim(), "55555");

        // Matching generation cleanup removes both files cleanly
        cleanup_instance_record_if_matching(base_dir, &pid_file, "gen-2-token", 55555);
        assert!(!instance_record_path(base_dir).exists());
        assert!(!pid_file.exists());
    }

    #[test]
    fn test_t254_stop_rejects_legacy_malformed_and_mismatched_records_without_signalling() {
        let tmp = tempfile::tempdir().unwrap();
        let base_dir = tmp.path();
        let queue_a = base_dir.join("queue-a");
        let queue_b = base_dir.join("queue-b");
        fs::create_dir_all(&queue_a).unwrap();
        fs::create_dir_all(&queue_b).unwrap();
        let pid_file = base_dir.join("dusky-serve.pid");

        // 1. Missing record
        assert!(matches!(
            stop_workspace_server(
                base_dir,
                &queue_a,
                &pid_file,
                Duration::from_millis(50),
                |_| false
            ),
            StopOutcome::NotRunning { .. }
        ));

        // 2. Legacy numeric-only PID file (no instance record) -> must not signal or delete
        fs::write(&pid_file, "99999\n").unwrap();
        let outcome_legacy = stop_workspace_server(
            base_dir,
            &queue_a,
            &pid_file,
            Duration::from_millis(50),
            |_| true,
        );
        match outcome_legacy {
            StopOutcome::NotRunning { reason } => {
                assert!(reason.contains("legacy PID file"), "got: {reason}");
            }
            other => panic!("expected NotRunning, got {other:?}"),
        }
        assert!(pid_file.is_file(), "legacy PID file must remain untouched");

        // 3. Malformed instance record
        fs::write(instance_record_path(base_dir), "{broken").unwrap();
        let outcome_bad = stop_workspace_server(
            base_dir,
            &queue_a,
            &pid_file,
            Duration::from_millis(50),
            |_| true,
        );
        match outcome_bad {
            StopOutcome::NotRunning { reason } => {
                assert!(reason.contains("malformed"), "got: {reason}");
            }
            other => panic!("expected NotRunning, got {other:?}"),
        }

        // 4. Sibling queue mismatch (record belongs to queue-a, stop targets queue-b)
        let rec_a = ServerInstanceRecord {
            version: INSTANCE_RECORD_VERSION,
            pid: 42424,
            active_dir: canonicalize_workspace_dir(&queue_a),
            token: "tok-a".to_string(),
            control_socket: base_dir.join("nonexistent.sock"),
        };
        write_json_file_atomic(&instance_record_path(base_dir), &rec_a).unwrap();
        let outcome_mismatch = stop_workspace_server(
            base_dir,
            &queue_b,
            &pid_file,
            Duration::from_millis(50),
            |_| true,
        );
        match outcome_mismatch {
            StopOutcome::NotRunning { reason } => {
                assert!(reason.contains("belongs to"), "got: {reason}");
            }
            other => panic!("expected NotRunning, got {other:?}"),
        }
        assert!(
            instance_record_path(base_dir).is_file(),
            "queue-a instance record must remain intact when queue-b stops"
        );
    }
}
