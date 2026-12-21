use dusky_core::claim::{acquire, EntryPoint};
use dusky_core::flow::FlowEngine;
use dusky_core::mcp::McpConfigResolver;
use dusky_core::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use dusky_core::queue::TaskQueue;
use dusky_core::status_log::StatusLog;
use dusky_core::traits::SystemClock;
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

static INTEGRATION_ENV_LOCK: Mutex<()> = Mutex::new(());

fn integration_env_lock() -> MutexGuard<'static, ()> {
    INTEGRATION_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Pin the active queue to `<workspace>/agent-work/log` for CLI integration tests.
fn scaffold_in_repo_agent_work_log(workspace: &Path) {
    let log = workspace.join("agent-work/log");
    fs::create_dir_all(&log).unwrap();
    let index = log.join("index.json");
    if !index.is_file() {
        fs::write(&index, "[]").unwrap();
    }
}

#[test]
fn test_mcp_discrete_argument_construction() {
    let _env = integration_env_lock();
    let mut args: Vec<OsString> = vec![OsString::from("claude")];
    let config_path = Path::new("/var/workspace with spaces/.mcp.json");

    McpConfigResolver::append_claude_args(&mut args, Some(config_path));

    // Verify option and path are two distinct argv elements
    assert_eq!(args.len(), 3);
    assert_eq!(args[0], "claude");
    assert_eq!(args[1], "--mcp-config");
    assert_eq!(args[2], "/var/workspace with spaces/.mcp.json");
}

#[test]
fn test_flow_gate_verdict_rejection() {
    let _env = integration_env_lock();
    let mut status_log = StatusLog::default();
    status_log.set_stage_status(StageKind::Verify, "complete", Some("fail"), None, None);

    // Flow gate should refuse skipping a failed gate stage
    let skip = FlowEngine::can_skip_stage(StageKind::Verify, &status_log);
    assert!(skip.is_err());
}

#[test]
fn test_task_queue_synchronization() {
    let _env = integration_env_lock();
    let tmp_dir = tempfile::tempdir().unwrap();
    let index_file = tmp_dir.path().join("index.json");

    let initial_task = TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "test-task".to_string(),
        title: "Test Task Title".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-01-01T00:00:00Z".to_string(),
        last_updated: "2026-01-01T00:00:00Z".to_string(),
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
    };

    TaskQueue::save_index(&index_file, &[initial_task]).unwrap();

    let mut loaded = TaskQueue::load_index(&index_file).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].status.lifecycle(), TaskStatus::Pending);

    let updated = TaskQueue::sync_task_completion(
        &mut loaded,
        &TaskCode::new("T99").unwrap(),
        Some("abc1234".to_string()),
        "2026-01-01T01:00:00Z",
    );
    assert!(updated);
    assert_eq!(loaded[0].status.lifecycle(), TaskStatus::Completed);
    assert_eq!(loaded[0].commit.as_deref(), Some("abc1234"));

    TaskQueue::save_index(&index_file, &loaded).unwrap();
    let reloaded = TaskQueue::load_index(&index_file).unwrap();
    assert_eq!(reloaded[0].status.lifecycle(), TaskStatus::Completed);
}

#[test]
fn test_status_log_preservation_and_parsing() {
    let _env = integration_env_lock();
    let content = r#"task:
  code: "T14"
  slug: "migrate-orchestrator-to-rust"
  status: "complete"
  created: "2026-11-07T05:50:12Z"
requirement:
  status: "complete"
  rounds: "3"
design:
  status: "complete"
  phases: "4"
"#;

    let tmp = tempfile::NamedTempFile::new().unwrap();
    fs::write(tmp.path(), content).unwrap();

    let mut log = StatusLog::load_from_file(tmp.path()).unwrap();
    assert_eq!(log.get_stage_status(StageKind::Task), "complete");
    assert_eq!(log.get_stage_status(StageKind::Requirement), "complete");
    assert_eq!(log.get_stage_status(StageKind::Design), "complete");
    assert_eq!(log.get_stage_status(StageKind::Implement), "pending");

    log.set_stage_status(
        StageKind::Implement,
        "complete",
        None,
        None,
        Some("2026-11-07T06:00:00Z"),
    );
    log.save_to_file(tmp.path()).unwrap();

    let reloaded = StatusLog::load_from_file(tmp.path()).unwrap();
    assert_eq!(reloaded.get_stage_status(StageKind::Implement), "complete");
}

#[test]
fn test_cli_help_documents_codex_and_bash_compatible_flags() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let output = Command::new(bin).arg("--help").output().unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--provider <NAME>"));
    assert!(stdout.contains("openai"));
    assert!(stdout.contains("codex"));
    assert!(stdout.contains("--flow [<CODE>]"));
    assert!(stdout.contains("-t, --task <CODE>"));
    assert!(stdout.contains("--fallback <NAME>"));
    assert!(stdout.contains("--strategy <NAME>"));
}

#[cfg(unix)]
#[test]
fn test_cli_codex_provider_fallback_and_file_execution() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    scaffold_in_repo_agent_work_log(workspace);

    let bin_dir = workspace.join("bin with spaces");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_codex = bin_dir.join("codex");
    let captured_args = workspace.join("captured_args.txt");

    let script = format!(
        "#!/usr/bin/env bash\nset -euo pipefail\nprintf '%s\\n' \"$@\" > \"{}\"\necho \"Codex fake execution OK\"\n",
        captured_args.display()
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let custom_task = workspace.join("custom-task.md");
    fs::write(&custom_task, "Implement Rust feature parity").unwrap();
    fs::write(workspace.join(".mcp.json"), "{\"mcpServers\":{}}").unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CODEX_BIN", &fake_codex)
        .env("CODEX_SANDBOX", "workspace-write")
        .env("AGENT_MODEL_OPENAI", "o3-mini")
        .env("CLAUDE_BIN", "/nonexistent/claude-binary")
        .args([
            "--provider",
            "claude",
            "--fallback",
            "codex",
            "--file",
            custom_task.to_str().unwrap(),
            "--skip-inbox",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("claude CLI not found"));
    assert!(stdout.contains("primary provider (claude) failed — cascading to fallback (openai)"));
    assert!(stdout.contains("codex (o3-mini)"));
    assert!(stdout.contains("openai/codex uses ~/.codex/config.toml (codex mcp)"));

    let args_content = fs::read_to_string(&captured_args).unwrap();
    let args: Vec<&str> = args_content.lines().collect();
    assert_eq!(args[0], "exec");
    assert_eq!(args[1], "-s");
    assert_eq!(args[2], "workspace-write");
    assert_eq!(args[3], "-m");
    assert_eq!(args[4], "o3-mini");
    assert_eq!(args[5], "--");
    assert!(args.iter().any(|line| line.contains("custom-task.md")));

    let done_dir = workspace.join("agent-work/log/.done");
    let state_path = fs::read_dir(&done_dir)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.file_name().to_string_lossy().starts_with("custom-task"))
        .map(|e| e.path().join("status.state"))
        .expect("status.state must exist in custom-task work dir");
    assert!(state_path.is_file());
    let state_content = fs::read_to_string(state_path).unwrap();
    assert!(state_content.contains("STATUS=\"done\""));
}

#[test]
fn test_cli_concurrent_processes_complete_different_tasks_without_lost_updates() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-first-task");
    let t2_dir = active_dir.join("T2-second-task");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::create_dir_all(&t2_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();
    fs::write(t2_dir.join("requirement-spec.md"), "# T2").unwrap();

    let tasks = vec![
        TaskEntry {
            code: TaskCode::new("T1").unwrap(),
            slug: "first-task".to_string(),
            title: "First Task".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-07T00:00:00Z".to_string(),
            last_updated: "2026-11-07T00:00:00Z".to_string(),
            description: Some("First description".to_string()),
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
        },
        TaskEntry {
            code: TaskCode::new("T2").unwrap(),
            slug: "second-task".to_string(),
            title: "Second Task".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-07T00:00:00Z".to_string(),
            last_updated: "2026-11-07T00:00:00Z".to_string(),
            description: Some("Second description".to_string()),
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
        },
    ];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    // Spawn two OS processes concurrently completing T1 and T2
    let child1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args(["flow", "T1"])
        .spawn()
        .unwrap();
    let child2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args(["flow", "T2"])
        .spawn()
        .unwrap();

    let out1 = child1.wait_with_output().unwrap();
    let out2 = child2.wait_with_output().unwrap();
    assert!(out1.status.success());
    assert!(out2.status.success());

    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated.len(), 2);
    assert_eq!(updated[0].code.as_str(), "T1");
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
    assert_eq!(updated[0].description.as_deref(), Some("First description"));
    assert_eq!(updated[1].code.as_str(), "T2");
    assert_eq!(updated[1].status.lifecycle(), TaskStatus::Completed);
    assert_eq!(
        updated[1].description.as_deref(),
        Some("Second description")
    );
}

#[test]
fn test_cli_reports_error_and_withholds_success_when_index_persistence_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-broken-index");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    // Write corrupted index.json so persistence fails
    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "{ corrupted json ").unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args(["flow", "T1"])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "CLI must exit non-zero when index update fails"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains("completed successfully"),
        "CLI must not claim successful completion when index persistence fails"
    );
    assert!(
        stderr.contains("Flow failed:"),
        "CLI must emit actionable failure diagnostic on stderr: {}",
        stderr
    );
}

#[test]
fn test_cli_mcp_init_preserves_settings_and_merges_servers() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let mcp_json = r#"{"mcpServers":{"fixture":{"command":"offline-fixture"}}}"#;
    fs::write(workspace.join(".mcp.json"), mcp_json).unwrap();

    // 1. Test Gemini provider settings preservation and merge
    let gemini_dir = workspace.join(".gemini");
    fs::create_dir_all(&gemini_dir).unwrap();
    let initial_settings = r#"{"theme":"sentinel","security":{"sentinel":true},"mcpServers":{"existing":{"command":"keep-me"}}}"#;
    fs::write(gemini_dir.join("settings.json"), initial_settings).unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("mcp: .mcp.json"));

    let gemini_res: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(gemini_dir.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(gemini_res["theme"], "sentinel");
    assert_eq!(gemini_res["security"]["sentinel"], true);
    assert_eq!(gemini_res["mcpServers"]["existing"]["command"], "keep-me");
    assert_eq!(
        gemini_res["mcpServers"]["fixture"]["command"],
        "offline-fixture"
    );

    // 2. Test Local/Qwen provider settings preservation and merge
    let qwen_dir = workspace.join(".qwen");
    fs::create_dir_all(&qwen_dir).unwrap();
    fs::write(qwen_dir.join("settings.json"), initial_settings).unwrap();

    let output_qwen = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("local")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert!(output_qwen.status.success());
    let qwen_res: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(qwen_dir.join("settings.json")).unwrap()).unwrap();
    assert_eq!(qwen_res["theme"], "sentinel");
    assert_eq!(qwen_res["security"]["sentinel"], true);
    assert_eq!(qwen_res["mcpServers"]["existing"]["command"], "keep-me");
    assert_eq!(
        qwen_res["mcpServers"]["fixture"]["command"],
        "offline-fixture"
    );
}

#[test]
fn test_cli_mcp_init_collision_precedence() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let mcp_json = r#"{"mcpServers":{"shared":{"command":"project-cmd"}}}"#;
    fs::write(workspace.join(".mcp.json"), mcp_json).unwrap();

    let gemini_dir = workspace.join(".gemini");
    fs::create_dir_all(&gemini_dir).unwrap();
    let initial = r#"{"mcpServers":{"shared":{"command":"existing-cmd"}}}"#;
    fs::write(gemini_dir.join("settings.json"), initial).unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert!(output.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(gemini_dir.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(parsed["mcpServers"]["shared"]["command"], "project-cmd");
}

#[test]
fn test_cli_mcp_init_scaffolds_missing_settings_directory() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let mcp_json = r#"{"mcpServers":{"srv":{"command":"offline-fixture"}}}"#;
    fs::write(workspace.join(".mcp.json"), mcp_json).unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert!(output.status.success());
    let settings_file = workspace.join(".gemini/settings.json");
    assert!(settings_file.is_file());
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&settings_file).unwrap()).unwrap();
    assert_eq!(parsed["mcpServers"]["srv"]["command"], "offline-fixture");
}

#[test]
fn test_cli_mcp_init_empty_source_leaves_destination_unaltered() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    fs::write(workspace.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();

    let gemini_dir = workspace.join(".gemini");
    fs::create_dir_all(&gemini_dir).unwrap();
    let initial = r#"{"theme":"dark","mcpServers":{"keep":{"command":"stay"}}}"#;
    fs::write(gemini_dir.join("settings.json"), initial).unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert!(output.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(gemini_dir.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(parsed["theme"], "dark");
    assert_eq!(parsed["mcpServers"]["keep"]["command"], "stay");
}

#[test]
fn test_cli_mcp_init_absent_mcp_leaves_settings_untouched() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(!workspace.join(".gemini").exists());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("mcp:"));
}

#[test]
fn test_cli_mcp_init_idempotent() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let mcp_json = r#"{"mcpServers":{"fixture":{"command":"offline-fixture"}}}"#;
    fs::write(workspace.join(".mcp.json"), mcp_json).unwrap();

    let gemini_dir = workspace.join(".gemini");
    fs::create_dir_all(&gemini_dir).unwrap();
    fs::write(
        gemini_dir.join("settings.json"),
        r#"{"theme":"sentinel","mcpServers":{"existing":{"command":"keep"}}}"#,
    )
    .unwrap();

    let out1 = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();
    assert!(out1.status.success());
    let first = fs::read_to_string(gemini_dir.join("settings.json")).unwrap();

    let out2 = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();
    assert!(out2.status.success());
    let second = fs::read_to_string(gemini_dir.join("settings.json")).unwrap();

    assert_eq!(first, second);
}

#[test]
fn test_cli_mcp_init_fails_on_malformed_source_and_preserves_destination() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    fs::write(workspace.join(".mcp.json"), "{ malformed json").unwrap();

    let gemini_dir = workspace.join(".gemini");
    fs::create_dir_all(&gemini_dir).unwrap();
    let initial = r#"{"theme":"sentinel"}"#;
    fs::write(gemini_dir.join("settings.json"), initial).unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains("mcp:"));
    assert!(stderr.contains("Failed to parse JSON at parsing MCP config"));
    assert_eq!(
        fs::read_to_string(gemini_dir.join("settings.json")).unwrap(),
        initial
    );
}

#[test]
fn test_cli_mcp_init_fails_on_malformed_destination_and_preserves_destination() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    fs::write(
        workspace.join(".mcp.json"),
        r#"{"mcpServers":{"srv":{"command":"c"}}}"#,
    )
    .unwrap();

    let gemini_dir = workspace.join(".gemini");
    fs::create_dir_all(&gemini_dir).unwrap();
    let broken_dest = "{ corrupted json destination";
    fs::write(gemini_dir.join("settings.json"), broken_dest).unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains("mcp:"));
    assert!(stderr.contains("Failed to parse JSON at parsing settings"));
    assert_eq!(
        fs::read_to_string(gemini_dir.join("settings.json")).unwrap(),
        broken_dest
    );
}

#[test]
fn test_cli_mcp_init_fails_on_non_object_source_root() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    fs::write(workspace.join(".mcp.json"), "[1, 2, 3]").unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains("mcp:"));
    assert!(stderr.contains("Invalid MCP configuration at"));
    assert!(stderr.contains("root value must be a JSON object"));
}

#[test]
fn test_cli_mcp_init_fails_on_non_object_mcpservers() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    fs::write(
        workspace.join(".mcp.json"),
        r#"{"mcpServers":"not-an-object"}"#,
    )
    .unwrap();

    let output = Command::new(bin)
        .arg("--repo-root")
        .arg(workspace)
        .arg("--provider")
        .arg("gemini")
        .arg("--skip-inbox")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains("mcp:"));
    assert!(stderr.contains("Invalid MCP configuration at"));
    assert!(stderr.contains("'mcpServers' must be a JSON object"));
}

#[test]
fn test_cli_oneshot_inbox_failure_exits_nonzero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t10_dir = active_dir.join("T10-failing-task");
    fs::create_dir_all(&t10_dir).unwrap();
    fs::write(t10_dir.join("requirement-spec.md"), "# T10").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T10").unwrap(),
        slug: "failing-task".to_string(),
        title: "Failing Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("local CLI not found"));
    assert!(stdout.contains("failed=1"));
    let state_file = t10_dir.join("status.state");
    if state_file.is_file() {
        let content = fs::read_to_string(state_file).unwrap();
        assert!(!content.contains("STATUS=\"done\""));
    }
}

#[test]
fn test_cli_oneshot_missing_default_task_exits_nonzero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--skip-inbox", "--default-task"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("default task missing:"));
}

#[test]
fn test_cli_oneshot_default_task_failure_alongside_inbox() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--provider", "local", "--default-task"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("default task missing:"));
}

#[cfg(unix)]
#[test]
fn test_cli_oneshot_failure_non_erasure() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t10_dir = active_dir.join("T10-inbox-task");
    fs::create_dir_all(&t10_dir).unwrap();
    fs::write(t10_dir.join("requirement-spec.md"), "# T10").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T10").unwrap(),
        slug: "inbox-task".to_string(),
        title: "Inbox Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let req_dir = workspace.join("requirements");
    fs::create_dir_all(&req_dir).unwrap();
    fs::write(req_dir.join("default-task.md"), "# Default Task").unwrap();

    let bin_dir = workspace.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_qwen = bin_dir.join("fake-qwen");
    let script = r#"#!/usr/bin/env bash
if echo "$*" | grep -q "default-task"; then
    echo "Default task execution OK"
    exit 0
else
    echo "Inbox task failed on purpose" >&2
    exit 1
fi
"#;
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args(["--provider", "local", "--default-task"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("default task"));
    assert!(stdout.contains("failed=1"));
}

#[cfg(unix)]
#[test]
fn test_cli_oneshot_candidate_traversal_invariance() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-first");
    let t2_dir = active_dir.join("T2-second");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::create_dir_all(&t2_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();
    fs::write(t2_dir.join("requirement-spec.md"), "# T2").unwrap();

    let tasks = vec![
        TaskEntry {
            code: TaskCode::new("T1").unwrap(),
            slug: "first".to_string(),
            title: "First Task".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
        TaskEntry {
            code: TaskCode::new("T2").unwrap(),
            slug: "second".to_string(),
            title: "Second Task".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
    ];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let bin_dir = workspace.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_qwen = bin_dir.join("fake-qwen");
    let script = r#"#!/usr/bin/env bash
if echo "$*" | grep -q "T1"; then
    echo "T1 intentionally failing" >&2
    exit 1
else
    echo "T2 successfully executing"
    exit 0
fi
"#;
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("processed=2 failed=1"));
    assert!(stdout.contains("inbox drained: processed=2 round(s)=1"));
}

#[test]
fn test_cli_oneshot_empty_inbox_exits_zero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[cfg(unix)]
#[test]
fn test_cli_oneshot_all_tasks_passing_exits_zero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-pass");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "pass".to_string(),
        title: "Pass Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let bin_dir = workspace.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_qwen = bin_dir.join("fake-qwen");
    let script = "#!/usr/bin/env bash\necho 'Task OK'\nexit 0\n";
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("processed=1 failed=0"));
    let state_file = t1_dir.join("status.state");
    assert!(state_file.is_file());
    let state = fs::read_to_string(state_file).unwrap();
    assert!(state.contains("STATUS=\"done\""));
}

#[cfg(unix)]
#[test]
fn test_cli_oneshot_skipped_tasks_exit_zero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-complete");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();
    fs::write(t1_dir.join("status.state"), "STATUS=\"done\"\n").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "complete".to_string(),
        title: "Complete Task".to_string(),
        status: TaskStatus::Completed,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[cfg(unix)]
#[test]
fn test_cli_watch_mode_survives_cycle_failure() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-fail");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "fail".to_string(),
        title: "Fail Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let stdout_path = workspace.join("watch_stdout.log");
    let stderr_path = workspace.join("watch_stderr.log");
    let stdout_file = fs::File::create(&stdout_path).unwrap();
    let stderr_file = fs::File::create(&stderr_path).unwrap();

    let mut child = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .env("WATCH_IDLE_SLEEP_SEC", "1")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            "agent-work/log",
            "--provider",
            "local",
            "--watch",
        ])
        .stdout(stdout_file)
        .stderr(stderr_file)
        .spawn()
        .unwrap();

    let start = std::time::Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    while start.elapsed() < std::time::Duration::from_millis(6000) {
        stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
        stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
        if stdout.contains("idle — sleep 1s") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let res = child.try_wait().unwrap();
    if res.is_some() {
        panic!(
            "Child exited prematurely with {:?}.\nStdout: {}\nStderr: {}",
            res, stdout, stderr
        );
    }

    let _ = child.kill();
    let _ = child.wait();

    let stdout = fs::read_to_string(&stdout_path).unwrap();
    let stderr = fs::read_to_string(&stderr_path).unwrap();
    assert!(stdout.contains("watch single →"));
    assert!(stdout.contains("idle — sleep 1s"));
    assert!(stderr.contains("local CLI not found"));
}

#[test]
fn test_cli_task_lock_released_on_cycle_failure() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-lock-check");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "lock-check".to_string(),
        title: "Lock Check".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert_eq!(out1.status.code(), Some(1));
    assert!(
        !t1_dir.join(".execution.lock").exists(),
        "Lock claim must be unlinked following cycle failure"
    );

    // Run again - must not fail with TaskBusy (75), but should attempt and fail with exit code 1
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .args(["--provider", "local"])
        .output()
        .unwrap();

    assert_eq!(out2.status.code(), Some(1));
}

#[cfg(unix)]
fn make_fake_qwen(dir: &Path) -> PathBuf {
    let script_path = dir.join("fake-qwen.sh");
    let script = "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\necho \"Fake qwen execution OK\"\n";
    fs::write(&script_path, script).unwrap();
    let mut perms = fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script_path, perms).unwrap();
    script_path
}

#[cfg(unix)]
#[test]
fn test_cli_positional_prompt_invokes_provider_and_exits_zero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "inspect",
            "the",
            "fixture",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "Expected success, got {:?}\nStdout: {}\nStderr: {}",
        output.status.code(),
        stdout,
        stderr
    );

    assert!(stdout.contains("provider: local"));
    assert!(stdout.contains("=== inspect the fixture [single] ==="));
    assert!(stdout.contains("[_adhoc] task"));
    assert!(!stdout.contains("Running ad-hoc task: inspect the fixture"));

    let adhoc_work_dir = active_dir.join(".done/_adhoc");
    assert!(adhoc_work_dir.is_dir());
    let req = fs::read_to_string(adhoc_work_dir.join("request.md")).unwrap();
    assert_eq!(req, "inspect the fixture\n");

    let resp = fs::read_to_string(adhoc_work_dir.join("response.txt")).unwrap();
    assert!(resp.contains("Fake qwen execution OK"));

    assert!(!active_dir.join("_adhoc.md").exists());
}

#[test]
fn test_cli_positional_prompt_missing_provider_exits_one() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/missing-qwen")
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "inspect",
            "the",
            "fixture",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("local CLI not found"));

    let adhoc_work_dir = active_dir.join(".done/_adhoc");
    let req = fs::read_to_string(adhoc_work_dir.join("request.md")).unwrap();
    assert_eq!(req, "inspect the fixture\n");
    assert!(!active_dir.join("_adhoc.md").exists());
}

#[cfg(unix)]
#[test]
fn test_cli_positional_prompt_preserves_token_order_and_spacing() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();
    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "step 1",
            "step 2",
            "and",
            "foo; bar && baz | qux",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let req = fs::read_to_string(active_dir.join(".done/_adhoc/request.md")).unwrap();
    assert_eq!(req, "step 1 step 2 and foo; bar && baz | qux\n");
}

#[cfg(unix)]
#[test]
fn test_cli_positional_prompt_honours_review_pipeline_mode() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();
    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "--review",
            "inspect",
            "the",
            "pipeline",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("=== inspect the pipeline [pipeline] ==="));
}

#[cfg(unix)]
#[test]
fn test_cli_positional_prompt_isolates_verification_state() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let adhoc_work_dir = active_dir.join(".done/_adhoc");
    fs::create_dir_all(&adhoc_work_dir).unwrap();

    let stale_files = [
        adhoc_work_dir.join("validation-steps.md"),
        adhoc_work_dir.join("validation-verdict.json"),
        adhoc_work_dir.join("verify.log"),
        adhoc_work_dir.join("verify-summary.md"),
    ];
    for f in &stale_files {
        fs::write(f, "stale content").unwrap();
    }

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "verify",
            "isolation",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    for f in &stale_files {
        assert!(
            !f.exists(),
            "Stale verification file {:?} was not cleared",
            f
        );
    }
    let req = fs::read_to_string(adhoc_work_dir.join("request.md")).unwrap();
    assert_eq!(req, "verify isolation\n");
}

#[test]
fn test_cli_positional_empty_prompt_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "   ",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("adhoc prompt is empty"));
    assert!(!active_dir.join(".done/_adhoc/request.md").exists());
}

#[test]
fn test_cli_positional_mutual_exclusivity_rejections() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let dummy_task = active_dir.join("task.md");
    fs::create_dir_all(&active_dir).unwrap();
    fs::write(&dummy_task, "dummy").unwrap();

    let dummy_task_str = dummy_task.to_str().unwrap();
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec!["-p", "explicit prompt", "positional prompt"],
            "cannot use positional prompt arguments with -p/--prompt",
        ),
        (
            vec!["--file", dummy_task_str, "positional prompt"],
            "cannot use positional prompt arguments with --file or --task",
        ),
        (
            vec!["--task", "T14", "positional prompt"],
            "cannot use positional prompt arguments with --file or --task",
        ),
        (
            vec!["--watch", "positional prompt"],
            "cannot use positional prompt arguments with --watch",
        ),
        (
            vec!["--default-task", "positional prompt"],
            "cannot use positional prompt arguments with --default-task",
        ),
        (
            vec!["--flow", "T14", "positional prompt"],
            "cannot use positional prompt arguments with --flow",
        ),
    ];

    for (extra_args, expected_err) in &cases {
        let mut args = vec!["--dir", active_dir.to_str().unwrap()];
        args.extend(extra_args.iter().copied());

        let output = Command::new(bin)
            .current_dir(workspace)
            .env(
                "AGENT_ACTIVE_DIR",
                workspace.join("agent-work/log").as_os_str(),
            )
            .env(
                "DUSKY_HOME",
                workspace.join(".dusky-integration-home").as_os_str(),
            )
            .args(&args)
            .output()
            .unwrap();

        assert_eq!(
            output.status.code(),
            Some(1),
            "Failed for args {:?}, code: {:?}",
            extra_args,
            output.status.code()
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected_err),
            "Expected stderr to contain {:?}, got:\n{}",
            expected_err,
            stderr
        );
    }
}

#[test]
fn test_cli_positional_prompt_claim_contention_exits_75() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let adhoc_work_dir = active_dir.join(".done/_adhoc");
    fs::create_dir_all(&adhoc_work_dir).unwrap();

    let clock = SystemClock::new();
    let claim_res = acquire(&adhoc_work_dir, EntryPoint::Adhoc, &clock).unwrap();
    let _claim_guard = match claim_res {
        dusky_core::claim::ClaimOutcome::Acquired(c) => c,
        dusky_core::claim::ClaimOutcome::Busy(_) => {
            panic!("Expected to acquire adhoc claim lock");
        }
    };

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "inspect",
            "while",
            "claimed",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(75));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is busy: owned by pid"));
}

#[cfg(unix)]
#[test]
fn test_cli_default_task_refreshes_verification_across_successive_runs() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let req_dir = workspace.join("requirements");
    fs::create_dir_all(&req_dir).unwrap();
    let default_task = req_dir.join("default-task.md");
    fs::write(&default_task, "Perform recurring check").unwrap();

    let counter_file = workspace.join("counter.txt");
    let script_path = workspace.join("fake-qwen-counter.sh");
    let script = format!(
        "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\necho \"run\" >> \"{}\"\n",
        counter_file.display()
    );
    fs::write(&script_path, script).unwrap();
    let mut perms = fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script_path, perms).unwrap();

    // First invocation: reviews and verifies default-task
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &script_path)
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "--skip-inbox",
            "--default-task",
            "--review",
        ])
        .output()
        .unwrap();

    assert!(out1.status.success());
    let counts1 = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(counts1.lines().count(), 1);

    // Second invocation: must not skip execution due to prior .verified!
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &script_path)
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "--skip-inbox",
            "--default-task",
            "--review",
        ])
        .output()
        .unwrap();

    assert!(out2.status.success());
    let counts2 = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(
        counts2.lines().count(),
        2,
        "Second run must re-execute the provider and establish fresh verification"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_default_task_clears_pre_existing_verified_marker() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let dt_work_dir = active_dir.join(".done/default-task");
    fs::create_dir_all(&dt_work_dir).unwrap();

    // Pre-seed an approval marker from a hypothetical past run
    fs::write(dt_work_dir.join(".verified"), "").unwrap();
    fs::write(dt_work_dir.join("DONE"), "").unwrap();

    let req_dir = workspace.join("requirements");
    fs::create_dir_all(&req_dir).unwrap();
    let default_task = req_dir.join("default-task.md");
    fs::write(&default_task, "Perform recurring check").unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--provider",
            "local",
            "--dir",
            active_dir.to_str().unwrap(),
            "--skip-inbox",
            "--default-task",
            "--review",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("[default-task] task"),
        "Must execute the task rather than immediately breaking on pre-existing marker"
    );
    assert!(
        !dt_work_dir.join("DONE").exists(),
        "Stale DONE marker was cleaned"
    );
}

#[test]
fn test_cli_watch_subcommand_executes_recurring_loop() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-subcmd-watch");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "subcmd-watch".to_string(),
        title: "Subcmd Watch Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let stdout_path = workspace.join("subcmd_watch_stdout.log");
    let stderr_path = workspace.join("subcmd_watch_stderr.log");
    let stdout_file = fs::File::create(&stdout_path).unwrap();
    let stderr_file = fs::File::create(&stderr_path).unwrap();

    let mut child = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .env("WATCH_IDLE_SLEEP_SEC", "1")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "watch",
        ])
        .stdout(stdout_file)
        .stderr(stderr_file)
        .spawn()
        .unwrap();

    let start = std::time::Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    while start.elapsed() < std::time::Duration::from_millis(6000) {
        stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
        stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
        if stdout.contains("idle — sleep 1s") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let res = child.try_wait().unwrap();
    if res.is_some() {
        panic!(
            "Child exited prematurely with {:?}.\nStdout: {}\nStderr: {}",
            res, stdout, stderr
        );
    }

    let _ = child.kill();
    let _ = child.wait();

    assert!(
        !stdout.contains("Watch daemon initialized."),
        "Must not prematurely exit with static acknowledgment"
    );
    assert!(
        stdout.contains("watch single →"),
        "Must enter watch cycle loop"
    );
    assert!(
        stdout.contains("idle — sleep 1s"),
        "Must reach idle sleep between watch cycles"
    );
    assert!(
        stderr.contains("local CLI not found"),
        "Must attempt inbox execution"
    );
}

#[test]
fn test_cli_watch_subcommand_flag_validations() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let dummy_task = workspace.join("task.md");
    fs::write(&dummy_task, "dummy").unwrap();
    let dummy_task_str = dummy_task.to_str().unwrap();

    let cases: Vec<(Vec<&str>, i32, &str)> = vec![
        (
            vec!["watch", "unexpected-arg"],
            2,
            "unexpected argument 'unexpected-arg' found",
        ),
        (
            vec!["-p", "explicit prompt", "watch"],
            1,
            "cannot use --watch with -p/--prompt",
        ),
        (
            vec!["--file", dummy_task_str, "watch"],
            1,
            "cannot use --file or --task with watch subcommand",
        ),
        (
            vec!["--task", "T14", "watch"],
            1,
            "cannot use --file or --task with watch subcommand",
        ),
        (
            vec!["--flow", "T14", "watch"],
            1,
            "cannot use --flow with watch subcommand",
        ),
    ];

    for (extra_args, expected_code, expected_err) in &cases {
        let mut args = vec!["--dir", active_dir.to_str().unwrap()];
        args.extend(extra_args.iter().copied());

        let output = Command::new(bin)
            .current_dir(workspace)
            .env(
                "AGENT_ACTIVE_DIR",
                workspace.join("agent-work/log").as_os_str(),
            )
            .env(
                "DUSKY_HOME",
                workspace.join(".dusky-integration-home").as_os_str(),
            )
            .args(&args)
            .output()
            .unwrap();

        assert_eq!(
            output.status.code(),
            Some(*expected_code),
            "Expected exit code {} for args: {:?}",
            expected_code,
            args
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected_err),
            "Expected error '{}' in stderr, got: '{}' for args: {:?}",
            expected_err,
            stderr,
            args
        );
    }
}

#[test]
fn test_cli_flow_subcommand_without_provider_flag_fails_when_configured_provider_missing() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-prov-missing");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "prov-missing".to_string(),
        title: "Missing Provider Flow".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Configure local provider via .agent.env with non-existent executable, omit --provider flag
    let env_content = "PROVIDER=local\n";
    fs::write(workspace.join(".agent.env"), env_content).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
            "T1",
        ])
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "Flow must fail when the configured provider binary is missing"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("local CLI not found") || stderr.contains("Flow failed:"),
        "Must report provider failure on stderr: {}",
        stderr
    );

    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_ne!(
        updated[0].status,
        TaskStatus::Completed,
        "Task must not be marked completed when provider fails"
    );
}

#[test]
fn test_cli_flow_flag_without_provider_flag_fails_when_configured_provider_missing() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-prov-missing-flag");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "prov-missing-flag".to_string(),
        title: "Missing Provider Flow Flag".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--flow",
            "T1",
        ])
        .output()
        .unwrap();

    assert!(
        !output.status.success(),
        "Flow must fail when the configured provider binary is missing"
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_ne!(
        updated[0].status,
        TaskStatus::Completed,
        "Task must not be marked completed when provider fails"
    );
}

#[test]
fn test_cli_flow_subcommand_without_provider_flag_succeeds_with_configured_provider() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-prov-success");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "prov-success".to_string(),
        title: "Success Provider Flow".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
            "T1",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "Flow must succeed with configured provider. Stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        updated[0].status.lifecycle(),
        TaskStatus::Completed,
        "Task must be marked completed upon flow success"
    );
}

#[test]
fn test_cli_flow_all_without_provider_flag_honours_configured_provider() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-all");
    let t2_dir = active_dir.join("T2-all");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::create_dir_all(&t2_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1").unwrap();
    fs::write(t2_dir.join("requirement-spec.md"), "# T2").unwrap();

    let tasks = vec![
        TaskEntry {
            code: TaskCode::new("T1").unwrap(),
            slug: "all".to_string(),
            title: "Task 1".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
        TaskEntry {
            code: TaskCode::new("T2").unwrap(),
            slug: "all".to_string(),
            title: "Task 2".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
    ];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
            "--all",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "Flow --all must succeed with configured provider. Stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
    assert_eq!(updated[1].status.lifecycle(), TaskStatus::Completed);
}

#[test]
fn test_cli_file_missing_relative_path_rejected_without_index_completion_or_provider_run() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "probe".to_string(),
        title: "Probe Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            "T99-probe.md",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Invalid task input at"),
        "Must emit Invalid task input error, got: {}",
        stderr
    );
    assert!(
        stderr.contains("task file not found"),
        "Must report file not found, got: {}",
        stderr
    );

    // Index must remain PENDING
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        updated[0].status.lifecycle(),
        TaskStatus::Pending,
        "Index must remain Pending"
    );

    // Work directory and lock must not have been created
    assert!(
        !active_dir.join("T99-probe").exists(),
        "Work directory must not be created for missing task file"
    );
}

#[test]
fn test_cli_file_missing_absolute_path_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let non_existent = workspace.join("nonexistent_task.md");

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            non_existent.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("task file not found"));
}

#[test]
fn test_cli_file_directory_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let dir_as_file = workspace.join("a_directory_not_a_file");
    fs::create_dir_all(&dir_as_file).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            dir_as_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("path is a directory, expected a regular task file"));
}

#[cfg(unix)]
#[test]
fn test_cli_file_unreadable_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let unreadable = workspace.join("unreadable.md");
    fs::write(&unreadable, "secret instructions").unwrap();
    let mut perms = fs::metadata(&unreadable).unwrap().permissions();
    perms.set_mode(0o000);
    fs::set_permissions(&unreadable, perms).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            unreadable.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    // Reset permissions so tempdir cleanup doesn't fail
    let mut cleanup_perms = fs::metadata(&unreadable).unwrap().permissions();
    cleanup_perms.set_mode(0o644);
    let _ = fs::set_permissions(&unreadable, cleanup_perms);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to read task file"));
}

#[test]
fn test_cli_file_non_utf8_binary_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let binary_file = workspace.join("binary.md");
    fs::write(&binary_file, [0xFF, 0xFE, 0xFD, 0x80]).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            binary_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not valid UTF-8 text"));
}

#[test]
fn test_cli_file_with_spaces_in_path_succeeds() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let file_with_spaces = active_dir.join("task with spaces.md");
    fs::write(&file_with_spaces, "# Task with spaces\nDo something.").unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            file_with_spaces.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "Must succeed executing file with spaces. Stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_cli_file_external_sharing_code_prefix_does_not_complete_indexed_task() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-real-work");
    fs::create_dir_all(&t99_dir).unwrap();
    fs::write(
        t99_dir.join("requirement-spec.md"),
        "# T99: Real Work\nSpecification for the genuine task.",
    )
    .unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "real-work".to_string(),
        title: "Real Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let external_dir = workspace.join("external");
    fs::create_dir_all(&external_dir).unwrap();
    let external_file = external_dir.join("T99-unrelated.md");
    fs::write(&external_file, "# Completely unrelated task").unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            external_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "Execution of external file should succeed"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("does not match indexed task T99 specification; index unchanged"),
        "Must emit notice that index remains unchanged: {}",
        stdout
    );

    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        updated[0].status.lifecycle(),
        TaskStatus::Pending,
        "Indexed task T99 must remain PENDING"
    );
}

#[test]
fn test_cli_file_genuine_specification_completes_indexed_task() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-real-work");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99: Real Work\nSpecification content.").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "real-work".to_string(),
        title: "Real Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            spec_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        updated[0].status.lifecycle(),
        TaskStatus::Completed,
        "Genuine specification must complete indexed task"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_file_symlink_to_genuine_spec_completes_indexed_task() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-symlink-work");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99: Symlink Work\nSpec.").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "symlink-work".to_string(),
        title: "Symlink Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let symlink_path = workspace.join("symlinked_spec.md");
    std::os::unix::fs::symlink(&spec_file, &symlink_path).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--file",
            symlink_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        updated[0].status.lifecycle(),
        TaskStatus::Completed,
        "Symlink to genuine specification must complete indexed task"
    );
}

#[test]
fn test_cli_oneshot_malformed_index_exits_nonzero_with_diagnostic() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "{invalid json\n").unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "Must exit non-zero when active index is malformed"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Error loading index at"),
        "Must report error loading index: {}",
        stderr
    );
    assert!(
        stderr.contains("Failed to parse JSON"),
        "Must report underlying JSON parse error: {}",
        stderr
    );
}

#[test]
fn test_cli_oneshot_malformed_index_does_not_execute_loose_markdown() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "{broken json\n").unwrap();

    let loose_file = active_dir.join("loose_task.md");
    fs::write(&loose_file, "# Loose Task").unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    // Verify loose task was not executed
    assert!(
        !active_dir.join(".done/loose_task").exists(),
        "Loose task must not be executed when index.json is malformed"
    );
}

#[test]
fn test_cli_watch_malformed_index_survives_and_reports_error() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "{invalid json\n").unwrap();

    let stdout_path = workspace.join("watch_index_stdout.log");
    let stderr_path = workspace.join("watch_index_stderr.log");
    let stdout_file = fs::File::create(&stdout_path).unwrap();
    let stderr_file = fs::File::create(&stderr_path).unwrap();

    let mut child = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("WATCH_IDLE_SLEEP_SEC", "1")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--watch",
        ])
        .stdout(stdout_file)
        .stderr(stderr_file)
        .spawn()
        .unwrap();

    let start = std::time::Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    while start.elapsed() < std::time::Duration::from_millis(6000) {
        stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
        stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
        if stdout.contains("idle — sleep 1s") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let res = child.try_wait().unwrap();
    if res.is_some() {
        panic!(
            "Child exited prematurely with {:?}.\nStdout: {}\nStderr: {}",
            res, stdout, stderr
        );
    }

    let _ = child.kill();
    let _ = child.wait();

    assert!(
        stderr.contains("Error loading index at"),
        "Must log index discovery error to stderr: {}",
        stderr
    );
    assert!(
        stdout.contains("watch single →"),
        "Watch cycle must stay alive: {}",
        stdout
    );
    assert!(
        stdout.contains("idle — sleep 1s"),
        "Must reach idle sleep between cycles: {}",
        stdout
    );
}

#[test]
fn test_cli_oneshot_absent_index_executes_loose_markdown() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    // No index.json created
    let loose_file = active_dir.join("legacy_task.md");
    fs::write(&loose_file, "# Legacy Task").unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "Must succeed executing loose task in unindexed queue. Stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        active_dir.join(".done/legacy_task").exists(),
        "Legacy loose task execution must be recorded"
    );
}

#[test]
fn test_cli_config_invalid_utf8_env_file_fails_before_task_execution() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let default_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&default_dir).unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "default".to_string(),
        title: "Default Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&default_dir.join("index.json"), &tasks).unwrap();

    let env_file = workspace.join(".agent.env");
    fs::write(&env_file, b"AGENT_ACTIVE_DIR=custom-queue\n#\xff\n").unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", workspace.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "Must exit non-zero when .agent.env cannot be read as UTF-8"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Error loading configuration from"),
        "Must report error loading configuration: {}",
        stderr
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("T99"),
        "Must not silently fall back to default queue"
    );
}

#[test]
fn test_cli_config_directory_as_env_file_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let env_dir = workspace.join(".agent.env");
    fs::create_dir_all(&env_dir).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", workspace.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "Must exit non-zero when .agent.env is a directory"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Error loading configuration from"),
        "Must report error loading configuration: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_config_broken_symlink_as_env_file_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let broken_target = workspace.join("nonexistent_env_file");
    let env_symlink = workspace.join(".agent.env");
    std::os::unix::fs::symlink(&broken_target, &env_symlink).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", workspace.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "Must exit non-zero when .agent.env is a broken symlink"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Error loading configuration from"),
        "Must report error loading configuration: {}",
        stderr
    );
}

#[test]
fn test_cli_config_absent_env_file_proceeds_with_defaults() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let default_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&default_dir).unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "default".to_string(),
        title: "Default Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&default_dir.join("index.json"), &tasks).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", workspace.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("T99"));
}

#[test]
fn test_cli_config_valid_env_file_honours_custom_queue() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let custom_dir = workspace.join("custom-queue");
    fs::create_dir_all(&custom_dir).unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T98").unwrap(),
        slug: "custom".to_string(),
        title: "Custom Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&custom_dir.join("index.json"), &tasks).unwrap();

    let env_file = workspace.join(".agent.env");
    fs::write(&env_file, "AGENT_ACTIVE_DIR=custom-queue\n").unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", workspace.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("T98"));
}

#[cfg(unix)]
fn make_arg_logger(dir: &Path, name: &str, exit_code: i32) -> (PathBuf, PathBuf) {
    let log_path = dir.join(format!("{}.log", name));
    let script_path = dir.join(format!("{}.sh", name));
    let script = format!(
        "#!/bin/sh\nfor arg in \"$@\"; do\n  printf '%s\\n' \"$arg\" >> \"{}\"\ndone\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\nexit {}\n",
        log_path.display(),
        exit_code
    );
    fs::write(&script_path, script).unwrap();
    let mut perms = fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script_path, perms).unwrap();
    (script_path, log_path)
}

#[cfg(unix)]
#[test]
fn test_cli_claude_settings_passed_to_claude() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let settings_file = workspace.join("claude-custom.json");
    fs::write(&settings_file, "{\"env\": \"custom\"}").unwrap();

    let (fake_claude, log_path) = make_arg_logger(workspace, "fake-claude", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "claude",
            "--claude-settings",
            settings_file.to_str().unwrap(),
            "-p",
            "test claude settings",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let logged = fs::read_to_string(&log_path).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert!(lines.contains(&"--settings"));
    let settings_idx = lines.iter().position(|&l| l == "--settings").unwrap();
    assert_eq!(lines[settings_idx + 1], settings_file.to_str().unwrap());
    assert!(lines.contains(&"test claude settings"));
}

#[cfg(unix)]
#[test]
fn test_cli_agy_settings_passed_to_agy_with_alias() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let settings_file = workspace.join("agy-custom.json");
    fs::write(&settings_file, "{\"theme\": \"dark\"}").unwrap();

    let (fake_agy, log_path) = make_arg_logger(workspace, "fake-agy", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("GEMINI_BIN", &fake_agy)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "agy",
            "--agy-settings",
            settings_file.to_str().unwrap(),
            "-p",
            "test agy settings",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let logged = fs::read_to_string(&log_path).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert!(lines.contains(&"--settings"));
    let settings_idx = lines.iter().position(|&l| l == "--settings").unwrap();
    assert_eq!(lines[settings_idx + 1], settings_file.to_str().unwrap());
    assert!(lines.contains(&"test agy settings"));
}

#[cfg(unix)]
#[test]
fn test_cli_codex_profile_passed_to_codex() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let (fake_codex, log_path) = make_arg_logger(workspace, "fake-codex", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CODEX_BIN", &fake_codex)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "codex",
            "--codex-profile",
            "enterprise-review",
            "-p",
            "test codex profile",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let logged = fs::read_to_string(&log_path).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(lines[0], "exec");
    assert_eq!(lines[1], "-s");
    assert_eq!(lines[2], "workspace-write");
    assert_eq!(lines[3], "--profile");
    assert_eq!(lines[4], "enterprise-review");
    assert_eq!(lines[5], "--");
    assert!(logged.contains("test codex profile"));
}

#[cfg(unix)]
#[test]
fn test_cli_missing_settings_file_fails_fast_with_diagnostic() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let (fake_claude, log_path) = make_arg_logger(workspace, "fake-claude", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "claude",
            "--claude-settings",
            "absent-settings.json",
            "-p",
            "will fail fast",
        ])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Claude settings file does not exist"));
    assert!(!log_path.exists());
}

#[cfg(unix)]
#[test]
fn test_cli_incompatible_settings_flag_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let settings_file = workspace.join("claude.json");
    fs::write(&settings_file, "{}").unwrap();

    let (fake_codex, log_path) = make_arg_logger(workspace, "fake-codex", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CODEX_BIN", &fake_codex)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "codex",
            "--claude-settings",
            settings_file.to_str().unwrap(),
            "-p",
            "should fail immediately",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--claude-settings specified but active provider is 'openai'"));
    assert!(!log_path.exists());
}

#[cfg(unix)]
#[test]
fn test_cli_settings_with_spaces_and_unicode_preserved() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let complex_dir = workspace.join("special settings 📁");
    fs::create_dir_all(&complex_dir).unwrap();
    let settings_file = complex_dir.join("profile ⚙️.json");
    fs::write(&settings_file, "{}").unwrap();

    let (fake_claude, log_path) = make_arg_logger(workspace, "fake-claude", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "claude",
            "--claude-settings",
            settings_file.to_str().unwrap(),
            "-p",
            "unicode path test",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let logged = fs::read_to_string(&log_path).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    let settings_idx = lines.iter().position(|&l| l == "--settings").unwrap();
    assert_eq!(lines[settings_idx + 1], settings_file.to_str().unwrap());
}

#[cfg(unix)]
#[test]
fn test_cli_fallback_settings_isolation() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let claude_cfg = workspace.join("claude.json");
    fs::write(&claude_cfg, "{}").unwrap();
    let agy_cfg = workspace.join("agy.json");
    fs::write(&agy_cfg, "{}").unwrap();

    // Primary fake-gemini fails (exit code 1)
    let (fake_gemini, gemini_log) = make_arg_logger(workspace, "fake-gemini", 1);
    // Fallback fake-claude succeeds (exit code 0)
    let (fake_claude, claude_log) = make_arg_logger(workspace, "fake-claude", 0);

    let env_file = workspace.join(".agent.env");
    let env_content = format!(
        "CLAUDE_SETTINGS={}\nAGY_SETTINGS={}\nGEMINI_BIN={}\nCLAUDE_BIN={}\n",
        claude_cfg.display(),
        agy_cfg.display(),
        fake_gemini.display(),
        fake_claude.display()
    );
    fs::write(&env_file, env_content).unwrap();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "gemini",
            "--fallback",
            "claude",
            "-p",
            "fallback isolation test",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());

    // Verify Gemini received agy_cfg but NOT claude_cfg
    let gemini_args = fs::read_to_string(&gemini_log).unwrap();
    assert!(gemini_args.contains(agy_cfg.to_str().unwrap()));
    assert!(!gemini_args.contains(claude_cfg.to_str().unwrap()));

    // Verify Claude received claude_cfg but NOT agy_cfg
    let claude_args = fs::read_to_string(&claude_log).unwrap();
    assert!(claude_args.contains(claude_cfg.to_str().unwrap()));
    assert!(!claude_args.contains(agy_cfg.to_str().unwrap()));
}

#[cfg(unix)]
#[test]
fn test_cli_provisions_missing_skills_when_global_absent() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path().join("repo");
    let empty_home = tmp_dir.path().join("home");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&empty_home).unwrap();

    let (fake_agy, _) = make_arg_logger(&workspace, "fake-agy", 0);

    let output = Command::new(bin)
        .current_dir(&workspace)
        .env("HOME", &empty_home)
        .env("GEMINI_BIN", &fake_agy)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "gemini",
            "-p",
            "test skill provisioning",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("provisioned missing pipeline skills for gemini"));

    let req_skill = workspace.join(".agents/skills/requirement/SKILL.md");
    assert!(req_skill.is_file());
    let req_content = fs::read_to_string(&req_skill).unwrap();
    assert!(req_content.contains("Requirement Elaboration"));

    let rust_rubric = workspace.join(".agents/skills/module-review/references/ReviewRust.md");
    assert!(rust_rubric.is_file());
}

#[cfg(unix)]
#[test]
fn test_cli_skips_skill_provisioning_when_global_skills_present() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path().join("repo");
    let populated_home = tmp_dir.path().join("home");
    fs::create_dir_all(&workspace).unwrap();

    // Populate all skills globally under ~/.gemini/config/skills/
    let global_skills = populated_home.join(".gemini/config/skills");
    for s in [
        "task",
        "flow",
        "requirement",
        "design-doc",
        "implement",
        "verify",
        "code-review",
        "hotfix",
        "git-commit",
        "lang-rust",
        "module-review",
    ] {
        let skill_dir = global_skills.join(s);
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(skill_dir.join("SKILL.md"), format!("# Global {}", s)).unwrap();
    }

    let (fake_agy, _) = make_arg_logger(&workspace, "fake-agy", 0);

    let output = Command::new(bin)
        .current_dir(&workspace)
        .env("HOME", &populated_home)
        .env("GEMINI_BIN", &fake_agy)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "gemini",
            "-p",
            "test global skill reuse",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("provisioned missing pipeline skills"));
    assert!(!workspace.join(".agents/skills").exists());
}

#[cfg(unix)]
#[test]
fn test_cli_preserves_custom_local_user_skill() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path().join("repo");
    let empty_home = tmp_dir.path().join("home");
    fs::create_dir_all(&empty_home).unwrap();

    let local_req = workspace.join(".agents/skills/requirement/SKILL.md");
    fs::create_dir_all(local_req.parent().unwrap()).unwrap();
    fs::write(&local_req, "# User Customized Requirement Spec").unwrap();

    let (fake_agy, _) = make_arg_logger(&workspace, "fake-agy", 0);

    let output = Command::new(bin)
        .current_dir(&workspace)
        .env("HOME", &empty_home)
        .env("GEMINI_BIN", &fake_agy)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "gemini",
            "-p",
            "test preserve local skill",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    let content = fs::read_to_string(&local_req).unwrap();
    assert_eq!(content, "# User Customized Requirement Spec");
}

#[cfg(unix)]
#[test]
fn test_cli_provisions_claude_skills_into_claude_directory() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path().join("repo");
    let empty_home = tmp_dir.path().join("home");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&empty_home).unwrap();

    let (fake_claude, _) = make_arg_logger(&workspace, "fake-claude", 0);

    let output = Command::new(bin)
        .current_dir(&workspace)
        .env("HOME", &empty_home)
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--provider",
            "claude",
            "-p",
            "test claude skill path",
        ])
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(workspace
        .join(".claude/skills/requirement/SKILL.md")
        .is_file());
    assert!(!workspace.join(".agents/skills").exists());
}

#[cfg(unix)]
#[test]
fn test_cli_doc_subcommand_renders_and_invokes_custom_opener() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let (fake_opener, opener_log) = make_arg_logger(workspace, "fake-opener", 0);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_DOC_OPENER", &fake_opener)
        .args(["doc"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Opened user guide:"));

    let opened_path_str = fs::read_to_string(&opener_log).unwrap();
    let doc_file = PathBuf::from(opened_path_str.trim());
    assert!(doc_file.is_file());

    let content = fs::read_to_string(&doc_file).unwrap();
    assert!(content.contains("<span class=\"cli-exe\">dusky</span>"));
    for contributor_content in [
        "Contributor Build Targets",
        "make build",
        "make test",
        "make lint",
        "cargo ",
        "target/release",
        "dusky-cli",
        "agent.sh",
    ] {
        assert!(
            !content.contains(contributor_content),
            "user guide contains contributor content: {contributor_content}"
        );
    }
}

#[cfg(unix)]
#[test]
fn test_cli_doc_subcommand_with_renamed_binary() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let renamed_bin = workspace.join("agent");
    std::os::unix::fs::symlink(bin, &renamed_bin).unwrap();

    let (fake_opener, opener_log) = make_arg_logger(workspace, "fake-opener", 0);

    let output = Command::new(&renamed_bin)
        .current_dir(workspace)
        .env("AGENT_DOC_OPENER", &fake_opener)
        .args(["doc"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let opened_path_str = fs::read_to_string(&opener_log).unwrap();
    let doc_file = PathBuf::from(opened_path_str.trim());
    assert!(doc_file.is_file());

    let content = fs::read_to_string(&doc_file).unwrap();
    assert!(content.contains("<span class=\"cli-exe\">agent</span>"));
    assert!(!content.contains("<span class=\"cli-exe\">dusky</span>"));
}

#[cfg(unix)]
#[test]
fn test_cli_doc_subcommand_works_in_empty_directory_without_config() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let empty_dir = tmp_dir.path().join("empty_dir");
    fs::create_dir(&empty_dir).unwrap();

    let output = Command::new(bin)
        .current_dir(&empty_dir)
        .env("AGENT_SKIP_BROWSER_OPEN", "1")
        .args(["doc"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Documentation rendered:"));
}

#[cfg(unix)]
#[test]
fn test_cli_doc_subcommand_flag_validations() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--file", "task.md", "doc"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot use --file, --task, or prompt arguments with doc subcommand"));
}

#[cfg(unix)]
#[test]
fn test_cli_inbox_recovers_completion_after_index_lock_contention() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99: Probe task\nSpec content.").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "probe".to_string(),
        title: "Probe task".to_string(),
        status: TaskStatus::Pending,
        priority: "NORMAL".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let calls_log = workspace.join("calls.log");
    let fake_provider = workspace.join("fake-provider.sh");
    let script = format!(
        "#!/bin/sh\necho call >> \"{}\"\necho Provider OK\n",
        calls_log.display()
    );
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let lock_file = active_dir.join("index.json.lock");
    fs::write(&lock_file, "pid=99999\n").unwrap();

    // Run 1: provider succeeds, index lock times out (5s), exits 1
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(
        out1.status.code(),
        Some(1),
        "Run 1 must fail due to lock contention"
    );
    let stderr1 = String::from_utf8_lossy(&out1.stderr);
    assert!(
        stderr1.contains("failed to persist task completion for T99-probe")
            || stderr1.contains("Timed out acquiring task index lock"),
        "stderr1 should explain index lock timeout: {}",
        stderr1
    );

    let calls1 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls1.lines().count(),
        1,
        "Fake provider must be called once in run 1"
    );

    let state_file = t99_dir.join("status.state");
    assert!(
        state_file.is_file(),
        "status.state must exist after execution"
    );
    let state_content = fs::read_to_string(&state_file).unwrap();
    assert!(state_content.contains("STATUS=\"done\""));
    assert!(state_content.contains("INDEX_SYNC=\"pending\""));

    let index_after_run1 = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        index_after_run1[0].status.lifecycle(),
        TaskStatus::Pending,
        "Index must remain PENDING after run 1 lock timeout"
    );

    // Release the fault
    fs::remove_file(&lock_file).unwrap();

    // Run 2: second cycle must reconcile index completion without re-running provider
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(
        out2.status.code(),
        Some(0),
        "Run 2 must succeed after lock is released: stderr={}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        stdout2.contains("reconciling completion for T99-probe"),
        "stdout2 must indicate reconciliation: {}",
        stdout2
    );

    let calls2 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls2.lines().count(),
        1,
        "Fake provider must NOT be called in run 2 (count remains 1)"
    );

    let index_after_run2 = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        index_after_run2[0].status.lifecycle(),
        TaskStatus::Completed,
        "Index must be updated to COMPLETED after run 2"
    );

    let state_content2 = fs::read_to_string(&state_file).unwrap();
    assert!(state_content2.contains("STATUS=\"done\""));
    assert!(state_content2.contains("INDEX_SYNC=\"done\""));

    // Run 3: already completed control
    let out3 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(out3.status.code(), Some(0));
    let calls3 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(calls3.lines().count(), 1, "Run 3 must not invoke provider");
}

#[cfg(unix)]
#[test]
fn test_cli_inbox_persistent_lock_contention_fails_without_rerunning_provider() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99: Probe task\nSpec content.").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "probe".to_string(),
        title: "Probe task".to_string(),
        status: TaskStatus::Pending,
        priority: "NORMAL".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let calls_log = workspace.join("calls.log");
    let fake_provider = workspace.join("fake-provider.sh");
    let script = format!(
        "#!/bin/sh\necho call >> \"{}\"\necho Provider OK\n",
        calls_log.display()
    );
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let lock_file = active_dir.join("index.json.lock");
    fs::write(&lock_file, "pid=99999\n").unwrap();

    // Run 1: provider runs, lock timeout
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(out1.status.code(), Some(1));
    let calls1 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(calls1.lines().count(), 1);

    // Run 2 with lock still in place: must fail fast with exit code 1 without running provider
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
        ])
        .output()
        .unwrap();

    assert_eq!(out2.status.code(), Some(1));
    let calls2 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls2.lines().count(),
        1,
        "Fake provider must NOT be called in run 2 when lock persists"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_verified_mode_recovers_completion_after_index_lock_contention() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99: Probe task\nSpec content.").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "probe".to_string(),
        title: "Probe task".to_string(),
        status: TaskStatus::Pending,
        priority: "NORMAL".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let calls_log = workspace.join("calls.log");
    let fake_provider = workspace.join("fake-provider.sh");
    let script = format!(
        "#!/bin/sh\necho call >> \"{}\"\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\necho Verified OK\n",
        calls_log.display()
    );
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let lock_file = active_dir.join("index.json.lock");
    fs::write(&lock_file, "pid=99999\n").unwrap();

    // Run 1: review mode with lock held
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
        ])
        .output()
        .unwrap();

    assert_eq!(out1.status.code(), Some(1));
    assert!(t99_dir.join(".verified").is_file());
    let calls1 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert!(!calls1.is_empty());
    let initial_calls = calls1.lines().count();

    // Release the fault
    fs::remove_file(&lock_file).unwrap();

    // Run 2: reconcile
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
        ])
        .output()
        .unwrap();

    assert_eq!(out2.status.code(), Some(0));
    let calls2 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls2.lines().count(),
        initial_calls,
        "No additional calls during reconciliation of verified task"
    );

    let index_after_run2 = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        index_after_run2[0].status.lifecycle(),
        TaskStatus::Completed
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_files_with_same_stem_have_isolated_verification_and_execution() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let dir_a = workspace.join("a");
    let dir_b = workspace.join("b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let file_a = dir_a.join("notes.md");
    let file_b = dir_b.join("notes.md");
    fs::write(&file_a, "# Notes A\nTask A specification").unwrap();
    fs::write(&file_b, "# Notes B\nTask B specification").unwrap();

    let calls_log = workspace.join("calls.log");
    let fake_provider = workspace.join("fake-provider.sh");
    let script = format!(
        "#!/bin/sh\necho \"$1\" >> \"{}\"\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\necho OK\n",
        calls_log.display()
    );
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    // Run file A with review mode
    let out_a = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            file_a.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out_a.status.success(),
        "File A execution must succeed: stderr={}",
        String::from_utf8_lossy(&out_a.stderr)
    );
    let calls_after_a = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls_after_a.lines().count(),
        1,
        "Provider must be called once for file A"
    );

    // Run file B with review mode: must invoke provider and not borrow file A's verification
    let out_b = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            file_b.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out_b.status.success(),
        "File B execution must succeed: stderr={}",
        String::from_utf8_lossy(&out_b.stderr)
    );
    let calls_after_b = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls_after_b.lines().count(),
        2,
        "Provider must be called separately for file B"
    );

    // Verify two separate work directories exist under .done/
    let done_dir = active_dir.join(".done");
    let entries: Vec<PathBuf> = fs::read_dir(&done_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("notes-")
        })
        .collect();

    assert_eq!(
        entries.len(),
        2,
        "Must create 2 distinct isolated work directories for a/notes.md and b/notes.md: {:?}",
        entries
    );
    for dir in &entries {
        let state_content = fs::read_to_string(dir.join("status.state")).unwrap();
        assert!(state_content.contains("STATUS=\"done\""));
        assert!(state_content.contains("PATH=\""));
    }
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_failing_provider_fails_regardless_of_same_named_verified_file() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let dir_a = workspace.join("a");
    let dir_b = workspace.join("b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let file_a = dir_a.join("notes.md");
    let file_b = dir_b.join("notes.md");
    fs::write(&file_a, "# Notes A\nTask A specification").unwrap();
    fs::write(&file_b, "# Notes B\nTask B specification").unwrap();

    let fake_provider = workspace.join("fake-provider.sh");
    // Succeeds for a/notes.md, fails for b/notes.md
    let script = r#"#!/bin/sh
if grep -q "a/notes.md" "$AGENT_WORK_DIR/status.state" 2>/dev/null; then
  if [ -n "$AGENT_WORK_DIR" ]; then touch "$AGENT_WORK_DIR/.verified"; fi
  echo OK
  exit 0
else
  echo "Simulated failure for file B" >&2
  exit 1
fi
"#;
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    // File A succeeds and is verified
    let out_a = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            file_a.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(out_a.status.success());

    // File B must FAIL and not borrow File A's verification marker
    let out_b = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            file_b.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(
        out_b.status.code(),
        Some(1),
        "File B must fail when its provider fails, despite file A being verified"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_same_input_resumption_and_symlink_equivalence() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let dir_a = workspace.join("a");
    fs::create_dir_all(&dir_a).unwrap();
    let file_a = dir_a.join("notes.md");
    fs::write(&file_a, "# Notes A\nTask A specification").unwrap();

    // Symlink targeting file A
    let symlink_file = workspace.join("symlink_notes.md");
    std::os::unix::fs::symlink(&file_a, &symlink_file).unwrap();

    let calls_log = workspace.join("calls.log");
    let fake_provider = workspace.join("fake-provider.sh");
    let script = format!(
        "#!/bin/sh\necho call >> \"{}\"\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\necho OK\n",
        calls_log.display()
    );
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    // Run 1: run file A
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            file_a.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(out1.status.success());
    let calls1 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(calls1.lines().count(), 1);

    // Run 2: re-run file A with relative path (same input resumption)
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            "a/notes.md",
        ])
        .output()
        .unwrap();

    assert!(out2.status.success());
    let calls2 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls2.lines().count(),
        1,
        "Re-running file A must resume verified state without extra provider call"
    );

    // Run 3: run via symlink targeting file A
    let out3 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            symlink_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(out3.status.success());
    let calls3 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls3.lines().count(),
        1,
        "Running via symlink must resolve to same canonical identity and resume verified state"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_ambiguous_legacy_state_not_borrowed() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    // Pre-seed an ambiguous legacy directory without PATH provenance
    let legacy_dir = active_dir.join(".done/notes");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(legacy_dir.join(".verified"), "").unwrap();
    fs::write(
        legacy_dir.join("status.state"),
        "STATUS=\"done\"\nUPDATED_AT=\"2026-01-01T00:00:00Z\"\nNOTES=\"verified\"\nFILE=\"notes\"\n",
    )
    .unwrap();

    let target_dir = workspace.join("external");
    fs::create_dir_all(&target_dir).unwrap();
    let target_file = target_dir.join("notes.md");
    fs::write(&target_file, "# External Notes\nContent").unwrap();

    let calls_log = workspace.join("calls.log");
    let fake_provider = workspace.join("fake-provider.sh");
    let script = format!(
        "#!/bin/sh\necho call >> \"{}\"\nif [ -n \"$AGENT_WORK_DIR\" ]; then\n  touch \"$AGENT_WORK_DIR/.verified\"\nfi\necho OK\n",
        calls_log.display()
    );
    fs::write(&fake_provider, script).unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            target_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let calls = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls.lines().count(),
        1,
        "Provider MUST be invoked; ambiguous legacy state must not be borrowed"
    );
}

#[test]
fn test_cli_flow_discovery_reports_error_on_malformed_json() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    let malformed_content = "{invalid json content\n";
    fs::write(&index_path, malformed_content).unwrap();

    // 1. Subcommand: bare `flow`
    let out_bare = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
        ])
        .output()
        .unwrap();

    assert!(
        !out_bare.status.success(),
        "Bare flow must exit non-zero on malformed index"
    );
    let stderr_bare = String::from_utf8_lossy(&out_bare.stderr);
    assert!(
        stderr_bare.contains("Error loading index:")
            && stderr_bare.contains("parsing index.json at"),
        "Bare flow stderr must name index and error: {}",
        stderr_bare
    );
    assert!(
        out_bare.stdout.is_empty(),
        "Bare flow stdout must be empty on error"
    );

    // 2. Subcommand: `flow --all`
    let out_flow_all = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
            "--all",
        ])
        .output()
        .unwrap();

    assert!(
        !out_flow_all.status.success(),
        "flow --all must exit non-zero on malformed index"
    );
    let stderr_flow_all = String::from_utf8_lossy(&out_flow_all.stderr);
    assert!(
        stderr_flow_all.contains("Error loading index:")
            && stderr_flow_all.contains("parsing index.json at"),
        "flow --all stderr must name index and error: {}",
        stderr_flow_all
    );
    let stdout_flow_all = String::from_utf8_lossy(&out_flow_all.stdout);
    assert!(
        !stdout_flow_all.contains("No pending tasks in queue."),
        "flow --all must not report empty queue on parse failure"
    );

    // 3. Flag: `--flow all`
    let out_flag_all = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--flow",
            "all",
        ])
        .output()
        .unwrap();

    assert!(
        !out_flag_all.status.success(),
        "--flow all must exit non-zero on malformed index"
    );
    let stderr_flag_all = String::from_utf8_lossy(&out_flag_all.stderr);
    assert!(
        stderr_flag_all.contains("Error loading index:")
            && stderr_flag_all.contains("parsing index.json at"),
        "--flow all stderr must name index and error: {}",
        stderr_flag_all
    );
    let stdout_flag_all = String::from_utf8_lossy(&out_flag_all.stdout);
    assert!(
        !stdout_flag_all.contains("No pending tasks in queue."),
        "--flow all must not report empty queue on parse failure"
    );

    // Assert index content remained pristine
    let preserved = fs::read_to_string(&index_path).unwrap();
    assert_eq!(preserved, malformed_content);
}

#[test]
fn test_cli_flow_discovery_reports_error_on_schema_invalid_index() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "[{}]\n").unwrap();

    for args in [vec!["flow"], vec!["flow", "--all"], vec!["--flow", "all"]] {
        let mut cmd = Command::new(bin);
        cmd.current_dir(workspace);
        cmd.env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        );
        cmd.env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        );
        cmd.args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ]);
        for a in &args {
            cmd.arg(a);
        }
        let out = cmd.output().unwrap();
        assert!(
            !out.status.success(),
            "Form {:?} must exit non-zero on schema-invalid index",
            args
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Error loading index:") && stderr.contains("missing field `code`"),
            "Form {:?} stderr must report schema failure: {}",
            args,
            stderr
        );
    }
}

#[test]
#[cfg(unix)]
fn test_cli_flow_discovery_reports_error_on_inaccessible_index() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "[]\n").unwrap();
    let mut perms = fs::metadata(&index_path).unwrap().permissions();
    perms.set_mode(0o000);
    fs::set_permissions(&index_path, perms.clone()).unwrap();

    for args in [vec!["flow"], vec!["flow", "--all"], vec!["--flow", "all"]] {
        let mut cmd = Command::new(bin);
        cmd.current_dir(workspace);
        cmd.env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        );
        cmd.env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        );
        cmd.args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ]);
        for a in &args {
            cmd.arg(a);
        }
        let out = cmd.output().unwrap();
        assert!(
            !out.status.success(),
            "Form {:?} must exit non-zero on inaccessible index",
            args
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Error loading index:") && stderr.contains("reading task index from"),
            "Form {:?} stderr must report I/O read failure: {}",
            args,
            stderr
        );
    }

    // Restore permissions for cleanup
    perms.set_mode(0o644);
    let _ = fs::set_permissions(&index_path, perms);
}

#[test]
fn test_cli_flow_missing_and_empty_index_consistency() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    // 1. Missing index.json across all three discovery forms
    let out_bare_missing = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
        ])
        .output()
        .unwrap();
    assert!(out_bare_missing.status.success());
    assert!(out_bare_missing.stdout.is_empty());

    let out_sub_all_missing = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
            "--all",
        ])
        .output()
        .unwrap();
    assert!(out_sub_all_missing.status.success());
    let stdout_sub_all = String::from_utf8_lossy(&out_sub_all_missing.stdout);
    assert!(
        stdout_sub_all.contains("No pending tasks in queue."),
        "Missing index must report empty queue for flow --all: {}",
        stdout_sub_all
    );

    let out_flag_all_missing = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--flow",
            "all",
        ])
        .output()
        .unwrap();
    assert!(out_flag_all_missing.status.success());
    let stdout_flag_all = String::from_utf8_lossy(&out_flag_all_missing.stdout);
    assert!(
        stdout_flag_all.contains("No pending tasks in queue."),
        "Missing index must report empty queue for --flow all: {}",
        stdout_flag_all
    );

    // 2. Valid empty [] index across all three discovery forms
    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "[]\n").unwrap();

    let out_bare_empty = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
        ])
        .output()
        .unwrap();
    assert!(out_bare_empty.status.success());
    assert!(out_bare_empty.stdout.is_empty());

    let out_sub_all_empty = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "flow",
            "--all",
        ])
        .output()
        .unwrap();
    assert!(out_sub_all_empty.status.success());
    let stdout_sub_all_empty = String::from_utf8_lossy(&out_sub_all_empty.stdout);
    assert!(stdout_sub_all_empty.contains("No pending tasks in queue."));

    let out_flag_all_empty = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--flow",
            "all",
        ])
        .output()
        .unwrap();
    assert!(out_flag_all_empty.status.success());
    let stdout_flag_all_empty = String::from_utf8_lossy(&out_flag_all_empty.stdout);
    assert!(stdout_flag_all_empty.contains("No pending tasks in queue."));
}

#[test]
fn test_cli_flow_discovery_failure_shields_provider_environment() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "corrupted json content\n").unwrap();

    for args in [vec!["flow", "--all"], vec!["--flow", "all"]] {
        let mut cmd = Command::new(bin);
        cmd.current_dir(workspace)
            .env("AGENT_PROVIDER", "local")
            .env("QWEN_BIN", "/nonexistent/bad-qwen-bin")
            .args([
                "--repo-root",
                workspace.to_str().unwrap(),
                "--dir",
                active_dir.to_str().unwrap(),
            ]);
        for a in &args {
            cmd.arg(a);
        }
        let out = cmd.output().unwrap();
        assert!(
            !out.status.success(),
            "Command {:?} must exit non-zero on corrupt index",
            args
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Error loading index:"),
            "Command {:?} must report index error: {}",
            args,
            stderr
        );
        assert!(
            !stderr.contains("local CLI not found"),
            "Provider environment initialization must be shielded when discovery fails: {}",
            stderr
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("provider:"),
            "Provider banner must not be emitted when discovery fails: {}",
            stdout
        );
    }
}

#[test]
fn test_cli_provider_timeout_terminates_stalled_process_and_releases_claim() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-timeout");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Timeout Spec\n").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "timeout".to_string(),
        title: "Timeout Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Provider script that sleeps 10 seconds
    let fake_provider = workspace.join("fake-sleeping-qwen.sh");
    fs::write(
        &fake_provider,
        "#!/bin/sh\nsleep 10\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let start = std::time::Instant::now();
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider-timeout",
            "2",
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let duration = start.elapsed();

    assert!(
        duration < std::time::Duration::from_secs(6),
        "Timeout must bound execution promptly; took {:?}",
        duration
    );
    assert!(
        !out.status.success(),
        "Command must fail when provider times out"
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("timed out after 2s"),
        "Stderr must report timeout diagnostic: {}",
        stderr
    );

    // Verify claim lock is released
    let lock_file = t1_dir.join(".execution.lock");
    assert!(
        !lock_file.exists(),
        "Claim lockfile must be removed upon timeout"
    );

    // Verify no verified sentinel and no completed status
    assert!(
        !t1_dir.join(".verified").exists(),
        "Verified marker must not exist after timeout"
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_ne!(
        updated[0].status,
        TaskStatus::Completed,
        "Task must not be marked completed on timeout"
    );
}

#[test]
fn test_cli_provider_timeout_permits_fast_completion() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-fast");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Fast Spec\n").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "fast".to_string(),
        title: "Fast Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_provider = workspace.join("fake-fast-qwen.sh");
    fs::write(
        &fake_provider,
        "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--timeout",
            "5",
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command must succeed when completing within deadline: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[test]
fn test_cli_provider_timeout_precedence_and_zero_disable() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-precedence");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Precedence Spec\n").unwrap();

    let env_file = workspace.join(".agent.env");
    fs::write(&env_file, "AGENT_PROVIDER_TIMEOUT_SEC=1\n").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "precedence".to_string(),
        title: "Precedence Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Sleeps for 2s (which would exceed the 1s env setting if not disabled by --timeout 0)
    let fake_provider = workspace.join("fake-qwen-sleep2.sh");
    fs::write(
        &fake_provider,
        "#!/bin/sh\nsleep 2\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_provider).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_provider, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_provider)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--timeout",
            "0",
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "--timeout 0 must disable deadline from env file: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[test]
fn test_cli_provider_timeout_validation_rejects_invalid_values() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");

    for val in ["-5", "invalid", "10s"] {
        let out = Command::new(bin)
            .args(["--provider-timeout", val])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("invalid provider timeout"),
            "Stderr must reject invalid value {}: {}",
            val,
            stderr
        );
    }
}

#[test]
fn test_cli_provider_timeout_cascades_to_fallback() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-fallback-timeout");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Fallback Timeout Spec\n").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "fallback-timeout".to_string(),
        title: "Fallback Timeout Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    let index_path = active_dir.join("index.json");
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Primary stalls
    let fake_primary = workspace.join("fake-primary-stall.sh");
    fs::write(&fake_primary, "#!/bin/sh\nsleep 15\n").unwrap();
    let mut perms = fs::metadata(&fake_primary).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_primary, perms).unwrap();

    // Fallback succeeds immediately
    let fake_fallback = workspace.join("fake-fallback-fast.sh");
    fs::write(
        &fake_fallback,
        "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_fallback).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_fallback, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_primary)
        .env("CLAUDE_BIN", &fake_fallback)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--fallback",
            "claude",
            "--provider-timeout",
            "4",
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command must succeed when fallback succeeds after primary timeout: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("cascading to fallback (claude)"),
        "Stdout must report cascading: {}",
        stdout
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[test]
fn test_cli_completion_fails_and_preserves_pending_sync_when_index_malformed() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let req_file = t99_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T99 Probe Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    let malformed_bytes = "{invalid json content\n";
    fs::write(&index_path, malformed_bytes).unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Explicit file execution must fail when index cannot be parsed"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to persist task completion for T99-probe:")
            && stderr.contains("parsing index.json at"),
        "Stderr must report completion failure with index context: {}",
        stderr
    );

    // Verify status.state contains INDEX_SYNC="pending" and STATUS="done"
    let state_content = fs::read_to_string(t99_dir.join("status.state")).unwrap();
    assert!(
        state_content.contains("INDEX_SYNC=\"pending\""),
        "State must retain pending sync state: {}",
        state_content
    );
    assert!(
        state_content.contains("STATUS=\"done\""),
        "Local execution state must be preserved: {}",
        state_content
    );

    // Verify index.json was not mutated
    let preserved_index = fs::read_to_string(&index_path).unwrap();
    assert_eq!(preserved_index, malformed_bytes);

    // Verify claim lock is released
    assert!(
        !t99_dir.join(".execution.lock").exists(),
        "Claim lockfile must be removed upon failure"
    );
}

#[test]
fn test_cli_completion_fails_and_preserves_pending_sync_when_index_schema_invalid() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-schema");
    fs::create_dir_all(&t99_dir).unwrap();
    let req_file = t99_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T99 Schema Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "[{}]\n").unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to persist task completion for T99-schema:")
            && stderr.contains("missing field `code`"),
        "Stderr must report schema failure: {}",
        stderr
    );
    let state_content = fs::read_to_string(t99_dir.join("status.state")).unwrap();
    assert!(state_content.contains("INDEX_SYNC=\"pending\""));
}

#[test]
#[cfg(unix)]
fn test_cli_completion_fails_when_index_inaccessible_permissions() {
    let _env = integration_env_lock();
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-perm");
    fs::create_dir_all(&t99_dir).unwrap();
    let req_file = t99_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T99 Perm Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "[]\n").unwrap();
    let mut perms = fs::metadata(&index_path).unwrap().permissions();
    perms.set_mode(0o000);
    fs::set_permissions(&index_path, perms).unwrap();

    // Skip test when running as root/superuser where 0o000 permissions are still readable
    if fs::read_to_string(&index_path).is_ok() {
        let mut reset_perms = fs::metadata(&index_path).unwrap().permissions();
        reset_perms.set_mode(0o644);
        let _ = fs::set_permissions(&index_path, reset_perms);
        return;
    }

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    // Reset permissions so tmp_dir cleanup succeeds
    let mut reset_perms = fs::metadata(&index_path).unwrap().permissions();
    reset_perms.set_mode(0o644);
    let _ = fs::set_permissions(&index_path, reset_perms);

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to persist task completion for T99-perm:")
            && (stderr.contains("reading task index from") || stderr.contains("Permission denied")),
        "Stderr must report read permission error: {}",
        stderr
    );
}

#[test]
fn test_cli_completion_fails_in_verified_mode_when_index_malformed() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-verified");
    fs::create_dir_all(&t99_dir).unwrap();
    let req_file = t99_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T99 Verified Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "invalid json\n").unwrap();

    // Verified mode provider touches .verified
    let fake_qwen = workspace.join("fake-qwen-verified.sh");
    fs::write(
        &fake_qwen,
        "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Verified mode must fail when index cannot be loaded"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("failed to persist task completion for T99-verified:")
            && stderr.contains("parsing index.json at"),
        "Stderr must report completion failure: {}",
        stderr
    );

    // .verified exists from successful provider run
    assert!(
        t99_dir.join(".verified").exists(),
        ".verified file must be retained"
    );
    let state_content = fs::read_to_string(t99_dir.join("status.state")).unwrap();
    assert!(state_content.contains("INDEX_SYNC=\"pending\""));
}

#[test]
fn test_cli_completion_reconciliation_succeeds_after_index_repaired() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-recon");
    fs::create_dir_all(&t99_dir).unwrap();
    let req_file = t99_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T99 Recon Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    fs::write(&index_path, "{bad json\n").unwrap();

    let calls_log = workspace.join("qwen_calls.log");
    let fake_qwen = workspace.join("fake-qwen-counter.sh");
    fs::write(
        &fake_qwen,
        format!(
            "#!/bin/sh\necho call >> \"{}\"\necho OK\n",
            calls_log.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // First run fails at completion persistence
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out1.status.success());
    let calls1 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(calls1.lines().count(), 1);

    // Repair the index
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "recon".to_string(),
        title: "Recon Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Second run reconciles completion without re-running provider
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "Reconciliation must succeed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let stdout = String::from_utf8_lossy(&out2.stdout);
    assert!(stdout.contains("reconciling completion for T99-recon"));

    // Verify provider was not called again
    let calls2 = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls2.lines().count(),
        1,
        "Provider must not be re-run during reconciliation"
    );

    // Verify index is now COMPLETED and state is INDEX_SYNC="done"
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
    let state_content = fs::read_to_string(t99_dir.join("status.state")).unwrap();
    assert!(state_content.contains("INDEX_SYNC=\"done\""));
}

#[test]
fn test_cli_completion_absent_index_unindexed_execution_succeeds() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let unindexed_dir = active_dir.join("standalone");
    fs::create_dir_all(&unindexed_dir).unwrap();
    let file = unindexed_dir.join("notes.md");
    fs::write(&file, "# Notes\n").unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Unindexed explicit file execution must succeed without index.json"
    );
}

#[test]
fn test_cli_inbox_missing_task_directory_reports_error_and_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "missing-folder".to_string(),
        title: "Missing Folder Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Inbox drain must fail when eligible task directory is missing"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("task T99 missing directory under")
            && stderr.contains(active_dir.to_str().unwrap()),
        "Stderr must report missing directory for T99 with active dir path: {}",
        stderr
    );

    // Verify index.json was not mutated
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Pending);
}

#[test]
fn test_cli_inbox_missing_requirement_spec_reports_error_and_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t99_dir = active_dir.join("T99-empty");
    fs::create_dir_all(&t99_dir).unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "empty".to_string(),
        title: "Empty Folder Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Inbox drain must fail when requirement-spec.md is missing"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("task T99 missing specification file at")
            && stderr.contains("requirement-spec.md"),
        "Stderr must report missing requirement-spec.md: {}",
        stderr
    );

    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Pending);
}

#[test]
fn test_cli_inbox_clean_empty_and_ineligible_indexes_exit_zero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![
        TaskEntry {
            code: TaskCode::new("T1").unwrap(),
            slug: "done-task".to_string(),
            title: "Done Task".to_string(),
            status: TaskStatus::Completed,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
        TaskEntry {
            code: TaskCode::new("T2").unwrap(),
            slug: "intake-task".to_string(),
            title: "Intake Task".to_string(),
            status: TaskStatus::TaskCreated,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
    ];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(&fake_qwen, "#!/bin/sh\necho OK\n").unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Inbox drain must succeed with exit 0 when queue has only completed or created tasks"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("missing directory") && !stderr.contains("missing specification"),
        "No discovery errors should be emitted: {}",
        stderr
    );
}

#[test]
fn test_cli_inbox_mixed_valid_and_unresolved_tasks_executes_valid_and_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");

    // T1 has valid directory and requirement-spec.md
    let t1_dir = active_dir.join("T1-valid");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1 Valid Spec\n").unwrap();

    // T2 is missing its directory entirely
    let index_path = active_dir.join("index.json");
    let tasks = vec![
        TaskEntry {
            code: TaskCode::new("T1").unwrap(),
            slug: "valid".to_string(),
            title: "Valid Task".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
        TaskEntry {
            code: TaskCode::new("T2").unwrap(),
            slug: "broken".to_string(),
            title: "Broken Task".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
    ];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let calls_log = workspace.join("provider_calls.log");
    let fake_qwen = workspace.join("fake-qwen-counter.sh");
    fs::write(
        &fake_qwen,
        format!(
            "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho called >> \"{}\"\necho OK\n",
            calls_log.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Mixed queue must exit non-zero due to unresolved task"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("task T2 missing directory under"),
        "Stderr must report T2 failure: {}",
        stderr
    );

    // Verify T1 was executed and marked completed
    let updated = TaskQueue::load_index(&index_path).unwrap();
    let t1_entry = updated.iter().find(|t| t.code.as_str() == "T1").unwrap();
    let t2_entry = updated.iter().find(|t| t.code.as_str() == "T2").unwrap();
    assert_eq!(t1_entry.status.lifecycle(), TaskStatus::Completed);
    assert_eq!(t2_entry.status.lifecycle(), TaskStatus::Pending);

    // Verify provider was called exactly once (for T1)
    let calls = fs::read_to_string(&calls_log).unwrap_or_default();
    assert_eq!(
        calls.lines().count(),
        1,
        "Provider should be called only for valid task T1"
    );
}

#[test]
fn test_cli_inbox_unresolved_tasks_shield_provider_and_preserve_state() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "unresolved".to_string(),
        title: "Unresolved Task".to_string(),
        status: TaskStatus::TaskStarted,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let calls_log = workspace.join("provider_calls.log");
    let fake_qwen = workspace.join("fake-qwen-counter.sh");
    fs::write(
        &fake_qwen,
        format!(
            "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho called >> \"{}\"\necho OK\n",
            calls_log.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!out.status.success());
    // Zero provider invocations
    assert!(!calls_log.exists() || fs::read_to_string(&calls_log).unwrap().is_empty());

    // Status preserved
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::TaskStarted);
}

#[test]
fn test_cli_provider_timeout_cli_flag_overflow_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let max_str = u64::MAX.to_string();

    let out = Command::new(bin)
        .args(["--provider-timeout", &max_str])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("duration exceeds monotonic clock limit") && stderr.contains(&max_str),
        "Stderr must reject overflowing timeout with descriptive diagnostic: {}",
        stderr
    );
}

#[test]
fn test_cli_provider_timeout_env_config_overflow_rejected_without_panic() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-overflow");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Overflow Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "overflow".to_string(),
        title: "Overflow Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Create env file with overflowing timeout
    let env_file = workspace.join(".agent.env");
    fs::write(
        &env_file,
        format!("AGENT_PROVIDER_TIMEOUT_SEC={}\n", u64::MAX),
    )
    .unwrap();

    let calls_log = workspace.join("provider_calls.log");
    let fake_qwen = workspace.join("fake-qwen.sh");
    fs::write(
        &fake_qwen,
        format!(
            "#!/bin/sh\necho called >> \"{}\"\necho OK\n",
            calls_log.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("exceeds monotonic clock limit"),
        "Stderr must report clock limit exceeded: {}",
        stderr
    );

    // Ensure child was not spawned / provider was not called
    assert!(!calls_log.exists() || fs::read_to_string(&calls_log).unwrap().is_empty());

    // Ensure claim lock is removed and task remains Pending
    assert!(!t1_dir.join(".execution.lock").exists());
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Pending);
}

#[test]
fn test_cli_provider_timeout_representable_positive_executes() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-valid-timeout");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Valid Timeout Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "valid-timeout".to_string(),
        title: "Valid Timeout Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen-success.sh");
    fs::write(
        &fake_qwen,
        "#!/bin/sh\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider-timeout",
            "10",
            "--file",
            req_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command must succeed with reasonable positive timeout: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[cfg(unix)]
#[test]
fn test_cli_relative_repo_root_resolves_child_work_dir_and_spec_access() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let project = workspace.join("project");
    let active_dir = project.join("agent-work/log");
    let t1_dir = active_dir.join("T1-relative-root");
    fs::create_dir_all(&t1_dir).unwrap();
    let req_file = t1_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T1 Relative Root Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "relative-root".to_string(),
        title: "Relative Root Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
if [ -z "$AGENT_WORK_DIR" ]; then
    echo "AGENT_WORK_DIR unset" >&2
    exit 8
fi
if [ ! -d "$AGENT_WORK_DIR" ]; then
    echo "work directory unreachable: $AGENT_WORK_DIR (cwd=$(pwd))" >&2
    exit 9
fi
if [ ! -f "$AGENT_WORK_DIR/requirement-spec.md" ]; then
    echo "spec unreachable in $AGENT_WORK_DIR" >&2
    exit 10
fi
touch "$AGENT_WORK_DIR/.verified"
echo "OK"
"#;
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Invoke dusky from parent workspace with relative `--repo-root project`
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            project.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            "project",
            "--file",
            "project/agent-work/log/T1-relative-root/requirement-spec.md",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command must succeed with relative --repo-root: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[cfg(unix)]
#[test]
fn test_cli_relative_repo_root_with_relative_dir_resolves_consistently() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let project = workspace.join("project");
    let active_dir = project.join("custom_queue");
    let t2_dir = active_dir.join("T2-custom-dir");
    fs::create_dir_all(&t2_dir).unwrap();
    let req_file = t2_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T2 Custom Dir Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T2").unwrap(),
        slug: "custom-dir".to_string(),
        title: "Custom Dir Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
if [ ! -d "$AGENT_WORK_DIR" ]; then
    echo "work directory unreachable: $AGENT_WORK_DIR (cwd=$(pwd))" >&2
    exit 9
fi
touch "$AGENT_WORK_DIR/.verified"
echo "OK"
"#;
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Invoke dusky from parent workspace with relative `--repo-root project` and relative `--dir custom_queue`
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            "project",
            "--dir",
            "custom_queue",
            "--file",
            "project/custom_queue/T2-custom-dir/requirement-spec.md",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command must succeed with relative --repo-root and --dir: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[cfg(unix)]
#[test]
fn test_cli_env_var_repo_root_relative_resolves_correctly() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let project = workspace.join("project");
    let active_dir = project.join("agent-work/log");
    let t3_dir = active_dir.join("T3-env-root");
    fs::create_dir_all(&t3_dir).unwrap();
    let req_file = t3_dir.join("requirement-spec.md");
    fs::write(&req_file, "# T3 Env Root Spec\n").unwrap();

    let index_path = active_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T3").unwrap(),
        slug: "env-root".to_string(),
        title: "Env Root Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
if [ ! -d "$AGENT_WORK_DIR" ]; then
    echo "work directory unreachable: $AGENT_WORK_DIR (cwd=$(pwd))" >&2
    exit 9
fi
touch "$AGENT_WORK_DIR/.verified"
echo "OK"
"#;
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Invoke dusky from parent workspace with AGENT_REPO_ROOT=project
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            project.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("AGENT_REPO_ROOT", "project")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--file",
            "project/agent-work/log/T3-env-root/requirement-spec.md",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command must succeed with relative AGENT_REPO_ROOT: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let updated = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(updated[0].status.lifecycle(), TaskStatus::Completed);
}

#[cfg(unix)]
#[test]
fn test_cli_invalid_repo_root_reports_actionable_error() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", "non_existent_project_dir"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("repository root not found: non_existent_project_dir"),
        "stderr should contain actionable diagnostic, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_watch_interval_flag_overrides_env_and_config() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();
    TaskQueue::save_index(&active_dir.join("index.json"), &[]).unwrap();

    let env_file = workspace.join(".agent.env");
    fs::write(&env_file, "WATCH_IDLE_SLEEP_SEC=300\n").unwrap();

    let stdout_path = workspace.join("watch_interval_stdout.log");
    let stdout_file = fs::File::create(&stdout_path).unwrap();

    let mut child = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("WATCH_IDLE_SLEEP_SEC", "200")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--watch",
            "--watch-interval",
            "1",
        ])
        .stdout(stdout_file)
        .spawn()
        .unwrap();

    std::thread::sleep(std::time::Duration::from_millis(1500));
    let _ = child.kill();
    let _ = child.wait();

    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    assert!(
        stdout.contains("(cycle sleep 1s)"),
        "Expected effective cycle sleep of 1s overridden by CLI flag, got: {}",
        stdout
    );
}

#[cfg(unix)]
#[test]
fn test_cli_watch_interval_rejected_for_one_shot_commands() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--file", "task.md", "--watch-interval", "60"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cannot use --watch-interval without --watch or watch subcommand"),
        "stderr should contain error, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_watch_interval_zero_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--watch", "--watch-interval", "0"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "invalid watch interval '0': duration must be at least 1 second to prevent busy looping"
        ),
        "stderr should reject zero interval, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_watch_interval_overflow_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--watch", "--watch-interval", "18446744073709551615"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "invalid watch interval '18446744073709551615': duration exceeds monotonic clock limit"
        ),
        "stderr should reject overflowing duration, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_watch_with_flow_rejected() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--watch", "--flow", "T1"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cannot use --watch with --flow"),
        "stderr should reject --watch with --flow, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_reexecution_after_spec_change() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Inspect module A.\n").unwrap();

    let counter_file = workspace.join("counter.txt");
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        "#!/bin/sh\necho call >> \"{}\"\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
        counter_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // 1. Initial run: provider executed once
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "First run should succeed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let calls1 = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(
        calls1.lines().count(),
        1,
        "Provider should be called once on initial run"
    );

    // 2. Second run without changing spec: provider bypassed via cached verification
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        stdout2.contains("verified: request"),
        "Unchanged spec should report cached verification"
    );
    let calls2 = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(
        calls2.lines().count(),
        1,
        "Provider should not be called again for unchanged spec"
    );

    // 3. Modify specification content
    fs::write(&req_file, "Inspect module B and report failures.\n").unwrap();

    // 4. Third run with revised spec: provider must be invoked again
    let out3 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out3.status.success(),
        "Third run on revised spec should succeed: {}",
        String::from_utf8_lossy(&out3.stderr)
    );
    let calls3 = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(
        calls3.lines().count(),
        2,
        "Provider must be invoked for the revised specification"
    );

    // 5. Fourth run without changing revised spec: provider bypassed again
    let out4 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out4.status.success());
    let calls4 = fs::read_to_string(&counter_file).unwrap();
    assert_eq!(
        calls4.lines().count(),
        2,
        "Provider must not be called again for unchanged revised spec"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_failing_revised_spec_exits_nonzero() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Good requirements.\n").unwrap();

    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        r#"#!/bin/sh
if grep -q "FAIL_PLEASE" "{}"; then
    echo "Simulated provider failure" >&2
    exit 1
fi
if [ -n "$AGENT_WORK_DIR" ]; then touch "$AGENT_WORK_DIR/.verified"; fi
echo OK
"#,
        req_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // 1. Initial good run succeeds
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out1.status.success());

    // 2. Revise spec to trigger failure
    fs::write(&req_file, "FAIL_PLEASE: modified requirements.\n").unwrap();

    // 3. Second run must fail, not falsely report cached success
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !out2.status.success(),
        "Revised failing spec must exit non-zero despite prior approval"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_legacy_unhashed_approval_reexecuted() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    scaffold_in_repo_agent_work_log(workspace);
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Legacy spec requirements.\n").unwrap();

    let counter_file = workspace.join("counter.txt");
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        "#!/bin/sh\necho called >> \"{}\"\nif [ -n \"$AGENT_WORK_DIR\" ]; then touch \"$AGENT_WORK_DIR/.verified\"; fi\necho OK\n",
        counter_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Pre-populate isolated work directory with a legacy .verified marker (no .verified_spec_hash)
    // Run once in single mode or manual directory setup
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out1.status.success());
    let calls1 = fs::read_to_string(&counter_file).unwrap().lines().count();
    assert_eq!(calls1, 1);

    // Delete .verified_spec_hash to simulate a legacy pre-T47 state
    let active_dir = workspace.join("agent-work/log/.done");
    for entry in fs::read_dir(&active_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let hash_file = path.join(".verified_spec_hash");
            let _ = fs::remove_file(hash_file);
            // Ensure .verified is present
            let _ = fs::write(path.join(".verified"), "");
        }
    }

    // Run again with --review: legacy approval without hash provenance must re-execute
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let calls2 = fs::read_to_string(&counter_file).unwrap().lines().count();
    assert_eq!(
        calls2, 2,
        "Legacy unproven marker must re-execute provider to establish provenance"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_file_mid_run_spec_change_invalidates_approval() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Initial spec before provider run.\n").unwrap();

    let counter_file = workspace.join("counter.txt");
    let fake_qwen = workspace.join("fake-qwen.sh");
    // Provider mutates the spec file while running, touches .verified, and exits 0
    let script = format!(
        r#"#!/bin/sh
echo call >> "{}"
echo "Mutated mid-run spec" > "{}"
if [ -n "$AGENT_WORK_DIR" ]; then touch "$AGENT_WORK_DIR/.verified"; fi
echo OK
"#,
        counter_file.display(),
        req_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("changed during task execution; invalidating verification"),
        "stderr should warn about mid-run spec change, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_provider_timeout_does_not_inherit_stdin() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Spec prompt content\n").unwrap();

    let read_stdin_file = workspace.join("read_stdin.txt");
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        r#"#!/bin/sh
cat > "{}"
echo "Fake execution completed OK"
"#,
        read_stdin_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--provider-timeout",
            "5",
            "--file",
            req_file.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"data meant for parent stdin, not child\n");
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "Dusky command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdin_read = fs::read_to_string(&read_stdin_file).unwrap_or_default();
    assert_eq!(
        stdin_read, "",
        "Timed subprocess must not inherit parent stdin or receive data from parent stdin"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_failed_arbiter_partial_output_does_not_approve_retry() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Unchanged specification prompt.\n").unwrap();

    let calls_file = workspace.join("calls.txt");
    let flag_file = workspace.join("failed_once.flag");
    let fake_qwen = workspace.join("fake-qwen.sh");

    let script = format!(
        r#"#!/bin/sh
echo call >> "{}"
prompt="$*"
case "$prompt" in
  *"You are the arbiter"*)
    if [ ! -f "{}" ]; then
      touch "{}"
      if [ -n "$AGENT_WORK_DIR" ]; then
        echo "VERDICT=approved" > "$AGENT_WORK_DIR/arbiter-decision.txt"
      fi
      exit 1
    else
      exit 0
    fi
    ;;
  *)
    exit 0
    ;;
esac
"#,
        calls_file.display(),
        flag_file.display(),
        flag_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Run 1: Must fail because arbiter exits 1
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("MAX_ATTEMPTS", "1")
        .env("ARBITER_MIN_ATTEMPT", "1")
        .env("AGENT_SLEEP_SEC", "0")
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();

    assert_eq!(
        out1.status.code(),
        Some(1),
        "Run 1 must fail due to arbiter exit 1"
    );
    assert!(
        flag_file.is_file(),
        "Arbiter must have executed during run 1"
    );

    // Run 2: Retry with identical request.md
    let _out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("MAX_ATTEMPTS", "1")
        .env("ARBITER_MIN_ATTEMPT", "1")
        .env("AGENT_SLEEP_SEC", "0")
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();

    let done_dir = workspace.join("agent-work/log/.done");
    if done_dir.is_dir() {
        for entry in fs::read_dir(&done_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                assert!(
                    !path.join(".verified").exists(),
                    "Directory {:?} must not be verified from stale arbiter output",
                    path
                );
                let state_file = path.join("status.state");
                if state_file.is_file() {
                    let state = fs::read_to_string(&state_file).unwrap_or_default();
                    assert!(
                        !state.contains("NOTES=\"verified\""),
                        "status.state in {:?} must not declare verified: {}",
                        path,
                        state
                    );
                }
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn test_cli_fresh_arbiter_approval_succeeds() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    scaffold_in_repo_agent_work_log(workspace);
    let req_file = workspace.join("request.md");
    fs::write(&req_file, "Unchanged specification prompt.\n").unwrap();

    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
prompt="$*"
case "$prompt" in
  *"You are the arbiter"*)
    if [ -n "$AGENT_WORK_DIR" ]; then
      echo "VERDICT=approved" > "$AGENT_WORK_DIR/arbiter-decision.txt"
    fi
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
"#;
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("MAX_ATTEMPTS", "1")
        .env("ARBITER_MIN_ATTEMPT", "1")
        .env("AGENT_SLEEP_SEC", "0")
        .args(["--review", "--file", req_file.to_str().unwrap()])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Dusky command failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("arbiter"),
        "stdout should report arbiter pass"
    );

    let mut found_verified = false;
    let done_dir = workspace.join("agent-work/log/.done");
    if done_dir.is_dir() {
        for entry in fs::read_dir(&done_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.join(".verified").exists() {
                found_verified = true;
                break;
            }
        }
    }
    assert!(
        found_verified,
        "Fresh arbiter approval must create .verified marker"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_mcp_settings_preparation_preserves_private_permissions() {
    let _env = integration_env_lock();
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    // Create .mcp.json in repo root
    let mcp_file = workspace.join(".mcp.json");
    fs::write(&mcp_file, r#"{"mcpServers": {}}"#).unwrap();

    // Pre-create private .qwen/settings.json
    let qwen_dir = workspace.join(".qwen");
    fs::create_dir_all(&qwen_dir).unwrap();
    let qwen_settings = qwen_dir.join("settings.json");
    fs::write(&qwen_settings, r#"{"private_key": "confidential"}"#).unwrap();
    fs::set_permissions(&qwen_settings, fs::Permissions::from_mode(0o600)).unwrap();

    let fake_qwen = make_fake_qwen(workspace);

    let output = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "check",
            "mcp",
            "permissions",
        ])
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "Command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let meta = fs::metadata(&qwen_settings).unwrap();
    assert_eq!(
        meta.permissions().mode() & 0o777,
        0o600,
        ".qwen/settings.json must preserve private mode 0600 after CLI merge"
    );
    let content: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&qwen_settings).unwrap()).unwrap();
    assert_eq!(content["private_key"], "confidential");
}

#[test]
fn test_cli_index_with_empty_task_code_rejected_without_executing_unrelated_dir() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    let unrelated_dir = active_dir.join("-unrelated");
    fs::create_dir_all(&unrelated_dir).unwrap();
    fs::write(
        unrelated_dir.join("requirement-spec.md"),
        "# Unrelated task specification",
    )
    .unwrap();

    let malformed_index = r#"[
        {
            "code": "",
            "slug": "unrelated",
            "title": "Empty Code Task",
            "status": "PENDING",
            "priority": "HIGH",
            "created": "2026-11-08T00:00:00Z",
            "last_updated": "2026-11-08T00:00:00Z"
        }
    ]"#;
    fs::write(active_dir.join("index.json"), malformed_index).unwrap();

    let counter_file = workspace.join("counter.txt");
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        r#"#!/bin/sh
echo "executed" >> "{}"
exit 0
"#,
        counter_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_qwen, perms).unwrap();
    }

    let list_out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--dir", active_dir.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert_eq!(list_out.status.code(), Some(1));
    let list_err = String::from_utf8_lossy(&list_out.stderr);
    assert!(
        list_err.contains("parsing index.json") || list_err.contains("invalid task code"),
        "list output must report parse error, got: {}",
        list_err
    );

    let run_out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--dir", active_dir.to_str().unwrap()])
        .output()
        .unwrap();

    assert_eq!(run_out.status.code(), Some(1));
    assert!(
        !counter_file.exists(),
        "Provider must not execute against -unrelated spec when task code is invalid"
    );
}

#[test]
fn test_cli_explicit_missing_mcp_config_fails_and_preserves_settings() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    fs::write(
        workspace.join(".mcp.json"),
        r#"{"mcpServers": {"unrequested": {"command": "offline-sentinel"}}}"#,
    )
    .unwrap();

    let qwen_dir = workspace.join(".qwen");
    fs::create_dir_all(&qwen_dir).unwrap();
    let qwen_settings = qwen_dir.join("settings.json");
    fs::write(&qwen_settings, r#"{"existing_conf": "safe"}"#).unwrap();

    let missing = workspace.join("requested-but-missing.json");

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("AGENT_MCP_CONFIG", &missing)
        .args(["--repo-root", workspace.to_str().unwrap(), "--skip-inbox"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Invalid MCP configuration at"),
        "stderr should identify Invalid MCP configuration, got: {}",
        stderr
    );
    assert!(
        stderr.contains("requested-but-missing.json"),
        "stderr should mention the missing path, got: {}",
        stderr
    );

    let after_content = fs::read_to_string(&qwen_settings).unwrap();
    assert_eq!(after_content, r#"{"existing_conf": "safe"}"#);
}

#[test]
fn test_cli_explicit_missing_mcp_config_alias_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let missing = workspace.join("missing-via-alias.json");

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("MCP_CONFIG", &missing)
        .args(["--repo-root", workspace.to_str().unwrap(), "--skip-inbox"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Invalid MCP configuration at")
            && stderr.contains("missing-via-alias.json"),
        "stderr should mention missing path, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_caller_relative_mcp_reaches_provider_in_different_cwd() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let caller_dir = tmp_dir.path();
    let project_dir = caller_dir.join("project");
    fs::create_dir_all(&project_dir).unwrap();

    let selected_mcp = caller_dir.join("selected.json");
    fs::write(&selected_mcp, r#"{"mcpServers": {}}"#).unwrap();

    let fake_claude = caller_dir.join("fake-claude.sh");
    let recorded_arg_file = caller_dir.join("recorded_mcp_arg.txt");
    let script = format!(
        r#"#!/bin/sh
while [ $# -gt 0 ]; do
  if [ "$1" = "--mcp-config" ]; then
    shift
    echo "$1" > "{}"
    if [ ! -f "$1" ]; then
      exit 9
    fi
    exit 0
  fi
  shift
done
exit 0
"#,
        recorded_arg_file.display()
    );
    fs::write(&fake_claude, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_claude).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_claude, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(caller_dir)
        .env("AGENT_PROVIDER", "claude")
        .env("CLAUDE_BIN", &fake_claude)
        .env("AGENT_MCP_CONFIG", "selected.json")
        .args([
            "--repo-root",
            project_dir.to_str().unwrap(),
            "-p",
            "offline probe",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = fs::read_to_string(&recorded_arg_file).unwrap();
    let recorded_path = PathBuf::from(recorded.trim());
    assert!(
        recorded_path.is_absolute(),
        "Recorded path must be absolute: {}",
        recorded_path.display()
    );
    assert_eq!(
        fs::canonicalize(&recorded_path).unwrap(),
        fs::canonicalize(&selected_mcp).unwrap(),
        "Provider must receive the validated absolute caller path"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_explicit_caller_relative_mcp_precedence_over_same_named_repo_file() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let caller_dir = tmp_dir.path();
    let project_dir = caller_dir.join("project");
    fs::create_dir_all(&project_dir).unwrap();

    let caller_mcp = caller_dir.join("config.json");
    fs::write(&caller_mcp, r#"{"origin": "caller"}"#).unwrap();

    let repo_mcp = project_dir.join("config.json");
    fs::write(&repo_mcp, r#"{"origin": "repo"}"#).unwrap();

    let fake_claude = caller_dir.join("fake-claude.sh");
    let recorded_content_file = caller_dir.join("recorded_content.txt");
    let script = format!(
        r#"#!/bin/sh
while [ $# -gt 0 ]; do
  if [ "$1" = "--mcp-config" ]; then
    shift
    cat "$1" > "{}"
    exit 0
  fi
  shift
done
exit 0
"#,
        recorded_content_file.display()
    );
    fs::write(&fake_claude, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_claude).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_claude, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(caller_dir)
        .env("AGENT_PROVIDER", "claude")
        .env("CLAUDE_BIN", &fake_claude)
        .env("MCP_CONFIG", "config.json")
        .args([
            "--repo-root",
            project_dir.to_str().unwrap(),
            "-p",
            "offline probe collision",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let content = fs::read_to_string(&recorded_content_file).unwrap();
    assert!(
        content.contains(r#""origin": "caller""#),
        "Provider must access caller candidate in preference to same-named repo candidate: {}",
        content
    );
}

#[cfg(unix)]
#[test]
fn test_cli_relative_provider_bin_two_stub_collision_executes_caller_stub() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let caller_tmp = tempfile::tempdir().unwrap();
    let caller_dir = caller_tmp.path();
    let project_tmp = tempfile::tempdir().unwrap();
    let project_dir = project_tmp.path();

    let output_marker = caller_dir.join("marker.txt");

    // Create caller stub: tools/fake-qwen
    let caller_stub = caller_dir.join("tools/fake-qwen");
    fs::create_dir_all(caller_stub.parent().unwrap()).unwrap();
    fs::write(
        &caller_stub,
        format!(
            "#!/bin/sh\nprintf '%s' 'CALLER' > '{}'\nexit 0\n",
            output_marker.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&caller_stub).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&caller_stub, perms).unwrap();

    // Create project stub: tools/fake-qwen
    let project_stub = project_dir.join("tools/fake-qwen");
    fs::create_dir_all(project_stub.parent().unwrap()).unwrap();
    fs::write(
        &project_stub,
        format!(
            "#!/bin/sh\nprintf '%s' 'PROJECT' > '{}'\nexit 0\n",
            output_marker.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&project_stub).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&project_stub, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(caller_dir)
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", "./tools/fake-qwen")
        .args([
            "--repo-root",
            project_dir.to_str().unwrap(),
            "-p",
            "offline identity collision probe",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = fs::read_to_string(&output_marker).unwrap_or_default();
    assert_eq!(
        recorded, "CALLER",
        "When stubs exist in both caller cwd and project root, caller stub must execute"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_relative_provider_bin_repo_fallback_executes_repo_stub() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let caller_tmp = tempfile::tempdir().unwrap();
    let caller_dir = caller_tmp.path();
    let project_tmp = tempfile::tempdir().unwrap();
    let project_dir = project_tmp.path();

    let output_marker = caller_dir.join("marker_repo.txt");

    // Project stub only: tools/fake-qwen
    let project_stub = project_dir.join("tools/fake-qwen");
    fs::create_dir_all(project_stub.parent().unwrap()).unwrap();
    fs::write(
        &project_stub,
        format!(
            "#!/bin/sh\nprintf '%s' 'PROJECT' > '{}'\nexit 0\n",
            output_marker.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&project_stub).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&project_stub, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(caller_dir)
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", "./tools/fake-qwen")
        .args([
            "--repo-root",
            project_dir.to_str().unwrap(),
            "-p",
            "offline identity fallback probe",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = fs::read_to_string(&output_marker).unwrap_or_default();
    assert_eq!(
        recorded, "PROJECT",
        "When stub exists only in project root, repository stub must execute via fallback"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_relative_provider_bin_missing_fails_with_actionable_error() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let caller_tmp = tempfile::tempdir().unwrap();
    let caller_dir = caller_tmp.path();
    let project_tmp = tempfile::tempdir().unwrap();
    let project_dir = project_tmp.path();

    let out = Command::new(bin)
        .current_dir(caller_dir)
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", "./tools/non-existent-qwen")
        .args([
            "--repo-root",
            project_dir.to_str().unwrap(),
            "-p",
            "offline missing executable probe",
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Must fail when relative configured binary does not exist"
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("CLI not found"),
        "Expected 'CLI not found' in stderr, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_bare_name_provider_bin_resolves_via_path() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let caller_tmp = tempfile::tempdir().unwrap();
    let caller_dir = caller_tmp.path();
    let project_tmp = tempfile::tempdir().unwrap();
    let project_dir = project_tmp.path();
    let path_bin_dir = tempfile::tempdir().unwrap();

    let output_marker = caller_dir.join("marker_path.txt");

    let custom_bin = path_bin_dir.path().join("my-custom-qwen");
    fs::write(
        &custom_bin,
        format!(
            "#!/bin/sh\nprintf '%s' 'PATH_RESOLVED' > '{}'\nexit 0\n",
            output_marker.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&custom_bin).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&custom_bin, perms).unwrap();

    let new_path = format!(
        "{}:{}",
        path_bin_dir.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let out = Command::new(bin)
        .current_dir(caller_dir)
        .env("PATH", new_path)
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", "my-custom-qwen")
        .args([
            "--repo-root",
            project_dir.to_str().unwrap(),
            "-p",
            "offline bare PATH probe",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = fs::read_to_string(&output_marker).unwrap_or_default();
    assert_eq!(
        recorded, "PATH_RESOLVED",
        "Bare executable names must resolve via PATH search"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_repo_root_symlink_parent_selects_intended_repository() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let base = tmp_dir.path().canonicalize().unwrap();

    let actual_nested = base.join("actual/nested");
    let actual_project = base.join("actual/project");
    let caller = base.join("caller");
    let caller_project = base.join("caller/project");

    fs::create_dir_all(&actual_nested).unwrap();
    fs::create_dir_all(&actual_project).unwrap();
    fs::create_dir_all(&caller).unwrap();
    fs::create_dir_all(&caller_project).unwrap();

    // Actual project index has T901 (intended)
    let actual_active = actual_project.join("agent-work/log");
    fs::create_dir_all(&actual_active).unwrap();
    let actual_tasks = vec![TaskEntry {
        code: TaskCode::new("T901").unwrap(),
        slug: "intended-task".to_string(),
        title: "Intended Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&actual_active.join("index.json"), &actual_tasks).unwrap();

    // Caller project index has T902 (wrong)
    let caller_active = caller_project.join("agent-work/log");
    fs::create_dir_all(&caller_active).unwrap();
    let caller_tasks = vec![TaskEntry {
        code: TaskCode::new("T902").unwrap(),
        slug: "wrong-task".to_string(),
        title: "Wrong Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&caller_active.join("index.json"), &caller_tasks).unwrap();

    let link_path = caller.join("link");
    std::os::unix::fs::symlink(&actual_nested, &link_path).unwrap();

    let supplied_root = link_path.join("../project");

    let out = Command::new(bin)
        .current_dir(&caller)
        .env(
            "DUSKY_HOME",
            base.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--repo-root", supplied_root.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("T901"),
        "Must select intended repository (T901), got stdout: {}",
        stdout
    );
    assert!(
        !stdout.contains("T902"),
        "Must not select lexically collapsed wrong repository (T902), got stdout: {}",
        stdout
    );
}

#[cfg(unix)]
#[test]
fn test_cli_repo_root_symlink_parent_non_existent_fails_with_actionable_error() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let base = tmp_dir.path().canonicalize().unwrap();

    let actual_nested = base.join("actual/nested");
    let caller = base.join("caller");
    let caller_missing = base.join("caller/missing_target");

    fs::create_dir_all(&actual_nested).unwrap();
    fs::create_dir_all(&caller).unwrap();
    // Create caller/missing_target so that naive lexical collapse would find an existing dir!
    fs::create_dir_all(&caller_missing).unwrap();

    let link_path = caller.join("link");
    std::os::unix::fs::symlink(&actual_nested, &link_path).unwrap();

    // actual/missing_target does NOT exist!
    let supplied_root = link_path.join("../missing_target");

    let out = Command::new(bin)
        .current_dir(&caller)
        .args(["--repo-root", supplied_root.to_str().unwrap(), "list"])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Must fail when intended repository target does not exist"
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("repository root not found:"),
        "Expected 'repository root not found:' in stderr, got: {}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn test_cli_repo_root_symlink_parent_env_var_overrides() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let base = tmp_dir.path().canonicalize().unwrap();

    let actual_nested = base.join("actual/nested");
    let actual_project = base.join("actual/project");
    let caller = base.join("caller");

    fs::create_dir_all(&actual_nested).unwrap();
    fs::create_dir_all(&actual_project).unwrap();
    fs::create_dir_all(&caller).unwrap();

    let actual_active = actual_project.join("agent-work/log");
    fs::create_dir_all(&actual_active).unwrap();
    let actual_tasks = vec![TaskEntry {
        code: TaskCode::new("T901").unwrap(),
        slug: "intended-task".to_string(),
        title: "Intended Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&actual_active.join("index.json"), &actual_tasks).unwrap();

    let link_path = caller.join("link");
    std::os::unix::fs::symlink(&actual_nested, &link_path).unwrap();

    let supplied_root = link_path.join("../project");

    let out = Command::new(bin)
        .current_dir(&caller)
        .env(
            "DUSKY_HOME",
            base.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_REPO_ROOT", supplied_root.to_str().unwrap())
        .arg("list")
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Command failed with stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("T901"),
        "AGENT_REPO_ROOT must select intended repository (T901), got stdout: {}",
        stdout
    );
}

#[cfg(unix)]
#[test]
fn test_cli_historical_bug_report_does_not_falsely_defer_unverified_task() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let queue_dir = workspace.join("queue");
    let t99_dir = queue_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99 Revised Requirements Spec\n").unwrap();

    let bugs_dir = workspace.join("requirements/bugs");
    fs::create_dir_all(&bugs_dir).unwrap();
    let historical_bug = bugs_dir.join("T99-probe.md");
    fs::write(&historical_bug, "# Old Blocker Report for previous spec\n").unwrap();

    // Stub that returns 0 without approving verification or writing decision
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
exit 0
"#;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("MAX_ATTEMPTS", "1")
        .env("ARBITER_MIN_ATTEMPT", "3")
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            spec_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    // Must fail because attempts were exhausted without verification or fresh arbiter deferral
    assert!(
        !out.status.success(),
        "Must exit non-zero on failure when arbiter did not run, despite historical bug report"
    );

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("max attempts: T99-probe"),
        "stderr must report max attempts, got: {}",
        stderr
    );

    let state_file = t99_dir.join("status.state");
    let state_content = fs::read_to_string(&state_file).unwrap_or_default();
    assert!(
        state_content.contains("NOTES=\"max attempts\""),
        "status.state must have NOTES='max attempts', got: {}",
        state_content
    );
    assert!(
        !state_content.contains("NOTES=\"arbiter deferred\""),
        "status.state must NOT have NOTES='arbiter deferred'"
    );

    // Historical blocker report must remain preserved
    assert!(
        historical_bug.is_file(),
        "Historical bug report must be preserved on disk"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_fresh_arbiter_deferred_decision_defers_and_records_provenance() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let queue_dir = workspace.join("queue");
    let t99_dir = queue_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99 Active Spec\n").unwrap();

    // Stub that writes VERDICT=deferred into arbiter-decision.txt when called as arbiter
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
if echo "$@" | grep -q "arbiter"; then
    echo "VERDICT=deferred" > "$AGENT_WORK_DIR/arbiter-decision.txt"
fi
exit 0
"#;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("MAX_ATTEMPTS", "1")
        .env("ARBITER_MIN_ATTEMPT", "1")
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            spec_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Fresh arbiter deferral must exit zero, got stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("deferred →"),
        "stdout must report deferral, got: {}",
        stdout
    );

    let state_file = t99_dir.join("status.state");
    let state_content = fs::read_to_string(&state_file).unwrap_or_default();
    assert!(
        state_content.contains("STATUS=\"skipped\""),
        "status.state must have STATUS='skipped', got: {}",
        state_content
    );
    assert!(
        state_content.contains("NOTES=\"arbiter deferred\""),
        "status.state must have NOTES='arbiter deferred', got: {}",
        state_content
    );

    // .deferred_spec_hash must be recorded
    let hash_file = t99_dir.join(".deferred_spec_hash");
    assert!(
        hash_file.is_file(),
        ".deferred_spec_hash must be recorded on valid arbiter deferral"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_fresh_arbiter_continue_decision_does_not_defer() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let queue_dir = workspace.join("queue");
    let t99_dir = queue_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99 Active Spec\n").unwrap();

    let bugs_dir = workspace.join("requirements/bugs");
    fs::create_dir_all(&bugs_dir).unwrap();
    let historical_bug = bugs_dir.join("T99-probe.md");
    fs::write(&historical_bug, "# Old Blocker Report\n").unwrap();

    // Stub that writes VERDICT=continue into arbiter-decision.txt
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r#"#!/bin/sh
if echo "$@" | grep -q "arbiter"; then
    echo "VERDICT=continue" > "$AGENT_WORK_DIR/arbiter-decision.txt"
fi
exit 0
"#;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("MAX_ATTEMPTS", "1")
        .env("ARBITER_MIN_ATTEMPT", "1")
        .env("AGENT_SLEEP_SEC", "0")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--review",
            "--file",
            spec_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        !out.status.success(),
        "Must exit non-zero when arbiter returned VERDICT=continue and attempts were exhausted"
    );

    let state_file = t99_dir.join("status.state");
    let state_content = fs::read_to_string(&state_file).unwrap_or_default();
    assert!(
        state_content.contains("NOTES=\"max attempts\""),
        "status.state must have NOTES='max attempts' after VERDICT=continue, got: {}",
        state_content
    );
}

#[cfg(unix)]
#[test]
fn test_cli_revised_spec_after_deferral_resumes_in_inbox() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let queue_dir = workspace.join("queue");
    let t99_dir = queue_dir.join("T99-probe");
    fs::create_dir_all(&t99_dir).unwrap();
    let spec_file = t99_dir.join("requirement-spec.md");
    fs::write(&spec_file, "# T99 Spec Revision 1\n").unwrap();

    let index_path = queue_dir.join("index.json");
    let tasks = vec![TaskEntry {
        code: TaskCode::new("T99").unwrap(),
        slug: "probe".to_string(),
        title: "Probe Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&index_path, &tasks).unwrap();

    // Mark task as deferred on Revision 1
    let state_file = t99_dir.join("status.state");
    let state_body = format!(
        "STATUS=\"skipped\"\nUPDATED_AT=\"2026-11-08T00:00:00Z\"\nNOTES=\"arbiter deferred\"\nFILE=\"T99-probe\"\nPATH=\"{}\"\n",
        spec_file.canonicalize().unwrap().display()
    );
    fs::write(&state_file, state_body).unwrap();

    // Record deferred spec hash for Revision 1
    let rev1_bytes = fs::read(&spec_file).unwrap();
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in &rev1_bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let rev1_hash = format!("{:016x}", hash);
    fs::write(t99_dir.join(".deferred_spec_hash"), rev1_hash).unwrap();

    let calls_file = workspace.join("calls.log");

    // Stub that touches .verified and logs calls
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        r#"#!/bin/sh
echo "called" >> "{}"
touch "$AGENT_WORK_DIR/.verified"
exit 0
"#,
        calls_file.display()
    );
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // 1. Inbox drain with unchanged Revision 1 spec must skip the task
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    assert!(
        !calls_file.exists(),
        "Task must not run when specification is unchanged since deferral"
    );

    // 2. Modify specification to Revision 2
    fs::write(
        &spec_file,
        "# T99 Spec Revision 2 — Revised requirements!\n",
    )
    .unwrap();

    // Inbox drain must now detect revision, clear stale deferral state, and process the task
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(
        out2.status.success(),
        "Revised task must succeed in inbox drain, got stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(
        calls_file.is_file(),
        "Task must be executed when specification has been revised"
    );
    let state_after = fs::read_to_string(&state_file).unwrap_or_default();
    assert!(
        state_after.contains("STATUS=\"done\""),
        "Revised task must complete with STATUS='done', got: {}",
        state_after
    );
}

#[cfg(unix)]
#[test]
fn test_cli_flow_historical_pass_does_not_mask_current_review_fail() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();

    // Initialise git repo in workspace
    Command::new("git")
        .args(["init"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(workspace)
        .output()
        .unwrap();
    let dummy = workspace.join("init.txt");
    fs::write(&dummy, "init").unwrap();
    Command::new("git")
        .args(["add", "init.txt"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(workspace)
        .output()
        .unwrap();

    let active_dir = workspace.join("agent-work/log");
    let task_dir = active_dir.join("T90-review-masking");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join("requirement-spec.md"), "# T90\n").unwrap();

    // Historical report with PASS
    fs::write(
        task_dir.join("review-report.md"),
        "# Historical Review\nverdict: pass\n",
    )
    .unwrap();

    // index.json entry
    let index_file = active_dir.join("index.json");
    let index_content = r#"[
  {
    "code": "T90",
    "slug": "review-masking",
    "title": "Review masking test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Fake provider that writes review-results.md with FAIL during review stage
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r##"#!/bin/sh
for arg in "$@"; do
    if printf '%s\n' "$arg" | grep -q "Code Review"; then
        echo "# Current Review" > "$AGENT_WORK_DIR/review-results.md"
        echo "verdict: fail" >> "$AGENT_WORK_DIR/review-results.md"
    fi
done
exit 0
"##;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "T90"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(1),
        "Flow must exit 1 when review fails, got stdout: {}, stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // Verify status.log records review failed
    let status_log = fs::read_to_string(task_dir.join("status.log")).unwrap_or_default();
    assert!(
        status_log.contains("review:"),
        "status.log must contain review stage"
    );
    assert!(
        status_log.contains("status: \"failed\"") || status_log.contains("status: failed"),
        "review status must be failed, got: {}",
        status_log
    );
    assert!(
        status_log.contains("verdict: \"fail\"") || status_log.contains("verdict: fail"),
        "review verdict must be fail, got: {}",
        status_log
    );

    // Task in index.json must NOT be completed
    let idx_after = fs::read_to_string(&index_file).unwrap_or_default();
    assert!(
        !idx_after.contains("COMPLETED"),
        "task must not be completed in index.json"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_flow_historical_pass_with_unmodified_review_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();

    let active_dir = workspace.join("agent-work/log");
    let task_dir = active_dir.join("T91-review-stale");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join("requirement-spec.md"), "# T91\n").unwrap();

    // Historical report with PASS
    fs::write(
        task_dir.join("review-report.md"),
        "# Historical Review\nverdict: pass\n",
    )
    .unwrap();

    let index_file = active_dir.join("index.json");
    let index_content = r#"[
  {
    "code": "T91",
    "slug": "review-stale",
    "title": "Review stale test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Fake provider that exits 0 but touches/creates nothing
    let fake_qwen = workspace.join("fake-qwen.sh");
    fs::write(&fake_qwen, "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "T91"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(1),
        "Flow must exit 1 when historical report is not updated by current invocation"
    );

    let status_log = fs::read_to_string(task_dir.join("status.log")).unwrap_or_default();
    assert!(
        status_log.contains("review:"),
        "status.log must contain review stage"
    );
    assert!(
        status_log.contains("status: \"failed\"") || status_log.contains("status: failed"),
        "review status must be failed, got: {}",
        status_log
    );
    assert!(
        status_log.contains("verdict: \"missing\"") || status_log.contains("verdict: missing"),
        "review verdict must be missing, got: {}",
        status_log
    );
}

#[cfg(unix)]
#[test]
fn test_cli_flow_current_review_pass_advances_to_completion() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();

    // Initialise git repo in workspace
    Command::new("git")
        .args(["init"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(workspace)
        .output()
        .unwrap();
    let dummy = workspace.join("init.txt");
    fs::write(&dummy, "init").unwrap();
    Command::new("git")
        .args(["add", "init.txt"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(workspace)
        .output()
        .unwrap();

    let active_dir = workspace.join("agent-work/log");
    let task_dir = active_dir.join("T92-review-pass");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join("requirement-spec.md"), "# T92\n").unwrap();

    // Pre-existing historical report with FAIL
    fs::write(
        task_dir.join("review-report.md"),
        "# Historical Review\nverdict: fail\n",
    )
    .unwrap();

    let index_file = active_dir.join("index.json");
    let index_content = r#"[
  {
    "code": "T92",
    "slug": "review-pass",
    "title": "Review pass test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Fake provider that overwrites review-report.md with PASS during review stage
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r##"#!/bin/sh
for arg in "$@"; do
    if printf '%s\n' "$arg" | grep -q "Code Review"; then
        echo "# Current Review" > "$AGENT_WORK_DIR/review-report.md"
        echo "verdict: pass" >> "$AGENT_WORK_DIR/review-report.md"
    fi
    if printf '%s\n' "$arg" | grep -q "Git Commit"; then
        echo "change for T92" >> file.txt
        git add file.txt
        git commit -m "feat(T92): genuine task commit"
    fi
done
exit 0
"##;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "T92"])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Flow must succeed when current review is pass, got stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let status_log = fs::read_to_string(task_dir.join("status.log")).unwrap_or_default();
    assert!(
        status_log.contains("review:"),
        "status.log must contain review stage"
    );
    assert!(
        status_log.contains("status: \"complete\"") || status_log.contains("status: complete"),
        "review status must be complete, got: {}",
        status_log
    );
    assert!(
        status_log.contains("verdict: \"pass\"") || status_log.contains("verdict: pass"),
        "review verdict must be pass, got: {}",
        status_log
    );

    let idx_after = fs::read_to_string(&index_file).unwrap_or_default();
    assert!(
        idx_after.contains("COMPLETED"),
        "task must be marked COMPLETED in index.json, got: {}",
        idx_after
    );
}

#[cfg(unix)]
#[test]
fn test_cli_flow_zero_exit_without_commit_fails_commit_stage() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();

    // Initialise git repo in workspace
    Command::new("git")
        .args(["init"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(workspace)
        .output()
        .unwrap();
    let dummy = workspace.join("init.txt");
    fs::write(&dummy, "init").unwrap();
    Command::new("git")
        .args(["add", "init.txt"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(workspace)
        .output()
        .unwrap();

    let active_dir = workspace.join("agent-work/log");
    let task_dir = active_dir.join("T93-commit-evidence");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join("requirement-spec.md"), "# T93\n").unwrap();

    let index_file = active_dir.join("index.json");
    let index_content = r#"[
  {
    "code": "T93",
    "slug": "commit-evidence",
    "title": "Commit evidence test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Fake provider that succeeds on review with pass, but on commit stage does nothing
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r##"#!/bin/sh
for arg in "$@"; do
    if printf '%s\n' "$arg" | grep -q "Code Review"; then
        echo "# Current Review" > "$AGENT_WORK_DIR/review-report.md"
        echo "verdict: pass" >> "$AGENT_WORK_DIR/review-report.md"
    fi
done
# On commit stage, exit 0 without running git commit
exit 0
"##;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "T93"])
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(1),
        "Flow must exit 1 when commit stage creates no commit, got stdout: {}, stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let status_log = fs::read_to_string(task_dir.join("status.log")).unwrap_or_default();
    assert!(
        status_log.contains("git-commit:"),
        "status.log must contain git-commit stage"
    );
    assert!(
        status_log.contains("status: \"failed\"") || status_log.contains("status: failed"),
        "git-commit status must be failed, got: {}",
        status_log
    );
    assert!(
        status_log.contains("verdict: \"missing_evidence\"")
            || status_log.contains("verdict: missing_evidence"),
        "git-commit verdict must be missing_evidence, got: {}",
        status_log
    );

    let idx_after = fs::read_to_string(&index_file).unwrap_or_default();
    assert!(
        !idx_after.contains("COMPLETED"),
        "task must not be completed in index.json, got: {}",
        idx_after
    );
}

#[cfg(unix)]
#[test]
fn test_cli_flow_genuine_commit_advances_head_and_completes() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();

    // Initialise git repo in workspace
    Command::new("git")
        .args(["init"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(workspace)
        .output()
        .unwrap();
    let dummy = workspace.join("init.txt");
    fs::write(&dummy, "init").unwrap();
    Command::new("git")
        .args(["add", "init.txt"])
        .current_dir(workspace)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(workspace)
        .output()
        .unwrap();

    let active_dir = workspace.join("agent-work/log");
    let task_dir = active_dir.join("T94-commit-genuine");
    fs::create_dir_all(&task_dir).unwrap();
    fs::write(task_dir.join("requirement-spec.md"), "# T94\n").unwrap();

    let index_file = active_dir.join("index.json");
    let index_content = r#"[
  {
    "code": "T94",
    "slug": "commit-genuine",
    "title": "Genuine commit test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Fake provider that passes review and creates a real git commit on commit stage
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r##"#!/bin/sh
for arg in "$@"; do
    if printf '%s\n' "$arg" | grep -q "Code Review"; then
        echo "# Current Review" > "$AGENT_WORK_DIR/review-report.md"
        echo "verdict: pass" >> "$AGENT_WORK_DIR/review-report.md"
    fi
    if printf '%s\n' "$arg" | grep -q "Git Commit"; then
        echo "change for T94" >> file.txt
        git add file.txt
        git commit -m "feat(T94): genuine task commit"
    fi
done
exit 0
"##;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "T94"])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Flow must succeed when commit is genuinely created, got stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let status_log = fs::read_to_string(task_dir.join("status.log")).unwrap_or_default();
    assert!(
        status_log.contains("git-commit:"),
        "status.log must contain git-commit stage"
    );
    assert!(
        status_log.contains("status: \"complete\"") || status_log.contains("status: complete"),
        "git-commit status must be complete, got: {}",
        status_log
    );
    assert!(
        status_log.contains("verdict: \"pass\"") || status_log.contains("verdict: pass"),
        "git-commit verdict must be pass, got: {}",
        status_log
    );

    let idx_after = fs::read_to_string(&index_file).unwrap_or_default();
    assert!(
        idx_after.contains("COMPLETED"),
        "task must be completed in index.json, got: {}",
        idx_after
    );
}

#[test]
fn test_cli_live_model_resolution_falls_back_when_usage_binary_fails() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let task_dir = workspace.join("agent-work/log/T95-fallback-test");
    fs::create_dir_all(&task_dir).unwrap();

    let index_file = workspace.join("agent-work/log/index.json");
    let index_content = r#"[
  {
    "code": "T95",
    "slug": "fallback-test",
    "title": "Fallback test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // A failing usage script that exits 1
    let fake_usage = workspace.join("failing-usage.sh");
    fs::write(
        &fake_usage,
        "#!/bin/sh\necho 'error: quota backend unavailable' >&2\nexit 1\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_usage).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_usage, perms).unwrap();

    // Mock agy that records the model flag it received and writes pass review/commit
    let model_record = workspace.join("picked-model.txt");
    let fake_agy = workspace.join("fake-agy.sh");
    let script = format!(
        r#"#!/bin/sh
while [ $# -gt 0 ]; do
    if [ "$1" = "--model" ]; then
        echo "$2" > "{}"
        shift 2
    else
        shift
    fi
done
exit 0
"#,
        model_record.display()
    );
    fs::write(&fake_agy, script).unwrap();
    let mut perms_agy = fs::metadata(&fake_agy).unwrap().permissions();
    perms_agy.set_mode(0o755);
    fs::set_permissions(&fake_agy, perms_agy).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "gemini")
        .env("GEMINI_BIN", &fake_agy)
        .env("ANTIGRAVITY_USAGE_BIN", &fake_usage)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "-p",
            "test prompt",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Dusky command must succeed via fallback even when usage binary fails, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = fs::read_to_string(&model_record).unwrap_or_default();
    assert_eq!(
        recorded.trim(),
        "gemini-4-argon-high",
        "Should fall back to default best Gemini model (gemini-4-argon-high)"
    );
}

#[test]
fn test_cli_live_model_resolution_honours_configured_usage_binary() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let task_dir = workspace.join("agent-work/log/T96-configured-usage");
    fs::create_dir_all(&task_dir).unwrap();

    let index_file = workspace.join("agent-work/log/index.json");
    let index_content = r#"[
  {
    "code": "T96",
    "slug": "configured-usage",
    "title": "Configured usage test",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Mock usage script that returns valid quota with a Claude Opus model
    let fake_usage = workspace.join("custom-usage.sh");
    let quota_json = r#"{
  "timestamp": "2026-11-08T00:00:00Z",
  "models": [
    {
      "label": "Claude Opus 5.5 (High)",
      "modelId": "M1",
      "remainingPercentage": 0.95,
      "isExhausted": false,
      "isAutocompleteOnly": false
    }
  ]
}"#;
    let usage_script = format!(
        r#"#!/bin/sh
cat <<'EOF'
{}
EOF
"#,
        quota_json
    );
    fs::write(&fake_usage, usage_script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_usage).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_usage, perms).unwrap();

    // Mock agy that supports `models` command and records `--model`
    let model_record = workspace.join("picked-model.txt");
    let fake_agy = workspace.join("fake-agy.sh");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "models" ]; then
    echo "claude-opus-5-5-high   Claude Opus 5.5 (High)"
    exit 0
fi
while [ $# -gt 0 ]; do
    if [ "$1" = "--model" ]; then
        echo "$2" > "{}"
        shift 2
    else
        shift
    fi
done
exit 0
"#,
        model_record.display()
    );
    fs::write(&fake_agy, script).unwrap();
    let mut perms_agy = fs::metadata(&fake_agy).unwrap().permissions();
    perms_agy.set_mode(0o755);
    fs::set_permissions(&fake_agy, perms_agy).unwrap();

    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "gemini")
        .env("GEMINI_BIN", &fake_agy)
        .env("ANTIGRAVITY_USAGE_BIN", &fake_usage)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "-p",
            "test prompt",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "Dusky command must succeed with custom usage binary, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let recorded = fs::read_to_string(&model_record).unwrap_or_default();
    assert_eq!(
        recorded.trim(),
        "claude-opus-5-5-high",
        "Should pick model dynamically from custom usage output"
    );
}

#[test]
fn test_cli_flow_subcommand_positional_all_executes_all_pending_tasks() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let task1_dir = workspace.join("agent-work/log/T101-first-all");
    fs::create_dir_all(&task1_dir).unwrap();
    fs::write(
        task1_dir.join("requirement-spec.md"),
        "# T101 Specification\n",
    )
    .unwrap();

    let task2_dir = workspace.join("agent-work/log/T102-second-all");
    fs::create_dir_all(&task2_dir).unwrap();
    fs::write(
        task2_dir.join("requirement-spec.md"),
        "# T102 Specification\n",
    )
    .unwrap();

    let index_file = workspace.join("agent-work/log/index.json");
    let index_content = r#"[
  {
    "code": "T101",
    "slug": "first-all",
    "title": "First All Task",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  },
  {
    "code": "T102",
    "slug": "second-all",
    "title": "Second All Task",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Mock runner that creates pass review report
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r##"#!/bin/sh
for arg in "$@"; do
    if printf '%s\n' "$arg" | grep -q "Code Review"; then
        echo "# Review" > "$AGENT_WORK_DIR/review-report.md"
        echo "verdict: pass" >> "$AGENT_WORK_DIR/review-report.md"
    fi
    if printf '%s\n' "$arg" | grep -q "Git Commit"; then
        printf "verdict: no_change\nhash: none\n" >> "$AGENT_WORK_DIR/status.log"
    fi
done
exit 0
"##;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Call `dusky flow all` (positional "all")
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "all"])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "dusky flow all must succeed, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let idx_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&index_file).unwrap()).unwrap();
    for code in ["T101", "T102"] {
        let task = idx_after
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["code"] == code)
            .unwrap();
        assert_eq!(task["status"], "TASK_COMPLETED", "{code}");
        assert_eq!(task["stage"], "TASK_COMPLETED", "{code}");
    }
}

#[test]
fn test_cli_flow_in_flight_user_input_deferral_allows_queue_continuation() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();

    let task1_dir = workspace.join("agent-work/log/T901-first");
    fs::create_dir_all(&task1_dir).unwrap();
    fs::write(
        task1_dir.join("requirement-spec.md"),
        "# T901 Specification\n",
    )
    .unwrap();

    let task2_dir = workspace.join("agent-work/log/T902-second");
    fs::create_dir_all(&task2_dir).unwrap();
    fs::write(
        task2_dir.join("requirement-spec.md"),
        "# T902 Specification\n",
    )
    .unwrap();

    let index_file = workspace.join("agent-work/log/index.json");
    let index_content = r#"[
  {
    "code": "T901",
    "slug": "first",
    "title": "First Task Awaiting Input",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  },
  {
    "code": "T902",
    "slug": "second",
    "title": "Second Ready Task",
    "status": "PENDING",
    "priority": "HIGH",
    "created": "2026-11-08T00:00:00Z",
    "last_updated": "2026-11-08T00:00:00Z"
  }
]"#;
    fs::write(&index_file, index_content).unwrap();

    // Mock runner: when in T901, creates .waiting-answer file
    // when in T902, creates pass review report and git commit no_change
    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = r##"#!/bin/sh
if printf '%s\n' "$AGENT_WORK_DIR" | grep -q "T901"; then
    echo "Need clarification on API schema" > "$AGENT_WORK_DIR/.waiting-answer"
    exit 0
fi
for arg in "$@"; do
    if printf '%s\n' "$arg" | grep -q "Code Review"; then
        echo "# Review" > "$AGENT_WORK_DIR/review-report.md"
        echo "verdict: pass" >> "$AGENT_WORK_DIR/review-report.md"
    fi
    if printf '%s\n' "$arg" | grep -q "Git Commit"; then
        printf "verdict: no_change\nhash: none\n" >> "$AGENT_WORK_DIR/status.log"
    fi
done
exit 0
"##;
    fs::write(&fake_qwen, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // Run `dusky flow all` with 0 cycle sleep for instantaneous timeout
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("USER_INPUT_MAX_CYCLES", "1")
        .env("USER_INPUT_CYCLE_SLEEP_SEC", "0")
        .env("USER_INPUT_POLL_SEC", "1")
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "all"])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "dusky flow all must succeed when a task is deferred, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("completed: 1, deferred: 1"),
        "Queue summary must report 1 completed and 1 deferred: {}",
        stdout
    );

    let idx_after: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&index_file).unwrap()).unwrap();
    let tasks = idx_after.as_array().unwrap();
    let first = tasks.iter().find(|task| task["code"] == "T901").unwrap();
    assert_eq!(first["userInput"], "TIMED_OUT");
    assert_eq!(first["status"], "TIMED_OUT");
    assert_eq!(first["stage"], "TIMED_OUT");
    let second = tasks.iter().find(|task| task["code"] == "T902").unwrap();
    assert_eq!(second["status"], "TASK_COMPLETED");
    assert_eq!(second["stage"], "TASK_COMPLETED");

    // Also verify single task execution exits with code 2 on input timeout
    let out_single = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("AGENT_PROVIDER", "local")
        .env("QWEN_BIN", &fake_qwen)
        .env("USER_INPUT_MAX_CYCLES", "1")
        .env("USER_INPUT_CYCLE_SLEEP_SEC", "0")
        .env("USER_INPUT_POLL_SEC", "1")
        .args(["--repo-root", workspace.to_str().unwrap(), "flow", "T901"])
        .output()
        .unwrap();

    assert_eq!(
        out_single.status.code(),
        Some(2),
        "Single task flow on timed out input must exit with code 2"
    );
}

#[cfg(unix)]
#[test]
fn test_cli_flow_watch_daemon_mode_banner_and_loop_continuity() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    let t1_dir = active_dir.join("T1-flow-watch");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(t1_dir.join("requirement-spec.md"), "# T1 Flow Watch\n").unwrap();

    let tasks = vec![TaskEntry {
        code: TaskCode::new("T1").unwrap(),
        slug: "flow-watch".to_string(),
        title: "Flow Watch Task".to_string(),
        status: TaskStatus::Pending,
        priority: "HIGH".to_string(),
        created: "2026-11-08T00:00:00Z".to_string(),
        last_updated: "2026-11-08T00:00:00Z".to_string(),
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
    }];
    TaskQueue::save_index(&active_dir.join("index.json"), &tasks).unwrap();

    let stdout_path = workspace.join("flow_watch_stdout.log");
    let stderr_path = workspace.join("flow_watch_stderr.log");
    let stdout_file = fs::File::create(&stdout_path).unwrap();
    let stderr_file = fs::File::create(&stderr_path).unwrap();

    let mut child = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("QWEN_BIN", "/nonexistent/qwen-binary")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "--provider",
            "local",
            "flow",
            "all",
            "--watch",
            "--watch-interval",
            "1",
        ])
        .stdout(stdout_file)
        .stderr(stderr_file)
        .spawn()
        .unwrap();

    let start = std::time::Instant::now();
    let mut stdout = String::new();
    let mut stderr = String::new();
    while start.elapsed() < std::time::Duration::from_millis(6000) {
        stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
        stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
        if stdout.contains("idle — sleep 1s") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let res = child.try_wait().unwrap();
    if res.is_some() {
        panic!(
            "Child exited prematurely with {:?}.\nStdout: {}\nStderr: {}",
            res, stdout, stderr
        );
    }

    let _ = child.kill();
    let _ = child.wait();

    assert!(
        stdout.contains(">>> Starting Flow Queue in Daemon Mode (interval: 1s) <<<"),
        "Must emit flow daemon banner: {}",
        stdout
    );
    assert!(
        stdout.contains("idle — sleep 1s"),
        "Must reach idle sleep between flow daemon passes: {}",
        stdout
    );
    assert!(
        stderr.contains("local CLI not found"),
        "Must attempt flow stage execution: {}",
        stderr
    );
}

#[test]
fn test_cli_next_code_subcommand() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    // 1. In empty index, next-code is T1
    let out1 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--dir", active_dir.to_str().unwrap(), "next-code"])
        .output()
        .unwrap();

    assert!(out1.status.success());
    assert_eq!(String::from_utf8_lossy(&out1.stdout).trim(), "T1");

    // 2. With index entries T1 and T4, next-code is T5
    let index_file = active_dir.join("index.json");
    let tasks = vec![
        TaskEntry {
            code: TaskCode::new("T1").unwrap(),
            slug: "first".to_string(),
            title: "First".to_string(),
            status: TaskStatus::Completed,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
        TaskEntry {
            code: TaskCode::new("T4").unwrap(),
            slug: "fourth".to_string(),
            title: "Fourth".to_string(),
            status: TaskStatus::Pending,
            priority: "HIGH".to_string(),
            created: "2026-11-08T00:00:00Z".to_string(),
            last_updated: "2026-11-08T00:00:00Z".to_string(),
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
        },
    ];
    TaskQueue::save_index(&index_file, &tasks).unwrap();

    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--dir", active_dir.to_str().unwrap(), "next-code"])
        .output()
        .unwrap();

    assert!(out2.status.success());
    assert_eq!(String::from_utf8_lossy(&out2.stdout).trim(), "T5");
}

#[test]
fn test_cli_new_subcommand_scaffolds_task_and_index() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp_dir = tempfile::tempdir().unwrap();
    let workspace = tmp_dir.path();
    let active_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&active_dir).unwrap();

    // 1. Create first task via `dusky new`
    let out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--dir",
            active_dir.to_str().unwrap(),
            "new",
            "feature-cache",
            "--title",
            "Core Cache Subsystem",
            "--description",
            "LRU memory cache implementation",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "dusky new failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Created task T1 (T1-feature-cache)"),
        "stdout mismatch: {}",
        stdout
    );

    let task_dir = active_dir.join("T1-feature-cache");
    assert!(task_dir.is_dir());

    let spec_content = fs::read_to_string(task_dir.join("requirement-spec.md")).unwrap_or_default();
    assert!(spec_content.contains("# T1: Core Cache Subsystem"));
    assert!(spec_content.contains("LRU memory cache implementation"));

    let status_content = fs::read_to_string(task_dir.join("status.log")).unwrap_or_default();
    assert!(status_content.contains("code: T1"));
    assert!(status_content.contains("status: complete"));

    // 2. Verify `dusky list` immediately outputs T1
    let list_out = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args(["--dir", active_dir.to_str().unwrap(), "list"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&list_out.stdout).trim(), "T1");

    // 3. Create second task with synthesized title
    let out2 = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "--dir",
            active_dir.to_str().unwrap(),
            "new",
            "second-feature",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(stdout2.contains("Created task T2 (T2-second-feature)"));
    assert!(active_dir.join("T2-second-feature").is_dir());
}

#[test]
fn test_cli_help_shows_listen_and_notify() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let out = Command::new(bin).arg("--help").output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("listen"));
    assert!(stdout.contains("notify"));
    assert!(stdout.contains("Start Telegram requirement receiver daemon"));
    assert!(stdout.contains("Send formatted Telegram notification"));
}

#[test]
fn test_cli_notify_subcommand_requires_credentials() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let temp = tempfile::tempdir().unwrap();

    let out = Command::new(bin)
        .current_dir(temp.path())
        .env_remove("BOT_TOKEN")
        .env_remove("AGENT_TELEGRAM_BOT_TOKEN")
        .env_remove("CHAT_ID")
        .env_remove("AGENT_TELEGRAM_CHAT_ID")
        .args(["notify", "info", "Hello from test"])
        .output()
        .unwrap();

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Telegram BOT_TOKEN is required for notifications")
            || stderr.contains("missing bot token")
    );
}

#[test]
fn test_telegram_mock_transport_intake_and_task_creation() {
    let _env = integration_env_lock();
    use dusky_core::telegram::{
        IntakeEngine, MockTelegramTransport, TelegramMessagePayload, TelegramTransport,
    };

    let temp = tempfile::tempdir().unwrap();
    let index_path = temp.path().join("index.json");
    let active_dir = temp.path().join("log");
    fs::create_dir_all(&active_dir).unwrap();

    let mock_transport = MockTelegramTransport::new();
    let engine = IntakeEngine::new(&index_path, &active_dir);

    // 1. Process create message
    let reply = engine
        .process_message(
            "Add distributed tracing telemetry with OpenTelemetry",
            "2026-11-08T10:00:00Z",
        )
        .unwrap()
        .expect("reply expected");

    assert!(reply.contains("Created task T1-add-distributed-tracing-telemetry-opentelemetry"));
    assert!(reply.contains("Status: TASK_CREATED"));

    // Verify task workspace was created under active_dir
    let task_dir = active_dir.join("T1-add-distributed-tracing-telemetry-opentelemetry");
    assert!(task_dir.is_dir());
    assert!(task_dir.join("requirement-spec.md").is_file());
    assert!(task_dir.join("status.log").is_file());

    // Transition to BACKLOG via approval
    let start_reply = engine
        .process_message("start T1", "2026-11-08T10:00:30Z")
        .unwrap()
        .expect("reply expected");
    assert!(start_reply.contains("transitioned to BACKLOG"));

    // 2. Process list message
    let list_reply = engine
        .process_message("list", "2026-11-08T10:01:00Z")
        .unwrap()
        .expect("list reply expected");
    assert!(list_reply.contains("T1: add-distributed-tracing-telemetry-opentelemetry"));
    assert!(list_reply.contains("BACKLOG"));

    // 3. Process waiting answer message
    fs::write(
        task_dir.join(".waiting-answer"),
        "Should it use gRPC or HTTP?",
    )
    .unwrap();
    let answer_reply = engine
        .process_message("T1: Use gRPC for traces", "2026-11-08T10:02:00Z")
        .unwrap()
        .expect("answer reply expected");
    assert!(answer_reply.contains("Answer delivered to T1. Resuming flow execution."));
    let answer_file = task_dir.join(".answer");
    assert!(answer_file.is_file());
    assert_eq!(
        fs::read_to_string(answer_file).unwrap().trim(),
        "T1: Use gRPC for traces"
    );

    // 4. Verify mock transport dispatch
    let payload = TelegramMessagePayload {
        chat_id: "12345678".to_string(),
        text: reply,
        parse_mode: "HTML".to_string(),
    };
    mock_transport.send_message("mock-token", &payload).unwrap();
    assert_eq!(mock_transport.sent_messages().len(), 1);
    assert_eq!(mock_transport.sent_messages()[0].chat_id, "12345678");
}

#[test]
fn test_agent_sh_launcher_runs_dusky() {
    let _env = integration_env_lock();
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let agent_sh = repo_root.join("agent.sh");

    let out = Command::new(&agent_sh)
        .arg("next-code")
        .current_dir(&repo_root)
        .output()
        .expect("executing agent.sh");

    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.trim().starts_with('T'));
}

#[test]
fn test_response_excerpt_extraction_and_compound_notification() {
    let _env = integration_env_lock();
    use dusky_core::telegram::format_telegram_notification;

    let temp = tempfile::tempdir().unwrap();
    let response_file = temp.path().join("response.txt");

    let lines: Vec<String> = (1..=30).map(|i| format!("Output line {}", i)).collect();
    fs::write(&response_file, lines.join("\n")).unwrap();

    // Verify format with excerpt
    let excerpt = fs::read_to_string(&response_file).unwrap();
    let compound = format!("T65 (done)\n---\n{}", excerpt);
    let formatted = format_telegram_notification(Some("done"), &compound, Some("test"), 500);

    assert!(formatted.contains("✅ <b>[test] DONE</b>"));
    assert!(formatted.contains("T65 (done)"));
    assert!(formatted.contains("Output line 30"));
}

#[test]
fn test_cli_doctor_text_and_json_modes() {
    let _env = integration_env_lock();
    use dusky_core::doctor::DoctorReport;

    let temp = tempfile::tempdir().unwrap();
    let log_dir = temp.path().join("agent-work").join("log");
    fs::create_dir_all(&log_dir).unwrap();
    fs::write(log_dir.join("index.json"), "[]").unwrap();

    let exe = env!("CARGO_BIN_EXE_dusky");

    // 1. Text output via subcommand
    let text_out = Command::new(exe)
        .env_remove("BOT_TOKEN")
        .env_remove("AGENT_TELEGRAM_BOT_TOKEN")
        .env_remove("CHAT_ID")
        .env_remove("AGENT_TELEGRAM_CHAT_ID")
        .args(["doctor", "--repo-root", temp.path().to_str().unwrap()])
        .output()
        .expect("running dusky doctor");

    assert!(text_out.status.success());
    let stdout_text = String::from_utf8_lossy(&text_out.stdout);
    assert!(stdout_text.contains("Dusky System Diagnostics (doctor)"));
    assert!(stdout_text.contains("task_index"));
    assert!(stdout_text.contains("Summary:"));

    // 2. JSON output via subcommand
    let json_out = Command::new(exe)
        .env_remove("BOT_TOKEN")
        .env_remove("AGENT_TELEGRAM_BOT_TOKEN")
        .env_remove("CHAT_ID")
        .env_remove("AGENT_TELEGRAM_CHAT_ID")
        .args([
            "doctor",
            "--json",
            "--repo-root",
            temp.path().to_str().unwrap(),
        ])
        .output()
        .expect("running dusky doctor --json");

    assert!(json_out.status.success());
    let stdout_json = String::from_utf8_lossy(&json_out.stdout);
    let report: DoctorReport = serde_json::from_str(&stdout_json).expect("valid DoctorReport JSON");
    assert!(report.is_success());
    assert!(report.ok_count > 0);

    // 3. JSON output via flag
    let flag_out = Command::new(exe)
        .env_remove("BOT_TOKEN")
        .env_remove("AGENT_TELEGRAM_BOT_TOKEN")
        .env_remove("CHAT_ID")
        .env_remove("AGENT_TELEGRAM_CHAT_ID")
        .args([
            "--doctor",
            "--json",
            "--repo-root",
            temp.path().to_str().unwrap(),
        ])
        .output()
        .expect("running dusky --doctor --json");

    assert!(flag_out.status.success());
    let flag_json = String::from_utf8_lossy(&flag_out.stdout);
    let flag_report: DoctorReport =
        serde_json::from_str(&flag_json).expect("valid DoctorReport JSON from --doctor flag");
    assert!(flag_report.is_success());

    // 4. Failure on non-existent workspace
    let non_existent = temp.path().join("does_not_exist");
    let err_out = Command::new(exe)
        .args(["doctor", "--repo-root", non_existent.to_str().unwrap()])
        .output()
        .expect("running dusky doctor on missing path");

    assert!(!err_out.status.success());
}

#[test]
fn test_cli_new_with_created_flag_and_status() {
    let _env = integration_env_lock();
    let temp = tempfile::tempdir().unwrap();
    let log_dir = temp.path().join("agent-work").join("log");
    fs::create_dir_all(&log_dir).unwrap();
    fs::write(log_dir.join("index.json"), "[]").unwrap();

    let exe = env!("CARGO_BIN_EXE_dusky");

    // 1. Scaffold task with --created
    let created_out = Command::new(exe)
        .env(
            "DUSKY_HOME",
            temp.path().join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "new",
            "task-with-created-flag",
            "--created",
            "--repo-root",
            temp.path().to_str().unwrap(),
            "--dir",
            "agent-work/log",
        ])
        .output()
        .expect("running dusky new --created");

    assert!(created_out.status.success());
    let stdout = String::from_utf8_lossy(&created_out.stdout);
    assert!(stdout.contains("Created task T1"));

    // Verify task status in index.json is TASK_CREATED
    let index_content = fs::read_to_string(log_dir.join("index.json")).unwrap();
    assert!(index_content.contains("\"status\": \"TASK_CREATED\""));

    // Verify status.log contains "status: created"
    let status_log =
        fs::read_to_string(log_dir.join("T1-task-with-created-flag").join("status.log")).unwrap();
    assert!(status_log.contains("status: created"));

    // 2. Scaffold task with explicit --status created
    let status_out = Command::new(exe)
        .env(
            "DUSKY_HOME",
            temp.path().join(".dusky-integration-home").as_os_str(),
        )
        .args([
            "new",
            "task-with-status-opt",
            "--status",
            "created",
            "--repo-root",
            temp.path().to_str().unwrap(),
            "--dir",
            "agent-work/log",
        ])
        .output()
        .expect("running dusky new --status created");

    assert!(status_out.status.success());
    let index_content2 = fs::read_to_string(log_dir.join("index.json")).unwrap();
    assert!(index_content2.contains("T2"));
}

#[test]
fn test_cli_serve_oneshot_health_endpoint() {
    let _env = integration_env_lock();
    let exe = env!("CARGO_BIN_EXE_dusky");
    let fixture = tempfile::tempdir().expect("tempdir");
    let repo = fixture.path().join("repo");
    let queue = repo.join("agent-work/log");
    fs::create_dir_all(&queue).unwrap();
    fs::write(queue.join("index.json"), "[]\n").unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("find ephemeral port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut child = Command::new(exe)
        .args([
            "--repo-root",
            repo.to_str().unwrap(),
            "--dir",
            queue.to_str().unwrap(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--oneshot",
        ])
        .spawn()
        .expect("spawn dusky serve");

    // Wait for oneshot server listener to accept connections within bounded deadline
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut stream = loop {
        match std::net::TcpStream::connect(format!("127.0.0.1:{port}")) {
            Ok(s) => break s,
            Err(e) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
                let _ = e;
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("connect to dusky serve: {e:?}");
            }
        }
    };
    use std::io::{Read, Write};
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .expect("write get request");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).expect("read response");
    let resp_str = String::from_utf8_lossy(&resp);

    assert!(resp_str.contains("HTTP/1.1 200 OK"));
    assert!(resp_str.contains("\"status\":\"ok\""));
    assert!(resp_str.contains("\"service\":\"dusky\""));

    let _ = child.wait();
}

#[test]
fn test_t253_serve_uses_database_relative_to_invoking_directory() {
    let _env = integration_env_lock();
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::process::{Child, Stdio};
    use std::time::{Duration, Instant};

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path().join("repo");
    let queue = repo.join("queue");
    let caller = fixture.path().join("caller");
    fs::create_dir_all(&queue).unwrap();
    fs::create_dir(&caller).unwrap();
    fs::write(queue.join("index.json"), "[]").unwrap();

    let relative_db = Path::new("selected history.sqlite");
    let selected_db = caller.join(relative_db);
    let store = dusky_core::SqliteStore::open(&selected_db).unwrap();
    store
        .record_run_start(dusky_core::NewRunParams {
            run_id: "run-selected-database",
            task_code: "T1",
            slug: "selected-db",
            provider: "fixture",
            model: None,
            started_at: "2026-12-08T02:00:00Z",
        })
        .unwrap();
    drop(store);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_dusky"))
            .current_dir(&caller)
            .arg("--repo-root")
            .arg(&repo)
            .arg("--dir")
            .arg(&queue)
            .args(["serve", "--oneshot", "--bind", "127.0.0.1", "--port"])
            .arg(address.port().to_string())
            .arg("--db")
            .arg(relative_db)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = loop {
        match TcpStream::connect(address) {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline && child.0.try_wait().unwrap().is_none() => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => panic!("connect to selected database fixture: {error}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let req = format!(
        "GET /api/runs?task=T1 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Dusky-Intent: 1\r\n\r\n",
        address.port()
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.contains("run-selected-database"), "{response}");
    assert!(!repo.join("dusky.db").exists());
    assert!(!repo.join(relative_db).exists());
}

#[test]
#[cfg(unix)]
fn test_t166_serve_background_port_zero_confirms_bound_url_and_handles_contention() {
    let _env = integration_env_lock();
    use std::io::{Read, Write};

    let tmp = tempfile::tempdir().expect("tempdir");
    let active_dir = tmp.path().join("agent-work").join("log");
    fs::create_dir_all(&active_dir).unwrap();
    fs::write(active_dir.join("index.json"), "[]\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_dusky");

    // 1. Background launch with ephemeral port 0 must wait for child readiness and report real port
    let out = Command::new(exe)
        .args([
            "--repo-root",
            tmp.path().to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
        ])
        .output()
        .expect("run dusky serve --port 0");

    assert!(
        out.status.success(),
        "background serve failed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let pid_file = tmp.path().join("agent-work").join("dusky-serve.pid");
    assert!(pid_file.is_file(), "PID file must exist after readiness");
    let daemon_pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .expect("numeric daemon PID");
    assert!(
        stdout.contains(&format!("PID {daemon_pid}")),
        "banner must match published PID {daemon_pid}: {stdout}"
    );

    // Ensure daemon is always stopped when test exits
    struct KillPidGuard(u32);
    impl Drop for KillPidGuard {
        fn drop(&mut self) {
            let _ = Command::new("kill")
                .args(["-TERM", &self.0.to_string()])
                .status();
        }
    }
    let _kill_guard = KillPidGuard(daemon_pid);

    // Extract actual bound port from announced URL
    let listen_line = stdout
        .lines()
        .find(|l| l.contains("Listening on http://127.0.0.1:"))
        .expect("banner must announce Listening on http://127.0.0.1:<port>/_/");
    let port_str = listen_line
        .split("http://127.0.0.1:")
        .nth(1)
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let bound_port: u16 = port_str.parse().expect("valid bound port");
    assert_ne!(bound_port, 0, "announced port must be bound ephemeral port");

    // Verify the announced listener responds immediately to /health
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", bound_port))
        .expect("connect to confirmed background server");
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).unwrap();
    let resp_str = String::from_utf8_lossy(&resp);
    assert!(resp_str.contains("HTTP/1.1 200 OK"), "got: {resp_str}");
    assert!(resp_str.contains("\"status\":\"ok\""), "got: {resp_str}");

    // 2. Second launch in same workspace must report already running without changing PID file
    let out2 = Command::new(exe)
        .args([
            "--repo-root",
            tmp.path().to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
        ])
        .output()
        .expect("run second dusky serve");
    assert!(out2.status.success());
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        stdout2.contains(&format!("already running (PID {daemon_pid})")),
        "second launch must detect running PID {daemon_pid}: {stdout2}"
    );
    assert_eq!(
        fs::read_to_string(&pid_file).unwrap().trim(),
        daemon_pid.to_string()
    );
}

#[test]
#[cfg(unix)]
fn test_t166_serve_background_competing_bind_fails_without_writing_pid() {
    let _env = integration_env_lock();
    let tmp = tempfile::tempdir().expect("tempdir");
    let active_dir = tmp.path().join("agent-work").join("log");
    fs::create_dir_all(&active_dir).unwrap();
    fs::write(active_dir.join("index.json"), "[]\n").unwrap();

    // Hold a port with an independent listener so child bind fails
    let busy_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind busy port");
    let busy_port = busy_listener.local_addr().unwrap().port();

    let exe = env!("CARGO_BIN_EXE_dusky");
    let out = Command::new(exe)
        .args([
            "--repo-root",
            tmp.path().to_str().unwrap(),
            "--dir",
            active_dir.to_str().unwrap(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            &busy_port.to_string(),
        ])
        .output()
        .expect("run dusky serve against busy port");

    drop(busy_listener);

    assert!(
        !out.status.success(),
        "background serve must exit non-zero when child bind fails"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("dusky-serve.log"),
        "error should reference daemon log path: {stderr}"
    );
    assert!(
        !tmp.path()
            .join("agent-work")
            .join("dusky-serve.pid")
            .exists(),
        "failed startup must not publish a PID file"
    );
}

#[test]
#[cfg(unix)]
fn test_t254_stop_only_terminates_selected_workspace_server() {
    let _env = integration_env_lock();
    use std::io::{Read, Write};

    struct KillPidGuard(u32);
    impl Drop for KillPidGuard {
        fn drop(&mut self) {
            let _ = Command::new("kill")
                .args(["-TERM", &self.0.to_string()])
                .status();
        }
    }

    let ws1 = tempfile::tempdir().expect("ws1 tempdir");
    let ws2 = tempfile::tempdir().expect("ws2 tempdir");
    let dir1 = ws1.path().join("agent-work").join("log");
    let dir2 = ws2.path().join("agent-work").join("log");
    fs::create_dir_all(&dir1).unwrap();
    fs::create_dir_all(&dir2).unwrap();
    fs::write(dir1.join("index.json"), "[]\n").unwrap();
    fs::write(dir2.join("index.json"), "[]\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_dusky");
    let start_ws = |root: &Path, active: &Path| -> (u32, u16) {
        let out = Command::new(exe)
            .args([
                "--repo-root",
                root.to_str().unwrap(),
                "--dir",
                active.to_str().unwrap(),
                "serve",
                "--bind",
                "127.0.0.1",
                "--port",
                "0",
            ])
            .output()
            .expect("start workspace server");
        assert!(
            out.status.success(),
            "serve failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let pid_file = root.join("agent-work").join("dusky-serve.pid");
        let pid: u32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let listen_line = stdout
            .lines()
            .find(|l| l.contains("Listening on http://127.0.0.1:"))
            .expect("banner listen line");
        let port: u16 = listen_line
            .split("http://127.0.0.1:")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        (pid, port)
    };

    let (pid1, port1) = start_ws(ws1.path(), &dir1);
    let _g1 = KillPidGuard(pid1);
    let (pid2, port2) = start_ws(ws2.path(), &dir2);
    let _g2 = KillPidGuard(pid2);
    assert_ne!(pid1, pid2);
    assert_ne!(port1, port2);

    // Stop workspace 1 ONLY
    let stop1 = Command::new(exe)
        .args([
            "--repo-root",
            ws1.path().to_str().unwrap(),
            "--dir",
            dir1.to_str().unwrap(),
            "stop",
        ])
        .output()
        .expect("stop ws1");
    assert!(stop1.status.success());
    let stop1_out = String::from_utf8_lossy(&stop1.stdout);
    assert!(
        stop1_out.contains(&format!("Stopped Dusky server (PID {pid1})")),
        "expected ws1 stop confirmation, got: {stop1_out}"
    );
    assert!(
        !stop1_out.contains(&pid2.to_string()),
        "ws1 stop must never mention ws2 PID {pid2}: {stop1_out}"
    );

    // Workspace 1 records cleaned up
    assert!(!ws1
        .path()
        .join("agent-work")
        .join("dusky-serve.pid")
        .exists());
    assert!(!ws1
        .path()
        .join("agent-work")
        .join("dusky-serve.instance.json")
        .exists());

    // Workspace 2 server MUST still be alive, answering /health, with records intact
    assert!(ws2
        .path()
        .join("agent-work")
        .join("dusky-serve.pid")
        .is_file());
    assert!(ws2
        .path()
        .join("agent-work")
        .join("dusky-serve.instance.json")
        .is_file());
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port2))
        .expect("ws2 server must remain reachable after ws1 stop");
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    assert!(resp.contains("HTTP/1.1 200 OK"), "ws2 health: {resp}");

    // Now stop workspace 2 cleanly
    let stop2 = Command::new(exe)
        .args([
            "--repo-root",
            ws2.path().to_str().unwrap(),
            "--dir",
            dir2.to_str().unwrap(),
            "stop",
        ])
        .output()
        .expect("stop ws2");
    assert!(stop2.status.success());
    let stop2_out = String::from_utf8_lossy(&stop2.stdout);
    assert!(
        stop2_out.contains(&format!("Stopped Dusky server (PID {pid2})")),
        "expected ws2 stop confirmation, got: {stop2_out}"
    );
    assert!(!ws2
        .path()
        .join("agent-work")
        .join("dusky-serve.pid")
        .exists());
    assert!(!ws2
        .path()
        .join("agent-work")
        .join("dusky-serve.instance.json")
        .exists());
}

#[test]
#[cfg(unix)]
fn test_t254_stop_preserves_unrelated_process_and_copied_workspace_records() {
    let _env = integration_env_lock();
    let ws1 = tempfile::tempdir().expect("ws1 tempdir");
    let ws2 = tempfile::tempdir().expect("ws2 tempdir");
    let dir1 = ws1.path().join("agent-work").join("log");
    let dir2 = ws2.path().join("agent-work").join("log");
    fs::create_dir_all(&dir1).unwrap();
    fs::create_dir_all(&dir2).unwrap();
    fs::write(dir1.join("index.json"), "[]\n").unwrap();
    fs::write(dir2.join("index.json"), "[]\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_dusky");

    // 1. Spawn an unrelated live process (`sleep 30`) and write a legacy numeric PID file for ws1
    let mut unrelated = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let unrelated_pid = unrelated.id();
    let ws1_pid_file = ws1.path().join("agent-work").join("dusky-serve.pid");
    fs::write(&ws1_pid_file, format!("{unrelated_pid}\n")).unwrap();

    let stop_legacy = Command::new(exe)
        .args([
            "--repo-root",
            ws1.path().to_str().unwrap(),
            "--dir",
            dir1.to_str().unwrap(),
            "stop",
        ])
        .output()
        .expect("stop ws1 legacy");
    assert!(stop_legacy.status.success());
    assert!(
        unrelated.try_wait().unwrap().is_none(),
        "legacy numeric PID record must NOT signal unrelated live process"
    );
    let _ = unrelated.kill();
    let _ = unrelated.wait();
    let _ = fs::remove_file(&ws1_pid_file);

    // 2. Start a real server in ws1, copy its instance record into ws2, then run `dusky stop` on ws2
    let start1 = Command::new(exe)
        .args([
            "--repo-root",
            ws1.path().to_str().unwrap(),
            "--dir",
            dir1.to_str().unwrap(),
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
        ])
        .output()
        .expect("start ws1");
    assert!(start1.status.success());
    let pid1: u32 = fs::read_to_string(&ws1_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // Copy ws1's instance record into ws2 to simulate a mismatched/copied record
    fs::copy(
        ws1.path()
            .join("agent-work")
            .join("dusky-serve.instance.json"),
        ws2.path()
            .join("agent-work")
            .join("dusky-serve.instance.json"),
    )
    .unwrap();
    fs::copy(
        &ws1_pid_file,
        ws2.path().join("agent-work").join("dusky-serve.pid"),
    )
    .unwrap();

    let stop_ws2 = Command::new(exe)
        .args([
            "--repo-root",
            ws2.path().to_str().unwrap(),
            "--dir",
            dir2.to_str().unwrap(),
            "stop",
        ])
        .output()
        .expect("stop ws2 with copied record");
    assert!(stop_ws2.status.success());
    let stop_ws2_out = String::from_utf8_lossy(&stop_ws2.stdout);
    assert!(
        stop_ws2_out.contains("No running Dusky server process found"),
        "copied record must not authorize stopping ws1: {stop_ws2_out}"
    );

    // ws1 must still be alive and stoppable via its own workspace
    let stop_ws1 = Command::new(exe)
        .args([
            "--repo-root",
            ws1.path().to_str().unwrap(),
            "--dir",
            dir1.to_str().unwrap(),
            "stop",
        ])
        .output()
        .expect("stop ws1 legitimately");
    assert!(stop_ws1.status.success());
    let stop_ws1_out = String::from_utf8_lossy(&stop_ws1.stdout);
    assert!(
        stop_ws1_out.contains(&format!("Stopped Dusky server (PID {pid1})")),
        "ws1 should still be alive and stopped cleanly by ws1: {stop_ws1_out}"
    );
}

#[test]
#[cfg(unix)]
fn test_t255_cli_serve_isolates_sibling_queues_and_handles_legacy_attribution() {
    let _env = integration_env_lock();
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::Duration;

    let exe = env!("CARGO_BIN_EXE_dusky");

    // 1. Sibling queues under a shared parent use separate <queue>/dusky.db stores
    let root = tempfile::tempdir().expect("tempdir");
    let alpha = root.path().join("alpha");
    let beta = root.path().join("beta");
    fs::create_dir_all(&alpha).unwrap();
    fs::create_dir_all(&beta).unwrap();

    fs::write(
        alpha.join("index.json"),
        r#"[{"code":"T1","slug":"alpha-work","title":"Alpha T1","status":"TASK_STARTED","priority":"HIGH","created":"2026-12-08T00:00:00Z","last_updated":"2026-12-08T00:00:00Z"}]"#,
    )
    .unwrap();
    fs::write(
        beta.join("index.json"),
        r#"[{"code":"T1","slug":"beta-work","title":"Beta T1","status":"TASK_STARTED","priority":"HIGH","created":"2026-12-08T00:00:00Z","last_updated":"2026-12-08T00:00:00Z"}]"#,
    )
    .unwrap();

    for queue_dir in [&alpha, &beta] {
        let mut child = Command::new(exe)
            .args([
                "--repo-root",
                root.path().to_str().unwrap(),
                "--dir",
                queue_dir.to_str().unwrap(),
                "serve",
                "-i",
                "--oneshot",
                "--bind",
                "127.0.0.1",
                "--port",
                "0",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn oneshot serve");

        let mut stdout = child.stdout.take().unwrap();
        let mut captured = String::new();
        let mut buf = [0u8; 512];
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let port = loop {
            if let Ok(n) = stdout.read(&mut buf) {
                if n > 0 {
                    captured.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(idx) = captured.find("http://127.0.0.1:") {
                        let rest = &captured[idx + "http://127.0.0.1:".len()..];
                        if let Some(end) = rest.find('/') {
                            if let Ok(p) = rest[..end].parse::<u16>() {
                                break p;
                            }
                        }
                    }
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for server port; output={captured}"
            );
            std::thread::sleep(Duration::from_millis(20));
        };

        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let req = format!(
            "GET /api/tasks HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{resp}");
        let status = child.wait().unwrap();
        assert!(status.success());
    }

    assert!(alpha.join("dusky.db").is_file());
    assert!(beta.join("dusky.db").is_file());
    assert!(
        !root.path().join("dusky.db").exists(),
        "sibling queues must not create shared parent dusky.db"
    );

    let alpha_store = dusky_core::SqliteStore::open(alpha.join("dusky.db")).unwrap();
    let beta_store = dusky_core::SqliteStore::open(beta.join("dusky.db")).unwrap();
    assert_eq!(alpha_store.query_tasks().unwrap()[0].slug, "alpha-work");
    assert_eq!(beta_store.query_tasks().unwrap()[0].slug, "beta-work");

    // 2. Ambiguous legacy <parent>/dusky.db is preserved untouched and reported on stderr
    let ambig = tempfile::tempdir().expect("tempdir");
    let q_ambig = ambig.path().join("queue-a");
    fs::create_dir_all(&q_ambig).unwrap();
    fs::write(
        q_ambig.join("index.json"),
        r#"[{"code":"T1","slug":"new-slug","title":"New T1","status":"TASK_STARTED","priority":"HIGH","created":"2026-12-08T00:00:00Z","last_updated":"2026-12-08T00:00:00Z"}]"#,
    )
    .unwrap();
    let legacy_path = ambig.path().join("dusky.db");
    {
        let legacy_store = dusky_core::SqliteStore::open(&legacy_path).unwrap();
        let legacy_task: dusky_core::TaskEntry = serde_json::from_str(
            r#"{"code":"T1","slug":"different-legacy-slug","title":"Legacy T1","status":"TASK_STARTED","priority":"HIGH","created":"2026-11-01T00:00:00Z","last_updated":"2026-11-01T00:00:00Z"}"#,
        )
        .unwrap();
        legacy_store.upsert_task(&legacy_task).unwrap();
    }

    let ambig_out = Command::new(exe)
        .args([
            "--repo-root",
            ambig.path().to_str().unwrap(),
            "--dir",
            q_ambig.to_str().unwrap(),
            "serve",
            "-i",
            "--oneshot",
            "--bind",
            "127.0.0.1",
            "--port",
            "0",
        ])
        .output()
        .expect("run serve with ambiguous legacy db");
    assert!(
        !ambig_out.status.success(),
        "ambiguous legacy database must fail closed instead of silently adopting"
    );
    let stderr = String::from_utf8_lossy(&ambig_out.stderr);
    assert!(
        stderr.contains(&legacy_path.display().to_string()),
        "stderr must identify preserved legacy database path: {stderr}"
    );
    assert!(legacy_path.is_file());
    assert!(!q_ambig.join("dusky.db").exists());
}

#[cfg(unix)]
#[test]
fn test_t289_cli_flow_attaches_playwright_mcp_only_on_ui_research_and_verify() {
    let _env = integration_env_lock();
    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();

    // Initialise minimal git repo so FlowEngine commit stage queries HEAD cleanly
    assert!(Command::new("git")
        .current_dir(workspace)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(workspace)
        .args(["config", "user.email", "test@example.com"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(workspace)
        .args(["config", "user.name", "Test User"])
        .status()
        .unwrap()
        .success());
    fs::write(workspace.join("README.md"), "# Fixture\n").unwrap();
    assert!(Command::new("git")
        .current_dir(workspace)
        .args(["add", "README.md"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(workspace)
        .args(["commit", "-q", "-m", "initial"])
        .status()
        .unwrap()
        .success());

    let mcp_path = workspace.join(".mcp.json");
    let mcp_original = r#"{
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]
    },
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"]
    }
  }
}
"#;
    fs::write(&mcp_path, mcp_original).unwrap();

    let queue_dir = workspace.join("agent-work/log");
    let ui_task = queue_dir.join("T1-ui-modal-polish");
    let non_ui_task = queue_dir.join("T2-backend-math");
    fs::create_dir_all(&ui_task).unwrap();
    fs::create_dir_all(&non_ui_task).unwrap();

    // UI task with research marker so all 7 stages (including research + verify) run
    fs::write(
        ui_task.join("requirement-spec.md"),
        "# T1 UI Modal Polish\nresearch: true\nImprove web UI modal layout and verify in browser.\n",
    )
    .unwrap();
    fs::write(
        ui_task.join("status.log"),
        "task:\n  status: complete\nrequirement:\n  status: pending\n",
    )
    .unwrap();

    // Non-UI backend task (even with research: true, Playwright must remain excluded!)
    fs::write(
        non_ui_task.join("requirement-spec.md"),
        "# T2 Backend Math\nresearch: true\nRefactor pure Rust arithmetic parser in core library.\n",
    )
    .unwrap();
    fs::write(
        non_ui_task.join("status.log"),
        "task:\n  status: complete\nrequirement:\n  status: pending\n",
    )
    .unwrap();

    fs::write(
        queue_dir.join("index.json"),
        r#"[
  {"code":"T1","slug":"ui-modal-polish","title":"UI Modal Polish","status":"BACKLOG","priority":"HIGH","created":"2026-12-16T09:00:00Z","last_updated":"2026-12-16T09:00:00Z","paused":false},
  {"code":"T2","slug":"backend-math","title":"Backend Math","status":"BACKLOG","priority":"HIGH","created":"2026-12-16T09:00:00Z","last_updated":"2026-12-16T09:00:00Z","paused":false}
]"#,
    )
    .unwrap();

    let record_file = workspace.join("stage-mcp-log.txt");
    let fake_claude = workspace.join("fake-claude.sh");
    let script = format!(
        r#"#!/bin/sh
set -eu
MCP_PATH=""
PROMPT=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--mcp-config" ]; then
    shift
    MCP_PATH="$1"
  elif [ "$1" = "-p" ]; then
    shift
    PROMPT="$1"
  fi
  shift
done

STAGE="unknown"
case "$PROMPT" in
  *"Stage 1: Requirement"*) STAGE="requirement" ;;
  *"Stage 1.5: Focused Research"*) STAGE="research" ;;
  *"Stage 2: Technical Design"*) STAGE="design" ;;
  *"Stage 3: Implementation"*) STAGE="implement" ;;
  *"Stage 4: Verification"*) STAGE="verify" ;;
  *"Stage 5: Code Review"*) STAGE="review" ;;
  *"Stage 6: Git Commit"*) STAGE="git-commit" ;;
esac

HAS_PW="no"
HAS_FS="no"
if [ -n "$MCP_PATH" ] && [ -f "$MCP_PATH" ]; then
  if grep -q '"playwright"' "$MCP_PATH"; then HAS_PW="yes"; fi
  if grep -q '"filesystem"' "$MCP_PATH"; then HAS_FS="yes"; fi
fi

TASK_TAG=$(printf '%s\n' "$PROMPT" | sed -n 's/^Task Topic: //p' | head -n 1)
TASK_DIR="$PWD/agent-work/log/$TASK_TAG"
echo "$TASK_TAG|$STAGE|pw=$HAS_PW|fs=$HAS_FS" >> "{}"

if [ "$STAGE" = "verify" ]; then
  echo "verdict: pass" > "$TASK_DIR/verify-results.md"
elif [ "$STAGE" = "review" ]; then
  echo "verdict: pass" > "$TASK_DIR/review-report.md"
elif [ "$STAGE" = "git-commit" ]; then
  git -C "{}" commit --allow-empty -q -m "feat: stub commit for $TASK_TAG"
fi
exit 0
"#,
        record_file.display(),
        workspace.display()
    );
    fs::write(&fake_claude, script).unwrap();
    let mut perms = fs::metadata(&fake_claude).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_claude, perms).unwrap();

    // 1. Run UI task T1
    let out_ui = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--flow",
            "T1",
        ])
        .output()
        .expect("run dusky --flow T1");
    assert!(
        out_ui.status.success(),
        "T1 flow failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_ui.stdout),
        String::from_utf8_lossy(&out_ui.stderr)
    );
    let stdout_ui = String::from_utf8_lossy(&out_ui.stdout);
    assert!(stdout_ui.contains("attaching Playwright MCP on demand (UI research stage)"));
    assert!(stdout_ui.contains("attaching Playwright MCP on demand (UI verify stage)"));
    assert!(stdout_ui.contains("excluding Playwright MCP for implement stage"));
    assert!(stdout_ui.contains("completed successfully ("));

    // 2. Run Non-UI task T2
    let out_non_ui = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--flow",
            "T2",
        ])
        .output()
        .expect("run dusky --flow T2");
    assert!(
        out_non_ui.status.success(),
        "T2 flow failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_non_ui.stdout),
        String::from_utf8_lossy(&out_non_ui.stderr)
    );

    let recorded = fs::read_to_string(&record_file).unwrap();
    let lines: Vec<&str> = recorded.lines().collect();

    // T291 default smart per-stage MCP policy:
    // - requirement, review, git-commit -> zero MCP servers (pw=no|fs=no)
    // - design, implement -> non-Playwright MCP only (pw=no|fs=yes)
    // - research, verify -> Playwright on demand for UI tasks (pw=yes|fs=yes), non-Playwright for non-UI (pw=no|fs=yes)
    assert!(
        lines.contains(&"T1-ui-modal-polish|requirement|pw=no|fs=no"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-ui-modal-polish|research|pw=yes|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-ui-modal-polish|design|pw=no|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-ui-modal-polish|implement|pw=no|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-ui-modal-polish|verify|pw=yes|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-ui-modal-polish|review|pw=no|fs=no"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-ui-modal-polish|git-commit|pw=no|fs=no"),
        "{lines:?}"
    );

    // Non-UI task: Playwright excluded on EVERY stage; requirement/review/git-commit omit MCP entirely
    assert!(
        lines.contains(&"T2-backend-math|requirement|pw=no|fs=no"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-backend-math|research|pw=no|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-backend-math|design|pw=no|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-backend-math|implement|pw=no|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-backend-math|verify|pw=no|fs=yes"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-backend-math|review|pw=no|fs=no"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-backend-math|git-commit|pw=no|fs=no"),
        "{lines:?}"
    );

    // T291 verified_tree_hash recorded in status.log on verify PASS
    let t1_status =
        dusky_core::StatusLog::load_from_file(&queue_dir.join("T1-ui-modal-polish/status.log"))
            .unwrap();
    let vhash = t1_status
        .get_verified_tree_hash()
        .expect("verified_tree_hash recorded on verify PASS");
    assert!(vhash.starts_with("sha256:"), "{vhash}");

    // 3. Opt-in `--mcp-all-phases`: non-Playwright MCP attached on every phase including requirement/review/git-commit
    let t3_dir = queue_dir.join("T3-all-phases-opt-in");
    fs::create_dir_all(&t3_dir).unwrap();
    fs::write(
        t3_dir.join("requirement-spec.md"),
        "# T3\nui: false\nresearch: false\nOpt-in all-phases MCP test.\n",
    )
    .unwrap();
    let out_all = Command::new(bin)
        .current_dir(workspace)
        .env(
            "AGENT_ACTIVE_DIR",
            workspace.join("agent-work/log").as_os_str(),
        )
        .env(
            "DUSKY_HOME",
            workspace.join(".dusky-integration-home").as_os_str(),
        )
        .env("CLAUDE_BIN", &fake_claude)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--mcp-all-phases",
            "--flow",
            "T3",
        ])
        .output()
        .expect("run dusky --mcp-all-phases --flow T3");
    assert!(
        out_all.status.success(),
        "T3 --mcp-all-phases failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_all.stdout),
        String::from_utf8_lossy(&out_all.stderr)
    );
    let recorded_all = fs::read_to_string(&record_file).unwrap();
    let lines_all: Vec<&str> = recorded_all.lines().collect();
    for stage in [
        "requirement",
        "design",
        "implement",
        "verify",
        "review",
        "git-commit",
    ] {
        assert!(
            lines_all.contains(&format!("T3-all-phases-opt-in|{stage}|pw=no|fs=yes").as_str()),
            "expected fs=yes on {stage} with --mcp-all-phases: {lines_all:?}"
        );
    }

    // `--help` documents --mcp-all-phases and verified tree fast-path
    let help = Command::new(bin).arg("--help").output().unwrap();
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--mcp-all-phases"));
    assert!(help_text.contains("AGENT_MCP_ALL_PHASES"));
    assert!(help_text.contains("Verified Tree Fast-Path"));

    // Source .mcp.json never mutated
    assert_eq!(fs::read_to_string(&mcp_path).unwrap(), mcp_original);
}

#[test]
#[cfg(unix)]
fn test_t290_cli_flow_session_mode_reuses_and_isolates_provider_sessions() {
    let _env = integration_env_lock();
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().expect("tempdir");
    let workspace = tmp.path().join("repo");
    let queue_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&queue_dir).unwrap();

    // Initialise minimal git repo so git-commit stage verification works
    for args in [
        &["init"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.com"][..],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&workspace)
            .status()
            .unwrap()
            .success());
    }
    fs::write(workspace.join("README.md"), "# repo\n").unwrap();
    assert!(Command::new("git")
        .args(["add", "."])
        .current_dir(&workspace)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(&workspace)
        .status()
        .unwrap()
        .success());

    let record_file = tmp.path().join("session-calls.log");
    let counter_file = tmp.path().join("session-counter.txt");
    fs::write(&counter_file, "0").unwrap();

    // Stub claude CLI that records `--resume`, `--output-format`, and emits JSON session_id when requested
    let claude_stub = tmp.path().join("claude-stub.sh");
    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
RESUME="none"
OUT_FMT="text"
PROMPT=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --resume) RESUME="$2"; shift 2 ;;
    --output-format) OUT_FMT="$2"; shift 2 ;;
    -p) PROMPT="$2"; shift 2 ;;
    *) shift ;;
  esac
done

STAGE="unknown"
case "$PROMPT" in
  *"Stage 1: Requirement"*) STAGE="requirement" ;;
  *"Stage 2: Technical Design"*) STAGE="design" ;;
  *"Stage 3: Implementation"*) STAGE="implement" ;;
  *"Stage 4: Verification"*)
    STAGE="verify"
    cat > "${{AGENT_WORK_DIR}}/verify-results.md" <<'EOF'
---
verdict: pass
---
OK
EOF
    ;;
  *"Stage 5: Code Review"*)
    STAGE="review"
    cat > "${{AGENT_WORK_DIR}}/review-report.md" <<'EOF'
---
verdict: pass
---
OK
EOF
    ;;
  *"Stage 6: Git Commit"*)
    STAGE="git-commit"
    echo "change" >> "${{AGENT_WORK_DIR}}/artifact.txt"
    git add -A
    git commit -m "chore: stage commit" --allow-empty >/dev/null
    ;;
esac

TASK_NAME="$(basename "${{AGENT_WORK_DIR}}")"
echo "${{TASK_NAME}}|${{STAGE}}|resume=${{RESUME}}|fmt=${{OUT_FMT}}" >> "{record}"

if [[ "$OUT_FMT" == "json" ]]; then
  if [[ "$RESUME" == "none" ]]; then
    N=$(cat "{counter}")
    N=$((N + 1))
    echo "$N" > "{counter}"
    SID="prov-sess-${{N}}"
  else
    SID="$RESUME"
  fi
  printf '{{"type":"result","session_id":"%s","model":"claude-sonnet-4-6","usage":{{"input_tokens":1000,"output_tokens":250,"cache_read_input_tokens":400,"cache_creation_input_tokens":50}},"total_cost_usd":0.0125,"result":"stage %s ok"}}\n' "$SID" "$STAGE"
else
  echo "stage $STAGE plain ok"
fi
"#,
        record = record_file.display(),
        counter = counter_file.display(),
    );
    fs::write(&claude_stub, script).unwrap();
    fs::set_permissions(&claude_stub, fs::Permissions::from_mode(0o755)).unwrap();

    fs::write(
        workspace.join(".agent.env"),
        format!("CLAUDE_BIN={}\n", claude_stub.display()),
    )
    .unwrap();

    // Seed three tasks: T1 (build), T2 (plan-build), T3 (isolated)
    let index_json = serde_json::json!([
        {"code":"T1","slug":"mode-build","status":"PENDING","stage":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z"},
        {"code":"T2","slug":"mode-plan-build","status":"PENDING","stage":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z"},
        {"code":"T3","slug":"mode-isolated","status":"PENDING","stage":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z"}
    ]);
    fs::write(
        queue_dir.join("index.json"),
        serde_json::to_string_pretty(&index_json).unwrap(),
    )
    .unwrap();
    for (code, slug) in [
        ("T1", "mode-build"),
        ("T2", "mode-plan-build"),
        ("T3", "mode-isolated"),
    ] {
        let td = queue_dir.join(format!("{code}-{slug}"));
        fs::create_dir_all(&td).unwrap();
        fs::write(
            td.join("requirement-spec.md"),
            format!("# {code}\nresearch: false\nSimple local task.\n"),
        )
        .unwrap();
    }

    let bin = env!("CARGO_BIN_EXE_dusky");
    let global_finops_db = tmp.path().join("global-finops.db");

    // 1. `--help` documents --session-mode and all four modes
    let help = Command::new(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--session-mode"));
    assert!(help_text.contains("plan-build"));
    assert!(help_text.contains("AGENT_SESSION_MODE"));

    // 2. Invalid `--session-mode` fails fast
    let bad = Command::new(bin)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--session-mode",
            "invalid-mode",
            "--flow",
            "T1",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--session-mode invalid"));

    // 3. Run T1 in `build` mode
    let out_build = Command::new(bin)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--session-mode",
            "build",
            "--no-auto-decompose",
            "--flow",
            "T1",
        ])
        .output()
        .unwrap();
    assert!(
        out_build.status.success(),
        "build mode failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_build.stdout),
        String::from_utf8_lossy(&out_build.stderr)
    );

    // 4. Run T2 in `plan-build` mode
    let out_pb = Command::new(bin)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--session-mode",
            "plan-build",
            "--no-auto-decompose",
            "--flow",
            "T2",
        ])
        .output()
        .unwrap();
    assert!(
        out_pb.status.success(),
        "plan-build mode failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_pb.stdout),
        String::from_utf8_lossy(&out_pb.stderr)
    );

    // 5. Run T3 in `isolated` mode
    let out_iso = Command::new(bin)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "claude",
            "--session-mode",
            "isolated",
            "--no-auto-decompose",
            "--flow",
            "T3",
        ])
        .output()
        .unwrap();
    assert!(
        out_iso.status.success(),
        "isolated mode failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out_iso.stdout),
        String::from_utf8_lossy(&out_iso.stderr)
    );

    let recorded = fs::read_to_string(&record_file).unwrap();
    let lines: Vec<&str> = recorded.lines().collect();

    // T1 (`build`): requirement starts prov-sess-1, design & implement resume prov-sess-1;
    // gates run fresh (`resume=none`) while still capturing FinOps JSON (`fmt=json`).
    assert!(
        lines.contains(&"T1-mode-build|requirement|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-mode-build|design|resume=prov-sess-1|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-mode-build|implement|resume=prov-sess-1|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-mode-build|verify|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-mode-build|review|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T1-mode-build|git-commit|resume=none|fmt=json"),
        "{lines:?}"
    );

    // T2 (`plan-build`): requirement starts prov-sess-5, design resumes prov-sess-5,
    // implement starts fresh; gates stay fresh (`resume=none`) with FinOps JSON (`fmt=json`).
    assert!(
        lines.contains(&"T2-mode-plan-build|requirement|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-mode-plan-build|design|resume=prov-sess-5|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-mode-plan-build|implement|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-mode-plan-build|verify|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-mode-plan-build|review|resume=none|fmt=json"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"T2-mode-plan-build|git-commit|resume=none|fmt=json"),
        "{lines:?}"
    );

    // T3 (`isolated`): every stage starts fresh (`resume=none`) without session reuse while
    // capturing FinOps JSON (`fmt=json`).
    for stage in [
        "requirement",
        "design",
        "implement",
        "verify",
        "review",
        "git-commit",
    ] {
        assert!(
            lines.contains(&format!("T3-mode-isolated|{stage}|resume=none|fmt=json").as_str()),
            "missing isolated record for {stage}: {lines:?}"
        );
    }

    // T293 end-to-end FinOps check: SQLite phase_logs must capture per-stage tokens and USD cost
    // across all three tasks (6 stages * 3 tasks = 18 stage invocations).
    let db_path = workspace.join("agent-work/dusky.db");
    let store = dusky_core::SqliteStore::open(&db_path).expect("open flow sqlite db");
    let overview = store
        .query_finops_overview()
        .expect("query finops overview");
    assert_eq!(overview.total_input_tokens, 18_000, "{overview:?}");
    assert_eq!(overview.total_output_tokens, 4_500, "{overview:?}");
    assert_eq!(overview.total_cache_read_tokens, 7_200, "{overview:?}");
    assert_eq!(overview.total_cache_write_tokens, 900, "{overview:?}");
    assert_eq!(overview.total_tokens, 30_600, "{overview:?}");
    assert!(
        (overview.total_cost_usd - 0.225).abs() < 1e-6,
        "{overview:?}"
    );
    assert_eq!(overview.tasks.len(), 3);

    let t1_finops = store.query_task_finops("T1").expect("query T1 finops");
    assert_eq!(t1_finops.phases.len(), 6, "{t1_finops:?}");
    assert_eq!(t1_finops.summary.input_tokens, 6_000);
    assert_eq!(t1_finops.summary.output_tokens, 1_500);
    assert!((t1_finops.summary.cost_usd - 0.075).abs() < 1e-6);
    assert_eq!(
        t1_finops.phases[0].model.as_deref(),
        Some("claude-sonnet-4-6")
    );

    // Verify dual-write into global ~/.dusky/finops.db (overridden via DUSKY_FINOPS_DB_PATH)
    let global_store =
        dusky_core::GlobalFinOpsStore::open(&global_finops_db).expect("open global finops db");
    let global_ov = global_store
        .query_global_overview(Some(&workspace))
        .expect("query global finops overview");
    assert_eq!(global_ov.tracked_projects, 1);
    assert_eq!(global_ov.tracked_tasks, 3);
    assert_eq!(global_ov.total_input_tokens, 18_000);
    assert_eq!(global_ov.total_output_tokens, 4_500);
    assert_eq!(global_ov.total_tokens, 30_600);
    assert!((global_ov.total_cost_usd - 0.225).abs() < 1e-6);
    assert!(global_ov.projects[0].is_current_project);
}

#[test]
#[cfg(unix)]
fn test_t292_cli_flow_caches_agy_model_and_evicts_on_mid_phase_rate_limit() {
    let _env = integration_env_lock();
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().expect("tempdir");
    let workspace = tmp.path().join("repo");
    let queue_dir = workspace.join("agent-work/log");
    fs::create_dir_all(&queue_dir).unwrap();

    for args in [
        &["init"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.com"][..],
    ] {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&workspace)
            .status()
            .unwrap()
            .success());
    }
    fs::write(workspace.join("README.md"), "hello\n").unwrap();
    assert!(Command::new("git")
        .args(["add", "README.md"])
        .current_dir(&workspace)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(&workspace)
        .status()
        .unwrap()
        .success());

    let quota_counter = tmp.path().join("quota-probes.log");
    let agy_calls = tmp.path().join("agy-calls.log");
    let global_finops_db = tmp.path().join("global-finops.db");

    // Stub antigravity-usage CLI: logs each `quota --json` probe and returns two healthy models
    let usage_stub = tmp.path().join("antigravity-usage-stub.sh");
    let usage_script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
echo "probe" >> "{quota_counter}"
cat <<'EOF'
{{"models":[{{"label":"Claude Opus 4.6","modelId":"claude-opus-4-6","remainingPercentage":90.0,"isExhausted":false}},{{"label":"Gemini 3 Flash","modelId":"gemini-3-flash","remainingPercentage":85.0,"isExhausted":false}}]}}
EOF
"#,
        quota_counter = quota_counter.display()
    );
    fs::write(&usage_stub, usage_script).unwrap();
    fs::set_permissions(&usage_stub, fs::Permissions::from_mode(0o755)).unwrap();

    // Stub agy CLI: supports `models` listing and `-m <model> -p <prompt>`;
    // when FAIL_IMPLEMENT_MODEL matches the selected model on implement, emits HTTP 429 rate-limit.
    let agy_stub = tmp.path().join("agy-stub.sh");
    let agy_script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
if [[ "${{1:-}}" == "models" ]]; then
  echo "claude-opus-4-6   Claude Opus 4.6"
  echo "gemini-3-flash    Gemini 3 Flash"
  exit 0
fi
MODEL=""
PROMPT=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    -m|--model) MODEL="$2"; shift 2 ;;
    -p) PROMPT="$2"; shift 2 ;;
    *) shift ;;
  esac
done
STAGE="unknown"
case "$PROMPT" in
  *"Stage 1: Requirement"*) STAGE="requirement" ;;
  *"Stage 2: Technical Design"*) STAGE="design" ;;
  *"Stage 3: Implementation"*) STAGE="implement" ;;
  *"Stage 4: Verification"*)
    STAGE="verify"
    printf -- '---\nverdict: pass\n---\nOK\n' > "${{AGENT_WORK_DIR}}/verify-results.md"
    ;;
  *"Stage 5: Code Review"*)
    STAGE="review"
    printf -- '---\nverdict: pass\n---\nOK\n' > "${{AGENT_WORK_DIR}}/review-report.md"
    ;;
  *"Stage 6: Git Commit"*)
    STAGE="git-commit"
    echo "change" >> "${{AGENT_WORK_DIR}}/artifact.txt"
    git add -A
    git commit -m "chore: agy stage commit" --allow-empty >/dev/null
    ;;
esac
TASK_NAME="$(basename "${{AGENT_WORK_DIR}}")"
echo "${{TASK_NAME}}|${{STAGE}}|model=${{MODEL}}" >> "{agy_calls}"

if [[ "$STAGE" == "implement" && -n "${{FAIL_IMPLEMENT_MODEL:-}}" && "$MODEL" == "${{FAIL_IMPLEMENT_MODEL}}" ]]; then
  echo "Error 429 RESOURCE_EXHAUSTED: quota exceeded mid-phase for $MODEL" >&2
  exit 1
fi
printf '{{"type":"result","session_id":"agy-sess-1","result":"ok"}}\n'
"#,
        agy_calls = agy_calls.display()
    );
    fs::write(&agy_stub, agy_script).unwrap();
    fs::set_permissions(&agy_stub, fs::Permissions::from_mode(0o755)).unwrap();

    fs::write(
        workspace.join(".agent.env"),
        format!(
            "GEMINI_BIN={}\nANTIGRAVITY_USAGE_BIN={}\n",
            agy_stub.display(),
            usage_stub.display()
        ),
    )
    .unwrap();

    let index_json = serde_json::json!([
        {"code":"T1","slug":"healthy-cache","status":"PENDING","stage":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z"},
        {"code":"T2","slug":"midphase-evict","status":"PENDING","stage":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z"},
        {"code":"T3","slug":"zero-ttl","status":"PENDING","stage":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z"}
    ]);
    fs::write(
        queue_dir.join("index.json"),
        serde_json::to_string_pretty(&index_json).unwrap(),
    )
    .unwrap();
    for (code, slug) in [
        ("T1", "healthy-cache"),
        ("T2", "midphase-evict"),
        ("T3", "zero-ttl"),
    ] {
        let td = queue_dir.join(format!("{code}-{slug}"));
        fs::create_dir_all(&td).unwrap();
        fs::write(
            td.join("requirement-spec.md"),
            format!("# {code}\nresearch: false\nui: false\nSimple backend task.\n"),
        )
        .unwrap();
    }

    let bin = env!("CARGO_BIN_EXE_dusky");

    let fake_home = tmp.path().join("home");
    fs::create_dir_all(&fake_home).unwrap();

    // 1. Healthy 6-stage flow: quota probed ONCE across all 6 stages
    let out1 = Command::new(bin)
        .env("HOME", &fake_home)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "agy",
            "--no-auto-decompose",
            "--flow",
            "T1",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "T1 failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    let probes1 = fs::read_to_string(&quota_counter).unwrap().lines().count();
    assert_eq!(
        probes1, 1,
        "healthy 6-stage run must probe quota once, got {probes1}"
    );
    assert!(String::from_utf8_lossy(&out1.stdout)
        .contains("reusing per-run selection; skipping quota probe"));

    // 2. Mid-phase rate-limit on implement: evicts cache, re-probes live (total 2 probes for T2),
    // fails over to gemini-3-flash, and caches gemini-3-flash for verify/review/git-commit!
    fs::write(&quota_counter, "").unwrap();
    let out2 = Command::new(bin)
        .env("HOME", &fake_home)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .env("FAIL_IMPLEMENT_MODEL", "claude-opus-4-6")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "agy",
            "--no-auto-decompose",
            "--flow",
            "T2",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "T2 failover failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out2.stdout),
        String::from_utf8_lossy(&out2.stderr)
    );
    let probes2 = fs::read_to_string(&quota_counter).unwrap().lines().count();
    assert_eq!(
        probes2, 2,
        "mid-phase rate-limit run must probe twice (initial + post-eviction), got {probes2}"
    );
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    assert!(
        stdout2.contains("evicted cache and re-probing live quota"),
        "{stdout2}"
    );
    let calls_log = fs::read_to_string(&agy_calls).unwrap();
    assert!(
        calls_log.contains("T2-midphase-evict|implement|model=claude-opus-4-6"),
        "{calls_log}"
    );
    assert!(
        calls_log.contains("T2-midphase-evict|implement|model=gemini-3.8-flash-medium"),
        "{calls_log}"
    );
    assert!(
        calls_log.contains("T2-midphase-evict|git-commit|model=gemini-3.8-flash-medium"),
        "{calls_log}"
    );

    // 3. TTL=0 disables caching -> probes live on every stage (6 probes for 6 stages)
    fs::write(&quota_counter, "").unwrap();
    let out3 = Command::new(bin)
        .env("HOME", &fake_home)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .env("DUSKY_AGY_MODEL_CACHE_TTL_SEC", "0")
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "agy",
            "--no-auto-decompose",
            "--flow",
            "T3",
        ])
        .output()
        .unwrap();
    assert!(
        out3.status.success(),
        "T3 zero-TTL failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out3.stdout),
        String::from_utf8_lossy(&out3.stderr)
    );
    let probes3 = fs::read_to_string(&quota_counter).unwrap().lines().count();
    assert_eq!(
        probes3, 6,
        "TTL=0 must probe live on all 6 stages, got {probes3}"
    );
}

#[cfg(unix)]
#[test]
fn test_t304_cli_flow_auto_decomposes_big_ticket_and_honours_opt_out() {
    let _env = integration_env_lock();
    use std::os::unix::fs::PermissionsExt;

    let bin = env!("CARGO_BIN_EXE_dusky");
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path();
    let queue_dir = workspace.join("agent-work/log");
    let fake_home = workspace.join("home");
    let global_finops_db = workspace.join("finops.db");
    fs::create_dir_all(&queue_dir).unwrap();
    fs::create_dir_all(&fake_home).unwrap();

    // Seed git repo so commit stage in opt-out run succeeds.
    Command::new("git")
        .current_dir(workspace)
        .args(["init", "-b", "main"])
        .output()
        .unwrap();
    Command::new("git")
        .current_dir(workspace)
        .args(["config", "user.email", "test@example.com"])
        .output()
        .unwrap();
    Command::new("git")
        .current_dir(workspace)
        .args(["config", "user.name", "Test"])
        .output()
        .unwrap();
    fs::write(workspace.join("README.md"), "# test\n").unwrap();
    Command::new("git")
        .current_dir(workspace)
        .args(["add", "README.md"])
        .output()
        .unwrap();
    Command::new("git")
        .current_dir(workspace)
        .args(["commit", "-m", "init"])
        .output()
        .unwrap();

    // T1: big-ticket initiative that auto-decomposes under default settings.
    let t1_dir = queue_dir.join("T1-big-platform-upgrade");
    fs::create_dir_all(&t1_dir).unwrap();
    fs::write(
        t1_dir.join("requirement-spec.md"),
        "# T1: Big Platform Upgrade\nEffort: XL\nDecompose into cohesive sibling tasks.\n",
    )
    .unwrap();
    // T2: identical big-ticket spec executed with --no-auto-decompose to verify opt-out.
    let t2_dir = queue_dir.join("T2-opt-out-big-task");
    fs::create_dir_all(&t2_dir).unwrap();
    fs::write(
        t2_dir.join("requirement-spec.md"),
        "# T2: Opt-Out Big Task\nEffort: XL\nDecompose into cohesive sibling tasks.\n",
    )
    .unwrap();

    let index_path = queue_dir.join("index.json");
    fs::write(
        &index_path,
        r#"[
  {"code":"T1","slug":"big-platform-upgrade","title":"Big Platform Upgrade","status":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z","paused":false},
  {"code":"T2","slug":"opt-out-big-task","title":"Opt-Out Big Task","status":"PENDING","priority":"HIGH","created":"2026-12-17T00:00:00Z","last_updated":"2026-12-17T00:00:00Z","paused":false}
]"#,
    )
    .unwrap();

    let fake_qwen = workspace.join("fake-qwen.sh");
    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
prompt="$*"
if echo "$prompt" | grep -q "Decomposition Planning stage"; then
  cat > "{t1_plan}" <<'JSON'
{{
  "effort": "XL",
  "rationale": "Multi-stage upgrade",
  "tasks": [
    {{"id": "c1", "slug": "upgrade-core", "title": "Upgrade core engine", "priority": "HIGH", "depends_on": [], "is_verify_task": false}},
    {{"id": "c2", "slug": "verify-upgrade", "title": "Verify platform upgrade end-to-end", "priority": "HIGH", "depends_on": ["c1"], "is_verify_task": true}}
  ]
}}
JSON
  echo "Decomposed"
  exit 0
fi
if echo "$prompt" | grep -qi "Verification"; then
  mkdir -p "{t2_dir}"
  printf "VERDICT: PASS\n" > "{t2_dir}/verify-results.md"
fi
if echo "$prompt" | grep -qi "Code Review"; then
  mkdir -p "{t2_dir}"
  printf "VERDICT: PASS\n" > "{t2_dir}/review-report.md"
fi
if echo "$prompt" | grep -qi "git-commit"; then
  git commit --allow-empty -m "feat(T2): complete opt-out task" >/dev/null 2>&1 || true
fi
echo "OK"
"#,
        t1_plan = t1_dir.join("epic-plan.json").display(),
        t2_dir = t2_dir.display(),
    );
    fs::write(&fake_qwen, script).unwrap();
    let mut perms = fs::metadata(&fake_qwen).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_qwen, perms).unwrap();

    // 1. Default auto-decompose ON: T1 decomposes into T3 -> T4 (verify task) and updates T1.blocked_by.
    let out1 = Command::new(bin)
        .env("HOME", &fake_home)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--flow",
            "T1",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "T1 decomposition failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    let after_t1 = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_t1.len(),
        4,
        "Expected T1, T2, plus 2 generated siblings"
    );
    let t1 = after_t1.iter().find(|t| t.code.as_str() == "T1").unwrap();
    let t3 = after_t1.iter().find(|t| t.code.as_str() == "T3").unwrap();
    let t4 = after_t1.iter().find(|t| t.code.as_str() == "T4").unwrap();
    assert_eq!(t1.blocked_by, vec!["T3", "T4"]);
    assert!(t3.blocked_by.is_empty());
    assert_eq!(t4.blocked_by, vec!["T3"]);
    assert!(queue_dir
        .join("T3-upgrade-core/requirement-spec.md")
        .is_file());
    assert!(queue_dir
        .join("T4-verify-upgrade/requirement-spec.md")
        .is_file());

    // 2. Opt-out via --no-auto-decompose: T2 skips decomposition and runs the standard 6-stage flow.
    let out2 = Command::new(bin)
        .env("HOME", &fake_home)
        .env(dusky_core::FINOPS_DB_PATH_ENV, &global_finops_db)
        .env("QWEN_BIN", &fake_qwen)
        .args([
            "--repo-root",
            workspace.to_str().unwrap(),
            "--dir",
            queue_dir.to_str().unwrap(),
            "--provider",
            "local",
            "--no-auto-decompose",
            "--flow",
            "T2",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "T2 --no-auto-decompose failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out2.stdout),
        String::from_utf8_lossy(&out2.stderr)
    );
    let after_t2 = TaskQueue::load_index(&index_path).unwrap();
    assert_eq!(
        after_t2.len(),
        4,
        "Opt-out must not spawn additional sibling tasks"
    );
    assert!(!t2_dir.join("epic-plan.json").exists());
}
