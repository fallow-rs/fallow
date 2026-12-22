//! The answer of one GitHub or GitLab API request, and the split of its
//! failures into refused credentials and other failures.

use std::fmt;

use serde_json::Value;

use crate::exit_codes::{ErrorExitCode, NETWORK_FAILURE, RESOURCE_UNAVAILABLE};
use crate::server_text::{redact_known_secret, redact_server_text};

/// Why a provider request, or the use of its answer, failed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ProviderRequestError {
    /// The provider refused the token: HTTP 401, or HTTP 403 without a rate
    /// limit. A retry with the same token cannot pass.
    AuthRejected(String),
    /// A transport failure, another error status or an unusable answer.
    Failed(String),
}

impl ProviderRequestError {
    pub(super) fn message(&self) -> &str {
        match self {
            Self::AuthRejected(message) | Self::Failed(message) => message,
        }
    }

    pub(super) const fn exit_code(&self) -> ErrorExitCode {
        match self {
            Self::AuthRejected(_) => RESOURCE_UNAVAILABLE,
            Self::Failed(_) => NETWORK_FAILURE,
        }
    }
}

impl fmt::Display for ProviderRequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// The message can quote a value of the answer. [`read_json_response`] already
/// removed the token of the request, so other credentials remain.
impl From<String> for ProviderRequestError {
    fn from(message: String) -> Self {
        Self::Failed(redact_server_text(&message, ""))
    }
}

/// Read the JSON body of a provider answer.
///
/// Error messages quote the body, also of a success status that does not
/// confirm the request. A copy of `token` in the body is replaced first.
pub(super) fn read_json_response(
    response: &mut http::Response<ureq::Body>,
    provider: &str,
    token: &str,
) -> Result<Value, ProviderRequestError> {
    let status = response.status();
    if !status.is_success() {
        let body = response.body_mut().read_to_string().unwrap_or_default();
        let body = redact_server_text(&body, token);
        let message = format!(
            "{provider} request failed with HTTP {}: {}",
            status.as_u16(),
            body.trim()
        );
        let refused = match status.as_u16() {
            401 => true,
            403 => !is_rate_limited(response.headers(), &body),
            _ => false,
        };
        return Err(if refused {
            ProviderRequestError::AuthRejected(message)
        } else {
            ProviderRequestError::Failed(message)
        });
    }
    let invalid = |detail: &dyn fmt::Display| {
        ProviderRequestError::Failed(format!("{provider} response was not valid JSON: {detail}"))
    };
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|err| invalid(&err))?;
    serde_json::from_str(&redact_known_secret(&body, token)).map_err(|err| invalid(&err))
}

/// Whether HTTP 403 is a rate limit. GitHub uses 403 for primary and
/// secondary rate limits. The token is valid in that case.
fn is_rate_limited(headers: &http::HeaderMap, body: &str) -> bool {
    let is_exhausted = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.trim() == "0")
    };
    let body = body.to_ascii_lowercase();
    headers.contains_key("retry-after")
        || is_exhausted("x-ratelimit-remaining")
        || is_exhausted("ratelimit-remaining")
        || body.contains("rate limit")
        || body.contains("too many requests")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "ghs_secret_1";

    #[expect(
        clippy::unwrap_in_result,
        reason = "test helper: a panic fails the test"
    )]
    fn read(
        status: u16,
        headers: &[(&'static str, &'static str)],
        body: &str,
    ) -> Result<Value, ProviderRequestError> {
        let mut response = http::Response::new(ureq::Body::builder().data(body));
        *response.status_mut() = http::StatusCode::from_u16(status).expect("valid status");
        for &(name, value) in headers {
            response
                .headers_mut()
                .insert(name, http::HeaderValue::from_static(value));
        }
        read_json_response(&mut response, "GitHub", TOKEN)
    }

    #[test]
    fn only_a_refused_token_is_an_auth_rejection() {
        let refused = RESOURCE_UNAVAILABLE.get();
        let failed = NETWORK_FAILURE.get();
        let no_headers: &[(&'static str, &'static str)] = &[];
        for (status, headers, body, exit_code) in [
            (401, no_headers, "Bad credentials", refused),
            (403, no_headers, "Resource not accessible", refused),
            (403, &[("X-RateLimit-Remaining", "41")], "No", refused),
            (403, &[("X-RateLimit-Remaining", "0")], "No", failed),
            (403, &[("RateLimit-Remaining", "0")], "No", failed),
            (403, &[("Retry-After", "60")], "No", failed),
            (403, no_headers, "API rate limit exceeded", failed),
            (403, no_headers, "You hit a secondary Rate Limit", failed),
            (403, no_headers, "Too many requests", failed),
            (404, no_headers, "Not Found", failed),
            (500, no_headers, "", failed),
        ] {
            let error = read(status, headers, body).unwrap_err();
            assert_eq!(error.exit_code().get(), exit_code, "{headers:?} {body}");
            let message = error.to_string();
            assert!(message.contains(&status.to_string()), "{message}");
            assert!(message.contains(body), "{message}");
        }
    }

    #[test]
    fn the_token_is_removed_from_error_and_success_bodies() {
        let error = read(401, &[], r#"{"message":"bad ghs%5Fsecret_1, Bearer ghs_"}"#).unwrap_err();
        assert!(error.message().contains("bad ***, Bearer ***"), "{error}");
        assert_eq!(
            read(200, &[], r#"{"echo":"ghs\u005fsecret_1","ok":true}"#),
            Ok(serde_json::json!({ "echo": "***", "ok": true }))
        );
        let error = ProviderRequestError::from("answer: Bearer other_1".to_owned());
        assert_eq!(error.message(), "answer: Bearer ***");
    }

    #[test]
    fn a_success_status_without_json_fails() {
        let error = read(200, &[], "<html>").unwrap_err();
        assert!(error.message().contains("not valid JSON"), "{error}");
    }
}
