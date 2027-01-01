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
    pub const MAX_HTTP_HEADER_SIZE: usize = 64 * 1024;
    pub const MAX_HTTP_BODY_SIZE: usize = super::http::MAX_HTTP_BODY_SIZE;

    fn read_http_headers<S: Read>(
        stream: &mut S,
        buffer: &mut Vec<u8>,
        chunk: &mut [u8],
    ) -> Result<Option<(usize, usize)>> {
        loop {
            let bytes_read = stream.read(chunk).map_err(|e| {
                OrchestratorError::Server(format!("Failed to read from TCP stream: {e}"))
            })?;

            if bytes_read == 0 {
                if buffer.is_empty() {
                    return Ok(None);
                }
                return Err(OrchestratorError::Server(
                    "Unexpected EOF while reading HTTP headers".to_string(),
                ));
            }

            buffer.extend_from_slice(&chunk[..bytes_read]);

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
                return Ok(Some((pos, request_body_length_from_headers(header_str)?)));
            }

            if buffer.len() > Self::MAX_HTTP_HEADER_SIZE {
                return Err(OrchestratorError::Server(
                    "HTTP headers exceed maximum allowable size (64 KiB)".to_string(),
                ));
            }
        }
    }

    fn read_remaining_http_body<S: Read>(
        stream: &mut S,
        buffer: &mut Vec<u8>,
        chunk: &mut [u8],
        total_needed: usize,
    ) -> Result<()> {
        while buffer.len() < total_needed {
            let bytes_read = stream.read(chunk).map_err(|e| {
                OrchestratorError::Server(format!("Failed to read from TCP stream: {e}"))
            })?;

            if bytes_read == 0 {
                return Err(OrchestratorError::Server(
                    "Unexpected EOF while reading HTTP request body".to_string(),
                ));
            }

            buffer.extend_from_slice(&chunk[..bytes_read]);
        }
        Ok(())
    }

    pub fn read_http_request<S: Read>(stream: &mut S) -> Result<Option<HttpRequest>> {
        let mut buffer = Vec::with_capacity(8192);
        let mut chunk = [0u8; 8192];

        let Some((header_end, content_length)) =
            Self::read_http_headers(stream, &mut buffer, &mut chunk)?
        else {
            return Ok(None);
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

        Self::read_remaining_http_body(stream, &mut buffer, &mut chunk, total_needed)?;

        match HttpRequest::parse(&buffer[..total_needed]) {
            Ok(Some((req, _))) => Ok(Some(req)),
            Ok(None) => Err(OrchestratorError::Server(
                "Incomplete HTTP request despite accumulating declared bytes".to_string(),
            )),
            Err(e) => Err(e),
        }
    }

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
            None,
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
        control_plane: Option<&Arc<dyn crate::control_plane::TaskControlPlane>>,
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
            control_plane,
        );

        stream.write_all(&response.to_bytes()).map_err(|e| {
            OrchestratorError::Server(format!("Failed to write HTTP response: {e}"))
        })?;
        stream
            .flush()
            .map_err(|e| OrchestratorError::Server(format!("Failed to flush TCP stream: {e}")))?;

        Ok(())
    }

    fn load_index_task_control_state(
        active_dir: &Path,
        task_code: &str,
    ) -> (Option<bool>, Option<String>) {
        let direct = active_dir.join("index.json");
        let index_path = if direct.is_file() {
            Some(direct)
        } else {
            let log_index = active_dir.join("log").join("index.json");
            if log_index.is_file() {
                Some(log_index)
            } else {
                None
            }
        };
        if let Some(path) = index_path {
            if let Ok(tasks) =
                super::orchestrator::ExecutionOrchestrator::for_index_path(&path).load_all_tasks()
            {
                if let Some(task) = tasks.into_iter().find(|t| t.code.as_str() == task_code) {
                    return (Some(task.paused), Some(task.status.as_str().to_string()));
                }
            }
        }
        (None, None)
    }

    pub fn query_task_lifecycle_status(
        task_code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        fallback: Option<&TaskLifecycleStatus>,
    ) -> TaskLifecycleStatus {
        let (mut paused, mut task_status) = active_dir
            .map(|dir| Self::load_index_task_control_state(dir, task_code))
            .unwrap_or((None, None));

        let mut run_id = None;
        let mut run_outcome = None;

        if let Some(store) = db {
            match store.query_latest_run_and_status(task_code) {
                Ok(Some((latest_run_id, status))) => {
                    run_id = Some(latest_run_id);
                    run_outcome = Some(status);
                }
                Ok(None) => {}
                Err(_) => {
                    if let Some(fb) = fallback {
                        return fb.clone();
                    }
                }
            }

            if paused.is_none() {
                if let Ok(Some((db_paused, db_status))) = store.query_task_control_state(task_code)
                {
                    paused = Some(db_paused);
                    if task_status.is_none() {
                        task_status = Some(db_status);
                    }
                }
            }
        }

        let effective_status = if let Some(outcome) = run_outcome {
            outcome
        } else if let Some(status) = task_status {
            status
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

    fn write_sse_handshake<S: Write>(stream: &mut S) -> Result<()> {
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
        stream
            .flush()
            .map_err(|e| OrchestratorError::Server(format!("Failed to flush SSE handshake: {e}")))
    }

    fn write_sse_connected<S: Write>(stream: &mut S, task_code: &str) -> Result<()> {
        let connected_payload = format!(
            "{{\"task_code\":\"{}\",\"status\":\"connected\"}}",
            task_code
        );
        let event_connected = SseEvent::new("connected", connected_payload);
        stream.write_all(&event_connected.to_bytes()).map_err(|e| {
            OrchestratorError::Server(format!("Failed to write connected event: {e}"))
        })?;
        stream
            .flush()
            .map_err(|e| OrchestratorError::Server(format!("Failed to flush connected event: {e}")))
    }

    fn replay_initial_phase_logs<S: Write>(
        stream: &mut S,
        task_code: &str,
        store: &crate::db::SqliteStore,
        batch_limit: usize,
    ) -> Option<(Option<String>, i64)> {
        let mut last_seen_id = 0i64;
        let active_run_id = store.query_latest_run_id(task_code).ok().flatten();
        if let Some(ref run_id) = active_run_id {
            let run_active_event = SseEvent::new(
                "run_active",
                format!(
                    "{{\"task_code\":\"{}\",\"run_id\":\"{}\"}}",
                    task_code, run_id
                ),
            );
            let _ = stream.write_all(&run_active_event.to_bytes());
            let _ = stream.flush();

            if let Ok(logs) = store.query_initial_phase_replay(task_code, run_id, batch_limit) {
                for log in logs {
                    if let Ok(json) = serde_json::to_string(&log) {
                        let event = SseEvent::new("phase_log", json);
                        if stream.write_all(&event.to_bytes()).is_err() {
                            return None;
                        }
                    }
                    if stream.flush().is_err() {
                        return None;
                    }
                    if log.id > last_seen_id {
                        last_seen_id = log.id;
                    }
                }
            }
        }
        Some((active_run_id, last_seen_id))
    }

    fn sync_sse_run_transition<S: Write>(
        stream: &mut S,
        store: &crate::db::SqliteStore,
        task_code: &str,
        active_run_id: &mut Option<String>,
        last_seen_id: &mut i64,
    ) -> bool {
        let current_run_id = store.query_latest_run_id(task_code).ok().flatten();
        if current_run_id == *active_run_id {
            return true;
        }
        *active_run_id = current_run_id;
        *last_seen_id = 0;
        let run_id_str = active_run_id.as_deref().unwrap_or("");
        let event = SseEvent::new(
            "run_transition",
            format!(
                "{{\"task_code\":\"{}\",\"run_id\":\"{}\"}}",
                task_code, run_id_str
            ),
        );
        stream.write_all(&event.to_bytes()).is_ok() && stream.flush().is_ok()
    }

    fn emit_sse_status_if_changed<S: Write>(
        stream: &mut S,
        task_code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        last_emitted_status: &mut Option<TaskLifecycleStatus>,
    ) -> bool {
        let current_snapshot = Self::query_task_lifecycle_status(
            task_code,
            db,
            active_dir,
            last_emitted_status.as_ref(),
        );
        if last_emitted_status.as_ref() != Some(&current_snapshot) {
            if let Ok(json) = serde_json::to_string(&current_snapshot) {
                let event = SseEvent::new("status", json);
                if stream.write_all(&event.to_bytes()).is_err() {
                    return false;
                }
                let _ = stream.flush();
            }
            *last_emitted_status = Some(current_snapshot);
        }
        true
    }

    fn stream_new_phase_logs<S: Write>(
        stream: &mut S,
        store: &crate::db::SqliteStore,
        task_code: &str,
        run_id: &str,
        last_seen_id: &mut i64,
        batch_limit: usize,
        max_batches: usize,
    ) -> bool {
        let mut batches_in_poll = 0;
        while batches_in_poll < max_batches {
            batches_in_poll += 1;
            match store.query_phase_logs_after(task_code, run_id, *last_seen_id, batch_limit) {
                Ok(logs) => {
                    if logs.is_empty() {
                        break;
                    }
                    let count_in_batch = logs.len();
                    for log in logs {
                        if let Ok(json) = serde_json::to_string(&log) {
                            let event = SseEvent::new("phase_log", json);
                            if stream.write_all(&event.to_bytes()).is_err() {
                                return false;
                            }
                        }
                        if stream.flush().is_err() {
                            return false;
                        }
                        if log.id > *last_seen_id {
                            *last_seen_id = log.id;
                        }
                    }
                    if count_in_batch < batch_limit {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        true
    }

    pub fn handle_sse_stream<S: Write>(
        stream: &mut S,
        task_code: &str,
        db: Option<&crate::db::SqliteStore>,
        active_dir: Option<&Path>,
        max_iterations: Option<usize>,
    ) -> Result<()> {
        const SSE_PHASE_BATCH_LIMIT: usize = 50;
        const SSE_PHASE_POLL_BUDGET_BATCHES: usize = 10;

        Self::write_sse_handshake(stream)?;
        Self::write_sse_connected(stream, task_code)?;

        let (mut active_run_id, mut last_seen_id) = match db {
            Some(store) => match Self::replay_initial_phase_logs(
                stream,
                task_code,
                store,
                SSE_PHASE_BATCH_LIMIT,
            ) {
                Some(state) => state,
                None => return Ok(()),
            },
            None => (None, 0i64),
        };

        let initial_snapshot = Self::query_task_lifecycle_status(task_code, db, active_dir, None);
        if let Ok(json) = serde_json::to_string(&initial_snapshot) {
            let status_event = SseEvent::new("status", json);
            let _ = stream.write_all(&status_event.to_bytes());
            let _ = stream.flush();
        }
        let mut last_emitted_status = Some(initial_snapshot);

        let mut iteration_count = 0usize;
        loop {
            if let Some(max) = max_iterations {
                if iteration_count >= max {
                    break;
                }
            }
            iteration_count += 1;

            if stream.write_all(b": keep-alive\n\n").is_err() || stream.flush().is_err() {
                break;
            }

            if let Some(store) = db {
                if !Self::sync_sse_run_transition(
                    stream,
                    store,
                    task_code,
                    &mut active_run_id,
                    &mut last_seen_id,
                ) {
                    break;
                }
            }

            if !Self::emit_sse_status_if_changed(
                stream,
                task_code,
                db,
                active_dir,
                &mut last_emitted_status,
            ) {
                break;
            }

            if let (Some(store), Some(run_id)) = (db, active_run_id.as_deref()) {
                if !Self::stream_new_phase_logs(
                    stream,
                    store,
                    task_code,
                    run_id,
                    &mut last_seen_id,
                    SSE_PHASE_BATCH_LIMIT,
                    SSE_PHASE_POLL_BUDGET_BATCHES,
                ) {
                    return Ok(());
                }
            }

            if let Some(max) = max_iterations {
                if iteration_count >= max {
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(1000));
            }
        }

        Ok(())
    }

    pub fn serve_stream_with_db<S: Read + Write>(
        stream: &mut S,
        db: Option<&crate::db::SqliteStore>,
    ) -> Result<()> {
        Self::serve_stream_with_context(stream, db, None)
    }

    pub fn serve_stream<S: Read + Write>(stream: &mut S) -> Result<()> {
        Self::serve_stream_with_context(stream, None, None)
    }
}
