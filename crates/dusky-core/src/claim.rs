//! Per-task execution ownership (T21).
//!
//! A task is claimed by exclusively creating `<task-dir>/.execution.lock`
//! (`O_CREAT | O_EXCL`). The claim records the owner's pid, host and start time. It is
//! released by [`TaskClaim`]'s `Drop`, which only removes the file when the on-disk token
//! still matches its own.
//!
//! A claim is recovered automatically only when it names this host and a pid that is
//! demonstrably not running. Live, foreign-host, unreadable or partially written claims are
//! never stolen: the caller receives [`ClaimOutcome::Busy`]. Acquisition never waits, and it
//! never touches the index lock, so the lock order is always claim first, index second.
//!
//! A reused pid makes a dead owner look alive. That fails safe (a false busy, never a double
//! run). Network filesystems with weak `O_EXCL` semantics are unsupported.

use crate::error::{OrchestratorError, Result};
use crate::traits::Clock;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CLAIM_FILE_NAME: &str = ".execution.lock";
pub const RECOVERY_FILE_NAME: &str = ".execution.lock.recover";

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EntryPoint {
    Inbox,
    Task,
    Flow,
    Adhoc,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaimRecord {
    pub pid: u32,
    pub hostname: String,
    pub started_at: String,
    pub token: String,
    pub entry_point: EntryPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Alive,
    Dead,
    Unknown,
}

/// Decides whether a process id is running; injectable so tests need not spawn processes.
pub trait LivenessProbe {
    fn probe(&self, pid: u32) -> Liveness;
}

/// Unix `kill -0` probe. Any ambiguous outcome is reported as `Unknown` (treated as alive).
pub struct KillProbe;

impl LivenessProbe for KillProbe {
    fn probe(&self, pid: u32) -> Liveness {
        if !cfg!(unix) || pid <= 1 {
            return Liveness::Unknown;
        }
        let out = match Command::new("kill").arg("-0").arg(pid.to_string()).output() {
            Ok(o) => o,
            Err(_) => return Liveness::Unknown,
        };
        if out.status.success() {
            return Liveness::Alive;
        }
        let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
        if stderr.contains("no such process") {
            Liveness::Dead
        } else if stderr.contains("not permitted") {
            Liveness::Alive
        } else {
            Liveness::Unknown
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyReason {
    Live,
    ForeignHost,
    Unreadable,
    RecoveryInProgress,
    UnknownLiveness,
}

#[derive(Debug, Clone)]
pub struct BusyInfo {
    pub path: PathBuf,
    pub owner: Option<ClaimRecord>,
    pub reason: BusyReason,
}

impl BusyInfo {
    /// One-line description of the owner for logs and errors.
    pub fn describe_owner(&self) -> String {
        match (&self.owner, self.reason) {
            (Some(o), _) => format!(
                "owned by pid {} on {} since {}",
                o.pid, o.hostname, o.started_at
            ),
            (None, BusyReason::RecoveryInProgress) => {
                "another worker is recovering a stale claim".to_string()
            }
            (None, _) => "owner unknown (claim file empty or unreadable)".to_string(),
        }
    }

    pub fn remedy(&self) -> String {
        match &self.owner {
            Some(o) => format!(
                "remove {} only after confirming pid {} is not running",
                self.path.display(),
                o.pid
            ),
            None => format!(
                "remove {} only after confirming no worker is running this task",
                self.path.display()
            ),
        }
    }
}

pub enum ClaimOutcome {
    Acquired(TaskClaim),
    Busy(BusyInfo),
}

impl ClaimOutcome {
    pub fn into_result(self, task: &str) -> Result<TaskClaim> {
        match self {
            ClaimOutcome::Acquired(c) => Ok(c),
            ClaimOutcome::Busy(info) => Err(info.into_error(task)),
        }
    }
}

impl BusyInfo {
    pub fn into_error(self, task: &str) -> OrchestratorError {
        OrchestratorError::TaskBusy {
            task: task.to_string(),
            owner: self.describe_owner(),
            remedy: self.remedy(),
            path: self.path,
        }
    }
}

/// Owner of `<dir>/.execution.lock`; removes it on drop if the token still matches.
#[derive(Debug)]
pub struct TaskClaim {
    path: PathBuf,
    record: ClaimRecord,
    recovered: Option<ClaimRecord>,
}

impl TaskClaim {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self) -> &ClaimRecord {
        &self.record
    }

    /// The dead owner's record when this claim was obtained by stale recovery.
    pub fn recovered_from(&self) -> Option<&ClaimRecord> {
        self.recovered.as_ref()
    }

    /// Releases the claim now, reporting a removal failure.
    pub fn release(self) -> Result<()> {
        let res = self.remove_if_owned();
        std::mem::forget(self);
        res
    }

    fn remove_if_owned(&self) -> Result<()> {
        match read_record(&self.path) {
            ReadResult::Record(r) if r.token == self.record.token => fs::remove_file(&self.path)
                .or_else(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
                .map_err(|e| OrchestratorError::Io {
                    context: format!("releasing task claim {}", self.path.display()),
                    source: e,
                }),
            _ => Ok(()),
        }
    }
}

impl Drop for TaskClaim {
    fn drop(&mut self) {
        let _ = self.remove_if_owned();
    }
}

enum ReadResult {
    Record(ClaimRecord),
    Unreadable,
    Missing,
}

fn read_record(path: &Path) -> ReadResult {
    match fs::read_to_string(path) {
        Ok(s) => match serde_json::from_str::<ClaimRecord>(&s) {
            Ok(r) => ReadResult::Record(r),
            Err(_) => ReadResult::Unreadable,
        },
        Err(e) if e.kind() == ErrorKind::NotFound => ReadResult::Missing,
        Err(_) => ReadResult::Unreadable,
    }
}

pub fn local_hostname() -> String {
    if let Ok(out) = Command::new("hostname").output() {
        if out.status.success() {
            let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !h.is_empty() {
                return h;
            }
        }
    }
    match std::env::var("HOSTNAME") {
        Ok(h) if !h.trim().is_empty() => h.trim().to_string(),
        _ => "unknown".to_string(),
    }
}

fn new_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{}-{:x}", nanos, std::process::id(), seq)
}

fn io_err(context: String, source: std::io::Error) -> OrchestratorError {
    OrchestratorError::Io { context, source }
}

/// Exclusively creates a file (mode 0600 on Unix).
fn create_exclusive(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn write_claim(path: &Path, record: &ClaimRecord) -> Result<()> {
    let mut file = create_exclusive(path)
        .map_err(|e| io_err(format!("creating task claim {}", path.display()), e))?;
    let body = serde_json::to_string(record).map_err(|e| OrchestratorError::JsonParse {
        context: format!("serialising task claim {}", path.display()),
        source: e,
    })?;
    let res = file
        .write_all(body.as_bytes())
        .and_then(|_| file.flush())
        .map_err(|e| io_err(format!("writing task claim {}", path.display()), e));
    if res.is_err() {
        let _ = fs::remove_file(path);
    }
    res
}

/// Removes the recovery mutex when dropped.
struct RecoveryMutex(PathBuf);

impl Drop for RecoveryMutex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Attempts to claim the task whose work directory is `dir`, using the real liveness probe.
pub fn acquire(dir: &Path, entry_point: EntryPoint, clock: &dyn Clock) -> Result<ClaimOutcome> {
    acquire_with_probe(dir, entry_point, clock, &KillProbe)
}

/// Single, non-waiting claim attempt. `Err` is reserved for I/O faults; contention is
/// `Ok(ClaimOutcome::Busy)`. The directory must already exist; it is never created here.
pub fn acquire_with_probe(
    dir: &Path,
    entry_point: EntryPoint,
    clock: &dyn Clock,
    probe: &dyn LivenessProbe,
) -> Result<ClaimOutcome> {
    if !dir.is_dir() {
        return Err(io_err(
            format!("claiming task in {}", dir.display()),
            std::io::Error::new(ErrorKind::NotFound, "task directory does not exist"),
        ));
    }
    let path = dir.join(CLAIM_FILE_NAME);
    let host = local_hostname();
    let record = ClaimRecord {
        pid: std::process::id(),
        hostname: host.clone(),
        started_at: clock.now_iso8601(),
        token: new_token(),
        entry_point,
    };

    match create_exclusive(&path) {
        Ok(mut file) => {
            let body =
                serde_json::to_string(&record).map_err(|e| OrchestratorError::JsonParse {
                    context: format!("serialising task claim {}", path.display()),
                    source: e,
                })?;
            if let Err(e) = file.write_all(body.as_bytes()).and_then(|_| file.flush()) {
                let _ = fs::remove_file(&path);
                return Err(io_err(format!("writing task claim {}", path.display()), e));
            }
            return Ok(ClaimOutcome::Acquired(TaskClaim {
                path,
                record,
                recovered: None,
            }));
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(io_err(format!("creating task claim {}", path.display()), e)),
    }

    let existing = match read_record(&path) {
        ReadResult::Record(r) => r,
        ReadResult::Unreadable => {
            return Ok(busy(path, None, BusyReason::Unreadable));
        }
        // Released between our create attempt and the read: report busy rather than loop.
        ReadResult::Missing => return Ok(busy(path, None, BusyReason::Live)),
    };

    if existing.hostname != host || host == "unknown" {
        return Ok(busy(path, Some(existing), BusyReason::ForeignHost));
    }
    match probe.probe(existing.pid) {
        Liveness::Dead => recover(dir, path, existing, record, probe),
        Liveness::Alive => Ok(busy(path, Some(existing), BusyReason::Live)),
        Liveness::Unknown => Ok(busy(path, Some(existing), BusyReason::UnknownLiveness)),
    }
}

fn busy(path: PathBuf, owner: Option<ClaimRecord>, reason: BusyReason) -> ClaimOutcome {
    ClaimOutcome::Busy(BusyInfo {
        path,
        owner,
        reason,
    })
}

/// Replaces a dead owner's claim. A second exclusive file serialises recoverers, and the
/// claim is re-validated under it so a successor's live claim is never removed.
fn recover(
    dir: &Path,
    path: PathBuf,
    observed: ClaimRecord,
    record: ClaimRecord,
    probe: &dyn LivenessProbe,
) -> Result<ClaimOutcome> {
    let recover_path = dir.join(RECOVERY_FILE_NAME);
    match create_exclusive(&recover_path) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            return Ok(busy(
                recover_path,
                Some(observed),
                BusyReason::RecoveryInProgress,
            ));
        }
        Err(e) => {
            return Err(io_err(
                format!("creating recovery mutex {}", recover_path.display()),
                e,
            ))
        }
    }
    let _mutex = RecoveryMutex(recover_path);

    match read_record(&path) {
        ReadResult::Record(current)
            if current.token == observed.token && probe.probe(current.pid) == Liveness::Dead =>
        {
            fs::remove_file(&path)
                .map_err(|e| io_err(format!("removing stale claim {}", path.display()), e))?;
        }
        ReadResult::Missing => {}
        ReadResult::Record(current) => {
            return Ok(busy(path, Some(current), BusyReason::Live));
        }
        ReadResult::Unreadable => return Ok(busy(path, None, BusyReason::Unreadable)),
    }

    match write_claim(&path, &record) {
        Ok(()) => Ok(ClaimOutcome::Acquired(TaskClaim {
            path,
            record,
            recovered: Some(observed),
        })),
        Err(OrchestratorError::Io { source, .. }) if source.kind() == ErrorKind::AlreadyExists => {
            Ok(busy(path, None, BusyReason::Live))
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::FixedClock;
    use std::sync::{Arc, Barrier};

    const DEAD_PID: u32 = 4_242_424;

    struct FakeProbe;
    impl LivenessProbe for FakeProbe {
        fn probe(&self, pid: u32) -> Liveness {
            if pid == DEAD_PID {
                Liveness::Dead
            } else {
                Liveness::Alive
            }
        }
    }

    fn clock() -> FixedClock {
        FixedClock::new("2026-11-07T00:00:00Z")
    }

    fn write_foreign(dir: &Path, pid: u32, host: &str) -> ClaimRecord {
        let rec = ClaimRecord {
            pid,
            hostname: host.to_string(),
            started_at: "2026-01-01T00:00:00Z".to_string(),
            token: "old-token".to_string(),
            entry_point: EntryPoint::Inbox,
        };
        fs::write(
            dir.join(CLAIM_FILE_NAME),
            serde_json::to_string(&rec).unwrap(),
        )
        .unwrap();
        rec
    }

    fn acquire_fake(dir: &Path) -> ClaimOutcome {
        acquire_with_probe(dir, EntryPoint::Task, &clock(), &FakeProbe).unwrap()
    }

    #[test]
    fn test_claim_second_acquire_returns_busy_while_first_alive() {
        let tmp = tempfile::tempdir().unwrap();
        let first = match acquire_fake(tmp.path()) {
            ClaimOutcome::Acquired(c) => c,
            ClaimOutcome::Busy(_) => panic!("first acquire must succeed"),
        };
        match acquire_fake(tmp.path()) {
            ClaimOutcome::Busy(info) => {
                assert_eq!(info.reason, BusyReason::Live);
                assert_eq!(info.owner.unwrap().pid, std::process::id());
            }
            ClaimOutcome::Acquired(_) => panic!("second acquire must be busy"),
        }
        drop(first);
        assert!(!tmp.path().join(CLAIM_FILE_NAME).exists());
        assert!(matches!(
            acquire_fake(tmp.path()),
            ClaimOutcome::Acquired(_)
        ));
    }

    #[test]
    fn test_claim_missing_directory_is_error_and_not_created() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("T9-none");
        assert!(acquire(&missing, EntryPoint::Task, &clock()).is_err());
        assert!(!missing.exists());
    }

    #[test]
    fn test_guard_drop_preserves_foreign_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let claim = match acquire_fake(tmp.path()) {
            ClaimOutcome::Acquired(c) => c,
            _ => panic!("expected claim"),
        };
        // Simulate external removal followed by a successor's claim.
        fs::remove_file(claim.path()).unwrap();
        write_foreign(tmp.path(), 77, "elsewhere");
        drop(claim);
        assert!(tmp.path().join(CLAIM_FILE_NAME).exists());
    }

    #[test]
    fn test_claim_release_reports_ok_and_removes_file() {
        let tmp = tempfile::tempdir().unwrap();
        let claim = match acquire_fake(tmp.path()) {
            ClaimOutcome::Acquired(c) => c,
            _ => panic!("expected claim"),
        };
        claim.release().unwrap();
        assert!(!tmp.path().join(CLAIM_FILE_NAME).exists());
    }

    #[test]
    fn test_claim_file_contains_owner_record() {
        let tmp = tempfile::tempdir().unwrap();
        let _claim = acquire_fake(tmp.path());
        let rec: ClaimRecord =
            serde_json::from_str(&fs::read_to_string(tmp.path().join(CLAIM_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(rec.pid, std::process::id());
        assert_eq!(rec.started_at, "2026-11-07T00:00:00Z");
        assert_eq!(rec.entry_point, EntryPoint::Task);
        assert!(!rec.token.is_empty());
    }

    #[test]
    fn test_stale_claim_of_dead_local_pid_is_recovered() {
        let tmp = tempfile::tempdir().unwrap();
        let old = write_foreign(tmp.path(), DEAD_PID, &local_hostname());
        match acquire_fake(tmp.path()) {
            ClaimOutcome::Acquired(c) => {
                assert_eq!(c.recovered_from(), Some(&old));
                assert_eq!(c.record().pid, std::process::id());
            }
            ClaimOutcome::Busy(i) => panic!("expected recovery, got {:?}", i.reason),
        }
        assert!(!tmp.path().join(RECOVERY_FILE_NAME).exists());
    }

    #[test]
    fn test_live_foreign_host_and_unreadable_claims_are_not_stolen() {
        let tmp = tempfile::tempdir().unwrap();

        write_foreign(tmp.path(), std::process::id(), &local_hostname());
        assert!(matches!(
            acquire_fake(tmp.path()),
            ClaimOutcome::Busy(BusyInfo {
                reason: BusyReason::Live,
                ..
            })
        ));

        write_foreign(tmp.path(), DEAD_PID, "some-other-host");
        assert!(matches!(
            acquire_fake(tmp.path()),
            ClaimOutcome::Busy(BusyInfo {
                reason: BusyReason::ForeignHost,
                ..
            })
        ));

        for body in ["", "not json", "{\"pid\":"] {
            fs::write(tmp.path().join(CLAIM_FILE_NAME), body).unwrap();
            match acquire_fake(tmp.path()) {
                ClaimOutcome::Busy(info) => {
                    assert_eq!(info.reason, BusyReason::Unreadable);
                    assert!(info.remedy().contains(CLAIM_FILE_NAME));
                }
                ClaimOutcome::Acquired(_) => panic!("unreadable claim must not be stolen"),
            }
            assert!(tmp.path().join(CLAIM_FILE_NAME).exists());
        }
    }

    #[test]
    fn test_abandoned_recovery_mutex_reports_busy() {
        let tmp = tempfile::tempdir().unwrap();
        write_foreign(tmp.path(), DEAD_PID, &local_hostname());
        fs::write(tmp.path().join(RECOVERY_FILE_NAME), "").unwrap();
        match acquire_fake(tmp.path()) {
            ClaimOutcome::Busy(info) => assert_eq!(info.reason, BusyReason::RecoveryInProgress),
            ClaimOutcome::Acquired(_) => panic!("must not recover while mutex is held"),
        }
    }

    #[test]
    fn test_concurrent_recoverers_yield_exactly_one_winner() {
        for _ in 0..20 {
            let tmp = tempfile::tempdir().unwrap();
            write_foreign(tmp.path(), DEAD_PID, &local_hostname());
            let dir = Arc::new(tmp.path().to_path_buf());
            let barrier = Arc::new(Barrier::new(8));
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let dir = Arc::clone(&dir);
                    let barrier = Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        acquire_fake(&dir)
                    })
                })
                .collect();
            let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            let winners = outcomes
                .iter()
                .filter(|o| matches!(o, ClaimOutcome::Acquired(_)))
                .count();
            assert_eq!(winners, 1);
        }
    }

    #[test]
    fn test_busy_error_names_pid_path_and_remedy() {
        let tmp = tempfile::tempdir().unwrap();
        let _held = acquire_fake(tmp.path());
        let err = match acquire_fake(tmp.path()) {
            ClaimOutcome::Busy(i) => i.into_error("T21"),
            _ => panic!("expected busy"),
        };
        let msg = err.to_string();
        assert!(msg.contains("T21"));
        assert!(msg.contains(&format!("pid {}", std::process::id())));
        assert!(msg.contains(CLAIM_FILE_NAME));
        assert!(msg.contains("only after confirming"));
    }

    #[test]
    fn test_claim_contention_does_not_wait_on_index_lock() {
        use crate::queue::TaskQueue;
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("index.json");
        TaskQueue::save_index(&index, &[]).unwrap();
        let _held = acquire_fake(tmp.path());
        let (tx, rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let index_clone = index.clone();
        // Hold the index lock inside a mutation while claim contention occurs.
        let holder = std::thread::spawn(move || {
            TaskQueue::update_index(&index_clone, |_| {
                tx.send(()).unwrap();
                let _ = release_rx.recv_timeout(std::time::Duration::from_secs(5));
                Ok(())
            })
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let started = std::time::Instant::now();
        assert!(matches!(acquire_fake(tmp.path()), ClaimOutcome::Busy(_)));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        release_tx.send(()).unwrap();
        holder.join().unwrap().unwrap();
    }
}
