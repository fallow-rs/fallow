//! Bounded retry for Fallow Cloud uploads and CI provider calls.
//!
//! The cloud upload commands (`coverage upload-inventory`,
//! `coverage upload-static-findings` and `coverage upload-source-maps`) send
//! each request up to [`RetryPolicy::max_attempts`] times, inside one
//! deadline per upload. A retry follows a transient failure only.
//!
//! A transient failure has a [`Delivery`] state. A request that did not reach
//! the server (a DNS or connect failure, HTTP 429 or 503) is safe to send
//! again to every endpoint. A request that possibly reached the server (a
//! reset, a read timeout, HTTP 502 or 504, a cut response body) is safe to
//! send again only to an endpoint whose repeat has no side effect, see
//! [`Replay`].

use std::io::ErrorKind;
use std::time::{Duration, Instant, SystemTime};

use crate::report::colorize::Colorize as _;

use crate::api::{RETRY_MAX_WAIT_SECONDS, retry_after_delay};

/// Environment variable that sets the maximum number of attempts.
const RETRIES_ENV: &str = "FALLOW_API_RETRIES";
/// Environment variable that sets the first delay between attempts, in seconds.
const RETRY_DELAY_ENV: &str = "FALLOW_API_RETRY_DELAY";
const DEFAULT_ATTEMPTS: u32 = 3;
const DEFAULT_FIRST_DELAY_SECS: u64 = 2;
/// Time that the retries of one upload can add to one full attempt.
const UPLOAD_RETRY_BUDGET: Duration = Duration::from_secs(30);
/// An attempt with less time than this left is not started.
const MIN_ATTEMPT_TIME: Duration = Duration::from_secs(1);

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

/// Whether a failed request reached the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The server did not process the request: a DNS or connect failure, a
    /// proxy that did not reach the server, or HTTP 429 or 503.
    NotSent,
    /// The server possibly processed the request: a reset or timeout after
    /// the connect, HTTP 502 or 504, or a response body that broke off.
    Unknown,
}

/// What a repeat of one request does on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replay {
    /// A repeat replaces the stored copy and has no other effect.
    Safe,
    /// A repeat has a side effect, so only a request that did not reach the
    /// server is sent again. An inventory upload also registers a deployment,
    /// and a late repeat can replace a newer deployment.
    OnlyUnsent,
}

/// The failure of one upload attempt.
#[derive(Debug)]
pub enum AttemptFailure<E> {
    /// A failure that a later attempt can pass.
    Transient {
        /// Short cause for the retry note, for example `HTTP 503`.
        reason: String,
        /// Whether the request reached the server.
        delivery: Delivery,
        /// The raw `Retry-After` header of the response, when present.
        retry_after: Option<String>,
        /// The error to return when no retry follows.
        error: E,
    },
    /// A failure that a retry cannot fix, for example a validation error.
    Permanent(E),
}

/// The delivery state of a transport error, or `None` for a permanent one.
///
/// A TLS, certificate (`Io` with `InvalidData`), URL or configuration error is
/// permanent, and so is a proxy that rejects the credentials.
pub fn transport_error_delivery(err: &ureq::Error) -> Option<Delivery> {
    match err {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => Some(Delivery::NotSent),
        ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => {
            Some(Delivery::NotSent)
        }
        ureq::Error::Timeout(_) | ureq::Error::BodyStalled => Some(Delivery::Unknown),
        ureq::Error::ConnectProxyFailed(reason) => proxy_failure_delivery(reason),
        ureq::Error::Io(io) => io_error_delivery(io.kind()),
        _ => None,
    }
}

/// `ureq` reports a CONNECT proxy failure as text only:
/// `proxy server did not respond` or `proxy server responded <code>/<reason>`.
fn proxy_failure_delivery(reason: &str) -> Option<Delivery> {
    if reason == "proxy server did not respond" {
        return Some(Delivery::NotSent);
    }
    let code = reason
        .strip_prefix("proxy server responded ")?
        .split('/')
        .next()?
        .parse::<u16>()
        .ok()?;
    matches!(code, 429 | 502..=504).then_some(Delivery::NotSent)
}

const fn io_error_delivery(kind: ErrorKind) -> Option<Delivery> {
    match kind {
        ErrorKind::ConnectionRefused
        | ErrorKind::NetworkUnreachable
        | ErrorKind::HostUnreachable
        | ErrorKind::NetworkDown
        | ErrorKind::AddrNotAvailable => Some(Delivery::NotSent),
        ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::NotConnected
        | ErrorKind::BrokenPipe
        | ErrorKind::TimedOut
        | ErrorKind::UnexpectedEof
        | ErrorKind::Interrupted => Some(Delivery::Unknown),
        _ => None,
    }
}

/// The delivery state of an HTTP error status, or `None` when a retry cannot
/// fix it. These are the statuses of [`crate::api::should_retry_status`].
pub const fn status_delivery(status: u16) -> Option<Delivery> {
    match status {
        429 | 503 => Some(Delivery::NotSent),
        502 | 504 => Some(Delivery::Unknown),
        _ => None,
    }
}

/// The delivery state of an error while the response body of a success
/// status is read. A body that breaks off can pass on a retry; a body that is
/// not valid JSON cannot.
pub fn body_error_delivery(err: &ureq::Error) -> Option<Delivery> {
    match err {
        ureq::Error::Json(_) => None,
        other => transport_error_delivery(other).map(|_| Delivery::Unknown),
    }
}

/// The raw `Retry-After` header of a response.
pub fn retry_after_header<B>(response: &http::Response<B>) -> Option<String> {
    response
        .headers()
        .get("Retry-After")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// The settings of one retried upload.
#[derive(Debug, Clone, Copy)]
pub struct UploadRetry<'a> {
    pub policy: RetryPolicy,
    pub replay: Replay,
    /// The total timeout of one attempt. The retries of the upload end
    /// [`UPLOAD_RETRY_BUDGET`] after one such timeout.
    pub attempt_timeout: Duration,
    /// The prefix of each stderr line, for example the command name.
    pub log_prefix: &'a str,
    /// The item, for example a source map file, when one command uploads many.
    pub subject: Option<&'a str>,
}

/// Run `send` until it succeeds, fails permanently, or the attempts or the
/// time of the upload run out.
///
/// `send` gets the time that the attempt can use. Prints one stderr line for
/// each retry, one line that names the successful attempt after a retry, and
/// one line when a transient failure gets no retry. Nothing goes to stdout.
pub fn retry_upload<T, E>(
    retry: &UploadRetry<'_>,
    mut send: impl FnMut(Duration) -> Result<T, AttemptFailure<E>>,
) -> Result<T, E> {
    let UploadRetry {
        policy,
        replay,
        attempt_timeout,
        log_prefix,
        subject,
    } = *retry;
    let subject = subject.map_or_else(String::new, |name| format!("{name}: "));
    let max = policy.max_attempts.max(1);
    let deadline = Instant::now() + attempt_timeout + UPLOAD_RETRY_BUDGET;
    let mut attempt = 1;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let (reason, delivery, retry_after, error) = match send(remaining.min(attempt_timeout)) {
            Ok(value) => {
                if attempt > 1 {
                    eprintln!("{log_prefix}: {subject}upload succeeded on attempt {attempt}/{max}");
                }
                return Ok(value);
            }
            Err(AttemptFailure::Permanent(error)) => return Err(error),
            Err(AttemptFailure::Transient {
                reason,
                delivery,
                retry_after,
                error,
            }) => (reason, delivery, retry_after, error),
        };
        if attempt >= max {
            if max > 1 {
                eprintln!("{log_prefix}: {subject}all {max} attempts failed");
            }
            return Err(error);
        }
        if replay == Replay::OnlyUnsent && delivery == Delivery::Unknown {
            eprintln!(
                "{log_prefix}: {subject}attempt {attempt}/{max} failed ({reason}); no retry, because the server may have received the upload"
            );
            return Err(error);
        }
        let delay = policy.upload_delay(attempt, retry_after.as_deref(), SystemTime::now());
        let left = deadline.saturating_duration_since(Instant::now());
        if delay.saturating_add(MIN_ATTEMPT_TIME) > left {
            eprintln!(
                "{log_prefix}: {subject}attempt {attempt}/{max} failed ({reason}); no retry, because the retry time of the upload is used up"
            );
            return Err(error);
        }
        eprintln!(
            "{log_prefix}: {}: {subject}attempt {attempt}/{max} failed ({reason}); retrying in {}",
            "warning".yellow().bold(),
            format_delay(delay),
        );
        std::thread::sleep(delay);
        attempt += 1;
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
    use std::cell::{Cell, RefCell};

    use super::*;

    const NO_DELAY: RetryPolicy = RetryPolicy {
        max_attempts: 3,
        first_delay: Duration::ZERO,
    };

    fn settings(policy: RetryPolicy, replay: Replay) -> UploadRetry<'static> {
        UploadRetry {
            policy,
            replay,
            attempt_timeout: Duration::from_secs(30),
            log_prefix: "test",
            subject: None,
        }
    }

    fn transient(delivery: Delivery) -> AttemptFailure<&'static str> {
        AttemptFailure::Transient {
            reason: "HTTP 503".to_owned(),
            delivery,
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
        assert_eq!(RetryPolicy::from_values(Some(" 1 "), None).max_attempts, 3);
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
        let result = retry_upload(&settings(NO_DELAY, Replay::Safe), |_| {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(transient(Delivery::Unknown))
            } else {
                Ok("stored")
            }
        });
        assert_eq!((result, calls.get()), (Ok("stored"), 3));

        calls.set(0);
        let result: Result<(), _> = retry_upload(&settings(NO_DELAY, Replay::Safe), |_| {
            calls.set(calls.get() + 1);
            Err(AttemptFailure::Permanent("validation"))
        });
        assert_eq!((result, calls.get()), (Err("validation"), 1));

        calls.set(0);
        let result: Result<(), _> = retry_upload(&settings(NO_DELAY, Replay::Safe), |_| {
            calls.set(calls.get() + 1);
            Err(transient(Delivery::NotSent))
        });
        assert_eq!((result, calls.get()), (Err("transient"), 3));
    }

    #[test]
    fn only_unsent_replay_retries_a_request_that_did_not_reach_the_server() {
        let calls = Cell::new(0);
        let result: Result<(), _> = retry_upload(&settings(NO_DELAY, Replay::OnlyUnsent), |_| {
            calls.set(calls.get() + 1);
            Err(transient(Delivery::Unknown))
        });
        assert_eq!((result, calls.get()), (Err("transient"), 1));

        calls.set(0);
        let result: Result<(), _> = retry_upload(&settings(NO_DELAY, Replay::OnlyUnsent), |_| {
            calls.set(calls.get() + 1);
            Err(transient(Delivery::NotSent))
        });
        assert_eq!((result, calls.get()), (Err("transient"), 3));
    }

    #[test]
    fn retry_upload_keeps_every_attempt_inside_one_deadline() {
        let budgets = RefCell::new(Vec::new());
        let retry = UploadRetry {
            attempt_timeout: Duration::from_millis(1500),
            ..settings(NO_DELAY, Replay::Safe)
        };
        let result: Result<(), _> = retry_upload(&retry, |budget| {
            budgets.borrow_mut().push(budget);
            Err(transient(Delivery::NotSent))
        });
        assert_eq!(result, Err("transient"));
        assert_eq!(budgets.borrow().len(), 3);
        assert!(
            budgets
                .borrow()
                .iter()
                .all(|budget| *budget <= Duration::from_millis(1500))
        );

        let long_wait = RetryPolicy {
            max_attempts: 3,
            first_delay: Duration::from_secs(RETRY_MAX_WAIT_SECONDS),
        };
        let calls = Cell::new(0);
        let started = Instant::now();
        let result: Result<(), _> = retry_upload(&settings(long_wait, Replay::Safe), |_| {
            calls.set(calls.get() + 1);
            Err(transient(Delivery::NotSent))
        });
        assert_eq!((result, calls.get()), (Err("transient"), 1));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn transport_errors_map_to_a_delivery_state() {
        let io = |kind| ureq::Error::Io(std::io::Error::from(kind));
        assert_eq!(
            transport_error_delivery(&ureq::Error::HostNotFound),
            Some(Delivery::NotSent)
        );
        assert_eq!(
            transport_error_delivery(&io(ErrorKind::ConnectionRefused)),
            Some(Delivery::NotSent)
        );
        assert_eq!(
            transport_error_delivery(&ureq::Error::Timeout(ureq::Timeout::Connect)),
            Some(Delivery::NotSent)
        );
        assert_eq!(
            transport_error_delivery(&io(ErrorKind::ConnectionReset)),
            Some(Delivery::Unknown)
        );
        assert_eq!(
            transport_error_delivery(&ureq::Error::Timeout(ureq::Timeout::RecvResponse)),
            Some(Delivery::Unknown)
        );
        // rustls reports an untrusted certificate as `InvalidData`.
        assert_eq!(transport_error_delivery(&io(ErrorKind::InvalidData)), None);
        assert_eq!(transport_error_delivery(&ureq::Error::Tls("bad")), None);
        assert_eq!(
            transport_error_delivery(&ureq::Error::BadUri("x".to_owned())),
            None
        );
    }

    #[test]
    fn proxy_failures_retry_only_transient_proxy_statuses() {
        let proxy = |reason: &str| ureq::Error::ConnectProxyFailed(reason.to_owned());
        assert_eq!(
            transport_error_delivery(&proxy("proxy server responded 503/Service Unavailable")),
            Some(Delivery::NotSent)
        );
        assert_eq!(
            transport_error_delivery(&proxy("proxy server did not respond")),
            Some(Delivery::NotSent)
        );
        assert_eq!(
            transport_error_delivery(&proxy(
                "proxy server responded 407/Proxy Authentication Required"
            )),
            None
        );
    }

    #[test]
    fn statuses_and_body_errors_map_to_a_delivery_state() {
        assert_eq!(status_delivery(429), Some(Delivery::NotSent));
        assert_eq!(status_delivery(503), Some(Delivery::NotSent));
        assert_eq!(status_delivery(502), Some(Delivery::Unknown));
        assert_eq!(status_delivery(504), Some(Delivery::Unknown));
        for status in [400, 401, 403, 404, 413, 422, 500, 501] {
            assert_eq!(status_delivery(status), None, "status={status}");
        }
        let cut = ureq::Error::Io(std::io::Error::new(
            ErrorKind::UnexpectedEof,
            "Peer disconnected",
        ));
        assert_eq!(body_error_delivery(&cut), Some(Delivery::Unknown));
        let json = serde_json::from_str::<u8>("x").unwrap_err();
        assert_eq!(body_error_delivery(&ureq::Error::Json(json)), None);
    }
}
