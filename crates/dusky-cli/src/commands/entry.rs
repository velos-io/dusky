use super::bootstrap::{
    apply_shared_cli_config, build_control_plane, load_agent_config,
    maybe_migrate_in_repo_agent_work, prepare_runtime,
};
use super::cli::{Cli, Commands};
use super::dispatch::dispatch_orchestration;
use super::queue::NewTaskOptions;
use super::{
    exit_unless_doctor_ok, resolve_repo_root, run_doc, run_list, run_listen_or_exit, run_new,
    run_next_code, run_notify_or_exit, run_serve, run_stop, run_version, validate_cli_flags,
    ProcessRunnerTelegramTransport, ServeOptions,
};
use crate::runner::ProcessRunner;
use crate::runtime::{AgyModelRunCache, OrchestratorRuntime};
use crate::terminal::TerminalSink;
use dusky_core::traits::{OutputSink, SystemClock};
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) fn run(cli: Cli) {
    let sink = TerminalSink::new();
    if let Err(msg) = validate_cli_flags(&cli) {
        sink.write_err(&msg);
        std::process::exit(1);
    }

    if matches!(cli.command, Some(Commands::Version)) {
        run_version(&sink);
        return;
    }

    if matches!(cli.command, Some(Commands::Doc)) {
        run_doc(&sink);
        return;
    }

    let clock = SystemClock::new();
    let git = ProcessRunner;
    let repo_root = match resolve_repo_root(cli.repo_root.clone()) {
        Ok(root) => root,
        Err(err) => {
            sink.write_err(&err);
            std::process::exit(1);
        }
    };

    maybe_migrate_in_repo_agent_work(&cli, &repo_root, &sink);

    let (mut config, env_meta) = match load_agent_config(&repo_root) {
        Ok(pair) => pair,
        Err(msg) => {
            sink.write_err(&msg);
            std::process::exit(1);
        }
    };

    if cli.doctor {
        exit_unless_doctor_ok(&repo_root, cli.json, &sink, &ProcessRunnerTelegramTransport);
        return;
    }

    if let Some(Commands::Doctor { json }) = cli.command {
        exit_unless_doctor_ok(
            &repo_root,
            json || cli.json,
            &sink,
            &ProcessRunnerTelegramTransport,
        );
        return;
    }

    apply_shared_cli_config(&cli, &mut config, &repo_root, &sink);
    let user_specified_active_dir = cli.dir.is_some() || cli.active_dir.is_some();
    let control_plane = build_control_plane(&repo_root, &config.active_dir, cli.db.as_deref());

    if cli.listen {
        run_listen_or_exit(&config, Arc::clone(&control_plane), 60, false, &sink);
        return;
    }

    if let Some(Commands::Listen { timeout, once }) = cli.command {
        run_listen_or_exit(&config, Arc::clone(&control_plane), timeout, once, &sink);
        return;
    }

    if let Some(Commands::Notify {
        ref label_or_body,
        ref body,
        ref token,
        ref chat_id,
        ref domain,
    }) = cli.command
    {
        run_notify_or_exit(
            label_or_body,
            body,
            token.as_deref(),
            chat_id.as_deref(),
            domain.as_deref(),
            &sink,
        );
        return;
    }

    if matches!(cli.command, Some(Commands::List)) {
        run_list(&sink, control_plane.as_ref());
        return;
    }

    if matches!(cli.command, Some(Commands::NextCode)) {
        run_next_code(&sink, control_plane.as_ref());
        return;
    }

    if let Some(Commands::New {
        ref slug,
        ref title,
        ref description,
        ref priority,
        ref status,
        created,
    }) = cli.command
    {
        run_new(
            &sink,
            control_plane.as_ref(),
            &config.active_dir,
            NewTaskOptions {
                slug,
                title: title.as_deref(),
                description: description.as_deref(),
                priority,
                status: status.as_deref(),
                created,
            },
        );
        return;
    }

    if matches!(cli.command, Some(Commands::Stop)) {
        run_stop(&config, &sink);
        return;
    }

    if let Some(Commands::Serve {
        daemon: _daemon,
        interactive,
        port,
        bind,
        oneshot,
    }) = cli.command
    {
        run_serve(
            ServeOptions {
                interactive,
                oneshot,
                port,
                bind,
            },
            cli.db.as_deref(),
            &config,
            &repo_root,
            user_specified_active_dir,
            Arc::clone(&control_plane),
            &sink,
        );
        return;
    }

    let prepared = prepare_runtime(&cli, config, &repo_root, &env_meta, &sink);
    let active_dir = prepared.config.active_dir.clone();
    let watch_sleep = prepared.config.watch_idle_sleep_sec.max(1);
    let runtime = OrchestratorRuntime {
        sink: &sink,
        clock: &clock,
        config: prepared.config,
        primary_provider: prepared.primary_provider,
        fallback_provider: prepared.fallback_provider,
        mcp_file: prepared.mcp_file,
        transcript: Default::default(),
        runtime_initialized: std::sync::atomic::AtomicBool::new(false),
        flow_sessions: std::sync::Mutex::new(HashMap::new()),
        agy_model_cache: std::sync::Mutex::new(AgyModelRunCache::from_env()),
    };

    dispatch_orchestration(
        &cli,
        &sink,
        &clock,
        &git,
        control_plane.as_ref(),
        &repo_root,
        &runtime,
        runtime.primary_provider,
        &active_dir,
        watch_sleep,
    );
}
