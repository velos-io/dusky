use crate::error::{OrchestratorError, Result};
use crate::model::TaskStatus;
use rusqlite::{params, Connection, TransactionBehavior};

pub(crate) fn configure_and_migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
            r#"
            PRAGMA busy_timeout = 5000;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS task_runs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_id TEXT UNIQUE NOT NULL,
                task_code TEXT NOT NULL,
                slug TEXT NOT NULL,
                status TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT,
                started_at TEXT NOT NULL,
                completed_at TEXT,
                duration_ms INTEGER
            );

            CREATE INDEX IF NOT EXISTS idx_task_runs_code ON task_runs(task_code, started_at DESC);

            CREATE TABLE IF NOT EXISTS execution_queue (
                sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                task_code TEXT NOT NULL UNIQUE,
                repo_id TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS tasks (
                code TEXT PRIMARY KEY,
                slug TEXT NOT NULL,
                title TEXT NOT NULL,
                status TEXT NOT NULL,
                priority TEXT NOT NULL,
                created TEXT NOT NULL,
                last_updated TEXT NOT NULL,
                description TEXT,
                commit_hash TEXT,
                user_input TEXT,
                paused INTEGER NOT NULL DEFAULT 1,
                pid INTEGER,
                blocked_by TEXT,
                mode TEXT,
                cli_override TEXT,
                archived INTEGER NOT NULL DEFAULT 0,
                started_at TEXT,
                created_at TEXT,
                blocked_since TEXT,
                blocked_duration_ms INTEGER NOT NULL DEFAULT 0,
                parent_code TEXT,
                scope TEXT,
                archived_at TEXT,
                deleted_at TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);
            CREATE INDEX IF NOT EXISTS idx_tasks_deleted_at ON tasks(deleted_at);
            CREATE INDEX IF NOT EXISTS idx_tasks_archived ON tasks(archived);

            CREATE TABLE IF NOT EXISTS task_artifacts (
                task_code TEXT NOT NULL,
                path TEXT NOT NULL,
                content TEXT NOT NULL,
                modified_ms INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (task_code, path)
            );

            CREATE TABLE IF NOT EXISTS phase_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_id TEXT NOT NULL,
                task_code TEXT NOT NULL,
                phase TEXT NOT NULL,
                status TEXT NOT NULL,
                verdict TEXT,
                log_output TEXT,
                started_at TEXT NOT NULL,
                completed_at TEXT,
                duration_ms INTEGER,
                provider TEXT,
                model TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_phase_logs_run_id ON phase_logs(run_id);
            CREATE INDEX IF NOT EXISTS idx_phase_logs_task_code ON phase_logs(task_code, started_at DESC);
            CREATE INDEX IF NOT EXISTS idx_phase_logs_task_run_id ON phase_logs(task_code, run_id, id ASC);

            CREATE TABLE IF NOT EXISTS phase_commentary (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_code TEXT NOT NULL,
                target_phase TEXT NOT NULL,
                commentary TEXT NOT NULL,
                author TEXT NOT NULL,
                created_at TEXT NOT NULL,
                consumed INTEGER NOT NULL DEFAULT 0
            );

            CREATE INDEX IF NOT EXISTS idx_commentary_task ON phase_commentary(task_code, consumed);

            CREATE TABLE IF NOT EXISTS gate_overrides (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_code TEXT NOT NULL,
                phase TEXT NOT NULL,
                verdict TEXT NOT NULL,
                reason TEXT,
                reviewer TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_gate_overrides_task ON gate_overrides(task_code, phase);

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS task_cli_overrides (
                task_code TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_task_cli_overrides_code ON task_cli_overrides(task_code);

            CREATE TABLE IF NOT EXISTS repositories (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE,
                color_index INTEGER NOT NULL DEFAULT 0,
                selected INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS scheduled_tasks (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                priority TEXT NOT NULL DEFAULT 'HIGH',
                schedule_kind TEXT NOT NULL,
                interval_minutes INTEGER NOT NULL DEFAULT 60,
                time_of_day TEXT NOT NULL DEFAULT '09:00',
                day_of_week INTEGER NOT NULL DEFAULT 1,
                utc_offset_minutes INTEGER NOT NULL DEFAULT 0,
                repo_ids TEXT NOT NULL DEFAULT '[]',
                repo_paths TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1,
                auto_start INTEGER NOT NULL DEFAULT 1,
                skip_if_active INTEGER NOT NULL DEFAULT 1,
                next_run_at TEXT NOT NULL,
                last_run_at TEXT,
                last_task_code TEXT,
                run_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS cp_command_receipts (
                command_id TEXT PRIMARY KEY,
                entity_id TEXT NOT NULL,
                response_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            "#,
        )
        .map_err(|e| OrchestratorError::Database(format!("Failed to execute schema migration: {e}")))?;

    let _ = conn.execute(
        "ALTER TABLE task_artifacts ADD COLUMN modified_ms INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN archived_at TEXT", []);
    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN deleted_at TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE execution_queue ADD COLUMN repo_id TEXT NOT NULL DEFAULT ''",
        [],
    );
    migrate_task_started_at(conn).map_err(|e| {
        OrchestratorError::Database(format!(
            "Failed to migrate SQLite tasks.started_at column: {e}"
        ))
    })?;

    migrate_task_stages(conn).map_err(|e| {
        OrchestratorError::Database(format!("Failed to migrate SQLite task stages: {e}"))
    })?;

    migrate_task_lifecycle_metrics(conn).map_err(|e| {
        OrchestratorError::Database(format!(
            "Failed to migrate SQLite task lifecycle metrics columns: {e}"
        ))
    })?;

    migrate_task_decomposition_fields(conn).map_err(|e| {
        OrchestratorError::Database(format!(
            "Failed to migrate SQLite task decomposition columns: {e}"
        ))
    })?;

    migrate_phase_log_finops(conn).map_err(|e| {
        OrchestratorError::Database(format!(
            "Failed to migrate SQLite phase_logs FinOps columns: {e}"
        ))
    })?;

    migrate_phase_log_agent(conn).map_err(|e| {
        OrchestratorError::Database(format!(
            "Failed to migrate SQLite phase_logs provider attribution: {e}"
        ))
    })?;

    let _ = conn.execute(
        r#"
            DELETE FROM task_runs
            WHERE provider = 'orchestrator'
              AND status = 'running'
              AND completed_at IS NULL
              AND NOT EXISTS (SELECT 1 FROM phase_logs WHERE phase_logs.run_id = task_runs.run_id)
            "#,
        [],
    );

    Ok(())
}

fn migrate_task_started_at(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let has_started_at: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'started_at' COLLATE NOCASE)",
            [],
            |row| row.get(0),
        )?;
    if !has_started_at {
        tx.execute("ALTER TABLE tasks ADD COLUMN started_at TEXT", [])?;
    }
    tx.commit()
}

fn migrate_task_lifecycle_metrics(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (col, ddl) in [
        ("created_at", "ALTER TABLE tasks ADD COLUMN created_at TEXT"),
        (
            "blocked_since",
            "ALTER TABLE tasks ADD COLUMN blocked_since TEXT",
        ),
        (
            "blocked_duration_ms",
            "ALTER TABLE tasks ADD COLUMN blocked_duration_ms INTEGER NOT NULL DEFAULT 0",
        ),
    ] {
        let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name = ?1 COLLATE NOCASE)",
                [col],
                |row| row.get(0),
            )?;
        if !exists {
            tx.execute(ddl, [])?;
        }
    }
    backfill_legacy_created_at(&tx)?;
    tx.commit()
}

fn backfill_legacy_created_at(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute(
        r#"
            UPDATE tasks
            SET created_at = CASE
                WHEN length(trim(created)) >= 19 THEN trim(created)
                WHEN length(trim(created)) = 10 THEN trim(created) || 'T00:00:00Z'
                ELSE NULL
            END
            WHERE created_at IS NULL AND created IS NOT NULL AND trim(created) != ''
            "#,
        [],
    )?;
    Ok(())
}

fn migrate_task_decomposition_fields(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (col, ddl) in [
        (
            "parent_code",
            "ALTER TABLE tasks ADD COLUMN parent_code TEXT",
        ),
        ("scope", "ALTER TABLE tasks ADD COLUMN scope TEXT"),
    ] {
        let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name = ?1 COLLATE NOCASE)",
                [col],
                |row| row.get(0),
            )?;
        if !exists {
            tx.execute(ddl, [])?;
        }
    }
    tx.commit()
}

fn migrate_phase_log_finops(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (col, ddl) in [
        ("model", "ALTER TABLE phase_logs ADD COLUMN model TEXT"),
        (
            "input_tokens",
            "ALTER TABLE phase_logs ADD COLUMN input_tokens INTEGER",
        ),
        (
            "output_tokens",
            "ALTER TABLE phase_logs ADD COLUMN output_tokens INTEGER",
        ),
        (
            "cache_read_tokens",
            "ALTER TABLE phase_logs ADD COLUMN cache_read_tokens INTEGER",
        ),
        (
            "cache_write_tokens",
            "ALTER TABLE phase_logs ADD COLUMN cache_write_tokens INTEGER",
        ),
        (
            "cost_usd",
            "ALTER TABLE phase_logs ADD COLUMN cost_usd REAL",
        ),
    ] {
        let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('phase_logs') WHERE name = ?1 COLLATE NOCASE)",
                [col],
                |row| row.get(0),
            )?;
        if !exists {
            tx.execute(ddl, [])?;
        }
    }
    tx.commit()
}

fn migrate_phase_log_agent(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let has_provider: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('phase_logs') WHERE name = 'provider' COLLATE NOCASE)",
        [],
        |row| row.get(0),
    )?;
    if !has_provider {
        tx.execute("ALTER TABLE phase_logs ADD COLUMN provider TEXT", [])?;
    }
    tx.execute(
        r#"
        UPDATE phase_logs
        SET provider = (
            SELECT task_runs.provider
            FROM task_runs
            WHERE task_runs.run_id = phase_logs.run_id
            LIMIT 1
        )
        WHERE provider IS NULL
          AND EXISTS (
            SELECT 1 FROM task_runs WHERE task_runs.run_id = phase_logs.run_id
          )
        "#,
        [],
    )?;
    tx.execute(
        r#"
        UPDATE phase_logs
        SET model = (
            SELECT task_runs.model
            FROM task_runs
            WHERE task_runs.run_id = phase_logs.run_id
            LIMIT 1
        )
        WHERE model IS NULL
          AND EXISTS (
            SELECT 1 FROM task_runs
            WHERE task_runs.run_id = phase_logs.run_id AND task_runs.model IS NOT NULL
          )
        "#,
        [],
    )?;
    tx.commit()
}

fn migrate_task_stages(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let has_stage: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'stage' COLLATE NOCASE)",
            [],
            |row| row.get(0),
        )?;
    if !has_stage {
        tx.execute(
            "ALTER TABLE tasks ADD COLUMN stage TEXT NOT NULL DEFAULT 'PENDING'",
            [],
        )?;
    }

    let repairs = collect_stage_repairs(&tx)?;
    if !repairs.is_empty() {
        let mut update = tx.prepare("UPDATE tasks SET stage = ?1 WHERE code = ?2")?;
        for (code, stage) in repairs {
            update.execute(params![stage, code])?;
        }
    }
    tx.commit()
}

fn collect_stage_repairs(
    tx: &rusqlite::Transaction<'_>,
) -> rusqlite::Result<Vec<(String, &'static str)>> {
    let mut stmt = tx.prepare("SELECT status, stage, code FROM tasks")?;
    let mut rows = stmt.query([])?;
    let mut repairs = Vec::new();
    while let Some(row) = rows.next()? {
        let status: String = row.get(0)?;
        let stored_stage: Option<String> = row.get(1)?;
        let stage = TaskStatus::from_str_relaxed(&status)
            .unwrap_or(TaskStatus::Pending)
            .stage()
            .as_str();
        if stored_stage.as_deref() != Some(stage) {
            repairs.push((row.get::<_, String>(2)?, stage));
        }
    }
    Ok(repairs)
}
