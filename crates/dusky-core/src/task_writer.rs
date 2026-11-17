//! Canonical task creation: indexed tasks, decomposition children, workspace scaffolding, SQLite sync.

use crate::db::SqliteStore;
use crate::error::{OrchestratorError, Result};
use crate::model::{DecompositionPlan, TaskCode, TaskEntry, TaskStatus};
use crate::queue::{NewTaskParams, TaskQueue};
use std::fs;
use std::path::{Path, PathBuf};

/// Summary of sibling tasks atomically materialised from a validated [`DecompositionPlan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedDecomposition {
    pub parent_code: String,
    pub child_codes: Vec<String>,
    pub root_codes: Vec<String>,
}

/// Single entrypoint for minting tasks and keeping filesystem / index / SQLite invariants aligned.
pub struct TaskWriter;

impl TaskWriter {
    /// Atomically creates a new task under index lock with workspace scaffolding and optional repo scope.
    pub fn create_indexed(
        index_path: &Path,
        active_dir: &Path,
        params: NewTaskParams<'_>,
        target_repos: Vec<String>,
    ) -> Result<TaskEntry> {
        if params.slug.chars().any(|c| c.is_control()) {
            return Err(OrchestratorError::TaskInputInvalid {
                path: active_dir.to_path_buf(),
                reason: "invalid slug: must not contain control characters".to_string(),
            });
        }

        let slug = params.slug.trim();
        if slug.is_empty()
            || slug.contains('/')
            || slug.contains('\\')
            || slug.contains("..")
            || slug.contains(' ')
        {
            return Err(OrchestratorError::TaskInputInvalid {
                path: active_dir.to_path_buf(),
                reason: if slug.is_empty() {
                    "Task slug cannot be empty".to_string()
                } else {
                    format!(
                        "invalid slug '{}': must not contain whitespace, slashes, or path traversal",
                        slug
                    )
                },
            });
        }

        let title = match params.title {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => synthesize_title(slug),
        };

        let description = params.description.map(|d| d.trim().to_string());
        let priority = params.priority.unwrap_or("HIGH").trim().to_string();

        let mut created_entry: Option<TaskEntry> = None;

        TaskQueue::update_index(index_path, |tasks| {
            let code = TaskQueue::next_task_code_with_dir(tasks, active_dir)?;
            let code_str = code.as_str();
            let norm_code = normalize_task_code(code_str);

            if let Some(ref blocked_by) = params.blocked_by {
                for dep in blocked_by {
                    let dep_trim = dep.trim();
                    if dep_trim.is_empty() {
                        continue;
                    }
                    let dep_norm = normalize_task_code(dep_trim);
                    if dep_trim.eq_ignore_ascii_case(code_str)
                        || dep_norm.eq_ignore_ascii_case(&norm_code)
                        || dep_norm.eq_ignore_ascii_case(code_str)
                    {
                        return Err(OrchestratorError::TaskInputInvalid {
                            path: active_dir.to_path_buf(),
                            reason: format!(
                                "Task cannot depend on itself: prerequisite '{}' resolves to allocated task code '{}'",
                                dep_trim, code_str
                            ),
                        });
                    }
                }

                TaskQueue::validate_no_dependency_cycles(
                    code_str,
                    blocked_by,
                    tasks,
                    Some(active_dir),
                )?;
            }

            let task_status = params.initial_status.unwrap_or(TaskStatus::Backlog);
            scaffold_new_task_workspace(
                active_dir,
                WorkspaceScaffoldSpec {
                    code: &code,
                    slug,
                    title: &title,
                    description: description.as_deref(),
                    target_repos: &target_repos,
                    now_iso: params.now_iso,
                    initial_status: task_status,
                },
            )?;

            let blocked_by = params.blocked_by.clone().unwrap_or_default();
            let mode = params
                .mode
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty());

            let entry = TaskEntry {
                code,
                slug: slug.to_string(),
                title: title.clone(),
                status: task_status,
                priority: priority.clone(),
                created: params.now_iso.to_string(),
                last_updated: params.now_iso.to_string(),
                description: description.clone(),
                commit: None,
                user_input: None,
                paused: params.paused.unwrap_or(false),
                pid: None,
                blocked_by,
                mode,
                cli_override: None,
                archived: false,
                started_at: None,
                archived_at: None,
                deleted_at: None,
                target_repos: target_repos.clone(),
                worktree_name: None,
                worktree_path: None,
                worktree_key: None,
                branch: None,
                rebase_on_complete: None,
                merge_on_complete: None,
                merged_at: None,
            };

            tasks.push(entry.clone());
            if let Some(num) = entry.code.number() {
                let _ = TaskQueue::record_high_water_code(active_dir, num);
            }
            created_entry = Some(entry);
            Ok(())
        })?;

        created_entry.ok_or_else(|| OrchestratorError::TaskInputInvalid {
            path: index_path.to_path_buf(),
            reason: "task creation transaction failed to generate entry".to_string(),
        })
    }

    /// Upserts a newly created indexed task into SQLite (and optional decomposition metadata / enqueue).
    pub fn sync_sqlite_after_create(
        store: &SqliteStore,
        entry: &TaskEntry,
        now_iso: &str,
        decomposition_scope: Option<&str>,
        decomposition_parent: Option<&str>,
        enqueue: bool,
    ) {
        let _ = store.upsert_task(entry);
        let _ = store.record_task_created_at(entry.code.as_str(), now_iso);
        if let Some(scope) = decomposition_scope {
            let _ = store.set_task_decomposition_meta(
                entry.code.as_str(),
                Some(scope),
                decomposition_parent,
            );
        }
        if enqueue {
            let _ = store.enqueue_task(entry.code.as_str());
        }
    }

    /// Atomically materialise a validated [`DecompositionPlan`] into chained sibling tasks.
    pub fn materialize_decomposition_plan(
        active_dir: &Path,
        parent_code: &str,
        plan: &DecompositionPlan,
        db_store: Option<&SqliteStore>,
        now_iso: &str,
    ) -> Result<MaterializedDecomposition> {
        let topo_ids = crate::model::validate_decomposition_plan(plan).map_err(|reason| {
            OrchestratorError::StageFailed(format!("Invalid epic-plan.json: {reason}"))
        })?;
        let index_path = active_dir.join("index.json");
        if !index_path.exists() {
            return Err(OrchestratorError::StageFailed(format!(
                "Cannot materialise decomposition plan: {} does not exist",
                index_path.display()
            )));
        }

        let parent_norm = normalize_task_code(parent_code);
        let by_id: std::collections::HashMap<&str, &crate::model::PlannedChildTask> =
            plan.tasks.iter().map(|c| (c.id.trim(), c)).collect();

        let mut allocated_entries: Vec<TaskEntry> = Vec::new();
        let mut updated_parent: Option<TaskEntry> = None;
        let mut child_codes: Vec<String> = Vec::new();
        let mut root_codes: Vec<String> = Vec::new();
        let mut created_dirs: Vec<PathBuf> = Vec::new();
        let db_max_num: u64 = db_store
            .and_then(|s| s.query_tasks().ok())
            .map(|rows| {
                rows.iter()
                    .filter_map(|t| {
                        t.code
                            .as_str()
                            .strip_prefix('T')
                            .and_then(|s| s.parse::<u64>().ok())
                    })
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let dir_max_num: u64 = fs::read_dir(active_dir)
            .ok()
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().to_string();
                        name.split('-')
                            .next()
                            .and_then(|p| p.strip_prefix('T'))
                            .and_then(|s| s.parse::<u64>().ok())
                    })
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);

        let update_res = TaskQueue::update_index(&index_path, |tasks| {
            for dir in created_dirs.drain(..) {
                let _ = fs::remove_dir_all(dir);
            }
            child_codes.clear();
            root_codes.clear();
            updated_parent = None;

            let index_max_num: u64 = tasks
                .iter()
                .filter_map(|t| {
                    t.code
                        .as_str()
                        .strip_prefix('T')
                        .and_then(|s| s.parse::<u64>().ok())
                })
                .max()
                .unwrap_or(0);
            let mut max_num = index_max_num.max(db_max_num).max(dir_max_num);

            let mut id_to_code: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();
            for local_id in &topo_ids {
                max_num = max_num.checked_add(1).ok_or_else(|| {
                    OrchestratorError::TaskCodeAllocationExhausted {
                        max_code: max_num.to_string(),
                    }
                })?;
                let code_str = format!("T{max_num}");
                id_to_code.insert(local_id.clone(), code_str);
            }

            let mut staged_entries: Vec<TaskEntry> = Vec::with_capacity(topo_ids.len());
            for local_id in &topo_ids {
                let child = by_id[local_id.as_str()];
                let code_str = &id_to_code[local_id];
                let tc = TaskCode::new(code_str)?;
                let slug = child.slug.trim().to_string();
                let mapped_deps: Vec<String> = child
                    .depends_on
                    .iter()
                    .filter_map(|d| id_to_code.get(d.trim()).cloned())
                    .collect();
                if mapped_deps.is_empty() {
                    root_codes.push(code_str.clone());
                }
                child_codes.push(code_str.clone());

                let task_dir = active_dir.join(format!("{code_str}-{slug}"));
                if !task_dir.exists() {
                    fs::create_dir_all(&task_dir).map_err(|source| OrchestratorError::Io {
                        context: format!(
                            "Failed to create child task directory {}",
                            task_dir.display()
                        ),
                        source,
                    })?;
                    created_dirs.push(task_dir.clone());
                }
                write_decomposition_child_spec(
                    &task_dir,
                    code_str,
                    &parent_norm,
                    child,
                    &mapped_deps,
                )?;

                let priority = if child.priority.trim().is_empty() {
                    "HIGH".to_string()
                } else {
                    child.priority.trim().to_ascii_uppercase()
                };
                staged_entries.push(TaskEntry {
                    code: tc,
                    slug,
                    title: child.title.trim().to_string(),
                    status: TaskStatus::Pending,
                    priority,
                    created: now_iso.to_string(),
                    last_updated: now_iso.to_string(),
                    description: if child.description.trim().is_empty() {
                        None
                    } else {
                        Some(child.description.trim().to_string())
                    },
                    commit: None,
                    user_input: None,
                    paused: true,
                    pid: None,
                    blocked_by: mapped_deps,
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
                });
            }

            if let Some(parent) = tasks.iter_mut().find(|t| t.code.as_str() == parent_norm) {
                for code_str in &child_codes {
                    if !parent
                        .blocked_by
                        .iter()
                        .any(|b| b.eq_ignore_ascii_case(code_str))
                    {
                        parent.blocked_by.push(code_str.clone());
                    }
                }
                parent.status = TaskStatus::TaskStarted;
                parent.paused = true;
                parent.last_updated = now_iso.to_string();
                updated_parent = Some(parent.clone());
            }

            tasks.extend(staged_entries.iter().cloned());
            allocated_entries = staged_entries;
            Ok(())
        });

        if let Err(err) = update_res {
            for dir in created_dirs {
                let _ = fs::remove_dir_all(dir);
            }
            return Err(err);
        }

        if let Some(store) = db_store {
            if let Some(ref parent_entry) = updated_parent {
                let _ = store.upsert_task(parent_entry);
            }
            let _ = store.set_task_decomposition_meta(&parent_norm, Some("epic"), None);
            for entry in &allocated_entries {
                Self::sync_sqlite_after_create(
                    store,
                    entry,
                    now_iso,
                    Some("single"),
                    Some(&parent_norm),
                    false,
                );
            }
            for root_code in &root_codes {
                let _ = store.enqueue_task(root_code);
            }
        }

        Ok(MaterializedDecomposition {
            parent_code: parent_norm,
            child_codes,
            root_codes,
        })
    }
}

pub(crate) struct WorkspaceScaffoldSpec<'a> {
    pub code: &'a TaskCode,
    pub slug: &'a str,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub target_repos: &'a [String],
    pub now_iso: &'a str,
    pub initial_status: TaskStatus,
}

/// Creates `{code}-{slug}/` with `requirement-spec.md` and `status.log` when missing.
pub(crate) fn scaffold_new_task_workspace(
    active_dir: &Path,
    spec: WorkspaceScaffoldSpec<'_>,
) -> Result<PathBuf> {
    let folder_name = format!("{}-{}", spec.code, spec.slug);
    let task_dir = active_dir.join(&folder_name);

    fs::create_dir_all(&task_dir).map_err(|e| OrchestratorError::Io {
        context: format!(
            "creating task workspace directory at {}",
            task_dir.display()
        ),
        source: e,
    })?;

    let spec_path = task_dir.join("requirement-spec.md");
    if !spec_path.exists() {
        let desc_section = spec
            .description
            .unwrap_or("Understand problem space, constraints, and acceptance criteria.");
        let scope_section = if spec.target_repos.is_empty() {
            String::new()
        } else {
            let mut lines = String::from(
                "\n## Authorised Repository Scope\nThis task is strictly scoped to the following repository folder(s). Restrict all reads, edits, tests, and commits to these directories:\n",
            );
            for (idx, repo_path) in spec.target_repos.iter().enumerate() {
                if idx == 0 {
                    lines.push_str(&format!("- `{repo_path}` (primary host)\n"));
                } else {
                    lines.push_str(&format!("- `{repo_path}` (additional repository)\n"));
                }
            }
            lines
        };
        let initial_spec = format!(
            "# {}: {}\n\n## Overview & Background\n{}\n{}\n## Objectives\n- {}\n",
            spec.code, spec.title, desc_section, scope_section, spec.title
        );
        fs::write(&spec_path, initial_spec).map_err(|e| OrchestratorError::Io {
            context: format!("writing requirement spec at {}", spec_path.display()),
            source: e,
        })?;
    }

    let status_log_task_state = if spec.initial_status == TaskStatus::TaskCreated {
        "created"
    } else {
        "complete"
    };

    let status_path = task_dir.join("status.log");
    if !status_path.exists() {
        let initial_status = format!(
            "task:\n  code: {}\n  slug: {}\n  status: {}\n  created: \"{}\"\n  completed: \"{}\"\n\
requirement:\n  status: pending\n\
design:\n  status: pending\n\
implement:\n  status: pending\n\
verify:\n  status: pending\n\
review:\n  status: pending\n\
git-commit:\n  status: pending\n",
            spec.code, spec.slug, status_log_task_state, spec.now_iso, spec.now_iso
        );
        fs::write(&status_path, initial_status).map_err(|e| OrchestratorError::Io {
            context: format!("writing status log at {}", status_path.display()),
            source: e,
        })?;
    }

    Ok(task_dir)
}

fn write_decomposition_child_spec(
    task_dir: &Path,
    code_str: &str,
    parent_norm: &str,
    child: &crate::model::PlannedChildTask,
    mapped_deps: &[String],
) -> Result<()> {
    let mut spec = format!(
        "# {code_str}: {}\n\n## Context\nParent initiative: **{parent_norm}**.\n",
        child.title.trim()
    );
    if !child.description.trim().is_empty() {
        spec.push_str(&format!("\n{}\n", child.description.trim()));
    }
    if !mapped_deps.is_empty() {
        spec.push_str(&format!(
            "\n## Dependencies\n- Blocked by: {}\n",
            mapped_deps.join(", ")
        ));
    }
    if !child.entry_criteria.is_empty() {
        spec.push_str("\n## Entry Criteria\n");
        for item in &child.entry_criteria {
            spec.push_str(&format!("- {}\n", item.trim()));
        }
    }
    if !child.exit_criteria.is_empty() {
        spec.push_str("\n## Exit Criteria\n");
        for item in &child.exit_criteria {
            spec.push_str(&format!("- {}\n", item.trim()));
        }
    }
    fs::write(task_dir.join("requirement-spec.md"), spec).map_err(|source| {
        OrchestratorError::Io {
            context: format!("Failed to write requirement-spec.md for {code_str}"),
            source,
        }
    })?;
    Ok(())
}

fn synthesize_title(slug: &str) -> String {
    slug.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut c = part.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().chain(c).collect(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalises a task code so `21`, `t21`, and `T21` resolve consistently (mirrors flow lookup rules).
fn normalize_task_code(code: &str) -> String {
    let code = code.trim();
    if !code.is_empty() && code.chars().all(|c| c.is_ascii_digit()) {
        return format!("T{code}");
    }
    let mut chars = code.chars();
    match chars.next() {
        Some('t') | Some('T')
            if chars.clone().next().is_some() && chars.all(|c| c.is_ascii_digit()) =>
        {
            format!("T{}", &code[1..])
        }
        _ => code.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PlannedChildTask;
    use tempfile::tempdir;

    #[test]
    fn create_indexed_scaffolds_workspace_and_index_row() {
        let tmp = tempdir().unwrap();
        let active = tmp.path();
        let index = active.join("index.json");
        fs::write(&index, "[]").unwrap();
        let now = "2026-01-01T00:00:00Z";

        let entry = TaskWriter::create_indexed(
            &index,
            active,
            NewTaskParams {
                slug: "writer-smoke",
                title: Some("Writer Smoke"),
                description: None,
                priority: None,
                now_iso: now,
                initial_status: Some(TaskStatus::Pending),
                paused: None,
                blocked_by: None,
                mode: None,
            },
            vec!["/repo/a".to_string()],
        )
        .unwrap();

        assert_eq!(entry.slug, "writer-smoke");
        let task_dir = active.join(format!("{}-writer-smoke", entry.code));
        assert!(task_dir.join("requirement-spec.md").is_file());
        assert!(task_dir.join("status.log").is_file());
        let spec = fs::read_to_string(task_dir.join("requirement-spec.md")).unwrap();
        assert!(spec.contains("Authorised Repository Scope"));
        let tasks = TaskQueue::load_index(&index).unwrap();
        assert_eq!(tasks.len(), 1);
    }

    #[test]
    fn materialize_decomposition_creates_children_and_updates_parent() {
        let tmp = tempdir().unwrap();
        let active = tmp.path();
        let index = active.join("index.json");
        let now = "2026-01-01T00:00:00Z";
        fs::write(
            &index,
            serde_json::to_string(&vec![TaskEntry {
                code: TaskCode::new("T1").unwrap(),
                slug: "parent".to_string(),
                title: "Parent".to_string(),
                status: TaskStatus::Pending,
                priority: "HIGH".to_string(),
                created: now.to_string(),
                last_updated: now.to_string(),
                description: None,
                commit: None,
                user_input: None,
                paused: false,
                pid: None,
                blocked_by: vec![],
                mode: None,
                cli_override: None,
                archived: false,
                started_at: None,
                archived_at: None,
                deleted_at: None,
                target_repos: vec![],
                worktree_name: None,
                worktree_path: None,
                worktree_key: None,
                branch: None,
                rebase_on_complete: None,
                merge_on_complete: None,
                merged_at: None,
            }])
            .unwrap(),
        )
        .unwrap();

        let plan = DecompositionPlan {
            effort: String::new(),
            rationale: String::new(),
            tasks: vec![
                PlannedChildTask {
                    id: "a".to_string(),
                    slug: "child-a".to_string(),
                    title: "Child A".to_string(),
                    priority: "HIGH".to_string(),
                    effort: String::new(),
                    description: String::new(),
                    depends_on: vec![],
                    is_verify_task: false,
                    entry_criteria: vec![],
                    exit_criteria: vec![],
                },
                PlannedChildTask {
                    id: "b".to_string(),
                    slug: "child-b".to_string(),
                    title: "Child B".to_string(),
                    priority: "HIGH".to_string(),
                    effort: String::new(),
                    description: String::new(),
                    depends_on: vec!["a".to_string()],
                    is_verify_task: false,
                    entry_criteria: vec![],
                    exit_criteria: vec![],
                },
                PlannedChildTask {
                    id: "v".to_string(),
                    slug: "verify-all".to_string(),
                    title: "Verify".to_string(),
                    priority: "HIGH".to_string(),
                    effort: String::new(),
                    description: String::new(),
                    depends_on: vec!["b".to_string()],
                    is_verify_task: true,
                    entry_criteria: vec![],
                    exit_criteria: vec![],
                },
            ],
        };

        let mat =
            TaskWriter::materialize_decomposition_plan(active, "T1", &plan, None, now).unwrap();
        assert_eq!(mat.child_codes.len(), 3);
        assert_eq!(mat.root_codes.len(), 1);
        let tasks = TaskQueue::load_index(&index).unwrap();
        let parent = tasks.iter().find(|t| t.code.as_str() == "T1").unwrap();
        assert_eq!(parent.blocked_by.len(), 3);
        assert!(parent.paused);
    }
}
