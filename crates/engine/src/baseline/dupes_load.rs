//! Applies a saved duplication baseline to a report.
//!
//! The CLI and the typed runners of `fallow_api` share this step. Each caller
//! reads the file and reports the result in its own way.

use std::path::Path;

use fallow_output::{BaselineMode, BaselineScopeReasons, ScopeReason};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    BaselineFileKind, BaselineKind, BaselineStaleness, DuplicationBaselineData,
    classify_baseline_file, clone_group_fingerprint_key, clone_group_key, consume_baseline_key,
    legacy_clone_group_fingerprint_key,
};
use crate::{duplicates::DuplicationReport, saved_file::json_error_position};

/// The result of one duplication baseline that a run applied.
#[derive(Clone, Copy, Debug)]
pub struct AppliedDuplicationBaseline {
    /// This run's view of the file.
    pub staleness: BaselineStaleness,
    /// Which channels stop this run from judging the file.
    pub scope_reasons: BaselineScopeReasons,
    /// The mode that the file records.
    pub saved_mode: BaselineMode,
    /// The known command that saved the file, when it names one other than
    /// `dupes`.
    pub saved_by: Option<BaselineKind>,
    /// True when another command saved the file.
    ///
    /// Every field of this format has a serde default, so a foreign JSON
    /// object loads as zero clone groups. The `kind` of the file answers when
    /// the file carries one, and the keys answer for an older file.
    pub unrecognised_format: bool,
    /// True when the file has clone keys that older versions shared between
    /// unrelated groups.
    pub legacy_keys: bool,
    /// The comparison used line ranges or raw fragments as keys.
    pub used_legacy_fallback: bool,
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
) -> Result<AppliedDuplicationBaseline, String> {
    let content = &*super::v4_read::v3_view(content, BaselineKind::Dupes);
    let data = serde_json::from_str::<DuplicationBaselineData>(content)
        .map_err(|err| json_error_position(&err))?;
    let classified = classify_baseline_file(content, BaselineKind::Dupes);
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
        saved_mode: data.saved_mode(),
        saved_by: classified.saved_by(),
        unrecognised_format: !matches!(classified, BaselineFileKind::Own),
        legacy_keys: data.has_unparsed_collision_keys(),
        used_legacy_fallback: matches!(classified, BaselineFileKind::Own)
            && data.normalized_clone_fingerprints.is_empty()
            && data.entry_count() > 0,
    })
}

/// Which channels narrowed the duplication comparison below the whole project.
///
/// Deliberately narrower than the dead-code equivalent. `dupes` saves and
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
        .insert_if(config.production, ScopeReason::Production)
}

/// Filter a duplication report to only include clone groups not present in the baseline.
///
/// Baselines carrying `normalized_clone_fingerprints` compare on normalized
/// content plus instance count. Older raw fingerprints and location keys remain
/// supported as fallbacks.
pub fn filter_new_clone_groups(
    mut report: DuplicationReport,
    baseline: &DuplicationBaselineData,
    root: &Path,
) -> DuplicationReport {
    if !baseline.normalized_clone_fingerprints.is_empty() {
        let fingerprints =
            crate::duplicates::CloneFingerprintSet::from_groups(&report.clone_groups);
        let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
        for key in &baseline.normalized_clone_fingerprints {
            *remaining.entry(key.as_str()).or_insert(0) += 1;
        }
        report.clone_groups.retain(|group| {
            let key = clone_group_fingerprint_key(group, &fingerprints);
            !consume_baseline_key(&mut remaining, &key)
        });
    } else if baseline.clone_fingerprints.is_empty() {
        let baseline_keys: FxHashSet<&str> =
            baseline.clone_groups.iter().map(String::as_str).collect();
        report.clone_groups.retain(|g| {
            let key = clone_group_key(g, root);
            !baseline_keys.contains(key.as_str())
        });
    } else {
        let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
        for key in &baseline.clone_fingerprints {
            *remaining.entry(key.as_str()).or_insert(0) += 1;
        }
        report.clone_groups.retain(|group| {
            let key = legacy_clone_group_fingerprint_key(group);
            !consume_baseline_key(&mut remaining, &key)
        });
    }

    crate::duplicates::refresh_scoped_report(&mut report, root);

    report
}
