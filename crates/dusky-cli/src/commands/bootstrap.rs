use super::cli::{Cli, Commands};
use super::util::normalize_path;
use dusky_core::config::AgentConfig;
use dusky_core::control_plane::{LocalControlPlane, TaskControlPlane};
use dusky_core::mcp::McpConfigResolver;
use dusky_core::provider::{ProviderKind, SessionMode};
use dusky_core::traits::OutputSink;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) fn build_control_plane(
    repo_root: &Path,
    active_dir: &Path,
    db_path: Option<&Path>,
) -> Arc<dyn TaskControlPlane> {
    Arc::new(LocalControlPlane::new(
        repo_root,
        active_dir,
        db_path.map(Path::to_path_buf),
    ))
}

#[derive(Debug)]
pub(crate) struct EnvBootstrapMeta {
    pub env_provider_arg_keys: HashSet<String>,
    pub env_has_session_mode: bool,
    pub env_has_mcp_all_phases: bool,
    pub env_has_observation_mode: bool,
    pub env_has_auto_decompose: bool,
}

pub(crate) fn maybe_migrate_in_repo_agent_work(cli: &Cli, repo_root: &Path, sink: &dyn OutputSink) {
    let env_pins_active_queue = ["AGENT_ACTIVE_DIR", "ACTIVE_DIR", "TASK_DIR"]
        .into_iter()
        .any(|key| {
            std::env::var(key)
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
        });
    if cli.dir.is_some() || cli.active_dir.is_some() || env_pins_active_queue {
        return;
    }
    match dusky_core::migrate_local_agent_work_if_needed(repo_root) {
        Ok(true) => {
            let queue = dusky_core::resolve_default_active_dir_for_repo(repo_root);
            sink.write_line(&format!(
                "Migrated in-repo agent-work/log to {}",
                queue.display()
            ));
        }
        Ok(false) => {}
        Err(err) => sink.write_err(&format!(
            "Warning: could not migrate in-repo agent-work to Dusky home: {err}"
        )),
    }
}

pub(crate) fn load_agent_config(
    repo_root: &Path,
) -> Result<(AgentConfig, EnvBootstrapMeta), String> {
    let env_path = repo_root.join(".agent.env");
    let mut config =
        AgentConfig::load_from_env_file(&env_path, repo_root.to_path_buf()).map_err(|e| {
            format!(
                "Error loading configuration from {}: {e}",
                env_path.display()
            )
        })?;
    let mut env_only_config = AgentConfig::default_for_root(repo_root.to_path_buf());
    env_only_config.apply_env_iter(std::env::vars());
    let env_provider_arg_keys: HashSet<String> =
        env_only_config.provider_args.keys().cloned().collect();
    let env_has_session_mode = std::env::var("AGENT_SESSION_MODE")
        .or_else(|_| std::env::var("SESSION_MODE"))
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let env_has_mcp_all_phases = std::env::var("AGENT_MCP_ALL_PHASES")
        .or_else(|_| std::env::var("MCP_ALL_PHASES"))
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let env_has_observation_mode = std::env::var("AGENT_OBSERVATION_MODE")
        .or_else(|_| std::env::var("OBSERVATION_MODE"))
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    let env_has_auto_decompose = std::env::var("AGENT_AUTO_DECOMPOSE")
        .or_else(|_| std::env::var("AUTO_DECOMPOSE"))
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    config.apply_env_iter(std::env::vars());
    config.resolve_provider_binaries();
    let meta = EnvBootstrapMeta {
        env_provider_arg_keys,
        env_has_session_mode,
        env_has_mcp_all_phases,
        env_has_observation_mode,
        env_has_auto_decompose,
    };
    Ok((config, meta))
}

pub(crate) fn apply_shared_cli_config(
    cli: &Cli,
    config: &mut AgentConfig,
    repo_root: &Path,
    sink: &dyn OutputSink,
) {
    if let Some(ref strat) = cli.strategy {
        config.pick_strategy = strat.clone();
    }
    if let Some(ref fb) = cli.fallback {
        config.fallback_provider = Some(fb.clone());
    }
    if let Some(ref timeout_str) = cli.provider_timeout {
        if let Ok(secs) = timeout_str.parse::<u64>() {
            config.provider_timeout_sec = if secs > 0 { Some(secs) } else { None };
        }
    }
    let flow_cmd_watch_interval = match cli.command {
        Some(Commands::Flow {
            ref watch_interval, ..
        }) => watch_interval.as_deref(),
        _ => None,
    };
    if let Some(interval_str) = cli.watch_interval.as_deref().or(flow_cmd_watch_interval) {
        if let Ok(secs) = interval_str.parse::<u64>() {
            if secs > 0 {
                config.watch_idle_sleep_sec = secs;
            }
        }
    }
    if let Some(dir) = cli.dir.clone().or_else(|| cli.active_dir.clone()) {
        let candidate = if dir.is_absolute() {
            dir
        } else {
            repo_root.join(dir)
        };
        config.active_dir = normalize_path(&candidate);
    }

    if let Err(e) = fs::create_dir_all(&config.active_dir) {
        sink.write_err(&format!(
            "failed to create active task directory: {} ({e})",
            config.active_dir.display()
        ));
        std::process::exit(1);
    }
    let _ = fs::create_dir_all(config.active_dir.join(".done"));
    let _ = fs::create_dir_all(&config.bugs_dir);
}

pub(crate) struct PreparedRuntime {
    pub config: AgentConfig,
    pub primary_provider: ProviderKind,
    pub fallback_provider: Option<ProviderKind>,
    pub mcp_file: Option<PathBuf>,
}

pub(crate) fn prepare_runtime(
    cli: &Cli,
    mut config: AgentConfig,
    repo_root: &Path,
    meta: &EnvBootstrapMeta,
    sink: &dyn OutputSink,
) -> PreparedRuntime {
    let provider_str = cli.provider.as_deref().unwrap_or(&config.provider);
    let primary_provider = match ProviderKind::from_str_relaxed(provider_str) {
        Ok(p) => p,
        Err(e) => {
            sink.write_err(&e.to_string());
            std::process::exit(1);
        }
    };

    let fallback_provider = match config
        .fallback_provider
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        Some(fb_str) => match ProviderKind::from_str_relaxed(fb_str) {
            Ok(p) => Some(p),
            Err(e) => {
                sink.write_err(&e.to_string());
                std::process::exit(1);
            }
        },
        None => None,
    };

    if let Some(s) = cli.settings.as_ref() {
        let path = if s.is_absolute() {
            s.clone()
        } else {
            repo_root.join(s)
        };
        match primary_provider {
            ProviderKind::Claude => config.claude_settings = Some(path),
            ProviderKind::Gemini => config.agy_settings = Some(path),
            _ => {
                if fallback_provider == Some(ProviderKind::Claude) {
                    config.claude_settings = Some(path);
                } else if fallback_provider == Some(ProviderKind::Gemini) {
                    config.agy_settings = Some(path);
                }
            }
        }
    }
    if let Some(cs) = cli.claude_settings.as_ref() {
        config.claude_settings = Some(if cs.is_absolute() {
            cs.clone()
        } else {
            repo_root.join(cs)
        });
    }
    if let Some(as_) = cli.agy_settings.as_ref() {
        config.agy_settings = Some(if as_.is_absolute() {
            as_.clone()
        } else {
            repo_root.join(as_)
        });
    }
    if let Some(cp) = cli.codex_profile.as_ref() {
        config.codex_profile = Some(cp.clone());
    }

    if let Some(ref db_path) = cli.db {
        if db_path.is_file() {
            if let Ok(store) = dusky_core::SqliteStore::open(db_path) {
                if let Ok(app_settings) = store.get_app_settings() {
                    for (prov, raw_args) in app_settings.provider_args {
                        let trimmed = raw_args.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let canonical = ProviderKind::from_str_relaxed(&prov)
                            .map(|k| k.canonical_name().to_string())
                            .unwrap_or_else(|_| prov.to_ascii_lowercase());
                        if !meta.env_provider_arg_keys.contains(&canonical) {
                            config.provider_args.insert(canonical, trimmed.to_string());
                        }
                    }
                    if !meta.env_has_session_mode {
                        if let Ok(mode) = SessionMode::from_str_strict(&app_settings.session_mode) {
                            config.session_mode = mode;
                        }
                    }
                    if !meta.env_has_mcp_all_phases && app_settings.mcp_all_phases {
                        config.mcp_all_phases = true;
                    }
                    if !meta.env_has_observation_mode {
                        if let Ok(mode) = dusky_core::ObservationMode::from_str_strict(
                            &app_settings.observation_mode,
                        ) {
                            config.observation_mode = mode;
                        }
                    }
                    if !meta.env_has_auto_decompose {
                        config.auto_decompose = app_settings.auto_decompose;
                    }
                }
            }
        }
    }

    if cli.mcp_all_phases {
        config.mcp_all_phases = true;
    }

    if cli.auto_decompose {
        config.auto_decompose = true;
    } else if cli.no_auto_decompose {
        config.auto_decompose = false;
    }

    if let Some(raw_scope) = cli.scope.as_deref() {
        match dusky_core::TaskScope::from_str_strict(raw_scope) {
            Ok(scope) => config.task_scope = scope,
            Err(err) => {
                sink.write_err(&format!("--scope invalid: {err}"));
                std::process::exit(1);
            }
        }
    }

    if let Some(raw_obs) = cli.observation_mode.as_deref() {
        match dusky_core::ObservationMode::from_str_strict(raw_obs) {
            Ok(mode) => config.observation_mode = mode,
            Err(err) => {
                sink.write_err(&format!("--observation-mode invalid: {err}"));
                std::process::exit(1);
            }
        }
    }

    if let Some(raw_mode) = cli.session_mode.as_deref() {
        match SessionMode::from_str_strict(raw_mode) {
            Ok(mode) => config.session_mode = mode,
            Err(err) => {
                sink.write_err(&format!("--session-mode invalid: {err}"));
                std::process::exit(1);
            }
        }
    }

    if let Some(raw_args) = cli.provider_args.as_deref() {
        let trimmed = raw_args.trim();
        let canonical = primary_provider.canonical_name().to_string();
        if trimmed.is_empty() {
            config.provider_args.remove(&canonical);
            for alias in match primary_provider {
                ProviderKind::Gemini => &["agy", "antigravity"][..],
                ProviderKind::Local => &["qwen"][..],
                ProviderKind::OpenAi => &["codex"][..],
                ProviderKind::Claude | ProviderKind::Cursor => &[][..],
            } {
                config.provider_args.remove(*alias);
            }
        } else {
            if let Err(err) = dusky_core::parse_provider_cli_args(trimmed) {
                sink.write_err(&format!("--provider-args invalid: {err}"));
                std::process::exit(1);
            }
            config.provider_args.insert(canonical, trimmed.to_string());
        }
    }

    if cli.claude_settings.is_some()
        && primary_provider != ProviderKind::Claude
        && fallback_provider != Some(ProviderKind::Claude)
    {
        sink.write_err(&format!(
            "--claude-settings specified but active provider is '{}' and no fallback to 'claude' is configured",
            primary_provider.canonical_name()
        ));
        std::process::exit(1);
    }

    if cli.agy_settings.is_some()
        && primary_provider != ProviderKind::Gemini
        && fallback_provider != Some(ProviderKind::Gemini)
    {
        sink.write_err(&format!(
            "--agy-settings specified but active provider is '{}' and no fallback to 'gemini' (agy) is configured",
            primary_provider.canonical_name()
        ));
        std::process::exit(1);
    }

    if cli.codex_profile.is_some()
        && primary_provider != ProviderKind::OpenAi
        && fallback_provider != Some(ProviderKind::OpenAi)
    {
        sink.write_err(&format!(
            "--codex-profile specified but active provider is '{}' and no fallback to 'openai' (codex) is configured",
            primary_provider.canonical_name()
        ));
        std::process::exit(1);
    }

    let home_dir = std::env::var_os("HOME").map(PathBuf::from);
    let mcp_file = match McpConfigResolver::resolve_mcp_file(
        config.mcp_config.as_deref(),
        repo_root,
        home_dir.as_deref(),
    ) {
        Ok(f) => f,
        Err(e) => {
            sink.write_err(&e.to_string());
            std::process::exit(1);
        }
    };

    PreparedRuntime {
        config,
        primary_provider,
        fallback_provider,
        mcp_file,
    }
}
