use crate::error::Result;
use crate::queue::TaskQueue;
use crate::telegram::{TelegramConfig, TelegramTransport};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Status outcome for an individual diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Ok,
    Warn,
    Error,
}

impl CheckStatus {
    pub fn badge(&self) -> &'static str {
        match self {
            CheckStatus::Ok => "[OK]  ",
            CheckStatus::Warn => "[WARN]",
            CheckStatus::Error => "[FAIL]",
        }
    }
}

/// An individual diagnostic check item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorItem {
    pub category: String,
    pub name: String,
    pub status: CheckStatus,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

impl DoctorItem {
    pub fn ok(
        category: impl Into<String>,
        name: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            category: category.into(),
            name: name.into(),
            status: CheckStatus::Ok,
            message: message.into(),
            remedy: None,
        }
    }

    pub fn warn(
        category: impl Into<String>,
        name: impl Into<String>,
        message: impl Into<String>,
        remedy: Option<String>,
    ) -> Self {
        Self {
            category: category.into(),
            name: name.into(),
            status: CheckStatus::Warn,
            message: message.into(),
            remedy,
        }
    }

    pub fn error(
        category: impl Into<String>,
        name: impl Into<String>,
        message: impl Into<String>,
        remedy: Option<String>,
    ) -> Self {
        Self {
            category: category.into(),
            name: name.into(),
            status: CheckStatus::Error,
            message: message.into(),
            remedy,
        }
    }
}

/// Aggregated doctor diagnostic report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub checks: Vec<DoctorItem>,
    pub ok_count: usize,
    pub warn_count: usize,
    pub error_count: usize,
}

impl DoctorReport {
    pub fn new(checks: Vec<DoctorItem>) -> Self {
        let ok_count = checks
            .iter()
            .filter(|c| c.status == CheckStatus::Ok)
            .count();
        let warn_count = checks
            .iter()
            .filter(|c| c.status == CheckStatus::Warn)
            .count();
        let error_count = checks
            .iter()
            .filter(|c| c.status == CheckStatus::Error)
            .count();
        Self {
            checks,
            ok_count,
            warn_count,
            error_count,
        }
    }

    pub fn is_success(&self) -> bool {
        self.error_count == 0
    }
}

/// Validates workspace repository root directory.
pub fn check_workspace(repo_root: &Path) -> DoctorItem {
    if !repo_root.exists() {
        return DoctorItem::error(
            "workspace",
            "repository_root",
            format!("Path does not exist: {}", repo_root.display()),
            Some("Provide an existing repository root directory via --repo-root".to_string()),
        );
    }
    if !repo_root.is_dir() {
        return DoctorItem::error(
            "workspace",
            "repository_root",
            format!("Path is not a directory: {}", repo_root.display()),
            Some("Ensure --repo-root points to a valid project directory".to_string()),
        );
    }

    DoctorItem::ok(
        "workspace",
        "repository_root",
        repo_root.display().to_string(),
    )
}

/// Validates task queue storage at `agent-work/log/index.json`.
pub fn check_task_queue(repo_root: &Path) -> DoctorItem {
    check_task_queue_with(repo_root, None)
}

pub fn check_task_queue_with(
    repo_root: &Path,
    dusky_home_override: Option<&std::path::Path>,
) -> DoctorItem {
    let queue_path =
        crate::dusky_home::default_active_dir_for_repo_with(repo_root, dusky_home_override);
    let index_file = queue_path.join("index.json");

    if !index_file.exists() {
        return DoctorItem::warn(
            "queue",
            "task_index",
            format!("No task index found at {}", index_file.display()),
            Some("Scaffold a new task with 'dusky new <slug>' or initialize agent-work/log/index.json".to_string()),
        );
    }

    match TaskQueue::load_index(&index_file) {
        Ok(entries) => {
            let total = entries.len();
            let pending = entries
                .iter()
                .filter(|e| {
                    matches!(
                        e.status,
                        crate::model::TaskStatus::Pending | crate::model::TaskStatus::TaskCreated
                    )
                })
                .count();
            let started = entries
                .iter()
                .filter(|e| e.status.lifecycle() == crate::model::TaskStatus::TaskStarted)
                .count();
            let completed = entries
                .iter()
                .filter(|e| e.status.lifecycle() == crate::model::TaskStatus::Completed)
                .count();
            DoctorItem::ok(
                "queue",
                "task_index",
                format!(
                    "{} tasks indexed ({} pending, {} started, {} completed)",
                    total, pending, started, completed
                ),
            )
        }
        Err(e) => DoctorItem::error(
            "queue",
            "task_index",
            format!("Failed to parse index.json: {}", e),
            Some("Repair or re-scaffold corrupted agent-work/log/index.json".to_string()),
        ),
    }
}

/// Validates whether a specific executable binary is discoverable in PATH or env override.
pub fn check_binary_executable(
    name: &str,
    candidates: &[&str],
    env_override: Option<&str>,
    is_required: bool,
    remedy_install: &str,
) -> DoctorItem {
    if let Some(path_str) = env_override.filter(|s| !s.trim().is_empty()) {
        let p = Path::new(path_str);
        if p.exists() {
            return DoctorItem::ok(
                "provider",
                name,
                format!("Configured override at {}", p.display()),
            );
        } else {
            return DoctorItem::error(
                "provider",
                name,
                format!("Configured override not found at {}", p.display()),
                Some(format!(
                    "Verify environment variable or binary path {}",
                    path_str
                )),
            );
        }
    }

    for candidate in candidates {
        if let Some(found) = find_in_path(candidate) {
            return DoctorItem::ok("provider", name, format!("Found at {}", found.display()));
        }
    }

    let msg = format!("{} executable not found in PATH", name);
    if is_required {
        DoctorItem::error("provider", name, msg, Some(remedy_install.to_string()))
    } else {
        DoctorItem::warn("provider", name, msg, Some(remedy_install.to_string()))
    }
}

/// Checks Telegram Bot API connectivity via `/getMe`.
pub fn check_telegram_bot<T: TelegramTransport>(
    transport: &T,
    config: Option<&TelegramConfig>,
) -> DoctorItem {
    let conf = match config {
        Some(c) => c,
        None => {
            return DoctorItem::ok(
                "telegram",
                "bot_api",
                "Unconfigured (optional: configure BOT_TOKEN and CHAT_ID in .agent.env)",
            );
        }
    };

    match transport.get_me(&conf.bot_token) {
        Ok(user) => {
            let handle = user
                .username
                .as_deref()
                .map(|u| format!("@{}", u))
                .unwrap_or_else(|| user.first_name);
            DoctorItem::ok(
                "telegram",
                "bot_api",
                format!("Connected as {} (id: {}, token verified)", handle, user.id),
            )
        }
        Err(e) => DoctorItem::error(
            "telegram",
            "bot_api",
            format!("Failed to authenticate with Telegram Bot API: {}", e),
            Some("Verify BOT_TOKEN in .agent.env or check network connectivity".to_string()),
        ),
    }
}

/// Helper struct for Ollama tags API response.
#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaModelItem>,
}

#[derive(Debug, Deserialize)]
struct OllamaModelItem {
    name: String,
}

/// Validates local LLM endpoint (Ollama) tags and model availability.
pub fn check_local_llm<F: Fn(&str) -> Result<String>>(
    probe_fn: F,
    base_url: &str,
    target_model: Option<&str>,
) -> DoctorItem {
    let clean_url = base_url.trim_end_matches('/');
    let tags_url = format!("{}/api/tags", clean_url);

    match probe_fn(&tags_url) {
        Ok(raw_json) => match serde_json::from_str::<OllamaTagsResponse>(&raw_json) {
            Ok(resp) => {
                let model_names: Vec<String> = resp.models.into_iter().map(|m| m.name).collect();
                if let Some(target) = target_model.filter(|m| !m.trim().is_empty()) {
                    let matched = model_names
                        .iter()
                        .any(|m| m == target || m.starts_with(&format!("{}:", target)));
                    if matched {
                        DoctorItem::ok(
                            "local_llm",
                            "ollama",
                            format!(
                                "Ollama reachable at {}, model '{}' installed",
                                clean_url, target
                            ),
                        )
                    } else {
                        DoctorItem::warn(
                            "local_llm",
                            "ollama",
                            format!(
                                "Ollama reachable at {}, but model '{}' is missing (available: {})",
                                clean_url,
                                target,
                                if model_names.is_empty() {
                                    "none".to_string()
                                } else {
                                    model_names.join(", ")
                                }
                            ),
                            Some(format!("Pull model with 'ollama pull {}'", target)),
                        )
                    }
                } else {
                    DoctorItem::ok(
                        "local_llm",
                        "ollama",
                        format!(
                            "Ollama reachable at {} ({} model(s) available)",
                            clean_url,
                            model_names.len()
                        ),
                    )
                }
            }
            Err(e) => DoctorItem::warn(
                "local_llm",
                "ollama",
                format!(
                    "Ollama reachable at {} but returned invalid JSON: {}",
                    clean_url, e
                ),
                Some("Verify Ollama server version and endpoint status".to_string()),
            ),
        },
        Err(e) => DoctorItem::warn(
            "local_llm",
            "ollama",
            format!("Cannot reach Ollama at {}: {}", clean_url, e),
            Some("Start Ollama daemon with 'ollama serve' if using local LLM provider".to_string()),
        ),
    }
}

/// Validates MCP configuration file `.mcp.json` if present.
pub fn check_mcp_config(repo_root: &Path) -> DoctorItem {
    let mcp_path = repo_root.join(".mcp.json");
    if !mcp_path.exists() {
        return DoctorItem::ok(
            "mcp",
            "mcp_config",
            "No .mcp.json file found (MCP is optional)",
        );
    }

    match std::fs::read_to_string(&mcp_path) {
        Ok(contents) => match serde_json::from_str::<serde_json::Value>(&contents) {
            Ok(val) => {
                let server_count = val
                    .get("mcpServers")
                    .and_then(|s| s.as_object())
                    .map(|o| o.len())
                    .unwrap_or(0);
                DoctorItem::ok(
                    "mcp",
                    "mcp_config",
                    format!(
                        ".mcp.json valid ({} MCP server(s) configured)",
                        server_count
                    ),
                )
            }
            Err(e) => DoctorItem::error(
                "mcp",
                "mcp_config",
                format!("Invalid JSON in {}: {}", mcp_path.display(), e),
                Some("Fix JSON syntax errors in .mcp.json".to_string()),
            ),
        },
        Err(e) => DoctorItem::error(
            "mcp",
            "mcp_config",
            format!("Cannot read {}: {}", mcp_path.display(), e),
            Some("Ensure .mcp.json has readable filesystem permissions".to_string()),
        ),
    }
}

/// Resolves a binary name in the system `PATH`.
pub fn find_in_path(binary_name: &str) -> Option<std::path::PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = candidate.metadata() {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return Some(candidate);
                    }
                }
            }
            #[cfg(not(unix))]
            {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telegram::MockTelegramTransport;
    use tempfile::tempdir;

    #[test]
    fn test_doctor_report_counts_and_success() {
        let items = vec![
            DoctorItem::ok("workspace", "root", "Valid"),
            DoctorItem::warn("provider", "cursor", "Missing", Some("install".into())),
        ];
        let rep = DoctorReport::new(items);
        assert_eq!(rep.ok_count, 1);
        assert_eq!(rep.warn_count, 1);
        assert_eq!(rep.error_count, 0);
        assert!(rep.is_success());

        let failing_items = vec![
            DoctorItem::ok("workspace", "root", "Valid"),
            DoctorItem::error("queue", "index", "Corrupt", Some("repair".into())),
        ];
        let failing_rep = DoctorReport::new(failing_items);
        assert_eq!(failing_rep.error_count, 1);
        assert!(!failing_rep.is_success());
    }

    #[test]
    fn test_check_workspace_valid_and_missing() {
        let dir = tempdir().unwrap();
        let valid_item = check_workspace(dir.path());
        assert_eq!(valid_item.status, CheckStatus::Ok);

        let missing_path = dir.path().join("does-not-exist");
        let missing_item = check_workspace(&missing_path);
        assert_eq!(missing_item.status, CheckStatus::Error);
    }

    #[test]
    fn test_check_task_queue_valid() {
        let dir = tempdir().unwrap();
        let repo = dir.path().join("sample-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let log_dir = crate::dusky_home::default_active_dir_for_repo_with(&repo, Some(dir.path()));
        std::fs::create_dir_all(&log_dir).unwrap();
        let index_file = log_dir.join("index.json");
        std::fs::write(&index_file, "[]").unwrap();

        let item = check_task_queue_with(&repo, Some(dir.path()));
        assert_eq!(item.status, CheckStatus::Ok);
        assert!(item.message.contains("0 tasks indexed"));
    }

    #[test]
    fn test_check_telegram_bot_mock() {
        let transport = MockTelegramTransport::new();
        let config = TelegramConfig::new("dummy-token", "12345", None, 3000);
        let item = check_telegram_bot(&transport, Some(&config));
        assert_eq!(item.status, CheckStatus::Ok);
        assert!(item.message.contains("@dusky_mock_bot"));

        let unconf_item = check_telegram_bot(&transport, None);
        assert_eq!(unconf_item.status, CheckStatus::Ok);
        assert!(unconf_item.message.contains("Unconfigured"));
    }

    #[test]
    fn test_check_local_llm_probe() {
        let mock_probe = |_url: &str| -> Result<String> {
            Ok(
                r#"{"models":[{"name":"qwen2.5-coder:latest"},{"name":"llama3:latest"}]}"#
                    .to_string(),
            )
        };

        let item = check_local_llm(
            mock_probe,
            "http://localhost:11434",
            Some("qwen2.5-coder:latest"),
        );
        assert_eq!(item.status, CheckStatus::Ok);
        assert!(item.message.contains("installed"));

        let item_missing =
            check_local_llm(mock_probe, "http://localhost:11434", Some("missing-model"));
        assert_eq!(item_missing.status, CheckStatus::Warn);
        assert!(item_missing.message.contains("missing"));

        let mock_err = |_url: &str| -> Result<String> {
            Err(crate::error::OrchestratorError::Telegram(
                "connection refused".to_string(),
            ))
        };
        let item_err = check_local_llm(
            mock_err,
            "http://localhost:11434",
            Some("qwen2.5-coder:latest"),
        );
        assert_eq!(item_err.status, CheckStatus::Warn);
        assert!(item_err.message.contains("Cannot reach Ollama"));
    }

    #[test]
    fn test_check_mcp_config() {
        let dir = tempdir().unwrap();
        let mcp_file = dir.path().join(".mcp.json");
        std::fs::write(&mcp_file, r#"{"mcpServers":{"server1":{}, "server2":{}}}"#).unwrap();

        let item = check_mcp_config(dir.path());
        assert_eq!(item.status, CheckStatus::Ok);
        assert!(item.message.contains("2 MCP server(s) configured"));
    }
}
