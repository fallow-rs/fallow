//! The severity that a run uses for a rule. It can differ from the severity
//! in the config file.
//!
//! The analysis calls the functions of this module and of the settings that
//! it names, so the decision that `fallow config show --resolved` prints and
//! the severity of a finding have one source.

use fallow_types::rules::{RULES, Rule};
use serde::Serialize;

use super::{AuditConfig, AuditGate, ResolvedConfig, RulesConfig, Severity};
use crate::CommandKind;

/// The config key of the severity that an audit gives to a clone group. It is
/// a severity of `rules` that is not in the rule table.
const INTRODUCED_CLONE_GROUP: &str = "introduced-clone-group";

/// Why a run does not use the configured severity of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleSeverityReason {
    /// Type-aware analysis turns the rule on, because the config does not set
    /// it.
    TypeAware,
    /// The rule does not run in production mode.
    Production,
    /// The rule runs only in production mode.
    RequiresProduction,
    /// The config has no setting that lets the rule report a finding.
    NotConfigured,
    /// Only an audit uses the severity of this rule.
    AuditOnly,
    /// An audit uses the severity of `introduced-clone-group` instead.
    IntroducedCloneGroup,
}

/// The findings that get another severity than the other findings of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleSeverityCondition {
    /// Complete type-aware evidence confirms the finding.
    TypeAwareConfirmed,
    /// Type-aware analysis is on, and the run finds no companion.
    NoTypeAwareCompanion,
    /// An entry of `bannedDependencies` gives the finding.
    BannedDependency,
    /// A rule of a rule pack sets its own severity.
    RulePackSeverity,
    /// The change weakens a rule that is stricter in the base config.
    StricterBaseConfig,
    /// The finding is in a test file.
    TestFile,
    /// The finding exceeds only the CRAP limit, and Fallow estimated its
    /// coverage.
    EstimatedCoverage,
}

/// The severity of the findings of a rule that meet one condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuleSeverityException {
    /// The findings that get this severity: `type-aware-confirmed` (complete
    /// type-aware evidence confirms the finding), `no-type-aware-companion`
    /// (all findings, when the run finds no companion), `banned-dependency`
    /// (an entry of `bannedDependencies` gives the finding),
    /// `rule-pack-severity` (the rule pack sets this severity),
    /// `stricter-base-config` (the change weakens a rule of the base config),
    /// `test-file` (the finding is in a test file) or `estimated-coverage`
    /// (the finding exceeds only the CRAP limit, with estimated coverage). A
    /// later version can add values.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub when: RuleSeverityCondition,
    /// The severity of these findings. Absent for `stricter-base-config`,
    /// because the base config gives the severity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
}

/// The severity of one rule in the run that `fallow config show --resolved`
/// describes, before `overrides`. That run has the command of `--for`, and the
/// flags and environment variables of this call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuleDecision {
    /// The severity of a finding of this rule, unless an entry of
    /// `exceptions` applies to the finding. `off` when the rule reports
    /// nothing in this run.
    pub severity: Severity,
    /// The severity of the config file, or the default of the rule. `off` for
    /// a security rule that the config does not set: `fallow security` has
    /// its own default for it.
    pub configured_severity: Severity,
    /// Why `severity` is not `configured_severity`: `type-aware` (type-aware
    /// analysis turns the rule on), `production` (the rule does not run in
    /// production mode), `requires-production` (the rule runs only in
    /// production mode), `not-configured` (the config has no setting that
    /// lets the rule report a finding), `audit-only` (only an audit uses this
    /// severity) or `introduced-clone-group` (an audit uses the severity of
    /// that rule instead). A later version can add values. Absent when both
    /// severities are equal.
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RuleSeverityReason>,
    /// The findings that can get another severity. Absent when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<RuleSeverityException>,
}

/// The settings that a decision needs from one run.
#[derive(Debug, Clone, Copy)]
pub struct RuleRunContext<'a> {
    /// The command of the run.
    pub command: CommandKind,
    /// Whether the dead-code analysis runs in production mode.
    pub production: bool,
    /// Whether the run uses type-aware analysis.
    pub type_aware: bool,
    /// The resolved config of the run.
    pub config: &'a ResolvedConfig,
}

/// The reason why `rule` does not run in this production mode, or `None` when
/// it runs.
#[must_use]
pub const fn production_exclusion(rule: Rule, production: bool) -> Option<RuleSeverityReason> {
    match rule {
        Rule::TypeOnlyDependency if !production => Some(RuleSeverityReason::RequiresProduction),
        Rule::TestOnlyDependency | Rule::UnusedDevDependency | Rule::UnusedOptionalDependency
            if production =>
        {
            Some(RuleSeverityReason::Production)
        }
        _ => None,
    }
}

impl AuditConfig {
    /// Whether this config lets complexity findings in test files fail the
    /// audit.
    #[must_use]
    pub fn gates_test_files(&self) -> bool {
        self.gate_test_files.unwrap_or(false)
    }
}

impl AuditGate {
    /// Whether a finding that exceeds only the CRAP limit, with estimated
    /// coverage, gets the severity `warn`.
    #[must_use]
    pub const fn lowers_estimated_crap(self) -> bool {
        matches!(self, Self::NewOnly)
    }
}

impl ResolvedConfig {
    /// Whether the config has the setting without which `rule` cannot report
    /// a finding. `true` for a rule that needs no setting.
    #[must_use]
    pub fn has_settings_for(&self, rule: Rule) -> bool {
        match rule {
            Rule::BoundaryViolation => !self.boundaries.is_empty(),
            Rule::BoundaryCallViolation => !self.boundaries.calls_forbidden_by_zone.is_empty(),
            Rule::BoundaryCoverage => self.boundaries.coverage.require_all_files,
            Rule::PolicyViolation => {
                !self.rule_packs.is_empty() || !self.banned_dependencies.is_empty()
            }
            Rule::LongFile => self.health.file_lines_check_enabled(),
            _ => true,
        }
    }

    /// The other severities that a `policy-violation` finding can have.
    fn policy_exceptions(&self, master: Severity) -> Vec<RuleSeverityException> {
        let banned = self.banned_dependencies.entries.values().map(|entry| {
            let severity = entry.to_rule().severity_or_default();
            (RuleSeverityCondition::BannedDependency, severity)
        });
        let packs = self.rule_packs.iter().flat_map(|pack| {
            pack.rules.iter().map(|rule| {
                let severity = rule.effective_severity(master);
                (RuleSeverityCondition::RulePackSeverity, severity)
            })
        });
        let mut exceptions: Vec<RuleSeverityException> = Vec::new();
        for (when, severity) in banned.chain(packs) {
            let exception = RuleSeverityException {
                when,
                severity: Some(severity),
            };
            if severity != Severity::Off && severity != master && !exceptions.contains(&exception) {
                exceptions.push(exception);
            }
        }
        exceptions
    }
}

impl RuleRunContext<'_> {
    /// Why the run reports nothing for `rule`, although its severity is not
    /// `off`.
    fn exclusion(&self, rule: Rule) -> Option<RuleSeverityReason> {
        let audit = self.command == CommandKind::Audit;
        if rule.descriptor().docs_category == "audit" && !audit {
            return Some(RuleSeverityReason::AuditOnly);
        }
        if rule == Rule::CodeDuplication && audit {
            return Some(RuleSeverityReason::IntroducedCloneGroup);
        }
        production_exclusion(rule, self.production).or_else(|| {
            (!self.config.has_settings_for(rule)).then_some(RuleSeverityReason::NotConfigured)
        })
    }

    /// The findings of `rule` that do not get its severity in `run`.
    fn exceptions(&self, rule: Rule, run: &RulesConfig) -> Vec<RuleSeverityException> {
        let severity = run.severity_for_kind(rule);
        if rule == Rule::PolicyViolation && severity != Severity::Off {
            return self.config.policy_exceptions(severity);
        }
        let mut exceptions = Vec::new();
        let mut push = |when, other| {
            if other != severity {
                exceptions.push(RuleSeverityException {
                    when,
                    severity: Some(other),
                });
            }
        };
        if self.type_aware {
            if rule == Rule::UnusedClassMember {
                push(
                    RuleSeverityCondition::TypeAwareConfirmed,
                    run.confirmed_class_member_severity(),
                );
            }
            let mut capped = run.clone();
            capped.cap_semantic_refinable_at_warn();
            push(
                RuleSeverityCondition::NoTypeAwareCompanion,
                capped.severity_for_kind(rule),
            );
        }
        if self.command != CommandKind::Audit {
            return exceptions;
        }
        let complexity = matches!(
            rule,
            Rule::HighCyclomaticComplexity
                | Rule::HighCognitiveComplexity
                | Rule::HighCrapScore
                | Rule::LongFile
        );
        if severity == Severity::Error {
            if complexity && !self.config.audit.gates_test_files() {
                push(RuleSeverityCondition::TestFile, Severity::Warn);
            }
            if rule == Rule::HighCrapScore && self.config.audit.gate.lowers_estimated_crap() {
                push(RuleSeverityCondition::EstimatedCoverage, Severity::Warn);
            }
        }
        if rule == Rule::WeakenedTest && severity != Severity::Error {
            exceptions.push(RuleSeverityException {
                when: RuleSeverityCondition::StricterBaseConfig,
                severity: None,
            });
        }
        exceptions
    }
}

impl RulesConfig {
    /// Set the defaults of a type-aware run: `private-type-leak` is `warn`
    /// when the config does not set it.
    pub fn apply_type_aware_defaults(&mut self) {
        if self.private_type_leaks == Severity::Off && !self.private_type_leaks_configured {
            self.private_type_leaks = Severity::Warn;
        }
    }

    /// The severity of an unused class member that complete type-aware
    /// evidence confirms: `error`, unless the config sets the rule.
    #[must_use]
    pub fn confirmed_class_member_severity(&self) -> Severity {
        if self.unused_class_members == Severity::Warn && !self.unused_class_members_configured {
            Severity::Error
        } else {
            self.unused_class_members
        }
    }

    /// The decision for each rule code that has a severity in a run, and for
    /// `introduced-clone-group`. The inventory rules `feature-flag` and
    /// `shared-state` have none. `self` must come from a loaded config file,
    /// because a serialized config does not keep which rules the file sets.
    pub fn decisions<'a>(
        &'a self,
        run: &'a RuleRunContext<'a>,
    ) -> impl Iterator<Item = (&'static str, RuleDecision)> + 'a {
        let mut rules = self.clone();
        if run.type_aware {
            rules.apply_type_aware_defaults();
        }
        let clone_group = decision(
            self.introduced_clone_group,
            self.introduced_clone_group,
            (run.command != CommandKind::Audit).then_some(RuleSeverityReason::AuditOnly),
            Vec::new,
        );
        RULES
            .iter()
            .filter(|row| !row.inventory)
            .map(move |row| {
                let decision = decision(
                    self.severity_for_kind(row.rule),
                    rules.severity_for_kind(row.rule),
                    run.exclusion(row.rule),
                    || run.exceptions(row.rule, &rules),
                );
                (row.code, decision)
            })
            .chain(std::iter::once((INTRODUCED_CLONE_GROUP, clone_group)))
    }
}

/// The decision for one rule. `exclusion` tells why the run reports nothing
/// for a rule that is not `off`.
fn decision(
    configured_severity: Severity,
    severity: Severity,
    exclusion: Option<RuleSeverityReason>,
    exceptions: impl FnOnce() -> Vec<RuleSeverityException>,
) -> RuleDecision {
    if let Some(reason) = exclusion {
        return RuleDecision {
            severity: Severity::Off,
            configured_severity,
            reason: (configured_severity != Severity::Off).then_some(reason),
            exceptions: Vec::new(),
        };
    }
    RuleDecision {
        severity,
        configured_severity,
        reason: (severity != configured_severity).then_some(RuleSeverityReason::TypeAware),
        exceptions: exceptions(),
    }
}
