//! Per-finding rule severity for dead-code results.
//!
//! One table in this module maps each dead-code finding to the rule that
//! decides its severity. Three consumers read it:
//!
//! - [`apply_effective_severities`] writes the severity onto each finding for
//!   the CI formats (SARIF, CodeClimate, GitHub annotations);
//! - `has_error_severity_findings` in `crates/engine/src/error_severity.rs`
//!   decides the exit code, the combined verdict and the audit `all` gate;
//! - the audit ledger in `crates/engine/src/audit/audit_keys.rs` decides the audit
//!   `new-only` gate.
//!
//! The rules of the table:
//!
//! - a file-scoped finding resolves `overrides[].rules` for its own path;
//! - a circular dependency takes the highest severity of the files in the
//!   cycle;
//! - a project-level finding (dependencies, catalog entries, duplicate
//!   exports, re-export cycles) uses the base rules.
//!
//! Empty catalog groups and dependency overrides are file-scoped: they sit on
//! the file that declares them (`pnpm-workspace.yaml` or a `package.json`), so
//! an override for that file decides.
//!
//! Policy violations carry their own `severity`. Prop-drilling resolves the
//! source hop and gates only at explicit error severity. Warning chains stay
//! advisory under strict flags. Thin-wrapper and duplicate-prop-shape follow the same policy.

use std::path::Path;

use fallow_config::{ResolvedConfig, RulesConfig, Severity};
use fallow_types::output_dead_code::{
    AbsentComponentPropFinding, BoundaryCallViolationFinding, BoundaryCoverageViolationFinding,
    BoundaryViolationFinding, CircularDependencyFinding, DeprecatedExportInUseFinding,
    DevDependencyInProductionFinding, DuplicateExportAliasFinding, DuplicateExportFinding,
    DuplicatePropShapeFinding, DynamicSegmentNameConflictFinding, EffectiveSeverity,
    EmptyCatalogGroupFinding, GatedFinding, InvalidClientExportFinding, LowSignalTestFinding,
    MisconfiguredDependencyOverrideFinding, MisplacedDirectiveFinding, MissingPackageTargetFinding,
    MissingUniqueConstraintFinding, MixedClientServerBarrelFinding, NamespaceEscapeFinding,
    PackageCycleFinding, PolicyViolationFinding, PrivateTypeLeakFinding, PropDrillingChainFinding,
    ReExportCycleFinding, ReachabilityCaveat, RouteCollisionFinding, TestOnlyDependencyFinding,
    TestOnlyExportFinding, TestOnlyFileFinding, ThinWrapperFinding, TypeOnlyDependencyFinding,
    UnconsumedWorkspaceExportFinding, UnlistedBinaryFinding, UnlistedDependencyFinding,
    UnprovidedInjectFinding, UnrenderedComponentFinding, UnresolvedCatalogReferenceFinding,
    UnresolvedImportFinding, UnusedCatalogEntryFinding, UnusedClassMemberFinding,
    UnusedComponentEmitFinding, UnusedComponentInputFinding, UnusedComponentOutputFinding,
    UnusedComponentPropFinding, UnusedDependencyFinding, UnusedDependencyOverrideFinding,
    UnusedDevDependencyFinding, UnusedEnumMemberFinding, UnusedExportFinding, UnusedFileFinding,
    UnusedFrozenObjectMemberFinding, UnusedLoadDataKeyFinding, UnusedNamespaceMemberFinding,
    UnusedOptionalDependencyFinding, UnusedPackageImportFinding, UnusedProtectedClassMemberFinding,
    UnusedServerActionFinding, UnusedStoreMemberFinding, UnusedSvelteEventFinding,
    UnusedTypeFinding, WriteOutsideTransactionFinding,
};
use fallow_types::output_dead_code::{
    UnproducedCatchTagFinding, UnusedEffectLayerFinding, UnusedTaggedErrorFinding,
};
use fallow_types::results::AbsentComponentListenerFinding;
use fallow_types::results::AbsentComponentSlotFinding;
use fallow_types::results::ConstantParameterFinding;
use fallow_types::results::UnusedArgumentKeyFinding;
use fallow_types::results::UnusedReturnKeyFinding;
use fallow_types::results::{AnalysisResults, PolicyViolationSeverity, StaleSuppression};

fn gate(severity: Severity) -> Option<EffectiveSeverity> {
    match severity {
        Severity::Error => Some(EffectiveSeverity::Error),
        Severity::Warn => Some(EffectiveSeverity::Warn),
        Severity::Off => None,
    }
}

/// Cap `Error` to `Warn` when a finding carries an incomplete-source caveat
/// from Flow syntax and warnings are not being promoted (`--fail-on-findings` / `--ci`).
fn cap_severity_for_caveats(
    severity: Severity,
    caveats: &[ReachabilityCaveat],
    source: &SeveritySource<'_>,
) -> Severity {
    if !source.cap_flow_caveats || source.promote_warns || severity != Severity::Error {
        return severity;
    }
    let has_incomplete_source = caveats.iter().any(|caveat| {
        matches!(
            caveat,
            ReachabilityCaveat::IncompleteFileAnalysis | ReachabilityCaveat::IncompleteImportGraph
        )
    });
    if has_incomplete_source {
        Severity::Warn
    } else {
        severity
    }
}

/// The rules that give a finding its severity.
#[derive(Clone, Copy)]
pub struct SeveritySource<'a> {
    base: &'a RulesConfig,
    overrides: Option<&'a ResolvedConfig>,
    promote_warns: bool,
    cap_flow_caveats: bool,
}

impl<'a> SeveritySource<'a> {
    /// The rules of `config`, with its `overrides` for file-scoped findings.
    #[must_use]
    pub(crate) fn from_config(config: &'a ResolvedConfig) -> Self {
        Self::new(&config.rules, Some(config), false)
    }

    /// Explicit base rules, with the `overrides` of `config` when it has any.
    ///
    /// `promote_warns` raises a `warn` that an override resolves to `error`.
    /// The caller promotes `base` itself.
    #[must_use]
    pub fn new(
        base: &'a RulesConfig,
        config: Option<&'a ResolvedConfig>,
        promote_warns: bool,
    ) -> Self {
        Self {
            base,
            overrides: config.filter(|config| !config.overrides.is_empty()),
            promote_warns,
            cap_flow_caveats: false,
        }
    }

    /// Cap Flow-caveated `error` findings to `warn` when `enabled` is true and
    /// `promote_warns` is false.
    #[must_use]
    pub(crate) const fn with_flow_caveat_cap(mut self, enabled: bool) -> Self {
        self.cap_flow_caveats = enabled;
        self
    }

    fn for_path(&self, path: &Path, rule: impl FnOnce(&RulesConfig) -> Severity) -> Severity {
        let Some(config) = self.overrides else {
            return rule(self.base);
        };
        let mut rules = config.resolve_rules_for_path(path);
        if self.promote_warns {
            promote_warns_to_errors(&mut rules);
            config.apply_semantic_refinable_cap(&mut rules);
        }
        rule(&rules)
    }

    fn project(&self, rule: fn(&RulesConfig) -> Severity) -> Severity {
        rule(self.base)
    }

    /// The base rule when no `overrides` apply, so every finding of a
    /// file-scoped kind has the same severity.
    fn uniform(&self, rule: fn(&RulesConfig) -> Severity) -> Option<Severity> {
        self.overrides.is_none().then(|| rule(self.base))
    }
}

/// A dead-code finding whose severity comes from the configured rules.
pub trait RuleSeverity {
    /// The severity of this finding under `source`.
    fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity;

    /// The severity that every finding of this kind has under `source`, or
    /// `None` when the severity can differ from finding to finding.
    ///
    /// The exit-code check reads this once per collection instead of once
    /// per finding.
    fn uniform_severity(_source: &SeveritySource<'_>) -> Option<Severity>
    where
        Self: Sized,
    {
        None
    }
}

macro_rules! file_scoped {
    ($($finding:ty => $path:ident . $field:ident, $rule:ident;)+) => {
        $(
            impl RuleSeverity for $finding {
                fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
                    source.for_path(&self.$path.$field, |rules| rules.$rule)
                }

                fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
                    source.uniform(|rules| rules.$rule)
                }
            }
        )+
    };
}

macro_rules! file_scoped_caveated {
    ($($finding:ty => $path:ident . $field:ident, $rule:ident;)+) => {
        $(
            impl RuleSeverity for $finding {
                fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
                    let severity = source.for_path(&self.$path.$field, |rules| rules.$rule);
                    cap_severity_for_caveats(severity, &self.reachability_caveats, source)
                }

                fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
                    if !source.cap_flow_caveats || source.promote_warns {
                        return source.uniform(|rules| rules.$rule);
                    }
                    match source.uniform(|rules| rules.$rule) {
                        Some(Severity::Off) => Some(Severity::Off),
                        _ => None,
                    }
                }
            }
        )+
    };
}

macro_rules! project_level {
    ($($finding:ty => $rule:ident $(@ $caveated:ident)?;)+) => {
        $(
            project_level!(@impl $finding => $rule $(@ $caveated)?);
        )+

        /// The rule fields of this list, for the test that compares it with
        /// the `override-rule-ineffective` table of `fallow-config`.
        #[cfg(test)]
        fn project_level_codes() -> Vec<String> {
            let rules = fallow_config::PartialRulesConfig {
                $($rule: Some(Severity::Warn),)+
                ..Default::default()
            };
            serde_json::to_value(rules).unwrap().as_object().unwrap().keys().cloned().collect()
        }
    };
    (@impl $finding:ty => $rule:ident @ caveated) => {
        impl RuleSeverity for $finding {
            fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
                let severity = source.project(|rules| rules.$rule);
                cap_severity_for_caveats(severity, &self.reachability_caveats, source)
            }

            fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
                if !source.cap_flow_caveats || source.promote_warns {
                    return Some(source.project(|rules| rules.$rule));
                }
                match source.project(|rules| rules.$rule) {
                    Severity::Off => Some(Severity::Off),
                    _ => None,
                }
            }
        }
    };
    (@impl $finding:ty => $rule:ident) => {
        impl RuleSeverity for $finding {
            fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
                source.project(|rules| rules.$rule)
            }

            fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
                Some(source.project(|rules| rules.$rule))
            }
        }
    };
}

file_scoped_caveated! {
    UnusedFileFinding => file.path, unused_files;
    UnusedExportFinding => export.path, unused_exports;
    UnusedTypeFinding => export.path, unused_types;
    UnusedEnumMemberFinding => member.path, unused_enum_members;
    UnusedNamespaceMemberFinding => member.path, unused_namespace_members;
    UnusedProtectedClassMemberFinding => member.path, unused_protected_class_members;
    UnusedFrozenObjectMemberFinding => member.path, unused_frozen_object_members;
    UnusedStoreMemberFinding => member.path, unused_store_members;
}

file_scoped! {
    ThinWrapperFinding => wrapper.file, thin_wrapper;
    DuplicatePropShapeFinding => shape.file, duplicate_prop_shape;
    PrivateTypeLeakFinding => leak.path, private_type_leaks;
    DeprecatedExportInUseFinding => export.path, deprecated_exports_in_use;
    NamespaceEscapeFinding => escape.path, namespace_escapes;
    TestOnlyExportFinding => export.path, test_only_exports;
    TestOnlyFileFinding => file.path, test_only_files;
    LowSignalTestFinding => test.path, low_signal_tests;
    MissingUniqueConstraintFinding => create.path, missing_unique_constraints;
    UnprovidedInjectFinding => inject.path, unprovided_injects;
    WriteOutsideTransactionFinding => write.path, writes_outside_transaction;
    UnresolvedImportFinding => import.path, unresolved_imports;
    UnrenderedComponentFinding => component.path, unrendered_components;
    UnusedComponentPropFinding => prop.path, unused_component_props;
    AbsentComponentPropFinding => prop.path, absent_component_props;
    ConstantParameterFinding => parameter.path, constant_parameters;
    UnusedReturnKeyFinding => key.path, unused_return_keys;
    UnusedArgumentKeyFinding => key.path, unused_argument_keys;
    AbsentComponentSlotFinding => slot.path, absent_component_slots;
    AbsentComponentListenerFinding => listener.path, absent_component_listeners;
    UnusedComponentEmitFinding => emit.path, unused_component_emits;
    UnusedComponentInputFinding => input.path, unused_component_inputs;
    UnusedComponentOutputFinding => output.path, unused_component_outputs;
    UnusedSvelteEventFinding => event.path, unused_svelte_events;
    UnusedEffectLayerFinding => layer.path, unused_effect_layers;
    DuplicateExportAliasFinding => alias.path, duplicate_export_aliases;
    UnusedTaggedErrorFinding => error.path, unused_tagged_errors;
    UnproducedCatchTagFinding => catch_tag.path, unproduced_catch_tags;
    UnusedServerActionFinding => action.path, unused_server_actions;
    UnusedLoadDataKeyFinding => key.path, unused_load_data_keys;
    InvalidClientExportFinding => export.path, invalid_client_export;
    MixedClientServerBarrelFinding => barrel.path, mixed_client_server_barrel;
    MisplacedDirectiveFinding => directive_site.path, misplaced_directive;
    RouteCollisionFinding => collision.path, route_collision;
    DynamicSegmentNameConflictFinding => conflict.path, dynamic_segment_name_conflict;
    BoundaryViolationFinding => violation.from_path, boundary_violation;
    BoundaryCoverageViolationFinding => violation.path, boundary_coverage;
    BoundaryCallViolationFinding => violation.path, boundary_call_violation;
    UnresolvedCatalogReferenceFinding => reference.path, unresolved_catalog_references;
    EmptyCatalogGroupFinding => group.path, empty_catalog_groups;
    UnusedDependencyOverrideFinding => entry.path, unused_dependency_overrides;
    MisconfiguredDependencyOverrideFinding => entry.path, misconfigured_dependency_overrides;
}

project_level! {
    UnusedDependencyFinding => unused_dependencies @ caveated;
    UnconsumedWorkspaceExportFinding => unconsumed_workspace_exports;
    UnusedPackageImportFinding => unused_package_imports;
    MissingPackageTargetFinding => missing_package_targets;
    UnusedDevDependencyFinding => unused_dev_dependencies @ caveated;
    UnusedOptionalDependencyFinding => unused_optional_dependencies @ caveated;
    UnlistedDependencyFinding => unlisted_dependencies;
    UnlistedBinaryFinding => unlisted_binaries;
    DuplicateExportFinding => duplicate_exports;
    TypeOnlyDependencyFinding => type_only_dependencies;
    TestOnlyDependencyFinding => test_only_dependencies;
    DevDependencyInProductionFinding => dev_dependencies_in_production;
    ReExportCycleFinding => re_export_cycle;
    UnusedCatalogEntryFinding => unused_catalog_entries;
}

impl RuleSeverity for UnusedClassMemberFinding {
    fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
        use fallow_types::semantic::{SemanticCandidateDecisionKind, SemanticCompleteness};

        let severity = source.for_path(&self.member.path, |rules| {
            if rules.unused_class_members == Severity::Warn
                && !rules.unused_class_members_configured
                && self.reachability_caveats.is_empty()
                && self.semantic.as_ref().is_some_and(|decision| {
                    decision.status == SemanticCompleteness::Complete
                        && decision.decision
                            == SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
                })
            {
                Severity::Error
            } else {
                rules.unused_class_members
            }
        });
        cap_severity_for_caveats(severity, &self.reachability_caveats, source)
    }
}

impl RuleSeverity for CircularDependencyFinding {
    fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
        self.cycle
            .files
            .iter()
            .map(|path| source.for_path(path, |rules| rules.circular_dependencies))
            .max_by_key(|severity| severity_rank(*severity))
            .unwrap_or_else(|| source.project(|rules| rules.circular_dependencies))
    }

    fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
        source.uniform(|rules| rules.circular_dependencies)
    }
}

impl RuleSeverity for PackageCycleFinding {
    fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
        self.cycle
            .edges
            .iter()
            .map(|edge| source.for_path(&edge.path, |rules| rules.package_cycle))
            .max_by_key(|severity| severity_rank(*severity))
            .unwrap_or_else(|| source.project(|rules| rules.package_cycle))
    }

    fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
        source.uniform(|rules| rules.package_cycle)
    }
}

impl RuleSeverity for StaleSuppression {
    fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
        if self.missing_reason {
            source.for_path(&self.path, |rules| rules.require_suppression_reason)
        } else {
            source.for_path(&self.path, |rules| rules.stale_suppressions)
        }
    }

    fn uniform_severity(source: &SeveritySource<'_>) -> Option<Severity> {
        let stale = source.uniform(|rules| rules.stale_suppressions)?;
        let missing_reason = source.uniform(|rules| rules.require_suppression_reason)?;
        (stale == missing_reason).then_some(stale)
    }
}

impl RuleSeverity for PolicyViolationFinding {
    fn rule_severity(&self, _source: &SeveritySource<'_>) -> Severity {
        match self.violation.severity {
            PolicyViolationSeverity::Error => Severity::Error,
            PolicyViolationSeverity::Warn => Severity::Warn,
        }
    }
}

const fn severity_rank(severity: Severity) -> u8 {
    match severity {
        Severity::Off => 0,
        Severity::Warn => 1,
        Severity::Error => 2,
    }
}

impl RuleSeverity for PropDrillingChainFinding {
    fn rule_severity(&self, source: &SeveritySource<'_>) -> Severity {
        self.chain.hops.first().map_or_else(
            || source.project(|rules| rules.prop_drilling),
            |hop| source.for_path(&hop.file, |rules| rules.prop_drilling),
        )
    }
}

/// A finding that has a rule severity and carries a gate severity.
trait GatedRuleFinding: GatedFinding + RuleSeverity {}

impl<T: GatedFinding + RuleSeverity> GatedRuleFinding for T {}

/// Write the gate severity onto each dead-code finding in `results`.
///
/// Call this after the findings whose rule is `off` are removed. The function
/// overwrites any earlier value, so a second call with the same config gives
/// the same result.
pub fn apply_effective_severities(results: &mut AnalysisResults, config: &ResolvedConfig) {
    let source = SeveritySource::from_config(config)
        .with_flow_caveat_cap(results.has_flow_parse_degradation);
    for_each_gated_finding(results, &mut |finding| {
        let severity = finding.rule_severity(&source);
        finding.set_effective_severity(gate(severity));
    });
    apply_prop_drilling_severities(results, config);
    apply_component_shape_severities(results, config);
}

pub fn apply_prop_drilling_severities(results: &mut AnalysisResults, config: &ResolvedConfig) {
    let source = SeveritySource::from_config(config);
    results.prop_drilling_chains.retain_mut(|finding| {
        let severity = finding.rule_severity(&source);
        finding.set_effective_severity(gate(severity));
        severity != Severity::Off
    });
}

/// Resolve source-owned component health severities without promoting warnings.
pub fn apply_component_shape_severities(results: &mut AnalysisResults, config: &ResolvedConfig) {
    let source = SeveritySource::from_config(config);
    retain_component_findings(&mut results.thin_wrappers, &source);
    retain_component_findings(&mut results.duplicate_prop_shapes, &source);
}

/// A single enabled copy keeps the whole group. Apply the same path rule
/// to the duplication and audit verdicts.
pub fn clone_group_severity(
    config: &ResolvedConfig,
    group: &crate::duplication::CloneGroup,
    level: fn(&RulesConfig) -> Severity,
) -> Severity {
    let source = SeveritySource::from_config(config);
    source.uniform(level).unwrap_or_else(|| {
        group
            .instances
            .iter()
            .map(|instance| source.for_path(&instance.file, level))
            .max_by_key(|severity| severity_rank(*severity))
            .unwrap_or_else(|| level(&config.rules))
    })
}

/// Filter a copy of the detection output for a surface that reports
/// `code-duplication`. Audit judges all groups with `introduced-clone-group`.
pub fn apply_clone_severities(
    report: &mut crate::duplication::DuplicationReport,
    config: &ResolvedConfig,
    command: fallow_config::CommandKind,
) {
    if command == fallow_config::CommandKind::Audit {
        return;
    }
    let before = report.clone_groups.len();
    let before_harness = report
        .test_harness_profile
        .as_ref()
        .map_or(0, |profile| profile.clone_groups.len());
    let resolve = |group: &mut crate::duplication::CloneGroup| {
        let severity = clone_group_severity(config, group, |rules| rules.code_duplication);
        group.effective_severity = gate(severity);
        severity != Severity::Off
    };
    report.clone_groups.retain_mut(resolve);
    report.near_clone_groups.retain_mut(resolve);
    if let Some(profile) = &mut report.test_harness_profile {
        profile.clone_groups.retain_mut(resolve);
        profile.near_clone_groups.retain_mut(resolve);
    }
    let harness_changed = report
        .test_harness_profile
        .as_ref()
        .is_some_and(|profile| profile.clone_groups.len() != before_harness);
    if before != report.clone_groups.len() || harness_changed {
        crate::duplication::refresh_scoped_report(report, &config.root);
    }
}

/// Resolve marker severities for each file and remove disabled findings.
///
/// `promote_warns` raises `warn` to `error`, for `--fail-on-findings`.
pub fn apply_duplication_marker_severities(
    report: &mut fallow_types::duplication::DuplicationReport,
    config: &ResolvedConfig,
    promote_warns: bool,
) {
    let source = SeveritySource::from_config(config);
    report.range_marker_problems.retain_mut(|finding| {
        let severity = source.for_path(&finding.path, |rules| rules.invalid_suppression_marker);
        finding.effective_severity = match gate(severity) {
            Some(EffectiveSeverity::Warn) if promote_warns => Some(EffectiveSeverity::Error),
            level => level,
        };
        finding.effective_severity.is_some()
    });
    let stale = &mut report.stale_suppressions;
    retain_component_findings(stale, &source);
    if promote_warns {
        for finding in stale {
            if finding.effective_severity() == Some(EffectiveSeverity::Warn) {
                finding.set_effective_severity(Some(EffectiveSeverity::Error));
            }
        }
    }
}

fn retain_component_findings<T: GatedRuleFinding>(
    findings: &mut Vec<T>,
    source: &SeveritySource<'_>,
) {
    findings.retain_mut(|finding| {
        let severity = finding.rule_severity(source);
        finding.set_effective_severity(gate(severity));
        severity != Severity::Off
    });
}

/// The number of gated dead-code findings in `results` that carry no saved
/// severity, for example in a report from an older version. A renderer then
/// takes their level from the configured rules.
///
/// Policy violations carry their own severity and do not count.
#[must_use]
pub fn findings_without_severity(mut results: AnalysisResults) -> usize {
    let mut missing = results
        .prop_drilling_chains
        .iter()
        .filter(|finding| finding.effective_severity.is_none())
        .count()
        + results
            .thin_wrappers
            .iter()
            .filter(|finding| finding.effective_severity.is_none())
            .count()
        + results
            .duplicate_prop_shapes
            .iter()
            .filter(|finding| finding.effective_severity.is_none())
            .count();
    for_each_gated_finding(&mut results, &mut |finding| {
        if finding.effective_severity().is_none() {
            missing += 1;
        }
    });
    missing
}

/// Raise every `warn` gate severity to `error`, for `--fail-on-findings`.
///
/// Counted warnings become errors in every CI format. Advisory component
/// health signals retain their saved severity. When a missing type-aware
/// sidecar capped the refinable rules of `config`, a finding of these kinds
/// stays `warn`: the strict rules of [`strict_rules`]
/// decide which findings are raised.
pub fn promote_effective_warns(results: &mut AnalysisResults, config: &ResolvedConfig) {
    let strict = config
        .runtime
        .contains(fallow_config::ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED)
        .then(|| strict_rules(config));
    let capped = strict
        .as_ref()
        .map(|rules| SeveritySource::new(rules, Some(config), true));
    for_each_gated_finding(results, &mut |finding| {
        if finding.effective_severity() != Some(EffectiveSeverity::Warn) {
            return;
        }
        if capped
            .as_ref()
            .is_some_and(|source| finding.rule_severity(source) != Severity::Error)
        {
            return;
        }
        finding.set_effective_severity(Some(EffectiveSeverity::Error));
    });
}

/// Whether any dead-code finding in `results` has `severity` under `source`.
///
/// Policy violations count with their own severity.
#[must_use]
pub fn any_finding_with_severity(
    results: &AnalysisResults,
    source: &SeveritySource<'_>,
    severity: Severity,
) -> bool {
    count_findings_up_to(results, source, severity, 1) > 0
}

/// How many dead-code findings in `results` have `severity` under `source`.
///
/// The same rule table as [`any_finding_with_severity`], so the count is
/// zero exactly when that function returns false.
#[must_use]
pub fn count_findings_with_severity(
    results: &AnalysisResults,
    source: &SeveritySource<'_>,
    severity: Severity,
) -> usize {
    count_findings_up_to(results, source, severity, usize::MAX)
}

/// Count the findings with `severity`, and stop at `limit`.
fn count_findings_up_to(
    results: &AnalysisResults,
    source: &SeveritySource<'_>,
    severity: Severity,
    limit: usize,
) -> usize {
    let mut tally = SeverityTally {
        source,
        severity,
        limit,
        total: 0,
    };
    if severity == Severity::Error
        && (tally.add(&results.prop_drilling_chains)
            || tally.add(&results.thin_wrappers)
            || tally.add(&results.duplicate_prop_shapes))
    {
        return tally.total;
    }
    if !tally.add(&results.policy_violations) {
        tally_gated_findings(results, &mut tally);
    }
    tally.total
}

/// A running count of the findings with one severity. It stops at `limit`,
/// so the yes or no question reads no more findings than it needs.
struct SeverityTally<'s, 'a> {
    source: &'s SeveritySource<'a>,
    severity: Severity,
    limit: usize,
    total: usize,
}

impl SeverityTally<'_, '_> {
    /// Add the matching findings of one collection. Returns true when the
    /// count reached `limit`.
    ///
    /// When every finding of the kind has the same severity, one table lookup
    /// answers for the whole collection.
    fn add<T: RuleSeverity>(&mut self, findings: &[T]) -> bool {
        let remaining = self.limit - self.total;
        let found = if findings.is_empty() || remaining == 0 {
            0
        } else {
            match T::uniform_severity(self.source) {
                Some(uniform) if uniform == self.severity => findings.len().min(remaining),
                Some(_) => 0,
                None => findings
                    .iter()
                    .filter(|finding| finding.rule_severity(self.source) == self.severity)
                    .take(remaining)
                    .count(),
            }
        };
        self.total += found;
        self.total >= self.limit
    }
}
fn visit<T: GatedRuleFinding>(findings: &mut [T], f: &mut dyn FnMut(&mut dyn GatedRuleFinding)) {
    for finding in findings {
        f(finding);
    }
}
/// Visit every finding that carries a gate severity.
///
/// The destructure has no `..`, so a new field on [`AnalysisResults`] fails to
/// compile here until it is listed.
#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive list of finding collections; splitting it would lose the compile-time guard"
)]
fn for_each_gated_finding(
    results: &mut AnalysisResults,
    f: &mut dyn FnMut(&mut dyn GatedRuleFinding),
) {
    let AnalysisResults {
        shared_state: _,
        unused_files,
        unused_exports,
        unused_types,
        private_type_leaks,
        deprecated_exports_in_use,
        unused_dependencies,
        unused_dev_dependencies,
        unused_optional_dependencies,
        unused_enum_members,
        unused_class_members,
        unused_namespace_members,
        unused_protected_class_members,
        unused_frozen_object_members,
        namespace_escapes,
        test_only_exports,
        test_only_files,
        unconsumed_workspace_exports,
        unused_package_imports,
        missing_package_targets,
        low_signal_tests,
        missing_unique_constraints,
        unused_store_members,
        unresolved_imports,
        unlisted_dependencies,
        unlisted_binaries,
        duplicate_exports,
        duplicate_export_aliases,
        type_only_dependencies,
        test_only_dependencies,
        dev_dependencies_in_production,
        circular_dependencies,
        re_export_cycles,
        package_cycles,
        boundary_violations,
        boundary_coverage_violations,
        boundary_call_violations,
        stale_suppressions,
        unused_catalog_entries,
        empty_catalog_groups,
        unresolved_catalog_references,
        unused_dependency_overrides,
        misconfigured_dependency_overrides,
        invalid_client_exports,
        mixed_client_server_barrels,
        misplaced_directives,
        unprovided_injects,
        writes_outside_transaction,
        unrendered_components,
        route_collisions,
        dynamic_segment_name_conflicts,
        unused_component_props,
        absent_component_props,
        constant_parameters,
        unused_return_keys,
        unused_argument_keys,
        absent_component_slots,
        absent_component_listeners,
        unused_component_emits,
        unused_component_inputs,
        unused_component_outputs,
        unused_svelte_events,
        unused_effect_layers,
        unused_tagged_errors,
        unproduced_catch_tags,
        unused_server_actions,
        unused_load_data_keys,
        // Policy violations carry their own evaluated `severity`.
        policy_violations: _,
        // Prop chains are resolved separately to preserve advisory warnings.
        prop_drilling_chains: _,
        thin_wrappers: _,
        duplicate_prop_shapes: _,
        // Not findings: counts, flags and metadata.
        unused_load_data_keys_global_abstain: _,
        cascade_hidden: _,
        misplaced_dependencies_hidden: _,
        cascade: _,
        suppression_count: _,
        unused_component_props_exempted: _,
        active_suppressions: _,
        feature_flags: _,
        export_usages: _,
        signature_backed_types: _,
        analysis_dependency_credits: _,
        unresolved_import_facts: _,
        unread_sources: _,
        entry_point_summary: _,
        render_fan_in: _,
        react_component_intel: _,
        generated_files: _,
        semantic_reachable_files: _,
        semantic_test_side_files: _,
        semantic_framework_contracts: _,
        constant_parameter_candidates: _,
        suppressed_semantic_groups: _,
        has_flow_parse_degradation: _,
        // Security findings belong to `fallow security` and its own gate.
        security_findings: _,
        suppressed_security_findings: _,
        security_unresolved_edge_files: _,
        security_unresolved_callee_sites: _,
        security_unresolved_callee_diagnostics: _,
    } = results;
    visit(unused_files, f);
    visit(unused_exports, f);
    visit(unused_types, f);
    visit(private_type_leaks, f);
    visit(deprecated_exports_in_use, f);
    visit(unused_dependencies, f);
    visit(unused_dev_dependencies, f);
    visit(unused_optional_dependencies, f);
    visit(unused_enum_members, f);
    visit(unused_class_members, f);
    visit(unused_namespace_members, f);
    visit(unused_protected_class_members, f);
    visit(unused_frozen_object_members, f);
    visit(namespace_escapes, f);
    visit(test_only_exports, f);
    visit(test_only_files, f);
    visit(unconsumed_workspace_exports, f);
    visit(unused_package_imports, f);
    visit(missing_package_targets, f);
    visit(low_signal_tests, f);
    visit(missing_unique_constraints, f);
    visit(unused_store_members, f);
    visit(unresolved_imports, f);
    visit(unlisted_dependencies, f);
    visit(unlisted_binaries, f);
    visit(duplicate_exports, f);
    visit(duplicate_export_aliases, f);
    visit(type_only_dependencies, f);
    visit(test_only_dependencies, f);
    visit(dev_dependencies_in_production, f);
    visit(circular_dependencies, f);
    visit(re_export_cycles, f);
    visit(package_cycles, f);
    visit(boundary_violations, f);
    visit(boundary_coverage_violations, f);
    visit(boundary_call_violations, f);
    visit(stale_suppressions, f);
    visit(unused_catalog_entries, f);
    visit(empty_catalog_groups, f);
    visit(unresolved_catalog_references, f);
    visit(unused_dependency_overrides, f);
    visit(misconfigured_dependency_overrides, f);
    visit(invalid_client_exports, f);
    visit(mixed_client_server_barrels, f);
    visit(misplaced_directives, f);
    visit(unprovided_injects, f);
    visit(writes_outside_transaction, f);
    visit(unrendered_components, f);
    visit(route_collisions, f);
    visit(dynamic_segment_name_conflicts, f);
    visit(unused_component_props, f);
    visit(absent_component_props, f);
    visit(constant_parameters, f);
    visit(unused_return_keys, f);
    visit(unused_argument_keys, f);
    visit(absent_component_slots, f);
    visit(absent_component_listeners, f);
    visit(unused_component_emits, f);
    visit(unused_component_inputs, f);
    visit(unused_component_outputs, f);
    visit(unused_svelte_events, f);
    visit(unused_effect_layers, f);
    visit(unused_tagged_errors, f);
    visit(unproduced_catch_tags, f);
    visit(unused_server_actions, f);
    visit(unused_load_data_keys, f);
}

/// Add every finding that carries a gate severity to `tally`, until it
/// reaches its limit.
///
/// Exhaustive like [`for_each_gated_finding`]: a new field on
/// [`AnalysisResults`] fails to compile here until it is listed.
#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive list of finding collections; splitting it would lose the compile-time guard"
)]
fn tally_gated_findings(results: &AnalysisResults, tally: &mut SeverityTally<'_, '_>) {
    let AnalysisResults {
        shared_state: _,
        unused_files,
        unused_exports,
        unused_types,
        private_type_leaks,
        deprecated_exports_in_use,
        unused_dependencies,
        unused_dev_dependencies,
        unused_optional_dependencies,
        unused_enum_members,
        unused_class_members,
        unused_namespace_members,
        unused_protected_class_members,
        unused_frozen_object_members,
        namespace_escapes,
        test_only_exports,
        test_only_files,
        unconsumed_workspace_exports,
        unused_package_imports,
        missing_package_targets,
        low_signal_tests,
        missing_unique_constraints,
        unused_store_members,
        unresolved_imports,
        unlisted_dependencies,
        unlisted_binaries,
        duplicate_exports,
        duplicate_export_aliases,
        type_only_dependencies,
        test_only_dependencies,
        dev_dependencies_in_production,
        circular_dependencies,
        re_export_cycles,
        package_cycles,
        boundary_violations,
        boundary_coverage_violations,
        boundary_call_violations,
        stale_suppressions,
        unused_catalog_entries,
        empty_catalog_groups,
        unresolved_catalog_references,
        unused_dependency_overrides,
        misconfigured_dependency_overrides,
        invalid_client_exports,
        mixed_client_server_barrels,
        misplaced_directives,
        unprovided_injects,
        writes_outside_transaction,
        unrendered_components,
        route_collisions,
        dynamic_segment_name_conflicts,
        unused_component_props,
        absent_component_props,
        constant_parameters,
        unused_return_keys,
        unused_argument_keys,
        absent_component_slots,
        absent_component_listeners,
        unused_component_emits,
        unused_component_inputs,
        unused_component_outputs,
        unused_svelte_events,
        unused_effect_layers,
        unused_tagged_errors,
        unproduced_catch_tags,
        unused_server_actions,
        unused_load_data_keys,
        policy_violations: _,
        prop_drilling_chains: _,
        thin_wrappers: _,
        duplicate_prop_shapes: _,
        unused_load_data_keys_global_abstain: _,
        cascade_hidden: _,
        misplaced_dependencies_hidden: _,
        cascade: _,
        suppression_count: _,
        unused_component_props_exempted: _,
        active_suppressions: _,
        feature_flags: _,
        export_usages: _,
        signature_backed_types: _,
        analysis_dependency_credits: _,
        unresolved_import_facts: _,
        unread_sources: _,
        entry_point_summary: _,
        render_fan_in: _,
        react_component_intel: _,
        generated_files: _,
        semantic_reachable_files: _,
        semantic_test_side_files: _,
        semantic_framework_contracts: _,
        constant_parameter_candidates: _,
        suppressed_semantic_groups: _,
        has_flow_parse_degradation: _,
        security_findings: _,
        suppressed_security_findings: _,
        security_unresolved_edge_files: _,
        security_unresolved_callee_sites: _,
        security_unresolved_callee_diagnostics: _,
    } = results;
    let _reached_limit = tally.add(unused_files)
        || tally.add(unused_exports)
        || tally.add(unused_types)
        || tally.add(private_type_leaks)
        || tally.add(deprecated_exports_in_use)
        || tally.add(unused_dependencies)
        || tally.add(unused_dev_dependencies)
        || tally.add(unused_optional_dependencies)
        || tally.add(unused_enum_members)
        || tally.add(unused_class_members)
        || tally.add(unused_namespace_members)
        || tally.add(unused_protected_class_members)
        || tally.add(unused_frozen_object_members)
        || tally.add(namespace_escapes)
        || tally.add(test_only_exports)
        || tally.add(test_only_files)
        || tally.add(unconsumed_workspace_exports)
        || tally.add(unused_package_imports)
        || tally.add(missing_package_targets)
        || tally.add(low_signal_tests)
        || tally.add(missing_unique_constraints)
        || tally.add(unused_store_members)
        || tally.add(unresolved_imports)
        || tally.add(unlisted_dependencies)
        || tally.add(unlisted_binaries)
        || tally.add(duplicate_exports)
        || tally.add(duplicate_export_aliases)
        || tally.add(type_only_dependencies)
        || tally.add(test_only_dependencies)
        || tally.add(dev_dependencies_in_production)
        || tally.add(circular_dependencies)
        || tally.add(re_export_cycles)
        || tally.add(package_cycles)
        || tally.add(boundary_violations)
        || tally.add(boundary_coverage_violations)
        || tally.add(boundary_call_violations)
        || tally.add(stale_suppressions)
        || tally.add(unused_catalog_entries)
        || tally.add(empty_catalog_groups)
        || tally.add(unresolved_catalog_references)
        || tally.add(unused_dependency_overrides)
        || tally.add(misconfigured_dependency_overrides)
        || tally.add(invalid_client_exports)
        || tally.add(mixed_client_server_barrels)
        || tally.add(misplaced_directives)
        || tally.add(unprovided_injects)
        || tally.add(writes_outside_transaction)
        || tally.add(unrendered_components)
        || tally.add(route_collisions)
        || tally.add(dynamic_segment_name_conflicts)
        || tally.add(unused_component_props)
        || tally.add(absent_component_props)
        || tally.add(constant_parameters)
        || tally.add(unused_return_keys)
        || tally.add(unused_argument_keys)
        || tally.add(absent_component_slots)
        || tally.add(absent_component_listeners)
        || tally.add(unused_component_emits)
        || tally.add(unused_component_inputs)
        || tally.add(unused_component_outputs)
        || tally.add(unused_svelte_events)
        || tally.add(unused_effect_layers)
        || tally.add(unused_tagged_errors)
        || tally.add(unproduced_catch_tags)
        || tally.add(unused_server_actions)
        || tally.add(unused_load_data_keys);
}

/// The rules of `config` for a strict (`--fail-on-findings`) run.
///
/// Every `warn` rule is `error`, except a rule that a missing type-aware
/// sidecar capped at `warn` (see
/// [`ResolvedConfig::cap_semantic_refinable_rules`]).
#[must_use]
pub fn strict_rules(config: &ResolvedConfig) -> RulesConfig {
    let mut rules = config.rules.clone();
    promote_warns_to_errors(&mut rules);
    config.apply_semantic_refinable_cap(&mut rules);
    rules
}

/// Promote the `Warn` severities to `Error` for a single run.
///
/// The pattern names each field, so a new rule does not compile before it is
/// in the list or has a reason to stay out of it.
#[expect(
    clippy::too_many_lines,
    reason = "the pattern and the list name each rule of the config"
)]
pub fn promote_warns_to_errors(rules: &mut RulesConfig) {
    let RulesConfig {
        unused_files,
        unused_exports,
        unused_types,
        private_type_leaks,
        deprecated_exports_in_use,
        unused_dependencies,
        unused_dev_dependencies,
        unused_optional_dependencies,
        unused_enum_members,
        unused_class_members,
        unused_namespace_members,
        unused_protected_class_members,
        unused_frozen_object_members,
        namespace_escapes,
        test_only_exports,
        test_only_files,
        unconsumed_workspace_exports,
        unused_package_imports,
        missing_package_targets,
        low_signal_tests,
        missing_unique_constraints,
        writes_outside_transaction,
        unused_store_members,
        unprovided_injects,
        unrendered_components,
        unused_component_props,
        absent_component_props,
        constant_parameters,
        unused_return_keys,
        unused_argument_keys,
        absent_component_slots,
        absent_component_listeners,
        unused_component_emits,
        unused_component_inputs,
        unused_component_outputs,
        unused_svelte_events,
        unused_effect_layers,
        unused_tagged_errors,
        unproduced_catch_tags,
        unused_server_actions,
        unused_load_data_keys,
        unresolved_imports,
        unlisted_dependencies,
        unlisted_binaries,
        duplicate_exports,
        duplicate_export_aliases,
        type_only_dependencies,
        test_only_dependencies,
        dev_dependencies_in_production,
        circular_dependencies,
        re_export_cycle,
        package_cycle,
        boundary_coverage,
        boundary_call_violation,
        boundary_violation,
        untested_file,
        untested_export,
        stale_suppressions,
        code_duplication,
        invalid_suppression_marker,
        invalid_threshold_override,
        require_suppression_reason,
        unused_catalog_entries,
        empty_catalog_groups,
        unresolved_catalog_references,
        unused_dependency_overrides,
        misconfigured_dependency_overrides,
        policy_violation,
        invalid_client_export,
        mixed_client_server_barrel,
        misplaced_directive,
        route_collision,
        dynamic_segment_name_conflict,
        // Settings, not severities.
        explicitly_disabled: _,
        private_type_leaks_configured: _,
        unused_class_members_configured: _,
        low_signal_tests_configured: _,
        // A component structure or styling warning stays advisory.
        prop_drilling: _,
        thin_wrapper: _,
        duplicate_prop_shape: _,
        css_token_drift: _,
        css_duplicate_block: _,
        css_selector_complexity: _,
        css_dead_surface: _,
        css_broken_reference: _,
        // The health and security commands apply the flag to their own gates.
        complexity_cyclomatic: _,
        complexity_cognitive: _,
        complexity_crap: _,
        complexity_file_lines: _,
        security: _,
        // An audit warning about the change itself stays advisory.
        weakened_tests: _,
        added_suppression: _,
        test_only_branch: _,
        diverged_clone_sibling: _,
        added_dependency: _,
        dropped_mapped_column: _,
        // An inventory has no gate.
        feature_flags: _,
        // The audit gate applies the flag to this rule.
        introduced_clone_group: _,
    } = rules;
    for rule in [
        unused_files,
        unused_exports,
        unused_types,
        private_type_leaks,
        deprecated_exports_in_use,
        unused_dependencies,
        unused_dev_dependencies,
        unused_optional_dependencies,
        unused_enum_members,
        unused_class_members,
        unused_namespace_members,
        unused_protected_class_members,
        unused_frozen_object_members,
        namespace_escapes,
        test_only_exports,
        test_only_files,
        unconsumed_workspace_exports,
        unused_package_imports,
        missing_package_targets,
        low_signal_tests,
        missing_unique_constraints,
        writes_outside_transaction,
        unused_store_members,
        unprovided_injects,
        unrendered_components,
        unused_component_props,
        absent_component_props,
        constant_parameters,
        unused_return_keys,
        unused_argument_keys,
        absent_component_slots,
        absent_component_listeners,
        unused_component_emits,
        unused_component_inputs,
        unused_component_outputs,
        unused_svelte_events,
        unused_effect_layers,
        unused_tagged_errors,
        unproduced_catch_tags,
        unused_server_actions,
        unused_load_data_keys,
        unresolved_imports,
        unlisted_dependencies,
        unlisted_binaries,
        duplicate_exports,
        duplicate_export_aliases,
        type_only_dependencies,
        test_only_dependencies,
        dev_dependencies_in_production,
        circular_dependencies,
        re_export_cycle,
        package_cycle,
        boundary_coverage,
        boundary_call_violation,
        boundary_violation,
        untested_file,
        untested_export,
        stale_suppressions,
        code_duplication,
        invalid_suppression_marker,
        invalid_threshold_override,
        require_suppression_reason,
        unused_catalog_entries,
        empty_catalog_groups,
        unresolved_catalog_references,
        unused_dependency_overrides,
        misconfigured_dependency_overrides,
        policy_violation,
        invalid_client_export,
        mixed_client_server_barrel,
        misplaced_directive,
        route_collision,
        dynamic_segment_name_conflict,
    ] {
        promote_warn_to_error(rule);
    }
}

fn promote_warn_to_error(rule: &mut Severity) {
    if *rule == Severity::Warn {
        *rule = Severity::Error;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::output_dead_code::{
        CircularDependencyFinding, MisconfiguredDependencyOverrideFinding, UnusedDependencyFinding,
        UnusedExportFinding,
    };
    use fallow_types::results::StaleSuppression;
    use serde_json::json;

    use super::*;

    const ROOT: &str = "/project";

    fn config(json: &str) -> ResolvedConfig {
        serde_json::from_str::<fallow_config::FallowConfig>(json)
            .expect("config parses")
            .resolve(
                PathBuf::from(ROOT),
                fallow_config::OutputFormat::Human,
                1,
                true,
                true,
                None,
            )
    }

    fn legacy_warn_config() -> ResolvedConfig {
        config(
            r#"{
                "rules": {
                    "unused-export": "error",
                    "circular-dependency": "error",
                    "unused-dependency": "error",
                    "stale-suppression": "warn",
                    "missing-suppression-reason": "error"
                },
                "overrides": [{
                    "files": ["src/legacy/**", "package.json"],
                    "rules": {
                        "unused-export": "warn",
                        "circular-dependency": "warn",
                        "unused-dependency": "warn",
                        "missing-suppression-reason": "warn"
                    }
                }]
            }"#,
        )
    }

    fn export(path: &str) -> UnusedExportFinding {
        serde_json::from_value(json!({
            "path": format!("{ROOT}/{path}"),
            "export_name": "unused",
            "is_type_only": false,
            "line": 1,
            "col": 0,
            "span_start": 0,
            "is_re_export": false,
            "actions": [],
        }))
        .expect("export finding")
    }

    fn cycle(files: &[&str]) -> CircularDependencyFinding {
        serde_json::from_value(json!({
            "files": files.iter().map(|file| format!("{ROOT}/{file}")).collect::<Vec<_>>(),
            "length": files.len(),
            "line": 1,
            "col": 0,
            "actions": [],
        }))
        .expect("cycle finding")
    }

    fn stale(path: &str, missing_reason: bool) -> StaleSuppression {
        serde_json::from_value(json!({
            "path": format!("{ROOT}/{path}"),
            "line": 1,
            "col": 0,
            "origin": { "type": "comment", "is_file_level": false },
            "missing_reason": missing_reason,
            "actions": [],
        }))
        .expect("stale suppression")
    }

    #[test]
    fn file_scoped_findings_follow_the_override_for_their_path() {
        let mut results = AnalysisResults::default();
        results.unused_exports.push(export("src/app.ts"));
        results.unused_exports.push(export("src/legacy/old.ts"));

        apply_effective_severities(&mut results, &legacy_warn_config());

        let severities: Vec<_> = results
            .unused_exports
            .iter()
            .map(|finding| finding.effective_severity)
            .collect();
        assert_eq!(
            severities,
            vec![
                Some(EffectiveSeverity::Error),
                Some(EffectiveSeverity::Warn)
            ]
        );
    }

    #[test]
    fn a_cycle_is_error_when_any_file_in_it_resolves_to_error() {
        let mut results = AnalysisResults::default();
        results
            .circular_dependencies
            .push(cycle(&["src/legacy/a.ts", "src/b.ts"]));
        results
            .circular_dependencies
            .push(cycle(&["src/legacy/a.ts", "src/legacy/b.ts"]));

        apply_effective_severities(&mut results, &legacy_warn_config());

        assert_eq!(
            results.circular_dependencies[0].effective_severity,
            Some(EffectiveSeverity::Error)
        );
        assert_eq!(
            results.circular_dependencies[1].effective_severity,
            Some(EffectiveSeverity::Warn)
        );
    }

    /// A new `project_level!` row needs a row in the config table, or its
    /// override stays silent. A config row without a `project_level!` row
    /// makes fallow report an override that works. Each row also needs its own
    /// next step in the note.
    #[test]
    fn project_level_list_matches_the_override_rule_table() {
        let parse = |key: &str| -> fallow_config::PartialRulesConfig {
            serde_json::from_value(json!({ key: "off" })).expect("rule key")
        };
        let mut from_findings = project_level_codes();
        for rule in &from_findings {
            assert_eq!(
                fallow_config::project_level_override_rules(&parse(rule)),
                vec![rule.as_str()],
                "`project_level!` lists {rule}"
            );
        }
        let mut from_table: Vec<String> = fallow_config::KNOWN_RULE_NAMES
            .iter()
            .filter(|key| fallow_types::rules::rule_group(key).is_none())
            .flat_map(|key| fallow_config::project_level_override_rules(&parse(key)))
            .map(str::to_owned)
            .collect();
        from_table.sort_unstable();
        from_table.dedup();
        from_findings.sort_unstable();
        assert_eq!(from_table, from_findings);

        for rule in from_table {
            let kind = fallow_config::WorkspaceDiagnosticKind::OverrideRuleIneffective {
                rule: rule.clone(),
                files: vec!["**".to_owned()],
                reason: "project-level".to_owned(),
            };
            assert_ne!(
                kind.ineffective_override_hint(),
                Some("project-level rule; set the top-level rule"),
                "{rule} needs its own next step"
            );
        }
    }

    #[test]
    fn project_level_findings_use_the_base_rules() {
        let mut results = AnalysisResults::default();
        results.unused_dependencies.push(
            serde_json::from_value::<UnusedDependencyFinding>(json!({
                "package_name": "left-pad",
                "location": "dependencies",
                "path": format!("{ROOT}/package.json"),
                "line": 3,
                "actions": [],
            }))
            .expect("dependency finding"),
        );

        apply_effective_severities(&mut results, &legacy_warn_config());

        assert_eq!(
            results.unused_dependencies[0].effective_severity,
            Some(EffectiveSeverity::Error)
        );
    }

    #[test]
    fn a_dependency_override_follows_the_override_for_its_file() {
        let config = config(
            r#"{
                "rules": { "misconfigured-dependency-override": "error" },
                "overrides": [{
                    "files": ["pnpm-workspace.yaml"],
                    "rules": { "misconfigured-dependency-override": "warn" }
                }]
            }"#,
        );
        let mut results = AnalysisResults::default();
        for file in ["pnpm-workspace.yaml", "package.json"] {
            results.misconfigured_dependency_overrides.push(
                serde_json::from_value::<MisconfiguredDependencyOverrideFinding>(json!({
                    "raw_key": "",
                    "raw_value": "^1.0.0",
                    "reason": "empty-value",
                    "source": file,
                    "path": format!("{ROOT}/{file}"),
                    "line": 2,
                    "actions": [],
                }))
                .expect("override finding"),
            );
        }

        apply_effective_severities(&mut results, &config);

        let severities: Vec<_> = results
            .misconfigured_dependency_overrides
            .iter()
            .map(|finding| finding.effective_severity)
            .collect();
        assert_eq!(
            severities,
            vec![
                Some(EffectiveSeverity::Warn),
                Some(EffectiveSeverity::Error)
            ]
        );
    }

    #[test]
    fn a_stale_suppression_reads_the_rule_for_its_kind() {
        let mut results = AnalysisResults::default();
        results.stale_suppressions.push(stale("src/app.ts", false));
        results.stale_suppressions.push(stale("src/app.ts", true));
        results
            .stale_suppressions
            .push(stale("src/legacy/old.ts", true));

        apply_effective_severities(&mut results, &legacy_warn_config());

        let severities: Vec<_> = results
            .stale_suppressions
            .iter()
            .map(|finding| finding.effective_severity)
            .collect();
        assert_eq!(
            severities,
            vec![
                Some(EffectiveSeverity::Warn),
                Some(EffectiveSeverity::Error),
                Some(EffectiveSeverity::Warn),
            ]
        );
    }

    #[test]
    fn fail_on_findings_promotion_raises_warn_and_keeps_error() {
        let mut results = AnalysisResults::default();
        results.unused_exports.push(export("src/app.ts"));
        results.unused_exports.push(export("src/legacy/old.ts"));
        apply_effective_severities(&mut results, &legacy_warn_config());

        promote_effective_warns(&mut results, &legacy_warn_config());

        assert!(
            results
                .unused_exports
                .iter()
                .all(|finding| finding.effective_severity == Some(EffectiveSeverity::Error))
        );
    }

    /// `apply_rule_severities` removes such a cycle before it writes the
    /// severities. The table must still agree with itself when a caller
    /// skips that filter.
    #[test]
    fn a_cycle_whose_files_all_resolve_to_off_gets_no_severity() {
        let config = config(
            r#"{
                "rules": { "circular-dependency": "error" },
                "overrides": [{
                    "files": ["src/legacy/**"],
                    "rules": { "circular-dependency": "off" }
                }]
            }"#,
        );
        let mut results = AnalysisResults::default();
        results
            .circular_dependencies
            .push(cycle(&["src/legacy/a.ts", "src/legacy/b.ts"]));

        apply_effective_severities(&mut results, &config);

        assert_eq!(results.circular_dependencies[0].effective_severity, None);
        assert!(!crate::error_severity::has_error_severity_findings(
            &results,
            &config.rules,
            Some(&config),
            false
        ));
        // The audit ledger reads this value for each finding.
        assert_eq!(
            results.circular_dependencies[0].rule_severity(&SeveritySource::from_config(&config)),
            Severity::Off
        );
    }

    #[test]
    fn the_collection_check_agrees_with_the_per_finding_check_without_overrides() {
        let configs = [
            r#"{ "rules": { "unused-export": "error", "circular-dependency": "warn",
                 "unused-dependency": "off", "stale-suppression": "warn",
                 "missing-suppression-reason": "warn" } }"#,
            r#"{ "rules": { "unused-export": "warn", "circular-dependency": "error",
                 "unused-dependency": "error", "stale-suppression": "warn",
                 "missing-suppression-reason": "error" } }"#,
            r#"{ "rules": { "unused-export": "off", "circular-dependency": "off",
                 "unused-dependency": "warn", "stale-suppression": "error",
                 "missing-suppression-reason": "off" } }"#,
        ];
        let mut results = AnalysisResults::default();
        results.unused_exports.push(export("src/app.ts"));
        results
            .circular_dependencies
            .push(cycle(&["src/a.ts", "src/b.ts"]));
        results.circular_dependencies.push(cycle(&[]));
        results.unused_dependencies.push(
            serde_json::from_value::<UnusedDependencyFinding>(json!({
                "package_name": "left-pad",
                "location": "dependencies",
                "path": format!("{ROOT}/package.json"),
                "line": 3,
                "actions": [],
            }))
            .expect("dependency finding"),
        );
        results.stale_suppressions.push(stale("src/app.ts", false));
        results.stale_suppressions.push(stale("src/app.ts", true));

        for json in configs {
            let config = config(json);
            for promote in [false, true] {
                let mut rules = config.rules.clone();
                if promote {
                    promote_warns_to_errors(&mut rules);
                }
                let source = SeveritySource::new(&rules, Some(&config), promote);
                assert!(source.overrides.is_none());
                for severity in [Severity::Error, Severity::Warn, Severity::Off] {
                    let mut per_finding = 0_usize;
                    for_each_gated_finding(&mut results, &mut |finding| {
                        per_finding += usize::from(finding.rule_severity(&source) == severity);
                    });
                    assert_eq!(
                        count_findings_with_severity(&results, &source, severity),
                        per_finding,
                        "{json} promote={promote} {severity:?}"
                    );
                    assert_eq!(
                        any_finding_with_severity(&results, &source, severity),
                        per_finding > 0,
                        "{json} promote={promote} {severity:?}"
                    );
                }
            }
        }
    }

    type AddFinding = fn(&mut AnalysisResults);

    #[test]
    fn the_exit_code_rule_fails_exactly_when_a_finding_is_stamped_error() {
        let config = legacy_warn_config();
        let cases: [(&str, AddFinding); 4] = [
            ("legacy export", |r| {
                r.unused_exports.push(export("src/legacy/old.ts"));
            }),
            ("app export", |r| {
                r.unused_exports.push(export("src/app.ts"));
            }),
            ("legacy cycle", |r| {
                r.circular_dependencies
                    .push(cycle(&["src/legacy/a.ts", "src/legacy/b.ts"]));
            }),
            ("stale suppression", |r| {
                r.stale_suppressions.push(stale("src/app.ts", false));
            }),
        ];
        for (name, add) in cases {
            let mut results = AnalysisResults::default();
            add(&mut results);
            apply_effective_severities(&mut results, &config);
            let mut stamped_error = false;
            for_each_gated_finding(&mut results, &mut |finding| {
                stamped_error |= finding.effective_severity() == Some(EffectiveSeverity::Error);
            });
            assert_eq!(
                crate::error_severity::has_error_severity_findings(
                    &results,
                    &config.rules,
                    Some(&config),
                    false
                ),
                stamped_error,
                "{name}"
            );
        }
    }
}
