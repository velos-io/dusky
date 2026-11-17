use crate::claim::{KillProbe, Liveness, LivenessProbe};
use crate::error::{OrchestratorError, Result};
use crate::model::{TaskCode, TaskEntry, TaskStatus};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);
static LOCK_TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);
static LOCAL_HOST_CACHE: OnceLock<String> = OnceLock::new();

const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(5);
const DROP_FENCE_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_CONFLICT_RETRIES: u32 = 5;

/// Complete ownership record stored inside `<index_path>.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct IndexLockRecord {
    pub(crate) pid: u32,
    pub(crate) hostname: String,
    pub(crate) token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LockFileState {
    Missing,
    Recognized(IndexLockRecord),
    LegacyPidOnly(u32),
    Malformed(String),
    Unreadable(String),
}

fn cached_local_hostname() -> &'static str {
    LOCAL_HOST_CACHE
        .get_or_init(crate::claim::local_hostname)
        .as_str()
}

fn next_lock_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = LOCK_TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{}-{:x}", nanos, std::process::id(), seq)
}

fn create_exclusive_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn open_fence_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn parse_lock_contents(raw: &str) -> LockFileState {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return LockFileState::Malformed("empty lockfile".to_string());
    }

    if let Ok(rec) = serde_json::from_str::<IndexLockRecord>(trimmed) {
        if rec.pid == 0 {
            return LockFileState::Malformed("invalid pid 0".to_string());
        }
        if rec.hostname.trim().is_empty() {
            return LockFileState::Malformed("empty hostname".to_string());
        }
        if rec.token.trim().is_empty() {
            return LockFileState::Malformed("empty ownership token".to_string());
        }
        return LockFileState::Recognized(rec);
    }

    if let Some(pid_str) = trimmed.strip_prefix("pid=") {
        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            if pid > 0 {
                return LockFileState::LegacyPidOnly(pid);
            }
        }
    }

    LockFileState::Malformed("unrecognised or truncated ownership record".to_string())
}

fn read_lock_record(path: &Path) -> LockFileState {
    match fs::read_to_string(path) {
        Ok(content) => parse_lock_contents(&content),
        Err(e) if e.kind() == ErrorKind::NotFound => LockFileState::Missing,
        Err(e) => LockFileState::Unreadable(e.to_string()),
    }
}

/// Publishes a complete lock record to `lock_path` without replacing an existing lock.
///
/// On Unix, writes the complete JSON record to a sibling staging file and publishes it
/// with `hard_link` (`link(2)`), so interruption can never leave a partial record at
/// `lock_path`. Returns `Ok(true)` if acquired, `Ok(false)` if `lock_path` already exists.
fn publish_lock_exclusive(lock_path: &Path, record: &IndexLockRecord) -> Result<bool> {
    let body = serde_json::to_string(record).map_err(|e| OrchestratorError::JsonParse {
        context: format!("serialising task index lock {}", lock_path.display()),
        source: e,
    })?;

    #[cfg(unix)]
    {
        let parent = lock_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = lock_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("index.json.lock");
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let staging_path = parent.join(format!(
            ".{}.staging.{}.{}",
            file_name,
            std::process::id(),
            seq
        ));

        let stage_res = (|| -> Result<()> {
            let mut file =
                create_exclusive_file(&staging_path).map_err(|e| OrchestratorError::Io {
                    context: format!(
                        "creating index lock staging file {}",
                        staging_path.display()
                    ),
                    source: e,
                })?;
            file.write_all(body.as_bytes())
                .and_then(|_| file.flush())
                .map_err(|e| OrchestratorError::Io {
                    context: format!("writing index lock staging file {}", staging_path.display()),
                    source: e,
                })?;
            Ok(())
        })();

        if let Err(err) = stage_res {
            let _ = fs::remove_file(&staging_path);
            return Err(err);
        }

        let link_res = fs::hard_link(&staging_path, lock_path);
        let _ = fs::remove_file(&staging_path);

        match link_res {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(OrchestratorError::Io {
                context: format!("publishing task index lock {}", lock_path.display()),
                source: e,
            }),
        }
    }

    #[cfg(not(unix))]
    {
        match create_exclusive_file(lock_path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(body.as_bytes()).and_then(|_| file.flush()) {
                    let _ = fs::remove_file(lock_path);
                    return Err(OrchestratorError::Io {
                        context: format!("writing task index lock {}", lock_path.display()),
                        source: e,
                    });
                }
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(OrchestratorError::Io {
                context: format!("acquiring task index lock {}", lock_path.display()),
                source: e,
            }),
        }
    }
}

/// Stable OS-managed advisory fence serialising stale lock inspection, removal, and acquisition.
///
/// The companion `.fence` inode is intentionally kept in place across acquisitions so cooperating
/// processes lock the same inode and the OS automatically releases the lock on abrupt process exit.
struct IndexRecoveryFence {
    #[allow(dead_code)]
    _lock: crate::file_lock::FileLockGuard,
}

impl IndexRecoveryFence {
    fn acquire(
        fence_path: &Path,
        lock_path: &Path,
        _start: Instant,
        timeout: Duration,
    ) -> Result<Self> {
        let file = open_fence_file(fence_path).map_err(|e| OrchestratorError::Io {
            context: format!("opening index recovery fence {}", fence_path.display()),
            source: e,
        })?;
        let _lock =
            crate::file_lock::FileLockGuard::acquire_exclusive(file, timeout, LOCK_POLL_INTERVAL)
                .map_err(|e| {
                    if e.kind() == ErrorKind::TimedOut {
                        OrchestratorError::IndexLockTimeout {
                            path: lock_path.to_path_buf(),
                            timeout,
                            detail: format!(
                                "contention on advisory recovery fence {}; another writer or recoverer is active",
                                fence_path.display()
                            ),
                        }
                    } else {
                        OrchestratorError::Io {
                            context: format!("locking index recovery fence {}", fence_path.display()),
                            source: e,
                        }
                    }
                })?;
        Ok(Self { _lock })
    }
}

/// RAII guard for cross-process task-index lockfile (`<index_path>.lock`).
///
/// Acquired via complete no-replacement publication (`hard_link` on Unix, `create_new` fallback)
/// serialised by an OS-managed advisory recovery fence (`<index_path>.lock.fence`). Stale
/// same-host locks whose recorded PID is demonstrably dead are recovered safely under the fence;
/// release on drop is token-checked so a guard can never unlink a successor's lock.
pub(crate) struct IndexLockGuard {
    lock_path: PathBuf,
    fence_path: PathBuf,
    record: IndexLockRecord,
}

impl IndexLockGuard {
    pub(crate) fn acquire(index_path: &Path, timeout: Duration) -> Result<Self> {
        let mut noop = |_: &Path| {};
        Self::acquire_with_env(
            index_path,
            timeout,
            cached_local_hostname(),
            &KillProbe,
            &mut noop,
        )
    }

    pub(crate) fn acquire_with_env(
        index_path: &Path,
        timeout: Duration,
        local_host: &str,
        probe: &dyn LivenessProbe,
        after_stale_remove: &mut dyn FnMut(&Path),
    ) -> Result<Self> {
        let lock_path = Self::lock_path_for(index_path);
        let fence_path = Self::fence_path_for(index_path);
        if let Some(parent) = lock_path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| OrchestratorError::Io {
                    context: format!("creating parent directory for lock {}", lock_path.display()),
                    source: e,
                })?;
            }
        }

        let record = IndexLockRecord {
            pid: std::process::id(),
            hostname: local_host.to_string(),
            token: next_lock_token(),
        };

        let start = Instant::now();
        // Fast path: attempt exclusive publication without creating a fence file when uncontended.
        if publish_lock_exclusive(&lock_path, &record)? {
            return Ok(Self {
                lock_path,
                fence_path,
                record,
            });
        }

        loop {
            let fence = IndexRecoveryFence::acquire(&fence_path, &lock_path, start, timeout)?;

            if publish_lock_exclusive(&lock_path, &record)? {
                return Ok(Self {
                    lock_path,
                    fence_path,
                    record,
                });
            }

            let detail = match read_lock_record(&lock_path) {
                LockFileState::Missing => {
                    if publish_lock_exclusive(&lock_path, &record)? {
                        return Ok(Self {
                            lock_path,
                            fence_path,
                            record,
                        });
                    }
                    "lock ownership changed concurrently during acquisition".to_string()
                }
                LockFileState::Recognized(observed) => {
                    if observed.hostname != local_host || local_host == "unknown" {
                        format!(
                            "owned by pid {} on foreign host '{}' (local host '{}'); remove {} only after confirming the remote writer has exited",
                            observed.pid,
                            observed.hostname,
                            local_host,
                            lock_path.display()
                        )
                    } else {
                        match probe.probe(observed.pid) {
                            Liveness::Alive => format!(
                                "owned by live pid {} on host '{}'",
                                observed.pid, observed.hostname
                            ),
                            Liveness::Unknown => format!(
                                "owned by pid {} on host '{}' with uncertain liveness; remove {} only after confirming pid {} is not running",
                                observed.pid,
                                observed.hostname,
                                lock_path.display(),
                                observed.pid
                            ),
                            Liveness::Dead => match read_lock_record(&lock_path) {
                                LockFileState::Recognized(current)
                                    if current == observed
                                        && probe.probe(current.pid) == Liveness::Dead =>
                                {
                                    match fs::remove_file(&lock_path) {
                                        Ok(()) => {}
                                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                                        Err(e) => {
                                            return Err(OrchestratorError::Io {
                                                context: format!(
                                                    "removing abandoned task index lock {}",
                                                    lock_path.display()
                                                ),
                                                source: e,
                                            });
                                        }
                                    }
                                    after_stale_remove(&lock_path);
                                    if publish_lock_exclusive(&lock_path, &record)? {
                                        return Ok(Self {
                                            lock_path,
                                            fence_path,
                                            record,
                                        });
                                    }
                                    "another writer acquired the compatibility lock during recovery"
                                        .to_string()
                                }
                                LockFileState::Missing => {
                                    if publish_lock_exclusive(&lock_path, &record)? {
                                        return Ok(Self {
                                            lock_path,
                                            fence_path,
                                            record,
                                        });
                                    }
                                    "another writer acquired the lock concurrently".to_string()
                                }
                                _ => "lock ownership changed before stale removal".to_string(),
                            },
                        }
                    }
                }
                LockFileState::LegacyPidOnly(pid) => format!(
                    "legacy PID-only lock (pid={pid}) lacks host provenance and is preserved; remove {} only after confirming pid {pid} is not running",
                    lock_path.display()
                ),
                LockFileState::Malformed(reason) => format!(
                    "malformed lock record ({reason}); remove {} only after confirming no writer is active",
                    lock_path.display()
                ),
                LockFileState::Unreadable(reason) => format!(
                    "unreadable lock record ({reason}); inspect {} before removing",
                    lock_path.display()
                ),
            };

            drop(fence);

            if start.elapsed() >= timeout {
                return Err(OrchestratorError::IndexLockTimeout {
                    path: lock_path,
                    timeout,
                    detail,
                });
            }
            std::thread::sleep(LOCK_POLL_INTERVAL);
        }
    }

    pub(crate) fn lock_path_for(index_path: &Path) -> PathBuf {
        let mut os = index_path.as_os_str().to_os_string();
        os.push(".lock");
        PathBuf::from(os)
    }

    pub(crate) fn fence_path_for(index_path: &Path) -> PathBuf {
        let mut os = index_path.as_os_str().to_os_string();
        os.push(".lock.fence");
        PathBuf::from(os)
    }
}

impl Drop for IndexLockGuard {
    fn drop(&mut self) {
        let _fence = if self.fence_path.exists() {
            IndexRecoveryFence::acquire(
                &self.fence_path,
                &self.lock_path,
                Instant::now(),
                DROP_FENCE_TIMEOUT,
            )
            .ok()
        } else {
            None
        };
        if let LockFileState::Recognized(current) = read_lock_record(&self.lock_path) {
            if current.token == self.record.token {
                let _ = fs::remove_file(&self.lock_path);
            }
        }
    }
}

/// Coordinates task-index reads and transactional mutations across cooperating processes.
///
/// ### Writer Cooperation & Recovery Protocol
/// - All mutations (`update_index`, `complete_task`, `upsert_task`, `save_index`) acquire an
///   exclusive lockfile at `<index_path>.lock` using complete no-replacement publication
///   (`hard_link` on Unix) serialised by a stable advisory recovery fence (`<index_path>.lock.fence`).
///   The lock is held only for the in-memory JSON mutation and atomic rename, never across
///   provider subprocess execution.
/// - Within the lock scope, `update_index` also verifies that the raw bytes on disk before
///   publication match the snapshot read at the start of the attempt, re-evaluating the mutation
///   closure against the latest state if an out-of-band modification occurred.
/// - Updates are staged to `.index.json.tmp.<pid>.<seq>`, flushed via `File::sync_all()`, and
///   published via atomic `std::fs::rename`. If a writer exits abruptly (`SIGKILL`, panic-abort,
///   or `_exit`) while holding `<index_path>.lock`, subsequent Rust writers on the same host
///   verify under the advisory fence that the recorded PID is demonstrably dead, remove the
///   abandoned lockfile, and resume cleanly. Legacy PID-only, foreign-host, malformed, or
///   uncertain-liveness locks are preserved conservatively with an actionable diagnostic.
#[derive(Debug, Clone)]
pub struct NewTaskParams<'a> {
    pub slug: &'a str,
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
    pub priority: Option<&'a str>,
    pub now_iso: &'a str,
    pub initial_status: Option<TaskStatus>,
    pub paused: Option<bool>,
    pub blocked_by: Option<Vec<String>>,
    pub mode: Option<&'a str>,
}

pub struct TaskQueue;

impl TaskQueue {
    fn read_snapshot(index_path: &Path) -> Result<(Option<Vec<u8>>, Vec<TaskEntry>)> {
        if !index_path.exists() {
            return Ok((None, Vec::new()));
        }
        Self::read_existing_snapshot(index_path).map(|(raw, tasks)| (Some(raw), tasks))
    }

    fn infer_status_from_status_log(active_dir: &Path, code: &str, slug: &str) -> TaskStatus {
        let mut candidate_dirs: Vec<PathBuf> = Vec::new();
        if !code.is_empty() && !slug.is_empty() {
            candidate_dirs.push(active_dir.join(format!("{code}-{slug}")));
        }
        if !code.is_empty() {
            if let Ok(entries) = fs::read_dir(active_dir) {
                let prefix = format!("{}-", code.to_ascii_uppercase());
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.to_ascii_uppercase().starts_with(&prefix) && entry.path().is_dir() {
                        candidate_dirs.push(entry.path());
                    }
                }
            }
        }
        for task_dir in candidate_dirs {
            let status_log_path = task_dir.join("status.log");
            if !status_log_path.is_file() {
                continue;
            }
            if let Ok(log) = crate::status_log::StatusLog::load_from_file(&status_log_path) {
                if log.get_stage_status(crate::model::StageKind::Commit) == "complete" {
                    return TaskStatus::TaskCompleted;
                }
                if log.get_stage_status(crate::model::StageKind::Review) == "complete"
                    && log.get_stage_verdict(crate::model::StageKind::Review) == Some("pass")
                {
                    return TaskStatus::ReviewDone;
                }
                for stage in crate::status_log::StatusLog::ALL_STAGES.iter().rev() {
                    if *stage == crate::model::StageKind::Task {
                        continue;
                    }
                    match log.get_stage_status(*stage) {
                        "failed" => return stage.failure_status(),
                        "running" | "in_progress" => return stage.task_status(true),
                        "complete" => return stage.task_status(false),
                        _ => {}
                    }
                }
            }
        }
        TaskStatus::TaskCreated
    }

    fn read_existing_snapshot(index_path: &Path) -> Result<(Vec<u8>, Vec<TaskEntry>)> {
        let raw = fs::read(index_path).map_err(|e| OrchestratorError::Io {
            context: format!("reading task index from {}", index_path.display()),
            source: e,
        })?;
        match serde_json::from_slice::<Vec<TaskEntry>>(&raw) {
            Ok(tasks) => Ok((raw, tasks)),
            Err(primary_err) => {
                // Attempt per-entry status recovery when an entry carries an unrecognised status
                // string, rather than failing the entire index and hiding all board cards.
                let Ok(mut raw_values) = serde_json::from_slice::<Vec<serde_json::Value>>(&raw)
                else {
                    return Err(OrchestratorError::JsonParse {
                        context: format!("parsing index.json at {}", index_path.display()),
                        source: primary_err,
                    });
                };
                let active_dir = index_path.parent().unwrap_or_else(|| Path::new("."));
                let mut recovered_any = false;
                for item in raw_values.iter_mut() {
                    if let Some(obj) = item.as_object_mut() {
                        let status_invalid = match obj.get("status").and_then(|v| v.as_str()) {
                            Some(s) => TaskStatus::from_str_relaxed(s).is_none(),
                            None => true,
                        };
                        if status_invalid {
                            let code = obj
                                .get("code")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim();
                            let slug = obj
                                .get("slug")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim();
                            let inferred =
                                Self::infer_status_from_status_log(active_dir, code, slug);
                            obj.insert(
                                "status".to_string(),
                                serde_json::Value::String(inferred.as_str().to_string()),
                            );
                            obj.insert(
                                "stage".to_string(),
                                serde_json::Value::String(inferred.stage().as_str().to_string()),
                            );
                            if inferred == TaskStatus::TaskCreated {
                                obj.insert("paused".to_string(), serde_json::Value::Bool(true));
                            }
                            recovered_any = true;
                        }
                    }
                }
                if !recovered_any {
                    return Err(OrchestratorError::JsonParse {
                        context: format!("parsing index.json at {}", index_path.display()),
                        source: primary_err,
                    });
                }
                let tasks: Vec<TaskEntry> =
                    serde_json::from_value(serde_json::Value::Array(raw_values)).map_err(|e| {
                        OrchestratorError::JsonParse {
                            context: format!("parsing index.json at {}", index_path.display()),
                            source: e,
                        }
                    })?;
                Ok((raw, tasks))
            }
        }
    }

    fn read_raw_if_exists(index_path: &Path) -> Result<Option<Vec<u8>>> {
        if !index_path.exists() {
            return Ok(None);
        }
        let raw = fs::read(index_path).map_err(|e| OrchestratorError::Io {
            context: format!("verifying task index snapshot at {}", index_path.display()),
            source: e,
        })?;
        Ok(Some(raw))
    }

    fn publish_atomic(index_path: &Path, tasks: &[TaskEntry]) -> Result<()> {
        let mut content =
            serde_json::to_string_pretty(tasks).map_err(|e| OrchestratorError::JsonParse {
                context: format!("serializing index.json for {}", index_path.display()),
                source: e,
            })?;
        content.push('\n');

        let parent = index_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| OrchestratorError::Io {
                context: format!("creating index directory {}", parent.display()),
                source: e,
            })?;
        }

        let file_name = index_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("index.json");
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{}.tmp.{}.{}", file_name, std::process::id(), seq));

        let write_res = (|| -> Result<()> {
            let mut tmp_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
                .map_err(|e| OrchestratorError::Io {
                    context: format!("creating staging index file {}", tmp_path.display()),
                    source: e,
                })?;
            tmp_file
                .write_all(content.as_bytes())
                .map_err(|e| OrchestratorError::Io {
                    context: format!("writing staging index file {}", tmp_path.display()),
                    source: e,
                })?;
            tmp_file.sync_all().map_err(|e| OrchestratorError::Io {
                context: format!("syncing staging index file {}", tmp_path.display()),
                source: e,
            })?;
            drop(tmp_file);

            fs::rename(&tmp_path, index_path).map_err(|e| OrchestratorError::Io {
                context: format!(
                    "atomically publishing {} to {}",
                    tmp_path.display(),
                    index_path.display()
                ),
                source: e,
            })?;
            Ok(())
        })();

        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }

        write_res
    }

    pub fn load_index(index_path: &Path) -> Result<Vec<TaskEntry>> {
        let (_, tasks) = Self::read_snapshot(index_path)?;
        Ok(tasks)
    }

    /// Loads an authoritative snapshot. A missing index is an I/O error.
    pub(crate) fn load_existing_index(index_path: &Path) -> Result<Vec<TaskEntry>> {
        let (_, tasks) = Self::read_existing_snapshot(index_path)?;
        Ok(tasks)
    }

    pub fn save_index(index_path: &Path, tasks: &[TaskEntry]) -> Result<()> {
        let _guard = IndexLockGuard::acquire(index_path, DEFAULT_LOCK_TIMEOUT)?;
        Self::publish_atomic(index_path, tasks)
    }

    /// Transactional read-modify-publish operation on `index.json`.
    ///
    /// Acquires the cross-process lockfile `<index_path>.lock`, reads the latest
    /// `Vec<TaskEntry>`, applies `mutate`, verifies that no out-of-band modification
    /// occurred before publication (re-evaluating `mutate` on the latest state if a
    /// conflict is detected), and atomically renames the staged JSON into place.
    pub fn update_index<F, R>(index_path: &Path, mutate: F) -> Result<R>
    where
        F: FnMut(&mut Vec<TaskEntry>) -> Result<R>,
    {
        Self::update_index_with_hook(index_path, DEFAULT_LOCK_TIMEOUT, mutate, |_| Ok(()))
    }

    pub fn update_index_with_hook<F, H, R>(
        index_path: &Path,
        lock_timeout: Duration,
        mut mutate: F,
        mut before_publish: H,
    ) -> Result<R>
    where
        F: FnMut(&mut Vec<TaskEntry>) -> Result<R>,
        H: FnMut(u32) -> Result<()>,
    {
        let _guard = IndexLockGuard::acquire(index_path, lock_timeout)?;

        for attempt in 1..=MAX_CONFLICT_RETRIES {
            let (initial_raw, mut tasks) = Self::read_snapshot(index_path)?;
            let outcome = mutate(&mut tasks)?;

            before_publish(attempt)?;

            let current_raw = Self::read_raw_if_exists(index_path)?;
            if current_raw != initial_raw {
                if attempt == MAX_CONFLICT_RETRIES {
                    return Err(OrchestratorError::IndexConflictLimit {
                        path: index_path.to_path_buf(),
                        attempts: attempt,
                    });
                }
                continue;
            }

            Self::publish_atomic(index_path, &tasks)?;
            return Ok(outcome);
        }

        Err(OrchestratorError::IndexConflictLimit {
            path: index_path.to_path_buf(),
            attempts: MAX_CONFLICT_RETRIES,
        })
    }

    /// Removes in-flight user-input sentinel files from a task workspace.
    pub fn clear_task_wait_artifacts(task_dir: &Path) {
        for name in [".waiting-answer", ".answer", ".waiting-question-id"] {
            let _ = std::fs::remove_file(task_dir.join(name));
        }
    }

    /// Clears residual wait markers when a task has reached a terminal completed lifecycle.
    pub fn scrub_residual_wait_state_on_completed(entry: &mut TaskEntry, task_dir: &Path) {
        if entry.status.lifecycle() != TaskStatus::Completed {
            return;
        }
        entry.user_input = None;
        Self::clear_task_wait_artifacts(task_dir);
    }

    /// Transactionally marks `task_code` as `COMPLETED` in `index_path` under the
    /// index lock and atomic publication protocol.
    pub fn complete_task(
        index_path: &Path,
        task_code: &TaskCode,
        commit: Option<String>,
        timestamp: &str,
        task_dir: Option<&Path>,
    ) -> Result<bool> {
        if let Some(dir) = task_dir {
            Self::clear_task_wait_artifacts(dir);
        }
        Self::update_index(index_path, |tasks| {
            Ok(Self::sync_task_completion(
                tasks,
                task_code,
                commit.clone(),
                timestamp,
            ))
        })
    }

    /// Transactionally inserts a new task entry or updates an existing task entry
    /// matching `entry.code` under the shared index lock and atomic publication protocol.
    pub fn upsert_task(index_path: &Path, entry: TaskEntry) -> Result<()> {
        Self::update_index(index_path, |tasks| {
            if let Some(existing) = tasks.iter_mut().find(|t| t.code == entry.code) {
                *existing = entry.clone();
            } else {
                tasks.push(entry.clone());
            }
            Ok(())
        })
    }

    /// Read-only lookup of a task's indexed status. Returns `None` when the index file or the
    /// entry does not exist. No index lock is taken.
    pub fn task_status(index_path: &Path, task_code: &TaskCode) -> Result<Option<TaskStatus>> {
        let tasks = Self::load_index(index_path)?;
        Ok(tasks
            .iter()
            .find(|t| t.code == *task_code)
            .map(|t| t.status))
    }

    /// Lists pending task codes following the precise rules established in T4, T6, and T7:
    /// - Excludes `COMPLETED` and `TASK_CREATED`
    /// - Prioritizes active non-TIMED_OUT tasks over TIMED_OUT tasks
    pub fn list_pending_flow_codes(tasks: &[TaskEntry]) -> Vec<TaskCode> {
        let mut active_codes = Vec::with_capacity(tasks.len());
        let mut timed_out_codes = Vec::with_capacity(tasks.len());

        for t in tasks {
            if t.status.lifecycle() == TaskStatus::Completed
                || t.status.lifecycle() == TaskStatus::TaskCreated
            {
                continue;
            }
            if t.user_input.as_deref() == Some("TIMED_OUT") {
                timed_out_codes.push(t.code.clone());
            } else {
                active_codes.push(t.code.clone());
            }
        }

        if !active_codes.is_empty() {
            active_codes
        } else {
            timed_out_codes
        }
    }

    /// Synchronizes task completion in an in-memory slice:
    /// Updates status to `COMPLETED`, records last updated timestamp, commit hash if present,
    /// and clears stale execution flags (`paused` and `pid`).
    pub fn sync_task_completion(
        tasks: &mut [TaskEntry],
        task_code: &TaskCode,
        commit: Option<String>,
        timestamp: &str,
    ) -> bool {
        for t in tasks.iter_mut() {
            if &t.code == task_code {
                t.status = TaskStatus::TaskCompleted;
                t.last_updated = timestamp.to_string();
                if let Some(c) = commit {
                    t.commit = Some(c);
                }
                t.user_input = None;
                t.paused = false;
                t.pid = None;
                return true;
            }
        }
        false
    }

    /// Safely updates the `userInput` attribute of a task in `index.json` under the index lock.
    pub fn update_user_input_status(
        index_path: &Path,
        task_code: &TaskCode,
        status: Option<&str>,
    ) -> Result<()> {
        Self::update_index(index_path, |tasks| {
            for t in tasks.iter_mut() {
                if &t.code == task_code {
                    t.user_input = status.map(|s| s.to_string());
                    break;
                }
            }
            Ok(())
        })
    }

    /// Safely updates task execution state (status, paused, pid) in index.json under the lock.
    pub fn update_task_execution_state(
        index_path: &Path,
        task_code: &TaskCode,
        status: Option<TaskStatus>,
        paused: Option<bool>,
        pid: Option<u32>,
    ) -> Result<()> {
        Self::update_index(index_path, |tasks| {
            for t in tasks.iter_mut() {
                if &t.code == task_code {
                    if let Some(st) = status {
                        t.status = st;
                    }
                    if let Some(p) = paused {
                        t.paused = p;
                    }
                    t.pid = pid;
                    break;
                }
            }
            Ok(())
        })
    }

    /// Clears `paused = false` before launching a worker so a previously paused task
    /// cannot immediately self-pause on startup before post-spawn state is persisted.
    pub fn clear_task_paused(index_path: &Path, task_code: &TaskCode) -> Result<()> {
        Self::update_index(index_path, |tasks| {
            for t in tasks.iter_mut() {
                if &t.code == task_code {
                    t.paused = false;
                    break;
                }
            }
            Ok(())
        })
    }

    /// Records a newly launched worker PID and initial slot-assignment start timestamp
    /// in `index.json` without regressing a task that has already progressed to a detailed
    /// in-progress or terminal state, and without overwriting an existing `started_at`.
    pub fn record_task_launched(
        index_path: &Path,
        task_code: &TaskCode,
        pid: Option<u32>,
        started_at: Option<&str>,
    ) -> Result<()> {
        let trimmed_started = started_at.map(str::trim).filter(|s| !s.is_empty());
        Self::update_index(index_path, |tasks| {
            for t in tasks.iter_mut() {
                if &t.code == task_code {
                    if t.started_at.is_none() {
                        if let Some(ts) = trimmed_started {
                            t.started_at = Some(ts.to_string());
                        }
                    }
                    if t.status.lifecycle() == TaskStatus::Completed {
                        t.paused = false;
                        t.pid = None;
                        break;
                    }
                    if matches!(
                        t.status.lifecycle(),
                        TaskStatus::Pending
                            | TaskStatus::TaskCreated
                            | TaskStatus::Failed
                            | TaskStatus::TimedOut
                    ) {
                        t.status = TaskStatus::TaskStarted;
                    }
                    t.paused = false;
                    t.pid = pid;
                    break;
                }
            }
            Ok(())
        })
    }

    /// Clears `t.pid` in `index.json` only if it still matches `expected_pid`.
    pub fn clear_stale_task_pid(
        index_path: &Path,
        task_code: &TaskCode,
        expected_pid: u32,
    ) -> Result<()> {
        Self::update_index(index_path, |tasks| {
            for t in tasks.iter_mut() {
                if &t.code == task_code {
                    if t.pid == Some(expected_pid) {
                        t.pid = None;
                    }
                    break;
                }
            }
            Ok(())
        })
    }

    /// Extracts any leading numeric task code from a directory name or code string
    /// e.g. "T42", "t42-some-slug", "T100_something" -> Some(42), Some(42), Some(100)
    pub fn parse_numeric_code_prefix(name: &str) -> Option<u32> {
        let rest = name.strip_prefix('T').or_else(|| name.strip_prefix('t'))?;
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            None
        } else {
            digits.parse::<u32>().ok()
        }
    }

    /// Reads the durable sequence number recorded in `.task_code_sequence` inside `active_dir`.
    pub fn read_task_code_sequence(active_dir: &Path) -> u32 {
        let seq_file = active_dir.join(".task_code_sequence");
        if let Ok(content) = fs::read_to_string(&seq_file) {
            content.trim().parse::<u32>().unwrap_or(0)
        } else {
            0
        }
    }

    /// Records a durable high-water mark sequence number in `.task_code_sequence`.
    pub fn record_high_water_code(active_dir: &Path, code_num: u32) -> Result<()> {
        let current = Self::read_task_code_sequence(active_dir);
        if code_num > current {
            let seq_file = active_dir.join(".task_code_sequence");
            let _ = fs::write(&seq_file, format!("{}\n", code_num));
        }
        Ok(())
    }

    /// Scans index entries, durable sequence file, active workspace directories, and recycled .bin entries
    /// to determine the maximum existing task code number.
    pub fn max_task_code_number_with_dir(entries: &[TaskEntry], active_dir: &Path) -> u32 {
        let mut max_num = entries
            .iter()
            .filter_map(|t| t.code.number())
            .max()
            .unwrap_or(0);

        let seq_num = Self::read_task_code_sequence(active_dir);
        if seq_num > max_num {
            max_num = seq_num;
        }

        if let Ok(read_dir) = fs::read_dir(active_dir) {
            for entry in read_dir.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if let Some(num) = Self::parse_numeric_code_prefix(&name) {
                            if num > max_num {
                                max_num = num;
                            }
                        }
                    }
                }
            }
        }

        let bin_dir = active_dir.join(".bin");
        if let Ok(read_bin) = fs::read_dir(&bin_dir) {
            for entry in read_bin.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if let Some(num) = Self::parse_numeric_code_prefix(&name) {
                            if num > max_num {
                                max_num = num;
                            }
                        }
                    }
                }
            }
        }

        max_num
    }

    fn max_code_from_worktree_task_json_files(project_home: &Path) -> u32 {
        let Ok(entries) = fs::read_dir(project_home) else {
            return 0;
        };
        let mut max_num = 0_u32;
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if name == crate::dusky_home::DEFAULT_WORKTREE
                || name.to_string_lossy().starts_with('.')
            {
                continue;
            }
            let task_json = entry
                .path()
                .join("agent-work")
                .join("log")
                .join("task.json");
            if !task_json.is_file() {
                continue;
            }
            let Ok(content) = fs::read_to_string(&task_json) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
                continue;
            };
            let Some(code_str) = value
                .get("task")
                .and_then(|t| t.get("code"))
                .and_then(|c| c.as_str())
            else {
                continue;
            };
            if let Some(num) = Self::parse_numeric_code_prefix(code_str) {
                max_num = max_num.max(num);
            }
        }
        max_num
    }

    /// Reserves the next project-wide task code under the main index lock without appending to
    /// `index.json`. Scans sibling worktree `task.json` files and updates `.task_code_sequence`.
    pub fn reserve_next_task_code(main_index_path: &Path, project_home: &Path) -> Result<TaskCode> {
        Self::update_index(main_index_path, |entries| {
            let main_dir =
                main_index_path
                    .parent()
                    .ok_or_else(|| OrchestratorError::TaskInputInvalid {
                        path: main_index_path.to_path_buf(),
                        reason: "main index path has no parent directory".to_string(),
                    })?;
            let mut max_num = Self::max_task_code_number_with_dir(entries, main_dir);
            let wt_max = Self::max_code_from_worktree_task_json_files(project_home);
            if wt_max > max_num {
                max_num = wt_max;
            }
            let next_num = max_num.checked_add(1).ok_or_else(|| {
                OrchestratorError::TaskCodeAllocationExhausted {
                    max_code: format!("T{}", max_num),
                }
            })?;
            Self::record_high_water_code(main_dir, next_num)?;
            TaskCode::new(format!("T{}", next_num)).map_err(|e| {
                OrchestratorError::TaskInputInvalid {
                    path: main_index_path.to_path_buf(),
                    reason: format!("Failed to create task code T{}: {}", next_num, e),
                }
            })
        })
    }

    /// Computes the next available task code by scanning index entries, active directories,
    /// recycled .bin items, and durable sequence state.
    pub fn next_task_code_with_dir(entries: &[TaskEntry], active_dir: &Path) -> Result<TaskCode> {
        let max_num = Self::max_task_code_number_with_dir(entries, active_dir);
        let next_num = max_num.checked_add(1).ok_or_else(|| {
            OrchestratorError::TaskCodeAllocationExhausted {
                max_code: format!("T{}", max_num),
            }
        })?;
        TaskCode::new(format!("T{}", next_num)).map_err(|e| OrchestratorError::TaskInputInvalid {
            path: PathBuf::new(),
            reason: format!("Failed to create task code T{}: {}", next_num, e),
        })
    }

    /// Computes the next available task code by scanning existing entries.
    pub fn next_task_code_from_entries(entries: &[TaskEntry]) -> Result<TaskCode> {
        let max_num = entries
            .iter()
            .filter_map(|t| t.code.number())
            .max()
            .unwrap_or(0);
        let next_num = max_num.checked_add(1).ok_or_else(|| {
            OrchestratorError::TaskCodeAllocationExhausted {
                max_code: format!("T{}", max_num),
            }
        })?;
        TaskCode::new(format!("T{}", next_num)).map_err(|e| OrchestratorError::TaskInputInvalid {
            path: PathBuf::new(),
            reason: format!("Failed to create task code T{}: {}", next_num, e),
        })
    }

    /// Reads index.json and computes the next task code (returns T1 if absent or empty).
    pub fn next_task_code(index_path: &Path) -> Result<TaskCode> {
        if !index_path.is_file() {
            if let Some(active_dir) = index_path.parent() {
                return Self::next_task_code_with_dir(&[], active_dir);
            }
            return Ok(TaskCode::new("T1").expect("valid T1 code"));
        }
        let entries = Self::load_index(index_path)?;
        if let Some(active_dir) = index_path.parent() {
            Self::next_task_code_with_dir(&entries, active_dir)
        } else {
            Self::next_task_code_from_entries(&entries)
        }
    }

    /// Atomically creates a new task under index lock with workspace scaffolding.
    pub fn create_task(
        index_path: &Path,
        active_dir: &Path,
        params: NewTaskParams<'_>,
    ) -> Result<TaskEntry> {
        Self::create_task_with_repos(index_path, active_dir, params, Vec::new())
    }

    /// Atomically creates a new task under index lock with optional multi-repository folder scope.
    ///
    /// Prefer [`crate::task_writer::TaskWriter::create_indexed`] for new call sites; this method
    /// delegates there so creation invariants stay centralised.
    pub fn create_task_with_repos(
        index_path: &Path,
        active_dir: &Path,
        params: NewTaskParams<'_>,
        target_repos: Vec<String>,
    ) -> Result<TaskEntry> {
        crate::task_writer::TaskWriter::create_indexed(index_path, active_dir, params, target_repos)
    }

    /// Checks whether a single dependency code is satisfied (status is COMPLETED or REVIEW_DONE,
    /// or status.log shows review/commit as complete).
    pub fn is_task_dependency_satisfied(
        dep_code: &str,
        all_tasks: &[TaskEntry],
        active_dir: Option<&Path>,
    ) -> bool {
        let trimmed = dep_code.trim();
        if trimmed.is_empty() {
            return true;
        }
        let normalized = crate::flow::FlowEngine::normalize_code(trimmed);

        // 1. Authoritative filesystem check if active_dir is present and task directory exists
        if let Some(dir) = active_dir {
            if let Some(task_dir) = crate::flow::FlowEngine::find_task_dir(dir, &normalized) {
                let status_log_path = task_dir.join("status.log");
                if status_log_path.is_file() {
                    if let Ok(log) = crate::status_log::StatusLog::load_from_file(&status_log_path)
                    {
                        let commit_st = log.get_stage_status(crate::model::StageKind::Commit);
                        if commit_st == "complete" {
                            return true;
                        }

                        let review_st = log.get_stage_status(crate::model::StageKind::Review);
                        let review_vd = log.get_stage_verdict(crate::model::StageKind::Review);
                        if review_st == "complete" {
                            return review_vd.is_some_and(crate::flow::FlowEngine::is_pass_verdict);
                        }

                        return false;
                    }
                }
            }
        }

        // 2. Index-based check when no filesystem evidence is present (e.g. archived or detached index)
        if let Some(dep_task) = all_tasks.iter().find(|t| {
            t.code.as_str() == trimmed
                || t.code.as_str() == normalized
                || crate::flow::FlowEngine::normalize_code(t.code.as_str()) == normalized
        }) {
            if dep_task.status.lifecycle() == TaskStatus::Completed
                || dep_task.status.lifecycle() == TaskStatus::ReviewDone
            {
                return true;
            }
        }

        false
    }

    /// Returns list of unsatisfied dependency codes for a task.
    pub fn get_unresolved_dependencies(
        task: &TaskEntry,
        all_tasks: &[TaskEntry],
        active_dir: Option<&Path>,
    ) -> Vec<String> {
        task.blocked_by
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .filter(|dep| !Self::is_task_dependency_satisfied(dep, all_tasks, active_dir))
            .map(|s| s.to_string())
            .collect()
    }

    /// Validates that adding `new_code` with prerequisites `blocked_by` does not form a dependency cycle.
    pub fn validate_no_dependency_cycles(
        new_code: &str,
        blocked_by: &[String],
        existing_tasks: &[TaskEntry],
        active_dir: Option<&Path>,
    ) -> Result<()> {
        let new_norm = crate::flow::FlowEngine::normalize_code(new_code);

        let mut queue = std::collections::VecDeque::new();
        let mut visited = std::collections::HashSet::new();

        for dep_raw in blocked_by {
            let trimmed = dep_raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if Self::is_task_dependency_satisfied(trimmed, existing_tasks, active_dir) {
                continue;
            }

            let dep_norm = crate::flow::FlowEngine::normalize_code(trimmed);
            if dep_norm.eq_ignore_ascii_case(&new_norm) {
                return Err(OrchestratorError::TaskInputInvalid {
                    path: active_dir.map(Path::to_path_buf).unwrap_or_default(),
                    reason: format!("Dependency cycle detected: {} -> {}", new_code, new_code),
                });
            }

            let initial_path = vec![new_code.to_string(), dep_norm.clone()];
            queue.push_back((dep_norm, initial_path));
        }

        while let Some((curr_norm, path)) = queue.pop_front() {
            if !visited.insert(curr_norm.clone()) {
                continue;
            }

            if let Some(task) = existing_tasks.iter().find(|t| {
                t.code.as_str().eq_ignore_ascii_case(&curr_norm)
                    || crate::flow::FlowEngine::normalize_code(t.code.as_str())
                        .eq_ignore_ascii_case(&curr_norm)
            }) {
                for next_dep in &task.blocked_by {
                    let next_trimmed = next_dep.trim();
                    if next_trimmed.is_empty() {
                        continue;
                    }
                    if Self::is_task_dependency_satisfied(next_trimmed, existing_tasks, active_dir)
                    {
                        continue;
                    }

                    let next_norm = crate::flow::FlowEngine::normalize_code(next_trimmed);
                    if next_norm.eq_ignore_ascii_case(&new_norm) {
                        let mut cycle = path.clone();
                        cycle.push(new_code.to_string());
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: active_dir.map(Path::to_path_buf).unwrap_or_default(),
                            reason: format!("Dependency cycle detected: {}", cycle.join(" -> ")),
                        });
                    }

                    if !visited.contains(&next_norm) {
                        let mut next_path = path.clone();
                        next_path.push(next_norm.clone());
                        queue.push_back((next_norm, next_path));
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    fn sample_entry(code: &str, status: TaskStatus) -> TaskEntry {
        TaskEntry {
            code: TaskCode::new(code).unwrap(),
            slug: format!("slug-{}", code.to_lowercase()),
            title: format!("Title {}", code),
            status,
            priority: "HIGH".to_string(),
            created: "2026-11-07T00:00:00Z".to_string(),
            last_updated: "2026-11-07T00:00:00Z".to_string(),
            description: Some(format!("Description for {}", code)),
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: Vec::new(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        }
    }

    #[test]
    fn test_list_pending_flow_codes_filtering() {
        let json = r#"[
            {
                "code": "T1",
                "slug": "task-1",
                "title": "Title 1",
                "status": "COMPLETED",
                "priority": "HIGH",
                "created": "2026-01-01T00:00:00Z",
                "last_updated": "2026-01-01T00:00:00Z"
            },
            {
                "code": "T2",
                "slug": "task-2",
                "title": "Title 2",
                "status": "TASK_CREATED",
                "priority": "HIGH",
                "created": "2026-01-01T00:00:00Z",
                "last_updated": "2026-01-01T00:00:00Z"
            },
            {
                "code": "T3",
                "slug": "task-3",
                "title": "Title 3",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-01-01T00:00:00Z",
                "last_updated": "2026-01-01T00:00:00Z"
            },
            {
                "code": "T4",
                "slug": "task-4",
                "title": "Title 4",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-01-01T00:00:00Z",
                "last_updated": "2026-01-01T00:00:00Z",
                "userInput": "TIMED_OUT"
            }
        ]"#;

        let tasks: Vec<TaskEntry> = serde_json::from_str(json).unwrap();
        let pending = TaskQueue::list_pending_flow_codes(&tasks);
        // T3 is active pending, so T4 (TIMED_OUT) is deferred
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].as_str(), "T3");
    }

    #[test]
    fn test_conflict_detection_re_evaluates_without_losing_interleaved_update() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");

        let initial = vec![
            sample_entry("T1", TaskStatus::Pending),
            sample_entry("T2", TaskStatus::Pending),
        ];
        TaskQueue::save_index(&index_path, &initial).unwrap();

        let mut evaluations = 0u32;
        let t2 = TaskCode::new("T2").unwrap();

        // Simulate Writer B reading [T1: Pending, T2: Pending], then Writer A
        // modifying index.json on disk (completing T1) before Writer B publishes T2.
        let updated = TaskQueue::update_index_with_hook(
            &index_path,
            DEFAULT_LOCK_TIMEOUT,
            |tasks| {
                evaluations += 1;
                Ok(TaskQueue::sync_task_completion(
                    tasks,
                    &t2,
                    Some("commit-t2".to_string()),
                    "2026-11-07T02:00:00Z",
                ))
            },
            |attempt| {
                if attempt == 1 {
                    let (_, mut interleaved) = TaskQueue::read_snapshot(&index_path)?;
                    let t1 = TaskCode::new("T1").unwrap();
                    TaskQueue::sync_task_completion(
                        &mut interleaved,
                        &t1,
                        Some("commit-t1".to_string()),
                        "2026-11-07T01:00:00Z",
                    );
                    TaskQueue::publish_atomic(&index_path, &interleaved)?;
                }
                Ok(())
            },
        )
        .unwrap();

        assert!(updated);
        assert_eq!(evaluations, 2, "must re-evaluate mutation on conflict");

        let final_tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(final_tasks.len(), 2);
        assert_eq!(final_tasks[0].code.as_str(), "T1");
        assert_eq!(final_tasks[0].status.lifecycle(), TaskStatus::Completed);
        assert_eq!(final_tasks[0].commit.as_deref(), Some("commit-t1"));
        assert_eq!(final_tasks[1].code.as_str(), "T2");
        assert_eq!(final_tasks[1].status.lifecycle(), TaskStatus::Completed);
        assert_eq!(final_tasks[1].commit.as_deref(), Some("commit-t2"));
    }

    #[test]
    fn test_concurrent_task_completion_and_insertion_retain_all_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = Arc::new(tmp.path().join("index.json"));

        let initial = vec![
            sample_entry("T1", TaskStatus::Pending),
            sample_entry("T2", TaskStatus::Pending),
        ];
        TaskQueue::save_index(&index_path, &initial).unwrap();

        let barrier = Arc::new(Barrier::new(3));

        let p1 = Arc::clone(&index_path);
        let b1 = Arc::clone(&barrier);
        let h1 = std::thread::spawn(move || {
            b1.wait();
            let code = TaskCode::new("T1").unwrap();
            TaskQueue::complete_task(
                &p1,
                &code,
                Some("sha-1".to_string()),
                "2026-11-07T01:00:00Z",
                None,
            )
            .unwrap()
        });

        let p2 = Arc::clone(&index_path);
        let b2 = Arc::clone(&barrier);
        let h2 = std::thread::spawn(move || {
            b2.wait();
            let code = TaskCode::new("T2").unwrap();
            TaskQueue::complete_task(
                &p2,
                &code,
                Some("sha-2".to_string()),
                "2026-11-07T02:00:00Z",
                None,
            )
            .unwrap()
        });

        let p3 = Arc::clone(&index_path);
        let b3 = Arc::clone(&barrier);
        let h3 = std::thread::spawn(move || {
            b3.wait();
            let t3 = sample_entry("T3", TaskStatus::Pending);
            TaskQueue::upsert_task(&p3, t3).unwrap();
        });

        assert!(h1.join().unwrap());
        assert!(h2.join().unwrap());
        h3.join().unwrap();

        let reloaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(reloaded.len(), 3);
        let t1 = reloaded.iter().find(|t| t.code.as_str() == "T1").unwrap();
        let t2 = reloaded.iter().find(|t| t.code.as_str() == "T2").unwrap();
        let t3 = reloaded.iter().find(|t| t.code.as_str() == "T3").unwrap();
        assert_eq!(t1.status.lifecycle(), TaskStatus::Completed);
        assert_eq!(t1.commit.as_deref(), Some("sha-1"));
        assert_eq!(t2.status.lifecycle(), TaskStatus::Completed);
        assert_eq!(t2.commit.as_deref(), Some("sha-2"));
        assert_eq!(t3.status.lifecycle(), TaskStatus::Pending);
        assert_eq!(t3.description.as_deref(), Some("Description for T3"));
    }

    #[test]
    fn test_failed_publication_leaves_previous_index_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");

        let initial = vec![sample_entry("T1", TaskStatus::Pending)];
        TaskQueue::save_index(&index_path, &initial).unwrap();
        let before_bytes = fs::read(&index_path).unwrap();

        // Simulate a failure right before publication completes
        let res: Result<()> = TaskQueue::update_index_with_hook(
            &index_path,
            DEFAULT_LOCK_TIMEOUT,
            |tasks| {
                let code = TaskCode::new("T1").unwrap();
                TaskQueue::sync_task_completion(tasks, &code, None, "2026-11-07T03:00:00Z");
                Ok(())
            },
            |_attempt| {
                Err(OrchestratorError::Io {
                    context: "simulated disk write failure".to_string(),
                    source: std::io::Error::new(ErrorKind::PermissionDenied, "disk full"),
                })
            },
        );
        assert!(res.is_err());

        let after_bytes = fs::read(&index_path).unwrap();
        assert_eq!(before_bytes, after_bytes);
        let reloaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(reloaded[0].status.lifecycle(), TaskStatus::Pending);
    }

    #[test]
    fn test_lock_timeout_returns_actionable_error() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        TaskQueue::save_index(&index_path, &[sample_entry("T1", TaskStatus::Pending)]).unwrap();

        // Hold lock explicitly
        let _held = IndexLockGuard::acquire(&index_path, Duration::from_millis(50)).unwrap();

        let err = TaskQueue::update_index_with_hook(
            &index_path,
            Duration::from_millis(25),
            |_tasks| Ok(()),
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(matches!(err, OrchestratorError::IndexLockTimeout { .. }));
    }

    #[test]
    fn test_load_index_rejects_invalid_task_code() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        let malformed_json = r#"[
            {
                "code": "",
                "slug": "empty-code",
                "title": "Empty Code Task",
                "status": "PENDING",
                "priority": "HIGH",
                "created": "2026-11-08T00:00:00Z",
                "last_updated": "2026-11-08T00:00:00Z"
            }
        ]"#;
        fs::write(&index_path, malformed_json).unwrap();

        let err = TaskQueue::load_index(&index_path).unwrap_err();
        assert!(
            matches!(err, OrchestratorError::JsonParse { .. }),
            "Expected JsonParse error on empty task code, got {:?}",
            err
        );
    }

    #[test]
    fn test_update_user_input_status() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        let task_code = TaskCode::new("T1").unwrap();
        TaskQueue::save_index(&index_path, &[sample_entry("T1", TaskStatus::Pending)]).unwrap();

        // 1. Set to REQUIRED
        TaskQueue::update_user_input_status(&index_path, &task_code, Some("REQUIRED")).unwrap();
        let tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(tasks[0].user_input.as_deref(), Some("REQUIRED"));

        // 2. Set to TIMED_OUT
        TaskQueue::update_user_input_status(&index_path, &task_code, Some("TIMED_OUT")).unwrap();
        let tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(tasks[0].user_input.as_deref(), Some("TIMED_OUT"));

        // 3. Clear user input
        TaskQueue::update_user_input_status(&index_path, &task_code, None).unwrap();
        let tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(tasks[0].user_input, None);
    }

    #[test]
    fn test_next_task_code_calculation() {
        // 1. Empty entries
        assert_eq!(
            TaskQueue::next_task_code_from_entries(&[])
                .unwrap()
                .as_str(),
            "T1"
        );

        // 2. Entries with gaps
        let entries = vec![
            sample_entry("T1", TaskStatus::Completed),
            sample_entry("T5", TaskStatus::Pending),
            sample_entry("T2", TaskStatus::Completed),
        ];
        assert_eq!(
            TaskQueue::next_task_code_from_entries(&entries)
                .unwrap()
                .as_str(),
            "T6"
        );

        // 3. From index file
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T1"
        );

        TaskQueue::save_index(&index_path, &entries).unwrap();
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T6"
        );
    }

    #[test]
    fn test_create_task_atomic_scaffolding() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path();
        let index_path = active_dir.join("index.json");

        let entry = TaskQueue::create_task(
            &index_path,
            active_dir,
            NewTaskParams {
                slug: "my-test-feature",
                title: None, // Test title synthesis
                description: Some("Implement caching in core subsystem"),
                priority: Some("HIGH"),
                now_iso: "2026-11-08T10:00:00Z",
                initial_status: None,
                paused: None,
                blocked_by: None,
                mode: None,
            },
        )
        .unwrap();

        assert_eq!(entry.code.as_str(), "T1");
        assert_eq!(entry.slug, "my-test-feature");
        assert_eq!(entry.title, "My Test Feature");
        assert_eq!(entry.status.lifecycle(), TaskStatus::Pending);

        // Workspace directory scaffolded
        let task_dir = active_dir.join("T1-my-test-feature");
        assert!(task_dir.is_dir());

        // requirement-spec.md scaffolded
        let spec_path = task_dir.join("requirement-spec.md");
        assert!(spec_path.is_file());
        let spec_content = fs::read_to_string(spec_path).unwrap();
        assert!(spec_content.contains("# T1: My Test Feature"));
        assert!(spec_content.contains("Implement caching in core subsystem"));

        // status.log scaffolded
        let status_path = task_dir.join("status.log");
        assert!(status_path.is_file());
        let status_content = fs::read_to_string(status_path).unwrap();
        assert!(status_content.contains("code: T1"));
        assert!(status_content.contains("status: complete"));
        assert!(status_content.contains("requirement:\n  status: pending"));

        // index.json updated
        let loaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].code.as_str(), "T1");

        // Second task gets T2
        let entry2 = TaskQueue::create_task(
            &index_path,
            active_dir,
            NewTaskParams {
                slug: "second-feature",
                title: Some("Explicit Title"),
                description: None,
                priority: None,
                now_iso: "2026-11-08T10:05:00Z",
                initial_status: None,
                paused: None,
                blocked_by: None,
                mode: None,
            },
        )
        .unwrap();

        assert_eq!(entry2.code.as_str(), "T2");
        assert_eq!(entry2.title, "Explicit Title");
        assert!(active_dir.join("T2-second-feature").is_dir());

        let loaded2 = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(loaded2.len(), 2);
    }

    #[test]
    fn test_create_task_with_initial_status_task_created() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path();
        let index_path = active_dir.join("index.json");

        let entry = TaskQueue::create_task(
            &index_path,
            active_dir,
            NewTaskParams {
                slug: "intake-questionnaire-review",
                title: Some("Review Intake Questionnaire"),
                description: Some("Requirements gathering in progress"),
                priority: Some("MEDIUM"),
                now_iso: "2026-11-08T12:00:00Z",
                initial_status: Some(TaskStatus::TaskCreated),
                paused: Some(true),
                blocked_by: None,
                mode: None,
            },
        )
        .unwrap();

        assert_eq!(entry.code.as_str(), "T1");
        assert_eq!(entry.status, TaskStatus::TaskCreated);

        // Verify status.log has status: created
        let status_path = active_dir
            .join("T1-intake-questionnaire-review")
            .join("status.log");
        let status_content = fs::read_to_string(status_path).unwrap();
        assert!(status_content.contains("status: created"));

        // Verify index.json loaded status is TaskCreated
        let loaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(loaded[0].status, TaskStatus::TaskCreated);
    }

    #[test]
    fn test_load_index_defaults_missing_priority_to_high() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");

        let raw_json = r#"[
            {
                "code": "T1",
                "slug": "task-without-priority",
                "title": "Task Without Priority",
                "status": "PENDING",
                "created": "2026-11-09T00:00:00Z",
                "last_updated": "2026-11-09T00:00:00Z"
            },
            {
                "code": "T2",
                "slug": "task-with-null-priority",
                "title": "Task With Null Priority",
                "status": "PENDING",
                "priority": null,
                "created": "2026-11-09T00:00:00Z",
                "last_updated": "2026-11-09T00:00:00Z"
            },
            {
                "code": "T3",
                "slug": "task-with-low-priority",
                "title": "Task With Low Priority",
                "status": "PENDING",
                "priority": "LOW",
                "created": "2026-11-09T00:00:00Z",
                "last_updated": "2026-11-09T00:00:00Z"
            }
        ]"#;
        fs::write(&index_path, raw_json).unwrap();

        let loaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].priority, "HIGH");
        assert_eq!(loaded[1].priority, "HIGH");
        assert_eq!(loaded[2].priority, "LOW");
    }

    #[test]
    fn test_load_index_accepts_blocked_by_mode_paused_and_missing_title() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");

        let raw_json = r#"[
            {
                "code": "T1",
                "slug": "unit-one",
                "status": "PENDING",
                "blocked_by": [],
                "paused": true,
                "mode": "pm"
            },
            {
                "code": "T2",
                "slug": "unit-two",
                "title": "",
                "status": "TASK_STARTED",
                "blocked_by": ["T1"],
                "mode": "interactive"
            }
        ]"#;
        fs::write(&index_path, raw_json).unwrap();

        let loaded = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].title, "unit-one");
        assert!(loaded[0].blocked_by.is_empty());
        assert!(loaded[0].paused);
        assert_eq!(loaded[0].mode.as_deref(), Some("pm"));

        assert_eq!(loaded[1].title, "unit-two");
        assert_eq!(loaded[1].blocked_by, vec!["T1".to_string()]);
        assert!(!loaded[1].paused);
        assert_eq!(loaded[1].mode.as_deref(), Some("interactive"));
    }

    #[test]
    fn test_task_dependency_satisfaction_and_unresolved_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path();

        // Create T1 with COMPLETED status
        let t1 = sample_entry("T1", TaskStatus::Completed);
        // Create T2 with REVIEW_DONE status
        let t2 = sample_entry("T2", TaskStatus::ReviewDone);
        // Create T3 with PENDING status (not satisfied)
        let t3 = sample_entry("T3", TaskStatus::Pending);

        // Create T4 with blocked_by T1, T2 (both satisfied)
        let mut t4 = sample_entry("T4", TaskStatus::Pending);
        t4.blocked_by = vec!["T1".to_string(), "T2".to_string()];

        // Create T5 with blocked_by T3 (unsatisfied)
        let mut t5 = sample_entry("T5", TaskStatus::Pending);
        t5.blocked_by = vec!["T3".to_string()];

        let all_tasks = vec![t1.clone(), t2.clone(), t3.clone(), t4.clone(), t5.clone()];

        assert!(TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));
        assert!(TaskQueue::is_task_dependency_satisfied(
            "T2",
            &all_tasks,
            Some(active_dir)
        ));
        assert!(!TaskQueue::is_task_dependency_satisfied(
            "T3",
            &all_tasks,
            Some(active_dir)
        ));

        assert!(
            TaskQueue::get_unresolved_dependencies(&t4, &all_tasks, Some(active_dir)).is_empty()
        );
        let unres5 = TaskQueue::get_unresolved_dependencies(&t5, &all_tasks, Some(active_dir));
        assert_eq!(unres5, vec!["T3".to_string()]);

        // Test status.log resolution when task entry is PENDING but status.log has review complete
        let t3_dir = active_dir.join("T3-slug-t3");
        fs::create_dir_all(&t3_dir).unwrap();
        fs::write(
            t3_dir.join("status.log"),
            "review:\n  status: complete\n  verdict: pass\n",
        )
        .unwrap();

        assert!(TaskQueue::is_task_dependency_satisfied(
            "T3",
            &all_tasks,
            Some(active_dir)
        ));
        assert!(
            TaskQueue::get_unresolved_dependencies(&t5, &all_tasks, Some(active_dir)).is_empty()
        );
    }

    #[test]
    fn test_t109_require_passing_review_evidence_for_task_dependencies() {
        let temp = tempfile::tempdir().unwrap();
        let active_dir = temp.path();

        let t1_dir = active_dir.join("T1-prerequisite");
        fs::create_dir_all(&t1_dir).unwrap();
        let status_path = t1_dir.join("status.log");

        // Dependent task T2 blocked by T1
        let mut t2 = sample_entry("T2", TaskStatus::Pending);
        t2.blocked_by = vec!["T1".to_string()];

        // Stale index says T1 is ReviewDone or Completed, but disk has status.log
        let mut t1_stale = sample_entry("T1", TaskStatus::ReviewDone);
        let all_tasks = vec![t1_stale.clone(), t2.clone()];

        // 1. Explicit fail verdict -> rejected
        fs::write(
            &status_path,
            "review:\n  status: complete\n  verdict: fail\ncommit:\n  status: pending\n",
        )
        .unwrap();
        assert!(!TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));
        assert_eq!(
            TaskQueue::get_unresolved_dependencies(&t2, &all_tasks, Some(active_dir)),
            vec!["T1".to_string()]
        );

        // 2. Explicit missing verdict -> rejected
        fs::write(
            &status_path,
            "review:\n  status: complete\n  verdict: missing\ncommit:\n  status: pending\n",
        )
        .unwrap();
        assert!(!TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));
        assert_eq!(
            TaskQueue::get_unresolved_dependencies(&t2, &all_tasks, Some(active_dir)),
            vec!["T1".to_string()]
        );

        // 3. Absent verdict (review complete without verdict key) -> rejected
        fs::write(
            &status_path,
            "review:\n  status: complete\ncommit:\n  status: pending\n",
        )
        .unwrap();
        assert!(!TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));
        assert_eq!(
            TaskQueue::get_unresolved_dependencies(&t2, &all_tasks, Some(active_dir)),
            vec!["T1".to_string()]
        );

        // 4. Unknown verdict value -> rejected
        fs::write(
            &status_path,
            "review:\n  status: complete\n  verdict: not_a_real_verdict\ncommit:\n  status: pending\n",
        )
        .unwrap();
        assert!(!TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));

        // 5. Passing verdict on pending review -> rejected
        fs::write(
            &status_path,
            "review:\n  status: pending\n  verdict: pass\ncommit:\n  status: pending\n",
        )
        .unwrap();
        assert!(!TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));

        // 6. Supported pass aliases -> accepted
        for pass_alias in [
            "pass",
            "passed",
            "ok",
            "success",
            "verified",
            "pass_with_warnings",
            "pass_with_notes",
            "true",
        ] {
            fs::write(
                &status_path,
                format!("review:\n  status: complete\n  verdict: {pass_alias}\ncommit:\n  status: pending\n"),
            )
            .unwrap();
            assert!(
                TaskQueue::is_task_dependency_satisfied("T1", &all_tasks, Some(active_dir)),
                "Failed for alias: {}",
                pass_alias
            );
            assert!(
                TaskQueue::get_unresolved_dependencies(&t2, &all_tasks, Some(active_dir))
                    .is_empty(),
                "Failed unresolved check for alias: {}",
                pass_alias
            );
        }

        // 7. Legitimate completed commit -> accepted regardless of review stage status
        fs::write(
            &status_path,
            "review:\n  status: complete\n  verdict: fail\ncommit:\n  status: complete\n  hash: 1234567\n",
        )
        .unwrap();
        assert!(TaskQueue::is_task_dependency_satisfied(
            "T1",
            &all_tasks,
            Some(active_dir)
        ));
        assert!(
            TaskQueue::get_unresolved_dependencies(&t2, &all_tasks, Some(active_dir)).is_empty()
        );

        // 8. Contradictory index vs disk: index says COMPLETED, but disk has review fail and commit pending
        t1_stale.status = TaskStatus::Completed;
        let all_tasks_completed = vec![t1_stale, t2.clone()];
        fs::write(
            &status_path,
            "review:\n  status: complete\n  verdict: fail\ncommit:\n  status: pending\n",
        )
        .unwrap();
        assert!(
            !TaskQueue::is_task_dependency_satisfied("T1", &all_tasks_completed, Some(active_dir)),
            "Failed disk rollback must prevent stale COMPLETED index status from satisfying dependency"
        );
        assert_eq!(
            TaskQueue::get_unresolved_dependencies(&t2, &all_tasks_completed, Some(active_dir)),
            vec!["T1".to_string()]
        );

        // 9. Detached / pure index when no disk status.log exists
        fs::remove_file(&status_path).unwrap();
        assert!(
            TaskQueue::is_task_dependency_satisfied("T1", &all_tasks_completed, Some(active_dir)),
            "Index terminal status must satisfy dependency when no disk status.log exists"
        );
    }

    #[test]
    fn test_t111_handle_task_code_allocation_exhaustion() {
        // 1. Predecessor boundary: T4294967294 allocates T4294967295
        let pred = vec![sample_entry("T4294967294", TaskStatus::Completed)];
        assert_eq!(
            TaskQueue::next_task_code_from_entries(&pred)
                .unwrap()
                .as_str(),
            "T4294967295"
        );

        // 2. Maximum boundary: T4294967295 exhausts range and returns typed error
        let max_entry = vec![sample_entry("T4294967295", TaskStatus::Completed)];
        match TaskQueue::next_task_code_from_entries(&max_entry) {
            Err(OrchestratorError::TaskCodeAllocationExhausted { max_code }) => {
                assert_eq!(max_code, "T4294967295");
            }
            other => panic!("Expected TaskCodeAllocationExhausted, got {:?}", other),
        }

        // 3. Mixed with non-numeric code
        let non_num = vec![
            sample_entry("PROJ-999", TaskStatus::Completed),
            sample_entry("T4294967295", TaskStatus::Pending),
        ];
        assert!(matches!(
            TaskQueue::next_task_code_from_entries(&non_num),
            Err(OrchestratorError::TaskCodeAllocationExhausted { .. })
        ));

        // 4. create_task with exhausted index leaves index unchanged and creates no directory
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path();
        let index_path = active_dir.join("index.json");
        TaskQueue::save_index(&index_path, &max_entry).unwrap();
        let original_bytes = fs::read(&index_path).unwrap();

        let err = TaskQueue::create_task(
            &index_path,
            active_dir,
            NewTaskParams {
                slug: "probe-exhausted",
                title: None,
                description: None,
                priority: None,
                now_iso: "2026-11-20T00:00:00Z",
                initial_status: None,
                paused: None,
                blocked_by: None,
                mode: None,
            },
        )
        .unwrap_err();

        assert!(matches!(
            err,
            OrchestratorError::TaskCodeAllocationExhausted { .. }
        ));

        // Index remains byte-for-byte identical
        let current_bytes = fs::read(&index_path).unwrap();
        assert_eq!(original_bytes, current_bytes);

        // No workspace directories created
        let entries: Vec<_> = fs::read_dir(active_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(entries.len(), 1); // only index.json
        assert_eq!(entries[0].file_name(), "index.json");
    }

    #[test]
    fn test_t113_reject_multi_task_dependency_cycles() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path();
        let index_path = active_dir.join("index.json");

        fn make_params<'a>(slug: &'a str, blocked_by: Option<Vec<String>>) -> NewTaskParams<'a> {
            NewTaskParams {
                slug,
                title: None,
                description: None,
                priority: None,
                now_iso: "2026-11-20T00:00:00Z",
                initial_status: None,
                paused: None,
                blocked_by,
                mode: None,
            }
        }

        // 1. Create T1 with forward reference to T2 -> allowed
        let t1 = TaskQueue::create_task(
            &index_path,
            active_dir,
            make_params("first", Some(vec!["T2".to_string()])),
        )
        .unwrap();
        assert_eq!(t1.code.as_str(), "T1");

        let index_snapshot = fs::read(&index_path).unwrap();

        // 2. Create T2 with prerequisite T1 -> closes mutual cycle T2 -> T1 -> T2!
        let err = TaskQueue::create_task(
            &index_path,
            active_dir,
            make_params("second", Some(vec!["T1".to_string()])),
        )
        .unwrap_err();

        match err {
            OrchestratorError::TaskInputInvalid { reason, .. } => {
                assert!(
                    reason.contains("Dependency cycle detected: T2 -> T1 -> T2"),
                    "Expected mutual cycle error, got: {reason}"
                );
            }
            other => panic!("Expected TaskInputInvalid, got {:?}", other),
        }

        // Index remains unchanged
        assert_eq!(fs::read(&index_path).unwrap(), index_snapshot);
        // T2 directory must not exist
        assert!(!active_dir.join("T2-second").exists());

        // 3. Normalized variant (lowercase "t1") also rejected
        let err_norm = TaskQueue::create_task(
            &index_path,
            active_dir,
            make_params("second", Some(vec!["t1".to_string()])),
        )
        .unwrap_err();
        assert!(matches!(
            err_norm,
            OrchestratorError::TaskInputInvalid { .. }
        ));

        // 4. Create T2 depending on independent T3 (acyclic forward reference) -> succeeds
        let t2 = TaskQueue::create_task(
            &index_path,
            active_dir,
            make_params("second", Some(vec!["T3".to_string()])),
        )
        .unwrap();
        assert_eq!(t2.code.as_str(), "T2");

        // Now we have: T1 -> T2 -> T3
        // 5. Creating T3 depending on T1 closes 3-task cycle T3 -> T1 -> T2 -> T3!
        let err3 = TaskQueue::create_task(
            &index_path,
            active_dir,
            make_params("third", Some(vec!["T1".to_string()])),
        )
        .unwrap_err();

        match err3 {
            OrchestratorError::TaskInputInvalid { reason, .. } => {
                assert!(
                    reason.contains("Dependency cycle detected: T3 -> T1 -> T2 -> T3"),
                    "Expected 3-node cycle error, got: {reason}"
                );
            }
            other => panic!("Expected TaskInputInvalid, got {:?}", other),
        }

        // 6. Satisfied prerequisite does not form a blocking cycle
        // If T1 status.log has review complete with pass, T1 is satisfied
        let t1_dir = active_dir.join("T1-first");
        fs::write(
            t1_dir.join("status.log"),
            "review:\n  status: complete\n  verdict: pass\n",
        )
        .unwrap();

        // Now creating T3 with prerequisite T1 is accepted because T1 is satisfied!
        let t3 = TaskQueue::create_task(
            &index_path,
            active_dir,
            make_params("third", Some(vec!["T1".to_string()])),
        )
        .unwrap();
        assert_eq!(t3.code.as_str(), "T3");
    }

    #[test]
    fn test_t115_queue_allocation_preserves_recycled_and_sequence_identities() {
        let tmp = tempfile::tempdir().unwrap();
        let active_dir = tmp.path();
        let index_path = active_dir.join("index.json");
        fs::write(&index_path, "[]").unwrap();

        // 1. Initially allocates T1
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T1"
        );

        // 2. Put a recycled workspace into .bin
        let bin_dir = active_dir.join(".bin");
        fs::create_dir_all(bin_dir.join("T5-old-task")).unwrap();

        // Scans .bin -> next is T6
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T6"
        );

        // 3. Put an active workspace directory in active_dir
        fs::create_dir_all(active_dir.join("T10-active-task")).unwrap();

        // Scans active_dir -> next is T11
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T11"
        );

        // 4. Record high-water mark sequence
        TaskQueue::record_high_water_code(active_dir, 42).unwrap();
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T43"
        );

        // 5. Create task advances sequence
        let t = TaskQueue::create_task(
            &index_path,
            active_dir,
            NewTaskParams {
                slug: "new-task",
                title: None,
                description: None,
                priority: None,
                now_iso: "2026-11-20T00:00:00Z",
                initial_status: None,
                paused: None,
                blocked_by: None,
                mode: None,
            },
        )
        .unwrap();
        assert_eq!(t.code.as_str(), "T43");

        // Next code is now T44
        assert_eq!(
            TaskQueue::next_task_code(&index_path).unwrap().as_str(),
            "T44"
        );
    }

    struct FixedLivenessProbe(Liveness);
    impl LivenessProbe for FixedLivenessProbe {
        fn probe(&self, _pid: u32) -> Liveness {
            self.0
        }
    }

    struct SelectiveLivenessProbe {
        dead_pid: u32,
    }
    impl LivenessProbe for SelectiveLivenessProbe {
        fn probe(&self, pid: u32) -> Liveness {
            if pid == self.dead_pid {
                Liveness::Dead
            } else {
                Liveness::Alive
            }
        }
    }

    #[test]
    fn test_t149_stale_same_host_dead_owner_lock_is_recovered() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        TaskQueue::save_index(&index_path, &[sample_entry("T1", TaskStatus::Pending)]).unwrap();

        let lock_path = IndexLockGuard::lock_path_for(&index_path);
        let dead_record = IndexLockRecord {
            pid: 4_242_424,
            hostname: "local-host".to_string(),
            token: "dead-owner-token".to_string(),
        };
        fs::write(&lock_path, serde_json::to_string(&dead_record).unwrap()).unwrap();

        let probe = SelectiveLivenessProbe {
            dead_pid: 4_242_424,
        };
        let mut noop = |_: &Path| {};
        let guard = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(200),
            "local-host",
            &probe,
            &mut noop,
        )
        .expect("must recover dead same-host lock");

        assert_eq!(guard.record.pid, std::process::id());
        assert_eq!(guard.record.hostname, "local-host");
        assert_ne!(guard.record.token, dead_record.token);

        drop(guard);
        assert!(!lock_path.exists());
        assert_eq!(TaskQueue::load_index(&index_path).unwrap().len(), 1);
    }

    #[test]
    fn test_t149_live_foreign_unknown_legacy_and_malformed_locks_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        let lock_path = IndexLockGuard::lock_path_for(&index_path);
        let mut noop = |_: &Path| {};

        // 1. Live same-host owner
        let live_rec = IndexLockRecord {
            pid: 12345,
            hostname: "local-host".to_string(),
            token: "live-tok".to_string(),
        };
        fs::write(&lock_path, serde_json::to_string(&live_rec).unwrap()).unwrap();
        let err = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(20),
            "local-host",
            &FixedLivenessProbe(Liveness::Alive),
            &mut noop,
        )
        .err()
        .expect("live owner must block");
        assert!(err.to_string().contains("live pid 12345"), "got: {err}");
        assert!(lock_path.exists());

        // 2. Foreign-host owner (even if probe says Dead)
        let foreign_rec = IndexLockRecord {
            pid: 99999,
            hostname: "other-host".to_string(),
            token: "foreign-tok".to_string(),
        };
        fs::write(&lock_path, serde_json::to_string(&foreign_rec).unwrap()).unwrap();
        let err = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(20),
            "local-host",
            &FixedLivenessProbe(Liveness::Dead),
            &mut noop,
        )
        .err()
        .expect("foreign host must not be stolen");
        assert!(err.to_string().contains("other-host"), "got: {err}");
        assert!(lock_path.exists());

        // 3. Unknown local host
        fs::write(&lock_path, serde_json::to_string(&live_rec).unwrap()).unwrap();
        let err = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(20),
            "unknown",
            &FixedLivenessProbe(Liveness::Dead),
            &mut noop,
        )
        .err()
        .expect("unknown local host must not recover");
        assert!(err.to_string().contains("unknown"), "got: {err}");
        assert!(lock_path.exists());

        // 4. Uncertain liveness
        let err = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(20),
            "local-host",
            &FixedLivenessProbe(Liveness::Unknown),
            &mut noop,
        )
        .err()
        .expect("unknown liveness must not recover");
        assert!(err.to_string().contains("uncertain liveness"), "got: {err}");
        assert!(lock_path.exists());

        // 5. Legacy PID-only record
        fs::write(&lock_path, "pid=99999\n").unwrap();
        let err = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(20),
            "local-host",
            &FixedLivenessProbe(Liveness::Dead),
            &mut noop,
        )
        .err()
        .expect("legacy PID-only lock must be preserved conservatively");
        let msg = err.to_string();
        assert!(msg.contains("legacy PID-only lock"), "got: {msg}");
        assert!(msg.contains("99999"), "got: {msg}");
        assert!(lock_path.exists());

        // 6. Malformed / empty / truncated / pid=0 records
        for body in [
            "",
            "not json",
            "{\"pid\":",
            "{\"pid\":0,\"hostname\":\"local-host\",\"token\":\"t\"}",
        ] {
            fs::write(&lock_path, body).unwrap();
            let err = IndexLockGuard::acquire_with_env(
                &index_path,
                Duration::from_millis(20),
                "local-host",
                &FixedLivenessProbe(Liveness::Dead),
                &mut noop,
            )
            .err()
            .expect("malformed lock must not be stolen");
            assert!(
                err.to_string().contains("malformed lock record"),
                "body={body:?}, got: {err}"
            );
            assert!(lock_path.exists());
        }
    }

    #[test]
    fn test_t149_drop_token_check_preserves_successor_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        let lock_path = IndexLockGuard::lock_path_for(&index_path);

        let guard = IndexLockGuard::acquire(&index_path, Duration::from_millis(100)).unwrap();

        // Simulate external removal and replacement by a successor writer
        fs::remove_file(&lock_path).unwrap();
        let successor = IndexLockRecord {
            pid: 55555,
            hostname: "successor-host".to_string(),
            token: "successor-token".to_string(),
        };
        let successor_json = serde_json::to_string(&successor).unwrap();
        fs::write(&lock_path, &successor_json).unwrap();

        drop(guard);

        assert!(
            lock_path.exists(),
            "drop must not remove successor lock with different token"
        );
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), successor_json);
    }

    #[test]
    fn test_t149_cooperating_legacy_writer_retains_lock_during_recovery() {
        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        let lock_path = IndexLockGuard::lock_path_for(&index_path);

        let dead_record = IndexLockRecord {
            pid: 4_242_424,
            hostname: "local-host".to_string(),
            token: "dead-token".to_string(),
        };
        fs::write(&lock_path, serde_json::to_string(&dead_record).unwrap()).unwrap();

        // Simulate an older writer (without advisory fence) acquiring the vacant lockfile
        // immediately after the recoverer removes the abandoned lock.
        let mut legacy_racer = |path: &Path| {
            let _ = fs::write(path, "pid=88888\n");
        };
        let err = IndexLockGuard::acquire_with_env(
            &index_path,
            Duration::from_millis(30),
            "local-host",
            &FixedLivenessProbe(Liveness::Dead),
            &mut legacy_racer,
        )
        .err()
        .expect("recoverer must yield to legacy writer that acquired vacant lock");

        let msg = err.to_string();
        assert!(
            msg.contains("legacy PID-only lock") || msg.contains("another writer"),
            "unexpected diagnostic: {msg}"
        );
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), "pid=88888\n");
    }

    #[test]
    fn test_t149_concurrent_in_process_recoverers_serialize_safely() {
        use std::sync::{Arc, Barrier};

        let tmp = tempfile::tempdir().unwrap();
        let index_path = tmp.path().join("index.json");
        TaskQueue::save_index(&index_path, &[sample_entry("T1", TaskStatus::Pending)]).unwrap();

        let lock_path = IndexLockGuard::lock_path_for(&index_path);
        let dead_record = IndexLockRecord {
            pid: 4_242_424,
            hostname: cached_local_hostname().to_string(),
            token: "dead-race-token".to_string(),
        };
        fs::write(&lock_path, serde_json::to_string(&dead_record).unwrap()).unwrap();

        let worker_count = 6usize;
        let barrier = Arc::new(Barrier::new(worker_count));
        std::thread::scope(|s| {
            for i in 2..=(worker_count + 1) {
                let idx = index_path.clone();
                let b = Arc::clone(&barrier);
                s.spawn(move || {
                    b.wait();
                    TaskQueue::update_index(&idx, |tasks| {
                        tasks.push(sample_entry(&format!("T{i}"), TaskStatus::Pending));
                        Ok(())
                    })
                    .expect("worker update must succeed after recovery");
                });
            }
        });

        assert!(!lock_path.exists());
        let final_tasks = TaskQueue::load_index(&index_path).unwrap();
        assert_eq!(final_tasks.len(), worker_count + 1);
    }

    #[test]
    fn test_t295_index_json_preserves_utf8_em_dash() {
        let dir = tempfile::tempdir().unwrap();
        let index_path = dir.path().join("index.json");
        let mut entry = sample_entry("T295", TaskStatus::Pending);
        entry.title = "Preserve UTF-8 — em-dash intact".to_string();
        entry.description = Some("Ensure em-dash — is never escaped as unicode".to_string());
        TaskQueue::save_index(&index_path, &[entry]).unwrap();

        let raw = std::fs::read_to_string(&index_path).unwrap();
        assert!(raw.contains("Preserve UTF-8 — em-dash intact"), "{raw}");
        assert!(
            !raw.contains("\\u2014"),
            "index.json must not escape em-dash: {raw}"
        );
    }

    #[test]
    fn test_load_index_recovers_invalid_status_from_status_log_and_initial_default() {
        let dir = tempfile::tempdir().unwrap();
        let active_dir = dir.path();
        let index_path = active_dir.join("index.json");

        // T1 has an invalid status in index.json but status.log shows review: complete (pass)
        let t1_dir = active_dir.join("T1-from-log");
        std::fs::create_dir_all(&t1_dir).unwrap();
        std::fs::write(
            t1_dir.join("status.log"),
            "requirement:\n  status: complete\nreview:\n  status: complete\n  verdict: pass\n",
        )
        .unwrap();

        // T2 has an invalid status in index.json and NO status.log -> resets to TASK_CREATED + paused
        // T3 has a valid status -> preserved untouched
        let raw_json = serde_json::json!([
            {
                "code": "T1",
                "slug": "from-log",
                "title": "Recover From Log",
                "status": "BOGUS_AGENT_STATUS",
                "priority": "HIGH",
                "paused": false
            },
            {
                "code": "T2",
                "slug": "no-log",
                "title": "Fallback Initial",
                "status": "TOTALLY_UNKNOWN",
                "priority": "MEDIUM",
                "paused": false
            },
            {
                "code": "T3",
                "slug": "valid-card",
                "title": "Valid Card",
                "status": "IMPLEMENT_IN_PROGRESS",
                "priority": "LOW",
                "paused": false
            }
        ]);
        std::fs::write(
            &index_path,
            serde_json::to_string_pretty(&raw_json).unwrap(),
        )
        .unwrap();

        let loaded = TaskQueue::load_index(&index_path).expect("load_index should recover");
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].status, TaskStatus::ReviewDone);
        assert_eq!(loaded[1].status, TaskStatus::TaskCreated);
        assert!(loaded[1].paused);
        assert_eq!(loaded[2].status, TaskStatus::ImplementInProgress);
    }
}
