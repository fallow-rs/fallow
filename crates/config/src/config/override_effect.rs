//! The `overrides` rules that cannot change a result (issue #4065).
//!
//! [`OVERRIDE_EFFECTS`] gives each rule of the registry one class. The engine
//! lists its project-level findings in `effective_severity.rs`, and a test
//! there fails when that list and the project-level class differ.

use fallow_types::rules::{RULES, Rule, RuleSet};
use fallow_types::workspace::{OVERRIDE_REASON_BASE_RULE_OFF, OVERRIDE_REASON_PROJECT_LEVEL};

use super::ResolvedConfig;
use super::rules::{PartialRulesConfig, Severity};

/// What an `overrides` entry can change for a rule.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OverrideEffect {
    /// Fallow reads only the top-level severity. `dependency` is true when
    /// `ignoreDependencies` or `--only-rules unused-deps` concerns the rule.
    ProjectLevel { dependency: bool },
    /// The detector runs only when the top-level rule is on. A rule gets this
    /// class only after a fixture gives a finding with the rule on and none
    /// with the override, in each command that reports the rule.
    NeedsTopLevelRule,
    /// An override can also turn the rule on, in one command or more.
    PerFile,
}

/// The class of each rule, in the order of the reported entries. A `--lean`
/// report keeps only the first entry, so the order is part of the output.
///
/// The security rules and the inventories (`fallow flags` and shared state)
/// have no class. `fallow security` starts its detectors by itself, and the
/// inventories read no severity.
const OVERRIDE_EFFECTS: &[(OverrideEffect, &[Rule])] = &[
    (
        OverrideEffect::ProjectLevel { dependency: true },
        &[
            Rule::UnusedDependency,
            Rule::UnusedDevDependency,
            Rule::UnusedOptionalDependency,
            Rule::UnlistedDependency,
        ],
    ),
    (
        OverrideEffect::ProjectLevel { dependency: false },
        &[Rule::UnlistedBinary],
    ),
    (
        OverrideEffect::ProjectLevel { dependency: true },
        &[
            Rule::TypeOnlyDependency,
            Rule::TestOnlyDependency,
            Rule::DevDependencyInProduction,
        ],
    ),
    (
        OverrideEffect::ProjectLevel { dependency: false },
        &[
            Rule::DuplicateExport,
            Rule::ReExportCycle,
            Rule::UnusedCatalogEntry,
            Rule::UnconsumedWorkspaceExport,
            Rule::UnusedPackageImport,
            Rule::MissingPackageTarget,
        ],
    ),
    (
        OverrideEffect::NeedsTopLevelRule,
        &[
            Rule::UnusedFile,
            Rule::UnusedExport,
            Rule::UnusedType,
            Rule::PrivateTypeLeak,
            Rule::UnusedEnumMember,
            Rule::UnusedClassMember,
            Rule::UnresolvedImport,
            Rule::CircularDependency,
            Rule::DeprecatedExportInUse,
            Rule::BoundaryViolation,
            Rule::BoundaryCoverage,
            Rule::BoundaryCallViolation,
            Rule::UntestedFile,
            Rule::UntestedExport,
            Rule::CssTokenDrift,
            Rule::CssDuplicateBlock,
            Rule::CssSelectorComplexity,
            Rule::CssDeadSurface,
            Rule::CssBrokenReference,
            Rule::UnusedNamespaceMember,
            Rule::UnusedProtectedClassMember,
            Rule::NamespaceEscape,
            Rule::UnusedStoreMember,
            Rule::UnprovidedInject,
            Rule::UnrenderedComponent,
            Rule::UnusedComponentProp,
            Rule::UnusedComponentEmit,
            Rule::UnusedComponentInput,
            Rule::UnusedComponentOutput,
            Rule::UnusedSvelteEvent,
            Rule::UnusedEffectLayer,
            Rule::UnusedTaggedError,
            Rule::UnproducedCatchTag,
            Rule::UnusedServerAction,
            Rule::UnusedLoadDataKey,
            Rule::DuplicateExportAlias,
            Rule::PackageCycle,
            Rule::PolicyViolation,
            Rule::MissingSuppressionReason,
            Rule::EmptyCatalogGroup,
            Rule::UnresolvedCatalogReference,
            Rule::UnusedDependencyOverride,
            Rule::MisconfiguredDependencyOverride,
            Rule::InvalidClientExport,
            Rule::MixedClientServerBarrel,
            Rule::MisplacedDirective,
            Rule::RouteCollision,
            Rule::DynamicSegmentNameConflict,
        ],
    ),
    (
        OverrideEffect::PerFile,
        &[
            Rule::AbsentComponentProp,
            Rule::AddedDependency,
            Rule::AddedSuppression,
            Rule::CodeDuplication,
            Rule::ConstantParameter,
            Rule::DivergedCloneSibling,
            Rule::DroppedMappedColumn,
            Rule::DuplicatePropShape,
            Rule::HighCognitiveComplexity,
            Rule::HighCrapScore,
            Rule::HighCyclomaticComplexity,
            Rule::InvalidSuppressionMarker,
            Rule::InvalidThresholdOverride,
            Rule::LongFile,
            Rule::LowSignalTest,
            Rule::MissingUniqueConstraint,
            Rule::PropDrilling,
            // Clone detection checks its own markers for each file. The other
            // markers need the top-level rule.
            Rule::StaleSuppression,
            Rule::TestOnlyBranch,
            Rule::TestOnlyExport,
            Rule::TestOnlyFile,
            Rule::ThinWrapper,
            Rule::UnusedFrozenObjectMember,
            Rule::UnusedReturnKey,
            Rule::UnusedArgumentKey,
            Rule::AbsentComponentSlot,
            Rule::AbsentComponentListener,
            Rule::WeakenedTest,
            Rule::WriteOutsideTransaction,
        ],
    ),
];

const fn has_override_effect(rule: Rule) -> bool {
    let mut classes = OVERRIDE_EFFECTS;
    while let [(_, class_rules), rest @ ..] = classes {
        let mut class_rules = *class_rules;
        while let [class_rule, others @ ..] = class_rules {
            if *class_rule as u8 == rule as u8 {
                return true;
            }
            class_rules = others;
        }
        classes = rest;
    }
    false
}

// A rule without a class gives no diagnostic when its override does nothing
// (issue #7316), so a new rule does not compile before it has one.
const _: () = {
    let mut rows = RULES.as_slice();
    while let [row, rest @ ..] = rows {
        assert!(
            row.inventory
                || matches!(row.docs_category.as_bytes(), b"security")
                || has_override_effect(row.rule),
            "add the new rule to `OVERRIDE_EFFECTS`"
        );
        rows = rest;
    }
};

fn classified_rules() -> impl Iterator<Item = (OverrideEffect, Rule)> {
    OVERRIDE_EFFECTS
        .iter()
        .flat_map(|(effect, rules)| rules.iter().map(|rule| (*effect, *rule)))
}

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
    classified_rules()
        .filter(|(effect, rule)| {
            matches!(effect, OverrideEffect::ProjectLevel { .. })
                && rules.severity_for_kind(*rule).is_some()
        })
        .map(|(_, rule)| rule.descriptor().code)
        .collect()
}

/// The rules whose detector starts when only an override turns the rule on.
#[must_use]
pub fn rules_that_an_override_starts() -> RuleSet {
    classified_rules()
        .filter(|(effect, _)| *effect == OverrideEffect::PerFile)
        .fold(RuleSet::empty(), |rules, (_, rule)| rules.with(rule))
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
            for (effect, rule) in classified_rules() {
                let Some(severity) = entry.rules.severity_for_kind(rule) else {
                    continue;
                };
                let (reason, dependency_rule) = match effect {
                    OverrideEffect::ProjectLevel { dependency } => {
                        (OVERRIDE_REASON_PROJECT_LEVEL, dependency)
                    }
                    OverrideEffect::NeedsTopLevelRule
                        if severity != Severity::Off
                            && self.rules.severity_for_kind(rule) == Severity::Off =>
                    {
                        (OVERRIDE_REASON_BASE_RULE_OFF, false)
                    }
                    OverrideEffect::NeedsTopLevelRule | OverrideEffect::PerFile => continue,
                };
                let candidate = IneffectiveOverrideRule {
                    rule: rule.descriptor().code,
                    files: entry.files.clone(),
                    reason,
                    dependency_rule,
                };
                if !entries.contains(&candidate) {
                    entries.push(candidate);
                }
            }
        }
        entries
    }
}
