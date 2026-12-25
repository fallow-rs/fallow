//! Per-group health computation for `--group-by`.
//!
//! Partitions the project's analyzed files by an ownership resolver and
//! produces a [`HealthGroup`] for each bucket. Each group computes its own
//! `VitalSigns` / `HealthScore` from the files in that group, mirroring
//! how `--workspace` already scopes a single subset (`SubsetFilter::Paths`
//! is the underlying primitive in both cases).

use crate::health::HealthExecutionFlags;
use std::path::{Path, PathBuf};

use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use super::scoring::FileScoreOutput;
use super::{HealthGroupResolver, apply_duplication_metrics};
use crate::vital_signs;
use crate::{discover::FileId, duplication::DuplicationReport, source::ModuleInfo};
use fallow_output::{
    ComplexityViolation, FileHealthScore, FindingSeverity, GroupTrendStatus, HealthActionsMeta,
    HealthFinding, HealthGroup, HealthGrouping, HealthScore, HotspotEntry, HotspotFinding,
    LargeFunctionEntry, RefactoringTarget, RefactoringTargetFinding, VitalSigns, VitalSignsCounts,
    summarize_coverage_source_consistency,
};
use fallow_types::workspace::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};

/// Bucket of file paths sharing a resolver key.
struct GroupBucket {
    key: String,
    owners: Option<Vec<String>>,
    paths: FxHashSet<PathBuf>,
}

fallow_types::flag_set! {
    /// Flags for [`HealthGroupingInput`].
    pub(super) struct HealthGroupingInputFlags {
        SCORE_REQUESTED,
        NEEDS_FILE_SCORES,
        NEEDS_HOTSPOTS,
        SHOW_VITAL_SIGNS,
    }
}

pub(super) struct HealthGroupingInput<'a> {
    pub modules: &'a [ModuleInfo],
    pub file_paths: &'a FxHashMap<FileId, &'a PathBuf>,
    pub score_output: Option<&'a FileScoreOutput>,
    pub file_scores: &'a [FileHealthScore],
    /// Findings after the baseline filter and before `--top`.
    pub findings: &'a [ComplexityViolation],
    pub threshold_findings: &'a [fallow_output::InvalidThresholdOverrideFinding],
    /// Ranked hotspots before `--top`.
    pub hotspots: &'a [HotspotEntry],
    pub large_functions: &'a [LargeFunctionEntry],
    /// Refactoring targets before `--top`.
    pub targets: &'a [RefactoringTarget],
    pub(super) flags: HealthGroupingInputFlags,
    pub duplication_report: Option<&'a DuplicationReport>,
    pub action_ctx: &'a fallow_output::HealthActionContext,
    /// `--group` selector patterns.
    pub group_filter: Option<&'a [String]>,
    /// `--top`, applied to the lists of each group.
    pub top: Option<usize>,
    /// The lists that the project report shows.
    pub lists: GroupListSections,
}

fallow_types::flag_set! {
    /// The per-file lists that a group carries.
    ///
    /// A group omits each list that the project report omits, so a score-only
    /// run does not show group findings under a project section without them.
    /// The counts of a group (severities, hotspots) do not change.
    pub(super) struct GroupListSections {
        FINDINGS,
        FILE_SCORES,
        HOTSPOTS,
        LARGE_FUNCTIONS,
        TARGETS,
    }
}

impl GroupListSections {
    /// The same gates that `assembly.rs` applies to the project lists.
    pub(super) const fn from_options(opts: &super::HealthOptions<'_>) -> Self {
        fallow_types::flag_set!(GroupListSections {
            FINDINGS: opts.flags.contains(HealthExecutionFlags::COMPLEXITY),
            FILE_SCORES: !opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT)
                && opts.flags.contains(HealthExecutionFlags::FILE_SCORES),
            HOTSPOTS: opts.flags.contains(HealthExecutionFlags::HOTSPOTS),
            LARGE_FUNCTIONS: !opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT),
            TARGETS: !opts.flags.contains(HealthExecutionFlags::SCORE_ONLY_OUTPUT),
        })
    }
}

/// The metrics of one group that the snapshot and the group trend need.
///
/// `HealthGroup::vital_signs` is absent on a score-only run, so the vital
/// signs travel here as well.
pub(super) struct GroupVitals {
    pub key: String,
    pub files_analyzed: usize,
    pub vital_signs: VitalSigns,
    pub counts: VitalSignsCounts,
    pub health_score: Option<HealthScore>,
    pub severity_critical_count: usize,
    pub hotspot_count: usize,
}

/// Grouped output and the per-group metrics behind it, in the same order.
pub(super) struct BuiltHealthGrouping {
    pub grouping: HealthGrouping,
    pub vitals: Vec<GroupVitals>,
}

/// Keep a complete copy of a list for the groups of a `--group-by` run when
/// `--top` will remove entries from the project list.
///
/// `None` means the project list is already complete, so the groups read it.
pub(super) fn untruncated_for_groups<T: Clone>(
    opts: &super::HealthExecutionOptions<'_>,
    items: &[T],
) -> Option<Vec<T>> {
    (opts.group_by.is_some() && opts.top.is_some_and(|top| items.len() > top))
        .then(|| items.to_vec())
}

/// Check the `--group` selector patterns before the analysis runs.
///
/// # Errors
///
/// Returns a message that names the first pattern that is not a valid glob.
pub fn validate_group_filter(patterns: &[String]) -> Result<(), String> {
    GroupSelector::compile(patterns).map(|_| ())
}

/// Compiled `--group` selector: exact keys, globs and `!`-prefixed
/// negations, with the `--workspace` semantics.
///
/// A key is kept when it matches a positive pattern (or when there is no
/// positive pattern) and matches no negative pattern. An exact key match wins
/// before glob matching, so a key that contains glob characters still matches
/// itself.
struct GroupSelector {
    positive: Vec<KeyPattern>,
    negative: Vec<KeyPattern>,
}

struct KeyPattern {
    raw: String,
    glob: fallow_config::PathMatcher,
}

impl KeyPattern {
    fn compile(raw: &str) -> Result<Self, String> {
        let invalid =
            |err: &dyn std::fmt::Display| format!("invalid --group pattern '{raw}': {err}");
        let parsed = globset::Glob::new(raw).map_err(|err| invalid(&err))?;
        let glob = fallow_config::try_compile_matcher(&parsed).map_err(|err| invalid(&err))?;
        Ok(Self {
            raw: raw.to_owned(),
            glob,
        })
    }

    fn matches(&self, key: &str) -> bool {
        self.raw == key || self.glob.is_match(key)
    }
}

impl GroupSelector {
    fn compile(patterns: &[String]) -> Result<Self, String> {
        let mut positive = Vec::new();
        let mut negative = Vec::new();
        for pattern in patterns {
            let trimmed = pattern.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix('!') {
                let rest = rest.trim();
                if !rest.is_empty() {
                    negative.push(KeyPattern::compile(rest)?);
                }
            } else {
                positive.push(KeyPattern::compile(trimmed)?);
            }
        }
        Ok(Self { positive, negative })
    }

    fn keeps(&self, key: &str) -> bool {
        let included =
            self.positive.is_empty() || self.positive.iter().any(|pattern| pattern.matches(key));
        included && !self.negative.iter().any(|pattern| pattern.matches(key))
    }

    /// The positive patterns that match no key of this run.
    fn unmatched(&self, keys: &[&str]) -> Vec<String> {
        self.positive
            .iter()
            .filter(|pattern| !keys.iter().any(|key| pattern.matches(key)))
            .map(|pattern| pattern.raw.clone())
            .collect()
    }
}

/// Build [`HealthGrouping`] for the resolved `--group-by` mode.
///
/// `candidate_paths` is the set of files that already passed
/// workspace / changed-since / ignore filters, that is, the files that
/// contribute to the project-level report. Anything outside this set is
/// dropped before resolution so groups never include files the user has
/// excluded from the run.
///
/// The `--group` selector removes buckets before any per-group work, so a
/// large CODEOWNERS file costs only the groups the run keeps. The parse,
/// graph and churn work stays project-wide: the per-group metrics read
/// project-wide signals such as fan-in and dead files.
pub(super) fn build_health_grouping(
    resolver: &dyn HealthGroupResolver,
    project_root: &Path,
    candidate_paths: &FxHashSet<PathBuf>,
    input: &HealthGroupingInput<'_>,
) -> BuiltHealthGrouping {
    let mut buckets = bucket_paths(resolver, project_root, candidate_paths);
    let mut unmatched_filters = Vec::new();
    let filter = input.group_filter.map(<[String]>::to_vec);
    if let Some(patterns) = input.group_filter {
        // The CLI validates the patterns before the run, so a compile error
        // here comes only from an embedder. The run then keeps every group.
        if let Ok(selector) = GroupSelector::compile(patterns) {
            let keys: Vec<&str> = buckets.iter().map(|bucket| bucket.key.as_str()).collect();
            unmatched_filters = selector.unmatched(&keys);
            buckets.retain(|bucket| selector.keeps(&bucket.key));
        }
    }

    let partitions = partition_groups(buckets, input);
    let (groups, vitals): (Vec<HealthGroup>, Vec<GroupVitals>) = partitions
        .into_iter()
        .map(|partition| build_group(partition, project_root, input))
        .unzip();

    BuiltHealthGrouping {
        grouping: HealthGrouping {
            mode: resolver.mode_label(),
            groups,
            filter,
            unmatched_filters,
        },
        vitals,
    }
}

fn partition_groups<'a>(
    buckets: Vec<GroupBucket>,
    input: &HealthGroupingInput<'a>,
) -> Vec<GroupPartition<'a>> {
    let group_count = buckets.len();
    let path_to_group = build_path_to_group(&buckets);
    let mut partitions: Vec<GroupPartition<'a>> = std::iter::repeat_with(GroupPartition::default)
        .take(group_count)
        .collect();

    partition_lists(input, &path_to_group, &mut partitions);
    partition_modules_and_metrics(input, &path_to_group, &mut partitions);
    drop(path_to_group);

    for (partition, bucket) in partitions.iter_mut().zip(buckets) {
        partition.key = bucket.key;
        partition.owners = bucket.owners;
        partition.total_files = bucket.paths.len();
    }
    partitions
}

fn build_path_to_group(buckets: &[GroupBucket]) -> FxHashMap<&Path, usize> {
    let total_paths: usize = buckets.iter().map(|bucket| bucket.paths.len()).sum();
    let mut path_to_group: FxHashMap<&Path, usize> =
        FxHashMap::with_capacity_and_hasher(total_paths, FxBuildHasher);
    for (group_idx, bucket) in buckets.iter().enumerate() {
        for path in &bucket.paths {
            path_to_group.insert(path.as_path(), group_idx);
        }
    }
    path_to_group
}

fn partition_lists<'a>(
    input: &HealthGroupingInput<'a>,
    path_to_group: &FxHashMap<&Path, usize>,
    partitions: &mut [GroupPartition<'a>],
) {
    partition_into(
        input.findings,
        path_to_group,
        partitions,
        |f| &f.path,
        |p| &mut p.findings,
    );
    if input.lists.contains(GroupListSections::FINDINGS) {
        partition_into(
            input.threshold_findings,
            path_to_group,
            partitions,
            |f| &f.path,
            |p| &mut p.threshold_findings,
        );
    }
    if input.lists.contains(GroupListSections::FILE_SCORES)
        || input
            .flags
            .contains(HealthGroupingInputFlags::NEEDS_FILE_SCORES)
    {
        partition_into(
            input.file_scores,
            path_to_group,
            partitions,
            |s| &s.path,
            |p| &mut p.file_scores,
        );
    }
    partition_into(
        input.hotspots,
        path_to_group,
        partitions,
        |h| &h.path,
        |p| &mut p.hotspots,
    );
    if input.lists.contains(GroupListSections::TARGETS) {
        partition_into(
            input.targets,
            path_to_group,
            partitions,
            |t| &t.path,
            |p| &mut p.targets,
        );
    }
    if input.lists.contains(GroupListSections::LARGE_FUNCTIONS) {
        partition_into(
            input.large_functions,
            path_to_group,
            partitions,
            |f| &f.path,
            |p| &mut p.large_functions,
        );
    }
}

fn partition_modules_and_metrics<'a>(
    input: &HealthGroupingInput<'a>,
    path_to_group: &FxHashMap<&Path, usize>,
    partitions: &mut [GroupPartition<'a>],
) {
    let group_count = partitions.len();
    for module in input.modules {
        if let Some(path) = input.file_paths.get(&module.file_id)
            && let Some(&group_idx) = path_to_group.get(path.as_path())
        {
            partitions[group_idx].modules.push(module);
            partitions[group_idx].total_lines += module.line_offsets.len();
        }
    }
    if let Some(score_output) = input.score_output {
        let counts = score_output.analysis_snapshot.counts_by_group(
            path_to_group,
            group_count,
            &score_output.analysis_counts,
        );
        for (partition, group_counts) in partitions.iter_mut().zip(counts) {
            partition.analysis_counts = Some(group_counts);
        }
    }
    if let Some(report) = input.duplication_report {
        let coverages = partition_clone_coverage(report, path_to_group, group_count);
        for (partition, coverage) in partitions.iter_mut().zip(coverages) {
            partition.clone_coverage = Some(coverage);
        }
    }
}

/// Bucket every candidate path by the resolver key.
///
/// Output is sorted by descending file count with the unowned bucket pushed
/// last (matches the `dead-code` grouped output's ordering convention so that
/// human / JSON consumers see the same row ordering across analyses).
fn bucket_paths(
    resolver: &dyn HealthGroupResolver,
    project_root: &Path,
    candidate_paths: &FxHashSet<PathBuf>,
) -> Vec<GroupBucket> {
    let mut by_key: FxHashMap<String, GroupBucket> = FxHashMap::default();
    for path in candidate_paths {
        let rel = path.strip_prefix(project_root).unwrap_or(path);
        let group = resolver.group_of(rel);
        if let Some(bucket) = by_key.get_mut(group.key) {
            bucket.paths.insert(path.clone());
            continue;
        }
        let mut paths = FxHashSet::default();
        paths.insert(path.clone());
        by_key.insert(
            group.key.to_owned(),
            GroupBucket {
                key: group.key.to_owned(),
                owners: group.section_owners.map(<[_]>::to_vec),
                paths,
            },
        );
    }
    let mut out: Vec<GroupBucket> = by_key.into_values().collect();
    out.sort_by(|a, b| {
        let unowned_a = is_unowned_label(&a.key);
        let unowned_b = is_unowned_label(&b.key);
        match (unowned_a, unowned_b) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => b.paths.len().cmp(&a.paths.len()).then(a.key.cmp(&b.key)),
        }
    });
    out
}

fn is_unowned_label(key: &str) -> bool {
    key == crate::codeowners::UNOWNED_LABEL
}

#[derive(Default)]
struct GroupPartition<'a> {
    key: String,
    owners: Option<Vec<String>>,
    total_files: usize,
    findings: Vec<ComplexityViolation>,
    threshold_findings: Vec<fallow_output::InvalidThresholdOverrideFinding>,
    file_scores: Vec<FileHealthScore>,
    hotspots: Vec<HotspotEntry>,
    targets: Vec<RefactoringTarget>,
    large_functions: Vec<LargeFunctionEntry>,
    modules: Vec<&'a ModuleInfo>,
    total_lines: usize,
    analysis_counts: Option<vital_signs::AnalysisCounts>,
    clone_coverage: Option<crate::duplication::CloneCoverage<'a>>,
}

fn build_group(
    partition: GroupPartition<'_>,
    project_root: &Path,
    input: &HealthGroupingInput<'_>,
) -> (HealthGroup, GroupVitals) {
    let GroupPartition {
        key,
        owners,
        total_files,
        findings: mut group_findings,
        mut threshold_findings,
        file_scores: mut group_file_scores,
        hotspots: mut group_hotspots,
        targets: mut group_targets,
        large_functions: mut group_large_functions,
        modules: group_modules,
        total_lines,
        analysis_counts,
        clone_coverage,
    } = partition;

    let (vital_signs, counts) = compute_partition_vital_signs(
        input,
        &group_modules,
        &group_file_scores,
        &group_hotspots,
        total_files,
        total_lines,
        analysis_counts,
        clone_coverage,
    );
    let health_score = input
        .flags
        .contains(HealthGroupingInputFlags::SCORE_REQUESTED)
        .then(|| vital_signs::compute_health_score(&vital_signs, total_files));

    let (severity_critical_count, severity_high_count, severity_moderate_count) =
        count_severities(&group_findings);
    let hotspot_count = group_hotspots.len();
    if let Some(top) = input.top {
        group_findings.truncate(top);
        threshold_findings.truncate(top);
        group_file_scores.truncate(top);
        group_hotspots.truncate(top);
        group_targets.truncate(top);
    }
    let large_functions_omitted =
        super::assembly::truncate_to_top(&mut group_large_functions, input.top)
            .filter(|_| input.lists.contains(GroupListSections::LARGE_FUNCTIONS));

    let functions_above_threshold = group_findings.len();
    omit_hidden_lists(
        input.lists,
        &mut GroupLists {
            findings: &mut group_findings,
            threshold_findings: &mut threshold_findings,
            file_scores: &mut group_file_scores,
            hotspots: &mut group_hotspots,
            large_functions: &mut group_large_functions,
            targets: &mut group_targets,
        },
    );
    let coverage_source_consistency = summarize_coverage_source_consistency(
        group_findings
            .iter()
            .filter_map(|finding| finding.coverage_source),
    );

    let vitals = GroupVitals {
        key: key.clone(),
        files_analyzed: total_files,
        vital_signs: vital_signs.clone(),
        counts,
        health_score: health_score.clone(),
        severity_critical_count,
        hotspot_count,
    };
    let group = HealthGroup {
        key,
        owners,
        files_analyzed: total_files,
        functions_above_threshold,
        severity_critical_count,
        severity_high_count,
        severity_moderate_count,
        hotspot_count,
        coverage_source_consistency,
        vital_signs: input
            .flags
            .contains(HealthGroupingInputFlags::SHOW_VITAL_SIGNS)
            .then_some(vital_signs),
        health_score,
        trend: None,
        trend_status: None,
        findings: wrap_group_findings(group_findings, input),
        threshold_findings,
        file_scores: group_file_scores,
        hotspots: wrap_group_hotspots(group_hotspots, project_root),
        large_functions: group_large_functions,
        large_functions_omitted,
        targets: group_targets
            .into_iter()
            .map(RefactoringTargetFinding::with_actions)
            .collect(),
        actions_meta: group_actions_meta(input),
    };
    (group, vitals)
}

/// The per-file lists of one group, after `--top`.
struct GroupLists<'a> {
    findings: &'a mut Vec<ComplexityViolation>,
    threshold_findings: &'a mut Vec<fallow_output::InvalidThresholdOverrideFinding>,
    file_scores: &'a mut Vec<FileHealthScore>,
    hotspots: &'a mut Vec<HotspotEntry>,
    large_functions: &'a mut Vec<LargeFunctionEntry>,
    targets: &'a mut Vec<RefactoringTarget>,
}

/// Empty each list that the project report does not show. Runs after the
/// counts and the vital signs, which read the full lists.
fn omit_hidden_lists(sections: GroupListSections, lists: &mut GroupLists<'_>) {
    if !sections.contains(GroupListSections::FINDINGS) {
        lists.findings.clear();
        lists.threshold_findings.clear();
    }
    if !sections.contains(GroupListSections::FILE_SCORES) {
        lists.file_scores.clear();
    }
    if !sections.contains(GroupListSections::HOTSPOTS) {
        lists.hotspots.clear();
    }
    if !sections.contains(GroupListSections::LARGE_FUNCTIONS) {
        lists.large_functions.clear();
    }
    if !sections.contains(GroupListSections::TARGETS) {
        lists.targets.clear();
    }
}

fn count_severities(findings: &[ComplexityViolation]) -> (usize, usize, usize) {
    findings.iter().fold(
        (0, 0, 0),
        |(critical, high, moderate), finding| match finding.severity {
            FindingSeverity::Critical => (critical + 1, high, moderate),
            FindingSeverity::High => (critical, high + 1, moderate),
            FindingSeverity::Moderate => (critical, high, moderate + 1),
        },
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper separating vital-signs assembly from group construction"
)]
fn compute_partition_vital_signs(
    input: &HealthGroupingInput<'_>,
    group_modules: &[&ModuleInfo],
    group_file_scores: &[FileHealthScore],
    group_hotspots: &[HotspotEntry],
    total_files: usize,
    total_lines: usize,
    analysis_counts: Option<vital_signs::AnalysisCounts>,
    clone_coverage: Option<crate::duplication::CloneCoverage<'_>>,
) -> (VitalSigns, VitalSignsCounts) {
    let (mut vital_signs, mut counts) = vital_signs::compute_vital_signs_and_counts_for_slice(
        group_modules,
        input
            .flags
            .contains(HealthGroupingInputFlags::NEEDS_FILE_SCORES)
            .then_some(group_file_scores),
        input
            .flags
            .contains(HealthGroupingInputFlags::NEEDS_HOTSPOTS)
            .then_some(group_hotspots),
        total_files,
        analysis_counts,
    );
    if let (Some(report), Some(coverage)) = (input.duplication_report, clone_coverage) {
        let stats = coverage.into_stats(
            crate::duplication::CorpusTotals {
                files: total_files,
                lines: total_lines,
                tokens: report.stats.total_tokens,
            },
            crate::duplication::CarriedCounters::default(),
        );
        apply_duplication_metrics(&mut vital_signs, &mut counts, &stats);
    }
    (vital_signs, counts)
}

fn partition_into<'a, T: Clone>(
    items: &[T],
    path_to_group: &FxHashMap<&Path, usize>,
    partitions: &mut [GroupPartition<'a>],
    path: impl Fn(&T) -> &PathBuf,
    dest: impl for<'p> Fn(&'p mut GroupPartition<'a>) -> &'p mut Vec<T>,
) {
    for item in items {
        if let Some(&group_idx) = path_to_group.get(path(item).as_path()) {
            dest(&mut partitions[group_idx]).push(item.clone());
        }
    }
}

/// Fewest instances that make a clone group.
const MIN_CLONE_INSTANCES: usize = 2;

/// Partition the clone instances of the project report across all health
/// groups in one pass over `report.clone_groups`.
///
/// A health group counts a clone group when the clone group has two or more
/// instances in total and one or more inside the health group. The health
/// group counts only its own instances, so it counts only its own lines. A
/// clone that spans two groups thus lowers the score of each group, and the
/// group `duplicated_lines` sum to the project value when the groups
/// partition the files. `duplication --group-by` uses a different rule: it assigns
/// each clone group to the owner with the most instances.
///
/// The `duplicated_tokens` of the result has no meaning for a health group.
/// Only the line fields reach the output.
fn partition_clone_coverage<'a>(
    report: &'a DuplicationReport,
    path_to_group: &FxHashMap<&Path, usize>,
    group_count: usize,
) -> Vec<crate::duplication::CloneCoverage<'a>> {
    let mut coverages: Vec<crate::duplication::CloneCoverage<'a>> =
        std::iter::repeat_with(crate::duplication::CloneCoverage::default)
            .take(group_count)
            .collect();
    let mut per_group_instances: Vec<(usize, &'a fallow_types::duplication::CloneInstance)> =
        Vec::new();
    for group in &report.clone_groups {
        if group.instances.len() < MIN_CLONE_INSTANCES {
            continue;
        }
        per_group_instances.clear();
        for instance in &group.instances {
            if let Some(&group_idx) = path_to_group.get(instance.file.as_path()) {
                per_group_instances.push((group_idx, instance));
            }
        }
        if per_group_instances.is_empty() {
            continue;
        }
        per_group_instances.sort_by_key(|&(group_idx, _)| group_idx);
        for chunk in per_group_instances.chunk_by(|a, b| a.0 == b.0) {
            let group_idx = chunk[0].0;
            coverages[group_idx].add_group(
                chunk.iter().map(|&(_, instance)| instance),
                group.token_count,
            );
        }
    }
    coverages
}

fn wrap_group_findings(
    findings: Vec<ComplexityViolation>,
    input: &HealthGroupingInput<'_>,
) -> Vec<HealthFinding> {
    findings
        .into_iter()
        .map(|finding| HealthFinding::with_actions(finding, input.action_ctx))
        .collect()
}

fn wrap_group_hotspots(hotspots: Vec<HotspotEntry>, project_root: &Path) -> Vec<HotspotFinding> {
    hotspots
        .into_iter()
        .map(|hotspot| HotspotFinding::with_actions(hotspot, project_root))
        .collect()
}

fn group_actions_meta(input: &HealthGroupingInput<'_>) -> Option<HealthActionsMeta> {
    input
        .action_ctx
        .opts
        .omit_suppress_line
        .then(|| HealthActionsMeta {
            suppression_hints_omitted: true,
            reason: input
                .action_ctx
                .opts
                .omit_reason
                .unwrap_or("unspecified")
                .to_string(),
            scope: "health-findings".to_string(),
        })
}

/// Group data for the snapshot of a grouped run.
pub(super) fn snapshot_grouping(built: &BuiltHealthGrouping) -> fallow_output::SnapshotGrouping {
    fallow_output::SnapshotGrouping {
        grouped_by: built.grouping.mode.to_owned(),
        group_filter: built.grouping.filter.clone(),
        groups: built
            .vitals
            .iter()
            .map(|vitals| fallow_output::GroupSnapshot {
                key: vitals.key.clone(),
                files_analyzed: vitals.files_analyzed,
                vital_signs: vitals.vital_signs.clone(),
                counts: vitals.counts.clone(),
                score: vitals.health_score.as_ref().map(|score| score.score),
                grade: vitals
                    .health_score
                    .as_ref()
                    .map(|score| score.grade.to_string()),
                severity_critical_count: vitals.severity_critical_count,
                hotspot_count: vitals.hotspot_count,
            })
            .collect(),
    }
}

/// Compare each group against the same group key in the trend baseline.
///
/// Groups match by key, and only when the baseline was saved with the same
/// `--group-by` mode. When the baseline holds no usable group data, every
/// group gets `trend_status: no_group_baseline` and the run records one
/// `trend-group-baseline-unavailable` diagnostic. A group that the `--group`
/// selection of the baseline run left out also gets `no_group_baseline`,
/// because that run did not measure it. The project trend is not affected.
pub(super) fn apply_group_trends(
    built: &mut BuiltHealthGrouping,
    baseline: &vital_signs::TrendBaseline,
    config: &fallow_config::ResolvedConfig,
    quiet: bool,
) {
    let mode = built.grouping.mode;
    let stored = baseline
        .snapshot
        .groups
        .as_ref()
        .filter(|stored| stored.grouped_by == mode);
    let Some(stored) = stored else {
        let cause = if baseline.snapshot.groups.is_some() {
            "grouped-by-mismatch"
        } else {
            "snapshot-has-no-groups"
        };
        let kind = WorkspaceDiagnosticKind::TrendGroupBaselineUnavailable {
            cause: cause.to_owned(),
        };
        if !quiet {
            let diagnostic =
                WorkspaceDiagnostic::new(&config.root, baseline.path.clone(), kind.clone());
            errln!("note: {}", diagnostic.message);
        }
        super::diagnostics::record_health_diagnostic(config, Some(&baseline.path), kind);
        for group in &mut built.grouping.groups {
            group.trend_status = Some(GroupTrendStatus::NoGroupBaseline);
        }
        return;
    };
    let base = baseline.without_groups();
    let stored_selection = stored_group_selector(stored);
    let mut previous_by_key: FxHashMap<&str, &fallow_output::GroupSnapshot> =
        FxHashMap::with_capacity_and_hasher(stored.groups.len(), FxBuildHasher);
    for previous in &stored.groups {
        previous_by_key
            .entry(previous.key.as_str())
            .or_insert(previous);
    }
    for (group, vitals) in built.grouping.groups.iter_mut().zip(&built.vitals) {
        if let Some(previous) = previous_by_key.get(vitals.key.as_str()).copied() {
            group.trend = Some(vital_signs::compute_group_trend(
                &base,
                baseline.snapshots_loaded,
                previous,
                &vitals.vital_signs,
                &vitals.counts,
                vitals.health_score.as_ref(),
            ));
            group.trend_status = Some(GroupTrendStatus::Compared);
        } else {
            group.trend_status = Some(absent_group_status(&stored_selection, &vitals.key));
        }
    }
}

/// The `--group` selection of the baseline run.
enum StoredSelection {
    /// The baseline run kept every group.
    All,
    /// The baseline run kept only the groups this selector keeps.
    Filtered(GroupSelector),
    /// The stored patterns do not compile, so the groups that the baseline
    /// measured are not known.
    Unknown,
}

fn stored_group_selector(stored: &fallow_output::SnapshotGrouping) -> StoredSelection {
    match stored.group_filter.as_deref() {
        None => StoredSelection::All,
        Some(patterns) => GroupSelector::compile(patterns)
            .map_or(StoredSelection::Unknown, StoredSelection::Filtered),
    }
}

/// The trend status of a group that the baseline does not hold.
///
/// The group is new only when the baseline run kept its key. When the stored
/// selection left the key out, or cannot be read, the baseline did not
/// measure the group.
fn absent_group_status(selection: &StoredSelection, key: &str) -> GroupTrendStatus {
    match selection {
        StoredSelection::All => GroupTrendStatus::NewGroup,
        StoredSelection::Filtered(selector) if selector.keeps(key) => GroupTrendStatus::NewGroup,
        StoredSelection::Filtered(_) | StoredSelection::Unknown => {
            GroupTrendStatus::NoGroupBaseline
        }
    }
}

#[cfg(test)]
mod tests {
    use fallow_types::duplication::{CloneGroup, CloneInstance};

    use super::*;

    #[test]
    fn a_group_pattern_that_does_not_compile_is_an_error() {
        let nested = format!("{}b{}", "a{".repeat(130), "}".repeat(130));
        let error = KeyPattern::compile(&nested).err().unwrap_or_default();
        assert!(error.contains("invalid --group pattern"), "{error}");
    }

    fn selector(patterns: &[&str]) -> GroupSelector {
        let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
        GroupSelector::compile(&patterns).expect("valid patterns")
    }

    #[test]
    fn selector_keeps_exact_glob_and_negated_keys() {
        let exact = selector(&["@elastic/search-ml-ux"]);
        assert!(exact.keeps("@elastic/search-ml-ux"));
        assert!(!exact.keeps("@elastic/kibana-core"));

        let glob = selector(&["@elastic/search-*"]);
        assert!(glob.keeps("@elastic/search-ml-ux"));
        assert!(!glob.keeps("@elastic/kibana-core"));

        let negated = selector(&["!(unowned)"]);
        assert!(negated.keeps("@elastic/kibana-core"));
        assert!(!negated.keeps("(unowned)"));

        let both = selector(&["@elastic/*", "!@elastic/kibana-core"]);
        assert!(both.keeps("@elastic/search-ml-ux"));
        assert!(!both.keeps("@elastic/kibana-core"));
    }

    #[test]
    fn absent_group_is_new_only_when_the_stored_selection_kept_it() {
        let filtered = StoredSelection::Filtered(selector(&["@team/*"]));
        assert_eq!(
            absent_group_status(&filtered, "@team/c"),
            GroupTrendStatus::NewGroup
        );
        assert_eq!(
            absent_group_status(&filtered, "@other/d"),
            GroupTrendStatus::NoGroupBaseline
        );
        assert_eq!(
            absent_group_status(&StoredSelection::All, "@other/d"),
            GroupTrendStatus::NewGroup
        );
        assert_eq!(
            absent_group_status(&StoredSelection::Unknown, "@team/c"),
            GroupTrendStatus::NoGroupBaseline
        );
    }

    #[test]
    fn selector_matches_a_key_with_glob_characters_exactly() {
        let exact = selector(&["web-[staging]"]);
        assert!(exact.keeps("web-[staging]"));
    }

    #[test]
    fn selector_reports_positive_patterns_without_a_match() {
        let s = selector(&["@team/a", "@nobody/*", "!@team/b"]);
        assert_eq!(s.unmatched(&["@team/a", "@team/b"]), vec!["@nobody/*"]);
    }

    fn clone_instance(file: &str, start_line: usize, end_line: usize) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(file),
            start_line,
            end_line,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
            token_end: None,
        }
    }

    fn clone_group(instances: Vec<CloneInstance>) -> CloneGroup {
        CloneGroup {
            instances,
            token_count: 40,
            line_count: 10,
            similarity: None,
            ..Default::default()
        }
    }

    #[test]
    fn group_coverage_counts_only_the_lines_inside_the_group() {
        use crate::duplication::{CarriedCounters, CorpusTotals};

        let report = DuplicationReport {
            clone_groups: vec![clone_group(vec![
                clone_instance("/repo/a/x.ts", 1, 10),
                clone_instance("/repo/b/y.ts", 1, 10),
            ])],
            ..DuplicationReport::default()
        };
        let path_to_group: FxHashMap<&Path, usize> =
            std::iter::once((Path::new("/repo/a/x.ts"), 0)).collect();

        let stats = partition_clone_coverage(&report, &path_to_group, 1)
            .into_iter()
            .next()
            .expect("one group")
            .into_stats(
                CorpusTotals {
                    files: 1,
                    lines: 100,
                    tokens: 1000,
                },
                CarriedCounters::default(),
            );

        assert_eq!(stats.duplicated_lines, 10);
        assert_eq!(stats.clone_instances, 1);
        assert_eq!(stats.duplicated_tokens, 0);
        assert!((stats.duplication_percentage - 10.0).abs() < f64::EPSILON);
    }

    #[test]
    fn group_coverage_merges_overlapping_clones_and_skips_single_instances() {
        use crate::duplication::{CarriedCounters, CorpusTotals};

        let report = DuplicationReport {
            clone_groups: vec![
                clone_group(vec![
                    clone_instance("/repo/a/x.ts", 1, 10),
                    clone_instance("/repo/b/y.ts", 1, 10),
                ]),
                clone_group(vec![
                    clone_instance("/repo/a/x.ts", 5, 12),
                    clone_instance("/repo/b/z.ts", 1, 8),
                ]),
                clone_group(vec![clone_instance("/repo/a/x.ts", 50, 60)]),
            ],
            ..DuplicationReport::default()
        };
        let path_to_group: FxHashMap<&Path, usize> =
            std::iter::once((Path::new("/repo/a/x.ts"), 0)).collect();

        let stats = partition_clone_coverage(&report, &path_to_group, 1)
            .into_iter()
            .next()
            .expect("one group")
            .into_stats(
                CorpusTotals {
                    files: 1,
                    lines: 100,
                    tokens: 1000,
                },
                CarriedCounters::default(),
            );

        assert_eq!(stats.duplicated_lines, 12);
        assert_eq!(stats.clone_groups, 2);
    }

    #[test]
    fn invalid_glob_is_a_validation_error() {
        let error = validate_group_filter(&["src/[".to_owned()]).expect_err("invalid glob");
        assert!(error.contains("invalid --group pattern 'src/['"), "{error}");
    }

    struct TopDirResolver;

    impl HealthGroupResolver for TopDirResolver {
        fn mode_label(&self) -> &'static str {
            "directory"
        }

        fn group_of<'a>(&'a self, rel_path: &'a Path) -> crate::health::PathGroup<'a> {
            let key = rel_path
                .components()
                .next()
                .and_then(|c| c.as_os_str().to_str())
                .unwrap_or(crate::codeowners::UNOWNED_LABEL);
            crate::health::PathGroup {
                key,
                section_owners: None,
            }
        }
    }

    fn test_module(id: u32, lines: usize, cyclomatic: u16) -> ModuleInfo {
        let mut module = ModuleInfo::empty(FileId(id));
        module.line_offsets = vec![0; lines].into();
        module.complexity = vec![fallow_types::extract::FunctionComplexity {
            name: format!("fn_{id}"),
            is_private_member: false,
            context_named: None,
            line: 1,
            col: 0,
            cyclomatic,
            cognitive: cyclomatic,
            line_count: 10,
            param_count: 1,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            source_hash: None,
            contributions: Vec::new(),
            split_facts: None,
        }];
        module
    }

    fn test_finding(path: &str, name: &str, severity: FindingSeverity) -> ComplexityViolation {
        ComplexityViolation {
            path: PathBuf::from(path),
            name: name.to_owned(),
            line: 1,
            col: 0,
            cyclomatic: 25,
            standard_cyclomatic: None,
            cognitive: 20,
            line_count: 40,
            param_count: 2,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            react_hook_profile: None,
            exceeded: fallow_output::ExceededThreshold::Cyclomatic,
            effective_severity: None,
            severity,
            crap: None,
            mutation: None,
            coverage_pct: None,
            coverage_tier: None,
            coverage_source: None,
            inherited_from: None,
            component_rollup: None,
            contributions: Vec::new(),
            effective_thresholds: None,
            threshold_source: None,
            override_comment_line: None,
            max_file_lines: None,
        }
    }

    #[test]
    fn build_health_grouping_partitions_all_groups_and_shared_clones() {
        let root = Path::new("/repo");
        let path_a1 = PathBuf::from("/repo/pkg_a/one.ts");
        let path_a2 = PathBuf::from("/repo/pkg_a/two.ts");
        let path_b1 = PathBuf::from("/repo/pkg_b/three.ts");

        let modules = vec![
            test_module(0, 100, 10),
            test_module(1, 50, 20),
            test_module(2, 80, 6),
        ];
        let mut file_paths: FxHashMap<FileId, &PathBuf> = FxHashMap::default();
        file_paths.insert(FileId(0), &path_a1);
        file_paths.insert(FileId(1), &path_a2);
        file_paths.insert(FileId(2), &path_b1);

        let candidate_paths: FxHashSet<PathBuf> =
            [path_a1.clone(), path_a2.clone(), path_b1.clone()]
                .into_iter()
                .collect();

        let findings = vec![
            test_finding("/repo/pkg_a/one.ts", "f1", FindingSeverity::Critical),
            test_finding("/repo/pkg_b/three.ts", "f2", FindingSeverity::High),
            test_finding("/repo/pkg_a/two.ts", "f3", FindingSeverity::Moderate),
        ];
        let dup_report = DuplicationReport {
            clone_groups: vec![
                // Spans pkg_a and pkg_b: counts for both groups.
                clone_group(vec![
                    clone_instance("/repo/pkg_a/one.ts", 1, 10),
                    clone_instance("/repo/pkg_b/three.ts", 1, 10),
                ]),
                // Inside pkg_a only, overlapping lines 5..=12 on one.ts.
                clone_group(vec![
                    clone_instance("/repo/pkg_a/one.ts", 5, 12),
                    clone_instance("/repo/pkg_a/two.ts", 1, 8),
                ]),
            ],
            stats: crate::duplication::DuplicationStats {
                total_tokens: 1000,
                ..Default::default()
            },
            ..DuplicationReport::default()
        };
        let action_ctx = fallow_output::HealthActionContext {
            opts: fallow_output::HealthActionOptions::default(),
            max_cyclomatic_threshold: 20,
            max_cognitive_threshold: 15,
            max_crap_threshold: 30.0,
            crap_refactor_band: 50,
        };
        let input = HealthGroupingInput {
            modules: &modules,
            file_paths: &file_paths,
            score_output: None,
            file_scores: &[],
            findings: &findings,
            threshold_findings: &[],
            hotspots: &[],
            large_functions: &[],
            targets: &[],
            flags: fallow_types::flag_set!(HealthGroupingInputFlags {
                SCORE_REQUESTED: true,
                NEEDS_FILE_SCORES: false,
                NEEDS_HOTSPOTS: false,
                SHOW_VITAL_SIGNS: true,
            }),
            duplication_report: Some(&dup_report),
            action_ctx: &action_ctx,
            group_filter: None,
            top: None,
            lists: fallow_types::flag_set!(GroupListSections {
                FINDINGS: true,
                FILE_SCORES: true,
                HOTSPOTS: true,
                LARGE_FUNCTIONS: true,
                TARGETS: true,
            }),
        };

        let built = build_health_grouping(&TopDirResolver, root, &candidate_paths, &input);
        assert_eq!(built.grouping.groups.len(), 2);
        // Sorted by descending file count: pkg_a (2), pkg_b (1).
        let a = &built.grouping.groups[0];
        let b = &built.grouping.groups[1];
        assert_eq!(a.key, "pkg_a");
        assert_eq!(b.key, "pkg_b");
        assert_eq!(a.files_analyzed, 2);
        assert_eq!(b.files_analyzed, 1);
        assert_eq!(a.findings.len(), 2);
        assert_eq!(a.findings[0].name, "f1");
        assert_eq!(a.findings[1].name, "f3");
        assert_eq!(a.severity_critical_count, 1);
        assert_eq!(a.severity_moderate_count, 1);
        assert_eq!(b.findings.len(), 1);
        assert_eq!(b.findings[0].name, "f2");
        assert_eq!(b.severity_high_count, 1);

        // pkg_a duplicated lines: one.ts (1..=12 => 12) + two.ts (1..=8 => 8) = 20 / 150 lines.
        assert_eq!(built.vitals[0].counts.duplicated_lines, Some(20));
        assert_eq!(built.vitals[0].counts.total_lines, Some(150));
        // pkg_b duplicated lines: three.ts (1..=10 => 10) / 80 lines.
        assert_eq!(built.vitals[1].counts.duplicated_lines, Some(10));
        assert_eq!(built.vitals[1].counts.total_lines, Some(80));
    }
}
