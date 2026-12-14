//! HTTPS transport for remote config files.

use std::time::Duration;

use fallow_config::{RemoteExtendsFetcher, remote_config_display};

#[derive(Debug)]
pub(super) struct HttpRemoteExtendsFetcher;

impl RemoteExtendsFetcher for HttpRemoteExtendsFetcher {
    fn fetch(&self, url: &str, timeout: Duration) -> Result<serde_json::Value, String> {
        fetch_url_config(url, url, timeout)
    }
}

/// Format a fetch error without URL secrets from the HTTP client.
fn remote_fetch_error_display(error: &ureq::Error, _url: &str) -> String {
    match error {
        ureq::Error::RequireHttpsOnly(redirect_target) => format!(
            "configured for https only: {}",
            remote_config_display(redirect_target)
        ),
        ureq::Error::StatusCode(code) => format!("http status {code}"),
        ureq::Error::HostNotFound => "host not found".to_string(),
        ureq::Error::Timeout(_) => "request timed out".to_string(),
        _ => "request failed".to_string(),
    }
}

/// The maximum size of a remote config in bytes.
const MAX_URL_CONFIG_BYTES: u64 = 1024 * 1024;

fn remote_config_agent(timeout: Duration) -> ureq::Agent {
    let tls_config = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls_config)
        .timeout_global(Some(timeout))
        .https_only(true)
        .build()
        .new_agent()
}

/// Fetch a remote JSON config from an HTTPS URL.
fn fetch_url_config(
    url: &str,
    source: &str,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let url_display = remote_config_display(url);
    let source_display = remote_config_display(source);
    let agent = remote_config_agent(timeout);

    let mut response = agent.get(url).call().map_err(|e| {
        let error_display = remote_fetch_error_display(&e, url);
        format!(
            "Failed to fetch remote config from {url_display} \
             (referenced from {source_display}): {error_display}. \
             If this URL is unavailable, use a local path or npm: specifier instead"
        )
    })?;

    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_URL_CONFIG_BYTES)
        .read_to_string()
        .map_err(|e| {
            format!(
                "Failed to read response body from {url_display} \
                 (referenced from {source_display}): {e}"
            )
        })?;

    fallow_config::jsonc::parse_to_value(&body).map_err(|e| {
        format!(
            "Failed to parse remote config as JSON from {url_display} \
             (referenced from {source_display}): {e}. \
             Only JSON/JSONC is supported for URL-sourced configs"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::ConfigLoadOptions;

    #[test]
    fn remote_fetch_network_error_redacts_requested_url_and_source() {
        let url = "https://request-user:request-password@127.0.0.1:0/config.json?token=request-token#request-fragment";
        let source = "https://source-user:source-password@source.example/parent.json?token=source-token#source-fragment";

        let error = fetch_url_config(url, source, ConfigLoadOptions::default().extends_timeout)
            .expect_err("the reserved local port must reject the request");

        assert!(
            error.contains("https://127.0.0.1:0/config.json"),
            "network error must preserve the requested host, port, and path"
        );
        assert!(
            error.contains("https://source.example/parent.json"),
            "network error must preserve the source host and path"
        );
        for secret in [
            "request-user",
            "request-password",
            "request-token",
            "request-fragment",
            "source-user",
            "source-password",
            "source-token",
            "source-fragment",
        ] {
            assert!(
                !error.contains(secret),
                "network error must not expose a secret value"
            );
        }
    }

    #[test]
    fn remote_fetch_error_detail_does_not_trust_redirect_like_payloads() {
        let original = "https://config.example/config.json";
        let error = ureq::Error::BadUri(
            "http://redirect-user:redirect-password@example.com/next.json?token=secret#anchor"
                .to_string(),
        );

        let display = remote_fetch_error_display(&error, original);
        assert_eq!(display, "request failed");
        for secret in [
            "redirect-user",
            "redirect-password",
            "token=secret",
            "anchor",
        ] {
            assert!(
                !display.contains(secret),
                "untrusted error detail must be hidden"
            );
        }
    }

    #[test]
    fn remote_fetch_error_redacts_require_https_only_redirect_target() {
        let redirect_target =
            "http://redirect-user:redirect-password@example.com/config.json?token=secret#anchor";
        let dependency_error = ureq::Error::RequireHttpsOnly(redirect_target.to_string());

        let display =
            remote_fetch_error_display(&dependency_error, "https://config.example.com/config.json");

        assert_eq!(
            display,
            "configured for https only: http://example.com/config.json"
        );
        for secret in [
            "redirect-user",
            "redirect-password",
            "token=secret",
            "anchor",
        ] {
            assert!(
                !display.contains(secret),
                "redirect secret must be redacted"
            );
        }
    }

    #[test]
    fn remote_config_agent_prefers_hybrid_post_quantum_key_exchange() {
        let timeout = Duration::from_secs(17);
        let agent = remote_config_agent(timeout);
        assert!(agent.config().https_only());
        assert_eq!(agent.config().timeouts().global, Some(timeout));
        let provider = agent
            .config()
            .tls_config()
            .unversioned_rustls_crypto_provider()
            .as_ref()
            .expect("remote_config_agent must configure an explicit rustls crypto provider");
        let first_kx = provider.kx_groups.first().map(|group| group.name());
        let first_cipher = provider.cipher_suites.first().map(|suite| suite.suite());
        assert_eq!(first_kx, Some(rustls::NamedGroup::X25519MLKEM768));
        assert_eq!(
            first_cipher,
            Some(rustls::CipherSuite::TLS13_AES_256_GCM_SHA384)
        );
    }
}
