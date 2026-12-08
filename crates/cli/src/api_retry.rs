//! Bounded retry for Fallow Cloud uploads and CI provider calls.
//!
//! The cloud upload commands (`coverage upload-inventory`,
//! `coverage upload-static-findings` and `coverage upload-source-maps`) send
//! each request up to [`RetryPolicy::max_attempts`] times. A retry follows a
//! transport error (connect, DNS, timeout, reset) or a status that
//! [`crate::api::should_retry_status`] accepts. Every other failure returns at once.
//!
//! The server stores each upload under its repository and git SHA (and file
//! name for a source map), and a repeated upload replaces the stored one. A
//! retry after an ambiguous failure is therefore safe.

use std::time::{Duration, SystemTime};

use crate::report::colorize::Colorize as _;

use crate::api::{RETRY_MAX_WAIT_SECONDS, retry_after_delay};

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
    pub fn from_env() -> Self {
        Self::from_values(
            std::env::var(RETRIES_ENV).ok().as_deref(),
            std::env::var(RETRY_DELAY_ENV).ok().as_deref(),
        )
    }

    fn from_values(retries: Option<&str>, delay_secs: Option<&str>) -> Self {
        let max_attempts = retries
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_ATTEMPTS);
        let first_delay = delay_secs
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_FIRST_DELAY_SECS)
            .min(RETRY_MAX_WAIT_SECONDS);
        Self {
            max_attempts,
            first_delay: Duration::from_secs(first_delay),
        }
    }

    /// The delay after failed attempt `failed_attempt` (from 1) of an upload.
    ///
    /// A valid `Retry-After` value wins. Otherwise the delay is
    /// [`Self::first_delay`] doubled for each earlier failed attempt. Both are
    /// capped at [`RETRY_MAX_WAIT_SECONDS`].
    pub fn upload_delay(
        &self,
        failed_attempt: u32,
        retry_after: Option<&str>,
        now: SystemTime,
    ) -> Duration {
        if let Some(delay) = retry_after_delay(retry_after, now) {
            return delay;
        }
        let factor = 1_u32
            .checked_shl(failed_attempt.saturating_sub(1))
            .unwrap_or(u32::MAX);
        self.first_delay
            .saturating_mul(factor)
            .min(Duration::from_secs(RETRY_MAX_WAIT_SECONDS))
    }
}

/// The failure of one upload attempt.
#[derive(Debug)]
pub enum AttemptFailure<E> {
    /// A failure that a later attempt can pass: a transport error or a
    /// retryable status.
    Transient {
        /// Short cause for the retry note, for example `HTTP 503`.
        reason: String,
        /// The raw `Retry-After` header of the response, when present.
        retry_after: Option<String>,
        /// The error to return when no attempt is left.
        error: E,
    },
    /// A failure that a retry cannot fix, for example a validation error.
    Permanent(E),
}

/// Whether a transport error can pass on a later attempt.
///
/// Connect failures, DNS failures, timeouts, stalled bodies and I/O errors
/// (for example a connection reset) qualify. TLS, URL and configuration errors
/// do not.
pub const fn is_transient_transport_error(err: &ureq::Error) -> bool {
    matches!(
        err,
        ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed
            | ureq::Error::BodyStalled
    )
}

/// The raw `Retry-After` header of a response.
pub fn retry_after_header<B>(response: &http::Response<B>) -> Option<String> {
    response
        .headers()
        .get("Retry-After")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// Run `send` until it succeeds, fails permanently, or uses the last attempt.
///
/// Prints one stderr line for each retry, and one stderr line that names the
/// successful attempt when that attempt was not the first. `subject` names
/// the item, for example a source map file, when one command uploads many.
/// Nothing goes to stdout.
pub fn retry_upload<T, E>(
    policy: RetryPolicy,
    log_prefix: &str,
    subject: Option<&str>,
    mut send: impl FnMut() -> Result<T, AttemptFailure<E>>,
) -> Result<T, E> {
    let subject = subject.map_or_else(String::new, |name| format!("{name}: "));
    let max = policy.max_attempts.max(1);
    let mut attempt = 1;
    loop {
        match send() {
            Ok(value) => {
                if attempt > 1 {
                    eprintln!("{log_prefix}: {subject}upload succeeded on attempt {attempt}/{max}");
                }
                return Ok(value);
            }
            Err(AttemptFailure::Permanent(error)) => return Err(error),
            Err(AttemptFailure::Transient { error, .. }) if attempt >= max => {
                if max > 1 {
                    eprintln!("{log_prefix}: {subject}all {max} attempts failed");
                }
                return Err(error);
            }
            Err(AttemptFailure::Transient {
                reason,
                retry_after,
                ..
            }) => {
                let delay = policy.upload_delay(attempt, retry_after.as_deref(), SystemTime::now());
                eprintln!(
                    "{log_prefix}: {}: {subject}attempt {attempt}/{max} failed ({reason}); retrying in {}",
                    "warning".yellow().bold(),
                    format_delay(delay),
                );
                std::thread::sleep(delay);
                attempt += 1;
            }
        }
    }
}

fn format_delay(delay: Duration) -> String {
    if delay.subsec_millis() == 0 {
        format!("{}s", delay.as_secs())
    } else {
        format!("{}ms", delay.as_millis())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const NO_DELAY: RetryPolicy = RetryPolicy {
        max_attempts: 3,
        first_delay: Duration::ZERO,
    };

    fn transient(reason: &str) -> AttemptFailure<&'static str> {
        AttemptFailure::Transient {
            reason: reason.to_owned(),
            retry_after: None,
            error: "transient",
        }
    }

    #[test]
    fn policy_reads_defaults_and_overrides() {
        assert_eq!(
            RetryPolicy::from_values(None, None),
            RetryPolicy {
                max_attempts: 3,
                first_delay: Duration::from_secs(2)
            }
        );
        assert_eq!(
            RetryPolicy::from_values(Some("5"), Some("0")),
            RetryPolicy {
                max_attempts: 5,
                first_delay: Duration::ZERO
            }
        );
        let fallback = RetryPolicy::from_values(Some("0"), Some("-1"));
        assert_eq!(fallback.max_attempts, 3);
        assert_eq!(fallback.first_delay, Duration::from_secs(2));
        assert_eq!(
            RetryPolicy::from_values(None, Some("86400")).first_delay,
            Duration::from_secs(RETRY_MAX_WAIT_SECONDS)
        );
    }

    #[test]
    fn upload_delay_doubles_and_honors_retry_after_with_the_cap() {
        let policy = RetryPolicy::from_values(None, None);
        let now = SystemTime::now();
        assert_eq!(policy.upload_delay(1, None, now), Duration::from_secs(2));
        assert_eq!(policy.upload_delay(2, None, now), Duration::from_secs(4));
        assert_eq!(
            policy.upload_delay(40, None, now),
            Duration::from_secs(RETRY_MAX_WAIT_SECONDS)
        );
        assert_eq!(policy.upload_delay(1, Some("0"), now), Duration::ZERO);
        assert_eq!(
            policy.upload_delay(1, Some("86400"), now),
            Duration::from_secs(RETRY_MAX_WAIT_SECONDS)
        );
        assert_eq!(
            policy.upload_delay(2, Some("not a delay"), now),
            Duration::from_secs(4)
        );
    }

    #[test]
    fn retry_upload_stops_at_success_permanent_failure_or_last_attempt() {
        let calls = Cell::new(0);
        let result = retry_upload(NO_DELAY, "test", None, || {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(transient("HTTP 503"))
            } else {
                Ok("stored")
            }
        });
        assert_eq!((result, calls.get()), (Ok("stored"), 3));

        calls.set(0);
        let result: Result<(), _> = retry_upload(NO_DELAY, "test", None, || {
            calls.set(calls.get() + 1);
            Err(AttemptFailure::Permanent("validation"))
        });
        assert_eq!((result, calls.get()), (Err("validation"), 1));

        calls.set(0);
        let result: Result<(), _> = retry_upload(NO_DELAY, "test", Some("app.js.map"), || {
            calls.set(calls.get() + 1);
            Err(transient("network error"))
        });
        assert_eq!((result, calls.get()), (Err("transient"), 3));
    }

    #[test]
    fn transport_errors_split_into_transient_and_permanent() {
        assert!(is_transient_transport_error(&ureq::Error::ConnectionFailed));
        assert!(is_transient_transport_error(&ureq::Error::HostNotFound));
        assert!(is_transient_transport_error(&ureq::Error::Io(
            std::io::Error::from(std::io::ErrorKind::ConnectionReset)
        )));
        assert!(!is_transient_transport_error(&ureq::Error::BadUri(
            "x".to_owned()
        )));
        assert!(!is_transient_transport_error(&ureq::Error::Tls("bad")));
    }
}
