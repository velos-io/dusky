use crate::commands::is_process_alive;
use crate::daemon;
use dusky_core::config::AgentConfig;
use dusky_core::traits::OutputSink;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub(crate) fn resolve_server_db_path(
    path: &Path,
    current_dir: impl FnOnce() -> std::io::Result<PathBuf>,
) -> std::io::Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(current_dir()?.join(path))
    }
}

pub(crate) fn initialise_server_database(
    db_path: &Path,
    index_path: &Path,
    sink: &dyn OutputSink,
) -> Option<dusky_core::SqliteStore> {
    let database_existed = db_path.exists();
    let store = match dusky_core::SqliteStore::open(db_path) {
        Ok(store) => store,
        Err(err) => {
            sink.write_err(&format!(
                "Warning: Could not open database at {}: {err}",
                db_path.display()
            ));
            return None;
        }
    };
    sink.write_line(&format!("Database connected: {}", db_path.display()));
    if !database_existed {
        let result = index_path
            .try_exists()
            .map_err(|err| err.to_string())
            .and_then(|exists| {
                if exists {
                    store
                        .migrate_tasks_from_index(index_path)
                        .map_err(|err| err.to_string())
                } else {
                    Ok(0)
                }
            });
        match result {
            Ok(count) if count > 0 => sink.write_line(&format!(
                "Migrated {count} tasks from {} to database",
                index_path.display()
            )),
            Ok(_) => {}
            Err(err) => sink.write_err(&format!(
                "Warning: Could not migrate tasks from {} to {}: {err}",
                index_path.display(),
                db_path.display()
            )),
        }
    }
    Some(store)
}

pub(crate) fn server_pid_path(base_dir: &Path) -> std::io::Result<PathBuf> {
    Ok(base_dir.join("dusky-serve.pid"))
}

pub(crate) struct ServeOptions {
    pub interactive: bool,
    pub oneshot: bool,
    pub port: Option<u16>,
    pub bind: Option<String>,
}

pub(crate) fn run_stop(config: &AgentConfig, sink: &dyn OutputSink) {
    let base_dir = config.active_dir.parent().unwrap_or(&config.active_dir);
    let pid_file = server_pid_path(base_dir).unwrap_or_else(|err| {
        sink.write_err(&format!("Could not migrate server PID file: {err}"));
        std::process::exit(1);
    });
    match daemon::stop_workspace_server(
        base_dir,
        &config.active_dir,
        &pid_file,
        daemon::DEFAULT_STOP_TIMEOUT,
        is_process_alive,
    ) {
        daemon::StopOutcome::Stopped { pid } => {
            sink.write_line(&format!("Stopped Dusky server (PID {pid})"));
        }
        daemon::StopOutcome::NotRunning { reason } => {
            sink.write_line(&format!("No running Dusky server process found: {reason}"));
        }
    }
}

pub(crate) fn run_serve(
    options: ServeOptions,
    explicit_db: Option<&Path>,
    config: &AgentConfig,
    repo_root: &Path,
    user_specified_active_dir: bool,
    control_plane: Arc<dyn dusky_core::TaskControlPlane>,
    sink: &dyn OutputSink,
) {
    let resolved_port = match options.port {
        Some(p) => p,
        None => match std::env::var("PORT") {
            Ok(val) => val.parse::<u16>().unwrap_or(9025),
            Err(_) => 9025,
        },
    };

    let bind_str = options
        .bind
        .or_else(|| std::env::var("BIND_HOST").ok())
        .unwrap_or_else(|| "127.0.0.1".to_string());

    let bind_ip = match bind_str.parse::<std::net::IpAddr>() {
        Ok(ip) => ip,
        Err(err) => {
            sink.write_err(&format!("Invalid bind address '{bind_str}': {err}"));
            std::process::exit(1);
        }
    };

    let trusted_origins = match std::env::var("DUSKY_TRUSTED_ORIGINS") {
        Ok(value) => dusky_core::server::TrustedOrigins::parse(&value).unwrap_or_else(|err| {
            sink.write_err(&err.to_string());
            std::process::exit(1);
        }),
        Err(std::env::VarError::NotPresent) => dusky_core::server::TrustedOrigins::default(),
        Err(err) => {
            sink.write_err(&format!("Invalid DUSKY_TRUSTED_ORIGINS: {err}"));
            std::process::exit(1);
        }
    };

    let base_dir = config.active_dir.parent().unwrap_or(&config.active_dir);
    let _ = fs::create_dir_all(base_dir);
    let log_file = base_dir.join("dusky-serve.log");

    let explicit_db_path = explicit_db.map(|path| {
        resolve_server_db_path(path, std::env::current_dir).unwrap_or_else(|err| {
            sink.write_err(&format!(
                "Could not resolve database path {} against the invoking directory: {err}",
                path.display()
            ));
            std::process::exit(1);
        })
    });

    let is_daemon_child = std::env::var(daemon::DAEMON_CHILD_ENV).as_deref() == Ok("1");
    let run_in_background = !options.interactive && !options.oneshot && !is_daemon_child;

    if run_in_background {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("dusky"));
        let launch_spec = daemon::DaemonLaunchSpec {
            exe: &exe,
            repo_root,
            active_dir: &config.active_dir,
            db_path: explicit_db_path.as_deref(),
            bind_ip,
            requested_port: resolved_port,
        };
        match daemon::launch_background_daemon_for_workspace(
            base_dir,
            &config.active_dir,
            &log_file,
            daemon::DEFAULT_STARTUP_TIMEOUT,
            is_process_alive,
            |readiness_dir, log_out, log_err| {
                daemon::spawn_serve_daemon_child(&launch_spec, readiness_dir, log_out, log_err)
            },
        ) {
            Ok(daemon::LaunchOutcome::AlreadyRunning { pid: existing_pid }) => {
                sink.write_line(&format!(
                    "Dusky server is already running (PID {existing_pid}). Use 'dusky stop' to stop it first."
                ));
                return;
            }
            Ok(daemon::LaunchOutcome::Started {
                pid: child_pid,
                addr,
            }) => {
                let display_host = daemon::format_listen_host(addr.ip());
                sink.write_line(&format!(
                    "🌊 Dusky Web Mode v{} started in background (PID {child_pid})",
                    env!("CARGO_PKG_VERSION")
                ));
                sink.write_line(&format!(
                    "Listening on http://{display_host}:{}/_/",
                    addr.port()
                ));
                sink.write_line(&format!("Log file: {}", log_file.display()));
                sink.write_line("Stop with: dusky stop");
                return;
            }
            Err(err) => {
                sink.write_err(&format!("Failed to start background server: {err}"));
                std::process::exit(1);
            }
        }
    }

    let pid_file = server_pid_path(base_dir).unwrap_or_else(|err| {
        let msg = format!("Could not migrate server PID file: {err}");
        if is_daemon_child {
            daemon::publish_readiness_from_env(&daemon::DaemonReadiness::Failed {
                pid: std::process::id(),
                error: msg.clone(),
            });
        }
        sink.write_err(&msg);
        std::process::exit(1);
    });

    let server_config = dusky_core::ServerConfig::new(bind_ip, resolved_port);
    let resolved_db_path = match explicit_db_path.as_ref() {
        Some(path) => path.clone(),
        None => {
            if user_specified_active_dir {
                match dusky_core::prepare_default_queue_database(&config.active_dir) {
                    Ok(resolution) => resolution.db_path().to_path_buf(),
                    Err(err) => {
                        let msg = format!("Failed to open queue database: {err}");
                        if is_daemon_child {
                            daemon::publish_readiness_from_env(&daemon::DaemonReadiness::Failed {
                                pid: std::process::id(),
                                error: msg.clone(),
                            });
                        }
                        sink.write_err(&msg);
                        std::process::exit(1);
                    }
                }
            } else {
                match dusky_core::prepare_wall_database(Some(config.repo_root.as_path())) {
                    Ok(path) => path,
                    Err(err) => {
                        let msg = format!("Failed to open wall database: {err}");
                        if is_daemon_child {
                            daemon::publish_readiness_from_env(&daemon::DaemonReadiness::Failed {
                                pid: std::process::id(),
                                error: msg.clone(),
                            });
                        }
                        sink.write_err(&msg);
                        std::process::exit(1);
                    }
                }
            }
        }
    };
    let sqlite_store = initialise_server_database(
        &resolved_db_path,
        &config.active_dir.join("index.json"),
        sink,
    );

    let api_token = std::env::var("DUSKY_SERVE_API_TOKEN").ok();
    if !bind_ip.is_loopback() && api_token.as_deref().filter(|t| !t.is_empty()).is_none() {
        sink.write_err(
            "Warning: binding to a non-loopback address without DUSKY_SERVE_API_TOKEN; \
                 remote clients can only use configured DUSKY_TRUSTED_ORIGINS. \
                 Set DUSKY_SERVE_API_TOKEN for Bearer-authenticated API access.",
        );
    }

    let mut server = match dusky_core::HttpServer::bind_with_trusted_origins(
        server_config,
        trusted_origins,
        api_token,
    ) {
        Ok(srv) => srv,
        Err(err) => {
            if is_daemon_child {
                daemon::publish_readiness_from_env(&daemon::DaemonReadiness::Failed {
                    pid: std::process::id(),
                    error: err.to_string(),
                });
            }
            sink.write_err(&format!("Failed to start server: {err}"));
            std::process::exit(1);
        }
    };

    let stop_signal = Arc::new(AtomicBool::new(false));
    let control_guard = if !options.oneshot {
        match daemon::ControlServerGuard::start(&config.active_dir, Arc::clone(&stop_signal)) {
            Ok(guard) => Some(guard),
            Err(err) => {
                sink.write_err(&format!(
                    "Warning: Could not start workspace shutdown control socket: {err}"
                ));
                None
            }
        }
    } else {
        None
    };

    if !options.oneshot && !is_daemon_child {
        if let Some(ref ctrl) = control_guard {
            let record = ctrl.instance_record(&config.active_dir);
            let _ = daemon::publish_foreground_instance_record(base_dir, &pid_file, &record);
        } else {
            let _ = daemon::write_pid_file_atomic(&pid_file, std::process::id());
        }
    }

    if let Some(store) = sqlite_store {
        server.set_db(store);
    }
    server.set_worker_database_path(explicit_db_path);
    server.set_execution_context(dusky_core::WebExecutionContext::new(
        repo_root,
        &config.active_dir,
    ));
    server.set_control_plane(control_plane);
    sink.write_line(&format!("Task folder: {}", config.active_dir.display()));

    let local_addr = match server.local_addr() {
        Ok(addr) => addr,
        Err(err) => {
            if is_daemon_child {
                daemon::publish_readiness_from_env(&daemon::DaemonReadiness::Failed {
                    pid: std::process::id(),
                    error: err.to_string(),
                });
            }
            sink.write_err(&format!("Failed to read server address: {err}"));
            std::process::exit(1);
        }
    };

    if is_daemon_child {
        daemon::publish_readiness_from_env(&daemon::DaemonReadiness::Ready {
            pid: std::process::id(),
            addr: local_addr,
            token: control_guard.as_ref().map(|c| c.token().to_string()),
            control_socket: control_guard
                .as_ref()
                .map(|c| c.socket_path().to_path_buf()),
        });
    }

    let display_host = daemon::format_listen_host(local_addr.ip());

    sink.write_line(&format!("🌊 Dusky Web Mode v{}", env!("CARGO_PKG_VERSION")));
    sink.write_line(&format!(
        "Listening on http://{display_host}:{}/_/",
        local_addr.port()
    ));
    sink.write_line(&format!(
        "Health endpoint: http://{display_host}:{}/health",
        local_addr.port()
    ));

    let res = server.serve_loop(stop_signal, options.oneshot);
    if !options.oneshot {
        if let Some(ref ctrl) = control_guard {
            daemon::cleanup_instance_record_if_matching(
                base_dir,
                &pid_file,
                ctrl.token(),
                std::process::id(),
            );
        } else if let Ok(raw) = fs::read_to_string(&pid_file) {
            if raw.trim().parse::<u32>().ok() == Some(std::process::id()) {
                let _ = fs::remove_file(&pid_file);
            }
        }
    }
    drop(control_guard);
    if let Err(err) = res {
        sink.write_err(&format!("Server stopped with error: {err}"));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{initialise_server_database, server_pid_path};
    use dusky_core::traits::BufferSink;

    #[test]
    fn test_server_database_open_failure_reports_selected_path() {
        let directory = tempfile::tempdir().unwrap();
        let selected = directory.path().join("selected.sqlite");
        std::fs::create_dir(&selected).unwrap();
        let default = directory.path().join("dusky.db");
        let failure = dusky_core::SqliteStore::open(&selected).err().unwrap();
        let sink = BufferSink::new();

        assert!(
            initialise_server_database(&selected, &directory.path().join("index.json"), &sink)
                .is_none()
        );
        assert_eq!(
            sink.err_lines(),
            [format!(
                "Warning: Could not open database at {}: {failure}",
                selected.display()
            )]
        );
        assert!(!default.exists());
    }

    #[test]
    fn test_initial_database_imports_index_and_ignores_old_database() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join("custom-tasks");
        std::fs::create_dir_all(&active).unwrap();
        let index = active.join("index.json");
        std::fs::write(
            &index,
            r#"[{
            "code":"T1", "slug":"sample", "title":"Imported task",
            "status":"COMPLETED", "priority":"HIGH",
            "created":"2026-11-12T00:00:00Z", "last_updated":"2026-11-12T00:00:00Z"
        }]"#,
        )
        .unwrap();
        let unrelated_db = dir.path().join("unrelated.db");
        std::fs::write(&unrelated_db, "not a SQLite database").unwrap();
        let db_path = dir.path().join("dusky.db");
        let sink = BufferSink::new();
        let store = initialise_server_database(&db_path, &index, &sink).unwrap();
        let tasks = store.query_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].code.as_str(), "T1");
        assert!(sink.err_lines().is_empty());
        assert_eq!(
            std::fs::read_to_string(unrelated_db).unwrap(),
            "not a SQLite database"
        );

        std::fs::write(&index, "invalid JSON").unwrap();
        let reopened = initialise_server_database(&db_path, &index, &sink).unwrap();
        assert_eq!(reopened.query_tasks().unwrap().len(), 1);
        assert!(sink.err_lines().is_empty());
    }

    #[test]
    fn test_initial_database_warns_on_invalid_index() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.json");
        std::fs::write(&index, "invalid JSON").unwrap();
        let db_path = dir.path().join("dusky.db");
        let sink = BufferSink::new();
        let store = initialise_server_database(&db_path, &index, &sink).unwrap();
        assert!(store.query_tasks().unwrap().is_empty());
        let errors = sink.err_lines();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("Warning: Could not migrate tasks from"));
        assert!(errors[0].contains(index.to_str().unwrap()));
        assert!(errors[0].contains(db_path.to_str().unwrap()));
    }

    #[test]
    fn test_initial_database_without_index_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let sink = BufferSink::new();
        let store = initialise_server_database(
            &dir.path().join("dusky.db"),
            &dir.path().join("index.json"),
            &sink,
        )
        .unwrap();
        assert!(store.query_tasks().unwrap().is_empty());
        assert!(sink.err_lines().is_empty());
    }

    #[test]
    fn test_initial_database_warns_on_open_failure() {
        let dir = tempfile::tempdir().unwrap();
        let sink = BufferSink::new();
        assert!(
            initialise_server_database(dir.path(), &dir.path().join("index.json"), &sink).is_none()
        );
        assert!(sink.err_lines()[0].contains("Warning: Could not open database"));
    }

    #[test]
    fn test_server_pid_path_returns_dusky_serve_pid() {
        let dir = tempfile::tempdir().unwrap();
        let path = server_pid_path(dir.path()).unwrap();
        assert_eq!(path, dir.path().join("dusky-serve.pid"));
    }
}
