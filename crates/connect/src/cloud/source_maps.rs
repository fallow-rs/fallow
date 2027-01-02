//! Delivery and response validation for source maps.
use crate::api_retry::{
    AttemptFailure, Replay, RetryPolicy, UploadRetry, body_error_delivery, retry_after_header,
    retry_upload, status_delivery, transport_error_delivery,
};
use crate::http::{
    ResponseBodyReader, SendCompactJson, parse_error_envelope, response_message_suffix,
    sanitize_network_error, try_api_agent_with_timeout, validate_api_origin,
};
use crate::server_text::{redact_known_secret, redact_server_text};
use serde::{Deserialize, Serialize};
use std::time::Duration;
#[derive(Clone, Copy)]
pub struct UploadAuth<'a> {
    pub api_key: &'a str,
    pub deployment_id: Option<&'a str>,
}

pub struct SourceMapClient(ureq::Agent);
impl SourceMapClient {
    pub fn new() -> Result<Self, String> {
        try_api_agent_with_timeout(5, 60)
            .map(Self)
            .map_err(|err| err.to_string())
    }

    pub fn upload(
        &self,
        url: &str,
        auth: UploadAuth<'_>,
        payload: &SourceMapRequest<'_>,
    ) -> Result<u64, SourceMapFailure> {
        let retry = UploadRetry {
            policy: RetryPolicy::from_env(),
            replay: Replay::Safe,
            attempt_timeout: Duration::from_secs(60),
            log_prefix: "fallow coverage upload-source-maps",
            subject: Some(payload.file_name),
        };
        retry_upload(&retry, |timeout| {
            send_source_map(&self.0, url, auth, payload, timeout)
        })
        .map(|response| response.data.file_size)
    }
}
#[derive(Debug, Serialize)]
pub struct SourceMapRequest<'a> {
    #[serde(rename = "gitSha")]
    pub git_sha: &'a str,
    #[serde(rename = "fileName")]
    pub file_name: &'a str,
    /// The map's repo-relative path, omitted when not resolvable (#260). The
    /// cloud resolves `sources[]` against its directory for monorepo
    /// sub-packages; an older cloud ignores the field.
    #[serde(rename = "mapPath", skip_serializing_if = "Option::is_none")]
    pub map_path: Option<&'a str>,
    #[serde(rename = "sourceMap")]
    pub source_map: &'a serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct SourceMapUploadEnvelope {
    data: SourceMapUploadData,
}

#[derive(Debug, Deserialize)]
struct SourceMapUploadData {
    #[serde(rename = "fileSize")]
    file_size: u64,
}

#[derive(Debug)]
pub struct SourceMapFailure {
    pub kind: FailureKind,
    pub message: String,
}

fn send_source_map(
    agent: &ureq::Agent,
    url: &str,
    auth: UploadAuth<'_>,
    payload: &SourceMapRequest<'_>,
    timeout: Duration,
) -> Result<SourceMapUploadEnvelope, AttemptFailure<SourceMapFailure>> {
    let origin = validate_api_origin(url).map_err(|message| {
        AttemptFailure::Permanent(SourceMapFailure {
            kind: FailureKind::Validation,
            message,
        })
    })?;
    let mut request = agent
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .https_only(origin.scheme == "https")
        .build()
        .header("Authorization", &format!("Bearer {}", auth.api_key));
    if let Some(id) = auth.deployment_id {
        request = request.header(super::vercel_upload::DEPLOYMENT_ID_HEADER, id);
    }
    let mut response = request.send_compact_json(&payload).map_err(|err| {
        let message = sanitize_network_error(&format!("network error: {err}"));
        let failure = SourceMapFailure {
            kind: FailureKind::Network,
            message: message.clone(),
        };
        match transport_error_delivery(&err) {
            Some(delivery) => AttemptFailure::Transient {
                reason: message,
                delivery,
                retry_after: None,
                error: failure,
            },
            None => AttemptFailure::Permanent(failure),
        }
    })?;

    let status = response.status().as_u16();
    if matches!(status, 200 | 201) {
        return response
            .read_json::<SourceMapUploadEnvelope>()
            .map_err(|err| {
                let message =
                    redact_server_text(&format!("malformed response body: {err}"), auth.api_key);
                let failure = SourceMapFailure {
                    kind: FailureKind::Http,
                    message: message.clone(),
                };
                match body_error_delivery(&err) {
                    Some(delivery) => AttemptFailure::Transient {
                        reason: message,
                        delivery,
                        retry_after: None,
                        error: failure,
                    },
                    None => AttemptFailure::Permanent(failure),
                }
            });
    }

    let retry_after = retry_after_header(&response);
    let body = response.body_mut().read_to_string().unwrap_or_default();
    let body = redact_known_secret(&body, auth.api_key);
    let failure = SourceMapFailure {
        kind: FailureKind::Http,
        // The parse decodes the message, so it can hold a credential again.
        message: redact_server_text(&classify_http_error(status, &body), auth.api_key),
    };
    Err(match status_delivery(status) {
        Some(delivery) => AttemptFailure::Transient {
            reason: format!("HTTP {status}"),
            delivery,
            retry_after,
            error: failure,
        },
        None => AttemptFailure::Permanent(failure),
    })
}

fn classify_http_error(status: u16, body: &str) -> String {
    let envelope = parse_error_envelope(body);
    match status {
        401 | 403 => "authentication failed: invalid or expired API key".to_owned(),
        429 => "rate limited; retry with fewer concurrent uploads via --concurrency".to_owned(),
        500..=599 => {
            let suffix = source_map_message_suffix(body, &envelope);
            format!("server error: {status}{suffix}")
        }
        _ => {
            let suffix = source_map_message_suffix(body, &envelope);
            format!("server rejected: HTTP {status}{suffix}")
        }
    }
}

fn source_map_message_suffix(body: &str, envelope: &crate::http::ParsedErrorEnvelope) -> String {
    response_message_suffix(body, envelope)
        .strip_prefix(':')
        .map_or_else(String::new, ToOwned::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Validation,
    Network,
    Http,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_serializes_map_path_and_omits_it_when_absent() {
        let source_map = serde_json::json!({ "version": 3, "sources": [], "mappings": "" });
        let with_path = SourceMapRequest {
            git_sha: "abcdef1",
            file_name: "app.js.map",
            map_path: Some("dashboard/dist/assets/app.js.map"),
            source_map: &source_map,
        };
        let json = serde_json::to_string(&with_path).unwrap();
        assert!(json.contains(r#""mapPath":"dashboard/dist/assets/app.js.map""#));

        let without_path = SourceMapRequest {
            git_sha: "abcdef1",
            file_name: "app.js.map",
            map_path: None,
            source_map: &source_map,
        };
        let json = serde_json::to_string(&without_path).unwrap();
        assert!(!json.contains("mapPath"));
    }

    #[test]
    fn classify_http_errors_matches_spec_messages() {
        assert_eq!(
            classify_http_error(401, ""),
            "authentication failed: invalid or expired API key"
        );
        assert_eq!(
            classify_http_error(429, ""),
            "rate limited; retry with fewer concurrent uploads via --concurrency"
        );
        assert!(classify_http_error(500, "oops").starts_with("server error: 500"));
    }

    #[test]
    fn classify_http_error_preserves_malformed_response_body() {
        let message = classify_http_error(500, "<html>bad gateway</html>");
        assert!(message.contains("<html>bad gateway</html>"));
        assert!(message.contains("malformed error envelope"));
    }

    #[test]
    fn send_source_map_rejects_non_loopback_http_url() {
        let client = SourceMapClient::new().expect("client");
        let map = serde_json::json!({ "version": 3, "sources": [], "mappings": "" });
        let req = SourceMapRequest {
            git_sha: "abcdef1",
            file_name: "app.js.map",
            map_path: None,
            source_map: &map,
        };
        let auth = UploadAuth {
            api_key: "fallow_live_test",
            deployment_id: None,
        };
        let err = client
            .upload("http://api.fallow.cloud/v1/source-maps", auth, &req)
            .expect_err("plain http non-loopback must fail");
        assert_eq!(err.kind, FailureKind::Validation);
        assert!(err.message.contains("https://"), "{}", err.message);
    }
}
