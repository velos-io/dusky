use super::coordinator::ExecutionCoordinator;
use super::engine::HttpServer;
use super::process_tree::terminate_process_tree;
use super::workspace::resolve_repo_active_dir;
use crate::db::{
    parse_hh_mm, InterruptedTaskSnapshot, ProviderQuotaPolicy, QuotaPauseConfig, QuotaPauseLatch,
    SqliteStore,
};
use crate::error::{OrchestratorError, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const QUOTA_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const SECONDS_PER_DAY_I64: i64 = 86_400;

static LAST_FINOPS_PROBE_SECS: OnceLock<Mutex<BTreeMap<String, u64>>> = OnceLock::new();

fn finops_probe_tracker() -> &'static Mutex<BTreeMap<String, u64>> {
    LAST_FINOPS_PROBE_SECS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

#[derive(Debug, Deserialize)]
struct FlatQuotaProbePayload {
    #[serde(
        default,
        alias = "remainingPercentage",
        alias = "remaining_percentage",
        alias = "remainingPct"
    )]
    remaining_pct: Option<f64>,
    #[serde(default, alias = "isExhausted", alias = "exhausted")]
    is_exhausted: Option<bool>,
    #[serde(default, alias = "remainingRequests", alias = "remaining_tokens")]
    remaining_requests: Option<f64>,
    #[serde(
        default,
        alias = "limitRequests",
        alias = "maxRequests",
        alias = "limit_tokens"
    )]
    limit_requests: Option<f64>,
    #[serde(default)]
    used: Option<f64>,
    #[serde(default)]
    limit: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuotaProbeObservation {
    pub provider: String,
    pub remaining_pct: f64,
    pub is_exhausted: bool,
    pub summary: String,
}

pub fn is_within_local_hour_window(
    now_unix_secs: u64,
    window_start: &str,
    window_end: &str,
    utc_offset_minutes: i32,
) -> bool {
    let (Ok((sh, sm)), Ok((eh, em))) = (parse_hh_mm(window_start), parse_hh_mm(window_end)) else {
        return false;
    };
    let start_secs = i64::from(sh) * 3600 + i64::from(sm) * 60;
    let end_secs = i64::from(eh) * 3600 + i64::from(em) * 60;
    if start_secs == end_secs {
        return false;
    }
    let offset_secs = i64::from(utc_offset_minutes) * 60;
    let local_secs = (now_unix_secs as i64)
        .saturating_add(offset_secs)
        .rem_euclid(SECONDS_PER_DAY_I64);
    if start_secs < end_secs {
        local_secs >= start_secs && local_secs < end_secs
    } else {
        local_secs >= start_secs || local_secs < end_secs
    }
}

pub fn parse_quota_probe_output(provider: &str, raw: &str) -> Option<QuotaProbeObservation> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(payload) = crate::provider::QuotaPayload::parse_json(trimmed) {
        if !payload.models.is_empty() {
            let has_non_autocomplete = payload.models.iter().any(|m| !m.is_autocomplete_only);
            let eligible: Vec<&crate::provider::QuotaModelEntry> = payload
                .models
                .iter()
                .filter(|m| !has_non_autocomplete || !m.is_autocomplete_only)
                .collect();
            if !eligible.is_empty() {
                let mut best_pct: Option<f64> = None;
                let mut best_label = String::new();
                let mut all_exhausted = true;
                for m in &eligible {
                    let pct = if m.is_exhausted {
                        0.0
                    } else {
                        m.remaining_percentage.unwrap_or(100.0).clamp(0.0, 100.0)
                    };
                    if !m.is_exhausted && pct > 0.0 {
                        all_exhausted = false;
                    }
                    if best_pct.map_or(true, |cur| pct > cur) {
                        best_pct = Some(pct);
                        best_label.clone_from(&m.label);
                    }
                }
                let remaining_pct = best_pct.unwrap_or(0.0);
                let summary = if best_label.is_empty() {
                    format!("{provider} remaining quota {remaining_pct:.1}%")
                } else {
                    format!("{provider} ({best_label}) remaining quota {remaining_pct:.1}%")
                };
                return Some(QuotaProbeObservation {
                    provider: provider.to_string(),
                    remaining_pct,
                    is_exhausted: all_exhausted || remaining_pct <= 0.0,
                    summary,
                });
            }
        }
    }

    if let Ok(flat) = serde_json::from_str::<FlatQuotaProbePayload>(trimmed) {
        if let Some(pct_raw) = flat.remaining_pct {
            let pct = pct_raw.clamp(0.0, 100.0);
            let exhausted = flat.is_exhausted.unwrap_or(pct <= 0.0);
            let effective_pct = if exhausted { 0.0 } else { pct };
            return Some(QuotaProbeObservation {
                provider: provider.to_string(),
                remaining_pct: effective_pct,
                is_exhausted: exhausted,
                summary: format!("{provider} remaining quota {effective_pct:.1}%"),
            });
        }
        if let (Some(rem), Some(lim)) = (flat.remaining_requests, flat.limit_requests) {
            if lim > 0.0 {
                let pct = (rem.max(0.0) / lim * 100.0).clamp(0.0, 100.0);
                let exhausted = flat.is_exhausted.unwrap_or(rem <= 0.0);
                return Some(QuotaProbeObservation {
                    provider: provider.to_string(),
                    remaining_pct: if exhausted { 0.0 } else { pct },
                    is_exhausted: exhausted,
                    summary: format!(
                        "{provider} remaining {rem:.0}/{lim:.0} ({pct:.1}% remaining)"
                    ),
                });
            }
        }
        if let (Some(used), Some(lim)) = (flat.used, flat.limit) {
            if lim > 0.0 {
                let rem = (lim - used).max(0.0);
                let pct = (rem / lim * 100.0).clamp(0.0, 100.0);
                let exhausted = flat.is_exhausted.unwrap_or(used >= lim);
                return Some(QuotaProbeObservation {
                    provider: provider.to_string(),
                    remaining_pct: if exhausted { 0.0 } else { pct },
                    is_exhausted: exhausted,
                    summary: format!("{provider} used {used:.0}/{lim:.0} ({pct:.1}% remaining)"),
                });
            }
        }
        if let Some(true) = flat.is_exhausted {
            return Some(QuotaProbeObservation {
                provider: provider.to_string(),
                remaining_pct: 0.0,
                is_exhausted: true,
                summary: format!("{provider} quota exhausted (0.0% remaining)"),
            });
        }
    }

    for token in trimmed.split_whitespace() {
        let cleaned =
            token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '%' && c != '-');
        if let Some(num_str) = cleaned.strip_suffix('%') {
            if let Ok(pct_raw) = num_str.parse::<f64>() {
                if (0.0..=100.0).contains(&pct_raw) {
                    return Some(QuotaProbeObservation {
                        provider: provider.to_string(),
                        remaining_pct: pct_raw,
                        is_exhausted: pct_raw <= 0.0,
                        summary: format!("{provider} remaining quota {pct_raw:.1}%"),
                    });
                }
            }
        }
    }

    None
}

pub fn default_probe_argv(provider: &str) -> Vec<std::ffi::OsString> {
    match provider {
        "gemini" => vec!["antigravity-usage".into(), "quota".into(), "--json".into()],
        "cursor" => vec!["cursor-agent".into(), "usage".into(), "--json".into()],
        _ => Vec::new(),
    }
}

pub fn probe_provider_quota(
    provider: &str,
    policy: &ProviderQuotaPolicy,
    repo_root: Option<&Path>,
) -> Option<QuotaProbeObservation> {
    let argv = match policy.probe_command.as_deref().map(str::trim) {
        Some(cmd) if !cmd.is_empty() => crate::provider::parse_provider_cli_args(cmd).ok()?,
        _ => default_probe_argv(provider),
    };
    let (program, args) = argv.split_first()?;
    let program = program.to_string_lossy().into_owned();
    let output = crate::bounded_cmd::run_command_with_timeout(
        &program,
        args,
        repo_root,
        QUOTA_PROBE_TIMEOUT,
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_quota_probe_output(provider, &stdout)
}

pub(crate) fn normalise_pause_providers(
    raw: &[String],
) -> std::result::Result<Vec<String>, String> {
    if raw.is_empty() {
        return Ok(vec!["all".to_string()]);
    }
    let mut normalized = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("all") {
            return Ok(vec!["all".to_string()]);
        }
        let canonical = crate::provider::ProviderKind::from_str_relaxed(trimmed)
            .map(|k| k.canonical_name().to_string())
            .unwrap_or_else(|_| trimmed.to_ascii_lowercase());
        if !matches!(
            canonical.as_str(),
            "gemini" | "cursor" | "claude" | "openai" | "local"
        ) {
            return Err(format!(
                "Unsupported quota pause provider '{trimmed}'; expected all, gemini, cursor, claude, openai, or local"
            ));
        }
        if !normalized.contains(&canonical) {
            normalized.push(canonical);
        }
    }
    if normalized.is_empty() {
        Ok(vec!["all".to_string()])
    } else {
        Ok(normalized)
    }
}

fn append_quota_interrupt_note(active_dir: &Path, code: &str, reason: &str, now_iso: &str) {
    let Ok(entries) = std::fs::read_dir(active_dir) else {
        return;
    };
    let prefix = format!("{code}-");
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == code || name.starts_with(&prefix) {
            let status_log = path.join("status.log");
            if status_log.is_file() {
                use std::io::Write;
                if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(&status_log) {
                    let sanitized_reason = reason.replace(['\r', '\n'], " ");
                    let _ = writeln!(
                        file,
                        "# interrupted by system quota pause ({sanitized_reason}) at {now_iso}"
                    );
                }
            }
        }
    }
}

impl HttpServer {
    fn collect_quota_active_dirs(
        store: &SqliteStore,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
    ) -> Vec<(PathBuf, Option<String>)> {
        let mut out: Vec<(PathBuf, Option<String>)> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();

        let default_repo_id = default_repo_root.and_then(|rr| {
            let canon = std::fs::canonicalize(rr).unwrap_or_else(|_| rr.to_path_buf());
            store.list_repositories().ok().and_then(|repos| {
                repos
                    .into_iter()
                    .find(|r| {
                        let rp = std::fs::canonicalize(&r.path)
                            .unwrap_or_else(|_| PathBuf::from(&r.path));
                        rp == canon
                    })
                    .map(|r| r.id)
            })
        });

        let mut push_dir = |dir: PathBuf, repo_id: Option<String>| {
            let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if seen.insert(key) {
                out.push((dir, repo_id));
            }
        };

        if let Some(ad) = default_active_dir {
            push_dir(ad.to_path_buf(), default_repo_id);
        }

        if let Ok(repos) = store.list_repositories() {
            for repo in repos {
                let repo_path = Path::new(&repo.path);
                let r_dir =
                    resolve_repo_active_dir(repo_path, default_repo_root, default_active_dir);
                push_dir(r_dir, Some(repo.id.clone()));

                let project_home = crate::dusky_home::project_home_dir_for_repo(repo_path);
                for doc in crate::worktree::scan_worktree_task_documents(&project_home) {
                    let wt_log = crate::dusky_home::log_dir_for_named_worktree(
                        repo_path,
                        &doc.worktree_name,
                    );
                    push_dir(wt_log, Some(repo.id.clone()));
                }
            }
        }

        out
    }

    pub fn enter_quota_pause(
        store: &SqliteStore,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
        raw_providers: &[String],
        reason: &str,
        source: &str,
        probe_summary: Option<String>,
    ) -> Result<QuotaPauseLatch> {
        let providers =
            normalise_pause_providers(raw_providers).map_err(OrchestratorError::Server)?;
        let existing = store.get_quota_pause_latch().unwrap_or_default();
        let now_iso = {
            use crate::traits::Clock;
            crate::traits::SystemClock::new().now_iso8601()
        };

        let merged_providers = if existing.active {
            if existing.blocks_all() || providers.iter().any(|p| p == "all") {
                vec!["all".to_string()]
            } else {
                let mut combined = existing.providers.clone();
                for p in &providers {
                    if !combined.contains(p) {
                        combined.push(p.clone());
                    }
                }
                combined
            }
        } else {
            providers
        };

        let effective_reason = if reason.trim().is_empty() {
            format!(
                "Quota pause activated ({source}) for {}",
                merged_providers.join(", ")
            )
        } else {
            reason.trim().to_string()
        };

        let mut candidate_latch = QuotaPauseLatch {
            active: true,
            source: source.to_string(),
            providers: merged_providers,
            reason: effective_reason.clone(),
            since: if existing.active {
                existing.since.or_else(|| Some(now_iso.clone()))
            } else {
                Some(now_iso.clone())
            },
            until: None,
            last_probe_summary: probe_summary.or(existing.last_probe_summary),
            snapshot: if existing.active {
                existing.snapshot
            } else {
                Vec::new()
            },
        };

        let active_dirs =
            Self::collect_quota_active_dirs(store, default_active_dir, default_repo_root);
        for (dir, repo_id) in active_dirs {
            let slots_dir = crate::slot::SlotManager::slots_dir(&dir);
            let active_slots = crate::slot::SlotManager::list_active_slots(&slots_dir);
            let index_path = dir.join("index.json");

            for slot in active_slots {
                let task_provider = Self::resolve_task_provider(&slot.task_code, Some(store));
                if !candidate_latch.blocks_provider(&task_provider) {
                    continue;
                }

                let run_id = store.query_latest_run_id(&slot.task_code).ok().flatten();
                let _ = terminate_process_tree(slot.pid);
                let _ =
                    crate::slot::SlotManager::release_slot_for_task(&slots_dir, &slot.task_code);

                if index_path.is_file() {
                    if let Ok(tc) = crate::model::TaskCode::new(&slot.task_code) {
                        let _ =
                            super::orchestrator::ExecutionOrchestrator::for_index_path(&index_path)
                                .set_execution_state(tc, None, Some(false), None);
                    }
                }

                append_quota_interrupt_note(&dir, &slot.task_code, &effective_reason, &now_iso);
                if let Ok(tc) = crate::model::TaskCode::new(&slot.task_code) {
                    let _ = super::orchestrator::ExecutionOrchestrator::for_dir(&dir, Some(store))
                        .enqueue_task(tc, repo_id.clone());
                }

                if !candidate_latch
                    .snapshot
                    .iter()
                    .any(|s| s.task_code == slot.task_code && s.repo_id == repo_id)
                {
                    candidate_latch.snapshot.push(InterruptedTaskSnapshot {
                        task_code: slot.task_code,
                        repo_id: repo_id.clone(),
                        active_dir: Some(dir.to_string_lossy().to_string()),
                        provider: task_provider,
                        run_id,
                        killed_pid: Some(slot.pid),
                        was_running: true,
                    });
                }
            }
        }

        store.save_quota_pause_latch(&candidate_latch)?;
        Ok(candidate_latch)
    }

    pub fn exit_quota_pause(
        store: &SqliteStore,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) -> Result<(QuotaPauseLatch, Vec<String>)> {
        let mut latch = store.get_quota_pause_latch()?;
        let now_iso = {
            use crate::traits::Clock;
            crate::traits::SystemClock::new().now_iso8601()
        };

        let mut resumed_tasks: Vec<String> = Vec::new();
        for snap in &latch.snapshot {
            let target_dir = snap
                .active_dir
                .as_deref()
                .map(PathBuf::from)
                .or_else(|| {
                    snap.repo_id.as_deref().and_then(|rid| {
                        store.get_repository(rid).ok().flatten().map(|repo| {
                            resolve_repo_active_dir(
                                Path::new(&repo.path),
                                default_repo_root,
                                default_active_dir,
                            )
                        })
                    })
                })
                .or_else(|| default_active_dir.map(Path::to_path_buf));

            let mut is_terminal = false;
            if let Some(ref dir) = target_dir {
                let index_path = dir.join("index.json");
                if index_path.is_file() {
                    let orch =
                        super::orchestrator::ExecutionOrchestrator::for_index_path(&index_path);
                    if let Ok(tasks) = orch.load_existing_tasks() {
                        if let Some(entry) =
                            tasks.iter().find(|t| t.code.as_str() == snap.task_code)
                        {
                            is_terminal = entry.archived
                                || entry.deleted_at.is_some()
                                || entry.status.lifecycle() == crate::model::TaskStatus::Completed;
                            if !is_terminal {
                                let _ = orch.clear_paused(entry.code.clone());
                            }
                        } else {
                            is_terminal = true;
                        }
                    }
                }
            }

            if !is_terminal {
                if let Ok(tc) = crate::model::TaskCode::new(&snap.task_code) {
                    let enqueue_dir = target_dir.as_deref().unwrap_or_else(|| Path::new("."));
                    let _ = super::orchestrator::ExecutionOrchestrator::for_dir(
                        enqueue_dir,
                        Some(store),
                    )
                    .enqueue_task(tc, snap.repo_id.clone());
                }
                if !resumed_tasks.contains(&snap.task_code) {
                    resumed_tasks.push(snap.task_code.clone());
                }
            }
        }

        latch.active = false;
        latch.until = Some(now_iso);
        latch.snapshot.clear();
        store.save_quota_pause_latch(&latch)?;

        if let Some(flag) = queue_wake {
            flag.store(true, Ordering::Release);
        }

        Ok((latch, resumed_tasks))
    }

    pub fn tick_quota_pause_at(
        db: Option<&SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
        now_unix_secs: u64,
        force_probe: bool,
    ) {
        let Some(store) = db else {
            return;
        };
        let _guard = ExecutionCoordinator::default_shared().lock();
        let Ok(settings) = store.get_app_settings() else {
            return;
        };
        let config: &QuotaPauseConfig = &settings.quota_pause;
        let current_latch = store.get_quota_pause_latch().unwrap_or_default();

        if !config.enabled {
            if current_latch.active
                && matches!(current_latch.source.as_str(), "hour_window" | "finops")
                && config.auto_resume
            {
                let _ = Self::exit_quota_pause(store, active_dir, repo_root, queue_wake);
            }
            return;
        }

        let mut window_providers: Vec<String> = Vec::new();
        let mut window_reasons: Vec<String> = Vec::new();
        let mut finops_providers: Vec<String> = Vec::new();
        let mut finops_reasons: Vec<String> = Vec::new();
        let mut finops_summaries: Vec<String> = Vec::new();
        let mut recovered_finops_providers: HashSet<String> = HashSet::new();

        for (provider, policy) in [("gemini", &config.gemini), ("cursor", &config.cursor)] {
            match policy.mode.as_str() {
                "hour_window" => {
                    if is_within_local_hour_window(
                        now_unix_secs,
                        &policy.window_start,
                        &policy.window_end,
                        policy.utc_offset_minutes,
                    ) {
                        window_providers.push(provider.to_string());
                        window_reasons.push(format!(
                            "{provider} hour window {}-{} active",
                            policy.window_start, policy.window_end
                        ));
                    }
                }
                "finops" => {
                    let due = force_probe
                        || finops_probe_tracker()
                            .lock()
                            .ok()
                            .and_then(|map| map.get(provider).copied())
                            .map_or(true, |last| {
                                now_unix_secs.saturating_sub(last) >= config.finops_poll_sec
                            });
                    if due {
                        if let Ok(mut map) = finops_probe_tracker().lock() {
                            map.insert(provider.to_string(), now_unix_secs);
                        }
                        if let Some(obs) = probe_provider_quota(provider, policy, repo_root) {
                            if obs.is_exhausted
                                || obs.remaining_pct <= f64::from(policy.min_remaining_pct)
                            {
                                finops_providers.push(provider.to_string());
                                finops_reasons.push(format!(
                                    "FinOps quota threshold reached for {provider} ({:.1}% <= {}%): {}",
                                    obs.remaining_pct, policy.min_remaining_pct, obs.summary
                                ));
                                finops_summaries.push(obs.summary);
                            } else {
                                recovered_finops_providers.insert(provider.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if !finops_providers.is_empty() {
            let mut combined = finops_providers;
            for wp in window_providers {
                if !combined.contains(&wp) {
                    combined.push(wp);
                }
            }
            let mut reasons = finops_reasons;
            reasons.extend(window_reasons);
            let need_enter =
                !current_latch.active || combined.iter().any(|p| !current_latch.blocks_provider(p));
            if need_enter {
                let _ = Self::enter_quota_pause(
                    store,
                    active_dir,
                    repo_root,
                    &combined,
                    &reasons.join("; "),
                    "finops",
                    Some(finops_summaries.join("; ")),
                );
            }
            return;
        }

        if !window_providers.is_empty() {
            let need_enter = !current_latch.active
                || window_providers
                    .iter()
                    .any(|p| !current_latch.blocks_provider(p));
            if need_enter {
                let _ = Self::enter_quota_pause(
                    store,
                    active_dir,
                    repo_root,
                    &window_providers,
                    &window_reasons.join("; "),
                    "hour_window",
                    None,
                );
            }
            return;
        }

        if current_latch.active && config.auto_resume {
            let finops_recovered = current_latch.source == "finops"
                && !current_latch.providers.is_empty()
                && current_latch
                    .providers
                    .iter()
                    .all(|p| recovered_finops_providers.contains(p));
            if current_latch.source == "hour_window" || finops_recovered {
                let _ = Self::exit_quota_pause(store, active_dir, repo_root, queue_wake);
            }
        }
    }

    pub(super) fn tick_quota_pause(
        db: Option<&SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) {
        let now_unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self::tick_quota_pause_at(db, active_dir, repo_root, queue_wake, now_unix_secs, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_hour_window_daytime_and_overnight() {
        let noon_utc = 12 * 3600;
        assert!(is_within_local_hour_window(noon_utc, "09:00", "17:00", 0));
        assert!(!is_within_local_hour_window(
            8 * 3600 + 59 * 60,
            "09:00",
            "17:00",
            0
        ));
        assert!(!is_within_local_hour_window(17 * 3600, "09:00", "17:00", 0));

        assert!(is_within_local_hour_window(23 * 3600, "22:00", "06:00", 0));
        assert!(is_within_local_hour_window(2 * 3600, "22:00", "06:00", 0));
        assert!(!is_within_local_hour_window(12 * 3600, "22:00", "06:00", 0));

        let sydney_offset = 600;
        let midnight_utc = 0;
        assert!(is_within_local_hour_window(
            midnight_utc,
            "09:00",
            "17:00",
            sydney_offset
        ));
    }

    #[test]
    fn test_parse_quota_probe_output_variants() {
        let agy_json = r#"{
            "models": [
                {"label": "Gemini 2.5 Pro", "remainingPercentage": 6.5, "isExhausted": false},
                {"label": "Tab Autocomplete", "remainingPercentage": 95.0, "isAutocompleteOnly": true}
            ]
        }"#;
        let obs = parse_quota_probe_output("gemini", agy_json).expect("parse agy json");
        assert!((obs.remaining_pct - 6.5).abs() < 1e-6);
        assert!(!obs.is_exhausted);
        assert!(obs.summary.contains("Gemini 2.5 Pro"));

        let cursor_json = r#"{"used": 480, "limit": 500}"#;
        let obs_cursor =
            parse_quota_probe_output("cursor", cursor_json).expect("parse cursor json");
        assert!((obs_cursor.remaining_pct - 4.0).abs() < 1e-6);
        assert!(!obs_cursor.is_exhausted);
        assert!(obs_cursor.summary.contains("480/500"));

        let text_out = "Quota status: 8.5% remaining";
        let obs_text = parse_quota_probe_output("gemini", text_out).expect("parse text");
        assert!((obs_text.remaining_pct - 8.5).abs() < 1e-6);
    }
}
