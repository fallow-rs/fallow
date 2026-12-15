use fallow_config::{CommandKind, OutputFormat, PlannedAnalysis};
use fallow_engine::project_config::ConfigLoadError;
use fallow_engine::resolved_run::{AnalysisSlot, ResolveError, ResolvedRun, Runnable};
use std::process::ExitCode;
pub fn resolve_error_message(err: &ResolveError, given_config: Option<&std::path::Path>) -> String {
    match (err, given_config) {
        (
            ResolveError::ConfigLoad(ConfigLoadError::Parse {
                path: Some(_),
                message,
                ..
            }),
            Some(given),
        ) => format!("failed to load config '{}': {message}", given.display()),
        (ResolveError::ConfigLoad(load), _) => load.message().to_owned(),
        _ => err.message(),
    }
}
pub fn benchmark_inputs(
    root: &std::path::Path,
    command: CommandKind,
    threads: usize,
) -> fallow_config::RunInputs {
    let flag = |value| fallow_types::sourced::Given {
        value,
        origin: fallow_types::sourced::Origin::Flag("--root"),
    };
    let mut inputs = fallow_config::RunInputs::new(
        fallow_config::Surface::Cli,
        fallow_config::EnvSnapshot::capture(),
        command,
        fallow_config::SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    inputs.root = Some(flag(root.to_path_buf()));
    inputs.threads = Some(fallow_types::sourced::Given {
        value: threads.max(1),
        origin: fallow_types::sourced::Origin::Flag("--threads"),
    });
    inputs.no_cache = Some(fallow_types::sourced::Given {
        value: true,
        origin: fallow_types::sourced::Origin::Flag("--no-cache"),
    });
    inputs.output = OutputFormat::Json;
    inputs.quiet = true;
    inputs
}

pub fn runnable(run: &ResolvedRun, analysis: PlannedAnalysis) -> Option<Runnable<'_>> {
    match run.analysis(analysis) {
        AnalysisSlot::Runs(runnable) => Some(runnable),
        AnalysisSlot::Skipped { .. } => None,
    }
}

pub fn command_inputs(
    cli: &crate::Cli,
    host: &fallow_output::host::HostContext,
) -> fallow_config::RunInputs {
    use fallow_types::sourced::{Given, Origin};
    let mut inputs = fallow_config::RunInputs::new(
        fallow_config::Surface::Cli,
        fallow_config::EnvSnapshot::capture(),
        cli.command.kind().unwrap_or(CommandKind::CoverageUpload),
        fallow_config::SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    inputs.root = Some(Given {
        value: host.root.clone(),
        origin: Origin::Flag("--root"),
    });
    inputs.threads = Some(Given {
        value: host.threads,
        origin: Origin::Flag("--threads"),
    });
    inputs.no_cache = host.no_cache.then_some(Given {
        value: true,
        origin: Origin::Flag("--no-cache"),
    });
    inputs.allow_remote_extends = host.allow_remote_extends.then_some(Given {
        value: true,
        origin: Origin::Flag("--allow-remote-extends"),
    });
    inputs.output = host.output;
    inputs.quiet = host.quiet;
    if cli.production || cli.no_production || cli.command.production() {
        inputs.production = Some(Given {
            value: !cli.no_production,
            origin: Origin::Flag(if cli.no_production {
                "--no-production"
            } else {
                "--production"
            }),
        });
    }
    inputs.config_path = host.config_path.clone().map(|value| Given {
        value,
        origin: Origin::Flag("--config"),
    });
    inputs
}

/// The dead-code analysis of `run`. A run that skips it prints an error on
/// the error channel of `output` and gives exit code 2.
pub fn dead_code_runnable(
    run: &ResolvedRun,
    output: OutputFormat,
) -> Result<Runnable<'_>, ExitCode> {
    required_runnable(run, PlannedAnalysis::DeadCode, output)
}

/// The `analysis` of `run`. A run that skips it prints an error on the error
/// channel of `output` and gives exit code 2.
pub fn required_runnable(
    run: &ResolvedRun,
    analysis: PlannedAnalysis,
    output: OutputFormat,
) -> Result<Runnable<'_>, ExitCode> {
    runnable(run, analysis).ok_or_else(|| {
        crate::error::emit_input_error(
            &format!("the run skips the {} analysis", analysis.wire_name()),
            output,
        )
    })
}
