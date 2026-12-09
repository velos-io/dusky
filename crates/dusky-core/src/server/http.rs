use crate::error::{OrchestratorError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const DEFAULT_MAX_HTTP_WORKERS: usize = 8;
pub const DEFAULT_MAX_SSE_STREAMS: usize = 4;
pub(crate) const MAX_HTTP_BODY_SIZE: usize = 10 * 1024 * 1024; // 10 MiB

pub static ACTIVE_SSE_STREAMS: AtomicUsize = AtomicUsize::new(0);

/// RAII guard for concurrent SSE stream permits.
#[derive(Debug)]
pub struct SseStreamPermit;

impl SseStreamPermit {
    pub fn try_acquire(limit: usize) -> Option<Self> {
        let mut current = ACTIVE_SSE_STREAMS.load(Ordering::SeqCst);
        loop {
            if current >= limit {
                return None;
            }
            match ACTIVE_SSE_STREAMS.compare_exchange_weak(
                current,
                current + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(Self),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for SseStreamPermit {
    fn drop(&mut self) {
        ACTIVE_SSE_STREAMS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Configuration for the Dusky HTTP web server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub bind_addr: IpAddr,
    pub port: u16,
    pub max_workers: usize,
    /// Admission threshold for the process-wide SSE stream count. Zero disables SSE.
    pub max_sse_streams: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 9025,
            max_workers: DEFAULT_MAX_HTTP_WORKERS,
            max_sse_streams: DEFAULT_MAX_SSE_STREAMS,
        }
    }
}

impl ServerConfig {
    pub fn new(bind_addr: IpAddr, port: u16) -> Self {
        Self {
            bind_addr,
            port,
            max_workers: DEFAULT_MAX_HTTP_WORKERS,
            max_sse_streams: DEFAULT_MAX_SSE_STREAMS,
        }
    }

    pub fn with_max_workers(mut self, max: usize) -> Self {
        self.max_workers = max;
        self
    }

    /// Set the SSE admission budget. Zero leaves ordinary HTTP requests available.
    pub fn with_max_sse_streams(mut self, max: usize) -> Self {
        self.max_sse_streams = max;
        self
    }
}

/// Supported HTTP methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Head,
    Options,
    Other(String),
}

impl From<&str> for HttpMethod {
    fn from(s: &str) -> Self {
        match s.to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "HEAD" => Self::Head,
            "OPTIONS" => Self::Options,
            other => Self::Other(other.to_string()),
        }
    }
}

/// Parsed HTTP Request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub path: String,
    pub query: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn get_header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn get_headers(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}
impl HttpRequest {
    /// Parse an HTTP request from a byte slice.
    pub fn parse(raw: &[u8]) -> Result<Option<(Self, usize)>> {
        let header_end = match raw.windows(4).position(|w| w == b"\r\n\r\n") {
            Some(pos) => pos,
            None => return Ok(None),
        };

        let header_bytes = &raw[..header_end];
        let header_str = std::str::from_utf8(header_bytes)
            .map_err(|e| OrchestratorError::Server(format!("Invalid UTF-8 in HTTP header: {e}")))?;

        let mut lines = header_str.split("\r\n");
        let request_line = lines
            .next()
            .ok_or_else(|| OrchestratorError::Server("Empty HTTP request line".to_string()))?;

        let (method_str, target_uri) = parse_http_request_line(request_line)?;
        let method = HttpMethod::from(method_str);

        let (path, query) = match target_uri.split_once('?') {
            Some((p, q)) => (p.to_string(), Some(q.to_string())),
            None => (target_uri.to_string(), None),
        };

        let content_length = request_body_length_from_headers(header_str)?;
        let mut headers = Vec::with_capacity(8);

        for line in lines {
            let (name, val) = parse_http_header_line(line)?;
            headers.push((name.to_string(), val.to_string()));
        }

        let body_start = header_end
            .checked_add(4)
            .ok_or_else(|| OrchestratorError::Server("HTTP request length overflow".to_string()))?;
        let total_needed = body_start
            .checked_add(content_length)
            .ok_or_else(|| OrchestratorError::Server("HTTP request length overflow".to_string()))?;
        if raw.len() < total_needed {
            return Ok(None);
        }

        let body = raw[body_start..total_needed].to_vec();
        Ok(Some((
            HttpRequest {
                method,
                path,
                query,
                headers,
                body,
            },
            total_needed,
        )))
    }
}

/// Returns true when `value` is a non-empty RFC 9110 HTTP token (`1*tchar`).
/// Rejects whitespace before, inside, or after a token as well as control characters,
/// delimiters, and non-ASCII bytes.
fn is_valid_http_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Validates an HTTP/1.1 request line (`method SP request-target SP HTTP/1.1`) and returns
/// borrowed `(method, request_target)` slices.
///
/// Policy: This embedded server emits HTTP/1.1 responses and accepts `HTTP/1.1` exclusively.
/// Exactly three non-empty fields separated by single ASCII spaces (`0x20`) are required:
/// - `method`: a valid RFC 9110 HTTP token (`1*tchar`), preserving existing method mapping.
/// - `request-target`: non-empty and free of ASCII whitespace or control bytes.
/// - `version`: exact `HTTP/1.1` (HTTP/1.0, lowercase, malformed, and extra tokens are rejected).
pub(crate) fn parse_http_request_line(request_line: &str) -> Result<(&str, &str)> {
    if request_line.is_empty() || request_line.bytes().any(|b| b == b'\r' || b == b'\n') {
        return Err(OrchestratorError::Server(
            "Invalid HTTP request line".to_string(),
        ));
    }

    let mut parts = request_line.split(' ');
    let method = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OrchestratorError::Server("Invalid HTTP request line".to_string()))?;
    let target = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OrchestratorError::Server("Invalid HTTP request line".to_string()))?;
    let version = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OrchestratorError::Server("Invalid HTTP request line".to_string()))?;
    if parts.next().is_some() {
        return Err(OrchestratorError::Server(
            "Invalid HTTP request line".to_string(),
        ));
    }

    if !is_valid_http_token(method) {
        return Err(OrchestratorError::Server("Invalid HTTP method".to_string()));
    }
    if target
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(OrchestratorError::Server(
            "Invalid HTTP request target".to_string(),
        ));
    }
    if version != "HTTP/1.1" {
        return Err(OrchestratorError::Server(
            "Unsupported HTTP version (only HTTP/1.1 is supported)".to_string(),
        ));
    }

    Ok((method, target))
}

/// Validates a single HTTP header line and returns `(field_name, ows_trimmed_value)`.
pub(crate) fn parse_http_header_line(line: &str) -> Result<(&str, &str)> {
    if line.bytes().any(|b| b == b'\r' || b == b'\n') {
        return Err(OrchestratorError::Server(
            "Invalid HTTP header syntax".to_string(),
        ));
    }
    let Some((name, value)) = line.split_once(':') else {
        return Err(OrchestratorError::Server(
            "Invalid HTTP header syntax".to_string(),
        ));
    };
    if !is_valid_http_token(name) {
        return Err(OrchestratorError::Server(
            "Invalid HTTP header name".to_string(),
        ));
    }
    let trimmed_value = value.trim_matches(|c| c == ' ' || c == '\t');
    Ok((name, trimmed_value))
}

/// Rejects unsupported transfer framing and malformed header syntax, then returns the
/// validated Content-Length. Equivalent numeric duplicates are accepted; malformed,
/// oversized, or conflicting values are rejected before a caller reads or dispatches
/// the request body.
pub(crate) fn request_body_length_from_headers(header_str: &str) -> Result<usize> {
    for line in header_str.split("\r\n").skip(1) {
        let field_name = line
            .split_once(':')
            .map(|(name, _)| name.trim())
            .unwrap_or_else(|| line.trim_start());
        let transfer_encoding_name = "transfer-encoding";
        let transfer_encoding_field = field_name.eq_ignore_ascii_case(transfer_encoding_name)
            || (field_name
                .get(..transfer_encoding_name.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(transfer_encoding_name))
                && field_name
                    .as_bytes()
                    .get(transfer_encoding_name.len())
                    .map_or(true, |byte| byte.is_ascii_whitespace()));
        if transfer_encoding_field {
            return Err(OrchestratorError::Server(
                "Transfer-Encoding header is not supported".to_string(),
            ));
        }
    }

    let mut content_length: Option<usize> = None;

    for line in header_str.split("\r\n").skip(1) {
        let (name, value) = parse_http_header_line(line)?;
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }

        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(OrchestratorError::Server(
                "Invalid Content-Length header".to_string(),
            ));
        }
        let parsed = value
            .parse::<usize>()
            .map_err(|_| OrchestratorError::Server("Invalid Content-Length header".to_string()))?;
        if parsed > MAX_HTTP_BODY_SIZE {
            return Err(OrchestratorError::Server(
                "HTTP request body exceeds maximum allowable size (10 MiB)".to_string(),
            ));
        }
        if let Some(previous) = content_length {
            if previous != parsed {
                return Err(OrchestratorError::Server(
                    "Conflicting Content-Length headers".to_string(),
                ));
            }
        }
        content_length = Some(parsed);
    }

    Ok(content_length.unwrap_or(0))
}

/// Standard HTTP Status Codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpStatus {
    Ok = 200,
    Created = 201,
    Found = 302,
    BadRequest = 400,
    Forbidden = 403,
    NotFound = 404,
    MethodNotAllowed = 405,
    Conflict = 409,
    PayloadTooLarge = 413,
    UnsupportedMediaType = 415,
    TooManyRequests = 429,
    InternalServerError = 500,
    ServiceUnavailable = 503,
}

impl HttpStatus {
    pub fn code(&self) -> u16 {
        *self as u16
    }

    pub fn reason_phrase(&self) -> &'static str {
        match self {
            HttpStatus::Ok => "OK",
            HttpStatus::Created => "Created",
            HttpStatus::Found => "Found",
            HttpStatus::BadRequest => "Bad Request",
            HttpStatus::Forbidden => "Forbidden",
            HttpStatus::NotFound => "Not Found",
            HttpStatus::MethodNotAllowed => "Method Not Allowed",
            HttpStatus::Conflict => "Conflict",
            HttpStatus::PayloadTooLarge => "Payload Too Large",
            HttpStatus::UnsupportedMediaType => "Unsupported Media Type",
            HttpStatus::TooManyRequests => "Too Many Requests",
            HttpStatus::InternalServerError => "Internal Server Error",
            HttpStatus::ServiceUnavailable => "Service Unavailable",
        }
    }
}

/// Request payload to create a new task via `POST /api/tasks`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateTaskRequest {
    #[serde(default)]
    pub slug: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<String>,
    #[serde(default)]
    pub blocked_by: Option<Vec<String>>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub repo_ids: Option<Vec<String>>,
    #[serde(default)]
    pub worktree_mode: Option<String>,
    #[serde(default)]
    pub worktree_name: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub rebase_on_complete: Option<bool>,
    #[serde(default)]
    pub merge_on_complete: Option<bool>,
}

/// Request payload to register a Git repository via `POST /api/repositories`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateRepositoryRequest {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub selected: Option<bool>,
}

/// Request payload to update a registered repository via `PATCH /api/repositories/:id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRepositoryRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub selected: Option<bool>,
}

/// Request payload to set per-task CLI provider override via `POST /api/tasks/:code/provider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetTaskProviderRequest {
    pub provider: Option<String>,
}

/// Response payload for `POST /api/tasks/:code/provider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskProviderResponse {
    pub task_code: String,
    pub provider_override: Option<String>,
    pub effective_provider: String,
}

/// Optional request payload for `POST /api/tasks/:code/start`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTaskRequest {
    #[serde(default)]
    pub queue_dependencies: bool,
}

/// Response payload returned by `POST /api/tasks/:code/start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartTaskResponse {
    pub status: String,
    pub task_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_index: Option<usize>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

pub(crate) enum TaskAdmission {
    Started(StartTaskResponse),
    Queued(StartTaskResponse),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdmissionSource {
    /// Explicit HTTP Start/Resume request: enforce FIFO queue-order check against earlier eligible tasks.
    DirectStart,
    /// Ordered FIFO pass from `dispatch_waiting_tasks`: earlier entries in this pass were already attempted.
    QueueDispatcher,
}

impl TaskAdmission {
    pub(crate) fn into_response(self) -> StartTaskResponse {
        match self {
            Self::Started(response) | Self::Queued(response) => response,
        }
    }
}

/// Response payload for `GET /api/settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsResponse {
    pub theme: String,
    pub parallelism: usize,
    pub provider: String,
    pub available_providers: Vec<crate::provider::ProviderDescriptor>,
    pub active_slots: usize,
    pub slots: Vec<crate::slot::ExecutionSlotInfo>,
    #[serde(default)]
    pub provider_settings: BTreeMap<String, String>,
    #[serde(default)]
    pub provider_args: BTreeMap<String, String>,
    pub archive_days: u32,
    pub auto_archive: bool,
    #[serde(default = "crate::db::default_auto_cleanup_worktrees")]
    pub auto_cleanup_worktrees: bool,
    #[serde(default = "crate::db::default_worktree_cleanup_days")]
    pub worktree_cleanup_days: u32,
    #[serde(default = "crate::db::default_session_mode")]
    pub session_mode: String,
    #[serde(default)]
    pub mcp_all_phases: bool,
    #[serde(default = "crate::db::default_observation_mode")]
    pub observation_mode: String,
    #[serde(default = "crate::db::default_auto_decompose")]
    pub auto_decompose: bool,
    #[serde(default)]
    pub auto_queue_dependencies: bool,
}

/// Request payload to update application settings via `POST /api/settings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSettingsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallelism: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_settings: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_args: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_archive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_cleanup_worktrees: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_cleanup_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_all_phases: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_decompose: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_queue_dependencies: Option<bool>,
}

/// Request payload to pause a task via `POST /api/tasks/:code/pause`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PauseTaskRequest {
    pub mode: Option<String>,
}

/// Response payload returned by `POST /api/tasks/:code/pause`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PauseTaskResponse {
    pub status: String,
    pub task_code: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed_pid: Option<u32>,
    pub message: String,
}

/// Response payload returned by `POST /api/tasks/:code/resume`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeTaskResponse {
    pub status: String,
    pub task_code: String,
    pub message: String,
}

/// Request payload to submit operator steering commentary via `POST /api/tasks/:code/commentary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateCommentaryRequest {
    pub target_phase: Option<String>,
    pub commentary: String,
    pub author: Option<String>,
}

/// Request payload to record or override a gate verdict via `POST /api/tasks/:code/verdict`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateOverrideRequest {
    pub phase: String,
    pub verdict: String,
    pub reason: Option<String>,
    pub reviewer: Option<String>,
}

/// Response payload returned by `POST /api/tasks/:code/verdict`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateOverrideResponse {
    pub task_code: String,
    pub phase: String,
    pub verdict: String,
    pub status: String,
    pub message: String,
}

/// Request payload to trigger a selective phase rerun or stage rollback via `POST /api/tasks/:code/rerun`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RerunStageRequest {
    pub phase: String,
    pub operator: Option<String>,
    pub reason: Option<String>,
}

/// Response payload returned by `POST /api/tasks/:code/rerun`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RerunStageResponse {
    pub task_code: String,
    pub target_phase: String,
    pub status: String,
    pub reset_phases: Vec<String>,
    pub message: String,
}

/// Response returned by `GET /api/tasks/:code/input`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInputStatusResponse {
    pub task_code: String,
    pub waiting: bool,
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    pub updated_at: Option<String>,
}

/// Request payload to deliver an answer to an in-flight clarification via `POST /api/tasks/:code/input`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInputAnswerRequest {
    pub answer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    pub operator: Option<String>,
    #[serde(default)]
    pub promote_to_wwsd: bool,
}

/// Response returned by `POST /api/tasks/:code/input`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInputAnswerResponse {
    pub task_code: String,
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_to_wwsd: Option<bool>,
}

/// Request payload for `POST /api/schedules` and `PUT /api/schedules/:id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateOrUpdateScheduleRequest {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    pub schedule: crate::db::ScheduleCadence,
    #[serde(default)]
    pub repo_ids: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub auto_start: Option<bool>,
    #[serde(default)]
    pub skip_if_active: Option<bool>,
}

/// Request payload for `POST /api/schedules/:id/toggle`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToggleScheduleRequest {
    pub enabled: bool,
}

/// Response returned by `POST /api/schedules/:id/run`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunScheduleNowResponse {
    pub minted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub queued: bool,
    pub schedule: crate::db::ScheduledTaskRecord,
}

/// Chronological Q&A, clarification, and steering audit row returned by `GET /api/tasks/:code/chat-history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAuditEntry {
    pub id: String,
    pub timestamp: String,
    pub kind: String,
    pub phase: String,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    pub message: String,
    pub status: String,
    pub promoted_to_wwsd: bool,
}

/// Request payload for `POST /api/wwsd/synthesize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WwsdSynthesizeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    pub decision: String,
}

/// Response returned by `POST /api/wwsd/synthesize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WwsdSynthesizeResponse {
    pub principle: String,
    pub generalizable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caution: Option<String>,
}

/// Request payload for `POST /api/wwsd/promote`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromoteWwsdRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    pub decision: String,
    /// `global` (default) writes `~/.dusky/wwsd`; `repo` writes `<active_dir>/wwsd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default)]
    pub omit_task_code: bool,
}

/// Response returned by `POST /api/wwsd/promote`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromoteWwsdResponse {
    pub status: String,
    pub path: String,
    pub already_present: bool,
}

/// Response returned by `GET /api/wwsd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WwsdDocumentResponse {
    pub path: String,
    pub exists: bool,
    pub content: String,
    pub entries: Vec<crate::wwsd::WwsdEntry>,
}

/// Strongly typed Server-Sent Event formatted per the W3C EventSource standard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
    pub id: Option<String>,
}

impl SseEvent {
    pub fn new(event: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            event: event.into(),
            data: data.into(),
            id: None,
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(ref id) = self.id {
            out.extend_from_slice(format!("id: {id}\n").as_bytes());
        }
        out.extend_from_slice(format!("event: {}\n", self.event).as_bytes());
        for line in self.data.lines() {
            out.extend_from_slice(format!("data: {line}\n").as_bytes());
        }
        out.extend_from_slice(b"\n");
        out
    }
}

/// Authoritative task lifecycle status event payload for SSE streaming.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskLifecycleStatus {
    pub task_code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
}

/// Standard structured JSON API error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Strongly-typed HTTP response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: HttpStatus,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: HttpStatus, body: impl Into<Vec<u8>>) -> Self {
        let body_bytes = body.into();
        let mut headers = Vec::with_capacity(4);
        headers.push(("Content-Length".to_string(), body_bytes.len().to_string()));
        headers.push(("Connection".to_string(), "close".to_string()));
        headers.push((
            "Server".to_string(),
            format!("dusky/{}", env!("CARGO_PKG_VERSION")),
        ));
        Self {
            status,
            headers,
            body: body_bytes,
        }
    }

    pub fn json<T: Serialize>(status: HttpStatus, value: &T) -> Result<Self> {
        let json_bytes = serde_json::to_vec(value)
            .map_err(|e| OrchestratorError::Server(format!("Failed to serialize JSON: {e}")))?;
        let mut resp = Self::new(status, json_bytes);
        resp.headers.push((
            "Content-Type".to_string(),
            "application/json; charset=utf-8".to_string(),
        ));
        Ok(resp)
    }

    pub fn html(status: HttpStatus, html_content: impl Into<String>) -> Self {
        let html_str = html_content.into();
        let mut resp = Self::new(status, html_str.into_bytes());
        resp.headers.push((
            "Content-Type".to_string(),
            "text/html; charset=utf-8".to_string(),
        ));
        resp
    }

    pub fn error(status: HttpStatus, message: impl AsRef<str>) -> Self {
        #[derive(Serialize)]
        struct SimpleErrorPayload<'a> {
            error: &'a str,
        }
        let payload = SimpleErrorPayload {
            error: message.as_ref(),
        };
        Self::json(status, &payload).unwrap_or_else(|_| {
            let mut resp = Self::new(status, b"{\"error\":\"Internal server error\"}".to_vec());
            resp.headers.push((
                "Content-Type".to_string(),
                "application/json; charset=utf-8".to_string(),
            ));
            resp
        })
    }

    pub fn not_found(path: &str) -> Self {
        #[derive(Serialize)]
        struct ErrorPayload<'a> {
            error: &'static str,
            path: &'a str,
        }
        let payload = ErrorPayload {
            error: "Not Found",
            path,
        };
        Self::json(HttpStatus::NotFound, &payload).unwrap_or_else(|_| {
            Self::new(HttpStatus::NotFound, b"{\"error\":\"Not Found\"}".to_vec())
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(128 + self.body.len());
        let status_line = format!(
            "HTTP/1.1 {} {}\r\n",
            self.status.code(),
            self.status.reason_phrase()
        );
        out.extend_from_slice(status_line.as_bytes());
        for (k, v) in &self.headers {
            out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(&self.body);
        out
    }
}

/// JSON payload returned by `/health` and `/api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub version: String,
}

impl Default for HealthResponse {
    fn default() -> Self {
        Self {
            status: "ok".to_string(),
            service: "dusky".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

/// Renders the HTML for the Agentic Dev UI.
pub(crate) const EMBEDDED_USER_GUIDE_HTML: &str = include_str!("../../../../docs/user-guide.html");
