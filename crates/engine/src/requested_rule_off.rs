//! The requested checks that did not run because their rule is off, as
//! `workspace_diagnostics[]` entries (issue #4067).

use fallow_config::{ResolvedConfig, Severity, WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use fallow_types::rules::{Rule, RuleSet, RuleSurface, Selector};

/// The run can force a rule off even when the config enables it.
fn rule_applies(rule: Rule, production: bool) -> bool {
    match rule {
        Rule::TypeOnlyDependency => production,
        Rule::TestOnlyDependency | Rule::UnusedDevDependency | Rule::UnusedOptionalDependency => {
            !production
        }
        _ => true,
    }
}

/// A selection asks for a code it names or a group member that would run if unset.
fn requested_check(requested: RuleSet, rule: Rule) -> bool {
    requested.names_code(rule)
        || match rule.descriptor().surface() {
            Some(RuleSurface::Security) => !rule.requires_explicit_enable(),
            Some(RuleSurface::Health) => true,
            _ => !fallow_config::is_opt_in_kind(rule),
        }
}

/// Report each explicit request that config disabled once per rule.
/// Exclusions and default runs have no explicit requests.
#[must_use]
pub fn requested_rule_off_diagnostics(
    config: &ResolvedConfig,
    requested: RuleSet,
    reports_dependencies: bool,
) -> Vec<WorkspaceDiagnostic> {
    let mut diagnostics = Vec::new();
    for rule in requested.iter() {
        let row = rule.descriptor();
        if config.rules.severity_for_kind(rule) != Severity::Off
            || (rule == Rule::CodeDuplication && !crate::duplication::clones_disabled(config))
            || (matches!(
                row.surface(),
                Some(RuleSurface::Health | RuleSurface::Security)
            ) && !config.rules.explicitly_disabled.contains(rule))
            || !requested_check(requested, rule)
            || !rule_applies(rule, config.production())
            || (!reports_dependencies
                && matches!(
                    row.selector,
                    Some(Selector::UnusedDeps | Selector::MisplacedDeps)
                ))
        {
            continue;
        }
        let (name, _) = requested.selection_for(rule);
        diagnostics.push(
            WorkspaceDiagnostic::new(
                &config.root,
                config.root.clone(),
                WorkspaceDiagnosticKind::RequestedRuleOff {
                    rule: row.code.to_owned(),
                    flag: format!("--only-rules {name}"),
                },
            )
            .into_root_relative(&config.root),
        );
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::rules::RULES;

    fn all_off(production: bool) -> ResolvedConfig {
        let mut config = fallow_config::FallowConfig::default().resolve(
            std::path::PathBuf::from("/project"),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        config.runtime = config
            .runtime
            .with_value(fallow_config::ResolvedConfigFlags::PRODUCTION, production);
        let off = serde_json::Map::from_iter(
            RULES
                .iter()
                .filter(|row| row.surface().is_some())
                .map(|row| row.code)
                .map(|key| (key.to_owned(), serde_json::json!("off"))),
        );
        let project: fallow_config::FallowConfig =
            serde_json::from_value(serde_json::json!({"rules":off})).expect("rules deserialize");
        config.rules = project.rules;
        config
    }

    fn rules_of(diagnostics: &[WorkspaceDiagnostic]) -> Vec<(&str, &str)> {
        diagnostics
            .iter()
            .filter_map(|diagnostic| diagnostic.kind.requested_rule_off())
            .collect()
    }

    #[test]
    fn individual_rules_and_groups_name_only_requested_checks() {
        let config = all_off(false);
        let dev = RuleSet::empty().with(Rule::UnusedDevDependency);
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(&config, dev, true)),
            [(
                "unused-dev-dependency",
                "--only-rules unused-dev-dependency"
            )]
        );
        assert!(requested_rule_off_diagnostics(&config, dev, false).is_empty());
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(
                &all_off(true),
                Selector::UnusedDeps.rules(),
                true
            )),
            [("unused-dependency", "--only-rules unused-deps")]
        );
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(
                &config,
                fallow_types::rules::resolve_rule_names(
                    ["cycles", "boundaries", "policy-violation"],
                    RuleSurface::Architecture
                )
                .unwrap(),
                true
            )),
            [
                ("circular-dependency", "--only-rules cycles"),
                ("re-export-cycle", "--only-rules cycles"),
                ("package-cycle", "--only-rules cycles"),
                ("boundary-violation", "--only-rules boundaries"),
                ("boundary-coverage", "--only-rules boundaries"),
                ("boundary-call-violation", "--only-rules boundaries"),
                ("policy-violation", "--only-rules policy-violation")
            ]
        );
    }

    #[test]
    fn active_rules_and_implicit_requests_are_silent() {
        let mut config = all_off(false);
        config.rules.unused_files = Severity::Warn;
        assert!(requested_rule_off_diagnostics(&config, RuleSet::empty(), true).is_empty());
        assert!(
            requested_rule_off_diagnostics(&config, Selector::UnusedFiles.rules(), true).is_empty()
        );
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(
                &config,
                Selector::StaleSuppressions.rules(),
                true
            )),
            [("stale-suppression", "--only-rules suppressions")]
        );
    }
}
