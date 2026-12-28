//! Dispatch of `fallow mutation` and `fallow similar-code`. Both commands
//! run through the programmatic API, and the host of the command line makes
//! that run resolve as the CLI.

use crate::similar_code_cli::SimilarCodeCliInputFlags;
use std::process::ExitCode;

use crate::cli_args::Command;
use crate::{DispatchContext, mutation_cli, similar_code_cli};

/// Run `fallow mutation`.
pub(super) fn dispatch_mutation_command(
    dispatch: &DispatchContext<'_>,
    subcommand: Option<mutation_cli::MutationSubcommand>,
    args: mutation_cli::MutationArgs,
) -> ExitCode {
    if let Some(message) = plan_flag_conflict(subcommand.as_ref(), &args) {
        return crate::error::emit_input_error_with_style(
            message,
            dispatch.output,
            dispatch.json_style,
        );
    }
    #[cfg(not(feature = "mutation"))]
    let extension = match mutation_cli::installed() {
        Ok(extension) => extension,
        Err(error) => {
            return crate::error::emit_programmatic_error(
                &error,
                dispatch.output,
                dispatch.json_style,
            );
        }
    };
    let (config, production) = if matches!(
        subcommand,
        Some(mutation_cli::MutationSubcommand::Inspect(_))
    ) {
        (fallow_config::MutationConfig::default(), None)
    } else {
        // The command printed no `loaded config` line before it resolved a run.
        match (DispatchContext {
            quiet: true,
            ..*dispatch
        })
        .resolve_run()
        {
            // The signed mutation runner receives a restricted environment.
            // Pass the same resolved scope to the linked runner and the extension.
            Ok(run) => (
                run.config().mutation.clone(),
                Some(run.production_modes().dead_code),
            ),
            Err(code) => return code,
        }
    };
    if let Some(mutation_cli::MutationSubcommand::TestRun {
        args: run_args,
        command,
    }) = subcommand
    {
        let input = mutation_input(dispatch, config, production, *run_args, None);
        return crate::mutation_test_run::run(
            &input,
            &command,
            #[cfg(not(feature = "mutation"))]
            &extension,
        );
    }
    mutation_cli::run(
        &mutation_input(dispatch, config, production, args, subcommand),
        #[cfg(not(feature = "mutation"))]
        &extension,
    )
}

/// Why a plan flag does not fit the subcommand. `test-run` runs the tests of
/// the project, so it must not start with `--plan`, which promises that no
/// code runs. The flags can stand before or after `test-run`.
fn plan_flag_conflict(
    subcommand: Option<&mutation_cli::MutationSubcommand>,
    args: &mutation_cli::MutationArgs,
) -> Option<&'static str> {
    match subcommand? {
        mutation_cli::MutationSubcommand::TestRun { args: run_args, .. }
            if args.plan || run_args.plan =>
        {
            Some(
                "--plan runs no project code, and `fallow mutation test-run` runs the test command; leave out --plan and --skipped",
            )
        }
        _ if args.skipped => {
            Some("--skipped lists the skipped mutants of a plan; leave out the mutation subcommand")
        }
        _ => None,
    }
}

/// The input of `fallow mutation` for the command line of `dispatch`.
fn mutation_input<'a>(
    dispatch: &DispatchContext<'a>,
    config: fallow_config::MutationConfig,
    production: Option<bool>,
    args: mutation_cli::MutationArgs,
    subcommand: Option<mutation_cli::MutationSubcommand>,
) -> mutation_cli::MutationCliInput<'a> {
    let cli = dispatch.cli;
    mutation_cli::MutationCliInput {
        root: dispatch.root,
        config_path: cli.config.as_deref(),
        #[cfg(feature = "mutation")]
        root_flag: cli.root.as_deref(),
        output_file: cli.output_file.as_deref(),
        allow_remote_extends: cli.allow_remote_extends,
        no_cache: cli.no_cache,
        #[cfg(feature = "mutation")]
        compare_mode: if cli.fail_on_regression {
            mutation_cli::CompareMode::Gate
        } else {
            mutation_cli::CompareMode::List
        },
        production,
        threads: dispatch.threads,
        changed_since: cli.changed_since.as_deref(),
        diff_file: cli.diff_file.as_deref(),
        quiet: dispatch.quiet,
        output: dispatch.output,
        json_style: dispatch.json_style,
        config,
        args,
        subcommand,
        host: Some(crate::run_inputs::cli_host(dispatch.run_inputs)),
    }
}

/// Run `fallow similar-code`.
pub(super) fn dispatch_similar_code(dispatch: &DispatchContext<'_>, command: Command) -> ExitCode {
    let Command::SimilarCode {
        path, subcommand, ..
    } = &command
    else {
        unreachable!("dispatch_similar_code gets only Command::SimilarCode");
    };
    let is_stdin_diff = dispatch.cli.diff_stdin
        || dispatch.cli.diff_file.as_deref() == Some(std::path::Path::new("-"));
    if subcommand.is_none()
        && is_stdin_diff
        && let Some(error) =
            stdin_diff_load_error(crate::report::ci::diff_filter::shared_diff_request_outcome())
    {
        return crate::error::emit_programmatic_error(&error, dispatch.output, dispatch.json_style);
    }
    let scope = match crate::scope_path::resolve_command_scope(
        dispatch.root,
        dispatch.output,
        path.clone(),
    ) {
        Ok(scope) => scope,
        Err(code) => return code,
    };
    similar_code_cli::run(similar_code_input(dispatch, command, scope))
}

fn stdin_diff_load_error(
    outcome: Option<&fallow_output::RequestOutcome>,
) -> Option<fallow_output::ProgrammaticError> {
    let outcome = outcome?;
    if outcome.status != fallow_output::RequestStatus::NotApplied {
        return None;
    }
    let reason = outcome.reason.as_deref()?;
    if !matches!(reason, "unreadable" | "oversize" | "not-utf8") {
        return None;
    }
    let message = outcome
        .message
        .clone()
        .unwrap_or_else(|| format!("failed to read diff from stdin ({reason})"));
    Some(
        fallow_output::ProgrammaticError::new(message, crate::exit_codes::INVALID_INPUT.get())
            .with_code("FALLOW_INVALID_DIFF_FILE")
            .with_context("analysis.diffFile"),
    )
}

/// The input of `fallow similar-code` for the command line of `dispatch`.
fn similar_code_input<'a>(
    dispatch: &DispatchContext<'a>,
    command: Command,
    scope: Option<crate::scope_path::ScopePath>,
) -> similar_code_cli::SimilarCodeCliInput<'a> {
    let Command::SimilarCode {
        subcommand,
        threshold,
        min_lines,
        top,
        file,
        path: _,
    } = command
    else {
        unreachable!("similar_code_input gets only Command::SimilarCode");
    };
    let cli = dispatch.cli;
    let is_stdin_diff =
        cli.diff_stdin || cli.diff_file.as_deref() == Some(std::path::Path::new("-"));
    let (diff_file, diff_index) = if is_stdin_diff {
        (None, crate::report::ci::diff_filter::shared_diff_index())
    } else if cli.diff_file.is_some() {
        (cli.diff_file.as_deref(), None)
    } else {
        (None, crate::report::ci::diff_filter::shared_diff_index())
    };
    similar_code_cli::SimilarCodeCliInput {
        root: dispatch.root,
        config_path: cli.config.as_deref(),
        flags: fallow_types::flag_set!(SimilarCodeCliInputFlags {
            ALLOW_REMOTE_EXTENDS: cli.allow_remote_extends,
            NO_CACHE: cli.no_cache,
            EXPLAIN: cli.explain,
            QUIET: dispatch.quiet,
        }),
        threads: dispatch.threads,
        changed_since: cli.changed_since.as_deref(),
        diff_file,
        diff_index,
        workspace: cli.workspace.as_deref(),
        changed_workspaces: cli.changed_workspaces.as_deref(),
        output: dispatch.output,
        json_style: dispatch.json_style,
        threshold,
        min_lines,
        top,
        files: file,
        scope,
        subcommand,
        host: Some(crate::run_inputs::cli_host(dispatch.run_inputs)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use clap::Parser as _;
    use fallow_config::{EnvSnapshot, HostInputs, RunInputs, Surface};

    use super::*;
    use crate::cli_args::Cli;

    /// The current directory of the run inputs. A host that captures the
    /// process environment has another current directory.
    const MARKER_CWD: &str = "/fallow-dispatch-host-marker";

    fn inputs(cli: &Cli) -> RunInputs {
        let env = EnvSnapshot::none().with_cwd(PathBuf::from(MARKER_CWD));
        crate::run_inputs::command_run_inputs(cli, env).expect("the command loads a config")
    }

    fn context<'a>(
        run: &'a crate::run_facts::TelemetryRun,
        cli: &'a Cli,
        inputs: &'a RunInputs,
    ) -> DispatchContext<'a> {
        DispatchContext {
            run,
            cli,
            root: Path::new("/repo"),
            output: fallow_config::OutputFormat::Json,
            quiet: true,
            fail_on_findings: false,
            json_style: crate::json_style::JsonStyle::default(),
            threads: 1,
            tolerance: crate::regression::Tolerance::Absolute(0),
            save_regression_file: None,
            save_to_config: false,
            run_inputs: Some(inputs),
        }
    }

    fn assert_cli_host(host: Option<HostInputs>) {
        let host = host.expect("the dispatch passes a host");
        assert_eq!(host.surface, Surface::Cli);
        assert_eq!(host.env.cwd(), Some(Path::new(MARKER_CWD)));
    }

    #[test]
    fn mutation_dispatch_passes_the_cli_host_of_the_command_line() {
        let mut cli = Cli::try_parse_from(["fallow", "mutation"]).expect("argv parses");
        let run_inputs = inputs(&cli);
        let Some(Command::Mutation { subcommand, args }) = cli.command.take() else {
            unreachable!("the argv names the mutation command");
        };
        let run = crate::run_facts::test_run(&cli);
        let dispatch = context(&run, &cli, &run_inputs);
        let input = mutation_input(
            &dispatch,
            fallow_config::MutationConfig::default(),
            None,
            *args,
            subcommand,
        );
        assert_cli_host(input.host);
    }

    #[test]
    fn similar_code_dispatch_passes_the_cli_host_of_the_command_line() {
        let mut cli = Cli::try_parse_from(["fallow", "similar-code"]).expect("argv parses");
        let run_inputs = inputs(&cli);
        let command = cli.command.take().expect("the argv names a command");
        let run = crate::run_facts::test_run(&cli);
        let dispatch = context(&run, &cli, &run_inputs);
        assert_cli_host(similar_code_input(&dispatch, command, None).host);
    }

    #[test]
    fn similar_code_dispatch_clears_diff_file_for_stdin_sources_and_keeps_explicit_paths() {
        for argv in [
            vec!["fallow", "similar-code", "--diff-stdin"],
            vec!["fallow", "similar-code", "--diff-file", "-"],
        ] {
            let mut cli = Cli::try_parse_from(argv).expect("argv parses");
            let run_inputs = inputs(&cli);
            let command = cli.command.take().expect("the argv names a command");
            let run = crate::run_facts::test_run(&cli);
            let dispatch = context(&run, &cli, &run_inputs);
            let input = similar_code_input(&dispatch, command, None);
            assert!(
                input.diff_file.is_none(),
                "stdin diff must not forward literal diff_file path"
            );
        }

        let mut cli = Cli::try_parse_from(["fallow", "similar-code", "--diff-file", "pr.diff"])
            .expect("argv parses");
        let run_inputs = inputs(&cli);
        let command = cli.command.take().expect("the argv names a command");
        let run = crate::run_facts::test_run(&cli);
        let dispatch = context(&run, &cli, &run_inputs);
        let input = similar_code_input(&dispatch, command, None);
        assert_eq!(input.diff_file, Some(Path::new("pr.diff")));
        assert!(input.diff_index.is_none());
    }

    #[test]
    fn stdin_diff_load_error_rejects_read_failures_and_allows_placement_stand_downs() {
        for reason in ["unreadable", "oversize", "not-utf8"] {
            let outcome = fallow_output::RequestOutcome::not_applied(
                fallow_output::RequestName::DiffFilter,
                "--diff-stdin",
                reason,
                format!("failed ({reason})"),
            );
            let error =
                stdin_diff_load_error(Some(&outcome)).expect("read/parse failure must be rejected");
            assert_eq!(error.exit_code, 2);
            assert_eq!(error.code.as_deref(), Some("FALLOW_INVALID_DIFF_FILE"));
            assert!(error.message.contains(reason), "{}", error.message);
        }

        for reason in ["foreign-namespace", "ambiguous-base"] {
            let outcome = fallow_output::RequestOutcome::not_applied(
                fallow_output::RequestName::DiffFilter,
                "--diff-stdin",
                reason,
                format!("stand down ({reason})"),
            );
            assert!(
                stdin_diff_load_error(Some(&outcome)).is_none(),
                "placement stand-down `{reason}` must keep documented full-scope fallback"
            );
        }

        let applied = fallow_output::RequestOutcome::applied_with_scope_size(
            fallow_output::RequestName::DiffFilter,
            "--diff-stdin",
            0,
        );
        assert!(stdin_diff_load_error(Some(&applied)).is_none());
        assert!(stdin_diff_load_error(None).is_none());
    }
}
