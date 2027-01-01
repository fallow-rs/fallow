//! Error responses and retry delays for the cloud API.

use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::http::{RETRY_MAX_WAIT_SECONDS, ResponseBodyReader};

/// Candidate project suggested by Fallow Cloud on an `unknown_project` error.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ErrorCandidate {
    /// Exact repository name to pass to `--repo`.
    pub repo: String,
    /// ISO-8601 timestamp of the newest runtime payload for this project, if known.
    #[serde(default)]
    pub last_received_at: Option<String>,
}

/// Structured error payload returned by Fallow Cloud on non-2xx responses.
#[derive(Debug, Deserialize, Default)]
pub struct ErrorEnvelope {
    /// Machine-readable code (e.g. `unknown_project`, `rate_limit_exceeded`, `payload_too_large`).
    #[serde(default)]
    pub code: Option<String>,
    /// Legacy machine-readable code for backwards compatibility (e.g. `repo_not_found`).
    #[serde(default)]
    pub legacy_code: Option<String>,
    /// Human-readable message from the backend.
    #[serde(default)]
    pub message: Option<String>,
    /// Known project candidates returned on `unknown_project` errors.
    #[serde(default, deserialize_with = "deserialize_error_candidates")]
    pub candidates: Vec<ErrorCandidate>,
}

/// Parse `candidates` tolerantly so unrelated error responses with a
/// non-project `candidates` shape (for example an array of strings) still
/// expose their `code` and `message`.
fn deserialize_error_candidates<'de, D>(deserializer: D) -> Result<Vec<ErrorCandidate>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let Some(items) = value.as_array() else {
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(|item| ErrorCandidate::deserialize(item).ok())
        .collect())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireErrorEnvelope {
    Wrapped { error: ErrorEnvelope },
    Flat(ErrorEnvelope),
}

/// Result of parsing a fallow-cloud error body.
#[derive(Debug)]
pub enum ParsedErrorEnvelope {
    Parsed(ErrorEnvelope),
    Malformed { body: String, error: String },
    Missing,
}

impl ParsedErrorEnvelope {
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Parsed(envelope) => envelope
                .code
                .as_deref()
                .filter(|code| !code.trim().is_empty())
                .or_else(|| {
                    envelope
                        .legacy_code
                        .as_deref()
                        .filter(|code| !code.trim().is_empty())
                }),
            Self::Malformed { .. } | Self::Missing => None,
        }
    }

    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Parsed(envelope) => envelope.message.as_deref(),
            Self::Malformed { .. } | Self::Missing => None,
        }
    }

    pub fn candidates(&self) -> &[ErrorCandidate] {
        match self {
            Self::Parsed(envelope) => &envelope.candidates,
            Self::Malformed { .. } | Self::Missing => &[],
        }
    }

    fn raw_body(&self) -> Option<&str> {
        match self {
            Self::Malformed { body, .. } if !body.trim().is_empty() => Some(body),
            Self::Parsed(_) | Self::Malformed { .. } | Self::Missing => None,
        }
    }

    fn parse_failure(&self) -> Option<&str> {
        match self {
            Self::Malformed { error, .. } => Some(error),
            Self::Parsed(_) | Self::Missing => None,
        }
    }
}

pub fn parse_error_envelope(body: &str) -> ParsedErrorEnvelope {
    if body.trim().is_empty() {
        return ParsedErrorEnvelope::Missing;
    }
    match serde_json::from_str::<WireErrorEnvelope>(body) {
        Ok(WireErrorEnvelope::Wrapped { error } | WireErrorEnvelope::Flat(error)) => {
            ParsedErrorEnvelope::Parsed(error)
        }
        Err(error) => ParsedErrorEnvelope::Malformed {
            body: body.to_owned(),
            error: error.to_string(),
        },
    }
}

pub fn response_message_suffix(body: &str, envelope: &ParsedErrorEnvelope) -> String {
    if let Some(message) = envelope.message()
        && !message.trim().is_empty()
    {
        return format!(": {}", message.trim());
    }
    let raw = envelope.raw_body().unwrap_or(body);
    if !raw.trim().is_empty() {
        let parse_detail = envelope.parse_failure().map_or_else(String::new, |err| {
            format!(" (malformed error envelope: {err})")
        });
        return format!(": {}{parse_detail}", raw.trim());
    }
    String::new()
}

pub fn retry_after_delay(raw: Option<&str>, now: SystemTime) -> Option<Duration> {
    let value = raw?.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(clamp_retry_delay(Duration::from_secs(seconds)));
    }
    let date = httpdate::parse_http_date(value).ok()?;
    let delay = date
        .duration_since(now)
        .unwrap_or_else(|_| Duration::from_secs(0));
    Some(clamp_retry_delay(delay))
}

pub fn retry_delay_for_status(
    status: u16,
    retry_after: Option<&str>,
    attempt: u8,
    now: SystemTime,
) -> Duration {
    if status == 429
        && let Some(delay) = retry_after_delay(retry_after, now)
    {
        return delay;
    }
    let millis = 100_u64.saturating_mul(u64::from(attempt.max(1)));
    Duration::from_millis(millis)
}

fn clamp_retry_delay(delay: Duration) -> Duration {
    delay.min(Duration::from_secs(RETRY_MAX_WAIT_SECONDS))
}

/// Backend error code for a stored license JWT the cloud considers too far
/// past expiry to refresh. `fallow license refresh` retries such a response
/// with a full-access API key before giving up.
pub const TOKEN_STALE_CODE: &str = "token_stale";

/// The recovery path for `fallow license refresh` when the stored license JWT
/// cannot be exchanged for a fresh one. Declared as a macro so it can be
/// `concat!`-ed into the `&'static str` hints below and still be referenced as
/// a plain value through [`LICENSE_API_KEY_RECOVERY`].
macro_rules! license_api_key_recovery {
    () => {
        "set FALLOW_API_KEY to a full-access key and run `fallow license refresh` again (generate one at https://fallow.cloud/settings#api-keys)"
    };
}

/// Instructions for recovering a license with a full-access API key.
pub const LICENSE_API_KEY_RECOVERY: &str = license_api_key_recovery!();

/// Map a backend error-code + operation pair to an actionable user-facing
/// hint. Returns `None` for unknown codes; callers fall back to the generic
/// "HTTP N: body" shape produced by [`http_status_message`].
pub fn actionable_error_hint(operation: &str, code: &str) -> Option<&'static str> {
    match (operation, code) {
        ("refresh", "token_stale") => Some(concat!(
            "your stored license is too stale to refresh: ",
            license_api_key_recovery!()
        )),
        ("refresh", "invalid_token") => Some(
            "your stored license token is missing required claims. Reactivate with: fallow license activate --trial --email <addr>",
        ),
        ("refresh" | "trial", "unauthorized") => Some(
            "authentication failed. Reactivate with: fallow license activate --trial --email <addr>",
        ),
        ("upload-inventory", "unauthorized") => Some(
            "authentication failed. Generate an API key at https://fallow.cloud/settings#api-keys and set FALLOW_API_KEY on the runner. Note: this key is separate from the license JWT; `fallow license activate --trial` will not fix this error.",
        ),
        ("trial", "rate_limit_exceeded") => Some(
            "trial creation is rate-limited to 5 per hour per IP. Wait an hour or retry from a different network (in CI, start the trial locally and set FALLOW_LICENSE on the runner).",
        ),
        ("upload-inventory", "payload_too_large") => Some(
            "inventory exceeds the 200,000-function server limit. Scope the walk with --include-paths or --exclude-paths, or open an issue if this is a legitimately large repo.",
        ),
        ("upload-inventory", "request_too_large") => Some(
            "the inventory request body exceeds the size limit of the server. Scope the walk with --include-paths or --exclude-paths.",
        ),
        ("upload-static-findings" | "upload-test-intelligence", "unauthorized") => Some(
            "authentication failed. Generate a live API key at https://fallow.cloud/settings#api-keys and set FALLOW_API_KEY on the runner. Note: a publishable ingest key (fallow_pub_k1_) is not accepted here, and `fallow license activate --trial` will not fix this error.",
        ),
        ("upload-static-findings", "payload_too_large") => Some(
            "static findings exceed the 200,000-finding server limit. Scope the analysis with your fallow ignore rules, or open an issue if this is a legitimately large repo.",
        ),
        ("upload-test-intelligence", "payload_too_large") => Some(
            "test intelligence payload exceeds the server limit (20,000 test files, 200,000 reach edges, or 2 MiB JSON).",
        ),
        _ => None,
    }
}

/// A non-2xx fallow-cloud response, split into the machine-readable backend
/// code and the user-facing message rendered from it.
///
/// The body can only be read once, so callers that need to branch on the code
/// (for example the license-refresh credential fallback) take both halves from
/// a single [`http_status_failure`] call.
#[derive(Debug)]
pub struct HttpFailure {
    /// Backend `code` from the error envelope, when the body carried one.
    pub code: Option<String>,
    /// User-facing message, identical to what [`http_status_message`] renders.
    pub message: String,
}

/// Read a non-2xx response into its backend code plus a user-facing message.
///
/// Tries to parse the body as an [`ErrorEnvelope`]. When the envelope has a
/// known `code` for the given `operation`, the mapped hint is returned with
/// the HTTP status and code appended. Otherwise the backend's `message`
/// (or raw body) is appended to a generic "HTTP N" line.
pub fn http_status_failure(response: &mut impl ResponseBodyReader, operation: &str) -> HttpFailure {
    let status = response.status();
    let body = response.read_to_string().unwrap_or_default();
    let envelope = parse_error_envelope(&body);
    let code = envelope.code().map(str::to_owned);
    let hint = code
        .as_deref()
        .and_then(|code| actionable_error_hint(operation, code).map(|hint| (hint, code)));
    let message = match hint {
        Some((hint, code)) => format!("{hint} (HTTP {status}, code {code})"),
        None => {
            let body_suffix = response_message_suffix(&body, &envelope);
            format!("{operation} request failed with HTTP {status}{body_suffix}")
        }
    };
    HttpFailure { code, message }
}

/// Format a non-2xx response into a user-facing error string.
///
/// Thin wrapper over [`http_status_failure`] for callers that do not branch on
/// the backend code.
pub fn http_status_message(response: &mut impl ResponseBodyReader, operation: &str) -> String {
    http_status_failure(response, operation).message
}
