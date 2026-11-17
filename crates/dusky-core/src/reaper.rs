//! Ownership-based supervision of web-spawned task runners.
//!
//! Every runner spawned by the web server has exactly one owner that is
//! obliged to collect its exit: the `/start` handler until it calls
//! [`admit_runner`], `admit_runner` itself while it acquires a slot and
//! starts the reaper thread, and finally the reaper thread, which blocks in
//! `wait()` and then performs a guarded slot release. No path drops a child
//! without passing through [`collect_exit`].
//!
//! Invariant (T80 AC-7): intra-instance slot release is driven only by a
//! collected (or provably uncollectable) exit — never by the slot module's
//! `kill(pid, 0)` liveness probe, which reports unreaped zombies as alive.
//! That probe remains the recovery mechanism for slot files left behind by a
//! previous server instance only.
//!
//! Process-wide precondition: nothing else in the server may reap these
//! children. The server must never set `SIGCHLD` to `SIG_IGN` or call
//! `waitpid(-1, ..)`; otherwise [`ExitCollection::AlreadyCollected`] would
//! become the common case rather than a defensive one.

use crate::slot::{ExecutionSlotInfo, SlotDirectoryGuard, SlotError, SlotManager};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

/// Attempts at `wait()` before an exit is declared uncollectable.
pub const WAIT_RETRY_ATTEMPTS: u32 = 5;

/// Pause between failed `wait()` attempts. Worst-case error path:
/// `(WAIT_RETRY_ATTEMPTS - 1) * WAIT_RETRY_BACKOFF` = 200 ms.
pub const WAIT_RETRY_BACKOFF: Duration = Duration::from_millis(50);

/// Minimal process handle abstraction so failure branches are testable
/// without provoking real OS errors. Implemented for `std::process::Child`.
pub trait RunnerProcess: Send + 'static {
    /// Operating system process identifier of the runner.
    fn id(&self) -> u32;
    /// Block until the runner exits and collect its status.
    fn wait(&mut self) -> std::io::Result<ExitStatus>;
    /// Best-effort forced termination of the runner and, on Unix, its
    /// process group (the runner is spawned with `process_group(0)`).
    fn terminate(&mut self);
}

impl RunnerProcess for std::process::Child {
    fn id(&self) -> u32 {
        std::process::Child::id(self)
    }

    fn wait(&mut self) -> std::io::Result<ExitStatus> {
        std::process::Child::wait(self)
    }

    fn terminate(&mut self) {
        #[cfg(unix)]
        {
            extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            const SIGKILL: i32 = 9;
            // SAFETY: the child has not been collected yet, so its PID — and
            // therefore any process group bearing that ID — cannot have been
            // recycled. If the child is not a group leader, no group with this
            // ID can exist and the call fails harmlessly with ESRCH.
            unsafe {
                kill(-(std::process::Child::id(self) as i32), SIGKILL);
            }
        }
        let _ = std::process::Child::kill(self);
    }
}

/// How a runner's exit was (or was not) collected.
#[derive(Debug)]
pub enum ExitCollection {
    /// `wait()` returned the exit status; the PID is fully reaped.
    Exited(ExitStatus),
    /// `wait()` reported ECHILD: no such child remains, so no zombie of ours exists.
    AlreadyCollected,
    /// Non-ECHILD errors persisted for every bounded attempt.
    Uncollectable(std::io::Error),
}

/// Result of the guarded slot release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseOutcome {
    /// The slot file still recorded this run and was removed.
    Released,
    /// The slot file now records a different run; it was left intact.
    Superseded,
    /// No readable slot file remained (e.g. `/delete` already unlinked it).
    AlreadyGone,
}

/// Why admission failed. In every case the child has already been
/// terminated and its exit collected before this value is returned.
#[derive(Debug, thiserror::Error)]
pub enum AdmitError {
    /// Slot acquisition failed after spawn (mapped to HTTP 429).
    #[error("{0}")]
    Slot(#[from] SlotError),
    /// The reaper thread could not be created (mapped to HTTP 500).
    #[error("failed to supervise task runner: {0}")]
    ReaperUnavailable(std::io::Error),
}

#[cfg(unix)]
fn is_echild(err: &std::io::Error) -> bool {
    // ECHILD is 10 on both macOS and Linux.
    err.raw_os_error() == Some(10)
}

#[cfg(not(unix))]
fn is_echild(_err: &std::io::Error) -> bool {
    false
}

/// Collect a runner's exit with bounded retries. Never panics.
///
/// `EINTR` is already retried inside the standard library. ECHILD means the
/// kernel holds no such child of ours, so there is nothing left to reap. Any
/// other error is retried up to [`WAIT_RETRY_ATTEMPTS`] times, sleeping
/// [`WAIT_RETRY_BACKOFF`] between attempts.
pub fn collect_exit<P: RunnerProcess>(child: &mut P) -> ExitCollection {
    let mut attempt = 1;
    loop {
        match child.wait() {
            Ok(status) => return ExitCollection::Exited(status),
            Err(err) if is_echild(&err) => return ExitCollection::AlreadyCollected,
            Err(err) if attempt >= WAIT_RETRY_ATTEMPTS => {
                return ExitCollection::Uncollectable(err);
            }
            Err(_) => {
                attempt += 1;
                std::thread::sleep(WAIT_RETRY_BACKOFF);
            }
        }
    }
}

/// Remove `info`'s slot file only if it still records exactly `info`.
///
/// The whole record (`slot_index`, `task_code`, `pid`, `acquired_at`) must
/// match, so a newer run — even of the same task with a recycled PID — is
/// never cleared. An unparseable file is left to `clean_stale_slots`.
///
/// Caller must hold the execution-control mutex.
pub fn release_if_owned(slots_dir: &Path, info: &ExecutionSlotInfo) -> ReleaseOutcome {
    let _slot_guard = SlotDirectoryGuard::acquire(slots_dir).ok();
    let path = slots_dir.join(format!("slot-{}.lock", info.slot_index));
    match SlotManager::read_slot_file(&path) {
        None => ReleaseOutcome::AlreadyGone,
        Some(current) if current == *info => {
            if let Err(err) = std::fs::remove_file(&path) {
                if err.kind() == std::io::ErrorKind::NotFound {
                    return ReleaseOutcome::AlreadyGone;
                }
                crate::diagnostics::emit(&format!(
                    "dusky: warning: failed to remove slot lock {} for task {} pid={}: {err}",
                    path.display(),
                    info.task_code,
                    info.pid
                ));
            }
            ReleaseOutcome::Released
        }
        Some(_) => ReleaseOutcome::Superseded,
    }
}

/// Acquire a slot for an already-spawned runner and hand it to a reaper
/// thread. On failure the runner is terminated and collected inline.
///
/// # Documented cleanup bound (T80 AC-2)
///
/// After a runner's exit is collected, its slot lock file is removed within
/// **one `EXECUTION_CONTROL` critical section**. On the exit-collection error
/// path, collection adds at most **200 ms**
/// (`(WAIT_RETRY_ATTEMPTS − 1) × WAIT_RETRY_BACKOFF`). Once the slot is free,
/// an immediate `/start` succeeds, and a queued task is dispatched within
/// **one `QUEUE_DISPATCH_INTERVAL` tick (250 ms)** of the serve loop (or on the
/// next serve-loop iteration when a wake callback is supplied).
///
/// # Lock discipline
///
/// Precondition: the caller holds `control` (the server's
/// `EXECUTION_CONTROL`). The reaper thread re-acquires it independently
/// after the exit is collected; this function never locks it, because
/// `std::sync::Mutex` is not re-entrant.
pub fn admit_runner<P: RunnerProcess>(
    child: P,
    slots_dir: &Path,
    limit: usize,
    task_code: &str,
    worktree_key: Option<&str>,
    control: &'static Mutex<()>,
) -> Result<ExecutionSlotInfo, AdmitError> {
    admit_runner_with_on_release(
        child,
        slots_dir,
        limit,
        task_code,
        worktree_key,
        control,
        |_| {},
    )
}

/// Variant of [`admit_runner`] that runs `on_release` once the runner has been
/// reaped and its guarded slot release has completed.
///
/// `on_release` is invoked **after** the reaper drops `control`, so callers may
/// safely update task metadata or wake the queue dispatcher without lock
/// inversion.
pub fn admit_runner_with_on_release<P, F>(
    mut child: P,
    slots_dir: &Path,
    limit: usize,
    task_code: &str,
    worktree_key: Option<&str>,
    control: &'static Mutex<()>,
    on_release: F,
) -> Result<ExecutionSlotInfo, AdmitError>
where
    P: RunnerProcess,
    F: FnOnce(ReleaseOutcome) + Send + 'static,
{
    let pid = child.id();
    let info = match SlotManager::acquire_slot(slots_dir, limit, task_code, pid, worktree_key) {
        Ok(info) => info,
        Err(err) => {
            child.terminate();
            let _ = collect_exit(&mut child);
            return Err(AdmitError::Slot(err));
        }
    };

    // Hand the child over through a channel only once the thread exists:
    // `Builder::spawn` consumes its closure, so moving the child into the
    // closure would drop it unwaited if thread creation failed.
    let (tx, rx) = mpsc::sync_channel::<P>(1);
    let thread_slots = slots_dir.to_path_buf();
    let thread_info = info.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("dusky-reap-{task_code}-{pid}"))
        .spawn(move || reaper_body(rx, thread_slots, thread_info, control, on_release));

    if let Err(err) = spawned {
        child.terminate();
        let _ = collect_exit(&mut child);
        // The caller already holds `control`.
        let _ = release_if_owned(slots_dir, &info);
        return Err(AdmitError::ReaperUnavailable(err));
    }

    if let Err(mpsc::SendError(mut child)) = tx.send(child) {
        // Unreachable in practice: the receiver lives until `recv` returns.
        child.terminate();
        let _ = collect_exit(&mut child);
        let _ = release_if_owned(slots_dir, &info);
        return Err(AdmitError::ReaperUnavailable(std::io::Error::other(
            "reaper thread exited before taking ownership of the runner",
        )));
    }

    Ok(info)
}

/// Body of a reaper thread: collect the exit, release the slot under
/// the execution-control mutex if it still records this run, then invoke
/// `on_release` outside the lock.
fn reaper_body<P, F>(
    rx: mpsc::Receiver<P>,
    slots_dir: PathBuf,
    info: ExecutionSlotInfo,
    control: &'static Mutex<()>,
    on_release: F,
) where
    P: RunnerProcess,
    F: FnOnce(ReleaseOutcome),
{
    let Ok(mut child) = rx.recv() else {
        return;
    };
    let outcome = collect_exit(&mut child);
    if matches!(outcome, ExitCollection::Uncollectable(_)) {
        // State unknown: make sure the runner cannot keep running unsupervised.
        child.terminate();
    }

    let release = {
        let _guard = control.lock().unwrap_or_else(|e| e.into_inner());
        release_if_owned(&slots_dir, &info)
    };

    log_reap(&info, &outcome, release);
    on_release(release);
}

fn describe_exit(outcome: &ExitCollection) -> String {
    match outcome {
        ExitCollection::Exited(status) => {
            if let Some(code) = status.code() {
                return format!("code:{code}");
            }
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(signal) = status.signal() {
                    return format!("signal:{signal}");
                }
            }
            "unknown".to_string()
        }
        ExitCollection::AlreadyCollected => "already-collected".to_string(),
        ExitCollection::Uncollectable(err) => format!("uncollectable:{err}"),
    }
}

fn describe_release(release: ReleaseOutcome) -> &'static str {
    match release {
        ReleaseOutcome::Released => "released",
        ReleaseOutcome::Superseded => "superseded",
        ReleaseOutcome::AlreadyGone => "already-gone",
    }
}

fn debug_enabled() -> bool {
    std::env::var("DUSKY_DEBUG").is_ok_and(|v| !v.is_empty() && v != "0")
}

fn log_reap(info: &ExecutionSlotInfo, outcome: &ExitCollection, release: ReleaseOutcome) {
    if let ExitCollection::Uncollectable(err) = outcome {
        crate::diagnostics::emit(&format!(
            "dusky: warning: could not collect runner exit task={} pid={} slot={} error={}; slot {}",
            info.task_code,
            info.pid,
            info.slot_index,
            err,
            describe_release(release)
        ));
    } else if debug_enabled() {
        crate::diagnostics::emit(&format!(
            "dusky: reaped runner task={} pid={} slot={} exit={} release={}",
            info.task_code,
            info.pid,
            info.slot_index,
            describe_exit(outcome),
            describe_release(release)
        ));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::Instant;
    use tempfile::tempdir;

    /// Stand-in for the server's `EXECUTION_CONTROL`.
    static TEST_CONTROL: Mutex<()> = Mutex::new(());

    /// PID sentinel for fake runners; never signalled.
    const FAKE_PID: u32 = 4_000_000;

    extern "C" {
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    }

    const WNOHANG: i32 = 1;

    /// True only when the kernel reports no such child (ECHILD), proving the
    /// exit was already collected. Call only after evidence of collection,
    /// so a still-pending zombie is reported rather than silently stolen.
    fn reaped(pid: u32) -> bool {
        let mut status = 0;
        // SAFETY: WNOHANG never blocks; `status` is a valid out-pointer.
        let r = unsafe { waitpid(pid as i32, &mut status, WNOHANG) };
        r == -1 && is_echild(&std::io::Error::last_os_error())
    }

    /// Blocking reap of a child by PID, performed behind `Child`'s back.
    fn external_reap(pid: u32) {
        let mut status = 0;
        // SAFETY: blocks until the given child exits; `status` is valid.
        let r = unsafe { waitpid(pid as i32, &mut status, 0) };
        assert_eq!(r, pid as i32, "external waitpid must collect the child");
    }

    fn spawn_sleeper() -> std::process::Child {
        std::process::Command::new("/bin/sh")
            .args(["-c", "exec sleep 30"])
            .process_group(0)
            .spawn()
            .expect("spawn sleeper")
    }

    fn wait_until(predicate: impl Fn() -> bool, ms: u64) -> bool {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < deadline {
            if predicate() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        predicate()
    }

    fn slot_path(slots_dir: &Path, index: usize) -> PathBuf {
        slots_dir.join(format!("slot-{index}.lock"))
    }

    fn write_slot(slots_dir: &Path, info: &ExecutionSlotInfo) {
        std::fs::create_dir_all(slots_dir).unwrap();
        std::fs::write(
            slot_path(slots_dir, info.slot_index),
            serde_json::to_string_pretty(info).unwrap(),
        )
        .unwrap();
    }

    /// Controllable runner whose `wait()` fails `failures` times before
    /// succeeding (`u32::MAX` means it always fails).
    struct FakeRunner {
        failures: u32,
        waits: Arc<AtomicU32>,
        terminations: Arc<AtomicU32>,
    }

    impl FakeRunner {
        fn new(failures: u32) -> (Self, Arc<AtomicU32>, Arc<AtomicU32>) {
            let waits = Arc::new(AtomicU32::new(0));
            let terminations = Arc::new(AtomicU32::new(0));
            (
                Self {
                    failures,
                    waits: Arc::clone(&waits),
                    terminations: Arc::clone(&terminations),
                },
                waits,
                terminations,
            )
        }
    }

    impl RunnerProcess for FakeRunner {
        fn id(&self) -> u32 {
            FAKE_PID
        }

        fn wait(&mut self) -> std::io::Result<ExitStatus> {
            let call = self.waits.fetch_add(1, Ordering::SeqCst);
            if call < self.failures {
                Err(std::io::Error::other("injected wait failure"))
            } else {
                Ok(ExitStatus::from_raw(0))
            }
        }

        fn terminate(&mut self) {
            self.terminations.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn test_admit_runner_reaps_child_when_all_slots_busy() {
        let tmp = tempdir().unwrap();
        let slots = tmp.path().join(".slots");
        let holder = SlotManager::acquire_slot(&slots, 1, "T_HOLD", std::process::id(), None)
            .expect("pre-occupy slot 0");

        let child = spawn_sleeper();
        let pid = child.id();
        let result = {
            let _control = TEST_CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            admit_runner(child, &slots, 1, "T1", None, &TEST_CONTROL)
        };

        assert!(
            matches!(
                result,
                Err(AdmitError::Slot(SlotError::AllSlotsBusy {
                    limit: 1,
                    active: 1
                }))
            ),
            "unexpected admission result: {result:?}"
        );
        assert!(
            reaped(pid),
            "rejected runner must be collected before return"
        );
        assert_eq!(
            SlotManager::read_slot_file(&slot_path(&slots, 0)),
            Some(holder),
            "the occupying slot record must be untouched"
        );
    }

    #[test]
    fn test_admit_runner_reaps_child_when_task_already_running() {
        let tmp = tempdir().unwrap();
        let slots = tmp.path().join(".slots");
        let holder = SlotManager::acquire_slot(&slots, 2, "T1", std::process::id(), None)
            .expect("pre-occupy slot for T1");

        let child = spawn_sleeper();
        let pid = child.id();
        let result = {
            let _control = TEST_CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            admit_runner(child, &slots, 2, "T1", None, &TEST_CONTROL)
        };

        assert!(
            matches!(result, Err(AdmitError::Slot(SlotError::TaskAlreadyRunning(ref code))) if code == "T1"),
            "unexpected admission result: {result:?}"
        );
        assert!(
            reaped(pid),
            "duplicate runner must be collected before return"
        );
        assert_eq!(
            SlotManager::read_slot_file(&slot_path(&slots, holder.slot_index)),
            Some(holder),
            "the running task's slot record must be untouched"
        );
        assert!(
            !slot_path(&slots, 1).exists(),
            "no second slot may be allocated"
        );
    }

    #[test]
    fn test_collect_exit_classifies_external_reap_as_already_collected() {
        let mut child = std::process::Command::new("/usr/bin/true")
            .spawn()
            .expect("spawn true");
        external_reap(child.id());
        assert!(
            matches!(collect_exit(&mut child), ExitCollection::AlreadyCollected),
            "ECHILD from wait() must classify as AlreadyCollected"
        );
    }

    #[test]
    fn test_reaper_releases_slot_after_echild() {
        let tmp = tempdir().unwrap();
        let slots = tmp.path().join(".slots");
        let child = std::process::Command::new("/usr/bin/true")
            .process_group(0)
            .spawn()
            .expect("spawn true");
        let pid = child.id();
        external_reap(pid);

        let info = {
            let _control = TEST_CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            admit_runner(child, &slots, 1, "T1", None, &TEST_CONTROL).expect("admit runner")
        };
        let path = slot_path(&slots, info.slot_index);
        // Raw file check, not `list_active_slots`: the liveness probe would
        // also clear a dead PID's slot and make this assertion vacuous.
        assert!(
            wait_until(|| !path.exists(), 2000),
            "slot must be released even though wait() reported ECHILD"
        );
    }

    #[test]
    fn test_collect_exit_retries_transient_wait_errors() {
        let (mut runner, waits, terminations) = FakeRunner::new(2);
        let outcome = collect_exit(&mut runner);
        assert!(
            matches!(outcome, ExitCollection::Exited(status) if status.success()),
            "unexpected outcome: {outcome:?}"
        );
        assert_eq!(waits.load(Ordering::SeqCst), 3);
        assert_eq!(terminations.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn test_collect_exit_bounds_persistent_wait_errors() {
        let (mut runner, waits, _) = FakeRunner::new(u32::MAX);
        let started = Instant::now();
        let outcome = collect_exit(&mut runner);
        let elapsed = started.elapsed();
        assert!(
            matches!(outcome, ExitCollection::Uncollectable(_)),
            "unexpected outcome: {outcome:?}"
        );
        assert_eq!(waits.load(Ordering::SeqCst), WAIT_RETRY_ATTEMPTS);
        assert!(
            elapsed < Duration::from_secs(1),
            "bounded retries took {elapsed:?}"
        );
    }

    #[test]
    fn test_reaper_releases_slot_when_exit_uncollectable() {
        let tmp = tempdir().unwrap();
        let slots = tmp.path().join(".slots");
        let (runner, waits, terminations) = FakeRunner::new(u32::MAX);

        let info = {
            let _control = TEST_CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            admit_runner(runner, &slots, 1, "T1", None, &TEST_CONTROL).expect("admit runner")
        };
        let path = slot_path(&slots, info.slot_index);
        assert!(
            wait_until(|| !path.exists(), 2000),
            "slot must be released when the exit cannot be collected"
        );
        assert_eq!(waits.load(Ordering::SeqCst), WAIT_RETRY_ATTEMPTS);
        assert!(
            wait_until(|| terminations.load(Ordering::SeqCst) == 1, 2000),
            "an uncollectable runner must be terminated exactly once"
        );
    }

    #[test]
    fn test_release_if_owned_is_guarded() {
        let tmp = tempdir().unwrap();
        let slots = tmp.path().join(".slots");
        let run = ExecutionSlotInfo {
            slot_index: 0,
            task_code: "T1".to_string(),
            pid: 4242,
            acquired_at: "2026-11-17T00:00:00Z".to_string(),
            token: None,
            worktree_key: None,
        };
        let path = slot_path(&slots, 0);

        write_slot(&slots, &run);
        assert_eq!(release_if_owned(&slots, &run), ReleaseOutcome::Released);
        assert!(!path.exists(), "matching record must be removed");

        let different_pid = ExecutionSlotInfo {
            pid: 4243,
            ..run.clone()
        };
        let different_task = ExecutionSlotInfo {
            task_code: "T2".to_string(),
            ..run.clone()
        };
        let different_time = ExecutionSlotInfo {
            acquired_at: "2026-11-17T00:00:01Z".to_string(),
            ..run.clone()
        };
        for newer in [different_pid, different_task, different_time] {
            write_slot(&slots, &newer);
            assert_eq!(
                release_if_owned(&slots, &run),
                ReleaseOutcome::Superseded,
                "record {newer:?} must not be cleared"
            );
            assert_eq!(SlotManager::read_slot_file(&path), Some(newer));
        }

        std::fs::remove_file(&path).unwrap();
        assert_eq!(release_if_owned(&slots, &run), ReleaseOutcome::AlreadyGone);
    }

    #[test]
    fn test_t279_on_release_callback_runs_after_slot_release_and_unlock() {
        struct GatedRunner {
            pid: u32,
            gate: mpsc::Receiver<()>,
        }

        impl RunnerProcess for GatedRunner {
            fn id(&self) -> u32 {
                self.pid
            }

            fn wait(&mut self) -> std::io::Result<ExitStatus> {
                let _ = self.gate.recv();
                Ok(ExitStatus::from_raw(0))
            }

            fn terminate(&mut self) {}
        }

        let tmp = tempdir().unwrap();
        let slots = tmp.path().join(".slots");
        let (release_tx, release_rx) = mpsc::channel();
        let (callback_tx, callback_rx) = mpsc::channel();

        let child = GatedRunner {
            pid: std::process::id(),
            gate: release_rx,
        };

        let info = {
            let _guard = TEST_CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            admit_runner_with_on_release(
                child,
                &slots,
                1,
                "T279",
                None,
                &TEST_CONTROL,
                move |outcome| {
                    // Must be able to acquire TEST_CONTROL without deadlocking because
                    // reaper_body drops the guard before invoking on_release.
                    let _reacquired = TEST_CONTROL.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = callback_tx.send(outcome);
                },
            )
            .expect("admit_runner_with_on_release must succeed")
        };

        assert!(slot_path(&slots, info.slot_index).exists());
        release_tx.send(()).unwrap();

        let outcome = callback_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("on_release callback must fire after exit collection");
        assert_eq!(outcome, ReleaseOutcome::Released);
        assert!(
            !slot_path(&slots, info.slot_index).exists(),
            "slot lock file must already be removed before on_release runs"
        );
    }
}
