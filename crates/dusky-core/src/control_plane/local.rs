use crate::db::SqliteStore;
use crate::flow::FlowEngine;
use crate::model::{StageKind, TaskCode};
use crate::queue::TaskQueue;
use crate::status_log::StatusLog;
use crate::traits::{Clock, SystemClock};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::error::{ControlPlaneError, ControlPlaneResult};
use super::types::CommitReceipt;

pub struct LocalControlPlane {
    pub(super) repo_root: PathBuf,
    pub(super) active_dir: PathBuf,
    pub(super) index_path: Option<PathBuf>,
    pub(super) db_path: Option<PathBuf>,
    pub(super) store: Option<SqliteStore>,
    pub(super) clock: Arc<dyn Clock>,
}

impl LocalControlPlane {
    pub fn new(
        repo_root: impl Into<PathBuf>,
        active_dir: impl Into<PathBuf>,
        db_path: Option<PathBuf>,
    ) -> Self {
        Self::with_clock(repo_root, active_dir, db_path, Arc::new(SystemClock::new()))
    }

    pub fn with_index_path(mut self, index_path: impl Into<PathBuf>) -> Self {
        self.index_path = Some(index_path.into());
        self
    }

    pub fn with_store(
        repo_root: impl Into<PathBuf>,
        active_dir: impl Into<PathBuf>,
        store: Option<SqliteStore>,
        db_path: Option<PathBuf>,
    ) -> Self {
        Self {
            repo_root: repo_root.into(),
            active_dir: active_dir.into(),
            index_path: None,
            db_path,
            store,
            clock: Arc::new(SystemClock::new()),
        }
    }

    pub fn with_clock(
        repo_root: impl Into<PathBuf>,
        active_dir: impl Into<PathBuf>,
        db_path: Option<PathBuf>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            repo_root: repo_root.into(),
            active_dir: active_dir.into(),
            index_path: None,
            db_path,
            store: None,
            clock,
        }
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    pub fn active_dir(&self) -> &Path {
        &self.active_dir
    }

    pub(super) fn index_path(&self) -> PathBuf {
        self.index_path
            .clone()
            .unwrap_or_else(|| self.active_dir.join("index.json"))
    }

    pub(super) fn open_store(&self) -> ControlPlaneResult<SqliteStore> {
        if let Some(ref store) = self.store {
            return Ok(store.clone());
        }
        let path = self
            .db_path
            .clone()
            .unwrap_or_else(|| self.active_dir.join("dusky.db"));
        Ok(SqliteStore::open(&path)?)
    }

    pub(super) fn configured_store(&self) -> Option<SqliteStore> {
        if let Some(ref store) = self.store {
            return Some(store.clone());
        }
        self.db_path
            .as_ref()
            .and_then(|path| SqliteStore::open(path).ok())
    }

    pub(super) fn load_status_log(&self, code: &TaskCode) -> Option<StatusLog> {
        let normalized = FlowEngine::normalize_code(code.as_str());
        let task_dir = FlowEngine::find_task_dir(&self.active_dir, &normalized)?;
        StatusLog::load_from_file(&task_dir.join("status.log")).ok()
    }

    pub(super) fn set_task_paused(
        &self,
        code: &TaskCode,
        paused: bool,
    ) -> ControlPlaneResult<CommitReceipt> {
        let now_iso = self.clock.now_iso8601();
        let target = FlowEngine::normalize_code(code.as_str());
        let mut found = false;
        TaskQueue::update_index(&self.index_path(), |tasks| {
            for entry in tasks.iter_mut() {
                if FlowEngine::normalize_code(entry.code.as_str()) == target {
                    entry.paused = paused;
                    entry.last_updated = now_iso.clone();
                    found = true;
                    break;
                }
            }
            Ok(())
        })?;
        if !found {
            return Err(ControlPlaneError::NotFound {
                entity: "task",
                id: code.as_str().to_string(),
            });
        }
        Ok(CommitReceipt {
            entity_id: code.as_str().to_string(),
            committed_at: now_iso,
            version: None,
        })
    }

    pub(super) fn next_pending_stage(log: Option<&StatusLog>) -> Option<StageKind> {
        const ORDERED_STAGES: [StageKind; 9] = [
            StageKind::Task,
            StageKind::Requirement,
            StageKind::Research,
            StageKind::Design,
            StageKind::Implement,
            StageKind::Verify,
            StageKind::Review,
            StageKind::Observation,
            StageKind::Commit,
        ];
        let Some(log) = log else {
            return Some(StageKind::Task);
        };
        for stage in ORDERED_STAGES {
            let st = log.get_stage_status(stage);
            if st != "complete" && st != "skipped" {
                return Some(stage);
            }
        }
        None
    }

    pub(super) fn stage_phase_key(stage: StageKind) -> &'static str {
        match stage {
            StageKind::Task => "task",
            StageKind::Requirement => "requirement",
            StageKind::Research => "research",
            StageKind::Design => "design",
            StageKind::Implement => "implement",
            StageKind::Verify => "verify",
            StageKind::Review => "review",
            StageKind::Observation => "observation",
            StageKind::Commit => "git-commit",
        }
    }
}
