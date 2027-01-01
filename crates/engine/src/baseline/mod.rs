use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::path::Path;

use fallow_types::extract::is_anonymous_function_name;
use fallow_types::identity::{IdentifiedFinding, IdentityPaths};

use crate::duplication::DuplicationReport;

mod decorated_names;
mod upgrade_clones;
pub use decorated_names::v3_names_that_changed;
pub use upgrade_clones::{
    BaselineCloneUpgrade, CloneKeys, clone_keys_need_files, matching_clone_keys,
};

/// Strip the project root from a path to produce a portable relative key.
///
/// Both `path` and `root` must be in the same form (both canonicalized or both
/// not) for `strip_prefix` to succeed. The analysis pipeline keeps all paths
/// non-canonicalized, so this invariant holds in practice.
fn relative_path(path: &Path, root: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => {
            tracing::debug!(
                path = %path.display(),
                root = %root.display(),
                "baseline key: path is not under project root, using absolute path as key"
            );
            path.to_string_lossy().replace('\\', "/")
        }
    }
}

/// Call `$callback!` with every finding field of a dead-code baseline. The
/// save path and the canonical filter read this one list, so a field cannot
/// be saved without being matched.
macro_rules! with_baseline_fields {
    ($callback:ident) => {
        $callback!(
            unused_files,
            unused_exports,
            unused_types,
            private_type_leaks,
            deprecated_exports_in_use,
            unused_dependencies,
            unused_dev_dependencies,
            circular_dependencies,
            re_export_cycles,
            package_cycles,
            unused_optional_dependencies,
            unused_enum_members,
            unused_class_members,
            unused_store_members,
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
            unprovided_injects,
            writes_outside_transaction,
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
            boundary_violations,
            boundary_coverage_violations,
            boundary_call_violations,
            policy_violations,
            stale_suppressions,
            unused_catalog_entries,
            empty_catalog_groups,
            unresolved_catalog_references,
            unused_dependency_overrides,
            misconfigured_dependency_overrides,
            invalid_client_exports,
            mixed_client_server_barrels,
            misplaced_directives,
            route_collisions,
            dynamic_segment_name_conflicts,
            prop_drilling_chains,
            thin_wrappers,
            duplicate_prop_shapes,
        )
    };
}

mod config_keys;
mod duplication_load;
mod finding_counts;
mod install_state;

use finding_counts::{baseline_finding_count, cascade_hidden_matches};

mod health_categories;
pub(crate) use health_categories::{
    HEALTH_FINDING_DIMENSIONS as GROWTH_HEALTH_DIMENSIONS,
    HEALTH_FINDING_SEVERITIES as GROWTH_HEALTH_SEVERITIES,
    HealthFindingCategory as GrowthHealthCategory, HealthFindingDimension as GrowthHealthDimension,
};
use health_categories::{
    HEALTH_FINDING_DIMENSIONS, HEALTH_FINDING_SEVERITIES, HealthFindingCategory,
    HealthFindingDimension, health_finding_counts, severity_counts_for_dimension, severity_index,
};
mod anchors;
pub(crate) use anchors::lower_anchor;
mod health_match;
#[cfg(test)]
pub(crate) use health_match::filter_new_health_findings;
use health_match::{HealthMatch, match_health_baseline};
mod identity_counts;
pub(crate) use identity_counts::match_severity_slots;
use identity_counts::severity_tightenings;
mod container;
pub(crate) use container::root_relative_arg;
pub use container::{BaselineFile, BaselineSettings};
mod prune;
pub mod saved_file;
mod saved_scope;
mod stale_advice;
mod staleness;
pub use staleness::BaselineStaleness;

pub(crate) use config_keys::configured_baseline_key;
pub use config_keys::{
    BaselineConfigKeys, BaselineRequest, EffectiveBaseline, configured_baseline, effective_baseline,
};
pub use duplication_load::{
    AppliedDuplicationBaseline, apply_duplication_baseline, duplication_comparison_scope_reasons,
    filter_new_clone_groups,
};
pub use install_state::install_state_diagnostic;
#[cfg(test)]
pub(crate) use install_state::saved_node_modules_state;
pub use prune::{
    BaselinePrune, BaselinePruneRefusal, PrunedEntry, TightenedEntry, prune_dead_code_baseline,
    prune_duplication_baseline, prune_health_baseline,
};
pub use saved_scope::*;
pub use staleness::health_stale_baseline_gate_trips;

/// The sorted canonical keys of `items`, one for each occurrence.
fn canonical_keys<T: IdentifiedFinding>(items: &[T], paths: &IdentityPaths<'_>) -> Vec<String> {
    let mut keys: Vec<String> = items.iter().map(|item| item.canonical_key(paths)).collect();
    keys.sort_unstable();
    keys
}

/// Remove the findings that a saved occurrence covers. Each saved key hides
/// one current finding with the same canonical key, in input order.
fn retain_unsaved<T: IdentifiedFinding>(
    items: &mut Vec<T>,
    saved: &[String],
    paths: &IdentityPaths<'_>,
) {
    if saved.is_empty() {
        return;
    }
    let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
    for key in saved {
        *remaining.entry(key.as_str()).or_default() += 1;
    }
    items.retain(|item| !consume_baseline_key(&mut remaining, &item.canonical_key(paths)));
}

/// Stale fraction (in percent) at which a partial-staleness warning fires.
///
/// A little drift is the normal state of a living baseline, so warning on any
/// stale entry would train people to ignore the note. A quarter of the
/// baseline matching nothing means the gate protects meaningfully less than
/// what was saved. Shared by the dead-code and health baselines so the two
/// warnings cannot drift apart.
const STALE_WARN_PERCENT: usize = 25;

/// True when `stale_entries` out of `baseline_entries` is a large enough share
/// to be worth warning about.
///
/// The threshold alone; [`BaselineStaleness::warning`] owns the surrounding
/// guards and is what commands call.
#[must_use]
const fn stale_share_warrants_warning(baseline_entries: usize, stale_entries: usize) -> bool {
    stale_entries > 0 && stale_entries * 100 >= baseline_entries * STALE_WARN_PERCENT
}

/// Which advisory warning a loaded baseline earns, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaselineStalenessWarning {
    /// Say nothing: the baseline is fresh enough, or this run cannot judge it.
    None,
    /// Nothing in the baseline matched, and there were findings to match.
    ZeroOverlap,
    /// A large enough share of the baseline matched nothing.
    Partial,
}

/// [`BaselineStaleness::trips_gate`] over the three counts it reads, for
/// callers that carry the numbers in their own output type.
#[must_use]
pub const fn stale_baseline_gate_trips(
    entries: usize,
    matched: usize,
    change_scoped: bool,
) -> bool {
    !change_scoped && entries > 0 && matched < entries
}

/// The analysis that owns a baseline section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BaselineKind {
    /// Saved by `fallow dead-code`, and by
    /// `fallow architecture`.
    ///
    /// The kind names the baseline format, not the command: `fallow
    /// architecture` runs the dead-code analysis, so it writes and reads this
    /// format although its JSON envelope has `kind: "architecture"`.
    DeadCode,
    /// Saved by `fallow duplication`.
    Duplication,
    /// Saved by `fallow health`.
    Health,
}

impl BaselineKind {
    /// The token this kind is written as, which is also the command to run.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DeadCode => "dead-code",
            Self::Duplication => "duplication",
            Self::Health => "health",
        }
    }
}

/// The canonical dead-code and architecture key scheme.
pub const BASELINE_KEY_SCHEME: &str = fallow_types::identity::DEAD_CODE_ID_SCHEME;

/// Canonical keys grouped by rule. Each occurrence consumes one saved key.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineData {
    settings: BaselineSettings,
    analysis_identity: install_state::BaselineAnalysisIdentity,
    identity: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scope_reasons: Vec<String>,
    unused_files: Vec<String>,
    unused_exports: Vec<String>,
    unused_types: Vec<String>,
    #[serde(default)]
    private_type_leaks: Vec<String>,
    #[serde(default)]
    deprecated_exports_in_use: Vec<String>,
    unused_dependencies: Vec<String>,
    unused_dev_dependencies: Vec<String>,
    #[serde(default)]
    circular_dependencies: Vec<String>,
    #[serde(default)]
    re_export_cycles: Vec<String>,
    #[serde(default)]
    package_cycles: Vec<String>,
    #[serde(default)]
    unused_optional_dependencies: Vec<String>,
    #[serde(default)]
    unused_enum_members: Vec<String>,
    #[serde(default)]
    unused_class_members: Vec<String>,
    #[serde(default)]
    unused_store_members: Vec<String>,
    #[serde(default)]
    unused_namespace_members: Vec<String>,
    /// Unused protected class members, keyed by `file:parent.member`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused_protected_class_members: Vec<String>,
    /// Unused frozen object members, keyed by `file:parent.member`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused_frozen_object_members: Vec<String>,
    /// Namespace escapes, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    namespace_escapes: Vec<String>,
    /// Test-only exports, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    test_only_exports: Vec<String>,
    /// Test-only files, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    test_only_files: Vec<String>,
    /// Unconsumed workspace exports, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unconsumed_workspace_exports: Vec<String>,
    /// Unused package.json #imports keys, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused_package_imports: Vec<String>,
    /// Missing package.json imports/exports targets, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    missing_package_targets: Vec<String>,
    /// Low-signal tests, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    low_signal_tests: Vec<String>,
    /// Missing unique constraints, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    missing_unique_constraints: Vec<String>,
    #[serde(default)]
    unprovided_injects: Vec<String>,
    /// Writes outside a transaction, keyed by the canonical finding identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    writes_outside_transaction: Vec<String>,
    #[serde(default)]
    unrendered_components: Vec<String>,
    #[serde(default)]
    unused_component_props: Vec<String>,
    #[serde(default)]
    absent_component_props: Vec<String>,
    #[serde(default)]
    constant_parameters: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused_return_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unused_argument_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    absent_component_slots: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    absent_component_listeners: Vec<String>,
    #[serde(default)]
    unused_component_emits: Vec<String>,
    #[serde(default)]
    unused_component_inputs: Vec<String>,
    #[serde(default)]
    unused_component_outputs: Vec<String>,
    #[serde(default)]
    unused_svelte_events: Vec<String>,
    #[serde(default)]
    unused_effect_layers: Vec<String>,
    #[serde(default)]
    unused_tagged_errors: Vec<String>,
    #[serde(default)]
    unproduced_catch_tags: Vec<String>,
    #[serde(default)]
    unused_server_actions: Vec<String>,
    #[serde(default)]
    unused_load_data_keys: Vec<String>,
    #[serde(default)]
    unresolved_imports: Vec<String>,
    #[serde(default)]
    unlisted_dependencies: Vec<String>,
    #[serde(default)]
    unlisted_binaries: Vec<String>,
    #[serde(default)]
    duplicate_exports: Vec<String>,
    #[serde(default)]
    duplicate_export_aliases: Vec<String>,
    #[serde(default)]
    type_only_dependencies: Vec<String>,
    #[serde(default)]
    test_only_dependencies: Vec<String>,
    #[serde(default)]
    dev_dependencies_in_production: Vec<String>,
    #[serde(default)]
    boundary_violations: Vec<String>,
    #[serde(default)]
    boundary_coverage_violations: Vec<String>,
    #[serde(default)]
    boundary_call_violations: Vec<String>,
    #[serde(default)]
    policy_violations: Vec<String>,
    #[serde(default)]
    stale_suppressions: Vec<String>,
    #[serde(default)]
    unused_catalog_entries: Vec<String>,
    #[serde(default)]
    empty_catalog_groups: Vec<String>,
    #[serde(default)]
    unresolved_catalog_references: Vec<String>,
    #[serde(default)]
    unused_dependency_overrides: Vec<String>,
    #[serde(default)]
    misconfigured_dependency_overrides: Vec<String>,
    #[serde(default)]
    invalid_client_exports: Vec<String>,
    #[serde(default)]
    mixed_client_server_barrels: Vec<String>,
    #[serde(default)]
    misplaced_directives: Vec<String>,
    #[serde(default)]
    route_collisions: Vec<String>,
    #[serde(default)]
    dynamic_segment_name_conflicts: Vec<String>,
    #[serde(default)]
    prop_drilling_chains: Vec<String>,
    #[serde(default)]
    thin_wrappers: Vec<String>,
    #[serde(default)]
    duplicate_prop_shapes: Vec<String>,
}

impl BaselineData {
    /// Build baseline keys from analysis results under the syntactic identity.
    #[cfg(test)]
    fn from_results(results: &crate::results::AnalysisResults, root: &Path) -> Self {
        Self::from_results_with_identity(
            results,
            root,
            fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
        )
    }

    /// Build baseline keys from analysis results, stamping the given analysis
    /// identity so later loads can reject baselines produced under an
    /// incompatible analysis mode.
    ///
    /// Every entry is a canonical key, written once for each occurrence and
    /// sorted, so the file does not change when findings move.
    pub fn from_results_with_identity(
        results: &crate::results::AnalysisResults,
        root: &Path,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity,
    ) -> Self {
        let paths = IdentityPaths::new(root);
        macro_rules! build {
            ($($field:ident),* $(,)?) => {
                Self {
                    settings: BaselineSettings::dead_code(&analysis_identity, fallow_output::BaselineMode::default()),
                    analysis_identity: analysis_identity.into(),
                    identity: BASELINE_KEY_SCHEME.to_owned(),
                    scope_reasons: Vec::new(),
                    $($field: canonical_keys(&results.$field, &paths),)*
                }
            };
        }
        with_baseline_fields!(build)
    }

    /// The analysis identity this baseline was captured under.
    #[must_use]
    pub(crate) const fn analysis_identity(
        &self,
    ) -> &fallow_types::semantic::SemanticAnalysisIdentity {
        &self.analysis_identity.semantic
    }

    /// Total number of entries across all categories.
    fn total_entries(&self) -> usize {
        self.count_entries()
    }
}

fn filter_new_findings(
    mut results: crate::results::AnalysisResults,
    baseline: &BaselineData,
    root: &Path,
) -> crate::results::AnalysisResults {
    let paths = IdentityPaths::new(root);
    macro_rules! retain {
        ($($field:ident),* $(,)?) => {
            $(retain_unsaved(&mut results.$field, &baseline.$field, &paths);)*
        };
    }
    with_baseline_fields!(retain);
    results
}

/// Why a dead-code baseline could not be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeadCodeBaselineError {
    /// The file is not valid JSON, or a dead-code baseline with a missing or
    /// wrong field.
    Parse(String),
    /// The baseline was saved with another analysis identity, for example a
    /// type-aware run. The fields that differ are listed.
    IncompatibleIdentity(Vec<&'static str>),
}

/// Apply a dead-code baseline to a result.
///
/// The CLI (`--baseline`) and the programmatic API read a baseline through this
/// one function, so a baseline hides the same findings on every surface.
/// `content` is the text of the baseline file. `change_scoped` is true when the
/// run analyzed only part of the project; see [`BaselineStaleness`].
///
/// # Errors
///
/// Returns [`DeadCodeBaselineError`] when the file is not valid JSON, is a
/// broken dead-code baseline, or was saved with an incompatible analysis
/// identity.
pub fn apply_dead_code_baseline(
    results: &mut crate::results::AnalysisResults,
    content: &str,
    root: &Path,
    identity: &fallow_types::semantic::SemanticAnalysisIdentity,
    mode: fallow_output::BaselineMode,
    change_scoped: bool,
) -> Result<BaselineStaleness, DeadCodeBaselineError> {
    let baseline = BaselineFile::parse(content)
        .map_err(DeadCodeBaselineError::Parse)?
        .dead_code
        .ok_or_else(|| {
            DeadCodeBaselineError::Parse(BaselineFile::missing(BaselineKind::DeadCode))
        })?;
    let saved_identity = baseline.analysis_identity();
    let incompatible = saved_identity.incompatible_option_fields(identity);
    if !incompatible.is_empty() {
        return Err(DeadCodeBaselineError::IncompatibleIdentity(incompatible));
    }
    baseline
        .settings
        .check(&BaselineSettings::dead_code(identity, mode))
        .map_err(DeadCodeBaselineError::Parse)?;
    let less_complete = identity
        .completeness
        .is_less_complete_than(saved_identity.completeness);
    let before = baseline_finding_count(results);
    let hidden_matched = cascade_hidden_matches(results, &baseline, root);
    *results = filter_new_findings(std::mem::take(results), &baseline, root);
    Ok(BaselineStaleness {
        entries: baseline.total_entries(),
        matched: before.saturating_sub(baseline_finding_count(results)) + hidden_matched,
        current_findings: before,
        change_scoped,
        less_complete,
    })
}

/// Canonical clone identities include the number of instances.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicationBaselineData {
    /// Effective options of the detector.
    pub settings: BaselineSettings,
    /// Normalized content keys used by current binaries.
    pub(crate) normalized_clone_fingerprints: Vec<String>,
}

impl DuplicationBaselineData {
    /// Build the sorted list of clone identities.
    pub fn from_report(report: &DuplicationReport, _root: &Path) -> Self {
        let fingerprints =
            crate::duplication::CloneFingerprintSet::from_groups(&report.clone_groups);
        let mut keys: Vec<_> = report
            .clone_groups
            .iter()
            .map(|group| clone_group_fingerprint_key(group, &fingerprints))
            .collect();
        keys.sort();
        Self {
            settings: BaselineSettings::duplication(
                &fallow_config::DuplicationConfig::default(),
                false,
            ),
            normalized_clone_fingerprints: keys,
        }
    }

    /// True when the baseline holds a key that older versions gave to every
    /// clone group whose code did not parse on its own. A re-save replaces it.
    #[must_use]
    fn has_unparsed_collision_keys(&self) -> bool {
        self.normalized_clone_fingerprints
            .iter()
            .any(|key| crate::duplication::is_unparsed_collision_key(key))
    }

    /// Number of baseline entries actually used for comparison.
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.normalized_clone_fingerprints.len()
    }
}

/// Generate the normalized, location-independent key written by new baselines.
fn clone_group_fingerprint_key(
    group: &crate::duplication::CloneGroup,
    fingerprints: &crate::duplication::CloneFingerprintSet,
) -> String {
    fingerprints.ignored_clone_key_for_group(group)
}

fn consume_baseline_key(remaining: &mut FxHashMap<&str, usize>, key: &str) -> bool {
    match remaining.get_mut(key) {
        Some(count) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    }
}

/// Recompute duplication statistics after filtering (baseline or `--changed-since`).
///
/// Covered lines are the union of the line ranges of each file, so
/// overlapping clone instances do not count a line two times.
pub fn recompute_stats(report: &DuplicationReport) -> crate::duplication::DuplicationStats {
    crate::duplication::recompute_stats(report)
}

/// Per-function health identities and severity counts.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthBaselineData {
    pub(crate) settings: BaselineSettings,
    pub(crate) identity_finding_counts: HealthFindingCountMap,
    /// Complexity values at the last save or prune. Older containers have none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) anchors: BTreeMap<String, fallow_output::AuditAnchor>,
    /// Stable runtime-coverage finding IDs from the sidecar.
    #[serde(default)]
    pub(crate) runtime_coverage_findings: Vec<String>,
    /// Line-move-tolerant runtime-coverage suppression keys of the form
    /// `path\0name\0source_hash`. Unlike `runtime_coverage_findings` (whose
    /// keys hash the start line and so churn when a function moves), the
    /// `source_hash` component is the content digest of the function body, so a
    /// moved-but-unedited function keeps the same key and stays suppressed.
    /// Only findings whose `source_hash` is present contribute an entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) runtime_coverage_source_hashes: Vec<String>,
    /// Refactoring target keys: `relative_path:category`.
    #[serde(default)]
    pub(crate) target_keys: Vec<String>,
}

/// Serialized per-bucket finding tally inside a health baseline file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HealthBaselineCount {
    count: usize,
}

type HealthFindingCountMap = BTreeMap<String, BTreeMap<String, HealthBaselineCount>>;

/// How a saved health baseline is matched against current findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HealthBaselineMode {
    #[default]
    /// Match per function identity (path plus function name) and finding
    /// category. A hotspot that replaces another hotspot in the same file is
    /// reported, while line shifts and in-place edits stay suppressed.
    ///
    /// Identity buckets tolerate file moves conservatively: a bucket whose
    /// path no longer exists on disk follows its function name to a new path
    /// when exactly one unclaimed current bucket carries that name, resolved
    /// by `moved_identity_bucket_remaps`.
    Identity,
}

impl HealthBaselineData {
    /// Build a health baseline from findings and targets.
    pub(crate) fn from_findings(
        findings: &[fallow_output::ComplexityViolation],
        runtime_coverage_findings: &[fallow_output::RuntimeCoverageFinding],
        targets: &[fallow_output::RefactoringTarget],
        root: &Path,
    ) -> Self {
        Self {
            settings: BaselineSettings::health(
                &fallow_config::HealthConfig::default(),
                crate::health::HealthThresholdOverrides::default(),
                false,
                &fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
            ),
            anchors: anchors::collect(findings, root),
            identity_finding_counts: health_finding_counts(
                findings,
                root,
                HealthBaselineMode::Identity,
            ),
            runtime_coverage_findings: runtime_coverage_findings
                .iter()
                .map(|f| runtime_coverage_finding_key(f, root))
                .collect(),
            runtime_coverage_source_hashes: runtime_coverage_findings
                .iter()
                .filter_map(|f| runtime_coverage_source_hash_key(f, root))
                .collect(),
            target_keys: targets
                .iter()
                .map(|t| target_baseline_key(t, root))
                .collect(),
        }
    }
}

/// Generate a stable key for a refactoring target: `relative_path:category`.
fn target_baseline_key(target: &fallow_output::RefactoringTarget, root: &Path) -> String {
    format!(
        "{}:{}",
        relative_path(&target.path, root),
        target.category.label()
    )
}

fn health_bucket_key(
    finding: &fallow_output::ComplexityViolation,
    root: &Path,
    _mode: HealthBaselineMode,
) -> String {
    let path = relative_path(&finding.path, root);
    format!("{path}\0{}", finding.name)
}

fn identity_bucket_parts(key: &str) -> Option<(&str, &str)> {
    key.split_once('\0')
}

/// Conservative file-move tolerance for identity baseline buckets.
///
/// A baseline bucket follows its function to a new path only when every one of
/// these holds:
///
/// - the bucket matched no current bucket at its saved path,
/// - the saved path no longer exists on disk under the project root, so the
///   file was moved or deleted rather than merely fixed,
/// - exactly one current bucket carries the same function name at a path the
///   baseline does not already cover,
/// - no other retired baseline bucket claims that same candidate.
///
/// The function name is the only identity component that survives a move, so
/// anything more permissive would risk transferring allowance between
/// unrelated functions. Anonymous placeholders never match. The result is
/// deterministic: both maps iterate in `BTreeMap` order and the
/// exactly-one rules make the outcome independent of iteration order.
fn moved_identity_bucket_remaps(
    baseline_counts: &HealthFindingCountMap,
    current_counts: &HealthFindingCountMap,
    root: &Path,
) -> Vec<(String, String)> {
    let mut candidates_by_name: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for key in current_counts.keys() {
        if baseline_counts.contains_key(key) {
            continue;
        }
        if let Some((_, name)) = identity_bucket_parts(key)
            && name != fallow_output::FILE_LINES_FINDING_NAME
            && !is_anonymous_function_name(name)
        {
            candidates_by_name.entry(name).or_default().push(key);
        }
    }

    let mut proposals: Vec<(&str, &str)> = Vec::new();
    let mut claims: FxHashMap<&str, usize> = FxHashMap::default();
    for key in baseline_counts.keys() {
        if current_counts.contains_key(key.as_str()) {
            continue;
        }
        let Some((path, name)) = identity_bucket_parts(key) else {
            continue;
        };
        if is_anonymous_function_name(name) || root.join(path).exists() {
            continue;
        }
        if let Some(candidates) = candidates_by_name.get(name)
            && let [only_candidate] = candidates.as_slice()
        {
            proposals.push((key.as_str(), only_candidate));
            *claims.entry(only_candidate).or_default() += 1;
        }
    }

    proposals
        .into_iter()
        .filter(|(_, candidate)| claims.get(candidate) == Some(&1))
        .map(|(old, new)| (old.to_string(), new.to_string()))
        .collect()
}

fn runtime_coverage_finding_key(
    finding: &fallow_output::RuntimeCoverageFinding,
    _root: &Path,
) -> String {
    finding
        .stable_id
        .clone()
        .unwrap_or_else(|| finding.id.clone())
}

/// Line-move-tolerant writer key: `path\0name\0source_hash`.
///
/// Returns `None` when the finding carries no `source_hash` (e.g. a 0.5-shape
/// sidecar or an un-migrated producer); such findings fall back to the
/// line-sensitive `runtime_coverage_finding_key` for suppression. The NUL
/// separator avoids collisions with paths/names that contain `:`.
fn runtime_coverage_source_hash_key(
    finding: &fallow_output::RuntimeCoverageFinding,
    root: &Path,
) -> Option<String> {
    finding.source_hash.as_deref().map(|hash| {
        format!(
            "{}\0{}\0{}",
            relative_path(&finding.path, root),
            finding.function,
            hash
        )
    })
}

pub(crate) fn filter_new_runtime_coverage_findings(
    mut findings: Vec<fallow_output::RuntimeCoverageFinding>,
    baseline: &HealthBaselineData,
    root: &Path,
) -> Vec<fallow_output::RuntimeCoverageFinding> {
    let baseline_keys: FxHashSet<&str> = baseline
        .runtime_coverage_findings
        .iter()
        .map(String::as_str)
        .collect();
    let baseline_source_hash_keys: FxHashSet<&str> = baseline
        .runtime_coverage_source_hashes
        .iter()
        .map(String::as_str)
        .collect();
    findings.retain(|finding| {
        let suppressed_by_stable_id =
            baseline_keys.contains(runtime_coverage_finding_key(finding, root).as_str());
        let suppressed_by_source_hash = runtime_coverage_source_hash_key(finding, root)
            .is_some_and(|key| baseline_source_hash_keys.contains(key.as_str()));
        !(suppressed_by_stable_id || suppressed_by_source_hash)
    });
    findings
}

/// Filter refactoring targets to only include those not present in the baseline.
pub(crate) fn filter_new_health_targets(
    mut targets: Vec<fallow_output::RefactoringTarget>,
    baseline: &HealthBaselineData,
    root: &Path,
) -> Vec<fallow_output::RefactoringTarget> {
    let baseline_keys: FxHashSet<&str> = baseline.target_keys.iter().map(String::as_str).collect();
    targets.retain(|t| {
        let key = target_baseline_key(t, root);
        !baseline_keys.contains(key.as_str())
    });
    targets
}

/// Per-category delta between current results and a baseline.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CategoryDelta {
    /// Finding count in the current run.
    pub current: usize,
    /// Finding count recorded in the baseline.
    pub baseline: usize,
    /// `current - baseline`; positive means new findings appeared.
    pub delta: i64,
}

/// Deltas between current analysis results and a saved baseline.
///
/// Used in combined mode to show +/- counts in the failure summary and
/// to emit `baseline_deltas` in JSON output.
#[derive(Debug, Clone)]
pub struct BaselineDeltas {
    /// Net change in total issue count (positive = more issues).
    pub total_delta: i64,
    /// Per-category deltas keyed by category name.
    pub per_category: Vec<(String, CategoryDelta)>,
}

#[cfg(test)]
#[path = "baseline_tests.rs"]
mod tests;
