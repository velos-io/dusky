//! Per-client throttling for task admission HTTP endpoints (start / resume / rerun / schedule run).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Stable JSON error code returned with HTTP 429 when the limit is exceeded.
pub const ADMISSION_RATE_LIMITED_CODE: &str = "admission_rate_limited";

const DEFAULT_LIMIT_PER_MINUTE: u32 = 60;
const WINDOW: Duration = Duration::from_secs(60);

/// Sliding one-minute window counter keyed by client identity.
#[derive(Debug)]
pub struct AdmissionRateLimiter {
    max_per_minute: u32,
    state: Mutex<HashMap<String, Vec<Instant>>>,
}

impl AdmissionRateLimiter {
    pub fn from_env() -> Self {
        let max = std::env::var("DUSKY_ADMISSION_RATE_LIMIT_PER_MIN")
            .ok()
            .and_then(|raw| raw.trim().parse::<u32>().ok())
            .unwrap_or(DEFAULT_LIMIT_PER_MINUTE);
        Self::with_limit(max)
    }

    pub fn with_limit(max_per_minute: u32) -> Self {
        Self {
            max_per_minute,
            state: Mutex::new(HashMap::new()),
        }
    }

    pub fn limit_per_minute(&self) -> u32 {
        self.max_per_minute
    }

    /// Record one admission attempt. `0` disables limiting.
    pub fn try_admit(&self, client_key: &str) -> Result<(), &'static str> {
        if self.max_per_minute == 0 {
            return Ok(());
        }
        let now = Instant::now();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let window = guard.entry(client_key.to_string()).or_default();
        window.retain(|t| now.duration_since(*t) < WINDOW);
        if window.len() as u32 >= self.max_per_minute {
            return Err(ADMISSION_RATE_LIMITED_CODE);
        }
        window.push(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_admission_limit_enforced_per_client_key() {
        let limiter = AdmissionRateLimiter::with_limit(2);
        let key = "ip:127.0.0.1";
        assert!(limiter.try_admit(key).is_ok());
        assert!(limiter.try_admit(key).is_ok());
        assert_eq!(limiter.try_admit(key), Err(ADMISSION_RATE_LIMITED_CODE));
    }
}
