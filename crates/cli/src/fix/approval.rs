//! CLI config and semantic companion adapters for the fix runner.
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::ResolvedConfig;
use fallow_engine::programmatic::{FixApproval, ProgrammaticError};
use fallow_types::results::AnalysisResults;

use super::{FixFlags, FixOptions, FixScope};

pub(super) fn read(path: &Path) -> io::Result<FixApproval> {
    const MAX_PLAN_BYTES: u64 = 64 * 1024 * 1024;
    let bytes = if path == Path::new("-") {
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(MAX_PLAN_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_PLAN_BYTES {
            return Err(io::Error::other("The fix plan exceeds 64 MiB"));
        }
        bytes
    } else {
        fallow_io::read_guard::read_bytes_bounded(path, MAX_PLAN_BYTES).map_err(io::Error::other)?
    };
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) fn error(opts: &FixOptions<'_>, reason: &dyn std::fmt::Display) -> ExitCode {
    crate::error::emit_input_error(
        &format!(
            "Cannot use this fix plan. {reason}. No fixes were written. Run `fallow fix --dry-run --format json` again with the same scope and review the new plan."
        ),
        opts.output,
    )
}

impl<'a> From<&'a crate::cli_args::Cli> for FixScope<'a> {
    fn from(cli: &'a crate::cli_args::Cli) -> Self {
        Self {
            path: None,
            workspace: cli.workspace.as_deref(),
            changed_workspaces: cli.changed_workspaces.as_deref(),
            changed_since: cli.changed_since.as_deref(),
            no_package_baselines: cli.no_package_baselines,
        }
    }
}

/// Compose the hard error for a `fix` run whose type-aware pass could not run.
///
/// `fix` is the one surface that still stops here, so it is also the one place
/// a user can get stuck. The failure alone does not say that: it names neither
/// the ceiling that most often causes it nor the flag that continues without
/// semantic evidence. Both belong in the message, the way the transport error
/// carries its own install line.
fn type_aware_failure_message(error: &str) -> String {
    format!(
        "Type-aware analysis failed: {error}. Raise the per-request ceiling with \
         FALLOW_TYPE_AWARE_TIMEOUT_SECS (seconds, default 120) when the pass ran out of time, \
         or rerun with --no-type-aware to fix without semantic evidence, which removes more \
         because nothing confirmed the extra findings are unused."
    )
}

pub(super) fn refine(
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
    let outcome = match fallow_type_aware::refine_type_aware_results_with_config(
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
                eprintln!("Type-aware: {warning}");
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

pub(super) fn configured_run<'a>(
    opts: &FixOptions<'_>,
    source: crate::cli_production::DeadCodeRun<'a>,
) -> Result<
    (
        fallow_engine::resolved_run::Runnable<'a>,
        fallow_config::ResolvedConfig,
    ),
    ExitCode,
> {
    let (run, mut config) = crate::cli_production::dead_code_config(source)?;
    crate::check::apply_type_aware_overrides_from(
        Some(run.run()),
        opts.output,
        &crate::check::TypeAwareRequest {
            enabled: opts.type_aware,
            config_override: None,
            projects: opts.type_aware_projects,
            require: opts.type_aware_require,
            // `fix` removes no private type leak, so the companion does no
            // API-surface work for the rule.
            finding_filters_active: true,
        },
        &mut config,
    )?;

    if opts.flags.contains(FixFlags::SHOW_CASCADE) {
        config.runtime = config
            .runtime
            .with(fallow_config::ResolvedConfigFlags::SHOW_CASCADE);
    }

    Ok((run, config))
}

pub(super) fn config_seed(root: &Path) -> String {
    crate::init::build_json_config(&crate::init::detect_project(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_aware_failure_names_both_ways_forward() {
        let message = type_aware_failure_message("sidecar timed out after 120s");

        assert!(
            message.starts_with("Type-aware analysis failed: sidecar timed out after 120s"),
            "the original failure must stay first: {message}"
        );
        assert!(
            message.contains("FALLOW_TYPE_AWARE_TIMEOUT_SECS"),
            "the ceiling is the usual cause, so name the knob: {message}"
        );
        assert!(
            message.contains("--no-type-aware"),
            "the user must know fix can run without semantic evidence: {message}"
        );
    }

    #[test]
    fn missing_config_seed_has_the_init_shape() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
        std::fs::create_dir_all(root.join(".storybook")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","devDependencies":{"vitest":"^1","react":"^18"}}"#,
        )
        .unwrap();

        let content = config_seed(root);
        let parsed: serde_json::Value =
            jsonc_parser::parse_to_serde_value(&content, &jsonc_parser::ParseOptions::default())
                .expect("seed parses as JSONC");
        assert!(parsed["$schema"].is_string(), "seed includes $schema");
        assert!(parsed["entry"].is_array(), "seed includes entry");
        assert!(
            parsed["ignorePatterns"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == ".storybook/**")),
            "seed includes Storybook ignore pattern"
        );
        assert_eq!(
            parsed["rules"]["unused-dependency"], "warn",
            "seed includes test-framework rule"
        );
    }
}
