//! Shared duplicate-code output contracts.

use crate::sort_rows;
use std::cmp::{Ordering, Reverse};
use std::collections::hash_map::Entry;
use std::path::{Component, Path, PathBuf};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::serde_path;

/// Pre-extension end location recorded when a clone's displayed range includes
/// the closing `}` line of an enclosed function.
///
/// Clone fingerprints and legacy v3 range keys use the pre-extension token
/// range so saved baselines, `ignoredClones`, and `migrate v4` recovery stay
/// stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloneTokenEnd {
    /// 1-based end line of the matched token span before closing-brace extension.
    pub end_line: usize,
    /// Byte length of the pre-extension prefix inside [`CloneInstance::fragment`].
    pub fragment_len: usize,
}

/// A single instance of duplicated code at a specific location.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneInstance {
    /// Path to the file containing this clone instance.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// 1-based start line of the clone.
    pub start_line: usize,
    /// 1-based end line of the clone.
    pub end_line: usize,
    /// 0-based byte column offset of the start.
    pub start_col: usize,
    /// 0-based byte column offset of the end.
    pub end_col: usize,
    /// The actual source code fragment.
    ///
    /// Omitted from JSON when the caller asked for a location-only payload
    /// (`fallow duplication --no-fragments`, and the default of the MCP tool
    /// `analyze` with kind `duplication`). The five location fields above
    /// address the same text, so a consumer that wants the source reads it
    /// from the file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fragment: String,
    /// Whether the file path is a symlink, or lies under a symlinked
    /// directory, inside the project root. Omitted when `false`.
    ///
    /// A clone with a symlinked instance can be the same file under two
    /// paths, not copied code. `duplication.ignoreSymlinks` (or
    /// `fallow duplication --ignore-symlinks`) removes these instances.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_symlink: bool,
    /// Set only by `fallow audit` with a base, on each instance of a clone
    /// group whose key the base does not have: whether the change added a
    /// line inside the instance. A consumer anchors an introduced clone group
    /// on an instance with `true`, the new copy. An old copy that the change
    /// edited is also `true`. Omitted everywhere else, and when the path of
    /// the instance does not map into the diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<bool>,
    /// Pre-extension end of the matched token span when the displayed range
    /// was extended to include a function's closing `}` line.
    #[serde(skip)]
    pub token_end: Option<CloneTokenEnd>,
}

impl CloneInstance {
    /// Source slice of the matched token range before closing-brace extension.
    #[must_use]
    pub fn identity_fragment(&self) -> &str {
        self.token_end
            .and_then(|end| self.fragment.get(..end.fragment_len))
            .unwrap_or(&self.fragment)
    }

    /// 1-based end line of the matched token range before closing-brace extension.
    #[must_use]
    pub fn identity_end_line(&self) -> usize {
        self.token_end.map_or(self.end_line, |end| end.end_line)
    }
}

/// A group of code clones -- the same (or normalized-equivalent) code appearing
/// in multiple places.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneGroup {
    /// The highest severity of the instance files. The finding wrapper writes
    /// this field to JSON so audit can supply its own verdict severity.
    #[serde(default, skip_serializing)]
    pub effective_severity: Option<crate::output_dead_code::EffectiveSeverity>,
    /// All instances where this duplicated code appears.
    pub instances: Vec<CloneInstance>,
    /// Number of tokens in the duplicated block.
    pub token_count: usize,
    /// Number of lines in the duplicated block.
    pub line_count: usize,
    /// Lowest all-pairs similarity for a near-miss clone group. Exact clone
    /// groups omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub similarity: Option<f64>,
    /// Whether the instances of this clone group have drifted from one another
    /// (differing identifiers, literals, type annotations, or edits) rather
    /// than being token-identical copies. Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drifted: bool,
    /// Normalized divergence score in `(0.0, 1.0]` for drifted clone groups:
    /// higher values indicate greater divergence between copies. Omitted when
    /// not drifted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub drift_score: Option<f64>,
    /// Where the instances of the group are: `source` when no instance is in
    /// a test file, `test` when every instance is in a test file, and `mixed`
    /// when the group has instances of both kinds.
    #[serde(default)]
    pub location: CloneLocation,
    /// The report handle (`dup:...`) that detection gave to this group. Groups
    /// that share a content hash get a suffix. The suffix must not depend on
    /// `ignoredClones` or on a later scope, so the handle is set before them.
    /// Also populated from a saved JSON report's `fingerprint` field during
    /// replay so saved and direct rendering emit identical handles. `None` for
    /// a group that detection did not build.
    #[serde(default, rename = "fingerprint", skip_serializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub handle: Option<String>,
}

/// Where the instances of a clone group are.
///
/// A test file is a file that a built-in test pattern (`**/*.test.*`,
/// `**/*.spec.*`, `**/__tests__/**`, `**/test/**` and others) or a
/// `duplication.tests.patterns` glob matches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CloneLocation {
    /// No instance is in a test file.
    #[default]
    Source,
    /// Every instance is in a test file.
    Test,
    /// The group has instances in test files and in other files.
    Mixed,
}

impl CloneLocation {
    /// The location of a group whose instances have these test-file states.
    #[must_use]
    pub fn from_test_states(mut is_test: impl Iterator<Item = bool>) -> Self {
        let Some(first) = is_test.next() else {
            return Self::Source;
        };
        if is_test.any(|state| state != first) {
            Self::Mixed
        } else if first {
            Self::Test
        } else {
            Self::Source
        }
    }

    /// The JSON name of the location.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Test => "test",
            Self::Mixed => "mixed",
        }
    }
}

/// Whether a clone group is exact or a near-miss match.
///
/// This is derived from the serialized clone-group fields and does not add a
/// separate discriminator to the output contract.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum CloneGroupKind {
    /// An exact or normalization-equivalent clone group.
    Exact,
    /// A near-miss group and its lowest all-pairs similarity.
    Near {
        /// Lowest all-pairs similarity for the group.
        similarity: f64,
    },
}

impl CloneGroup {
    /// Return the semantic kind represented by this clone group.
    #[must_use]
    pub fn kind(&self) -> CloneGroupKind {
        self.similarity
            .map_or(CloneGroupKind::Exact, |similarity| CloneGroupKind::Near {
                similarity,
            })
    }

    /// Maximum directory-tree or same-file line distance between instances.
    #[must_use]
    pub fn spread(&self) -> usize {
        clone_group_spread(&self.instances)
    }

    /// Drop the verbatim source text from every instance in this group.
    pub fn strip_fragments(&mut self) {
        for instance in &mut self.instances {
            instance.fragment.clear();
        }
    }
}

const SAME_FILE_SPREAD_STEP: usize = 250;
const MAX_RANKED_SPREAD: usize = 8;
const SPREAD_RANK_WEIGHTS: [u64; MAX_RANKED_SPREAD + 1] = [
    1_000_000_000,
    1_047_319_732,
    1_075_000_000,
    1_094_639_463,
    1_109_873_014,
    1_122_319_732,
    1_132_843_281,
    1_141_959_195,
    1_150_000_000,
];

/// Compute the maximum distance between clone instances.
///
/// Instances in different files use lexical parent-directory distance.
/// Instances in the same file use the non-overlapping line gap, rounded up in
/// 250-line steps. The returned value is not capped; only ranking caps spread.
#[must_use]
pub fn clone_group_spread(instances: &[CloneInstance]) -> usize {
    clone_location_spread(instances.iter().map(|instance| {
        (
            instance.file.as_path(),
            instance.start_line,
            instance.end_line,
        )
    }))
}

/// Compute clone spread from borrowed file and line locations.
///
/// This is equivalent to [`clone_group_spread`] without requiring callers
/// that wrap clone instances to clone their source fragments.
#[must_use]
pub fn clone_location_spread<'a>(
    locations: impl IntoIterator<Item = (&'a Path, usize, usize)>,
) -> usize {
    let mut locations = locations.into_iter();
    let mut small = SmallFileSet::default();
    let mut location_count = 0;
    while let Some((file, start_line, end_line)) = locations.next() {
        location_count += 1;
        if small.include(file, start_line, end_line) {
            continue;
        }
        let new_file = FileLines::new(file, start_line, end_line);
        if !small.push(new_file) {
            return large_location_spread(&small, new_file, locations);
        }
    }

    if location_count < 2 {
        return 0;
    }
    small.spread()
}

/// The number of files that [`clone_location_spread`] keeps on the stack.
/// Most clone groups span two or three files.
const SMALL_FILE_SET_LIMIT: usize = 8;

/// The line range of the locations in one file.
#[derive(Clone, Copy)]
struct FileLines<'a> {
    file: &'a Path,
    min_end: usize,
    max_start: usize,
    occurrences: usize,
}

impl<'a> FileLines<'a> {
    const fn new(file: &'a Path, start_line: usize, end_line: usize) -> Self {
        Self {
            file,
            min_end: end_line,
            max_start: start_line,
            occurrences: 1,
        }
    }

    fn include(&mut self, start_line: usize, end_line: usize) {
        self.min_end = self.min_end.min(end_line);
        self.max_start = self.max_start.max(start_line);
        self.occurrences += 1;
    }

    fn same_file_spread(&self) -> usize {
        self.max_start
            .saturating_sub(self.min_end)
            .saturating_sub(1)
            .div_ceil(SAME_FILE_SPREAD_STEP)
    }
}

/// The files of a small clone group, without a heap allocation.
#[derive(Default)]
struct SmallFileSet<'a> {
    files: [Option<FileLines<'a>>; SMALL_FILE_SET_LIMIT],
    len: usize,
}

impl<'a> SmallFileSet<'a> {
    fn iter(&self) -> impl Iterator<Item = &FileLines<'a>> {
        self.files[..self.len].iter().flatten()
    }

    /// Add a location to its file. Returns `false` when the file is new.
    fn include(&mut self, file: &Path, start_line: usize, end_line: usize) -> bool {
        let Some(lines) = self.files[..self.len]
            .iter_mut()
            .flatten()
            .find(|lines| lines.file == file)
        else {
            return false;
        };
        lines.include(start_line, end_line);
        true
    }

    /// Add a new file. Returns `false` when the set is full.
    fn push(&mut self, lines: FileLines<'a>) -> bool {
        let Some(slot) = self.files.get_mut(self.len) else {
            return false;
        };
        *slot = Some(lines);
        self.len += 1;
        true
    }

    /// The spread of the set: the largest same-file spread or the largest
    /// directory distance between two files. With few files, the pairwise
    /// maximum is the tree diameter.
    fn spread(&self) -> usize {
        let same_file_max = self
            .iter()
            .filter(|lines| lines.occurrences >= 2)
            .map(FileLines::same_file_spread)
            .max()
            .unwrap_or(0);
        let mut diameter = 0;
        for (index, left) in self.iter().enumerate() {
            for right in self.iter().skip(index + 1) {
                diameter = diameter.max(parent_distance(left.file, right.file));
            }
        }
        same_file_max.max(diameter)
    }
}

/// The number of parent-directory steps between two files, read in one pass
/// over each path.
fn parent_distance(left: &Path, right: &Path) -> usize {
    let mut left = left.parent().unwrap_or_else(|| Path::new("")).components();
    let mut right = right.parent().unwrap_or_else(|| Path::new("")).components();
    loop {
        match (left.next(), right.next()) {
            (Some(left_part), Some(right_part)) if left_part == right_part => {}
            (Some(_), Some(_)) => return 2 + left.count() + right.count(),
            (Some(_), None) => return 1 + left.count(),
            (None, Some(_)) => return 1 + right.count(),
            (None, None) => return 0,
        }
    }
}

/// The spread of a clone group with more files than [`SmallFileSet`] holds.
fn large_location_spread<'a>(
    small: &SmallFileSet<'a>,
    pending: FileLines<'a>,
    rest: impl Iterator<Item = (&'a Path, usize, usize)>,
) -> usize {
    let mut file_indices: FxHashMap<&'a Path, usize> = FxHashMap::default();
    let mut by_file: Vec<FileSpread<'a>> = Vec::new();
    for lines in small.iter().copied().chain(std::iter::once(pending)) {
        file_indices.insert(lines.file, by_file.len());
        by_file.push(FileSpread::from_lines(lines));
    }

    for (file, start_line, end_line) in rest {
        let next_index = by_file.len();
        match file_indices.entry(file) {
            Entry::Occupied(entry) => by_file[*entry.get()].include(start_line, end_line),
            Entry::Vacant(entry) => {
                entry.insert(next_index);
                by_file.push(FileSpread::new(file, start_line, end_line));
            }
        }
    }

    let same_file_max = by_file
        .iter()
        .filter(|file| file.occurrences >= 2)
        .map(FileSpread::same_file_spread)
        .max()
        .unwrap_or(0);

    same_file_max.max(directory_tree_diameter(&by_file))
}

struct FileSpread<'a> {
    parent_components: Vec<Component<'a>>,
    min_end: usize,
    max_start: usize,
    occurrences: usize,
}

impl<'a> FileSpread<'a> {
    fn from_lines(lines: FileLines<'a>) -> Self {
        Self {
            parent_components: path_parent_components(lines.file),
            min_end: lines.min_end,
            max_start: lines.max_start,
            occurrences: lines.occurrences,
        }
    }

    fn new(file: &'a Path, start_line: usize, end_line: usize) -> Self {
        Self {
            parent_components: path_parent_components(file),
            min_end: end_line,
            max_start: start_line,
            occurrences: 1,
        }
    }

    fn include(&mut self, start_line: usize, end_line: usize) {
        self.min_end = self.min_end.min(end_line);
        self.max_start = self.max_start.max(start_line);
        self.occurrences += 1;
    }

    fn same_file_spread(&self) -> usize {
        self.max_start
            .saturating_sub(self.min_end)
            .saturating_sub(1)
            .div_ceil(SAME_FILE_SPREAD_STEP)
    }
}

/// Compare clone groups in shared spread-aware priority order.
#[must_use]
pub fn compare_clone_groups(left: &CloneGroup, right: &CloneGroup) -> Ordering {
    clone_group_rank_key(left).cmp(&clone_group_rank_key(right))
}

#[cfg(test)]
fn instance_pair_spread(left: &CloneInstance, right: &CloneInstance) -> usize {
    if left.file == right.file {
        return same_file_spread(left, right);
    }
    directory_distance(&left.file, &right.file)
}

#[cfg(test)]
fn same_file_spread(left: &CloneInstance, right: &CloneInstance) -> usize {
    let gap = if left.end_line < right.start_line {
        right
            .start_line
            .saturating_sub(left.end_line)
            .saturating_sub(1)
    } else if right.end_line < left.start_line {
        left.start_line
            .saturating_sub(right.end_line)
            .saturating_sub(1)
    } else {
        0
    };
    gap.div_ceil(SAME_FILE_SPREAD_STEP)
}

fn path_parent_components(path: &Path) -> Vec<Component<'_>> {
    path.parent()
        .unwrap_or_else(|| Path::new(""))
        .components()
        .collect()
}

fn directory_tree_diameter(paths: &[FileSpread<'_>]) -> usize {
    if paths.len() < 2 {
        return 0;
    }

    let endpoint = farthest_path(paths, 0).0;
    farthest_path(paths, endpoint).1
}

fn farthest_path(paths: &[FileSpread<'_>], origin: usize) -> (usize, usize) {
    paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            (
                index,
                component_distance(&paths[origin].parent_components, &path.parent_components),
            )
        })
        .max_by_key(|&(index, distance)| (distance, index))
        .unwrap_or((origin, 0))
}

fn component_distance(left: &[Component<'_>], right: &[Component<'_>]) -> usize {
    let shared = left
        .iter()
        .zip(right)
        .take_while(|(left, right)| left == right)
        .count();
    left.len()
        .saturating_sub(shared)
        .saturating_add(right.len().saturating_sub(shared))
}

#[cfg(test)]
fn directory_distance(left: &Path, right: &Path) -> usize {
    component_distance(
        &path_parent_components(left),
        &path_parent_components(right),
    )
}

type CloneGroupRankKey = (
    Reverse<bool>,
    Reverse<u128>,
    Reverse<u32>,
    Reverse<usize>,
    Reverse<usize>,
    Reverse<usize>,
    Reverse<usize>,
    bool,
    PathBuf,
    usize,
);

fn quantized_drift_score(drift_score: Option<f64>) -> u32 {
    drift_score.map_or(0, |score| {
        if !score.is_finite() || score <= 0.0 {
            0
        } else {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "score is clamped to [0.0, 1.0] and scaled to [0, 10000]"
            )]
            {
                (score.clamp(0.0, 1.0) * 10_000.0).round() as u32
            }
        }
    })
}

fn clone_group_rank_key(group: &CloneGroup) -> CloneGroupRankKey {
    let spread = group.spread();
    let weight = SPREAD_RANK_WEIGHTS[spread.min(MAX_RANKED_SPREAD)];
    let token_count = u128::try_from(group.token_count).unwrap_or(u128::MAX);
    let instance_count = u128::try_from(group.instances.len()).unwrap_or(u128::MAX);
    let score = token_count
        .saturating_mul(instance_count)
        .saturating_mul(u128::from(weight));
    let first = group.instances.iter().min_by(|left, right| {
        left.file
            .cmp(&right.file)
            .then(left.start_line.cmp(&right.start_line))
    });
    (
        Reverse(group.drifted),
        Reverse(score),
        Reverse(quantized_drift_score(group.drift_score)),
        Reverse(spread),
        Reverse(group.token_count),
        Reverse(group.instances.len()),
        Reverse(group.line_count),
        first.is_none(),
        first.map_or_else(PathBuf::new, |instance| instance.file.clone()),
        first.map_or(0, |instance| instance.start_line),
    )
}

fn sort_clone_groups(groups: &mut [CloneGroup]) {
    groups.sort_by_cached_key(clone_group_rank_key);
}

/// Sort clone groups into the order of [`DuplicationReport::sort`]: instances
/// by file path and line, groups by spread-aware priority.
///
/// A clone family builds its suggestions from its groups, so it sorts them
/// with this function first. Then the suggestions follow the group order on
/// every surface.
pub fn sort_clone_groups_in_report_order(groups: &mut [CloneGroup]) {
    for group in groups.iter_mut() {
        sort_rows(&mut group.instances, |a, b| {
            a.file.cmp(&b.file).then(a.start_line.cmp(&b.start_line))
        });
    }
    sort_clone_groups(groups);
}

/// The kind of refactoring suggested for a clone family.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum RefactoringKind {
    /// Extract a shared function/utility.
    ExtractFunction,
    /// Extract a shared module.
    ExtractModule,
}

/// A refactoring suggestion for a clone family.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RefactoringSuggestion {
    /// What kind of refactoring is suggested.
    pub kind: RefactoringKind,
    /// Human-readable description of the suggestion.
    pub description: String,
    /// Estimated lines that could be eliminated.
    pub estimated_savings: usize,
}

/// A clone family: a set of clone groups that share the same file set.
///
/// When multiple clone groups are all duplicated between the same set of files,
/// they form a family, indicating a deeper structural relationship that should
/// be refactored together rather than group-by-group.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneFamily {
    /// The files involved in this family (sorted for stable output).
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub files: Vec<PathBuf>,
    /// Clone groups belonging to this family.
    pub groups: Vec<CloneGroup>,
    /// Total number of duplicated lines across all groups.
    pub total_duplicated_lines: usize,
    /// Total number of duplicated tokens across all groups.
    pub total_duplicated_tokens: usize,
    /// Refactoring suggestions for this family.
    pub suggestions: Vec<RefactoringSuggestion>,
}

/// A mirrored directory pair: two directories with at least 3 same-named
/// files that are mostly copies of each other (e.g., `src/` and `deno/lib/`).
/// A file counts when duplicated code covers at least 80% of its code lines
/// in both directories. `fallow explain mirrored-directory` describes the check.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MirroredDirectory {
    /// First directory path (lexically smaller).
    pub dir_a: String,
    /// Second directory path.
    pub dir_b: String,
    /// Names of the files that are mostly copies in both directories.
    pub shared_files: Vec<String>,
    /// Total duplicated lines across the shared files.
    pub total_lines: usize,
}

/// Number of files skipped by one built-in duplication ignore pattern.
#[derive(Debug, Clone, Default)]
pub struct DefaultIgnoreSkipCount {
    /// Glob pattern that matched skipped files.
    pub pattern: &'static str,
    /// Number of files skipped by this pattern.
    pub count: usize,
}

/// Human-format-only skipped-file stats for built-in duplication ignores.
#[derive(Debug, Clone, Default)]
pub struct DefaultIgnoreSkips {
    /// Total number of files skipped by built-in duplication ignores.
    pub total: usize,
    /// Per-pattern skip counts, in default pattern order.
    pub by_pattern: Vec<DefaultIgnoreSkipCount>,
}

const fn default_report_only_true() -> bool {
    true
}

/// Report-only, non-gating duplication results for test-only clone groups
/// (`location: "test"`), emitted when `duplication.tests.profile` is
/// `"report-only"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TestHarnessDuplicationProfile {
    /// Always `true`: test-harness duplication findings never fail
    /// `duplication.threshold`, `code-duplication`, or `--fail-on-findings`
    /// gates.
    #[serde(default = "default_report_only_true")]
    pub report_only: bool,
    /// Test-only Type-1 and Type-2 clone groups (`location: "test"`).
    #[serde(default)]
    pub clone_groups: Vec<CloneGroup>,
    /// Test-only advisory Type-3 near-miss clone groups (`location: "test"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near_clone_groups: Vec<CloneGroup>,
    /// Aggregate duplication statistics measured across test files only.
    pub stats: DuplicationStats,
    /// Test-side file paths referenced by `mixed` clone groups in the report,
    /// sorted for deterministic output. Used when recomputing production-only
    /// coverage so test instances never count against production totals.
    /// Omitted when empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "serde_path::serialize_vec"
    )]
    pub mixed_test_files: Vec<PathBuf>,
}

impl Default for TestHarnessDuplicationProfile {
    fn default() -> Self {
        Self {
            report_only: true,
            clone_groups: Vec::new(),
            near_clone_groups: Vec::new(),
            stats: DuplicationStats::default(),
            mixed_test_files: Vec::new(),
        }
    }
}

/// Overall duplication analysis report.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DuplicationReport {
    /// Type-1 and Type-2 groups used for duplication statistics.
    pub clone_groups: Vec<CloneGroup>,
    /// Advisory Type-3 matches, outside the duplication gates and statistics.
    #[serde(default)]
    pub near_clone_groups: Vec<CloneGroup>,
    /// Clone families: groups of clone groups sharing the same file set,
    /// indicating systematic duplication patterns.
    pub clone_families: Vec<CloneFamily>,
    /// Directory pairs whose same-named files are mostly copies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrored_directories: Vec<MirroredDirectory>,
    /// `fallow-ignore-start` and `fallow-ignore-end` markers with a problem.
    /// A marker with a problem has no effect on clone detection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub range_marker_problems: Vec<RangeMarkerFinding>,
    /// `code-duplication` suppression markers that hide no clone. Clone
    /// detection fills this list. The command removes it when the
    /// `stale-suppression` rule is `off`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_suppressions: Vec<crate::results::StaleSuppression>,
    /// Aggregate statistics.
    pub stats: DuplicationStats,
    /// Report-only, non-gating test-harness duplication summary and clone
    /// groups. Present only when `duplication.tests.profile` is `"report-only"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_harness_profile: Option<Box<TestHarnessDuplicationProfile>>,
}

/// A `fallow-ignore-start` or `fallow-ignore-end` marker with a problem, in
/// one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RangeMarkerFinding {
    /// Whether the base snapshot lacks this comment problem. Audit only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<bool>,
    /// Path to the file that holds the marker.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// The line and the problem of the marker.
    #[serde(flatten)]
    pub problem: crate::suppress::RangeMarkerProblem,
    /// Severity after file overrides and gate promotion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_severity: Option<crate::output_dead_code::EffectiveSeverity>,
}

impl DuplicationReport {
    /// Count suppression findings that fail the error severity gate.
    #[must_use]
    pub fn marker_errors(&self) -> usize {
        self.stale_suppressions
            .iter()
            .map(|m| m.effective_severity)
            .chain(
                self.range_marker_problems
                    .iter()
                    .map(|m| m.effective_severity),
            )
            .filter(|level| *level == Some(crate::output_dead_code::EffectiveSeverity::Error))
            .count()
    }

    /// Whether `file` is a test-side file that must be excluded from
    /// production coverage when `test_harness_profile` is active.
    #[must_use]
    pub fn is_excluded_from_production_coverage(&self, file: &Path) -> bool {
        self.test_harness_profile
            .as_ref()
            .is_some_and(|profile| profile.mixed_test_files.iter().any(|path| path == file))
    }

    /// Iterate every clone-group slice in the report: production groups,
    /// near-miss groups, and any report-only test-harness groups.
    pub fn all_group_slices(&self) -> impl Iterator<Item = &[CloneGroup]> {
        [
            self.clone_groups.as_slice(),
            self.near_clone_groups.as_slice(),
        ]
        .into_iter()
        .chain(self.test_harness_profile.iter().flat_map(|profile| {
            [
                profile.clone_groups.as_slice(),
                profile.near_clone_groups.as_slice(),
            ]
        }))
    }

    /// Apply a report scope to both counted and advisory groups.
    pub fn retain_groups(&mut self, keep: impl Fn(&CloneGroup) -> bool) {
        self.clone_groups.retain(&keep);
        self.near_clone_groups.retain(&keep);
        if let Some(profile) = &mut self.test_harness_profile {
            profile.clone_groups.retain(&keep);
            profile.near_clone_groups.retain(keep);
        }
    }

    /// Sort all result arrays for deterministic output ordering.
    ///
    /// Clone groups use drift-first, spread-aware priority order, instances use
    /// file path and line order, and clone families use their file set.
    pub fn sort(&mut self) {
        sort_clone_groups_in_report_order(&mut self.clone_groups);
        sort_clone_groups_in_report_order(&mut self.near_clone_groups);
        if let Some(profile) = &mut self.test_harness_profile {
            sort_clone_groups_in_report_order(&mut profile.clone_groups);
            sort_clone_groups_in_report_order(&mut profile.near_clone_groups);
        }
        for family in &mut self.clone_families {
            sort_clone_groups_in_report_order(&mut family.groups);
        }
        sort_rows(&mut self.clone_families, |a, b| a.files.cmp(&b.files));
    }

    /// Number of clone groups actually carried in `clone_groups[]`.
    #[must_use]
    pub fn clone_groups_shown(&self) -> usize {
        self.clone_groups.len()
    }

    /// Number of scoped-corpus clone groups withheld from `clone_groups[]`.
    ///
    /// Non-zero only when a presentation cap such as `--top` truncated the
    /// array; scope filters (diff, workspace, baseline) recompute `stats`, so
    /// they leave nothing omitted.
    #[must_use]
    pub fn clone_groups_omitted(&self) -> usize {
        self.stats
            .clone_groups
            .saturating_sub(self.clone_groups.len())
    }

    /// Number of clone groups the measured corpus holds, shown plus omitted.
    ///
    /// Reads `stats.clone_groups` except on a report whose stats were never
    /// populated, where it falls back to the array length so a caller never
    /// renders a total smaller than the rows beneath it.
    #[must_use]
    pub fn clone_groups_total(&self) -> usize {
        self.clone_groups_shown() + self.clone_groups_omitted()
    }

    /// Number of clone families actually carried in `clone_families[]`.
    #[must_use]
    pub fn clone_families_shown(&self) -> usize {
        self.clone_families.len()
    }

    /// Number of scoped-corpus clone families withheld from
    /// `clone_families[]`.
    ///
    /// `--top` truncates `clone_groups[]` and rebuilds the families from what
    /// survives, so the family array narrows with the group array. Scope
    /// filters (diff, workspace, baseline) rebuild the families and then
    /// recompute `stats`, so they leave nothing omitted.
    #[must_use]
    pub fn clone_families_omitted(&self) -> usize {
        self.stats
            .clone_families
            .saturating_sub(self.clone_families.len())
    }

    /// Number of clone families the measured corpus holds, shown plus omitted.
    #[must_use]
    pub fn clone_families_total(&self) -> usize {
        self.clone_families_shown() + self.clone_families_omitted()
    }

    /// Drop the verbatim source text from every clone instance, including the
    /// copies nested in `clone_families[].groups[]`.
    ///
    /// Fingerprints, suggested names, refactoring suggestions and actions are
    /// all derived before serialization, so removing the text only shrinks the
    /// payload.
    pub fn strip_fragments(&mut self) {
        for group in self
            .clone_groups
            .iter_mut()
            .chain(&mut self.near_clone_groups)
        {
            group.strip_fragments();
        }
        for family in &mut self.clone_families {
            for group in &mut family.groups {
                group.strip_fragments();
            }
        }
        if let Some(profile) = &mut self.test_harness_profile {
            for group in profile
                .clone_groups
                .iter_mut()
                .chain(&mut profile.near_clone_groups)
            {
                group.strip_fragments();
            }
        }
    }
}

/// Aggregate duplication statistics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DuplicationStats {
    /// Total files analyzed.
    pub total_files: usize,
    /// Files containing at least one clone instance.
    pub files_with_clones: usize,
    /// Total lines across all analyzed files.
    pub total_lines: usize,
    /// Lines that are part of at least one clone.
    pub duplicated_lines: usize,
    /// Total tokens across all analyzed files.
    pub total_tokens: usize,
    /// Tokens in redundant clone copies, excluding one retained copy per group.
    pub duplicated_tokens: usize,
    /// Number of clone groups the scoped corpus contains after filtering.
    /// `--top` does not change it; compare it with `clone_groups_shown` on the
    /// envelope to see how much of the corpus the array carries.
    pub clone_groups: usize,
    /// Number of clone families the scoped corpus contains after filtering.
    /// `--top` truncates `clone_families[]` along with `clone_groups[]` but
    /// does not change this counter; compare it with `clone_families_shown` on
    /// the envelope to see how much of the corpus the array carries.
    pub clone_families: usize,
    /// Total clone instances across the scoped corpus after filtering.
    /// `--top` does not change it.
    pub clone_instances: usize,
    /// Percentage of duplicated lines (0.0 to 100.0). `--top` does not change
    /// this scoped corpus metric.
    pub duplication_percentage: f64,
    /// Number of clone groups hidden by `duplication.minOccurrences`. Absent (or
    /// `0`) when the filter is at its default of `2` and nothing was hidden.
    /// This counter covers only the minimum-occurrence filter.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub clone_groups_below_min_occurrences: usize,
    /// Number of `test` clone groups hidden by `duplication.tests.minTokens` or
    /// `duplication.tests.minLines`. Absent (or `0`) when nothing was hidden.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub clone_groups_below_test_minimum: usize,
    /// Number of clone groups hidden by `duplication.ignoredClones`.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub clone_groups_ignored: usize,
    /// Near-miss candidate comparisons skipped by bounded-work limits.
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub near_candidates_skipped: usize,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires &T signature"
)]
const fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn pairwise_clone_group_spread(instances: &[CloneInstance]) -> usize {
        let mut spread = 0;
        for (index, left) in instances.iter().enumerate() {
            for right in &instances[index + 1..] {
                spread = spread.max(instance_pair_spread(left, right));
            }
        }
        spread
    }

    fn instance(file: impl Into<PathBuf>, start_line: usize, end_line: usize) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: file.into(),
            start_line,
            end_line,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
            token_end: None,
        }
    }

    fn group(instances: Vec<CloneInstance>, token_count: usize, line_count: usize) -> CloneGroup {
        CloneGroup {
            instances,
            token_count,
            line_count,
            similarity: None,
            ..Default::default()
        }
    }

    #[test]
    fn clone_location_follows_the_test_states_of_the_instances() {
        assert_eq!(
            CloneLocation::from_test_states([false, false].into_iter()),
            CloneLocation::Source
        );
        assert_eq!(
            CloneLocation::from_test_states([true, true].into_iter()),
            CloneLocation::Test
        );
        assert_eq!(
            CloneLocation::from_test_states([false, true].into_iter()),
            CloneLocation::Mixed
        );
        assert_eq!(
            CloneLocation::from_test_states([true, false, true].into_iter()),
            CloneLocation::Mixed
        );
        assert_eq!(
            CloneLocation::from_test_states(std::iter::empty()),
            CloneLocation::Source
        );
        assert_eq!(
            serde_json::to_value(CloneLocation::Mixed).unwrap(),
            serde_json::json!("mixed")
        );
    }

    #[test]
    fn spread_counts_non_shared_parent_components() {
        let clone = group(
            vec![
                instance("/repo/packages/a/src/a.ts", 1, 10),
                instance("/repo/packages/b/src/b.ts", 1, 10),
            ],
            100,
            10,
        );
        assert_eq!(clone.spread(), 4);
    }

    #[test]
    fn spread_is_zero_for_different_files_in_the_same_directory() {
        let clone = group(
            vec![
                instance("/repo/src/a.ts", 1, 10),
                instance("/repo/src/b.ts", 1, 10),
            ],
            100,
            10,
        );
        assert_eq!(clone.spread(), 0);
    }

    #[test]
    fn adjacent_same_file_instances_have_zero_spread() {
        let clone = group(
            vec![
                instance("/repo/src/a.ts", 1, 10),
                instance("/repo/src/a.ts", 11, 20),
            ],
            100,
            10,
        );
        assert_eq!(clone.spread(), 0);
    }

    #[test]
    fn same_file_spread_uses_ceiling_rounded_intervening_lines() {
        let clone = group(
            vec![
                instance("/repo/src/a.ts", 1, 10),
                instance("/repo/src/a.ts", 260, 269),
                instance("/repo/src/a.ts", 261, 270),
                instance("/repo/src/a.ts", 262, 271),
            ],
            100,
            10,
        );
        assert_eq!(clone_group_spread(&clone.instances[..2]), 1);
        assert_eq!(clone_group_spread(&clone.instances[..3]), 1);
        assert_eq!(clone.spread(), 2);
    }

    #[test]
    fn overlapping_same_file_instances_have_zero_spread() {
        let clone = group(
            vec![
                instance("/repo/src/a.ts", 1, 20),
                instance("/repo/src/a.ts", 10, 30),
            ],
            100,
            20,
        );
        assert_eq!(clone.spread(), 0);
    }

    #[test]
    fn spread_matches_reference_for_repeated_mixed_and_nested_files() {
        let instances = vec![
            instance("src/a.ts", 900, 920),
            instance("packages/a/src/nested/b.ts", 40, 60),
            instance("src/a.ts", 1, 20),
            instance("/repo/apps/web/c.ts", 300, 325),
            instance("packages/b/test/d.ts", 70, 90),
            instance("/repo/apps/web/c.ts", 1, 25),
        ];

        assert_eq!(
            clone_group_spread(&instances),
            pairwise_clone_group_spread(&instances)
        );
    }

    #[cfg(unix)]
    #[test]
    fn spread_matches_reference_for_non_utf8_paths() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let first = PathBuf::from(OsString::from_vec(b"/repo/packages/\x80/src/a.ts".to_vec()));
        let second = PathBuf::from(OsString::from_vec(b"/repo/packages/\x81/src/b.ts".to_vec()));
        let instances = vec![
            instance(first.clone(), 1, 20),
            instance(second, 100, 120),
            instance(first, 800, 820),
        ];

        assert_eq!(
            clone_group_spread(&instances),
            pairwise_clone_group_spread(&instances)
        );
    }

    #[cfg(windows)]
    #[test]
    fn directory_diameter_handles_windows_prefixes() {
        let instances = vec![
            instance(r"C:\repo\src\a.ts", 1, 10),
            instance(r"C:\repo\packages\b.ts", 1, 10),
            instance(r"D:\other\c.ts", 1, 10),
        ];

        assert_eq!(
            clone_group_spread(&instances),
            pairwise_clone_group_spread(&instances)
        );
    }

    #[test]
    fn clone_group_kind_does_not_change_serialized_contract() {
        let mut clone = group(vec![instance("src/a.ts", 1, 10)], 20, 10);
        assert_eq!(clone.kind(), CloneGroupKind::Exact);
        assert!(serde_json::to_value(&clone).unwrap()["similarity"].is_null());

        clone.similarity = Some(0.85);
        assert_eq!(clone.kind(), CloneGroupKind::Near { similarity: 0.85 });
        assert_eq!(serde_json::to_value(&clone).unwrap()["similarity"], 0.85);
    }

    mod proptests {
        use super::*;

        proptest! {
            #[test]
            fn optimized_spread_matches_pairwise_reference(
                entries in prop::collection::vec((0_u8..16, 1_usize..4_000, 1_usize..500), 0..80)
            ) {
                // More paths than the small file set holds, so a group can
                // move to the large path. Two spellings name an earlier path.
                let paths = [
                    "src/a.ts",
                    "src/b.ts",
                    "packages/a/src/c.ts",
                    "packages/b/src/d.ts",
                    "packages/b/test/e.ts",
                    "/repo/apps/web/f.ts",
                    "/repo/crates/core/g.ts",
                    "h.ts",
                    "src//a.ts",
                    "./src/b.ts",
                    "packages/c/src/i.ts",
                    "packages/c/src/deep/j.ts",
                    "apps/web/k.ts",
                    "apps/api/src/l.ts",
                    "tools/m.ts",
                    "n.ts",
                ];
                let instances = entries
                    .into_iter()
                    .map(|(path, start, len)| instance(paths[usize::from(path)], start, start + len))
                    .collect::<Vec<_>>();

                prop_assert_eq!(
                    clone_group_spread(&instances),
                    pairwise_clone_group_spread(&instances)
                );
            }
        }
    }

    #[test]
    fn ranking_uses_spread_without_overriding_a_larger_base_score() {
        let distant = group(
            vec![
                instance("/repo/a/b/c/d/e/a.ts", 1, 10),
                instance("/repo/f/g/h/i/j/b.ts", 1, 10),
            ],
            100,
            10,
        );
        let slightly_larger_local = group(
            vec![
                instance("/repo/src/a.ts", 1, 10),
                instance("/repo/src/b.ts", 1, 10),
            ],
            116,
            10,
        );
        assert_eq!(distant.spread(), 10);
        assert_eq!(
            compare_clone_groups(&distant, &slightly_larger_local),
            Ordering::Greater
        );

        let slightly_smaller_local = group(
            vec![
                instance("/repo/src/c.ts", 1, 10),
                instance("/repo/src/d.ts", 1, 10),
            ],
            114,
            10,
        );
        assert_eq!(
            compare_clone_groups(&distant, &slightly_smaller_local),
            Ordering::Less
        );
    }

    #[test]
    fn report_sort_uses_canonical_location_as_final_tiebreaker() {
        let later = group(
            vec![
                instance("/repo/src/z.ts", 1, 10),
                instance("/repo/src/y.ts", 1, 10),
            ],
            100,
            10,
        );
        let earlier = group(
            vec![
                instance("/repo/src/a.ts", 20, 29),
                instance("/repo/src/b.ts", 20, 29),
            ],
            100,
            10,
        );
        let mut report = DuplicationReport {
            clone_groups: vec![later, earlier],
            ..DuplicationReport::default()
        };
        report.sort();
        assert_eq!(
            report.clone_groups[0].instances[0].file,
            Path::new("/repo/src/a.ts")
        );
    }

    #[test]
    fn exact_clone_similarity_is_omitted() {
        let clone = group(Vec::new(), 100, 10);
        let value = serde_json::to_value(clone).unwrap();
        assert!(value.get("similarity").is_none());
    }

    #[test]
    fn optional_duplication_stats_are_omitted_at_zero() {
        let empty = serde_json::to_value(DuplicationStats::default()).unwrap();
        assert!(empty.get("clone_groups_ignored").is_none());
        assert!(empty.get("near_candidates_skipped").is_none());

        let populated = serde_json::to_value(DuplicationStats {
            clone_groups_ignored: 2,
            near_candidates_skipped: 3,
            ..DuplicationStats::default()
        })
        .unwrap();
        assert_eq!(populated["clone_groups_ignored"], 2);
        assert_eq!(populated["near_candidates_skipped"], 3);
    }

    #[test]
    fn drifted_clones_rank_above_larger_exact_clones() {
        let exact_large = group(
            vec![
                instance("/repo/packages/a/src/a.ts", 1, 50),
                instance("/repo/packages/b/src/b.ts", 1, 50),
            ],
            400,
            50,
        );
        let mut drifted_small = group(
            vec![
                instance("/repo/src/a.ts", 1, 10),
                instance("/repo/src/b.ts", 1, 10),
            ],
            60,
            10,
        );
        drifted_small.drifted = true;
        drifted_small.drift_score = Some(0.25);

        assert_eq!(
            compare_clone_groups(&drifted_small, &exact_large),
            Ordering::Less
        );

        let mut drifted_higher = drifted_small.clone();
        drifted_higher.drift_score = Some(0.5);
        assert_eq!(
            compare_clone_groups(&drifted_higher, &drifted_small),
            Ordering::Less
        );

        let exact_json = serde_json::to_value(&exact_large).unwrap();
        assert!(exact_json.get("drifted").is_none());
        assert!(exact_json.get("drift_score").is_none());

        let drifted_json = serde_json::to_value(&drifted_small).unwrap();
        assert_eq!(drifted_json["drifted"], true);
        assert_eq!(drifted_json["drift_score"], 0.25);
    }
}
