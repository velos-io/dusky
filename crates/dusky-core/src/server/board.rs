use super::engine::HttpServer;
use super::orchestrator::ExecutionOrchestrator;
use super::workspace::{
    find_task_dir, sole_live_slot_acquired_at_unix_secs, BoardTask, ScopedRepoSummary,
};
use crate::control_plane::{BoardReconcileInput, ExecutionIndexPatch, TaskControlPlane};
use crate::db::{RepositoryRecord, SqliteStore};
use crate::model::{TaskCode, TaskStatus};
use crate::slot::{is_pid_alive, SlotManager};
use crate::traits::{Clock, SystemClock};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) fn scan_task_dirs(dir: &Path) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let code_part = name.split('-').next().unwrap_or(name);
        if code_part.starts_with('T')
            && code_part.len() > 1
            && code_part[1..].bytes().all(|b| b.is_ascii_digit())
        {
            map.entry(code_part.to_ascii_uppercase()).or_insert(path);
        }
    }
    map
}

pub(super) fn collect_board_tasks_for_dir(
    dir: &Path,
    db: Option<&SqliteStore>,
    repo_meta: Option<&RepositoryRecord>,
    sync_db: bool,
    control_plane: Option<&Arc<dyn TaskControlPlane>>,
) -> Result<Vec<BoardTask>, String> {
    let orch = ExecutionOrchestrator::for_request_context(control_plane, dir, db);
    let now_iso = SystemClock::new().now_iso8601();
    let now_secs = SystemClock::parse_iso8601_to_unix_secs(&now_iso);

    let slots_dir = SlotManager::slots_dir(dir);
    let active_slots = SlotManager::clean_stale_slots(&slots_dir);
    let task_dirs = scan_task_dirs(dir);

    let reconciled = orch
        .control_plane()
        .reconcile_board_index(&BoardReconcileInput {
            sync_db,
            slot_occupancy: active_slots.clone(),
            task_dirs,
        })
        .map_err(|e| match e {
            crate::control_plane::ControlPlaneError::Orchestrator(
                crate::error::OrchestratorError::Database(msg),
            ) => format!("Failed to synchronise tasks into SQLite: {msg}"),
            other => format!("Failed to load index: {other}"),
        })?;
    let mut tasks = reconciled.entries;

    if sync_db {
        if let Some(store) = db {
            HttpServer::purge_expired_recycle_bin(store, dir, now_secs.unwrap_or(0));
        }
    }

    if let Some(store) = db {
        if let Ok(overrides) = store.query_all_task_cli_overrides() {
            for t in tasks.iter_mut() {
                if let Some(prov) = overrides.get(t.code.as_str().to_uppercase().as_str()) {
                    t.cli_override = Some(prov.clone());
                }
            }
        }
    }

    let queued_pairs = db
        .and_then(|store| store.queued_tasks_with_repos().ok())
        .unwrap_or_default();
    let current_repo_id = repo_meta.map(|r| r.id.as_str());
    let parallelism_limit = db
        .and_then(|store| store.get_app_settings().ok())
        .map(|s| s.parallelism)
        .unwrap_or(1);

    let completed_codes: HashSet<String> = tasks
        .iter()
        .filter(|t| orch.is_entry_prerequisite_satisfied(t))
        .map(|t| t.code.as_str().to_ascii_uppercase())
        .collect();

    if sync_db {
        if let Some(store) = db {
            let blocked_states: Vec<(&str, bool)> = tasks
                .iter()
                .map(|task| {
                    let is_done =
                        completed_codes.contains(&task.code.as_str().to_ascii_uppercase());
                    let is_blocked = !is_done
                        && (task.user_input.as_deref() == Some("REQUIRED")
                            || task
                                .user_input
                                .as_deref()
                                .is_some_and(|u| u.starts_with("ATTN:"))
                            || matches!(
                                task.status,
                                TaskStatus::Failed
                                    | TaskStatus::TimedOut
                                    | TaskStatus::VerifyFail
                                    | TaskStatus::QualityGateFail
                                    | TaskStatus::RebaseConflict
                            ));
                    (task.code.as_str(), is_blocked)
                })
                .collect();
            let _ = store.sync_task_blocked_states(&blocked_states, &now_iso);
        }
    }

    let lifecycle_map = db
        .and_then(|store| store.query_task_lifecycle_metrics().ok())
        .unwrap_or_default();
    let decomp_map = db
        .and_then(|store| store.query_task_decomposition_meta().ok())
        .unwrap_or_default();
    let parent_codes_with_children: HashSet<String> = decomp_map
        .values()
        .filter_map(|m| m.parent_code.as_deref())
        .map(|p| p.trim().to_ascii_uppercase())
        .filter(|p| !p.is_empty())
        .collect();

    let mut auto_completed_parents: Vec<String> = Vec::new();
    for task in tasks.iter_mut() {
        let code_upper = task.code.as_str().to_ascii_uppercase();
        let is_done = completed_codes.contains(&code_upper);
        if is_done || task.blocked_by.is_empty() {
            continue;
        }
        let is_epic_parent = parent_codes_with_children.contains(&code_upper);
        if is_epic_parent
            && task
                .blocked_by
                .iter()
                .all(|dep| completed_codes.contains(&dep.trim().to_ascii_uppercase()))
        {
            task.status = TaskStatus::TaskCompleted;
            task.paused = false;
            task.user_input = None;
            task.last_updated = now_iso.clone();
            auto_completed_parents.push(task.code.as_str().to_string());
        }
    }

    if !auto_completed_parents.is_empty() {
        let parent_patches: Vec<_> = auto_completed_parents
            .iter()
            .filter_map(|code| TaskCode::new(code).ok())
            .map(|task_code| ExecutionIndexPatch {
                status: Some(TaskStatus::TaskCompleted),
                paused: Some(false),
                clear_user_input: true,
                last_updated: Some(now_iso.clone()),
                clear_wait_artifacts: true,
                ..ExecutionIndexPatch::for_task(task_code)
            })
            .collect();
        let _ = orch.apply_patches(Vec::new(), parent_patches);
        if sync_db {
            if let Some(store) = db {
                for code in &auto_completed_parents {
                    if let Some(t) = tasks.iter().find(|t| t.code.as_str() == code) {
                        let _ = store.upsert_task(t);
                    }
                    let _ = store.dequeue_task(code);
                }
            }
        }
    }

    let repo_id = repo_meta.map(|r| r.id.clone());
    let repo_name = repo_meta.map(|r| r.name.clone());
    let repo_color_index = repo_meta.map(|r| r.color_index);
    let all_repos_by_path: HashMap<String, RepositoryRecord> = db
        .and_then(|store| store.list_repositories().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.path.clone(), r))
        .collect();

    let tasks_for_hold = tasks.clone();
    Ok(tasks
        .into_iter()
        .map(|task| {
            let queue_position = queued_pairs
                .iter()
                .position(|(code, q_rid)| {
                    code == task.code.as_str()
                        && match (current_repo_id, q_rid.as_deref()) {
                            (Some(cur), Some(q)) => cur == q,
                            _ => true,
                        }
                })
                .map(|i| i + 1);
            let is_queued = queue_position.is_some();
            let queue_hold_reason = if is_queued {
                HttpServer::explain_queue_hold_with_repos(
                    &task,
                    &tasks_for_hold,
                    dir,
                    db,
                    &queued_pairs,
                    current_repo_id,
                    parallelism_limit,
                    repo_meta.map(|r| Path::new(r.path.as_str())),
                )
            } else {
                None
            };
            let slot_acquired_at_unix_secs =
                sole_live_slot_acquired_at_unix_secs(&active_slots, &task, is_queued);
            let pending_question = if task.user_input.as_deref() == Some("REQUIRED") {
                find_task_dir(dir, task.code.as_str())
                    .map(|td| td.join(".waiting-answer"))
                    .filter(|p| p.is_file())
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .map(|q| q.trim().to_string())
                    .filter(|q| !q.is_empty())
            } else {
                None
            };
            let metrics = lifecycle_map.get(task.code.as_str());
            let created_at = metrics
                .and_then(|m| m.created_at.clone())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    let trimmed = task.created.trim();
                    if trimmed.len() >= 19 {
                        Some(trimmed.to_string())
                    } else if trimmed.len() == 10 {
                        Some(format!("{trimmed}T00:00:00Z"))
                    } else {
                        None
                    }
                });
            let blocked_since = metrics
                .and_then(|m| m.blocked_since.clone())
                .filter(|s| !s.trim().is_empty());
            let base_blocked_ms = metrics
                .map(|m| m.blocked_duration_ms.max(0) as u64)
                .unwrap_or(0);
            let active_blocked_ms = match (
                blocked_since
                    .as_deref()
                    .and_then(SystemClock::parse_iso8601_to_unix_secs),
                now_secs,
            ) {
                (Some(since_s), Some(now_s)) if now_s >= since_s => {
                    (now_s - since_s).saturating_mul(1000)
                }
                _ => 0,
            };
            let blocked_duration_ms = base_blocked_ms.saturating_add(active_blocked_ms);
            let created_secs = created_at
                .as_deref()
                .and_then(SystemClock::parse_iso8601_to_unix_secs);
            let started_secs = task
                .started_at
                .as_deref()
                .and_then(SystemClock::parse_iso8601_to_unix_secs);
            let backlog_duration_ms = match (created_secs, started_secs.or(now_secs)) {
                (Some(c_s), Some(end_s)) if end_s >= c_s => {
                    Some((end_s - c_s).saturating_mul(1000))
                }
                (Some(_), Some(_)) => Some(0),
                _ => None,
            };
            let decomp = decomp_map.get(task.code.as_str());
            let parent_code = decomp.and_then(|d| d.parent_code.clone());
            let scope = decomp.and_then(|d| d.scope.clone());
            let scoped_repos = task
                .target_repos
                .iter()
                .map(|tp| {
                    if let Some(rec) = all_repos_by_path.get(tp) {
                        ScopedRepoSummary {
                            id: rec.id.clone(),
                            name: rec.name.clone(),
                            path: rec.path.clone(),
                            color_index: rec.color_index,
                        }
                    } else {
                        let fallback_name = Path::new(tp)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(tp)
                            .to_string();
                        ScopedRepoSummary {
                            id: String::new(),
                            name: fallback_name,
                            path: tp.clone(),
                            color_index: 0,
                        }
                    }
                })
                .collect();
            let unresolved_prerequisites = orch.unresolved_dependencies(&task, &tasks_for_hold);
            let is_live_running = !task.paused
                && active_slots
                    .iter()
                    .any(|s| s.task_code == task.code.as_str() && is_pid_alive(s.pid));
            let queue_state = if is_live_running {
                Some("running".to_string())
            } else if is_queued {
                if !unresolved_prerequisites.is_empty() {
                    Some("queued_awaiting_prerequisites".to_string())
                } else {
                    Some("queued_awaiting_slot".to_string())
                }
            } else {
                None
            };
            BoardTask {
                task,
                queued: is_queued,
                queue_position,
                slot_acquired_at_unix_secs,
                pending_question,
                created_at,
                blocked_since,
                blocked_duration_ms,
                backlog_duration_ms,
                queue_hold_reason,
                queue_state,
                unresolved_prerequisites,
                parent_code,
                scope,
                scoped_repos,
                repo_id: repo_id.clone(),
                repo_name: repo_name.clone(),
                repo_color_index,
            }
        })
        .collect())
}
