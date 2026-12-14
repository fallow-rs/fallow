//! Applies a saved duplication baseline to a report.
//!
//! The CLI and the typed runners of `fallow_api` share this step. Each caller
//! reads the file and reports the result in its own way.

use std::path::Path;

use fallow_output::{BaselineMode, BaselineScopeReasons, ScopeReason};
use rustc_hash::FxHashMap;

use super::{
    BaselineFileKind, BaselineKind, BaselineStaleness, DuplicationBaselineData,
    classify_baseline_value, clone_group_fingerprint_key, consume_baseline_key,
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
    config: &fallow_config::DuplicatesConfig,
) -> Result<AppliedDuplicationBaseline, String> {
    let value = serde_json::from_str::<serde_json::Value>(content)
        .map_err(|err| json_error_position(&err))?;
    let classified = classify_baseline_value(&value, BaselineKind::Dupes);
    let legacy = matches!(classified, BaselineFileKind::Unrecognised)
        && (value.get("clone_groups").is_some() || value.get("clone_fingerprints").is_some());
    let data = serde_json::from_str::<DuplicationBaselineData>(content)
        .map_err(|err| json_error_position(&err))?;
    if matches!(classified, BaselineFileKind::Own) || legacy {
        data.check_settings(config)?;
    }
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
    }

    crate::duplicates::refresh_scoped_report(&mut report, root);

    report
}
