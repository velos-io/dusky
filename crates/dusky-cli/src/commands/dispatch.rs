//! Flow subcommand, `--flow`, watch loops, and task/prompt dispatch (T350).

use super::cli::{Cli, Commands};
use super::util::{exit_for, is_busy, normalize_path, to_absolute_path};
use crate::runtime::OrchestratorRuntime;
use dusky_core::claim::EntryPoint;
use dusky_core::error::OrchestratorError;
use dusky_core::flow::{FlowEngine, StageRunner};
use dusky_core::provider::ProviderKind;
use dusky_core::queue::TaskQueue;
use dusky_core::traits::{Clock, GitProvider, OutputSink};
use std::path::Path;
use std::thread;
use std::time::Duration;

#[allow(clippy::too_many_arguments)]
fn run_flow_all_pass(
    sink: &dyn OutputSink,
    clock: &dyn Clock,
    git: &dyn GitProvider,
    stage_runner: &dyn StageRunner,
    repo_root: &Path,
    active_dir: &Path,
    primary_provider: &str,
    runtime: &OrchestratorRuntime<'_>,
) -> Result<(), ()> {
    let index_path = active_dir.join("index.json");
    let tasks = match TaskQueue::load_index(&index_path) {
        Ok(tasks) => tasks,
        Err(err) => {
            sink.write_err(&format!("Error loading index: {err}"));
            return Err(());
        }
    };
    let pending = TaskQueue::list_pending_flow_codes(&tasks);
    if pending.is_empty() {
        sink.write_line("No pending tasks in queue.");
        return Ok(());
    }
    sink.write_line(&format!("provider: {primary_provider}"));
    if let Err(err) = runtime.init_runtime_environment() {
        sink.write_err(&err.to_string());
        return Err(());
    }
    let mut completed_count = 0;
    let mut deferred_count = 0;
    let mut had_failure = false;
    for c in pending {
        if let Err(e) = FlowEngine::run_task_flow_with_runner(
            sink,
            clock,
            git,
            stage_runner,
            repo_root,
            active_dir,
            c.as_str(),
        ) {
            if is_busy(&e) {
                sink.write_line(&format!("Skipping busy task {c}: {e}"));
                continue;
            }
            if matches!(e, OrchestratorError::TaskInputDeferred { .. }) {
                sink.write_line(&format!(
                    "Task {c} timed out waiting for input — deferring and continuing queue.",
                ));
                deferred_count += 1;
                continue;
            }
            sink.write_err(&format!("Flow failed for task {c}: {e}"));
            had_failure = true;
            break;
        }
        completed_count += 1;
    }
    if completed_count > 0 && deferred_count > 0 {
        sink.write_line(&format!(
            "Flow queue pass finished (completed: {completed_count}, deferred: {deferred_count}).",
        ));
    } else if completed_count > 0 {
        sink.write_line("🎉 All pending tasks in index.json have been successfully completed!");
    } else if deferred_count > 0 {
        sink.write_line(&format!(
            "All pending tasks in index.json are deferred awaiting input ({deferred_count} task(s))."
        ));
    }
    if had_failure {
        Err(())
    } else {
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn dispatch_orchestration(
    cli: &Cli,
    sink: &dyn OutputSink,
    clock: &dyn Clock,
    git: &dyn GitProvider,
    repo_root: &Path,
    runtime: &OrchestratorRuntime<'_>,
    primary_provider: ProviderKind,
    active_dir: &Path,
    watch_sleep: u64,
) {
    let stage_runner: &dyn StageRunner = runtime;

    if let Some(Commands::Flow {
        code,
        all,
        watch,
        watch_interval: _,
    }) = &cli.command
    {
        let is_flow_watch = *watch || cli.watch;
        let run_all = *all || is_flow_watch || code.as_deref() == Some("all");
        if run_all {
            if is_flow_watch {
                sink.write_line(&format!(
                    ">>> Starting Flow Queue in Daemon Mode (interval: {watch_sleep}s) <<<"
                ));
                loop {
                    let _ = run_flow_all_pass(
                        sink,
                        clock,
                        git,
                        stage_runner,
                        repo_root,
                        active_dir,
                        primary_provider.canonical_name(),
                        runtime,
                    );
                    sink.write_line(&format!("idle — sleep {watch_sleep}s"));
                    thread::sleep(Duration::from_secs(watch_sleep));
                }
            } else if run_flow_all_pass(
                sink,
                clock,
                git,
                stage_runner,
                repo_root,
                active_dir,
                primary_provider.canonical_name(),
                runtime,
            )
            .is_err()
            {
                std::process::exit(1);
            }
        } else if let Some(task_code) = code.clone() {
            sink.write_line(&format!("provider: {}", primary_provider.canonical_name()));
            if let Err(err) = runtime.init_runtime_environment() {
                sink.write_err(&err.to_string());
                std::process::exit(1);
            }
            if let Err(e) = FlowEngine::run_task_flow_with_runner(
                sink,
                clock,
                git,
                stage_runner,
                repo_root,
                active_dir,
                &task_code,
            ) {
                sink.write_err(&format!("Flow failed: {e}"));
                std::process::exit(exit_for(&e));
            }
        } else {
            let index_path = active_dir.join("index.json");
            match TaskQueue::load_index(&index_path) {
                Ok(tasks) => {
                    for c in TaskQueue::list_pending_flow_codes(&tasks) {
                        sink.write_line(c.as_str());
                    }
                }
                Err(err) => {
                    sink.write_err(&format!("Error loading index: {err}"));
                    std::process::exit(1);
                }
            }
        }
        return;
    }

    if let Some(ref flow_target) = cli.flow {
        if flow_target == "all" {
            if cli.watch {
                sink.write_line(&format!(
                    ">>> Starting Flow Queue in Daemon Mode (interval: {watch_sleep}s) <<<"
                ));
                loop {
                    let _ = run_flow_all_pass(
                        sink,
                        clock,
                        git,
                        stage_runner,
                        repo_root,
                        active_dir,
                        primary_provider.canonical_name(),
                        runtime,
                    );
                    sink.write_line(&format!("idle — sleep {watch_sleep}s"));
                    thread::sleep(Duration::from_secs(watch_sleep));
                }
            } else if run_flow_all_pass(
                sink,
                clock,
                git,
                stage_runner,
                repo_root,
                active_dir,
                primary_provider.canonical_name(),
                runtime,
            )
            .is_err()
            {
                std::process::exit(1);
            }
        } else {
            sink.write_line(&format!("provider: {}", primary_provider.canonical_name()));
            if let Err(err) = runtime.init_runtime_environment() {
                sink.write_err(&err.to_string());
                std::process::exit(1);
            }
            if let Err(e) = FlowEngine::run_task_flow_with_runner_and_context(
                sink,
                clock,
                git,
                stage_runner,
                dusky_core::flow::FlowRunParams {
                    repo_root,
                    active_dir,
                    task_code: flow_target,
                    db_path: cli.db.as_deref(),
                    run_id: cli.run_id.as_deref(),
                    observation_mode: runtime.config.observation_mode,
                    auto_decompose: runtime.config.auto_decompose,
                    task_scope: runtime.config.task_scope,
                },
            ) {
                sink.write_err(&format!("Flow failed: {e}"));
                std::process::exit(exit_for(&e));
            }
        }
        return;
    }

    sink.write_line(&format!("provider: {}", primary_provider.canonical_name()));
    if let Err(err) = runtime.init_runtime_environment() {
        sink.write_err(&err.to_string());
        std::process::exit(1);
    }

    let mode = if cli.review { "pipeline" } else { "single" };

    let mut single_file = cli.file.clone();
    if let Some(ref code) = cli.task {
        match FlowEngine::find_task_dir(active_dir, &FlowEngine::normalize_code(code)) {
            Some(td) if td.join("requirement-spec.md").is_file() => {
                single_file = Some(td.join("requirement-spec.md"));
            }
            _ => {
                sink.write_err(&format!(
                    "task code {code} not found in {}",
                    active_dir.display()
                ));
                std::process::exit(1);
            }
        }
    }

    if let Some(ref prompt_spec) = cli.prompt {
        if let Err(e) = runtime.run_adhoc(mode, prompt_spec) {
            std::process::exit(exit_for(&e));
        }
        return;
    }

    if let Some(file_path) = single_file {
        let candidate = if file_path.is_absolute() {
            file_path
        } else if file_path.exists() {
            to_absolute_path(&file_path)
        } else {
            to_absolute_path(&active_dir.join(&file_path))
        };
        let resolved = normalize_path(&candidate);
        if let Err(e) = runtime.process_file(mode, &resolved, false, false, None, EntryPoint::Task)
        {
            std::process::exit(exit_for(&e));
        }
        return;
    }

    if !cli.prompt_args.is_empty() {
        let prompt = cli.prompt_args.join(" ");
        if let Err(e) = runtime.run_adhoc(mode, &prompt) {
            std::process::exit(exit_for(&e));
        }
        return;
    }

    let is_watch = cli.watch || matches!(cli.command, Some(Commands::Watch));

    if is_watch {
        sink.write_line(&format!(
            "watch {mode} → {} (cycle sleep {watch_sleep}s)",
            active_dir.display()
        ));
        loop {
            if runtime
                .run_single_cycle(mode, cli.skip_inbox, cli.default_task, active_dir)
                .is_err()
            {
                // Diagnostics already written; watch mode continues.
            }
            sink.write_line(&format!("idle — sleep {watch_sleep}s"));
            thread::sleep(Duration::from_secs(watch_sleep));
        }
    } else if let Err(err) =
        runtime.run_single_cycle(mode, cli.skip_inbox, cli.default_task, active_dir)
    {
        std::process::exit(exit_for(&err));
    }
}
