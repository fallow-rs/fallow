//! Semantic verification before a fix.
use fallow_config::ResolvedConfig;
use fallow_output::ProgrammaticError;
use fallow_types::results::AnalysisResults;
use std::path::PathBuf;
/// Compose the hard error for a `fix` run whose type-aware pass could not run.
///
/// `fix` is the one surface that still stops here, so it is also the one place
/// a user can get stuck. The failure alone does not say that: it names neither
/// the ceiling that most often causes it nor the flag that continues without
/// semantic evidence. Both belong in the message, the way the transport error
/// carries its own install line.
pub fn type_aware_failure_message(error: &str) -> String {
    format!(
        "Type-aware analysis failed: {error}. Raise the per-request ceiling with \
         FALLOW_TYPE_AWARE_TIMEOUT_SECS (seconds, default 120) when the pass ran out of time, \
         or rerun with --no-type-aware to fix without semantic evidence, which removes more \
         because nothing confirmed the extra findings are unused."
    )
}

/// Stop a fix when the companion cannot verify the selected findings.
pub fn refine(
    config: &ResolvedConfig,
    results: &mut AnalysisResults,
    quiet: bool,
) -> Result<(), ProgrammaticError> {
    let projects = config
        .type_aware
        .projects
        .iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let outcome = match crate::refine_type_aware_results_with_config(
        config,
        results,
        &projects,
        &[],
        true,
        false,
        false,
    ) {
        Ok(outcome) => outcome,
        // `fix` deletes code, so it fails closed where the reporting
        // commands degrade. Degrading a report is conservative: the
        // syntactic set is a superset, so a gate only gets stricter. The
        // same superset applied by a mutating command is the opposite,
        // because the extra entries are exactly the ones a working
        // type-aware pass would have proven live and removed. Asking for
        // `--type-aware` on a command that removes code is asking for that
        // verification, so its absence must stop the run rather than widen
        // the deletion.
        Err(error) => {
            return Err(ProgrammaticError::new(
                type_aware_failure_message(&error.to_string()),
                2,
            ));
        }
    };
    if let Some(outcome) = outcome {
        if !quiet {
            for warning in &outcome.type_aware.warnings {
                use std::io::Write as _;
                let _ = writeln!(std::io::stderr(), "Type-aware: {warning}");
            }
        }
        let incomplete = outcome
            .type_aware
            .meta
            .identity
            .as_ref()
            .is_some_and(|identity| {
                identity.completeness != fallow_types::semantic::SemanticCompleteness::Complete
            });
        if config.type_aware.require == fallow_config::TypeAwareRequire::Complete && incomplete {
            return Err(ProgrammaticError::new(
                "Type-aware completeness is required, but at least one fix candidate was retained because semantic evidence was incomplete.",
                2,
            ));
        }
    }

    Ok(())
}
