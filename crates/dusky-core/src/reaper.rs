use crate::slot::{ExecutionSlotInfo, SlotDirectoryGuard, SlotError, SlotManager};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{mpsc, Mutex, RwLock};
use std::time::Duration;

pub const WAIT_RETRY_ATTEMPTS: u32 = 5;

pub const WAIT_RETRY_BACKOFF: Duration = Duration::from_millis(50);

pub trait RunnerProcess: Send + 'static {
    fn id(&self) -> u32;
    fn wait(&mut self) -> std::io::Result<ExitStatus>;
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

#[derive(Debug)]
pub enum ExitCollection {
    Exited(ExitStatus),
    AlreadyCollected,
    Uncollectable(std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseOutcome {
    Released,
    Superseded,
    AlreadyGone,
}

#[derive(Debug, thiserror::Error)]
pub enum AdmitError {
    #[error("{0}")]
    Slot(#[from] SlotError),
    #[error("failed to supervise task runner: {0}")]
    ReaperUnavailable(std::io::Error),
}

#[cfg(unix)]
fn is_echild(err: &std::io::Error) -> bool {
    const ECHILD_ERRNO: i32 = 10;
    err.raw_os_error() == Some(ECHILD_ERRNO)
}

#[cfg(not(unix))]
fn is_echild(_err: &std::io::Error) -> bool {
    false
}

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

fn abort_unadmitted_runner<P: RunnerProcess>(
    child: &mut P,
    slots_dir: &Path,
    info: &ExecutionSlotInfo,
) {
    child.terminate();
    let _ = collect_exit(child);
    let _ = release_if_owned(slots_dir, info);
}

pub fn admit_runner_with_on_release<P, F>(
    child: P,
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
    admit_runner_core(
        child,
        slots_dir,
        limit,
        task_code,
        worktree_key,
        move |f| {
            let _guard = control.lock().unwrap_or_else(|e| e.into_inner());
            f()
        },
        on_release,
    )
}

pub fn admit_runner_with_rwlock_on_release<P, F>(
    child: P,
    slots_dir: &Path,
    limit: usize,
    task_code: &str,
    worktree_key: Option<&str>,
    control: &'static RwLock<()>,
    on_release: F,
) -> Result<ExecutionSlotInfo, AdmitError>
where
    P: RunnerProcess,
    F: FnOnce(ReleaseOutcome) + Send + 'static,
{
    admit_runner_core(
        child,
        slots_dir,
        limit,
        task_code,
        worktree_key,
        move |f| {
            let _guard = control.write().unwrap_or_else(|e| e.into_inner());
            f()
        },
        on_release,
    )
}

fn admit_runner_core<P, L, F>(
    mut child: P,
    slots_dir: &Path,
    limit: usize,
    task_code: &str,
    worktree_key: Option<&str>,
    with_lock: L,
    on_release: F,
) -> Result<ExecutionSlotInfo, AdmitError>
where
    P: RunnerProcess,
    L: FnOnce(&mut dyn FnMut() -> ReleaseOutcome) -> ReleaseOutcome + Send + 'static,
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

    let (handoff_tx, handoff_rx) = mpsc::sync_channel::<P>(1);
    let thread_slots = slots_dir.to_path_buf();
    let thread_info = info.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("dusky-reap-{task_code}-{pid}"))
        .spawn(move || reaper_body(handoff_rx, thread_slots, thread_info, with_lock, on_release));

    if let Err(err) = spawned {
        abort_unadmitted_runner(&mut child, slots_dir, &info);
        return Err(AdmitError::ReaperUnavailable(err));
    }

    if let Err(mpsc::SendError(mut child)) = handoff_tx.send(child) {
        abort_unadmitted_runner(&mut child, slots_dir, &info);
        return Err(AdmitError::ReaperUnavailable(std::io::Error::other(
            "reaper thread exited before taking ownership of the runner",
        )));
    }

    Ok(info)
}

fn reaper_body<P, L, F>(
    handoff_rx: mpsc::Receiver<P>,
    slots_dir: PathBuf,
    info: ExecutionSlotInfo,
    with_lock: L,
    on_release: F,
) where
    P: RunnerProcess,
    L: FnOnce(&mut dyn FnMut() -> ReleaseOutcome) -> ReleaseOutcome,
    F: FnOnce(ReleaseOutcome),
{
    let Ok(mut child) = handoff_rx.recv() else {
        return;
    };
    let outcome = collect_exit(&mut child);
    if matches!(outcome, ExitCollection::Uncollectable(_)) {
        child.terminate();
    }

    let release = with_lock(&mut || release_if_owned(&slots_dir, &info));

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

    static TEST_CONTROL: Mutex<()> = Mutex::new(());

    const FAKE_PID: u32 = 4_000_000;

    extern "C" {
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    }

    const WNOHANG: i32 = 1;

    fn reaped(pid: u32) -> bool {
        let mut status = 0;
        // SAFETY: WNOHANG never blocks; `status` is a valid out-pointer.
        let r = unsafe { waitpid(pid as i32, &mut status, WNOHANG) };
        r == -1 && is_echild(&std::io::Error::last_os_error())
    }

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
