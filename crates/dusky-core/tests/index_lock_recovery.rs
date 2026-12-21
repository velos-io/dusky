use dusky_core::error::OrchestratorError;
use dusky_core::model::{TaskCode, TaskEntry, TaskStatus};
use dusky_core::queue::TaskQueue;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn sample_entry(code: &str) -> TaskEntry {
    TaskEntry {
        code: TaskCode::new(code).expect("valid task code"),
        slug: format!("task-{}", code.to_lowercase()),
        title: format!("Task {code}"),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-12-08T00:00:00Z".to_string(),
        last_updated: "2026-12-08T00:00:00Z".to_string(),
        description: None,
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

fn lock_path_for(index_path: &Path) -> PathBuf {
    let mut os = index_path.as_os_str().to_os_string();
    os.push(".lock");
    PathBuf::from(os)
}

fn wait_for_file(path: &Path, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

fn spawn_child_helper(
    test_fn: &str,
    role: &str,
    index_path: &Path,
    extras: &[(&str, &str)],
) -> std::process::Child {
    let exe = std::env::current_exe().expect("locate current test executable");
    let mut cmd = Command::new(exe);
    cmd.arg("--exact")
        .arg(test_fn)
        .arg("--nocapture")
        .env("DUSKY_T149_ROLE", role)
        .env("DUSKY_T149_INDEX", index_path);
    for (k, v) in extras {
        cmd.env(k, v);
    }
    cmd.spawn().expect("spawn child helper process")
}

/// Child helper: acquires the index lock via `TaskQueue::update_index` and terminates abruptly
/// with exit code 73 inside the mutation callback (skipping Rust destructors).
#[test]
fn t149_child_abrupt_exit_helper() {
    if std::env::var("DUSKY_T149_ROLE").as_deref() != Ok("abrupt_exit") {
        return;
    }
    let index_path = PathBuf::from(std::env::var_os("DUSKY_T149_INDEX").expect("index path"));
    let _: dusky_core::error::Result<()> = TaskQueue::update_index(&index_path, |_tasks| {
        std::process::exit(73);
    });
}

/// Child helper: acquires the index lock, signals readiness via a handshake file, waits for a
/// release file, and completes an atomic update adding `T2`.
#[test]
fn t149_child_live_holder_helper() {
    if std::env::var("DUSKY_T149_ROLE").as_deref() != Ok("live_holder") {
        return;
    }
    let index_path = PathBuf::from(std::env::var_os("DUSKY_T149_INDEX").expect("index path"));
    let ready_file = PathBuf::from(std::env::var_os("DUSKY_T149_READY").expect("ready path"));
    let release_file = PathBuf::from(std::env::var_os("DUSKY_T149_RELEASE").expect("release path"));

    TaskQueue::update_index(&index_path, |tasks| {
        fs::write(&ready_file, format!("{}", std::process::id())).expect("write ready signal");
        assert!(
            wait_for_file(&release_file, Duration::from_secs(10)),
            "timed out waiting for parent release signal"
        );
        tasks.push(sample_entry("T2"));
        Ok(())
    })
    .expect("live holder update must succeed");
}

/// Child helper: waits for a start barrier file, then recovers and updates the index with its
/// assigned task code.
#[test]
fn t149_child_recover_worker_helper() {
    if std::env::var("DUSKY_T149_ROLE").as_deref() != Ok("recover_worker") {
        return;
    }
    let index_path = PathBuf::from(std::env::var_os("DUSKY_T149_INDEX").expect("index path"));
    let ready_file = PathBuf::from(std::env::var_os("DUSKY_T149_READY").expect("ready path"));
    let go_file = PathBuf::from(std::env::var_os("DUSKY_T149_GO").expect("go path"));
    let code = std::env::var("DUSKY_T149_CODE").expect("task code");

    fs::write(&ready_file, "ready").expect("signal worker ready");
    assert!(
        wait_for_file(&go_file, Duration::from_secs(10)),
        "timed out waiting for go signal"
    );

    TaskQueue::update_index(&index_path, |tasks| {
        if !tasks.iter().any(|t| t.code.as_str() == code) {
            tasks.push(sample_entry(&code));
        }
        Ok(())
    })
    .expect("recover worker update must succeed");
}

#[test]
fn test_t149_multiprocess_abrupt_owner_exit_recovers_and_preserves_entries() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index_path = tmp.path().join("index.json");
    let lock_path = lock_path_for(&index_path);
    TaskQueue::save_index(&index_path, &[sample_entry("T1")]).expect("seed index");
    let original_bytes = fs::read(&index_path).expect("read original bytes");

    let mut child = spawn_child_helper(
        "t149_child_abrupt_exit_helper",
        "abrupt_exit",
        &index_path,
        &[],
    );
    let child_pid = child.id();
    let status = child.wait().expect("reap abrupt child");
    assert_eq!(status.code(), Some(73), "child must exit abruptly with 73");

    // Lockfile remains behind with the dead child's PID, and index JSON is untouched.
    assert!(
        lock_path.is_file(),
        "abandoned lockfile must remain after exit(73)"
    );
    let lock_content = fs::read_to_string(&lock_path).expect("read abandoned lock");
    assert!(
        lock_content.contains(&child_pid.to_string()),
        "abandoned lock must record child pid {child_pid}, got: {lock_content}"
    );
    assert_eq!(
        fs::read(&index_path).expect("read index"),
        original_bytes,
        "original index bytes must be untouched after abrupt exit"
    );

    // Subsequent Rust transaction automatically recovers the abandoned lock.
    TaskQueue::update_index(&index_path, |tasks| {
        tasks.push(sample_entry("T2"));
        Ok(())
    })
    .expect("subsequent transaction must recover abandoned lock");

    assert!(
        !lock_path.exists(),
        "lockfile must be released after recovery"
    );
    let reloaded = TaskQueue::load_index(&index_path).expect("reload index");
    let codes: Vec<&str> = reloaded.iter().map(|t| t.code.as_str()).collect();
    assert_eq!(codes, vec!["T1", "T2"]);
}

#[test]
fn test_t149_multiprocess_live_owner_retains_exclusive_ownership() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index_path = tmp.path().join("index.json");
    let lock_path = lock_path_for(&index_path);
    let ready_file = tmp.path().join("holder.ready");
    let release_file = tmp.path().join("holder.release");

    TaskQueue::save_index(&index_path, &[sample_entry("T1")]).expect("seed index");

    let mut child = spawn_child_helper(
        "t149_child_live_holder_helper",
        "live_holder",
        &index_path,
        &[
            ("DUSKY_T149_READY", ready_file.to_str().unwrap()),
            ("DUSKY_T149_RELEASE", release_file.to_str().unwrap()),
        ],
    );
    let child_pid = child.id();

    let ready = wait_for_file(&ready_file, Duration::from_secs(5));
    if !ready {
        let _ = fs::write(&release_file, "release");
        let _ = child.wait();
        panic!("timed out waiting for live holder child to acquire lock");
    }

    // Contending transaction must time out without stealing the live owner's lock.
    let err = TaskQueue::update_index_with_hook(
        &index_path,
        Duration::from_millis(80),
        |tasks| {
            tasks.push(sample_entry("T_SHOULD_NOT_LAND"));
            Ok(())
        },
        |_| Ok(()),
    )
    .expect_err("contending writer must fail while live owner holds lock");

    match &err {
        OrchestratorError::IndexLockTimeout { detail, .. } => {
            assert!(
                detail.contains(&child_pid.to_string()),
                "diagnostic should identify live pid {child_pid}, got: {detail}"
            );
        }
        other => panic!("expected IndexLockTimeout, got: {other:?}"),
    }
    assert!(lock_path.is_file(), "live owner lockfile must stay intact");

    // Signal child to complete and reap it.
    fs::write(&release_file, "go").expect("write release signal");
    let status = child.wait().expect("reap live holder child");
    assert!(status.success(), "live holder child must succeed");

    // Subsequent update succeeds after live owner releases cleanly.
    TaskQueue::update_index(&index_path, |tasks| {
        tasks.push(sample_entry("T3"));
        Ok(())
    })
    .expect("update after release must succeed");

    assert!(!lock_path.exists());
    let reloaded = TaskQueue::load_index(&index_path).expect("reload index");
    let codes: Vec<&str> = reloaded.iter().map(|t| t.code.as_str()).collect();
    assert_eq!(codes, vec!["T1", "T2", "T3"]);
}

#[test]
fn test_t149_multiprocess_competing_recoverers_and_concurrent_reader() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index_path = tmp.path().join("index.json");
    let lock_path = lock_path_for(&index_path);
    TaskQueue::save_index(&index_path, &[sample_entry("T1")]).expect("seed index");

    // 1. Leave a real abandoned lockfile via abrupt child exit.
    let mut crashed = spawn_child_helper(
        "t149_child_abrupt_exit_helper",
        "abrupt_exit",
        &index_path,
        &[],
    );
    let crashed_status = crashed.wait().expect("reap crashed writer");
    assert_eq!(crashed_status.code(), Some(73));
    assert!(lock_path.is_file());

    // 2. Spawn two competing recoverer processes synchronised on a go file.
    let ready1 = tmp.path().join("worker1.ready");
    let ready2 = tmp.path().join("worker2.ready");
    let go_file = tmp.path().join("workers.go");

    let mut w1 = spawn_child_helper(
        "t149_child_recover_worker_helper",
        "recover_worker",
        &index_path,
        &[
            ("DUSKY_T149_READY", ready1.to_str().unwrap()),
            ("DUSKY_T149_GO", go_file.to_str().unwrap()),
            ("DUSKY_T149_CODE", "T2"),
        ],
    );
    let mut w2 = spawn_child_helper(
        "t149_child_recover_worker_helper",
        "recover_worker",
        &index_path,
        &[
            ("DUSKY_T149_READY", ready2.to_str().unwrap()),
            ("DUSKY_T149_GO", go_file.to_str().unwrap()),
            ("DUSKY_T149_CODE", "T3"),
        ],
    );

    assert!(wait_for_file(&ready1, Duration::from_secs(5)));
    assert!(wait_for_file(&ready2, Duration::from_secs(5)));

    // Release both competing recoverers simultaneously and continuously read index.json
    // to verify readers always observe valid JSON preserving T1.
    fs::write(&go_file, "go").expect("signal go");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut status1 = None;
    let mut status2 = None;
    while Instant::now() < deadline && (status1.is_none() || status2.is_none()) {
        let snapshot = TaskQueue::load_index(&index_path)
            .expect("concurrent reader must always observe valid JSON");
        assert!(
            snapshot.iter().any(|t| t.code.as_str() == "T1"),
            "unrelated T1 entry must always remain intact during recovery"
        );
        if status1.is_none() {
            status1 = w1.try_wait().expect("poll worker 1");
        }
        if status2.is_none() {
            status2 = w2.try_wait().expect("poll worker 2");
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let s1 = status1.unwrap_or_else(|| w1.wait().expect("reap worker 1"));
    let s2 = status2.unwrap_or_else(|| w2.wait().expect("reap worker 2"));
    assert!(s1.success(), "recoverer 1 must succeed: {s1:?}");
    assert!(s2.success(), "recoverer 2 must succeed: {s2:?}");

    assert!(
        !lock_path.exists(),
        "no lockfile may remain after both workers exit"
    );
    let mut final_codes: Vec<String> = TaskQueue::load_index(&index_path)
        .expect("load final index")
        .into_iter()
        .map(|t| t.code.as_str().to_string())
        .collect();
    final_codes.sort();
    assert_eq!(final_codes, vec!["T1", "T2", "T3"]);
}
