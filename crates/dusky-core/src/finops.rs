//! Global FinOps telemetry store (`~/.dusky/finops.db`).
//!
//! Persists per-stage token and USD cost telemetry across every project in a
//! single owner-only (`0600`) SQLite WAL database under `~/.dusky/finops.db`,
//! enabling both project-scoped and cross-project global FinOps reporting from
//! whichever workspace `dusky` is currently serving.
//!
//! Tests and advanced setups may override the path via `DUSKY_FINOPS_DB_PATH`
//! (or disable global persistence with `DUSKY_FINOPS_DB_PATH=disabled`).

use crate::db::{
    FinOpsOverview, FinOpsPhaseEntry, FinOpsTaskDetail, FinOpsTaskSummary, SqliteStore,
};
use crate::error::{OrchestratorError, Result};
use crate::provider::TokenUsage;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Environment variable overriding the default `~/.dusky/finops.db` path.
pub const FINOPS_DB_PATH_ENV: &str = "DUSKY_FINOPS_DB_PATH";

/// Aggregated FinOps summary for a single project stored in `~/.dusky/finops.db`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinOpsProjectSummary {
    pub project_root: String,
    pub project_name: String,
    pub is_current_project: bool,
    pub tracked_tasks: usize,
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

/// Cross-project FinOps overview returned by `GET /api/finops?scope=global`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalFinOpsOverview {
    pub scope: String,
    pub store_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_project_root: Option<String>,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_cache_write_tokens: u64,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    pub has_cost: bool,
    pub tracked_projects: usize,
    pub tracked_tasks: usize,
    pub projects: Vec<FinOpsProjectSummary>,
}

impl GlobalFinOpsOverview {
    pub fn empty(store_path: String, current_project_root: Option<String>) -> Self {
        Self {
            scope: "global".to_string(),
            store_path,
            current_project_root,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_cache_read_tokens: 0,
            total_cache_write_tokens: 0,
            total_tokens: 0,
            total_cost_usd: 0.0,
            has_cost: false,
            tracked_projects: 0,
            tracked_tasks: 0,
            projects: Vec::new(),
        }
    }
}

/// Parameters for recording a single stage FinOps event in `~/.dusky/finops.db`.
#[derive(Debug, Clone)]
pub struct NewGlobalFinOpsEvent<'a> {
    pub project_root: &'a Path,
    pub run_id: &'a str,
    pub task_code: &'a str,
    pub phase: &'a str,
    pub status: &'a str,
    pub model: Option<&'a str>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub started_at: &'a str,
    pub completed_at: Option<&'a str>,
}

/// Resolve the active global FinOps database path given explicit override and home dir.
pub fn resolve_finops_db_path_from(
    override_env: Option<&str>,
    home_dir: Option<&str>,
) -> Option<PathBuf> {
    if let Some(raw) = override_env {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("disabled")
        {
            return None;
        }
        return Some(PathBuf::from(trimmed));
    }
    let home = home_dir.map(str::trim).filter(|s| !s.is_empty())?;
    Some(PathBuf::from(home).join(".dusky").join("finops.db"))
}

/// Resolve the active global FinOps database path:
/// - `DUSKY_FINOPS_DB_PATH` if set (`"disabled"` / `"none"` opts out),
/// - otherwise `$HOME/.dusky/finops.db` (or `%USERPROFILE%\.dusky\finops.db`).
///
/// Under `#[cfg(test)]`, returns `None` when `DUSKY_FINOPS_DB_PATH` is unset so
/// unit tests never read or pollute the operator's real `~/.dusky/finops.db`.
pub fn resolve_finops_db_path() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var(FINOPS_DB_PATH_ENV) {
        return resolve_finops_db_path_from(Some(&override_path), None);
    }
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        let home = std::env::var("HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("USERPROFILE")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        resolve_finops_db_path_from(None, home.as_deref())
    }
}

/// Canonicalise a repository root into a stable `(project_root, project_name)` pair.
pub fn canonical_project_identity(repo_root: &Path) -> (String, String) {
    let resolved = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let root_str = resolved.to_string_lossy().to_string();
    let name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| root_str.clone());
    (root_str, name)
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(OrchestratorError::Io {
                    context: path.display().to_string(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "Refusing to access symlinked FinOps store path: {}",
                            path.display()
                        ),
                    ),
                });
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(OrchestratorError::Io {
            context: path.display().to_string(),
            source: e,
        }),
    }
}

/// Thread-safe handle to the global `~/.dusky/finops.db` SQLite store.
#[derive(Clone)]
pub struct GlobalFinOpsStore {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl GlobalFinOpsStore {
    /// Open or create the global FinOps SQLite database at `path` with owner-only
    /// permissions (`0700` parent directory, `0600` database file on Unix).
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                ensure_not_symlink(parent)?;
                fs::create_dir_all(parent).map_err(|e| OrchestratorError::Io {
                    context: parent.display().to_string(),
                    source: e,
                })?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
                }
            }
        }
        ensure_not_symlink(path)?;

        let conn = Connection::open(path).map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to open global FinOps database {}: {e}",
                path.display()
            ))
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }

        conn.execute_batch(
            r#"
            PRAGMA busy_timeout = 5000;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS finops_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_root TEXT NOT NULL,
                project_name TEXT NOT NULL,
                run_id TEXT NOT NULL,
                task_code TEXT NOT NULL,
                phase TEXT NOT NULL,
                status TEXT NOT NULL,
                model TEXT,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_write_tokens INTEGER NOT NULL DEFAULT 0,
                cost_usd REAL,
                duration_ms INTEGER,
                started_at TEXT NOT NULL,
                completed_at TEXT
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_finops_events_unique
                ON finops_events(project_root, run_id, task_code, phase, started_at);
            CREATE INDEX IF NOT EXISTS idx_finops_events_project
                ON finops_events(project_root, task_code);
            CREATE INDEX IF NOT EXISTS idx_finops_events_started
                ON finops_events(started_at DESC);
            "#,
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to initialise global FinOps schema at {}: {e}",
                path.display()
            ))
        })?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        })
    }

    /// Open the default `~/.dusky/finops.db` (or `DUSKY_FINOPS_DB_PATH`), returning
    /// `Ok(None)` when disabled or no home directory is available.
    pub fn open_default() -> Result<Option<Self>> {
        match resolve_finops_db_path() {
            Some(path) => Ok(Some(Self::open(&path)?)),
            None => Ok(None),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Idempotently upsert a single FinOps phase event into `~/.dusky/finops.db`.
    pub fn record_event(&self, event: NewGlobalFinOpsEvent<'_>) -> Result<()> {
        let (project_root, project_name) = canonical_project_identity(event.project_root);
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on global FinOps database".to_string())
        })?;

        conn.execute(
            r#"
            INSERT INTO finops_events (
                project_root, project_name, run_id, task_code, phase, status, model,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                cost_usd, duration_ms, started_at, completed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
            ON CONFLICT(project_root, run_id, task_code, phase, started_at) DO UPDATE SET
                project_name = excluded.project_name,
                status = excluded.status,
                model = COALESCE(excluded.model, finops_events.model),
                input_tokens = excluded.input_tokens,
                output_tokens = excluded.output_tokens,
                cache_read_tokens = excluded.cache_read_tokens,
                cache_write_tokens = excluded.cache_write_tokens,
                cost_usd = excluded.cost_usd,
                duration_ms = COALESCE(excluded.duration_ms, finops_events.duration_ms),
                completed_at = COALESCE(excluded.completed_at, finops_events.completed_at)
            "#,
            params![
                project_root,
                project_name,
                event.run_id,
                event.task_code,
                event.phase,
                event.status,
                event.model,
                event.input_tokens as i64,
                event.output_tokens as i64,
                event.cache_read_tokens as i64,
                event.cache_write_tokens as i64,
                event.cost_usd,
                event.duration_ms,
                event.started_at,
                event.completed_at,
            ],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to record global FinOps event: {e}"))
        })?;

        Ok(())
    }

    /// Record a `TokenUsage` struct into `~/.dusky/finops.db` if it contains any token
    /// or cost telemetry. Returns `Ok(true)` if persisted, `Ok(false)` if skipped.
    #[allow(clippy::too_many_arguments)]
    pub fn record_usage(
        &self,
        project_root: &Path,
        run_id: &str,
        task_code: &str,
        phase: &str,
        status: &str,
        duration_ms: Option<i64>,
        started_at: &str,
        completed_at: Option<&str>,
        usage: &TokenUsage,
    ) -> Result<bool> {
        let resolved_cost = usage.resolved_cost_usd();
        let has_tokens = usage.total_tokens() > 0;
        if !has_tokens && resolved_cost.is_none() {
            return Ok(false);
        }

        self.record_event(NewGlobalFinOpsEvent {
            project_root,
            run_id,
            task_code,
            phase,
            status,
            model: usage.model.as_deref(),
            input_tokens: usage.input_tokens.unwrap_or(0),
            output_tokens: usage.output_tokens.unwrap_or(0),
            cache_read_tokens: usage.cache_read_tokens.unwrap_or(0),
            cache_write_tokens: usage.cache_write_tokens.unwrap_or(0),
            cost_usd: resolved_cost,
            duration_ms,
            started_at,
            completed_at,
        })?;
        Ok(true)
    }

    /// Idempotently backfill FinOps phase rows from a project-local `SqliteStore` into
    /// `~/.dusky/finops.db` in a single atomic SQLite transaction. Existing rows with the
    /// same `(project_root, run_id, task_code, phase, started_at)` are updated cleanly
    /// without duplication.
    pub fn sync_from_project_db(
        &self,
        project_root: &Path,
        project_db: &SqliteStore,
    ) -> Result<usize> {
        let rows = project_db.query_finops_export_rows()?;
        if rows.is_empty() {
            return Ok(0);
        }

        let (canon_root, project_name) = canonical_project_identity(project_root);
        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on global FinOps database".to_string())
        })?;
        let tx = conn.transaction().map_err(|e| {
            OrchestratorError::Database(format!("Failed to begin global FinOps sync tx: {e}"))
        })?;

        let mut synced = 0usize;
        {
            let mut stmt = tx
                .prepare_cached(
                    r#"
                    INSERT INTO finops_events (
                        project_root, project_name, run_id, task_code, phase, status, model,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        cost_usd, duration_ms, started_at, completed_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                    ON CONFLICT(project_root, run_id, task_code, phase, started_at) DO UPDATE SET
                        project_name = excluded.project_name,
                        status = excluded.status,
                        model = COALESCE(excluded.model, finops_events.model),
                        input_tokens = excluded.input_tokens,
                        output_tokens = excluded.output_tokens,
                        cache_read_tokens = excluded.cache_read_tokens,
                        cache_write_tokens = excluded.cache_write_tokens,
                        cost_usd = excluded.cost_usd,
                        duration_ms = COALESCE(excluded.duration_ms, finops_events.duration_ms),
                        completed_at = COALESCE(excluded.completed_at, finops_events.completed_at)
                    "#,
                )
                .map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to prepare global FinOps sync statement: {e}"
                    ))
                })?;

            for row in rows {
                stmt.execute(params![
                    canon_root,
                    project_name,
                    row.run_id,
                    row.task_code,
                    row.phase,
                    row.status,
                    row.model,
                    row.input_tokens as i64,
                    row.output_tokens as i64,
                    row.cache_read_tokens as i64,
                    row.cache_write_tokens as i64,
                    row.cost_usd,
                    row.duration_ms,
                    row.started_at,
                    row.completed_at,
                ])
                .map_err(|e| {
                    OrchestratorError::Database(format!("Failed to sync global FinOps row: {e}"))
                })?;
                synced += 1;
            }
        }

        tx.commit().map_err(|e| {
            OrchestratorError::Database(format!("Failed to commit global FinOps sync tx: {e}"))
        })?;
        Ok(synced)
    }

    /// Aggregate cross-project FinOps totals and per-project summaries from `~/.dusky/finops.db`.
    pub fn query_global_overview(
        &self,
        current_project_root: Option<&Path>,
    ) -> Result<GlobalFinOpsOverview> {
        let current_canonical = current_project_root.map(|p| canonical_project_identity(p).0);
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on global FinOps database".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT
                    project_root, project_name, run_id, task_code, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    cost_usd, started_at
                FROM finops_events
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to prepare global FinOps overview query: {e}"
                ))
            })?;

        #[derive(Default)]
        struct ProjectAcc {
            project_name: String,
            tasks: BTreeSet<String>,
            runs: BTreeSet<String>,
            stages_recorded: usize,
            models: BTreeSet<String>,
            input_tokens: u64,
            output_tokens: u64,
            cache_read_tokens: u64,
            cache_write_tokens: u64,
            cost_usd: f64,
            has_cost: bool,
            last_activity: Option<String>,
        }

        let mut per_project: BTreeMap<String, ProjectAcc> = BTreeMap::new();
        let mut total_input = 0u64;
        let mut total_output = 0u64;
        let mut total_cache_read = 0u64;
        let mut total_cache_write = 0u64;
        let mut total_cost = 0.0f64;
        let mut any_cost = false;

        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, Option<f64>>(9)?,
                    row.get::<_, String>(10)?,
                ))
            })
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute global FinOps overview query: {e}"
                ))
            })?;

        for row_res in rows {
            let (
                project_root,
                project_name,
                run_id,
                task_code,
                model,
                in_tok,
                out_tok,
                cr_tok,
                cw_tok,
                cost,
                started_at,
            ) = row_res.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read global FinOps row: {e}"))
            })?;

            let in_u = in_tok.max(0) as u64;
            let out_u = out_tok.max(0) as u64;
            let cr_u = cr_tok.max(0) as u64;
            let cw_u = cw_tok.max(0) as u64;

            total_input = total_input.saturating_add(in_u);
            total_output = total_output.saturating_add(out_u);
            total_cache_read = total_cache_read.saturating_add(cr_u);
            total_cache_write = total_cache_write.saturating_add(cw_u);
            if let Some(c) = cost {
                total_cost += c;
                any_cost = true;
            }

            let acc = per_project.entry(project_root).or_default();
            if acc.project_name.is_empty() {
                acc.project_name = project_name;
            }
            acc.tasks.insert(task_code);
            acc.runs.insert(run_id);
            acc.stages_recorded += 1;
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                acc.models.insert(m);
            }
            acc.input_tokens = acc.input_tokens.saturating_add(in_u);
            acc.output_tokens = acc.output_tokens.saturating_add(out_u);
            acc.cache_read_tokens = acc.cache_read_tokens.saturating_add(cr_u);
            acc.cache_write_tokens = acc.cache_write_tokens.saturating_add(cw_u);
            if let Some(c) = cost {
                acc.cost_usd += c;
                acc.has_cost = true;
            }
            if acc
                .last_activity
                .as_deref()
                .map(|prev| started_at.as_str() > prev)
                .unwrap_or(true)
            {
                acc.last_activity = Some(started_at);
            }
        }

        let mut total_tasks = 0usize;
        let mut projects: Vec<FinOpsProjectSummary> = per_project
            .into_iter()
            .map(|(project_root, acc)| {
                let total_tokens = acc
                    .input_tokens
                    .saturating_add(acc.output_tokens)
                    .saturating_add(acc.cache_read_tokens)
                    .saturating_add(acc.cache_write_tokens);
                let tracked_tasks = acc.tasks.len();
                total_tasks += tracked_tasks;
                let is_current_project = current_canonical
                    .as_deref()
                    .map(|cur| cur == project_root)
                    .unwrap_or(false);
                FinOpsProjectSummary {
                    project_root,
                    project_name: acc.project_name,
                    is_current_project,
                    tracked_tasks,
                    runs: acc.runs.len(),
                    stages_recorded: acc.stages_recorded,
                    models: acc.models.into_iter().collect(),
                    input_tokens: acc.input_tokens,
                    output_tokens: acc.output_tokens,
                    cache_read_tokens: acc.cache_read_tokens,
                    cache_write_tokens: acc.cache_write_tokens,
                    total_tokens,
                    cost_usd: acc.cost_usd,
                    has_cost: acc.has_cost,
                    last_activity: acc.last_activity,
                }
            })
            .collect();

        projects.sort_by(|a, b| {
            b.cost_usd
                .partial_cmp(&a.cost_usd)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
                .then_with(|| a.project_name.cmp(&b.project_name))
        });

        let total_tokens = total_input
            .saturating_add(total_output)
            .saturating_add(total_cache_read)
            .saturating_add(total_cache_write);

        Ok(GlobalFinOpsOverview {
            scope: "global".to_string(),
            store_path: self.path.display().to_string(),
            current_project_root: current_canonical,
            total_input_tokens: total_input,
            total_output_tokens: total_output,
            total_cache_read_tokens: total_cache_read,
            total_cache_write_tokens: total_cache_write,
            total_tokens,
            total_cost_usd: total_cost,
            has_cost: any_cost,
            tracked_projects: projects.len(),
            tracked_tasks: total_tasks,
            projects,
        })
    }

    /// Query per-task FinOps totals for a specific project from `~/.dusky/finops.db`.
    pub fn query_project_overview(&self, project_root: &str) -> Result<FinOpsOverview> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on global FinOps database".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT
                    project_name, task_code, run_id, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    cost_usd, started_at
                FROM finops_events
                WHERE project_root = ?1
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to prepare global project FinOps query: {e}"
                ))
            })?;

        #[derive(Default)]
        struct TaskAcc {
            runs: BTreeSet<String>,
            stages_recorded: usize,
            models: BTreeSet<String>,
            input_tokens: u64,
            output_tokens: u64,
            cache_read_tokens: u64,
            cache_write_tokens: u64,
            cost_usd: f64,
            has_cost: bool,
            last_activity: Option<String>,
        }

        let mut project_name: Option<String> = None;
        let mut per_task: BTreeMap<String, TaskAcc> = BTreeMap::new();
        let mut total_input = 0u64;
        let mut total_output = 0u64;
        let mut total_cache_read = 0u64;
        let mut total_cache_write = 0u64;
        let mut total_cost = 0.0f64;

        let rows = stmt
            .query_map(params![project_root], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<f64>>(8)?,
                    row.get::<_, String>(9)?,
                ))
            })
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute global project FinOps query: {e}"
                ))
            })?;

        for row_res in rows {
            let (
                pname,
                task_code,
                run_id,
                model,
                in_tok,
                out_tok,
                cr_tok,
                cw_tok,
                cost,
                started_at,
            ) = row_res.map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to read global project FinOps row: {e}"
                ))
            })?;

            if project_name.is_none() {
                project_name = Some(pname);
            }
            let in_u = in_tok.max(0) as u64;
            let out_u = out_tok.max(0) as u64;
            let cr_u = cr_tok.max(0) as u64;
            let cw_u = cw_tok.max(0) as u64;

            total_input = total_input.saturating_add(in_u);
            total_output = total_output.saturating_add(out_u);
            total_cache_read = total_cache_read.saturating_add(cr_u);
            total_cache_write = total_cache_write.saturating_add(cw_u);
            if let Some(c) = cost {
                total_cost += c;
            }

            let acc = per_task.entry(task_code).or_default();
            acc.runs.insert(run_id);
            acc.stages_recorded += 1;
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                acc.models.insert(m);
            }
            acc.input_tokens = acc.input_tokens.saturating_add(in_u);
            acc.output_tokens = acc.output_tokens.saturating_add(out_u);
            acc.cache_read_tokens = acc.cache_read_tokens.saturating_add(cr_u);
            acc.cache_write_tokens = acc.cache_write_tokens.saturating_add(cw_u);
            if let Some(c) = cost {
                acc.cost_usd += c;
                acc.has_cost = true;
            }
            if acc
                .last_activity
                .as_deref()
                .map(|prev| started_at.as_str() > prev)
                .unwrap_or(true)
            {
                acc.last_activity = Some(started_at);
            }
        }

        let mut tasks: Vec<FinOpsTaskSummary> = per_task
            .into_iter()
            .map(|(task_code, acc)| {
                let total_tokens = acc
                    .input_tokens
                    .saturating_add(acc.output_tokens)
                    .saturating_add(acc.cache_read_tokens)
                    .saturating_add(acc.cache_write_tokens);
                FinOpsTaskSummary {
                    task_code,
                    runs: acc.runs.len(),
                    stages_recorded: acc.stages_recorded,
                    models: acc.models.into_iter().collect(),
                    input_tokens: acc.input_tokens,
                    output_tokens: acc.output_tokens,
                    cache_read_tokens: acc.cache_read_tokens,
                    cache_write_tokens: acc.cache_write_tokens,
                    total_tokens,
                    cost_usd: acc.cost_usd,
                    has_cost: acc.has_cost,
                    last_activity: acc.last_activity,
                }
            })
            .collect();

        tasks.sort_by(|a, b| {
            b.cost_usd
                .partial_cmp(&a.cost_usd)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
                .then_with(|| a.task_code.cmp(&b.task_code))
        });

        let total_tokens = total_input
            .saturating_add(total_output)
            .saturating_add(total_cache_read)
            .saturating_add(total_cache_write);

        let fallback_name = Path::new(project_root)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| project_root.to_string());

        Ok(FinOpsOverview {
            scope: Some("global".to_string()),
            project_root: Some(project_root.to_string()),
            project_name: Some(project_name.unwrap_or(fallback_name)),
            total_input_tokens: total_input,
            total_output_tokens: total_output,
            total_cache_read_tokens: total_cache_read,
            total_cache_write_tokens: total_cache_write,
            total_tokens,
            total_cost_usd: total_cost,
            tracked_tasks: tasks.len(),
            tasks,
        })
    }

    /// Query per-stage FinOps breakdown for a specific `(project_root, task_code)` pair
    /// from `~/.dusky/finops.db`.
    pub fn query_project_task_detail(
        &self,
        project_root: &str,
        task_code: &str,
    ) -> Result<FinOpsTaskDetail> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on global FinOps database".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT
                    id, run_id, phase, status, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    cost_usd, duration_ms, started_at
                FROM finops_events
                WHERE project_root = ?1 AND task_code = ?2 COLLATE NOCASE
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to prepare global task FinOps query: {e}"
                ))
            })?;

        let mut phases = Vec::new();
        let mut runs = BTreeSet::new();
        let mut models = BTreeSet::new();
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;
        let mut cache_read_tokens = 0u64;
        let mut cache_write_tokens = 0u64;
        let mut cost_usd = 0.0f64;
        let mut has_cost = false;
        let mut last_activity: Option<String> = None;

        let rows = stmt
            .query_map(params![project_root, task_code], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, Option<f64>>(9)?,
                    row.get::<_, Option<i64>>(10)?,
                    row.get::<_, String>(11)?,
                ))
            })
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute global task FinOps query: {e}"
                ))
            })?;

        for row_res in rows {
            let (
                id,
                run_id,
                phase,
                status,
                model,
                in_tok,
                out_tok,
                cr_tok,
                cw_tok,
                cost,
                duration_ms,
                started_at,
            ) = row_res.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read global task FinOps row: {e}"))
            })?;

            let in_u = in_tok.max(0) as u64;
            let out_u = out_tok.max(0) as u64;
            let cr_u = cr_tok.max(0) as u64;
            let cw_u = cw_tok.max(0) as u64;
            let row_total = in_u
                .saturating_add(out_u)
                .saturating_add(cr_u)
                .saturating_add(cw_u);

            runs.insert(run_id.clone());
            if let Some(ref m) = model {
                if !m.trim().is_empty() {
                    models.insert(m.clone());
                }
            }
            input_tokens = input_tokens.saturating_add(in_u);
            output_tokens = output_tokens.saturating_add(out_u);
            cache_read_tokens = cache_read_tokens.saturating_add(cr_u);
            cache_write_tokens = cache_write_tokens.saturating_add(cw_u);
            if let Some(c) = cost {
                cost_usd += c;
                has_cost = true;
            }
            if last_activity
                .as_deref()
                .map(|prev| started_at.as_str() > prev)
                .unwrap_or(true)
            {
                last_activity = Some(started_at.clone());
            }

            phases.push(FinOpsPhaseEntry {
                id,
                run_id,
                phase,
                status,
                model,
                input_tokens: in_u,
                output_tokens: out_u,
                cache_read_tokens: cr_u,
                cache_write_tokens: cw_u,
                total_tokens: row_total,
                cost_usd: cost,
                duration_ms,
                started_at,
            });
        }

        let total_tokens = input_tokens
            .saturating_add(output_tokens)
            .saturating_add(cache_read_tokens)
            .saturating_add(cache_write_tokens);

        Ok(FinOpsTaskDetail {
            summary: FinOpsTaskSummary {
                task_code: task_code.to_string(),
                runs: runs.len(),
                stages_recorded: phases.len(),
                models: models.into_iter().collect(),
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                total_tokens,
                cost_usd,
                has_cost,
                last_activity,
            },
            phases,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewPhaseLogParams;

    #[test]
    fn test_resolve_finops_db_path_default_override_and_disabled() {
        assert_eq!(
            resolve_finops_db_path_from(None, Some("/Users/alice")),
            Some(PathBuf::from("/Users/alice/.dusky/finops.db"))
        );
        assert_eq!(
            resolve_finops_db_path_from(Some("/tmp/custom-finops.db"), Some("/Users/alice")),
            Some(PathBuf::from("/tmp/custom-finops.db"))
        );
        assert_eq!(
            resolve_finops_db_path_from(Some("disabled"), Some("/Users/alice")),
            None
        );
        assert_eq!(
            resolve_finops_db_path_from(Some("none"), Some("/Users/alice")),
            None
        );
        assert_eq!(resolve_finops_db_path_from(None, None), None);
    }

    #[test]
    fn test_global_finops_aggregates_multiple_projects_and_syncs_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let global_path = dir.path().join(".dusky/finops.db");
        let repo_a = dir.path().join("alpha-service");
        let repo_b = dir.path().join("beta-portal");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();

        let store = GlobalFinOpsStore::open(&global_path).expect("open global finops db");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::metadata(&global_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
        }

        // Record stage usage for repo_a
        let usage_a = TokenUsage {
            input_tokens: Some(4000),
            output_tokens: Some(1000),
            cache_read_tokens: Some(12000),
            cache_write_tokens: Some(500),
            model: Some("claude-sonnet-4-6".to_string()),
            reported_cost_usd: Some(0.045),
        };
        assert!(store
            .record_usage(
                &repo_a,
                "run-a1",
                "T1",
                "implement",
                "complete",
                Some(2500),
                "2026-12-17T01:00:00Z",
                Some("2026-12-17T01:00:02Z"),
                &usage_a,
            )
            .unwrap());

        // Duplicate write with identical key must upsert without doubling totals
        assert!(store
            .record_usage(
                &repo_a,
                "run-a1",
                "T1",
                "implement",
                "complete",
                Some(2500),
                "2026-12-17T01:00:00Z",
                Some("2026-12-17T01:00:02Z"),
                &usage_a,
            )
            .unwrap());

        // Sync project-local DB for repo_b into ~/.dusky/finops.db
        let local_b = SqliteStore::open_in_memory().unwrap();
        let usage_b = TokenUsage {
            input_tokens: Some(2000),
            output_tokens: Some(600),
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            model: Some("gpt-5.4".to_string()),
            reported_cost_usd: Some(0.020),
        };
        local_b
            .record_phase_log_with_usage(
                NewPhaseLogParams {
                    run_id: "run-b1",
                    task_code: "T9",
                    phase: "design",
                    status: "complete",
                    verdict: Some("pass"),
                    log_output: None,
                    started_at: "2026-12-17T02:00:00Z",
                    completed_at: Some("2026-12-17T02:00:05Z"),
                    duration_ms: Some(5000),
                },
                Some(&usage_b),
            )
            .unwrap();

        let synced_first = store.sync_from_project_db(&repo_b, &local_b).unwrap();
        assert_eq!(synced_first, 1);
        // Syncing a second time must remain idempotent
        let _ = store.sync_from_project_db(&repo_b, &local_b).unwrap();

        let overview = store.query_global_overview(Some(&repo_a)).unwrap();
        assert_eq!(overview.scope, "global");
        assert_eq!(overview.tracked_projects, 2);
        assert_eq!(overview.tracked_tasks, 2);
        assert_eq!(overview.total_input_tokens, 6000);
        assert_eq!(overview.total_output_tokens, 1600);
        assert_eq!(overview.total_cache_read_tokens, 12000);
        assert_eq!(overview.total_cache_write_tokens, 500);
        assert_eq!(overview.total_tokens, 20100);
        assert!((overview.total_cost_usd - 0.065).abs() < 1e-9);
        assert!(overview.has_cost);

        assert_eq!(overview.projects.len(), 2);
        assert_eq!(overview.projects[0].project_name, "alpha-service");
        assert!(overview.projects[0].is_current_project);
        assert_eq!(overview.projects[1].project_name, "beta-portal");
        assert!(!overview.projects[1].is_current_project);

        // Drill down into repo_b's tasks and task T9's per-stage breakdown
        let b_root = &overview.projects[1].project_root;
        let b_overview = store.query_project_overview(b_root).unwrap();
        assert_eq!(b_overview.tasks.len(), 1);
        assert_eq!(b_overview.tasks[0].task_code, "T9");
        assert!((b_overview.total_cost_usd - 0.020).abs() < 1e-9);

        let t9_detail = store.query_project_task_detail(b_root, "T9").unwrap();
        assert_eq!(t9_detail.phases.len(), 1);
        assert_eq!(t9_detail.phases[0].phase, "design");
        assert_eq!(t9_detail.phases[0].model.as_deref(), Some("gpt-5.4"));
    }

    #[cfg(unix)]
    #[test]
    fn test_global_finops_rejects_symlink_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.db");
        fs::write(&target, b"").unwrap();
        let link = dir.path().join("finops.db");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = GlobalFinOpsStore::open(&link).err().unwrap();
        assert!(err.to_string().contains("symlinked FinOps store"));
    }
}
