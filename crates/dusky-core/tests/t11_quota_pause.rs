#![cfg(unix)]

use dusky_core::db::SqliteStore;
use dusky_core::queue::TaskQueue;
use dusky_core::server::{
    HttpServer, QuotaResumeResponse, QuotaStatusResponse, ServerConfig, WebExecutionContext,
};
use dusky_core::slot::SlotManager;
use dusky_core::{ProviderQuotaPolicy, QuotaPauseConfig};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn http_request(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).expect("connect to test HttpServer");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    let payload = body.unwrap_or("");
    let origin = format!("http://127.0.0.1:{}", addr.port());
    let content_type = if payload.is_empty() {
        String::new()
    } else {
        "Content-Type: application/json\r\n".to_string()
    };
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\n{content_type}Content-Length: {len}\r\nConnection: close\r\n\r\n{payload}",
        port = addr.port(),
        len = payload.len()
    );
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read response");
    let (head, resp_body) = raw.split_once("\r\n\r\n").expect("valid HTTP response");
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .expect("status code");
    (status, resp_body.to_string())
}

fn wait_for(predicate: impl Fn() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    predicate()
}

fn write_executable(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

fn start_log_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn init_git_repo(root: &Path) {
    std::fs::create_dir_all(root.join(".git")).unwrap();
}

#[test]
fn test_t11_manual_quota_pause_interrupts_defers_and_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_root = tmp.path().join("repo");
    let active_dir = repo_root.join("agent-work").join("log");
    init_git_repo(&repo_root);
    std::fs::create_dir_all(&active_dir).unwrap();

    let start_log = tmp.path().join("starts.log");
    let worker = tmp.path().join("fake-worker.sh");
    write_executable(
        &worker,
        &format!(
            r#"#!/bin/sh
CODE=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --flow) CODE="$2"; shift 2 ;;
        *) shift ;;
    esac
done
echo "$CODE" >> "{log}"
[ "$CODE" = "T2" ] && exit 0
exec sleep 60
"#,
            log = start_log.display()
        ),
    );

    let bin_dir = tmp.path().join("fake-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    for name in ["gemini", "claude"] {
        write_executable(&bin_dir.join(name), "#!/bin/sh\nexit 0\n");
    }
    let prev_path = std::env::var_os("PATH").unwrap_or_default();
    let mut joined = std::ffi::OsString::from(bin_dir.as_os_str());
    joined.push(":");
    joined.push(&prev_path);
    std::env::set_var("PATH", &joined);
    std::env::set_var("DUSKY_BIN", &worker);

    let db = SqliteStore::open(active_dir.join("dusky.db")).unwrap();
    let mut settings = db.get_app_settings().unwrap();
    settings.parallelism = 3;
    settings.provider = "gemini".to_string();
    db.update_app_settings(&settings).unwrap();

    let server = HttpServer::bind(ServerConfig::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .unwrap()
        .with_db(db.clone())
        .with_execution_context(WebExecutionContext::new(&repo_root, &active_dir));
    let addr = server.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_server = Arc::clone(&stop);
    let server_thread = std::thread::spawn(move || server.serve_loop(stop_for_server, false));

    for slug in ["gemini-job", "claude-job", "gemini-queued"] {
        let body = serde_json::json!({ "slug": slug }).to_string();
        let (st, resp) = http_request(addr, "POST", "/api/tasks", Some(&body));
        assert_eq!(st, 201, "create {slug}: {resp}");
    }
    let (st, resp) = http_request(
        addr,
        "POST",
        "/api/tasks/T2/provider",
        Some(r#"{"provider":"claude"}"#),
    );
    assert_eq!(st, 200, "set provider: {resp}");

    let (st, body) = http_request(addr, "POST", "/api/tasks/T1/start", None);
    assert_eq!(st, 200, "start T1: {body}");
    assert!(wait_for(
        || start_log_lines(&start_log) == vec!["T1"],
        Duration::from_secs(5)
    ));

    let slots_dir = SlotManager::slots_dir(&active_dir);
    let t1_pid = SlotManager::list_active_slots(&slots_dir)
        .into_iter()
        .find(|s| s.task_code == "T1")
        .expect("T1 holds a slot")
        .pid;

    let (st, body) = http_request(
        addr,
        "POST",
        "/api/system/quota-pause",
        Some(r#"{"providers":["gemini"],"reason":"operator pause"}"#),
    );
    assert_eq!(st, 200, "quota pause: {body}");
    let status: QuotaStatusResponse = serde_json::from_str(&body).unwrap();
    assert!(status.latch.active);
    assert_eq!(status.latch.source, "manual");
    assert_eq!(status.latch.snapshot.len(), 1);
    assert_eq!(status.latch.snapshot[0].task_code, "T1");

    assert!(wait_for(
        || SlotManager::list_active_slots(&slots_dir).is_empty(),
        Duration::from_secs(5)
    ));
    assert!(!dusky_core::slot::is_pid_alive(t1_pid));

    let tasks = TaskQueue::load_index(&active_dir.join("index.json")).unwrap();
    let t1 = tasks.iter().find(|t| t.code.as_str() == "T1").unwrap();
    assert_ne!(t1.status.as_str(), "TASK_FAILED");
    assert!(t1.pid.is_none());
    assert!(!t1.paused);
    assert!(db.queued_tasks().unwrap().contains(&"T1".to_string()));

    let (st, body) = http_request(addr, "POST", "/api/tasks/T3/start", None);
    assert_eq!(st, 200, "start T3 during pause: {body}");
    let resp: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(resp["status"], "queued");
    assert!(resp["message"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase()
        .contains("quota pause"));

    let (st, body) = http_request(addr, "POST", "/api/tasks/T2/start", None);
    assert_eq!(st, 200, "start unaffected claude task: {body}");
    let resp: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(resp["status"], "running", "claude must bypass gemini pause");

    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        start_log_lines(&start_log),
        vec!["T1", "T2"],
        "gemini tasks must not be dispatched while latched"
    );

    let (st, body) = http_request(addr, "GET", "/api/tasks", None);
    assert_eq!(st, 200);
    let cards: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
    let t3_card = cards.iter().find(|c| c["code"] == "T3").unwrap();
    assert!(
        t3_card["queue_hold_reason"]
            .as_str()
            .unwrap_or_default()
            .contains("Quota pause active"),
        "hold reason: {t3_card}"
    );

    let (st, body) = http_request(addr, "POST", "/api/system/quota-resume", None);
    assert_eq!(st, 200, "quota resume: {body}");
    let resumed: QuotaResumeResponse = serde_json::from_str(&body).unwrap();
    assert!(!resumed.latch.active);
    assert!(resumed.resumed_tasks.contains(&"T1".to_string()));

    assert!(
        wait_for(
            || start_log_lines(&start_log)
                .iter()
                .filter(|c| *c == "T1")
                .count()
                == 2,
            Duration::from_secs(10)
        ),
        "resume must relaunch the interrupted task: {:?}",
        start_log_lines(&start_log)
    );
    assert!(
        db.queued_tasks().unwrap().contains(&"T3".to_string()),
        "deferred task stays queued behind the shared worktree"
    );

    let (st, _) = http_request(
        addr,
        "POST",
        "/api/system/quota-pause",
        Some(r#"{"providers":["all"]}"#),
    );
    assert_eq!(st, 200);
    let (st, body) = http_request(
        addr,
        "POST",
        "/api/system/quota-pause",
        Some(r#"{"providers":["bogus"]}"#),
    );
    assert_eq!(st, 400, "unknown provider must be rejected: {body}");

    stop.store(true, Ordering::SeqCst);
    let _ = server_thread.join();
    std::env::set_var("PATH", prev_path);
    std::env::remove_var("DUSKY_BIN");
}

fn quota_settings(store: &SqliteStore, gemini: ProviderQuotaPolicy) -> dusky_core::AppSettings {
    let mut settings = store.get_app_settings().unwrap();
    settings.quota_pause = QuotaPauseConfig {
        enabled: true,
        gemini,
        ..QuotaPauseConfig::default()
    };
    store.update_app_settings(&settings).unwrap();
    settings
}

#[test]
fn test_t11_hour_window_enters_and_auto_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    quota_settings(
        &store,
        ProviderQuotaPolicy {
            mode: "hour_window".to_string(),
            window_start: "09:00".to_string(),
            window_end: "17:00".to_string(),
            ..ProviderQuotaPolicy::default()
        },
    );
    let midnight = 1_700_000_000 - 1_700_000_000 % 86_400;

    HttpServer::tick_quota_pause_at(
        Some(&store),
        Some(tmp.path()),
        None,
        None,
        midnight + 12 * 3600,
        false,
    );
    let latch = store.get_quota_pause_latch().unwrap();
    assert!(latch.active);
    assert_eq!(latch.source, "hour_window");
    assert_eq!(latch.providers, vec!["gemini".to_string()]);
    assert!(latch.blocks_provider("gemini"));
    assert!(!latch.blocks_provider("claude"));

    HttpServer::tick_quota_pause_at(
        Some(&store),
        Some(tmp.path()),
        None,
        None,
        midnight + 18 * 3600,
        false,
    );
    let latch = store.get_quota_pause_latch().unwrap();
    assert!(!latch.active);
    assert!(latch.until.is_some());
}

#[test]
fn test_t11_finops_probe_enters_before_hard_error_and_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(tmp.path().join("dusky.db")).unwrap();
    let probe = tmp.path().join("probe.sh");
    write_executable(&probe, "#!/bin/sh\necho '{\"remaining_pct\": 4}'\n");
    quota_settings(
        &store,
        ProviderQuotaPolicy {
            mode: "finops".to_string(),
            min_remaining_pct: 10,
            probe_command: Some(probe.to_string_lossy().to_string()),
            ..ProviderQuotaPolicy::default()
        },
    );

    HttpServer::tick_quota_pause_at(Some(&store), Some(tmp.path()), None, None, 1_000, true);
    let latch = store.get_quota_pause_latch().unwrap();
    assert!(latch.active);
    assert_eq!(latch.source, "finops");
    assert!(latch.reason.contains("4.0%"), "reason: {}", latch.reason);
    assert!(latch
        .last_probe_summary
        .as_deref()
        .unwrap_or_default()
        .contains("4.0%"));

    write_executable(&probe, "#!/bin/sh\necho '{\"remaining_pct\": 80}'\n");
    HttpServer::tick_quota_pause_at(Some(&store), Some(tmp.path()), None, None, 2_000, true);
    assert!(!store.get_quota_pause_latch().unwrap().active);
}
