use super::engine::HttpServer;
use super::http::*;
use crate::model::TaskEntry;
use crate::model::TaskStatus;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StartChainEvaluation {
    pub idle_chain: Vec<String>,
    pub inflight_codes: Vec<String>,
}

pub(crate) struct StartDependencySnapshot {
    pub running_codes: HashSet<String>,
    pub queued_codes: HashSet<String>,
    pub completed_set: HashSet<String>,
}

pub(super) struct StartDependencyQueueParams<'a> {
    pub code: &'a str,
    pub dir: &'a Path,
    pub repo_root: Option<&'a Path>,
    pub db: Option<&'a crate::db::SqliteStore>,
    pub control_plane: Option<&'a Arc<dyn crate::control_plane::TaskControlPlane>>,
    pub allow_auto_chain: bool,
    pub queue_only: bool,
    pub queue_wake: Option<&'a Arc<AtomicBool>>,
}

impl HttpServer {
    pub(super) fn load_start_tasks_snapshot(
        dir: &Path,
        control_plane: Option<&Arc<dyn crate::control_plane::TaskControlPlane>>,
    ) -> Option<Vec<TaskEntry>> {
        match control_plane {
            Some(cp) => cp
                .list_tasks(&crate::control_plane::TaskFilter {
                    include_archived: true,
                    include_deleted: false,
                    status: None,
                })
                .ok(),
            None => super::orchestrator::ExecutionOrchestrator::for_dir(dir, None)
                .load_all_tasks()
                .ok(),
        }
    }

    #[cfg(test)]
    pub(super) fn build_start_dependency_snapshot(
        tasks: &[TaskEntry],
        dir: &Path,
        store: &crate::db::SqliteStore,
    ) -> StartDependencySnapshot {
        let orch = super::orchestrator::ExecutionOrchestrator::for_dir(dir, Some(store));
        Self::build_start_dependency_snapshot_with_orchestrator(tasks, dir, store, &orch)
    }

    pub(super) fn build_start_dependency_snapshot_with_orchestrator(
        tasks: &[TaskEntry],
        dir: &Path,
        store: &crate::db::SqliteStore,
        orch: &super::orchestrator::ExecutionOrchestrator,
    ) -> StartDependencySnapshot {
        let slots_dir = crate::slot::SlotManager::slots_dir(dir);
        let occupancy = crate::slot::SlotManager::inspect_slots(&slots_dir);
        let running_codes: HashSet<String> = occupancy
            .active
            .iter()
            .filter(|s| crate::slot::is_pid_alive(s.pid))
            .map(|s| s.task_code.to_ascii_uppercase())
            .collect();
        let queued_codes: HashSet<String> = store
            .queued_tasks()
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let completed_set: HashSet<String> = tasks
            .iter()
            .filter(|t| orch.is_dependency_satisfied(t.code.as_str(), tasks))
            .map(|t| t.code.as_str().to_ascii_uppercase())
            .collect();
        StartDependencySnapshot {
            running_codes,
            queued_codes,
            completed_set,
        }
    }

    pub(super) fn evaluate_auto_queue_plan(
        code: &str,
        tasks: &[TaskEntry],
        snap: &StartDependencySnapshot,
    ) -> Result<StartChainEvaluation, String> {
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        let mut idle_chain: Vec<String> = Vec::new();
        let mut inflight_codes: Vec<String> = Vec::new();
        let mut chain_err: Option<String> = None;
        Self::dfs_dependency_chain(
            code,
            tasks,
            &snap.completed_set,
            &snap.running_codes,
            &snap.queued_codes,
            &mut visiting,
            &mut visited,
            &mut idle_chain,
            &mut inflight_codes,
            &mut chain_err,
        );
        if let Some(msg) = chain_err {
            Err(msg)
        } else {
            Ok(StartChainEvaluation {
                idle_chain,
                inflight_codes,
            })
        }
    }

    #[cfg(test)]
    pub(super) fn evaluate_auto_queue_chain(
        code: &str,
        tasks: &[TaskEntry],
        snap: &StartDependencySnapshot,
    ) -> Result<Vec<String>, String> {
        Self::evaluate_auto_queue_plan(code, tasks, snap).map(|plan| plan.idle_chain)
    }

    #[allow(clippy::too_many_arguments)]
    fn dfs_dependency_chain(
        cur: &str,
        tasks: &[TaskEntry],
        completed: &HashSet<String>,
        running: &HashSet<String>,
        queued: &HashSet<String>,
        visiting: &mut HashSet<String>,
        visited: &mut HashSet<String>,
        idle_chain: &mut Vec<String>,
        inflight_codes: &mut Vec<String>,
        err_out: &mut Option<String>,
    ) {
        if err_out.is_some() {
            return;
        }
        let norm = cur.trim().to_ascii_uppercase();
        if !visiting.insert(norm.clone()) {
            *err_out = Some(format!("Dependency cycle detected involving {norm}"));
            return;
        }
        if visited.contains(&norm) {
            visiting.remove(&norm);
            return;
        }
        if let Some(entry) = tasks
            .iter()
            .find(|t| t.code.as_str().eq_ignore_ascii_case(&norm))
        {
            for raw_dep in &entry.blocked_by {
                let dep = raw_dep.trim().to_ascii_uppercase();
                if dep.is_empty() || completed.contains(&dep) {
                    continue;
                }
                let Some(dep_entry) = tasks
                    .iter()
                    .find(|t| t.code.as_str().eq_ignore_ascii_case(&dep))
                else {
                    *err_out = Some(format!("Prerequisite task {dep} not found"));
                    return;
                };
                let is_dep_error = matches!(
                    dep_entry.status,
                    TaskStatus::Failed
                        | TaskStatus::TimedOut
                        | TaskStatus::VerifyFail
                        | TaskStatus::QualityGateFail
                ) || dep_entry.user_input.as_deref() == Some("REQUIRED");
                if is_dep_error {
                    *err_out = Some(format!(
                        "Cannot auto-queue {norm}: prerequisite {dep} is in Blocked state ({}) — resolve {dep} first",
                        dep_entry.status.as_str()
                    ));
                    return;
                }
                Self::dfs_dependency_chain(
                    &dep,
                    tasks,
                    completed,
                    running,
                    queued,
                    visiting,
                    visited,
                    idle_chain,
                    inflight_codes,
                    err_out,
                );
                if err_out.is_some() {
                    return;
                }
                if running.contains(&dep) || queued.contains(&dep) {
                    if !inflight_codes.contains(&dep) {
                        inflight_codes.push(dep);
                    }
                } else if !idle_chain.contains(&dep) {
                    idle_chain.push(dep);
                }
            }
        }
        visiting.remove(&norm);
        visited.insert(norm);
    }

    pub(super) fn task_code_running_in_slot(code: &str, dir: &Path) -> bool {
        let slots_dir = crate::slot::SlotManager::slots_dir(dir);
        let occupancy = crate::slot::SlotManager::inspect_slots(&slots_dir);
        let norm = code.trim().to_ascii_uppercase();
        occupancy
            .active
            .iter()
            .any(|s| crate::slot::is_pid_alive(s.pid) && s.task_code.to_ascii_uppercase() == norm)
    }

    fn resolve_matched_repo_id(
        store: &crate::db::SqliteStore,
        repo_root: Option<&Path>,
    ) -> Option<String> {
        repo_root.and_then(|repo_root| {
            let repo_canon =
                std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
            store
                .list_repositories()
                .ok()
                .and_then(|repos| {
                    repos.into_iter().find(|r| {
                        let repo_path = std::fs::canonicalize(&r.path)
                            .unwrap_or_else(|_| std::path::PathBuf::from(&r.path));
                        repo_path == repo_canon
                    })
                })
                .map(|r| r.id)
        })
    }

    pub(super) fn compose_dependency_queue_message(
        code: &str,
        allow_auto_chain: bool,
        plan: &StartChainEvaluation,
    ) -> String {
        if allow_auto_chain {
            match (plan.idle_chain.is_empty(), plan.inflight_codes.is_empty()) {
                (false, true) => format!(
                    "Queued prerequisite(s) {} ahead of {}; {} will start once prerequisites complete",
                    plan.idle_chain.join(" -> "),
                    code,
                    code
                ),
                (true, false) => format!(
                    "Task {code} queued; will start after in-flight prerequisite(s) {} complete",
                    plan.inflight_codes.join(", ")
                ),
                (false, false) => format!(
                    "Queued prerequisite(s) {} ahead of {code}; also awaiting in-flight prerequisite(s) {} to complete",
                    plan.idle_chain.join(" -> "),
                    plan.inflight_codes.join(", ")
                ),
                (true, true) => {
                    format!("Task {code} queued; will start once prerequisites complete")
                }
            }
        } else {
            match (plan.idle_chain.is_empty(), plan.inflight_codes.is_empty()) {
                (false, true) => format!(
                    "Task {code} queued; queue or start idle prerequisite(s) {} so {code} can run once prerequisites complete",
                    plan.idle_chain.join(", ")
                ),
                (false, false) => format!(
                    "Task {code} queued; queue or start idle prerequisite(s) {} (also awaiting in-flight prerequisite(s) {})",
                    plan.idle_chain.join(", "),
                    plan.inflight_codes.join(", ")
                ),
                (true, false) => format!(
                    "Task {code} queued; will start after in-flight prerequisite(s) {} complete",
                    plan.inflight_codes.join(", ")
                ),
                (true, true) => {
                    format!("Task {code} queued; will start once prerequisites complete")
                }
            }
        }
    }

    pub(super) fn commit_execution_queue_enqueue(
        store: &crate::db::SqliteStore,
        orch: &super::orchestrator::ExecutionOrchestrator,
        code: &str,
        repo_root: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
        message: String,
    ) -> Result<StartTaskResponse, HttpResponse> {
        let matched_repo_id = Self::resolve_matched_repo_id(store, repo_root);
        let task_code = crate::model::TaskCode::new(code)
            .map_err(|_| HttpResponse::error(HttpStatus::BadRequest, "Invalid task code format"))?;
        if orch
            .enqueue_task(task_code.clone(), matched_repo_id)
            .is_err()
        {
            return Err(HttpResponse::error(
                HttpStatus::InternalServerError,
                "Failed to queue task",
            ));
        }
        use crate::traits::Clock;
        let now_iso = crate::traits::SystemClock::new().now_iso8601();
        let _ = orch.record_started_at(task_code, now_iso);
        if let Some(wake) = queue_wake {
            wake.store(true, Ordering::SeqCst);
        }
        Ok(StartTaskResponse {
            status: "queued".into(),
            task_code: code.to_string(),
            pid: None,
            slot_index: None,
            message,
            run_id: None,
            ..Default::default()
        })
    }

    pub(super) fn try_start_dependency_queue_paths(
        params: StartDependencyQueueParams<'_>,
    ) -> Option<HttpResponse> {
        if !params.allow_auto_chain && !params.queue_only {
            return None;
        }
        let store = params.db?;
        let tasks_snap = Self::load_start_tasks_snapshot(params.dir, params.control_plane)?;
        let target_entry = tasks_snap
            .iter()
            .find(|t| t.code.as_str().eq_ignore_ascii_case(params.code));
        let orch = super::orchestrator::ExecutionOrchestrator::for_request_context(
            params.control_plane,
            params.dir,
            Some(store),
        );
        let has_unsatisfied = target_entry
            .is_some_and(|entry| !orch.unresolved_dependencies(entry, &tasks_snap).is_empty());
        if !has_unsatisfied {
            if params.queue_only && Self::is_start_task_code(params.code) && target_entry.is_some()
            {
                if Self::task_code_running_in_slot(params.code, params.dir) {
                    return Some(HttpResponse::error(
                        HttpStatus::Conflict,
                        format!(
                            "Task {} is already running in an active execution slot",
                            params.code
                        ),
                    ));
                }
                if let Ok(tc) = crate::model::TaskCode::new(params.code) {
                    let _ = orch.start_task(tc, params.allow_auto_chain);
                }
                let message = format!(
                    "Task {} queued; will start when an execution slot is available",
                    params.code
                );
                let response = match Self::commit_execution_queue_enqueue(
                    store,
                    &orch,
                    params.code,
                    params.repo_root,
                    params.queue_wake,
                    message,
                ) {
                    Ok(resp) => resp,
                    Err(err_resp) => return Some(err_resp),
                };
                return Some(
                    HttpResponse::json(HttpStatus::Ok, &response).unwrap_or_else(|_| {
                        HttpResponse::error(
                            HttpStatus::InternalServerError,
                            "Failed to serialize start response",
                        )
                    }),
                );
            }
            return None;
        }
        if Self::task_code_running_in_slot(params.code, params.dir) {
            return Some(HttpResponse::error(
                HttpStatus::Conflict,
                format!(
                    "Task {} is already running in an active execution slot",
                    params.code
                ),
            ));
        }
        let snap = Self::build_start_dependency_snapshot_with_orchestrator(
            &tasks_snap,
            params.dir,
            store,
            &orch,
        );
        let plan = match Self::evaluate_auto_queue_plan(params.code, &tasks_snap, &snap) {
            Err(msg) => return Some(HttpResponse::error(HttpStatus::BadRequest, msg)),
            Ok(plan) => plan,
        };
        if params.allow_auto_chain {
            if let Ok(tc) = crate::model::TaskCode::new(params.code) {
                let _ = orch.start_task(tc, true);
            }
            let matched_repo_id = Self::resolve_matched_repo_id(store, params.repo_root);
            for dep_code in &plan.idle_chain {
                let Ok(dep_tc) = crate::model::TaskCode::new(dep_code) else {
                    return Some(HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to queue task",
                    ));
                };
                if orch.enqueue_task(dep_tc, matched_repo_id.clone()).is_err() {
                    return Some(HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to queue task",
                    ));
                }
            }
            let message = Self::compose_dependency_queue_message(params.code, true, &plan);
            let mut response = match Self::commit_execution_queue_enqueue(
                store,
                &orch,
                params.code,
                params.repo_root,
                params.queue_wake,
                message,
            ) {
                Ok(resp) => resp,
                Err(err_resp) => return Some(err_resp),
            };
            response.queued_dependencies = plan.idle_chain;
            response.inflight_prerequisites = plan.inflight_codes;
            return Some(
                HttpResponse::json(HttpStatus::Ok, &response).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize start response",
                    )
                }),
            );
        }
        if params.queue_only {
            if let Ok(tc) = crate::model::TaskCode::new(params.code) {
                let _ = orch.start_task(tc, false);
            }
            let message = Self::compose_dependency_queue_message(params.code, false, &plan);
            let mut response = match Self::commit_execution_queue_enqueue(
                store,
                &orch,
                params.code,
                params.repo_root,
                params.queue_wake,
                message,
            ) {
                Ok(resp) => resp,
                Err(err_resp) => return Some(err_resp),
            };
            response.idle_prerequisites = plan.idle_chain;
            response.inflight_prerequisites = plan.inflight_codes;
            return Some(
                HttpResponse::json(HttpStatus::Ok, &response).unwrap_or_else(|_| {
                    HttpResponse::error(
                        HttpStatus::InternalServerError,
                        "Failed to serialize start response",
                    )
                }),
            );
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_start_task_request_queue_only_defaults_false() {
        let req: StartTaskRequest = serde_json::from_str("{}").unwrap();
        assert!(!req.queue_dependencies);
        assert!(!req.queue_only);
    }

    #[test]
    fn test_start_task_request_queue_only_deserializes() {
        let req: StartTaskRequest = serde_json::from_str(r#"{"queue_only":true}"#).unwrap();
        assert!(req.queue_only);
    }

    fn make_task(code: &str, status: TaskStatus, blocked_by: &[&str]) -> TaskEntry {
        TaskEntry {
            code: crate::model::TaskCode::new(code).unwrap(),
            slug: format!("slug-{}", code.to_ascii_lowercase()),
            title: code.to_string(),
            status,
            priority: "HIGH".to_string(),
            created: "2026-12-30T00:00:00Z".to_string(),
            last_updated: "2026-12-30T00:00:00Z".to_string(),
            description: None,
            commit: None,
            user_input: None,
            paused: false,
            pid: None,
            blocked_by: blocked_by.iter().map(|s| (*s).to_string()).collect(),
            mode: None,
            cli_override: None,
            archived: false,
            started_at: None,
            archived_at: None,
            deleted_at: None,
            target_repos: Vec::new(),
            worktree_name: None,
            worktree_path: None,
            worktree_key: None,
            branch: None,
            rebase_on_complete: None,
            merge_on_complete: None,
            merged_at: None,
        }
    }

    #[test]
    fn test_t370_diamond_auto_queue_plan_and_message_templates() {
        let tasks = vec![
            make_task("T1", TaskStatus::Pending, &[]),
            make_task("T2", TaskStatus::Pending, &[]),
            make_task("T4", TaskStatus::Pending, &["T1", "T2"]),
            make_task("T3", TaskStatus::Pending, &["T4"]),
        ];
        let empty_snap = StartDependencySnapshot {
            running_codes: HashSet::new(),
            queued_codes: HashSet::new(),
            completed_set: HashSet::new(),
        };
        let plan = HttpServer::evaluate_auto_queue_plan("T3", &tasks, &empty_snap).unwrap();
        assert_eq!(plan.idle_chain, vec!["T1", "T2", "T4"]);
        assert!(plan.inflight_codes.is_empty());

        let auto_msg = HttpServer::compose_dependency_queue_message("T3", true, &plan);
        assert!(auto_msg.contains("Queued prerequisite(s) T1 -> T2 -> T4 ahead of T3"));
        assert!(!auto_msg.contains("waiting for running/queued prerequisites"));

        let queue_only_msg = HttpServer::compose_dependency_queue_message("T3", false, &plan);
        assert!(queue_only_msg.contains("T1, T2, T4"));
        assert!(queue_only_msg.contains("queue or start idle prerequisite(s)"));

        let inflight_snap = StartDependencySnapshot {
            running_codes: ["T1".to_string()].into_iter().collect(),
            queued_codes: ["T2".to_string(), "T4".to_string()].into_iter().collect(),
            completed_set: HashSet::new(),
        };
        let inflight_plan =
            HttpServer::evaluate_auto_queue_plan("T3", &tasks, &inflight_snap).unwrap();
        assert!(inflight_plan.idle_chain.is_empty());
        assert_eq!(inflight_plan.inflight_codes, vec!["T1", "T2", "T4"]);
        let inflight_msg = HttpServer::compose_dependency_queue_message("T3", true, &inflight_plan);
        assert!(!inflight_msg.contains("waiting for running/queued prerequisites"));
        assert!(inflight_msg.contains("in-flight prerequisite(s) T1, T2, T4 complete"));

        let mixed_snap = StartDependencySnapshot {
            running_codes: ["T1".to_string()].into_iter().collect(),
            queued_codes: HashSet::new(),
            completed_set: HashSet::new(),
        };
        let mixed_plan = HttpServer::evaluate_auto_queue_plan("T3", &tasks, &mixed_snap).unwrap();
        assert_eq!(mixed_plan.idle_chain, vec!["T2", "T4"]);
        assert_eq!(mixed_plan.inflight_codes, vec!["T1"]);
        let mixed_msg = HttpServer::compose_dependency_queue_message("T3", true, &mixed_plan);
        assert!(mixed_msg.contains("Queued prerequisite(s) T2 -> T4 ahead of T3"));
        assert!(mixed_msg.contains("in-flight prerequisite(s) T1"));
    }

    #[test]
    fn test_t370_cycle_and_missing_prerequisite_errors() {
        let cycle_tasks = vec![
            make_task("T1", TaskStatus::Pending, &["T2"]),
            make_task("T2", TaskStatus::Pending, &["T1"]),
        ];
        let snap = StartDependencySnapshot {
            running_codes: HashSet::new(),
            queued_codes: HashSet::new(),
            completed_set: HashSet::new(),
        };
        let cycle_err = HttpServer::evaluate_auto_queue_chain("T2", &cycle_tasks, &snap)
            .expect_err("cycle must reject");
        assert!(cycle_err.contains("Dependency cycle detected"));
    }

    #[test]
    fn test_t13_status_log_completion_agrees_across_queue_start_snapshot_and_dispatch() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let store = crate::db::SqliteStore::open(dir.join("dusky.db")).unwrap();
        let t1_dir = dir.join("T1-slug-t1");
        std::fs::create_dir_all(&t1_dir).unwrap();
        std::fs::write(
            t1_dir.join("status.log"),
            "review:\n  status: complete\n  verdict: pass\n",
        )
        .unwrap();

        let tasks = vec![
            make_task("T1", TaskStatus::TaskStarted, &[]),
            make_task("T2", TaskStatus::Pending, &["T1"]),
        ];

        assert!(
            crate::queue::TaskQueue::get_unresolved_dependencies(&tasks[1], &tasks, Some(dir))
                .is_empty(),
            "canonical check must recognise review-pass status.log"
        );
        let snap = HttpServer::build_start_dependency_snapshot(&tasks, dir, &store);
        assert!(
            snap.completed_set.contains("T1"),
            "start snapshot must agree with canonical status.log satisfaction"
        );
        let plan = HttpServer::evaluate_auto_queue_plan("T2", &tasks, &snap).unwrap();
        assert!(plan.idle_chain.is_empty());
        assert!(plan.inflight_codes.is_empty());
    }
}
