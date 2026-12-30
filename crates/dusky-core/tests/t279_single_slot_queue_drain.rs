#![cfg(unix)]

use dusky_core::db::SqliteStore;
use dusky_core::model::TaskCode;
use dusky_core::queue::TaskQueue;
use dusky_core::server::{HttpServer, ServerConfig, StartTaskResponse, WebExecutionContext};
use dusky_core::slot::{ExecutionSlotInfo, SlotManager};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct EnvRestoreGuard {
    prev_dusky_bin: Option<std::ffi::OsString>,
    prev_path: Option<std::ffi::OsString>,
}

impl EnvRestoreGuard {
    fn set(dusky_bin: &Path, extra_path_dir: Option<&Path>) -> Self {
        let prev_dusky_bin = std::env::var_os("DUSKY_BIN");
        let prev_path = std::env::var_os("PATH");
        std::env::set_var("DUSKY_BIN", dusky_bin);
        if let Some(dir) = extra_path_dir {
            let mut joined = std::ffi::OsString::from(dir.as_os_str());
            if let Some(ref existing) = prev_path {
                joined.push(":");
                joined.push(existing);
            }
            std::env::set_var("PATH", joined);
        }
        Self {
            prev_dusky_bin,
            prev_path,
        }
    }
}

impl Drop for EnvRestoreGuard {
    fn drop(&mut self) {
        match &self.prev_dusky_bin {
            Some(v) => std::env::set_var("DUSKY_BIN", v),
            None => std::env::remove_var("DUSKY_BIN"),
        }
        match &self.prev_path {
            Some(v) => std::env::set_var("PATH", v),
            None => std::env::remove_var("PATH"),
        }
    }
}

fn http_request(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).expect("connect to test HttpServer");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("set write timeout");

    let payload = body.unwrap_or("");
    let origin = format!("http://127.0.0.1:{}", addr.port());
    let req = format!(
        "{method} {path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Origin: {origin}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {len}\r\n\
         Connection: close\r\n\r\n\
         {payload}",
        port = addr.port(),
        len = payload.len()
    );
    stream
        .write_all(req.as_bytes())
        .expect("write HTTP request");
    stream.flush().expect("flush HTTP request");

    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read HTTP response");

    let (head, resp_body) = raw
        .split_once("\r\n\r\n")
        .expect("valid HTTP response with header/body separator");
    let status_line = head.lines().next().expect("HTTP status line");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("HTTP status code")
        .parse()
        .expect("numeric HTTP status code");
    (status_code, resp_body.to_string())
}

fn wait_for(predicate: impl Fn() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    predicate()
}

fn write_fake_worker(
    script_path: &Path,
    order_log: &Path,
    active_lock_dir: &Path,
    violation_file: &Path,
) {
    let script = format!(
        r#"#!/bin/sh
set -eu
CODE=""
ACTIVE_DIR=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --flow)
            CODE="$2"
            shift 2
            ;;
        --dir)
            ACTIVE_DIR="$2"
            shift 2
            ;;
        *)
            shift
            ;;
    esac
done

LOCK_DIR="{active_lock_dir}"
VIOLATION="{violation_file}"
ORDER_LOG="{order_log}"

if ! mkdir "$LOCK_DIR" 2>/dev/null; then
    printf 'concurrent execution detected for %s\n' "$CODE" >> "$VIOLATION"
fi

# Give the client time to enqueue tasks T2..T5 while T1 holds slot 0.
sleep 0.12

printf '%s\n' "$CODE" >> "$ORDER_LOG"

python3 - "$ACTIVE_DIR/index.json" "$CODE" <<'PY'
import glob, json, os, sys, tempfile
index_path, code = sys.argv[1], sys.argv[2]
active_dir = os.path.dirname(index_path)
slug = "task"
with open(index_path, "r", encoding="utf-8") as f:
    tasks = json.load(f)
for t in tasks:
    if t.get("code") == code:
        slug = t.get("slug") or "task"
        t["status"] = "TASK_COMPLETED"
        t["stage"] = "TASK_COMPLETED"
        t["paused"] = False
        t.pop("pid", None)
        t["last_updated"] = "2026-12-16T13:00:00Z"
        break
for td in glob.glob(os.path.join(active_dir, code + "-*")):
    if os.path.isdir(td):
        with open(os.path.join(td, "status.log"), "w", encoding="utf-8") as sf:
            sf.write(
                "task:\n  code: " + code + "\n  slug: " + slug + "\n  status: complete\n"
                "requirement:\n  status: complete\n"
                "design:\n  status: complete\n"
                "implement:\n  status: complete\n"
                "verify:\n  status: complete\n  verdict: pass\n"
                "review:\n  status: complete\n  verdict: pass\n"
                "git-commit:\n  status: complete\n"
            )
fd, tmp = tempfile.mkstemp(prefix=".index.json.", dir=active_dir)
with os.fdopen(fd, "w", encoding="utf-8") as f:
    json.dump(tasks, f, indent=2)
os.replace(tmp, index_path)
PY

rmdir "$LOCK_DIR" 2>/dev/null || true
exit 0
"#,
        active_lock_dir = active_lock_dir.display(),
        violation_file = violation_file.display(),
        order_log = order_log.display(),
    );
    std::fs::write(script_path, script).expect("write fake worker script");
    let mut perms = std::fs::metadata(script_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(script_path, perms).expect("chmod +x fake worker");
}

#[test]
fn test_t279_single_slot_queue_drains_five_tasks_sequentially_and_recovers_stale_slots() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let repo_root = tmp.path().join("repo");
    let active_dir = repo_root.join("agent-work").join("log");
    std::fs::create_dir_all(&active_dir).unwrap();

    let order_log = tmp.path().join("execution-order.log");
    let active_lock_dir = tmp.path().join("active-worker.lock");
    let violation_file = tmp.path().join("concurrency-violation.log");
    let worker_script = tmp.path().join("fake-dusky-worker.sh");
    write_fake_worker(
        &worker_script,
        &order_log,
        &active_lock_dir,
        &violation_file,
    );

    let bin_dir = tmp.path().join("fake-bin");
    let chosen_provider = dusky_core::provider::detect_accessible_providers()
        .into_iter()
        .find(|p| p.accessible)
        .map(|p| p.id);
    let (provider_id, extra_path) = match chosen_provider {
        Some(id) => (id, None),
        None => {
            std::fs::create_dir_all(&bin_dir).unwrap();
            let fake_claude = bin_dir.join("claude");
            std::fs::write(&fake_claude, "#!/bin/sh\nexit 0\n").unwrap();
            let mut perms = std::fs::metadata(&fake_claude).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake_claude, perms).unwrap();
            ("claude".to_string(), Some(bin_dir.as_path()))
        }
    };
    let _env_guard = EnvRestoreGuard::set(&worker_script, extra_path);

    let db_path = active_dir.join("dusky.db");
    let db = SqliteStore::open(&db_path).expect("open sqlite store");
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 1;
    settings.provider = provider_id;
    db.update_app_settings(&settings).unwrap();

    let server = HttpServer::bind(ServerConfig::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .expect("bind ephemeral HttpServer")
        .with_db(db.clone())
        .with_execution_context(WebExecutionContext::new(&repo_root, &active_dir));
    let addr = server.local_addr().expect("read bound address");

    let stop_signal = Arc::new(AtomicBool::new(false));
    let stop_for_server = Arc::clone(&stop_signal);
    let server_thread = std::thread::spawn(move || server.serve_loop(stop_for_server, false));

    for slug in ["first", "second", "third", "fourth", "fifth"] {
        let body = serde_json::json!({ "slug": slug }).to_string();
        let (status, resp) = http_request(addr, "POST", "/api/tasks", Some(&body));
        assert_eq!(status, 201, "create {slug} failed: {resp}");
    }

    let (st1, body1) = http_request(addr, "POST", "/api/tasks/T1/start", None);
    assert_eq!(st1, 200, "start T1 failed: {body1}");
    let start1: StartTaskResponse = serde_json::from_str(&body1).expect("parse T1 start");
    assert_eq!(start1.status, "running");

    for code in ["T2", "T3", "T4", "T5"] {
        let (st, body) = http_request(addr, "POST", &format!("/api/tasks/{code}/start"), None);
        assert_eq!(st, 200, "queue {code} failed: {body}");
        let resp: StartTaskResponse = serde_json::from_str(&body).expect("parse queued response");
        assert_eq!(
            resp.status, "queued",
            "{code} must queue while T1 occupies the sole slot"
        );
    }

    let all_five_ran = wait_for(
        || {
            std::fs::read_to_string(&order_log)
                .map(|s| s.lines().count() >= 5)
                .unwrap_or(false)
                && db.queued_tasks().map(|q| q.is_empty()).unwrap_or(false)
                && SlotManager::occupied_slot_count(&SlotManager::slots_dir(&active_dir)) == 0
        },
        Duration::from_secs(10),
    );
    assert!(
        all_five_ran,
        "all 5 queued tasks must drain automatically; order={:?}, remaining_queue={:?}, active_slots={:?}",
        std::fs::read_to_string(&order_log).unwrap_or_default(),
        db.queued_tasks().unwrap_or_default(),
        SlotManager::list_active_slots(&SlotManager::slots_dir(&active_dir))
    );

    let executed: Vec<String> = std::fs::read_to_string(&order_log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        executed,
        vec!["T1", "T2", "T3", "T4", "T5"],
        "single-slot queue must drain in strict FIFO order"
    );
    assert!(
        !violation_file.exists(),
        "parallelism=1 must never execute two tasks concurrently: {}",
        std::fs::read_to_string(&violation_file).unwrap_or_default()
    );

    let (list_st, list_body) = http_request(addr, "GET", "/api/tasks", None);
    assert_eq!(list_st, 200);
    let cards: Vec<serde_json::Value> = serde_json::from_str(&list_body).unwrap();
    for code in ["T1", "T2", "T3", "T4", "T5"] {
        let card = cards
            .iter()
            .find(|c| c["code"] == code)
            .expect("task present on board");
        assert_eq!(card["status"], "TASK_COMPLETED", "{code} must be completed");
        assert!(
            card.get("pid").is_none() || card["pid"].is_null(),
            "{code} must not retain a stale pid after completion"
        );
        assert_eq!(card["queued"], false, "{code} must no longer be queued");
    }

    for (slug, blocked_by) in [
        ("prereq", vec![]),
        ("blocked-head", vec!["T6"]),
        ("ready-behind", vec![]),
    ] {
        let body = serde_json::json!({ "slug": slug, "blocked_by": blocked_by }).to_string();
        let (st, resp) = http_request(addr, "POST", "/api/tasks", Some(&body));
        assert_eq!(st, 201, "create {slug} failed: {resp}");
    }

    let slots_dir = SlotManager::slots_dir(&active_dir);
    std::fs::create_dir_all(&slots_dir).unwrap();
    let stale_slot = ExecutionSlotInfo {
        slot_index: 0,
        task_code: "T99".to_string(),
        pid: 99_999_999,
        acquired_at: "2026-12-16T12:00:00Z".to_string(),
        token: Some("stale-t279".to_string()),
        worktree_key: None,
    };
    std::fs::write(
        slots_dir.join("slot-0.lock"),
        serde_json::to_string_pretty(&stale_slot).unwrap(),
    )
    .unwrap();
    db.enqueue_task("T7").unwrap();
    db.enqueue_task("T8").unwrap();

    let t8_ran = wait_for(
        || {
            std::fs::read_to_string(&order_log)
                .map(|s| s.lines().any(|line| line == "T8"))
                .unwrap_or(false)
                && SlotManager::occupied_slot_count(&slots_dir) == 0
        },
        Duration::from_secs(5),
    );
    assert!(
        t8_ran,
        "stale dead-PID slot must be reaped and ready task T8 must bypass blocked head T7"
    );
    assert_eq!(
        db.queued_tasks().unwrap(),
        vec!["T7".to_string()],
        "blocked head T7 must remain queued until prerequisite T6 completes"
    );

    let t6_status_log = active_dir.join("T6-prereq").join("status.log");
    std::fs::write(
        &t6_status_log,
        "task:\n  code: T6\n  slug: prereq\n  status: complete\n\
         requirement:\n  status: complete\n\
         design:\n  status: complete\n\
         implement:\n  status: complete\n\
         verify:\n  status: complete\n  verdict: pass\n\
         review:\n  status: complete\n  verdict: pass\n\
         git-commit:\n  status: complete\n",
    )
    .unwrap();
    TaskQueue::complete_task(
        &active_dir.join("index.json"),
        &TaskCode::new("T6").unwrap(),
        None,
        "2026-12-16T13:01:00Z",
        Some(&active_dir.join("T6-prereq")),
    )
    .unwrap();

    let t7_ran = wait_for(
        || {
            std::fs::read_to_string(&order_log)
                .map(|s| s.lines().any(|line| line == "T7"))
                .unwrap_or(false)
                && db.queued_tasks().map(|q| q.is_empty()).unwrap_or(false)
                && SlotManager::occupied_slot_count(&slots_dir) == 0
        },
        Duration::from_secs(5),
    );
    assert!(
        t7_ran,
        "once prerequisite T6 completes, queued T7 must automatically drain"
    );
    assert!(
        !violation_file.exists(),
        "Phase 2 must preserve single-slot exclusion"
    );

    for (slug, blocked_by) in [
        ("idle-prereq", vec![]),
        ("permissive-dependent", vec!["T9"]),
    ] {
        let body = serde_json::json!({ "slug": slug, "blocked_by": blocked_by }).to_string();
        let (st, resp) = http_request(addr, "POST", "/api/tasks", Some(&body));
        assert_eq!(st, 201, "create {slug} failed: {resp}");
    }

    let (st_t10, body_t10) = http_request(
        addr,
        "POST",
        "/api/tasks/T10/start",
        Some(r#"{"queue_only":true}"#),
    );
    assert_eq!(
        st_t10, 200,
        "permissive enqueue of T10 with idle T9 failed: {body_t10}"
    );
    let resp_t10: StartTaskResponse = serde_json::from_str(&body_t10).unwrap();
    assert_eq!(resp_t10.status, "queued");
    assert_eq!(resp_t10.idle_prerequisites, vec!["T9"]);
    assert!(resp_t10.message.contains("T9"));

    std::thread::sleep(Duration::from_millis(350));
    assert!(
        !std::fs::read_to_string(&order_log)
            .unwrap_or_default()
            .lines()
            .any(|l| l == "T10"),
        "dispatcher must not launch T10 while prerequisite T9 is idle"
    );

    let (list_st2, list_body2) = http_request(addr, "GET", "/api/tasks", None);
    assert_eq!(list_st2, 200);
    let cards2: Vec<serde_json::Value> = serde_json::from_str(&list_body2).unwrap();
    let t10_card = cards2.iter().find(|c| c["code"] == "T10").unwrap();
    assert_eq!(t10_card["queued"], true);
    assert_eq!(t10_card["queue_state"], "queued_awaiting_prerequisites");
    assert!(t10_card["queue_hold_reason"]
        .as_str()
        .unwrap_or("")
        .contains("T9"));

    let (st_t9, body_t9) = http_request(addr, "POST", "/api/tasks/T9/start", None);
    assert_eq!(st_t9, 200, "start T9 failed: {body_t9}");

    let t9_and_t10_drained = wait_for(
        || {
            let log = std::fs::read_to_string(&order_log).unwrap_or_default();
            log.lines().any(|l| l == "T9")
                && log.lines().any(|l| l == "T10")
                && db.queued_tasks().map(|q| q.is_empty()).unwrap_or(false)
                && SlotManager::occupied_slot_count(&slots_dir) == 0
        },
        Duration::from_secs(6),
    );
    assert!(
        t9_and_t10_drained,
        "queued T10 must drain automatically once prerequisite T9 completes"
    );

    stop_signal.store(true, Ordering::Relaxed);
    server_thread
        .join()
        .expect("join serve_loop thread")
        .expect("serve_loop clean exit");
}
