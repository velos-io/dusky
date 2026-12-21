//! T317 offline regression suite: reproduces the single-slot queue stall (T316 D1/D2)
//! and records the AC-2 state matrix empirically.
//!
//! Uses a local fake runner executable via `DUSKY_BIN` so no live LLM provider,
//! credentials, or network access is required. All phases run sequentially inside
//! one `#[test]` because `DUSKY_BIN` is process-global environment state (design DD-1).
//!
//! Phase order matters: the control phase proves harness soundness, the matrix rows
//! record which planted states suppress the drain today, and the red gate runs last so
//! a single execution against unfixed code produces all evidence before failing on the
//! recorded reason (design DD-5).

#![cfg(unix)]

use dusky_core::db::SqliteStore;
use dusky_core::server::{HttpServer, ServerConfig, StartTaskResponse, WebExecutionContext};
use dusky_core::slot::SlotManager;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Observation window for matrix rows: 14 dispatch ticks at 250 ms (design DD-7).
const ROW_WINDOW: Duration = Duration::from_millis(3_500);
/// Observation window for the control and red-gate phases (t279 budget).
const GATE_WINDOW: Duration = Duration::from_secs(10);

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

fn write_fake_worker(script_path: &Path, active_lock_dir: &Path, violation_file: &Path) {
    // The worker parses `--flow <CODE>` and `--dir <ACTIVE_DIR>`, enforces single-slot
    // mutual exclusion via atomic `mkdir`, sleeps briefly so queued requests accumulate,
    // logs its execution order inside `$ACTIVE_DIR/execution-order.log`, and marks the
    // task TASK_COMPLETED in index.json.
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
ORDER_LOG="$ACTIVE_DIR/execution-order.log"

if ! mkdir "$LOCK_DIR" 2>/dev/null; then
    printf 'concurrent execution detected for %s\n' "$CODE" >> "$VIOLATION"
fi

# Give the client time to enqueue tasks behind the running one while it holds slot 0.
sleep 0.12

printf '%s\n' "$CODE" >> "$ORDER_LOG"

python3 - "$ACTIVE_DIR/index.json" "$CODE" <<'PY'
import json, os, sys, tempfile
index_path, code = sys.argv[1], sys.argv[2]
with open(index_path, "r", encoding="utf-8") as f:
    tasks = json.load(f)
for t in tasks:
    if t.get("code") == code:
        t["status"] = "TASK_COMPLETED"
        t["stage"] = "TASK_COMPLETED"
        t["paused"] = False
        t.pop("pid", None)
        t["last_updated"] = "2026-12-19T00:00:00Z"
        break
fd, tmp = tempfile.mkstemp(prefix=".index.json.", dir=os.path.dirname(index_path))
with os.fdopen(fd, "w", encoding="utf-8") as f:
    json.dump(tasks, f, indent=2)
os.replace(tmp, index_path)
PY

rmdir "$LOCK_DIR" 2>/dev/null || true
exit 0
"#,
        active_lock_dir = active_lock_dir.display(),
        violation_file = violation_file.display(),
    );
    std::fs::write(script_path, script).expect("write fake worker script");
    let mut perms = std::fs::metadata(script_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(script_path, perms).expect("chmod +x fake worker");
}

/// One isolated environment per phase (design DD-2): fresh tempdir, SQLite store with
/// `parallelism = 1`, ephemeral-port server and its serve_loop thread.
struct PhaseEnv {
    _tmp: tempfile::TempDir,
    db: SqliteStore,
    addr: SocketAddr,
    active_dir: PathBuf,
    order_log: PathBuf,
    stop_signal: Arc<AtomicBool>,
    server_thread: std::thread::JoinHandle<dusky_core::Result<()>>,
}

impl PhaseEnv {
    fn new(provider_id: String) -> Self {
        let tmp = tempfile::tempdir().expect("create tempdir");
        let repo_root = tmp.path().join("repo");
        let active_dir = repo_root.join("agent-work").join("log");
        std::fs::create_dir_all(&active_dir).unwrap();

        let order_log = active_dir.join("execution-order.log");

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

        Self {
            _tmp: tmp,
            db,
            addr,
            active_dir,
            order_log,
            stop_signal,
            server_thread,
        }
    }

    fn index_path(&self) -> PathBuf {
        self.active_dir.join("index.json")
    }

    /// Create tasks through the HTTP API so canonical entries exist with auto-assigned
    /// codes (design DD-3: no invented codes, allocation stays T1..T(N)).
    fn create_tasks(&self, slugs: &[&str]) -> Vec<String> {
        let mut codes = Vec::new();
        for slug in slugs {
            let body = serde_json::json!({ "slug": slug }).to_string();
            let (status, resp) = http_request(self.addr, "POST", "/api/tasks", Some(&body));
            assert_eq!(status, 201, "create {slug} failed: {resp}");
            let card: serde_json::Value = serde_json::from_str(&resp)
                .unwrap_or_else(|e| panic!("parse create {slug}: {e}: {resp}"));
            codes.push(
                card["code"]
                    .as_str()
                    .expect("created task carries its code")
                    .to_string(),
            );
        }
        codes
    }

    /// Start the first task (runs, occupies the sole slot) and queue the rest behind it.
    fn start_first_and_queue_rest(&self, codes: &[String]) -> Vec<String> {
        let (st1, body1) = http_request(
            self.addr,
            "POST",
            &format!("/api/tasks/{}/start", codes[0]),
            None,
        );
        assert_eq!(st1, 200, "start {} failed: {body1}", codes[0]);
        let start1: StartTaskResponse =
            serde_json::from_str(&body1).expect("parse first start response");
        assert_eq!(
            start1.status, "running",
            "{} must run immediately",
            codes[0]
        );

        let mut queued = Vec::new();
        for code in &codes[1..] {
            let (st, body) =
                http_request(self.addr, "POST", &format!("/api/tasks/{code}/start"), None);
            assert_eq!(st, 200, "queue {code} failed: {body}");
            let resp: StartTaskResponse =
                serde_json::from_str(&body).expect("parse queued response");
            assert_eq!(
                resp.status, "queued",
                "{code} must queue while {} occupies the sole slot",
                codes[0]
            );
            queued.push(code.clone());
        }
        queued
    }

    /// Patch fields on one index.json entry atomically (design DD-3). Used to plant the
    /// historical states under test; the entry itself is never started or queued.
    fn patch_entry(&self, code: &str, fields: serde_json::Value) {
        let path = self.index_path();
        for attempt in 0..2 {
            let raw = std::fs::read_to_string(&path).expect("index.json readable");
            let mut tasks: Vec<serde_json::Value> =
                serde_json::from_str(&raw).unwrap_or_else(|e| panic!("index.json parses: {e}"));
            let entry = tasks
                .iter_mut()
                .find(|t| t["code"] == code)
                .unwrap_or_else(|| panic!("planted entry {code} present in index.json"));
            let obj = entry.as_object_mut().expect("entry is a JSON object");
            for (key, value) in fields.as_object().expect("fields are a JSON object") {
                obj.insert(key.clone(), value.clone());
            }
            let staged = path.with_extension("json.t317-staged");
            std::fs::write(&staged, serde_json::to_string_pretty(&tasks).unwrap())
                .expect("stage patched index.json");
            std::fs::rename(&staged, &path).expect("atomically replace index.json");

            // Sanity check (design DD-6): the plant must survive at least two dispatch
            // ticks before any observation begins; a clobbered plant is retried once.
            std::thread::sleep(Duration::from_millis(600));
            let reloaded: Vec<serde_json::Value> = serde_json::from_str(
                &std::fs::read_to_string(&path).expect("index.json still readable"),
            )
            .expect("index.json parses after patch");
            let persisted = reloaded
                .iter()
                .find(|t| t["code"] == code)
                .map(|t| {
                    fields
                        .as_object()
                        .unwrap()
                        .keys()
                        .all(|key| t[key] == fields[key])
                })
                .unwrap_or(false);
            if persisted {
                return;
            }
            assert_eq!(
                attempt, 0,
                "planted state for {code} did not persist after retry"
            );
        }
    }

    /// Create the `.waiting-answer` marker file in a planted entry's task directory.
    fn plant_waiting_answer_file(&self, code: &str, slug: &str) {
        let dir = self.active_dir.join(format!("{code}-{slug}"));
        std::fs::create_dir_all(&dir).expect("create planted task dir");
        std::fs::write(dir.join(".waiting-answer"), "waiting\n").expect("plant .waiting-answer");
    }

    fn order_log_lines(&self) -> Vec<String> {
        std::fs::read_to_string(&self.order_log)
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default()
    }

    /// True when every queued target has executed: the order log holds them all, the
    /// SQLite queue is empty and no slot remains occupied.
    fn drain_complete(&self, expected_codes: &[String]) -> bool {
        let executed = self.order_log_lines();
        expected_codes
            .iter()
            .all(|code| executed.iter().any(|line| line == code))
            && self
                .db
                .queued_tasks()
                .map(|q| q.is_empty())
                .unwrap_or(false)
            && SlotManager::occupied_slot_count(&SlotManager::slots_dir(&self.active_dir)) == 0
    }

    fn stop_join(self) {
        self.stop_signal.store(true, Ordering::Relaxed);
        self.server_thread
            .join()
            .expect("join serve_loop thread")
            .expect("serve_loop clean exit");
    }
}

/// A matrix row definition (design §6): the six FR-2-pinned states are hard-asserted to
/// not suppress; the probe rows are observation-only because their post-T318 semantics
/// belong to T318's requirement phase (design DD-4).
struct MatrixRow {
    name: &'static str,
    /// Fields patched onto the planted historical entry in index.json.
    fields: serde_json::Value,
    /// Slug of the planted task; also determines its `{code}-{slug}` directory.
    slug: &'static str,
    /// Plant a `.waiting-answer` file in the planted entry's task directory.
    waiting_answer_file: bool,
    /// Hard-assert non-suppression (FR-2 pins these both today and after T318).
    assert_no_suppression: bool,
}

fn matrix_rows() -> Vec<MatrixRow> {
    vec![
        MatrixRow {
            name: "COMPLETED",
            fields: serde_json::json!({ "status": "COMPLETED" }),
            slug: "plant-completed",
            waiting_answer_file: false,
            assert_no_suppression: true,
        },
        MatrixRow {
            name: "TASK_COMPLETED",
            fields: serde_json::json!({ "status": "TASK_COMPLETED" }),
            slug: "plant-task-completed",
            waiting_answer_file: false,
            assert_no_suppression: true,
        },
        MatrixRow {
            name: "CLOSED",
            fields: serde_json::json!({ "status": "CLOSED" }),
            slug: "plant-closed",
            waiting_answer_file: false,
            assert_no_suppression: true,
        },
        MatrixRow {
            name: "archived",
            fields: serde_json::json!({ "archived": true }),
            slug: "plant-archived",
            waiting_answer_file: false,
            assert_no_suppression: true,
        },
        MatrixRow {
            name: "deleted",
            fields: serde_json::json!({ "deleted_at": "2026-12-19T00:00:00Z" }),
            slug: "plant-deleted",
            waiting_answer_file: false,
            assert_no_suppression: true,
        },
        MatrixRow {
            name: "paused-alone",
            fields: serde_json::json!({ "status": "REQUIREMENT_IN_PROGRESS", "paused": true }),
            slug: "plant-paused",
            waiting_answer_file: false,
            assert_no_suppression: true,
        },
        MatrixRow {
            name: "FAILED-bare",
            fields: serde_json::json!({ "status": "FAILED" }),
            slug: "plant-failed",
            waiting_answer_file: false,
            assert_no_suppression: false,
        },
        MatrixRow {
            name: "TIMED_OUT-bare",
            fields: serde_json::json!({ "status": "TIMED_OUT" }),
            slug: "plant-timed-out",
            waiting_answer_file: false,
            assert_no_suppression: false,
        },
        MatrixRow {
            name: "VERIFY_FAIL-bare",
            fields: serde_json::json!({ "status": "VERIFY_FAIL" }),
            slug: "plant-verify-fail",
            waiting_answer_file: false,
            assert_no_suppression: false,
        },
        MatrixRow {
            name: "QUALITY_GATE_FAIL-bare",
            fields: serde_json::json!({ "status": "QUALITY_GATE_FAIL" }),
            slug: "plant-quality-gate-fail",
            waiting_answer_file: false,
            assert_no_suppression: false,
        },
        MatrixRow {
            name: "userInput-waiting-on-COMPLETED",
            fields: serde_json::json!({ "status": "COMPLETED", "userInput": "waiting" }),
            slug: "plant-user-input-waiting",
            waiting_answer_file: false,
            assert_no_suppression: false,
        },
        MatrixRow {
            name: ".waiting-answer-file-on-COMPLETED",
            fields: serde_json::json!({ "status": "COMPLETED" }),
            slug: "plant-waiting-answer-file",
            waiting_answer_file: true,
            assert_no_suppression: false,
        },
    ]
}

#[test]
fn test_t317_queue_stall_red_reproduces_single_slot_hold() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let worker_script = tmp.path().join("fake-dusky-worker.sh");
    let active_lock_dir = tmp.path().join("active-worker.lock");
    let violation_file = tmp.path().join("concurrency-violation.log");
    write_fake_worker(&worker_script, &active_lock_dir, &violation_file);

    // Guarantee an accessible provider even in minimal environments without modifying host tools.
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

    // ---- Phase A: control — a clean index drains all four targets in strict FIFO order.
    {
        let env = PhaseEnv::new(provider_id.clone());
        let codes = env.create_tasks(&["first", "second", "third", "fourth"]);
        assert_eq!(codes, vec!["T1", "T2", "T3", "T4"], "control phase codes");
        env.start_first_and_queue_rest(&codes);

        let drained = wait_for(|| env.drain_complete(&codes), GATE_WINDOW);
        assert!(
            drained,
            "control: all 4 queued tasks must drain automatically; order={:?}, queue={:?}, slots={:?}",
            env.order_log_lines(),
            env.db.queued_tasks().unwrap_or_default(),
            SlotManager::list_active_slots(&SlotManager::slots_dir(&env.active_dir))
        );
        assert_eq!(
            env.order_log_lines(),
            vec!["T1", "T2", "T3", "T4"],
            "control: single-slot queue must drain in strict FIFO order"
        );
        assert!(
            !violation_file.exists(),
            "control: parallelism=1 must never execute two tasks concurrently: {}",
            std::fs::read_to_string(&violation_file).unwrap_or_default()
        );
        env.stop_join();
    }

    // ---- Phases B–M: the AC-2 state matrix, one isolated environment per row.
    for row in matrix_rows() {
        let env = PhaseEnv::new(provider_id.clone());
        let codes = env.create_tasks(&["target-a", "target-b", row.slug]);
        // The planted historical entry is the last created task; drain targets are T1/T2.
        let plant_code = codes.last().cloned().expect("plant code");
        assert_eq!(codes, vec!["T1", "T2", "T3"], "{} phase codes", row.name);

        env.start_first_and_queue_rest(&codes[..2]);
        env.patch_entry(&plant_code, row.fields.clone());
        if row.waiting_answer_file {
            env.plant_waiting_answer_file(&plant_code, row.slug);
        }

        let drained = wait_for(
            || env.drain_complete(&["T1".to_string(), "T2".to_string()]),
            ROW_WINDOW,
        );
        println!("row={} suppresses={}", row.name, !drained);
        if row.assert_no_suppression {
            assert!(
                drained,
                "matrix row {}: FR-2 pins this state as never holding the single slot, \
                 but it suppressed the drain; order={:?}, queue={:?}",
                row.name,
                env.order_log_lines(),
                env.db.queued_tasks().unwrap_or_default()
            );
        }
        assert!(
            !violation_file.exists(),
            "matrix row {}: parallelism=1 must never execute two tasks concurrently: {}",
            row.name,
            std::fs::read_to_string(&violation_file).unwrap_or_default()
        );
        env.stop_join();
    }

    // ---- Phase L (red gate, AC-1): a historical FAILED+paused entry must not hold the
    // slot. This is the faithful production shape (FlowEngine auto-pauses on failure) and
    // the state T316 FR-2 / T318 pin as never holding. It fails against 943a5f5 for the
    // recorded reason: the guard's status check fires regardless of `paused` (D1/D2).
    {
        let env = PhaseEnv::new(provider_id.clone());
        let codes = env.create_tasks(&["red-a", "red-b", "red-c", "red-d", "plant-failed-paused"]);
        assert_eq!(codes.len(), 5, "red gate creates five tasks");
        let plant_code = codes.last().cloned().expect("plant code");

        env.start_first_and_queue_rest(&codes[..4]);
        env.patch_entry(
            &plant_code,
            serde_json::json!({ "status": "FAILED", "paused": true }),
        );

        let targets: Vec<String> = codes[..4].to_vec();
        let drained = wait_for(|| env.drain_complete(&targets), GATE_WINDOW);
        assert!(
            drained,
            "AC-1 red gate: with parallelism=1 all 4 queued tasks must execute automatically \
             after the first completes, in strict FIFO order, with no manual dispatch call. \
             A historical FAILED+paused entry suppressed the drain (D1/D2). \
             order={:?}, queue={:?}, slots={:?}",
            env.order_log_lines(),
            env.db.queued_tasks().unwrap_or_default(),
            SlotManager::list_active_slots(&SlotManager::slots_dir(&env.active_dir))
        );
        assert_eq!(
            env.order_log_lines(),
            vec!["T1", "T2", "T3", "T4"],
            "AC-1 red gate: single-slot queue must drain in strict FIFO order"
        );
        assert!(
            !violation_file.exists(),
            "AC-1 red gate: parallelism=1 must never execute two tasks concurrently: {}",
            std::fs::read_to_string(&violation_file).unwrap_or_default()
        );
        env.stop_join();
    }
}
