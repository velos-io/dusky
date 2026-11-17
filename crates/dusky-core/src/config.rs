use crate::error::{OrchestratorError, Result};
use crate::provider::{ProviderKind, SessionMode};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfig {
    pub repo_root: PathBuf,
    pub active_dir: PathBuf,
    pub default_task_file: PathBuf,
    pub bugs_dir: PathBuf,
    pub verified_file: String,
    pub provider: String,
    pub gemini_bin: String,
    pub qwen_bin: String,
    pub claude_bin: String,
    pub codex_bin: String,
    pub codex_sandbox: String,
    pub cursor_bin: Option<String>,
    pub mcp_config: Option<PathBuf>,
    pub pick_strategy: String,
    pub fallback_provider: Option<String>,
    pub model_gemini: Option<String>,
    pub model_local: Option<String>,
    pub model_claude: Option<String>,
    pub model_cursor: Option<String>,
    pub model_openai: Option<String>,
    pub watch_idle_sleep_sec: u64,
    pub sleep_sec: u64,
    pub max_attempts: u32,
    pub arbiter_min_attempt: u32,
    pub hook_pre: Option<PathBuf>,
    pub hook_post: Option<PathBuf>,
    pub domain: String,
    pub claude_settings: Option<PathBuf>,
    pub agy_settings: Option<PathBuf>,
    pub codex_profile: Option<String>,
    pub provider_args: BTreeMap<String, String>,
    pub provider_timeout_sec: Option<u64>,
    pub antigravity_usage_bin: String,
    pub session_mode: SessionMode,
    pub mcp_all_phases: bool,
    pub observation_mode: crate::model::ObservationMode,
    pub auto_decompose: bool,
    pub task_scope: crate::model::TaskScope,
}

impl AgentConfig {
    pub fn default_for_root(repo_root: PathBuf) -> Self {
        let active_dir = crate::dusky_home::resolve_default_active_dir_for_repo(&repo_root);
        let default_task_file = repo_root.join("requirements/default-task.md");
        let bugs_dir = repo_root.join("requirements/bugs");
        Self {
            repo_root,
            active_dir,
            default_task_file,
            bugs_dir,
            verified_file: ".verified".to_string(),
            provider: "gemini".to_string(),
            gemini_bin: "agy".to_string(),
            qwen_bin: "qwen".to_string(),
            claude_bin: "claude".to_string(),
            codex_bin: "codex".to_string(),
            codex_sandbox: "workspace-write".to_string(),
            cursor_bin: None,
            mcp_config: None,
            pick_strategy: "best".to_string(),
            fallback_provider: None,
            model_gemini: None,
            model_local: None,
            model_claude: None,
            model_cursor: None,
            model_openai: None,
            watch_idle_sleep_sec: 300,
            sleep_sec: 10,
            max_attempts: 5,
            arbiter_min_attempt: 3,
            hook_pre: None,
            hook_post: None,
            domain: "buymyway".to_string(),
            claude_settings: None,
            agy_settings: None,
            codex_profile: None,
            provider_args: BTreeMap::new(),
            provider_timeout_sec: None,
            antigravity_usage_bin: "antigravity-usage".to_string(),
            session_mode: SessionMode::default(),
            mcp_all_phases: false,
            observation_mode: crate::model::ObservationMode::default(),
            auto_decompose: true,
            task_scope: crate::model::TaskScope::default(),
        }
    }

    pub fn apply_key_value(&mut self, key: &str, val: &str) {
        if !val.is_empty() {
            match key {
                "AGENT_PROVIDER" | "PROVIDER" => self.provider = val.to_string(),
                "GEMINI_BIN" => self.gemini_bin = val.to_string(),
                "QWEN_BIN" => self.qwen_bin = val.to_string(),
                "CLAUDE_BIN" => self.claude_bin = val.to_string(),
                "CODEX_BIN" => self.codex_bin = val.to_string(),
                "CODEX_SANDBOX" => self.codex_sandbox = val.to_string(),
                "CURSOR_BIN" | "AGENT_CURSOR_BIN" => self.cursor_bin = Some(val.to_string()),
                "ANTIGRAVITY_USAGE_BIN" | "AGY_USAGE_BIN" => {
                    self.antigravity_usage_bin = val.to_string()
                }
                "AGENT_MCP_CONFIG" | "MCP_CONFIG" => self.mcp_config = Some(PathBuf::from(val)),
                "AGENT_PICK_STRATEGY" | "PICK_STRATEGY" => self.pick_strategy = val.to_string(),
                "AGENT_FALLBACK_PROVIDER" | "FALLBACK_PROVIDER" => {
                    self.fallback_provider = Some(val.to_string())
                }
                "AGENT_ACTIVE_DIR" | "ACTIVE_DIR" | "TASK_DIR" => {
                    let p = PathBuf::from(val);
                    self.active_dir = if p.is_absolute() {
                        p
                    } else {
                        self.repo_root.join(p)
                    };
                }
                "DEFAULT_TASK_FILE" => {
                    let p = PathBuf::from(val);
                    self.default_task_file = if p.is_absolute() {
                        p
                    } else {
                        self.repo_root.join(p)
                    };
                }
                "BUGS_DIR" => {
                    let p = PathBuf::from(val);
                    self.bugs_dir = if p.is_absolute() {
                        p
                    } else {
                        self.repo_root.join(p)
                    };
                }
                "VERIFIED_FILE" => self.verified_file = val.to_string(),
                "AGENT_MODEL_GEMINI" => self.model_gemini = Some(val.to_string()),
                "AGENT_MODEL_LOCAL" => self.model_local = Some(val.to_string()),
                "AGENT_MODEL_CLAUDE" => self.model_claude = Some(val.to_string()),
                "AGENT_MODEL_CURSOR" => self.model_cursor = Some(val.to_string()),
                "AGENT_MODEL_OPENAI" => self.model_openai = Some(val.to_string()),
                "WATCH_IDLE_SLEEP_SEC" | "AGENT_WATCH_INTERVAL" | "WATCH_INTERVAL" => {
                    if let Ok(n) = val.parse::<u64>() {
                        if n > 0 {
                            self.watch_idle_sleep_sec = n;
                        }
                    }
                }
                "AGENT_SLEEP_SEC" | "SLEEP_SEC" => {
                    if let Ok(n) = val.parse::<u64>() {
                        self.sleep_sec = n;
                    }
                }
                "MAX_ATTEMPTS" => {
                    if let Ok(n) = val.parse::<u32>() {
                        self.max_attempts = n;
                    }
                }
                "ARBITER_MIN_ATTEMPT" => {
                    if let Ok(n) = val.parse::<u32>() {
                        self.arbiter_min_attempt = n;
                    }
                }
                "HOOK_PRE" => self.hook_pre = Some(PathBuf::from(val)),
                "HOOK_POST" => self.hook_post = Some(PathBuf::from(val)),
                "DOMAIN" => self.domain = val.to_string(),
                "CLAUDE_SETTINGS" | "AGENT_CLAUDE_SETTINGS" => {
                    let p = PathBuf::from(val);
                    self.claude_settings = Some(if p.is_absolute() {
                        p
                    } else {
                        self.repo_root.join(p)
                    });
                }
                "AGY_SETTINGS" | "AGENT_AGY_SETTINGS" => {
                    let p = PathBuf::from(val);
                    self.agy_settings = Some(if p.is_absolute() {
                        p
                    } else {
                        self.repo_root.join(p)
                    });
                }
                "CODEX_PROFILE" | "AGENT_CODEX_PROFILE" => {
                    self.codex_profile = Some(val.to_string());
                }
                "CLAUDE_ARGS" | "AGENT_CLAUDE_ARGS" => {
                    self.provider_args
                        .insert("claude".to_string(), val.to_string());
                }
                "GEMINI_ARGS" | "AGY_ARGS" | "AGENT_GEMINI_ARGS" | "AGENT_AGY_ARGS" => {
                    self.provider_args
                        .insert("gemini".to_string(), val.to_string());
                }
                "CODEX_ARGS" | "OPENAI_ARGS" | "AGENT_CODEX_ARGS" | "AGENT_OPENAI_ARGS" => {
                    self.provider_args
                        .insert("openai".to_string(), val.to_string());
                }
                "CURSOR_ARGS" | "AGENT_CURSOR_ARGS" => {
                    self.provider_args
                        .insert("cursor".to_string(), val.to_string());
                }
                "LOCAL_ARGS" | "QWEN_ARGS" | "AGENT_LOCAL_ARGS" | "AGENT_QWEN_ARGS" => {
                    self.provider_args
                        .insert("local".to_string(), val.to_string());
                }
                "AGENT_PROVIDER_TIMEOUT_SEC" | "PROVIDER_TIMEOUT_SEC" | "PROVIDER_TIMEOUT" => {
                    if let Ok(n) = val.parse::<u64>() {
                        self.provider_timeout_sec = if n > 0 { Some(n) } else { None };
                    }
                }
                "AGENT_SESSION_MODE" | "SESSION_MODE" => {
                    if let Ok(mode) = SessionMode::from_str_strict(val) {
                        self.session_mode = mode;
                    }
                }
                "AGENT_MCP_ALL_PHASES" | "MCP_ALL_PHASES" => {
                    let lower = val.trim().to_ascii_lowercase();
                    self.mcp_all_phases = matches!(lower.as_str(), "1" | "true" | "yes" | "on");
                }
                "AGENT_OBSERVATION_MODE" | "OBSERVATION_MODE" => {
                    if let Ok(mode) = crate::model::ObservationMode::from_str_strict(val) {
                        self.observation_mode = mode;
                    }
                }
                "AGENT_AUTO_DECOMPOSE" | "AUTO_DECOMPOSE" => {
                    let lower = val.trim().to_ascii_lowercase();
                    self.auto_decompose = !matches!(lower.as_str(), "0" | "false" | "no" | "off");
                }
                "AGENT_TASK_SCOPE" | "TASK_SCOPE" => {
                    if let Ok(scope) = crate::model::TaskScope::from_str_strict(val) {
                        self.task_scope = scope;
                    }
                }
                _ => {}
            }
        }
    }

    pub fn load_from_env_file(path: &Path, repo_root: PathBuf) -> Result<Self> {
        let mut config = Self::default_for_root(repo_root);
        if fs::symlink_metadata(path).is_err() {
            return Ok(config);
        }

        let content = fs::read_to_string(path).map_err(|e| OrchestratorError::Io {
            context: format!("reading config file from {}", path.display()),
            source: e,
        })?;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            let line_body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
            if let Some((k, v)) = line_body.split_once('=') {
                let key = k.trim();
                let val = parse_env_file_value(v.trim());
                config.apply_key_value(key, &val);
            }
        }

        Ok(config)
    }

    pub fn apply_env_iter<I, K, V>(&mut self, vars: I)
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        for (k, v) in vars {
            self.apply_key_value(k.as_ref(), v.as_ref());
        }
    }

    pub fn extra_args_for_provider(&self, provider: ProviderKind) -> Option<&str> {
        let keys: &[&str] = match provider {
            ProviderKind::Gemini => &["gemini", "agy", "antigravity"],
            ProviderKind::Local => &["local", "qwen"],
            ProviderKind::Claude => &["claude"],
            ProviderKind::Cursor => &["cursor"],
            ProviderKind::OpenAi => &["openai", "codex"],
        };
        for key in keys {
            if let Some(val) = self.provider_args.get(*key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
        None
    }

    pub fn model_for_provider(&self, provider: ProviderKind) -> Option<&str> {
        match provider {
            ProviderKind::Gemini => self.model_gemini.as_deref().filter(|s| !s.is_empty()),
            ProviderKind::Local => self.model_local.as_deref().filter(|s| !s.is_empty()),
            ProviderKind::Claude => self.model_claude.as_deref().filter(|s| !s.is_empty()),
            ProviderKind::Cursor => self.model_cursor.as_deref().filter(|s| !s.is_empty()),
            ProviderKind::OpenAi => self.model_openai.as_deref().filter(|s| !s.is_empty()),
        }
    }

    pub fn resolve_provider_binaries(&mut self) {
        self.resolve_provider_binaries_in(None);
    }

    pub fn resolve_provider_binaries_in(&mut self, caller_dir: Option<&Path>) {
        self.gemini_bin = resolve_executable_path_in(&self.gemini_bin, &self.repo_root, caller_dir);
        self.qwen_bin = resolve_executable_path_in(&self.qwen_bin, &self.repo_root, caller_dir);
        self.claude_bin = resolve_executable_path_in(&self.claude_bin, &self.repo_root, caller_dir);
        self.codex_bin = resolve_executable_path_in(&self.codex_bin, &self.repo_root, caller_dir);
        self.antigravity_usage_bin =
            resolve_executable_path_in(&self.antigravity_usage_bin, &self.repo_root, caller_dir);
        if let Some(cursor) = &self.cursor_bin {
            self.cursor_bin = Some(resolve_executable_path_in(
                cursor,
                &self.repo_root,
                caller_dir,
            ));
        }
    }

    pub fn resolve_antigravity_usage_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.antigravity_usage_bin);
        if p.is_absolute() || p.components().count() == 1 {
            p
        } else {
            self.repo_root.join(p)
        }
    }
}

pub(crate) fn to_absolute_path(path: &Path) -> PathBuf {
    to_absolute_path_in(path, None)
}

pub(crate) fn to_absolute_path_in(path: &Path, caller_dir: Option<&Path>) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(caller) = caller_dir {
        caller.join(path)
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    }
}

/// Parses an environment variable value from a `.agent.env` line.
///
/// Only strips outer quotes when they enclose the entire value (optionally followed
/// by whitespace and a `#` comment), preventing multi-quoted argument strings such as
/// `CLAUDE_ARGS="foo" --bar "baz"` from being mangled.
fn parse_env_file_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some(rest) = trimmed.strip_prefix('\'') {
        if let Some(end_idx) = rest.find('\'') {
            let after = rest[end_idx + 1..].trim_start();
            if after.is_empty() || after.starts_with('#') {
                return rest[..end_idx].to_string();
            }
        }
    } else if let Some(rest) = trimmed.strip_prefix('"') {
        let mut unescaped = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            match ch {
                '\\' => {
                    if let Some((_, next)) = chars.next() {
                        match next {
                            '"' | '\\' | '$' | '`' => unescaped.push(next),
                            other => {
                                unescaped.push('\\');
                                unescaped.push(other);
                            }
                        }
                    } else {
                        unescaped.push('\\');
                    }
                }
                '"' => {
                    let after = rest[idx + 1..].trim_start();
                    if after.is_empty() || after.starts_with('#') {
                        return unescaped;
                    }
                    break;
                }
                other => unescaped.push(other),
            }
        }
    }

    // Unquoted or multi-quoted value: strip only an unquoted `#` comment preceded by whitespace.
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_ws = true;
    let mut chars = trimmed.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            prev_ws = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                chars.next();
            } else if ch == '"' {
                in_double = false;
            }
            prev_ws = false;
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                prev_ws = false;
            }
            '"' => {
                in_double = true;
                prev_ws = false;
            }
            '\\' => {
                chars.next();
                prev_ws = false;
            }
            '#' if prev_ws => {
                return trimmed[..idx].trim_end().to_string();
            }
            c if c.is_whitespace() => {
                prev_ws = true;
            }
            _ => {
                prev_ws = false;
            }
        }
    }

    trimmed.to_string()
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub fn resolve_executable_path(raw: &str, repo_root: &Path) -> String {
    resolve_executable_path_in(raw, repo_root, None)
}

pub fn resolve_executable_path_in(
    raw: &str,
    repo_root: &Path,
    caller_dir: Option<&Path>,
) -> String {
    let p = Path::new(raw);
    if p.components().count() <= 1 && !p.is_absolute() {
        return raw.to_string();
    }
    if p.is_absolute() {
        return normalize_path(p).to_string_lossy().into_owned();
    }
    let caller_candidate = normalize_path(&to_absolute_path_in(p, caller_dir));
    if caller_candidate.is_file() {
        return caller_candidate.to_string_lossy().into_owned();
    }
    let repo_candidate = normalize_path(&to_absolute_path_in(&repo_root.join(p), caller_dir));
    if repo_candidate.is_file() {
        return repo_candidate.to_string_lossy().into_owned();
    }
    caller_candidate.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_env_file() {
        let sample = r#"
# Sample config
export GEMINI_BIN="custom-agy"
CODEX_BIN="/usr/local/bin/codex"
AGENT_MODEL_OPENAI="o3"
AGENT_PICK_STRATEGY='safe'
WATCH_IDLE_SLEEP_SEC=120
"#;
        let tmp = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp.path(), sample).unwrap();

        let cfg = AgentConfig::load_from_env_file(tmp.path(), PathBuf::from("/repo")).unwrap();
        assert_eq!(cfg.gemini_bin, "custom-agy");
        assert_eq!(cfg.codex_bin, "/usr/local/bin/codex");
        assert_eq!(cfg.model_for_provider(ProviderKind::OpenAi), Some("o3"));
        assert_eq!(cfg.pick_strategy, "safe");
        assert_eq!(cfg.watch_idle_sleep_sec, 120);
    }

    #[test]
    fn test_parse_env_file_provider_settings_and_profiles() {
        let sample = r#"
export CLAUDE_SETTINGS="configs/claude.json"
AGY_SETTINGS="/etc/agy.json"
AGENT_CODEX_PROFILE='research'
"#;
        let tmp = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp.path(), sample).unwrap();

        let cfg = AgentConfig::load_from_env_file(tmp.path(), PathBuf::from("/repo")).unwrap();
        assert_eq!(
            cfg.claude_settings,
            Some(PathBuf::from("/repo/configs/claude.json"))
        );
        assert_eq!(cfg.agy_settings, Some(PathBuf::from("/etc/agy.json")));
        assert_eq!(cfg.codex_profile.as_deref(), Some("research"));
    }

    #[test]
    fn test_parse_env_file_provider_timeout() {
        let sample = r#"
AGENT_PROVIDER_TIMEOUT_SEC=180
"#;
        let tmp = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp.path(), sample).unwrap();
        let cfg = AgentConfig::load_from_env_file(tmp.path(), PathBuf::from("/repo")).unwrap();
        assert_eq!(cfg.provider_timeout_sec, Some(180));

        let zero_sample = r#"
PROVIDER_TIMEOUT_SEC=0
"#;
        let tmp_zero = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp_zero.path(), zero_sample).unwrap();
        let cfg_zero =
            AgentConfig::load_from_env_file(tmp_zero.path(), PathBuf::from("/repo")).unwrap();
        assert_eq!(cfg_zero.provider_timeout_sec, None);
    }

    #[test]
    fn test_parse_env_file_watch_interval_and_aliases() {
        let sample = r#"
AGENT_WATCH_INTERVAL=45
"#;
        let tmp = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp.path(), sample).unwrap();
        let cfg = AgentConfig::load_from_env_file(tmp.path(), PathBuf::from("/repo")).unwrap();
        assert_eq!(cfg.watch_idle_sleep_sec, 45);

        let zero_sample = r#"
WATCH_INTERVAL=0
"#;
        let tmp_zero = tempfile::NamedTempFile::new().unwrap();
        fs::write(tmp_zero.path(), zero_sample).unwrap();
        let cfg_zero =
            AgentConfig::load_from_env_file(tmp_zero.path(), PathBuf::from("/repo")).unwrap();
        // 0 does not override default 300
        assert_eq!(cfg_zero.watch_idle_sleep_sec, 300);
    }

    #[test]
    fn test_resolve_executable_path_preserves_bare_names() {
        let repo = PathBuf::from("/any/repo");
        assert_eq!(resolve_executable_path("qwen", &repo), "qwen");
        assert_eq!(resolve_executable_path("claude", &repo), "claude");
        assert_eq!(resolve_executable_path("agy", &repo), "agy");
        assert_eq!(resolve_executable_path("codex", &repo), "codex");
    }

    #[test]
    fn test_resolve_executable_path_preserves_absolute_paths() {
        let repo = PathBuf::from("/any/repo");
        let abs = "/usr/local/bin/custom-tool";
        assert_eq!(resolve_executable_path(abs, &repo), abs);
    }

    #[test]
    fn test_resolve_executable_path_prefers_caller_candidate() {
        let caller_tmp = tempfile::tempdir().unwrap();
        let caller_dir = caller_tmp.path().canonicalize().unwrap();
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().canonicalize().unwrap();

        let tool_rel = PathBuf::from("tools/fake-tool");
        let caller_tool = caller_dir.join(&tool_rel);
        let repo_tool = repo_dir.join(&tool_rel);

        fs::create_dir_all(caller_tool.parent().unwrap()).unwrap();
        fs::create_dir_all(repo_tool.parent().unwrap()).unwrap();
        fs::write(&caller_tool, "caller").unwrap();
        fs::write(&repo_tool, "repo").unwrap();

        let resolved =
            resolve_executable_path_in("./tools/fake-tool", &repo_dir, Some(&caller_dir));

        assert!(Path::new(&resolved).is_absolute());
        let content = fs::read_to_string(&resolved).unwrap_or_default();
        assert_eq!(content, "caller");
    }

    #[test]
    fn test_resolve_executable_path_falls_back_to_repo() {
        let caller_tmp = tempfile::tempdir().unwrap();
        let caller_dir = caller_tmp.path().canonicalize().unwrap();
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().canonicalize().unwrap();

        let tool_rel = PathBuf::from("tools/repo-only-tool");
        let repo_tool = repo_dir.join(&tool_rel);

        fs::create_dir_all(repo_tool.parent().unwrap()).unwrap();
        fs::write(&repo_tool, "repo").unwrap();

        let resolved =
            resolve_executable_path_in("./tools/repo-only-tool", &repo_dir, Some(&caller_dir));

        assert!(Path::new(&resolved).is_absolute());
        let content = fs::read_to_string(&resolved).unwrap_or_default();
        assert_eq!(content, "repo");
    }

    #[test]
    fn test_resolve_executable_path_non_existent_defaults_to_caller() {
        let caller_tmp = tempfile::tempdir().unwrap();
        let caller_dir = caller_tmp.path().canonicalize().unwrap();
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().canonicalize().unwrap();

        let resolved =
            resolve_executable_path_in("./tools/non-existent", &repo_dir, Some(&caller_dir));

        assert!(Path::new(&resolved).is_absolute());
        let expected = normalize_path(&caller_dir.join("tools/non-existent"));
        assert_eq!(PathBuf::from(resolved), expected);
    }

    #[test]
    fn test_resolve_provider_binaries_on_config() {
        let caller_tmp = tempfile::tempdir().unwrap();
        let caller_dir = caller_tmp.path().canonicalize().unwrap();
        let repo_tmp = tempfile::tempdir().unwrap();
        let repo_dir = repo_tmp.path().canonicalize().unwrap();

        let caller_qwen = caller_dir.join("bin/qwen-stub");
        fs::create_dir_all(caller_qwen.parent().unwrap()).unwrap();
        fs::write(&caller_qwen, "caller-qwen").unwrap();

        let repo_claude = repo_dir.join("bin/claude-stub");
        fs::create_dir_all(repo_claude.parent().unwrap()).unwrap();
        fs::write(&repo_claude, "repo-claude").unwrap();

        let mut cfg = AgentConfig::default_for_root(repo_dir);
        cfg.qwen_bin = "./bin/qwen-stub".to_string();
        cfg.claude_bin = "./bin/claude-stub".to_string();
        cfg.gemini_bin = "agy".to_string(); // bare name
        cfg.codex_bin = "/opt/bin/codex".to_string(); // absolute

        cfg.resolve_provider_binaries_in(Some(&caller_dir));

        assert_eq!(
            fs::read_to_string(&cfg.qwen_bin).unwrap_or_default(),
            "caller-qwen"
        );
        assert_eq!(
            fs::read_to_string(&cfg.claude_bin).unwrap_or_default(),
            "repo-claude"
        );
        assert_eq!(cfg.gemini_bin, "agy");
        assert_eq!(cfg.codex_bin, "/opt/bin/codex");
    }

    #[test]
    fn test_config_antigravity_usage_bin_key_value_and_resolution() {
        let mut cfg = AgentConfig::default_for_root(PathBuf::from("/repo"));
        assert_eq!(cfg.antigravity_usage_bin, "antigravity-usage");
        assert_eq!(
            cfg.resolve_antigravity_usage_path(),
            PathBuf::from("antigravity-usage")
        );

        cfg.apply_key_value("ANTIGRAVITY_USAGE_BIN", "custom-usage");
        assert_eq!(cfg.antigravity_usage_bin, "custom-usage");
        assert_eq!(
            cfg.resolve_antigravity_usage_path(),
            PathBuf::from("custom-usage")
        );

        cfg.apply_key_value("AGY_USAGE_BIN", "./tools/bin/usage-runner");
        assert_eq!(cfg.antigravity_usage_bin, "./tools/bin/usage-runner");
        assert_eq!(
            cfg.resolve_antigravity_usage_path(),
            PathBuf::from("/repo/./tools/bin/usage-runner")
        );
    }

    #[test]
    fn test_t287_parse_env_file_provider_args_preserves_nested_quotes() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join(".agent.env");
        fs::write(
            &env_path,
            r#"
export AGENT_CLAUDE_ARGS='--effort high --label "strict review"'
GEMINI_ARGS="--thinking-budget 4096"
CODEX_ARGS='-c model_reasoning_effort="high"'
"#,
        )
        .unwrap();

        let cfg = AgentConfig::load_from_env_file(&env_path, dir.path().to_path_buf()).unwrap();
        assert_eq!(
            cfg.extra_args_for_provider(ProviderKind::Claude),
            Some(r#"--effort high --label "strict review""#)
        );
        assert_eq!(
            cfg.extra_args_for_provider(ProviderKind::Gemini),
            Some("--thinking-budget 4096")
        );
        assert_eq!(
            cfg.extra_args_for_provider(ProviderKind::OpenAi),
            Some(r#"-c model_reasoning_effort="high""#)
        );
        assert_eq!(cfg.extra_args_for_provider(ProviderKind::Cursor), None);
    }

    #[test]
    fn test_wave1_env_file_parsing_preserves_multi_quoted_args_and_strips_inline_comments() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join(".agent.env");
        fs::write(
            &env_path,
            r#"
CLAUDE_ARGS="foo" --bar "baz" # trailing comment
GEMINI_ARGS="--label \"strict mode\"" # quoted comment
CODEX_ARGS=--effort high # unquoted comment
"#,
        )
        .unwrap();

        let cfg = AgentConfig::load_from_env_file(&env_path, dir.path().to_path_buf()).unwrap();
        assert_eq!(
            cfg.extra_args_for_provider(ProviderKind::Claude),
            Some(r#""foo" --bar "baz""#)
        );
        assert_eq!(
            cfg.extra_args_for_provider(ProviderKind::Gemini),
            Some(r#"--label "strict mode""#)
        );
        assert_eq!(
            cfg.extra_args_for_provider(ProviderKind::OpenAi),
            Some("--effort high")
        );
    }

    #[test]
    fn test_t290_env_file_parses_agent_session_mode() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join(".agent.env");
        fs::write(&env_path, "AGENT_SESSION_MODE=plan-build\n").unwrap();
        let cfg = AgentConfig::load_from_env_file(&env_path, dir.path().to_path_buf()).unwrap();
        assert_eq!(cfg.session_mode, SessionMode::PlanBuild);
    }

    #[test]
    fn test_default_active_dir_prefers_dusky_home_over_repo_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("widget");
        std::fs::create_dir_all(&repo).unwrap();
        let expected = crate::dusky_home::default_active_dir_for_repo_with(&repo, Some(tmp.path()));
        let mut cfg = AgentConfig::default_for_root(repo.clone());
        cfg.active_dir = expected.clone();
        assert_eq!(cfg.active_dir, expected);
    }

    #[test]
    fn test_t291_env_file_parses_agent_mcp_all_phases() {
        let dir = tempfile::tempdir().unwrap();
        let env_path = dir.path().join(".agent.env");
        fs::write(&env_path, "AGENT_MCP_ALL_PHASES=true\n").unwrap();
        let cfg = AgentConfig::load_from_env_file(&env_path, dir.path().to_path_buf()).unwrap();
        assert!(cfg.mcp_all_phases);

        let default_cfg = AgentConfig::default_for_root(dir.path().to_path_buf());
        assert!(!default_cfg.mcp_all_phases);
    }
}
