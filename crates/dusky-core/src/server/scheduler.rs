//! Scheduled task template persistence (`scheduled.json`), bootstrap, and periodic minting.

use super::engine::HttpServer;
use super::http::*;
use super::workspace::resolve_repo_active_dir;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl HttpServer {
    pub(super) fn store_mutation_error_response(
        err: crate::db::StoreMutationError,
    ) -> HttpResponse {
        match err {
            crate::db::StoreMutationError::InvalidInput(msg) => {
                HttpResponse::error(HttpStatus::BadRequest, msg)
            }
            crate::db::StoreMutationError::Conflict(msg) => {
                HttpResponse::error(HttpStatus::Conflict, msg)
            }
            crate::db::StoreMutationError::Internal(msg) => {
                HttpResponse::error(HttpStatus::InternalServerError, msg)
            }
        }
    }

    /// Resolve the host active directory, repo root, optional repo ID, and scoped repo paths for a schedule.
    #[allow(clippy::type_complexity)]
    fn resolve_schedule_target_context(
        store: &crate::db::SqliteStore,
        schedule: &crate::db::ScheduledTaskRecord,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
    ) -> std::result::Result<(PathBuf, Option<PathBuf>, Option<String>, Vec<String>), String> {
        let mut target_repo_id: Option<String> = schedule.repo_ids.first().cloned();
        let mut target_repo_paths: Vec<String> = schedule.repo_paths.clone();

        if target_repo_paths.is_empty() && !schedule.repo_ids.is_empty() {
            for rid in &schedule.repo_ids {
                if let Ok(Some(repo)) = store.get_repository(rid) {
                    target_repo_paths.push(repo.path);
                }
            }
        }
        if target_repo_id.is_none() && !target_repo_paths.is_empty() {
            let primary_canon = std::fs::canonicalize(&target_repo_paths[0])
                .unwrap_or_else(|_| PathBuf::from(&target_repo_paths[0]));
            if let Ok(repos) = store.list_repositories() {
                if let Some(found) = repos.into_iter().find(|r| {
                    let rc =
                        std::fs::canonicalize(&r.path).unwrap_or_else(|_| PathBuf::from(&r.path));
                    rc == primary_canon
                }) {
                    target_repo_id = Some(found.id);
                }
            }
        }

        if let Some(primary_path) = target_repo_paths.first() {
            let rr = PathBuf::from(primary_path);
            let dir = resolve_repo_active_dir(&rr, default_repo_root, default_active_dir);
            return Ok((dir, Some(rr), target_repo_id, target_repo_paths));
        }

        let Some(dir) = default_active_dir else {
            return Err("Task directory not configured".to_string());
        };
        Ok((
            dir.to_path_buf(),
            default_repo_root.map(Path::to_path_buf),
            target_repo_id,
            target_repo_paths,
        ))
    }

    /// Synchronise all SQLite `scheduled_tasks` into `<active_dir>/scheduled.json` per host repository.
    pub(crate) fn sync_scheduled_json_files(
        store: &crate::db::SqliteStore,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
    ) {
        let Ok(all_schedules) = store.list_scheduled_tasks() else {
            return;
        };
        let mut by_dir: std::collections::BTreeMap<PathBuf, Vec<crate::db::ScheduledTaskRecord>> =
            std::collections::BTreeMap::new();

        // Pre-populate any existing scheduled.json directories so deletions write an empty list.
        if let Some(dir) = default_active_dir {
            if dir.join("scheduled.json").is_file() {
                by_dir.entry(dir.to_path_buf()).or_default();
            }
        }
        if let Ok(repos) = store.list_repositories() {
            for repo in repos {
                let rd = resolve_repo_active_dir(
                    Path::new(&repo.path),
                    default_repo_root,
                    default_active_dir,
                );
                if rd.join("scheduled.json").is_file() {
                    by_dir.entry(rd).or_default();
                }
            }
        }

        for sched in all_schedules {
            if let Ok((dir, _, _, _)) = Self::resolve_schedule_target_context(
                store,
                &sched,
                default_active_dir,
                default_repo_root,
            ) {
                by_dir.entry(dir).or_default().push(sched);
            }
        }

        for (dir, list) in by_dir {
            let _ = crate::db::SqliteStore::write_scheduled_json_for_dir(&dir, &list);
        }
    }

    /// Bootstrap missing schedules into SQLite from `<active_dir>/scheduled.json` across all known repositories.
    pub(crate) fn bootstrap_all_scheduled_json(
        store: &crate::db::SqliteStore,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
        now_iso: &str,
    ) -> usize {
        let mut imported = 0usize;
        let mut seen: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
        if let Some(dir) = default_active_dir {
            let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            if seen.insert(canon) {
                if let Ok(n) = store.bootstrap_schedules_from_json(dir, default_repo_root, now_iso)
                {
                    imported += n;
                }
            }
        }
        if let Ok(repos) = store.list_repositories() {
            for repo in repos {
                let r_root = PathBuf::from(&repo.path);
                let rd = resolve_repo_active_dir(&r_root, default_repo_root, default_active_dir);
                let canon = std::fs::canonicalize(&rd).unwrap_or_else(|_| rd.clone());
                if seen.insert(canon) {
                    if let Ok(n) = store.bootstrap_schedules_from_json(&rd, Some(&r_root), now_iso)
                    {
                        imported += n;
                    }
                }
            }
        }
        imported
    }

    /// Mint a concrete task (`T<n>` folder, `requirement-spec.md`, `index.json` entry) from a schedule template,
    /// advancing `next_run_at` and optionally enqueueing it in `execution_queue`.
    pub(crate) fn mint_task_from_schedule(
        store: &crate::db::SqliteStore,
        schedule: &crate::db::ScheduledTaskRecord,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
        now_iso: &str,
        force_run: bool,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) -> std::result::Result<RunScheduleNowResponse, String> {
        let (target_dir, _target_repo_root, target_repo_id, target_repo_paths) =
            Self::resolve_schedule_target_context(
                store,
                schedule,
                default_active_dir,
                default_repo_root,
            )?;

        let next_run_iso = crate::db::compute_next_run_iso(now_iso, &schedule.schedule);
        let index_path = target_dir.join("index.json");

        // Overlap guard: skip automatic trigger if the previously minted task is still open.
        if !force_run && schedule.skip_if_active {
            if let Some(ref prev_code) = schedule.last_task_code {
                if index_path.is_file() {
                    if let Ok(existing) = crate::queue::TaskQueue::load_existing_index(&index_path)
                    {
                        let still_open = existing.iter().any(|t| {
                            t.code.as_str() == prev_code.as_str()
                                && !t.archived
                                && t.deleted_at.is_none()
                                && t.status.lifecycle() != crate::model::TaskStatus::Completed
                        });
                        if still_open {
                            let _ = store.record_scheduled_task_run(
                                &schedule.id,
                                None,
                                now_iso,
                                &next_run_iso,
                                false,
                            );
                            let updated = store
                                .get_scheduled_task(&schedule.id)
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| schedule.clone());
                            return Ok(RunScheduleNowResponse {
                                minted: false,
                                task_code: None,
                                slug: None,
                                queued: false,
                                schedule: updated,
                            });
                        }
                    }
                }
            }
        }

        std::fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Failed to prepare scheduled task directory: {e}"))?;
        if !index_path.is_file() {
            std::fs::write(&index_path, "[]")
                .map_err(|e| format!("Failed to initialise repository index.json: {e}"))?;
        }

        let is_default_dir = default_active_dir.is_some_and(|ad| {
            let a = std::fs::canonicalize(ad).unwrap_or_else(|_| ad.to_path_buf());
            let b = std::fs::canonicalize(&target_dir).unwrap_or_else(|_| target_dir.clone());
            a == b
        });
        if is_default_dir {
            if let Ok(db_max) = store.query_max_task_code_number() {
                if db_max > 0 {
                    let _ = crate::queue::TaskQueue::record_high_water_code(&target_dir, db_max);
                }
            }
        }

        let slug = crate::db::derive_slug_from_title(&schedule.title)?;
        let run_seq = schedule.run_count + 1;
        let prev_note = schedule
            .last_task_code
            .as_deref()
            .map(|c| format!(" (previous run: `{c}`)"))
            .unwrap_or_default();
        let enriched_desc = if schedule.description.trim().is_empty() {
            format!(
                "Scheduled autonomous run #{run_seq} triggered at {now_iso} from schedule `{}`{prev_note}.\nInspect recent commits and target fresh, uncovered areas rather than repeating prior work.",
                schedule.id
            )
        } else {
            format!(
                "{}\n\n## Scheduled Run Context\n- Schedule ID: `{}`\n- Run: #{run_seq} at `{now_iso}`{prev_note}\n- Guidance: Inspect recent commits and target fresh, uncovered areas rather than repeating work already completed in previous runs.",
                schedule.description.trim(),
                schedule.id
            )
        };

        let created = crate::task_writer::TaskWriter::create_indexed(
            &index_path,
            &target_dir,
            crate::queue::NewTaskParams {
                slug: &slug,
                title: Some(&schedule.title),
                description: Some(&enriched_desc),
                priority: Some(&schedule.priority),
                now_iso,
                initial_status: Some(crate::model::TaskStatus::TaskCreated),
                paused: Some(!schedule.auto_start),
                blocked_by: None,
                mode: None,
            },
            target_repo_paths,
        )
        .map_err(|e| format!("Failed to mint task from schedule {}: {e}", schedule.id))?;

        let code = created.code.as_str().to_string();
        if is_default_dir {
            crate::task_writer::TaskWriter::sync_sqlite_after_create(
                store, &created, now_iso, None, None, false,
            );
        } else if let Ok(local_store) = crate::db::SqliteStore::open(target_dir.join("dusky.db")) {
            crate::task_writer::TaskWriter::sync_sqlite_after_create(
                &local_store,
                &created,
                now_iso,
                None,
                None,
                false,
            );
        }

        let _ = store.record_scheduled_task_run(
            &schedule.id,
            Some(&code),
            now_iso,
            &next_run_iso,
            true,
        );

        let mut queued = false;
        if schedule.auto_start
            && store
                .enqueue_task_for_repo(&code, target_repo_id.as_deref())
                .is_ok()
        {
            queued = true;
            if let Some(wake) = queue_wake {
                wake.store(true, Ordering::Release);
            }
        }

        let updated = store
            .get_scheduled_task(&schedule.id)
            .ok()
            .flatten()
            .unwrap_or_else(|| schedule.clone());

        Ok(RunScheduleNowResponse {
            minted: true,
            task_code: Some(code),
            slug: Some(created.slug),
            queued,
            schedule: updated,
        })
    }

    /// Evaluate due scheduled tasks and mint fresh concrete tasks for each due template.
    pub(crate) fn tick_scheduled_tasks(
        db: Option<&crate::db::SqliteStore>,
        default_active_dir: Option<&Path>,
        default_repo_root: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
    ) {
        let Some(store) = db else {
            return;
        };
        let clock = crate::traits::SystemClock::new();
        use crate::traits::Clock;
        let now_iso = clock.now_iso8601();
        let Ok(due) = store.due_scheduled_tasks(&now_iso) else {
            return;
        };
        for sched in due {
            if let Err(err) = Self::mint_task_from_schedule(
                store,
                &sched,
                default_active_dir,
                default_repo_root,
                &now_iso,
                false,
                queue_wake,
            ) {
                crate::diagnostics::emit(&format!(
                    "dusky: scheduled task trigger failed id={} err={}",
                    sched.id, err
                ));
            }
        }
    }
}
