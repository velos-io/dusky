use super::coordinator::ExecutionCoordinator;
use super::http::*;
use super::policy::{
    admission_client_key, is_admission_rate_limited_route, loopback_provenance_peer,
    MutationPolicy, TrustedOrigins,
};
#[cfg(test)]
use super::process_tree::is_process_active;
#[cfg(test)]
use super::ui::render_agentic_dev_ui;
use super::workspace::*;
use crate::admission_rate_limit::AdmissionRateLimiter;
use crate::control_plane::{LocalControlPlane, TaskControlPlane};
use crate::error::{OrchestratorError, Result};
#[cfg(test)]
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use std::time::Duration;

pub(crate) const QUEUE_DISPATCH_INTERVAL: Duration = Duration::from_millis(250);
const ACCEPTED_STREAM_TIMEOUT: Duration = Duration::from_secs(10);

pub struct WebExecutionContext {
    pub repo_root: PathBuf,
    pub active_dir: PathBuf,
}

impl WebExecutionContext {
    pub fn new(repo_root: impl Into<PathBuf>, active_dir: impl Into<PathBuf>) -> Self {
        Self {
            repo_root: repo_root.into(),
            active_dir: active_dir.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct LaunchedWorker {
    pub(super) pid: Option<u32>,
    pub(super) slot_index: Option<usize>,
    pub(super) slot_acquired_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorkerCommandParams<'a> {
    pub exe: &'a Path,
    pub repo_root: &'a Path,
    pub active_dir: &'a Path,
    pub code: &'a str,
    pub provider: &'a str,
    pub db_path: Option<&'a Path>,
    pub run_id: Option<&'a str>,
    pub settings_path: Option<&'a str>,
    pub provider_args: Option<&'a str>,
    pub session_mode: Option<&'a str>,
    pub mcp_all_phases: bool,
    pub observation_mode: Option<&'a str>,
    pub auto_decompose: bool,
}

pub struct HttpServer {
    listener: TcpListener,
    config: ServerConfig,
    mutation_policy: Arc<MutationPolicy>,
    admission_rate_limiter: Arc<AdmissionRateLimiter>,
    db: Option<crate::db::SqliteStore>,
    worker_db_path: Option<PathBuf>,
    active_dir: Option<PathBuf>,
    repo_root: Option<PathBuf>,
    control_plane: Option<Arc<dyn TaskControlPlane>>,
    coordinator: ExecutionCoordinator,
}

struct ActiveWorker {
    thread: std::thread::JoinHandle<()>,
    shutdown_stream: std::net::TcpStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteLockMode {
    None,
    Read,
    Write,
}

struct ScopedTaskContext {
    repo_root: Option<PathBuf>,
    active_dir: Option<PathBuf>,
    worker_db_path: Option<PathBuf>,
    task_db: Option<crate::db::SqliteStore>,
}

impl HttpServer {
    pub fn bind(config: ServerConfig) -> Result<Self> {
        Self::bind_with_trusted_origins(config, TrustedOrigins::default(), None)
    }

    pub fn bind_with_trusted_origins(
        config: ServerConfig,
        trusted_origins: TrustedOrigins,
        api_token: Option<String>,
    ) -> Result<Self> {
        let addr = SocketAddr::new(config.bind_addr, config.port);
        let listener = TcpListener::bind(addr).map_err(|e| {
            OrchestratorError::Server(format!("Failed to bind server to {addr}: {e}"))
        })?;
        listener.set_nonblocking(true).map_err(|e| {
            OrchestratorError::Server(format!("Failed to set non-blocking mode on listener: {e}"))
        })?;
        let address = listener.local_addr().map_err(|err| {
            OrchestratorError::Server(format!("Failed to read listener address: {err}"))
        })?;
        let mutation_policy = Arc::new(MutationPolicy::new(
            address.port(),
            trusted_origins,
            api_token
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .map(Arc::from),
        ));
        Ok(Self {
            listener,
            config,
            mutation_policy,
            admission_rate_limiter: Arc::new(AdmissionRateLimiter::from_env()),
            db: None,
            worker_db_path: None,
            active_dir: None,
            repo_root: None,
            control_plane: None,
            coordinator: ExecutionCoordinator::new(),
        })
    }

    fn migrate_index_if_present(db: &crate::db::SqliteStore, dir: &Path) {
        let index_file = dir.join("index.json");
        if index_file.is_file() {
            let _ = db.migrate_tasks_from_index(&index_file);
        }
    }

    pub fn with_execution_context(mut self, ctx: WebExecutionContext) -> Self {
        if let Some(ref db) = self.db {
            Self::migrate_index_if_present(db, &ctx.active_dir);
        }
        self.active_dir = Some(ctx.active_dir);
        self.repo_root = Some(ctx.repo_root);
        self
    }

    pub fn set_execution_context(&mut self, ctx: WebExecutionContext) {
        if let Some(ref db) = self.db {
            Self::migrate_index_if_present(db, &ctx.active_dir);
        }
        self.active_dir = Some(ctx.active_dir);
        self.repo_root = Some(ctx.repo_root);
    }

    pub fn set_worker_database_path(&mut self, path: Option<PathBuf>) {
        self.worker_db_path = path;
    }

    pub fn with_control_plane(mut self, control_plane: Arc<dyn TaskControlPlane>) -> Self {
        self.control_plane = Some(control_plane);
        self
    }

    pub fn set_control_plane(&mut self, control_plane: Arc<dyn TaskControlPlane>) {
        self.control_plane = Some(control_plane);
    }

    pub fn control_plane(&self) -> Option<&Arc<dyn TaskControlPlane>> {
        self.control_plane.as_ref()
    }

    pub fn with_repo_root(mut self, repo_root: impl Into<PathBuf>) -> Self {
        self.repo_root = Some(repo_root.into());
        self
    }

    pub fn set_repo_root(&mut self, repo_root: impl Into<PathBuf>) {
        self.repo_root = Some(repo_root.into());
    }

    pub fn repo_root(&self) -> Option<&Path> {
        self.repo_root.as_deref()
    }

    pub fn with_db(mut self, db: crate::db::SqliteStore) -> Self {
        if let Some(ref dir) = self.active_dir {
            Self::migrate_index_if_present(&db, dir);
        }
        self.db = Some(db);
        self
    }

    pub fn set_db(&mut self, db: crate::db::SqliteStore) {
        if let Some(ref dir) = self.active_dir {
            Self::migrate_index_if_present(&db, dir);
        }
        self.db = Some(db);
    }

    pub fn db(&self) -> Option<&crate::db::SqliteStore> {
        self.db.as_ref()
    }

    pub fn with_active_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        let path = dir.into();
        if let Some(ref db) = self.db {
            Self::migrate_index_if_present(db, &path);
        }
        self.active_dir = Some(path);
        self
    }

    pub fn set_active_dir(&mut self, dir: impl Into<PathBuf>) {
        let path = dir.into();
        if let Some(ref db) = self.db {
            Self::migrate_index_if_present(db, &path);
        }
        self.active_dir = Some(path);
    }

    pub fn active_dir(&self) -> Option<&Path> {
        self.active_dir.as_deref()
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.listener.local_addr().map_err(|e| {
            OrchestratorError::Server(format!("Failed to read local server address: {e}"))
        })
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub fn coordinator(&self) -> &ExecutionCoordinator {
        &self.coordinator
    }

    pub(super) fn route_segment_opt<'a>(
        path: &'a str,
        prefix: &str,
        suffix: &str,
    ) -> Option<&'a str> {
        path.strip_prefix(prefix)?.strip_suffix(suffix)
    }

    pub(super) fn id_missing(segment: Option<&str>) -> bool {
        match segment {
            Some(id) => id.is_empty(),
            None => true,
        }
    }

    pub(super) fn route_segment<'a>(path: &'a str, prefix: &str, suffix: &str) -> &'a str {
        Self::route_segment_opt(path, prefix, suffix).unwrap_or("")
    }

    pub(super) fn percent_decode_query_value(raw: &str) -> String {
        let bytes = raw.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let hex = &raw[i + 1..i + 3];
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
            if bytes[i] == b'+' {
                out.push(b' ');
            } else {
                out.push(bytes[i]);
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    pub(super) fn query_param(query: Option<&str>, key: &str) -> Option<String> {
        let q = query?;
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == key {
                    return Some(Self::percent_decode_query_value(v));
                }
            }
        }
        None
    }

    pub(super) fn resolve_effective_project_root(
        repo_root: Option<&Path>,
        active_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        if let Some(root) = repo_root {
            return Some(root.to_path_buf());
        }
        let dir = active_dir?;
        if dir.file_name().and_then(|n| n.to_str()) == Some("log") {
            if let Some(parent) = dir.parent() {
                if parent.file_name().and_then(|n| n.to_str()) == Some("agent-work") {
                    if let Some(root) = parent.parent() {
                        return Some(root.to_path_buf());
                    }
                }
            }
        }
        Some(dir.to_path_buf())
    }

    pub(super) fn is_malformed_action_route(path: &str) -> bool {
        const TASK_ACTIONS: [&str; 18] = [
            "/provider",
            "/start",
            "/pause",
            "/resume",
            "/commentary",
            "/artifacts",
            "/logs",
            "/analytics",
            "/verdict",
            "/rerun",
            "/input",
            "/chat-history",
            "/overrides",
            "/delete",
            "/restore",
            "/archive",
            "/unarchive",
            "/stream",
        ];
        let task_shape = path.starts_with("/api/tasks/")
            && TASK_ACTIONS.iter().any(|action| {
                path.ends_with(action)
                    && Self::id_missing(Self::route_segment_opt(path, "/api/tasks/", action))
            });
        let run_shape = path.starts_with("/api/runs/")
            && path.ends_with("/phases")
            && Self::id_missing(Self::route_segment_opt(path, "/api/runs/", "/phases"));
        task_shape || run_shape
    }

    pub fn handle_request_with_context(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
    ) -> HttpResponse {
        Self::handle_external_request(
            req,
            db,
            active_dir,
            None,
            None,
            &MutationPolicy::for_default_listener(),
            loopback_provenance_peer(ServerConfig::default().port),
        )
    }

    pub fn handle_request_with_execution_context(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
    ) -> HttpResponse {
        Self::handle_external_request(
            req,
            db,
            active_dir,
            repo_root,
            None,
            &MutationPolicy::for_default_listener(),
            loopback_provenance_peer(ServerConfig::default().port),
        )
    }

    pub(super) fn handle_external_request(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        policy: &MutationPolicy,
        peer: SocketAddr,
    ) -> HttpResponse {
        Self::handle_external_request_with_wake(
            req,
            db,
            active_dir,
            repo_root,
            worker_db_path,
            policy,
            None,
            peer,
            None,
            None,
        )
    }

    fn execution_route_lock_mode(method: &HttpMethod, path: &str) -> RouteLockMode {
        if (*method == HttpMethod::Post
            && (path == "/api/settings"
                || path == "/api/system/quota-pause"
                || path == "/api/system/quota-resume"
                || path == "/api/tasks/archive-completed"
                || path == "/api/bin/empty"
                || path.ends_with("/start")
                || path.ends_with("/resume")
                || path.ends_with("/pause")
                || path.ends_with("/rerun")
                || path.ends_with("/verdict")
                || path.ends_with("/delete")
                || path.ends_with("/restore")
                || path.ends_with("/archive")
                || path.ends_with("/unarchive")))
            || *method == HttpMethod::Delete
        {
            RouteLockMode::Write
        } else if *method == HttpMethod::Get
            && matches!(
                path,
                "/api/tasks"
                    | "/api/settings"
                    | "/api/slots"
                    | "/api/bin"
                    | "/api/system/quota-status"
            )
        {
            RouteLockMode::Read
        } else {
            RouteLockMode::None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_external_request_with_wake(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        policy: &MutationPolicy,
        queue_wake: Option<&Arc<AtomicBool>>,
        peer: SocketAddr,
        admission_rate_limiter: Option<&AdmissionRateLimiter>,
        control_plane: Option<&Arc<dyn TaskControlPlane>>,
    ) -> HttpResponse {
        if Self::is_malformed_action_route(&req.path) {
            return HttpResponse::error(HttpStatus::BadRequest, "Missing identifier in route");
        }
        if let Err(rejection) = policy.check(req, peer) {
            return rejection.response();
        }
        if let Some(limiter) = admission_rate_limiter {
            if is_admission_rate_limited_route(&req.method, &req.path) {
                let key = admission_client_key(req, peer);
                if let Err(code) = limiter.try_admit(&key) {
                    return HttpResponse::error(HttpStatus::TooManyRequests, code);
                }
            }
        }
        let (_read_guard, _write_guard) =
            match Self::execution_route_lock_mode(&req.method, &req.path) {
                RouteLockMode::Read => (Some(ExecutionCoordinator::default_shared().read()), None),
                RouteLockMode::Write => {
                    (None, Some(ExecutionCoordinator::default_shared().write()))
                }
                RouteLockMode::None => (None, None),
            };
        Self::handle_request_unlocked(
            req,
            db,
            active_dir,
            repo_root,
            worker_db_path,
            queue_wake,
            control_plane,
        )
    }

    /// Prefer CLI-injected `build_control_plane` for the primary active dir; fall back to a
    /// scoped local control plane for secondary repo requests or direct test entry points.
    pub(super) fn resolve_control_plane(
        injected: Option<&Arc<dyn TaskControlPlane>>,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        is_scoped_secondary: bool,
    ) -> Option<Arc<dyn TaskControlPlane>> {
        if !is_scoped_secondary {
            if let Some(cp) = injected {
                return Some(Arc::clone(cp));
            }
        }
        let dir = active_dir?;
        let root = Self::resolve_effective_project_root(repo_root, Some(dir))
            .unwrap_or_else(|| dir.to_path_buf());
        Some(Arc::new(LocalControlPlane::with_store(
            root,
            dir,
            db.cloned(),
            worker_db_path.map(Path::to_path_buf),
        )))
    }

    fn resolve_scoped_task_context(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
    ) -> std::result::Result<ScopedTaskContext, HttpResponse> {
        let mut scoped = ScopedTaskContext {
            repo_root: None,
            active_dir: None,
            worker_db_path: None,
            task_db: None,
        };
        if !req.path.starts_with("/api/tasks/") {
            return Ok(scoped);
        }
        let Some(repo_id) = Self::query_param(req.query.as_deref(), "repo")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            return Ok(scoped);
        };
        let Some(store) = db else {
            return Err(HttpResponse::error(
                HttpStatus::ServiceUnavailable,
                "Database store not configured",
            ));
        };
        match store.get_repository(&repo_id) {
            Ok(Some(repo)) => {
                let target_repo_root = PathBuf::from(&repo.path);
                let target_active_dir =
                    resolve_repo_active_dir(&target_repo_root, repo_root, active_dir);
                let is_secondary_dir = active_dir.is_some_and(|default_dir| {
                    let target_canon = std::fs::canonicalize(&target_active_dir)
                        .unwrap_or_else(|_| target_active_dir.clone());
                    let default_canon = std::fs::canonicalize(default_dir)
                        .unwrap_or_else(|_| default_dir.to_path_buf());
                    target_canon != default_canon
                });
                if is_secondary_dir {
                    let local_db = target_active_dir.join("dusky.db");
                    if target_active_dir.is_dir() {
                        scoped.task_db = crate::db::SqliteStore::open(&local_db).ok();
                    }
                    scoped.worker_db_path = Some(local_db);
                }
                scoped.repo_root = Some(target_repo_root);
                scoped.active_dir = Some(target_active_dir);
                Ok(scoped)
            }
            Ok(None) => Err(HttpResponse::error(
                HttpStatus::NotFound,
                "Repository not found",
            )),
            Err(e) => Err(HttpResponse::error(
                HttpStatus::InternalServerError,
                format!("Failed to resolve repository: {}", e),
            )),
        }
    }

    fn handle_request_unlocked(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        queue_wake: Option<&Arc<AtomicBool>>,
        control_plane: Option<&Arc<dyn TaskControlPlane>>,
    ) -> HttpResponse {
        let scoped = match Self::resolve_scoped_task_context(req, db, active_dir, repo_root) {
            Ok(scoped) => scoped,
            Err(resp) => return resp,
        };
        let is_scoped_secondary = scoped.active_dir.is_some();
        let active_dir = scoped.active_dir.as_deref().or(active_dir);
        let repo_root = scoped.repo_root.as_deref().or(repo_root);
        let worker_db_path = scoped.worker_db_path.as_deref().or(worker_db_path);
        let task_db = scoped.task_db.as_ref().or(db);
        let effective_cp = Self::resolve_control_plane(
            control_plane,
            task_db,
            active_dir,
            repo_root,
            worker_db_path,
            is_scoped_secondary,
        );

        if let Some(resp) = Self::handle_system_routes(req, db, active_dir, repo_root, queue_wake) {
            return resp;
        }
        if let Some(resp) = Self::handle_task_core_routes(
            req,
            db,
            task_db,
            active_dir,
            repo_root,
            worker_db_path,
            queue_wake,
            effective_cp.as_ref(),
        ) {
            return resp;
        }
        if let Some(resp) =
            Self::handle_task_action_routes(req, db, active_dir, effective_cp.as_ref())
        {
            return resp;
        }
        HttpResponse::not_found(&req.path)
    }

    pub fn handle_request_with_db(
        req: &HttpRequest,
        db: Option<&crate::db::SqliteStore>,
    ) -> HttpResponse {
        Self::handle_request_with_context(req, db, None)
    }

    pub fn handle_request(req: &HttpRequest) -> HttpResponse {
        Self::handle_request_with_context(req, None, None)
    }

    fn reclaim_finished_workers(workers: &mut Vec<ActiveWorker>) {
        workers.retain_mut(|w| !w.thread.is_finished());
    }

    fn configure_accepted_stream(stream: &std::net::TcpStream) {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(ACCEPTED_STREAM_TIMEOUT));
        let _ = stream.set_write_timeout(Some(ACCEPTED_STREAM_TIMEOUT));
    }

    fn shutdown_and_join_workers(workers: Vec<ActiveWorker>) {
        for worker in &workers {
            let _ = worker.shutdown_stream.shutdown(std::net::Shutdown::Both);
        }
        for worker in workers {
            let _ = worker.thread.join();
        }
    }

    pub fn serve_loop(&self, stop_signal: Arc<AtomicBool>, oneshot: bool) -> Result<()> {
        const HOUSEKEEPING_TICK_INTERVAL: Duration = Duration::from_secs(60);
        let mut last_dispatch = std::time::Instant::now() - Duration::from_secs(1);
        let mut last_schedule_tick = std::time::Instant::now() - Duration::from_secs(30);
        let mut last_housekeeping_tick = std::time::Instant::now() - HOUSEKEEPING_TICK_INTERVAL;
        let queue_wake = Arc::new(AtomicBool::new(false));
        let mut workers: Vec<ActiveWorker> = Vec::new();
        let max_workers = self.config.max_workers;
        let max_sse_streams = self.config.max_sse_streams;

        if !oneshot {
            if let Some(store) = self.db.as_ref() {
                let clock = crate::traits::SystemClock::new();
                use crate::traits::Clock;
                let now_iso = clock.now_iso8601();
                Self::bootstrap_all_scheduled_json(
                    store,
                    self.active_dir.as_deref(),
                    self.repo_root.as_deref(),
                    &now_iso,
                );
            }
        }

        while !stop_signal.load(Ordering::Relaxed) {
            Self::reclaim_finished_workers(&mut workers);

            if !oneshot && last_schedule_tick.elapsed() >= Duration::from_secs(30) {
                Self::tick_scheduled_tasks(
                    self.db.as_ref(),
                    self.active_dir.as_deref(),
                    self.repo_root.as_deref(),
                    Some(&queue_wake),
                );
                Self::tick_quota_pause(
                    self.db.as_ref(),
                    self.active_dir.as_deref(),
                    self.repo_root.as_deref(),
                    Some(&queue_wake),
                );
                last_schedule_tick = std::time::Instant::now();
            }

            if !oneshot && last_housekeeping_tick.elapsed() >= HOUSEKEEPING_TICK_INTERVAL {
                Self::tick_board_housekeeping(
                    self.db.as_ref(),
                    self.active_dir.as_deref(),
                    self.repo_root.as_deref(),
                );
                last_housekeeping_tick = std::time::Instant::now();
            }

            let should_dispatch = !oneshot
                && (queue_wake.swap(false, Ordering::AcqRel)
                    || last_dispatch.elapsed() >= QUEUE_DISPATCH_INTERVAL);
            if should_dispatch {
                Self::dispatch_queued_task_with_coordinator(
                    &self.coordinator,
                    self.db.as_ref(),
                    self.active_dir.as_deref(),
                    self.repo_root.as_deref(),
                    self.worker_db_path.as_deref(),
                    Some(&queue_wake),
                    self.control_plane.as_ref(),
                );
                last_dispatch = std::time::Instant::now();
            }

            match self.listener.accept() {
                Ok((mut stream, peer_addr)) => {
                    if stop_signal.load(Ordering::Relaxed) {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        break;
                    }

                    Self::reclaim_finished_workers(&mut workers);

                    if !oneshot && workers.len() >= max_workers {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        continue;
                    }

                    Self::configure_accepted_stream(&stream);
                    let db = self.db.clone();
                    let active_dir = self.active_dir.clone();
                    let repo_root = self.repo_root.clone();
                    let worker_db_path = self.worker_db_path.clone();
                    let control_plane = self.control_plane.clone();
                    let worker_wake = Arc::clone(&queue_wake);

                    let policy = Arc::clone(&self.mutation_policy);
                    let admission = Arc::clone(&self.admission_rate_limiter);
                    if oneshot {
                        Self::serve_stream_with_policy_and_wake(
                            &mut stream,
                            db.as_ref(),
                            active_dir.as_deref(),
                            repo_root.as_deref(),
                            worker_db_path.as_deref(),
                            &policy,
                            max_sse_streams,
                            None,
                            peer_addr,
                            Some(admission.as_ref()),
                            control_plane.as_ref(),
                        )?;
                        break;
                    } else {
                        let shutdown_stream = stream.try_clone().ok();
                        let spawn_res = std::thread::Builder::new()
                            .name("dusky-http-worker".into())
                            .spawn(move || {
                                let _ = Self::serve_stream_with_policy_and_wake(
                                    &mut stream,
                                    db.as_ref(),
                                    active_dir.as_deref(),
                                    repo_root.as_deref(),
                                    worker_db_path.as_deref(),
                                    &policy,
                                    max_sse_streams,
                                    Some(&worker_wake),
                                    peer_addr,
                                    Some(admission.as_ref()),
                                    control_plane.as_ref(),
                                );
                            });

                        match spawn_res {
                            Ok(thread) => {
                                if let Some(ss) = shutdown_stream {
                                    workers.push(ActiveWorker {
                                        thread,
                                        shutdown_stream: ss,
                                    });
                                }
                            }
                            Err(_) => {
                                if let Some(ss) = shutdown_stream {
                                    let _ = ss.shutdown(std::net::Shutdown::Both);
                                }
                            }
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(ref e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::ConnectionReset
                    ) =>
                {
                    continue;
                }
                Err(_) => {
                    break;
                }
            }
        }

        Self::shutdown_and_join_workers(workers);

        Ok(())
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
