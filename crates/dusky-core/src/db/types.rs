use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use thiserror::Error;

/// Typed domain error returned by SQLite store mutation operations (repository and schedule CRUD).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StoreMutationError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Internal(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRunRecord {
    pub id: i64,
    pub run_id: String,
    pub task_code: String,
    pub slug: String,
    pub status: String,
    pub provider: String,
    pub model: Option<String>,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub duration_ms: Option<i64>,
}

/// Record of an individual SDLC phase log within a task run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhaseLogRecord {
    pub id: i64,
    pub run_id: String,
    pub task_code: String,
    pub phase: String,
    pub status: String,
    pub verdict: Option<String>,
    pub log_output: Option<String>,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub duration_ms: Option<i64>,
}

/// Latest persisted text artifact from a task workspace, independent of run history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskArtifact {
    pub path: String,
    pub content: String,
    #[serde(default)]
    pub modified_ms: i64,
}

/// Parameters to start a new task execution run.
#[derive(Debug, Clone)]
pub struct NewRunParams<'a> {
    pub run_id: &'a str,
    pub task_code: &'a str,
    pub slug: &'a str,
    pub provider: &'a str,
    pub model: Option<&'a str>,
    pub started_at: &'a str,
}

/// Parameters to record a phase log entry.
#[derive(Debug, Clone)]
pub struct NewPhaseLogParams<'a> {
    pub run_id: &'a str,
    pub task_code: &'a str,
    pub phase: &'a str,
    pub status: &'a str,
    pub verdict: Option<&'a str>,
    pub log_output: Option<&'a str>,
    pub started_at: &'a str,
    pub completed_at: Option<&'a str>,
    pub duration_ms: Option<i64>,
}

/// Record of operator steering commentary targeting subsequent phases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhaseCommentaryRecord {
    pub id: i64,
    pub task_code: String,
    pub target_phase: String,
    pub commentary: String,
    pub author: String,
    pub created_at: String,
    pub consumed: bool,
}

/// Parameters to insert operator steering commentary.
#[derive(Debug, Clone)]
pub struct NewCommentaryParams<'a> {
    pub task_code: &'a str,
    pub target_phase: &'a str,
    pub commentary: &'a str,
    pub author: &'a str,
    pub created_at: &'a str,
}

/// Summary metrics for an individual SDLC phase within a task run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhaseTimingSummary {
    pub phase: String,
    pub status: String,
    pub verdict: Option<String>,
    pub duration_ms: Option<i64>,
    pub started_at: String,
    pub completed_at: Option<String>,
}

/// Aggregated execution analytics for a task across its runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskExecutionAnalytics {
    pub task_code: String,
    pub total_runs: usize,
    pub total_duration_ms: i64,
    pub latest_status: Option<String>,
    pub phase_timings: Vec<PhaseTimingSummary>,
}

/// Per-stage FinOps token and cost record returned by `/api/tasks/:code/finops`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinOpsPhaseEntry {
    pub id: i64,
    pub run_id: String,
    pub phase: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    pub started_at: String,
}

/// Aggregated FinOps summary for a single task across its recorded phases.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinOpsTaskSummary {
    pub task_code: String,
    pub runs: usize,
    pub stages_recorded: usize,
    pub models: Vec<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub has_cost: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<String>,
}

/// Workspace-wide FinOps summary returned by `GET /api/finops`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinOpsOverview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_cache_write_tokens: u64,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    pub tracked_tasks: usize,
    pub tasks: Vec<FinOpsTaskSummary>,
}

/// Raw project-local FinOps row exported for synchronization into `~/.dusky/finops.db`.
#[derive(Debug, Clone, PartialEq)]
pub struct FinOpsExportRow {
    pub run_id: String,
    pub task_code: String,
    pub phase: String,
    pub status: String,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub started_at: String,
    pub completed_at: Option<String>,
}

/// Detailed FinOps payload for a single task returned by `GET /api/tasks/:code/finops`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinOpsTaskDetail {
    pub summary: FinOpsTaskSummary,
    pub phases: Vec<FinOpsPhaseEntry>,
}

/// Persistent record of a manual gate review or verdict override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateOverrideRecord {
    pub id: i64,
    pub task_code: String,
    pub phase: String,
    pub verdict: String,
    pub reason: Option<String>,
    pub reviewer: String,
    pub created_at: String,
}

/// Parameters to insert a manual gate review record.
#[derive(Debug, Clone)]
pub struct NewGateOverrideParams<'a> {
    pub task_code: &'a str,
    pub phase: &'a str,
    pub verdict: &'a str,
    pub reason: Option<&'a str>,
    pub reviewer: &'a str,
    pub created_at: &'a str,
}

/// Persisted task lifecycle timestamps and cumulative blocked-state duration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskLifecycleMetrics {
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub blocked_since: Option<String>,
    pub blocked_duration_ms: i64,
}

/// Number of distinct pastel colours recycled across registered repositories.
pub const REPO_PASTEL_PALETTE_LEN: usize = 7;

/// Registered Git repository managed by dusky.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub color_index: u8,
    pub selected: bool,
    pub created_at: String,
}

/// Minimum allowed schedule interval in minutes.
pub const MIN_SCHEDULE_INTERVAL_MINUTES: u32 = 15;

/// Schedule cadence specification for a recurring task template.
///
/// `utc_offset_minutes` uses standard signed UTC offset minutes (e.g. `+660` for `UTC+11`,
/// `-300` for `UTC-5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleCadence {
    pub kind: String,
    #[serde(default = "default_schedule_interval_minutes")]
    pub interval_minutes: u32,
    #[serde(default = "default_schedule_time_of_day")]
    pub time_of_day: String,
    #[serde(default = "default_schedule_day_of_week")]
    pub day_of_week: u8,
    #[serde(default)]
    pub utc_offset_minutes: i32,
}

fn default_schedule_interval_minutes() -> u32 {
    60
}

fn default_schedule_time_of_day() -> String {
    "09:00".to_string()
}

fn default_schedule_day_of_week() -> u8 {
    1
}

/// Persisted scheduled task template (stored in SQLite `scheduled_tasks`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTaskRecord {
    pub id: String,
    pub title: String,
    pub description: String,
    pub priority: String,
    pub schedule: ScheduleCadence,
    pub repo_ids: Vec<String>,
    pub repo_paths: Vec<String>,
    pub enabled: bool,
    pub auto_start: bool,
    pub skip_if_active: bool,
    pub next_run_at: String,
    pub last_run_at: Option<String>,
    pub last_task_code: Option<String>,
    pub run_count: u64,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating a scheduled task template.
#[derive(Debug, Clone)]
pub struct UpsertScheduleInput {
    pub title: String,
    pub description: String,
    pub priority: String,
    pub schedule: ScheduleCadence,
    pub repo_ids: Vec<String>,
    pub repo_paths: Vec<String>,
    pub enabled: bool,
    pub auto_start: bool,
    pub skip_if_active: bool,
}

/// Declarative entry persisted in `<active_dir>/scheduled.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledJsonEntry {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_schedule_priority")]
    pub priority: String,
    pub schedule: ScheduleCadence,
    #[serde(default)]
    pub repo_paths: Vec<String>,
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
    #[serde(default = "default_true_flag")]
    pub auto_start: bool,
    #[serde(default = "default_true_flag")]
    pub skip_if_active: bool,
}

fn default_schedule_priority() -> String {
    "HIGH".to_string()
}

fn default_true_flag() -> bool {
    true
}

impl From<&ScheduledTaskRecord> for ScheduledJsonEntry {
    fn from(rec: &ScheduledTaskRecord) -> Self {
        Self {
            id: rec.id.clone(),
            title: rec.title.clone(),
            description: rec.description.clone(),
            priority: rec.priority.clone(),
            schedule: rec.schedule.clone(),
            repo_paths: rec.repo_paths.clone(),
            enabled: rec.enabled,
            auto_start: rec.auto_start,
            skip_if_active: rec.skip_if_active,
        }
    }
}

/// Root document structure for `<active_dir>/scheduled.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledJsonFile {
    #[serde(default = "default_scheduled_json_version")]
    pub version: u32,
    #[serde(default)]
    pub schedules: Vec<ScheduledJsonEntry>,
}

fn default_scheduled_json_version() -> u32 {
    1
}

fn parse_hh_mm(raw: &str) -> std::result::Result<(u32, u32), String> {
    let trimmed = raw.trim();
    let Some((h_str, m_str)) = trimmed.split_once(':') else {
        return Err(format!("time_of_day must be HH:MM, got '{trimmed}'"));
    };
    let h: u32 = h_str
        .parse()
        .map_err(|_| format!("invalid hour in time_of_day '{trimmed}'"))?;
    let m: u32 = m_str
        .parse()
        .map_err(|_| format!("invalid minute in time_of_day '{trimmed}'"))?;
    if h > 23 || m > 59 {
        return Err(format!("time_of_day out of range: '{trimmed}'"));
    }
    Ok((h, m))
}

/// Validate and normalise a schedule cadence, enforcing the 15-minute minimum interval.
pub fn validate_and_normalise_cadence(
    cadence: &ScheduleCadence,
) -> std::result::Result<ScheduleCadence, String> {
    if cadence.utc_offset_minutes < -840 || cadence.utc_offset_minutes > 840 {
        return Err("utc_offset_minutes must be between -840 and +840".to_string());
    }
    let kind = cadence.kind.trim().to_ascii_lowercase();
    match kind.as_str() {
        "interval" => {
            if cadence.interval_minutes < MIN_SCHEDULE_INTERVAL_MINUTES {
                return Err(format!(
                    "Schedule interval must be at least {MIN_SCHEDULE_INTERVAL_MINUTES} minutes"
                ));
            }
            if cadence.interval_minutes > 43_200 {
                return Err("Schedule interval cannot exceed 43200 minutes (30 days)".to_string());
            }
            Ok(ScheduleCadence {
                kind,
                interval_minutes: cadence.interval_minutes,
                time_of_day: default_schedule_time_of_day(),
                day_of_week: cadence.day_of_week.min(6),
                utc_offset_minutes: cadence.utc_offset_minutes,
            })
        }
        "hourly" => {
            let mins = if cadence.interval_minutes == 0 {
                60
            } else {
                cadence.interval_minutes
            };
            if mins < MIN_SCHEDULE_INTERVAL_MINUTES {
                return Err(format!(
                    "Schedule interval must be at least {MIN_SCHEDULE_INTERVAL_MINUTES} minutes"
                ));
            }
            if mins < 60 {
                return Err("Hourly schedule interval must be at least 60 minutes".to_string());
            }
            Ok(ScheduleCadence {
                kind,
                interval_minutes: mins,
                time_of_day: default_schedule_time_of_day(),
                day_of_week: cadence.day_of_week.min(6),
                utc_offset_minutes: cadence.utc_offset_minutes,
            })
        }
        "daily" => {
            let (h, m) = parse_hh_mm(&cadence.time_of_day)?;
            Ok(ScheduleCadence {
                kind,
                interval_minutes: 1440,
                time_of_day: format!("{h:02}:{m:02}"),
                day_of_week: cadence.day_of_week.min(6),
                utc_offset_minutes: cadence.utc_offset_minutes,
            })
        }
        "weekly" => {
            let (h, m) = parse_hh_mm(&cadence.time_of_day)?;
            if cadence.day_of_week > 6 {
                return Err("day_of_week must be 0 (Sun) through 6 (Sat)".to_string());
            }
            Ok(ScheduleCadence {
                kind,
                interval_minutes: 10_080,
                time_of_day: format!("{h:02}:{m:02}"),
                day_of_week: cadence.day_of_week,
                utc_offset_minutes: cadence.utc_offset_minutes,
            })
        }
        _ => Err(format!(
            "Unsupported schedule kind '{}'; expected interval, hourly, daily, or weekly",
            cadence.kind
        )),
    }
}

/// Compute the next UTC unix timestamp (seconds) strictly after `now_unix` for `cadence`.
pub fn compute_next_run_unix_secs(now_unix: u64, cadence: &ScheduleCadence) -> u64 {
    let offset_secs = i64::from(cadence.utc_offset_minutes) * 60;
    match cadence.kind.as_str() {
        "interval" | "hourly" => {
            let mins = u64::from(cadence.interval_minutes.max(MIN_SCHEDULE_INTERVAL_MINUTES));
            now_unix.saturating_add(mins * 60)
        }
        "daily" => {
            let (h, m) = parse_hh_mm(&cadence.time_of_day).unwrap_or((9, 0));
            let local_now = (now_unix as i64).saturating_add(offset_secs);
            let local_day_start = local_now.div_euclid(86_400) * 86_400;
            let mut target_local = local_day_start + i64::from(h) * 3600 + i64::from(m) * 60;
            if target_local <= local_now {
                target_local += 86_400;
            }
            target_local.saturating_sub(offset_secs).max(0) as u64
        }
        "weekly" => {
            let (h, m) = parse_hh_mm(&cadence.time_of_day).unwrap_or((9, 0));
            let local_now = (now_unix as i64).saturating_add(offset_secs);
            let local_days = local_now.div_euclid(86_400);
            // 1970-01-01 was Thursday (4 where 0=Sun..6=Sat).
            let current_dow = (local_days + 4).rem_euclid(7) as u8;
            let target_dow = cadence.day_of_week.min(6);
            let delta_days = i64::from((target_dow + 7 - current_dow) % 7);
            let mut target_local =
                (local_days + delta_days) * 86_400 + i64::from(h) * 3600 + i64::from(m) * 60;
            if target_local <= local_now {
                target_local += 7 * 86_400;
            }
            target_local.saturating_sub(offset_secs).max(0) as u64
        }
        _ => now_unix.saturating_add(u64::from(MIN_SCHEDULE_INTERVAL_MINUTES) * 60),
    }
}

/// Compute the next ISO-8601 UTC timestamp strictly after `now_iso` for `cadence`.
pub fn compute_next_run_iso(now_iso: &str, cadence: &ScheduleCadence) -> String {
    let now_unix =
        crate::traits::SystemClock::parse_iso8601_to_unix_secs(now_iso).unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });
    let next_unix = compute_next_run_unix_secs(now_unix, cadence);
    crate::traits::SystemClock::format_unix_secs(next_unix)
}

/// Expand a leading `~` or `~/` path prefix against the current user's home directory.
pub fn expand_leading_tilde(raw_path: &str) -> std::result::Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed == "~" {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| "cannot expand '~': HOME environment variable is not set".to_string())?;
        return Ok(PathBuf::from(home));
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| {
                "cannot expand '~/': HOME environment variable is not set".to_string()
            })?;
        return Ok(PathBuf::from(home).join(rest));
    }
    Ok(PathBuf::from(trimmed))
}

/// Validate that `raw_path` points to an existing Git project directory (containing `.git` file or dir),
/// expanding a leading `~/` against the user's home directory, and return its canonicalised filesystem path.
pub fn validate_git_repo_dir(raw_path: &str) -> std::result::Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("repository path must not be empty".to_string());
    }
    let expanded = expand_leading_tilde(trimmed)?;
    let path = expanded.as_path();
    if !path.exists() {
        return Err(format!("repository path does not exist: {trimmed}"));
    }
    if !path.is_dir() {
        return Err(format!("repository path is not a directory: {trimmed}"));
    }
    if !path.join(".git").exists() {
        return Err(format!(
            "repository path is not a Git repository (missing .git): {trimmed}"
        ));
    }
    std::fs::canonicalize(path)
        .map_err(|e| format!("failed to canonicalise repository path '{trimmed}': {e}"))
}

/// Derive a clean, bounded (`1..=64` chars) ASCII kebab-case task slug from a human title.
pub fn derive_slug_from_title(title: &str) -> std::result::Result<String, String> {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !slug.is_empty() && !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        return Err("unable to derive a valid slug from title".to_string());
    }
    Ok(slug)
}

pub(crate) fn repository_id_for_path(canonical_path: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in canonical_path.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("repo-{hash:016x}")
}

/// Persisted decomposition linkage and scope metadata for a task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDecompositionMeta {
    pub parent_code: Option<String>,
    pub scope: Option<String>,
}

/// Persistent runtime settings for Dusky Web Mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: String,
    pub parallelism: usize,
    pub provider: String,
    #[serde(default)]
    pub provider_settings: BTreeMap<String, String>,
    #[serde(default)]
    pub provider_args: BTreeMap<String, String>,
    #[serde(default = "default_archive_days")]
    pub archive_days: u32,
    #[serde(default = "default_auto_archive")]
    pub auto_archive: bool,
    #[serde(default = "default_auto_cleanup_worktrees")]
    pub auto_cleanup_worktrees: bool,
    #[serde(default = "default_worktree_cleanup_days")]
    pub worktree_cleanup_days: u32,
    #[serde(default = "default_session_mode")]
    pub session_mode: String,
    #[serde(default)]
    pub mcp_all_phases: bool,
    #[serde(default = "default_observation_mode")]
    pub observation_mode: String,
    #[serde(default = "default_auto_decompose")]
    pub auto_decompose: bool,
    #[serde(default)]
    pub auto_queue_dependencies: bool,
}

pub fn default_auto_decompose() -> bool {
    true
}

pub fn default_observation_mode() -> String {
    crate::model::ObservationMode::default()
        .as_str()
        .to_string()
}

pub fn default_archive_days() -> u32 {
    3
}

pub fn default_auto_archive() -> bool {
    true
}

pub fn default_worktree_cleanup_days() -> u32 {
    3
}

pub fn default_auto_cleanup_worktrees() -> bool {
    true
}

pub fn default_session_mode() -> String {
    crate::provider::SessionMode::default().as_str().to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "light".to_string(),
            parallelism: 1,
            provider: "gemini".to_string(),
            provider_settings: BTreeMap::new(),
            provider_args: BTreeMap::new(),
            archive_days: 3,
            auto_archive: true,
            auto_cleanup_worktrees: true,
            worktree_cleanup_days: 3,
            session_mode: default_session_mode(),
            mcp_all_phases: false,
            observation_mode: default_observation_mode(),
            auto_decompose: default_auto_decompose(),
            auto_queue_dependencies: false,
        }
    }
}

/// Actionable diagnostic for a persisted lifecycle timestamp that failed strict validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidLifecycleTimestamp {
    pub task_code: String,
    pub field: String,
    pub raw_value: String,
    pub reason: String,
}

/// Detailed outcome of a recycle-bin retention purge pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinPurgeReport {
    pub purged: Vec<(String, String)>,
    pub skipped_invalid: Vec<InvalidLifecycleTimestamp>,
}

/// Detailed outcome of an automatic archival pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoArchiveReport {
    pub archived_count: usize,
    pub skipped_invalid: Vec<InvalidLifecycleTimestamp>,
}
