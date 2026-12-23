//! Audit brief output contracts.

use crate::root_envelopes::{attach_telemetry_meta, render_model};
use fallow_types::envelope::{ElapsedMs, Meta, ToolVersion, TypeAwareMeta};
use serde::Serialize;
use serde_json::Value;

/// Wire version for the `fallow audit --brief --format json` envelope.
///
/// Version 17 tracks the embedded dead-code contract: `PolicyRuleKind` adds
/// the value `proof-producer`.
pub const REVIEW_BRIEF_SCHEMA_VERSION: u32 = 1;

/// Maximum number of affected-but-not-in-diff paths sampled into
/// [`ImpactClosureFacts::affected_not_shown`].
///
/// The full count is preserved in [`ImpactClosureFacts::affected_count`]
/// (aggregate-before-truncate), so capping the sample never distorts the count,
/// and the SHAPE of the reach is carried by
/// [`ImpactClosureFacts::affected_by_dir`] rather than by which files landed in
/// the sample. Nothing that ranks or gates reads this list: the decision surface
/// takes its blast metric from the uncapped engine closure.
pub const AFFECTED_SAMPLE_CAP: usize = 10;

/// Maximum number of directories reported in
/// [`ImpactClosureFacts::affected_by_dir`]. Directories beyond the cap are the
/// lightest ones and are counted in
/// [`ImpactClosureFacts::affected_by_dir_omitted`].
pub const AFFECTED_DIR_CAP: usize = 25;

/// Maximum number of entries in [`ImpactClosureFacts::co_change_gap`]. The
/// full count is in [`ImpactClosureFacts::co_change_gap_count`].
pub const CO_CHANGE_GAP_CAP: usize = 10;

/// Independently-versioned wire-version newtype for the brief envelope.
/// Serializes as the integer `REVIEW_BRIEF_SCHEMA_VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(extend("const" = REVIEW_BRIEF_SCHEMA_VERSION))
)]
pub struct ReviewBriefSchemaVersion(pub u32);

impl Default for ReviewBriefSchemaVersion {
    fn default() -> Self {
        Self(REVIEW_BRIEF_SCHEMA_VERSION)
    }
}

/// Coarse risk classification for a changeset, a pure function of the change
/// size (file count plus, once threaded, net lines).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    /// Small, contained change.
    Low,
    /// Moderately sized change.
    Medium,
    /// Large change spanning many files or lines.
    High,
}

/// Suggested reviewer effort, a pure function of [`RiskClass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReviewEffort {
    /// A quick scan is enough.
    Glance,
    /// A normal line-by-line review.
    Review,
    /// A careful, deep review is warranted.
    DeepDive,
}

/// Stage 0 of the brief: triage facts derived purely from the diff size.
///
/// `hunks` and `net_lines` are populated when the caller supplies parsed diff
/// evidence. They remain absent when no diff is available.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffTriage {
    /// Number of changed files in the audit scope.
    pub files: usize,
    /// Number of diff hunks, or `None` when no diff evidence was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunks: Option<usize>,
    /// Net added-minus-removed lines, or `None` without diff evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_lines: Option<i64>,
    /// Coarse risk class derived from the change size.
    pub risk_class: RiskClass,
    /// Suggested reviewer effort derived from `risk_class`.
    pub review_effort: ReviewEffort,
}

/// Stage 1 of the brief: graph-derived orientation facts.
///
/// `boundaries_touched` is derived from the run's boundary-violation zones.
/// `exports_added` and `exports_removed` count the exports-aware public API
/// exports that the changeset adds and removes. `api_width_delta` is their
/// difference. The set of modules the changed code reaches is Stage
/// 3's `impact_closure`, which owns both its magnitude and its paths.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GraphFacts {
    /// Number of public API exports added by the changeset. Zero means the
    /// changeset adds no public API exports.
    pub exports_added: usize,
    /// Number of public API exports removed by the changeset. Omitted when
    /// the changeset removes no public API exports.
    #[serde(default, skip_serializing_if = "crate::check::is_zero")]
    pub exports_removed: usize,
    /// Net public API delta: `exports_added` minus `exports_removed`. Zero
    /// can hide an addition that a removal offsets, so read the two counts.
    pub api_width_delta: i64,
    /// Architecture boundary zones touched by the changeset, deduped and sorted.
    /// Derived from the run's boundary-violation findings.
    pub boundaries_touched: Vec<String>,
}

/// Stage 3 of the brief: the impact closure. The transitive
/// affected-but-not-in-diff set plus the coordination gap. The differentiator a
/// diff tool fundamentally cannot do, because it has no graph.
///
/// Honest scope (ADR-001, syntactic): the coordination gap is an attention
/// pointer at the exact inter-module failure mode, NOT a correctness proof.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImpactClosureFacts {
    /// The full number of files transitively affected by the changeset
    /// (reverse-deps + re-export chains) that are not in the diff. Computed
    /// before [`affected_not_shown`](Self::affected_not_shown) is capped to a
    /// sample, so it is always the true magnitude of the blast radius.
    pub affected_count: usize,
    /// A capped, path-sorted sample of the affected root-relative paths (at most
    /// [`AFFECTED_SAMPLE_CAP`]), deduped. The full count lives in
    /// [`affected_count`](Self::affected_count) and the distribution in
    /// [`affected_by_dir`](Self::affected_by_dir); use this list to jump to
    /// representative files, never to enumerate the blast radius or to infer its
    /// shape. Because it is a prefix of the sorted set, it clusters in whichever
    /// directory sorts first. To reconstruct the full set, run
    /// `fallow dead-code --impact-closure <path>` once per changed file and union the
    /// results: that flag seeds from a single file, so no single command
    /// reproduces this changeset-wide union.
    pub affected_not_shown: Vec<String>,
    /// The blast radius rolled up by parent directory: how the affected files
    /// distribute, heaviest directory first, ties broken by directory path so the
    /// order is deterministic. This is the shape signal, and unlike
    /// [`affected_not_shown`](Self::affected_not_shown) its counts are exact for
    /// every directory it lists. At most [`AFFECTED_DIR_CAP`] entries.
    pub affected_by_dir: Vec<AffectedDirectory>,
    /// How many directories did not fit within [`AFFECTED_DIR_CAP`] and are
    /// absent from [`affected_by_dir`](Self::affected_by_dir). They are the
    /// lightest ones; their files are still counted in
    /// [`affected_count`](Self::affected_count). Zero when nothing was omitted.
    /// Add this to `affected_by_dir.len()` for the true number of directories
    /// the change reaches.
    pub affected_by_dir_omitted: usize,
    /// Coordination gaps: a changed file exports a contract consumed by a module
    /// absent from the diff. One entry per (changed file, consumer) pair. NOT a
    /// subset of [`affected_not_shown`](Self::affected_not_shown): the gap
    /// deliberately skips story and test consumers that the affected set counts.
    pub coordination_gap: Vec<CoordinationGapFact>,
    /// Co-change gaps: a changed file has a hidden change-coupling partner
    /// that is absent from the diff. The two files changed together in most
    /// commits of the history window, but no import or re-export chain
    /// connects them, so the graph facts above cannot point at the partner.
    /// Advisory, never gates. Omitted when empty.
    /// At most 10 entries (`CO_CHANGE_GAP_CAP`), strongest degree first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub co_change_gap: Vec<CoChangeGapFact>,
    /// All co-change gaps, before the cap cuts `co_change_gap`. Omitted
    /// when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub co_change_gap_count: usize,
    /// Consumers that a whole-word text search for a changed export name does
    /// not find (`missed`), or finds only under another local name
    /// (`renamed`). Only exports whose declaration statement overlaps an added
    /// diff line count, and only consumers outside the diff. Absent when no
    /// such consumer exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_gap: Option<SearchGapFacts>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes a reference"
)]
const fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// Maximum number of consumers listed per export in
/// [`ExportSearchGapFact::consumers`]. The full count is in
/// [`ExportSearchGapFact::total`].
pub const SEARCH_GAP_CONSUMER_CAP: usize = 10;

/// The literal-search gap of the changed exports: the consumers that a text
/// search for the export name does not find or finds only under another name.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchGapFacts {
    /// Sum of the per-export totals, before the per-export cap. A consumer of
    /// two changed exports counts once for each export.
    pub total: usize,
    /// One entry per changed export with at least one such consumer, sorted
    /// by file and line.
    pub exports: Vec<ExportSearchGapFact>,
}

/// The `missed` and `renamed` consumers of one changed export.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportSearchGapFact {
    /// Root-relative path of the changed file that declares the export.
    pub file: String,
    /// The export name, `default` for a default export.
    pub export_name: String,
    /// 1-based line of the export.
    pub line: u32,
    /// Number of `missed` and `renamed` consumers of this export, before the
    /// cap.
    pub total: usize,
    /// At most [`SEARCH_GAP_CONSUMER_CAP`] consumers, `missed` first, then by
    /// path.
    pub consumers: Vec<SearchGapConsumerFact>,
}

/// One consumer that a text search for the export name does not find, or
/// finds only under another local name.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchGapConsumerFact {
    /// Root-relative path of the consumer.
    pub consumer_file: String,
    /// 1-based line of the import statement in the consumer, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// `missed` or `renamed`.
    pub search_visibility: fallow_types::trace::SearchVisibility,
    /// Why the text search does not find the uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<fallow_types::trace::SearchGapReason>,
    /// The name to search for in this consumer instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_as: Option<String>,
}

impl ImpactClosureFacts {
    /// Set the co-change gaps: keep the first [`CO_CHANGE_GAP_CAP`] entries
    /// and record the full count.
    pub fn set_co_change_gaps(&mut self, gaps: &[CoChangeGapFact]) {
        self.co_change_gap_count = gaps.len();
        self.co_change_gap = gaps.iter().take(CO_CHANGE_GAP_CAP).cloned().collect();
    }

    /// Build the facts from the full closure, capping the file sample and the
    /// directory rollup while preserving the exact total.
    ///
    /// `affected` must arrive deduped and path-sorted (the engine closure
    /// guarantees both); the sample is its prefix.
    #[must_use]
    pub fn new(affected: &[String], coordination_gap: Vec<CoordinationGapFact>) -> Self {
        let (affected_by_dir, affected_by_dir_omitted) = roll_up_by_directory(affected);
        Self {
            affected_count: affected.len(),
            affected_not_shown: affected.iter().take(AFFECTED_SAMPLE_CAP).cloned().collect(),
            affected_by_dir,
            affected_by_dir_omitted,
            coordination_gap,
            co_change_gap: Vec::new(),
            co_change_gap_count: 0,
            search_gap: None,
        }
    }
}

/// One co-change gap: `changed_file` is in the diff, `partner_file` is not,
/// and history shows that the two files usually change together.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CoChangeGapFact {
    /// Root-relative path of the changed file.
    pub changed_file: String,
    /// Root-relative path of the hidden partner that the diff does not touch.
    pub partner_file: String,
    /// Commits in the history window that changed both files.
    pub shared_revisions: u32,
    /// Coupling degree from 0 to 1.
    pub degree: f64,
    /// Scope note: history evidence, not a proof that the partner must change.
    pub note: String,
}

/// One directory of the blast radius and how many affected files it holds.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AffectedDirectory {
    /// Root-relative parent directory, forward-slashed. The empty string is the
    /// repository root.
    pub dir: String,
    /// How many affected-but-not-in-diff files live directly in `dir`. Exact,
    /// never sampled.
    pub count: usize,
}

/// Roll the affected paths up by parent directory, heaviest first, capped at
/// [`AFFECTED_DIR_CAP`]. Returns the kept rows and how many directories were
/// dropped.
///
/// Sorting by count descending keeps the heaviest directories, which is the
/// question a reviewer is actually asking ("did this leak somewhere new, or is
/// it all inside the module I already changed?"). The directory path breaks
/// ties so the order is total and stable across runs.
fn roll_up_by_directory(affected: &[String]) -> (Vec<AffectedDirectory>, usize) {
    let mut counts: rustc_hash::FxHashMap<&str, usize> = rustc_hash::FxHashMap::default();
    for path in affected {
        let dir = path.rsplit_once('/').map_or("", |(head, _)| head);
        *counts.entry(dir).or_default() += 1;
    }
    let mut rows: Vec<AffectedDirectory> = counts
        .into_iter()
        .map(|(dir, count)| AffectedDirectory {
            dir: dir.to_string(),
            count,
        })
        .collect();
    fallow_types::sort_rows(&mut rows, |a, b| {
        b.count.cmp(&a.count).then_with(|| a.dir.cmp(&b.dir))
    });
    let omitted = rows.len().saturating_sub(AFFECTED_DIR_CAP);
    rows.truncate(AFFECTED_DIR_CAP);
    (rows, omitted)
}

/// One coordination-gap entry: a changed file exports symbols consumed by a
/// `consumer_file` that is NOT in the diff. Deduped per (changed, consumer) pair
/// (firing-precision rule R2).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CoordinationGapFact {
    /// Root-relative path of the changed file whose contract is consumed elsewhere.
    pub changed_file: String,
    /// Root-relative path of the consumer module that is NOT in the diff.
    pub consumer_file: String,
    /// The exported symbol names the consumer references, sorted.
    pub consumed_symbols: Vec<String>,
    /// Honest scope note: this is a syntactic attention pointer, not a proof.
    pub note: String,
}

/// Stage 2 of the brief: the partition + order. The changed files split into
/// coherent BY-MODULE units (the only byte-identical-deterministic clustering
/// definition straight from the graph), plus a dependency-sensible review order
/// over those units (definitions before consumers, mechanical/leaf units last,
/// ties broken by the path sort). Stage 2 sits under the decision surface as a
/// drill-down; it is the backbone the directed-review loop hands the agent.
///
/// Feature-cluster and concern partitioning are deferred (they need scoring
/// heuristics whose tie-breaks are a fresh nondeterminism surface).
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PartitionFacts {
    /// The by-module units, sorted by module directory. Empty when no graph was
    /// retained or no changed file maps to a known module.
    pub units: Vec<ReviewUnitFact>,
    /// The dependency-sensible review order: module-directory strings,
    /// definitions before consumers, mechanical/leaf units last. A permutation of
    /// the `units` module directories.
    pub order: Vec<String>,
    /// Connected components of the inter-unit dependency graph: groups of
    /// module directories that share no import edge with any unit outside the
    /// group. Present only when there are two or more; a single slice is just
    /// `order`. A slice proves the absence of import edges to the rest of the
    /// change, nothing more: whether it can land on its own is still a
    /// judgment (generated files and lockstep contracts share no edge and
    /// still belong together). An orientation fact, never a demand to split.
    #[serde(default, skip_serializing_if = "fewer_than_two_slices")]
    pub independent_slices: Vec<Vec<String>>,
}

fn fewer_than_two_slices(slices: &[Vec<String>]) -> bool {
    slices.len() < 2
}

/// One review unit: a coherent by-module cluster of the changed set.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReviewUnitFact {
    /// The module directory the unit covers (root-relative, forward-slashed).
    /// The empty string is the repository-root group.
    pub module_dir: String,
    /// The changed files in this unit, path-sorted.
    pub files: Vec<String>,
}

/// Diff-aware deterministic deltas (6.A), framed new-vs-pre-existing against
/// the audit base snapshot. Each entry is a brief summary/verdict line.
///
/// `public_api` is batch-consolidated to ONE decision per change (rule R1):
/// the `added` list carries the introduced public-export keys as evidence, but a
/// reviewer reads "the public surface widened by N", never one decision per
/// symbol.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReviewDeltas {
    /// Cross-zone boundary edges introduced vs base (R2 first-edge-only: one per
    /// `<from_zone>-><to_zone>` pair, never per import). New-vs-pre-existing.
    pub boundary_introduced: Vec<String>,
    /// Circular dependencies introduced vs base (canonical file-set keys).
    pub cycle_introduced: Vec<String>,
    /// Exports-aware public-API surface delta: the public-export keys
    /// (`<rel_path>::<name>`) added vs base, resolved through `package.json`
    /// `exports` + re-export reachability. A symbol re-exported only through an
    /// internal barrel NOT in `exports` is absent here (zero delta); one
    /// reachable through an `exports` path is present (exactly one).
    pub public_api_added: Vec<String>,
    /// Exports-aware public-API exports that the base exposed and the head no
    /// longer exposes, sorted by key. Each entry names the files of other
    /// workspace packages that imported the export at the base. A removal
    /// breaks external consumers of a published package. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_api_removed: Vec<PublicApiRemoval>,
    /// Public exports whose TypeScript signature differs between the base and
    /// the head, as `<declaration path>::<exported name>` keys, sorted. The
    /// key of an export in the type namespace ends in `:type`, for example
    /// `src/a.ts::Handler:type`.
    /// A type-aware run compares the signatures of each published entry point
    /// that has a complete signature set on the head and on each base. The
    /// list holds the changed exports of these entry points.
    /// `public_api_signature_coverage` names the entry points that the run
    /// compared and the entry points that it skipped. Advisory: a change can
    /// widen or narrow the contract, so each one needs review. Added and
    /// removed exports are not listed here. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_api_changed: Vec<String>,
    /// The published entry points whose public signatures the run compared,
    /// skipped, or left out of scope. Present when a type-aware brief asked
    /// for signatures and at least one published entry point exists on the
    /// base and on the head. With this object and no skipped entry point, an
    /// absent `public_api_changed` means that no compared signature changed.
    /// Without this object, the run compared no signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_api_signature_coverage: Option<PublicApiSignatureCoverage>,
    /// Third-party dependencies a changed `package.json` declares that the base
    /// manifest did not, as `<manifest>::<name>` keys. Every dependency section
    /// participates. Always present, empty when no manifest changed.
    pub dependency_added: Vec<String>,
    /// Declared dependencies whose range moved across a major version (or a
    /// `0.x` minor) vs base, as `<manifest>::<name>@<from>-><to>` keys. Minor
    /// and patch moves are not candidates; a non-numeric range is skipped.
    /// Always present, empty when nothing crossed a major version.
    pub dependency_major_bumped: Vec<String>,
    /// Internal workspace dependencies a changed `package.json` declares that
    /// the base manifest did not (`workspace:` protocol or a discovered
    /// workspace package name), as `<manifest>::<name>` keys. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_dependency_added: Vec<String>,
    /// Newly added workspace packages whose `package.json` did not exist at
    /// base, as `<manifest>::<name>` keys. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_package_added: Vec<String>,
    /// Syntactic export contract changes for changed files against the base
    /// ref. Present on the review brief whenever the run compared changed
    /// files against a base ref. Empty lists with no `incomplete` entries mean
    /// every compared export kept its syntactic shape. Omitted off the brief
    /// path or when no base comparison ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_deltas: Option<ContractDeltas>,
}

impl ReviewDeltas {
    /// Whether `file` (root-relative) is named by an introduced delta: a new
    /// boundary edge, a new cycle, or an added, removed or changed public
    /// export.
    #[must_use]
    pub fn introduces_file(&self, file: &str) -> bool {
        self.boundary_introduced
            .iter()
            .chain(self.cycle_introduced.iter())
            .any(|entry| entry.contains(file))
            || self
                .public_api_added
                .iter()
                .chain(
                    self.public_api_removed
                        .iter()
                        .map(|removal| &removal.export),
                )
                .chain(self.public_api_changed.iter())
                .any(|key| key.split_once("::").is_some_and(|(path, _)| path == file))
    }
}

/// The published entry points of a signature comparison, as root-relative
/// paths with `/` separators.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PublicApiSignatureCoverage {
    /// The entry points with a complete signature set on the head and on each
    /// base, sorted. Always present, also when empty. One query holds at most
    /// 256 entry points.
    pub entry_points_compared: Vec<String>,
    /// The entry points on both sides that the run did not compare, sorted by
    /// `entry_point`. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_points_skipped: Vec<SkippedSignatureEntryPoint>,
    /// The `bin` scripts with a JavaScript extension that no TypeScript
    /// project owns, sorted. A command has no signature contract. Omitted
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_points_out_of_scope: Vec<String>,
}

/// One published entry point that a signature comparison skipped.
///
/// A reason is a gap reason code of the type-aware protocol, such as
/// `unknown-entry-point` or `blocking-diagnostics`. It can also be
/// `declaration-file`, `wildcard-subpath`, `evidence-limit`, or
/// `signatures-unavailable`. The set is open: a reader must accept a reason
/// that it does not know.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SkippedSignatureEntryPoint {
    /// The root-relative path of the entry point. For a wildcard subpath, the
    /// target with its `*`.
    pub entry_point: String,
    /// The reason of the base side. A reason of an inherited base also goes
    /// here. Omitted when the base side is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The reason of the head side. Omitted when the head side is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// The config path of the first owner project that is not ready, head
    /// before base. Omitted when no such project exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Whether the change touches the entry point: the entry point file, or a
    /// file that it reaches in the module graph, is a changed file. The human
    /// brief names only a touched entry point. Not serialized.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub touched: bool,
}

/// One public export that a change removed from a published package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PublicApiRemoval {
    /// The public-export key (`<rel_path>::<name>`) in the same form as
    /// `public_api_added`. A renamed entry carries its head path.
    pub export: String,
    /// Root-relative files of other workspace packages that imported the
    /// export at the base, sorted. Empty when no workspace file imported it;
    /// consumers outside the repository are not visible.
    pub consumers: Vec<String>,
}

/// Syntactic export contract changes for changed files against the base ref.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContractDeltas {
    /// Exports present on both base and head whose syntactic shape changed,
    /// sorted by file, line, and export name.
    pub changed: Vec<ChangedContract>,
    /// Exports present on head and absent on base, sorted by file, line, and
    /// export name.
    pub added: Vec<AddedContract>,
    /// Exports present on base and absent on head, sorted by file, line, and
    /// export name.
    pub removed: Vec<RemovedContract>,
    /// Exports whose shape could not be decided syntactically, sorted by file,
    /// line, and export name. Never silently reported as unchanged.
    pub incomplete: Vec<IncompleteContract>,
}

/// One exported symbol whose syntactic shape changed between base and head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChangedContract {
    /// Root-relative path of the changed file that declares the export.
    pub file: String,
    /// Exported symbol name, or `"default"` for a default export.
    pub export_name: String,
    /// 1-based line of the export declaration in head.
    pub line: u32,
    /// Normalized signature text at the base ref.
    pub old_signature: String,
    /// Normalized signature text at head.
    pub new_signature: String,
    /// Total number of non-diff consumer files resolved through re-exports.
    pub consumer_count: usize,
    /// Uncapped, sorted root-relative paths of non-diff consumer files.
    pub consumers: Vec<String>,
    /// Uncapped, sorted root-relative paths of consumer files that are also in
    /// the diff. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers_in_diff: Vec<String>,
}

/// One exported symbol added at head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AddedContract {
    /// Root-relative path of the changed file that declares the export.
    pub file: String,
    /// Exported symbol name, or `"default"` for a default export.
    pub export_name: String,
    /// 1-based line of the export declaration in head.
    pub line: u32,
    /// Normalized signature text at head.
    pub signature: String,
    /// Total number of non-diff consumer files resolved through re-exports.
    pub consumer_count: usize,
    /// Uncapped, sorted root-relative paths of non-diff consumer files.
    pub consumers: Vec<String>,
    /// Uncapped, sorted root-relative paths of consumer files that are also in
    /// the diff. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers_in_diff: Vec<String>,
}

/// One exported symbol present at base and removed at head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemovedContract {
    /// Root-relative path of the file at head, or base path if deleted.
    pub file: String,
    /// Exported symbol name, or `"default"` for a default export.
    pub export_name: String,
    /// 1-based line of the export declaration at base.
    pub line: u32,
    /// Normalized signature text at base.
    pub old_signature: String,
    /// Total number of non-diff consumer files still importing this export.
    pub consumer_count: usize,
    /// Uncapped, sorted root-relative paths of non-diff consumer files.
    pub consumers: Vec<String>,
    /// Uncapped, sorted root-relative paths of consumer files that are also in
    /// the diff. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers_in_diff: Vec<String>,
}

/// Why an export's shape could not be decided syntactically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ContractIncompleteReason {
    /// Function, arrow, or method lacks an explicit return type and its body changed.
    InferredReturnType,
    /// Exported value or class field lacks an explicit type and its initializer changed.
    InferredType,
    /// Signature text is unchanged, but a type it references changed in this diff.
    ReferencedTypeChanged,
    /// Export uses dynamic or CommonJS syntax that cannot be compared syntactically.
    UnsupportedSyntax,
    /// Base or head source could not be read or parsed cleanly.
    ParseError,
}

/// One exported symbol whose contract status could not be decided syntactically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IncompleteContract {
    /// Root-relative path of the changed file that declares the export.
    pub file: String,
    /// Exported symbol name, or `"default"` for a default export.
    pub export_name: String,
    /// 1-based line of the export declaration in head.
    pub line: u32,
    /// Normalized signature text at head, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// Why the shape could not be decided syntactically.
    pub reason: ContractIncompleteReason,
    /// Optional detail naming the referenced type or syntax construct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Total number of non-diff consumer files resolved through re-exports.
    pub consumer_count: usize,
    /// Uncapped, sorted root-relative paths of non-diff consumer files.
    pub consumers: Vec<String>,
    /// Uncapped, sorted root-relative paths of consumer files that are also in
    /// the diff. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers_in_diff: Vec<String>,
}

/// Advisory workspace changes of an audit: new workspace packages and new
/// internal workspace dependencies. Facts only: no entry is a finding, and
/// none changes the verdict or the exit code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceChangesReport {
    /// Workspace packages whose `package.json` did not exist at base, as
    /// `<manifest>::<name>` keys. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_package_added: Vec<String>,
    /// Internal workspace dependencies that a changed `package.json` declares
    /// and the base manifest did not (`workspace:` protocol or a discovered
    /// workspace package name), as `<manifest>::<name>` keys. Omitted when
    /// empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_dependency_added: Vec<String>,
}

impl WorkspaceChangesReport {
    /// Whether the change added no workspace package and no workspace
    /// dependency.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.workspace_package_added.is_empty() && self.workspace_dependency_added.is_empty()
    }
}

/// The full `fallow audit --brief --format json` envelope. Carries the
/// informational verdict, the triage and graph-facts orientation stages, plus
/// the reused "subtract" section (the same dead-code / duplication / complexity
/// payload `fallow audit --format json` emits).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow audit --brief --format json")
)]
pub struct ReviewBriefOutput<Focus, Weakening, Routing, Decisions> {
    /// Independently-versioned brief schema version.
    pub schema_version: ReviewBriefSchemaVersion,
    /// Fallow CLI version that produced this output.
    pub version: String,
    /// Command discriminator singleton: always `"audit-brief"`.
    pub command: String,
    /// Stage 0: change-size triage (file/hunk/line counts, risk class, effort).
    pub triage: DiffTriage,
    /// Stage 1: graph orientation facts.
    pub graph_facts: GraphFacts,
    /// Stage 2: the partition + order (by-module units + dependency-sensible
    /// review order). The backbone the directed-review loop hands the agent.
    pub partition: PartitionFacts,
    /// Stage 3: the impact closure (affected-not-shown + coordination gap).
    pub impact_closure: ImpactClosureFacts,
    /// Stage 4: the weighted focus map. A composite attention score per
    /// changed-file unit (fan-in/out + security taint + risk zone + change shape),
    /// with `review-here` / `not-prioritized` labels (never `skip` in free mode),
    /// a per-unit confidence flag, and the full `deprioritized` escape-hatch list
    /// so every de-prioritized piece is reachable. Stage 4 sits under the decision
    /// surface as drill-down.
    pub focus: Focus,
    /// 6.A: diff-aware deterministic deltas (boundary/cycle introduced +
    /// exports-aware public-API surface delta), new-vs-pre-existing.
    pub deltas: ReviewDeltas,
    /// 6.F, headline: reviewer-private weakening signals (tests
    /// removed/skipped, thresholds lowered, suppressions added, security steps
    /// removed). Advisory, never gates, never auto-posted.
    pub weakening: Vec<Weakening>,
    /// 6.D: ownership-aware reviewer routing (per-file expert + bus-factor).
    pub routing: Routing,
    /// How far the change reaches across CODEOWNERS owner groups, computed
    /// from the CODEOWNERS file alone. Absent when no CODEOWNERS file is
    /// found or the file cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership: Option<crate::OwnershipFacts>,
    /// 6.G, the apex: the decision surface. The ranked, capped,
    /// signal_id-anchored set of consequential structural decisions, each framed
    /// as a judgment question with its routed expert. This is the only thing the
    /// brief visibly leads with; the stages above are its drill-down derivation.
    pub decisions: Decisions,
    /// Branching conservation across the changeset: total branching against
    /// the number of functions now holding it. Absent when no base comparison
    /// ran, which keeps the wire shape byte-identical for a consumer that
    /// never had a base snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branching: Option<crate::BranchingReport>,
    /// Facts about each complexity finding that the change cleared: the
    /// cognitive total of the function with its single-use helpers read
    /// inline, on base and on head, and the data coupling of each new helper.
    /// Facts only: no entry is a finding, and none changes the verdict or the
    /// exit code. Absent when no base comparison ran or the change cleared no
    /// complexity finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_complexity: Option<crate::ClearedComplexityReport>,
    /// How tests reach the value exports that the diff changes. Advisory,
    /// never gates. Absent when the diff changes no value export or no diff
    /// is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_reach: Option<crate::TestReachFacts>,
    /// Changes of the eager closure of each entry that `--critical-entry`
    /// selects. Advisory, never gates. Absent without the flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub critical_entries: Option<crate::CriticalEntriesReport>,
}

/// The standard audit brief payload shape used by the CLI, schema emitter,
/// API, and agent-facing review surfaces.
pub type StandardReviewBriefOutput = ReviewBriefOutput<
    crate::audit_focus::FocusMap,
    crate::audit_weakening::WeakeningSignal,
    crate::audit_routing::RoutingFacts,
    crate::audit_decision_surface::DecisionSurface,
>;

/// Informational audit metadata carried by the review brief wire envelope.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReviewBriefHeader<Verdict, Summary, Attribution> {
    /// Fallow CLI version that produced this output.
    pub version: ToolVersion,
    /// Audit verdict, informational only on the brief path.
    pub verdict: Verdict,
    /// Number of changed files in the audit scope. When it is 0, the audit
    /// runs no analysis and the output omits `dead_code`,
    /// `architecture`, `duplication` and `health`.
    pub changed_files_count: u32,
    /// Base ref used to determine the changeset.
    pub base_ref: String,
    /// Human-readable description of the resolved base, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_description: Option<String>,
    /// Head commit SHA, when the audit ran against a committed head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Analysis duration in milliseconds.
    pub elapsed_ms: ElapsedMs,
    /// Whether base-snapshot analysis was skipped for this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_snapshot_skipped: Option<bool>,
    /// Per-category audit summary.
    pub summary: Summary,
    /// Introduced-versus-inherited finding attribution.
    pub attribution: Attribution,
}

/// Complete `fallow audit --brief --format json` wire envelope.
///
/// This is distinct from [`ReviewBriefOutput`], which is the reusable review
/// digest embedded in walkthrough output. The wire envelope also carries audit
/// metadata, optional telemetry, and the subtract-style analysis subreports.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow audit --brief --format json")
)]
pub struct ReviewBriefWireOutput<
    Focus,
    Weakening,
    Routing,
    Decisions,
    Verdict,
    Summary,
    Attribution,
    DeadCode,
    Duplication,
    Complexity,
> {
    /// Independently-versioned brief schema version.
    pub schema_version: ReviewBriefSchemaVersion,
    /// Fallow CLI version that produced this output.
    pub version: ToolVersion,
    /// Command discriminator singleton: always `"audit-brief"`.
    pub command: String,
    /// Audit verdict, informational only on the brief path.
    pub verdict: Verdict,
    /// Number of changed files in the audit scope. When it is 0, the audit
    /// runs no analysis and the output omits `dead_code`,
    /// `architecture`, `duplication` and `health`.
    pub changed_files_count: u32,
    /// Base ref used to determine the changeset.
    pub base_ref: String,
    /// Human-readable description of the resolved base, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_description: Option<String>,
    /// Head commit SHA, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Analysis duration in milliseconds.
    pub elapsed_ms: ElapsedMs,
    /// Whether base-snapshot analysis was skipped for this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_snapshot_skipped: Option<bool>,
    /// Per-category audit summary.
    pub summary: Summary,
    /// Introduced-versus-inherited finding attribution.
    pub attribution: Attribution,
    /// Optional metric definitions and local telemetry correlation metadata.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
    /// Ranked, capped review decisions.
    pub decisions: Decisions,
    /// Diff-size triage facts.
    pub triage: DiffTriage,
    /// Graph-derived orientation facts.
    pub graph_facts: GraphFacts,
    /// Changed-file partition and review order.
    pub partition: PartitionFacts,
    /// Transitive impact closure outside the diff.
    pub impact_closure: ImpactClosureFacts,
    /// Weighted focus map for changed-file units.
    pub focus: Focus,
    /// Deterministic introduced deltas against the base snapshot.
    pub deltas: ReviewDeltas,
    /// Reviewer-private weakening signals.
    pub weakening: Vec<Weakening>,
    /// Ownership-aware reviewer routing.
    pub routing: Routing,
    /// Owner-group reach from the CODEOWNERS file. Absent when no CODEOWNERS
    /// file is found or the file cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership: Option<crate::OwnershipFacts>,
    /// Dead-code findings scoped to the audit changeset. Absent when
    /// `changed_files_count` is 0, because the audit then runs no analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<DeadCode>,
    /// Duplication findings scoped to the audit changeset. Absent when
    /// `changed_files_count` is 0, because the audit then runs no analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication: Option<Duplication>,
    /// Complexity findings scoped to the audit changeset. Absent when
    /// `changed_files_count` is 0, because the audit then runs no analysis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complexity: Option<Complexity>,
    /// Diff-risk findings scoped to the audit changeset (for example
    /// `added-dependency`). Absent when the changeset has no diff-risk findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_risk: Option<crate::DiffRiskReport>,
    /// Branching conservation across the changeset. Absent when no base
    /// comparison ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branching: Option<crate::BranchingReport>,
    /// Facts about each complexity finding that the change cleared: the
    /// cognitive total of the function with its single-use helpers read
    /// inline, on base and on head, and the data coupling of each new helper.
    /// Facts only: no entry is a finding, and none changes the verdict or the
    /// exit code. Absent when no base comparison ran or the change cleared no
    /// complexity finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_complexity: Option<crate::ClearedComplexityReport>,
    /// How tests reach the value exports that the diff changes. Advisory,
    /// never gates. Absent when the diff changes no value export or no diff
    /// is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_reach: Option<crate::TestReachFacts>,
    /// Changes of the eager closure of each entry that `--critical-entry`
    /// selects. Advisory, never gates. Absent without the flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub critical_entries: Option<crate::CriticalEntriesReport>,
}

/// CLI-built audit subreports that are embedded in the audit brief envelope.
///
/// The brief envelope and field ordering belong to `fallow-output`; the
/// underlying subreport payloads are still supplied by the CLI until their
/// builders are fully command-neutral.
#[derive(Debug, Clone, Default)]
pub struct ReviewBriefSubtractSections<DeadCode = Value, Duplication = Value, Complexity = Value> {
    /// Dead-code subreport, when the CLI produced one for this changeset.
    pub dead_code: Option<DeadCode>,
    /// Duplication subreport, when the CLI produced one for this changeset.
    pub duplication: Option<Duplication>,
    /// Complexity subreport, when the CLI produced one for this changeset.
    pub complexity: Option<Complexity>,
    /// Diff-risk subreport, when the changeset produced diff-risk findings.
    pub diff_risk: Option<crate::DiffRiskReport>,
}

/// Build the complete `fallow audit --brief --format json` value.
///
/// `header` carries informational audit scope fields such as verdict, base ref,
/// summary, and attribution. The independent brief schema and command always
/// come from the typed brief payload.
pub fn build_review_brief_json_output<
    Focus,
    Weakening,
    Routing,
    Decisions,
    Verdict,
    Summary,
    Attribution,
    DeadCode,
    Duplication,
    Complexity,
>(
    brief: ReviewBriefOutput<Focus, Weakening, Routing, Decisions>,
    header: ReviewBriefHeader<Verdict, Summary, Attribution>,
    subtract: ReviewBriefSubtractSections<DeadCode, Duplication, Complexity>,
) -> Result<Value, serde_json::Error>
where
    Focus: Serialize,
    Weakening: Serialize,
    Routing: Serialize,
    Decisions: Serialize,
    Verdict: Serialize,
    Summary: Serialize,
    Attribution: Serialize,
    DeadCode: Serialize,
    Duplication: Serialize,
    Complexity: Serialize,
{
    serde_json::to_value(ReviewBriefWireOutput {
        schema_version: brief.schema_version,
        version: header.version,
        command: brief.command,
        verdict: header.verdict,
        changed_files_count: header.changed_files_count,
        base_ref: header.base_ref,
        base_description: header.base_description,
        head_sha: header.head_sha,
        elapsed_ms: header.elapsed_ms,
        base_snapshot_skipped: header.base_snapshot_skipped,
        summary: header.summary,
        attribution: header.attribution,
        meta: None,
        decisions: brief.decisions,
        triage: brief.triage,
        graph_facts: brief.graph_facts,
        partition: brief.partition,
        impact_closure: brief.impact_closure,
        focus: brief.focus,
        deltas: brief.deltas,
        weakening: brief.weakening,
        routing: brief.routing,
        ownership: brief.ownership,
        dead_code: subtract.dead_code,
        duplication: subtract.duplication,
        complexity: subtract.complexity,
        diff_risk: subtract.diff_risk,
        branching: brief.branching,
        cleared_complexity: brief.cleared_complexity,
        test_reach: brief.test_reach,
        critical_entries: brief.critical_entries,
    })
}

/// The review documents carry no `_meta.type_aware` evidence, so the root
/// status comes from the metadata of the pass that the run executed.
fn serialize_agent_contract_json_output<T: Serialize>(
    output: T,
    kind: &'static str,
    type_aware: Option<&TypeAwareMeta>,
    analysis_run_id: Option<&str>,
) -> Result<Value, serde_json::Error> {
    let mut value = render_model(output, kind)?;
    if let Value::Object(root) = &mut value {
        root.insert(
            "type_aware".to_owned(),
            crate::wire_stream::type_aware_status(type_aware),
        );
    }
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

/// Serialize the `fallow audit --brief --format json` envelope.
///
/// # Errors
///
/// Returns a serde error when the brief output cannot be converted to JSON.
pub fn serialize_review_brief_json_output<T: Serialize>(
    output: T,
    type_aware: Option<&TypeAwareMeta>,
    analysis_run_id: Option<&str>,
) -> Result<Value, serde_json::Error> {
    let mut value =
        serialize_agent_contract_json_output(output, "audit-brief", type_aware, analysis_run_id)?;
    if let (Some(meta), Some(root)) = (type_aware, value.as_object_mut()) {
        let meta_entry = root
            .entry("_meta".to_owned())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(meta_obj) = meta_entry.as_object_mut() {
            meta_obj.insert("type_aware".to_owned(), serde_json::to_value(meta)?);
        }
    }
    Ok(value)
}

/// Serialize the standalone decision-surface envelope.
///
/// # Errors
///
/// Returns a serde error when the decision-surface output cannot be converted
/// to JSON.
pub fn serialize_decision_surface_json_output<T: Serialize>(
    output: T,
    type_aware: Option<&TypeAwareMeta>,
    analysis_run_id: Option<&str>,
) -> Result<Value, serde_json::Error> {
    serialize_agent_contract_json_output(output, "decision-surface", type_aware, analysis_run_id)
}

/// Serialize the review walkthrough guide envelope.
///
/// # Errors
///
/// Returns a serde error when the walkthrough guide cannot be converted to
/// JSON.
pub fn serialize_walkthrough_guide_json_output<T: Serialize>(
    output: T,
    type_aware: Option<&TypeAwareMeta>,
    analysis_run_id: Option<&str>,
) -> Result<Value, serde_json::Error> {
    serialize_agent_contract_json_output(
        output,
        "review-walkthrough-guide",
        type_aware,
        analysis_run_id,
    )
}

/// Serialize the review walkthrough validation envelope.
///
/// # Errors
///
/// Returns a serde error when the walkthrough validation cannot be converted
/// to JSON.
pub fn serialize_walkthrough_validation_json_output<T: Serialize>(
    output: T,
    type_aware: Option<&TypeAwareMeta>,
    analysis_run_id: Option<&str>,
) -> Result<Value, serde_json::Error> {
    serialize_agent_contract_json_output(
        output,
        "review-walkthrough-validation",
        type_aware,
        analysis_run_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Serialize a minimal brief through the real wire mapping.
    fn brief_wire_value(branching: Option<crate::BranchingReport>) -> Value {
        let brief = ReviewBriefOutput {
            branching,
            cleared_complexity: None,
            test_reach: None,
            critical_entries: None,
            schema_version: ReviewBriefSchemaVersion::default(),
            version: "1.2.3".to_string(),
            command: "audit-brief".to_string(),
            triage: DiffTriage {
                files: 1,
                hunks: None,
                net_lines: None,
                risk_class: RiskClass::Low,
                review_effort: ReviewEffort::Glance,
            },
            graph_facts: GraphFacts {
                exports_added: 0,
                exports_removed: 0,
                api_width_delta: 0,
                boundaries_touched: Vec::new(),
            },
            partition: PartitionFacts::default(),
            impact_closure: ImpactClosureFacts::default(),
            focus: json!({"units": []}),
            deltas: ReviewDeltas::default(),
            weakening: Vec::<Value>::new(),
            routing: json!({"units": []}),
            ownership: None,
            decisions: json!({"decisions": []}),
        };
        let header = ReviewBriefHeader {
            version: ToolVersion("1.2.3".to_string()),
            verdict: json!("fail"),
            changed_files_count: 1,
            base_ref: "main".to_string(),
            base_description: Some("merge base".to_string()),
            head_sha: Some("abc123".to_string()),
            elapsed_ms: ElapsedMs(12),
            base_snapshot_skipped: Some(false),
            summary: json!({"dead_code_findings": 0}),
            attribution: json!({"gate": "new_only"}),
        };

        build_review_brief_json_output(
            brief,
            header,
            ReviewBriefSubtractSections::<Value, Value, Value> {
                dead_code: Some(json!({"findings": []})),
                duplication: None,
                complexity: None,
                diff_risk: None,
            },
        )
        .expect("brief output should serialize")
    }

    #[test]
    fn introduces_file_matches_a_public_api_key_by_exact_path() {
        let deltas = ReviewDeltas {
            public_api_removed: vec![PublicApiRemoval {
                export: "packages/lib/index.ts::x".to_string(),
                consumers: Vec::new(),
            }],
            ..ReviewDeltas::default()
        };
        assert!(deltas.introduces_file("packages/lib/index.ts"));
        assert!(!deltas.introduces_file("index.ts"));
    }
    #[test]
    fn review_brief_json_output_assembles_typed_wire_contract() {
        let value = brief_wire_value(None);

        assert_eq!(value["schema_version"], REVIEW_BRIEF_SCHEMA_VERSION);
        assert_eq!(value["command"], "audit-brief");
        assert_eq!(value["verdict"], "fail");
        assert_eq!(value["base_ref"], "main");
        assert_eq!(value["summary"]["dead_code_findings"], 0);
        assert_eq!(value["attribution"]["gate"], "new_only");
        assert_eq!(value["dead_code"]["findings"], json!([]));
        assert!(
            value.get("branching").is_none(),
            "absent when no base comparison ran, so the wire shape is unchanged              for a consumer that never had a base snapshot"
        );
    }

    #[test]
    fn review_brief_json_output_carries_the_branching_block() {
        // Widening `ReviewBriefOutput` alone would land the block in the
        // walkthrough digest and leave it out of the brief JSON, because the
        // wire struct is mapped field by field.
        let base: crate::BranchingSnapshot = std::iter::once((
            "src/a.ts".to_string(),
            fallow_types::extract::FileBranching {
                branch_points: 12,
                functions: 1,
                peak_cyclomatic: 13,
                cognitive: 12,
                cognitive_nesting_weight: 6,
                has_module_unit: false,
                has_synthetic_units: false,
            },
        ))
        .collect();
        let head: crate::BranchingSnapshot = std::iter::once((
            "src/a.ts".to_string(),
            fallow_types::extract::FileBranching {
                branch_points: 12,
                functions: 5,
                peak_cyclomatic: 4,
                cognitive: 6,
                cognitive_nesting_weight: 0,
                has_module_unit: false,
                has_synthetic_units: false,
            },
        ))
        .collect();
        let report = crate::BranchingReport::compare(
            &base,
            &head,
            crate::DEFAULT_BRANCHING_TOLERANCE,
            &|_| false,
        );

        let value = brief_wire_value(Some(report));

        assert_eq!(
            value["branching"]["split_in_place"][0]["path"], "src/a.ts",
            "the local claim reaches the wire, not only the digest"
        );
        assert_eq!(
            value["branching"]["split_in_place"][0]["functions_after"],
            5
        );
        assert!(
            !value["branching"]
                .as_object()
                .expect("branching is an object")
                .contains_key("verdict"),
            "there is no changeset-level verdict to publish"
        );
        assert_eq!(value["branching"]["branch_points"]["delta"], 0);
        assert_eq!(value["branching"]["functions"]["delta"], 4);
        assert_eq!(value["branching"]["peak_unit_cyclomatic"]["delta"], -9);
        assert_eq!(
            value["branching"]["cognitive"]["attributed_to"],
            "nesting-reset"
        );
        assert_eq!(value["branching"]["tolerance"], 2);
        assert_eq!(value["branching"]["by_file"][0]["path"], "src/a.ts");
    }

    #[test]
    fn review_brief_serializer_owns_root_contract() {
        let value = serialize_review_brief_json_output(
            json!({"command": "audit-brief"}),
            Some(&TypeAwareMeta {
                backend_version: Some("7.0.2".to_owned()),
                ..TypeAwareMeta::default()
            }),
            Some("run-brief"),
        )
        .expect("brief output should serialize");

        assert_eq!(value["kind"], "audit-brief");
        assert_eq!(value["_meta"]["telemetry"]["analysis_run_id"], "run-brief");
        assert_eq!(
            crate::wire::into_report(value)["type_aware"],
            json!({"enabled": true, "version": "7.0.2"})
        );
    }

    #[test]
    fn decision_surface_serializer_owns_root_contract() {
        let value = serialize_decision_surface_json_output(
            json!({"decisions": []}),
            None,
            Some("run-decision"),
        )
        .expect("decision surface should serialize");

        assert_eq!(value["kind"], "decision-surface");
        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"],
            "run-decision"
        );
    }

    /// `<dirs>` directories holding `<per_dir>` files each, path-sorted the way
    /// the engine closure hands them over.
    fn affected(dirs: usize, per_dir: usize) -> Vec<String> {
        let mut paths: Vec<String> = (0..dirs)
            .flat_map(|d| (0..per_dir).map(move |f| format!("src/zone{d:03}/file{f:03}.ts")))
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn a_closure_within_the_caps_is_reported_whole() {
        let paths = affected(2, 3);
        let facts = ImpactClosureFacts::new(&paths, Vec::new());

        assert_eq!(facts.affected_count, 6);
        assert_eq!(facts.affected_not_shown, paths);
        assert_eq!(facts.affected_by_dir_omitted, 0);
        assert_eq!(
            facts
                .affected_by_dir
                .iter()
                .map(|row| (row.dir.as_str(), row.count))
                .collect::<Vec<_>>(),
            vec![("src/zone000", 3), ("src/zone001", 3)]
        );
    }

    #[test]
    fn the_count_survives_capping_the_sample() {
        let paths = affected(4, 40);
        let facts = ImpactClosureFacts::new(&paths, Vec::new());

        assert_eq!(
            facts.affected_count, 160,
            "the magnitude is computed before the sample is capped"
        );
        assert_eq!(facts.affected_not_shown.len(), AFFECTED_SAMPLE_CAP);
        assert_eq!(
            facts
                .affected_by_dir
                .iter()
                .map(|row| row.count)
                .sum::<usize>(),
            facts.affected_count,
            "an uncapped rollup accounts for every affected file"
        );
    }

    #[test]
    fn the_rollup_carries_weight_the_sample_cannot() {
        // A prefix sample lands entirely in the directory that sorts first, so
        // the rollup is the only thing that can say where the reach actually is.
        let mut paths = affected(1, 12);
        paths.extend((0..90).map(|f| format!("src/zzz_heavy/file{f:03}.ts")));
        paths.sort();
        let facts = ImpactClosureFacts::new(&paths, Vec::new());

        assert!(
            facts
                .affected_not_shown
                .iter()
                .all(|path| path.starts_with("src/zone000/")),
            "the fixture must produce a one-directory sample: {:?}",
            facts.affected_not_shown
        );
        let heaviest = facts.affected_by_dir.first().expect("a rollup row");
        assert_eq!(
            (heaviest.dir.as_str(), heaviest.count),
            ("src/zzz_heavy", 90)
        );
    }

    #[test]
    fn co_change_gaps_beyond_the_cap_are_counted() {
        let gaps: Vec<CoChangeGapFact> = (0..CO_CHANGE_GAP_CAP + 3)
            .map(|index| CoChangeGapFact {
                changed_file: format!("src/changed{index}.ts"),
                partner_file: format!("src/partner{index}.ts"),
                shared_revisions: 5,
                degree: 0.5,
                note: String::new(),
            })
            .collect();
        let mut facts = ImpactClosureFacts::new(&[], Vec::new());
        facts.set_co_change_gaps(&gaps);

        assert_eq!(facts.co_change_gap.len(), CO_CHANGE_GAP_CAP);
        assert_eq!(facts.co_change_gap_count, CO_CHANGE_GAP_CAP + 3);
        assert_eq!(facts.co_change_gap[0].changed_file, "src/changed0.ts");

        let mut empty = ImpactClosureFacts::new(&[], Vec::new());
        empty.set_co_change_gaps(&[]);
        let json = serde_json::to_value(&empty).expect("facts serialize");
        assert!(json.get("co_change_gap").is_none());
        assert!(json.get("co_change_gap_count").is_none());
    }

    #[test]
    fn rollup_rows_beyond_the_cap_are_counted_not_dropped_silently() {
        let paths = affected(AFFECTED_DIR_CAP + 7, 1);
        let facts = ImpactClosureFacts::new(&paths, Vec::new());

        assert_eq!(facts.affected_by_dir.len(), AFFECTED_DIR_CAP);
        assert_eq!(facts.affected_by_dir_omitted, 7);
        assert_eq!(facts.affected_count, AFFECTED_DIR_CAP + 7);
    }

    #[test]
    fn equal_weight_directories_are_ordered_by_path() {
        let facts = ImpactClosureFacts::new(&affected(3, 2), Vec::new());
        let dirs: Vec<&str> = facts
            .affected_by_dir
            .iter()
            .map(|row| row.dir.as_str())
            .collect();
        assert_eq!(
            dirs,
            vec!["src/zone000", "src/zone001", "src/zone002"],
            "the path is the tie-break, so the order is total across runs"
        );
    }

    #[test]
    fn the_coordination_gap_is_never_capped() {
        // The human brief routes a reader to `--format json` for the gaps and
        // their symbols. That promise holds only while this constructor stores
        // both whole, alongside two fields it does deliberately cap.
        let symbols: Vec<String> = (0..40).map(|i| format!("symbol{i:02}")).collect();
        let gaps: Vec<CoordinationGapFact> = (0..60)
            .map(|i| CoordinationGapFact {
                changed_file: "src/core.ts".to_string(),
                consumer_file: format!("src/consumer{i:02}.ts"),
                consumed_symbols: symbols.clone(),
                note: String::new(),
            })
            .collect();
        let facts = ImpactClosureFacts::new(&affected(40, 3), gaps);

        assert_eq!(facts.coordination_gap.len(), 60);
        assert!(
            facts
                .coordination_gap
                .iter()
                .all(|gap| gap.consumed_symbols.len() == 40),
            "every consumed symbol survives, or the brief's json route is a lie"
        );
        assert!(
            facts.affected_not_shown.len() < facts.affected_count
                && facts.affected_by_dir_omitted > 0,
            "the fixture must show the sibling fields really are capped"
        );
    }

    #[test]
    fn root_level_files_roll_up_under_the_empty_directory() {
        let facts =
            ImpactClosureFacts::new(&["play.ts".to_string(), "setup.ts".to_string()], Vec::new());
        assert_eq!(facts.affected_by_dir.len(), 1);
        assert_eq!(facts.affected_by_dir[0].dir, "");
        assert_eq!(facts.affected_by_dir[0].count, 2);
    }
}
