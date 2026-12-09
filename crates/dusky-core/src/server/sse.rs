//! HTTP stream parsing, connection serving, and SSE phase-log streaming.

use super::engine::HttpServer;
use super::http::*;
use super::policy::{loopback_provenance_peer, MutationPolicy};
use crate::admission_rate_limit::AdmissionRateLimiter;
use crate::error::{OrchestratorError, Result};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

impl HttpServer {
    pub const MAX_HTTP_HEADER_SIZE: usize = 64 * 1024; // 64 KiB
    pub const MAX_HTTP_BODY_SIZE: usize = super::http::MAX_HTTP_BODY_SIZE;

    /// Read and accumulate a complete HTTP request from a stream across fragmented reads.
    pub fn read_http_request<S: Read>(stream: &mut S) -> Result<Option<HttpRequest>> {
        let mut buffer = Vec::with_capacity(8192);
        let mut chunk = [0u8; 8192];

        // 1. Accumulate until the header delimiter b"\r\n\r\n" is present
        let (header_end, content_length) = loop {
            let n = stream.read(&mut chunk).map_err(|e| {
                OrchestratorError::Server(format!("Failed to read from TCP stream: {e}"))
            })?;

            if n == 0 {
                if buffer.is_empty() {
                    return Ok(None);
                }
                return Err(OrchestratorError::Server(
                    "Unexpected EOF while reading HTTP headers".to_string(),
                ));
            }

            buffer.extend_from_slice(&chunk[..n]);

            if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                if pos > Self::MAX_HTTP_HEADER_SIZE {
                    return Err(OrchestratorError::Server(
                        "HTTP headers exceed maximum allowable size (64 KiB)".to_string(),
                    ));
                }
                let header_bytes = &buffer[..pos];
                let header_str = std::str::from_utf8(header_bytes).map_err(|e| {
                    OrchestratorError::Server(format!("Invalid UTF-8 in HTTP header: {e}"))
                })?;
                let request_line = header_str.split("\r\n").next().unwrap_or("");
                parse_http_request_line(request_line)?;
                break (pos, request_body_length_from_headers(header_str)?);
            }

            if buffer.len() > Self::MAX_HTTP_HEADER_SIZE {
                return Err(OrchestratorError::Server(
                    "HTTP headers exceed maximum allowable size (64 KiB)".to_string(),
                ));
            }
        };

        let body_start = header_end
            .checked_add(4)
            .ok_or_else(|| OrchestratorError::Server("HTTP request length overflow".to_string()))?;
        let total_needed = body_start
            .checked_add(content_length)
            .ok_or_else(|| OrchestratorError::Server("HTTP request length overflow".to_string()))?;

        if total_needed > buffer.capacity() {
            buffer.reserve(total_needed - buffer.len());
        }

        // 2. Accumulate until the full declared body is received
        while buffer.len() < total_needed {
            let n = stream.read(&mut chunk).map_err(|e| {
                OrchestratorError::Server(format!("Failed to read from TCP stream: {e}"))
            })?;

            if n == 0 {
                return Err(OrchestratorError::Server(
                    "Unexpected EOF while reading HTTP request body".to_string(),
                ));
            }

            buffer.extend_from_slice(&chunk[..n]);
        }

        // 3. Parse the accumulated request bytes
        match HttpRequest::parse(&buffer[..total_needed]) {
            Ok(Some((req, _))) => Ok(Some(req)),
            Ok(None) => Err(OrchestratorError::Server(
                "Incomplete HTTP request despite accumulating declared bytes".to_string(),
            )),
            Err(e) => Err(e),
        }
    }

    /// Process a single incoming stream with full context.
    pub fn serve_stream_with_context<S: Read + Write>(
        stream: &mut S,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
    ) -> Result<()> {
        Self::serve_stream_with_policy(
            stream,
            db,
            active_dir,
            None,
            None,
            &MutationPolicy::for_default_listener(),
            DEFAULT_MAX_SSE_STREAMS,
            loopback_provenance_peer(ServerConfig::default().port),
            None,
        )
    }

    /// Process a single incoming stream with execution context (including repo_root).
    pub fn serve_stream_with_execution_context<S: Read + Write>(
        stream: &mut S,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
    ) -> Result<()> {
        Self::serve_stream_with_policy(
            stream,
            db,
            active_dir,
            repo_root,
            None,
            &MutationPolicy::for_default_listener(),
            DEFAULT_MAX_SSE_STREAMS,
            loopback_provenance_peer(ServerConfig::default().port),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn serve_stream_with_policy<S: Read + Write>(
        stream: &mut S,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        policy: &MutationPolicy,
        max_sse_streams: usize,
        peer: SocketAddr,
        admission_rate_limiter: Option<&AdmissionRateLimiter>,
    ) -> Result<()> {
        Self::serve_stream_with_policy_and_wake(
            stream,
            db,
            active_dir,
            repo_root,
            worker_db_path,
            policy,
            max_sse_streams,
            None,
            peer,
            admission_rate_limiter,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn serve_stream_with_policy_and_wake<S: Read + Write>(
        stream: &mut S,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        repo_root: Option<&Path>,
        worker_db_path: Option<&Path>,
        policy: &MutationPolicy,
        max_sse_streams: usize,
        queue_wake: Option<&Arc<AtomicBool>>,
        peer: SocketAddr,
        admission_rate_limiter: Option<&AdmissionRateLimiter>,
    ) -> Result<()> {
        let req = match Self::read_http_request(stream) {
            Ok(Some(req)) => req,
            Ok(None) => return Ok(()),
            Err(e) => {
                let status = if e.to_string().contains("10 MiB") {
                    HttpStatus::PayloadTooLarge
                } else {
                    HttpStatus::BadRequest
                };
                let resp = HttpResponse::error(status, e.to_string());
                let _ = stream.write_all(&resp.to_bytes());
                let _ = stream.flush();
                return Ok(());
            }
        };

        if req.method == HttpMethod::Get {
            if let Some(code) = Self::route_segment_opt(&req.path, "/api/tasks/", "/stream")
                .filter(|code| !code.is_empty())
            {
                if let Err(rejection) = policy.check_stream_request(&req, peer) {
                    let resp = rejection.response();
                    let _ = stream.write_all(&resp.to_bytes());
                    let _ = stream.flush();
                    return Ok(());
                }

                let permit = match SseStreamPermit::try_acquire(max_sse_streams) {
                    Some(p) => p,
                    None => {
                        let resp = HttpResponse::error(
                            HttpStatus::ServiceUnavailable,
                            "SSE stream capacity reached",
                        );
                        let _ = stream.write_all(&resp.to_bytes());
                        let _ = stream.flush();
                        return Ok(());
                    }
                };
                let res = Self::handle_sse_stream(stream, code, db, active_dir, None);
                drop(permit);
                return res;
            }
        }

        let response = Self::handle_external_request_with_wake(
            &req,
            db,
            active_dir,
            repo_root,
            worker_db_path,
            policy,
            queue_wake,
            peer,
            admission_rate_limiter,
        );

        stream.write_all(&response.to_bytes()).map_err(|e| {
            OrchestratorError::Server(format!("Failed to write HTTP response: {e}"))
        })?;
        stream
            .flush()
            .map_err(|e| OrchestratorError::Server(format!("Failed to flush TCP stream: {e}")))?;

        Ok(())
    }

    /// Query the authoritative lifecycle status snapshot for a task.
    pub fn query_task_lifecycle_status(
        task_code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        fallback: Option<&TaskLifecycleStatus>,
    ) -> TaskLifecycleStatus {
        let mut paused = None;
        let mut task_status = None;

        // 1. Check active_dir index.json first for authoritative file state
        if let Some(dir) = active_dir {
            let direct = dir.join("index.json");
            let index_path = if direct.is_file() {
                Some(direct)
            } else {
                let log_index = dir.join("log").join("index.json");
                if log_index.is_file() {
                    Some(log_index)
                } else {
                    None
                }
            };
            if let Some(path) = index_path {
                if let Ok(tasks) = crate::queue::TaskQueue::load_index(&path) {
                    if let Some(t) = tasks.into_iter().find(|t| t.code.as_str() == task_code) {
                        paused = Some(t.paused);
                        task_status = Some(t.status.as_str().to_string());
                    }
                }
            }
        }

        // 2. Query SQLite for run outcome and fallback control state
        let mut run_id = None;
        let mut run_outcome = None;

        if let Some(store) = db {
            match store.query_latest_run_and_status(task_code) {
                Ok(Some((rid, st))) => {
                    run_id = Some(rid);
                    run_outcome = Some(st);
                }
                Ok(None) => {}
                Err(_) => {
                    if let Some(fb) = fallback {
                        return fb.clone();
                    }
                }
            }

            if paused.is_none() {
                if let Ok(Some((db_paused, db_st))) = store.query_task_control_state(task_code) {
                    paused = Some(db_paused);
                    if task_status.is_none() {
                        task_status = Some(db_st);
                    }
                }
            }
        }

        let effective_status = if let Some(outcome) = run_outcome {
            outcome
        } else if let Some(ts) = task_status {
            ts
        } else {
            "idle".to_string()
        };

        TaskLifecycleStatus {
            task_code: task_code.to_string(),
            run_id,
            status: effective_status,
            paused,
        }
    }

    /// Stream Server-Sent Events for a task to a connected client.
    pub fn handle_sse_stream<S: Write>(
        stream: &mut S,
        task_code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        max_iterations: Option<usize>,
    ) -> Result<()> {
        let headers = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream; charset=utf-8\r\n",
            "Cache-Control: no-cache, no-transform\r\n",
            "Connection: keep-alive\r\n",
            "\r\n"
        );
        stream.write_all(headers.as_bytes()).map_err(|e| {
            OrchestratorError::Server(format!("Failed to write SSE handshake: {e}"))
        })?;
        stream.flush().map_err(|e| {
            OrchestratorError::Server(format!("Failed to flush SSE handshake: {e}"))
        })?;

        // 1. Initial event: connected
        let connected_payload = format!(
            "{{\"task_code\":\"{}\",\"status\":\"connected\"}}",
            task_code
        );
        let event_connected = SseEvent::new("connected", connected_payload);
        stream.write_all(&event_connected.to_bytes()).map_err(|e| {
            OrchestratorError::Server(format!("Failed to write connected event: {e}"))
        })?;
        stream.flush().map_err(|e| {
            OrchestratorError::Server(format!("Failed to flush connected event: {e}"))
        })?;

        // 2. Initial state replay: if db available, stream recent phase logs for latest run
        const SSE_PHASE_BATCH_LIMIT: usize = 50;
        const SSE_PHASE_POLL_BUDGET_BATCHES: usize = 10;

        let mut last_seen_id = 0i64;
        let mut active_run_id: Option<String> = None;
        if let Some(store) = db {
            active_run_id = store.query_latest_run_id(task_code).ok().flatten();
            if let Some(ref rid) = active_run_id {
                let ev_init = SseEvent::new(
                    "run_active",
                    format!("{{\"task_code\":\"{}\",\"run_id\":\"{}\"}}", task_code, rid),
                );
                let _ = stream.write_all(&ev_init.to_bytes());
                let _ = stream.flush();

                if let Ok(logs) =
                    store.query_initial_phase_replay(task_code, rid, SSE_PHASE_BATCH_LIMIT)
                {
                    for log in logs {
                        if let Ok(json) = serde_json::to_string(&log) {
                            let ev = SseEvent::new("phase_log", json);
                            if stream.write_all(&ev.to_bytes()).is_err() {
                                return Ok(());
                            }
                        }
                        if stream.flush().is_err() {
                            return Ok(());
                        }
                        if log.id > last_seen_id {
                            last_seen_id = log.id;
                        }
                    }
                }
            }
        }

        // Emit initial authoritative status snapshot
        let initial_snapshot = Self::query_task_lifecycle_status(task_code, db, active_dir, None);
        if let Ok(json) = serde_json::to_string(&initial_snapshot) {
            let ev_status = SseEvent::new("status", json);
            let _ = stream.write_all(&ev_status.to_bytes());
            let _ = stream.flush();
        }
        let mut last_emitted_status = Some(initial_snapshot);

        // 3. Keep-alive comment and tailing loop
        let mut count = 0usize;
        loop {
            if let Some(max) = max_iterations {
                if count >= max {
                    break;
                }
            }
            count += 1;

            if stream.write_all(b": keep-alive\n\n").is_err() {
                break;
            }
            if stream.flush().is_err() {
                break;
            }

            if let Some(store) = db {
                let current_run_id = store.query_latest_run_id(task_code).ok().flatten();
                if current_run_id != active_run_id {
                    active_run_id = current_run_id.clone();
                    last_seen_id = 0;
                    let rid_str = active_run_id.as_deref().unwrap_or("");
                    let ev = SseEvent::new(
                        "run_transition",
                        format!(
                            "{{\"task_code\":\"{}\",\"run_id\":\"{}\"}}",
                            task_code, rid_str
                        ),
                    );
                    if stream.write_all(&ev.to_bytes()).is_err() {
                        break;
                    }
                    if stream.flush().is_err() {
                        break;
                    }
                }
            }

            let current_snapshot = Self::query_task_lifecycle_status(
                task_code,
                db,
                active_dir,
                last_emitted_status.as_ref(),
            );
            if last_emitted_status.as_ref() != Some(&current_snapshot) {
                if let Ok(json) = serde_json::to_string(&current_snapshot) {
                    let ev = SseEvent::new("status", json);
                    if stream.write_all(&ev.to_bytes()).is_err() {
                        break;
                    }
                    let _ = stream.flush();
                }
                last_emitted_status = Some(current_snapshot);
            }

            if let Some(store) = db {
                if let Some(ref rid) = active_run_id {
                    let mut batches_in_poll = 0;
                    while batches_in_poll < SSE_PHASE_POLL_BUDGET_BATCHES {
                        batches_in_poll += 1;
                        match store.query_phase_logs_after(
                            task_code,
                            rid,
                            last_seen_id,
                            SSE_PHASE_BATCH_LIMIT,
                        ) {
                            Ok(logs) => {
                                if logs.is_empty() {
                                    break;
                                }
                                let count_in_batch = logs.len();
                                for log in logs {
                                    if let Ok(json) = serde_json::to_string(&log) {
                                        let ev = SseEvent::new("phase_log", json);
                                        if stream.write_all(&ev.to_bytes()).is_err() {
                                            return Ok(());
                                        }
                                    }
                                    if stream.flush().is_err() {
                                        return Ok(());
                                    }
                                    if log.id > last_seen_id {
                                        last_seen_id = log.id;
                                    }
                                }
                                if count_in_batch < SSE_PHASE_BATCH_LIMIT {
                                    break;
                                }
                            }
                            Err(_) => {
                                break;
                            }
                        }
                    }
                }
            }

            if let Some(max) = max_iterations {
                if count >= max {
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(1000));
            }
        }

        Ok(())
    }

    /// Process a single incoming stream with optional DB context.
    pub fn serve_stream_with_db<S: Read + Write>(
        stream: &mut S,
        db: Option<&crate::db::SqliteStore>,
    ) -> Result<()> {
        Self::serve_stream_with_context(stream, db, None)
    }

    /// Process a single incoming stream (reads request, computes response, writes back).
    pub fn serve_stream<S: Read + Write>(stream: &mut S) -> Result<()> {
        Self::serve_stream_with_context(stream, None, None)
    }
}
