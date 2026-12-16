//! `doctor` subcommand and `--doctor` flag (T346).

use crate::runner::{CommandSpec, ProcessRunner};
use dusky_core::doctor::{
    check_binary_executable, check_local_llm, check_mcp_config, check_task_queue,
    check_telegram_bot, check_workspace, DoctorItem, DoctorReport,
};
use dusky_core::error::{OrchestratorError, Result};
use dusky_core::telegram::{TelegramConfig, TelegramTransport};
use dusky_core::traits::OutputSink;
use std::path::Path;
use std::time::Duration;

fn probe_ollama_endpoint(url: &str) -> Result<String> {
    let mut spec = CommandSpec::new("curl");
    spec.args(["-sf", url]);
    spec.timeout(Duration::from_secs(3));
    match ProcessRunner::run(&spec) {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).to_string()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let trunc = if out.stderr_truncated() {
                format!(
                    " [stderr capture truncated: {} bytes discarded]",
                    out.stderr_discarded_bytes
                )
            } else {
                String::new()
            };
            Err(OrchestratorError::StageFailed(format!(
                "curl error (status {}): {}{}",
                out.status,
                stderr.trim(),
                trunc
            )))
        }
        Err(e) => Err(OrchestratorError::StageFailed(format!(
            "failed to reach endpoint: {}",
            e
        ))),
    }
}

fn check_git_status(repo_root: &Path) -> DoctorItem {
    let mut spec = CommandSpec::new("git");
    spec.args(["status", "--porcelain", "-b"]);
    spec.cwd(repo_root);
    spec.timeout(Duration::from_secs(5));
    match ProcessRunner::run(&spec) {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let first_line = stdout.lines().next().unwrap_or("## unknown");
            let branch = first_line.trim_start_matches("## ").trim();
            let dirty = stdout.lines().skip(1).any(|l| !l.trim().is_empty());
            if dirty {
                DoctorItem::warn(
                    "git",
                    "repository",
                    format!("Branch '{}' (working tree has uncommitted changes)", branch),
                    Some("Commit or stash working tree changes before running flows".to_string()),
                )
            } else {
                DoctorItem::ok("git", "repository", format!("Branch '{}' (clean)", branch))
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            DoctorItem::warn(
                "git",
                "repository",
                format!("Git status returned code {}: {}", out.status, stderr.trim()),
                Some("Initialize git repository with 'git init'".to_string()),
            )
        }
        Err(e) => DoctorItem::warn(
            "git",
            "repository",
            format!("Cannot execute git: {}", e),
            Some("Ensure git is installed and in PATH".to_string()),
        ),
    }
}

pub(crate) fn run_doctor<T: TelegramTransport>(
    repo_root: &Path,
    json_output: bool,
    sink: &dyn OutputSink,
    telegram: &T,
) -> Result<bool> {
    let mut items = Vec::new();

    items.push(check_workspace(repo_root));
    items.push(check_task_queue(repo_root));
    items.push(check_git_status(repo_root));

    let gemini_override = std::env::var("GEMINI_BIN").ok();
    items.push(check_binary_executable(
        "gemini",
        &["agy", "gemini"],
        gemini_override.as_deref(),
        false,
        "Install Google Antigravity CLI or export GEMINI_BIN=<path>",
    ));

    let claude_override = std::env::var("CLAUDE_BIN").ok();
    items.push(check_binary_executable(
        "claude",
        &["claude"],
        claude_override.as_deref(),
        false,
        "Install Claude Code CLI or export CLAUDE_BIN=<path>",
    ));

    let cursor_override = std::env::var("CURSOR_BIN").ok();
    items.push(check_binary_executable(
        "cursor",
        &["cursor-agent", "cursor"],
        cursor_override.as_deref(),
        false,
        "Install Cursor CLI or export CURSOR_BIN=<path>",
    ));

    let codex_override = std::env::var("CODEX_BIN").ok();
    items.push(check_binary_executable(
        "codex",
        &["codex"],
        codex_override.as_deref(),
        false,
        "Install OpenAI Codex CLI or export CODEX_BIN=<path>",
    ));

    let qwen_override = std::env::var("QWEN_BIN").ok();
    items.push(check_binary_executable(
        "qwen",
        &["qwen"],
        qwen_override.as_deref(),
        false,
        "Install Qwen Code CLI or export QWEN_BIN=<path>",
    ));

    let ollama_url =
        std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://localhost:11434".to_string());
    let ollama_model = std::env::var("OLLAMA_MODEL")
        .or_else(|_| std::env::var("AGENT_MODEL_LOCAL"))
        .unwrap_or_else(|_| "qwen2.5-coder:latest".to_string());
    items.push(check_local_llm(
        probe_ollama_endpoint,
        &ollama_url,
        Some(&ollama_model),
    ));

    let telegram_config = TelegramConfig::from_env();
    items.push(check_telegram_bot(telegram, telegram_config.as_ref()));

    items.push(check_mcp_config(repo_root));

    let report = DoctorReport::new(items);

    if json_output {
        let json_str =
            serde_json::to_string_pretty(&report).map_err(|e| OrchestratorError::JsonParse {
                context: "serializing doctor report".to_string(),
                source: e,
            })?;
        sink.write_line(&json_str);
    } else {
        sink.write_line("Dusky System Diagnostics (doctor)");
        sink.write_line("================================");
        for item in &report.checks {
            sink.write_line(&format!(
                "{} [{:<10}] {}: {}",
                item.status.badge(),
                item.category,
                item.name,
                item.message
            ));
            if let Some(remedy) = &item.remedy {
                sink.write_line(&format!("       Remedy: {}", remedy));
            }
        }
        sink.write_line("");
        sink.write_line(&format!(
            "Summary: {} passed, {} warnings, {} errors",
            report.ok_count, report.warn_count, report.error_count
        ));
    }

    Ok(report.is_success())
}

pub(crate) fn exit_unless_doctor_ok<T: TelegramTransport>(
    repo_root: &Path,
    json_output: bool,
    sink: &dyn OutputSink,
    telegram: &T,
) {
    let is_ok = match run_doctor(repo_root, json_output, sink, telegram) {
        Ok(ok) => ok,
        Err(e) => {
            sink.write_err(&format!("Doctor execution failed: {}", e));
            false
        }
    };
    if !is_ok {
        std::process::exit(1);
    }
}
