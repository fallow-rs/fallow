//! Rule-severity policy for security-aware surfaces.

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::results::SecurityFinding;
use fallow_types::rules::{Rule, RuleSet, RuleSurface};

/// Categories that meet the precision floor without a source trace.
/// The ledger test checks this list against reviewed security findings.
pub const DEFAULT_SECURITY_CATEGORIES: &[&str] = &[
    "insecure-randomness",
    "postmessage-wildcard-origin",
    "weak-crypto",
];

/// Evidence scope is independent of the severity of an enabled rule.
#[must_use]
pub fn report_security_finding(finding: &SecurityFinding, candidates: RuleSet, all: bool) -> bool {
    finding.category.as_deref().is_some_and(|id| {
        all || finding.source_backed
            || DEFAULT_SECURITY_CATEGORIES.contains(&id)
            || Rule::from_code(id).is_some_and(|rule| candidates.contains(rule))
            || (id == "client-server-leak"
                && finding
                    .trace
                    .iter()
                    .flat_map(|hop| &hop.secret_reads)
                    .any(|read| crate::is_sensitive_name(&read.name)))
    })
}

/// Set the advisory default for the dedicated command and visualization.
pub fn enable_security_rules(config: &mut ResolvedConfig) {
    for rule in RuleSurface::Security.rules().iter() {
        if !rule.requires_explicit_enable() && config.rules.security.get(rule).is_none() {
            config.rules.security.set(rule, Severity::Warn);
        }
    }
}

/// A path override can enable a check whose project default is off.
pub fn enabled_security_rules(config: &ResolvedConfig) -> RuleSet {
    RuleSurface::Security
        .rules()
        .iter()
        .filter(|&rule| {
            config.rules.severity_for_kind(rule) != Severity::Off
                || config.overrides.iter().any(|entry| {
                    matches!(
                        entry.rules.security.get(rule),
                        Some(Severity::Warn | Severity::Error)
                    )
                })
        })
        .fold(RuleSet::empty(), RuleSet::with)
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
    finding
        .category
        .as_deref()
        .and_then(Rule::from_code)
        .map_or(Severity::Off, |rule| {
            config.resolve_rules_for_path(&path).severity_for_kind(rule)
        })
}

/// Remove each finding whose rule resolves to `off` for its path.
///
pub fn retain_enabled_security_findings(
    findings: &mut Vec<SecurityFinding>,
    config: &ResolvedConfig,
) {
    findings.retain(|finding| resolve_security_finding_severity(config, finding) != Severity::Off);
}

/// Whether a security rule is `error` at the top level or in an override.
#[must_use]
pub fn security_rules_can_error(config: &ResolvedConfig) -> bool {
    RuleSurface::Security.rules().iter().any(|rule| {
        config.rules.security.get(rule) == Some(Severity::Error)
            || config
                .overrides
                .iter()
                .any(|entry| entry.rules.security.get(rule) == Some(Severity::Error))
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
                    security: fallow_config::SecurityLevels {
                        sql_injection: Some(severity),
                        ..Default::default()
                    },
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
        config.rules.security.client_server_leak = Some(fallow_config::Severity::Off);
        config.rules.security.sql_injection = Some(fallow_config::Severity::Error);
        enable_security_rules(&mut config);
        assert_eq!(
            config.rules.security.client_server_leak,
            Some(fallow_config::Severity::Off)
        );
        assert_eq!(
            config.rules.security.sql_injection,
            Some(fallow_config::Severity::Error)
        );
        assert_eq!(
            config.rules.security.ssrf,
            Some(fallow_config::Severity::Warn)
        );
        assert_eq!(config.rules.security.hardcoded_secret, None);
    }
}
