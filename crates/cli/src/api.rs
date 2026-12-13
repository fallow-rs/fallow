//! Shared HTTP layer for fallow-cloud backend calls.
//!
//! Provides a common `ureq::Agent` builder, URL resolution (respecting the
//! `FALLOW_API_URL` env override), typed error-envelope parsing, and an
//! actionable-hint mapper for backend error codes. Consumed by:
//!
//! - `license/`: trial activation, license refresh (5s connect, 10s total).
//! - `coverage/upload_inventory`: static inventory POST (5s connect, 30s total).
//!
//! The trait [`ResponseBodyReader`] decouples the status/body accessors from
//! `ureq::Response` so error-path code can be unit-tested with a lightweight
//! stub.

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use ureq::config::RedirectAuthHeaders;
use ureq::tls::{PemItem, RootCerts, TlsConfig};

/// Default Fallow Cloud API base URL.
pub const DEFAULT_API_URL: &str = "https://api.fallow.cloud";

pub use crate::exit_codes::NETWORK_EXIT_CODE;

/// Environment variable pointing at a PEM trust bundle for Fallow Cloud calls.
pub const CA_BUNDLE_ENV: &str = "FALLOW_CA_BUNDLE";

/// Maximum Retry-After sleep accepted from the server.
pub const RETRY_MAX_WAIT_SECONDS: u64 = 60;

/// Default connect timeout (seconds).
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;
/// Default total request timeout (seconds).
const DEFAULT_TOTAL_TIMEOUT_SECS: u64 = 10;

/// Construct a `ureq::Agent` with the default timeouts (5s connect, 10s total).
///
/// Suitable for small-body JSON requests (license trial / refresh). For larger
/// payloads (inventory upload), use [`api_agent_with_timeout`].
#[expect(
    dead_code,
    reason = "kept as the infallible compatibility wrapper for out-of-tree users"
)]
pub fn api_agent() -> ureq::Agent {
    api_agent_with_timeout(DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_TOTAL_TIMEOUT_SECS)
}

/// Construct a fallible `ureq::Agent` with the default API timeouts.
pub fn try_api_agent() -> Result<ureq::Agent, ApiClientError> {
    try_api_agent_with_timeout(DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_TOTAL_TIMEOUT_SECS)
}

/// Construct a `ureq::Agent` with custom timeouts.
///
/// Both timeouts are honored: connect applies to the initial TCP handshake,
/// total bounds the full request/response cycle. `http_status_as_error(false)`
/// is set so callers can inspect non-2xx responses via [`http_status_message`]
/// instead of having them surface as transport errors.
pub fn api_agent_with_timeout(connect_timeout_secs: u64, total_timeout_secs: u64) -> ureq::Agent {
    try_api_agent_with_timeout(connect_timeout_secs, total_timeout_secs)
        .unwrap_or_else(|err| panic!("{err}"))
}

/// Construct a fallible `ureq::Agent` with custom timeouts.
///
/// This variant reports invalid `FALLOW_CA_BUNDLE` configuration as a typed
/// setup error so user-facing commands can exit with the network failure code
/// instead of panicking.
pub fn try_api_agent_with_timeout(
    connect_timeout_secs: u64,
    total_timeout_secs: u64,
) -> Result<ureq::Agent, ApiClientError> {
    let tls_config = tls_config_from_env()?;
    Ok(ureq::Agent::config_builder()
        .tls_config(tls_config)
        .timeout_connect(Some(Duration::from_secs(connect_timeout_secs)))
        .timeout_global(Some(Duration::from_secs(total_timeout_secs)))
        .http_status_as_error(false)
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .build()
        .new_agent())
}

/// Turn off redirects for one request.
///
/// The agent follows redirects. On a redirect it drops `Cookie`, and it keeps
/// `Authorization` only for the same host on the same or a more secure
/// scheme. It keeps every other header. Send a credential in `Authorization`.
/// The telemetry request sends the install id in a custom header, so it goes
/// through this function and the id never reaches the host of a redirect
/// target.
pub fn without_redirects<B>(request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
    request.config().max_redirects(0).build()
}

/// Error raised while constructing the shared API client.
#[derive(Debug)]
pub struct ApiClientError {
    message: String,
}

impl ApiClientError {
    fn ca_bundle(path: &str, detail: impl fmt::Display) -> Self {
        Self {
            message: format!("{CA_BUNDLE_ENV}={path}: {detail}"),
        }
    }
}

impl fmt::Display for ApiClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiClientError {}

fn tls_config_from_env() -> Result<TlsConfig, ApiClientError> {
    tls_config_from_path(std::env::var(CA_BUNDLE_ENV).ok().as_deref())
}

/// [`tls_config_from_env`] over an injected value, so bundle parsing and its
/// error reporting are testable without mutating the process environment.
fn tls_config_from_path(raw: Option<&str>) -> Result<TlsConfig, ApiClientError> {
    let builder = TlsConfig::builder().unversioned_rustls_crypto_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ));
    let Some(path) = raw
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(builder.build());
    };
    let bytes = std::fs::read(PathBuf::from(&path)).map_err(|err| {
        ApiClientError::ca_bundle(&path, format!("failed to read PEM bundle: {err}"))
    })?;
    let mut certs = Vec::new();
    for item in ureq::tls::parse_pem(&bytes) {
        if let PemItem::Certificate(cert) = item.map_err(|err| {
            ApiClientError::ca_bundle(&path, format!("failed to parse PEM bundle: {err}"))
        })? {
            certs.push(cert);
        }
    }
    if certs.is_empty() {
        return Err(ApiClientError::ca_bundle(
            &path,
            "PEM bundle did not contain any certificates",
        ));
    }
    Ok(builder
        .root_certs(RootCerts::new_with_certs(&certs))
        .build())
}

/// Resolve an API endpoint path to a full URL.
///
/// Honors `FALLOW_API_URL` for staging/local development. Trailing slashes on
/// the base are trimmed so `/v1/...` paths never double-slash.
pub fn api_url(path: &str) -> String {
    api_url_with_base(std::env::var("FALLOW_API_URL").ok().as_deref(), path)
}

/// [`api_url`] over an injected base, so the override and default precedence is
/// testable without mutating the process environment.
fn api_url_with_base(base: Option<&str>, path: &str) -> String {
    let base = base
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(DEFAULT_API_URL);
    format!("{}{path}", base.trim_end_matches('/'))
}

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
        .filter_map(|item| serde_json::from_value::<ErrorCandidate>(item.clone()).ok())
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

    pub fn raw_body(&self) -> Option<&str> {
        match self {
            Self::Malformed { body, .. } if !body.trim().is_empty() => Some(body),
            Self::Parsed(_) | Self::Malformed { .. } | Self::Missing => None,
        }
    }

    pub fn parse_failure(&self) -> Option<&str> {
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

/// Whether a fallow-cloud response status should be retried by upload clients.
pub const fn should_retry_status(status: u16) -> bool {
    status == 429 || matches!(status, 502..=504)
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

/// See [`license_api_key_recovery`].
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
        ("upload-static-findings", "unauthorized") => Some(
            "authentication failed. Generate a live API key at https://fallow.cloud/settings#api-keys and set FALLOW_API_KEY on the runner. Note: a publishable ingest key (fallow_pub_k1_) is not accepted here, and `fallow license activate --trial` will not fix this error.",
        ),
        ("upload-static-findings", "payload_too_large") => Some(
            "static findings exceed the 200,000-finding server limit. Scope the analysis with your fallow ignore rules, or open an issue if this is a legitimately large repo.",
        ),
        _ => None,
    }
}

/// Content type of a JSON request body.
const JSON_CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// Send a value as a compact JSON request body.
///
/// `ureq`'s own `send_json` serialises with `serde_json::to_vec_pretty`. The
/// indentation makes a large inventory body about a third larger, and that
/// can push it above the request size cap of the API (issue #5453). Use this
/// method for every JSON request body.
pub trait SendCompactJson {
    /// Serialise `value` without whitespace and send it as the request body.
    fn send_compact_json(
        self,
        value: &impl serde::Serialize,
    ) -> Result<http::Response<ureq::Body>, ureq::Error>;
}

impl SendCompactJson for ureq::RequestBuilder<ureq::typestate::WithBody> {
    fn send_compact_json(
        self,
        value: &impl serde::Serialize,
    ) -> Result<http::Response<ureq::Body>, ureq::Error> {
        let body = serde_json::to_vec(value)?;
        // `content_type` appends a header. Keep a caller's own value, as
        // `send_json` does, so the request never carries two of them.
        let has_content_type = self
            .headers_ref()
            .is_some_and(|headers| headers.contains_key(http::header::CONTENT_TYPE));
        let request = if has_content_type {
            self
        } else {
            self.content_type(JSON_CONTENT_TYPE)
        };
        request.send(body)
    }
}

/// Abstraction over an HTTP response's status + body accessors.
///
/// Implemented for `http::Response<ureq::Body>` and exposed as a trait so
/// error-path tests can substitute a lightweight stub without a real network
/// round-trip.
pub trait ResponseBodyReader {
    /// HTTP status code (200, 401, 429, ...).
    fn status(&self) -> u16;
    /// Deserialize the response body as JSON into `T`.
    fn read_json<T: DeserializeOwned>(&mut self) -> Result<T, ureq::Error>;
    /// Read the response body as a UTF-8 string.
    fn read_to_string(&mut self) -> Result<String, ureq::Error>;
}

impl ResponseBodyReader for http::Response<ureq::Body> {
    fn status(&self) -> u16 {
        self.status().as_u16()
    }

    fn read_json<T: DeserializeOwned>(&mut self) -> Result<T, ureq::Error> {
        self.body_mut().read_json::<T>()
    }

    fn read_to_string(&mut self) -> Result<String, ureq::Error> {
        self.body_mut().read_to_string()
    }
}

/// Redact credential-bearing header substrings before surfacing a
/// network-error message to the user.
///
/// `ureq`'s `Display` impl can include the outgoing request's headers on
/// certain failure modes (TLS handshake errors, DNS errors, internal panics).
/// Any `Authorization: Bearer <key>` or `PRIVATE-TOKEN: <token>` we set on the
/// request would then bleed into stderr via `emit_error`, which lands in CI
/// logs. Route every `format!("{err}")` against a ureq error through this
/// helper to mask the secret before it reaches the user.
///
/// Token charset matches the JWT + fallow API-key alphabets
/// (`A-Za-z0-9_.\-=`); the scan stops at the first byte outside that set so
/// punctuation following the secret (e.g. `Bearer abc123.\n`) is preserved.
pub fn sanitize_network_error(detail: &str) -> String {
    let detail = redact_bearer_tokens(detail);
    redact_header_token(&detail, "PRIVATE-TOKEN")
}

fn redact_bearer_tokens(detail: &str) -> String {
    const BEARER: &str = "Bearer ";
    const REDACTED: &str = "Bearer ***";

    let bytes = detail.as_bytes();
    let mut out = String::with_capacity(detail.len());
    let mut cursor = 0;
    while let Some(rel) = detail[cursor..].find(BEARER) {
        let start = cursor + rel;
        out.push_str(&detail[cursor..start]);
        let token_start = start + BEARER.len();
        let mut token_end = token_start;
        while token_end < bytes.len() && is_token_byte(bytes[token_end]) {
            token_end += 1;
        }
        if token_end == token_start {
            out.push_str(BEARER);
            cursor = token_end;
            continue;
        }
        out.push_str(REDACTED);
        cursor = token_end;
    }
    out.push_str(&detail[cursor..]);
    out
}

fn redact_header_token(detail: &str, header_name: &str) -> String {
    let bytes = detail.as_bytes();
    let header = header_name.as_bytes();
    let mut out = String::with_capacity(detail.len());
    let mut cursor = 0;
    while let Some(start) = find_ascii_case_insensitive(bytes, cursor, header) {
        out.push_str(&detail[cursor..start]);
        let mut token_start = start + header.len();
        while token_start < bytes.len() && matches!(bytes[token_start], b' ' | b'\t') {
            token_start += 1;
        }
        if token_start >= bytes.len() || bytes[token_start] != b':' {
            out.push_str(&detail[start..=start]);
            cursor = start + 1;
            continue;
        }
        token_start += 1;
        while token_start < bytes.len() && matches!(bytes[token_start], b' ' | b'\t') {
            token_start += 1;
        }

        let mut token_end = token_start;
        while token_end < bytes.len() && is_token_byte(bytes[token_end]) {
            token_end += 1;
        }
        if token_end == token_start {
            out.push_str(&detail[start..token_start]);
            cursor = token_start;
            continue;
        }
        out.push_str(&detail[start..token_start]);
        out.push_str("***");
        cursor = token_end;
    }
    out.push_str(&detail[cursor..]);
    out
}

fn find_ascii_case_insensitive(haystack: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| {
            window
                .iter()
                .zip(needle)
                .all(|(actual, expected)| actual.eq_ignore_ascii_case(expected))
        })
        .map(|offset| from + offset)
}

const fn is_token_byte(byte: u8) -> bool {
    matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'=')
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

#[cfg(test)]
mod tests {
    use super::*;

    struct StubResponse {
        status: u16,
        body: String,
    }

    impl ResponseBodyReader for StubResponse {
        fn status(&self) -> u16 {
            self.status
        }

        fn read_json<T: DeserializeOwned>(&mut self) -> Result<T, ureq::Error> {
            unreachable!("error-path tests do not read JSON")
        }

        fn read_to_string(&mut self) -> Result<String, ureq::Error> {
            Ok(std::mem::take(&mut self.body))
        }
    }

    #[test]
    fn refresh_token_stale_hint_points_to_the_api_key_route() {
        let mut response = StubResponse {
            status: 401,
            body: r#"{"error":true,"message":"token stale","code":"token_stale"}"#.to_owned(),
        };
        let message = http_status_message(&mut response, "refresh");
        assert!(
            message.contains(LICENSE_API_KEY_RECOVERY),
            "expected the API-key recovery route, got: {message}"
        );
        assert!(
            !message.contains("--trial"),
            "a stale token cannot be recovered through the trial flow, got: {message}"
        );
        assert!(message.contains("token_stale"));
    }

    #[test]
    fn http_status_failure_exposes_the_backend_code_with_the_message() {
        let mut response = StubResponse {
            status: 401,
            body: r#"{"error":true,"code":"token_stale"}"#.to_owned(),
        };
        let failure = http_status_failure(&mut response, "refresh");
        assert_eq!(failure.code.as_deref(), Some(TOKEN_STALE_CODE));
        assert!(failure.message.contains(LICENSE_API_KEY_RECOVERY));
    }

    #[test]
    fn http_status_failure_reports_no_code_when_the_body_carries_none() {
        let mut response = StubResponse {
            status: 500,
            body: "upstream exploded".to_owned(),
        };
        let failure = http_status_failure(&mut response, "refresh");
        assert!(failure.code.is_none());
        assert!(failure.message.contains("HTTP 500"));
    }

    #[test]
    fn refresh_invalid_token_hint_points_to_reactivation() {
        let mut response = StubResponse {
            status: 401,
            body: r#"{"error":true,"code":"invalid_token"}"#.to_owned(),
        };
        let message = http_status_message(&mut response, "refresh");
        assert!(message.contains("missing required claims"));
        assert!(message.contains("invalid_token"));
    }

    #[test]
    fn upload_inventory_unauthorized_points_to_api_keys_not_trial() {
        let mut response = StubResponse {
            status: 401,
            body: r#"{"error":true,"code":"unauthorized"}"#.to_owned(),
        };
        let message = http_status_message(&mut response, "upload-inventory");
        assert!(
            message.contains("https://fallow.cloud/settings#api-keys"),
            "expected api-keys URL, got: {message}"
        );
        assert!(
            message.contains("FALLOW_API_KEY"),
            "expected FALLOW_API_KEY mention, got: {message}"
        );
        assert!(
            message.contains("will not fix"),
            "expected explicit 'will not fix this error' disqualifier so users do not retry via --trial; got: {message}"
        );
    }

    #[test]
    fn trial_rate_limit_hint_mentions_five_per_hour() {
        let mut response = StubResponse {
            status: 429,
            body: r#"{"error":true,"code":"rate_limit_exceeded"}"#.to_owned(),
        };
        let message = http_status_message(&mut response, "trial");
        assert!(message.contains("5 per hour per IP"));
        assert!(message.contains("FALLOW_LICENSE"));
    }

    #[test]
    fn unknown_code_falls_back_to_backend_message_when_present() {
        let mut response = StubResponse {
            status: 500,
            body: r#"{"error":true,"code":"checkout_error","message":"stripe returned no session url"}"#
                .to_owned(),
        };
        let message = http_status_message(&mut response, "refresh");
        assert!(message.starts_with("refresh request failed with HTTP 500"));
        assert!(
            message.ends_with(": stripe returned no session url"),
            "expected backend message on fallback, got: {message}"
        );
    }

    #[test]
    fn unknown_code_without_message_falls_back_to_raw_body() {
        let mut response = StubResponse {
            status: 500,
            body: r#"{"error":true,"code":"checkout_error"}"#.to_owned(),
        };
        let message = http_status_message(&mut response, "refresh");
        assert!(message.starts_with("refresh request failed with HTTP 500"));
        assert!(message.contains("checkout_error"));
    }

    #[test]
    fn empty_body_still_produces_minimal_message() {
        let mut response = StubResponse {
            status: 502,
            body: String::new(),
        };
        let message = http_status_message(&mut response, "trial");
        assert_eq!(message, "trial request failed with HTTP 502");
    }

    #[test]
    fn malformed_error_envelope_preserves_raw_body_and_parse_failure() {
        let mut response = StubResponse {
            status: 500,
            body: "upstream timeout".to_owned(),
        };
        let message = http_status_message(&mut response, "refresh");
        assert!(message.contains("upstream timeout"));
        assert!(message.contains("malformed error envelope"));
    }

    #[test]
    fn retry_status_is_narrowed_to_429_and_gateway_failures() {
        assert!(should_retry_status(429));
        assert!(should_retry_status(502));
        assert!(should_retry_status(503));
        assert!(should_retry_status(504));
        assert!(!should_retry_status(500));
        assert!(!should_retry_status(501));
    }

    #[test]
    fn retry_after_delta_and_http_date_are_capped() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        assert_eq!(
            retry_after_delay(Some("120"), now),
            Some(Duration::from_secs(RETRY_MAX_WAIT_SECONDS))
        );
        let date = httpdate::fmt_http_date(now + Duration::from_mins(2));
        assert_eq!(
            retry_after_delay(Some(&date), now),
            Some(Duration::from_secs(RETRY_MAX_WAIT_SECONDS))
        );
    }

    #[test]
    fn retry_delay_ignores_retry_after_for_5xx() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        assert_eq!(
            retry_delay_for_status(503, Some("60"), 2, now),
            Duration::from_millis(200)
        );
    }

    #[test]
    fn ca_bundle_read_errors_are_reported_as_client_setup_errors() {
        let err = tls_config_from_path(Some("/definitely/missing/fallow-ca.pem"))
            .expect_err("missing bundle should fail");
        let message = err.to_string();
        assert!(message.contains(CA_BUNDLE_ENV));
        assert!(message.contains("failed to read PEM bundle"));
    }

    #[test]
    fn sanitize_network_error_redacts_multiple_bearer_tokens() {
        let input = "first attempt: Bearer aaa.bbb retried as Bearer ccc.ddd";
        let output = sanitize_network_error(input);
        assert_eq!(output, "first attempt: Bearer *** retried as Bearer ***");
    }

    #[test]
    fn sanitize_network_error_redacts_gitlab_private_token_header() {
        let input = "GitLab request failed: PRIVATE-TOKEN: glpat-secret_token-123\nretry failed";
        let output = sanitize_network_error(input);
        assert_eq!(
            output,
            "GitLab request failed: PRIVATE-TOKEN: ***\nretry failed"
        );
        assert!(!output.contains("glpat-secret"));
    }

    #[test]
    fn sanitize_network_error_redacts_private_token_header_case_insensitively() {
        let input = "request headers: Private-Token:\tglpat.SECRET_123";
        let output = sanitize_network_error(input);
        assert_eq!(output, "request headers: Private-Token:\t***");
    }

    #[test]
    fn sanitize_network_error_passes_through_when_no_bearer() {
        let input = "connection refused (dns lookup failed for api.fallow.cloud)";
        let output = sanitize_network_error(input);
        assert_eq!(output, input);
    }

    #[test]
    fn sanitize_network_error_preserves_trailing_punctuation_after_token() {
        let input = "Bearer fallow_live_xyz, retry next.";
        let output = sanitize_network_error(input);
        assert_eq!(output, "Bearer ***, retry next.");
    }

    #[test]
    fn sanitize_network_error_preserves_literal_bearer_when_no_token_follows() {
        let input = "Bearer @other";
        let output = sanitize_network_error(input);
        assert_eq!(output, input);
    }

    #[test]
    fn sanitize_network_error_preserves_private_token_when_no_token_follows() {
        let input = "PRIVATE-TOKEN: @not-a-token";
        let output = sanitize_network_error(input);
        assert_eq!(output, input);
    }

    #[test]
    fn token_leak_authenticated_ureq_paths_stay_sanitized() {
        const CLOUD_CLIENT: &str = include_str!("coverage/cloud_client.rs");
        const CLOUD_TRANSPORT: &str = include_str!("coverage/cloud_transport.rs");
        const UPLOAD_COMMON: &str = include_str!("coverage/upload_common.rs");
        const UPLOAD_INVENTORY: &str = include_str!("coverage/upload_inventory/mod.rs");
        const UPLOAD_SOURCE_MAPS: &str = include_str!("coverage/upload_source_maps.rs");
        const UPLOAD_STATIC_FINDINGS: &str = include_str!("coverage/upload_static_findings.rs");
        const LICENSE: &str = include_str!("license/mod.rs");
        const CI: &str = include_str!("ci.rs");

        assert_eq!(
            count_occurrences(CLOUD_CLIENT, ".header(\"Authorization\""),
            0,
            "cloud reads must authenticate through coverage/cloud_transport.rs"
        );
        assert_eq!(
            count_occurrences(CLOUD_TRANSPORT, ".header(\"Authorization\""),
            2,
            "update this guard when cloud read auth paths change"
        );
        assert_contains(
            CLOUD_TRANSPORT,
            "sanitize_network_error(&err.to_string())",
            "cloud read transport errors must be sanitized",
        );

        assert_eq!(
            count_occurrences(UPLOAD_INVENTORY, ".header(\"Authorization\""),
            1,
            "update this guard when inventory upload auth paths change"
        );
        assert_eq!(
            count_occurrences(UPLOAD_STATIC_FINDINGS, ".header(\"Authorization\""),
            1,
            "update this guard when static-findings upload auth paths change"
        );
        assert_contains(
            UPLOAD_COMMON,
            "let message = sanitize_network_error(&format!(\"network error: {err}\"));\n            let error = UploadError::Network(message.clone());",
            "inventory and static-findings upload transport errors must be sanitized",
        );

        assert_eq!(
            count_occurrences(UPLOAD_SOURCE_MAPS, ".header(\"Authorization\""),
            1,
            "update this guard when source-map upload auth paths change"
        );
        assert_contains(
            UPLOAD_SOURCE_MAPS,
            "let message = sanitize_network_error(&format!(\"network error: {err}\"));",
            "source-map upload transport errors must be sanitized",
        );

        assert_eq!(
            count_occurrences(LICENSE, ".header(\"Authorization\""),
            1,
            "update this guard when license refresh auth paths change"
        );
        assert_contains(
            LICENSE,
            "sanitize_network_error(&format!(\"failed to refresh the current license: {err}\"))",
            "license refresh transport errors must be sanitized",
        );

        assert_eq!(
            count_occurrences(CI, ".header(\"Authorization\""),
            7,
            "update this guard when GitHub or GitLab CI auth paths change"
        );
        assert_eq!(
            count_occurrences(CI, ".header(\"PRIVATE-TOKEN\""),
            0,
            "a custom token header survives a redirect; send it as Authorization"
        );
        assert_contains(
            CI,
            "return Err(sanitize_network_error(&format!(",
            "CI reconciliation retry wrapper must sanitize transport errors",
        );
    }

    #[test]
    fn token_leak_credential_debug_impls_stay_redacted() {
        const ANALYZE: &str = include_str!("coverage/analyze.rs");
        const CLOUD_CLIENT: &str = include_str!("coverage/cloud_client.rs");
        const CLOUD_TRANSPORT: &str = include_str!("coverage/cloud_transport.rs");
        const CLOUD_READS: &str = include_str!("coverage/cloud_reads.rs");
        const UPLOAD_INVENTORY: &str = include_str!("coverage/upload_inventory/mod.rs");
        const LICENSE: &str = include_str!("license/mod.rs");

        assert_manual_debug_mask(CLOUD_TRANSPORT, "CloudAuth", r#".field("api_key", &"***")"#);
        assert_manual_debug_mask(
            CLOUD_READS,
            "ReviewPacketArgs",
            r#".field("api_key", &self.api_key.as_ref().map(|_| "***"))"#,
        );
        assert_manual_debug_mask(
            CLOUD_READS,
            "DeploymentChangesArgs",
            r#".field("api_key", &self.api_key.as_ref().map(|_| "***"))"#,
        );
        assert_manual_debug_mask(
            ANALYZE,
            "AnalyzeArgs",
            r#".field("api_key", &self.api_key.as_ref().map(|_| "***"))"#,
        );
        assert_manual_debug_mask(CLOUD_CLIENT, "CloudRequest", r#".field("api_key", &"***")"#);
        assert_manual_debug_mask(
            UPLOAD_INVENTORY,
            "UploadInventoryArgs",
            r#".field("api_key", &self.api_key.as_ref().map(|_| "***"))"#,
        );
        assert_manual_debug_mask(
            LICENSE,
            "ActivateArgs",
            r#".field("raw_jwt", &self.raw_jwt.as_ref().map(|_| "***"))"#,
        );
        assert_manual_debug_mask(
            LICENSE,
            "RefreshArgs",
            r#".field("api_key", &self.api_key.as_ref().map(|_| "***"))"#,
        );
    }

    fn count_occurrences(haystack: &str, needle: &str) -> usize {
        haystack.match_indices(needle).count()
    }

    fn assert_contains(source: &str, needle: &str, message: &str) {
        assert!(
            source.contains(needle),
            "{message}; expected source to contain `{needle}`"
        );
    }

    fn assert_manual_debug_mask(source: &str, type_name: &str, mask_snippet: &str) {
        assert!(
            source.contains(&format!("impl fmt::Debug for {type_name}"))
                || source.contains(&format!("impl std::fmt::Debug for {type_name}")),
            "{type_name} must keep a manual Debug impl"
        );
        assert_contains(
            source,
            mask_snippet,
            &format!("{type_name} Debug impl must mask credential fields"),
        );
    }

    #[test]
    fn api_url_respects_env_override_and_default() {
        assert_eq!(
            api_url_with_base(None, "/v1/coverage/repo/inventory"),
            "https://api.fallow.cloud/v1/coverage/repo/inventory",
        );
        assert_eq!(
            api_url_with_base(Some("   "), "/v1/coverage/repo/inventory"),
            "https://api.fallow.cloud/v1/coverage/repo/inventory",
        );
        assert_eq!(
            api_url_with_base(Some("http://127.0.0.1:3000/"), "/v1/coverage/a/inventory"),
            "http://127.0.0.1:3000/v1/coverage/a/inventory",
        );
    }

    /// Serve one request on a local port and send its header block to the
    /// returned channel. The reply is the given raw response.
    fn serve_one(reply: String) -> (u16, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead as _, BufReader, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local server");
        let port = listener.local_addr().expect("local address").port();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut head = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                head.push_str(&line);
                line.clear();
            }
            // Read the request body before the reply. A socket that closes
            // with unread data sends a reset on Windows, and the client then
            // fails with ConnectionReset instead of reading the reply.
            let body_len = head
                .lines()
                .find_map(|header| {
                    let (name, value) = header.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let mut body = vec![0; body_len];
            let _ = std::io::Read::read_exact(&mut reader, &mut body);
            let _ = sender.send(head.to_ascii_lowercase());
            let mut stream = stream;
            let _ = write!(stream, "{reply}");
        });
        (port, receiver)
    }

    const EMPTY_OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    fn redirect_to(host: &str, port: u16) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{host}:{port}/next\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    fn header_block(receiver: &std::sync::mpsc::Receiver<String>) -> String {
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("the request reached the server")
    }

    /// `ureq`'s `send_json` sends indented JSON. On a large repository the
    /// indentation pushed the inventory upload above the request size cap of the
    /// API (#5453). `crate::api::SendCompactJson` sends compact JSON.
    #[test]
    fn http_json_bodies_use_compact_serialisation() {
        // Both `ureq` entry points that serialise with `to_vec_pretty`. A bare
        // token also matches a spaced, split or fully qualified call.
        let forbidden = [concat!("send_", "json"), concat!("SendBody::", "from_json")];
        let offenders: Vec<String> = crate::architecture_boundaries::rust_sources_under(["crates"])
            .into_iter()
            .filter(|source_path| {
                let source =
                    crate::architecture_boundaries::read_source_without_line_comments(source_path)
                        .unwrap_or_else(|error| panic!("read {source_path}: {error}"));
                forbidden.iter().any(|needle| {
                    source.match_indices(needle).any(|(index, _)| {
                        !source[index + needle.len()..]
                            .starts_with(|next: char| next.is_alphanumeric() || next == '_')
                            && !source[..index].ends_with(|previous: char| {
                                previous.is_alphanumeric() || previous == '_'
                            })
                    })
                })
            })
            .collect();
        assert!(
            offenders.is_empty(),
            "send JSON request bodies with crate::api::SendCompactJson, not {forbidden:?}: {offenders:?}"
        );
    }

    fn content_type_lines(head: &str) -> Vec<&str> {
        head.lines()
            .filter(|line| line.starts_with("content-type:"))
            .collect()
    }

    #[test]
    fn send_compact_json_sets_one_json_content_type() {
        let (port, receiver) = serve_one(EMPTY_OK.to_owned());
        let agent = try_api_agent().expect("agent");
        agent
            .post(&format!("http://127.0.0.1:{port}/"))
            .send_compact_json(&serde_json::json!({ "a": 1 }))
            .expect("request succeeds");
        let head = header_block(&receiver);
        assert_eq!(
            content_type_lines(&head),
            ["content-type: application/json; charset=utf-8"]
        );
    }

    #[test]
    fn send_compact_json_keeps_a_content_type_of_the_caller() {
        let (port, receiver) = serve_one(EMPTY_OK.to_owned());
        let agent = try_api_agent().expect("agent");
        agent
            .post(&format!("http://127.0.0.1:{port}/"))
            .header("Content-Type", "application/json")
            .send_compact_json(&serde_json::json!({ "a": 1 }))
            .expect("request succeeds");
        let head = header_block(&receiver);
        assert_eq!(
            content_type_lines(&head),
            ["content-type: application/json"]
        );
    }

    #[test]
    fn api_agent_drops_the_authorization_on_a_redirect_to_another_host() {
        let (other_port, other_host) = serve_one(EMPTY_OK.to_owned());
        let (port, first_host) = serve_one(redirect_to("localhost", other_port));

        let response = try_api_agent()
            .expect("agent")
            .get(&format!("http://127.0.0.1:{port}/start"))
            .header("Authorization", "Bearer abc123")
            .call()
            .expect("the redirect target");

        assert_eq!(response.status().as_u16(), 200);
        assert!(header_block(&first_host).contains("authorization: bearer abc123"));
        assert!(!header_block(&other_host).contains("abc123"));
    }

    #[test]
    fn api_agent_keeps_the_authorization_on_a_same_host_redirect() {
        let (other_port, other_host) = serve_one(EMPTY_OK.to_owned());
        let (port, _first_host) = serve_one(redirect_to("127.0.0.1", other_port));

        let response = try_api_agent()
            .expect("agent")
            .get(&format!("http://127.0.0.1:{port}/start"))
            .header("Authorization", "Bearer abc123")
            .call()
            .expect("the redirect target");

        assert_eq!(response.status().as_u16(), 200);
        assert!(header_block(&other_host).contains("authorization: bearer abc123"));
    }

    #[test]
    fn without_redirects_keeps_a_custom_header_on_the_first_host() {
        let (other_port, other_host) = serve_one(EMPTY_OK.to_owned());
        let (port, first_host) = serve_one(redirect_to("localhost", other_port));

        let request = try_api_agent()
            .expect("agent")
            .get(&format!("http://127.0.0.1:{port}/start"))
            .header("X-Fallow-Install", "inst_abc123");
        let response = without_redirects(request).call().expect("the redirect");

        assert_eq!(response.status().as_u16(), 302);
        assert!(header_block(&first_host).contains("x-fallow-install: inst_abc123"));
        assert!(
            other_host.recv_timeout(Duration::from_millis(500)).is_err(),
            "the request followed the redirect"
        );
    }

    #[test]
    fn tls_config_prefers_hybrid_post_quantum_key_exchange_and_aes256() {
        let config = tls_config_from_path(None).expect("default TLS config");
        let provider = config
            .unversioned_rustls_crypto_provider()
            .as_ref()
            .expect("tls_config_from_path must configure an explicit rustls crypto provider");
        let first_kx = provider.kx_groups.first().map(|group| group.name());
        let first_cipher = provider.cipher_suites.first().map(|suite| suite.suite());
        assert_eq!(first_kx, Some(rustls::NamedGroup::X25519MLKEM768));
        assert_eq!(
            first_cipher,
            Some(rustls::CipherSuite::TLS13_AES_256_GCM_SHA384)
        );
        assert!(matches!(config.root_certs(), RootCerts::WebPki));
    }

    #[test]
    fn tls_config_preserves_pqc_provider_with_custom_ca_bundle() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pem_path = dir.path().join("custom-ca.pem");
        std::fs::write(
            &pem_path,
            "-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n",
        )
        .expect("write PEM fixture");

        let config = tls_config_from_path(Some(pem_path.to_str().expect("utf-8 path")))
            .expect("custom CA TLS config");
        let provider = config
            .unversioned_rustls_crypto_provider()
            .as_ref()
            .expect("custom CA bundle must retain explicit rustls crypto provider");
        let first_kx = provider.kx_groups.first().map(|group| group.name());
        let first_cipher = provider.cipher_suites.first().map(|suite| suite.suite());
        assert_eq!(first_kx, Some(rustls::NamedGroup::X25519MLKEM768));
        assert_eq!(
            first_cipher,
            Some(rustls::CipherSuite::TLS13_AES_256_GCM_SHA384)
        );
        assert!(matches!(config.root_certs(), RootCerts::Specific(_)));
    }

    #[test]
    fn parse_error_envelope_reads_nested_unknown_project_with_candidates() {
        let body = r#"{
            "error": {
                "code": "unknown_project",
                "legacy_code": "repo_not_found",
                "message": "No project \"wrong-repo\" in this organization.",
                "param": "repo",
                "retryable": false,
                "candidates": [
                    { "repo": "my-service-api", "last_received_at": "2026-12-13T12:40:11Z" }
                ]
            }
        }"#;
        let envelope = parse_error_envelope(body);
        assert_eq!(envelope.code(), Some("unknown_project"));
        assert_eq!(
            envelope.message(),
            Some("No project \"wrong-repo\" in this organization.")
        );
        assert_eq!(envelope.candidates().len(), 1);
        assert_eq!(envelope.candidates()[0].repo, "my-service-api");
        assert_eq!(
            envelope.candidates()[0].last_received_at.as_deref(),
            Some("2026-12-13T12:40:11Z")
        );
    }

    #[test]
    fn parse_error_envelope_falls_back_to_legacy_code() {
        let body = r#"{
            "error": {
                "legacy_code": "repo_not_found",
                "message": "No project found."
            }
        }"#;
        let envelope = parse_error_envelope(body);
        assert_eq!(envelope.code(), Some("repo_not_found"));
        assert!(envelope.candidates().is_empty());
    }

    #[test]
    fn parse_error_envelope_tolerates_non_project_candidates_on_unrelated_errors() {
        let body = r#"{
            "code": "validation_error",
            "message": "Invalid field value.",
            "candidates": ["a", "b"]
        }"#;
        let envelope = parse_error_envelope(body);
        assert_eq!(envelope.code(), Some("validation_error"));
        assert_eq!(envelope.message(), Some("Invalid field value."));
        assert!(envelope.candidates().is_empty());
    }
}
