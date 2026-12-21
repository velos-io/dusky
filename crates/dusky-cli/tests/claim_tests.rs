//! Two-process offline tests for per-task execution claims (T21).
//!
//! Fake providers are bash stubs. Synchronisation uses `ran-*` rendezvous files and a
//! `release` file, polled with a bounded deadline.
#![cfg(unix)]

use dusky_core::model::{TaskCode, TaskEntry, TaskStatus};
use dusky_core::queue::TaskQueue;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_dusky");
const DEADLINE: Duration = Duration::from_secs(15);

struct Fixture {
    _tmp: tempfile::TempDir,
    ws: PathBuf,
    active: PathBuf,
    stub: PathBuf,
    stub_dir: PathBuf,
}

fn entry(code: &str) -> TaskEntry {
    TaskEntry {
        code: TaskCode::new(code).unwrap(),
        slug: "probe".to_string(),
        title: format!("{} probe", code),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-07T00:00:00Z".to_string(),
        last_updated: "2026-11-07T00:00:00Z".to_string(),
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

impl Fixture {
    fn new(codes: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().to_path_buf();
        let active = ws.join("agent-work/log");
        let mut entries = Vec::new();
        for c in codes {
            let dir = active.join(format!("{}-probe", c));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("requirement-spec.md"), format!("# {}", c)).unwrap();
            entries.push(entry(c));
        }
        TaskQueue::save_index(&active.join("index.json"), &entries).unwrap();

        let stub_dir = ws.join("stub-state");
        fs::create_dir_all(&stub_dir).unwrap();
        let stub = ws.join("fake-qwen.sh");
        fs::write(
            &stub,
            r#"#!/usr/bin/env bash
d="$AGENT_WORK_DIR"
b="$(basename "$d")"
if [ -f "$d/.execution.lock" ]; then echo seen > "$STUB_DIR/lock-seen-$b-$$"; fi
echo "$d" > "$STUB_DIR/ran-$b-$$"
if [ -n "$STUB_BLOCK" ] && [[ "$b" == "$STUB_BLOCK"* ]]; then
  i=0
  while [ ! -f "$STUB_DIR/release" ] && [ "$i" -lt 600 ]; do sleep 0.025; i=$((i+1)); done
fi
echo "stub ok"
"#,
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _tmp: tmp,
            ws,
            active,
            stub,
            stub_dir,
        }
    }

    fn cmd(&self, block: &str, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.current_dir(&self.ws)
            .env("QWEN_BIN", &self.stub)
            .env("STUB_DIR", &self.stub_dir)
            .env("STUB_BLOCK", block)
            .arg("--repo-root")
            .arg(&self.ws)
            .arg("--dir")
            .arg("agent-work/log")
            .args(args);
        c
    }

    fn spawn(&self, block: &str, args: &[&str]) -> Child {
        self.cmd(block, args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn run(&self, block: &str, args: &[&str]) -> Output {
        self.cmd(block, args).output().unwrap()
    }

    fn task_dir(&self, code: &str) -> PathBuf {
        self.active.join(format!("{}-probe", code))
    }

    fn lock(&self, code: &str) -> PathBuf {
        self.task_dir(code).join(".execution.lock")
    }

    fn ran(&self, prefix: &str) -> usize {
        fs::read_dir(&self.stub_dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("ran-{}", prefix))
            })
            .count()
    }

    fn release(&self) {
        fs::write(self.stub_dir.join("release"), "").unwrap();
    }

    fn status(&self, code: &str) -> TaskStatus {
        TaskQueue::load_index(&self.active.join("index.json"))
            .unwrap()
            .into_iter()
            .find(|t| t.code.as_str() == code)
            .unwrap()
            .status
    }
}

fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < DEADLINE, "timed out waiting for {}", what);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn snapshot(dir: &Path) -> (Vec<u8>, Vec<u8>) {
    (
        fs::read(dir.join("response.txt")).unwrap_or_default(),
        fs::read(dir.join("status.state")).unwrap_or_default(),
    )
}

#[test]
fn test_cli_inbox_race_single_provider_entry() {
    let fx = Fixture::new(&["T99"]);
    let mut owner = fx.spawn("T99", &["--provider", "local"]);
    wait_until("owner provider entry", || fx.ran("T99") == 1);
    assert!(fx.lock("T99").is_file());
    let before = snapshot(&fx.task_dir("T99"));

    let loser = fx.run("T99", &["--provider", "local"]);
    assert_eq!(loser.status.code(), Some(0), "{}", text(&loser));
    assert!(text(&loser).contains("busy"), "{}", text(&loser));
    assert_eq!(fx.ran("T99"), 1, "only one provider may enter");
    assert_eq!(snapshot(&fx.task_dir("T99")), before);
    assert!(String::from_utf8_lossy(&before.1).contains("in_progress"));

    fx.release();
    assert!(owner.wait().unwrap().success());
    assert_eq!(fx.status("T99").lifecycle(), TaskStatus::Completed);
    assert!(!fx.lock("T99").exists(), "claim must be released");
    assert!(
        fs::read_dir(&fx.stub_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("lock-seen-T99")),
        "claim must exist while the provider runs"
    );
}

#[test]
fn test_cli_explicit_task_and_flow_lose_to_inbox_owner_with_busy_exit() {
    let fx = Fixture::new(&["T99"]);
    let mut owner = fx.spawn("T99", &["--provider", "local"]);
    wait_until("owner provider entry", || fx.ran("T99") == 1);
    let before = snapshot(&fx.task_dir("T99"));

    for args in [
        vec!["--provider", "local", "--task", "T99", "--skip-inbox"],
        vec!["--provider", "local", "--task", "t99", "--skip-inbox"],
        vec!["--provider", "local", "--flow", "T99"],
        vec!["--provider", "local", "flow", "t99"],
    ] {
        let out = fx.run("T99", &args);
        let msg = text(&out);
        assert_eq!(out.status.code(), Some(75), "{:?}: {}", args, msg);
        assert!(msg.contains(&format!("pid {}", owner.id())), "{}", msg);
        assert!(msg.contains(".execution.lock"), "{}", msg);
    }
    assert_eq!(fx.ran("T99"), 1);
    assert_eq!(snapshot(&fx.task_dir("T99")), before);

    fx.release();
    assert!(owner.wait().unwrap().success());
    assert!(!fx.lock("T99").exists());
}

#[test]
fn test_cli_flow_owner_blocks_inbox_task_and_flow_then_stale_claim_recovers() {
    let fx = Fixture::new(&["T99"]);
    let mut flow_owner = fx.spawn("T99", &["--provider", "local", "--flow", "T99"]);
    wait_until("flow provider entry", || fx.ran("T99") == 1);

    let inbox = fx.run("T99", &["--provider", "local"]);
    assert_eq!(inbox.status.code(), Some(0));
    assert!(text(&inbox).contains("busy"));
    let explicit = fx.run(
        "T99",
        &["--provider", "local", "--task", "T99", "--skip-inbox"],
    );
    assert_eq!(explicit.status.code(), Some(75), "{}", text(&explicit));
    let second_flow = fx.run("T99", &["--provider", "local", "--flow", "T99"]);
    assert_eq!(second_flow.status.code(), Some(75));
    assert_eq!(fx.ran("T99"), 1);

    // Abrupt owner termination leaves a claim naming a dead pid.
    flow_owner.kill().unwrap();
    flow_owner.wait().unwrap();
    assert!(fx.lock("T99").is_file());
    fx.release();

    let recovered = fx.run(
        "T99",
        &["--provider", "local", "--task", "T99", "--skip-inbox"],
    );
    assert_eq!(recovered.status.code(), Some(0), "{}", text(&recovered));
    assert!(
        text(&recovered).contains("recovered stale claim"),
        "{}",
        text(&recovered)
    );
    assert_eq!(fx.status("T99").lifecycle(), TaskStatus::Completed);
    assert!(!fx.lock("T99").exists());
}

#[test]
fn test_cli_live_unreadable_and_foreign_claims_are_not_stolen() {
    let fx = Fixture::new(&["T99"]);
    let lock = fx.lock("T99");
    let bodies = [
        String::new(),
        "not json".to_string(),
        format!(
            "{{\"pid\":{},\"hostname\":\"elsewhere\",\"started_at\":\"t\",\"token\":\"x\",\"entry_point\":\"inbox\"}}",
            4_242_424
        ),
    ];
    for body in bodies {
        fs::write(&lock, &body).unwrap();
        let out = fx.run(
            "",
            &["--provider", "local", "--task", "T99", "--skip-inbox"],
        );
        assert_eq!(out.status.code(), Some(75), "{}", text(&out));
        assert!(text(&out).contains("only after confirming"));
        assert_eq!(fx.ran("T99"), 0);
        assert_eq!(fs::read_to_string(&lock).unwrap(), body);
    }
}

#[test]
fn test_cli_claim_released_after_provider_failure_and_in_progress_resumes() {
    let fx = Fixture::new(&["T99"]);
    let mut failing = fx.cmd(
        "",
        &["--provider", "local", "--task", "T99", "--skip-inbox"],
    );
    failing.env("QWEN_BIN", "/nonexistent/qwen");
    let out = failing.output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(!fx.lock("T99").exists());

    // Fallback chain failure also releases.
    let mut chain = fx.cmd(
        "",
        &[
            "--provider",
            "local",
            "--fallback",
            "claude",
            "--task",
            "T99",
            "--skip-inbox",
        ],
    );
    chain
        .env("QWEN_BIN", "/nonexistent/qwen")
        .env("CLAUDE_BIN", "/nonexistent/claude");
    assert_eq!(chain.output().unwrap().status.code(), Some(1));
    assert!(!fx.lock("T99").exists());

    // Interrupted work (`in_progress`, no claim file) resumes.
    fs::write(
        fx.task_dir("T99").join("status.state"),
        "STATUS=\"in_progress\"\n",
    )
    .unwrap();
    let resumed = fx.run("", &["--provider", "local"]);
    assert_eq!(resumed.status.code(), Some(0), "{}", text(&resumed));
    assert_eq!(fx.ran("T99"), 1);
    assert_eq!(fx.status("T99").lifecycle(), TaskStatus::Completed);
    assert!(!fx.lock("T99").exists());
}

#[test]
fn test_cli_distinct_tasks_and_index_updates_proceed_while_provider_blocked() {
    let fx = Fixture::new(&["T99", "T98"]);
    let mut owner = fx.spawn(
        "T99",
        &["--provider", "local", "--task", "T99", "--skip-inbox"],
    );
    wait_until("T99 provider entry", || fx.ran("T99") == 1);

    let other = fx.run(
        "T99",
        &["--provider", "local", "--task", "T98", "--skip-inbox"],
    );
    assert_eq!(other.status.code(), Some(0), "{}", text(&other));
    assert_eq!(fx.status("T98").lifecycle(), TaskStatus::Completed);

    let index = fx.active.join("index.json");
    TaskQueue::upsert_task(&index, entry("T97")).unwrap();
    assert!(TaskQueue::complete_task(
        &index,
        &TaskCode::new("T99").unwrap(),
        None,
        "2026-11-07T01:00:00Z",
        None,
    )
    .unwrap());
    assert!(fx.lock("T99").is_file(), "owner still running");

    fx.release();
    assert!(owner.wait().unwrap().success());
    let tasks = TaskQueue::load_index(&index).unwrap();
    assert_eq!(tasks.len(), 3, "insert must survive the owner's completion");
    assert!(!fx.lock("T99").exists());
}
