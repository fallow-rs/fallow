//! The requested checks that did not run because their rule is off, as
//! `workspace_diagnostics[]` entries (issues #4067 and #6716).

use crate::health::{HealthExecutionFlags, HealthExecutionOptions};
use fallow_config::{
    ResolvedConfig, RulesConfig, Severity, WorkspaceDiagnostic, WorkspaceDiagnosticKind,
};
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::ModuleInfo;
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{Rule, RuleSet, RuleSurface, Selector, rule_group};

/// The security and health rules that are off at the top level and that
/// `overrides` turns on for one or more of `files`.
///
/// Only the rules that Fallow resolves for the path of each finding can run
/// then: the security rules, the complexity rules and
/// `invalid-threshold-override`. For the other rules of these commands, the
/// top-level `off` stops the detector.
#[must_use]
pub fn rules_run_by_overrides(config: &ResolvedConfig, files: &[DiscoveredFile]) -> RuleSet {
    let resolved_per_path = RuleSurface::Security
        .rules()
        .union(rule_group("complexity").unwrap_or_default())
        .with(Rule::InvalidThresholdOverride);
    raised_by_overrides(config, files, resolved_per_path)
}

/// The rules of `requested` that are off at the top level and that a
/// dead-code or duplication run still checks, because `overrides` turns them
/// on for one or more of `files`. `surface` is the command.
#[must_use]
pub fn requested_rules_run_by_overrides(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    requested: RuleSet,
    surface: RuleSurface,
) -> RuleSet {
    if requested.is_empty() || config.overrides.is_empty() {
        return RuleSet::empty();
    }
    let mut stopped = RuleSet::empty();
    if surface == RuleSurface::DeadCode {
        // An override starts `stale-suppression` only for the markers that
        // clone detection checks.
        stopped = stopped.with(Rule::StaleSuppression);
        // The detectors of these rules do not start in production mode.
        if config.production() {
            stopped = stopped
                .with(Rule::LowSignalTest)
                .with(Rule::TestOnlyExport)
                .with(Rule::TestOnlyFile);
        }
    }
    let started = fallow_config::rules_that_an_override_starts()
        .intersection(surface.rules())
        .difference(stopped);
    raised_by_overrides(config, files, requested.intersection(started))
}

/// The rules of `candidates` that are off at the top level and on for one or
/// more of `files`. The entries apply in order, as for a finding, so a later
/// entry can turn a rule off again.
fn raised_by_overrides(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    candidates: RuleSet,
) -> RuleSet {
    let off = |rules: &RulesConfig, rule: Rule| rules.severity_for_kind(rule) == Severity::Off;
    let raised = candidates
        .iter()
        .filter(|rule| off(&config.rules, *rule))
        .filter(|rule| {
            config.overrides.iter().any(|entry| {
                let mut rules = config.rules.clone();
                rules.apply_partial(&entry.rules);
                !off(&rules, *rule)
            })
        })
        .fold(RuleSet::empty(), RuleSet::with);
    let mut running = RuleSet::empty();
    for file in files {
        let pending = raised.difference(running);
        if pending.is_empty() {
            break;
        }
        let rules = config.resolve_rules_for_path(&file.path);
        running = pending
            .iter()
            .filter(|rule| !off(&rules, *rule))
            .fold(running, RuleSet::with);
    }
    running
}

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
/// Exclusions and default runs have no explicit requests. `run_by_overrides`
/// has the result of [`rules_run_by_overrides`] or
/// [`requested_rules_run_by_overrides`] for a request that can name such a
/// rule, else it is empty.
#[must_use]
pub fn requested_rule_off_diagnostics(
    config: &ResolvedConfig,
    requested: RuleSet,
    run_by_overrides: RuleSet,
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
            || run_by_overrides.contains(rule)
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
                    rules: Vec::new(),
                },
            )
            .into_root_relative(&config.root),
        );
    }
    diagnostics
}

/// One request for every rule of a family: a detector flag or a command.
struct FamilyRequest {
    name: &'static str,
    flag: &'static str,
    rules: RuleSet,
    /// The request itself turns on the coverage rules that the config leaves unset.
    enables_unset: bool,
    /// The rules that run although they are off at the top level, or that
    /// have nothing to check in this project.
    facts: FamilyFacts,
}

/// The project facts that decide which rules of a family can report.
#[derive(Clone, Copy)]
struct FamilyFacts {
    run_by_overrides: RuleSet,
    has_threshold_overrides: bool,
}

impl FamilyRequest {
    fn can_report(&self, config: &ResolvedConfig, rule: Rule) -> bool {
        if rule == Rule::InvalidThresholdOverride && !self.facts.has_threshold_overrides {
            return false;
        }
        if self.enables_unset {
            return !config.rules.explicitly_disabled.contains(rule);
        }
        config.rules.severity_for_kind(rule) != Severity::Off
            || self.facts.run_by_overrides.contains(rule)
    }

    /// The entry of the request when the config turns off each rule that it
    /// can report. A rule that is off by default does not count as turned off.
    fn diagnostic(
        &self,
        config: &ResolvedConfig,
        selected: RuleSet,
    ) -> Option<WorkspaceDiagnostic> {
        let eligible = self.rules.intersection(selected);
        if eligible.iter().any(|rule| self.can_report(config, rule)) {
            return None;
        }
        let disabled = eligible.intersection(config.rules.explicitly_disabled);
        (!disabled.is_empty()).then(|| {
            WorkspaceDiagnostic::new(
                &config.root,
                config.root.clone(),
                WorkspaceDiagnosticKind::RequestedRuleOff {
                    rule: self.name.to_owned(),
                    flag: self.flag.to_owned(),
                    rules: disabled
                        .iter()
                        .map(|rule| rule.descriptor().code.to_owned())
                        .collect(),
                },
            )
            .into_root_relative(&config.root)
        })
    }
}

/// The requested rules that a health run did not check: the entries of an
/// explicit rule selection, or the entries of the command and its detector
/// flags.
#[must_use]
pub fn health_run_diagnostics(
    config: &ResolvedConfig,
    options: &HealthExecutionOptions<'_>,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
) -> Vec<WorkspaceDiagnostic> {
    let run_by_overrides = rules_run_by_overrides(config, files);
    let mut diagnostics = requested_rule_off_diagnostics(
        config,
        options.selection.explicit(),
        run_by_overrides,
        true,
    );
    diagnostics.extend(health_family_off_diagnostics(
        config,
        options,
        run_by_overrides,
        modules,
    ));
    diagnostics
}

/// Report a standalone `fallow health` run, or each of its detector flags,
/// for which the config turned off every rule. An explicit rule selection
/// reports its own entries, see [`requested_rule_off_diagnostics`].
fn health_family_off_diagnostics(
    config: &ResolvedConfig,
    options: &HealthExecutionOptions<'_>,
    run_by_overrides: RuleSet,
    modules: &[ModuleInfo],
) -> Vec<WorkspaceDiagnostic> {
    let (flags, selection) = (options.flags, options.selection);
    if !flags.contains(HealthExecutionFlags::STANDALONE) || !selection.explicit().is_empty() {
        return Vec::new();
    }
    let facts = FamilyFacts {
        run_by_overrides,
        has_threshold_overrides: !config.health.threshold_overrides.is_empty()
            || modules
                .iter()
                .any(|module| !module.inline_threshold_overrides().is_empty()),
    };
    let coverage = rule_group("coverage-gaps").unwrap_or_default();
    let complexity = rule_group("complexity")
        .unwrap_or_default()
        .with(Rule::InvalidThresholdOverride);
    let css = RuleSurface::Health
        .rules()
        .difference(coverage)
        .difference(complexity);
    let section = flags.contains(HealthExecutionFlags::SECTION_SELECTED);
    // Runtime coverage has findings that no rule controls.
    let whole_command = !section
        && !flags.contains(HealthExecutionFlags::CSS)
        && options.runtime_coverage.is_none();
    let requests = [
        (
            section && flags.contains(HealthExecutionFlags::COMPLEXITY),
            "complexity",
            "--complexity",
            complexity,
        ),
        (
            flags.contains(HealthExecutionFlags::COVERAGE_GAPS),
            "coverage-gaps",
            "--coverage-gaps",
            coverage,
        ),
        (
            flags.contains(HealthExecutionFlags::CSS),
            "css",
            "--css",
            css,
        ),
        (
            whole_command,
            "health",
            "fallow health",
            complexity.union(coverage),
        ),
    ];
    requests
        .into_iter()
        .filter(|(requested, ..)| *requested)
        .filter_map(|(_, name, flag, rules)| {
            FamilyRequest {
                name,
                flag,
                rules,
                enables_unset: name == "coverage-gaps",
                facts,
            }
            .diagnostic(config, selection.selected())
        })
        .collect()
}

/// Report a `fallow security` run for which the config turned off every rule.
#[must_use]
pub fn security_family_off_diagnostic(
    config: &ResolvedConfig,
    selection: Selection<RuleSet>,
    run_by_overrides: RuleSet,
) -> Option<WorkspaceDiagnostic> {
    if !selection.explicit().is_empty() {
        return None;
    }
    FamilyRequest {
        name: "security",
        flag: "fallow security",
        rules: RuleSurface::Security.rules(),
        enables_unset: false,
        facts: FamilyFacts {
            run_by_overrides,
            has_threshold_overrides: false,
        },
    }
    .diagnostic(config, selection.selected())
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
            .map(|(rule, flag, _)| (rule, flag))
            .collect()
    }

    #[test]
    fn individual_rules_and_groups_name_only_requested_checks() {
        let config = all_off(false);
        let dev = RuleSet::empty().with(Rule::UnusedDevDependency);
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(
                &config,
                dev,
                RuleSet::empty(),
                true
            )),
            [(
                "unused-dev-dependency",
                "--only-rules unused-dev-dependency"
            )]
        );
        assert!(requested_rule_off_diagnostics(&config, dev, RuleSet::empty(), false).is_empty());
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(
                &all_off(true),
                Selector::UnusedDeps.rules(),
                RuleSet::empty(),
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
                RuleSet::empty(),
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
        assert!(
            requested_rule_off_diagnostics(&config, RuleSet::empty(), RuleSet::empty(), true)
                .is_empty()
        );
        assert!(
            requested_rule_off_diagnostics(
                &config,
                Selector::UnusedFiles.rules(),
                RuleSet::empty(),
                true
            )
            .is_empty()
        );
        assert_eq!(
            rules_of(&requested_rule_off_diagnostics(
                &config,
                Selector::StaleSuppressions.rules(),
                RuleSet::empty(),
                true
            )),
            [("stale-suppression", "--only-rules suppressions")]
        );
    }
}
