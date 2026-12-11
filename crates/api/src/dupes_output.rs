//! Shared duplication JSON payload contracts for programmatic consumers.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fallow_engine::duplicates::{CloneFingerprintSet, dominant_identifier};
use fallow_output::{
    CloneFamilyAction, CloneGroupAction, CodeClimateIssue, CodeClimateIssueInput,
    CodeClimateSeverity, clone_family_actions, clone_group_actions, codeclimate_fingerprint_hash,
    normalize_uri,
};
use fallow_types::duplicates::{
    CloneFamily, CloneGroup, CloneInstance, CloneLocation, DuplicationReport, DuplicationStats,
    MirroredDirectory, RangeMarkerFinding, RefactoringSuggestion, clone_location_spread,
};
use fallow_types::envelope::AuditIntroduced;
use fallow_types::serde_path;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::Serialize;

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
pub struct AttributedCloneGroup {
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
    /// Where the instances of the group are: `source`, `test` or `mixed`.
    pub location: CloneLocation,
    /// Each instance carries its own `owner` field alongside the standard
    /// CloneInstance shape.
    pub instances: Vec<AttributedInstance>,
}

impl AttributedCloneGroup {
    /// Return the report-scoped fingerprint for this attributed group.
    #[must_use]
    pub fn fingerprint(&self, fingerprints: &CloneFingerprintSet) -> String {
        let instances: Vec<_> = self
            .instances
            .iter()
            .map(|instance| instance.instance.clone())
            .collect();
        fingerprints.fingerprint_for_parts(&instances, self.token_count, self.line_count)
    }
}

/// Wire-shape envelope for an [`AttributedCloneGroup`] finding (per-bucket
/// duplication attribution emitted under `fallow dupes --group-by`).
/// Flattens the attributed group and carries the same typed
/// `CloneGroupAction` array as `CloneGroupFinding`; no `introduced`
/// field because `fallow audit` does not run on grouped output.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttributedCloneGroupFinding {
    /// The underlying attributed clone group.
    #[serde(flatten)]
    pub group: AttributedCloneGroup,
    /// Stable content fingerprint, usually `dup:<8hex>` and widened on rare
    /// report collisions. Addressable via `fallow dupes --trace dup:<fp>`.
    /// Computed from the group's instances, so it matches the top-level
    /// `clone_groups[].fingerprint` for the same clone.
    pub fingerprint: String,
    /// Maximum directory-tree or same-file line distance between instances.
    pub spread: usize,
    /// Suggested next steps. Always emitted.
    pub actions: Vec<CloneGroupAction>,
}

impl AttributedCloneGroupFinding {
    /// Build the wrapper with a precomputed report-scoped fingerprint.
    #[must_use]
    pub fn with_fingerprint(group: AttributedCloneGroup, fingerprint: String) -> Self {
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
pub struct DuplicationGroup {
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
    pub clone_groups: Vec<AttributedCloneGroupFinding>,
    /// Clone families overlapping this bucket, each wrapped with the typed
    /// `actions[]` array.
    pub clone_families: Vec<CloneFamilyFinding>,
}

impl DuplicationGroup {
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
pub struct DuplicationGrouping {
    /// Resolver mode label (`"owner"`, `"directory"`, `"package"`, `"section"`).
    pub mode: &'static str,
    /// One bucket per resolver key.
    pub groups: Vec<DuplicationGroup>,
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
    /// grows by fewer lines than `duplicates.minLines`. A rewrite that keeps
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
    /// The `duplicates.ignoredClones` entries that accept the region. An
    /// entry accepts an `inherited-edited` region when it matched the base
    /// clone, and an `introduced` region when it hid the head group of each
    /// new copy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted_by: Vec<String>,
    /// The keys to put in `duplicates.ignoredClones` in place of
    /// `accepted_by`, so that `fallow dupes` also hides the edited clone.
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
pub struct CloneGroupFinding {
    /// The underlying clone group.
    #[serde(flatten)]
    pub group: CloneGroup,
    /// Stable content fingerprint, usually `dup:<8hex>` and widened on rare
    /// report collisions. Addressable via `fallow dupes --trace dup:<fp>` (and
    /// the `trace_clone` MCP tool) to deep-dive this group; shown alongside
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
    /// happened. `None` everywhere else, including `fallow dupes
    /// --format json` (issue #2220).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demotion_reason: Option<CloneDemotionReason>,
    /// Set only by `fallow audit` with a base: the index of the region of
    /// this group in `clone_regions[]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<usize>,
    /// Set only by `fallow audit`: the `introduced-clone-group` severity that
    /// applies to this group. With `overrides`, the rule resolves for the
    /// file of each instance, and the most severe result applies. A group
    /// that counts for the verdict fails the audit when it is `error`.
    /// Omitted when the rule is `off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_severity: Option<fallow_types::output_dead_code::EffectiveSeverity>,
}

impl CloneGroupFinding {
    /// Build the wrapper with a precomputed report-scoped fingerprint.
    #[must_use]
    pub fn with_fingerprint(group: CloneGroup, fingerprint: String) -> Self {
        let spread = group.spread();
        let suggested_name = dominant_identifier(&group);
        let actions = clone_group_actions(group.line_count, group.instances.len());
        Self {
            fingerprint,
            spread,
            suggested_name,
            group,
            actions,
            introduced: None,
            demotion_reason: None,
            region: None,
            effective_severity: None,
        }
    }
}

/// Wire-shape envelope for a [`CloneFamily`] finding.
///
/// Unlike most `*Finding` wrappers this one is NOT `#[serde(flatten)]` over
/// the bare [`CloneFamily`], because the family's nested
/// `groups: Vec<CloneGroup>` field needs to carry the typed
/// `CloneGroupFinding` wrapper too (so every nested clone group gets its
/// own `actions[]` array, matching the legacy post-pass behavior; see issue
/// #393 regression test). The wire shape stays byte-identical to the
/// previous post-pass output. No `introduced` field because `fallow audit`
/// attributes clone groups (not families) when running against a base ref.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneFamilyFinding {
    /// The files involved in this family.
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub files: Vec<PathBuf>,
    /// Clone groups belonging to this family, each wrapped with typed
    /// `actions[]` so consumers that read `clone_families[].groups[]`
    /// directly see the same shape as the top-level `clone_groups[]`.
    pub groups: Vec<CloneGroupFinding>,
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

impl CloneFamilyFinding {
    /// Build the wrapper using the report-scoped fingerprint assignment shared
    /// by all duplication output surfaces.
    #[must_use]
    pub fn with_fingerprints(family: CloneFamily, fingerprints: &CloneFingerprintSet) -> Self {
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
                    let fingerprint = fingerprints.fingerprint_for_group(&group);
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

/// Wire-shape payload for `fallow dupes --format json` (the body that
/// flattens into the `DupesOutput` envelope and is also
/// emitted under the `dupes` / `duplication` key inside the combined and
/// audit envelopes).
///
/// Mirrors [`DuplicationReport`] field-for-field, except `clone_groups`
/// and `clone_families` carry the typed wrapper envelopes instead of bare
/// findings, so the schema (and any TS / agent consumer) sees the typed
/// `actions[]` natively.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DupesReportPayload {
    /// All detected clone groups, each wrapped with typed actions.
    pub clone_groups: Vec<CloneGroupFinding>,
    /// Clone families, each wrapped with typed actions. Inner `groups`
    /// inside each `CloneFamilyFinding` are themselves wrapped as
    /// `CloneGroupFinding` entries carrying their own `actions[]` (and
    /// optional audit-mode `introduced` flag), so JSON-Schema strict
    /// consumers and TS consumers reading `clone_families[].groups[]` see
    /// the same shape as the top-level `clone_groups[]` array (preserves
    /// the issue #393 regression contract).
    pub clone_families: Vec<CloneFamilyFinding>,
    /// Mirrored directory pairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrored_directories: Vec<MirroredDirectory>,
    /// `fallow-ignore-start` and `fallow-ignore-end` markers with a problem.
    /// A marker with a problem has no effect on clone detection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub range_marker_problems: Vec<RangeMarkerFinding>,
    /// `code-duplication` suppression markers that hide no clone. Absent
    /// when the `stale-suppressions` rule is `off`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_suppressions: Vec<fallow_types::results::StaleSuppression>,
    /// Aggregate duplication statistics.
    pub stats: DuplicationStats,
    /// Set only by `fallow audit` with a base: the clone groups whose
    /// instances overlap, graded as one finding each. The new-only gate
    /// counts these regions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clone_regions: Vec<CloneRegionFinding>,
}

/// Wire shape of the `dupes` section inside the bare combined envelope and of
/// the `duplication` section inside the audit envelope.
///
/// The section is the standalone payload plus its own `schema_version` and the
/// view of the loaded duplication baseline. The standalone `dupes` envelope
/// carries the same `baseline_staleness` key at its root.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CombinedDupesSection {
    /// Duplication output schema version of the section body: the version of
    /// the standalone `dupes` envelope.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "fallow_output::DupesSectionSchemaVersion")
    )]
    pub schema_version: fallow_types::envelope::SchemaVersion,
    /// The duplication payload, flattened into the section.
    #[serde(flatten)]
    pub payload: DupesReportPayload,
    /// This run's view of the loaded duplication baseline, present only when
    /// `--dupes-baseline` loaded one. Read `change_scoped` before dividing
    /// `matched_entries` by `baseline_entries`: a narrowed run can report
    /// `matched_entries: 0` on a healthy baseline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_staleness: Option<fallow_output::BaselineStaleness>,
}

impl DupesReportPayload {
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
        let (fingerprints, ordered_fingerprints) =
            CloneFingerprintSet::from_groups_with_ordered(&report.clone_groups);
        let clone_groups: Vec<CloneGroupFinding> = report
            .clone_groups
            .par_iter()
            .zip(ordered_fingerprints.into_par_iter())
            .map(|(group, fingerprint)| {
                build_clone_group_finding(group, fingerprint, include_fragments)
            })
            .collect();

        let group_index = index_clone_groups(&report.clone_groups);
        let clone_families: Vec<CloneFamilyFinding> = report
            .clone_families
            .par_iter()
            .map(|family| {
                build_clone_family_finding(
                    family,
                    &report.clone_groups,
                    &clone_groups,
                    &group_index,
                    &fingerprints,
                    include_fragments,
                )
            })
            .collect();

        Self {
            clone_groups,
            clone_families,
            mirrored_directories: report.mirrored_directories.clone(),
            range_marker_problems: report.range_marker_problems.clone(),
            stale_suppressions: report.stale_suppressions.clone(),
            stats: report.stats.clone(),
            clone_regions: Vec::new(),
        }
    }

    /// Drop the verbatim source text from every clone instance, including the
    /// copies nested in `clone_families[].groups[]`.
    pub fn strip_fragments(&mut self) {
        for finding in &mut self.clone_groups {
            finding.group.strip_fragments();
        }
        for family in &mut self.clone_families {
            for finding in &mut family.groups {
                finding.group.strip_fragments();
            }
        }
    }
}

type CloneGroupIndexKey<'a> = (Option<(&'a OsStr, usize, usize)>, usize, usize, usize);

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

fn index_clone_groups(groups: &[CloneGroup]) -> FxHashMap<CloneGroupIndexKey<'_>, Vec<usize>> {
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
    } = left;
    let CloneGroup {
        instances: right_instances,
        token_count: right_tokens,
        line_count: right_lines,
        similarity: right_sim,
        location: right_loc,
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
            })
            .collect(),
        token_count: group.token_count,
        line_count: group.line_count,
        similarity: group.similarity,
        location: group.location,
    }
}

fn build_clone_group_finding(
    group: &CloneGroup,
    fingerprint: String,
    include_fragments: bool,
) -> CloneGroupFinding {
    let spread = group.spread();
    let suggested_name = dominant_identifier(group);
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
        effective_severity: None,
    }
}

fn build_clone_family_finding(
    family: &CloneFamily,
    raw_groups: &[CloneGroup],
    built_groups: &[CloneGroupFinding],
    group_index: &FxHashMap<CloneGroupIndexKey<'_>, Vec<usize>>,
    fingerprints: &CloneFingerprintSet,
    include_fragments: bool,
) -> CloneFamilyFinding {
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
            let fingerprint = fingerprints.fingerprint_for_group(group);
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

/// The number of fragment characters in the CodeClimate fingerprint of a
/// clone instance. The count leaves out `\r`, so a CRLF checkout and an LF
/// checkout of the same code give the same fingerprint.
const CODECLIMATE_FRAGMENT_PREFIX_CHARS: usize = 64;

/// Build CodeClimate issues from duplication analysis results.
///
/// `fallow-output` owns the CodeClimate wire DTOs. This API layer combines
/// those DTOs with the engine-owned duplication report so CLI and future
/// embedders can share the same issue construction policy.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "line numbers are bounded by source size"
)]
pub fn build_duplication_codeclimate(
    report: &DuplicationReport,
    root: &Path,
) -> Vec<CodeClimateIssue> {
    let mut issues = Vec::new();

    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    for group in &report.clone_groups {
        let clone_fingerprint = fingerprints.fingerprint_for_group(group);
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
            let mut issue = fallow_output::build_codeclimate_issue(CodeClimateIssueInput {
                check_name: "fallow/code-duplication",
                description: &format!(
                    "{} lines repeat in {} places (clone group {clone_fingerprint})",
                    group.line_count,
                    group.instances.len()
                ),
                severity: CodeClimateSeverity::Minor,
                category: "Duplication",
                path: &path,
                begin_line: Some(instance.start_line as u32),
                fingerprint: &fp,
            });
            issue.location.lines.end = Some(instance.end_line as u32);
            issue.other_locations = group
                .instances
                .iter()
                .enumerate()
                .filter(|(peer_index, _)| *peer_index != instance_index)
                .map(|(_, peer)| fallow_output::CodeClimateLocation {
                    path: codeclimate_path(&peer.file, root),
                    lines: fallow_output::CodeClimateLines {
                        begin: peer.start_line as u32,
                        end: Some(peer.end_line as u32),
                    },
                })
                .collect();
            issue.other_locations.sort_by(|a, b| {
                (&a.path, a.lines.begin, a.lines.end).cmp(&(&b.path, b.lines.begin, b.lines.end))
            });
            issues.push(issue);
        }
    }
    push_stale_marker_issues(&mut issues, report, root);

    issues
}

/// One issue per stale `code-duplication` marker.
fn push_stale_marker_issues(
    issues: &mut Vec<CodeClimateIssue>,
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
        issues.push(fallow_output::build_codeclimate_issue(
            CodeClimateIssueInput {
                check_name,
                description: &stale.display_message(),
                severity,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(stale.line),
                fingerprint: &codeclimate_fingerprint_hash(&[check_name, &path, &line]),
            },
        ));
    }
}

/// Set the audit attribution on the issues of [`build_duplication_codeclimate`].
///
/// `introduced` holds one audit flag per clone group, in report order. Each
/// group gives one issue per instance, so the instances of one group get the
/// flag of that group. The inline review comment then states if the change
/// introduced the clone group.
pub fn set_duplication_audit_attribution(
    issues: &mut [CodeClimateIssue],
    report: &DuplicationReport,
    introduced: impl IntoIterator<Item = bool>,
) {
    let mut remaining = issues;
    for (group, introduced) in report.clone_groups.iter().zip(introduced) {
        let count = group.instances.len().min(remaining.len());
        let (group_issues, rest) = remaining.split_at_mut(count);
        let context = crate::dead_code_codeclimate::audit_review_context(introduced);
        for issue in group_issues {
            issue.audit = Some(context);
        }
        remaining = rest;
    }
}

/// Set the audit grade of each clone group on the issues of
/// [`build_duplication_codeclimate`].
///
/// `grades` holds the grade of each clone group, in report order (see
/// [`fallow_output::audit_clone_sarif_grades`]). Each instance issue takes
/// the severity of its SARIF level: `error` is `major`, `warning` is `minor`
/// and `note` is `info`. A grade list of another length does not belong to
/// this report, so the issues then keep their severity. The fingerprints do
/// not change, so GitLab keeps each issue.
pub fn set_duplication_audit_grades(
    issues: &mut [CodeClimateIssue],
    report: &DuplicationReport,
    grades: &[fallow_output::CloneGroupSarifGrade],
) {
    if grades.len() != report.clone_groups.len() {
        return;
    }
    let mut remaining = issues;
    for (group, grade) in report.clone_groups.iter().zip(grades) {
        let count = group.instances.len().min(remaining.len());
        let (group_issues, rest) = remaining.split_at_mut(count);
        for (issue, level) in group_issues.iter_mut().zip(&grade.levels) {
            issue.severity = match *level {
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
mod tests {
    use std::path::Path;

    use fallow_output::{CloneFamilyActionType, CloneGroupActionType};
    use fallow_types::duplicates::{
        CloneInstance, DuplicationStats, RefactoringKind, RefactoringSuggestion,
    };

    use super::*;

    const TEST_FINGERPRINT: &str = "dup:00000000";

    fn instance(path: &str) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(path),
            start_line: 1,
            end_line: 10,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
        }
    }

    fn group(instances: usize) -> CloneGroup {
        CloneGroup {
            instances: (0..instances)
                .map(|i| instance(&format!("/root/file_{i}.ts")))
                .collect(),
            token_count: 100,
            line_count: 20,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }
    }

    fn report_with_fragment(fragment: &str) -> DuplicationReport {
        let mut clones = group(2);
        for instance in &mut clones.instances {
            instance.fragment = fragment.to_owned();
        }
        DuplicationReport {
            clone_groups: vec![clones],
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        }
    }

    fn codeclimate_fingerprints(fragment: &str) -> Vec<String> {
        build_duplication_codeclimate(&report_with_fragment(fragment), Path::new("/root"))
            .into_iter()
            .map(|issue| issue.fingerprint)
            .collect()
    }

    /// The prefix holds more than 64 characters, so each `\r` moves a later
    /// character out of a raw 64-character prefix.
    const LF_FRAGMENT: &str = "export function total(items) {\n  let sum = 0;\n  for (const item of items) {\n    sum += item.price;\n  }\n  return sum;\n}\n";

    #[test]
    fn codeclimate_clone_fingerprints_ignore_crlf_line_endings() {
        let crlf = LF_FRAGMENT.replace('\n', "\r\n");
        assert_eq!(
            codeclimate_fingerprints(LF_FRAGMENT),
            codeclimate_fingerprints(&crlf)
        );
    }

    #[test]
    fn codeclimate_clone_fingerprints_keep_the_lf_hash() {
        let prefix: String = LF_FRAGMENT.chars().take(64).collect();
        let expected: Vec<String> = ["/root/file_0.ts", "/root/file_1.ts"]
            .iter()
            .map(|path| {
                codeclimate_fingerprint_hash(&[
                    "fallow/code-duplication",
                    &codeclimate_path(Path::new(path), Path::new("/root")),
                    "1",
                    "100",
                    "20",
                    &prefix,
                ])
            })
            .collect();
        assert_eq!(codeclimate_fingerprints(LF_FRAGMENT), expected);
    }

    fn grade(levels: &[&'static str]) -> fallow_output::CloneGroupSarifGrade {
        fallow_output::CloneGroupSarifGrade {
            introduced: Some(true),
            added: vec![None; levels.len()],
            levels: levels.to_vec(),
        }
    }

    fn two_group_report() -> DuplicationReport {
        DuplicationReport {
            clone_groups: vec![group(2), group(3)],
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        }
    }

    /// A stale `code-duplication` marker. Its issue comes after the clone
    /// issues, with `major` severity.
    fn stale_marker() -> fallow_types::results::StaleSuppression {
        fallow_types::results::StaleSuppression {
            finding_id: None,
            path: PathBuf::from("/root/stale.ts"),
            line: 3,
            col: 0,
            origin: fallow_types::results::SuppressionOrigin::Comment {
                issue_kind: Some("code-duplication".to_owned()),
                reason: None,
                is_file_level: false,
                is_range: false,
                kind_known: true,
            },
            missing_reason: false,
            next_line_kinds: Vec::new(),
            next_line_blank: false,
            evidence: None,
            actions: fallow_types::results::StaleSuppression::actions_for(false),
            effective_severity: Some(fallow_types::output_dead_code::EffectiveSeverity::Error),
        }
    }

    #[test]
    fn duplication_audit_grades_set_the_severity_of_each_instance() {
        let mut report = two_group_report();
        report.stale_suppressions.push(stale_marker());
        let root = Path::new("/root");
        let plain = build_duplication_codeclimate(&report, root);
        let mut issues = plain.clone();
        set_duplication_audit_grades(
            &mut issues,
            &report,
            &[
                grade(&["note", "error"]),
                grade(&["warning", "note", "warning"]),
            ],
        );
        let severities: Vec<_> = issues
            .iter()
            .map(|issue| (issue.check_name.as_str(), issue.severity))
            .collect();
        assert_eq!(
            severities,
            [
                ("fallow/code-duplication", CodeClimateSeverity::Info),
                ("fallow/code-duplication", CodeClimateSeverity::Major),
                ("fallow/code-duplication", CodeClimateSeverity::Minor),
                ("fallow/code-duplication", CodeClimateSeverity::Info),
                ("fallow/code-duplication", CodeClimateSeverity::Minor),
                ("fallow/stale-suppression", CodeClimateSeverity::Major),
            ]
        );
        for (graded, original) in issues.iter().zip(&plain) {
            assert_eq!(graded.fingerprint, original.fingerprint);
        }
    }

    #[test]
    fn duplication_audit_grade_with_fewer_levels_keeps_the_rest_of_its_group() {
        let mut report = two_group_report();
        report.stale_suppressions.push(stale_marker());
        let mut issues = build_duplication_codeclimate(&report, Path::new("/root"));
        set_duplication_audit_grades(
            &mut issues,
            &report,
            &[grade(&["note"]), grade(&["note", "note", "note"])],
        );
        let severities: Vec<_> = issues.iter().map(|issue| issue.severity).collect();
        assert_eq!(
            severities,
            [
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Minor,
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Info,
                CodeClimateSeverity::Major,
            ]
        );
    }

    #[test]
    fn duplication_audit_grades_of_another_report_keep_the_severity() {
        let report = two_group_report();
        let mut issues = build_duplication_codeclimate(&report, Path::new("/root"));
        set_duplication_audit_grades(&mut issues, &report, &[grade(&["error", "error"])]);
        assert!(
            issues
                .iter()
                .all(|issue| issue.severity == CodeClimateSeverity::Minor)
        );
    }

    #[test]
    fn duplication_audit_attribution_follows_each_group() {
        use fallow_output::AuditFindingAttribution as A;
        let report = DuplicationReport {
            clone_groups: vec![group(2), group(3)],
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let root = Path::new("/root");
        let plain = build_duplication_codeclimate(&report, root);
        let mut issues = plain.clone();
        set_duplication_audit_attribution(&mut issues, &report, [false, true]);
        let attributions: Vec<_> = issues
            .iter()
            .map(|issue| issue.audit.map(|context| context.attribution))
            .collect();
        assert_eq!(
            attributions,
            [
                Some(A::Inherited),
                Some(A::Inherited),
                Some(A::Introduced),
                Some(A::Introduced),
                Some(A::Introduced),
            ]
        );
        for (with, without) in issues.iter().zip(&plain) {
            assert_eq!(with.fingerprint, without.fingerprint);
            assert_eq!(
                serde_json::to_value(with).expect("issue serializes"),
                serde_json::to_value(without).expect("issue serializes"),
                "the wire shape does not carry the attribution"
            );
        }
    }

    #[test]
    fn clone_group_finding_position_0_is_extract_shared() {
        let finding = CloneGroupFinding::with_fingerprint(group(2), TEST_FINGERPRINT.to_string());
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(finding.actions[0].kind, CloneGroupActionType::ExtractShared);
        assert_eq!(finding.actions[1].kind, CloneGroupActionType::SuppressLine);
        assert_eq!(finding.actions[2].kind, CloneGroupActionType::SuppressRange);
        assert!(finding.introduced.is_none());
        assert!(finding.demotion_reason.is_none());
    }

    #[test]
    fn clone_group_finding_omits_audit_only_fields_outside_audit() {
        // `fallow dupes --format json` serializes findings straight from Rust;
        // the audit-only `introduced` / `demotion_reason` keys must not appear.
        let finding = CloneGroupFinding::with_fingerprint(group(2), TEST_FINGERPRINT.to_string());
        let value = serde_json::to_value(&finding).expect("finding serializes");
        assert!(value.get("introduced").is_none());
        assert!(value.get("demotion_reason").is_none());
    }

    #[test]
    fn suppressed_fragments_leave_locations_and_fingerprints_intact() {
        let mut with_text = group(2);
        for (index, instance) in with_text.instances.iter_mut().enumerate() {
            instance.fragment = format!("const shared{index} = compute(input);");
        }
        let family = CloneFamily {
            files: vec![PathBuf::from("/root/file_0.ts")],
            groups: vec![with_text.clone()],
            total_duplicated_lines: 20,
            total_duplicated_tokens: 100,
            suggestions: Vec::new(),
        };
        let report = DuplicationReport {
            clone_groups: vec![with_text],
            clone_families: vec![family],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        let kept = DupesReportPayload::from_report_with_fragments(&report, true);
        let dropped = DupesReportPayload::from_report_with_fragments(&report, false);

        assert_eq!(
            kept.clone_groups[0].fingerprint, dropped.clone_groups[0].fingerprint,
            "fingerprints are computed before the text is dropped"
        );

        let kept_value = serde_json::to_value(&kept).expect("payload serializes");
        assert!(kept_value["clone_groups"][0]["instances"][0]["fragment"].is_string());

        let value = serde_json::to_value(&dropped).expect("payload serializes");
        let instance = &value["clone_groups"][0]["instances"][0];
        assert!(
            instance.get("fragment").is_none(),
            "the verbatim source text must be absent, not empty"
        );
        assert!(instance.get("file").is_some());
        assert!(instance.get("start_line").is_some());
        assert!(instance.get("end_col").is_some());
        assert!(
            value["clone_families"][0]["groups"][0]["instances"][0]
                .get("fragment")
                .is_none(),
            "nested clone-family copies carry the same text and must be dropped too"
        );
    }

    #[test]
    fn clone_demotion_reason_wire_name_matches_serde_representation() {
        let reason = CloneDemotionReason::NoAddedLines;
        assert_eq!(
            serde_json::to_value(reason).expect("reason serializes"),
            serde_json::Value::String(reason.wire_name())
        );
        assert_eq!(reason.wire_name(), "no-added-lines");
    }

    #[test]
    fn attributed_clone_group_finding_actions_match_clone_group_shape() {
        let attributed = AttributedCloneGroup {
            primary_owner: "src".to_string(),
            token_count: 100,
            line_count: 20,
            similarity: None,
            location: CloneLocation::Source,
            instances: vec![
                AttributedInstance {
                    instance: instance("/root/src/a.ts"),
                    owner: "src".to_string(),
                },
                AttributedInstance {
                    instance: instance("/root/src/b.ts"),
                    owner: "src".to_string(),
                },
            ],
        };
        let finding =
            AttributedCloneGroupFinding::with_fingerprint(attributed, TEST_FINGERPRINT.to_string());
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(finding.actions[0].kind, CloneGroupActionType::ExtractShared);
        assert_eq!(finding.actions[1].kind, CloneGroupActionType::SuppressLine);
        assert_eq!(finding.actions[2].kind, CloneGroupActionType::SuppressRange);
    }

    #[test]
    fn clone_group_finding_surfaces_dominant_identifier() {
        let fragment = "function parseCsv() { parseCsv(); parseCsv(); return parseCsv; }";
        let g = CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/root/a.ts"),
                    start_line: 1,
                    end_line: 3,
                    start_col: 0,
                    end_col: 0,
                    fragment: fragment.to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/root/b.ts"),
                    start_line: 1,
                    end_line: 3,
                    start_col: 0,
                    end_col: 0,
                    fragment: fragment.to_string(),
                    added: None,
                },
            ],
            token_count: 100,
            line_count: 3,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        };
        let finding = CloneGroupFinding::with_fingerprint(g, TEST_FINGERPRINT.to_string());
        assert_eq!(finding.suggested_name.as_deref(), Some("parseCsv"));
    }

    #[test]
    fn clone_family_finding_position_0_is_extract_shared_then_suggestions_then_suppress() {
        let family = CloneFamily {
            files: vec![PathBuf::from("/root/a.ts"), PathBuf::from("/root/b.ts")],
            groups: vec![group(2), group(2)],
            total_duplicated_lines: 40,
            total_duplicated_tokens: 200,
            suggestions: vec![
                RefactoringSuggestion {
                    kind: RefactoringKind::ExtractFunction,
                    description: "Extract helper".to_string(),
                    estimated_savings: 10,
                },
                RefactoringSuggestion {
                    kind: RefactoringKind::ExtractModule,
                    description: "Extract module".to_string(),
                    estimated_savings: 30,
                },
            ],
        };
        let fingerprints = CloneFingerprintSet::from_groups(&family.groups);
        let finding = CloneFamilyFinding::with_fingerprints(family, &fingerprints);
        assert_eq!(finding.actions.len(), 4);
        assert_eq!(
            finding.actions[0].kind,
            CloneFamilyActionType::ExtractShared
        );
        assert_eq!(
            finding.actions[1].kind,
            CloneFamilyActionType::ApplySuggestion
        );
        assert_eq!(finding.actions[1].description, "Extract helper");
        assert_eq!(
            finding.actions[2].kind,
            CloneFamilyActionType::ApplySuggestion
        );
        assert_eq!(finding.actions[2].description, "Extract module");
        assert_eq!(finding.actions[3].kind, CloneFamilyActionType::SuppressLine);
        assert_eq!(finding.groups.len(), 2);
        for inner in &finding.groups {
            assert_eq!(inner.actions.len(), 3);
            assert_eq!(inner.actions[0].kind, CloneGroupActionType::ExtractShared);
            assert_eq!(inner.actions[1].kind, CloneGroupActionType::SuppressLine);
            assert_eq!(inner.actions[2].kind, CloneGroupActionType::SuppressRange);
        }
    }

    #[test]
    fn clone_family_finding_with_no_suggestions_emits_two_actions() {
        let family = CloneFamily {
            files: vec![PathBuf::from("/root/a.ts")],
            groups: vec![group(2)],
            total_duplicated_lines: 20,
            total_duplicated_tokens: 100,
            suggestions: Vec::new(),
        };
        let fingerprints = CloneFingerprintSet::from_groups(&family.groups);
        let finding = CloneFamilyFinding::with_fingerprints(family, &fingerprints);
        assert_eq!(finding.actions.len(), 2);
        assert_eq!(
            finding.actions[0].kind,
            CloneFamilyActionType::ExtractShared
        );
        assert_eq!(finding.actions[1].kind, CloneFamilyActionType::SuppressLine);
    }

    #[test]
    fn payload_from_report_wraps_all_findings() {
        let report = DuplicationReport {
            clone_groups: vec![group(2), group(3)],
            clone_families: vec![CloneFamily {
                files: vec![PathBuf::from("/root/a.ts")],
                groups: vec![group(2)],
                total_duplicated_lines: 20,
                total_duplicated_tokens: 100,
                suggestions: Vec::new(),
            }],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let payload = DupesReportPayload::from_report(&report);
        assert_eq!(payload.clone_groups.len(), 2);
        assert_eq!(payload.clone_families.len(), 1);
        for finding in &payload.clone_groups {
            assert_eq!(finding.actions.len(), 3);
        }
        assert_eq!(payload.clone_families[0].actions.len(), 2);
    }

    #[test]
    fn family_reuse_distinguishes_raw_path_spellings() {
        let make_group = |path: &str| CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from(path),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 1,
                    fragment: "const sharedValue = 1;".to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("src/b.ts"),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 1,
                    fragment: "const sharedValue = 1;".to_string(),
                    added: None,
                },
            ],
            token_count: 50,
            line_count: 10,
            similarity: None,
            location: CloneLocation::Source,
        };
        let canonical = make_group("src/a.ts");
        let dotted = make_group("src/./a.ts");
        let report = DuplicationReport {
            clone_groups: vec![canonical, dotted.clone()],
            clone_families: vec![CloneFamily {
                files: vec![PathBuf::from("src/./a.ts"), PathBuf::from("src/b.ts")],
                groups: vec![dotted],
                total_duplicated_lines: 10,
                total_duplicated_tokens: 50,
                suggestions: Vec::new(),
            }],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        for include_fragments in [true, false] {
            let payload =
                DupesReportPayload::from_report_with_fragments(&report, include_fragments);
            let family_group = &payload.clone_families[0].groups[0];
            assert_eq!(
                family_group.group.instances[0].file.as_os_str(),
                OsStr::new("src/./a.ts")
            );
            assert_eq!(
                family_group.fingerprint,
                payload.clone_groups[1].fingerprint
            );
            assert_ne!(
                payload.clone_groups[0].fingerprint,
                payload.clone_groups[1].fingerprint
            );
        }
    }

    #[test]
    fn duplication_codeclimate_uses_relative_normalized_paths() {
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/root/app/[id]/page.tsx"),
                    start_line: 4,
                    end_line: 8,
                    start_col: 0,
                    end_col: 0,
                    fragment: "const duplicate = 1;".to_string(),
                    added: None,
                }],
                token_count: 42,
                line_count: 5,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            }],
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        let issues = build_duplication_codeclimate(&report, Path::new("/root"));

        assert_eq!(issues.len(), 1);
        let issue = &issues[0];
        assert_eq!(issue.check_name, "fallow/code-duplication");
        assert_eq!(issue.location.path, "app/%5Bid%5D/page.tsx");
        assert_eq!(issue.location.lines.begin, 4);
        assert_eq!(issue.categories, vec!["Duplication"]);
        assert!(
            issue.description.contains("(clone group dup:"),
            "{}",
            issue.description
        );
        assert_eq!(issue.location.lines.end, Some(8));
    }
}
