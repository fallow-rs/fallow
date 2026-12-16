//! The `overrides` rules that cannot change a result (issue #4065).
//!
//! Fallow reads only the top-level severity of a project-level rule. The
//! detector of a base-gated rule runs only when the top-level rule is on.
//! The engine lists its project-level findings in `effective_severity.rs`,
//! and a test there fails when that list and [`PROJECT_LEVEL_RULES`] differ.

use fallow_types::workspace::{OVERRIDE_REASON_BASE_RULE_OFF, OVERRIDE_REASON_PROJECT_LEVEL};

use super::ResolvedConfig;
use super::rules::{PartialRulesConfig, RulesConfig, Severity};

type OverrideSeverity = fn(&PartialRulesConfig) -> Option<Severity>;
type TopLevelSeverity = fn(&RulesConfig) -> Severity;

/// Each row is the canonical rule name, whether `ignoreDependencies` or
/// `--only-rules unused-deps` concerns the rule, and the override field of the rule.
const PROJECT_LEVEL_RULES: [(&str, bool, OverrideSeverity); 11] = [
    ("unused-dependency", true, |r| r.unused_dependencies),
    ("unused-dev-dependency", true, |r| r.unused_dev_dependencies),
    ("unused-optional-dependency", true, |r| {
        r.unused_optional_dependencies
    }),
    ("unlisted-dependency", true, |r| r.unlisted_dependencies),
    ("unlisted-binary", false, |r| r.unlisted_binaries),
    ("type-only-dependency", true, |r| r.type_only_dependencies),
    ("test-only-dependency", true, |r| r.test_only_dependencies),
    ("dev-dependency-in-production", true, |r| {
        r.dev_dependencies_in_production
    }),
    ("duplicate-export", false, |r| r.duplicate_exports),
    ("re-export-cycle", false, |r| r.re_export_cycle),
    ("unused-catalog-entry", false, |r| r.unused_catalog_entries),
];

/// The rules for which a run confirms that an override does not start the
/// detector when the top-level rule is off. A rule joins this list only after
/// a fixture gives a finding with the rule on and none with the override.
/// The list excludes security rules, because `fallow security` starts its
/// detector by itself.
const BASE_GATED_RULES: [(&str, OverrideSeverity, TopLevelSeverity); 19] = [
    ("unused-file", |r| r.unused_files, |r| r.unused_files),
    ("unused-export", |r| r.unused_exports, |r| r.unused_exports),
    ("unused-type", |r| r.unused_types, |r| r.unused_types),
    (
        "private-type-leak",
        |r| r.private_type_leaks,
        |r| r.private_type_leaks,
    ),
    (
        "unused-enum-member",
        |r| r.unused_enum_members,
        |r| r.unused_enum_members,
    ),
    (
        "unused-class-member",
        |r| r.unused_class_members,
        |r| r.unused_class_members,
    ),
    (
        "unresolved-import",
        |r| r.unresolved_imports,
        |r| r.unresolved_imports,
    ),
    (
        "circular-dependency",
        |r| r.circular_dependencies,
        |r| r.circular_dependencies,
    ),
    (
        "deprecated-export-in-use",
        |r| r.deprecated_exports_in_use,
        |r| r.deprecated_exports_in_use,
    ),
    (
        "boundary-violation",
        |r| r.boundary_violation,
        |r| r.boundary_violation,
    ),
    (
        "boundary-coverage",
        |r| r.boundary_coverage,
        |r| r.boundary_coverage,
    ),
    (
        "boundary-call-violation",
        |r| r.boundary_call_violation,
        |r| r.boundary_call_violation,
    ),
    ("untested-file", |r| r.untested_file, |r| r.untested_file),
    (
        "untested-export",
        |r| r.untested_export,
        |r| r.untested_export,
    ),
    (
        "css-token-drift",
        |r| r.css_token_drift,
        |r| r.css_token_drift,
    ),
    (
        "css-duplicate-block",
        |r| r.css_duplicate_block,
        |r| r.css_duplicate_block,
    ),
    (
        "css-selector-complexity",
        |r| r.css_selector_complexity,
        |r| r.css_selector_complexity,
    ),
    (
        "css-dead-surface",
        |r| r.css_dead_surface,
        |r| r.css_dead_surface,
    ),
    (
        "css-broken-reference",
        |r| r.css_broken_reference,
        |r| r.css_broken_reference,
    ),
];

/// One `overrides` rule that cannot change the result of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IneffectiveOverrideRule {
    /// The rule code.
    pub rule: &'static str,
    /// The `overrides[].files` globs, as written in the config.
    pub files: Vec<String>,
    /// The `override-rule-ineffective` reason token.
    pub reason: &'static str,
    /// Whether the rule is a dependency rule, so that a run without
    /// dependency findings has no use for the entry.
    pub dependency_rule: bool,
}

/// The canonical names of the project-level rules that `rules` sets.
#[must_use]
pub fn project_level_override_rules(rules: &PartialRulesConfig) -> Vec<&'static str> {
    PROJECT_LEVEL_RULES
        .iter()
        .filter(|(_, _, severity)| severity(rules).is_some())
        .map(|(name, _, _)| *name)
        .collect()
}

impl ResolvedConfig {
    /// The `overrides` rules that cannot change a result of this config, in
    /// config order. Equal `(rule, files, reason)` entries appear once,
    /// because a merged config has no user-visible index to tell them apart.
    ///
    /// Read this after CLI flags changed `rules`: a flag such as
    /// `--only-rules private-type-leak` starts the detector, and the override then works.
    #[must_use]
    pub fn ineffective_override_rules(&self) -> Vec<IneffectiveOverrideRule> {
        let mut entries: Vec<IneffectiveOverrideRule> = Vec::new();
        for entry in &self.overrides {
            let project_level = PROJECT_LEVEL_RULES
                .iter()
                .filter(|(_, _, severity)| severity(&entry.rules).is_some())
                .map(|(name, dependency_rule, _)| IneffectiveOverrideRule {
                    rule: name,
                    files: entry.files.clone(),
                    reason: OVERRIDE_REASON_PROJECT_LEVEL,
                    dependency_rule: *dependency_rule,
                });
            let base_off = BASE_GATED_RULES
                .iter()
                .filter(|(_, severity, top_level)| {
                    top_level(&self.rules) == Severity::Off
                        && severity(&entry.rules).is_some_and(|value| value != Severity::Off)
                })
                .map(|(name, _, _)| IneffectiveOverrideRule {
                    rule: name,
                    files: entry.files.clone(),
                    reason: OVERRIDE_REASON_BASE_RULE_OFF,
                    dependency_rule: false,
                });
            for candidate in project_level.chain(base_off) {
                if !entries.contains(&candidate) {
                    entries.push(candidate);
                }
            }
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_tables_share_no_rule() {
        for (name, _, _) in PROJECT_LEVEL_RULES {
            assert!(
                !BASE_GATED_RULES.iter().any(|(base, _, _)| *base == name),
                "{name} would get two reasons"
            );
        }
    }
}
