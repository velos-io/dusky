use super::http::{HttpMethod, HttpRequest, HttpResponse, HttpStatus, ServerConfig};
use crate::error::{OrchestratorError, Result};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

/// Normalized origin tuple representing scheme, host, and port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginTuple {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl OriginTuple {
    pub fn parse(s: &str) -> std::result::Result<Self, String> {
        let (scheme, authority) = s
            .trim_matches([' ', '\t'])
            .split_once("://")
            .ok_or_else(|| "expected an HTTP(S) origin".to_string())?;
        let scheme = scheme.to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "https" => 443,
            "http" => 80,
            _ => return Err("expected an HTTP(S) origin".to_string()),
        };
        let (host, port) = Self::parse_authority(authority)?;
        Ok(Self {
            scheme,
            host,
            port: port.unwrap_or(default_port),
        })
    }

    fn parse_authority(authority: &str) -> std::result::Result<(String, Option<u16>), String> {
        let (host, port) = if let Some(authority) = authority.strip_prefix('[') {
            let (address, suffix) = authority
                .split_once(']')
                .ok_or_else(|| "unclosed IPv6 bracket".to_string())?;
            let address = address
                .parse::<Ipv6Addr>()
                .map_err(|_| "invalid IPv6 address".to_string())?;
            let port = if suffix.is_empty() {
                None
            } else {
                Some(
                    suffix
                        .strip_prefix(':')
                        .ok_or_else(|| "invalid IPv6 authority".to_string())?,
                )
            };
            (format!("[{address}]"), port)
        } else {
            let (host, port) = match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            };
            let dns_name = host.strip_suffix('.').unwrap_or(host);
            if dns_name.len() > 253
                || !dns_name.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
            {
                return Err("invalid host".to_string());
            }
            (host.to_ascii_lowercase(), port)
        };

        let port = match port {
            Some(port) if port.bytes().all(|byte| byte.is_ascii_digit()) => Some(
                port.parse::<u16>()
                    .ok()
                    .filter(|port| *port != 0)
                    .ok_or_else(|| "invalid port".to_string())?,
            ),
            Some(_) => return Err("invalid port".to_string()),
            None => None,
        };
        Ok((host, port))
    }

    pub fn matches(&self, other: &OriginTuple) -> bool {
        self.scheme == other.scheme && self.host == other.host && self.port == other.port
    }

    pub fn is_loopback(&self) -> bool {
        Self::is_loopback_host(&self.host)
    }

    fn is_loopback_host(host: &str) -> bool {
        matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
    }
}
pub(crate) const REQUEST_INTENT_HEADER: &str = "X-Dusky-Intent";

/// Validated public origins for a direct or reverse-proxied web deployment.
#[derive(Default)]
pub struct TrustedOrigins(Vec<OriginTuple>);

impl TrustedOrigins {
    /// Parse a comma-separated list of exact public HTTP(S) origins.
    pub fn parse(origins: &str) -> Result<Self> {
        origins
            .split(',')
            .map(OriginTuple::parse)
            .collect::<std::result::Result<_, _>>()
            .map(Self)
            .map_err(|reason| {
                OrchestratorError::Server(format!("Invalid trusted origin: {reason}"))
            })
    }
}

pub(crate) struct MutationPolicy {
    local_port: u16,
    trusted_origins: TrustedOrigins,
    /// When set, `Authorization: Bearer <token>` satisfies provenance for non-loopback TCP peers.
    api_token: Option<Arc<str>>,
}

fn is_loopback_peer(peer: SocketAddr) -> bool {
    peer.ip().is_loopback()
}

pub(crate) fn loopback_provenance_peer(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

pub(crate) fn admission_client_key(req: &HttpRequest, peer: SocketAddr) -> String {
    if let Some(auth) = req
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
        .map(|(_, v)| v.as_str())
    {
        if let Some(token) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                return format!("bearer:{trimmed}");
            }
        }
    }
    format!("ip:{}", peer.ip())
}

pub(crate) fn is_admission_rate_limited_route(method: &HttpMethod, path: &str) -> bool {
    if method != &HttpMethod::Post {
        return false;
    }
    if path.starts_with("/api/tasks/") {
        return path.ends_with("/start") || path.ends_with("/resume") || path.ends_with("/rerun");
    }
    path.starts_with("/api/schedules/") && path.ends_with("/run")
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RequestRejection {
    InvalidMetadata,
    UntrustedOrigin,
    UnsupportedMediaType,
}

impl RequestRejection {
    pub(crate) fn response(self) -> HttpResponse {
        let (status, code) = match self {
            Self::InvalidMetadata => (HttpStatus::BadRequest, "invalid_request_metadata"),
            Self::UntrustedOrigin => (HttpStatus::Forbidden, "untrusted_request_origin"),
            Self::UnsupportedMediaType => (
                HttpStatus::UnsupportedMediaType,
                "unsupported_request_media_type",
            ),
        };
        HttpResponse::error(status, code)
    }
}

impl MutationPolicy {
    pub(crate) fn new(
        local_port: u16,
        trusted_origins: TrustedOrigins,
        api_token: Option<Arc<str>>,
    ) -> Self {
        Self {
            local_port,
            trusted_origins,
            api_token,
        }
    }

    pub(crate) fn for_default_listener() -> Self {
        Self::new(
            ServerConfig::default().port,
            TrustedOrigins::default(),
            None,
        )
    }

    #[cfg(test)]
    pub(super) fn loopback_test_peer() -> SocketAddr {
        loopback_provenance_peer(ServerConfig::default().port)
    }

    fn bearer_authorized(&self, req: &HttpRequest) -> bool {
        let Some(expected) = &self.api_token else {
            return false;
        };
        let Ok(Some(auth)) = Self::single_header(req, "Authorization") else {
            return false;
        };
        auth.strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .is_some_and(|token| token == expected.as_ref())
    }

    fn intent_path_used_loopback_authority(&self, host: &str, port: Option<u16>) -> bool {
        OriginTuple::is_loopback_host(host)
            && port.unwrap_or(80) == self.local_port
            && !self.trusted_origins.0.iter().any(|origin| {
                let default_port = if origin.scheme == "https" { 443 } else { 80 };
                origin.host == host && origin.port == port.unwrap_or(default_port)
            })
    }

    fn enforce_peer_for_loopback_metadata(
        &self,
        req: &HttpRequest,
        peer: SocketAddr,
        loopback_metadata: bool,
    ) -> std::result::Result<(), RequestRejection> {
        use RequestRejection::UntrustedOrigin;
        if loopback_metadata && !is_loopback_peer(peer) && !self.bearer_authorized(req) {
            return Err(UntrustedOrigin);
        }
        Ok(())
    }

    fn trusts(&self, origin: &OriginTuple) -> bool {
        self.trusted_origins.0.contains(origin)
            || (origin.scheme == "http" && origin.port == self.local_port && origin.is_loopback())
    }

    fn trusts_authority(&self, host: &str, port: Option<u16>) -> bool {
        (port.unwrap_or(80) == self.local_port && OriginTuple::is_loopback_host(host))
            || self.trusted_origins.0.iter().any(|origin| {
                let default_port = if origin.scheme == "https" { 443 } else { 80 };
                origin.host == host && origin.port == port.unwrap_or(default_port)
            })
    }

    fn single_header<'a>(
        req: &'a HttpRequest,
        name: &str,
    ) -> std::result::Result<Option<&'a str>, RequestRejection> {
        let mut values = req
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str());
        let value = values.next();
        if values.next().is_some() {
            return Err(RequestRejection::InvalidMetadata);
        }
        Ok(value)
    }

    fn requires_provenance(req: &HttpRequest) -> bool {
        if !req.path.starts_with("/api/") {
            return false;
        }
        match req.method {
            HttpMethod::Get => req.path != "/api/health" && !req.path.ends_with("/stream"),
            HttpMethod::Head | HttpMethod::Options => false,
            _ => true,
        }
    }

    fn requires_json(req: &HttpRequest) -> bool {
        if req.method != HttpMethod::Post {
            return false;
        }
        if matches!(
            req.path.as_str(),
            "/api/tasks" | "/api/settings" | "/api/wwsd/promote" | "/api/wwsd/synthesize"
        ) {
            return true;
        }
        req.path.starts_with("/api/tasks/")
            && (["/provider", "/commentary", "/verdict", "/rerun", "/input"]
                .iter()
                .any(|suffix| req.path.ends_with(suffix))
                || (!req.body.is_empty() && req.path.ends_with("/pause")))
    }

    fn is_json(value: &str) -> bool {
        let mut parts = value.split(';');
        if !parts
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
        {
            return false;
        }
        let Some(parameter) = parts.next() else {
            return true;
        };
        parts.next().is_none()
            && parameter.split_once('=').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("charset")
                    && (value.trim().eq_ignore_ascii_case("utf-8")
                        || value.trim().eq_ignore_ascii_case("\"utf-8\""))
            })
    }

    pub(crate) fn check(
        &self,
        req: &HttpRequest,
        peer: SocketAddr,
    ) -> std::result::Result<(), RequestRejection> {
        use RequestRejection::{InvalidMetadata, UnsupportedMediaType, UntrustedOrigin};

        if !Self::requires_provenance(req) {
            return Ok(());
        }

        let origin = Self::single_header(req, "Origin")?;
        let fetch_site = Self::single_header(req, "Sec-Fetch-Site")?;
        let intent = Self::single_header(req, REQUEST_INTENT_HEADER)?;
        match fetch_site {
            Some("same-origin" | "none") | None => {}
            Some("same-site" | "cross-site") => return Err(UntrustedOrigin),
            Some(_) => return Err(InvalidMetadata),
        }

        let loopback_metadata = if let Some(origin) = origin {
            let origin = OriginTuple::parse(origin).map_err(|_| InvalidMetadata)?;
            if !self.trusts(&origin) {
                return Err(UntrustedOrigin);
            }
            origin.is_loopback() && !self.trusted_origins.0.contains(&origin)
        } else {
            if intent != Some("1") {
                return Err(UntrustedOrigin);
            }
            let host = Self::single_header(req, "Host")?.ok_or(InvalidMetadata)?;
            // The proxy preserves the public Host. Incoming forwarding headers cannot
            // extend the configured allowlist.
            let (host, port) = OriginTuple::parse_authority(host).map_err(|_| InvalidMetadata)?;
            if !self.trusts_authority(&host, port) {
                return Err(UntrustedOrigin);
            }
            self.intent_path_used_loopback_authority(&host, port)
        };

        self.enforce_peer_for_loopback_metadata(req, peer, loopback_metadata)?;

        if Self::requires_json(req)
            && !Self::single_header(req, "Content-Type")?.is_some_and(Self::is_json)
        {
            return Err(UnsupportedMediaType);
        }
        Ok(())
    }

    pub(crate) fn check_stream_request(
        &self,
        req: &HttpRequest,
        peer: SocketAddr,
    ) -> std::result::Result<(), RequestRejection> {
        use RequestRejection::{InvalidMetadata, UntrustedOrigin};

        let origin = Self::single_header(req, "Origin")?;
        let fetch_site = Self::single_header(req, "Sec-Fetch-Site")?;

        match fetch_site {
            Some("same-origin" | "none") | None => {}
            Some("same-site" | "cross-site") => return Err(UntrustedOrigin),
            Some(_) => return Err(InvalidMetadata),
        }

        let loopback_metadata = if let Some(origin) = origin {
            let origin = OriginTuple::parse(origin).map_err(|_| InvalidMetadata)?;
            if !self.trusts(&origin) {
                return Err(UntrustedOrigin);
            }
            origin.is_loopback() && !self.trusted_origins.0.contains(&origin)
        } else {
            let host = Self::single_header(req, "Host")?.ok_or(InvalidMetadata)?;
            let (host, port) = OriginTuple::parse_authority(host).map_err(|_| InvalidMetadata)?;
            if !self.trusts_authority(&host, port) {
                return Err(UntrustedOrigin);
            }
            self.intent_path_used_loopback_authority(&host, port)
        };

        self.enforce_peer_for_loopback_metadata(req, peer, loopback_metadata)
    }
}
