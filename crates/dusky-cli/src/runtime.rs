//! Orchestrator runtime: inbox, provider invocation, and flow stage execution (T349).

use crate::commands::run_telegram_notify;
use crate::commands::ProcessRunnerTelegramTransport;
use crate::runner::{CommandSpec, ProcessRunner};
use dusky_core::claim::{self, ClaimOutcome, EntryPoint, TaskClaim};
use dusky_core::config::AgentConfig;
use dusky_core::error::{OrchestratorError, Result};
use dusky_core::flow::{FlowEngine, StageRunner};
use dusky_core::mcp::McpConfigResolver;
use dusky_core::model::{StageKind, TaskCode, TaskEntry, TaskStatus};
use dusky_core::prompts::PromptBuilder;
use dusky_core::provider::{
    current_epoch_secs, extract_provider_session_output, AgyModelsCache, PickStrategy,
    ProviderInvocation, ProviderKind, ProviderSessionOutput, QuotaPayload, SessionGroup,
    SessionLaunchRequest,
};
use dusky_core::queue::TaskQueue;
use dusky_core::telegram::TelegramConfig;
use dusky_core::traits::{Clock, OutputSink};
use dusky_core::SkillProvisioner;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// State of task completion publication to the authoritative index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexSyncState {
    Pending,
    Done,
}

/// Result of a `process_file` attempt that did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ran,
    SkippedBusy,
    SkippedComplete,
}

fn is_executable_available(program: &Path) -> bool {
    if program.components().count() > 1 || program.is_absolute() {
        return program.is_file();
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

#[derive(Debug, Default)]
struct PendingInbox {
    candidates: Vec<PathBuf>,
    unresolved: usize,
}

pub(crate) const DEFAULT_AGY_MODEL_CACHE_TTL: Duration = Duration::from_secs(600);
const AGY_MODEL_CACHE_TTL_ENV: &str = "DUSKY_AGY_MODEL_CACHE_TTL_SEC";

#[derive(Debug, Clone)]
struct AgyModelCacheEntry {
    model: String,
    strategy: PickStrategy,
    selected_at: std::time::Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AgyCacheLookup {
    Hit(String),
    Expired(String),
    Miss,
}

/// Strictly in-memory per-run cache for live `agy` model selection.
/// Never persisted across separate runs; immediately invalidated on any rate-limit signal.
#[derive(Debug)]
pub(crate) struct AgyModelRunCache {
    ttl: Duration,
    entry: Option<AgyModelCacheEntry>,
    excluded: HashSet<String>,
}

impl AgyModelRunCache {
    pub(crate) fn from_env() -> Self {
        let ttl = std::env::var(AGY_MODEL_CACHE_TTL_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_AGY_MODEL_CACHE_TTL);
        Self::with_ttl(ttl)
    }

    pub(crate) fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            entry: None,
            excluded: HashSet::new(),
        }
    }

    pub(crate) fn lookup(
        &mut self,
        strategy: PickStrategy,
        local_excluded: &HashSet<String>,
        now: std::time::Instant,
    ) -> AgyCacheLookup {
        if self.ttl.is_zero() {
            self.entry = None;
            return AgyCacheLookup::Miss;
        }
        let Some(ref current) = self.entry else {
            return AgyCacheLookup::Miss;
        };
        if current.strategy != strategy {
            return AgyCacheLookup::Miss;
        }
        if self.excluded.contains(&current.model) || local_excluded.contains(&current.model) {
            self.entry = None;
            return AgyCacheLookup::Miss;
        }
        if now.saturating_duration_since(current.selected_at) >= self.ttl {
            let expired_model = current.model.clone();
            self.entry = None;
            return AgyCacheLookup::Expired(expired_model);
        }
        AgyCacheLookup::Hit(current.model.clone())
    }

    pub(crate) fn store(&mut self, strategy: PickStrategy, model: String, now: std::time::Instant) {
        if self.ttl.is_zero() {
            self.entry = None;
            return;
        }
        self.entry = Some(AgyModelCacheEntry {
            model,
            strategy,
            selected_at: now,
        });
    }

    pub(crate) fn invalidate_rate_limited(&mut self, model: &str) {
        self.excluded.insert(model.to_string());
        self.entry = None;
    }

    pub(crate) fn combined_excluded(&self, local_excluded: &HashSet<String>) -> HashSet<String> {
        let mut combined = self.excluded.clone();
        combined.extend(local_excluded.iter().cloned());
        combined
    }
}

pub(crate) struct OrchestratorRuntime<'a> {
    pub(crate) sink: &'a dyn OutputSink,
    pub(crate) clock: &'a dyn Clock,
    pub(crate) config: AgentConfig,
    pub(crate) primary_provider: ProviderKind,
    pub(crate) fallback_provider: Option<ProviderKind>,
    pub(crate) mcp_file: Option<PathBuf>,
    pub(crate) transcript: std::sync::Mutex<Option<dusky_core::PhaseTranscript>>,
    pub(crate) runtime_initialized: std::sync::atomic::AtomicBool,
    pub(crate) flow_sessions:
        std::sync::Mutex<HashMap<(PathBuf, SessionGroup, ProviderKind), String>>,
    pub(crate) agy_model_cache: std::sync::Mutex<AgyModelRunCache>,
}

impl<'a> OrchestratorRuntime<'a> {
    fn lookup_flow_session(
        &self,
        work_dir: &Path,
        group: SessionGroup,
        provider: ProviderKind,
    ) -> Option<String> {
        self.flow_sessions
            .lock()
            .ok()
            .and_then(|map| map.get(&(work_dir.to_path_buf(), group, provider)).cloned())
    }

    fn store_flow_session(
        &self,
        work_dir: &Path,
        group: SessionGroup,
        provider: ProviderKind,
        session_id: String,
    ) {
        if let Ok(mut map) = self.flow_sessions.lock() {
            map.insert((work_dir.to_path_buf(), group, provider), session_id);
        }
    }

    fn clear_flow_session(&self, work_dir: &Path, group: SessionGroup, provider: ProviderKind) {
        if let Ok(mut map) = self.flow_sessions.lock() {
            map.remove(&(work_dir.to_path_buf(), group, provider));
        }
    }
    fn with_transcript(&self, f: impl FnOnce(&mut dusky_core::PhaseTranscript)) {
        if let Ok(mut guard) = self.transcript.lock() {
            if let Some(t) = guard.as_mut() {
                f(t);
            }
        }
    }

    fn init_mcp(&self) -> Result<()> {
        self.init_mcp_for_provider(self.primary_provider, true)
    }

    fn init_mcp_for_provider(&self, provider: ProviderKind, announce: bool) -> Result<()> {
        let Some(ref mcp_path) = self.mcp_file else {
            return Ok(());
        };
        let display_rel = if mcp_path == &self.config.repo_root.join(".mcp.json") {
            ".mcp.json".to_string()
        } else {
            mcp_path.display().to_string()
        };

        match provider {
            ProviderKind::Gemini | ProviderKind::Local => {
                McpConfigResolver::prepare_provider_settings_filtered(
                    &self.config.repo_root,
                    provider,
                    mcp_path,
                    false,
                )?;
                if announce {
                    self.sink.write_line(&format!("mcp: {}", display_rel));
                }
            }
            ProviderKind::OpenAi => {
                if announce {
                    self.sink.write_line(&format!(
                        "mcp: {} detected; openai/codex uses ~/.codex/config.toml (codex mcp) rather than --mcp-config",
                        display_rel
                    ));
                }
            }
            ProviderKind::Claude | ProviderKind::Cursor => {
                if announce {
                    self.sink.write_line(&format!("mcp: {}", display_rel));
                }
            }
        }
        Ok(())
    }

    fn provision_skills(&self) -> Result<()> {
        let home_dir = std::env::var_os("HOME").map(PathBuf::from);
        let provisioned = SkillProvisioner::provision_missing_skills(
            &self.config.repo_root,
            home_dir.as_deref(),
            self.primary_provider,
        )?;
        if !provisioned.is_empty() {
            self.sink.write_line(&format!(
                "provisioned missing pipeline skills for {}: {}",
                self.primary_provider.canonical_name(),
                provisioned.join(", ")
            ));
        }

        if let Some(fb) = self.fallback_provider {
            if fb != self.primary_provider {
                let fb_provisioned = SkillProvisioner::provision_missing_skills(
                    &self.config.repo_root,
                    home_dir.as_deref(),
                    fb,
                )?;
                if !fb_provisioned.is_empty() {
                    self.sink.write_line(&format!(
                        "provisioned missing pipeline skills for fallback {}: {}",
                        fb.canonical_name(),
                        fb_provisioned.join(", ")
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn init_runtime_environment(&self) -> Result<()> {
        if self
            .runtime_initialized
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
        self.init_mcp()?;
        self.provision_skills()?;
        self.runtime_initialized
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    fn extract_response_excerpt(work_dir: &Path, max_len: usize) -> Option<String> {
        let response_path = work_dir.join("response.txt");
        let content = fs::read_to_string(&response_path).ok()?;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lines: Vec<&str> = trimmed.lines().collect();
        let start_idx = lines.len().saturating_sub(20);
        let tail = lines[start_idx..].join("\n");
        let mut excerpt = tail.trim().to_string();
        if max_len > 20 && excerpt.chars().count() > max_len {
            let truncated: String = excerpt.chars().take(max_len.saturating_sub(15)).collect();
            excerpt = format!("{}... [truncated]", truncated);
        }
        Some(excerpt)
    }

    fn run_hook(
        &self,
        hook: Option<&Path>,
        phase: &str,
        subject: &str,
        detail: &str,
        work_dir: Option<&Path>,
    ) {
        let max_len = TelegramConfig::from_env()
            .map(|c| c.max_message_len)
            .unwrap_or(3000);

        let (label, body) = if phase == "pre" {
            if detail == "pipeline" {
                ("started", format!("{} (pipeline)", subject))
            } else {
                ("started", subject.to_string())
            }
        } else {
            let status_label = match detail {
                "done" | "single-shot" | "ephemeral" => "done",
                "failed" => "error",
                "deferred" => "warn",
                _ => "info",
            };
            let body_str = match detail {
                "done" | "single-shot" => subject.to_string(),
                "ephemeral" => format!("{} (default task)", subject),
                "failed" => subject.to_string(),
                "deferred" => format!("{} (deferred)", subject),
                other => format!("{} ({})", subject, other),
            };

            let compound = if let Some(wd) = work_dir {
                if let Some(excerpt) = Self::extract_response_excerpt(wd, max_len) {
                    format!("{}\n---\n{}", body_str, excerpt)
                } else {
                    body_str
                }
            } else {
                body_str
            };

            (status_label, compound)
        };

        if let Some(hook_path) = hook {
            let hook_str = hook_path.to_string_lossy();
            if hook_str == "telegram" || hook_str == "native" {
                let _ = run_telegram_notify(
                    &ProcessRunnerTelegramTransport,
                    label,
                    &[body],
                    None,
                    None,
                    Some(&self.config.domain),
                    self.sink,
                );
                return;
            }

            let resolved = if hook_path.is_absolute() {
                hook_path.to_path_buf()
            } else {
                self.config.repo_root.join(hook_path)
            };

            if resolved.is_file() {
                self.sink
                    .write_line(&format!("[hook:{}] {}", phase, resolved.display()));
                let mut spec = CommandSpec::new(resolved);
                spec.arg(label)
                    .arg(body)
                    .cwd(&self.config.repo_root)
                    .env("DOMAIN", &self.config.domain);
                let _ = ProcessRunner::run(&spec);
                return;
            }
        }

        if TelegramConfig::from_env().is_some() {
            let _ = run_telegram_notify(
                &ProcessRunnerTelegramTransport,
                label,
                &[body],
                None,
                None,
                Some(&self.config.domain),
                self.sink,
            );
        }
    }

    fn append_response_log(
        work_dir: &Path,
        label: &str,
        stdout: &[u8],
        stderr: &[u8],
        exit_code: i32,
        stdout_discarded_bytes: u64,
        stderr_discarded_bytes: u64,
    ) {
        let _ = fs::create_dir_all(work_dir);
        let response_path = work_dir.join("response.txt");
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(response_path)
        {
            let _ = writeln!(f, "\n--- {} ---", label);
            if !stdout.is_empty() {
                let _ = f.write_all(stdout);
            }
            if stdout_discarded_bytes > 0 {
                let _ = writeln!(
                    f,
                    "\n[stdout capture truncated: {} bytes discarded]",
                    stdout_discarded_bytes
                );
            }
            if !stderr.is_empty() || stderr_discarded_bytes > 0 {
                let _ = writeln!(f, "\n--- stderr ---");
                if !stderr.is_empty() {
                    let _ = f.write_all(stderr);
                }
                if stderr_discarded_bytes > 0 {
                    let _ = writeln!(
                        f,
                        "\n[stderr capture truncated: {} bytes discarded]",
                        stderr_discarded_bytes
                    );
                }
            }
            if exit_code != 0 {
                let _ = writeln!(f, "\n(exit {})", exit_code);
            }
        }
    }

    fn agy_models_cache_path(&self) -> PathBuf {
        self.config
            .active_dir
            .join(".done")
            .join(".agy_models_cache.json")
    }

    fn load_or_refresh_agy_models_cache(&self) -> AgyModelsCache {
        let now = current_epoch_secs();
        let cache_path = self.agy_models_cache_path();
        if let Some(fresh) = AgyModelsCache::load_if_fresh(&cache_path, now) {
            return fresh;
        }

        let bin_path = Path::new(&self.config.gemini_bin);
        if is_executable_available(bin_path) {
            let mut spec = CommandSpec::new(bin_path);
            spec.arg("models").timeout(Duration::from_secs(15));
            if let Ok(output) = ProcessRunner::run(&spec) {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let cache = AgyModelsCache::parse_agy_models_output(&combined, now);
                if !cache.label_to_code.is_empty() {
                    let _ = cache.save(&cache_path);
                    return cache;
                }
            }
        }

        AgyModelsCache::default()
    }

    fn pick_live_agy_model(
        &self,
        label: &str,
        strategy: PickStrategy,
        excluded: &HashSet<String>,
    ) -> Option<String> {
        let fallback_choice = || {
            let fallback = strategy.fallback_gemini_model();
            if excluded.contains(fallback) {
                None
            } else {
                Some(fallback.to_string())
            }
        };

        let usage_path = self.config.resolve_antigravity_usage_path();
        if !is_executable_available(&usage_path) {
            return fallback_choice();
        }

        let mut spec = CommandSpec::new(&usage_path);
        spec.args(["quota", "--json"])
            .timeout(Duration::from_secs(5));
        let output = match ProcessRunner::run(&spec) {
            Ok(out) => out,
            Err(err) => {
                self.sink.write_err(&format!(
                    "[{}] failed to execute {} quota: {} — falling back to default model",
                    label,
                    usage_path.display(),
                    err
                ));
                return fallback_choice();
            }
        };

        if !output.status.success() || output.stdout.is_empty() {
            let err_detail = String::from_utf8_lossy(&output.stderr);
            let trunc_note = if output.stderr_truncated() {
                format!(
                    " [stderr capture truncated: {} bytes discarded]",
                    output.stderr_discarded_bytes
                )
            } else {
                String::new()
            };
            self.sink.write_err(&format!(
                "[{}] {} quota exited with status {} ({}{}) — falling back to default model",
                label,
                usage_path.display(),
                output.status.code().unwrap_or(-1),
                err_detail.trim(),
                trunc_note
            ));
            return fallback_choice();
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let quota = match QuotaPayload::parse_json(&stdout) {
            Ok(q) => q,
            Err(err) => {
                let trunc_note = if output.stdout_truncated() {
                    format!(
                        " (stdout capture truncated: {} bytes discarded)",
                        output.stdout_discarded_bytes
                    )
                } else {
                    String::new()
                };
                self.sink.write_err(&format!(
                    "[{}] failed to parse {} quota output: {}{} — falling back to default model",
                    label,
                    usage_path.display(),
                    err,
                    trunc_note
                ));
                return fallback_choice();
            }
        };

        let models_cache = self.load_or_refresh_agy_models_cache();
        quota.pick_model(&models_cache, strategy, excluded)
    }

    fn select_agy_model(
        &self,
        label: &str,
        strategy: PickStrategy,
        local_excluded: &HashSet<String>,
    ) -> Option<String> {
        let now = std::time::Instant::now();
        let (lookup, effective_excluded) = {
            let mut cache = self
                .agy_model_cache
                .lock()
                .expect("agy_model_cache mutex poisoned");
            let res = cache.lookup(strategy, local_excluded, now);
            let combined = cache.combined_excluded(local_excluded);
            (res, combined)
        };

        match lookup {
            AgyCacheLookup::Hit(model) => {
                self.sink.write_line(&format!(
                    "[{}] model cached [{}]: {} (reusing per-run selection; skipping quota probe)",
                    label,
                    strategy.as_str(),
                    model
                ));
                return Some(model);
            }
            AgyCacheLookup::Expired(old_model) => {
                self.sink.write_line(&format!(
                    "[{}] cached agy model ({}) TTL expired — re-probing live quota",
                    label, old_model
                ));
            }
            AgyCacheLookup::Miss => {}
        }

        let picked = self.pick_live_agy_model(label, strategy, &effective_excluded)?;
        if let Ok(mut cache) = self.agy_model_cache.lock() {
            cache.store(strategy, picked.clone(), std::time::Instant::now());
        }
        self.sink.write_line(&format!(
            "[{}] model auto-picked [{}]: {}",
            label,
            strategy.as_str(),
            picked
        ));
        Some(picked)
    }

    fn invalidate_agy_model_cache(&self, exhausted_model: &str) {
        if let Ok(mut cache) = self.agy_model_cache.lock() {
            cache.invalidate_rate_limited(exhausted_model);
        }
    }

    #[cfg(test)]
    pub(crate) fn execute_invocation(
        &self,
        inv: &ProviderInvocation,
        label: &str,
        work_dir: &Path,
    ) -> Result<(bool, String)> {
        let (ok, combined, _) =
            self.execute_invocation_with_session(inv, label, work_dir, false)?;
        Ok((ok, combined))
    }

    pub(crate) fn execute_invocation_with_session(
        &self,
        inv: &ProviderInvocation,
        label: &str,
        work_dir: &Path,
        parse_session_json: bool,
    ) -> Result<(bool, String, ProviderSessionOutput)> {
        self.sink
            .write_line(&format!("[{}] {}", label, inv.display_label));

        let mut spec = CommandSpec::new(&inv.program);
        spec.args(inv.args.clone())
            .cwd(&self.config.repo_root)
            .env("AGENT_WORK_DIR", work_dir.as_os_str());

        if let Some(timeout_sec) = self.config.provider_timeout_sec {
            if timeout_sec > 0 {
                spec.timeout(Duration::from_secs(timeout_sec));
            }
        }

        let output = match ProcessRunner::run(&spec) {
            Ok(output) => output,
            Err(OrchestratorError::Timeout { program, timeout }) => {
                let msg = format!(
                    "[{}] provider {} ({}) timed out after {:?}",
                    label,
                    inv.display_label,
                    program.display(),
                    timeout
                );
                self.sink.write_err(&msg);
                self.with_transcript(|t| t.record_unavailable_attempt(&inv.display_label, &msg));
                Self::append_response_log(work_dir, label, b"", msg.as_bytes(), 124, 0, 0);
                return Err(OrchestratorError::Timeout { program, timeout });
            }
            Err(e) => {
                let msg = format!("[{}] {}", label, e);
                self.sink.write_err(&msg);
                self.with_transcript(|t| t.record_unavailable_attempt(&inv.display_label, &msg));
                Self::append_response_log(work_dir, label, b"", msg.as_bytes(), 1, 0, 0);
                return Err(e);
            }
        };
        let exit_code = output.status.code().unwrap_or(1);

        let out_str = String::from_utf8_lossy(&output.stdout);
        let err_str = String::from_utf8_lossy(&output.stderr);
        let parsed_session = if parse_session_json {
            extract_provider_session_output(&out_str)
        } else {
            ProviderSessionOutput::default()
        };
        if !parsed_session.usage.is_empty() || parsed_session.usage.model.is_some() {
            let mut usage = parsed_session.usage.clone();
            if usage.model.is_none() {
                usage.model = Some(inv.display_label.clone());
            }
            self.with_transcript(|t| t.record_token_usage(&usage));
            let cost_part = usage
                .resolved_cost_usd()
                .map(|c| format!(" cost=${:.4}", c))
                .unwrap_or_default();
            self.sink.write_line(&format!(
                "[{}] finops: in={} out={} cache_read={} cache_write={}{}",
                label,
                usage.input_tokens.unwrap_or(0),
                usage.output_tokens.unwrap_or(0),
                usage.cache_read_tokens.unwrap_or(0),
                usage.cache_write_tokens.unwrap_or(0),
                cost_part
            ));
        }

        let rendered_out = parsed_session
            .display_text
            .as_deref()
            .unwrap_or(out_str.as_ref());

        if !rendered_out.trim().is_empty() {
            self.sink.write_line(rendered_out.trim_end());
        }
        if output.stdout_truncated() {
            self.sink.write_err(&format!(
                "[{}] stdout capture truncated ({} bytes discarded)",
                label, output.stdout_discarded_bytes
            ));
        }
        if !err_str.trim().is_empty() {
            self.sink.write_err(err_str.trim_end());
        }
        if output.stderr_truncated() {
            self.sink.write_err(&format!(
                "[{}] stderr capture truncated ({} bytes discarded)",
                label, output.stderr_discarded_bytes
            ));
        }

        let transcript_stdout = parsed_session
            .display_text
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::as_bytes)
            .unwrap_or(&output.stdout);
        self.with_transcript(|t| {
            t.record_attempt_with_truncation(
                &inv.display_label,
                transcript_stdout,
                &output.stderr,
                exit_code,
                output.stdout_discarded_bytes,
                output.stderr_discarded_bytes,
            )
        });
        Self::append_response_log(
            work_dir,
            label,
            transcript_stdout,
            &output.stderr,
            exit_code,
            output.stdout_discarded_bytes,
            output.stderr_discarded_bytes,
        );

        let combined = format!("{}\n{}", out_str, err_str);
        let ok =
            output.status.success() && !ProviderInvocation::has_hidden_provider_error(&combined);
        Ok((ok, combined, parsed_session))
    }

    fn run_provider_once_for_stage(
        &self,
        stage: Option<StageKind>,
        provider: ProviderKind,
        label: &str,
        prompt: &str,
        work_dir: &Path,
    ) -> Result<()> {
        if let Err(e) = ProviderInvocation::validate_settings(provider, &self.config) {
            let msg = format!("[{}] {}", label, e);
            self.sink.write_err(&msg);
            return Err(e);
        }

        let is_ui_task = stage.is_some_and(|_| {
            fs::read_to_string(work_dir.join("requirement-spec.md"))
                .map(|content| McpConfigResolver::is_ui_task(&content))
                .unwrap_or(false)
        });
        let mcp_all_phases = self.config.mcp_all_phases;
        let stage_mcp_guard = match (stage, self.mcp_file.as_deref()) {
            (Some(stage_kind), Some(mcp_path)) => {
                let cfg = McpConfigResolver::prepare_stage_mcp_file_with_policy(
                    mcp_path,
                    stage_kind,
                    is_ui_task,
                    mcp_all_phases,
                )?;
                if cfg.all_mcp_disabled() {
                    self.sink.write_line(&format!(
                        "[{}] MCP disabled for {} stage (smart per-stage policy; use --mcp-all-phases to opt in)",
                        label,
                        stage_kind.as_str()
                    ));
                } else if cfg.playwright_excluded() {
                    self.sink.write_line(&format!(
                        "[{}] excluding Playwright MCP for {} stage",
                        label,
                        stage_kind.as_str()
                    ));
                } else if McpConfigResolver::should_attach_playwright_mcp(stage_kind, is_ui_task)
                    && McpConfigResolver::file_has_playwright_mcp(mcp_path)
                {
                    self.sink.write_line(&format!(
                        "[{}] attaching Playwright MCP on demand (UI {} stage)",
                        label,
                        stage_kind.as_str()
                    ));
                }
                Some(cfg)
            }
            _ => None,
        };
        let effective_mcp_path: Option<&Path> = match stage_mcp_guard.as_ref() {
            Some(cfg) => cfg.path(),
            None => self.mcp_file.as_deref(),
        };

        let capture_flow_json = stage.is_some();
        let session_group = stage.and_then(|s| self.config.session_mode.session_group_for_stage(s));
        let mut active_resume_id =
            session_group.and_then(|g| self.lookup_flow_session(work_dir, g, provider));
        if let Some(group) = session_group {
            match active_resume_id.as_deref() {
                Some(id) => self.sink.write_line(&format!(
                    "[{}] session [mode={}, group={}]: resuming {}",
                    label,
                    self.config.session_mode.as_str(),
                    group.as_str(),
                    id
                )),
                None => self.sink.write_line(&format!(
                    "[{}] session [mode={}, group={}]: starting new session",
                    label,
                    self.config.session_mode.as_str(),
                    group.as_str()
                )),
            }
        }

        if provider == ProviderKind::Gemini {
            let isolated_gemini_settings = match stage {
                Some(stage_kind)
                    if McpConfigResolver::stage_mcp_mode(
                        stage_kind,
                        is_ui_task,
                        mcp_all_phases,
                    ) == dusky_core::StageMcpMode::None =>
                {
                    let base = self.config.agy_settings.clone().or_else(|| {
                        McpConfigResolver::target_settings_path(
                            &self.config.repo_root,
                            ProviderKind::Gemini,
                        )
                    });
                    match base.as_deref() {
                        Some(path) => McpConfigResolver::strip_all_mcp_from_settings_file(path)?,
                        None => None,
                    }
                }
                Some(stage_kind) => {
                    let include_playwright =
                        McpConfigResolver::should_attach_playwright_mcp(stage_kind, is_ui_task);
                    match self.mcp_file.as_deref() {
                        Some(mcp_path) => {
                            let base = self.config.agy_settings.clone().or_else(|| {
                                McpConfigResolver::target_settings_path(
                                    &self.config.repo_root,
                                    ProviderKind::Gemini,
                                )
                            });
                            if include_playwright || self.config.agy_settings.is_some() {
                                McpConfigResolver::prepare_isolated_stage_settings(
                                    base.as_deref(),
                                    mcp_path,
                                    include_playwright,
                                )?
                            } else {
                                None
                            }
                        }
                        None if !include_playwright => match self.config.agy_settings.as_deref() {
                            Some(custom) => {
                                McpConfigResolver::strip_playwright_from_settings_file(custom)?
                            }
                            None => None,
                        },
                        None => None,
                    }
                }
                None => None,
            };
            let mut effective_config_storage;
            let effective_config = if let Some(ref iso) = isolated_gemini_settings {
                effective_config_storage = self.config.clone();
                effective_config_storage.agy_settings = Some(iso.path().to_path_buf());
                &effective_config_storage
            } else {
                &self.config
            };
            ProviderInvocation::validate_settings(ProviderKind::Gemini, effective_config)?;

            let bin_path = Path::new(&effective_config.gemini_bin);
            if !is_executable_available(bin_path) {
                let msg = format!(
                    "[{}] {} CLI not found ({})",
                    label,
                    effective_config.gemini_bin,
                    bin_path.display()
                );
                self.sink.write_err(&msg);
                return Err(OrchestratorError::StageFailed(msg));
            }

            let strategy = PickStrategy::from_str_relaxed(&effective_config.pick_strategy);
            let mut excluded = HashSet::new();

            if let Some(explicit_model) = effective_config.model_for_provider(ProviderKind::Gemini)
            {
                let session_req = capture_flow_json.then_some(SessionLaunchRequest {
                    capture_json: true,
                    resume_session_id: active_resume_id.as_deref(),
                });
                let inv = ProviderInvocation::build_with_session(
                    ProviderKind::Gemini,
                    effective_config,
                    prompt,
                    effective_mcp_path,
                    Some(explicit_model),
                    session_req.as_ref(),
                );
                let (mut ok, mut combined, mut parsed) =
                    self.execute_invocation_with_session(&inv, label, work_dir, capture_flow_json)?;
                if !ok
                    && active_resume_id.is_some()
                    && !ProviderInvocation::is_rate_limited(&combined)
                {
                    if let Some(group) = session_group {
                        self.clear_flow_session(work_dir, group, ProviderKind::Gemini);
                    }
                    self.sink.write_line(&format!(
                        "[{}] resumed session failed — retrying once with a fresh session",
                        label
                    ));
                    let fresh_req = SessionLaunchRequest {
                        capture_json: true,
                        resume_session_id: None,
                    };
                    let retry_inv = ProviderInvocation::build_with_session(
                        ProviderKind::Gemini,
                        effective_config,
                        prompt,
                        effective_mcp_path,
                        Some(explicit_model),
                        Some(&fresh_req),
                    );
                    let (r_ok, r_combined, r_parsed) =
                        self.execute_invocation_with_session(&retry_inv, label, work_dir, true)?;
                    ok = r_ok;
                    combined = r_combined;
                    parsed = r_parsed;
                }
                if ok {
                    if let (Some(group), Some(new_id)) = (session_group, parsed.session_id) {
                        self.store_flow_session(
                            work_dir,
                            group,
                            ProviderKind::Gemini,
                            new_id.clone(),
                        );
                        self.sink.write_line(&format!(
                            "[{}] captured session id for group '{}': {}",
                            label,
                            group.as_str(),
                            new_id
                        ));
                    }
                    return Ok(());
                }
                self.sink.write_err(&format!(
                    "[{}] {} failed with model {}",
                    label, effective_config.gemini_bin, explicit_model
                ));
                if ProviderInvocation::is_rate_limited(&combined) {
                    self.invalidate_agy_model_cache(explicit_model);
                    if let Some(group) = session_group {
                        self.clear_flow_session(work_dir, group, ProviderKind::Gemini);
                    }
                    active_resume_id = None;
                    self.sink.write_line(&format!(
                        "[{}] {} ({}) rate limited / unavailable — evicted cache and re-probing live quota",
                        label, effective_config.gemini_bin, explicit_model
                    ));
                    excluded.insert(explicit_model.to_string());
                } else {
                    return Err(OrchestratorError::StageFailed(format!(
                        "[{}] {} failed",
                        label,
                        provider.canonical_name()
                    )));
                }
            }

            loop {
                let Some(picked_model) = self.select_agy_model(label, strategy, &excluded) else {
                    let msg = format!(
                        "[{}] no remaining live models available for {}",
                        label, effective_config.gemini_bin
                    );
                    self.sink.write_err(&msg);
                    return Err(OrchestratorError::StageFailed(msg));
                };

                let session_req = capture_flow_json.then_some(SessionLaunchRequest {
                    capture_json: true,
                    resume_session_id: active_resume_id.as_deref(),
                });
                let inv = ProviderInvocation::build_with_session(
                    ProviderKind::Gemini,
                    effective_config,
                    prompt,
                    effective_mcp_path,
                    Some(&picked_model),
                    session_req.as_ref(),
                );
                let (mut ok, mut combined, mut parsed) =
                    self.execute_invocation_with_session(&inv, label, work_dir, capture_flow_json)?;
                if !ok
                    && active_resume_id.is_some()
                    && !ProviderInvocation::is_rate_limited(&combined)
                {
                    if let Some(group) = session_group {
                        self.clear_flow_session(work_dir, group, ProviderKind::Gemini);
                    }
                    self.sink.write_line(&format!(
                        "[{}] resumed session failed — retrying once with a fresh session",
                        label
                    ));
                    let fresh_req = SessionLaunchRequest {
                        capture_json: true,
                        resume_session_id: None,
                    };
                    let retry_inv = ProviderInvocation::build_with_session(
                        ProviderKind::Gemini,
                        effective_config,
                        prompt,
                        effective_mcp_path,
                        Some(&picked_model),
                        Some(&fresh_req),
                    );
                    let (r_ok, r_combined, r_parsed) =
                        self.execute_invocation_with_session(&retry_inv, label, work_dir, true)?;
                    ok = r_ok;
                    combined = r_combined;
                    parsed = r_parsed;
                }
                if ok {
                    if let (Some(group), Some(new_id)) = (session_group, parsed.session_id) {
                        self.store_flow_session(
                            work_dir,
                            group,
                            ProviderKind::Gemini,
                            new_id.clone(),
                        );
                        self.sink.write_line(&format!(
                            "[{}] captured session id for group '{}': {}",
                            label,
                            group.as_str(),
                            new_id
                        ));
                    }
                    return Ok(());
                }
                self.sink.write_err(&format!(
                    "[{}] {} failed with model {}",
                    label, effective_config.gemini_bin, picked_model
                ));
                if ProviderInvocation::is_rate_limited(&combined) {
                    self.invalidate_agy_model_cache(&picked_model);
                    if let Some(group) = session_group {
                        self.clear_flow_session(work_dir, group, ProviderKind::Gemini);
                    }
                    active_resume_id = None;
                    self.sink.write_line(&format!(
                        "[{}] model {} rate limited / exhausted — evicted cache and re-probing live quota",
                        label, picked_model
                    ));
                    excluded.insert(picked_model);
                } else {
                    return Err(OrchestratorError::StageFailed(format!(
                        "[{}] {} failed",
                        label,
                        provider.canonical_name()
                    )));
                }
            }
        }

        // For `Local` (qwen), MCP servers are read from `.qwen/settings.json`; temporarily
        // attach Playwright for UI research/verify stages and restore the filtered workspace file
        // on drop so non-UI stages remain Playwright-free.
        struct LocalWorkspaceMcpGuard {
            repo_root: PathBuf,
            mcp_path: PathBuf,
        }
        impl Drop for LocalWorkspaceMcpGuard {
            fn drop(&mut self) {
                let _ = McpConfigResolver::prepare_provider_settings_filtered(
                    &self.repo_root,
                    ProviderKind::Local,
                    &self.mcp_path,
                    false,
                );
            }
        }
        let _local_mcp_guard = match (provider, stage, self.mcp_file.as_deref()) {
            (ProviderKind::Local, Some(stage_kind), Some(mcp_path)) => {
                let mode =
                    McpConfigResolver::stage_mcp_mode(stage_kind, is_ui_task, mcp_all_phases);
                if mode == dusky_core::StageMcpMode::None {
                    if McpConfigResolver::clear_provider_mcp_servers(
                        &self.config.repo_root,
                        ProviderKind::Local,
                    )? {
                        Some(LocalWorkspaceMcpGuard {
                            repo_root: self.config.repo_root.clone(),
                            mcp_path: mcp_path.to_path_buf(),
                        })
                    } else {
                        None
                    }
                } else if mode == dusky_core::StageMcpMode::All
                    && McpConfigResolver::file_has_playwright_mcp(mcp_path)
                {
                    McpConfigResolver::prepare_provider_settings_filtered(
                        &self.config.repo_root,
                        ProviderKind::Local,
                        mcp_path,
                        true,
                    )?;
                    Some(LocalWorkspaceMcpGuard {
                        repo_root: self.config.repo_root.clone(),
                        mcp_path: mcp_path.to_path_buf(),
                    })
                } else {
                    None
                }
            }
            _ => None,
        };

        ProviderInvocation::validate_settings(provider, &self.config)?;
        let session_req = capture_flow_json.then_some(SessionLaunchRequest {
            capture_json: true,
            resume_session_id: active_resume_id.as_deref(),
        });
        let inv = ProviderInvocation::build_with_session(
            provider,
            &self.config,
            prompt,
            effective_mcp_path,
            None,
            session_req.as_ref(),
        );

        if !is_executable_available(&inv.program) {
            let msg = format!(
                "[{}] {} CLI not found ({})",
                label,
                provider.canonical_name(),
                inv.program.display()
            );
            self.sink.write_err(&msg);
            return Err(OrchestratorError::StageFailed(msg));
        }

        let (mut ok, combined, mut parsed) =
            self.execute_invocation_with_session(&inv, label, work_dir, capture_flow_json)?;
        if !ok && active_resume_id.is_some() && !ProviderInvocation::is_rate_limited(&combined) {
            if let Some(group) = session_group {
                self.clear_flow_session(work_dir, group, provider);
            }
            self.sink.write_line(&format!(
                "[{}] resumed session failed — retrying once with a fresh session",
                label
            ));
            let fresh_req = SessionLaunchRequest {
                capture_json: true,
                resume_session_id: None,
            };
            let retry_inv = ProviderInvocation::build_with_session(
                provider,
                &self.config,
                prompt,
                effective_mcp_path,
                None,
                Some(&fresh_req),
            );
            let (r_ok, _, r_parsed) =
                self.execute_invocation_with_session(&retry_inv, label, work_dir, true)?;
            ok = r_ok;
            parsed = r_parsed;
        }
        if !ok {
            let fail_msg = format!("[{}] {} failed", label, provider.canonical_name());
            self.sink.write_err(&fail_msg);
            return Err(OrchestratorError::StageFailed(fail_msg));
        }
        if let (Some(group), Some(new_id)) = (session_group, parsed.session_id) {
            self.store_flow_session(work_dir, group, provider, new_id.clone());
            self.sink.write_line(&format!(
                "[{}] captured session id for group '{}': {}",
                label,
                group.as_str(),
                new_id
            ));
        }

        Ok(())
    }

    fn run_with_fallback(&self, label: &str, prompt: &str, work_dir: &Path) -> Result<()> {
        self.run_with_fallback_for_stage(None, label, prompt, work_dir)
    }

    fn run_with_fallback_for_stage(
        &self,
        stage: Option<StageKind>,
        label: &str,
        prompt: &str,
        work_dir: &Path,
    ) -> Result<()> {
        match self.run_provider_once_for_stage(
            stage,
            self.primary_provider,
            label,
            prompt,
            work_dir,
        ) {
            Ok(()) => return Ok(()),
            Err(err @ OrchestratorError::TaskInputInvalid { .. }) => return Err(err),
            Err(_) => {}
        }

        if let Some(fb) = self.fallback_provider {
            if fb != self.primary_provider {
                self.sink.write_line(&format!(
                    "[{}] primary provider ({}) failed — cascading to fallback ({})",
                    label,
                    self.primary_provider.canonical_name(),
                    fb.canonical_name()
                ));
                if fb == ProviderKind::OpenAi && self.mcp_file.is_some() {
                    self.sink.write_line(
                        "mcp: openai/codex uses ~/.codex/config.toml (codex mcp) rather than --mcp-config",
                    );
                } else {
                    self.init_mcp_for_provider(fb, false)?;
                }
                return self.run_provider_once_for_stage(stage, fb, label, prompt, work_dir);
            }
        }

        Err(OrchestratorError::StageFailed(format!(
            "provider execution failed for {}",
            label
        )))
    }

    fn task_base_from_file(file: &Path) -> String {
        if file.file_name().and_then(|s| s.to_str()) == Some("requirement-spec.md") {
            if let Some(parent) = file.parent().and_then(|p| p.file_name()) {
                return parent.to_string_lossy().to_string();
            }
        }
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "task".to_string());
        stem.strip_suffix(".done").unwrap_or(&stem).to_string()
    }

    fn path_identity_hash(path: &Path) -> String {
        let s = path.to_string_lossy();
        let mut hash: u64 = 0xcbf29ce484222325;
        for &b in s.as_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        format!("{:08x}", (hash ^ (hash >> 32)) as u32)
    }

    fn task_work_dir(&self, file: &Path) -> PathBuf {
        if file.file_name().and_then(|s| s.to_str()) == Some("requirement-spec.md") {
            if let Some(parent) = file.parent() {
                return parent.to_path_buf();
            }
        }
        if file.file_name().and_then(|s| s.to_str()) == Some("default-task.md")
            || file == self.config.default_task_file
        {
            return self.config.active_dir.join(".done").join("default-task");
        }
        let base = Self::task_base_from_file(file);

        // Files directly within active_dir (such as _adhoc.md or loose inbox files)
        // have unambiguous names within that active queue directory.
        let is_in_active_dir = if let Ok(file_canonical) = fs::canonicalize(file) {
            if let Ok(active_canonical) = fs::canonicalize(&self.config.active_dir) {
                file_canonical.parent() == Some(active_canonical.as_path())
            } else {
                file.parent() == Some(&self.config.active_dir)
            }
        } else {
            file.parent() == Some(&self.config.active_dir)
        };

        if is_in_active_dir {
            return self.config.active_dir.join(".done").join(base);
        }

        // For explicit files located outside active_dir, isolate their work directory
        // using the canonical stem and a stable digest of their canonical path.
        let canonical = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        let canonical_base = Self::task_base_from_file(&canonical);
        let hash = Self::path_identity_hash(&canonical);
        let isolated_base = format!("{}-{}", canonical_base, hash);
        let isolated_dir = self.config.active_dir.join(".done").join(&isolated_base);

        // Migration of existing basename-only state:
        // If the isolated directory does not exist, check whether the legacy basename-only
        // directory exists. Only migrate if its recorded PATH matches the current canonical path.
        // Ambiguous evidence without matching PATH provenance is never borrowed.
        let legacy_dir = self.config.active_dir.join(".done").join(&canonical_base);
        if !isolated_dir.exists() && legacy_dir.is_dir() {
            if let Some(recorded_path) = Self::get_state_path(&legacy_dir) {
                if recorded_path == canonical.to_string_lossy() {
                    let _ = fs::rename(&legacy_dir, &isolated_dir);
                }
            }
        }

        isolated_dir
    }

    pub(crate) fn file_content_hash(path: &Path) -> std::io::Result<String> {
        let bytes = fs::read(path)?;
        let mut hash: u64 = 0xcbf29ce484222325;
        for &b in &bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        Ok(format!("{:016x}", hash))
    }

    pub(crate) fn is_verified_raw(&self, work_dir: &Path) -> bool {
        work_dir.join(&self.config.verified_file).is_file()
            || work_dir.join("DONE").is_file()
            || work_dir.join("AGENT_VERIFICATION_DONE").is_file()
    }

    fn get_recorded_spec_hash(work_dir: &Path) -> Option<String> {
        fs::read_to_string(work_dir.join(".verified_spec_hash"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn record_verified_spec_hash(work_dir: &Path, file: &Path) {
        if let Ok(hash) = Self::file_content_hash(file) {
            let _ = fs::write(work_dir.join(".verified_spec_hash"), hash);
        }
    }

    pub(crate) fn is_verified_for_spec(&self, work_dir: &Path, file: &Path) -> bool {
        if !self.is_verified_raw(work_dir) {
            return false;
        }
        let Ok(current_hash) = Self::file_content_hash(file) else {
            return false;
        };
        match Self::get_recorded_spec_hash(work_dir) {
            Some(recorded) => recorded == current_hash,
            None => false,
        }
    }

    fn mark_verified(&self, work_dir: &Path, spec_file: Option<&Path>) {
        let _ = fs::create_dir_all(work_dir);
        let _ = fs::write(work_dir.join(&self.config.verified_file), "");
        let _ = fs::remove_file(work_dir.join("DONE"));
        if let Some(file) = spec_file {
            Self::record_verified_spec_hash(work_dir, file);
        }
    }

    pub(crate) fn clear_verification_state(&self, work_dir: &Path) {
        for name in [
            self.config.verified_file.as_str(),
            ".verified",
            "DONE",
            "AGENT_VERIFICATION_DONE",
            "review-feedback.md",
            "status.state",
            "loop-count.txt",
            "validation-steps.md",
            "validation-verdict.json",
            "verify.log",
            "verify-summary.md",
            ".verified_spec_hash",
            ".deferred_spec_hash",
            "arbiter-decision.txt",
        ] {
            let _ = fs::remove_file(work_dir.join(name));
        }
    }

    pub(crate) fn record_deferred_spec_hash(work_dir: &Path, file: &Path) {
        if let Ok(hash) = Self::file_content_hash(file) {
            let _ = fs::write(work_dir.join(".deferred_spec_hash"), hash);
        }
    }

    fn get_recorded_deferred_spec_hash(work_dir: &Path) -> Option<String> {
        fs::read_to_string(work_dir.join(".deferred_spec_hash"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn is_deferred_for_spec(&self, work_dir: &Path, file: &Path) -> bool {
        if Self::get_state_status(work_dir) != "skipped" {
            return false;
        }
        if Self::get_state_notes(work_dir) != "arbiter deferred" {
            return false;
        }
        let Ok(current_hash) = Self::file_content_hash(file) else {
            return false;
        };
        match Self::get_recorded_deferred_spec_hash(work_dir) {
            Some(recorded) => recorded == current_hash,
            None => false,
        }
    }

    fn is_execution_complete_for_spec(&self, work_dir: &Path, file: &Path) -> bool {
        let status_done = Self::get_state_status(work_dir) == "done";
        let verified = self.is_verified_for_spec(work_dir, file);
        if verified {
            return true;
        }
        if status_done {
            if let Ok(current_hash) = Self::file_content_hash(file) {
                if let Some(recorded) = Self::get_recorded_spec_hash(work_dir) {
                    return recorded == current_hash;
                }
            }
            return true;
        }
        false
    }

    #[allow(dead_code)]
    pub(crate) fn set_state_file(&self, work_dir: &Path, base: &str, status: &str, notes: &str) {
        self.set_state_file_with_sync(work_dir, base, status, notes, None, None);
    }

    fn set_state_file_with_sync(
        &self,
        work_dir: &Path,
        base: &str,
        status: &str,
        notes: &str,
        sync: Option<IndexSyncState>,
        source_path: Option<&Path>,
    ) {
        let _ = fs::create_dir_all(work_dir);
        let sf = work_dir.join("status.state");
        let ts = self.clock.now_iso8601();
        let sync_line = match sync {
            Some(IndexSyncState::Pending) => "INDEX_SYNC=\"pending\"\n",
            Some(IndexSyncState::Done) => "INDEX_SYNC=\"done\"\n",
            None => "",
        };
        let path_to_write = source_path
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
            .or_else(|| Self::get_state_path(work_dir).map(PathBuf::from));
        let path_line = match path_to_write {
            Some(p) => format!("PATH=\"{}\"\n", p.display()),
            None => String::new(),
        };
        let body = format!(
            "STATUS=\"{}\"\nUPDATED_AT=\"{}\"\nNOTES=\"{}\"\nFILE=\"{}\"\n{}{}",
            status, ts, notes, base, sync_line, path_line
        );
        let _ = fs::write(sf, body);
    }

    fn get_state_path(work_dir: &Path) -> Option<String> {
        let sf = work_dir.join("status.state");
        if let Ok(content) = fs::read_to_string(sf) {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("PATH=") {
                    return Some(val.trim().trim_matches('"').to_string());
                }
            }
        }
        None
    }

    fn get_state_notes(work_dir: &Path) -> String {
        let sf = work_dir.join("status.state");
        if let Ok(content) = fs::read_to_string(sf) {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("NOTES=") {
                    return val.trim().trim_matches('"').to_string();
                }
            }
        }
        String::new()
    }

    #[allow(dead_code)]
    fn get_state_index_sync(work_dir: &Path) -> Option<IndexSyncState> {
        let sf = work_dir.join("status.state");
        if let Ok(content) = fs::read_to_string(sf) {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("INDEX_SYNC=") {
                    let s = val.trim().trim_matches('"');
                    if s == "pending" {
                        return Some(IndexSyncState::Pending);
                    } else if s == "done" {
                        return Some(IndexSyncState::Done);
                    }
                }
            }
        }
        None
    }

    fn get_state_status(work_dir: &Path) -> String {
        let sf = work_dir.join("status.state");
        if let Ok(content) = fs::read_to_string(sf) {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("STATUS=") {
                    return val.trim().trim_matches('"').to_string();
                }
            }
        }
        "new".to_string()
    }

    /// Index entry for the task behind `file`, if any (read-only, no index lock).
    fn indexed_status(&self, file: &Path) -> Option<TaskStatus> {
        let base = Self::task_base_from_file(file);
        let code_str = base.split_once('-').map(|(c, _)| c).unwrap_or(&base);
        let code = TaskCode::new(code_str).ok()?;
        let index_path = self.config.active_dir.join("index.json");
        if !index_path.is_file() {
            return None;
        }
        TaskQueue::task_status(&index_path, &code)
            .ok()
            .flatten()
            .map(TaskStatus::lifecycle)
    }

    fn validate_task_file(file: &Path) -> Result<()> {
        if !file.exists() {
            return Err(OrchestratorError::TaskInputInvalid {
                path: file.to_path_buf(),
                reason: "task file not found".to_string(),
            });
        }
        if file.is_dir() {
            return Err(OrchestratorError::TaskInputInvalid {
                path: file.to_path_buf(),
                reason: "path is a directory, expected a regular task file".to_string(),
            });
        }
        let bytes = fs::read(file).map_err(|e| OrchestratorError::TaskInputInvalid {
            path: file.to_path_buf(),
            reason: format!("failed to read task file: {}", e),
        })?;
        std::str::from_utf8(&bytes).map_err(|e| OrchestratorError::TaskInputInvalid {
            path: file.to_path_buf(),
            reason: format!("task file is not valid UTF-8 text: {}", e),
        })?;
        Ok(())
    }

    /// Claims the task, then executes it. The claim is acquired before any execution artefact
    /// is truncated or written and before any provider runs.
    pub(crate) fn process_file(
        &self,
        mode: &str,
        file: &Path,
        ephemeral: bool,
        adhoc: bool,
        notify_subject_override: Option<&str>,
        entry: EntryPoint,
    ) -> Result<Outcome> {
        let base = Self::task_base_from_file(file);
        if let Err(err) = Self::validate_task_file(file) {
            self.sink.write_err(&err.to_string());
            return Err(err);
        }
        let work_dir = self.task_work_dir(file);
        let _ = fs::create_dir_all(&work_dir);

        let claim = match claim::acquire(&work_dir, entry, self.clock)? {
            ClaimOutcome::Acquired(c) => c,
            ClaimOutcome::Busy(info) => {
                if entry == EntryPoint::Inbox {
                    self.sink.write_line(&format!(
                        "task {} busy: {}; lock {}",
                        base,
                        info.describe_owner(),
                        info.path.display()
                    ));
                    return Ok(Outcome::SkippedBusy);
                }
                let err = info.into_error(&base);
                self.sink.write_err(&err.to_string());
                return Err(err);
            }
        };
        self.log_recovery(&base, &claim);

        // Re-read completion state under ownership: the candidate snapshot may be stale.
        if entry == EntryPoint::Inbox && self.indexed_status(file) == Some(TaskStatus::Completed) {
            self.sink.write_line(&format!("already complete: {}", base));
            return Ok(Outcome::SkippedComplete);
        }

        // Reconcile completed execution whose index publication previously failed or was interrupted.
        if !adhoc && !ephemeral && self.is_execution_complete_for_spec(&work_dir, file) {
            if self.indexed_status(file) == Some(TaskStatus::Pending) {
                let notify_subject = notify_subject_override.unwrap_or(&base);
                self.sink
                    .write_line(&format!("reconciling completion for {}", base));
                self.sync_completion(file, &base)?;
                let prev_notes = Self::get_state_notes(&work_dir);
                let notes = if prev_notes.is_empty() {
                    "reconciled"
                } else {
                    &prev_notes
                };
                self.set_state_file_with_sync(
                    &work_dir,
                    &base,
                    "done",
                    notes,
                    Some(IndexSyncState::Done),
                    Some(file),
                );
                self.run_hook(
                    self.config.hook_post.as_deref(),
                    "post",
                    notify_subject,
                    "done",
                    Some(&work_dir),
                );
                return Ok(Outcome::Ran);
            }
            if entry == EntryPoint::Inbox {
                self.sink.write_line(&format!("already complete: {}", base));
                return Ok(Outcome::SkippedComplete);
            }
        }

        self.process_file_claimed(
            &claim,
            mode,
            file,
            ephemeral,
            adhoc,
            notify_subject_override,
        )?;
        Ok(Outcome::Ran)
    }

    fn log_recovery(&self, base: &str, claim: &TaskClaim) {
        if let Some(old) = claim.recovered_from() {
            self.sink.write_line(&format!(
                "task {} recovered stale claim of pid {} on {} (since {}); lock {}",
                base,
                old.pid,
                old.hostname,
                old.started_at,
                claim.path().display()
            ));
        }
    }

    /// Execution body. Requires proof of ownership.
    fn process_file_claimed(
        &self,
        _claim: &TaskClaim,
        mode: &str,
        file: &Path,
        ephemeral: bool,
        adhoc: bool,
        notify_subject_override: Option<&str>,
    ) -> Result<()> {
        let base = Self::task_base_from_file(file);
        let notify_subject = notify_subject_override.unwrap_or(&base);
        let work_dir = self.task_work_dir(file);

        let is_spec_revised = (self.is_verified_raw(&work_dir)
            && !self.is_verified_for_spec(&work_dir, file))
            || (Self::get_state_notes(&work_dir) == "arbiter deferred"
                && !self.is_deferred_for_spec(&work_dir, file));
        if adhoc || ephemeral || is_spec_revised {
            self.clear_verification_state(&work_dir);
        }

        let verified_path = work_dir.join(&self.config.verified_file);
        let bug_file = self.config.bugs_dir.join(format!("{}.md", base));
        let _ = fs::create_dir_all(&work_dir);
        let _ = fs::create_dir_all(&self.config.bugs_dir);
        let _ = fs::create_dir_all(self.config.active_dir.join(".done"));
        let _ = fs::write(work_dir.join("response.txt"), "");
        let _ = fs::remove_file(work_dir.join("arbiter-decision.txt"));

        if !ephemeral {
            self.set_state_file_with_sync(
                &work_dir,
                &base,
                "in_progress",
                &format!("mode={}", mode),
                None,
                Some(file),
            );
        }

        self.sink
            .write_line(&format!("=== {} [{}] ===", notify_subject, mode));
        self.run_hook(
            self.config.hook_pre.as_deref(),
            "pre",
            notify_subject,
            mode,
            Some(&work_dir),
        );

        let run_single_task = || -> Result<()> {
            self.sink.write_line(&format!("[{}] task", base));
            let prompt = if adhoc {
                let req = fs::read_to_string(file).unwrap_or_default();
                PromptBuilder::build_adhoc_prompt(&req, &work_dir)
            } else {
                PromptBuilder::build_task_prompt(file, &work_dir)
            };
            self.run_with_fallback(&format!("{}/task", base), &prompt, &work_dir)
        };

        if mode == "single" {
            if let Err(e) = run_single_task() {
                self.run_hook(
                    self.config.hook_post.as_deref(),
                    "post",
                    notify_subject,
                    "failed",
                    Some(&work_dir),
                );
                if !ephemeral {
                    self.set_state_file_with_sync(
                        &work_dir,
                        &base,
                        "failed",
                        "single-shot",
                        None,
                        Some(file),
                    );
                }
                return Err(e);
            }
            if ephemeral {
                let detail = if adhoc { "done" } else { "ephemeral" };
                self.run_hook(
                    self.config.hook_post.as_deref(),
                    "post",
                    notify_subject,
                    detail,
                    Some(&work_dir),
                );
                return Ok(());
            }
            Self::record_verified_spec_hash(&work_dir, file);
            self.set_state_file_with_sync(
                &work_dir,
                &base,
                "done",
                "single-shot",
                Some(IndexSyncState::Pending),
                Some(file),
            );
            if let Err(e) = self.sync_completion(file, &base) {
                self.sink.write_err(&format!(
                    "failed to persist task completion for {}: {}",
                    base, e
                ));
                return Err(e);
            }
            self.set_state_file_with_sync(
                &work_dir,
                &base,
                "done",
                "single-shot",
                Some(IndexSyncState::Done),
                Some(file),
            );
            self.run_hook(
                self.config.hook_post.as_deref(),
                "post",
                notify_subject,
                "done",
                Some(&work_dir),
            );
            return Ok(());
        }

        let max_attempts = self.config.max_attempts.max(1);
        for attempt in 1..=max_attempts {
            let mut is_deferred = false;
            let _ = fs::write(work_dir.join("loop-count.txt"), attempt.to_string());
            if self.is_verified_for_spec(&work_dir, file) {
                self.sink.write_line(&format!("verified: {}", base));
                break;
            }
            let pre_exec_hash = Self::file_content_hash(file).ok();
            if let Err(e) = run_single_task() {
                self.run_hook(
                    self.config.hook_post.as_deref(),
                    "post",
                    notify_subject,
                    "failed",
                    Some(&work_dir),
                );
                if !ephemeral {
                    self.set_state_file_with_sync(
                        &work_dir,
                        &base,
                        "failed",
                        &format!("attempt={}", attempt),
                        None,
                        Some(file),
                    );
                }
                return Err(e);
            }
            let post_task_hash = Self::file_content_hash(file).ok();
            if self.is_verified_raw(&work_dir) {
                if pre_exec_hash.is_some() && pre_exec_hash == post_task_hash {
                    Self::record_verified_spec_hash(&work_dir, file);
                } else {
                    self.clear_verification_state(&work_dir);
                    self.sink.write_err(&format!(
                        "specification {} changed during task execution; invalidating verification",
                        file.display()
                    ));
                }
            }
            if !self.is_verified_for_spec(&work_dir, file) {
                self.sink
                    .write_line(&format!("[{}] reviewer (attempt {})", base, attempt));
                let rev_prompt =
                    PromptBuilder::build_review_prompt(file, &work_dir, &verified_path);
                self.run_with_fallback(&format!("{}/review", base), &rev_prompt, &work_dir)?;
                if verified_path.is_file() {
                    let post_rev_hash = Self::file_content_hash(file).ok();
                    if pre_exec_hash.is_some() && pre_exec_hash == post_rev_hash {
                        self.mark_verified(&work_dir, Some(file));
                    } else {
                        self.clear_verification_state(&work_dir);
                        self.sink.write_err(&format!(
                            "specification {} changed during review; invalidating verification",
                            file.display()
                        ));
                    }
                }
            }
            if !self.is_verified_for_spec(&work_dir, file)
                && work_dir.join("review-feedback.md").is_file()
            {
                self.sink
                    .write_line(&format!("[{}] rebuttal (attempt {})", base, attempt));
                let reb_prompt = PromptBuilder::build_rebuttal_prompt(file, &work_dir);
                self.run_with_fallback(&format!("{}/rebuttal", base), &reb_prompt, &work_dir)?;
            }
            if !self.is_verified_for_spec(&work_dir, file)
                && attempt >= self.config.arbiter_min_attempt
            {
                self.sink
                    .write_line(&format!("[{}] arbiter (attempt {})", base, attempt));
                let arb_decision_path = work_dir.join("arbiter-decision.txt");
                let _ = fs::remove_file(&arb_decision_path);
                let arb_prompt =
                    PromptBuilder::build_arbiter_prompt(file, &work_dir, &verified_path, &bug_file);
                let res =
                    self.run_with_fallback(&format!("{}/arbiter", base), &arb_prompt, &work_dir);
                if let Err(e) = res {
                    let _ = fs::remove_file(&arb_decision_path);
                    return Err(e);
                }
                if let Ok(decision) = fs::read_to_string(&arb_decision_path) {
                    if decision.contains("VERDICT=approved") {
                        let post_arb_hash = Self::file_content_hash(file).ok();
                        if pre_exec_hash.is_some() && pre_exec_hash == post_arb_hash {
                            self.mark_verified(&work_dir, Some(file));
                        } else {
                            self.clear_verification_state(&work_dir);
                            self.sink.write_err(&format!(
                                "specification {} changed during arbiter pass; invalidating verification",
                                file.display()
                            ));
                        }
                    } else if decision.contains("VERDICT=deferred") {
                        let post_arb_hash = Self::file_content_hash(file).ok();
                        if pre_exec_hash.is_some() && pre_exec_hash == post_arb_hash {
                            if !bug_file.is_file() {
                                let _ = fs::copy(file, &bug_file);
                            }
                            Self::record_deferred_spec_hash(&work_dir, file);
                            is_deferred = true;
                        } else {
                            self.clear_verification_state(&work_dir);
                            self.sink.write_err(&format!(
                                "specification {} changed during arbiter pass; invalidating deferral",
                                file.display()
                            ));
                        }
                    }
                }
            }
            if self.is_verified_for_spec(&work_dir, file) {
                break;
            }
            if is_deferred {
                self.sink
                    .write_line(&format!("deferred → {}", bug_file.display()));
                self.set_state_file_with_sync(
                    &work_dir,
                    &base,
                    "skipped",
                    "arbiter deferred",
                    None,
                    Some(file),
                );
                self.run_hook(
                    self.config.hook_post.as_deref(),
                    "post",
                    notify_subject,
                    "deferred",
                    Some(&work_dir),
                );
                return Ok(());
            }
            if attempt < max_attempts && self.config.sleep_sec > 0 {
                std::thread::sleep(Duration::from_secs(self.config.sleep_sec));
            }
        }

        if self.is_verified_for_spec(&work_dir, file) {
            if !ephemeral {
                self.set_state_file_with_sync(
                    &work_dir,
                    &base,
                    "done",
                    "verified",
                    Some(IndexSyncState::Pending),
                    Some(file),
                );
                if let Err(e) = self.sync_completion(file, &base) {
                    self.sink.write_err(&format!(
                        "failed to persist task completion for {}: {}",
                        base, e
                    ));
                    return Err(e);
                }
                self.set_state_file_with_sync(
                    &work_dir,
                    &base,
                    "done",
                    "verified",
                    Some(IndexSyncState::Done),
                    Some(file),
                );
            }
            self.run_hook(
                self.config.hook_post.as_deref(),
                "post",
                notify_subject,
                "done",
                Some(&work_dir),
            );
            return Ok(());
        }

        if !ephemeral {
            self.set_state_file_with_sync(
                &work_dir,
                &base,
                "skipped",
                "max attempts",
                None,
                Some(file),
            );
        }
        self.sink.write_err(&format!("max attempts: {}", base));
        self.run_hook(
            self.config.hook_post.as_deref(),
            "post",
            notify_subject,
            "failed",
            Some(&work_dir),
        );
        Err(OrchestratorError::StageFailed(format!(
            "max attempts reached for {}",
            base
        )))
    }

    fn is_genuine_task_spec(active_dir: &Path, file: &Path, task: &TaskEntry) -> bool {
        let exec_canonical = match fs::canonicalize(file) {
            Ok(c) => c,
            Err(_) => return false,
        };

        // Candidate 1: files within the task's directory
        if let Some(td) = FlowEngine::find_task_dir(active_dir, task.code.as_str()) {
            if let Ok(td_canonical) = fs::canonicalize(&td) {
                if exec_canonical.starts_with(&td_canonical) {
                    return true;
                }
            }
        }

        // Candidate 2: direct file matching {code}-{slug}.md or {code}.md in active_dir
        let candidates = [
            active_dir.join(format!("{}-{}.md", task.code, task.slug)),
            active_dir.join(format!("{}.md", task.code)),
        ];
        for c in &candidates {
            if let Ok(cand_canonical) = fs::canonicalize(c) {
                if exec_canonical == cand_canonical {
                    return true;
                }
            }
        }

        false
    }

    fn sync_completion(&self, file: &Path, base: &str) -> Result<()> {
        let index_path = self.config.active_dir.join("index.json");
        if !index_path.exists() {
            return Ok(());
        }

        let tasks = TaskQueue::load_index(&index_path)?;
        let code_prefix = base.split_once('-').map(|(c, _)| c).unwrap_or(base);

        if let Some(task) = tasks
            .iter()
            .find(|t| Self::is_genuine_task_spec(&self.config.active_dir, file, t))
        {
            let ts = self.clock.now_iso8601();
            let task_dir = dusky_core::flow::FlowEngine::find_task_dir(
                &self.config.active_dir,
                task.code.as_str(),
            );
            TaskQueue::complete_task(&index_path, &task.code, None, &ts, task_dir.as_deref())?;
        } else if let Some(task) = tasks.iter().find(|t| t.code.as_str() == code_prefix) {
            self.sink.write_line(&format!(
                "task {} execution complete (file {} does not match indexed task {} specification; index unchanged)",
                base,
                file.display(),
                task.code
            ));
        }
        Ok(())
    }

    pub(crate) fn run_adhoc(&self, mode: &str, prompt_spec: &str) -> Result<()> {
        let mut stdin = std::io::stdin();
        let request = PromptBuilder::resolve_prompt_spec(prompt_spec, &mut stdin)?;
        if request.trim().is_empty() {
            let msg = "adhoc prompt is empty (use -p \"...\", -p @file.md, or -p - for stdin)";
            self.sink.write_err(msg);
            return Err(OrchestratorError::StageFailed(msg.to_string()));
        }

        let _ = fs::create_dir_all(&self.config.active_dir);
        let adhoc_file = self.config.active_dir.join("_adhoc.md");
        let work_dir = self.task_work_dir(&adhoc_file);
        let _ = fs::create_dir_all(&work_dir);
        let claim = match claim::acquire(&work_dir, EntryPoint::Adhoc, self.clock)? {
            ClaimOutcome::Acquired(c) => c,
            ClaimOutcome::Busy(info) => {
                let err = info.into_error("_adhoc");
                self.sink.write_err(&err.to_string());
                return Err(err);
            }
        };
        self.log_recovery("_adhoc", &claim);
        fs::write(&adhoc_file, format!("{}\n", request)).map_err(|e| OrchestratorError::Io {
            context: format!("writing {}", adhoc_file.display()),
            source: e,
        })?;

        let subject = PromptBuilder::adhoc_notify_subject(&request);
        self.clear_verification_state(&work_dir);

        let res = self.process_file_claimed(&claim, mode, &adhoc_file, true, true, Some(&subject));

        let _ = fs::create_dir_all(&work_dir);
        let _ = fs::copy(&adhoc_file, work_dir.join("request.md"));
        let _ = fs::remove_file(&adhoc_file);

        res
    }

    fn run_default_task(&self, mode: &str) -> Result<()> {
        if !self.config.default_task_file.is_file() {
            let msg = format!(
                "default task missing: {}",
                self.config.default_task_file.display()
            );
            self.sink.write_err(&msg);
            return Err(OrchestratorError::StageFailed(msg));
        }
        self.process_file(
            mode,
            &self.config.default_task_file,
            true,
            false,
            None,
            EntryPoint::Task,
        )
        .map(|_| ())
    }

    fn list_pending_md(&self, dir: &Path) -> Result<PendingInbox> {
        let index_path = dir.join("index.json");
        if index_path.is_file() {
            let tasks = TaskQueue::load_index(&index_path).map_err(|e| {
                let msg = format!("Error loading index at {}: {}", index_path.display(), e);
                self.sink.write_err(&msg);
                e
            })?;
            let mut candidates = Vec::new();
            let mut unresolved = 0usize;
            for code in TaskQueue::list_pending_flow_codes(&tasks) {
                match FlowEngine::find_task_dir(dir, code.as_str()) {
                    Some(task_dir) => {
                        let req = task_dir.join("requirement-spec.md");
                        if req.is_file() {
                            candidates.push(req);
                        } else {
                            let msg = format!(
                                "task {} missing specification file at {}",
                                code,
                                req.display()
                            );
                            self.sink.write_err(&msg);
                            unresolved += 1;
                        }
                    }
                    None => {
                        let msg =
                            format!("task {} missing directory under {}", code, dir.display());
                        self.sink.write_err(&msg);
                        unresolved += 1;
                    }
                }
            }
            return Ok(PendingInbox {
                candidates,
                unresolved,
            });
        }
        let mut files = Vec::new();
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let name = entry.file_name();
                    let s = name.to_string_lossy();
                    if s.ends_with(".md") && !s.ends_with(".done.md") && !s.starts_with('_') {
                        files.push(p);
                    }
                }
            }
        }
        files.sort();
        Ok(PendingInbox {
            candidates: files,
            unresolved: 0,
        })
    }

    fn should_process(&self, file: &Path) -> bool {
        if let Some(name) = file.file_name().and_then(|s| s.to_str()) {
            if name.starts_with('_') {
                return false;
            }
        }
        let work_dir = self.task_work_dir(file);
        if self.is_execution_complete_for_spec(&work_dir, file) {
            // Reconcile if the authoritative index still lists this task as pending.
            if self.indexed_status(file) == Some(TaskStatus::Pending) {
                return true;
            }
            return false;
        }
        let st = Self::get_state_status(&work_dir);
        if st == "skipped" {
            if Self::get_state_notes(&work_dir) == "arbiter deferred" {
                if self.is_deferred_for_spec(&work_dir, file) {
                    return false;
                }
                return true;
            }
            return false;
        }
        true
    }

    fn drain_inbox(&self, mode: &str, dir: &Path) -> Result<()> {
        if !dir.is_dir() {
            let msg = format!("task directory missing: {}", dir.display());
            self.sink.write_err(&msg);
            return Err(OrchestratorError::StageFailed(msg));
        }
        let discovery = self.list_pending_md(dir)?;
        let candidates: Vec<PathBuf> = discovery
            .candidates
            .into_iter()
            .filter(|f| self.should_process(f))
            .collect();
        if candidates.is_empty() {
            if discovery.unresolved > 0 {
                return Err(OrchestratorError::StageFailed(format!(
                    "{} task(s) unresolved in inbox discovery",
                    discovery.unresolved
                )));
            }
            return Ok(());
        }
        self.sink
            .write_line(&format!("inbox round 1 ({} pending)", candidates.len()));
        let mut failed = discovery.unresolved;
        let mut processed = 0usize;
        for file in &candidates {
            match self.process_file(mode, file, false, false, None, EntryPoint::Inbox) {
                Ok(Outcome::Ran) => processed += 1,
                Ok(Outcome::SkippedBusy) | Ok(Outcome::SkippedComplete) => {}
                Err(_) => {
                    processed += 1;
                    failed += 1;
                }
            }
        }
        self.sink.write_line(&format!(
            "folder {}: processed={} failed={}",
            dir.display(),
            processed,
            failed
        ));
        self.sink.write_line(&format!(
            "inbox drained: processed={} round(s)=1",
            processed
        ));
        if failed > 0 {
            return Err(OrchestratorError::StageFailed(format!(
                "{} task(s) failed in inbox drain",
                failed
            )));
        }
        Ok(())
    }

    pub(crate) fn run_single_cycle(
        &self,
        mode: &str,
        skip_inbox: bool,
        default_task: bool,
        dir: &Path,
    ) -> Result<()> {
        let mut first_error: Option<OrchestratorError> = None;

        if !skip_inbox {
            if let Err(err) = self.drain_inbox(mode, dir) {
                first_error = Some(err);
            }
        }

        if default_task {
            self.sink.write_line("default task");
            if let Err(err) = self.run_default_task(mode) {
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl<'a> StageRunner for OrchestratorRuntime<'a> {
    fn execute_stage(
        &self,
        stage: StageKind,
        label: &str,
        prompt: &str,
        work_dir: &Path,
    ) -> Result<()> {
        self.run_with_fallback_for_stage(Some(stage), label, prompt, work_dir)
    }

    fn execute_stage_with_transcript(
        &self,
        stage: StageKind,
        label: &str,
        prompt: &str,
        work_dir: &Path,
        transcript: &mut dusky_core::PhaseTranscript,
    ) -> Result<()> {
        if let Ok(mut guard) = self.transcript.lock() {
            *guard = Some(std::mem::take(transcript));
        }
        let result = self.run_with_fallback_for_stage(Some(stage), label, prompt, work_dir);
        if let Ok(mut guard) = self.transcript.lock() {
            if let Some(collected) = guard.take() {
                *transcript = collected;
            }
        }
        result
    }
}

include!("runtime_orchestrator_tests.inc.rs");
