//! Authenticated inventory and static findings uploads.
use crate::api_retry::{
    AttemptFailure, body_error_delivery, retry_after_header, status_delivery,
    transport_error_delivery,
};
use crate::api_retry::{Replay, RetryPolicy, UploadRetry, retry_upload};
use crate::exit_codes::{
    COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE as EXIT_AUTH_REJECTED,
    COVERAGE_UPLOAD_PAYLOAD_TOO_LARGE_EXIT_CODE as EXIT_PAYLOAD_TOO_LARGE,
    COVERAGE_UPLOAD_SERVER_ERROR_EXIT_CODE as EXIT_SERVER_ERROR,
    COVERAGE_UPLOAD_VALIDATION_EXIT_CODE as EXIT_VALIDATION,
};
use crate::http::{
    JSON_CONTENT_TYPE, SendCompactJson, try_api_agent_with_timeout_for_url, validate_api_origin,
    without_redirects,
};
use crate::http::{
    NETWORK_EXIT_CODE, ParsedErrorEnvelope, ResponseBodyReader as _, actionable_error_hint,
    parse_error_envelope, response_message_suffix, sanitize_network_error,
};
use crate::server_text::{redact_known_secret, redact_server_text};
use fallow_output::host::Colorize as _;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use super::inventory_body::InventoryBody;

/// Outcome of a git-SHA keyed upload (`upload-inventory` and
/// `upload-static-findings`). Each variant carries its exit code class, and
/// the CLI dispatch changes transient errors to a warning when the user
/// opts in.
#[derive(Debug)]
pub enum UploadError {
    /// User-fixable input error (missing key, unresolvable project-id,
    /// analysis/config failure, a 4xx status that a retry cannot fix, ...).
    Validation(String),
    /// The payload exceeds the server cap; the user must scope the upload.
    PayloadTooLarge(String),
    /// 401 / 403: auth rejected, the user needs to rotate or scope the key.
    AuthRejected(String),
    /// 5xx, 408, 429, malformed success body; transient.
    ServerError(String),
    /// Transport-level failure before response (DNS, TLS, connect).
    Network(String),
}

impl UploadError {
    pub fn into_exit(self, log_prefix: &str, ignore_upload_errors: bool) -> ExitCode {
        let soft_fail =
            ignore_upload_errors && matches!(&self, Self::ServerError(_) | Self::Network(_));
        let (code, body) = match self {
            Self::Validation(m) => (EXIT_VALIDATION, m),
            Self::PayloadTooLarge(m) => (EXIT_PAYLOAD_TOO_LARGE, m),
            Self::AuthRejected(m) => (EXIT_AUTH_REJECTED, m),
            Self::ServerError(m) => (EXIT_SERVER_ERROR, m),
            Self::Network(m) => (NETWORK_EXIT_CODE, m),
        };
        let severity = if soft_fail {
            "warning".yellow().bold()
        } else {
            "error".red().bold()
        };
        errln!("{log_prefix}: {severity}: {body}");
        if soft_fail {
            errln!("  -> --ignore-upload-errors set, continuing with exit 0");
            return ExitCode::SUCCESS;
        }
        ExitCode::from(code)
    }
}

/// Only replace-by-SHA uploads can be repeated after an uncertain delivery.
#[derive(Clone, Copy)]
pub enum UploadKind {
    Inventory,
    StaticFindings,
    TestIntelligence,
}

pub fn upload<T: serde::de::DeserializeOwned>(
    kind: UploadKind,
    url: &str,
    api_key: &str,
    payload: &impl serde::Serialize,
    deployment_id: Option<&str>,
    classify: ClassifyUploadError,
) -> Result<T, UploadError> {
    let (command, replay) = match kind {
        UploadKind::Inventory => ("upload-inventory", Replay::OnlyUnsent),
        UploadKind::StaticFindings => ("upload-static-findings", Replay::Safe),
        UploadKind::TestIntelligence => ("upload-test-intelligence", Replay::Safe),
    };
    let mut encoding = match kind {
        UploadKind::Inventory => BodyEncoding::Gzip(InventoryBody::compress(payload)?),
        UploadKind::StaticFindings | UploadKind::TestIntelligence => BodyEncoding::Identity,
    };
    validate_api_origin(url).map_err(UploadError::Validation)?;
    let agent = try_api_agent_with_timeout_for_url(url, 5, 30)
        .map_err(|err| UploadError::Network(err.to_string()))?;
    let log_prefix = format!("fallow coverage {command}");
    let retry = UploadRetry {
        policy: RetryPolicy::from_env(),
        replay,
        attempt_timeout: Duration::from_secs(30),
        log_prefix: &log_prefix,
        subject: None,
    };
    let post = |timeout: Duration| {
        let request = without_redirects(
            agent
                .post(url)
                .config()
                .timeout_global(Some(timeout))
                .build(),
        )
        .header("Authorization", &format!("Bearer {api_key}"));
        match deployment_id {
            Some(id) => request.header(super::vercel_upload::DEPLOYMENT_ID_HEADER, id),
            None => request,
        }
    };
    retry_upload(&retry, |timeout| {
        let started = Instant::now();
        let mut response = match &encoding {
            BodyEncoding::Gzip(body) => post(timeout)
                .content_type(JSON_CONTENT_TYPE)
                .header("Content-Encoding", "gzip")
                .send(body.gzip()),
            BodyEncoding::Identity => post(timeout).send_compact_json(payload),
        };
        // HTTP 415 means that the endpoint stored nothing, so a second request
        // cannot repeat a side effect.
        if let BodyEncoding::Gzip(body) = &encoding
            && matches!(&response, Ok(response) if response.status() == 415)
        {
            body.check_uncompressed_size()
                .map_err(AttemptFailure::Permanent)?;
            errln!(
                "{log_prefix}: the API endpoint does not accept gzip; sending the uncompressed body"
            );
            encoding = BodyEncoding::Identity;
            let left = timeout.saturating_sub(started.elapsed());
            response = post(left.max(MIN_FALLBACK_TIME)).send_compact_json(payload);
        }
        read_upload_response(command, api_key, response, classify)
    })
}

/// The shortest timeout of the uncompressed request that follows HTTP 415.
const MIN_FALLBACK_TIME: Duration = Duration::from_secs(1);

/// The encoding of the next upload request.
enum BodyEncoding {
    Gzip(InventoryBody),
    Identity,
}

pub fn format_upload_error_message(
    command: &str,
    status: u16,
    body: &str,
    code: Option<&str>,
    envelope: &ParsedErrorEnvelope,
) -> String {
    if let Some(code) = code
        && let Some(hint) = actionable_error_hint(command, code)
    {
        return format!("{hint} (HTTP {status}, code {code})");
    }
    let body_suffix = response_message_suffix(body, envelope);
    format!("{command} request failed with HTTP {status}{body_suffix}")
}

/// Maps an error status of an upload endpoint to an [`UploadError`].
pub type ClassifyUploadError = fn(u16, Option<&str>, String) -> Result<(), UploadError>;

/// Read the success envelope of one attempt of a git-SHA keyed upload.
///
/// A transient transport error, a status that [`status_delivery`] accepts,
/// and a success body that breaks off become [`AttemptFailure::Transient`].
/// Every other failure is permanent. `classify` keeps the exit code class of
/// each status. The error text of the server never keeps `api_key`.
fn read_upload_response<T: serde::de::DeserializeOwned>(
    command: &str,
    api_key: &str,
    response: Result<http::Response<ureq::Body>, ureq::Error>,
    classify: ClassifyUploadError,
) -> Result<T, AttemptFailure<UploadError>> {
    let mut response = match response {
        Ok(response) => response,
        Err(err) => {
            let message = sanitize_network_error(&format!("network error: {err}"));
            let error = UploadError::Network(message.clone());
            return Err(match transport_error_delivery(&err) {
                Some(delivery) => AttemptFailure::Transient {
                    reason: message,
                    delivery,
                    retry_after: None,
                    error,
                },
                None => AttemptFailure::Permanent(error),
            });
        }
    };

    let status = response.status().as_u16();
    if matches!(status, 200 | 201) {
        return response.read_json().map_err(|err| {
            let message = redact_server_text(&format!("malformed response body: {err}"), api_key);
            let error = UploadError::ServerError(message.clone());
            match body_error_delivery(&err) {
                Some(delivery) => AttemptFailure::Transient {
                    reason: message,
                    delivery,
                    retry_after: None,
                    error,
                },
                None => AttemptFailure::Permanent(error),
            }
        });
    }

    let retry_after = retry_after_header(&response);
    let body = response.read_to_string().unwrap_or_default();
    let body = redact_known_secret(&body, api_key);
    let envelope = parse_error_envelope(&body);
    let code = envelope.code();
    // The parse decodes the message, so it can hold a credential again.
    let message = redact_server_text(
        &format_upload_error_message(command, status, &body, code, &envelope),
        api_key,
    );
    let error = classify(status, code, message).err().unwrap_or_else(|| {
        UploadError::ServerError(format!("{command} received unexpected HTTP {status}"))
    });
    Err(match status_delivery(status) {
        Some(delivery) => AttemptFailure::Transient {
            reason: format!("HTTP {status}"),
            delivery,
            retry_after,
            error,
        },
        None => AttemptFailure::Permanent(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn into_exit_maps_variants_and_soft_fails_transient_when_opted_in() {
        let exit = |err: UploadError, ignore: bool| err.into_exit("fallow coverage test", ignore);
        assert_eq!(
            exit(UploadError::Validation("v".to_owned()), false),
            ExitCode::from(EXIT_VALIDATION)
        );
        assert_eq!(
            exit(UploadError::PayloadTooLarge("p".to_owned()), false),
            ExitCode::from(EXIT_PAYLOAD_TOO_LARGE)
        );
        assert_eq!(
            exit(UploadError::AuthRejected("a".to_owned()), false),
            ExitCode::from(EXIT_AUTH_REJECTED)
        );
        assert_eq!(
            exit(UploadError::ServerError("s".to_owned()), false),
            ExitCode::from(EXIT_SERVER_ERROR)
        );
        assert_eq!(
            exit(UploadError::Network("n".to_owned()), false),
            ExitCode::from(NETWORK_EXIT_CODE)
        );

        // With --ignore-upload-errors, only transient (server/network) failures
        // change to exit 0; auth rejection and payload size stay fatal.
        assert_eq!(
            exit(UploadError::ServerError("s".to_owned()), true),
            ExitCode::SUCCESS
        );
        assert_eq!(
            exit(UploadError::Network("n".to_owned()), true),
            ExitCode::SUCCESS
        );
        assert_eq!(
            exit(UploadError::AuthRejected("a".to_owned()), true),
            ExitCode::from(EXIT_AUTH_REJECTED)
        );
        assert_eq!(
            exit(UploadError::PayloadTooLarge("p".to_owned()), true),
            ExitCode::from(EXIT_PAYLOAD_TOO_LARGE)
        );
    }

    #[test]
    fn upload_classifies_non_loopback_http_url_as_validation_error() {
        let payload = serde_json::json!({ "ok": true });
        let err = upload::<serde_json::Value>(
            UploadKind::StaticFindings,
            "http://api.fallow.cloud/v1/upload",
            "fallow_live_test",
            &payload,
            None,
            |_, _, _| Ok(()),
        )
        .expect_err("plain http non-loopback must fail");
        assert!(
            matches!(err, UploadError::Validation(ref msg) if msg.contains("https://")),
            "expected UploadError::Validation, got: {err:?}"
        );
    }
}
