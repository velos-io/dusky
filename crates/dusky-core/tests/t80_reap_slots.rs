use dusky_core::server::{HttpMethod, HttpRequest, HttpServer, HttpStatus, StartTaskResponse};
use dusky_core::slot::{is_pid_alive, ExecutionSlotInfo, SlotManager};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(unix)]
const WNOHANG: i32 = 1;
#[cfg(unix)]
const ECHILD: i32 = 10;

#[cfg(unix)]
fn waitpid_nohang(pid: i32) -> std::io::Result<i32> {
    extern "C" {
        fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    }
    let mut status: i32 = 0;
    // SAFETY: WNOHANG never blocks; `status` is a valid out-pointer.
    let r = unsafe { waitpid(pid, &mut status, WNOHANG) };
    if r == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

#[cfg(unix)]
fn assert_reaped(pid: u32, context: &str) {
    match waitpid_nohang(pid as i32) {
        Ok(0) => panic!("{context}: runner pid={pid} is still unreaped (WNOHANG returned 0)"),
        Ok(collected) => panic!(
            "{context}: zombie was left behind; test waitpid collected pid={collected} instead of the server"
        ),
        Err(e) => assert_eq!(
            e.raw_os_error(),
            Some(ECHILD),
            "{context}: expected ECHILD (errno {ECHILD}), got {e}"
        ),
    }
}

#[cfg(unix)]
fn kill_process_group(pid: i32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe {
        kill(-pid, 9);
    }
}

struct FixtureGuard {
    dir: PathBuf,
    sleeper_pgid: Option<i32>,
}

impl FixtureGuard {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            sleeper_pgid: None,
        }
    }
}

struct DuskyBinScope {
    prev: Option<std::ffi::OsString>,
    prev_path: Option<std::ffi::OsString>,
    fake_bin_dir: Option<PathBuf>,
}

impl DuskyBinScope {
    fn new() -> Self {
        let prev = std::env::var_os("DUSKY_BIN");
        let prev_path = std::env::var_os("PATH");
        let fake_bin_dir = if dusky_core::provider::is_provider_accessible("gemini") {
            None
        } else {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let bin_dir =
                std::env::temp_dir().join(format!("t80-fake-bin-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&bin_dir).unwrap();
            let fake_gemini = bin_dir.join("gemini");
            std::fs::write(&fake_gemini, "#!/bin/sh\nexit 0\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&fake_gemini).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&fake_gemini, perms).unwrap();
            }
            let joined = match &prev_path {
                Some(existing) => {
                    let mut paths = vec![bin_dir.clone()];
                    paths.extend(std::env::split_paths(existing));
                    std::env::join_paths(paths).unwrap()
                }
                None => bin_dir.clone().into_os_string(),
            };
            std::env::set_var("PATH", joined);
            Some(bin_dir)
        };
        Self {
            prev,
            prev_path,
            fake_bin_dir,
        }
    }

    fn set(&self, path: impl AsRef<std::ffi::OsStr>) {
        std::env::set_var("DUSKY_BIN", path);
    }
}

impl Drop for DuskyBinScope {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var("DUSKY_BIN", v),
            None => std::env::remove_var("DUSKY_BIN"),
        }
        if let Some(dir) = self.fake_bin_dir.take() {
            match &self.prev_path {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl Drop for FixtureGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.sleeper_pgid {
            kill_process_group(pgid);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture_dir() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("t80-reap-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let now = "2026-11-13T00:00:00Z";
    let entry = |code: &str| {
        serde_json::json!({
            "code": code,
            "slug": "harness",
            "title": "Harness",
            "status": "TASK_STARTED",
            "priority": "HIGH",
            "created": now,
            "last_updated": now,
            "description": "repro fixture"
        })
    };
    std::fs::write(
        dir.join("index.json"),
        serde_json::to_string_pretty(&serde_json::json!([entry("T1"), entry("T2")])).unwrap(),
    )
    .unwrap();
    dir
}

fn start(code: &str, dir: &std::path::Path) -> (HttpStatus, Vec<u8>) {
    let req = HttpRequest {
        method: HttpMethod::Post,
        path: format!("/api/tasks/{code}/start"),
        query: None,
        headers: vec![("Origin".into(), "http://localhost:9025".into())],
        body: vec![],
    };
    let resp = HttpServer::handle_request_with_execution_context(&req, None, Some(dir), Some(dir));
    (resp.status, resp.body)
}

fn parse_start(body: &[u8]) -> StartTaskResponse {
    serde_json::from_slice(body).expect("StartTaskResponse body")
}

fn wait_for(predicate: impl Fn() -> bool, ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    predicate()
}

fn task_pid_cleared_in_index(dir: &std::path::Path, code: &str) -> bool {
    let Ok(bytes) = std::fs::read(dir.join("index.json")) else {
        return false;
    };
    let Ok(index): Result<Vec<serde_json::Value>, _> = serde_json::from_slice(&bytes) else {
        return false;
    };
    index
        .iter()
        .find(|e| e.get("code") == Some(&serde_json::json!(code)))
        .map(|e| e.get("pid").is_none() || e.get("pid") == Some(&serde_json::json!(null)))
        .unwrap_or(false)
}

#[test]
#[cfg(unix)]
fn test_reap_releases_slot_and_preserves_newer_run() {
    let _dusky_bin = DuskyBinScope::new();
    let mut guard = FixtureGuard::new(fixture_dir());
    let dir = guard.dir.clone();
    let slots = SlotManager::slots_dir(&dir);

    _dusky_bin.set("/usr/bin/true");
    let (status, body) = start("T1", &dir);
    assert_eq!(
        status,
        HttpStatus::Ok,
        "body: {}",
        String::from_utf8_lossy(&body)
    );
    let r1 = parse_start(&body);
    assert_eq!(r1.status, "running");
    let pid1 = r1.pid.expect("pid in response");
    assert_eq!(r1.slot_index, Some(0));
    eprintln!("P1 start T1: pid={pid1} slot={:?}", r1.slot_index);

    assert!(
        wait_for(|| SlotManager::list_active_slots(&slots).is_empty(), 2000),
        "slot must be released after successful exit"
    );
    eprintln!("P1 is_pid_alive after exit: {}", is_pid_alive(pid1));
    assert_reaped(pid1, "P1 successful exit");

    assert!(
        wait_for(|| task_pid_cleared_in_index(&dir, "T1"), 2000),
        "runner PID must be cleared after reap without completing the task"
    );

    let index: Vec<serde_json::Value> = serde_json::from_slice(
        &std::fs::read(dir.join("index.json")).expect("index.json after reap"),
    )
    .expect("index entries");
    let t1 = index
        .iter()
        .find(|e| e.get("code") == Some(&serde_json::json!("T1")))
        .expect("T1 entry");
    assert_eq!(
        t1.get("status"),
        Some(&serde_json::json!("TASK_STARTED")),
        "reaper must not promote task lifecycle status: {t1}"
    );
    assert!(
        t1.get("pid").is_none() || t1.get("pid") == Some(&serde_json::json!(null)),
        "runner PID must be cleared after reap without completing the task: {t1}"
    );

    let (status2, body2) = start("T2", &dir);
    assert_eq!(
        status2,
        HttpStatus::Ok,
        "second task must start without pause or restart: {body2:?}"
    );
    let r2 = parse_start(&body2);
    assert_eq!(r2.status, "running");
    let pid2 = r2.pid.expect("pid in T2 response");
    eprintln!(
        "P1 T2 started after T1 exit: pid={:?} slot={:?}",
        r2.pid, r2.slot_index
    );
    assert!(
        wait_for(|| SlotManager::list_active_slots(&slots).is_empty(), 2000),
        "T2 slot must be released after its exit"
    );
    assert_reaped(pid2, "P1 T2 exit");

    _dusky_bin.set("/usr/bin/false");
    let (status3, body3) = start("T1", &dir);
    assert_eq!(
        status3,
        HttpStatus::Ok,
        "body: {}",
        String::from_utf8_lossy(&body3)
    );
    let r3 = parse_start(&body3);
    assert_eq!(r3.status, "running");
    let pid3 = r3.pid.expect("pid in response");
    eprintln!("P2 start T1 (false): pid={pid3} slot={:?}", r3.slot_index);
    assert!(
        wait_for(|| SlotManager::list_active_slots(&slots).is_empty(), 2000),
        "slot must be released after unsuccessful exit"
    );
    assert_reaped(pid3, "P2 unsuccessful exit");
    eprintln!("P2 slot released after non-zero exit; no zombie");

    let sleeper = dir.join("sleeper.sh");
    std::fs::write(&sleeper, "#!/bin/sh\nsleep 60\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&sleeper, std::fs::Permissions::from_mode(0o755)).unwrap();
    _dusky_bin.set(sleeper.as_os_str());

    let (status4, body4) = start("T1", &dir);
    assert_eq!(
        status4,
        HttpStatus::Ok,
        "body: {}",
        String::from_utf8_lossy(&body4)
    );
    let r4 = parse_start(&body4);
    let pid4 = r4.pid.expect("pid in response");
    guard.sleeper_pgid = Some(pid4 as i32);
    let slot4 = r4.slot_index.expect("slot index");
    eprintln!("P3 start T1 (sleeper): pid={pid4} slot={slot4}");
    assert!(is_pid_alive(pid4), "sleeper should be alive");
    assert_eq!(
        SlotManager::list_active_slots(&slots).len(),
        1,
        "slot occupied while runner alive"
    );

    let (dup_status, dup_body) = start("T1", &dir);
    eprintln!(
        "P3 duplicate start T1: {dup_status:?} {}",
        String::from_utf8_lossy(&dup_body)
    );
    assert_eq!(
        dup_status,
        HttpStatus::Conflict,
        "duplicate start should be 409"
    );

    let slot_path = slots.join(format!("slot-{slot4}.lock"));
    let newer = ExecutionSlotInfo {
        slot_index: slot4,
        task_code: "T2".to_string(),
        pid: std::process::id(),
        acquired_at: "2026-11-13T00:00:00Z".to_string(),
        token: None,
        worktree_key: None,
    };
    std::fs::write(&slot_path, serde_json::to_string_pretty(&newer).unwrap()).unwrap();

    let pause_req = HttpRequest {
        method: HttpMethod::Post,
        path: "/api/tasks/T1/pause".to_string(),
        query: None,
        headers: vec![
            ("Origin".into(), "http://localhost:9025".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body: br#"{"mode":"immediate"}"#.to_vec(),
    };
    let pause_resp = HttpServer::handle_request_with_context(&pause_req, None, Some(&dir));
    eprintln!(
        "P3 pause T1: {:?} {}",
        pause_resp.status,
        String::from_utf8_lossy(&pause_resp.body)
    );
    assert_eq!(pause_resp.status, HttpStatus::Ok);

    assert!(
        wait_for(|| !is_pid_alive(pid4), 3000),
        "sleeper should be terminated and reaped after pause"
    );
    assert_reaped(pid4, "P3 pause-terminated child");

    let window_deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < window_deadline {
        let current = SlotManager::read_slot_file(&slot_path);
        assert_eq!(
            current.as_ref(),
            Some(&newer),
            "reaper must not clear a newer run's slot record"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let kept = SlotManager::read_slot_file(&slot_path);
    eprintln!("P3 slot file after reap: {kept:?}");
    assert_eq!(kept, Some(newer));
    eprintln!("P3 guard held; all phases passed");
}
