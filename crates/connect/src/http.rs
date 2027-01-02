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
use std::time::Duration;
#[cfg(test)]
use std::time::SystemTime;

pub use crate::cloud::api_cloud::*;
use serde::de::DeserializeOwned;
use ureq::config::RedirectAuthHeaders;
use ureq::tls::{PemItem, RootCerts, TlsConfig};

/// Default Fallow Cloud API base URL.
pub const DEFAULT_API_URL: &str = "https://api.fallow.cloud";

pub use crate::exit_codes::NETWORK_EXIT_CODE;

/// Environment variable pointing at a PEM trust bundle for Fallow Cloud calls.
const CA_BUNDLE_ENV: &str = "FALLOW_CA_BUNDLE";

/// Maximum Retry-After sleep accepted from the server.
pub(crate) const RETRY_MAX_WAIT_SECONDS: u64 = 60;

/// Default connect timeout (seconds).
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;
/// Default total request timeout (seconds).
const DEFAULT_TOTAL_TIMEOUT_SECS: u64 = 10;

/// Validated HTTP(S) origin of an API endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ApiOrigin<'a> {
    pub(crate) scheme: &'static str,
    pub(crate) host: &'a str,
    pub(crate) authority: &'a str,
    port: Option<u16>,
}

impl ApiOrigin<'_> {
    const fn effective_port(&self) -> u16 {
        match self.port {
            Some(port) => port,
            None if matches!(self.scheme.as_bytes(), b"https") => 443,
            None => 80,
        }
    }

    pub(crate) fn same_origin(&self, other: &Self) -> bool {
        self.scheme == other.scheme
            && self.host.eq_ignore_ascii_case(other.host)
            && self.effective_port() == other.effective_port()
    }
}

/// Validate an API URL and return its parsed origin.
///
/// Rejects whitespace, control characters, backslashes, userinfo, invalid
/// ports, non-HTTP(S) schemes, and plain `http://` for non-loopback hosts.
pub(crate) fn validate_api_origin(url: &str) -> Result<ApiOrigin<'_>, String> {
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(
            "API URL must not contain whitespace, control characters, or backslashes".to_owned(),
        );
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| "API URL must include an https:// scheme".to_owned())?;
    let scheme = if scheme.eq_ignore_ascii_case("https") {
        "https"
    } else if scheme.eq_ignore_ascii_case("http") {
        "http"
    } else {
        return Err("API URL must use https:// (http:// is allowed only for loopback)".to_owned());
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.is_empty() || authority.contains('@') {
        return Err("API URL must have a valid host and must not contain userinfo".to_owned());
    }
    let host_end = if authority.starts_with('[') {
        authority
            .find(']')
            .ok_or_else(|| "API URL has an unclosed IPv6 host".to_owned())?
            + 1
    } else {
        authority.find(':').unwrap_or(authority.len())
    };
    let (host, port_part) = authority.split_at(host_end);
    let port = if port_part.is_empty() {
        None
    } else {
        let digits = port_part
            .strip_prefix(':')
            .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| "API URL contains an invalid port".to_owned())?;
        Some(
            digits
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| "API URL port is out of range".to_owned())?,
        )
    };
    if host.is_empty() {
        return Err("API URL must include a host".to_owned());
    }
    if scheme == "http" && !is_loopback(host) {
        return Err(
            "plain http:// is allowed only for loopback addresses; use https://".to_owned(),
        );
    }
    Ok(ApiOrigin {
        scheme,
        host,
        authority,
        port,
    })
}

/// Return true when `host` is a loopback address (`localhost`, `*.localhost`,
/// `127.0.0.1`, or `[::1]`).
pub(crate) fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || (host.len() > 10
            && !host.starts_with('.')
            && host.as_bytes()[host.len() - 10..].eq_ignore_ascii_case(b".localhost"))
        || host == "127.0.0.1"
        || host == "[::1]"
}

/// Construct a fallible `ureq::Agent` with the default API timeouts.
#[cfg(test)]
fn try_api_agent() -> Result<ureq::Agent, ApiClientError> {
    try_api_agent_with_timeout(DEFAULT_CONNECT_TIMEOUT_SECS, DEFAULT_TOTAL_TIMEOUT_SECS)
}

/// Construct a fallible `ureq::Agent` for a validated API URL with default
/// timeouts. Enforces `https_only` whenever the URL uses `https://`.
pub(crate) fn try_api_agent_for_url(url: &str) -> Result<ureq::Agent, ApiClientError> {
    try_api_agent_with_timeout_for_url(
        url,
        DEFAULT_CONNECT_TIMEOUT_SECS,
        DEFAULT_TOTAL_TIMEOUT_SECS,
    )
}

/// Construct a fallible `ureq::Agent` for a validated API URL with custom
/// timeouts. Enforces `https_only` whenever the URL uses `https://`.
pub(crate) fn try_api_agent_with_timeout_for_url(
    url: &str,
    connect_timeout_secs: u64,
    total_timeout_secs: u64,
) -> Result<ureq::Agent, ApiClientError> {
    let origin = validate_api_origin(url).map_err(|message| ApiClientError { message })?;
    let tls_config = tls_config_from_env()?;
    Ok(ureq::Agent::config_builder()
        .tls_config(tls_config)
        .https_only(origin.scheme == "https")
        .timeout_connect(Some(Duration::from_secs(connect_timeout_secs)))
        .timeout_global(Some(Duration::from_secs(total_timeout_secs)))
        .http_status_as_error(false)
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .build()
        .new_agent())
}

/// Construct a fallible `ureq::Agent` with custom timeouts.
///
/// This variant reports invalid `FALLOW_CA_BUNDLE` configuration as a typed
/// setup error so user-facing commands can exit with the network failure code
/// instead of panicking.
pub(crate) fn try_api_agent_with_timeout(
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
/// The shared agent follows redirects by default, dropping `Cookie` and
/// keeping `Authorization` only for the same host on the same or a more
/// secure scheme while forwarding other headers. Callers that send custom
/// headers, credentials to Fallow Cloud, or mutating requests wrap their
/// request with this helper so redirects are never followed.
pub(crate) fn without_redirects<B>(request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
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
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_API_URL);
    format!("{}{path}", base.trim_end_matches('/'))
}

/// Whether a fallow-cloud response status should be retried by upload clients.
pub(crate) const fn should_retry_status(status: u16) -> bool {
    status == 429 || matches!(status, 502..=504)
}

/// Content type of a JSON request body.
pub(crate) const JSON_CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// Send a value as a compact JSON request body.
///
/// `ureq`'s own `send_json` serialises with `serde_json::to_vec_pretty`. The
/// indentation makes a large inventory body about a third larger, and that
/// can push it above the request size cap of the API (issue #5453). Use this
/// method for every JSON request body.
pub(crate) trait SendCompactJson {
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
/// Token charset matches the `b64token` alphabet of RFC 6750
/// (`A-Za-z0-9_.\-=+/~`); the scan stops at the first byte outside that set so
/// punctuation following the secret (e.g. `Bearer abc123.\n`) is preserved.
pub(crate) fn sanitize_network_error(detail: &str) -> String {
    let detail = redact_bearer_values(detail, |_| true);
    redact_header_token(&detail, "PRIVATE-TOKEN")
}

/// Replace the value after each `Bearer` with `***` when `is_credential`
/// accepts the value. The scheme name matches in any case.
pub(crate) fn redact_bearer_values(text: &str, is_credential: impl Fn(&str) -> bool) -> String {
    const BEARER: &[u8] = b"bearer";

    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(start) = find_ascii_case_insensitive(bytes, cursor, BEARER) {
        let separator_start = start + BEARER.len();
        let mut value_start = separator_start;
        loop {
            value_start += match &bytes[value_start..] {
                [b' ' | b'\t' | b'+', ..] => 1,
                [b'%', b'2', b'0', ..] => 3,
                _ => break,
            };
        }
        let value_len = bytes[value_start..]
            .iter()
            .take_while(|byte| is_token_byte(**byte))
            .count();
        let value_end = value_start + value_len;
        out.push_str(&text[cursor..value_start]);
        if value_start > separator_start
            && value_len > 0
            && is_credential(&text[value_start..value_end])
        {
            out.push_str("***");
            cursor = value_end;
        } else {
            cursor = value_start;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

pub(crate) fn redact_header_token(detail: &str, header_name: &str) -> String {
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
    matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'=' | b'+' | b'/' | b'~')
}

/// URL-encode a single URL path segment (RFC 3986 unreserved set).
///
/// Project IDs can be bare (`fallow-cloud-api`) or slash-scoped
/// (`acme/widgets`), but the server receives them as a single percent-encoded
/// segment under `/v1/coverage/{repo}/...`, so `/` must be encoded too.
#[expect(
    clippy::expect_used,
    reason = "formatting percent-encoded bytes into String is infallible"
)]
pub fn url_encode_path_segment(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                write!(out, "%{byte:02X}").expect("writing to String never fails");
            }
        }
    }
    out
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
        const CLOUD_CLIENT: &str = include_str!("cloud/cloud_client.rs");
        const CLOUD_TRANSPORT: &str = include_str!("cloud/cloud_transport.rs");
        const UPLOAD_COMMON: &str = include_str!("cloud/upload.rs");
        const UPLOAD_SOURCE_MAPS: &str = include_str!("cloud/source_maps.rs");
        const LICENSE: &str = include_str!("license/mod.rs");
        const CI: &str = include_str!("ci.rs");

        assert_eq!(
            count_occurrences(CLOUD_CLIENT, ".header(\"Authorization\""),
            0,
            "cloud reads must authenticate through cloud/cloud_transport.rs"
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
            count_occurrences(UPLOAD_COMMON, ".header(\"Authorization\""),
            1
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
            r#"sanitize_network_error(&format!("{provider} request failed: {e}"))"#,
            "CI reconciliation retry wrapper must sanitize transport errors",
        );
    }

    #[test]
    fn token_leak_credential_debug_impls_stay_redacted() {
        const CLOUD_CLIENT: &str = include_str!("cloud/cloud_client.rs");
        const CLOUD_TRANSPORT: &str = include_str!("cloud/cloud_transport.rs");
        const LICENSE: &str = include_str!("license/mod.rs");

        assert_manual_debug_mask(CLOUD_TRANSPORT, "CloudAuth", r#".field("api_key", &"***")"#);
        assert_manual_debug_mask(CLOUD_CLIENT, "CloudRequest", r#".field("api_key", &"***")"#);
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
        assert_eq!(
            api_url_with_base(Some("  https://api.fallow.cloud/  "), "/v1/x"),
            "https://api.fallow.cloud/v1/x",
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

    #[test]
    fn validate_api_origin_enforces_https_and_full_url_hygiene() {
        let https = validate_api_origin("https://api.fallow.cloud/v1/test").expect("https");
        assert_eq!(https.scheme, "https");
        assert_eq!(https.host, "api.fallow.cloud");
        assert_eq!(https.effective_port(), 443);

        let explicit_443 =
            validate_api_origin("HTTPS://API.FALLOW.CLOUD:443/v1").expect("explicit 443");
        assert!(https.same_origin(&explicit_443));

        let other_port = validate_api_origin("https://api.fallow.cloud:8443/v1").expect("8443");
        assert!(!https.same_origin(&other_port));

        for ok in [
            "http://localhost:3000/v1",
            "http://sub.localhost/v1",
            "http://127.0.0.1:8787/v1",
            "http://[::1]:8787/v1",
        ] {
            let origin = validate_api_origin(ok).expect(ok);
            assert_eq!(origin.scheme, "http");
        }

        for bad in [
            "http://api.fallow.cloud/v1",
            "http://127.0.0.1.evil.com/v1",
            "http://.localhost/v1",
            "ftp://api.fallow.cloud/v1",
            "https://user@api.fallow.cloud/v1",
            "https://api.fallow.cloud/v1/a b",
            "https://api.fallow.cloud/v1\nHeader: x",
            "https://api.fallow.cloud/v1\\evil",
            "https://api.fallow.cloud:0/v1",
            "https://api.fallow.cloud:99999/v1",
            "https://[::1/v1",
            "not-a-url",
        ] {
            assert!(
                validate_api_origin(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn try_api_agent_for_url_sets_https_only_for_https_origins() {
        assert!(try_api_agent_for_url("http://api.fallow.cloud/v1").is_err());
        let https_agent = try_api_agent_for_url("https://api.fallow.cloud/v1").expect("https");
        assert!(https_agent.config().https_only());
        let loopback_agent = try_api_agent_for_url("http://127.0.0.1:8787/v1").expect("loopback");
        assert!(!loopback_agent.config().https_only());
    }
}
