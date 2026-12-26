use fallow_types::results::AnalysisResults;

use super::ArchitectureSelection;

/// Regression baseline: stores finding counts per type for comparison.
///
/// Unlike `BaselineData` which stores individual finding identities for suppression,
/// this stores counts for "did the total go up?" regression detection.
///
/// `schema_version` is the forward-compatibility gate; unknown fields are tolerated
/// intentionally (see `CheckCounts` `#[serde(default)]`) so adding a new rule
/// stays backwards-compatible with existing baselines. Bumping `schema_version`
/// signals "this baseline cannot be safely loaded by older fallow builds" and
/// causes the loader to reject the file and suggest a recovery command.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RegressionBaseline {
    /// Schema version for forward compatibility.
    pub schema_version: u32,
    /// Fallow version that produced this baseline.
    pub fallow_version: String,
    /// ISO 8601 timestamp.
    pub timestamp: String,
    /// Git SHA at baseline time, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<String>,
    /// Compatibility identity for the analysis that produced these counts.
    #[serde(default)]
    pub analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity,
    /// Dead code finding counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<CheckCounts>,
    /// Duplication counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication: Option<DuplicationCounts>,
    /// Startup import weight per runtime entry, from `project info --entry-weight`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_weight: Option<EntryWeightCounts>,
    /// Feature flag counts, from `fallow flags --retirement`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<FlagsCounts>,
}

/// Entry weights saved in a regression baseline file.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct EntryWeightCounts {
    /// One row per runtime entry, sorted by path.
    #[serde(default)]
    pub entries: Vec<EntryWeightBaselineEntry>,
}

/// Saved weight of one runtime entry.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EntryWeightBaselineEntry {
    /// Entry file, relative to the project root.
    pub path: String,
    /// Source bytes that load before the entry runs.
    pub eager_bytes: u64,
    /// Modules that load before the entry runs.
    pub eager_modules: usize,
    /// Names of the packages on the eager path.
    #[serde(default)]
    pub eager_packages: Vec<String>,
}

impl EntryWeightCounts {
    /// Capture the weights of the current listing.
    #[must_use]
    pub fn from_listing(listing: &fallow_output::EntryWeightListing) -> Self {
        let mut entries: Vec<EntryWeightBaselineEntry> = listing
            .entries
            .iter()
            .map(|entry| EntryWeightBaselineEntry {
                path: entry.path.clone(),
                eager_bytes: entry.eager_bytes,
                eager_modules: entry.eager_modules,
                eager_packages: entry
                    .eager_packages
                    .iter()
                    .map(|package| package.name.clone())
                    .collect(),
            })
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Self { entries }
    }
}

/// Version of the saved count format.
pub const REGRESSION_SCHEMA_VERSION: u32 = 3;

/// Per-type finding counts for dead code analysis.
///
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires a reference"
)]
const fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// All fields use `#[serde(default)]` for forward compatibility: when fallow adds a new
/// rule, old baselines will deserialize with the new field defaulting to zero
/// instead of failing.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CheckCounts {
    #[serde(default)]
    /// Count of total findings.
    pub total_findings: usize,
    #[serde(default)]
    /// Count of unused files.
    pub unused_files: usize,
    #[serde(default)]
    /// Count of unused exports.
    pub unused_exports: usize,
    #[serde(default)]
    /// Count of unused types.
    pub unused_types: usize,
    #[serde(default)]
    /// Count of unused dependencies.
    pub unused_dependencies: usize,
    #[serde(default)]
    /// Count of unused dev dependencies.
    pub unused_dev_dependencies: usize,
    #[serde(default)]
    /// Count of unused optional dependencies.
    pub unused_optional_dependencies: usize,
    #[serde(default)]
    /// Count of unused enum members.
    pub unused_enum_members: usize,
    #[serde(default)]
    /// Count of unused class members.
    pub unused_class_members: usize,
    #[serde(default)]
    /// Count of unused namespace members.
    pub unused_namespace_members: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Count of unused protected class members.
    pub unused_protected_class_members: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Count of namespace escapes.
    pub namespace_escapes: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Count of test only exports.
    pub test_only_exports: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Count of test only files.
    pub test_only_files: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Count of unconsumed workspace exports.
    pub unconsumed_workspace_exports: usize,
    /// Count of unused package.json #imports keys.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unused_package_imports: usize,
    /// Count of missing package.json imports/exports targets.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub missing_package_targets: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Count of low signal tests.
    pub low_signal_tests: usize,
    #[serde(default)]
    /// Count of unused store members.
    pub unused_store_members: usize,
    #[serde(default)]
    /// Count of unprovided injects.
    pub unprovided_injects: usize,
    #[serde(default)]
    /// Count of unrendered components.
    pub unrendered_components: usize,
    #[serde(default)]
    /// Count of unused component props.
    pub unused_component_props: usize,
    #[serde(default)]
    /// Count of absent component props.
    pub absent_component_props: usize,
    /// Absent while zero, so a baseline without the opt-in rule keeps its shape.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub constant_parameters: usize,
    #[serde(default)]
    /// Count of unused component emits.
    pub unused_component_emits: usize,
    #[serde(default)]
    /// Count of unused component inputs.
    pub unused_component_inputs: usize,
    #[serde(default)]
    /// Count of unused component outputs.
    pub unused_component_outputs: usize,
    #[serde(default)]
    /// Count of unused svelte events.
    pub unused_svelte_events: usize,
    #[serde(default)]
    /// Count of unused effect layers.
    pub unused_effect_layers: usize,
    #[serde(default)]
    /// Count of unused tagged errors.
    pub unused_tagged_errors: usize,
    #[serde(default)]
    /// Count of unproduced catch tags.
    pub unproduced_catch_tags: usize,
    #[serde(default)]
    /// Count of unused server actions.
    pub unused_server_actions: usize,
    #[serde(default)]
    /// Count of unused load data keys.
    pub unused_load_data_keys: usize,
    #[serde(default)]
    /// Count of unresolved imports.
    pub unresolved_imports: usize,
    #[serde(default)]
    /// Count of unlisted dependencies.
    pub unlisted_dependencies: usize,
    #[serde(default)]
    /// Count of unlisted binaries.
    pub unlisted_binaries: usize,
    #[serde(default)]
    /// Count of duplicate exports.
    pub duplicate_exports: usize,
    #[serde(default)]
    /// Count of duplicate export aliases.
    pub duplicate_export_aliases: usize,
    #[serde(default)]
    /// Count of circular dependencies.
    pub circular_dependencies: usize,
    #[serde(default)]
    /// Count of re export cycles.
    pub re_export_cycles: usize,
    #[serde(default)]
    /// Count of package cycles.
    pub package_cycles: usize,
    #[serde(default)]
    /// Count of type only dependencies.
    pub type_only_dependencies: usize,
    #[serde(default)]
    /// Count of test only dependencies.
    pub test_only_dependencies: usize,
    #[serde(default)]
    /// Count of dev dependencies in production.
    pub dev_dependencies_in_production: usize,
    #[serde(default)]
    /// Count of boundary violations.
    pub boundary_violations: usize,
    #[serde(default)]
    /// Count of boundary coverage violations.
    pub boundary_coverage_violations: usize,
    #[serde(default)]
    /// Count of boundary call violations.
    pub boundary_call_violations: usize,
    #[serde(default)]
    /// Count of policy violations.
    pub policy_violations: usize,
}

impl CheckCounts {
    /// Keep the counts of the rules that the run reports. A mixed baseline then
    /// has the same rules as a dead-code run or an architecture run.
    pub fn select_architecture(&mut self, selection: ArchitectureSelection) {
        if selection == ArchitectureSelection::All {
            return;
        }
        let mut architecture = Self::default();
        for (count, kept) in [
            (
                &mut self.circular_dependencies,
                &mut architecture.circular_dependencies,
            ),
            (
                &mut self.re_export_cycles,
                &mut architecture.re_export_cycles,
            ),
            (&mut self.package_cycles, &mut architecture.package_cycles),
            (
                &mut self.boundary_violations,
                &mut architecture.boundary_violations,
            ),
            (
                &mut self.boundary_coverage_violations,
                &mut architecture.boundary_coverage_violations,
            ),
            (
                &mut self.boundary_call_violations,
                &mut architecture.boundary_call_violations,
            ),
            (
                &mut self.policy_violations,
                &mut architecture.policy_violations,
            ),
        ] {
            *kept = std::mem::take(count);
            architecture.total_findings = architecture.total_findings.saturating_add(*kept);
        }
        if selection == ArchitectureSelection::Only {
            *self = architecture;
        } else {
            self.total_findings = self
                .total_findings
                .saturating_sub(architecture.total_findings);
        }
    }

    #[must_use]
    /// Count each category in the filtered report.
    pub const fn from_results(results: &AnalysisResults) -> Self {
        Self {
            total_findings: results.total_findings(),
            unused_files: results.unused_files.len(),
            unused_exports: results.unused_exports.len(),
            unused_types: results.unused_types.len(),
            unused_dependencies: results.unused_dependencies.len(),
            unused_dev_dependencies: results.unused_dev_dependencies.len(),
            unused_optional_dependencies: results.unused_optional_dependencies.len(),
            unused_enum_members: results.unused_enum_members.len(),
            unused_class_members: results.unused_class_members.len(),
            unused_namespace_members: results.unused_namespace_members.len(),
            unused_protected_class_members: results.unused_protected_class_members.len(),
            namespace_escapes: results.namespace_escapes.len(),
            test_only_exports: results.test_only_exports.len(),
            test_only_files: results.test_only_files.len(),
            unconsumed_workspace_exports: results.unconsumed_workspace_exports.len(),
            unused_package_imports: results.unused_package_imports.len(),
            missing_package_targets: results.missing_package_targets.len(),
            low_signal_tests: results.low_signal_tests.len(),
            unused_store_members: results.unused_store_members.len(),
            unprovided_injects: results.unprovided_injects.len(),
            unrendered_components: results.unrendered_components.len(),
            unused_component_props: results.unused_component_props.len(),
            absent_component_props: results.absent_component_props.len(),
            constant_parameters: results.constant_parameters.len(),
            unused_component_emits: results.unused_component_emits.len(),
            unused_component_inputs: results.unused_component_inputs.len(),
            unused_component_outputs: results.unused_component_outputs.len(),
            unused_svelte_events: results.unused_svelte_events.len(),
            unused_effect_layers: results.unused_effect_layers.len(),
            unused_tagged_errors: results.unused_tagged_errors.len(),
            unproduced_catch_tags: results.unproduced_catch_tags.len(),
            unused_server_actions: results.unused_server_actions.len(),
            unused_load_data_keys: results.unused_load_data_keys.len(),
            unresolved_imports: results.unresolved_imports.len(),
            unlisted_dependencies: results.unlisted_dependencies.len(),
            unlisted_binaries: results.unlisted_binaries.len(),
            duplicate_exports: results.duplicate_exports.len(),
            duplicate_export_aliases: results.duplicate_export_aliases.len(),
            circular_dependencies: results.circular_dependencies.len(),
            re_export_cycles: results.re_export_cycles.len(),
            package_cycles: results.package_cycles.len(),
            type_only_dependencies: results.type_only_dependencies.len(),
            test_only_dependencies: results.test_only_dependencies.len(),
            dev_dependencies_in_production: results.dev_dependencies_in_production.len(),
            boundary_violations: results.boundary_violations.len(),
            boundary_coverage_violations: results.boundary_coverage_violations.len(),
            boundary_call_violations: results.boundary_call_violations.len(),
            policy_violations: results.policy_violations.len(),
        }
    }

    /// Convert from config-embedded baseline.
    #[must_use]
    pub const fn from_config_baseline(b: &fallow_config::RegressionBaseline) -> Self {
        Self {
            total_findings: b.total_findings,
            unused_files: b.unused_files,
            unused_exports: b.unused_exports,
            unused_types: b.unused_types,
            unused_dependencies: b.unused_dependencies,
            unused_dev_dependencies: b.unused_dev_dependencies,
            unused_optional_dependencies: b.unused_optional_dependencies,
            unused_enum_members: b.unused_enum_members,
            unused_class_members: b.unused_class_members,
            // `fallow_config::RegressionBaseline` has no `unused_store_members`
            // field; default to 0 until the config baseline schema gains one.
            unused_namespace_members: 0,
            unused_protected_class_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            unused_store_members: 0,
            // `fallow_config::RegressionBaseline` has no `unprovided_injects`
            // field; default to 0 until the config baseline schema gains one.
            unprovided_injects: 0,
            // `fallow_config::RegressionBaseline` has no `unrendered_components`
            // field; default to 0 until the config baseline schema gains one.
            unrendered_components: 0,
            // `fallow_config::RegressionBaseline` has no `unused_component_props`
            // field; default to 0 until the config baseline schema gains one.
            unused_component_props: 0,
            absent_component_props: b.absent_component_props,
            constant_parameters: b.constant_parameters,
            // `fallow_config::RegressionBaseline` has no `unused_component_emits`
            // field; default to 0 until the config baseline schema gains one.
            unused_component_emits: 0,
            // `fallow_config::RegressionBaseline` has no `unused_component_inputs`
            // field; default to 0 until the config baseline schema gains one.
            unused_component_inputs: 0,
            // `fallow_config::RegressionBaseline` has no `unused_component_outputs`
            // field; default to 0 until the config baseline schema gains one.
            unused_component_outputs: 0,
            // `fallow_config::RegressionBaseline` has no `unused_svelte_events`
            // field; default to 0 until the config baseline schema gains one.
            unused_svelte_events: 0,
            // `fallow_config::RegressionBaseline` has no `unused_effect_layers`
            // field; default to 0 until the config baseline schema gains one.
            unused_effect_layers: 0,
            // `fallow_config::RegressionBaseline` has no `unused_tagged_errors`
            // field; default to 0 until the config baseline schema gains one.
            unused_tagged_errors: 0,
            // `fallow_config::RegressionBaseline` has no `unproduced_catch_tags`
            // field; default to 0 until the config baseline schema gains one.
            unproduced_catch_tags: 0,
            // `fallow_config::RegressionBaseline` has no `unused_server_actions`
            // field; default to 0 until the config baseline schema gains one.
            unused_server_actions: 0,
            // `fallow_config::RegressionBaseline` has no `unused_load_data_keys`
            // field; default to 0 until the config baseline schema gains one.
            unused_load_data_keys: 0,
            unresolved_imports: b.unresolved_imports,
            unlisted_dependencies: b.unlisted_dependencies,
            unlisted_binaries: b.unlisted_binaries,
            duplicate_exports: b.duplicate_exports,
            // `fallow_config::RegressionBaseline` has no `duplicate_export_aliases`
            // field; default to 0 until the config baseline schema gains one.
            duplicate_export_aliases: 0,
            circular_dependencies: b.circular_dependencies,
            re_export_cycles: b.re_export_cycles,
            package_cycles: b.package_cycles,
            type_only_dependencies: b.type_only_dependencies,
            test_only_dependencies: b.test_only_dependencies,
            dev_dependencies_in_production: b.dev_dependencies_in_production,
            boundary_violations: b.boundary_violations,
            boundary_coverage_violations: b.boundary_coverage_violations,
            boundary_call_violations: b.boundary_call_violations,
            policy_violations: b.policy_violations,
        }
    }

    /// Convert to config-embeddable baseline.
    #[must_use]
    pub fn to_config_baseline(&self) -> fallow_config::RegressionBaseline {
        fallow_config::RegressionBaseline {
            analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
            total_findings: self.total_findings,
            absent_component_props: self.absent_component_props,
            constant_parameters: self.constant_parameters,
            unused_files: self.unused_files,
            unused_exports: self.unused_exports,
            unused_types: self.unused_types,
            unused_dependencies: self.unused_dependencies,
            unused_dev_dependencies: self.unused_dev_dependencies,
            unused_optional_dependencies: self.unused_optional_dependencies,
            unused_enum_members: self.unused_enum_members,
            unused_class_members: self.unused_class_members,
            unresolved_imports: self.unresolved_imports,
            unlisted_dependencies: self.unlisted_dependencies,
            unlisted_binaries: self.unlisted_binaries,
            duplicate_exports: self.duplicate_exports,
            circular_dependencies: self.circular_dependencies,
            re_export_cycles: self.re_export_cycles,
            package_cycles: self.package_cycles,
            type_only_dependencies: self.type_only_dependencies,
            test_only_dependencies: self.test_only_dependencies,
            dev_dependencies_in_production: self.dev_dependencies_in_production,
            boundary_violations: self.boundary_violations,
            boundary_coverage_violations: self.boundary_coverage_violations,
            boundary_call_violations: self.boundary_call_violations,
            policy_violations: self.policy_violations,
        }
    }

    /// Per-type deltas (current - baseline) for display. Only includes types with changes.
    pub fn deltas(&self, current: &Self) -> Vec<(&'static str, i64)> {
        let mut deltas = Vec::new();
        macro_rules! push_delta {
            ($field:ident) => {
                push_count_delta(&mut deltas, stringify!($field), self.$field, current.$field);
            };
        }

        push_delta!(unused_files);
        push_delta!(unused_exports);
        push_delta!(unused_types);
        push_delta!(unused_dependencies);
        push_delta!(unused_dev_dependencies);
        push_delta!(unused_optional_dependencies);
        push_delta!(unused_enum_members);
        push_delta!(unused_class_members);
        push_delta!(unused_namespace_members);
        push_delta!(unused_protected_class_members);
        push_delta!(namespace_escapes);
        push_delta!(test_only_exports);
        push_delta!(test_only_files);
        push_delta!(unconsumed_workspace_exports);
        push_delta!(unused_package_imports);
        push_delta!(missing_package_targets);
        push_delta!(low_signal_tests);
        push_delta!(unused_store_members);
        push_delta!(unprovided_injects);
        push_delta!(unrendered_components);
        push_delta!(unused_component_props);
        push_delta!(absent_component_props);
        push_delta!(constant_parameters);
        push_delta!(unused_component_emits);
        push_delta!(unused_component_inputs);
        push_delta!(unused_component_outputs);
        push_delta!(unused_svelte_events);
        push_delta!(unused_effect_layers);
        push_delta!(unused_tagged_errors);
        push_delta!(unproduced_catch_tags);
        push_delta!(unused_server_actions);
        push_delta!(unused_load_data_keys);
        push_delta!(unresolved_imports);
        push_delta!(unlisted_dependencies);
        push_delta!(unlisted_binaries);
        push_delta!(duplicate_exports);
        push_delta!(duplicate_export_aliases);
        push_delta!(circular_dependencies);
        push_delta!(re_export_cycles);
        push_delta!(package_cycles);
        push_delta!(type_only_dependencies);
        push_delta!(test_only_dependencies);
        push_delta!(dev_dependencies_in_production);
        push_delta!(boundary_violations);
        push_delta!(boundary_coverage_violations);
        push_delta!(boundary_call_violations);
        push_delta!(policy_violations);
        deltas
    }
}

fn push_count_delta(
    deltas: &mut Vec<(&'static str, i64)>,
    name: &'static str,
    baseline: usize,
    current: usize,
) {
    let delta = super::signed_delta(current, baseline);
    if delta != 0 {
        deltas.push((name, delta));
    }
}

/// Feature flag counts for the regression baseline of
/// `fallow flags --retirement`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FlagsCounts {
    /// Per-site flag findings in `feature_flags[]`.
    #[serde(default)]
    pub total_flags: usize,
    /// Distinct flags in the retirement report.
    #[serde(default)]
    pub distinct_flags: usize,
    /// Number of flags per retirement reason code.
    #[serde(default)]
    pub by_reason: std::collections::BTreeMap<String, usize>,
}

/// Duplication counts for regression baseline.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DuplicationCounts {
    #[serde(default)]
    /// Number of clone groups after filtering.
    pub clone_groups: usize,
    #[serde(default)]
    /// Percentage of duplicate lines in the report.
    pub duplication_percentage: f64,
}

use fallow_types::flag_retirement::{RetirementReason, RetirementSummary};
impl FlagsCounts {
    /// The counts of one retirement report. `total_flags` is the number of
    /// per-site findings in scope, before `--top`.
    #[must_use]
    pub fn from_summary(summary: &RetirementSummary, total_flags: usize) -> Self {
        Self {
            total_flags,
            distinct_flags: summary.distinct_flags,
            by_reason: summary
                .by_reason
                .iter()
                .map(|(reason, count)| (reason.code().to_string(), *count))
                .collect(),
        }
    }

    /// Number of flags with this retirement reason.
    #[must_use]
    pub fn reason_count(&self, reason: RetirementReason) -> usize {
        self.by_reason.get(reason.code()).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::output_dead_code::*;
    use fallow_types::results::*;
    use std::path::PathBuf;

    #[test]
    fn check_counts_from_results() {
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("a.ts"),
            }));
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: PathBuf::from("b.ts"),
                export_name: "foo".into(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        let counts = CheckCounts::from_results(&results);
        assert_eq!(counts.total_findings, 2);
        assert_eq!(counts.unused_files, 1);
        assert_eq!(counts.unused_exports, 1);
        assert_eq!(counts.unused_types, 0);
    }

    #[test]
    fn absent_prop_counts_survive_saved_config_baselines_and_report_delta() {
        let mut results = AnalysisResults::default();
        let finding = AbsentComponentPropFinding::with_actions(AbsentComponentProp {
            path: PathBuf::from("src/Card.tsx"),
            component_name: "Card".into(),
            framework: "react".into(),
            prop_name: "flag".into(),
            line: 3,
            col: 0,
            has_default: true,
            inspected_call_sites: vec![ComponentPropCallSite {
                path: PathBuf::from("src/main.tsx"),
                line: 5,
                col: 0,
            }],
            explanation: "Review known callers and API intent.".into(),
        });
        results.absent_component_props.push(finding.clone());
        let counts = CheckCounts::from_results(&results);
        assert_eq!(counts.absent_component_props, 1);
        assert_eq!(counts.total_findings, 1);
        let saved = RegressionBaseline {
            schema_version: REGRESSION_SCHEMA_VERSION,
            fallow_version: "3.31.0".into(),
            timestamp: "2026-10-05T12:00:00Z".into(),
            git_sha: None,
            analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
            dead_code: Some(counts),
            duplication: None,
            entry_weight: None,
            flags: None,
        };
        let saved_json = serde_json::to_string(&saved).unwrap();
        let loaded: RegressionBaseline = serde_json::from_str(&saved_json).unwrap();
        let loaded_counts = loaded.dead_code.unwrap();
        assert_eq!(loaded_counts.absent_component_props, 1);
        let config_json = serde_json::to_string(&loaded_counts.to_config_baseline()).unwrap();
        let config: fallow_config::RegressionBaseline = serde_json::from_str(&config_json).unwrap();
        let config_counts = CheckCounts::from_config_baseline(&config);
        assert_eq!(config_counts.absent_component_props, 1);
        assert_eq!(config_counts.total_findings, 1);
        let mut second = finding;
        second.prop.component_name = "Other".into();
        results.absent_component_props.push(second);
        let current = CheckCounts::from_results(&results);
        assert_eq!(current.total_findings, 2);
        assert_eq!(
            config_counts.deltas(&current),
            vec![("absent_component_props", 1)]
        );
        let legacy_counts: CheckCounts = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy_counts.absent_component_props, 0);
    }

    #[test]
    fn deltas_reports_changes_only() {
        let baseline = CheckCounts {
            total_findings: 10,
            unused_files: 5,
            unused_exports: 3,
            unused_types: 2,
            unused_dependencies: 0,
            unused_dev_dependencies: 0,
            unused_optional_dependencies: 0,
            unused_enum_members: 0,
            unused_class_members: 0,
            unused_namespace_members: 0,
            unused_protected_class_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            unused_store_members: 0,
            unprovided_injects: 0,
            unrendered_components: 0,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_component_emits: 0,
            unused_component_inputs: 0,
            unused_component_outputs: 0,
            unused_svelte_events: 0,
            unused_effect_layers: 0,
            unused_tagged_errors: 0,
            unproduced_catch_tags: 0,
            unused_server_actions: 0,
            unused_load_data_keys: 0,
            unresolved_imports: 0,
            unlisted_dependencies: 0,
            unlisted_binaries: 0,
            duplicate_exports: 0,
            duplicate_export_aliases: 0,
            circular_dependencies: 0,
            re_export_cycles: 0,
            package_cycles: 0,
            type_only_dependencies: 0,
            test_only_dependencies: 0,
            dev_dependencies_in_production: 0,
            boundary_violations: 0,
            boundary_coverage_violations: 0,
            boundary_call_violations: 0,
            policy_violations: 0,
        };
        let current = CheckCounts {
            unused_files: 7,   // +2
            unused_exports: 1, // -2
            unused_types: 2,   // 0 (no change)
            ..baseline
        };
        let deltas = baseline.deltas(&current);
        assert_eq!(deltas.len(), 2);
        assert!(deltas.contains(&("unused_files", 2)));
        assert!(deltas.contains(&("unused_exports", -2)));
    }

    #[test]
    fn check_counts_config_roundtrip() {
        let counts = CheckCounts {
            total_findings: 42,
            unused_files: 5,
            unused_exports: 20,
            unused_types: 8,
            unused_dependencies: 3,
            unused_dev_dependencies: 2,
            unused_optional_dependencies: 1,
            unused_enum_members: 1,
            unused_class_members: 1,
            unused_namespace_members: 0,
            unused_protected_class_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            unused_store_members: 0,
            unprovided_injects: 0,
            unrendered_components: 0,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_component_emits: 0,
            unused_component_inputs: 0,
            unused_component_outputs: 0,
            unused_svelte_events: 0,
            unused_effect_layers: 0,
            unused_tagged_errors: 0,
            unproduced_catch_tags: 0,
            unused_server_actions: 0,
            unused_load_data_keys: 0,
            unresolved_imports: 0,
            unlisted_dependencies: 1,
            unlisted_binaries: 0,
            duplicate_exports: 0,
            duplicate_export_aliases: 0,
            circular_dependencies: 0,
            re_export_cycles: 0,
            package_cycles: 0,
            type_only_dependencies: 0,
            test_only_dependencies: 0,
            dev_dependencies_in_production: 0,
            boundary_violations: 0,
            boundary_coverage_violations: 0,
            boundary_call_violations: 0,
            policy_violations: 0,
        };
        let config_baseline = counts.to_config_baseline();
        let roundtripped = CheckCounts::from_config_baseline(&config_baseline);
        assert_eq!(roundtripped.total_findings, 42);
        assert_eq!(roundtripped.unused_files, 5);
        assert_eq!(roundtripped.unused_exports, 20);
        assert_eq!(roundtripped.unused_types, 8);
        assert_eq!(roundtripped.unused_dependencies, 3);
        assert_eq!(roundtripped.unused_dev_dependencies, 2);
        assert_eq!(roundtripped.unused_optional_dependencies, 1);
        assert_eq!(roundtripped.unused_enum_members, 1);
        assert_eq!(roundtripped.unused_class_members, 1);
        assert_eq!(roundtripped.unresolved_imports, 0);
        assert_eq!(roundtripped.unlisted_dependencies, 1);
        assert_eq!(roundtripped.duplicate_exports, 0);
        assert_eq!(roundtripped.circular_dependencies, 0);
        assert_eq!(roundtripped.type_only_dependencies, 0);
        assert_eq!(roundtripped.test_only_dependencies, 0);
    }

    #[test]
    fn deltas_empty_when_identical() {
        let counts = CheckCounts {
            total_findings: 10,
            unused_files: 5,
            unused_exports: 3,
            unused_types: 2,
            unused_dependencies: 0,
            unused_dev_dependencies: 0,
            unused_optional_dependencies: 0,
            unused_enum_members: 0,
            unused_class_members: 0,
            unused_namespace_members: 0,
            unused_protected_class_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            unused_store_members: 0,
            unprovided_injects: 0,
            unrendered_components: 0,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_component_emits: 0,
            unused_component_inputs: 0,
            unused_component_outputs: 0,
            unused_svelte_events: 0,
            unused_effect_layers: 0,
            unused_tagged_errors: 0,
            unproduced_catch_tags: 0,
            unused_server_actions: 0,
            unused_load_data_keys: 0,
            unresolved_imports: 0,
            unlisted_dependencies: 0,
            unlisted_binaries: 0,
            duplicate_exports: 0,
            duplicate_export_aliases: 0,
            circular_dependencies: 0,
            re_export_cycles: 0,
            package_cycles: 0,
            type_only_dependencies: 0,
            test_only_dependencies: 0,
            dev_dependencies_in_production: 0,
            boundary_violations: 0,
            boundary_coverage_violations: 0,
            boundary_call_violations: 0,
            policy_violations: 0,
        };
        let deltas = counts.deltas(&counts);
        assert!(deltas.is_empty());
    }

    #[test]
    fn deltas_all_categories_changed() {
        let baseline = CheckCounts::from_results(&AnalysisResults::default());
        let current = CheckCounts {
            total_findings: 15,
            unused_files: 1,
            unused_exports: 1,
            unused_types: 1,
            unused_dependencies: 1,
            unused_dev_dependencies: 1,
            unused_optional_dependencies: 1,
            unused_enum_members: 1,
            unused_class_members: 1,
            unused_namespace_members: 1,
            unused_protected_class_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            unused_store_members: 1,
            unprovided_injects: 1,
            unrendered_components: 1,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_component_emits: 0,
            unused_component_inputs: 0,
            unused_component_outputs: 0,
            unused_svelte_events: 0,
            unused_effect_layers: 0,
            unused_tagged_errors: 0,
            unproduced_catch_tags: 0,
            unused_server_actions: 0,
            unused_load_data_keys: 0,
            unresolved_imports: 1,
            unlisted_dependencies: 1,
            unlisted_binaries: 0,
            duplicate_exports: 1,
            duplicate_export_aliases: 0,
            circular_dependencies: 1,
            re_export_cycles: 0,
            package_cycles: 0,
            type_only_dependencies: 1,
            test_only_dependencies: 1,
            dev_dependencies_in_production: 0,
            boundary_violations: 1,
            boundary_coverage_violations: 0,
            boundary_call_violations: 0,
            policy_violations: 0,
        };
        let deltas = baseline.deltas(&current);
        assert_eq!(deltas.len(), 19);
        for (_, d) in &deltas {
            assert_eq!(*d, 1);
        }
    }

    #[test]
    fn baseline_json_with_unknown_check_fields_deserializes() {
        let json = r#"{
            "schema_version": 3,
            "fallow_version": "3.0.0",
            "timestamp": "2026-03-27T10:00:00Z",
            "dead_code": {
                "total_findings": 10,
                "unused_files": 2,
                "some_future_field": 99
            }
        }"#;
        let loaded: Result<RegressionBaseline, _> = serde_json::from_str(json);
        assert!(loaded.is_ok());
        let loaded = loaded.unwrap();
        assert_eq!(loaded.dead_code.as_ref().unwrap().total_findings, 10);
    }

    #[test]
    fn zero_valued_package_import_counts_are_omitted_from_baseline_json() {
        let counts = CheckCounts::from_results(&AnalysisResults::default());
        let json = serde_json::to_value(&counts).expect("serialize CheckCounts");
        assert!(json.get("unused_package_imports").is_none());
        assert!(json.get("missing_package_targets").is_none());
    }
}
