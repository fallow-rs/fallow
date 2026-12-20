//! Retry limits for provider requests and cloud uploads.

use std::time::Duration;

use crate::http::RETRY_MAX_WAIT_SECONDS;

/// Environment variable that sets the maximum number of attempts.
const RETRIES_ENV: &str = "FALLOW_API_RETRIES";
/// Environment variable that sets the first delay between attempts, in seconds.
const RETRY_DELAY_ENV: &str = "FALLOW_API_RETRY_DELAY";
const DEFAULT_ATTEMPTS: u32 = 3;
const DEFAULT_FIRST_DELAY_SECS: u64 = 2;
/// Attempts and delays of a retried HTTP call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts, including the first one. Always at least 1.
    pub max_attempts: u32,
    /// Delay before the second attempt. An upload doubles it for each later
    /// attempt.
    pub first_delay: Duration,
}

impl RetryPolicy {
    /// The policy from `FALLOW_API_RETRIES` and `FALLOW_API_RETRY_DELAY`, with
    /// 3 attempts and a 2 second first delay as defaults.
    pub(crate) fn from_env() -> Self {
        Self::from_values(
            std::env::var(RETRIES_ENV).ok().as_deref(),
            std::env::var(RETRY_DELAY_ENV).ok().as_deref(),
        )
    }

    pub(crate) fn from_values(retries: Option<&str>, delay_secs: Option<&str>) -> Self {
        let max_attempts = retries
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_ATTEMPTS);
        let first_delay = delay_secs
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(DEFAULT_FIRST_DELAY_SECS)
            .min(RETRY_MAX_WAIT_SECONDS);
        Self {
            max_attempts,
            first_delay: Duration::from_secs(first_delay),
        }
    }
}
