//! Health coverage input resolution.

use crate::health::{HealthExecutionFlags, HealthGateFlags};
use std::path::Path;
use std::time::Instant;

use fallow_config::{ResolvedConfig, Severity};
use rayon::prelude::*;

use super::{HealthError, HealthExecutionOptions, scoring};

/// The coverage severity of a gap in `path`, with `overrides[].rules`
/// resolved for that path.
///
/// The flag or an explicit selection enables an unset rule at warn.
/// An explicit off takes precedence. An override cannot raise such a gap into the gate, so the
/// gap is `warn` unless an override sets `off` for its path. Fallow reports
/// the raised override as `override-rule-ineffective`.
pub(super) fn coverage_gap_severity(
    config: &ResolvedConfig,
    path: &Path,
    export: bool,
) -> Severity {
    use fallow_types::rules::Rule;
    let rule = if export {
        Rule::UntestedExport
    } else {
        Rule::UntestedFile
    };
    if config.rules.explicitly_disabled.contains(rule) {
        return Severity::Off;
    }
    let overridden = if config.overrides.is_empty() {
        None
    } else {
        config.override_severity_for_path(
            path,
            if export {
                |rules| rules.untested_export
            } else {
                |rules| rules.untested_file
            },
        )
    };
    let base = if export {
        config.rules.untested_export
    } else {
        config.rules.untested_file
    };
    match (base, overridden) {
        (_, Some(Severity::Off)) => Severity::Off,
        (Severity::Off, _) => Severity::Warn,
        (_, Some(severity)) => severity,
        (base, None) => base,
    }
}

/// The severity that the coverage gap gate judges for a gap in `path`.
///
/// `--fail-on-findings` raises a configured `warn` to `error`, as it does for
/// every other rule. A gap that only the `--coverage-gaps` flag or an explicit
/// selection reports (the top-level rule is `off`) stays `warn`.
pub(super) fn coverage_gap_gate_severity(
    config: &ResolvedConfig,
    path: &Path,
    export: bool,
    fail_on_findings: bool,
) -> Severity {
    let base = if export {
        config.rules.untested_export
    } else {
        config.rules.untested_file
    };
    match coverage_gap_severity(config, path, export) {
        Severity::Warn if fail_on_findings && base != Severity::Off => Severity::Error,
        severity => severity,
    }
}

/// Whether a coverage gap can fail the gate: the top-level rule is `error`,
/// or it is `warn` and either `--fail-on-findings` or an override raises a
/// path to `error`.
fn can_gate_coverage_gaps(config: &ResolvedConfig, fail_on_findings: bool) -> bool {
    [false, true].into_iter().any(|export| {
        let level = if export {
            config.rules.untested_export
        } else {
            config.rules.untested_file
        };
        level == Severity::Error
            || (level == Severity::Warn
                && (fail_on_findings
                    || config.overrides.iter().any(|entry| {
                        (if export {
                            entry.rules.untested_export
                        } else {
                            entry.rules.untested_file
                        }) == Some(Severity::Error)
                    })))
    })
}

pub(super) struct HealthCoverageSettings {
    pub(super) report_coverage_gaps: bool,
    pub(super) enforce_coverage_gaps: bool,
    pub(super) istanbul_coverage: Option<scoring::IstanbulCoverage>,
    pub(super) coverage_ms: f64,
}

pub(super) fn prepare_health_coverage_settings(
    opts: &HealthExecutionOptions<'_>,
    config: &ResolvedConfig,
    file_paths: &rustc_hash::FxHashMap<crate::discover::FileId, &std::path::PathBuf>,
) -> Result<HealthCoverageSettings, HealthError> {
    let coverage = fallow_types::rules::rule_group("coverage-gaps").unwrap_or_default();
    let selected = opts
        .selection
        .selected()
        .intersection(coverage)
        .difference(config.rules.explicitly_disabled);
    let config_coverage_enabled = config.rules.untested_file != Severity::Off
        || config.rules.untested_export != Severity::Off;
    let report_coverage_gaps = !selected.is_empty()
        && (opts.flags.contains(HealthExecutionFlags::COVERAGE_GAPS)
            || !opts.selection.explicit().intersection(coverage).is_empty()
            || (opts
                .flags
                .contains(HealthExecutionFlags::CONFIG_ACTIVATES_COVERAGE_GAPS)
                && config_coverage_enabled));
    let enforce_coverage_gaps = opts
        .flags
        .contains(HealthExecutionFlags::ENFORCE_COVERAGE_GAP_GATE)
        && can_gate_coverage_gaps(
            config,
            opts.gates.flags.contains(HealthGateFlags::FAIL_ON_FINDINGS),
        );
    let coverage_start = Instant::now();
    let istanbul_coverage = load_health_coverage(opts, config, file_paths)?;
    let coverage_ms = coverage_start.elapsed().as_secs_f64() * 1000.0;

    Ok(HealthCoverageSettings {
        report_coverage_gaps,
        enforce_coverage_gaps,
        istanbul_coverage,
        coverage_ms,
    })
}

fn load_health_coverage(
    opts: &HealthExecutionOptions<'_>,
    config: &ResolvedConfig,
    file_paths: &rustc_hash::FxHashMap<crate::discover::FileId, &std::path::PathBuf>,
) -> Result<Option<scoring::IstanbulCoverage>, HealthError> {
    if let Some(coverage_path) = opts.coverage_inputs.coverage {
        let discovered_sources = (!opts.coverage_inputs.coverage_relocated)
            .then(|| discovered_regular_sources(file_paths, &config.root));
        return match scoring::load_istanbul_coverage_for_sources(
            coverage_path,
            opts.coverage_inputs.coverage_root,
            Some(&config.root),
            discovered_sources.as_ref(),
            opts.coverage_inputs.coverage_relocated,
        ) {
            Ok(coverage) => Ok(Some(coverage)),
            // The relocated (audit base-worktree) pass may have been handed a
            // file the head pass only auto-detected and loads leniently below;
            // failing hard here would turn lenient auto-detection into an
            // audit error. Explicit user coverage still fails loudly: the
            // head pass loads the same file strictly.
            Err(_) if opts.coverage_inputs.coverage_relocated => Ok(None),
            Err(e) => Err(HealthError::message(
                fallow_config::outside_value_error(&config.root, "health.coverage", coverage_path)
                    .unwrap_or_else(|| format!("coverage: {e}")),
                2,
            )),
        };
    }

    let Some(auto_path) = scoring::auto_detect_coverage(&config.root) else {
        return Ok(None);
    };
    let discovered_sources = (!opts.coverage_inputs.coverage_relocated)
        .then(|| discovered_regular_sources(file_paths, &config.root));
    let loaded = scoring::load_istanbul_coverage_for_sources(
        &auto_path,
        opts.coverage_inputs.coverage_root,
        Some(&config.root),
        discovered_sources.as_ref(),
        opts.coverage_inputs.coverage_relocated,
    );
    // Quiet-gated like every other health note, rather than gated on `CI`
    // being set. The old guard printed the line only where stderr is discarded
    // by the consumer and hid it from the human who could act on it; the
    // machine surface is the diagnostic below (issue #2689). The note follows
    // the load, so it never claims a map was used when CRAP fell back to
    // static estimates (issue #3564).
    match loaded {
        Ok(coverage) => {
            if !opts.flags.contains(HealthExecutionFlags::QUIET) {
                errln!(
                    "note: using auto-detected coverage at {}; pass --coverage explicitly for deterministic CI scores",
                    auto_path.display()
                );
            }
            super::diagnostics::record_health_diagnostic(
                config,
                Some(&auto_path),
                fallow_types::workspace::WorkspaceDiagnosticKind::CoverageAutoDetected,
            );
            Ok(Some(coverage))
        }
        Err(error) => {
            if !opts.flags.contains(HealthExecutionFlags::QUIET) {
                errln!(
                    "note: ignored auto-detected coverage: {error}; CRAP scores use static estimates"
                );
            }
            Ok(None)
        }
    }
}

fn discovered_regular_sources(
    file_paths: &rustc_hash::FxHashMap<crate::discover::FileId, &std::path::PathBuf>,
    project_root: &std::path::Path,
) -> rustc_hash::FxHashSet<std::path::PathBuf> {
    let Ok(canonical_root) = dunce::canonicalize(project_root) else {
        return rustc_hash::FxHashSet::default();
    };
    file_paths
        .par_iter()
        .filter_map(|(_, path)| {
            let canonical = dunce::canonicalize(path).ok()?;
            if !canonical.starts_with(&canonical_root) {
                return None;
            }
            std::fs::metadata(&canonical)
                .ok()?
                .is_file()
                .then_some(canonical)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_config::{ConfigOverride, FallowConfig, PartialRulesConfig, RulesConfig, Severity};

    use super::{can_gate_coverage_gaps, coverage_gap_gate_severity, coverage_gap_severity};

    const SEVERITIES: [Severity; 3] = [Severity::Off, Severity::Warn, Severity::Error];

    fn config(base: Severity, overridden: Option<Severity>) -> fallow_config::ResolvedConfig {
        FallowConfig {
            rules: RulesConfig {
                untested_file: base,
                ..RulesConfig::default()
            },
            overrides: overridden
                .map(|severity| ConfigOverride {
                    files: vec!["src/**".to_owned()],
                    rules: PartialRulesConfig {
                        untested_file: Some(severity),
                        ..PartialRulesConfig::default()
                    },
                })
                .into_iter()
                .collect(),
            ..FallowConfig::default()
        }
        .resolve(
            "/project".into(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    }

    #[test]
    fn gap_severity_and_gate_follow_the_override_of_the_path() {
        let matched = Path::new("/project/src/a.ts");
        let other = Path::new("/project/lib/a.ts");
        for base in SEVERITIES {
            for overridden in [
                None,
                Some(Severity::Off),
                Some(Severity::Warn),
                Some(Severity::Error),
            ] {
                let config = config(base, overridden);
                let expected = match (base, overridden) {
                    (_, Some(Severity::Off)) => Severity::Off,
                    (Severity::Off, _) => Severity::Warn,
                    (_, Some(severity)) => severity,
                    (base, None) => base,
                };
                let label = format!("base {base:?}, override {overridden:?}");
                assert_eq!(
                    coverage_gap_severity(&config, matched, false),
                    expected,
                    "{label}"
                );
                let unmatched = if base == Severity::Off {
                    Severity::Warn
                } else {
                    base
                };
                assert_eq!(
                    coverage_gap_severity(&config, other, false),
                    unmatched,
                    "{label}"
                );

                let gates = base == Severity::Error
                    || (base == Severity::Warn && overridden == Some(Severity::Error));
                assert_eq!(can_gate_coverage_gaps(&config, false), gates, "{label}");
                // `--fail-on-findings` arms the gate for a configured `warn`,
                // and never for a rule that is `off`.
                assert_eq!(
                    can_gate_coverage_gaps(&config, true),
                    base != Severity::Off,
                    "{label}"
                );
                let promoted = match (base, expected) {
                    (Severity::Off, severity) => severity,
                    (_, Severity::Warn) => Severity::Error,
                    (_, severity) => severity,
                };
                assert_eq!(
                    coverage_gap_gate_severity(&config, matched, false, true),
                    promoted,
                    "{label}"
                );
                assert_eq!(
                    coverage_gap_gate_severity(&config, matched, false, false),
                    expected,
                    "{label}"
                );
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn auto_detection_skips_a_coverage_link_out_of_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(root.join(".nyc_output")).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("coverage-final.json"), "{}").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("coverage")).expect("link");
        std::os::unix::fs::symlink(
            outside.join("coverage-final.json"),
            root.join(".nyc_output/coverage-final.json"),
        )
        .expect("link");

        assert_eq!(super::scoring::auto_detect_coverage(&root), None);

        std::fs::remove_file(root.join(".nyc_output/coverage-final.json")).expect("remove");
        std::fs::write(root.join(".nyc_output/coverage-final.json"), "{}").expect("write");
        assert_eq!(
            super::scoring::auto_detect_coverage(&root),
            Some(root.join(".nyc_output/coverage-final.json"))
        );
    }
}
