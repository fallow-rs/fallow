//! Applies a saved duplication baseline to a report.
//!
//! The CLI and the typed runners of `fallow_engine::programmatic` share this step. Each caller
//! reads the file and reports the result in its own way.

use std::path::Path;

use super::{
    BaselineFile, BaselineKind, BaselineSettings, BaselineStaleness, DuplicationBaselineData,
    clone_group_fingerprint_key, consume_baseline_key,
};
use crate::duplication::DuplicationReport;
use fallow_output::{BaselineMode, BaselineScopeReasons, ScopeReason};
use rustc_hash::FxHashMap;

/// The result of one duplication baseline that a run applied.
#[derive(Clone, Copy, Debug)]
pub struct AppliedDuplicationBaseline {
    /// This run's view of the file.
    pub staleness: BaselineStaleness,
    /// Which channels stop this run from judging the file.
    pub scope_reasons: BaselineScopeReasons,
    /// The mode that the file records.
    pub saved_mode: BaselineMode,
}

/// Hide the clone groups of a saved duplication baseline in `report`.
///
/// `content` is the text of the file. `scope_reasons` names the channels of
/// this run that narrow the comparison, see
/// [`duplication_comparison_scope_reasons`].
///
/// # Errors
///
/// Returns the parse error, with its position, when `content` is not a
/// duplication baseline.
pub fn apply_duplication_baseline(
    report: &mut DuplicationReport,
    content: &str,
    root: &Path,
    scope_reasons: BaselineScopeReasons,
    settings: &BaselineSettings,
) -> Result<AppliedDuplicationBaseline, String> {
    let data = BaselineFile::parse(content)?
        .duplication
        .ok_or_else(|| BaselineFile::missing(BaselineKind::Duplication))?;
    data.settings.check(settings)?;
    let scope_reasons = scope_reasons.without(ScopeReason::Production);
    let before = report.clone_groups.len();
    *report = filter_new_clone_groups(std::mem::take(report), &data, root);
    let matched = before.saturating_sub(report.clone_groups.len());
    Ok(AppliedDuplicationBaseline {
        staleness: BaselineStaleness {
            entries: data.entry_count(),
            matched,
            current_findings: before,
            change_scoped: !scope_reasons.is_empty(),
            less_complete: false,
        },
        scope_reasons,
        saved_mode: BaselineMode {
            production: settings.production(),
            include_entry_exports: false,
        },
    })
}

/// Which channels narrowed the duplication comparison below the whole project.
///
/// Deliberately narrower than the dead-code equivalent. `duplication` saves and
/// compares the baseline BEFORE the report filters run, so `--workspace`,
/// `--changed-workspaces`, `--diff-file` and the positional `[PATH]` scope
/// narrow only the rendered report: the comparison, and a re-save, still cover
/// the whole project and their staleness reading is honest. Only the two
/// channels that narrow the analysis itself count here: a resolved changed-file
/// set, which selects the focused analysis, and production mode, which drops
/// test, story and dev files at discovery.
///
/// `focused_on_changed_files` is true when a changed-file set selected the
/// focused analysis. It is reported as `changed-files`, because the flag is
/// gone by this point. `change_scoped` derives from the returned set.
#[must_use]
pub fn duplication_comparison_scope_reasons(
    config: &fallow_config::ResolvedConfig,
    focused_on_changed_files: bool,
) -> BaselineScopeReasons {
    BaselineScopeReasons::empty()
        .insert_if(focused_on_changed_files, ScopeReason::ChangedFiles)
        .insert_if(config.production(), ScopeReason::Production)
}

/// Filter a duplication report to only include clone groups not present in the baseline.
///
pub fn filter_new_clone_groups(
    mut report: DuplicationReport,
    baseline: &DuplicationBaselineData,
    root: &Path,
) -> DuplicationReport {
    let fingerprints = crate::duplication::CloneFingerprintSet::from_groups(&report.clone_groups);
    let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
    for key in &baseline.normalized_clone_fingerprints {
        *remaining.entry(key.as_str()).or_insert(0) += 1;
    }
    report.clone_groups.retain(|group| {
        let key = clone_group_fingerprint_key(group, &fingerprints);
        !consume_baseline_key(&mut remaining, &key)
    });
    crate::duplication::refresh_scoped_report(&mut report, root);

    report
}
