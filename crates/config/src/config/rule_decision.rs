//! The severity that a run uses for a rule. It can differ from the severity
//! in the config file.

use fallow_types::rules::{RULES, Rule};
use serde::Serialize;

use super::{RulesConfig, Severity};

/// The settings of a run that change the severity of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleRunMode {
    /// Whether the dead-code analysis runs in production mode.
    pub production: bool,
    /// Whether the run uses type-aware analysis.
    pub type_aware: bool,
}

/// Why a run does not use the configured severity of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RuleSeverityReason {
    /// Type-aware analysis is on, and the config does not set the rule. The
    /// severity changes, or a confirmed finding can get `confirmed_severity`.
    TypeAware,
    /// The rule does not run in production mode.
    Production,
    /// The rule runs only in production mode.
    RequiresProduction,
}

/// The severity of one rule in the run that `fallow config show --resolved`
/// describes, before `overrides`. That run has the command of `--for`, and the
/// flags and environment variables of this call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuleDecision {
    /// The severity that the run uses. Type-aware analysis that finds no
    /// companion lowers `error` to `warn` for the rules that it can disprove.
    /// This value does not include that change, because only the run finds it.
    pub severity: Severity,
    /// The severity of the config file, or the default of the rule. `fallow
    /// config show` prints this value.
    pub configured_severity: Severity,
    /// The severity that a finding can get instead of `severity`: a finding
    /// gets it only when complete type-aware evidence confirms the finding.
    /// Absent when no finding can get another severity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_severity: Option<Severity>,
    /// Why a finding can have another severity than `configured_severity`.
    /// Absent when each finding has that severity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RuleSeverityReason>,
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

    /// The decision for each rule that reports findings, in the order of the
    /// rule table. These rules must come from a loaded config file, because a
    /// serialized config does not keep which rules the file sets.
    pub fn decisions(&self, mode: RuleRunMode) -> impl Iterator<Item = (Rule, RuleDecision)> {
        let mut run = self.clone();
        if mode.type_aware {
            run.apply_type_aware_defaults();
        }
        RULES.iter().filter(|row| !row.inventory).map(move |row| {
            let configured_severity = self.severity_for_kind(row.rule);
            let excluded = production_exclusion(row.rule, mode.production)
                .filter(|_| configured_severity != Severity::Off);
            let severity = if excluded.is_some() {
                Severity::Off
            } else {
                run.severity_for_kind(row.rule)
            };
            let confirmed_severity = (mode.type_aware && row.rule == Rule::UnusedClassMember)
                .then(|| run.confirmed_class_member_severity())
                .filter(|confirmed| *confirmed != severity);
            let changed = severity != configured_severity || confirmed_severity.is_some();
            let decision = RuleDecision {
                severity,
                configured_severity,
                confirmed_severity,
                reason: excluded.or_else(|| changed.then_some(RuleSeverityReason::TypeAware)),
            };
            (row.rule, decision)
        })
    }
}
