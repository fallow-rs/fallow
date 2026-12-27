//! Shared duplication JSON payload contracts for programmatic consumers.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fallow_types::duplication::{
    CloneFamily, CloneGroup, CloneInstance, CloneLocation, DuplicationReport, DuplicationStats,
    MirroredDirectory, RangeMarkerFinding, RefactoringSuggestion, clone_location_spread,
};
use fallow_types::envelope::AuditIntroduced;
use fallow_types::serde_path;
use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::{
    CloneFamilyAction, CloneGroupAction, CodeClimateFinding, CodeClimateFindingInput,
    CodeClimateSeverity, clone_family_actions, clone_group_actions, codeclimate_fingerprint_hash,
    normalize_uri,
};

/// The source types for [`CloneMetadata`].
///
/// These associated types let constructors select a provider through a type alias.
/// Callers can still use struct literals without an extra marker field.
pub trait CloneInputs {
    /// The source group of a finding.
    type Group;
    /// An instance with its owner.
    type Instance;
}

/// The caller assigns fingerprints once per report and selects the execution policy.
pub trait CloneMetadata:
    CloneInputs<Group = CloneGroup, Instance = AttributedInstance> + Clone + std::fmt::Debug + Sized
{
    /// The lookup table for one report.
    type Fingerprints: Sync;

    /// Return the lookup table and one fingerprint per group in input order.
    fn fingerprints(groups: &[CloneGroup]) -> (Self::Fingerprints, Vec<String>);

    /// Resolve a group from the report or a nested family.
    fn fingerprint_for_group(set: &Self::Fingerprints, group: &CloneGroup) -> String {
        Self::fingerprint_for_parts(set, &group.instances, group.token_count, group.line_count)
    }

    /// Resolve a group after owner attribution.
    fn fingerprint_for_parts(
        set: &Self::Fingerprints,
        instances: &[CloneInstance],
        token_count: usize,
        line_count: usize,
    ) -> String;

    /// Suggest a name from the original source fragments.
    fn dominant_identifier(group: &CloneGroup) -> Option<String>;

    /// Build findings in report order. Callers can distribute the work across threads.
    fn map_groups(
        groups: &[CloneGroup],
        ordered: Vec<String>,
        build: impl Fn(&CloneGroup, String) -> CloneGroupFinding<Self> + Sync + Send,
    ) -> Vec<CloneGroupFinding<Self>> {
        groups
            .iter()
            .zip(ordered)
            .map(|(group, key)| build(group, key))
            .collect()
    }

    /// Build families in report order.
    fn map_families(
        families: &[CloneFamily],
        build: impl Fn(&CloneFamily) -> CloneFamilyFinding<Self> + Sync + Send,
    ) -> Vec<CloneFamilyFinding<Self>> {
        families.iter().map(build).collect()
    }
}

/// A clone instance plus its per-instance owner key (for inline JSON / SARIF
/// rendering).
///
/// Each instance carries its own `owner` field alongside the standard
/// `CloneInstance` shape (file / start_line / end_line / start_col / end_col /
/// fragment), so consumers can attribute instances to resolver keys without
/// re-resolving paths.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttributedInstance {
    /// The original clone instance.
    #[serde(flatten)]
    pub instance: CloneInstance,
    /// Resolver key for this specific instance (per-instance, not the
    /// group-level largest-owner).
    pub owner: String,
}

/// A clone group annotated with largest-owner attribution and per-instance
/// owner keys.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(rename = "AttributedCloneGroup", bound = "")
)]
#[serde(bound = "")]
pub struct AttributedCloneGroup<M: CloneMetadata> {
    /// Largest-owner attribution: the resolver key with the most instances in
    /// this clone group. Ties broken alphabetically (smallest key wins).
    pub primary_owner: String,
    /// Number of tokens in the clone group.
    pub token_count: usize,
    /// Number of source lines in the clone group.
    pub line_count: usize,
    /// Lowest all-pairs similarity for a near-miss clone group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub similarity: Option<f64>,
    /// Whether the instances of this clone group have drifted from one another.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drifted: bool,
    /// Normalized divergence score in `(0.0, 1.0]` for drifted clone groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub drift_score: Option<f64>,
    /// Where the instances of the group are: `source`, `test` or `mixed`.
    pub location: CloneLocation,
    /// The severity of the whole group across all owners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_severity: Option<fallow_types::output_dead_code::EffectiveSeverity>,
    /// Each instance carries its own `owner` field alongside the standard
    /// CloneInstance shape.
    pub instances: Vec<M::Instance>,
}

impl<M: CloneMetadata> AttributedCloneGroup<M> {
    /// Return the report-scoped fingerprint for this attributed group.
    #[must_use]
    pub fn fingerprint(&self, fingerprints: &M::Fingerprints) -> String {
        let instances: Vec<_> = self
            .instances
            .iter()
            .map(|instance| instance.instance.clone())
            .collect();
        M::fingerprint_for_parts(fingerprints, &instances, self.token_count, self.line_count)
    }
}

/// Wire-shape envelope for an [`AttributedCloneGroup`] finding (per-bucket
/// duplication attribution emitted under `fallow duplication --group-by`).
/// Flattens the attributed group and carries the same typed
/// `CloneGroupAction` array as `CloneGroupFinding`; no `introduced`
/// field because `fallow audit` does not run on grouped output.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(rename = "AttributedCloneGroupFinding", bound = "")
)]
#[serde(bound = "")]
pub struct AttributedCloneGroupFinding<M: CloneMetadata> {
    /// The underlying attributed clone group.
    #[serde(flatten)]
    pub group: AttributedCloneGroup<M>,
    /// Stable content fingerprint, with 16 hex digits and an optional collision suffix. Addressable via `fallow duplication --trace dup:<fp>`.
    /// Computed from the group's instances, so it matches the top-level
    /// `clone_groups[].fingerprint` for the same clone.
    pub fingerprint: String,
    /// Maximum directory-tree or same-file line distance between instances.
    pub spread: usize,
    /// Suggested next steps. Always emitted.
    pub actions: Vec<CloneGroupAction>,
}

impl<M: CloneMetadata> AttributedCloneGroupFinding<M> {
    /// Build the wrapper with a precomputed report-scoped fingerprint.
    #[must_use]
    pub fn with_fingerprint(group: AttributedCloneGroup<M>, fingerprint: String) -> Self {
        let spread = clone_location_spread(group.instances.iter().map(|instance| {
            (
                instance.instance.file.as_path(),
                instance.instance.start_line,
                instance.instance.end_line,
            )
        }));
        let actions = clone_group_actions(group.line_count, group.instances.len());
        Self {
            group,
            fingerprint,
            spread,
            actions,
        }
    }
}

/// A single grouped duplication bucket. Per-group `stats` are dedup-aware and
/// computed over the full group before any `--top` truncation.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "DuplicationGroup", bound = ""))]
#[serde(bound = "")]
pub struct DuplicationGroup<M: CloneMetadata> {
    /// Group label (owner / directory / package / section). `(unowned)` for
    /// files with no CODEOWNERS rule, `(no section)` for pre-section rules in
    /// section mode.
    pub key: String,
    /// Dedup-aware aggregate stats for the group.
    pub stats: DuplicationStats,
    /// Clone groups attributed to this owner, each wrapped with the typed
    /// `actions[]` array. Each group's `primary_owner` is its largest-owner
    /// key; per-instance `owner` lets consumers see cross-bucket fan-out
    /// without re-resolving paths.
    pub clone_groups: Vec<AttributedCloneGroupFinding<M>>,
    /// Clone families overlapping this bucket, each wrapped with the typed
    /// `actions[]` array.
    pub clone_families: Vec<CloneFamilyFinding<M>>,
}

impl<M: CloneMetadata> DuplicationGroup<M> {
    /// Drop the verbatim source text from every clone instance in this bucket,
    /// including the copies nested in `clone_families[].groups[]`.
    pub fn strip_fragments(&mut self) {
        for finding in &mut self.clone_groups {
            for instance in &mut finding.group.instances {
                instance.instance.fragment.clear();
            }
        }
        for family in &mut self.clone_families {
            for finding in &mut family.groups {
                finding.group.strip_fragments();
            }
        }
    }
}

/// Wrapper carrying the resolver mode label and grouped buckets.
#[derive(Debug, Clone, Serialize)]
#[serde(bound = "")]
pub struct DuplicationGrouping<M: CloneMetadata> {
    /// Resolver mode label (`"owner"`, `"directory"`, `"package"`, `"section"`).
    pub mode: &'static str,
    /// One bucket per resolver key.
    pub groups: Vec<DuplicationGroup<M>>,
}

/// Why the audit new-only gate demoted an introduced clone group to
/// inherited. Serializes as a kebab-case string on the wire (for example
/// `"no-added-lines"`).
///
/// Further variants may be added in later releases; consumers should treat an
/// unknown value as "some demotion reason" rather than failing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CloneDemotionReason {
    /// No instance of the group overlaps an added line in the run's diff: the
    /// group was re-shaped by removals elsewhere in the changeset, not written
    /// by it (issue #2164).
    NoAddedLines,
}

impl CloneDemotionReason {
    /// The kebab-case wire literal, obtained from the serde representation so
    /// human output and JSON cannot diverge.
    #[must_use]
    pub fn wire_name(self) -> String {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(name)) => name,
            _ => String::new(),
        }
    }
}

/// The audit grade of a clone region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CloneRegionGrade {
    /// A member group has a copy that the base does not have, or the change
    /// made two different pieces of old code equal. The region fails the
    /// `introduced-clone-group` gate unless `accepted_by` names the
    /// `ignoredClones` entries that accept each new copy.
    Introduced,
    /// Each member group is a base group, or the change wrote no line of it.
    Inherited,
    /// Each member group lies inside a base group, at the same place of each
    /// base copy, and the change edited one or more of its copies. Each copy
    /// grows by fewer lines than `duplication.minLines`. A rewrite that keeps
    /// the size of every copy counts as an edit. The region does not fail the
    /// gate.
    InheritedEdited,
}

/// One file span of a clone region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneRegionSpan {
    /// Project-root-relative path, with forward slashes.
    pub file: String,
    /// 1-based first line.
    pub start_line: u32,
    /// 1-based last line, inclusive.
    pub end_line: u32,
    /// Whether the change added a line inside a member instance of the
    /// span: the `added` mark of those instances in `clone_groups[]`.
    /// Omitted when no member instance in the span has the mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<bool>,
}

/// A clone region of `fallow audit`: the clone groups whose instances
/// overlap, graded as one finding. One paste can give a long group with
/// fewer copies and a short group with more copies; both are members of one
/// region (issue #4967).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneRegionFinding {
    /// The grade of the region against the base.
    pub grade: CloneRegionGrade,
    /// Whether the region fails the new-only gate. Each member group in
    /// `clone_groups[]` carries the same `introduced` value.
    pub introduced: bool,
    /// Indices of the member groups in `clone_groups[]`.
    pub groups: Vec<usize>,
    /// The union of the member instance lines in each file.
    pub instances: Vec<CloneRegionSpan>,
    /// The `duplication.ignoredClones` entries that accept the region. An
    /// entry accepts an `inherited-edited` region when it matched the base
    /// clone, and an `introduced` region when it hid the head group of each
    /// new copy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted_by: Vec<String>,
    /// The keys to put in `duplication.ignoredClones` in place of
    /// `accepted_by`, so that `fallow duplication` also hides the edited clone.
    /// Present only for an accepted `inherited-edited` region.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_hint: Vec<String>,
    /// Set when the region does not fail the gate because the change wrote
    /// no line of a member group whose key is new (issue #2164).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demotion_reason: Option<CloneDemotionReason>,
}

/// Wire-shape envelope for a [`CloneGroup`] finding. Flattens the bare
/// group via `#[serde(flatten)]` and carries a typed `actions` array plus
/// the optional audit-mode `introduced` flag. The typed envelope replaced
/// the legacy JSON post-pass injection; a guard test in
/// `crates/cli/src/report/json.rs` rejects any reintroduced post-pass.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "CloneGroupFinding", bound = ""))]
#[serde(bound = "")]
pub struct CloneGroupFinding<M: CloneMetadata> {
    /// The underlying clone group.
    #[serde(flatten)]
    pub group: M::Group,
    /// Stable content fingerprint, with 16 hex digits and an optional collision suffix. Addressable via `fallow duplication --trace dup:<fp>` (and
    /// the MCP `trace` tool with `kind: "clone"`) to deep-dive this group; shown alongside
    /// each group in the human listing.
    pub fingerprint: String,
    /// Maximum directory-tree or same-file line distance between instances.
    pub spread: usize,
    /// Best-effort human-readable name for the clone: the dominant repeated
    /// identifier across the duplicated fragment (e.g. a shared `parseCsv`
    /// function). `None` when the clone has no clear dominant name (generic or
    /// tied identifiers); consumers then fall back to a file-based label. Lets
    /// editors and agents label a clone by what it is rather than an opaque
    /// ordinal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_name: Option<String>,
    /// Suggested next steps: an `extract-shared` primary and a
    /// `suppress-line` secondary. Always emitted (possibly empty for
    /// forward-compat).
    pub actions: Vec<CloneGroupAction>,
    /// Set by the audit pass when this clone group is introduced relative
    /// to the merge-base. `None` when serialized directly from Rust.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Set only by `fallow audit` under `--gate new-only`, on groups whose
    /// `introduced` flag the gate demoted to `false`: why the demotion
    /// happened. `None` everywhere else, including `fallow duplication
    /// --format json` (issue #2220).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demotion_reason: Option<CloneDemotionReason>,
    /// Set only by `fallow audit` with a base: the index of the region of
    /// this group in `clone_regions[]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<usize>,
    /// The severity of `code-duplication`. In audit, the `introduced-clone-group` severity
    /// applies to this group. With `overrides`, the rule resolves for the
    /// file of each instance, and the most severe result applies. A group
    /// that counts for the verdict fails the audit when it is `error`.
    /// Omitted when the rule is `off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_severity: Option<fallow_types::output_dead_code::EffectiveSeverity>,
}

impl<M: CloneMetadata> CloneGroupFinding<M> {
    /// Build the wrapper with a precomputed report-scoped fingerprint.
    #[must_use]
    pub fn with_fingerprint(group: CloneGroup, fingerprint: String) -> Self {
        let spread = group.spread();
        let suggested_name = M::dominant_identifier(&group);
        let actions = clone_group_actions(group.line_count, group.instances.len());
        Self {
            fingerprint,
            spread,
            suggested_name,
            effective_severity: group.effective_severity,
            group,
            actions,
            introduced: None,
            demotion_reason: None,
            region: None,
        }
    }
}

/// Wire-shape envelope for a [`CloneFamily`] finding.
///
/// Unlike most `*Finding` wrappers this one is NOT `#[serde(flatten)]` over
/// the bare [`CloneFamily`], because the family's nested
/// `groups: Vec<CloneGroup>` field needs to carry the typed
/// `CloneGroupFinding` wrapper too (so every nested clone group gets its
/// own `actions[]` array, matching the legacy post-pass behavior; see finding
/// #393 regression test). The wire shape stays byte-identical to the
/// previous post-pass output. No `introduced` field because `fallow audit`
/// attributes clone groups (not families) when running against a base ref.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(rename = "CloneFamilyFinding", bound = "")
)]
#[serde(bound = "")]
pub struct CloneFamilyFinding<M: CloneMetadata> {
    /// The files involved in this family.
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub files: Vec<PathBuf>,
    /// Clone groups belonging to this family, each wrapped with typed
    /// `actions[]` so consumers that read `clone_families[].groups[]`
    /// directly see the same shape as the top-level `clone_groups[]`.
    pub groups: Vec<CloneGroupFinding<M>>,
    /// Total number of duplicated lines across all groups.
    pub total_duplicated_lines: usize,
    /// Total number of duplicated tokens across all groups.
    pub total_duplicated_tokens: usize,
    /// Refactoring suggestions for this family.
    pub suggestions: Vec<RefactoringSuggestion>,
    /// Suggested next steps: an `extract-shared` primary, one
    /// `apply-suggestion` per `RefactoringSuggestion` on the family, and
    /// a trailing `suppress-line`. Always emitted (possibly empty for
    /// forward-compat).
    pub actions: Vec<CloneFamilyAction>,
}

impl<M: CloneMetadata> CloneFamilyFinding<M> {
    /// Build the wrapper using the report-scoped fingerprint assignment shared
    /// by all duplication output surfaces.
    #[must_use]
    pub fn with_fingerprints(family: CloneFamily, fingerprints: &M::Fingerprints) -> Self {
        let actions = build_clone_family_actions(
            &family.groups,
            family.total_duplicated_lines,
            &family.suggestions,
        );
        Self {
            files: family.files,
            groups: family
                .groups
                .into_iter()
                .map(|group| {
                    let fingerprint = M::fingerprint_for_group(fingerprints, &group);
                    CloneGroupFinding::with_fingerprint(group, fingerprint)
                })
                .collect(),
            total_duplicated_lines: family.total_duplicated_lines,
            total_duplicated_tokens: family.total_duplicated_tokens,
            suggestions: family.suggestions,
            actions,
        }
    }
}

fn build_clone_family_actions(
    groups: &[CloneGroup],
    total_duplicated_lines: usize,
    suggestions: &[RefactoringSuggestion],
) -> Vec<CloneFamilyAction> {
    clone_family_actions(
        groups.len(),
        total_duplicated_lines,
        suggestions
            .iter()
            .map(|suggestion| suggestion.description.as_str()),
    )
}

/// Wire-shape payload for the report-only, non-gating test-harness duplication
/// profile emitted when `duplication.tests.profile` is `"report-only"`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(rename = "TestHarnessDuplicationPayload", bound = "")
)]
#[serde(bound = "")]
pub struct TestHarnessDuplicationPayload<M: CloneMetadata> {
    /// Always `true`: test-harness duplication findings never fail
    /// `duplication.threshold`, `code-duplication`, or `--fail-on-findings`
    /// gates.
    pub report_only: bool,
    /// Test-only Type-1 and Type-2 clone groups (`location: "test"`), each
    /// wrapped with typed actions.
    pub clone_groups: Vec<CloneGroupFinding<M>>,
    /// Test-only advisory Type-3 near-miss clone groups (`location: "test"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near_clone_groups: Vec<CloneGroupFinding<M>>,
    /// Aggregate duplication statistics measured across test files only.
    pub stats: DuplicationStats,
    /// Test-side file paths referenced by `mixed` clone groups in the report.
    /// Omitted when empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "serde_path::serialize_vec"
    )]
    pub mixed_test_files: Vec<PathBuf>,
}

/// Wire-shape payload for `fallow duplication --format json` (the body that
/// flattens into the `DuplicationOutput` envelope and is also
/// emitted under the `duplication` key inside the combined and
/// audit envelopes).
///
/// Mirrors [`DuplicationReport`] field-for-field, except `clone_groups`
/// and `clone_families` carry the typed wrapper envelopes instead of bare
/// findings, so the schema (and any TS / agent consumer) sees the typed
/// `actions[]` natively.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(rename = "DuplicationReportPayload", bound = "")
)]
#[serde(bound = "")]
pub struct DuplicationReportPayload<M: CloneMetadata> {
    /// All detected clone groups, each wrapped with typed actions.
    pub clone_groups: Vec<CloneGroupFinding<M>>,
    /// Advisory Type-3 matches. These groups do not count toward the gate.
    pub near_clone_groups: Vec<CloneGroupFinding<M>>,
    /// Clone families, each wrapped with typed actions. Inner `groups`
    /// inside each `CloneFamilyFinding` are themselves wrapped as
    /// `CloneGroupFinding` entries carrying their own `actions[]` (and
    /// optional audit-mode `introduced` flag), so JSON-Schema strict
    /// consumers and TS consumers reading `clone_families[].groups[]` see
    /// the same shape as the top-level `clone_groups[]` array (preserves
    /// the issue #393 regression contract).
    pub clone_families: Vec<CloneFamilyFinding<M>>,
    /// Mirrored directory pairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrored_directories: Vec<MirroredDirectory>,
    /// `fallow-ignore-start` and `fallow-ignore-end` markers with a problem.
    /// A marker with a problem has no effect on clone detection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub range_marker_problems: Vec<RangeMarkerFinding>,
    /// `code-duplication` suppression markers that hide no clone. Absent
    /// when the `stale-suppression` rule is `off`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_suppressions: Vec<fallow_types::results::StaleSuppression>,
    /// Aggregate duplication statistics.
    pub stats: DuplicationStats,
    /// Report-only, non-gating test-harness duplication summary and clone
    /// groups. Present only when `duplication.tests.profile` is `"report-only"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_harness_profile: Option<TestHarnessDuplicationPayload<M>>,
    /// Set only by `fallow audit` with a base: the clone groups whose
    /// instances overlap, graded as one finding each. The new-only gate
    /// counts these regions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clone_regions: Vec<CloneRegionFinding>,
}

/// Wire shape of the `duplication` section inside the bare combined envelope and of
/// the `duplication` section inside the audit envelope.
///
/// The section is the standalone payload plus its own `schema_version` and the
/// view of the loaded duplication baseline. The standalone `duplication` envelope
/// carries the same `baseline_staleness` key at its root.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(rename = "CombinedDuplicationSection", bound = "")
)]
#[serde(bound = "")]
pub struct CombinedDuplicationSection<M: CloneMetadata> {
    /// Duplication output schema version of the section body: the version of
    /// the standalone `duplication` envelope.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "crate::DuplicationSectionSchemaVersion")
    )]
    pub schema_version: fallow_types::envelope::SchemaVersion,
    /// The duplication payload, flattened into the section.
    #[serde(flatten)]
    pub payload: DuplicationReportPayload<M>,
    /// This run's view of the loaded duplication baseline, present only when
    /// `--duplication-baseline` loaded one. Read `change_scoped` before dividing
    /// `matched_entries` by `baseline_entries`: a narrowed run can report
    /// `matched_entries: 0` on a healthy baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_staleness: Option<crate::BaselineStaleness>,
}

impl<M: CloneMetadata> DuplicationReportPayload<M> {
    /// Build the payload from a bare [`DuplicationReport`].
    #[must_use]
    pub fn from_report(report: &DuplicationReport) -> Self {
        Self::from_report_with_fragments(report, true)
    }

    /// Build the payload and drop the verbatim source text when the caller
    /// asked for a location-only body.
    ///
    /// Fingerprints, suggested names, spreads and actions are computed from
    /// the source fragments before omitting them, and clone families reuse
    /// metadata already computed for matching top-level clone groups.
    #[must_use]
    pub fn from_report_with_fragments(report: &DuplicationReport, include_fragments: bool) -> Self {
        let (fingerprints, ordered_fingerprints) = M::fingerprints(&report.clone_groups);
        let clone_groups = M::map_groups(
            &report.clone_groups,
            ordered_fingerprints,
            |group, fingerprint| {
                build_clone_group_finding::<M>(group, fingerprint, include_fragments)
            },
        );
        let (_, near_fingerprints) = M::fingerprints(&report.near_clone_groups);
        let near_clone_groups = M::map_groups(
            &report.near_clone_groups,
            near_fingerprints,
            |group, fingerprint| {
                build_clone_group_finding::<M>(group, fingerprint, include_fragments)
            },
        );
        let group_index = index_clone_groups(&report.clone_groups);
        let clone_families = M::map_families(&report.clone_families, |family| {
            build_clone_family_finding(
                family,
                &report.clone_groups,
                &clone_groups,
                &group_index,
                &fingerprints,
                include_fragments,
            )
        });

        let test_harness_profile = report.test_harness_profile.as_ref().map(|profile| {
            let (_, test_fingerprints) = M::fingerprints(&profile.clone_groups);
            let test_clone_groups = M::map_groups(
                &profile.clone_groups,
                test_fingerprints,
                |group, fingerprint| {
                    build_clone_group_finding::<M>(group, fingerprint, include_fragments)
                },
            );
            let (_, test_near_fingerprints) = M::fingerprints(&profile.near_clone_groups);
            let test_near_clone_groups = M::map_groups(
                &profile.near_clone_groups,
                test_near_fingerprints,
                |group, fingerprint| {
                    build_clone_group_finding::<M>(group, fingerprint, include_fragments)
                },
            );
            TestHarnessDuplicationPayload {
                report_only: profile.report_only,
                clone_groups: test_clone_groups,
                near_clone_groups: test_near_clone_groups,
                stats: profile.stats.clone(),
                mixed_test_files: profile.mixed_test_files.clone(),
            }
        });

        Self {
            clone_groups,
            near_clone_groups,
            clone_families,
            mirrored_directories: report.mirrored_directories.clone(),
            range_marker_problems: report.range_marker_problems.clone(),
            stale_suppressions: report.stale_suppressions.clone(),
            stats: report.stats.clone(),
            test_harness_profile,
            clone_regions: Vec::new(),
        }
    }

    /// Drop the verbatim source text from every clone instance, including the
    /// copies nested in `clone_families[].groups[]`.
    pub fn strip_fragments(&mut self) {
        for finding in self
            .clone_groups
            .iter_mut()
            .chain(&mut self.near_clone_groups)
        {
            finding.group.strip_fragments();
        }
        for family in &mut self.clone_families {
            for finding in &mut family.groups {
                finding.group.strip_fragments();
            }
        }
        if let Some(profile) = &mut self.test_harness_profile {
            for finding in profile
                .clone_groups
                .iter_mut()
                .chain(&mut profile.near_clone_groups)
            {
                finding.group.strip_fragments();
            }
        }
    }
}

pub(crate) type CloneGroupIndexKey<'a> = (Option<(&'a OsStr, usize, usize)>, usize, usize, usize);

fn clone_group_index_key(group: &CloneGroup) -> CloneGroupIndexKey<'_> {
    let first = group
        .instances
        .first()
        .map(|inst| (inst.file.as_os_str(), inst.start_line, inst.end_line));
    (
        first,
        group.token_count,
        group.line_count,
        group.instances.len(),
    )
}

pub(crate) fn index_clone_groups(
    groups: &[CloneGroup],
) -> FxHashMap<CloneGroupIndexKey<'_>, Vec<usize>> {
    let mut index: FxHashMap<CloneGroupIndexKey<'_>, Vec<usize>> =
        FxHashMap::with_capacity_and_hasher(groups.len(), rustc_hash::FxBuildHasher);
    for (idx, group) in groups.iter().enumerate() {
        index
            .entry(clone_group_index_key(group))
            .or_default()
            .push(idx);
    }
    index
}

fn clone_groups_equal(left: &CloneGroup, right: &CloneGroup) -> bool {
    let CloneGroup {
        instances: left_instances,
        token_count: left_tokens,
        line_count: left_lines,
        similarity: left_sim,
        location: left_loc,
        ..
    } = left;
    let CloneGroup {
        instances: right_instances,
        token_count: right_tokens,
        line_count: right_lines,
        similarity: right_sim,
        location: right_loc,
        ..
    } = right;
    if left_tokens != right_tokens
        || left_lines != right_lines
        || left_loc != right_loc
        || left_sim.map(f64::to_bits) != right_sim.map(f64::to_bits)
        || left_instances.len() != right_instances.len()
    {
        return false;
    }
    left_instances
        .iter()
        .zip(right_instances.iter())
        .all(|(a, b)| {
            a.file.as_os_str() == b.file.as_os_str()
                && a.start_line == b.start_line
                && a.end_line == b.end_line
                && a.start_col == b.start_col
                && a.end_col == b.end_col
                && a.is_symlink == b.is_symlink
                && a.added == b.added
                && a.fragment == b.fragment
        })
}

fn clone_group_for_payload(group: &CloneGroup, include_fragments: bool) -> CloneGroup {
    if include_fragments {
        return group.clone();
    }
    CloneGroup {
        handle: None,
        instances: group
            .instances
            .iter()
            .map(|inst| CloneInstance {
                file: inst.file.clone(),
                start_line: inst.start_line,
                end_line: inst.end_line,
                start_col: inst.start_col,
                end_col: inst.end_col,
                fragment: String::new(),
                is_symlink: inst.is_symlink,
                added: inst.added,
                token_end: None,
            })
            .collect(),
        token_count: group.token_count,
        line_count: group.line_count,
        similarity: group.similarity,
        drifted: group.drifted,
        drift_score: group.drift_score,
        location: group.location,
        effective_severity: group.effective_severity,
    }
}

fn build_clone_group_finding<M: CloneMetadata>(
    group: &CloneGroup,
    fingerprint: String,
    include_fragments: bool,
) -> CloneGroupFinding<M> {
    let spread = group.spread();
    let suggested_name = M::dominant_identifier(group);
    let actions = clone_group_actions(group.line_count, group.instances.len());
    CloneGroupFinding {
        group: clone_group_for_payload(group, include_fragments),
        fingerprint,
        spread,
        suggested_name,
        actions,
        introduced: None,
        demotion_reason: None,
        region: None,
        effective_severity: group.effective_severity,
    }
}

fn build_clone_family_finding<M: CloneMetadata>(
    family: &CloneFamily,
    raw_groups: &[CloneGroup],
    built_groups: &[CloneGroupFinding<M>],
    group_index: &FxHashMap<CloneGroupIndexKey<'_>, Vec<usize>>,
    fingerprints: &M::Fingerprints,
    include_fragments: bool,
) -> CloneFamilyFinding<M> {
    let actions = build_clone_family_actions(
        &family.groups,
        family.total_duplicated_lines,
        &family.suggestions,
    );
    let groups = family
        .groups
        .iter()
        .map(|group| {
            if let Some(candidates) = group_index.get(&clone_group_index_key(group))
                && let Some(&idx) = candidates
                    .iter()
                    .find(|&&idx| clone_groups_equal(&raw_groups[idx], group))
            {
                return built_groups[idx].clone();
            }
            let fingerprint = M::fingerprint_for_group(fingerprints, group);
            build_clone_group_finding(group, fingerprint, include_fragments)
        })
        .collect();
    CloneFamilyFinding {
        files: family.files.clone(),
        groups,
        total_duplicated_lines: family.total_duplicated_lines,
        total_duplicated_tokens: family.total_duplicated_tokens,
        suggestions: family.suggestions.clone(),
        actions,
    }
}

/// Borrowed wire-shape serializer for a [`CloneGroup`] finding used on the
/// streaming combined JSON path to avoid cloning `CloneGroup` and recomputing
/// `dominant_identifier`.
#[derive(Serialize)]
pub(crate) struct BorrowedCloneGroupFinding<'a> {
    #[serde(flatten)]
    pub(crate) group: &'a CloneGroup,
    pub(crate) fingerprint: std::borrow::Cow<'a, str>,
    pub(crate) spread: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) suggested_name: Option<std::borrow::Cow<'a, str>>,
    pub(crate) actions: Vec<CloneGroupAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) effective_severity: Option<fallow_types::output_dead_code::EffectiveSeverity>,
}

impl<'a> BorrowedCloneGroupFinding<'a> {
    pub(crate) fn new(
        group: &'a CloneGroup,
        fingerprint: std::borrow::Cow<'a, str>,
        suggested_name: Option<std::borrow::Cow<'a, str>>,
    ) -> Self {
        Self {
            spread: group.spread(),
            actions: clone_group_actions(group.line_count, group.instances.len()),
            effective_severity: group.effective_severity,
            group,
            fingerprint,
            suggested_name,
        }
    }
}

/// Borrowed wire-shape serializer for a [`CloneFamily`] finding used on the
/// streaming combined JSON path.
#[derive(Serialize)]
pub(crate) struct BorrowedCloneFamilyFinding<'a> {
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub(crate) files: &'a [PathBuf],
    pub(crate) groups: Vec<BorrowedCloneGroupFinding<'a>>,
    pub(crate) total_duplicated_lines: usize,
    pub(crate) total_duplicated_tokens: usize,
    pub(crate) suggestions: &'a [RefactoringSuggestion],
    pub(crate) actions: Vec<CloneFamilyAction>,
}

/// Build a single [`BorrowedCloneFamilyFinding`] directly from borrowed report
/// slices without cloning `CloneGroup`, `files`, or `suggestions` or
/// recomputing `dominant_identifier`.
pub(crate) fn build_clone_family_finding_for_stream<'a, M: CloneMetadata>(
    family: &'a CloneFamily,
    raw_groups: &'a [CloneGroup],
    ordered_fingerprints: &'a [String],
    suggested_names: &'a [Option<String>],
    group_index: &FxHashMap<CloneGroupIndexKey<'_>, Vec<usize>>,
    fingerprints: &M::Fingerprints,
) -> BorrowedCloneFamilyFinding<'a> {
    let actions = build_clone_family_actions(
        &family.groups,
        family.total_duplicated_lines,
        &family.suggestions,
    );
    let groups = family
        .groups
        .iter()
        .map(|group| {
            if let Some(candidates) = group_index.get(&clone_group_index_key(group))
                && let Some(&idx) = candidates
                    .iter()
                    .find(|&&idx| clone_groups_equal(&raw_groups[idx], group))
            {
                return BorrowedCloneGroupFinding::new(
                    &raw_groups[idx],
                    std::borrow::Cow::Borrowed(ordered_fingerprints[idx].as_str()),
                    suggested_names[idx]
                        .as_deref()
                        .map(std::borrow::Cow::Borrowed),
                );
            }
            let fingerprint = M::fingerprint_for_group(fingerprints, group);
            let suggested_name = M::dominant_identifier(group).map(std::borrow::Cow::Owned);
            BorrowedCloneGroupFinding::new(
                group,
                std::borrow::Cow::Owned(fingerprint),
                suggested_name,
            )
        })
        .collect();
    BorrowedCloneFamilyFinding {
        files: &family.files,
        groups,
        total_duplicated_lines: family.total_duplicated_lines,
        total_duplicated_tokens: family.total_duplicated_tokens,
        suggestions: &family.suggestions,
        actions,
    }
}

/// The number of fragment characters in the CodeClimate fingerprint of a
/// clone instance. The count leaves out `\r`, so a CRLF checkout and an LF
/// checkout of the same code give the same fingerprint.
const CODECLIMATE_FRAGMENT_PREFIX_CHARS: usize = 64;

/// Build CodeClimate findings from duplication analysis results.
///
/// The caller supplies the fingerprint of each group in the report.
#[must_use]
pub fn build_duplication_codeclimate<M: CloneMetadata>(
    report: &DuplicationReport,
    root: &Path,
) -> Vec<CodeClimateFinding> {
    let (_, clone_fingerprints) = M::fingerprints(&report.clone_groups);
    build_duplication_codeclimate_with_fingerprints(report, root, &clone_fingerprints)
}

/// Build CodeClimate findings from duplication analysis results with precomputed
/// clone ids, one per group in report order.
///
/// # Panics
///
/// Panics if `clone_fingerprints.len()` does not equal `report.clone_groups.len()`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "line numbers are bounded by source size"
)]
pub fn build_duplication_codeclimate_with_fingerprints(
    report: &DuplicationReport,
    root: &Path,
    clone_fingerprints: &[String],
) -> Vec<CodeClimateFinding> {
    assert_eq!(
        clone_fingerprints.len(),
        report.clone_groups.len(),
        "clone_fingerprints must match report.clone_groups in length"
    );
    let mut findings = Vec::new();

    for (group, clone_fingerprint) in report.clone_groups.iter().zip(clone_fingerprints) {
        let token_str = group.token_count.to_string();
        let line_count_str = group.line_count.to_string();
        let fragment_prefix: String = group
            .instances
            .first()
            .map(|inst| {
                inst.fragment
                    .chars()
                    .filter(|&c| c != '\r')
                    .take(CODECLIMATE_FRAGMENT_PREFIX_CHARS)
                    .collect()
            })
            .unwrap_or_default();

        for (instance_index, instance) in group.instances.iter().enumerate() {
            let path = codeclimate_path(&instance.file, root);
            let start_str = instance.start_line.to_string();
            let fp = codeclimate_fingerprint_hash(&[
                "fallow/code-duplication",
                &path,
                &start_str,
                &token_str,
                &line_count_str,
                &fragment_prefix,
            ]);
            let mut finding = crate::build_codeclimate_finding(CodeClimateFindingInput {
                check_name: "fallow/code-duplication",
                description: &format!(
                    "{} lines repeat in {} places (clone group {clone_fingerprint})",
                    group.line_count,
                    group.instances.len()
                ),
                severity: if group.effective_severity
                    == Some(fallow_types::output_dead_code::EffectiveSeverity::Error)
                {
                    CodeClimateSeverity::Major
                } else {
                    CodeClimateSeverity::Minor
                },
                category: "Duplication",
                path: &path,
                begin_line: Some(instance.start_line as u32),
                fingerprint: &fp,
            });
            finding.location.lines.end = Some(instance.end_line as u32);
            finding.other_locations = group
                .instances
                .iter()
                .enumerate()
                .filter(|(peer_index, _)| *peer_index != instance_index)
                .map(|(_, peer)| crate::CodeClimateLocation {
                    path: codeclimate_path(&peer.file, root),
                    lines: crate::CodeClimateLines {
                        begin: peer.start_line as u32,
                        end: Some(peer.end_line as u32),
                    },
                })
                .collect();
            fallow_types::sort_rows(&mut finding.other_locations, |a, b| {
                (&a.path, a.lines.begin, a.lines.end).cmp(&(&b.path, b.lines.begin, b.lines.end))
            });
            findings.push(finding);
        }
    }
    push_stale_marker_findings(&mut findings, report, root);
    push_range_marker_findings(&mut findings, report, root);

    findings
}

/// One finding per invalid suppression range marker.
fn push_range_marker_findings(
    findings: &mut Vec<CodeClimateFinding>,
    report: &DuplicationReport,
    root: &Path,
) {
    for marker in &report.range_marker_problems {
        let path = codeclimate_path(&marker.path, root);
        let line = marker.problem.line;
        let check_name = fallow_types::rules::Rule::InvalidSuppressionMarker.report_id();
        let severity = if marker.effective_severity
            == Some(fallow_types::output_dead_code::EffectiveSeverity::Error)
        {
            CodeClimateSeverity::Major
        } else {
            CodeClimateSeverity::Minor
        };
        let mut row = crate::build_codeclimate_finding(CodeClimateFindingInput {
            check_name,
            description: &marker.problem.description(),
            severity,
            category: "Bug Risk",
            path: &path,
            begin_line: Some(line),
            fingerprint: &codeclimate_fingerprint_hash(&[
                check_name,
                &path,
                &line.to_string(),
                &marker.problem.kind.to_code().to_string(),
                marker.problem.token.as_deref().unwrap_or_default(),
            ]),
        });
        row.audit = marker
            .introduced
            .map(crate::dead_code_codeclimate::audit_review_context);
        findings.push(row);
    }
}

/// One finding per stale `code-duplication` marker.
fn push_stale_marker_findings(
    findings: &mut Vec<CodeClimateFinding>,
    report: &DuplicationReport,
    root: &Path,
) {
    for stale in &report.stale_suppressions {
        let path = codeclimate_path(&stale.path, root);
        let line = stale.line.to_string();
        let check_name = "fallow/stale-suppression";
        let severity = match stale.effective_severity {
            Some(fallow_types::output_dead_code::EffectiveSeverity::Error) => {
                CodeClimateSeverity::Major
            }
            Some(fallow_types::output_dead_code::EffectiveSeverity::Warn) | None => {
                CodeClimateSeverity::Minor
            }
        };
        findings.push(crate::build_codeclimate_finding(CodeClimateFindingInput {
            check_name,
            description: &stale.display_message(),
            severity,
            category: "Bug Risk",
            path: &path,
            begin_line: Some(stale.line),
            fingerprint: &codeclimate_fingerprint_hash(&[check_name, &path, &line]),
        }));
    }
}

/// Set the audit attribution on the findings of [`build_duplication_codeclimate`].
///
/// `introduced` holds one audit flag per clone group, in report order. Each
/// group gives one finding per instance, so the instances of one group get the
/// flag of that group. The inline review comment then states if the change
/// introduced the clone group.
pub fn set_duplication_audit_attribution(
    findings: &mut [CodeClimateFinding],
    report: &DuplicationReport,
    introduced: impl IntoIterator<Item = bool>,
) {
    let mut remaining = findings;
    for (group, introduced) in report.clone_groups.iter().zip(introduced) {
        let count = group.instances.len().min(remaining.len());
        let (group_findings, rest) = remaining.split_at_mut(count);
        let context = crate::dead_code_codeclimate::audit_review_context(introduced);
        for finding in group_findings {
            finding.audit = Some(context);
        }
        remaining = rest;
    }
}

/// Set the audit grade of each clone group on the findings of
/// [`build_duplication_codeclimate`].
///
/// `grades` holds the grade of each clone group, in report order (see
/// [`crate::audit_clone_sarif_grades`]). Each instance finding takes
/// the severity of its SARIF level: `error` is `major`, `warning` is `minor`
/// and `note` is `info`. A grade list of another length does not belong to
/// this report, so the findings then keep their severity. The fingerprints do
/// not change, so GitLab keeps each finding.
pub fn set_duplication_audit_grades(
    findings: &mut [CodeClimateFinding],
    report: &DuplicationReport,
    grades: &[crate::CloneGroupSarifGrade],
) {
    if grades.len() != report.clone_groups.len() {
        return;
    }
    let mut remaining = findings;
    for (group, grade) in report.clone_groups.iter().zip(grades) {
        let count = group.instances.len().min(remaining.len());
        let (group_findings, rest) = remaining.split_at_mut(count);
        for (finding, level) in group_findings.iter_mut().zip(&grade.levels) {
            finding.severity = match *level {
                "error" => CodeClimateSeverity::Major,
                "note" => CodeClimateSeverity::Info,
                _ => CodeClimateSeverity::Minor,
            };
        }
        remaining = rest;
    }
}

fn codeclimate_path(path: &Path, root: &Path) -> String {
    normalize_uri(
        &path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string(),
    )
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct TestMetadata;

#[cfg(test)]
impl CloneInputs for TestMetadata {
    type Group = CloneGroup;
    type Instance = AttributedInstance;
}

#[cfg(test)]
impl CloneMetadata for TestMetadata {
    type Fingerprints = ();

    fn fingerprints(groups: &[CloneGroup]) -> ((), Vec<String>) {
        ((), vec![String::from("dup:12345678"); groups.len()])
    }

    fn fingerprint_for_parts((): &(), _: &[CloneInstance], _: usize, _: usize) -> String {
        String::from("dup:12345678")
    }

    fn dominant_identifier(_: &CloneGroup) -> Option<String> {
        None
    }
}
