//! Health coverage input resolution.

#![allow(
    clippy::print_stderr,
    reason = "human stderr note for auto-detected coverage is part of the CLI health contract"
)]

use std::path::Path;

use fallow_config::{ResolvedConfig, Severity};

use super::{HealthError, HealthExecutionOptions, scoring};

/// The `coverage-gaps` severity of a gap in `path`, with `overrides[].rules`
/// resolved for that path.
///
/// When the top-level rule is `off`, only the `--coverage-gaps` flag starts
/// the detector. An override cannot raise such a gap into the gate, so the
/// gap is `warn` unless an override sets `off` for its path. Fallow reports
/// the raised override as `override-rule-ineffective`.
pub(super) fn coverage_gap_severity(config: &ResolvedConfig, path: &Path) -> Severity {
    let overridden = if config.overrides.is_empty() {
        None
    } else {
        config.override_severity_for_path(path, |rules| rules.coverage_gaps)
    };
    match (config.rules.coverage_gaps, overridden) {
        (_, Some(Severity::Off)) => Severity::Off,
        (Severity::Off, _) => Severity::Warn,
        (_, Some(severity)) => severity,
        (base, None) => base,
    }
}

/// The severity that the coverage gap gate judges for a gap in `path`.
///
/// `--fail-on-issues` raises a configured `warn` to `error`, as it does for
/// every other rule. A gap that only the `--coverage-gaps` flag reports (the
/// top-level rule is `off`) stays `warn`.
pub(super) fn coverage_gap_gate_severity(
    config: &ResolvedConfig,
    path: &Path,
    fail_on_issues: bool,
) -> Severity {
    match coverage_gap_severity(config, path) {
        Severity::Warn if fail_on_issues && config.rules.coverage_gaps != Severity::Off => {
            Severity::Error
        }
        severity => severity,
    }
}

/// Whether a coverage gap can fail the gate: the top-level rule is `error`,
/// or it is `warn` and either `--fail-on-issues` or an override raises a
/// path to `error`.
fn can_gate_coverage_gaps(config: &ResolvedConfig, fail_on_issues: bool) -> bool {
    match config.rules.coverage_gaps {
        Severity::Error => true,
        Severity::Off => false,
        Severity::Warn => {
            fail_on_issues
                || config
                    .overrides
                    .iter()
                    .any(|entry| entry.rules.coverage_gaps == Some(Severity::Error))
        }
    }
}

pub(super) struct HealthCoverageSettings {
    pub(super) report_coverage_gaps: bool,
    pub(super) enforce_coverage_gaps: bool,
    pub(super) istanbul_coverage: Option<scoring::IstanbulCoverage>,
}

pub(super) fn prepare_health_coverage_settings(
    opts: &HealthExecutionOptions<'_>,
    config: &ResolvedConfig,
    file_paths: &rustc_hash::FxHashMap<crate::discover::FileId, &std::path::PathBuf>,
) -> Result<HealthCoverageSettings, HealthError> {
    let config_coverage_enabled = config.rules.coverage_gaps != Severity::Off;
    let report_coverage_gaps =
        opts.coverage_gaps || (opts.config_activates_coverage_gaps && config_coverage_enabled);
    let enforce_coverage_gaps =
        opts.enforce_coverage_gap_gate && can_gate_coverage_gaps(config, opts.gates.fail_on_issues);
    let istanbul_coverage = load_health_coverage(opts, config, file_paths)?;

    Ok(HealthCoverageSettings {
        report_coverage_gaps,
        enforce_coverage_gaps,
        istanbul_coverage,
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
            if !opts.quiet {
                eprintln!(
                    "note: using auto-detected coverage at {}; pass --coverage explicitly for deterministic CI scores",
                    auto_path.display()
                );
            }
            super::diagnostics::record_health_diagnostic(
                &config.root,
                Some(&auto_path),
                fallow_types::workspace::WorkspaceDiagnosticKind::CoverageAutoDetected,
            );
            Ok(Some(coverage))
        }
        Err(error) => {
            if !opts.quiet {
                eprintln!(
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
        .values()
        .filter_map(|path| {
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
                coverage_gaps: base,
                ..RulesConfig::default()
            },
            overrides: overridden
                .map(|severity| ConfigOverride {
                    files: vec!["src/**".to_owned()],
                    rules: PartialRulesConfig {
                        coverage_gaps: Some(severity),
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
                assert_eq!(coverage_gap_severity(&config, matched), expected, "{label}");
                let unmatched = if base == Severity::Off {
                    Severity::Warn
                } else {
                    base
                };
                assert_eq!(coverage_gap_severity(&config, other), unmatched, "{label}");

                let gates = base == Severity::Error
                    || (base == Severity::Warn && overridden == Some(Severity::Error));
                assert_eq!(can_gate_coverage_gaps(&config, false), gates, "{label}");
                // `--fail-on-issues` arms the gate for a configured `warn`,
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
                    coverage_gap_gate_severity(&config, matched, true),
                    promoted,
                    "{label}"
                );
                assert_eq!(
                    coverage_gap_gate_severity(&config, matched, false),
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
