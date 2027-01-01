use fallow_types::results::AnalysisResults;

use fallow_types::rules::RuleSet;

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
    /// Settings that affect the total. Older files omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_settings: Option<Vec<String>>,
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

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires a reference"
)]
const fn is_zero(count: &usize) -> bool {
    *count == 0
}

// Keep the file fields, totals and deltas in one list. The component health
// rules contribute only the findings that the run enforces.
macro_rules! for_each_count {
    ($($(#[$attr:meta])* $field:ident $(=> $counter:ident)?,)+) => {
        /// Saved finding counts. Older files supply zero for absent fields.
        #[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
        #[serde(default)]
        pub struct CheckCounts {
            /// Total before the comparison selects the applicable rules.
            pub total_findings: usize,
            $(
                #[doc = concat!("Count of `", stringify!($field), "` findings.")]
                $(#[$attr])*
                pub $field: usize,
            )+
        }

        impl CheckCounts {
            const EMPTY: Self = Self { total_findings: 0, $($field: 0,)+ };

            /// Count each category in the filtered report.
            #[must_use]
            pub const fn from_results(results: &AnalysisResults) -> Self {
                Self {
                    total_findings: results.total_findings(),
                    $($field: for_each_count!(@count results, $field $(, $counter)?),)+
                }
            }

            pub(super) fn unnamed_findings(&self) -> usize {
                self.total_findings$(.saturating_sub(self.$field))+
            }

            pub(super) fn retain(&mut self, reported: RuleSet, unnamed: usize) {
                self.total_findings = unnamed;
                $(
                    retain_count(&mut self.$field, &mut self.total_findings, stringify!($field), reported);
                )+
            }

            /// Return the change in each count that differs.
            pub fn deltas(&self, current: &Self) -> Vec<(&'static str, i64)> {
                let mut deltas = Vec::new();
                $(push_count_delta(&mut deltas, stringify!($field), self.$field, current.$field);)+
                deltas
            }
        }
    };
    (@count $results:ident, $field:ident) => { $results.$field.len() };
    (@count $results:ident, $field:ident, $counter:ident) => { $results.$counter() };
}

for_each_count! {
    unused_files,
    unused_exports,
    unused_types,
    unused_dependencies,
    unused_dev_dependencies,
    unused_optional_dependencies,
    unused_enum_members,
    unused_class_members,
    unused_namespace_members,
    #[serde(skip_serializing_if = "is_zero")]
    unused_protected_class_members,
    #[serde(skip_serializing_if = "is_zero")]
    unused_frozen_object_members,
    #[serde(skip_serializing_if = "is_zero")]
    namespace_escapes,
    #[serde(skip_serializing_if = "is_zero")]
    test_only_exports,
    #[serde(skip_serializing_if = "is_zero")]
    test_only_files,
    #[serde(skip_serializing_if = "is_zero")]
    unconsumed_workspace_exports,
    #[serde(skip_serializing_if = "is_zero")]
    unused_package_imports,
    #[serde(skip_serializing_if = "is_zero")]
    missing_package_targets,
    #[serde(skip_serializing_if = "is_zero")]
    low_signal_tests,
    #[serde(skip_serializing_if = "is_zero")]
    missing_unique_constraints,
    unused_store_members,
    unprovided_injects,
    #[serde(skip_serializing_if = "is_zero")]
    writes_outside_transaction,
    unrendered_components,
    unused_component_props,
    absent_component_props,
    #[serde(skip_serializing_if = "is_zero")]
    constant_parameters,
    #[serde(skip_serializing_if = "is_zero")]
    unused_return_keys,
    #[serde(skip_serializing_if = "is_zero")]
    unused_argument_keys,
    #[serde(skip_serializing_if = "is_zero")]
    absent_component_slots,
    #[serde(skip_serializing_if = "is_zero")]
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
    circular_dependencies,
    re_export_cycles,
    package_cycles,
    type_only_dependencies,
    test_only_dependencies,
    dev_dependencies_in_production,
    boundary_violations,
    boundary_coverage_violations,
    boundary_call_violations,
    policy_violations,
    #[serde(skip_serializing_if = "is_zero")]
    private_type_leaks,
    #[serde(skip_serializing_if = "is_zero")]
    deprecated_exports_in_use,
    #[serde(skip_serializing_if = "is_zero")]
    stale_suppressions,
    #[serde(skip_serializing_if = "is_zero")]
    unused_catalog_entries,
    #[serde(skip_serializing_if = "is_zero")]
    empty_catalog_groups,
    #[serde(skip_serializing_if = "is_zero")]
    unresolved_catalog_references,
    #[serde(skip_serializing_if = "is_zero")]
    unused_dependency_overrides,
    #[serde(skip_serializing_if = "is_zero")]
    misconfigured_dependency_overrides,
    #[serde(skip_serializing_if = "is_zero")]
    invalid_client_exports,
    #[serde(skip_serializing_if = "is_zero")]
    mixed_client_server_barrels,
    #[serde(skip_serializing_if = "is_zero")]
    misplaced_directives,
    #[serde(skip_serializing_if = "is_zero")]
    route_collisions,
    #[serde(skip_serializing_if = "is_zero")]
    dynamic_segment_name_conflicts,
    #[serde(skip_serializing_if = "is_zero")]
    prop_drilling_chains => enforced_prop_drilling_count,
    #[serde(skip_serializing_if = "is_zero")]
    thin_wrappers => enforced_thin_wrapper_count,
    #[serde(skip_serializing_if = "is_zero")]
    duplicate_prop_shapes => enforced_duplicate_prop_shape_count,
}

fn retain_count(count: &mut usize, total: &mut usize, key: &str, reported: RuleSet) {
    if *count == 0 {
        return;
    }
    if RuleSet::for_result_key(key).is_some_and(|rules| !reported.intersection(rules).is_empty()) {
        *total = total.saturating_add(*count);
    } else {
        *count = 0;
    }
}

impl CheckCounts {
    /// Keep only the counts of the requested analysis.
    pub fn select_architecture(&mut self, selection: super::ArchitectureSelection) {
        super::CountScope::from(selection).project(self);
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
            absent_component_props: b.absent_component_props,
            constant_parameters: b.constant_parameters,
            unused_return_keys: b.unused_return_keys,
            unused_argument_keys: b.unused_argument_keys,
            absent_component_slots: b.absent_component_slots,
            absent_component_listeners: b.absent_component_listeners,
            unresolved_imports: b.unresolved_imports,
            unlisted_dependencies: b.unlisted_dependencies,
            unlisted_binaries: b.unlisted_binaries,
            duplicate_exports: b.duplicate_exports,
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
            ..Self::EMPTY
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
            unused_return_keys: self.unused_return_keys,
            unused_argument_keys: self.unused_argument_keys,
            absent_component_slots: self.absent_component_slots,
            absent_component_listeners: self.absent_component_listeners,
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
            count_settings: None,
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
            unused_frozen_object_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            missing_unique_constraints: 0,
            unused_store_members: 0,
            unprovided_injects: 0,
            writes_outside_transaction: 0,
            unrendered_components: 0,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_return_keys: 0,
            unused_argument_keys: 0,
            absent_component_slots: 0,
            absent_component_listeners: 0,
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
            ..CheckCounts::default()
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
            unused_frozen_object_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            missing_unique_constraints: 0,
            unused_store_members: 0,
            unprovided_injects: 0,
            writes_outside_transaction: 0,
            unrendered_components: 0,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_return_keys: 0,
            unused_argument_keys: 0,
            absent_component_slots: 0,
            absent_component_listeners: 0,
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
            ..CheckCounts::default()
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
            unused_frozen_object_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            missing_unique_constraints: 0,
            unused_store_members: 0,
            unprovided_injects: 0,
            writes_outside_transaction: 0,
            unrendered_components: 0,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_return_keys: 0,
            unused_argument_keys: 0,
            absent_component_slots: 0,
            absent_component_listeners: 0,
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
            ..CheckCounts::default()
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
            unused_frozen_object_members: 0,
            namespace_escapes: 0,
            test_only_exports: 0,
            test_only_files: 0,
            unconsumed_workspace_exports: 0,
            unused_package_imports: 0,
            missing_package_targets: 0,
            low_signal_tests: 0,
            missing_unique_constraints: 0,
            unused_store_members: 1,
            unprovided_injects: 1,
            writes_outside_transaction: 0,
            unrendered_components: 1,
            unused_component_props: 0,
            absent_component_props: 0,
            constant_parameters: 0,
            unused_return_keys: 0,
            unused_argument_keys: 0,
            absent_component_slots: 0,
            absent_component_listeners: 0,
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
            ..CheckCounts::default()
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
