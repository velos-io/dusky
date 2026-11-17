use crate::error::{OrchestratorError, Result};
use crate::model::StageKind;
use crate::provider::ProviderKind;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Effective per-stage MCP attachment policy computed by `McpConfigResolver::stage_mcp_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageMcpMode {
    /// Omit all MCP servers for this stage (instant boot on `git-commit`, `requirement`, `review`
    /// under the default smart policy).
    None,
    /// Attach configured non-Playwright MCP servers only.
    NonPlaywright,
    /// Attach all configured MCP servers including Playwright (UI `research` and `verify`).
    All,
}

/// Stage-scoped MCP configuration handle returned by `McpConfigResolver::prepare_stage_mcp_file`.
#[derive(Debug)]
pub enum StageMcpConfig {
    /// Smart per-stage policy disabled all MCP servers for this stage (`requirement`, `review`,
    /// or `git-commit` when `--mcp-all-phases` is not set).
    DisabledForStage,
    /// Filtering removed all MCP servers (e.g. `.mcp.json` only configured Playwright);
    /// omit `--mcp-config` for this stage to avoid unnecessary MCP startup.
    Omitted,
    /// Use the unmodified source MCP file path.
    Original(PathBuf),
    /// Isolated `0600` temporary JSON file with Playwright servers excluded; deleted on drop.
    FilteredTemp(tempfile::NamedTempFile),
}

impl StageMcpConfig {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::DisabledForStage | Self::Omitted => None,
            Self::Original(p) => Some(p.as_path()),
            Self::FilteredTemp(f) => Some(f.path()),
        }
    }

    pub fn playwright_excluded(&self) -> bool {
        matches!(
            self,
            Self::DisabledForStage | Self::Omitted | Self::FilteredTemp(_)
        )
    }

    pub fn all_mcp_disabled(&self) -> bool {
        matches!(self, Self::DisabledForStage)
    }
}

/// Pure helper for resolving MCP configuration path, building discrete argument vectors,
/// and safely merging provider settings.
pub struct McpConfigResolver;

fn read_and_validate_json(
    path: &Path,
    is_source: bool,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let file_kind = if is_source { "MCP config" } else { "settings" };
    let content = fs::read_to_string(path).map_err(|source| OrchestratorError::Io {
        context: format!("reading {} {}", file_kind, path.display()),
        source,
    })?;

    let value: serde_json::Value =
        serde_json::from_str(&content).map_err(|source| OrchestratorError::JsonParse {
            context: format!("parsing {} {}", file_kind, path.display()),
            source,
        })?;

    let obj = value
        .as_object()
        .ok_or_else(|| OrchestratorError::InvalidMcpConfig {
            path: path.to_path_buf(),
            reason: "root value must be a JSON object".to_string(),
        })?;

    if let Some(servers) = obj.get("mcpServers") {
        if !servers.is_object() {
            return Err(OrchestratorError::InvalidMcpConfig {
                path: path.to_path_buf(),
                reason: "'mcpServers' must be a JSON object".to_string(),
            });
        }
    }

    Ok(obj.clone())
}

use crate::config::{normalize_path, to_absolute_path};

impl McpConfigResolver {
    /// Discovers MCP configuration path by checking:
    /// 1. Explicit override
    /// 2. `.mcp.json` in workspace/repo root
    /// 3. `~/.mcp.json`
    pub fn resolve_mcp_file(
        explicit_file: Option<&Path>,
        repo_root: &Path,
        home_dir: Option<&Path>,
    ) -> Result<Option<PathBuf>> {
        if let Some(explicit) = explicit_file {
            let caller_candidate = normalize_path(&to_absolute_path(explicit));
            let repo_candidate = normalize_path(&to_absolute_path(&repo_root.join(explicit)));

            let resolved = if explicit.is_absolute() {
                if !caller_candidate.exists() {
                    return Err(OrchestratorError::InvalidMcpConfig {
                        path: explicit.to_path_buf(),
                        reason: "file not found".to_string(),
                    });
                }
                caller_candidate
            } else if caller_candidate.is_file() {
                caller_candidate
            } else if repo_candidate.is_file() {
                repo_candidate
            } else {
                return Err(OrchestratorError::InvalidMcpConfig {
                    path: explicit.to_path_buf(),
                    reason: "file not found".to_string(),
                });
            };

            if resolved.is_dir() {
                return Err(OrchestratorError::InvalidMcpConfig {
                    path: explicit.to_path_buf(),
                    reason: "path is a directory, expected a regular file".to_string(),
                });
            }
            return Ok(Some(resolved));
        }

        let repo_mcp = normalize_path(&to_absolute_path(&repo_root.join(".mcp.json")));
        if repo_mcp.is_file() {
            return Ok(Some(repo_mcp));
        }

        if let Some(home) = home_dir {
            let home_mcp = normalize_path(&to_absolute_path(&home.join(".mcp.json")));
            if home_mcp.is_file() {
                return Ok(Some(home_mcp));
            }
        }

        Ok(None)
    }

    /// Appends Claude MCP arguments to an argument vector as distinct elements:
    /// `["--mcp-config", "<path>"]`.
    ///
    /// This fixes the bug where shell joined both into a single element.
    pub fn append_claude_args(args: &mut Vec<OsString>, mcp_file: Option<&Path>) {
        if let Some(path) = mcp_file {
            args.push(OsString::from("--mcp-config"));
            args.push(path.as_os_str().to_os_string());
        }
    }

    /// Appends Cursor trust flags if needed.
    pub fn append_cursor_args(args: &mut Vec<OsString>) {
        args.push(OsString::from("--trust"));
    }

    /// Returns the target settings file path for providers that persist MCP configuration in workspace files.
    pub fn target_settings_path(repo_root: &Path, provider: ProviderKind) -> Option<PathBuf> {
        match provider {
            ProviderKind::Gemini => Some(repo_root.join(".gemini").join("settings.json")),
            ProviderKind::Local => Some(repo_root.join(".qwen").join("settings.json")),
            ProviderKind::Claude | ProviderKind::Cursor | ProviderKind::OpenAi => None,
        }
    }

    /// Pure dictionary merge for destination and source JSON maps.
    pub fn merge_settings_objects(
        dest_map: &mut serde_json::Map<String, serde_json::Value>,
        source_map: &serde_json::Map<String, serde_json::Value>,
        dest_existed: bool,
    ) {
        if let Some(source_servers_val) = source_map.get("mcpServers") {
            if let Some(source_servers) = source_servers_val.as_object() {
                if !source_servers.is_empty() {
                    let mut merged_servers = match dest_map.get("mcpServers") {
                        Some(serde_json::Value::Object(existing)) => existing.clone(),
                        _ => serde_json::Map::new(),
                    };
                    for (k, v) in source_servers {
                        merged_servers.insert(k.clone(), v.clone());
                    }
                    dest_map.insert(
                        "mcpServers".to_string(),
                        serde_json::Value::Object(merged_servers),
                    );
                } else if !dest_existed {
                    dest_map.insert(
                        "mcpServers".to_string(),
                        serde_json::Value::Object(serde_json::Map::new()),
                    );
                }
            }
        } else if !dest_existed {
            dest_map.insert(
                "mcpServers".to_string(),
                serde_json::Value::Object(serde_json::Map::new()),
            );
        }
    }

    /// Atomically publishes formatted JSON content to `target_path` via a sibling staging file.
    pub fn publish_atomic_json(target_path: &Path, json_value: &serde_json::Value) -> Result<()> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| OrchestratorError::Io {
            context: format!("creating directory {}", parent.display()),
            source,
        })?;

        let file_name = target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.json");
        let seq = SEQ.fetch_add(1, Ordering::SeqCst);
        let staging_path =
            parent.join(format!(".{}.tmp.{}.{}", file_name, std::process::id(), seq));

        let existing_perms = fs::metadata(target_path).ok().map(|m| m.permissions());

        let write_result = (|| -> std::io::Result<()> {
            let mut pretty =
                serde_json::to_string_pretty(json_value).map_err(std::io::Error::other)?;
            pretty.push('\n');

            let mut open_options = OpenOptions::new();
            open_options.write(true).create_new(true);

            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open_options.mode(0o600);
            }

            let mut file = open_options.open(&staging_path)?;
            file.write_all(pretty.as_bytes())?;
            file.sync_all()?;
            drop(file);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let target_mode = if let Some(ref perms) = existing_perms {
                    perms.mode() & 0o7777
                } else {
                    0o600
                };
                fs::set_permissions(&staging_path, fs::Permissions::from_mode(target_mode))?;
            }

            #[cfg(not(unix))]
            {
                if let Some(ref perms) = existing_perms {
                    fs::set_permissions(&staging_path, perms.clone())?;
                }
            }

            fs::rename(&staging_path, target_path)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&staging_path);
            return Err(OrchestratorError::Io {
                context: format!("publishing settings to {}", target_path.display()),
                source: err,
            });
        }

        Ok(())
    }

    /// Returns `true` when an `mcpServers` entry represents a Playwright MCP server
    /// (matched case-insensitively by server key, `command`, `args`, or `url`).
    pub fn is_playwright_mcp_server(name: &str, value: &serde_json::Value) -> bool {
        if name.to_ascii_lowercase().contains("playwright") {
            return true;
        }
        let Some(obj) = value.as_object() else {
            return false;
        };
        if let Some(cmd) = obj.get("command").and_then(|v| v.as_str()) {
            if cmd.to_ascii_lowercase().contains("playwright") {
                return true;
            }
        }
        if let Some(url) = obj.get("url").and_then(|v| v.as_str()) {
            if url.to_ascii_lowercase().contains("playwright") {
                return true;
            }
        }
        if let Some(args) = obj.get("args").and_then(|v| v.as_array()) {
            if args.iter().any(|item| {
                item.as_str()
                    .is_some_and(|s| s.to_ascii_lowercase().contains("playwright"))
            }) {
                return true;
            }
        }
        false
    }

    /// Deterministically checks whether a task specification involves UI or browser work.
    pub fn is_ui_task(spec_content: &str) -> bool {
        let lower = spec_content.to_ascii_lowercase();
        const OPT_OUT: [&str; 4] = ["ui: false", "playwright: false", "no-playwright", "[no-ui]"];
        if OPT_OUT.iter().any(|m| lower.contains(m)) {
            return false;
        }
        const OPT_IN: [&str; 4] = ["ui: true", "playwright: true", "[ui]", "[playwright]"];
        if OPT_IN.iter().any(|m| lower.contains(m)) {
            return true;
        }
        const UI_SIGNALS: [&str; 22] = [
            "playwright",
            "browser",
            "frontend",
            "web ui",
            "web modal",
            "modal",
            "dropdown",
            "css",
            "html",
            "dom",
            "inspector",
            "board card",
            "viewport",
            "e2e",
            "next.js",
            "nextjs",
            "react",
            "stylesheet",
            "page.goto",
            "rendered ui",
            "ui verification",
            "ui improvement",
        ];
        UI_SIGNALS.iter().any(|s| lower.contains(s))
    }

    /// Playwright MCP is attached on demand only for `research` and `verify` stages of UI tasks.
    pub fn should_attach_playwright_mcp(stage: StageKind, is_ui: bool) -> bool {
        is_ui && matches!(stage, StageKind::Research | StageKind::Verify)
    }

    /// Computes the effective per-stage MCP attachment mode.
    ///
    /// - Under the default smart policy (`mcp_all_phases = false`):
    ///   - `git-commit`, `requirement`, `review`, `task` -> `StageMcpMode::None` (zero MCP servers).
    ///   - `design`, `implement` -> `StageMcpMode::NonPlaywright`.
    ///   - `research`, `verify` -> `StageMcpMode::All` for UI tasks, `StageMcpMode::NonPlaywright` otherwise.
    /// - When opted in (`mcp_all_phases = true`):
    ///   - `research`, `verify` -> `StageMcpMode::All` for UI tasks, `StageMcpMode::NonPlaywright` otherwise.
    ///   - All other stages -> `StageMcpMode::NonPlaywright`.
    pub fn stage_mcp_mode(stage: StageKind, is_ui: bool, mcp_all_phases: bool) -> StageMcpMode {
        if Self::should_attach_playwright_mcp(stage, is_ui) {
            return StageMcpMode::All;
        }
        if mcp_all_phases {
            return StageMcpMode::NonPlaywright;
        }
        match stage {
            StageKind::Requirement
            | StageKind::Review
            | StageKind::Observation
            | StageKind::Commit
            | StageKind::Task => StageMcpMode::None,
            StageKind::Research | StageKind::Design | StageKind::Implement | StageKind::Verify => {
                StageMcpMode::NonPlaywright
            }
        }
    }

    /// Returns `(filtered_map, had_playwright)` without mutating the source map.
    pub fn filter_mcp_servers(
        source_map: &serde_json::Map<String, serde_json::Value>,
        include_playwright: bool,
    ) -> (serde_json::Map<String, serde_json::Value>, bool) {
        let mut out = source_map.clone();
        let mut had_playwright = false;
        if let Some(serde_json::Value::Object(servers)) = source_map.get("mcpServers") {
            let mut filtered = serde_json::Map::new();
            for (k, v) in servers {
                if Self::is_playwright_mcp_server(k, v) {
                    had_playwright = true;
                    if include_playwright {
                        filtered.insert(k.clone(), v.clone());
                    }
                } else {
                    filtered.insert(k.clone(), v.clone());
                }
            }
            out.insert(
                "mcpServers".to_string(),
                serde_json::Value::Object(filtered),
            );
        }
        (out, had_playwright)
    }

    /// Returns `true` if `source_path` parses as JSON containing at least one Playwright MCP entry.
    pub fn file_has_playwright_mcp(source_path: &Path) -> bool {
        read_and_validate_json(source_path, true)
            .map(|map| Self::filter_mcp_servers(&map, false).1)
            .unwrap_or(false)
    }

    /// Prepares a stage-scoped MCP configuration using the legacy all-phases Playwright-only filter.
    pub fn prepare_stage_mcp_file(
        source_path: &Path,
        stage: StageKind,
        is_ui: bool,
    ) -> Result<StageMcpConfig> {
        Self::prepare_stage_mcp_file_with_policy(source_path, stage, is_ui, true)
    }

    /// Prepares a stage-scoped MCP configuration honouring the smart per-stage MCP policy
    /// (default `mcp_all_phases = false`) or all-phases opt-in (`mcp_all_phases = true`)
    /// without ever mutating `source_path`.
    pub fn prepare_stage_mcp_file_with_policy(
        source_path: &Path,
        stage: StageKind,
        is_ui: bool,
        mcp_all_phases: bool,
    ) -> Result<StageMcpConfig> {
        let mode = Self::stage_mcp_mode(stage, is_ui, mcp_all_phases);
        if mode == StageMcpMode::None {
            return Ok(StageMcpConfig::DisabledForStage);
        }

        let source_map = read_and_validate_json(source_path, true)?;
        let include_playwright = mode == StageMcpMode::All;
        let (filtered_map, had_playwright) =
            Self::filter_mcp_servers(&source_map, include_playwright);

        if !had_playwright || include_playwright {
            return Ok(StageMcpConfig::Original(source_path.to_path_buf()));
        }

        let remaining_servers = filtered_map
            .get("mcpServers")
            .and_then(|v| v.as_object())
            .map(|m| m.len())
            .unwrap_or(0);
        if remaining_servers == 0 {
            return Ok(StageMcpConfig::Omitted);
        }

        let tmp = write_private_temp_json(&serde_json::Value::Object(filtered_map))?;
        Ok(StageMcpConfig::FilteredTemp(tmp))
    }

    /// Builds an isolated `0600` temporary settings file merging `base_settings` (if present)
    /// with `source_mcp_path` filtered by `include_playwright`. Returns `Ok(None)` when
    /// neither `source_mcp_path` nor `base_settings` contains Playwright entries.
    pub fn prepare_isolated_stage_settings(
        base_settings: Option<&Path>,
        source_mcp_path: &Path,
        include_playwright: bool,
    ) -> Result<Option<tempfile::NamedTempFile>> {
        let source_map = read_and_validate_json(source_mcp_path, true)?;
        let (filtered_source, source_had_playwright) =
            Self::filter_mcp_servers(&source_map, include_playwright);

        let (mut dest_map, dest_existed) = match base_settings {
            Some(path) if path.is_file() => (read_and_validate_json(path, false)?, true),
            _ => (serde_json::Map::new(), false),
        };
        let (filtered_dest, base_had_playwright) =
            Self::filter_mcp_servers(&dest_map, include_playwright);
        if !source_had_playwright && !base_had_playwright {
            return Ok(None);
        }
        if !include_playwright {
            dest_map = filtered_dest;
        }
        Self::merge_settings_objects(&mut dest_map, &filtered_source, dest_existed);
        if !include_playwright {
            let (final_dest, _) = Self::filter_mcp_servers(&dest_map, false);
            dest_map = final_dest;
        }
        let tmp = write_private_temp_json(&serde_json::Value::Object(dest_map))?;
        Ok(Some(tmp))
    }

    /// Strips Playwright MCP servers from a standalone provider settings file into a `0600`
    /// temporary file when Playwright entries are present. Returns `Ok(None)` if unchanged.
    pub fn strip_playwright_from_settings_file(
        base_settings: &Path,
    ) -> Result<Option<tempfile::NamedTempFile>> {
        if !base_settings.is_file() {
            return Ok(None);
        }
        let base_map = read_and_validate_json(base_settings, false)?;
        let (filtered, had_playwright) = Self::filter_mcp_servers(&base_map, false);
        if !had_playwright {
            return Ok(None);
        }
        let tmp = write_private_temp_json(&serde_json::Value::Object(filtered))?;
        Ok(Some(tmp))
    }

    /// Strips all `mcpServers` entries from a provider settings file into a `0600`
    /// temporary file when any MCP servers are configured. Returns `Ok(None)` if none exist.
    pub fn strip_all_mcp_from_settings_file(
        base_settings: &Path,
    ) -> Result<Option<tempfile::NamedTempFile>> {
        if !base_settings.is_file() {
            return Ok(None);
        }
        let mut base_map = read_and_validate_json(base_settings, false)?;
        let has_servers = base_map
            .get("mcpServers")
            .and_then(|v| v.as_object())
            .is_some_and(|m| !m.is_empty());
        if !has_servers {
            return Ok(None);
        }
        base_map.insert(
            "mcpServers".to_string(),
            serde_json::Value::Object(serde_json::Map::new()),
        );
        let tmp = write_private_temp_json(&serde_json::Value::Object(base_map))?;
        Ok(Some(tmp))
    }

    /// Atomically clears `mcpServers` in a workspace provider settings file (e.g. `.qwen/settings.json`)
    /// while preserving all other keys. Returns `Ok(true)` if the file was updated, `Ok(false)` if
    /// absent or already empty.
    pub fn clear_provider_mcp_servers(repo_root: &Path, provider: ProviderKind) -> Result<bool> {
        let Some(target) = Self::target_settings_path(repo_root, provider) else {
            return Ok(false);
        };
        if !target.is_file() {
            return Ok(false);
        }
        let mut dest_map = read_and_validate_json(&target, false)?;
        let had_servers = dest_map
            .get("mcpServers")
            .and_then(|v| v.as_object())
            .is_some_and(|m| !m.is_empty());
        if !had_servers {
            return Ok(false);
        }
        dest_map.insert(
            "mcpServers".to_string(),
            serde_json::Value::Object(serde_json::Map::new()),
        );
        Self::publish_atomic_json(&target, &serde_json::Value::Object(dest_map))?;
        Ok(true)
    }

    /// Reads and validates source and destination settings, merges MCP server entries preserving
    /// existing configurations, and publishes the result atomically (skipping writes when unchanged).
    pub fn merge_provider_settings(dest_path: &Path, source_path: &Path) -> Result<()> {
        Self::merge_provider_settings_filtered(dest_path, source_path, true)
    }

    /// Merges MCP entries from `source_path` into `dest_path`, optionally excluding Playwright MCP
    /// servers (including any pre-existing Playwright entries in `dest_path`) so global workspace
    /// settings are not polluted by default. Skips writing when `dest_path` already exists with
    /// identical JSON content.
    pub fn merge_provider_settings_filtered(
        dest_path: &Path,
        source_path: &Path,
        include_playwright: bool,
    ) -> Result<()> {
        let source_map = read_and_validate_json(source_path, true)?;
        let (filtered_source, _) = Self::filter_mcp_servers(&source_map, include_playwright);

        let dest_existed = dest_path.exists();
        let original_dest_map = if dest_existed {
            read_and_validate_json(dest_path, false)?
        } else {
            serde_json::Map::new()
        };
        let mut dest_map = original_dest_map.clone();

        Self::merge_settings_objects(&mut dest_map, &filtered_source, dest_existed);
        if !include_playwright {
            let (stripped, _) = Self::filter_mcp_servers(&dest_map, false);
            dest_map = stripped;
        }

        if dest_existed && dest_map == original_dest_map {
            return Ok(());
        }

        let final_value = serde_json::Value::Object(dest_map);
        Self::publish_atomic_json(dest_path, &final_value)?;

        Ok(())
    }

    /// Prepares provider settings for the specified provider if it requires workspace configuration files.
    pub fn prepare_provider_settings(
        repo_root: &Path,
        provider: ProviderKind,
        source_path: &Path,
    ) -> Result<Option<PathBuf>> {
        Self::prepare_provider_settings_filtered(repo_root, provider, source_path, true)
    }

    /// Prepares provider workspace settings with explicit Playwright inclusion control.
    pub fn prepare_provider_settings_filtered(
        repo_root: &Path,
        provider: ProviderKind,
        source_path: &Path,
        include_playwright: bool,
    ) -> Result<Option<PathBuf>> {
        if let Some(target_path) = Self::target_settings_path(repo_root, provider) {
            Self::merge_provider_settings_filtered(&target_path, source_path, include_playwright)?;
            Ok(Some(target_path))
        } else {
            Ok(None)
        }
    }
}

fn write_private_temp_json(json_value: &serde_json::Value) -> Result<tempfile::NamedTempFile> {
    let mut pretty = serde_json::to_string_pretty(json_value).map_err(|source| {
        OrchestratorError::JsonParse {
            context: "serialising isolated stage MCP JSON".to_string(),
            source,
        }
    })?;
    pretty.push('\n');

    let mut tmp = tempfile::Builder::new()
        .prefix(".dusky-stage-mcp-")
        .suffix(".json")
        .tempfile()
        .map_err(|source| OrchestratorError::Io {
            context: "creating isolated stage MCP temp file".to_string(),
            source,
        })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o600)).map_err(|source| {
            OrchestratorError::Io {
                context: format!("setting 0600 permissions on {}", tmp.path().display()),
                source,
            }
        })?;
    }

    tmp.as_file_mut()
        .write_all(pretty.as_bytes())
        .and_then(|()| tmp.as_file_mut().sync_all())
        .map_err(|source| OrchestratorError::Io {
            context: format!("writing isolated stage MCP file {}", tmp.path().display()),
            source,
        })?;

    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_discrete_mcp_arguments() {
        let mut args: Vec<OsString> = vec![OsString::from("claude")];
        let path = Path::new("/path with spaces/.mcp.json");
        McpConfigResolver::append_claude_args(&mut args, Some(path));

        assert_eq!(args.len(), 3);
        assert_eq!(args[0], "claude");
        assert_eq!(args[1], "--mcp-config");
        assert_eq!(args[2], "/path with spaces/.mcp.json");
    }

    #[test]
    fn test_no_mcp_arguments_when_none() {
        let mut args: Vec<OsString> = vec![OsString::from("claude")];
        McpConfigResolver::append_claude_args(&mut args, None);
        assert_eq!(args.len(), 1);
        assert_eq!(args[0], "claude");
    }

    #[test]
    fn test_target_settings_path() {
        let root = Path::new("/workspace");
        assert_eq!(
            McpConfigResolver::target_settings_path(root, ProviderKind::Gemini),
            Some(PathBuf::from("/workspace/.gemini/settings.json"))
        );
        assert_eq!(
            McpConfigResolver::target_settings_path(root, ProviderKind::Local),
            Some(PathBuf::from("/workspace/.qwen/settings.json"))
        );
        assert_eq!(
            McpConfigResolver::target_settings_path(root, ProviderKind::Claude),
            None
        );
        assert_eq!(
            McpConfigResolver::target_settings_path(root, ProviderKind::Cursor),
            None
        );
        assert_eq!(
            McpConfigResolver::target_settings_path(root, ProviderKind::OpenAi),
            None
        );
    }

    #[test]
    fn test_merge_provider_settings_preserves_unrelated_and_overwrites_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let gemini_settings = repo_root.join(".gemini/settings.json");
        fs::create_dir_all(gemini_settings.parent().unwrap()).unwrap();

        let initial_dest = r#"{
            "theme": "sentinel",
            "security": { "sentinel": true },
            "mcpServers": {
                "existing": { "command": "keep-me" },
                "shared": { "command": "old-cmd" }
            }
        }"#;
        fs::write(&gemini_settings, initial_dest).unwrap();

        let source_path = repo_root.join(".mcp.json");
        let source_json = r#"{
            "mcpServers": {
                "shared": { "command": "new-cmd" },
                "incoming": { "command": "new-server" }
            }
        }"#;
        fs::write(&source_path, source_json).unwrap();

        McpConfigResolver::prepare_provider_settings(repo_root, ProviderKind::Gemini, &source_path)
            .unwrap();

        let result_content = fs::read_to_string(&gemini_settings).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&result_content).unwrap();

        // 1. Unrelated keys preserved
        assert_eq!(parsed["theme"], "sentinel");
        assert_eq!(parsed["security"]["sentinel"], true);

        // 2. Unconflicted server preserved
        assert_eq!(parsed["mcpServers"]["existing"]["command"], "keep-me");

        // 3. Conflicted server overridden by source
        assert_eq!(parsed["mcpServers"]["shared"]["command"], "new-cmd");

        // 4. New server added
        assert_eq!(parsed["mcpServers"]["incoming"]["command"], "new-server");
    }

    #[test]
    fn test_merge_provider_settings_creates_missing_directory_and_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let source_path = repo_root.join(".mcp.json");
        let source_json = r#"{
            "mcpServers": {
                "srv": { "command": "bin" }
            }
        }"#;
        fs::write(&source_path, source_json).unwrap();

        let target = McpConfigResolver::prepare_provider_settings(
            repo_root,
            ProviderKind::Local,
            &source_path,
        )
        .unwrap();

        let expected_path = repo_root.join(".qwen/settings.json");
        assert_eq!(target, Some(expected_path.clone()));
        assert!(expected_path.is_file());

        let content = fs::read_to_string(&expected_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed["mcpServers"]["srv"]["command"], "bin");
    }

    #[test]
    fn test_merge_provider_settings_empty_source_leaves_destination_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let gemini_settings = repo_root.join(".gemini/settings.json");
        fs::create_dir_all(gemini_settings.parent().unwrap()).unwrap();

        let initial_dest = r#"{
            "theme": "sentinel",
            "mcpServers": {
                "keep": { "command": "run" }
            }
        }"#;
        fs::write(&gemini_settings, initial_dest).unwrap();

        let source_path = repo_root.join(".mcp.json");
        fs::write(&source_path, r#"{"mcpServers": {}}"#).unwrap();

        McpConfigResolver::prepare_provider_settings(repo_root, ProviderKind::Gemini, &source_path)
            .unwrap();

        let content = fs::read_to_string(&gemini_settings).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed["theme"], "sentinel");
        assert_eq!(parsed["mcpServers"]["keep"]["command"], "run");
    }

    #[test]
    fn test_merge_provider_settings_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let source_path = repo_root.join(".mcp.json");
        fs::write(
            &source_path,
            r#"{"mcpServers": {"test": {"command": "echo"}}}"#,
        )
        .unwrap();

        McpConfigResolver::prepare_provider_settings(repo_root, ProviderKind::Gemini, &source_path)
            .unwrap();
        let first_read = fs::read_to_string(repo_root.join(".gemini/settings.json")).unwrap();

        McpConfigResolver::prepare_provider_settings(repo_root, ProviderKind::Gemini, &source_path)
            .unwrap();
        let second_read = fs::read_to_string(repo_root.join(".gemini/settings.json")).unwrap();

        assert_eq!(first_read, second_read);
    }

    #[test]
    fn test_merge_provider_settings_rejects_malformed_source_and_preserves_dest() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let gemini_settings = repo_root.join(".gemini/settings.json");
        fs::create_dir_all(gemini_settings.parent().unwrap()).unwrap();

        let initial_dest = r#"{"theme": "sentinel"}"#;
        fs::write(&gemini_settings, initial_dest).unwrap();

        let source_path = repo_root.join(".mcp.json");
        fs::write(&source_path, "{ malformed json").unwrap();

        let res = McpConfigResolver::prepare_provider_settings(
            repo_root,
            ProviderKind::Gemini,
            &source_path,
        );
        assert!(res.is_err());
        match res.unwrap_err() {
            OrchestratorError::JsonParse { context, .. } => {
                assert!(context.contains("parsing MCP config"));
            }
            other => panic!("expected JsonParse, got: {:?}", other),
        }

        // Verify destination file was not touched
        assert_eq!(fs::read_to_string(&gemini_settings).unwrap(), initial_dest);
    }

    #[test]
    fn test_merge_provider_settings_rejects_malformed_dest_and_preserves_dest() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let gemini_settings = repo_root.join(".gemini/settings.json");
        fs::create_dir_all(gemini_settings.parent().unwrap()).unwrap();

        let initial_dest = "{ malformed dest json";
        fs::write(&gemini_settings, initial_dest).unwrap();

        let source_path = repo_root.join(".mcp.json");
        fs::write(&source_path, r#"{"mcpServers": {}}"#).unwrap();

        let res = McpConfigResolver::prepare_provider_settings(
            repo_root,
            ProviderKind::Gemini,
            &source_path,
        );
        assert!(res.is_err());
        match res.unwrap_err() {
            OrchestratorError::JsonParse { context, .. } => {
                assert!(context.contains("parsing settings"));
            }
            other => panic!("expected JsonParse, got: {:?}", other),
        }

        // Verify destination file was not touched
        assert_eq!(fs::read_to_string(&gemini_settings).unwrap(), initial_dest);
    }

    #[test]
    fn test_merge_provider_settings_rejects_non_object_root() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let source_path = repo_root.join(".mcp.json");
        fs::write(&source_path, "[1, 2, 3]").unwrap();

        let res = McpConfigResolver::prepare_provider_settings(
            repo_root,
            ProviderKind::Gemini,
            &source_path,
        );
        assert!(res.is_err());
        match res.unwrap_err() {
            OrchestratorError::InvalidMcpConfig { reason, .. } => {
                assert_eq!(reason, "root value must be a JSON object");
            }
            other => panic!("expected InvalidMcpConfig, got: {:?}", other),
        }
    }

    #[test]
    fn test_merge_provider_settings_rejects_non_object_mcpservers() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let source_path = repo_root.join(".mcp.json");
        fs::write(&source_path, r#"{"mcpServers": "invalid"}"#).unwrap();

        let res = McpConfigResolver::prepare_provider_settings(
            repo_root,
            ProviderKind::Gemini,
            &source_path,
        );
        assert!(res.is_err());
        match res.unwrap_err() {
            OrchestratorError::InvalidMcpConfig { reason, .. } => {
                assert_eq!(reason, "'mcpServers' must be a JSON object");
            }
            other => panic!("expected InvalidMcpConfig, got: {:?}", other),
        }
    }

    #[test]
    fn test_publish_atomic_json_success_and_newline() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("sub/dir/settings.json");
        let val = serde_json::json!({
            "key": "value"
        });

        McpConfigResolver::publish_atomic_json(&target, &val).unwrap();

        assert!(target.is_file());
        let raw = fs::read_to_string(&target).unwrap();
        assert!(raw.ends_with('\n'));
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["key"], "value");
    }

    #[cfg(unix)]
    #[test]
    fn test_publish_atomic_json_cleans_up_staging_file_on_failure() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let target_dir = tmp.path().join("readonly_dir");
        fs::create_dir_all(&target_dir).unwrap();
        let target = target_dir.join("settings.json");
        fs::write(&target, "initial").unwrap();

        // Make directory read-only so staging file creation fails
        let mut perms = fs::metadata(&target_dir).unwrap().permissions();
        perms.set_mode(0o555);
        fs::set_permissions(&target_dir, perms).unwrap();

        let val = serde_json::json!({"test": true});
        let res = McpConfigResolver::publish_atomic_json(&target, &val);

        // Restore permissions for cleanup
        let mut restore = fs::metadata(&target_dir).unwrap().permissions();
        restore.set_mode(0o755);
        fs::set_permissions(&target_dir, restore).unwrap();

        assert!(res.is_err());
        // Verify target file is still "initial"
        assert_eq!(fs::read_to_string(&target).unwrap(), "initial");
        // Verify no staging files exist in directory
        let entries: Vec<_> = fs::read_dir(&target_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], "settings.json");
    }

    #[cfg(unix)]
    #[test]
    fn test_publish_atomic_json_preserves_existing_private_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("settings.json");
        fs::write(&target, "{}").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();

        let val = serde_json::json!({"test": 123});
        McpConfigResolver::publish_atomic_json(&target, &val).unwrap();

        let meta = fs::metadata(&target).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn test_publish_atomic_json_new_file_defaults_to_private_mode() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("new_settings.json");

        let val = serde_json::json!({"test": 456});
        McpConfigResolver::publish_atomic_json(&target, &val).unwrap();

        let meta = fs::metadata(&target).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn test_publish_atomic_json_preserves_deliberate_broader_mode() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("shared_settings.json");
        fs::write(&target, "{}").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();

        let val = serde_json::json!({"shared": true});
        McpConfigResolver::publish_atomic_json(&target, &val).unwrap();

        let meta = fs::metadata(&target).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o644);
    }

    #[cfg(unix)]
    #[test]
    fn test_merge_provider_settings_preserves_private_permissions_with_empty_source() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("dest_settings.json");
        let source = tmp.path().join("source_settings.json");

        fs::write(&dest, r#"{"existing_key": "val", "mcpServers": {}}"#).unwrap();
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o600)).unwrap();

        fs::write(&source, r#"{"mcpServers": {}}"#).unwrap();

        McpConfigResolver::merge_provider_settings(&dest, &source).unwrap();

        let meta = fs::metadata(&dest).unwrap();
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "Destination must preserve private mode 0600 after empty-map merge"
        );
        let content: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&dest).unwrap()).unwrap();
        assert_eq!(content["existing_key"], "val");
    }

    #[test]
    fn test_resolve_mcp_file_explicit_missing_returns_error() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path().join("repo");
        fs::create_dir_all(&repo_root).unwrap();

        fs::write(repo_root.join(".mcp.json"), "{}").unwrap();

        let missing = tmp.path().join("missing.json");
        let res = McpConfigResolver::resolve_mcp_file(Some(&missing), &repo_root, None);

        assert!(matches!(
            res,
            Err(OrchestratorError::InvalidMcpConfig { .. })
        ));
        if let Err(OrchestratorError::InvalidMcpConfig { path, reason }) = res {
            assert_eq!(path, missing);
            assert!(reason.contains("file not found"));
        }
    }

    #[test]
    fn test_resolve_mcp_file_explicit_directory_returns_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("mcp_dir");
        fs::create_dir_all(&dir).unwrap();

        let res = McpConfigResolver::resolve_mcp_file(Some(&dir), tmp.path(), None);
        assert!(matches!(
            res,
            Err(OrchestratorError::InvalidMcpConfig { .. })
        ));
        if let Err(OrchestratorError::InvalidMcpConfig { reason, .. }) = res {
            assert!(reason.contains("path is a directory"));
        }
    }

    #[test]
    fn test_resolve_mcp_file_explicit_valid_takes_precedence() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path().join("repo");
        fs::create_dir_all(&repo_root).unwrap();
        fs::write(repo_root.join(".mcp.json"), "{}").unwrap();

        let custom = tmp.path().join("custom.json");
        fs::write(&custom, "{}").unwrap();

        let resolved = McpConfigResolver::resolve_mcp_file(Some(&custom), &repo_root, None)
            .unwrap()
            .unwrap();
        assert_eq!(resolved, custom);
    }

    #[test]
    fn test_resolve_mcp_file_discovery_order_repo_then_home() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path().join("repo");
        let home_dir = tmp.path().join("home");
        fs::create_dir_all(&repo_root).unwrap();
        fs::create_dir_all(&home_dir).unwrap();

        let repo_mcp = repo_root.join(".mcp.json");
        let home_mcp = home_dir.join(".mcp.json");
        fs::write(&repo_mcp, "{}").unwrap();
        fs::write(&home_mcp, "{}").unwrap();

        let r1 = McpConfigResolver::resolve_mcp_file(None, &repo_root, Some(&home_dir))
            .unwrap()
            .unwrap();
        assert_eq!(r1, repo_mcp);

        fs::remove_file(&repo_mcp).unwrap();
        let r2 = McpConfigResolver::resolve_mcp_file(None, &repo_root, Some(&home_dir))
            .unwrap()
            .unwrap();
        assert_eq!(r2, home_mcp);

        fs::remove_file(&home_mcp).unwrap();
        let r3 = McpConfigResolver::resolve_mcp_file(None, &repo_root, Some(&home_dir)).unwrap();
        assert!(r3.is_none());
    }

    #[test]
    fn test_resolve_mcp_file_relative_caller_cwd_resolves_absolute() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path().join("repo");
        fs::create_dir_all(&repo_root).unwrap();

        let custom_name = "test_custom_mcp.json";
        fs::write(custom_name, "{}").unwrap();

        let resolved =
            McpConfigResolver::resolve_mcp_file(Some(Path::new(custom_name)), &repo_root, None)
                .unwrap()
                .unwrap();

        let _ = fs::remove_file(custom_name);
        assert!(resolved.is_absolute());
        assert!(resolved.ends_with(custom_name));
    }

    #[test]
    fn test_resolve_mcp_file_repo_relative_fallback_resolves_absolute() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path().join("repo");
        fs::create_dir_all(&repo_root).unwrap();

        let repo_custom = repo_root.join("config/custom.json");
        fs::create_dir_all(repo_custom.parent().unwrap()).unwrap();
        fs::write(&repo_custom, "{}").unwrap();

        let resolved = McpConfigResolver::resolve_mcp_file(
            Some(Path::new("config/custom.json")),
            &repo_root,
            None,
        )
        .unwrap()
        .unwrap();

        assert!(resolved.is_absolute());
        assert_eq!(resolved, repo_custom);
    }

    #[test]
    fn test_resolve_mcp_file_caller_precedence_over_repo_relative() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path().join("repo");
        fs::create_dir_all(&repo_root).unwrap();

        let filename = "test_collision_mcp.json";
        fs::write(filename, r#"{"origin": "caller"}"#).unwrap();
        fs::write(repo_root.join(filename), r#"{"origin": "repo"}"#).unwrap();

        let resolved =
            McpConfigResolver::resolve_mcp_file(Some(Path::new(filename)), &repo_root, None)
                .unwrap()
                .unwrap();

        let content = fs::read_to_string(&resolved).unwrap_or_default();
        let _ = fs::remove_file(filename);
        assert!(resolved.is_absolute());
        assert_ne!(resolved, repo_root.join(filename));
        assert!(content.contains(r#""origin": "caller""#));
    }

    #[test]
    fn test_t289_playwright_detection_ui_heuristics_and_stage_filtering() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join(".mcp.json");
        let original_json = r#"{
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]
    },
    "browser-runner": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"]
    },
    "playwright": {
      "command": "node",
      "args": ["pw.js"]
    }
  }
}
"#;
        fs::write(&source, original_json).unwrap();

        // UI detection honours opt-out, opt-in, and domain keywords
        assert!(!McpConfigResolver::is_ui_task(
            "Refactor SQLite retry lock in dusky-core."
        ));
        assert!(McpConfigResolver::is_ui_task(
            "Fix modal dropdown layout in the web UI."
        ));
        assert!(!McpConfigResolver::is_ui_task(
            "ui: false\nMentions modal and browser only in background notes."
        ));
        assert!(McpConfigResolver::is_ui_task("ui: true\nBackend helper."));

        // Non-UI tasks exclude Playwright even on research/verify
        for stage in [
            StageKind::Requirement,
            StageKind::Research,
            StageKind::Design,
            StageKind::Implement,
            StageKind::Verify,
            StageKind::Review,
            StageKind::Commit,
        ] {
            let cfg = McpConfigResolver::prepare_stage_mcp_file(&source, stage, false).unwrap();
            assert!(
                cfg.playwright_excluded(),
                "non-UI task must exclude Playwright on {}",
                stage.as_str()
            );
            let path = cfg.path().expect("non-playwright server remains");
            assert_ne!(path, source.as_path());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
            let parsed: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
            let servers = parsed["mcpServers"].as_object().unwrap();
            assert!(servers.contains_key("filesystem"));
            assert!(!servers.contains_key("playwright"));
            assert!(!servers.contains_key("browser-runner"));
        }

        // UI tasks attach Playwright ONLY on research and verify
        for stage in [StageKind::Research, StageKind::Verify] {
            let cfg = McpConfigResolver::prepare_stage_mcp_file(&source, stage, true).unwrap();
            assert!(!cfg.playwright_excluded());
            assert_eq!(cfg.path(), Some(source.as_path()));
        }
        for stage in [
            StageKind::Requirement,
            StageKind::Design,
            StageKind::Implement,
            StageKind::Review,
            StageKind::Commit,
        ] {
            let cfg = McpConfigResolver::prepare_stage_mcp_file(&source, stage, true).unwrap();
            assert!(
                cfg.playwright_excluded(),
                "UI task must exclude Playwright on {}",
                stage.as_str()
            );
        }

        // Playwright-only .mcp.json yields Omitted on non-eligible stages
        let pw_only = tmp.path().join("pw-only.mcp.json");
        fs::write(
            &pw_only,
            r#"{"mcpServers":{"playwright":{"command":"npx","args":["@playwright/mcp"]}}}"#,
        )
        .unwrap();
        let omitted =
            McpConfigResolver::prepare_stage_mcp_file(&pw_only, StageKind::Implement, true)
                .unwrap();
        assert!(omitted.path().is_none());
        assert!(omitted.playwright_excluded());

        // Source .mcp.json remained byte-for-byte immutable
        assert_eq!(fs::read_to_string(&source).unwrap(), original_json);
    }

    #[test]
    fn test_t289_filtered_settings_merge_excludes_playwright_and_skips_unchanged_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_root = tmp.path();
        let source = repo_root.join(".mcp.json");
        fs::write(
            &source,
            r#"{"mcpServers":{"context7":{"command":"npx","args":["c7"]},"playwright":{"command":"npx","args":["@playwright/mcp"]}}}"#,
        )
        .unwrap();

        let target = McpConfigResolver::prepare_provider_settings_filtered(
            repo_root,
            ProviderKind::Gemini,
            &source,
            false,
        )
        .unwrap()
        .expect("gemini settings path");
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        let servers = parsed["mcpServers"].as_object().unwrap();
        assert!(servers.contains_key("context7"));
        assert!(!servers.contains_key("playwright"));

        // Second identical merge skips rewriting (preserves inode/content)
        let before = fs::read_to_string(&target).unwrap();
        McpConfigResolver::prepare_provider_settings_filtered(
            repo_root,
            ProviderKind::Gemini,
            &source,
            false,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), before);

        // Isolated stage settings includes Playwright without mutating .gemini/settings.json
        let isolated =
            McpConfigResolver::prepare_isolated_stage_settings(Some(&target), &source, true)
                .unwrap()
                .expect("isolated temp settings");
        let iso_parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(isolated.path()).unwrap()).unwrap();
        assert!(iso_parsed["mcpServers"]["playwright"].is_object());
        assert!(iso_parsed["mcpServers"]["context7"].is_object());

        let global_after: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        assert!(
            global_after["mcpServers"].get("playwright").is_none(),
            "global .gemini/settings.json must remain free of Playwright"
        );
    }

    #[test]
    fn test_wave1_filtered_merge_strips_preexisting_playwright_and_standalone_settings() {
        let dir = tempfile::tempdir().unwrap();
        let repo_root = dir.path();
        let source = repo_root.join(".mcp.json");
        fs::write(
            &source,
            r#"{"mcpServers":{"context7":{"command":"npx","args":["context7"]},"playwright":{"command":"npx","args":["@playwright/mcp@latest"]}}}"#,
        )
        .unwrap();

        let target = repo_root.join(".gemini/settings.json");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(
            &target,
            r#"{"theme":"dark","mcpServers":{"playwright":{"command":"npx","args":["@playwright/mcp@latest"]},"existing":{"command":"node","args":["a.js"]}}}"#,
        )
        .unwrap();

        McpConfigResolver::merge_provider_settings_filtered(&target, &source, false).unwrap();
        let after: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        let servers = after["mcpServers"].as_object().unwrap();
        assert!(!servers.contains_key("playwright"));
        assert!(servers.contains_key("context7"));
        assert!(servers.contains_key("existing"));

        // Standalone custom settings file with Playwright is stripped into a temp file
        let custom = repo_root.join("custom-agy.json");
        fs::write(
            &custom,
            r#"{"mcpServers":{"playwright":{"command":"npx","args":["@playwright/mcp"]},"keep":{"command":"echo"}}}"#,
        )
        .unwrap();
        let stripped = McpConfigResolver::strip_playwright_from_settings_file(&custom)
            .unwrap()
            .expect("should produce filtered temp settings");
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(stripped.path()).unwrap()).unwrap();
        assert!(parsed["mcpServers"].get("playwright").is_none());
        assert!(parsed["mcpServers"].get("keep").is_some());
    }

    #[test]
    fn test_t291_smart_per_stage_mcp_policy_and_all_phases_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let mcp_path = dir.path().join(".mcp.json");
        fs::write(
            &mcp_path,
            r#"{"mcpServers":{"playwright":{"command":"npx","args":["@playwright/mcp"]},"context7":{"command":"npx","args":["@upstash/context7-mcp"]}}}"#,
        )
        .unwrap();

        // Default smart policy (`mcp_all_phases = false`):
        // requirement, review, git-commit -> StageMcpMode::None (zero MCP servers)
        for stage in [StageKind::Requirement, StageKind::Review, StageKind::Commit] {
            assert_eq!(
                McpConfigResolver::stage_mcp_mode(stage, true, false),
                StageMcpMode::None
            );
            let cfg = McpConfigResolver::prepare_stage_mcp_file_with_policy(
                &mcp_path, stage, true, false,
            )
            .unwrap();
            assert!(cfg.all_mcp_disabled());
            assert!(cfg.path().is_none());
        }

        // design & implement -> NonPlaywright
        for stage in [StageKind::Design, StageKind::Implement] {
            assert_eq!(
                McpConfigResolver::stage_mcp_mode(stage, true, false),
                StageMcpMode::NonPlaywright
            );
            let cfg = McpConfigResolver::prepare_stage_mcp_file_with_policy(
                &mcp_path, stage, true, false,
            )
            .unwrap();
            assert!(!cfg.all_mcp_disabled());
            assert!(cfg.playwright_excluded());
            let parsed: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(cfg.path().unwrap()).unwrap()).unwrap();
            assert!(parsed["mcpServers"].get("playwright").is_none());
            assert!(parsed["mcpServers"].get("context7").is_some());
        }

        // research & verify -> All for UI tasks, NonPlaywright for non-UI tasks
        for stage in [StageKind::Research, StageKind::Verify] {
            assert_eq!(
                McpConfigResolver::stage_mcp_mode(stage, true, false),
                StageMcpMode::All
            );
            assert_eq!(
                McpConfigResolver::stage_mcp_mode(stage, false, false),
                StageMcpMode::NonPlaywright
            );
        }

        // Opt-in `--mcp-all-phases` (`mcp_all_phases = true`): requirement/review/git-commit load non-Playwright MCP
        for stage in [StageKind::Requirement, StageKind::Review, StageKind::Commit] {
            assert_eq!(
                McpConfigResolver::stage_mcp_mode(stage, true, true),
                StageMcpMode::NonPlaywright
            );
            let cfg =
                McpConfigResolver::prepare_stage_mcp_file_with_policy(&mcp_path, stage, true, true)
                    .unwrap();
            assert!(!cfg.all_mcp_disabled());
            let parsed: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(cfg.path().unwrap()).unwrap()).unwrap();
            assert!(parsed["mcpServers"].get("context7").is_some());
        }

        // strip_all_mcp_from_settings_file clears all servers into private temp file
        let custom = dir.path().join("agy-settings.json");
        fs::write(
            &custom,
            r#"{"theme":"dark","mcpServers":{"context7":{"command":"npx"}}}"#,
        )
        .unwrap();
        let stripped = McpConfigResolver::strip_all_mcp_from_settings_file(&custom)
            .unwrap()
            .expect("should strip mcpServers");
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(stripped.path()).unwrap()).unwrap();
        assert_eq!(parsed["theme"], "dark");
        assert_eq!(parsed["mcpServers"].as_object().unwrap().len(), 0);
    }

    #[test]
    fn test_t299_clear_provider_mcp_servers_preserves_other_keys_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let mcp_path = repo.join(".mcp.json");
        fs::write(
            &mcp_path,
            r#"{"mcpServers":{"context7":{"command":"npx","args":["@upstash/context7-mcp"]}}}"#,
        )
        .unwrap();

        let qwen_settings = repo.join(".qwen/settings.json");
        fs::create_dir_all(qwen_settings.parent().unwrap()).unwrap();
        fs::write(&qwen_settings, r#"{"model":"qwen3","theme":"dark"}"#).unwrap();

        McpConfigResolver::prepare_provider_settings_filtered(
            repo,
            ProviderKind::Local,
            &mcp_path,
            false,
        )
        .unwrap();
        let with_mcp: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&qwen_settings).unwrap()).unwrap();
        assert!(with_mcp["mcpServers"].get("context7").is_some());

        // StageMcpMode::None clears mcpServers while preserving model & theme
        assert!(McpConfigResolver::clear_provider_mcp_servers(repo, ProviderKind::Local).unwrap());
        let cleared: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&qwen_settings).unwrap()).unwrap();
        assert_eq!(cleared["model"], "qwen3");
        assert_eq!(cleared["theme"], "dark");
        assert_eq!(cleared["mcpServers"].as_object().unwrap().len(), 0);

        // Idempotent second clear returns false
        assert!(!McpConfigResolver::clear_provider_mcp_servers(repo, ProviderKind::Local).unwrap());
    }
}
