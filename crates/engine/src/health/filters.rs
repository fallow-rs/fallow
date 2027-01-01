//! Scope and diff filters for health output sections.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, Severity};
use fallow_output::{
    ComplexityViolation, CoverageGaps, HotspotEntry, LargeFunctionEntry, RefactoringTarget,
};
use fallow_types::discover::DiscoveredFile;
use rustc_hash::FxHashSet;

use super::coverage_settings::{coverage_gap_gate_severity, coverage_gap_severity};
use super::scoring;

/// Drop complexity findings whose function body span does NOT overlap any
/// added line in the supplied diff. The function spans
/// `[line..=line + line_count - 1]`: a hotspot that starts before the
/// diff but extends into a touched line counts as overlap. `line_count`
/// of zero collapses to `[line..=line]` so older fixture rows without
/// extents do not silently match every diff.
///
/// Paths are keyed against the diff's own base (the repository toplevel for
/// `git diff` output), which differs from `root` whenever the analysis root
/// sits below it. Paths that cannot be expressed relative to that base are
/// retained rather than silently dropped: surfacing an unfilterable path is
/// better than hiding it.
pub(super) fn filter_complexity_findings_by_diff(
    findings: &mut Vec<ComplexityViolation>,
    diff_index: &fallow_output::DiffIndex,
    root: &Path,
) {
    findings.retain(|finding| {
        unit_overlaps_diff(
            diff_index,
            root,
            (&finding.path, finding.line, finding.line_count),
        )
    });
}

/// Whether the diff adds a line in the body of a unit, given as its path,
/// start line and line count. A path outside the diff root is kept.
pub(super) fn unit_overlaps_diff(
    diff_index: &fallow_output::DiffIndex,
    root: &Path,
    (path, line, line_count): (&Path, u32, u32),
) -> bool {
    let Some(rel) = diff_index.key_for(path, root) else {
        return true;
    };
    diff_index.range_overlaps_added(
        &rel,
        u64::from(line),
        finding_body_end_line(line, line_count),
    )
}

/// Return true when `diff_index` touches `path` or cannot resolve a key for it.
pub(super) fn diff_keeps_path(
    diff_index: &fallow_output::DiffIndex,
    path: &Path,
    root: &Path,
) -> bool {
    match diff_index.key_for(path, root) {
        Some(rel) => diff_index.touches_file(&rel),
        None => true,
    }
}

/// Drop hotspot entries whose file is not touched by the supplied diff.
pub(super) fn filter_hotspots_by_diff(
    hotspots: &mut Vec<HotspotEntry>,
    diff_index: &fallow_output::DiffIndex,
    root: &Path,
) {
    hotspots.retain(|hotspot| diff_keeps_path(diff_index, &hotspot.path, root));
}

/// Drop refactoring targets whose file is not touched by the diff.
pub(super) fn filter_refactoring_targets_by_diff(
    targets: &mut Vec<RefactoringTarget>,
    diff_index: &fallow_output::DiffIndex,
    root: &Path,
) {
    targets.retain(|target| match diff_index.key_for(&target.path, root) {
        Some(rel) => diff_index.touches_file(&rel),
        None => true,
    });
}

/// Drop large-function entries whose body span does NOT overlap any added line
/// in the supplied diff.
pub(super) fn filter_large_functions_by_diff(
    entries: &mut Vec<LargeFunctionEntry>,
    diff_index: &fallow_output::DiffIndex,
    root: &Path,
) {
    entries.retain(|entry| {
        let Some(rel) = diff_index.key_for(&entry.path, root) else {
            return true;
        };
        diff_index.range_overlaps_added(
            &rel,
            u64::from(entry.line),
            finding_body_end_line(entry.line, entry.line_count),
        )
    });
}

pub(super) fn collect_candidate_paths(
    files: &[DiscoveredFile],
    config: &ResolvedConfig,
    changed_files: Option<&FxHashSet<PathBuf>>,
    ws_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    ignore_set: &globset::GlobSet,
) -> FxHashSet<PathBuf> {
    let capacity = changed_files.map_or(files.len(), |changed| files.len().min(changed.len()));
    let mut candidates = FxHashSet::with_capacity_and_hasher(capacity, rustc_hash::FxBuildHasher);
    candidates.extend(
        files
            .iter()
            .filter(|file| {
                path_in_health_scope(&file.path, config, changed_files, ws_roots, ignore_set)
            })
            .map(|file| file.path.clone()),
    );
    candidates
}

pub(super) fn filter_files_to_paths(
    files: &[DiscoveredFile],
    candidate_paths: &FxHashSet<PathBuf>,
) -> Vec<DiscoveredFile> {
    files
        .iter()
        .filter(|file| candidate_paths.contains(&file.path))
        .cloned()
        .collect()
}

fn path_in_health_scope(
    path: &Path,
    config: &ResolvedConfig,
    changed_files: Option<&FxHashSet<PathBuf>>,
    ws_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    ignore_set: &globset::GlobSet,
) -> bool {
    if let Some(changed) = changed_files
        && !changed.contains(path)
    {
        return false;
    }
    if let Some(ws) = ws_roots
        && !ws.contains(path)
    {
        return false;
    }
    if !ignore_set.is_empty() {
        let relative = path.strip_prefix(&config.root).unwrap_or(path);
        if ignore_set.is_match(relative) {
            return false;
        }
    }
    true
}

#[expect(
    clippy::too_many_arguments,
    reason = "each argument narrows the gaps or sets their severity"
)]
pub(super) fn filter_coverage_gaps(
    coverage_gaps: &mut CoverageGaps,
    runtime_paths: &mut Vec<PathBuf>,
    config: &ResolvedConfig,
    changed_files: Option<&FxHashSet<PathBuf>>,
    ws_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    ignore_set: &globset::GlobSet,
    fail_on_findings: bool,
) {
    // An `off` override exempts the file as the file suppression comment
    // does: the file also leaves the file coverage ratio.
    let keep = |path: &Path, export| {
        path_in_health_scope(path, config, changed_files, ws_roots, ignore_set)
            && coverage_gap_severity(config, path, export) != Severity::Off
    };
    runtime_paths.retain(|path| keep(path, false));
    let level = |path: &Path, export| {
        use fallow_types::output_dead_code::EffectiveSeverity;
        if !path_in_health_scope(path, config, changed_files, ws_roots, ignore_set) {
            return None;
        }
        match coverage_gap_gate_severity(config, path, export, fail_on_findings) {
            Severity::Off => None,
            Severity::Warn => Some(EffectiveSeverity::Warn),
            Severity::Error => Some(EffectiveSeverity::Error),
        }
    };
    coverage_gaps.files.retain_mut(|item| {
        item.effective_severity = level(&item.file.path, false);
        item.effective_severity.is_some()
    });
    coverage_gaps.exports.retain_mut(|item| {
        item.effective_severity = level(&item.export.path, true);
        item.effective_severity.is_some()
    });
    coverage_gaps
        .mocked_seams
        .retain(|item| keep(&item.seam.importer, false));

    runtime_paths.sort();
    runtime_paths.dedup();

    let runtime_files = runtime_paths.len();
    let untested_files = coverage_gaps.files.len();
    let covered_files = runtime_files.saturating_sub(untested_files);
    coverage_gaps.summary = scoring::build_coverage_summary(
        runtime_files,
        covered_files,
        untested_files,
        coverage_gaps.exports.len(),
        coverage_gaps.mocked_seams.len(),
    );
}

const fn finding_body_end_line(line: u32, line_count: u32) -> u64 {
    let start = line as u64;
    if line_count == 0 {
        start
    } else {
        start + line_count as u64 - 1
    }
}
