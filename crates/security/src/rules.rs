//! Rule-severity policy for security-aware surfaces.

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::results::{SecurityFinding, SecurityFindingKind};
use fallow_types::security_rules::{all_security_rule_codes, is_security_opt_in_code};

/// Enable the advisory security rules for a dedicated security-aware surface.
///
/// In legacy v3 mode, only the default `off` state is promoted to `warn`.
/// In v4 security mode, explicit `off` under any security code or group stays
/// `off`, opt-in codes (`hardcoded-secret`, `secret-to-network`) stay `off`
/// unless named directly, and unset standard rules default to `warn`.
pub fn enable_security_rules(config: &mut ResolvedConfig) {
    if config.rules.security_v4 {
        for code in all_security_rule_codes() {
            if !is_security_opt_in_code(code) {
                config
                    .rules
                    .security_codes
                    .entry(code.to_owned())
                    .or_insert(Severity::Warn);
            }
        }
        return;
    }
    if config.rules.security_client_server_leak == Severity::Off {
        config.rules.security_client_server_leak = Severity::Warn;
    }
    if config.rules.security_sink == Severity::Off {
        config.rules.security_sink = Severity::Warn;
    }
}

/// The canonical security rule code that owns `finding`.
#[must_use]
pub fn security_finding_rule_code(finding: &SecurityFinding) -> &str {
    match finding.kind {
        SecurityFindingKind::ClientServerLeak => {
            if finding.category.as_deref() == Some("server-only-import") {
                "server-only-import"
            } else {
                "client-server-leak"
            }
        }
        SecurityFindingKind::TaintedSink => finding
            .category
            .as_deref()
            .unwrap_or(fallow_types::security_rules::LEGACY_SECURITY_SINK_KEY),
    }
}

/// The severity of `finding` for its own path.
///
/// The `overrides` that match the path of the finding apply in the same way as
/// for dead-code findings.
#[must_use]
pub fn resolve_security_finding_severity(
    config: &ResolvedConfig,
    finding: &SecurityFinding,
) -> Severity {
    let path = config.root.join(&finding.path);
    let rules = config.resolve_rules_for_path(&path);
    rules.security_code_severity(security_finding_rule_code(finding))
}

/// Remove each finding whose rule resolves to `off` for its path.
///
/// A top-level `off` stops the detector before this point in legacy v3 mode.
/// This pass applies per-code `off` settings and `overrides`, so a disabled
/// code or per-path `off` drops the finding also when a security-aware surface
/// raised unset rules to `warn`.
pub fn retain_enabled_security_findings(
    findings: &mut Vec<SecurityFinding>,
    config: &ResolvedConfig,
) {
    if !config.rules.security_v4 && config.overrides.is_empty() {
        return;
    }
    findings.retain(|finding| resolve_security_finding_severity(config, finding) != Severity::Off);
}

/// Whether a security rule is `error` at the top level or in an override.
#[must_use]
pub fn security_rules_can_error(config: &ResolvedConfig) -> bool {
    if config.rules.security_v4 {
        return config
            .rules
            .security_codes
            .values()
            .any(|&severity| severity == Severity::Error)
            || config.overrides.iter().any(|entry| {
                entry
                    .rules
                    .security_codes
                    .values()
                    .any(|&severity| severity == Severity::Error)
            });
    }
    config.rules.security_client_server_leak == Severity::Error
        || config.rules.security_sink == Severity::Error
        || config.overrides.iter().any(|entry| {
            entry.rules.security_client_server_leak == Some(Severity::Error)
                || entry.rules.security_sink == Some(Severity::Error)
        })
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "fixture setup asserts its own invariants directly"
)]
mod tests {
    use super::{enable_security_rules, security_rules_can_error};

    fn resolve(config: fallow_config::FallowConfig) -> fallow_config::ResolvedConfig {
        let project = tempfile::tempdir().expect("temp dir");
        config.resolve(
            project.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        )
    }

    fn sink_override(severity: fallow_config::Severity) -> fallow_config::FallowConfig {
        fallow_config::FallowConfig {
            overrides: vec![fallow_config::ConfigOverride {
                files: vec!["src/generated/**".to_owned()],
                rules: fallow_config::PartialRulesConfig {
                    security_sink: Some(severity),
                    ..Default::default()
                },
            }],
            ..Default::default()
        }
    }

    #[test]
    fn override_error_makes_security_rules_able_to_error() {
        let mut config = resolve(sink_override(fallow_config::Severity::Error));
        enable_security_rules(&mut config);

        assert!(security_rules_can_error(&config));
    }

    #[test]
    fn override_off_or_warn_keeps_security_rules_advisory() {
        for severity in [fallow_config::Severity::Off, fallow_config::Severity::Warn] {
            let mut config = resolve(sink_override(severity));
            enable_security_rules(&mut config);

            assert!(!security_rules_can_error(&config));
        }
    }

    #[test]
    fn enables_only_default_off_security_rules() {
        let project = tempfile::tempdir().expect("temp dir");
        let mut config = fallow_config::FallowConfig::default().resolve(
            project.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        config.rules.security_client_server_leak = fallow_config::Severity::Off;
        config.rules.security_sink = fallow_config::Severity::Error;

        enable_security_rules(&mut config);

        assert_eq!(
            config.rules.security_client_server_leak,
            fallow_config::Severity::Warn
        );
        assert_eq!(config.rules.security_sink, fallow_config::Severity::Error);
    }

    #[test]
    fn v4_explicit_off_and_opt_in_rules_stay_off_under_enable_security_rules() {
        let mut config = resolve(fallow_config::FallowConfig::default());
        config.rules.security_v4 = true;
        config
            .rules
            .security_codes
            .insert("dangerous-html".to_owned(), fallow_config::Severity::Off);
        config
            .rules
            .security_codes
            .insert("sql-injection".to_owned(), fallow_config::Severity::Error);
        config.rules.security_codes.insert(
            "server-only-import".to_owned(),
            fallow_config::Severity::Off,
        );

        enable_security_rules(&mut config);

        assert_eq!(
            config.rules.security_code_severity("dangerous-html"),
            fallow_config::Severity::Off
        );
        assert_eq!(
            config.rules.security_code_severity("server-only-import"),
            fallow_config::Severity::Off
        );
        assert_eq!(
            config.rules.security_code_severity("sql-injection"),
            fallow_config::Severity::Error
        );
        assert_eq!(
            config.rules.security_code_severity("ssrf"),
            fallow_config::Severity::Warn
        );
        assert_eq!(
            config.rules.security_code_severity("client-server-leak"),
            fallow_config::Severity::Warn
        );
        // Opt-in codes stay off unless explicitly configured.
        assert_eq!(
            config.rules.security_code_severity("hardcoded-secret"),
            fallow_config::Severity::Off
        );
        assert_eq!(
            config.rules.security_code_severity("secret-to-network"),
            fallow_config::Severity::Off
        );
        assert!(security_rules_can_error(&config));
    }

    #[test]
    fn security_rule_tables_match_catalogue_categories() {
        let cats = crate::security_categories();
        let cat_ids: Vec<&str> = cats.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            cat_ids,
            fallow_types::security_rules::SECURITY_SINK_CODES,
            "fallow_types::security_rules::SECURITY_SINK_CODES must stay 1:1 with security_categories()"
        );
        let opt_in_ids: Vec<&str> = cats
            .iter()
            .filter(|c| c.include_required)
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(
            opt_in_ids,
            fallow_types::security_rules::SECURITY_OPT_IN_CODES,
            "fallow_types::security_rules::SECURITY_OPT_IN_CODES must match include_required categories"
        );
    }
}
