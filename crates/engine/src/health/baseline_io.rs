//! Health baseline filesystem IO.

#![allow(
    clippy::print_stderr,
    reason = "health baseline save/load preserves existing human stderr notes"
)]

use crate::baseline::{
    BaselineFile, BaselineKind, BaselineSettings, HealthBaselineData, HealthBaselineMode,
};

use super::HealthError;
use fallow_output::display_path;

pub(super) struct HealthBaselineSaveInput<'a> {
    pub(super) save_path: &'a std::path::Path,
    pub(super) findings: &'a [fallow_output::ComplexityViolation],
    pub(super) runtime_coverage_findings: &'a [fallow_output::RuntimeCoverageFinding],
    pub(super) targets: &'a [fallow_output::RefactoringTarget],
    pub(super) config_root: &'a std::path::Path,
    pub(super) cache_dir: &'a std::path::Path,
    pub(super) quiet: bool,
    pub(super) settings: BaselineSettings,
}

/// Save health baseline to disk.
pub(super) fn save_health_baseline(input: &HealthBaselineSaveInput<'_>) -> Result<(), HealthError> {
    let HealthBaselineSaveInput {
        save_path,
        findings,
        runtime_coverage_findings,
        targets,
        config_root,
        cache_dir,
        quiet,
        ref settings,
    } = *input;
    let mut file = BaselineFile::for_update(config_root, save_path, BaselineKind::Health)
        .map_err(|error| HealthError::message(error, 2))?;
    let mut baseline = HealthBaselineData::from_findings(
        findings,
        runtime_coverage_findings,
        targets,
        config_root,
    );
    baseline.settings = settings.clone();
    file.health = Some(baseline);
    match serde_json::to_string_pretty(&file) {
        Ok(json) => {
            match crate::write_guard::replace_file(
                save_path,
                json.as_bytes(),
                crate::write_guard::WriteTarget::Path,
            ) {
                Ok(()) => {}
                Err(e) if e.is_directory() => {
                    return Err(HealthError::message(
                        format!("failed to create health baseline directory: {e}"),
                        2,
                    ));
                }
                Err(e) => {
                    return Err(HealthError::message(
                        format!("failed to save health baseline: {e}"),
                        2,
                    ));
                }
            }
            if !quiet {
                eprintln!("Saved health baseline to {}", display_path(save_path));
            }
            crate::baseline_location::warn_if_in_cache_dir(save_path, cache_dir, config_root);
            Ok(())
        }
        Err(e) => Err(HealthError::message(
            format!("failed to serialize health baseline: {e}"),
            2,
        )),
    }
}

/// The baseline file of a run.
pub(super) struct HealthBaselineFile<'a> {
    pub(super) path: &'a std::path::Path,
    pub(super) root: &'a std::path::Path,
    /// The config that the command names, for the migration advice.
    pub(super) config_path: Option<&'a std::path::Path>,
}

pub(super) struct LoadedHealthBaseline {
    pub(super) data: HealthBaselineData,
    pub(super) staleness: fallow_output::BaselineStaleness,
}

/// Load and apply a health baseline, filtering findings to show only new ones.
///
/// `scope_reasons` names the channels that narrowed this run below the whole
/// project (a changed-file set, a diff, or workspace scoping). Staleness counts
/// are still reported for such runs, but `stale` stays false and no re-save
/// advice is printed: a baseline re-saved from a scoped run would carry only
/// the scoped findings and silently gut the gate.
pub(super) fn load_health_baseline(
    file: &HealthBaselineFile<'_>,
    findings: &mut Vec<fallow_output::ComplexityViolation>,
    flags: super::HealthExecutionFlags,
    settings: &BaselineSettings,
    scope_reasons: fallow_output::BaselineScopeReasons,
) -> Result<LoadedHealthBaseline, HealthError> {
    let HealthBaselineFile {
        path: baseline_path,
        root,
        config_path,
    } = *file;
    let quiet = flags.contains(super::HealthExecutionFlags::QUIET);
    let json = crate::saved_file::read_saved_file(root, baseline_path)
        .map_err(|e| HealthError::message(format!("failed to read health baseline: {e}"), 2))?;
    let shown = display_path(baseline_path);
    let not_applied = |error: String| {
        HealthError::message(
            format!("failed to apply health baseline {shown}: {error}"),
            2,
        )
    };
    let baseline = BaselineFile::parse(&json)
        .map_err(|error| {
            let detail = unupgradable_legacy_health_error(&json, baseline_path, root)
                .unwrap_or_else(|| {
                    BaselineFile::with_migration_path(&error, baseline_path, root, config_path)
                });
            HealthError::message(
                format!("failed to parse health baseline {shown}: {detail}"),
                2,
            )
        })?
        .health
        .ok_or_else(|| not_applied(BaselineFile::missing(BaselineKind::Health)))?;
    baseline.settings.check(settings).map_err(not_applied)?;
    let scope_reasons = scope_reasons.without(fallow_output::ScopeReason::Production);
    let baseline_entries = baseline.finding_entry_count();
    let before = findings.len();
    let compared = baseline.compare(
        std::mem::take(findings),
        root,
        HealthBaselineMode::Identity,
        flags.contains(super::HealthExecutionFlags::AUDIT_NEW_ONLY),
    );
    let overlap = compared.overlap;
    *findings = compared.new_findings;
    if !quiet {
        eprintln!("Comparing against health baseline: {shown}");
    }
    let counts = StalenessCounts {
        baseline_entries,
        matched_entries: overlap.matched,
        moved_entries: overlap.moved,
        tightenable_entries: overlap.tightenable,
        current_findings: before,
        unrecognised_format: false,
        scope_reasons,
    };
    // One finding is one function above a threshold, the unit of
    // `summary.functions_above_threshold`. A function can match more than one
    // baseline entry, so the entry counts do not give this number.
    let staleness = fallow_output::BaselineStaleness {
        remaining_findings: Some(findings.len()),
        ..staleness_from_counts(&counts)
    };
    if !quiet {
        BaselineKind::Health.warn_on_staleness(
            staleness_decision(&counts),
            baseline_path,
            baseline.saved_mode(),
            root,
        );
        if counts.moved_entries > 0 {
            eprintln!(
                "Note: {} baseline entr{} matched through a followed file move.",
                counts.moved_entries,
                if counts.moved_entries == 1 {
                    "y"
                } else {
                    "ies"
                },
            );
        }
    }
    Ok(LoadedHealthBaseline {
        data: baseline,
        staleness,
    })
}

/// Detect a legacy v3 health baseline that `fallow migrate v4` intentionally
/// leaves untouched (count-only or missing `file_lines_categories`) and return
/// direct recovery guidance instead of looping back to `fallow migrate v4`.
fn unupgradable_legacy_health_error(
    json: &str,
    baseline_path: &std::path::Path,
    root: &std::path::Path,
) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    if !BaselineFile::is_legacy_single_analysis_baseline(&value, BaselineKind::Health) {
        return None;
    }
    let fields = value.as_object()?;
    let missing_identities = fields
        .get("identity_finding_counts")
        .and_then(serde_json::Value::as_object)
        .is_none_or(serde_json::Map::is_empty);
    let reason = if missing_identities
        && (fields
            .get("finding_counts")
            .is_some_and(|v| v != &serde_json::json!({}))
            || fields
                .get("findings")
                .is_some_and(|v| v != &serde_json::json!([])))
    {
        "v3 count health baselines lack function identities and cannot be upgraded automatically"
    } else if !missing_identities
        && fields.get("file_lines_categories") != Some(&serde_json::Value::Bool(true))
    {
        "v3 health baselines without `file_lines_categories` have ambiguous categories and cannot be upgraded automatically"
    } else {
        return None;
    };
    let from_root = baseline_path.strip_prefix(root).is_ok()
        || dunce::canonicalize(baseline_path).is_ok_and(|path| path.starts_with(root));
    let prefix = if from_root {
        "From the project root, save"
    } else {
        "Save"
    };
    match crate::baseline::root_relative_arg(baseline_path, root) {
        Some(arg) => Some(format!(
            "{reason}. {prefix} a v4 identity baseline with `fallow health --save-baseline {arg}`, or remove `--baseline` (or pass `--no-baseline`) to run without it."
        )),
        None => Some(format!(
            "{reason}. {prefix} a new v4 identity baseline with `fallow health --save-baseline <path>`, or remove `--baseline` (or pass `--no-baseline`) to run without it."
        )),
    }
}

/// The shared staleness decision for this run's counts.
const fn staleness_decision(counts: &StalenessCounts) -> crate::baseline::BaselineStaleness {
    crate::baseline::BaselineStaleness {
        entries: counts.baseline_entries,
        matched: counts.matched_entries,
        current_findings: counts.current_findings,
        change_scoped: !counts.scope_reasons.is_empty(),
        less_complete: false,
    }
}

struct StalenessCounts {
    baseline_entries: usize,
    matched_entries: usize,
    moved_entries: usize,
    tightenable_entries: usize,
    /// Current findings present before baseline filtering. Zero means the run
    /// found nothing to compare, either because the project is clean or the
    /// scope was empty, so staleness cannot be judged and `stale` stays false.
    current_findings: usize,
    /// True when the file is another command's baseline rather than an empty
    /// health one: it names another command, or it names none and carries no key
    /// the health format writes.
    unrecognised_format: bool,
    /// Which channels narrowed this run. `change_scoped` is derived from it, so
    /// the boolean and the published array cannot disagree.
    scope_reasons: fallow_output::BaselineScopeReasons,
}

/// Staleness data for a loaded baseline that matched `matched_entries` of its
/// `baseline_entries` saved entries on this run.
fn staleness_from_counts(counts: &StalenessCounts) -> fallow_output::BaselineStaleness {
    let mut envelope = staleness_decision(counts).to_envelope(
        counts.moved_entries,
        counts.scope_reasons,
        counts.unrecognised_format,
    );
    envelope.tightenable_entries = Some(counts.tightenable_entries);
    envelope.gate_trips = crate::baseline::health_stale_baseline_gate_trips(
        counts.baseline_entries,
        counts.matched_entries,
        counts.tightenable_entries,
        !counts.scope_reasons.is_empty(),
    ) || counts.unrecognised_format;
    envelope
}

#[cfg(test)]
mod tests {
    use super::{StalenessCounts, staleness_from_counts};

    fn counts(baseline_entries: usize, matched_entries: usize) -> StalenessCounts {
        StalenessCounts {
            baseline_entries,
            matched_entries,
            moved_entries: 0,
            tightenable_entries: 0,
            current_findings: baseline_entries.max(1),
            unrecognised_format: false,
            scope_reasons: fallow_output::BaselineScopeReasons::empty(),
        }
    }

    #[test]
    fn staleness_below_threshold_is_not_flagged() {
        let staleness = staleness_from_counts(&counts(100, 76));
        assert_eq!(staleness.stale_entries, 24);
        assert!(!staleness.stale);
    }

    #[test]
    fn staleness_at_threshold_is_flagged() {
        let staleness = staleness_from_counts(&counts(100, 75));
        assert_eq!(staleness.stale_entries, 25);
        assert!(staleness.stale);
    }

    #[test]
    fn zero_overlap_is_flagged_as_fully_stale() {
        let staleness = staleness_from_counts(&counts(8, 0));
        assert_eq!(staleness.stale_entries, 8);
        assert!(staleness.stale);
    }

    #[test]
    fn empty_baseline_is_never_stale() {
        let staleness = staleness_from_counts(&counts(0, 0));
        assert_eq!(staleness.stale_entries, 0);
        assert!(!staleness.stale);
    }

    #[test]
    fn small_baselines_flag_meaningful_drift() {
        assert!(staleness_from_counts(&counts(4, 3)).stale);
        assert!(!staleness_from_counts(&counts(5, 4)).stale);
    }

    #[test]
    fn change_scoped_run_is_never_stale() {
        let staleness = staleness_from_counts(&StalenessCounts {
            scope_reasons: fallow_output::BaselineScopeReasons::empty()
                .with(fallow_output::ScopeReason::ChangedFiles),
            ..counts(8, 2)
        });
        assert_eq!(staleness.stale_entries, 6);
        assert!(staleness.change_scoped);
        assert!(!staleness.stale);
        assert_eq!(
            staleness.scope_reasons,
            fallow_output::BaselineScopeReasons::empty()
                .with(fallow_output::ScopeReason::ChangedFiles)
        );
    }

    #[test]
    fn an_unscoped_run_reports_no_scope_reasons() {
        let staleness = staleness_from_counts(&counts(8, 2));
        assert!(!staleness.change_scoped);
        assert!(staleness.scope_reasons.is_empty());
    }

    #[test]
    fn run_without_current_findings_is_never_stale() {
        let staleness = staleness_from_counts(&StalenessCounts {
            current_findings: 0,
            ..counts(8, 0)
        });
        assert_eq!(staleness.stale_entries, 8);
        assert!(!staleness.stale);
    }

    #[test]
    fn moved_entries_are_carried_through() {
        let staleness = staleness_from_counts(&StalenessCounts {
            moved_entries: 2,
            ..counts(10, 9)
        });
        assert_eq!(staleness.moved_entries, 2);
        assert!(!staleness.stale);
    }

    #[test]
    fn tightenable_entries_trip_the_gate_unless_change_scoped() {
        let unscoped = staleness_from_counts(&StalenessCounts {
            tightenable_entries: 1,
            ..counts(1, 1)
        });
        assert_eq!(unscoped.stale_entries, 0);
        assert_eq!(unscoped.tightenable_entries, Some(1));
        assert!(!unscoped.stale);
        assert!(unscoped.gate_trips);

        let scoped = staleness_from_counts(&StalenessCounts {
            tightenable_entries: 1,
            scope_reasons: fallow_output::BaselineScopeReasons::empty()
                .with(fallow_output::ScopeReason::ChangedFiles),
            ..counts(1, 1)
        });
        assert_eq!(scoped.tightenable_entries, Some(1));
        assert!(!scoped.gate_trips);
    }

    #[test]
    fn moved_identity_downgrade_after_prune_trips_stale_gate_in_identity_mode() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old_path = root.join("src/old.ts");
        let new_path = root.join("src/new.ts");
        let make = |path: std::path::PathBuf, severity| fallow_output::ComplexityViolation {
            path,
            name: "parseConfig".to_owned(),
            line: 1,
            col: 0,
            cyclomatic: 25,
            cognitive: 25,
            line_count: 40,
            exceeded: fallow_output::ExceededThreshold::Cyclomatic,
            severity,
            ..Default::default()
        };
        let saved = [make(old_path, fallow_output::FindingSeverity::High)];
        let baseline = crate::baseline::HealthBaselineData::from_findings(&saved, &[], &[], root);
        let settings = baseline.settings.clone();
        let initial_json = serde_json::json!({"version":4,"health":baseline}).to_string();
        let baseline_path = root.join("health-baseline.json");
        std::fs::write(&baseline_path, initial_json).unwrap();

        // Lower moved finding to moderate and load in identity mode.
        let mut moved_moderate = vec![make(new_path, fallow_output::FindingSeverity::Moderate)];
        let loaded = super::load_health_baseline(
            &super::HealthBaselineFile {
                path: &baseline_path,
                root,
                config_path: None,
            },
            &mut moved_moderate,
            crate::health::HealthExecutionFlags::QUIET,
            &settings,
            fallow_output::BaselineScopeReasons::empty(),
        )
        .unwrap();
        assert_eq!(loaded.staleness.baseline_entries, 1);
        assert_eq!(loaded.staleness.matched_entries, 1);
        assert_eq!(loaded.staleness.stale_entries, 0);
        assert_eq!(loaded.staleness.tightenable_entries, Some(1));
        assert!(loaded.staleness.gate_trips);
    }
}
