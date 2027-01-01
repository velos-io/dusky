use super::types::{repository_id_for_path, *};
use crate::error::{OrchestratorError, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct SqliteStore {
    conn: Arc<Mutex<Connection>>,
    path: Option<std::path::PathBuf>,
}

pub const MAX_ARTIFACT_CANDIDATE_BYTES: usize = 512 * 1024;
pub const MAX_ARTIFACT_SCAN_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ARTIFACT_ENTRIES_EXAMINED: usize = 1024;
pub const MAX_ARTIFACT_DIRECTORY_DEPTH: usize = 16;
pub const MAX_ARTIFACT_RETAINED_FILES: usize = 128;
pub const MAX_ARTIFACT_PATH_BYTES: usize = 1024;
pub const MAX_ARTIFACT_RETAINED_CONTENT_BYTES: usize = 2 * 1024 * 1024;

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to create database parent directory {}: {e}",
                        parent.display()
                    ))
                })?;
            }
        }

        let conn = Connection::open(path).map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to open SQLite database at {}: {e}",
                path.display()
            ))
        })?;

        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
            path: Some(path.to_path_buf()),
        };
        store.configure_and_migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| {
            OrchestratorError::Database(format!("Failed to open in-memory SQLite database: {e}"))
        })?;

        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
            path: None,
        };
        store.configure_and_migrate()?;
        Ok(store)
    }

    #[cfg(test)]
    pub(crate) fn execute_raw_for_test(&self, sql: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute_batch(sql)
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn configure_and_migrate(&self) -> Result<()> {
        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        super::schema::configure_and_migrate(&mut conn)
    }

    pub fn record_run_start(&self, params: NewRunParams<'_>) -> Result<i64> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            r#"
            INSERT INTO task_runs (run_id, task_code, slug, status, provider, model, started_at)
            VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6)
            "#,
            params![
                params.run_id,
                params.task_code,
                params.slug,
                params.provider,
                params.model,
                params.started_at,
            ],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to record run start for {}: {e}",
                params.task_code
            ))
        })?;

        Ok(conn.last_insert_rowid())
    }

    pub fn record_run_complete(
        &self,
        run_id: &str,
        status: &str,
        completed_at: &str,
        duration_ms: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            r#"
            UPDATE task_runs
            SET status = ?1, completed_at = ?2, duration_ms = ?3
            WHERE run_id = ?4
            "#,
            params![status, completed_at, duration_ms, run_id],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to record run complete for {run_id}: {e}"))
        })?;

        Ok(())
    }

    pub fn enqueue_task(&self, task_code: &str) -> Result<()> {
        self.enqueue_task_for_repo(task_code, None)
    }

    pub fn enqueue_task_for_repo(&self, task_code: &str, repo_id: Option<&str>) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrchestratorError::Database("Poisoned SQLite lock".into()))?;
        let rid = repo_id.map(str::trim).unwrap_or("");
        conn.execute(
            "INSERT INTO execution_queue (task_code, repo_id) VALUES (?1, ?2)
             ON CONFLICT(task_code) DO UPDATE SET repo_id = CASE WHEN excluded.repo_id <> '' THEN excluded.repo_id ELSE execution_queue.repo_id END",
            params![task_code, rid],
        )
        .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn queued_tasks(&self) -> Result<Vec<String>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrchestratorError::Database("Poisoned SQLite lock".into()))?;
        let mut stmt = conn
            .prepare("SELECT task_code FROM execution_queue ORDER BY sequence")
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn queued_tasks_with_repos(&self) -> Result<Vec<(String, Option<String>)>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrchestratorError::Database("Poisoned SQLite lock".into()))?;
        let mut stmt = conn
            .prepare("SELECT task_code, repo_id FROM execution_queue ORDER BY sequence")
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let code: String = row.get(0)?;
                let rid: String = row.get::<_, Option<String>>(1)?.unwrap_or_default();
                let rid_opt = (!rid.trim().is_empty()).then(|| rid.trim().to_string());
                Ok((code, rid_opt))
            })
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn dequeue_task(&self, task_code: &str) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| OrchestratorError::Database("Poisoned SQLite lock".into()))?;
        conn.execute(
            "DELETE FROM execution_queue WHERE task_code = ?1",
            [task_code],
        )
        .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        Ok(())
    }

    fn upsert_task_with_conn(conn: &Connection, task: &crate::model::TaskEntry) -> Result<()> {
        let blocked_by_json =
            serde_json::to_string(&task.blocked_by).unwrap_or_else(|_| "[]".to_string());
        let derived_created_at = {
            let trimmed = task.created.trim();
            if trimmed.len() >= 19 {
                Some(trimmed.to_string())
            } else if trimmed.len() == 10 {
                Some(format!("{trimmed}T00:00:00Z"))
            } else {
                None
            }
        };
        conn.execute(
            r#"
            INSERT INTO tasks (
                code, slug, title, status, priority, created, last_updated,
                description, commit_hash, user_input, paused, pid, blocked_by, mode, cli_override,
                archived, started_at, created_at, archived_at, deleted_at, stage
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
            ON CONFLICT(code) DO UPDATE SET
                slug = excluded.slug,
                title = excluded.title,
                status = excluded.status,
                stage = excluded.stage,
                priority = excluded.priority,
                last_updated = excluded.last_updated,
                description = excluded.description,
                commit_hash = excluded.commit_hash,
                user_input = excluded.user_input,
                paused = excluded.paused,
                pid = excluded.pid,
                blocked_by = excluded.blocked_by,
                mode = excluded.mode,
                cli_override = excluded.cli_override,
                archived = excluded.archived,
                started_at = COALESCE(tasks.started_at, excluded.started_at),
                created_at = COALESCE(tasks.created_at, excluded.created_at),
                archived_at = excluded.archived_at,
                deleted_at = COALESCE(excluded.deleted_at, tasks.deleted_at)
            "#,
            params![
                task.code.as_str(),
                &task.slug,
                &task.title,
                task.status.as_str(),
                &task.priority,
                &task.created,
                &task.last_updated,
                task.description.as_deref(),
                task.commit.as_deref(),
                task.user_input.as_deref(),
                if task.paused { 1 } else { 0 },
                task.pid,
                &blocked_by_json,
                task.mode.as_deref(),
                task.cli_override.as_deref(),
                if task.archived { 1 } else { 0 },
                task.started_at.as_deref(),
                derived_created_at.as_deref(),
                task.archived_at.as_deref(),
                task.deleted_at.as_deref(),
                task.status.stage().as_str(),
            ],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to upsert task {}: {e}", task.code))
        })?;
        Ok(())
    }

    pub fn record_task_created_at(&self, task_code: &str, created_at_iso: &str) -> Result<()> {
        let trimmed = created_at_iso.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE tasks SET created_at = ?1 WHERE code = ?2 AND (created_at IS NULL OR length(created_at) < 19 OR created_at LIKE '%T00:00:00Z')",
            params![trimmed, task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to record created_at for task {task_code}: {e}"
            ))
        })?;
        Ok(())
    }

    pub fn update_task_blocked_state(
        &self,
        task_code: &str,
        is_blocked: bool,
        now_iso: &str,
    ) -> Result<()> {
        let trimmed = now_iso.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to begin blocked-state transaction for task {task_code}: {e}"
                ))
            })?;
        let current: Option<(Option<String>, i64)> = tx
            .query_row(
                "SELECT blocked_since, COALESCE(blocked_duration_ms, 0) FROM tasks WHERE code = ?1",
                [task_code],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to query blocked state for task {task_code}: {e}"
                ))
            })?;
        let Some((blocked_since, accumulated_ms)) = current else {
            return Ok(());
        };
        if is_blocked {
            if blocked_since
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                tx.execute(
                    "UPDATE tasks SET blocked_since = ?1 WHERE code = ?2",
                    params![trimmed, task_code],
                )
                .map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to set blocked_since for task {task_code}: {e}"
                    ))
                })?;
            }
        } else if let Some(since_str) = blocked_since
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let delta_ms = match (
                crate::traits::SystemClock::parse_iso8601_to_unix_secs(since_str),
                crate::traits::SystemClock::parse_iso8601_to_unix_secs(trimmed),
            ) {
                (Some(start_s), Some(end_s)) if end_s >= start_s => {
                    ((end_s - start_s) as i64).saturating_mul(1000)
                }
                _ => 0,
            };
            let next_total = accumulated_ms.saturating_add(delta_ms);
            tx.execute(
                "UPDATE tasks SET blocked_since = NULL, blocked_duration_ms = ?1 WHERE code = ?2",
                params![next_total, task_code],
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to clear blocked_since for task {task_code}: {e}"
                ))
            })?;
        }
        tx.commit().map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to commit blocked-state update for task {task_code}: {e}"
            ))
        })?;
        Ok(())
    }

    pub fn sync_task_blocked_states(&self, states: &[(&str, bool)], now_iso: &str) -> Result<()> {
        let trimmed = now_iso.trim();
        if trimmed.is_empty() || states.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let existing: std::collections::HashMap<String, (Option<String>, i64)> = {
            let mut stmt = conn
                .prepare("SELECT code, blocked_since, COALESCE(blocked_duration_ms, 0) FROM tasks")
                .map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to prepare blocked-state batch query: {e}"
                    ))
                })?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        (row.get::<_, Option<String>>(1)?, row.get::<_, i64>(2)?),
                    ))
                })
                .map_err(|e| {
                    OrchestratorError::Database(format!("Failed to query blocked states: {e}"))
                })?;
            let mut map = std::collections::HashMap::with_capacity(states.len());
            for row in rows {
                let (code, val) = row.map_err(|e| {
                    OrchestratorError::Database(format!("Failed to read blocked-state row: {e}"))
                })?;
                map.insert(code, val);
            }
            map
        };

        let mut to_set: Vec<&str> = Vec::new();
        let mut to_clear: Vec<(&str, i64)> = Vec::new();
        for &(task_code, is_blocked) in states {
            let Some((blocked_since, accumulated_ms)) = existing.get(task_code) else {
                continue;
            };
            let current_since = blocked_since
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if is_blocked {
                if current_since.is_none() {
                    to_set.push(task_code);
                }
            } else if let Some(since_str) = current_since {
                let delta_ms = match (
                    crate::traits::SystemClock::parse_iso8601_to_unix_secs(since_str),
                    crate::traits::SystemClock::parse_iso8601_to_unix_secs(trimmed),
                ) {
                    (Some(start_s), Some(end_s)) if end_s >= start_s => {
                        ((end_s - start_s) as i64).saturating_mul(1000)
                    }
                    _ => 0,
                };
                to_clear.push((task_code, accumulated_ms.saturating_add(delta_ms)));
            }
        }

        if to_set.is_empty() && to_clear.is_empty() {
            return Ok(());
        }

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to begin batch blocked-state transaction: {e}"
                ))
            })?;
        for task_code in to_set {
            tx.execute(
                "UPDATE tasks SET blocked_since = ?1 WHERE code = ?2",
                params![trimmed, task_code],
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to set blocked_since for task {task_code}: {e}"
                ))
            })?;
        }
        for (task_code, next_total) in to_clear {
            tx.execute(
                "UPDATE tasks SET blocked_since = NULL, blocked_duration_ms = ?1 WHERE code = ?2",
                params![next_total, task_code],
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to clear blocked_since for task {task_code}: {e}"
                ))
            })?;
        }
        tx.commit().map_err(|e| {
            OrchestratorError::Database(format!("Failed to commit batch blocked-state update: {e}"))
        })?;
        Ok(())
    }

    pub fn query_task_lifecycle_metrics(
        &self,
    ) -> Result<std::collections::HashMap<String, TaskLifecycleMetrics>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                "SELECT code, created_at, started_at, blocked_since, COALESCE(blocked_duration_ms, 0) FROM tasks WHERE deleted_at IS NULL",
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let code: String = row.get(0)?;
                let metrics = TaskLifecycleMetrics {
                    created_at: row.get(1)?,
                    started_at: row.get(2)?,
                    blocked_since: row.get(3)?,
                    blocked_duration_ms: row.get(4)?,
                };
                Ok((code, metrics))
            })
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let mut map = std::collections::HashMap::new();
        for pair in rows {
            let (code, metrics) = pair.map_err(|e| OrchestratorError::Database(e.to_string()))?;
            map.insert(code, metrics);
        }
        Ok(map)
    }

    pub fn set_task_decomposition_meta(
        &self,
        task_code: &str,
        scope: Option<&str>,
        parent_code: Option<&str>,
    ) -> Result<()> {
        let normalized_scope = scope
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                crate::model::TaskScope::from_str_strict(s)
                    .map(|sc| sc.as_str().to_string())
                    .map_err(OrchestratorError::Database)
            })
            .transpose()?;
        let normalized_parent = parent_code
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase());
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE tasks SET scope = COALESCE(?1, scope), parent_code = COALESCE(?2, parent_code) WHERE code = ?3",
            params![normalized_scope.as_deref(), normalized_parent.as_deref(), task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to update decomposition metadata for task {task_code}: {e}"
            ))
        })?;
        Ok(())
    }

    pub fn query_task_decomposition_meta(
        &self,
    ) -> Result<std::collections::HashMap<String, TaskDecompositionMeta>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare("SELECT code, parent_code, scope FROM tasks WHERE deleted_at IS NULL")
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let code: String = row.get(0)?;
                let meta = TaskDecompositionMeta {
                    parent_code: row.get(1)?,
                    scope: row.get(2)?,
                };
                Ok((code, meta))
            })
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let mut map = std::collections::HashMap::new();
        for pair in rows {
            let (code, meta) = pair.map_err(|e| OrchestratorError::Database(e.to_string()))?;
            map.insert(code, meta);
        }
        Ok(map)
    }

    pub fn list_repositories(&self) -> Result<Vec<RepositoryRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, path, color_index, selected, created_at FROM repositories ORDER BY rowid ASC",
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let color_raw: i64 = row.get(3)?;
                let selected_int: i64 = row.get(4)?;
                Ok(RepositoryRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    path: row.get(2)?,
                    color_index: (color_raw.rem_euclid(REPO_PASTEL_PALETTE_LEN as i64)) as u8,
                    selected: selected_int != 0,
                    created_at: row.get(5)?,
                })
            })
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn get_repository(&self, id: &str) -> Result<Option<RepositoryRecord>> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, path, color_index, selected, created_at FROM repositories WHERE id = ?1",
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        stmt.query_row([trimmed], |row| {
            let color_raw: i64 = row.get(3)?;
            let selected_int: i64 = row.get(4)?;
            Ok(RepositoryRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                path: row.get(2)?,
                color_index: (color_raw.rem_euclid(REPO_PASTEL_PALETTE_LEN as i64)) as u8,
                selected: selected_int != 0,
                created_at: row.get(5)?,
            })
        })
        .optional()
        .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn register_repository(
        &self,
        name: &str,
        raw_path: &str,
        selected: bool,
    ) -> std::result::Result<RepositoryRecord, StoreMutationError> {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return Err(StoreMutationError::InvalidInput(
                "Repository friendly name must not be empty".to_string(),
            ));
        }
        let canonical =
            validate_git_repo_dir(raw_path).map_err(StoreMutationError::InvalidInput)?;
        let canonical_str = canonical.to_string_lossy().to_string();
        let id = repository_id_for_path(&canonical_str);
        let now_iso = {
            use crate::traits::Clock;
            crate::traits::SystemClock::new().now_iso8601()
        };

        let mut conn = self.conn.lock().map_err(|_| {
            StoreMutationError::Internal("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                StoreMutationError::Internal(format!("Failed to start repository transaction: {e}"))
            })?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM repositories WHERE path = ?1 OR id = ?2",
                params![&canonical_str, &id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| {
                StoreMutationError::Internal(format!("Failed to check existing repository: {e}"))
            })?;
        if existing.is_some() {
            return Err(StoreMutationError::Conflict(format!(
                "Repository is already registered: {canonical_str}"
            )));
        }

        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM repositories", [], |row| row.get(0))
            .map_err(|e| {
                StoreMutationError::Internal(format!("Failed to count repositories: {e}"))
            })?;
        let color_index = (count.rem_euclid(REPO_PASTEL_PALETTE_LEN as i64)) as u8;

        tx.execute(
            "INSERT INTO repositories (id, name, path, color_index, selected, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                &id,
                trimmed_name,
                &canonical_str,
                i64::from(color_index),
                if selected { 1 } else { 0 },
                &now_iso,
            ],
        )
        .map_err(|e| StoreMutationError::Internal(format!("Failed to insert repository: {e}")))?;
        tx.commit().map_err(|e| {
            StoreMutationError::Internal(format!("Failed to commit repository: {e}"))
        })?;

        Ok(RepositoryRecord {
            id,
            name: trimmed_name.to_string(),
            path: canonical_str,
            color_index,
            selected,
            created_at: now_iso,
        })
    }

    pub fn ensure_repository_registered(
        &self,
        repo_root: &Path,
    ) -> Result<Option<RepositoryRecord>> {
        let Ok(canonical) = validate_git_repo_dir(&repo_root.to_string_lossy()) else {
            return Ok(None);
        };
        let canonical_str = canonical.to_string_lossy().to_string();
        let existing = self.list_repositories()?;
        if let Some(found) = existing.into_iter().find(|r| r.path == canonical_str) {
            return Ok(Some(found));
        }
        let default_name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "default".to_string());
        match self.register_repository(&default_name, &canonical_str, true) {
            Ok(rec) => Ok(Some(rec)),
            Err(StoreMutationError::Conflict(_)) => Ok(self
                .list_repositories()?
                .into_iter()
                .find(|r| r.path == canonical_str)),
            Err(err) => Err(OrchestratorError::Database(err.to_string())),
        }
    }

    pub fn update_repository(
        &self,
        id: &str,
        name: Option<&str>,
        selected: Option<bool>,
    ) -> std::result::Result<Option<RepositoryRecord>, StoreMutationError> {
        let trimmed_name = match name {
            Some(n) => {
                let t = n.trim();
                if t.is_empty() {
                    return Err(StoreMutationError::InvalidInput(
                        "Repository friendly name must not be empty".to_string(),
                    ));
                }
                Some(t.to_string())
            }
            None => None,
        };
        let mut conn = self.conn.lock().map_err(|_| {
            StoreMutationError::Internal("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                StoreMutationError::Internal(format!("Failed to start repository update tx: {e}"))
            })?;
        let current: Option<RepositoryRecord> = tx
            .query_row(
                "SELECT id, name, path, color_index, selected, created_at FROM repositories WHERE id = ?1",
                [id],
                |row| {
                    let color_raw: i64 = row.get(3)?;
                    let selected_int: i64 = row.get(4)?;
                    Ok(RepositoryRecord {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        path: row.get(2)?,
                        color_index: (color_raw.rem_euclid(REPO_PASTEL_PALETTE_LEN as i64)) as u8,
                        selected: selected_int != 0,
                        created_at: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(|e| {
                StoreMutationError::Internal(format!("Failed to query repository {id}: {e}"))
            })?;
        let Some(mut rec) = current else {
            return Ok(None);
        };
        if let Some(new_name) = trimmed_name {
            rec.name = new_name;
        }
        if let Some(new_selected) = selected {
            rec.selected = new_selected;
        }
        tx.execute(
            "UPDATE repositories SET name = ?1, selected = ?2 WHERE id = ?3",
            params![&rec.name, if rec.selected { 1 } else { 0 }, id],
        )
        .map_err(|e| {
            StoreMutationError::Internal(format!("Failed to update repository {id}: {e}"))
        })?;
        tx.commit().map_err(|e| {
            StoreMutationError::Internal(format!("Failed to commit repository update: {e}"))
        })?;
        Ok(Some(rec))
    }

    pub fn delete_repository(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let deleted = conn
            .execute("DELETE FROM repositories WHERE id = ?1", [id])
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to delete repository: {e}"))
            })?;
        Ok(deleted > 0)
    }

    pub fn record_task_started_at(&self, task_code: &str, started_at_iso: &str) -> Result<()> {
        let trimmed = started_at_iso.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE tasks SET started_at = COALESCE(started_at, ?1) WHERE code = ?2",
            params![trimmed, task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to record started_at for task {task_code}: {e}"
            ))
        })?;
        Ok(())
    }

    fn row_to_scheduled_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledTaskRecord> {
        let repo_ids_raw: String = row.get(9)?;
        let repo_paths_raw: String = row.get(10)?;
        let repo_ids: Vec<String> = serde_json::from_str(&repo_ids_raw).unwrap_or_default();
        let repo_paths: Vec<String> = serde_json::from_str(&repo_paths_raw).unwrap_or_default();
        let enabled_i: i64 = row.get(11)?;
        let auto_start_i: i64 = row.get(12)?;
        let skip_if_active_i: i64 = row.get(13)?;
        let interval_i: i64 = row.get(5)?;
        let dow_i: i64 = row.get(7)?;
        let tz_i: i64 = row.get(8)?;
        let run_count_i: i64 = row.get(17)?;
        Ok(ScheduledTaskRecord {
            id: row.get(0)?,
            title: row.get(1)?,
            description: row.get(2)?,
            priority: row.get(3)?,
            schedule: ScheduleCadence {
                kind: row.get(4)?,
                interval_minutes: interval_i.max(0) as u32,
                time_of_day: row.get(6)?,
                day_of_week: dow_i.clamp(0, 6) as u8,
                utc_offset_minutes: tz_i.clamp(-840, 840) as i32,
            },
            repo_ids,
            repo_paths,
            enabled: enabled_i != 0,
            auto_start: auto_start_i != 0,
            skip_if_active: skip_if_active_i != 0,
            next_run_at: row.get(14)?,
            last_run_at: row.get(15)?,
            last_task_code: row.get(16)?,
            run_count: run_count_i.max(0) as u64,
            created_at: row.get(18)?,
            updated_at: row.get(19)?,
        })
    }

    pub fn list_scheduled_tasks(&self) -> Result<Vec<ScheduledTaskRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                "SELECT id, title, description, priority, schedule_kind, interval_minutes, \
                        time_of_day, day_of_week, utc_offset_minutes, repo_ids, repo_paths, \
                        enabled, auto_start, skip_if_active, next_run_at, last_run_at, \
                        last_task_code, run_count, created_at, updated_at \
                 FROM scheduled_tasks ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare scheduled_tasks query: {e}"))
            })?;
        let rows = stmt
            .query_map([], Self::row_to_scheduled_task)
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to query scheduled_tasks: {e}"))
            })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| {
                OrchestratorError::Database(format!("Failed to decode scheduled_task row: {e}"))
            })?);
        }
        Ok(out)
    }

    pub fn get_scheduled_task(&self, id: &str) -> Result<Option<ScheduledTaskRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.query_row(
            "SELECT id, title, description, priority, schedule_kind, interval_minutes, \
                    time_of_day, day_of_week, utc_offset_minutes, repo_ids, repo_paths, \
                    enabled, auto_start, skip_if_active, next_run_at, last_run_at, \
                    last_task_code, run_count, created_at, updated_at \
             FROM scheduled_tasks WHERE id = ?1",
            [id],
            Self::row_to_scheduled_task,
        )
        .optional()
        .map_err(|e| OrchestratorError::Database(format!("Failed to get scheduled_task {id}: {e}")))
    }

    pub fn create_scheduled_task(
        &self,
        input: &UpsertScheduleInput,
        now_iso: &str,
    ) -> std::result::Result<ScheduledTaskRecord, StoreMutationError> {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(StoreMutationError::InvalidInput(
                "Scheduled task title is required".to_string(),
            ));
        }
        let slug = derive_slug_from_title(title).map_err(StoreMutationError::InvalidInput)?;
        let cadence = validate_and_normalise_cadence(&input.schedule)
            .map_err(StoreMutationError::InvalidInput)?;
        let priority = match input.priority.trim().to_ascii_uppercase().as_str() {
            "HIGH" => "HIGH",
            "MEDIUM" => "MEDIUM",
            "LOW" => "LOW",
            _ => "HIGH",
        }
        .to_string();
        let now_nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let short_slug: String = slug.chars().take(24).collect();
        let id = format!("sched-{short_slug}-{}", now_nanos % 1_000_000_000);
        let next_run_at = compute_next_run_iso(now_iso, &cadence);
        let repo_ids_json = serde_json::to_string(&input.repo_ids).unwrap_or_else(|_| "[]".into());
        let repo_paths_json =
            serde_json::to_string(&input.repo_paths).unwrap_or_else(|_| "[]".into());

        let conn = self.conn.lock().map_err(|_| {
            StoreMutationError::Internal("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "INSERT INTO scheduled_tasks \
             (id, title, description, priority, schedule_kind, interval_minutes, time_of_day, \
              day_of_week, utc_offset_minutes, repo_ids, repo_paths, enabled, auto_start, \
              skip_if_active, next_run_at, last_run_at, last_task_code, run_count, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, NULL, NULL, 0, ?16, ?16)",
            params![
                id,
                title,
                input.description.trim(),
                priority,
                cadence.kind,
                i64::from(cadence.interval_minutes),
                cadence.time_of_day,
                i64::from(cadence.day_of_week),
                i64::from(cadence.utc_offset_minutes),
                repo_ids_json,
                repo_paths_json,
                if input.enabled { 1_i64 } else { 0_i64 },
                if input.auto_start { 1_i64 } else { 0_i64 },
                if input.skip_if_active { 1_i64 } else { 0_i64 },
                next_run_at,
                now_iso,
            ],
        )
        .map_err(|e| StoreMutationError::Internal(format!("Failed to insert scheduled task: {e}")))?;

        Ok(ScheduledTaskRecord {
            id,
            title: title.to_string(),
            description: input.description.trim().to_string(),
            priority,
            schedule: cadence,
            repo_ids: input.repo_ids.clone(),
            repo_paths: input.repo_paths.clone(),
            enabled: input.enabled,
            auto_start: input.auto_start,
            skip_if_active: input.skip_if_active,
            next_run_at,
            last_run_at: None,
            last_task_code: None,
            run_count: 0,
            created_at: now_iso.to_string(),
            updated_at: now_iso.to_string(),
        })
    }

    pub fn update_scheduled_task(
        &self,
        id: &str,
        input: &UpsertScheduleInput,
        now_iso: &str,
    ) -> std::result::Result<Option<ScheduledTaskRecord>, StoreMutationError> {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(StoreMutationError::InvalidInput(
                "Scheduled task title is required".to_string(),
            ));
        }
        let _ = derive_slug_from_title(title).map_err(StoreMutationError::InvalidInput)?;
        let cadence = validate_and_normalise_cadence(&input.schedule)
            .map_err(StoreMutationError::InvalidInput)?;
        let priority = match input.priority.trim().to_ascii_uppercase().as_str() {
            "HIGH" => "HIGH",
            "MEDIUM" => "MEDIUM",
            "LOW" => "LOW",
            _ => "HIGH",
        }
        .to_string();
        let next_run_at = compute_next_run_iso(now_iso, &cadence);
        let repo_ids_json = serde_json::to_string(&input.repo_ids).unwrap_or_else(|_| "[]".into());
        let repo_paths_json =
            serde_json::to_string(&input.repo_paths).unwrap_or_else(|_| "[]".into());

        let conn = self.conn.lock().map_err(|_| {
            StoreMutationError::Internal("Poisoned lock on SQLite connection".to_string())
        })?;
        let affected = conn
            .execute(
                "UPDATE scheduled_tasks SET \
                 title = ?1, description = ?2, priority = ?3, schedule_kind = ?4, \
                 interval_minutes = ?5, time_of_day = ?6, day_of_week = ?7, \
                 utc_offset_minutes = ?8, repo_ids = ?9, repo_paths = ?10, \
                 enabled = ?11, auto_start = ?12, skip_if_active = ?13, \
                 next_run_at = ?14, updated_at = ?15 \
                 WHERE id = ?16",
                params![
                    title,
                    input.description.trim(),
                    priority,
                    cadence.kind,
                    i64::from(cadence.interval_minutes),
                    cadence.time_of_day,
                    i64::from(cadence.day_of_week),
                    i64::from(cadence.utc_offset_minutes),
                    repo_ids_json,
                    repo_paths_json,
                    if input.enabled { 1_i64 } else { 0_i64 },
                    if input.auto_start { 1_i64 } else { 0_i64 },
                    if input.skip_if_active { 1_i64 } else { 0_i64 },
                    next_run_at,
                    now_iso,
                    id,
                ],
            )
            .map_err(|e| {
                StoreMutationError::Internal(format!("Failed to update scheduled task {id}: {e}"))
            })?;
        if affected == 0 {
            return Ok(None);
        }
        drop(conn);
        self.get_scheduled_task(id)
            .map_err(|e| StoreMutationError::Internal(e.to_string()))
    }

    pub fn toggle_scheduled_task(
        &self,
        id: &str,
        enabled: bool,
        now_iso: &str,
    ) -> std::result::Result<Option<ScheduledTaskRecord>, StoreMutationError> {
        let Some(existing) = self
            .get_scheduled_task(id)
            .map_err(|e| StoreMutationError::Internal(e.to_string()))?
        else {
            return Ok(None);
        };
        let next_run_at = if enabled {
            compute_next_run_iso(now_iso, &existing.schedule)
        } else {
            existing.next_run_at.clone()
        };
        let conn = self.conn.lock().map_err(|_| {
            StoreMutationError::Internal("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE scheduled_tasks SET enabled = ?1, next_run_at = ?2, updated_at = ?3 WHERE id = ?4",
            params![if enabled { 1_i64 } else { 0_i64 }, next_run_at, now_iso, id],
        )
        .map_err(|e| {
            StoreMutationError::Internal(format!("Failed to toggle scheduled task {id}: {e}"))
        })?;
        drop(conn);
        self.get_scheduled_task(id)
            .map_err(|e| StoreMutationError::Internal(e.to_string()))
    }

    pub fn delete_scheduled_task(&self, id: &str) -> Result<Option<ScheduledTaskRecord>> {
        let existing = self.get_scheduled_task(id)?;
        if existing.is_none() {
            return Ok(None);
        }
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute("DELETE FROM scheduled_tasks WHERE id = ?1", [id])
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to delete scheduled task {id}: {e}"))
            })?;
        Ok(existing)
    }

    pub fn due_scheduled_tasks(&self, now_iso: &str) -> Result<Vec<ScheduledTaskRecord>> {
        let all = self.list_scheduled_tasks()?;
        let now_unix = crate::traits::SystemClock::parse_iso8601_to_unix_secs(now_iso).unwrap_or(0);
        Ok(all
            .into_iter()
            .filter(|rec| {
                if !rec.enabled {
                    return false;
                }
                match crate::traits::SystemClock::parse_iso8601_to_unix_secs(&rec.next_run_at) {
                    Some(next_unix) => next_unix <= now_unix,
                    None => rec.next_run_at.as_str() <= now_iso,
                }
            })
            .collect())
    }

    pub fn record_scheduled_task_run(
        &self,
        id: &str,
        task_code: Option<&str>,
        run_iso: &str,
        next_run_iso: &str,
        increment_count: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        if increment_count {
            conn.execute(
                "UPDATE scheduled_tasks SET \
                 last_run_at = ?1, last_task_code = COALESCE(?2, last_task_code), \
                 next_run_at = ?3, run_count = run_count + 1, updated_at = ?1 \
                 WHERE id = ?4",
                params![run_iso, task_code, next_run_iso, id],
            )
        } else {
            conn.execute(
                "UPDATE scheduled_tasks SET next_run_at = ?1, updated_at = ?2 WHERE id = ?3",
                params![next_run_iso, run_iso, id],
            )
        }
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to update scheduled task run {id}: {e}"))
        })?;
        Ok(())
    }

    pub fn write_scheduled_json_for_dir(
        dir: &Path,
        schedules: &[ScheduledTaskRecord],
    ) -> Result<()> {
        std::fs::create_dir_all(dir).map_err(|source| OrchestratorError::Io {
            context: format!(
                "Failed to create directory {} for scheduled.json",
                dir.display()
            ),
            source,
        })?;
        let payload = ScheduledJsonFile {
            version: 1,
            schedules: schedules.iter().map(ScheduledJsonEntry::from).collect(),
        };
        let content = serde_json::to_string_pretty(&payload).map_err(|e| {
            OrchestratorError::Database(format!("Failed to serialise scheduled.json: {e}"))
        })?;
        let target = dir.join("scheduled.json");
        let tmp = dir.join(".scheduled.json.tmp");
        std::fs::write(&tmp, format!("{content}\n")).map_err(|source| OrchestratorError::Io {
            context: format!("Failed to write {}", tmp.display()),
            source,
        })?;
        std::fs::rename(&tmp, &target).map_err(|source| OrchestratorError::Io {
            context: format!("Failed to rename {} to {}", tmp.display(), target.display()),
            source,
        })?;
        Ok(())
    }

    pub fn bootstrap_schedules_from_json(
        &self,
        dir: &Path,
        fallback_repo_path: Option<&Path>,
        now_iso: &str,
    ) -> Result<usize> {
        let json_path = dir.join("scheduled.json");
        if !json_path.is_file() {
            return Ok(0);
        }
        let raw = match std::fs::read_to_string(&json_path) {
            Ok(s) => s,
            Err(_) => return Ok(0),
        };
        let parsed: ScheduledJsonFile = match serde_json::from_str(&raw) {
            Ok(f) => f,
            Err(_) => return Ok(0),
        };
        let registered_repos = self.list_repositories().unwrap_or_default();
        let mut imported = 0usize;
        for entry in parsed.schedules {
            let id = entry.id.trim();
            let title = entry.title.trim();
            if id.is_empty() || title.is_empty() {
                continue;
            }
            if self.get_scheduled_task(id)?.is_some() {
                continue;
            }
            let Ok(cadence) = validate_and_normalise_cadence(&entry.schedule) else {
                continue;
            };
            let mut repo_paths = entry.repo_paths.clone();
            if repo_paths.is_empty() {
                if let Some(fb) = fallback_repo_path {
                    repo_paths.push(fb.to_string_lossy().to_string());
                }
            }
            let mut repo_ids = Vec::new();
            for rp in &repo_paths {
                let rp_canon = std::fs::canonicalize(rp).unwrap_or_else(|_| PathBuf::from(rp));
                if let Some(found) = registered_repos.iter().find(|r| {
                    let rc =
                        std::fs::canonicalize(&r.path).unwrap_or_else(|_| PathBuf::from(&r.path));
                    rc == rp_canon
                }) {
                    if !repo_ids.iter().any(|x| x == &found.id) {
                        repo_ids.push(found.id.clone());
                    }
                }
            }
            let priority = match entry.priority.trim().to_ascii_uppercase().as_str() {
                "HIGH" => "HIGH",
                "MEDIUM" => "MEDIUM",
                "LOW" => "LOW",
                _ => "HIGH",
            };
            let next_run_at = compute_next_run_iso(now_iso, &cadence);
            let repo_ids_json = serde_json::to_string(&repo_ids).unwrap_or_else(|_| "[]".into());
            let repo_paths_json =
                serde_json::to_string(&repo_paths).unwrap_or_else(|_| "[]".into());
            let conn = self.conn.lock().map_err(|_| {
                OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
            })?;
            let inserted = conn
                .execute(
                    "INSERT OR IGNORE INTO scheduled_tasks \
                     (id, title, description, priority, schedule_kind, interval_minutes, time_of_day, \
                      day_of_week, utc_offset_minutes, repo_ids, repo_paths, enabled, auto_start, \
                      skip_if_active, next_run_at, last_run_at, last_task_code, run_count, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, NULL, NULL, 0, ?16, ?16)",
                    params![
                        id,
                        title,
                        entry.description.trim(),
                        priority,
                        cadence.kind,
                        i64::from(cadence.interval_minutes),
                        cadence.time_of_day,
                        i64::from(cadence.day_of_week),
                        i64::from(cadence.utc_offset_minutes),
                        repo_ids_json,
                        repo_paths_json,
                        if entry.enabled { 1_i64 } else { 0_i64 },
                        if entry.auto_start { 1_i64 } else { 0_i64 },
                        if entry.skip_if_active { 1_i64 } else { 0_i64 },
                        next_run_at,
                        now_iso,
                    ],
                )
                .map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to bootstrap scheduled task {id} from scheduled.json: {e}"
                    ))
                })?;
            imported += inserted;
        }
        Ok(imported)
    }

    pub fn upsert_task(&self, task: &crate::model::TaskEntry) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        Self::upsert_task_with_conn(&conn, task)
    }

    pub(crate) fn import_tasks(&self, tasks: &[crate::model::TaskEntry]) -> Result<usize> {
        if tasks.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to begin SQLite task import transaction: {e}"
                ))
            })?;
        for entry in tasks {
            Self::upsert_task_with_conn(&tx, entry)?;
        }
        tx.commit().map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to commit SQLite task import transaction: {e}"
            ))
        })?;
        Ok(tasks.len())
    }

    pub fn migrate_tasks_from_index(&self, index_path: &Path) -> Result<usize> {
        if !index_path.is_file() {
            return Ok(0);
        }
        let entries = crate::queue::TaskQueue::load_index(index_path)?;
        self.import_tasks(&entries)
    }

    fn row_to_task_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<crate::model::TaskEntry> {
        let code_raw: String = row.get(0)?;
        let slug: String = row.get(1)?;
        let title: String = row.get(2)?;
        let status_raw: String = row.get(3)?;
        let priority: String = row.get(4)?;
        let created: String = row.get(5)?;
        let last_updated: String = row.get(6)?;
        let description: Option<String> = row.get(7)?;
        let commit: Option<String> = row.get(8)?;
        let user_input: Option<String> = row.get(9)?;
        let paused_int: i32 = row.get(10)?;
        let pid: Option<u32> = row.get(11)?;
        let blocked_by_raw: Option<String> = row.get(12)?;
        let mode: Option<String> = row.get(13)?;
        let cli_override: Option<String> = row.get(14)?;
        let archived_int: i32 = row.get(15).unwrap_or(0);
        let started_at: Option<String> = row.get(16).unwrap_or(None);
        let archived_at: Option<String> = row.get(17).unwrap_or(None);
        let deleted_at: Option<String> = row.get(18).unwrap_or(None);

        let code = crate::model::TaskCode::new(&code_raw).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })?;
        let status = crate::model::TaskStatus::from_str_relaxed(&status_raw)
            .unwrap_or(crate::model::TaskStatus::Pending);
        let blocked_by = blocked_by_raw
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        Ok(crate::model::TaskEntry {
            code,
            slug,
            title,
            status,
            priority,
            created,
            last_updated,
            description,
            commit,
            user_input,
            paused: paused_int != 0,
            pid,
            blocked_by,
            mode,
            cli_override,
            archived: archived_int != 0,
            started_at,
            archived_at,
            deleted_at,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        })
    }

    pub fn query_tasks(&self) -> Result<Vec<crate::model::TaskEntry>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT code, slug, title, status, priority, created, last_updated,
                       description, commit_hash, user_input, paused, pid, blocked_by, mode, cli_override,
                       archived, started_at, archived_at, deleted_at
                FROM tasks WHERE deleted_at IS NULL ORDER BY rowid ASC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], Self::row_to_task_entry)
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn query_bin_tasks(&self) -> Result<Vec<crate::model::TaskEntry>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT code, slug, title, status, priority, created, last_updated,
                       description, commit_hash, user_input, paused, pid, blocked_by, mode, cli_override,
                       archived, started_at, archived_at, deleted_at
                FROM tasks WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], Self::row_to_task_entry)
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn soft_delete_task(&self, task_code: &str, deleted_at_iso: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE tasks SET deleted_at = ?1 WHERE code = ?2",
            params![deleted_at_iso, task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to soft delete task {task_code}: {e}"))
        })?;
        let _ = conn.execute(
            "DELETE FROM execution_queue WHERE task_code = ?1",
            [task_code],
        );
        Ok(())
    }

    pub fn restore_task(&self, task_code: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE tasks SET deleted_at = NULL WHERE code = ?1",
            params![task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to restore task {task_code}: {e}"))
        })?;
        Ok(())
    }

    pub fn query_max_task_code_number(&self) -> Result<u32> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT code FROM tasks
                UNION
                SELECT task_code FROM task_runs
                UNION
                SELECT task_code FROM task_artifacts
                UNION
                SELECT task_code FROM phase_logs
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare max code query: {e}"))
            })?;

        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute max code query: {e}"))
            })?;

        let mut max_num = 0u32;
        for code_str in rows.flatten() {
            if let Some(num) = crate::model::TaskCode::new(&code_str)
                .ok()
                .and_then(|c| c.number())
            {
                if num > max_num {
                    max_num = num;
                }
            }
        }
        Ok(max_num)
    }

    pub fn archive_task(
        &self,
        task_code: &str,
        archived: bool,
        archived_at_iso: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "UPDATE tasks SET archived = ?1, archived_at = ?2 WHERE code = ?3",
            params![if archived { 1 } else { 0 }, archived_at_iso, task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to update archive status for task {task_code}: {e}"
            ))
        })?;
        Ok(())
    }

    pub fn hard_delete_task(&self, task_code: &str) -> Result<()> {
        let canonical_code = task_code.trim();
        let upper_code = canonical_code.to_uppercase();

        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let tx = conn.transaction().map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to begin transaction for hard delete of {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM task_artifacts WHERE task_code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete task_artifacts for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM phase_commentary WHERE task_code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete phase_commentary for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM gate_overrides WHERE task_code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete gate_overrides for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM execution_queue WHERE task_code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete execution_queue for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM task_cli_overrides WHERE task_code = ?1 COLLATE NOCASE OR task_code = ?2",
            params![canonical_code, upper_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete task_cli_overrides for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM phase_logs WHERE task_code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete phase_logs for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM task_runs WHERE task_code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to delete task_runs for {canonical_code}: {e}"
            ))
        })?;

        tx.execute(
            "DELETE FROM tasks WHERE code = ?1 COLLATE NOCASE",
            [canonical_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to delete task {canonical_code}: {e}"))
        })?;

        tx.commit().map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to commit transaction for hard delete of {canonical_code}: {e}"
            ))
        })?;

        Ok(())
    }

    pub fn purge_expired_bin_detailed(
        &self,
        retention_days: u32,
        now_secs: u64,
    ) -> Result<BinPurgeReport> {
        let bin_tasks = self.query_bin_tasks()?;
        let cutoff_secs = (retention_days as u64) * 86_400;
        let mut report = BinPurgeReport::default();

        for task in bin_tasks {
            if let Some(ref del_at) = task.deleted_at {
                match crate::traits::SystemClock::parse_iso8601_strict(del_at) {
                    Ok(del_secs) => {
                        if now_secs >= del_secs && now_secs - del_secs >= cutoff_secs {
                            self.hard_delete_task(task.code.as_str())?;
                            report
                                .purged
                                .push((task.code.as_str().to_string(), task.slug.clone()));
                        }
                    }
                    Err(err) => {
                        report.skipped_invalid.push(InvalidLifecycleTimestamp {
                            task_code: task.code.as_str().to_string(),
                            field: "deleted_at".to_string(),
                            raw_value: del_at.clone(),
                            reason: err.to_string(),
                        });
                    }
                }
            }
        }

        Ok(report)
    }

    pub fn purge_expired_bin(
        &self,
        retention_days: u32,
        now_secs: u64,
    ) -> Result<Vec<(String, String)>> {
        Ok(self
            .purge_expired_bin_detailed(retention_days, now_secs)?
            .purged)
    }

    pub fn archive_completed_tasks_older_than_detailed(
        &self,
        archive_days: u32,
        now_secs: u64,
        now_iso: &str,
    ) -> Result<AutoArchiveReport> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT code, last_updated, created FROM tasks
                WHERE deleted_at IS NULL AND archived = 0 AND stage = 'TASK_COMPLETED'
                "#,
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;

        let cutoff_secs = (archive_days as u64) * 86_400;
        let mut codes_to_archive = Vec::new();
        let mut skipped_invalid = Vec::new();

        let rows = stmt
            .query_map([], |row| {
                let code: String = row.get(0)?;
                let last_updated: String = row.get(1)?;
                let created: String = row.get(2)?;
                Ok((code, last_updated, created))
            })
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;

        for r in rows.flatten() {
            let (code, last_updated, created) = r;
            let (field, ts) = if !last_updated.trim().is_empty() {
                ("last_updated", last_updated)
            } else {
                ("created", created)
            };
            match crate::traits::SystemClock::parse_iso8601_strict(&ts) {
                Ok(task_secs) => {
                    if now_secs >= task_secs && now_secs - task_secs >= cutoff_secs {
                        codes_to_archive.push(code);
                    }
                }
                Err(err) => {
                    skipped_invalid.push(InvalidLifecycleTimestamp {
                        task_code: code,
                        field: field.to_string(),
                        raw_value: ts,
                        reason: err.to_string(),
                    });
                }
            }
        }

        drop(stmt);
        drop(conn);

        let archived_count = codes_to_archive.len();
        for code in codes_to_archive {
            self.archive_task(&code, true, Some(now_iso))?;
        }

        Ok(AutoArchiveReport {
            archived_count,
            skipped_invalid,
        })
    }

    pub fn archive_completed_tasks_older_than(
        &self,
        archive_days: u32,
        now_secs: u64,
        now_iso: &str,
    ) -> Result<usize> {
        Ok(self
            .archive_completed_tasks_older_than_detailed(archive_days, now_secs, now_iso)?
            .archived_count)
    }

    #[cfg(test)]
    pub fn insert_task_artifact_raw(
        &self,
        task_code: &str,
        path: &str,
        content: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            "INSERT INTO task_artifacts (task_code, path, content, modified_ms) VALUES (?1, ?2, ?3, ?4)",
            params![task_code, path, content, 1000i64],
        )
        .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn sync_task_artifacts(&self, task_code: &str, task_dir: &Path) -> Result<()> {
        let meta = std::fs::symlink_metadata(task_dir).map_err(|e| OrchestratorError::Io {
            context: format!("inspecting task directory root {}", task_dir.display()),
            source: e,
        })?;

        if meta.file_type().is_symlink() {
            return Err(OrchestratorError::InvalidTaskRoot {
                path: task_dir.to_path_buf(),
                reason: "Task directory root must not be a symlink".to_string(),
            });
        }

        if !meta.is_dir() {
            return Err(OrchestratorError::InvalidTaskRoot {
                path: task_dir.to_path_buf(),
                reason: "Task directory root must be a directory".to_string(),
            });
        }

        struct CollectorState {
            entries_examined: usize,
            bytes_read: usize,
        }

        fn collect(
            root: &Path,
            dir: &Path,
            depth: usize,
            state: &mut CollectorState,
            files: &mut Vec<TaskArtifact>,
        ) -> Result<()> {
            if depth > MAX_ARTIFACT_DIRECTORY_DEPTH {
                return Err(OrchestratorError::ArtifactRefreshExceeded {
                    reason: format!(
                        "Directory depth {depth} exceeds limit of {MAX_ARTIFACT_DIRECTORY_DEPTH}"
                    ),
                });
            }

            let entries = std::fs::read_dir(dir).map_err(|e| OrchestratorError::Io {
                context: format!("reading task directory {}", dir.display()),
                source: e,
            })?;

            for entry in entries {
                let entry = entry.map_err(|e| OrchestratorError::Io {
                    context: format!("reading task directory entry in {}", dir.display()),
                    source: e,
                })?;

                state.entries_examined += 1;
                if state.entries_examined > MAX_ARTIFACT_ENTRIES_EXAMINED {
                    return Err(OrchestratorError::ArtifactRefreshExceeded {
                        reason: format!(
                            "Examined {} entries, exceeding traversal limit of {}",
                            state.entries_examined, MAX_ARTIFACT_ENTRIES_EXAMINED
                        ),
                    });
                }

                let kind = entry.file_type().map_err(|e| OrchestratorError::Io {
                    context: format!("inspecting file type for {}", entry.path().display()),
                    source: e,
                })?;

                if entry.file_name().to_string_lossy().starts_with('.') || kind.is_symlink() {
                    continue;
                }

                let path = entry.path();
                if kind.is_dir() {
                    collect(root, &path, depth + 1, state, files)?;
                } else if kind.is_file() {
                    let rel_path_str = path
                        .strip_prefix(root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned();

                    if rel_path_str.len() > MAX_ARTIFACT_PATH_BYTES {
                        return Err(OrchestratorError::ArtifactRefreshExceeded {
                            reason: format!(
                                "Path length {} exceeds limit of {} bytes for {rel_path_str}",
                                rel_path_str.len(),
                                MAX_ARTIFACT_PATH_BYTES
                            ),
                        });
                    }

                    let remaining_scan = MAX_ARTIFACT_SCAN_BYTES.saturating_sub(state.bytes_read);
                    let candidate_limit = MAX_ARTIFACT_CANDIDATE_BYTES.min(remaining_scan);

                    let mut file =
                        std::fs::File::open(&path).map_err(|e| OrchestratorError::Io {
                            context: format!("opening artifact candidate {}", path.display()),
                            source: e,
                        })?;

                    use std::io::Read;
                    let mut buf = Vec::new();
                    file.by_ref()
                        .take((candidate_limit + 1) as u64)
                        .read_to_end(&mut buf)
                        .map_err(|e| OrchestratorError::Io {
                            context: format!("reading artifact candidate {}", path.display()),
                            source: e,
                        })?;

                    if buf.len() > candidate_limit {
                        return Err(OrchestratorError::ArtifactRefreshExceeded {
                            reason: if buf.len() > MAX_ARTIFACT_CANDIDATE_BYTES {
                                format!(
                                    "Candidate file {rel_path_str} exceeds limit of {} bytes",
                                    MAX_ARTIFACT_CANDIDATE_BYTES
                                )
                            } else {
                                format!(
                                    "Total bytes read exceeded scan budget of {} bytes",
                                    MAX_ARTIFACT_SCAN_BYTES
                                )
                            },
                        });
                    }

                    state.bytes_read += buf.len();

                    if !buf.contains(&0) {
                        if let Ok(content) = String::from_utf8(buf) {
                            let modified_ms = entry
                                .metadata()
                                .and_then(|m| m.modified().or_else(|_| m.created()))
                                .map(|t| {
                                    t.duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_millis() as i64
                                })
                                .unwrap_or(0);
                            files.push(TaskArtifact {
                                path: rel_path_str,
                                content,
                                modified_ms,
                            });
                        }
                    }
                }
            }
            Ok(())
        }

        let mut files = Vec::new();
        let mut state = CollectorState {
            entries_examined: 0,
            bytes_read: 0,
        };
        collect(task_dir, task_dir, 0, &mut state, &mut files)?;

        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn
            .transaction()
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        for file in files {
            tx.execute(
                "INSERT INTO task_artifacts (task_code, path, content, modified_ms) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(task_code, path) DO UPDATE SET content = excluded.content, modified_ms = excluded.modified_ms
                 WHERE content != excluded.content OR modified_ms != excluded.modified_ms",
                params![task_code, file.path, file.content, file.modified_ms],
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        }

        let (retained_count, retained_bytes): (i64, i64) = tx
            .query_row(
                "SELECT count(*), coalesce(sum(octet_length(content)), 0) FROM task_artifacts WHERE task_code = ?1",
                params![task_code],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;

        if retained_count > MAX_ARTIFACT_RETAINED_FILES as i64 {
            return Err(OrchestratorError::ArtifactRefreshExceeded {
                reason: format!(
                    "Retained file count {retained_count} exceeds limit of {MAX_ARTIFACT_RETAINED_FILES}"
                ),
            });
        }

        if retained_bytes > MAX_ARTIFACT_RETAINED_CONTENT_BYTES as i64 {
            return Err(OrchestratorError::ArtifactRefreshExceeded {
                reason: format!(
                    "Retained content size {retained_bytes} bytes exceeds limit of {MAX_ARTIFACT_RETAINED_CONTENT_BYTES} bytes"
                ),
            });
        }

        tx.commit()
            .map_err(|e| OrchestratorError::Database(e.to_string()))
    }

    pub fn query_task_artifacts(&self, task_code: &str) -> Result<Vec<TaskArtifact>> {
        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn
            .transaction()
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;

        {
            let mut preflight_stmt = tx
                .prepare(
                    "SELECT octet_length(path), octet_length(content)
                     FROM task_artifacts
                     WHERE task_code = ?1
                     LIMIT ?2",
                )
                .map_err(|e| OrchestratorError::Database(e.to_string()))?;

            let rows = preflight_stmt
                .query_map(
                    params![task_code, (MAX_ARTIFACT_RETAINED_FILES + 1) as i64],
                    |row| {
                        let path_len: i64 = row.get(0)?;
                        let content_len: i64 = row.get(1)?;
                        Ok((path_len, content_len))
                    },
                )
                .map_err(|e| OrchestratorError::Database(e.to_string()))?;

            let mut row_count = 0usize;
            let mut total_content_bytes = 0usize;
            for r in rows {
                let (path_len, content_len) =
                    r.map_err(|e| OrchestratorError::Database(e.to_string()))?;
                row_count += 1;
                if row_count > MAX_ARTIFACT_RETAINED_FILES {
                    return Err(OrchestratorError::ArtifactRetentionExceeded {
                        reason: format!(
                            "Stored artifact count exceeds limit of {MAX_ARTIFACT_RETAINED_FILES}"
                        ),
                    });
                }
                if path_len as usize > MAX_ARTIFACT_PATH_BYTES {
                    return Err(OrchestratorError::ArtifactRetentionExceeded {
                        reason: format!(
                            "Stored artifact path length {path_len} bytes exceeds limit of {MAX_ARTIFACT_PATH_BYTES} bytes"
                        ),
                    });
                }
                total_content_bytes += content_len as usize;
                if total_content_bytes > MAX_ARTIFACT_RETAINED_CONTENT_BYTES {
                    return Err(OrchestratorError::ArtifactRetentionExceeded {
                        reason: format!(
                            "Stored artifact content size {total_content_bytes} bytes exceeds limit of {MAX_ARTIFACT_RETAINED_CONTENT_BYTES} bytes"
                        ),
                    });
                }
            }
        }

        let mut stmt = tx
            .prepare(
                "SELECT path, content, modified_ms
                 FROM task_artifacts
                 WHERE task_code = ?1
                 ORDER BY modified_ms ASC, path ASC",
            )
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([task_code], |row| {
                Ok(TaskArtifact {
                    path: row.get(0)?,
                    content: row.get(1)?,
                    modified_ms: row.get(2)?,
                })
            })
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;

        let artifacts = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;

        drop(stmt);
        tx.commit()
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        Ok(artifacts)
    }

    pub fn record_phase_log(&self, params: NewPhaseLogParams<'_>) -> Result<i64> {
        self.record_phase_log_with_agent_and_usage(params, None, None, None)
    }

    pub fn record_phase_log_with_usage(
        &self,
        params: NewPhaseLogParams<'_>,
        usage: Option<&crate::provider::TokenUsage>,
    ) -> Result<i64> {
        self.record_phase_log_with_agent_and_usage(params, None, None, usage)
    }

    pub fn record_phase_log_with_agent_and_usage(
        &self,
        params: NewPhaseLogParams<'_>,
        provider: Option<&str>,
        explicit_model: Option<&str>,
        usage: Option<&crate::provider::TokenUsage>,
    ) -> Result<i64> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let provider = provider.map(str::trim).filter(|s| !s.is_empty());
        let model = explicit_model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                usage
                    .and_then(|u| u.model.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        let input_tokens = usage.and_then(|u| u.input_tokens).map(|v| v as i64);
        let output_tokens = usage.and_then(|u| u.output_tokens).map(|v| v as i64);
        let cache_read_tokens = usage.and_then(|u| u.cache_read_tokens).map(|v| v as i64);
        let cache_write_tokens = usage.and_then(|u| u.cache_write_tokens).map(|v| v as i64);
        let cost_usd = usage.and_then(|u| u.resolved_cost_usd());

        conn.execute(
            r#"
            INSERT INTO phase_logs (
                run_id, task_code, phase, status, verdict, log_output, started_at, completed_at, duration_ms,
                provider, model, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_usd
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                COALESCE(?10, (SELECT provider FROM task_runs WHERE run_id = ?1 LIMIT 1)),
                COALESCE(?11, (SELECT model FROM task_runs WHERE run_id = ?1 LIMIT 1)),
                ?12, ?13, ?14, ?15, ?16
            )
            "#,
            params![
                params.run_id,
                params.task_code,
                params.phase,
                params.status,
                params.verdict,
                params.log_output,
                params.started_at,
                params.completed_at,
                params.duration_ms,
                provider,
                model,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_usd,
            ],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to insert phase log for {} phase {}: {e}",
                params.task_code, params.phase
            ))
        })?;

        let row_id = conn.last_insert_rowid();
        if let Some(p) = provider {
            let _ = conn.execute(
                r#"
                UPDATE task_runs
                SET provider = CASE WHEN provider = 'flow' OR provider = 'orchestrator' OR provider = '' THEN ?1 ELSE provider END,
                    model = COALESCE(model, ?2)
                WHERE run_id = ?3
                "#,
                params![p, model, params.run_id],
            );
        }
        Ok(row_id)
    }

    pub fn query_task_runs(&self, task_code: &str) -> Result<Vec<TaskRunRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, run_id, task_code, slug, status, provider, model, started_at, completed_at, duration_ms
                FROM task_runs
                WHERE task_code = ?1
                ORDER BY started_at DESC, id DESC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare run query: {e}")))?;

        let rows = stmt
            .query_map(params![task_code], |row| {
                Ok(TaskRunRecord {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    task_code: row.get(2)?,
                    slug: row.get(3)?,
                    status: row.get(4)?,
                    provider: row.get(5)?,
                    model: row.get(6)?,
                    started_at: row.get(7)?,
                    completed_at: row.get(8)?,
                    duration_ms: row.get(9)?,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute run query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read run record: {e}"))
            })?);
        }
        Ok(records)
    }

    fn row_to_phase_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<PhaseLogRecord> {
        Ok(PhaseLogRecord {
            id: row.get(0)?,
            run_id: row.get(1)?,
            task_code: row.get(2)?,
            phase: row.get(3)?,
            status: row.get(4)?,
            verdict: row.get(5)?,
            log_output: row.get(6)?,
            started_at: row.get(7)?,
            completed_at: row.get(8)?,
            duration_ms: row.get(9)?,
            provider: row.get(10)?,
            model: row.get(11)?,
        })
    }

    fn run_belongs_to_task(conn: &Connection, task_code: &str, run_id: &str) -> Result<bool> {
        let mut stmt = conn
            .prepare(
                r#"
                SELECT 1 FROM task_runs WHERE run_id = ?1 AND task_code = ?2
                UNION ALL
                SELECT 1 FROM phase_logs WHERE run_id = ?1 AND task_code = ?2
                LIMIT 1
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare run ownership query: {e}"))
            })?;

        let mut rows = stmt
            .query_map(params![run_id, task_code], |_| Ok(()))
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute run ownership query: {e}"))
            })?;

        Ok(rows.next().is_some())
    }

    fn query_latest_orphan_phase_run_id(
        conn: &Connection,
        task_code: &str,
    ) -> Result<Option<String>> {
        let mut stmt = conn
            .prepare(
                r#"
                SELECT run_id
                FROM phase_logs
                WHERE task_code = ?1
                ORDER BY id DESC
                LIMIT 1
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to prepare orphan phase run query: {e}"
                ))
            })?;

        let mut rows = stmt
            .query_map(params![task_code], |row| row.get::<_, String>(0))
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute orphan phase run query: {e}"
                ))
            })?;

        if let Some(run_id_res) = rows.next() {
            let run_id = run_id_res.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read orphan run_id: {e}"))
            })?;
            return Ok(Some(run_id));
        }

        Ok(None)
    }

    pub fn query_phase_logs(&self, run_id: &str) -> Result<Vec<PhaseLogRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, run_id, task_code, phase, status, verdict, log_output, started_at, completed_at, duration_ms, provider, model
                FROM phase_logs
                WHERE run_id = ?1
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare phase query: {e}")))?;

        let rows = stmt
            .query_map(params![run_id], Self::row_to_phase_log)
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute phase query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read phase log: {e}"))
            })?);
        }
        Ok(records)
    }

    pub fn query_task_phase_logs_by_run(
        &self,
        task_code: &str,
        run_id: &str,
    ) -> Result<Option<Vec<PhaseLogRecord>>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        if !Self::run_belongs_to_task(&conn, task_code, run_id)? {
            return Ok(None);
        }

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, run_id, task_code, phase, status, verdict, log_output, started_at, completed_at, duration_ms, provider, model
                FROM phase_logs
                WHERE run_id = ?1 AND task_code = ?2
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare phase query: {e}")))?;

        let rows = stmt
            .query_map(params![run_id, task_code], Self::row_to_phase_log)
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute phase query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read phase log: {e}"))
            })?);
        }
        Ok(Some(records))
    }

    pub fn query_initial_phase_replay(
        &self,
        task_code: &str,
        run_id: &str,
        limit: usize,
    ) -> Result<Vec<PhaseLogRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, run_id, task_code, phase, status, verdict, log_output, started_at, completed_at, duration_ms, provider, model
                FROM (
                    SELECT id, run_id, task_code, phase, status, verdict, log_output, started_at, completed_at, duration_ms, provider, model
                    FROM phase_logs
                    WHERE task_code = ?1 AND run_id = ?2
                    ORDER BY id DESC
                    LIMIT ?3
                )
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare initial replay query: {e}")))?;

        let rows = stmt
            .query_map(
                params![task_code, run_id, limit as i64],
                Self::row_to_phase_log,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute initial replay query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read initial phase record: {e}"))
            })?);
        }
        Ok(records)
    }

    pub fn query_phase_logs_after(
        &self,
        task_code: &str,
        run_id: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<PhaseLogRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, run_id, task_code, phase, status, verdict, log_output, started_at, completed_at, duration_ms, provider, model
                FROM phase_logs
                WHERE task_code = ?1 AND run_id = ?2 AND id > ?3
                ORDER BY id ASC
                LIMIT ?4
                "#,
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare phase after query: {e}")))?;

        let rows = stmt
            .query_map(
                params![task_code, run_id, after_id, limit as i64],
                Self::row_to_phase_log,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute phase after query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read phase log record: {e}"))
            })?);
        }
        Ok(records)
    }

    pub fn query_latest_run_id(&self, task_code: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT run_id
                FROM task_runs
                WHERE task_code = ?1
                ORDER BY started_at DESC, id DESC
                LIMIT 1
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare latest run query: {e}"))
            })?;

        let mut rows = stmt
            .query_map(params![task_code], |row| row.get::<_, String>(0))
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute latest run query: {e}"))
            })?;

        if let Some(run_id_res) = rows.next() {
            let run_id = run_id_res
                .map_err(|e| OrchestratorError::Database(format!("Failed to read run_id: {e}")))?;
            return Ok(Some(run_id));
        }

        Self::query_latest_orphan_phase_run_id(&conn, task_code)
    }

    pub fn query_latest_run_and_status(&self, task_code: &str) -> Result<Option<(String, String)>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT run_id, status
                FROM task_runs
                WHERE task_code = ?1
                ORDER BY started_at DESC, id DESC
                LIMIT 1
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to prepare latest run and status query: {e}"
                ))
            })?;

        let mut rows = stmt
            .query_map(params![task_code], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute latest run and status query: {e}"
                ))
            })?;

        if let Some(res) = rows.next() {
            let pair = res.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read run_id and status: {e}"))
            })?;
            return Ok(Some(pair));
        }

        Ok(Self::query_latest_orphan_phase_run_id(&conn, task_code)?
            .map(|run_id| (run_id, "unknown".to_string())))
    }

    pub fn query_task_control_state(&self, task_code: &str) -> Result<Option<(bool, String)>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT paused, status
                FROM tasks
                WHERE code = ?1 AND deleted_at IS NULL
                LIMIT 1
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to prepare task control state query: {e}"
                ))
            })?;

        let mut rows = stmt
            .query_map(params![task_code], |row| {
                let paused_int: i32 = row.get(0)?;
                let status: String = row.get(1)?;
                Ok((paused_int != 0, status))
            })
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute task control state query: {e}"
                ))
            })?;

        if let Some(res) = rows.next() {
            let pair = res.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read task control state: {e}"))
            })?;
            return Ok(Some(pair));
        }

        Ok(None)
    }

    pub fn query_latest_phase_logs(&self, task_code: &str) -> Result<Vec<PhaseLogRecord>> {
        let latest_run_id = match self.query_latest_run_id(task_code)? {
            Some(rid) => rid,
            None => return Ok(Vec::new()),
        };

        self.query_phase_logs(&latest_run_id)
    }

    pub fn record_commentary(&self, params: NewCommentaryParams<'_>) -> Result<i64> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            r#"
            INSERT INTO phase_commentary (task_code, target_phase, commentary, author, created_at, consumed)
            VALUES (?1, ?2, ?3, ?4, ?5, 0)
            "#,
            params![
                params.task_code,
                params.target_phase,
                params.commentary,
                params.author,
                params.created_at,
            ],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to record commentary for task {}: {e}",
                params.task_code
            ))
        })?;

        Ok(conn.last_insert_rowid())
    }

    pub fn query_commentary(&self, task_code: &str) -> Result<Vec<PhaseCommentaryRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, task_code, target_phase, commentary, author, created_at, consumed
                FROM phase_commentary
                WHERE task_code = ?1
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare commentary query: {e}"))
            })?;

        let rows = stmt
            .query_map(params![task_code], |row| {
                let consumed_int: i64 = row.get(6)?;
                Ok(PhaseCommentaryRecord {
                    id: row.get(0)?,
                    task_code: row.get(1)?,
                    target_phase: row.get(2)?,
                    commentary: row.get(3)?,
                    author: row.get(4)?,
                    created_at: row.get(5)?,
                    consumed: consumed_int != 0,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute commentary query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read commentary record: {e}"))
            })?);
        }
        Ok(records)
    }

    pub fn query_unconsumed_commentary(
        &self,
        task_code: &str,
        phase: &str,
    ) -> Result<Vec<PhaseCommentaryRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, task_code, target_phase, commentary, author, created_at, consumed
                FROM phase_commentary
                WHERE task_code = ?1 COLLATE NOCASE AND consumed = 0 
                  AND (target_phase = ?2 COLLATE NOCASE OR target_phase = 'any' OR target_phase = 'all' OR target_phase = '' OR target_phase IS NULL)
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare unconsumed commentary query: {e}")))?;

        let rows = stmt
            .query_map(params![task_code, phase], |row| {
                let consumed_int: i64 = row.get(6)?;
                Ok(PhaseCommentaryRecord {
                    id: row.get(0)?,
                    task_code: row.get(1)?,
                    target_phase: row.get(2)?,
                    commentary: row.get(3)?,
                    author: row.get(4)?,
                    created_at: row.get(5)?,
                    consumed: consumed_int != 0,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to execute unconsumed commentary query: {e}"
                ))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!(
                    "Failed to read unconsumed commentary record: {e}"
                ))
            })?);
        }
        Ok(records)
    }

    pub fn mark_commentary_consumed(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            "UPDATE phase_commentary SET consumed = 1 WHERE id = ?1",
            params![id],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!("Failed to mark commentary {id} as consumed: {e}"))
        })?;

        Ok(())
    }

    pub fn mark_all_commentary_consumed(&self, task_code: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            "UPDATE phase_commentary SET consumed = 1 WHERE task_code = ?1 COLLATE NOCASE",
            params![task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to mark all commentary for {task_code} as consumed: {e}"
            ))
        })?;

        Ok(())
    }

    pub fn reset_commentary_consumed(&self, task_code: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            "UPDATE phase_commentary SET consumed = 0 WHERE task_code = ?1 COLLATE NOCASE",
            params![task_code],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to reset commentary for {task_code} to unconsumed: {e}"
            ))
        })?;

        Ok(())
    }

    pub fn query_task_analytics(&self, task_code: &str) -> Result<TaskExecutionAnalytics> {
        let runs = self.query_task_runs(task_code)?;
        let total_runs = runs.len();
        let total_duration_ms: i64 = runs.iter().filter_map(|r| r.duration_ms).sum();
        let latest_status = runs.first().map(|r| r.status.clone());

        let phase_timings = self.query_latest_phase_timings(task_code)?;
        let (agents, agent_history) = self.collect_task_agent_history(task_code, &runs)?;

        Ok(TaskExecutionAnalytics {
            task_code: task_code.to_string(),
            total_runs,
            total_duration_ms,
            latest_status,
            phase_timings,
            agents,
            agent_history,
        })
    }

    fn collect_task_agent_history(
        &self,
        task_code: &str,
        runs_desc: &[TaskRunRecord],
    ) -> Result<(Vec<String>, Vec<TaskAgentHistoryEntry>)> {
        struct PhaseAgentRow {
            run_id: String,
            phase: String,
            status: String,
            provider: Option<String>,
            model: Option<String>,
            started_at: String,
            completed_at: Option<String>,
            duration_ms: Option<i64>,
        }

        let phase_rows = {
            let conn = self.conn.lock().map_err(|_| {
                OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
            })?;
            let mut stmt = conn
                .prepare(
                    "SELECT run_id, phase, status, provider, model, started_at, completed_at, duration_ms
                     FROM phase_logs
                     WHERE task_code = ?1
                     ORDER BY id ASC",
                )
                .map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to prepare phase agent history query: {e}"
                    ))
                })?;
            let mapped = stmt
                .query_map([task_code], |row| {
                    Ok(PhaseAgentRow {
                        run_id: row.get(0)?,
                        phase: row.get(1)?,
                        status: row.get(2)?,
                        provider: row.get(3)?,
                        model: row.get(4)?,
                        started_at: row.get(5)?,
                        completed_at: row.get(6)?,
                        duration_ms: row.get(7)?,
                    })
                })
                .map_err(|e| {
                    OrchestratorError::Database(format!(
                        "Failed to execute phase agent history query: {e}"
                    ))
                })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| {
                OrchestratorError::Database(format!("Failed to read phase agent history row: {e}"))
            })?
        };

        fn is_placeholder_provider(name: &str) -> bool {
            let trimmed = name.trim();
            trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("flow")
                || trimmed.eq_ignore_ascii_case("orchestrator")
        }

        let mut agent_history: Vec<TaskAgentHistoryEntry> = Vec::new();
        let mut seen_run_ids = std::collections::HashSet::new();

        for run in runs_desc.iter().rev() {
            seen_run_ids.insert(run.run_id.as_str());
            let run_phases: Vec<&PhaseAgentRow> = phase_rows
                .iter()
                .filter(|p| p.run_id == run.run_id)
                .collect();

            if run_phases.is_empty() {
                if !is_placeholder_provider(&run.provider) {
                    agent_history.push(TaskAgentHistoryEntry {
                        run_id: run.run_id.clone(),
                        provider: run.provider.clone(),
                        model: run.model.clone(),
                        status: run.status.clone(),
                        started_at: run.started_at.clone(),
                        completed_at: run.completed_at.clone(),
                        duration_ms: run.duration_ms,
                        phases: Vec::new(),
                    });
                }
                continue;
            }

            let mut segments: Vec<TaskAgentHistoryEntry> = Vec::new();
            for p in run_phases {
                let eff_provider_str = p
                    .provider
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !is_placeholder_provider(s))
                    .or_else(|| {
                        (!is_placeholder_provider(&run.provider)).then_some(run.provider.as_str())
                    });
                let Some(eff_provider_raw) = eff_provider_str else {
                    continue;
                };
                let eff_provider = eff_provider_raw.to_string();
                let eff_model = p
                    .model
                    .clone()
                    .filter(|m| !m.trim().is_empty())
                    .or_else(|| {
                        (eff_provider == run.provider)
                            .then(|| run.model.clone())
                            .flatten()
                    });

                if let Some(last) = segments
                    .last_mut()
                    .filter(|seg| seg.provider == eff_provider && seg.model == eff_model)
                {
                    if !last.phases.iter().any(|existing| existing == &p.phase) {
                        last.phases.push(p.phase.clone());
                    }
                    last.completed_at =
                        p.completed_at.clone().or_else(|| last.completed_at.clone());
                    if let Some(d) = p.duration_ms {
                        last.duration_ms = Some(last.duration_ms.unwrap_or(0).saturating_add(d));
                    }
                    if p.status.eq_ignore_ascii_case("failed") {
                        last.status = "failed".to_string();
                    }
                } else {
                    segments.push(TaskAgentHistoryEntry {
                        run_id: run.run_id.clone(),
                        provider: eff_provider,
                        model: eff_model,
                        status: run.status.clone(),
                        started_at: p.started_at.clone(),
                        completed_at: p.completed_at.clone().or_else(|| run.completed_at.clone()),
                        duration_ms: p.duration_ms.or(run.duration_ms),
                        phases: vec![p.phase.clone()],
                    });
                }
            }

            if segments.len() == 1 {
                segments[0].started_at = run.started_at.clone();
                segments[0].completed_at = run.completed_at.clone();
                segments[0].duration_ms = run.duration_ms;
                segments[0].status = run.status.clone();
            }
            agent_history.extend(segments);
        }

        for p in &phase_rows {
            if seen_run_ids.contains(p.run_id.as_str()) {
                continue;
            }
            let Some(prov) = p
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|s| !is_placeholder_provider(s))
            else {
                continue;
            };
            let eff_model = p.model.clone().filter(|m| !m.trim().is_empty());
            if let Some(last) = agent_history.last_mut().filter(|seg| {
                seg.run_id == p.run_id && seg.provider == prov && seg.model == eff_model
            }) {
                if !last.phases.iter().any(|existing| existing == &p.phase) {
                    last.phases.push(p.phase.clone());
                }
                last.completed_at = p.completed_at.clone().or_else(|| last.completed_at.clone());
                if let Some(d) = p.duration_ms {
                    last.duration_ms = Some(last.duration_ms.unwrap_or(0).saturating_add(d));
                }
                last.status = p.status.clone();
            } else {
                agent_history.push(TaskAgentHistoryEntry {
                    run_id: p.run_id.clone(),
                    provider: prov.to_string(),
                    model: eff_model,
                    status: p.status.clone(),
                    started_at: p.started_at.clone(),
                    completed_at: p.completed_at.clone(),
                    duration_ms: p.duration_ms,
                    phases: vec![p.phase.clone()],
                });
            }
        }

        let mut agents: Vec<String> = Vec::new();
        for entry in &agent_history {
            let label = format_agent_display_label(&entry.provider, entry.model.as_deref());
            if !label.is_empty() && !agents.iter().any(|existing| existing == &label) {
                agents.push(label);
            }
        }

        Ok((agents, agent_history))
    }

    pub fn query_finops_overview(&self) -> Result<FinOpsOverview> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT task_code, run_id, model, input_tokens, output_tokens,
                       cache_read_tokens, cache_write_tokens, cost_usd, started_at
                FROM phase_logs
                WHERE input_tokens IS NOT NULL
                   OR output_tokens IS NOT NULL
                   OR cache_read_tokens IS NOT NULL
                   OR cache_write_tokens IS NOT NULL
                   OR cost_usd IS NOT NULL
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare FinOps query: {e}"))
            })?;

        struct Acc {
            runs: std::collections::BTreeSet<String>,
            models: std::collections::BTreeSet<String>,
            stages_recorded: usize,
            input_tokens: u64,
            output_tokens: u64,
            cache_read_tokens: u64,
            cache_write_tokens: u64,
            cost_usd: f64,
            has_cost: bool,
            last_activity: Option<String>,
        }

        let mut by_task: BTreeMap<String, Acc> = BTreeMap::new();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<f64>>(7)?,
                    row.get::<_, String>(8)?,
                ))
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to query FinOps rows: {e}"))
            })?;

        for row in rows {
            let (code, run_id, model, in_t, out_t, cr_t, cw_t, cost, started_at) =
                row.map_err(|e| {
                    OrchestratorError::Database(format!("Failed to read FinOps row: {e}"))
                })?;
            let entry = by_task.entry(code).or_insert_with(|| Acc {
                runs: std::collections::BTreeSet::new(),
                models: std::collections::BTreeSet::new(),
                stages_recorded: 0,
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: 0.0,
                has_cost: false,
                last_activity: None,
            });
            entry.runs.insert(run_id);
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                entry.models.insert(m);
            }
            entry.stages_recorded += 1;
            entry.input_tokens = entry
                .input_tokens
                .saturating_add(in_t.unwrap_or(0).max(0) as u64);
            entry.output_tokens = entry
                .output_tokens
                .saturating_add(out_t.unwrap_or(0).max(0) as u64);
            entry.cache_read_tokens = entry
                .cache_read_tokens
                .saturating_add(cr_t.unwrap_or(0).max(0) as u64);
            entry.cache_write_tokens = entry
                .cache_write_tokens
                .saturating_add(cw_t.unwrap_or(0).max(0) as u64);
            if let Some(c) = cost.filter(|v| v.is_finite() && *v >= 0.0) {
                entry.cost_usd += c;
                entry.has_cost = true;
            }
            entry.last_activity = Some(started_at);
        }

        let mut total_input = 0u64;
        let mut total_output = 0u64;
        let mut total_cr = 0u64;
        let mut total_cw = 0u64;
        let mut total_cost = 0.0f64;

        let mut tasks: Vec<FinOpsTaskSummary> = by_task
            .into_iter()
            .map(|(task_code, acc)| {
                let total_tokens = acc.input_tokens
                    + acc.output_tokens
                    + acc.cache_read_tokens
                    + acc.cache_write_tokens;
                total_input = total_input.saturating_add(acc.input_tokens);
                total_output = total_output.saturating_add(acc.output_tokens);
                total_cr = total_cr.saturating_add(acc.cache_read_tokens);
                total_cw = total_cw.saturating_add(acc.cache_write_tokens);
                let rounded_cost = (acc.cost_usd * 1_000_000.0).round() / 1_000_000.0;
                total_cost += rounded_cost;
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
                    cost_usd: rounded_cost,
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

        Ok(FinOpsOverview {
            scope: Some("project".to_string()),
            project_root: None,
            project_name: None,
            total_input_tokens: total_input,
            total_output_tokens: total_output,
            total_cache_read_tokens: total_cr,
            total_cache_write_tokens: total_cw,
            total_tokens: total_input + total_output + total_cr + total_cw,
            total_cost_usd: (total_cost * 1_000_000.0).round() / 1_000_000.0,
            tracked_tasks: tasks.len(),
            tasks,
        })
    }

    pub fn query_finops_export_rows(&self) -> Result<Vec<FinOpsExportRow>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT
                    run_id, task_code, phase, status, model,
                    COALESCE(input_tokens, 0), COALESCE(output_tokens, 0),
                    COALESCE(cache_read_tokens, 0), COALESCE(cache_write_tokens, 0),
                    cost_usd, duration_ms, started_at, completed_at
                FROM phase_logs
                WHERE COALESCE(input_tokens, 0) > 0
                   OR COALESCE(output_tokens, 0) > 0
                   OR COALESCE(cache_read_tokens, 0) > 0
                   OR COALESCE(cache_write_tokens, 0) > 0
                   OR cost_usd IS NOT NULL
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare FinOps export query: {e}"))
            })?;

        let rows = stmt
            .query_map([], |row| {
                Ok(FinOpsExportRow {
                    run_id: row.get(0)?,
                    task_code: row.get(1)?,
                    phase: row.get(2)?,
                    status: row.get(3)?,
                    model: row.get(4)?,
                    input_tokens: row.get::<_, i64>(5)?.max(0) as u64,
                    output_tokens: row.get::<_, i64>(6)?.max(0) as u64,
                    cache_read_tokens: row.get::<_, i64>(7)?.max(0) as u64,
                    cache_write_tokens: row.get::<_, i64>(8)?.max(0) as u64,
                    cost_usd: row.get(9)?,
                    duration_ms: row.get(10)?,
                    started_at: row.get(11)?,
                    completed_at: row.get(12)?,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute FinOps export query: {e}"))
            })?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read FinOps export row: {e}"))
            })?);
        }
        Ok(out)
    }

    pub fn query_task_finops(&self, task_code: &str) -> Result<FinOpsTaskDetail> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, run_id, phase, status, model, input_tokens, output_tokens,
                       cache_read_tokens, cache_write_tokens, cost_usd, duration_ms, started_at
                FROM phase_logs
                WHERE task_code = ?1 COLLATE NOCASE
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare task FinOps query: {e}"))
            })?;

        let rows = stmt
            .query_map(params![task_code], |row| {
                let in_t = row.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u64;
                let out_t = row.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0) as u64;
                let cr_t = row.get::<_, Option<i64>>(7)?.unwrap_or(0).max(0) as u64;
                let cw_t = row.get::<_, Option<i64>>(8)?.unwrap_or(0).max(0) as u64;
                Ok(FinOpsPhaseEntry {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    phase: row.get(2)?,
                    status: row.get(3)?,
                    model: row.get(4)?,
                    input_tokens: in_t,
                    output_tokens: out_t,
                    cache_read_tokens: cr_t,
                    cache_write_tokens: cw_t,
                    total_tokens: in_t + out_t + cr_t + cw_t,
                    cost_usd: row.get(9)?,
                    duration_ms: row.get(10)?,
                    started_at: row.get(11)?,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to query task FinOps phases: {e}"))
            })?;

        let mut phases = Vec::new();
        let mut runs = std::collections::BTreeSet::new();
        let mut models = std::collections::BTreeSet::new();
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;
        let mut cache_read_tokens = 0u64;
        let mut cache_write_tokens = 0u64;
        let mut cost_usd = 0.0f64;
        let mut has_cost = false;
        let mut last_activity = None;

        for row in rows {
            let p = row.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read task FinOps phase: {e}"))
            })?;
            runs.insert(p.run_id.clone());
            if let Some(ref m) = p.model {
                if !m.trim().is_empty() {
                    models.insert(m.clone());
                }
            }
            input_tokens = input_tokens.saturating_add(p.input_tokens);
            output_tokens = output_tokens.saturating_add(p.output_tokens);
            cache_read_tokens = cache_read_tokens.saturating_add(p.cache_read_tokens);
            cache_write_tokens = cache_write_tokens.saturating_add(p.cache_write_tokens);
            if let Some(c) = p.cost_usd.filter(|v| v.is_finite() && *v >= 0.0) {
                cost_usd += c;
                has_cost = true;
            }
            last_activity = Some(p.started_at.clone());
            phases.push(p);
        }

        let summary = FinOpsTaskSummary {
            task_code: task_code.to_uppercase(),
            runs: runs.len(),
            stages_recorded: phases.len(),
            models: models.into_iter().collect(),
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            total_tokens: input_tokens + output_tokens + cache_read_tokens + cache_write_tokens,
            cost_usd: (cost_usd * 1_000_000.0).round() / 1_000_000.0,
            has_cost,
            last_activity,
        };

        Ok(FinOpsTaskDetail { summary, phases })
    }

    fn query_latest_phase_timings(&self, task_code: &str) -> Result<Vec<PhaseTimingSummary>> {
        let Some(run_id) = self.query_latest_run_id(task_code)? else {
            return Ok(Vec::new());
        };
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let mut stmt = conn
            .prepare(
                "SELECT phase, status, verdict, duration_ms, started_at, completed_at, provider, model
                 FROM phase_logs
                 WHERE run_id = ?1
                 ORDER BY id ASC",
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare phase timings query: {e}"))
            })?;
        let rows = stmt
            .query_map([run_id], |row| {
                Ok(PhaseTimingSummary {
                    phase: row.get(0)?,
                    status: row.get(1)?,
                    verdict: row.get(2)?,
                    duration_ms: row.get(3)?,
                    started_at: row.get(4)?,
                    completed_at: row.get(5)?,
                    provider: row.get(6)?,
                    model: row.get(7)?,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to query phase timings: {e}"))
            })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| OrchestratorError::Database(format!("Failed to read phase timing: {e}")))
    }

    pub fn record_gate_override(&self, params: NewGateOverrideParams<'_>) -> Result<i64> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        conn.execute(
            r#"
            INSERT INTO gate_overrides (task_code, phase, verdict, reason, reviewer, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![
                params.task_code,
                params.phase,
                params.verdict,
                params.reason,
                params.reviewer,
                params.created_at,
            ],
        )
        .map_err(|e| {
            OrchestratorError::Database(format!(
                "Failed to record gate override for task {}: {e}",
                params.task_code
            ))
        })?;

        Ok(conn.last_insert_rowid())
    }

    pub fn query_gate_overrides(&self, task_code: &str) -> Result<Vec<GateOverrideRecord>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                r#"
                SELECT id, task_code, phase, verdict, reason, reviewer, created_at
                FROM gate_overrides
                WHERE task_code = ?1
                ORDER BY id ASC
                "#,
            )
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare gate overrides query: {e}"))
            })?;

        let rows = stmt
            .query_map(params![task_code], |row| {
                Ok(GateOverrideRecord {
                    id: row.get(0)?,
                    task_code: row.get(1)?,
                    phase: row.get(2)?,
                    verdict: row.get(3)?,
                    reason: row.get(4)?,
                    reviewer: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to execute gate overrides query: {e}"))
            })?;

        let mut records = Vec::new();
        for r in rows {
            records.push(r.map_err(|e| {
                OrchestratorError::Database(format!("Failed to read gate override record: {e}"))
            })?);
        }
        Ok(records)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare("SELECT value FROM app_settings WHERE key = ?1")
            .map_err(|e| {
                OrchestratorError::Database(format!("Failed to prepare get_setting: {e}"))
            })?;

        let mut rows = stmt
            .query(params![key])
            .map_err(|e| OrchestratorError::Database(format!("Failed to query setting: {e}")))?;

        if let Some(row) = rows
            .next()
            .map_err(|e| OrchestratorError::Database(format!("Failed to read setting row: {e}")))?
        {
            let val: String = row.get(0).map_err(|e| {
                OrchestratorError::Database(format!("Failed to get setting value: {e}"))
            })?;
            Ok(Some(val))
        } else {
            Ok(None)
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let clock = crate::traits::SystemClock::new();
        use crate::traits::Clock;
        let now_iso = clock.now_iso8601();

        conn.execute(
            r#"
            INSERT INTO app_settings (key, value, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
            "#,
            params![key, value, now_iso],
        )
        .map_err(|e| OrchestratorError::Database(format!("Failed to upsert setting: {e}")))?;

        Ok(())
    }

    pub fn get_app_settings(&self) -> Result<AppSettings> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare(
                "SELECT key, value FROM app_settings WHERE key IN ('theme', 'parallelism', 'provider', 'provider_settings', 'provider_args', 'archive_days', 'auto_archive', 'auto_cleanup_worktrees', 'worktree_cleanup_days', 'session_mode', 'mcp_all_phases', 'observation_mode', 'auto_decompose', 'auto_queue_dependencies', 'quota_pause')",
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare query: {e}")))?;

        let mut map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let rows = stmt
            .query_map([], |row| {
                let k: String = row.get(0)?;
                let v: String = row.get(1)?;
                Ok((k, v))
            })
            .map_err(|e| OrchestratorError::Database(format!("Failed to execute query: {e}")))?;

        for row in rows {
            let (k, v) =
                row.map_err(|e| OrchestratorError::Database(format!("Failed to read row: {e}")))?;
            map.insert(k, v);
        }

        let theme = map.remove("theme").unwrap_or_else(|| "light".to_string());

        let parallelism = map
            .remove("parallelism")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 32);

        let provider = map
            .remove("provider")
            .unwrap_or_else(|| "gemini".to_string());

        let provider_settings: BTreeMap<String, String> = map
            .remove("provider_settings")
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();

        let provider_args: BTreeMap<String, String> = map
            .remove("provider_args")
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();

        let archive_days = map
            .remove("archive_days")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(3)
            .clamp(1, 365);

        let auto_archive = map
            .remove("auto_archive")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(true);

        let auto_cleanup_worktrees = map
            .remove("auto_cleanup_worktrees")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(true);

        let worktree_cleanup_days = map
            .remove("worktree_cleanup_days")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(3)
            .clamp(1, 365);

        let session_mode = map
            .remove("session_mode")
            .and_then(|v| crate::provider::SessionMode::from_str_strict(&v).ok())
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(default_session_mode);

        let mcp_all_phases = map
            .remove("mcp_all_phases")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
            .unwrap_or(false);

        let observation_mode = map
            .remove("observation_mode")
            .and_then(|v| crate::model::ObservationMode::from_str_strict(&v).ok())
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(default_observation_mode);

        let auto_decompose = map
            .remove("auto_decompose")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no"))
            .unwrap_or_else(default_auto_decompose);

        let auto_queue_dependencies = map
            .remove("auto_queue_dependencies")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
            .unwrap_or(false);

        let quota_pause: QuotaPauseConfig = map
            .remove("quota_pause")
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();

        Ok(AppSettings {
            theme,
            parallelism,
            provider,
            provider_settings,
            provider_args,
            archive_days,
            auto_archive,
            auto_cleanup_worktrees,
            worktree_cleanup_days,
            session_mode,
            mcp_all_phases,
            observation_mode,
            auto_decompose,
            auto_queue_dependencies,
            quota_pause,
        })
    }

    pub fn update_app_settings(&self, settings: &AppSettings) -> Result<()> {
        let theme = if settings.theme.eq_ignore_ascii_case("light") {
            "light"
        } else {
            "dark"
        };
        let parallelism = settings.parallelism.clamp(1, 32).to_string();
        let provider = settings.provider.trim().to_ascii_lowercase();
        let archive_days = settings.archive_days.clamp(1, 365).to_string();
        let auto_archive = if settings.auto_archive {
            "true"
        } else {
            "false"
        };
        let auto_cleanup_worktrees = if settings.auto_cleanup_worktrees {
            "true"
        } else {
            "false"
        };
        let worktree_cleanup_days = settings.worktree_cleanup_days.clamp(1, 365).to_string();
        let prov_settings_json =
            serde_json::to_string(&settings.provider_settings).unwrap_or_else(|_| "{}".to_string());
        let prov_args_json =
            serde_json::to_string(&settings.provider_args).unwrap_or_else(|_| "{}".to_string());
        let session_mode = crate::provider::SessionMode::from_str_strict(&settings.session_mode)
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|_| default_session_mode());
        let mcp_all_phases = if settings.mcp_all_phases {
            "true"
        } else {
            "false"
        };
        let observation_mode =
            crate::model::ObservationMode::from_str_strict(&settings.observation_mode)
                .map(|m| m.as_str().to_string())
                .unwrap_or_else(|_| default_observation_mode());
        let auto_decompose = if settings.auto_decompose {
            "true"
        } else {
            "false"
        };
        let auto_queue_dependencies = if settings.auto_queue_dependencies {
            "true"
        } else {
            "false"
        };
        let quota_pause_json =
            serde_json::to_string(&settings.quota_pause).unwrap_or_else(|_| "{}".to_string());

        let clock = crate::traits::SystemClock::new();
        use crate::traits::Clock;
        let now_iso = clock.now_iso8601();

        let entries = [
            ("theme", theme),
            ("parallelism", &parallelism),
            ("provider", &provider),
            ("archive_days", &archive_days),
            ("auto_archive", auto_archive),
            ("auto_cleanup_worktrees", auto_cleanup_worktrees),
            ("worktree_cleanup_days", &worktree_cleanup_days),
            ("provider_settings", &prov_settings_json),
            ("provider_args", &prov_args_json),
            ("session_mode", &session_mode),
            ("mcp_all_phases", mcp_all_phases),
            ("observation_mode", &observation_mode),
            ("auto_decompose", auto_decompose),
            ("auto_queue_dependencies", auto_queue_dependencies),
            ("quota_pause", &quota_pause_json),
        ];

        let mut conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let tx = conn.transaction().map_err(|e| {
            OrchestratorError::Database(format!("Failed to start transaction: {e}"))
        })?;

        for (key, val) in entries {
            tx.execute(
                r#"
                INSERT INTO app_settings (key, value, updated_at)
                VALUES (?1, ?2, ?3)
                ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
                "#,
                params![key, val, now_iso],
            )
            .map_err(|e| OrchestratorError::Database(format!("Failed to upsert setting: {e}")))?;
        }

        tx.commit().map_err(|e| {
            OrchestratorError::Database(format!("Failed to commit settings transaction: {e}"))
        })?;

        Ok(())
    }

    pub fn get_quota_pause_latch(&self) -> Result<QuotaPauseLatch> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'quota_pause_state'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| OrchestratorError::Database(e.to_string()))?;
        Ok(raw
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default())
    }

    pub fn save_quota_pause_latch(&self, latch: &QuotaPauseLatch) -> Result<()> {
        let json = serde_json::to_string(latch).map_err(|e| {
            OrchestratorError::Database(format!("Failed to serialize quota latch: {e}"))
        })?;
        let now_iso = {
            use crate::traits::Clock;
            crate::traits::SystemClock::new().now_iso8601()
        };
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            r#"
            INSERT INTO app_settings (key, value, updated_at)
            VALUES ('quota_pause_state', ?1, ?2)
            ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
            "#,
            params![json, now_iso],
        )
        .map_err(|e| OrchestratorError::Database(format!("Failed to save quota latch: {e}")))?;
        Ok(())
    }

    pub fn get_command_receipt(&self, command_id: &str) -> Result<Option<(String, String)>> {
        let trimmed = command_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.query_row(
            "SELECT entity_id, response_json FROM cp_command_receipts WHERE command_id = ?1",
            [trimmed],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| OrchestratorError::Database(format!("Failed to query command receipt: {e}")))
    }

    pub fn save_command_receipt(
        &self,
        command_id: &str,
        entity_id: &str,
        response_json: &str,
        now_iso: &str,
    ) -> Result<()> {
        let trimmed = command_id.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;
        conn.execute(
            r#"
            INSERT INTO cp_command_receipts (command_id, entity_id, response_json, created_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(command_id) DO NOTHING
            "#,
            params![trimmed, entity_id, response_json, now_iso],
        )
        .map_err(|e| OrchestratorError::Database(format!("Failed to save command receipt: {e}")))?;
        Ok(())
    }

    pub fn set_task_cli_override(&self, task_code: &str, provider: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let code = task_code.trim().to_uppercase();
        match provider
            .map(|p| p.trim())
            .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("default"))
        {
            Some(prov) => {
                let clock = crate::traits::SystemClock::new();
                use crate::traits::Clock;
                let now_iso = clock.now_iso8601();
                conn.execute(
                    r#"
                    INSERT INTO task_cli_overrides (task_code, provider, updated_at)
                    VALUES (?1, ?2, ?3)
                    ON CONFLICT(task_code) DO UPDATE SET provider = excluded.provider, updated_at = excluded.updated_at
                    "#,
                    params![code, prov, now_iso],
                )
                .map_err(|e| OrchestratorError::Database(format!("Failed to set task CLI override: {e}")))?;
            }
            None => {
                conn.execute(
                    "DELETE FROM task_cli_overrides WHERE task_code = ?1",
                    params![code],
                )
                .map_err(|e| {
                    OrchestratorError::Database(format!("Failed to clear task CLI override: {e}"))
                })?;
            }
        }

        Ok(())
    }

    pub fn get_task_cli_override(&self, task_code: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let code = task_code.trim().to_uppercase();
        let mut stmt = conn
            .prepare("SELECT provider FROM task_cli_overrides WHERE task_code = ?1")
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare query: {e}")))?;

        let mut rows = stmt.query(params![code]).map_err(|e| {
            OrchestratorError::Database(format!("Failed to query task CLI override: {e}"))
        })?;

        if let Some(row) = rows
            .next()
            .map_err(|e| OrchestratorError::Database(e.to_string()))?
        {
            let prov: String = row
                .get(0)
                .map_err(|e| OrchestratorError::Database(e.to_string()))?;
            Ok(Some(prov))
        } else {
            Ok(None)
        }
    }

    pub fn query_all_task_cli_overrides(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().map_err(|_| {
            OrchestratorError::Database("Poisoned lock on SQLite connection".to_string())
        })?;

        let mut stmt = conn
            .prepare("SELECT task_code, provider FROM task_cli_overrides")
            .map_err(|e| OrchestratorError::Database(format!("Failed to prepare query: {e}")))?;

        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| OrchestratorError::Database(format!("Failed to query overrides: {e}")))?;

        let mut map = HashMap::new();
        for item in rows {
            let (code, prov) = item.map_err(|e| OrchestratorError::Database(e.to_string()))?;
            map.insert(code, prov);
        }

        Ok(map)
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
