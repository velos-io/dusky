use crate::config::AgentConfig;
use crate::error::{OrchestratorError, Result};
use crate::mcp::McpConfigResolver;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const AGY_MODELS_CACHE_TTL_SECS: u64 = 86_400; // 24 hours

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Gemini,
    Local,
    Claude,
    Cursor,
    OpenAi,
}

impl ProviderKind {
    pub fn from_str_relaxed(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gemini" | "antigravity" | "agy" => Ok(Self::Gemini),
            "local" | "qwen" => Ok(Self::Local),
            "claude" => Ok(Self::Claude),
            "cursor" => Ok(Self::Cursor),
            "openai" | "codex" => Ok(Self::OpenAi),
            other => Err(OrchestratorError::StageFailed(format!(
                "unknown provider: {} (use local, claude, cursor, gemini, openai)",
                other
            ))),
        }
    }

    pub fn canonical_name(&self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::Local => "local",
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::OpenAi => "openai",
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.canonical_name())
    }
}

/// Detailed information on an agent CLI provider and its host accessibility status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDescriptor {
    pub id: String,
    pub name: String,
    pub binary: String,
    pub accessible: bool,
    pub resolved_path: Option<String>,
}

/// Discovers supported AI agent CLI providers on the host and validates their accessibility.
pub fn detect_accessible_providers() -> Vec<ProviderDescriptor> {
    let definitions: &[(&str, &str, &[&str])] = &[
        ("gemini", "Gemini (Antigravity agy)", &["agy", "gemini"]),
        ("claude", "Claude (Claude Code)", &["claude"]),
        ("openai", "OpenAI (Codex CLI)", &["codex", "openai"]),
        ("cursor", "Cursor Agent", &["cursor", "agent"]),
        ("local", "Local (Qwen / Ollama)", &["qwen", "ollama"]),
    ];

    definitions
        .iter()
        .map(|&(id, name, candidates)| {
            let mut resolved = None;
            let mut chosen_bin = candidates[0].to_string();
            for &candidate in candidates {
                if let Some(p) = crate::doctor::find_in_path(candidate) {
                    resolved = Some(p.to_string_lossy().to_string());
                    chosen_bin = candidate.to_string();
                    break;
                }
            }
            let accessible = resolved.is_some();
            ProviderDescriptor {
                id: id.to_string(),
                name: name.to_string(),
                binary: chosen_bin,
                accessible,
                resolved_path: resolved,
            }
        })
        .collect()
}

/// Checks whether a given provider identifier (canonical or alias) represents an accessible CLI on this host.
pub fn is_provider_accessible(provider_id: &str) -> bool {
    let canonical = ProviderKind::from_str_relaxed(provider_id)
        .map(|k| k.canonical_name())
        .unwrap_or_else(|_| provider_id.trim());
    let providers = detect_accessible_providers();
    providers
        .iter()
        .any(|p| p.id.eq_ignore_ascii_case(canonical) && p.accessible)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickStrategy {
    #[default]
    Best,
    Flash,
    Safe,
}

impl PickStrategy {
    pub fn from_str_relaxed(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "flash" | "cheapest" | "cheap" => Self::Flash,
            "safe" => Self::Safe,
            _ => Self::Best,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Best => "best",
            Self::Flash => "flash",
            Self::Safe => "safe",
        }
    }

    /// Last-resort static fallback when neither `antigravity-usage` nor `agy models` is available.
    pub fn fallback_gemini_model(&self) -> &'static str {
        match self {
            Self::Best => "gemini-4-argon-high",
            Self::Flash => "gemini-3.8-flash-medium",
            Self::Safe => "gemini-4-argon-medium",
        }
    }
}

/// Cached mapping of human-readable model labels to `agy` CLI model codes,
/// populated from `agy models` and cached on disk for 24 hours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AgyModelsCache {
    pub fetched_at_epoch_sec: u64,
    pub label_to_code: BTreeMap<String, String>,
}

impl AgyModelsCache {
    pub fn is_fresh(&self, now_epoch_sec: u64) -> bool {
        !self.label_to_code.is_empty()
            && self.fetched_at_epoch_sec <= now_epoch_sec
            && now_epoch_sec - self.fetched_at_epoch_sec < AGY_MODELS_CACHE_TTL_SECS
    }

    pub fn load_if_fresh(cache_path: &Path, now_epoch_sec: u64) -> Option<Self> {
        let content = fs::read_to_string(cache_path).ok()?;
        let parsed: Self = serde_json::from_str(&content).ok()?;
        if parsed.is_fresh(now_epoch_sec) {
            Some(parsed)
        } else {
            None
        }
    }

    pub fn save(&self, cache_path: &Path) -> Result<()> {
        let parent = cache_path.parent().unwrap_or_else(|| Path::new("."));
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
        let body =
            serde_json::to_string_pretty(self).map_err(|e| OrchestratorError::JsonParse {
                context: format!("serializing agy models cache {}", cache_path.display()),
                source: e,
            })?;
        let file_stem = cache_path
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("cache");
        let temp_name = format!(
            ".{}.{}.{}.tmp",
            file_stem,
            std::process::id(),
            current_epoch_nanos()
        );
        let temp_path = parent.join(temp_name);
        fs::write(&temp_path, body).map_err(|e| OrchestratorError::Io {
            context: format!("writing temporary agy models cache {}", temp_path.display()),
            source: e,
        })?;
        if let Err(e) = fs::rename(&temp_path, cache_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(OrchestratorError::Io {
                context: format!(
                    "atomically replacing agy models cache {}",
                    cache_path.display()
                ),
                source: e,
            });
        }
        Ok(())
    }

    /// Parses the tabular output of `agy models`, stripping spinner frames / ANSI codes.
    ///
    /// Example line:
    /// `gemini-4-argon-medium     Gemini 4 Argon (Medium)`
    pub fn parse_agy_models_output(raw_output: &str, fetched_at_epoch_sec: u64) -> Self {
        let mut label_to_code = BTreeMap::new();

        for raw_line in raw_output.lines() {
            // If spinner output used `\r`, only the segment after the last `\r` is the table row.
            let line = raw_line.rsplit('\r').next().unwrap_or(raw_line).trim();
            if line.is_empty() || line.contains("Fetching available models") {
                continue;
            }
            let mut parts = line.splitn(2, char::is_whitespace);
            let Some(code_raw) = parts.next() else {
                continue;
            };
            let Some(label_raw) = parts.next() else {
                continue;
            };
            let code = code_raw.trim();
            let label = label_raw.trim();
            if code.is_empty() || label.is_empty() || !code.chars().all(is_valid_model_code_char) {
                continue;
            }
            label_to_code.insert(Self::normalize_label_key(label), code.to_string());
        }

        Self {
            fetched_at_epoch_sec,
            label_to_code,
        }
    }

    pub fn normalize_label_key(label: &str) -> String {
        let mut out = String::with_capacity(label.len());
        let mut last_was_space = false;
        for ch in label.chars() {
            if ch == '(' || ch == ')' {
                continue;
            }
            if ch.is_whitespace() {
                if !out.is_empty() && !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            } else {
                out.push(ch.to_ascii_lowercase());
                last_was_space = false;
            }
        }
        out.trim().to_string()
    }

    /// Resolves a human-readable model label from `antigravity-usage quota --json`
    /// to its `agy` CLI model code using the 24h cache first, then a deterministic slug rule.
    pub fn resolve_code(&self, label: &str) -> Option<String> {
        let key = Self::normalize_label_key(label);
        if key.is_empty() {
            return None;
        }
        if let Some(code) = self.label_to_code.get(&key) {
            return Some(code.clone());
        }

        // Deterministic fallback conversion matching `agy models` naming conventions:
        // e.g. "Claude Opus 5.5 (High)" -> "claude-opus-5-5-high"
        //      "Gemini 4 Argon (Medium)" -> "gemini-4-argon-medium"
        //      "Gemini 3.8 Flash (Medium)" -> "gemini-3.8-flash-medium"
        let tokens: Vec<&str> = key.split_whitespace().collect();
        if tokens.is_empty() {
            return None;
        }
        let is_claude = tokens.first() == Some(&"claude");
        let slug_tokens: Vec<String> = tokens
            .into_iter()
            .map(|t| {
                if is_claude {
                    t.replace('.', "-")
                } else {
                    t.to_string()
                }
            })
            .collect();
        Some(slug_tokens.join("-"))
    }
}

fn is_valid_model_code_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.' || c == '_'
}

/// Live quota payload returned by `antigravity-usage quota --json` (never cached).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct QuotaPayload {
    #[serde(default)]
    pub models: Vec<QuotaModelEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaModelEntry {
    pub label: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub remaining_percentage: Option<f64>,
    #[serde(default)]
    pub is_exhausted: bool,
    #[serde(default)]
    pub time_until_reset_ms: Option<u64>,
    #[serde(default)]
    pub is_autocomplete_only: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveModelCandidate {
    pub code: String,
    pub label: String,
    pub remaining_percentage: f64,
}

impl QuotaPayload {
    pub fn parse_json(raw_json: &str) -> Result<Self> {
        serde_json::from_str(raw_json).map_err(|e| OrchestratorError::JsonParse {
            context: "parsing antigravity-usage quota --json output".to_string(),
            source: e,
        })
    }

    /// Selects the optimal available `agy` model code based on live quota, the 24-hour
    /// `agy models` cache, the requested `PickStrategy`, and any excluded model codes.
    pub fn pick_model(
        &self,
        models_cache: &AgyModelsCache,
        strategy: PickStrategy,
        excluded: &HashSet<String>,
    ) -> Option<String> {
        let mut candidates: Vec<LiveModelCandidate> = self
            .models
            .iter()
            .filter(|m| !m.is_exhausted && !m.is_autocomplete_only)
            .filter_map(|m| {
                let rem = m.remaining_percentage?;
                if rem <= 0.05 {
                    return None;
                }
                let code = models_cache.resolve_code(&m.label)?;
                let code_lower = code.to_ascii_lowercase();
                if excluded.iter().any(|ex| {
                    let ex_l = ex.to_ascii_lowercase();
                    code_lower == ex_l || code_lower.contains(&ex_l)
                }) {
                    return None;
                }
                Some(LiveModelCandidate {
                    code,
                    label: m.label.clone(),
                    remaining_percentage: rem,
                })
            })
            .collect();

        if candidates.is_empty() {
            return None;
        }

        match strategy {
            PickStrategy::Flash => {
                // Cheapest / Flash strategy: prefer Flash models, prioritizing gemini-3.8-flash-medium,
                // then gemini-3.8-flash-low, then gemini-3.8-flash-high, then other flash models.
                candidates.sort_by(|a, b| {
                    let key_a = flash_sort_key(a);
                    let key_b = flash_sort_key(b);
                    key_b
                        .0
                        .cmp(&key_a.0)
                        .then_with(|| {
                            key_b
                                .1
                                .partial_cmp(&key_a.1)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| key_b.2.cmp(&key_a.2))
                });
                candidates.first().map(|c| c.code.clone())
            }
            PickStrategy::Best => {
                // Best capability strategy: prefer Claude Opus/Sonnet (High/Medium), then
                // Gemini 4 Argon / Pro (High/Medium), weighted by remaining quota.
                candidates.sort_by(|a, b| {
                    let key_a = best_sort_key(a);
                    let key_b = best_sort_key(b);
                    key_b
                        .0
                        .cmp(&key_a.0)
                        .then_with(|| {
                            key_b
                                .1
                                .partial_cmp(&key_a.1)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| key_b.2.cmp(&key_a.2))
                });
                candidates.first().map(|c| c.code.clone())
            }
            PickStrategy::Safe => {
                // Safe headroom strategy: highest remaining quota percentage first, breaking ties
                // by preferring reliable Medium/High Gemini Argon/Pro or Claude Sonnet models.
                candidates.sort_by(|a, b| {
                    b.remaining_percentage
                        .partial_cmp(&a.remaining_percentage)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| safe_tiebreak_rank(&b.code).cmp(&safe_tiebreak_rank(&a.code)))
                });
                candidates.first().map(|c| c.code.clone())
            }
        }
    }
}

fn flash_sort_key(c: &LiveModelCandidate) -> (u8, f64, u8) {
    let code = c.code.as_str();
    let tier = if code == "gemini-3.8-flash-medium" {
        10
    } else if code == "gemini-3.8-flash-low" {
        9
    } else if code == "gemini-3.8-flash-high" {
        8
    } else if code.contains("3.8-flash") {
        7
    } else if code.contains("flash") {
        6
    } else if code.ends_with("-low") {
        3
    } else {
        1
    };
    (tier, c.remaining_percentage, effort_rank(code))
}

fn best_sort_key(c: &LiveModelCandidate) -> (u8, f64, u8) {
    let code = c.code.as_str();
    let family_tier = if code.starts_with("claude-opus-") && !code.ends_with("-low") {
        10
    } else if code.starts_with("claude-sonnet-") && !code.ends_with("-low") {
        9
    } else if code.starts_with("claude-") {
        8
    } else if (code.contains("-argon-") || code.contains("-pro-")) && !code.ends_with("-low") {
        7
    } else if code.contains("-argon-") || code.contains("-pro-") {
        6
    } else if code.contains("flash") {
        4
    } else {
        2
    };
    (family_tier, c.remaining_percentage, effort_rank(code))
}

fn safe_tiebreak_rank(code: &str) -> u8 {
    if code.contains("-argon-medium") || code.contains("-argon-high") {
        6
    } else if code.contains("-pro-high") || code.contains("-pro-medium") {
        5
    } else if code.starts_with("claude-sonnet-") && !code.ends_with("-low") {
        4
    } else if code == "gemini-3.8-flash-medium" || code == "gemini-3.8-flash-high" {
        3
    } else if !code.ends_with("-low") {
        2
    } else {
        1
    }
}

fn effort_rank(code: &str) -> u8 {
    if code.ends_with("-high") {
        3
    } else if code.ends_with("-medium") {
        2
    } else {
        1
    }
}

pub fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn current_epoch_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Parses an optional additional CLI argument string into discrete `OsString` tokens
/// without invoking a shell.
///
/// Supports single quotes (literal), double quotes (with `\"`, `\\`, `\$`, `` \` `` escapes),
/// and backslash escaping outside quotes. Rejects unclosed quotes, trailing escapes,
/// NUL bytes, and ASCII control characters (other than horizontal tab).
pub fn parse_provider_cli_args(raw: &str) -> Result<Vec<OsString>> {
    let mut tokens: Vec<OsString> = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = raw.chars();

    while let Some(ch) = chars.next() {
        if ch == '\0' || (ch.is_control() && ch != '\t') {
            return Err(OrchestratorError::TaskInputInvalid {
                path: PathBuf::from("provider_args"),
                reason: "provider CLI arguments must not contain NUL or control characters"
                    .to_string(),
            });
        }

        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }

        if in_double {
            match ch {
                '"' => {
                    in_double = false;
                }
                '\\' => match chars.next() {
                    Some(next) if matches!(next, '"' | '\\' | '$' | '`') => current.push(next),
                    Some(next) if next == '\0' || (next.is_control() && next != '\t') => {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: PathBuf::from("provider_args"),
                            reason:
                                "provider CLI arguments must not contain NUL or control characters"
                                    .to_string(),
                        });
                    }
                    Some(next) => {
                        current.push('\\');
                        current.push(next);
                    }
                    None => {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: PathBuf::from("provider_args"),
                            reason: "unclosed double quote in provider CLI arguments".to_string(),
                        });
                    }
                },
                _ => current.push(ch),
            }
            continue;
        }

        match ch {
            ' ' | '\t' => {
                if in_token {
                    tokens.push(OsString::from(std::mem::take(&mut current)));
                    in_token = false;
                }
            }
            '\'' => {
                in_single = true;
                in_token = true;
            }
            '"' => {
                in_double = true;
                in_token = true;
            }
            '\\' => match chars.next() {
                Some(next) if next == '\0' || (next.is_control() && next != '\t') => {
                    return Err(OrchestratorError::TaskInputInvalid {
                        path: PathBuf::from("provider_args"),
                        reason: "provider CLI arguments must not contain NUL or control characters"
                            .to_string(),
                    });
                }
                Some(next) => {
                    current.push(next);
                    in_token = true;
                }
                None => {
                    return Err(OrchestratorError::TaskInputInvalid {
                        path: PathBuf::from("provider_args"),
                        reason: "trailing backslash escape in provider CLI arguments".to_string(),
                    });
                }
            },
            _ => {
                current.push(ch);
                in_token = true;
            }
        }
    }

    if in_single {
        return Err(OrchestratorError::TaskInputInvalid {
            path: PathBuf::from("provider_args"),
            reason: "unclosed single quote in provider CLI arguments".to_string(),
        });
    }
    if in_double {
        return Err(OrchestratorError::TaskInputInvalid {
            path: PathBuf::from("provider_args"),
            reason: "unclosed double quote in provider CLI arguments".to_string(),
        });
    }
    if in_token {
        tokens.push(OsString::from(current));
    }
    if tokens.iter().any(|t| t == "--") {
        return Err(OrchestratorError::TaskInputInvalid {
            path: PathBuf::from("provider_args"),
            reason: "provider CLI arguments must not contain a bare '--' option terminator"
                .to_string(),
        });
    }

    Ok(tokens)
}

/// Validates and normalises a per-provider additional CLI argument map.
pub fn validate_provider_args_map(
    raw: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    let mut cleaned = BTreeMap::new();
    for (prov, val) in raw {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            continue;
        }
        let kind = ProviderKind::from_str_relaxed(prov)?;
        parse_provider_cli_args(trimmed).map_err(|err| OrchestratorError::TaskInputInvalid {
            path: PathBuf::from(kind.canonical_name()),
            reason: format!(
                "Invalid CLI arguments for '{}': {}",
                kind.canonical_name(),
                err
            ),
        })?;
        let canonical = kind.canonical_name().to_string();
        if cleaned.contains_key(&canonical) {
            return Err(OrchestratorError::TaskInputInvalid {
                path: PathBuf::from(&canonical),
                reason: format!(
                    "Conflicting CLI argument entries map to provider '{}'",
                    canonical
                ),
            });
        }
        cleaned.insert(canonical, trimmed.to_string());
    }
    Ok(cleaned)
}

/// Controls how `dusky --flow` reuses provider sessions across SDLC stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionMode {
    /// Start a fresh stateless provider session for every stage.
    Isolated,
    /// Reuse one session across `requirement -> research -> design -> implement`;
    /// keep `verify`, `review`, and `git-commit` fresh and adversarial.
    #[default]
    Build,
    /// Two-session authoring split: `requirement -> research -> design` in Session 1,
    /// `implement` in Session 2, and fresh isolated sessions for `verify`, `review`, `git-commit`.
    PlanBuild,
    /// Reuse one session across all stages of the flow run.
    Single,
}

impl SessionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Isolated => "isolated",
            Self::Build => "build",
            Self::PlanBuild => "plan-build",
            Self::Single => "single",
        }
    }

    pub fn from_str_strict(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "isolated" | "none" | "fresh" => Ok(Self::Isolated),
            "build" => Ok(Self::Build),
            "plan-build" | "plan_build" => Ok(Self::PlanBuild),
            "single" | "all" => Ok(Self::Single),
            other => Err(OrchestratorError::TaskInputInvalid {
                path: PathBuf::from("session_mode"),
                reason: format!(
                    "Invalid session mode '{other}': expected one of isolated, build, plan-build, single"
                ),
            }),
        }
    }

    pub fn from_str_relaxed(s: &str) -> Self {
        Self::from_str_strict(s).unwrap_or_default()
    }

    /// Maps an SDLC stage to its reusable session group, or `None` when the stage
    /// must execute in a fresh isolated session.
    pub fn session_group_for_stage(self, stage: crate::model::StageKind) -> Option<SessionGroup> {
        use crate::model::StageKind;
        match self {
            Self::Isolated => None,
            Self::Build => match stage {
                StageKind::Requirement
                | StageKind::Research
                | StageKind::Design
                | StageKind::Implement => Some(SessionGroup::Build),
                StageKind::Verify
                | StageKind::Review
                | StageKind::Observation
                | StageKind::Commit
                | StageKind::Task => None,
            },
            Self::PlanBuild => match stage {
                StageKind::Requirement | StageKind::Research | StageKind::Design => {
                    Some(SessionGroup::Plan)
                }
                StageKind::Implement => Some(SessionGroup::Build),
                StageKind::Verify
                | StageKind::Review
                | StageKind::Observation
                | StageKind::Commit
                | StageKind::Task => None,
            },
            Self::Single => Some(SessionGroup::Flow),
        }
    }
}

impl fmt::Display for SessionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Logical session bucket within a single `--flow` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionGroup {
    Plan,
    Build,
    Flow,
}

impl SessionGroup {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Build => "build",
            Self::Flow => "flow",
        }
    }
}

/// Optional per-invocation session capture / resume directives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLaunchRequest<'a> {
    pub capture_json: bool,
    pub resume_session_id: Option<&'a str>,
}

/// Structured per-stage or aggregated FinOps token usage and USD cost telemetry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
}

impl TokenUsage {
    pub fn is_empty(&self) -> bool {
        self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_write_tokens.is_none()
            && self.reported_cost_usd.is_none()
    }

    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.unwrap_or(0)
            + self.output_tokens.unwrap_or(0)
            + self.cache_read_tokens.unwrap_or(0)
            + self.cache_write_tokens.unwrap_or(0)
    }

    /// Accumulates numeric token and cost counts from another `TokenUsage` (for multi-turn
    /// NDJSON streams or provider retries within a single stage).
    pub fn merge_add(&mut self, other: &TokenUsage) {
        if let Some(ref m) = other.model {
            if !m.trim().is_empty() {
                self.model = Some(m.clone());
            }
        }
        fn add_opt_u64(dst: &mut Option<u64>, src: Option<u64>) {
            if let Some(v) = src {
                *dst = Some(dst.unwrap_or(0).saturating_add(v));
            }
        }
        add_opt_u64(&mut self.input_tokens, other.input_tokens);
        add_opt_u64(&mut self.output_tokens, other.output_tokens);
        add_opt_u64(&mut self.cache_read_tokens, other.cache_read_tokens);
        add_opt_u64(&mut self.cache_write_tokens, other.cache_write_tokens);
        if let Some(c) = other.reported_cost_usd {
            if c.is_finite() && c >= 0.0 {
                self.reported_cost_usd = Some(self.reported_cost_usd.unwrap_or(0.0) + c);
            }
        }
    }

    /// Returns CLI-reported USD cost when available, otherwise estimates USD offline from
    /// token counts and model identity (returning `None` for unknown/local models).
    pub fn resolved_cost_usd(&self) -> Option<f64> {
        if let Some(c) = self.reported_cost_usd {
            if c.is_finite() && c >= 0.0 {
                return Some(c);
            }
        }
        if self.is_empty() {
            return None;
        }
        estimate_cost_usd(
            self.model.as_deref(),
            self.input_tokens.unwrap_or(0),
            self.output_tokens.unwrap_or(0),
            self.cache_read_tokens.unwrap_or(0),
            self.cache_write_tokens.unwrap_or(0),
        )
    }
}

/// Offline per-million-token USD estimator for major hosted models.
/// Returns `None` for local (Qwen/Ollama) or unrecognised models rather than guessing.
pub fn estimate_cost_usd(
    model: Option<&str>,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
) -> Option<f64> {
    let m = model?.trim().to_ascii_lowercase();
    if m.is_empty() || m.contains("qwen") || m.contains("ollama") || m.contains("local") {
        return None;
    }
    // (input_per_1m, output_per_1m, cache_read_per_1m, cache_write_per_1m)
    let (in_rate, out_rate, cr_rate, cw_rate) = if m.contains("claude") && m.contains("opus") {
        (15.0, 75.0, 1.5, 18.75)
    } else if m.contains("claude") && m.contains("haiku") {
        (0.80, 4.0, 0.08, 1.0)
    } else if m.contains("claude") {
        // Sonnet default
        (3.0, 15.0, 0.30, 3.75)
    } else if m.contains("gpt-5") || m.contains("o3") {
        (2.0, 8.0, 0.50, 2.0)
    } else if m.contains("o4-mini") || m.contains("gpt-4o-mini") || m.contains("gpt-4.1-mini") {
        (0.40, 1.60, 0.10, 0.40)
    } else if m.contains("gpt-4") || m.contains("codex") {
        (2.50, 10.0, 1.25, 2.50)
    } else if m.contains("gemini") && m.contains("flash") {
        (0.15, 0.60, 0.0375, 0.15)
    } else if m.contains("gemini") {
        (1.25, 10.0, 0.3125, 1.25)
    } else {
        return None;
    };

    let usd = (input_tokens as f64 / 1_000_000.0) * in_rate
        + (output_tokens as f64 / 1_000_000.0) * out_rate
        + (cache_read_tokens as f64 / 1_000_000.0) * cr_rate
        + (cache_write_tokens as f64 / 1_000_000.0) * cw_rate;
    Some((usd * 1_000_000.0).round() / 1_000_000.0)
}

/// Parsed session identifier, assistant output, and FinOps token telemetry from provider stdout.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderSessionOutput {
    pub session_id: Option<String>,
    pub display_text: Option<String>,
    pub usage: TokenUsage,
}

/// Validates a provider-issued session identifier so it is safe as a discrete CLI argument.
pub fn validate_session_id(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\0')
    {
        return None;
    }
    Some(trimmed)
}

fn find_session_id_in_value(val: &serde_json::Value) -> Option<String> {
    const KEYS: &[&str] = &[
        "session_id",
        "sessionId",
        "conversation_id",
        "conversationId",
        "thread_id",
        "threadId",
        "chat_id",
        "chatId",
    ];
    let obj = val.as_object()?;
    for key in KEYS {
        if let Some(s) = obj.get(*key).and_then(|v| v.as_str()) {
            if let Some(valid) = validate_session_id(s) {
                return Some(valid.to_string());
            }
        }
    }
    for nested_key in ["session", "metadata", "thread", "conversation", "data"] {
        if let Some(nested) = obj.get(nested_key) {
            if let Some(found) = find_session_id_in_value(nested) {
                return Some(found);
            }
        }
    }
    None
}

fn find_display_text_in_value(val: &serde_json::Value) -> Option<String> {
    let obj = val.as_object()?;
    for key in ["result", "response", "output", "text"] {
        if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    // Codex JSONL `item.completed` with `item.type == "agent_message"` and `item.text`
    if let Some(item) = obj.get("item").and_then(|v| v.as_object()) {
        let is_agent = item
            .get("type")
            .and_then(|v| v.as_str())
            .map(|t| t == "agent_message" || t == "message")
            .unwrap_or(true);
        if is_agent {
            if let Some(s) = item.get("text").and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    return Some(s.to_string());
                }
            }
        }
    }
    // Claude / stream-json assistant message blocks: `message.content[].text`
    if let Some(content) = obj
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        let parts: Vec<&str> = content
            .iter()
            .filter_map(|block| {
                let is_text = block
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|t| t == "text")
                    .unwrap_or(true);
                if is_text {
                    block.get("text").and_then(|v| v.as_str())
                } else {
                    None
                }
            })
            .filter(|s| !s.trim().is_empty())
            .collect();
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    None
}

fn json_u64(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(v) = obj.get(*key) {
            if let Some(n) = v.as_u64() {
                return Some(n);
            }
            if let Some(i) = v.as_i64() {
                if i >= 0 {
                    return Some(i as u64);
                }
            }
        }
    }
    None
}

fn json_f64(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(v) = obj.get(*key).and_then(|v| v.as_f64()) {
            if v.is_finite() && v >= 0.0 {
                return Some(v);
            }
        }
    }
    None
}

fn parse_usage_object(obj: &serde_json::Map<String, serde_json::Value>) -> TokenUsage {
    TokenUsage {
        model: obj
            .get("model")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        input_tokens: json_u64(
            obj,
            &[
                "input_tokens",
                "inputTokens",
                "prompt_tokens",
                "promptTokens",
                "promptTokenCount",
            ],
        ),
        output_tokens: json_u64(
            obj,
            &[
                "output_tokens",
                "outputTokens",
                "completion_tokens",
                "completionTokens",
                "candidatesTokenCount",
            ],
        ),
        cache_read_tokens: json_u64(
            obj,
            &[
                "cache_read_input_tokens",
                "cacheReadInputTokens",
                "cached_input_tokens",
                "cachedInputTokens",
                "cached_tokens",
                "cachedContentTokenCount",
                "cache_read_tokens",
            ],
        ),
        cache_write_tokens: json_u64(
            obj,
            &[
                "cache_creation_input_tokens",
                "cacheCreationInputTokens",
                "cache_write_tokens",
                "cacheWriteTokens",
            ],
        ),
        reported_cost_usd: json_f64(
            obj,
            &["total_cost_usd", "cost_usd", "costUSD", "costUsd", "cost"],
        ),
    }
}

fn extract_usage_from_value(val: &serde_json::Value) -> TokenUsage {
    let Some(obj) = val.as_object() else {
        return TokenUsage::default();
    };
    let mut usage = TokenUsage::default();
    if let Some(m) = obj
        .get("model")
        .or_else(|| obj.get("message").and_then(|msg| msg.get("model")))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        usage.model = Some(m);
    }

    // Top-level cost field (e.g. Claude `total_cost_usd`)
    if let Some(c) = json_f64(obj, &["total_cost_usd", "cost_usd", "costUSD", "costUsd"]) {
        usage.reported_cost_usd = Some(c);
    }

    // Standard nested usage blocks (`usage`, `token_usage`, `usageMetadata`, `message.usage`, `stats`)
    for nested_key in ["usage", "token_usage", "usageMetadata", "stats"] {
        if let Some(sub) = obj.get(nested_key).and_then(|v| v.as_object()) {
            let parsed = parse_usage_object(sub);
            if !parsed.is_empty() || parsed.model.is_some() {
                if usage.model.is_none() {
                    usage.model = parsed.model;
                }
                if usage.input_tokens.is_none() {
                    usage.input_tokens = parsed.input_tokens;
                }
                if usage.output_tokens.is_none() {
                    usage.output_tokens = parsed.output_tokens;
                }
                if usage.cache_read_tokens.is_none() {
                    usage.cache_read_tokens = parsed.cache_read_tokens;
                }
                if usage.cache_write_tokens.is_none() {
                    usage.cache_write_tokens = parsed.cache_write_tokens;
                }
                if usage.reported_cost_usd.is_none() {
                    usage.reported_cost_usd = parsed.reported_cost_usd;
                }
            }
        }
    }
    if usage.is_empty() {
        if let Some(msg_usage) = obj
            .get("message")
            .and_then(|m| m.get("usage"))
            .and_then(|v| v.as_object())
        {
            let parsed = parse_usage_object(msg_usage);
            usage.merge_add(&parsed);
        }
    }

    // Claude `modelUsage: { "claude-sonnet-...": { inputTokens, outputTokens, cacheReadInputTokens, cacheCreationInputTokens, costUSD } }`
    if let Some(model_usage) = obj
        .get("modelUsage")
        .or_else(|| obj.get("model_usage"))
        .and_then(|v| v.as_object())
    {
        let mut mu_agg = TokenUsage::default();
        for (model_name, entry) in model_usage {
            if let Some(entry_obj) = entry.as_object() {
                let mut parsed = parse_usage_object(entry_obj);
                if parsed.model.is_none() && !model_name.trim().is_empty() {
                    parsed.model = Some(model_name.clone());
                }
                mu_agg.merge_add(&parsed);
            }
        }
        if usage.model.is_none() {
            usage.model = mu_agg.model.clone();
        }
        if usage.is_empty() && !mu_agg.is_empty() {
            usage.merge_add(&mu_agg);
        }
    }

    usage
}

/// Extracts a provider-issued session ID, readable assistant output, and FinOps token telemetry
/// from single-object JSON or NDJSON (`stream-json` / `codex exec --json`) stdout. Plain-text
/// output degrades cleanly with empty telemetry.
pub fn extract_provider_session_output(stdout: &str) -> ProviderSessionOutput {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return ProviderSessionOutput::default();
    }

    let collect_events = |items: &[serde_json::Value]| -> ProviderSessionOutput {
        let mut session_id = None;
        let mut texts = Vec::new();
        let mut final_result_usage: Option<TokenUsage> = None;
        let mut turn_usage = TokenUsage::default();
        let mut last_model: Option<String> = None;

        for item in items {
            if let Some(id) = find_session_id_in_value(item) {
                session_id = Some(id);
            }
            if let Some(t) = find_display_text_in_value(item) {
                texts.push(t);
            }
            let u = extract_usage_from_value(item);
            if let Some(ref m) = u.model {
                last_model = Some(m.clone());
            }
            let is_result_event = item
                .get("type")
                .and_then(|v| v.as_str())
                .map(|t| t == "result")
                .unwrap_or(false);
            if !u.is_empty() {
                if is_result_event {
                    final_result_usage = Some(u);
                } else {
                    turn_usage.merge_add(&u);
                }
            }
        }

        let mut usage = final_result_usage.unwrap_or(turn_usage);
        if usage.model.is_none() {
            usage.model = last_model;
        }
        ProviderSessionOutput {
            session_id,
            display_text: if texts.is_empty() {
                None
            } else {
                Some(texts.join("\n"))
            },
            usage,
        }
    };

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if val.is_object() {
            return ProviderSessionOutput {
                session_id: find_session_id_in_value(&val),
                display_text: find_display_text_in_value(&val),
                usage: extract_usage_from_value(&val),
            };
        }
        if let Some(arr) = val.as_array() {
            return collect_events(arr);
        }
    }

    // Fallback: scan line-by-line for NDJSON events (stream-json / codex --json)
    let mut parsed_lines = Vec::new();
    for line in trimmed.lines() {
        let l = line.trim();
        if !l.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(l) {
            parsed_lines.push(val);
        }
    }
    if parsed_lines.is_empty() {
        return ProviderSessionOutput::default();
    }
    collect_events(&parsed_lines)
}

fn has_explicit_output_format_flag(extra_args: &[OsString]) -> bool {
    extra_args.iter().any(|arg| {
        let s = arg.to_string_lossy();
        s == "--output-format" || s.starts_with("--output-format=") || s == "-o" || s == "--json"
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInvocation {
    pub provider: ProviderKind,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub display_label: String,
}

impl ProviderInvocation {
    /// Builds a discrete argument vector for the given provider, prompt, and configuration.
    pub fn build(
        provider: ProviderKind,
        config: &AgentConfig,
        prompt: &str,
        mcp_file: Option<&Path>,
    ) -> Self {
        Self::build_with_resolved_model(provider, config, prompt, mcp_file, None)
    }

    pub fn validate_settings(provider: ProviderKind, config: &AgentConfig) -> Result<()> {
        match provider {
            ProviderKind::Claude => {
                if let Some(path) = &config.claude_settings {
                    if !path.exists() {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: path.clone(),
                            reason: "Claude settings file does not exist".to_string(),
                        });
                    }
                    if path.is_dir() {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: path.clone(),
                            reason: "Claude settings path is a directory, not a file".to_string(),
                        });
                    }
                }
            }
            ProviderKind::Gemini => {
                if let Some(path) = &config.agy_settings {
                    if !path.exists() {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: path.clone(),
                            reason: "agy settings file does not exist".to_string(),
                        });
                    }
                    if path.is_dir() {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: path.clone(),
                            reason: "agy settings path is a directory, not a file".to_string(),
                        });
                    }
                }
            }
            ProviderKind::OpenAi => {
                if let Some(profile) = &config.codex_profile {
                    let trimmed = profile.trim();
                    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: PathBuf::from(profile),
                            reason: "invalid Codex profile name: must be non-empty without path separators".to_string(),
                        });
                    }
                }
            }
            _ => {}
        }
        if let Some(raw_args) = config.extra_args_for_provider(provider) {
            parse_provider_cli_args(raw_args).map_err(|err| {
                OrchestratorError::TaskInputInvalid {
                    path: PathBuf::from(provider.canonical_name()),
                    reason: format!(
                        "Invalid CLI arguments for '{}': {}",
                        provider.canonical_name(),
                        err
                    ),
                }
            })?;
        }
        Ok(())
    }

    pub fn build_with_resolved_model(
        provider: ProviderKind,
        config: &AgentConfig,
        prompt: &str,
        mcp_file: Option<&Path>,
        dynamic_model: Option<&str>,
    ) -> Self {
        Self::build_with_session(provider, config, prompt, mcp_file, dynamic_model, None)
    }

    /// Builds a discrete provider argument vector with optional native session capture/resume flags.
    pub fn build_with_session(
        provider: ProviderKind,
        config: &AgentConfig,
        prompt: &str,
        mcp_file: Option<&Path>,
        dynamic_model: Option<&str>,
        session: Option<&SessionLaunchRequest<'_>>,
    ) -> Self {
        let model_override = dynamic_model
            .filter(|s| !s.is_empty())
            .or_else(|| config.model_for_provider(provider));
        let extra_args = config
            .extra_args_for_provider(provider)
            .and_then(|raw| parse_provider_cli_args(raw).ok())
            .unwrap_or_default();
        let capture_json = session.is_some_and(|s| s.capture_json)
            && !has_explicit_output_format_flag(&extra_args);
        let resume_id = session
            .and_then(|s| s.resume_session_id)
            .and_then(validate_session_id);

        match provider {
            ProviderKind::Claude => {
                let mut args = Vec::with_capacity(14 + extra_args.len());
                McpConfigResolver::append_claude_args(&mut args, mcp_file);
                if let Some(settings) = &config.claude_settings {
                    args.push(OsString::from("--settings"));
                    args.push(settings.as_os_str().to_os_string());
                }
                if let Some(m) = model_override {
                    args.push(OsString::from("--model"));
                    args.push(OsString::from(m));
                }
                if let Some(id) = resume_id {
                    args.push(OsString::from("--resume"));
                    args.push(OsString::from(id));
                }
                if capture_json {
                    args.push(OsString::from("--output-format"));
                    args.push(OsString::from("json"));
                }
                args.push(OsString::from("--dangerously-skip-permissions"));
                args.extend(extra_args);
                args.push(OsString::from("-p"));
                args.push(OsString::from(prompt));
                let display_label = match model_override {
                    Some(m) => format!("claude ({})", m),
                    None => "claude".to_string(),
                };
                let program =
                    crate::config::resolve_executable_path(&config.claude_bin, &config.repo_root);
                Self {
                    provider,
                    program: PathBuf::from(program),
                    args,
                    display_label,
                }
            }
            ProviderKind::Cursor => {
                let bin = config
                    .cursor_bin
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("cursor-agent");
                let program = crate::config::resolve_executable_path(bin, &config.repo_root);
                let mut args = Vec::with_capacity(14 + extra_args.len());
                if mcp_file.is_some() {
                    McpConfigResolver::append_cursor_args(&mut args);
                }
                if let Some(m) = model_override {
                    args.push(OsString::from("--model"));
                    args.push(OsString::from(m));
                }
                if let Some(id) = resume_id {
                    args.push(OsString::from("--resume"));
                    args.push(OsString::from(id));
                }
                if capture_json {
                    args.push(OsString::from("--output-format"));
                    args.push(OsString::from("json"));
                }
                args.push(OsString::from("-f"));
                if mcp_file.is_some() {
                    args.push(OsString::from("--approve-mcps"));
                }
                args.push(OsString::from("--sandbox"));
                args.push(OsString::from("disabled"));
                args.extend(extra_args);
                args.push(OsString::from("-p"));
                args.push(OsString::from(prompt));
                let display_label = match model_override {
                    Some(m) => format!("{} ({})", bin, m),
                    None => bin.to_string(),
                };
                Self {
                    provider,
                    program: PathBuf::from(program),
                    args,
                    display_label,
                }
            }
            ProviderKind::Gemini => {
                let strategy = PickStrategy::from_str_relaxed(&config.pick_strategy);
                let normalized_model = match model_override {
                    Some(
                        "gemini-3.8-flash-tiered"
                        | "gemini-3-flash"
                        | "gemini-3-flash-preview"
                        | "gemini-flash",
                    ) => "gemini-3.8-flash-medium",
                    Some(m) if !m.is_empty() => m,
                    _ => strategy.fallback_gemini_model(),
                };
                let mut args = Vec::with_capacity(14 + extra_args.len());
                if let Some(settings) = &config.agy_settings {
                    args.push(OsString::from("--settings"));
                    args.push(settings.as_os_str().to_os_string());
                }
                args.push(OsString::from("--model"));
                args.push(OsString::from(normalized_model));
                args.push(OsString::from("--print-timeout"));
                args.push(OsString::from("1h"));
                if let Some(id) = resume_id {
                    args.push(OsString::from("--conversation"));
                    args.push(OsString::from(id));
                }
                if capture_json {
                    args.push(OsString::from("--output-format"));
                    args.push(OsString::from("json"));
                }
                args.push(OsString::from("--dangerously-skip-permissions"));
                args.extend(extra_args);
                args.push(OsString::from("-p"));
                args.push(OsString::from(prompt));
                let display_label = format!("{} ({})", config.gemini_bin, normalized_model);
                let program =
                    crate::config::resolve_executable_path(&config.gemini_bin, &config.repo_root);
                Self {
                    provider,
                    program: PathBuf::from(program),
                    args,
                    display_label,
                }
            }
            ProviderKind::Local => {
                let mut args = Vec::with_capacity(10 + extra_args.len());
                if let Some(m) = model_override {
                    args.push(OsString::from("-m"));
                    args.push(OsString::from(m));
                }
                if let Some(id) = resume_id {
                    args.push(OsString::from("--resume"));
                    args.push(OsString::from(id));
                }
                if capture_json {
                    args.push(OsString::from("--output-format"));
                    args.push(OsString::from("json"));
                }
                args.extend(extra_args);
                args.push(OsString::from("-p"));
                args.push(OsString::from(prompt));
                args.push(OsString::from("--debug"));
                args.push(OsString::from("--yolo"));
                let display_label = match model_override {
                    Some(m) => format!("qwen ({})", m),
                    None => "qwen".to_string(),
                };
                let program =
                    crate::config::resolve_executable_path(&config.qwen_bin, &config.repo_root);
                Self {
                    provider,
                    program: PathBuf::from(program),
                    args,
                    display_label,
                }
            }
            ProviderKind::OpenAi => {
                let mut args = Vec::with_capacity(14 + extra_args.len());
                args.push(OsString::from("exec"));
                args.push(OsString::from("-s"));
                args.push(OsString::from(&config.codex_sandbox));
                if let Some(profile) = &config.codex_profile {
                    args.push(OsString::from("--profile"));
                    args.push(OsString::from(profile));
                }
                if let Some(id) = resume_id {
                    args.push(OsString::from("resume"));
                    if let Some(m) = model_override {
                        args.push(OsString::from("-m"));
                        args.push(OsString::from(m));
                    }
                    if capture_json {
                        args.push(OsString::from("--json"));
                    }
                    args.extend(extra_args);
                    args.push(OsString::from("--"));
                    args.push(OsString::from(id));
                    args.push(OsString::from(prompt));
                } else {
                    if let Some(m) = model_override {
                        args.push(OsString::from("-m"));
                        args.push(OsString::from(m));
                    }
                    if capture_json {
                        args.push(OsString::from("--json"));
                    }
                    args.extend(extra_args);
                    args.push(OsString::from("--"));
                    args.push(OsString::from(prompt));
                }
                let display_label = match model_override {
                    Some(m) => format!("codex ({})", m),
                    None => "codex".to_string(),
                };
                let program =
                    crate::config::resolve_executable_path(&config.codex_bin, &config.repo_root);
                Self {
                    provider,
                    program: PathBuf::from(program),
                    args,
                    display_label,
                }
            }
        }
    }

    pub fn is_rate_limited(text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        lower.contains("usage limit")
            || lower.contains("usage-limit")
            || lower.contains("rate limit")
            || lower.contains("rate-limit")
            || lower.contains("session limit")
            || lower.contains("quota")
            || lower.contains("too many requests")
            || lower.contains("overloaded")
            || lower.contains("529")
            || lower.contains("invalid model selection")
            || lower.contains("not recognized as a known model")
    }

    pub fn has_hidden_provider_error(text: &str) -> bool {
        text.contains("Error when talking to Gemini API")
            || text.contains("ModelNotFoundError")
            || text.contains("classifyGoogleError")
            || text.contains("gemini failed")
            || text.contains("agy failed")
            || text.contains("jetski: no output produced")
            || text.contains("auto-denied")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_AGY_MODELS: &str = "\
\r⠋ Fetching available models...\rgemini-4-argon-medium     Gemini 4 Argon (Medium)
gemini-4-argon-high       Gemini 4 Argon (High)
gemini-4-argon-low        Gemini 4 Argon (Low)
gemini-3.8-flash-high     Gemini 3.8 Flash (High)
gemini-3.8-flash-medium   Gemini 3.8 Flash (Medium)
gemini-3.8-flash-low      Gemini 3.8 Flash (Low)
claude-opus-5-5-low       Claude Opus 5.5 (Low)
claude-opus-5-5-medium    Claude Opus 5.5 (Medium)
claude-opus-5-5-high      Claude Opus 5.5 (High)
claude-sonnet-5-5-low     Claude Sonnet 5.5 (Low)
claude-sonnet-5-5-medium  Claude Sonnet 5.5 (Medium)
claude-sonnet-5-5-high    Claude Sonnet 5.5 (High)
gpt-oss-120b-medium       GPT-OSS 120B (Medium)
";

    const SAMPLE_QUOTA_JSON: &str = r#"{
      "timestamp": "2026-11-07T11:23:39.595Z",
      "models": [
        {
          "label": "Gemini 4 Argon (High)",
          "modelId": "MODEL_PLACEHOLDER_M417",
          "remainingPercentage": 0.73,
          "isExhausted": false,
          "isAutocompleteOnly": false
        },
        {
          "label": "Gemini 3.8 Flash (Medium)",
          "modelId": "MODEL_PLACEHOLDER_M319",
          "remainingPercentage": 1.0,
          "isExhausted": false,
          "isAutocompleteOnly": false
        },
        {
          "label": "Claude Opus 5.5 (High)",
          "modelId": "MODEL_PLACEHOLDER_M402",
          "remainingPercentage": 1.0,
          "isExhausted": false,
          "isAutocompleteOnly": false
        },
        {
          "label": "Claude Sonnet 5.5 (High)",
          "modelId": "MODEL_PLACEHOLDER_M405",
          "remainingPercentage": 1.0,
          "isExhausted": false,
          "isAutocompleteOnly": false
        }
      ]
    }"#;

    #[test]
    fn test_provider_normalization_aliases() {
        assert_eq!(
            ProviderKind::from_str_relaxed("openai").unwrap(),
            ProviderKind::OpenAi
        );
        assert_eq!(
            ProviderKind::from_str_relaxed("codex").unwrap(),
            ProviderKind::OpenAi
        );
        assert_eq!(
            ProviderKind::from_str_relaxed("qwen").unwrap(),
            ProviderKind::Local
        );
        assert_eq!(
            ProviderKind::from_str_relaxed("antigravity").unwrap(),
            ProviderKind::Gemini
        );
        assert_eq!(
            ProviderKind::from_str_relaxed("agy").unwrap(),
            ProviderKind::Gemini
        );
        assert!(ProviderKind::from_str_relaxed("bogus").is_err());
    }

    #[test]
    fn test_agy_models_cache_parsing_and_24h_ttl() {
        let cache = AgyModelsCache::parse_agy_models_output(SAMPLE_AGY_MODELS, 1_000_000);
        assert!(!cache.is_fresh(999_999));
        assert!(cache.is_fresh(1_000_000));
        assert!(cache.is_fresh(1_000_000 + 3_600));
        assert!(cache.is_fresh(1_000_000 + 86_399));
        assert!(!cache.is_fresh(1_000_000 + 86_400));
        assert!(!cache.is_fresh(1_000_000 + 86_401));

        let empty_cache = AgyModelsCache {
            fetched_at_epoch_sec: 2_000_000,
            ..Default::default()
        };
        assert!(!empty_cache.is_fresh(2_000_000));
        assert!(!empty_cache.is_fresh(1_999_999));

        assert_eq!(
            cache.resolve_code("Gemini 4 Argon (High)").as_deref(),
            Some("gemini-4-argon-high")
        );
        assert_eq!(
            cache.resolve_code("Claude Opus 5.5 (High)").as_deref(),
            Some("claude-opus-5-5-high")
        );
        assert_eq!(
            cache.resolve_code("Gemini 3.8 Flash (Medium)").as_deref(),
            Some("gemini-3.8-flash-medium")
        );
    }

    #[test]
    fn test_quota_model_selection_across_strategies_and_exclusions() {
        let cache = AgyModelsCache::parse_agy_models_output(SAMPLE_AGY_MODELS, 1_000_000);
        let quota = QuotaPayload::parse_json(SAMPLE_QUOTA_JSON).unwrap();
        let mut excluded = HashSet::new();

        // "best" selects Claude Opus 5.5 (High) -> claude-opus-5-5-high
        assert_eq!(
            quota
                .pick_model(&cache, PickStrategy::Best, &excluded)
                .as_deref(),
            Some("claude-opus-5-5-high")
        );

        // "flash" / "cheapest" selects Gemini 3.8 Flash (Medium) -> gemini-3.8-flash-medium
        assert_eq!(
            quota
                .pick_model(
                    &cache,
                    PickStrategy::from_str_relaxed("cheapest"),
                    &excluded
                )
                .as_deref(),
            Some("gemini-3.8-flash-medium")
        );

        // Excluding claude-opus-5-5-high under "best" falls back to claude-sonnet-5-5-high
        excluded.insert("claude-opus-5-5-high".to_string());
        assert_eq!(
            quota
                .pick_model(&cache, PickStrategy::Best, &excluded)
                .as_deref(),
            Some("claude-sonnet-5-5-high")
        );
    }

    #[test]
    fn test_openai_codex_discrete_invocation() {
        let mut cfg = AgentConfig::default_for_root(PathBuf::from("/repo"));
        cfg.codex_bin = "/opt/my codex/bin/codex".to_string();
        cfg.model_openai = Some("gpt-5-codex".to_string());

        let inv = ProviderInvocation::build(
            ProviderKind::OpenAi,
            &cfg,
            "-p prompt starting with hyphen and spaces",
            None,
        );

        assert_eq!(inv.program, PathBuf::from("/opt/my codex/bin/codex"));
        assert_eq!(
            inv.args,
            vec![
                OsString::from("exec"),
                OsString::from("-s"),
                OsString::from("workspace-write"),
                OsString::from("-m"),
                OsString::from("gpt-5-codex"),
                OsString::from("--"),
                OsString::from("-p prompt starting with hyphen and spaces"),
            ]
        );
    }

    #[test]
    fn test_provider_settings_and_profiles_discrete_args() {
        let mut cfg = AgentConfig::default_for_root(PathBuf::from("/repo"));
        cfg.claude_settings = Some(PathBuf::from("/repo/settings/claude.json"));
        cfg.agy_settings = Some(PathBuf::from("/repo/settings/agy.json"));
        cfg.codex_profile = Some("prod-profile".to_string());

        // Claude gets claude_settings
        let inv_claude = ProviderInvocation::build(ProviderKind::Claude, &cfg, "claude task", None);
        assert!(inv_claude.args.contains(&OsString::from("--settings")));
        assert!(inv_claude
            .args
            .contains(&OsString::from("/repo/settings/claude.json")));
        assert!(!inv_claude
            .args
            .contains(&OsString::from("/repo/settings/agy.json")));
        assert!(!inv_claude.args.contains(&OsString::from("--profile")));

        // Gemini gets agy_settings
        let inv_gemini = ProviderInvocation::build(ProviderKind::Gemini, &cfg, "gemini task", None);
        assert!(inv_gemini.args.contains(&OsString::from("--settings")));
        assert!(inv_gemini
            .args
            .contains(&OsString::from("/repo/settings/agy.json")));
        assert!(!inv_gemini
            .args
            .contains(&OsString::from("/repo/settings/claude.json")));
        assert!(!inv_gemini.args.contains(&OsString::from("--profile")));

        // Codex gets codex_profile
        let inv_codex = ProviderInvocation::build(ProviderKind::OpenAi, &cfg, "codex task", None);
        assert!(inv_codex.args.contains(&OsString::from("--profile")));
        assert!(inv_codex.args.contains(&OsString::from("prod-profile")));
        assert!(!inv_codex.args.contains(&OsString::from("--settings")));
    }

    #[test]
    fn test_provider_settings_and_profile_validation() {
        let temp = tempfile::tempdir().unwrap();
        let valid_file = temp.path().join("settings.json");
        fs::write(&valid_file, "{}").unwrap();
        let missing_file = temp.path().join("absent.json");
        let dir_path = temp.path().join("subdir");
        fs::create_dir(&dir_path).unwrap();

        let mut cfg = AgentConfig::default_for_root(temp.path().to_path_buf());

        // Valid Claude settings
        cfg.claude_settings = Some(valid_file.clone());
        assert!(ProviderInvocation::validate_settings(ProviderKind::Claude, &cfg).is_ok());

        // Missing Claude settings
        cfg.claude_settings = Some(missing_file);
        assert!(ProviderInvocation::validate_settings(ProviderKind::Claude, &cfg).is_err());

        // Directory Claude settings
        cfg.claude_settings = Some(dir_path);
        assert!(ProviderInvocation::validate_settings(ProviderKind::Claude, &cfg).is_err());

        // Valid agy settings
        cfg.agy_settings = Some(valid_file);
        assert!(ProviderInvocation::validate_settings(ProviderKind::Gemini, &cfg).is_ok());

        // Valid Codex profile
        cfg.codex_profile = Some("work-profile".to_string());
        assert!(ProviderInvocation::validate_settings(ProviderKind::OpenAi, &cfg).is_ok());

        // Empty Codex profile
        cfg.codex_profile = Some("   ".to_string());
        assert!(ProviderInvocation::validate_settings(ProviderKind::OpenAi, &cfg).is_err());

        // Codex profile with path separator
        cfg.codex_profile = Some("dir/profile".to_string());
        assert!(ProviderInvocation::validate_settings(ProviderKind::OpenAi, &cfg).is_err());
    }

    #[test]
    fn test_agy_models_cache_atomic_save_and_reload() {
        let temp = tempfile::tempdir().unwrap();
        let cache_path = temp.path().join("sub/models_cache.json");

        let mut cache = AgyModelsCache {
            fetched_at_epoch_sec: 2_000_000,
            ..Default::default()
        };
        cache.label_to_code.insert(
            "gemini 4 argon high".to_string(),
            "gemini-4-argon-high".to_string(),
        );

        assert!(cache.save(&cache_path).is_ok());
        assert!(cache_path.exists());

        // Ensure no leftover temporary files remain in the target directory
        let entries: Vec<_> = fs::read_dir(cache_path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["models_cache.json".to_string()]);

        let loaded = AgyModelsCache::load_if_fresh(&cache_path, 2_000_100).expect("fresh cache");
        assert_eq!(
            loaded
                .label_to_code
                .get("gemini 4 argon high")
                .map(|s| s.as_str()),
            Some("gemini-4-argon-high")
        );
    }

    #[test]
    fn test_agy_models_cache_load_rejects_future_and_expired_timestamps() {
        let temp = tempfile::tempdir().unwrap();
        let cache_path = temp.path().join("models_cache.json");
        let now = 2_000_000;

        for (fetched_at, has_mapping, expected_fresh) in [
            (now + 1, true, false),
            (now, true, true),
            (now - 1, true, true),
            (now - AGY_MODELS_CACHE_TTL_SECS + 1, true, true),
            (now - AGY_MODELS_CACHE_TTL_SECS, true, false),
            (now - AGY_MODELS_CACHE_TTL_SECS - 1, true, false),
            (now, false, false),
            (now + 1, false, false),
        ] {
            let mut cache = AgyModelsCache {
                fetched_at_epoch_sec: fetched_at,
                ..Default::default()
            };
            if has_mapping {
                cache.label_to_code.insert(
                    "gemini 4 argon high".to_string(),
                    "gemini-4-argon-high".to_string(),
                );
            }
            cache.save(&cache_path).unwrap();

            assert_eq!(
                AgyModelsCache::load_if_fresh(&cache_path, now).is_some(),
                expected_fresh,
                "unexpected freshness for fetched_at={fetched_at}, has_mapping={has_mapping}"
            );
        }
    }

    #[test]
    fn test_t287_parse_provider_cli_args_quotes_escapes_and_errors() {
        assert_eq!(
            parse_provider_cli_args("   \t  ").unwrap(),
            Vec::<OsString>::new()
        );

        let parsed = parse_provider_cli_args(
            r#"--effort high --label "strict review" --tag 'no $expand' --path foo\ bar --empty "" -c k="v\"1""#,
        )
        .unwrap();
        let strs: Vec<String> = parsed
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            strs,
            vec![
                "--effort",
                "high",
                "--label",
                "strict review",
                "--tag",
                "no $expand",
                "--path",
                "foo bar",
                "--empty",
                "",
                "-c",
                "k=v\"1",
            ]
        );

        assert!(parse_provider_cli_args(r#"--label "unclosed"#).is_err());
        assert!(parse_provider_cli_args("--label 'unclosed").is_err());
        assert!(parse_provider_cli_args(r#"--trailing \"#).is_err());
        assert!(parse_provider_cli_args("--bad\n--flag").is_err());
        assert!(parse_provider_cli_args("--bad\0flag").is_err());
    }

    #[test]
    fn test_t287_provider_extra_args_placement_and_fallback_isolation() {
        let mut cfg = AgentConfig::default_for_root(PathBuf::from("/repo"));
        cfg.provider_args.insert(
            "claude".to_string(),
            r#"--effort high --system-append "strict mode""#.to_string(),
        );
        cfg.provider_args.insert(
            "openai".to_string(),
            r#"-c model_reasoning_effort="high""#.to_string(),
        );

        let inv_claude = ProviderInvocation::build(ProviderKind::Claude, &cfg, "hello", None);
        let p_idx = inv_claude
            .args
            .iter()
            .position(|a| a == "-p")
            .expect("claude -p");
        let effort_idx = inv_claude
            .args
            .iter()
            .position(|a| a == "--effort")
            .expect("claude --effort");
        assert!(effort_idx < p_idx, "extra args must precede -p prompt");
        assert!(inv_claude.args.contains(&OsString::from("strict mode")));
        assert!(!inv_claude
            .args
            .contains(&OsString::from("model_reasoning_effort=high")));

        let inv_codex = ProviderInvocation::build(ProviderKind::OpenAi, &cfg, "hello", None);
        let sep_idx = inv_codex
            .args
            .iter()
            .position(|a| a == "--")
            .expect("codex --");
        let c_idx = inv_codex
            .args
            .iter()
            .position(|a| a == "-c")
            .expect("codex -c");
        assert!(c_idx < sep_idx, "codex extra args must precede -- prompt");
        assert!(inv_codex
            .args
            .contains(&OsString::from("model_reasoning_effort=high")));
        assert!(!inv_codex.args.contains(&OsString::from("--effort")));

        // Fallback provider without configured args receives zero leakage
        let inv_gemini = ProviderInvocation::build(ProviderKind::Gemini, &cfg, "hello", None);
        assert!(!inv_gemini.args.contains(&OsString::from("--effort")));
        assert!(!inv_gemini
            .args
            .contains(&OsString::from("model_reasoning_effort=high")));
    }

    #[test]
    fn test_wave1_provider_args_rejects_bare_double_dash_and_alias_collisions() {
        assert!(parse_provider_cli_args("--effort high --").is_err());

        let mut conflicting = BTreeMap::new();
        conflicting.insert("openai".to_string(), "-c a=1".to_string());
        conflicting.insert("codex".to_string(), "-c a=2".to_string());
        assert!(validate_provider_args_map(&conflicting).is_err());
    }

    #[test]
    fn test_t290_session_mode_stage_mapping_and_parsing() {
        use crate::model::StageKind;

        assert_eq!(SessionMode::default(), SessionMode::Build);
        assert_eq!(
            SessionMode::from_str_strict("plan-build").unwrap(),
            SessionMode::PlanBuild
        );
        assert_eq!(
            SessionMode::from_str_strict("ISOLATED").unwrap(),
            SessionMode::Isolated
        );
        assert!(SessionMode::from_str_strict("bogus").is_err());

        // `build`: requirement/research/design/implement share Build; verify/review/commit isolated
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Requirement),
            Some(SessionGroup::Build)
        );
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Research),
            Some(SessionGroup::Build)
        );
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Design),
            Some(SessionGroup::Build)
        );
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Implement),
            Some(SessionGroup::Build)
        );
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Verify),
            None
        );
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Review),
            None
        );
        assert_eq!(
            SessionMode::Build.session_group_for_stage(StageKind::Commit),
            None
        );

        // `plan-build`: Plan for req/research/design, Build for implement, isolated gates
        assert_eq!(
            SessionMode::PlanBuild.session_group_for_stage(StageKind::Design),
            Some(SessionGroup::Plan)
        );
        assert_eq!(
            SessionMode::PlanBuild.session_group_for_stage(StageKind::Implement),
            Some(SessionGroup::Build)
        );
        assert_eq!(
            SessionMode::PlanBuild.session_group_for_stage(StageKind::Verify),
            None
        );

        // `isolated`: None everywhere; `single`: Flow everywhere
        assert_eq!(
            SessionMode::Isolated.session_group_for_stage(StageKind::Implement),
            None
        );
        assert_eq!(
            SessionMode::Single.session_group_for_stage(StageKind::Commit),
            Some(SessionGroup::Flow)
        );
    }

    #[test]
    fn test_t290_extract_provider_session_output_and_invocation_builders() {
        // 1. Claude single-object JSON
        let claude_out = extract_provider_session_output(
            r#"{"type":"result","session_id":"sess-claude-01","result":"Implemented feature cleanly."}"#,
        );
        assert_eq!(claude_out.session_id.as_deref(), Some("sess-claude-01"));
        assert_eq!(
            claude_out.display_text.as_deref(),
            Some("Implemented feature cleanly.")
        );

        // 2. Codex JSONL stream
        let codex_out = extract_provider_session_output(
            "{\"type\":\"thread.started\",\"thread_id\":\"thr-codex-99\"}\n\
             {\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Done.\"}}\n",
        );
        assert_eq!(codex_out.session_id.as_deref(), Some("thr-codex-99"));
        assert_eq!(codex_out.display_text.as_deref(), Some("Done."));

        // 3. Reject unsafe IDs (leading dash / whitespace) and degrade plain text cleanly
        assert_eq!(validate_session_id("--evil"), None);
        assert_eq!(validate_session_id("id with spaces"), None);
        let plain = extract_provider_session_output("ordinary non-json output");
        assert_eq!(plain.session_id, None);
        assert_eq!(plain.display_text, None);

        // 4. Invocation builders per provider
        let cfg = AgentConfig::default_for_root(PathBuf::from("/repo"));
        let req_resume = SessionLaunchRequest {
            capture_json: true,
            resume_session_id: Some("sess-42"),
        };

        let claude = ProviderInvocation::build_with_session(
            ProviderKind::Claude,
            &cfg,
            "continue",
            None,
            None,
            Some(&req_resume),
        );
        assert!(claude.args.windows(2).any(|w| w == ["--resume", "sess-42"]));
        assert!(claude
            .args
            .windows(2)
            .any(|w| w == ["--output-format", "json"]));

        let agy = ProviderInvocation::build_with_session(
            ProviderKind::Gemini,
            &cfg,
            "continue",
            None,
            Some("gemini-4-argon-high"),
            Some(&req_resume),
        );
        assert!(agy
            .args
            .windows(2)
            .any(|w| w == ["--conversation", "sess-42"]));
        assert!(agy
            .args
            .windows(2)
            .any(|w| w == ["--output-format", "json"]));

        let codex = ProviderInvocation::build_with_session(
            ProviderKind::OpenAi,
            &cfg,
            "continue",
            None,
            Some("gpt-5"),
            Some(&req_resume),
        );
        assert_eq!(codex.args[0], "exec");
        assert!(codex.args.contains(&OsString::from("resume")));
        assert!(codex.args.contains(&OsString::from("--json")));
        let sep = codex.args.iter().position(|a| a == "--").unwrap();
        assert_eq!(codex.args[sep + 1], "sess-42");
        assert_eq!(codex.args[sep + 2], "continue");

        let qwen = ProviderInvocation::build_with_session(
            ProviderKind::Local,
            &cfg,
            "continue",
            None,
            None,
            Some(&req_resume),
        );
        assert!(qwen.args.windows(2).any(|w| w == ["--resume", "sess-42"]));
        assert!(qwen
            .args
            .windows(2)
            .any(|w| w == ["--output-format", "json"]));
    }

    #[test]
    fn test_t293_extract_finops_tokens_and_cost_across_providers() {
        // 1. Claude single JSON with usage + total_cost_usd + modelUsage
        let claude = extract_provider_session_output(
            r#"{"type":"result","session_id":"s-1","result":"ok","total_cost_usd":0.0425,"usage":{"input_tokens":1200,"output_tokens":450,"cache_read_input_tokens":8000,"cache_creation_input_tokens":500},"modelUsage":{"claude-sonnet-4-5":{"inputTokens":1200,"outputTokens":450}}}"#,
        );
        assert_eq!(claude.usage.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(claude.usage.input_tokens, Some(1200));
        assert_eq!(claude.usage.output_tokens, Some(450));
        assert_eq!(claude.usage.cache_read_tokens, Some(8000));
        assert_eq!(claude.usage.cache_write_tokens, Some(500));
        assert_eq!(claude.usage.resolved_cost_usd(), Some(0.0425));

        // 2. Codex multi-turn JSONL sums turn.completed usage and estimates offline USD
        let codex = extract_provider_session_output(
            "{\"type\":\"thread.started\",\"thread_id\":\"thr-1\",\"model\":\"gpt-5\"}\n\
             {\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1000,\"cached_input_tokens\":400,\"output_tokens\":200}}\n\
             {\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":500,\"cached_input_tokens\":600,\"output_tokens\":300}}\n",
        );
        assert_eq!(codex.session_id.as_deref(), Some("thr-1"));
        assert_eq!(codex.usage.model.as_deref(), Some("gpt-5"));
        assert_eq!(codex.usage.input_tokens, Some(1500));
        assert_eq!(codex.usage.output_tokens, Some(500));
        assert_eq!(codex.usage.cache_read_tokens, Some(1000));
        let est = codex.usage.resolved_cost_usd().expect("gpt-5 estimate");
        assert!(est > 0.0);

        // 3. Claude stream-json uses cumulative `result` event without double counting assistant turns
        let stream = extract_provider_session_output(
            "{\"type\":\"assistant\",\"message\":{\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":500,\"output_tokens\":100}}}\n\
             {\"type\":\"result\",\"session_id\":\"s-2\",\"result\":\"done\",\"total_cost_usd\":0.01,\"usage\":{\"input_tokens\":500,\"output_tokens\":100}}\n",
        );
        assert_eq!(stream.usage.input_tokens, Some(500));
        assert_eq!(stream.usage.output_tokens, Some(100));
        assert_eq!(stream.usage.resolved_cost_usd(), Some(0.01));

        // 4. Local Qwen model reports tokens but None for USD cost
        let qwen = extract_provider_session_output(
            r#"{"session_id":"q-1","model":"qwen/qwen3.8-27b","usage":{"prompt_tokens":300,"completion_tokens":120}}"#,
        );
        assert_eq!(qwen.usage.input_tokens, Some(300));
        assert_eq!(qwen.usage.output_tokens, Some(120));
        assert_eq!(qwen.usage.resolved_cost_usd(), None);
    }
}
