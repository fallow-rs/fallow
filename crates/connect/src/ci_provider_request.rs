//! The answer of one GitHub or GitLab API request, and the split of its
//! failures into refused credentials and other failures.

use std::fmt;

use serde_json::Value;

use crate::exit_codes::{ErrorExitCode, NETWORK_FAILURE, RESOURCE_UNAVAILABLE};
use crate::http::{ResponseBodyReader, redact_known_secret};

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

impl From<String> for ProviderRequestError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Read the JSON body of a provider answer.
///
/// Error messages quote the body, also of a success status that does not
/// confirm the request. A copy of `token` in the body is replaced first.
pub(super) fn read_json_response(
    response: &mut impl ResponseBodyReader,
    provider: &str,
    token: &str,
) -> Result<Value, ProviderRequestError> {
    let status = response.status();
    if !(200..300).contains(&status) {
        let body = redact_known_secret(&response.read_to_string().unwrap_or_default(), token);
        let message = format!(
            "{provider} request failed with HTTP {status}: {}",
            body.trim()
        );
        return Err(if is_auth_rejection(status, &body) {
            ProviderRequestError::AuthRejected(message)
        } else {
            ProviderRequestError::Failed(message)
        });
    }
    let invalid = |detail: &dyn fmt::Display| {
        ProviderRequestError::Failed(format!("{provider} response was not valid JSON: {detail}"))
    };
    let body = response.read_to_string().map_err(|err| invalid(&err))?;
    serde_json::from_str(&redact_known_secret(&body, token)).map_err(|err| invalid(&err))
}

/// GitHub also answers HTTP 403 for a primary or secondary rate limit, and
/// names the rate limit in the body. The token is valid in that case.
fn is_auth_rejection(status: u16, body: &str) -> bool {
    match status {
        401 => true,
        403 => !body.to_ascii_lowercase().contains("rate limit"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubResponse {
        status: u16,
        body: &'static str,
    }

    impl ResponseBodyReader for StubResponse {
        fn status(&self) -> u16 {
            self.status
        }

        fn read_json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T, ureq::Error> {
            unreachable!("provider answers are read as text")
        }

        fn read_to_string(&mut self) -> Result<String, ureq::Error> {
            Ok(self.body.to_owned())
        }
    }

    fn read(status: u16, body: &'static str) -> Result<Value, ProviderRequestError> {
        read_json_response(&mut StubResponse { status, body }, "GitHub", "ghs_secret_1")
    }

    #[test]
    fn only_a_refused_token_is_an_auth_rejection() {
        for (status, body, exit_code) in [
            (401, "Bad credentials", RESOURCE_UNAVAILABLE),
            (403, "Resource not accessible", RESOURCE_UNAVAILABLE),
            (403, "API rate limit exceeded", NETWORK_FAILURE),
            (403, "You hit a secondary Rate Limit", NETWORK_FAILURE),
            (404, "Not Found", NETWORK_FAILURE),
            (500, "", NETWORK_FAILURE),
        ] {
            let error = read(status, body).unwrap_err();
            assert_eq!(error.exit_code().get(), exit_code.get(), "{status} {body}");
            let message = error.to_string();
            assert!(message.contains(&status.to_string()), "{message}");
            assert!(message.contains(body), "{message}");
        }
    }

    #[test]
    fn the_token_is_removed_from_error_and_success_bodies() {
        let error = read(401, r#"{"message":"bad token ghs_secret_1"}"#).unwrap_err();
        assert!(error.message().contains("bad token ***"), "{error}");
        assert_eq!(
            read(200, r#"{"echo":"ghs_secret_1","ok":true}"#),
            Ok(serde_json::json!({ "echo": "***", "ok": true }))
        );
    }

    #[test]
    fn a_success_status_without_json_fails() {
        let error = read(200, "<html>").unwrap_err();
        assert!(error.message().contains("not valid JSON"), "{error}");
    }
}
