use fallow_config::ResolvedConfigFlags;
use fallow_engine::resolved_run::SessionAdjustmentsFlags;
use std::process::ExitCode;

use fallow_config::{
    AnalysisSelection, CommandKind, OutputFormat, PlannedAnalysis, ResolvedConfig, RunPlan,
};
use fallow_engine::programmatic::AnalysisSession;
use fallow_engine::project_config::ConfigLoadError;
pub use fallow_engine::project_config::ProductionModes;
use fallow_engine::resolved_run::{
    AnalysisSlot, EmptyCause, ResolveError, ResolvedRun, Runnable, SessionAdjustments,
};

impl crate::DispatchContext<'_> {
    /// Resolve the run of the command line once, and apply the side effects
    /// of the config load. An error prints on the error channel of the output
    /// format and gives exit code 2.
    pub(crate) fn resolve_run(&self) -> Result<ResolvedRun, ExitCode> {
        let pending = self.begin_run()?;
        self.finish_run(&pending)?;
        let PendingRun { result, .. } = pending;
        result.map_err(|err| self.emit_resolve_error(&err))
    }

    /// Resolve the run of the command line, and keep the side effects of the
    /// config load for [`Self::finish_run`]. A config that does not load, an
    /// invalid input and an empty selection exit 2 here. A config that fails
    /// validation and a failed workspace discovery exit 2 in
    /// [`Self::finish_run`]. So a command checks its flags after the config
    /// parses and before the config validates.
    ///
    /// The config span of the process clock covers the resolution. The
    /// resolution loads the config and discovers the workspaces, so the
    /// `workspaces` stage of `--performance` is a part of the config span.
    pub(crate) fn begin_run(&self) -> Result<PendingRun, ExitCode> {
        let Some(inputs) = self.run_inputs else {
            return Err(crate::error::emit_input_error(
                "this command resolves no run",
                self.output,
            ));
        };
        let resolved =
            crate::process_clock::time(crate::process_clock::ProcessSpan::Config, || {
                fallow_engine::resolved_run::resolve_run(inputs)
            });
        match resolved {
            Err(err @ (ResolveError::ConfigInvalid { .. } | ResolveError::Workspace { .. })) => {
                Ok(PendingRun::new(Err(err)))
            }
            Err(err) => Err(self.emit_resolve_error(&err)),
            Ok(run) => Ok(PendingRun::new(Ok(run))),
        }
    }

    /// The run of `pending`. The first call applies the side effects of the
    /// config load, or prints the error that [`Self::begin_run`] kept.
    fn finish_run<'run>(&self, pending: &'run PendingRun) -> Result<&'run ResolvedRun, ExitCode> {
        match &pending.result {
            Ok(run) => {
                if !pending.finished.replace(true) {
                    crate::runtime_support::on_run_resolved(
                        run,
                        self.cli.config.as_deref(),
                        self.output,
                        self.quiet,
                    );
                    crate::runtime_support::warn_ignored_plugins(run.notices());
                    if self.cli.explain {
                        crate::runtime_support::explain_config_paths(run.config());
                    }
                    self.note_inert_production(run);
                }
                Ok(run)
            }
            Err(err) => Err(self.emit_resolve_error(err)),
        }
    }

    /// The run of `pending` without the side effects of the config load, or
    /// the error that [`Self::begin_run`] kept.
    pub(crate) fn checked_run<'run>(
        &self,
        pending: &'run PendingRun,
    ) -> Result<&'run ResolvedRun, ExitCode> {
        pending
            .result
            .as_ref()
            .map_err(|err| self.emit_resolve_error(err))
    }

    /// Run `command` with the run of the command line. A resolve error prints
    /// as [`Self::resolve_run`] prints it and gives exit code 2.
    pub(crate) fn run_resolved(&self, command: impl FnOnce(&ResolvedRun) -> ExitCode) -> ExitCode {
        self.resolve_run()
            .map_or_else(|code| code, |run| command(&run))
    }

    /// Run `command` with the run of `pending`, after [`Self::finish_run`].
    pub(crate) fn with_run(
        &self,
        pending: &PendingRun,
        command: impl FnOnce(&ResolvedRun) -> ExitCode,
    ) -> ExitCode {
        self.finish_run(pending).map_or_else(|code| code, command)
    }

    /// [`crate::dispatch::resolve_coverage_inputs`] with the health config of
    /// a pending run. The config load applies only when a coverage input
    /// comes from the config.
    pub(crate) fn health_coverage_inputs(
        &self,
        pending: &PendingRun,
        coverage: Option<&std::path::Path>,
        coverage_root: Option<&std::path::Path>,
    ) -> Result<crate::dispatch::ResolvedHealthCoverageInputs, ExitCode> {
        let health = || Ok(self.finish_run(pending)?.config().health.clone());
        crate::dispatch::resolve_coverage_inputs(coverage, coverage_root, self.output, health)
    }

    /// `--production` on a trace of a path, a re-export chain or an error
    /// has no effect: these commands read the production mode from the
    /// config only.
    fn note_inert_production(&self, run: &ResolvedRun) {
        let reads_config_only = matches!(
            run.command(),
            CommandKind::TracePath | CommandKind::TraceChain | CommandKind::TraceError
        );
        if self.cli.production && reads_config_only {
            crate::report::notices::record_inert_flag(
                run.root().value(),
                "--production",
                PlannedAnalysis::DeadCode,
                crate::report::notices::InertReason::NotReadByCommand,
                self.output,
                self.quiet,
            );
        }
    }

    fn emit_resolve_error(&self, err: &ResolveError) -> ExitCode {
        let message = match err {
            ResolveError::NothingSelected { command, cause } => {
                nothing_selected_message(*command, *cause)
                    .map_or_else(|| err.message(), str::to_owned)
            }
            _ => resolve_error_message(err, self.cli.config.as_deref()),
        };
        crate::error::emit_input_error(&message, self.output)
    }
}

/// The CLI text of a resolve error. `given_config` is the `--config` path as
/// the user wrote it, so a load error names an explicit file as given.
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
        (ResolveError::ConfigLoad(load), _) => {
            crate::runtime_support::config_load_error_message(load)
        }
        _ => err.message(),
    }
}

/// The base side of a comparison with a base ref, with the base copy of the
/// config file of `head`. A base copy that does not resolve gives the config
/// file of the head run, as the base pass of `fallow audit` reads it.
///
/// # Errors
///
/// Returns the CLI text of the resolve error of the head config file.
pub fn base_copy_run(
    head: &ResolvedRun,
    side: fallow_engine::resolved_run::BaseSide,
) -> Result<ResolvedRun, String> {
    use fallow_engine::resolved_run::{BaseConfig, BaseSide, resolve_base_run};
    let head_side = BaseSide {
        config: BaseConfig::Head,
        ..side.clone()
    };
    resolve_base_run(
        head,
        BaseSide {
            config: BaseConfig::BaseCopy,
            ..side
        },
    )
    .or_else(|err| {
        tracing::debug!(
            "the base copy of the config does not resolve: {}",
            err.message()
        );
        resolve_base_run(head, head_side)
    })
    .map_err(|err| resolve_error_message(&err, None))
}

/// A resolved run whose config load side effects did not apply yet. See
/// [`crate::DispatchContext::begin_run`].
pub struct PendingRun {
    result: Result<ResolvedRun, ResolveError>,
    finished: std::cell::Cell<bool>,
}

impl PendingRun {
    /// The resolved config, when the run resolved.
    pub(crate) fn config(&self) -> Option<&fallow_config::FallowConfig> {
        self.result.as_ref().ok().map(ResolvedRun::config)
    }

    const fn new(result: Result<ResolvedRun, ResolveError>) -> Self {
        Self {
            result,
            finished: std::cell::Cell::new(false),
        }
    }
}

/// The run of a command that runs the dead-code analysis: `list`, `fix`,
/// `viz`, `flags` and `suppressions`. On the command line, the run is pending:
/// the command reads the config at the point where it loaded the config
/// before, so its own checks of the command line keep their order before the
/// `loaded config` line. A benchmark hook or a unit test gives a run that is
/// already resolved.
#[derive(Clone, Copy)]
pub struct DeadCodeRun<'a>(DeadCodeRunSource<'a>);

#[derive(Clone, Copy)]
enum DeadCodeRunSource<'a> {
    Pending {
        dispatch: &'a crate::DispatchContext<'a>,
        pending: &'a PendingRun,
    },
    Resolved(&'a ResolvedRun),
}

impl<'a> DeadCodeRun<'a> {
    /// The run of `pending`, with the side effects of `dispatch`.
    pub const fn new(dispatch: &'a crate::DispatchContext<'a>, pending: &'a PendingRun) -> Self {
        Self(DeadCodeRunSource::Pending { dispatch, pending })
    }

    /// A run that is already resolved, as [`benchmark_run`] gives it.
    pub const fn resolved(run: &'a ResolvedRun) -> Self {
        Self(DeadCodeRunSource::Resolved(run))
    }

    /// Resolve the command again when a fix has changed a config file.
    pub(crate) fn reload(self) -> Result<ResolvedRun, ExitCode> {
        match self.0 {
            DeadCodeRunSource::Pending { dispatch, .. } => dispatch.resolve_run(),
            DeadCodeRunSource::Resolved(_) => unreachable!("benchmark runs only preview fixes"),
        }
    }

    /// The dead-code analysis of the run, after the side effects of the
    /// config load. An error prints on the error channel of the output
    /// format and gives exit code 2.
    pub fn runnable(self) -> Result<Runnable<'a>, ExitCode> {
        match self.0 {
            DeadCodeRunSource::Pending { dispatch, pending } => {
                let run = dispatch.finish_run(pending)?;
                dead_code_runnable(run, dispatch.output)
            }
            DeadCodeRunSource::Resolved(run) => dead_code_runnable(run, run.settings().output),
        }
    }
}

/// The resolver of a command that reads its config after its own checks of
/// the command line. The dispatch passes `&|| dispatch.resolve_run()`.
pub type ResolveRun<'a> = &'a dyn Fn() -> Result<ResolvedRun, ExitCode>;

/// The run of a benchmark hook or a unit test: `command` on `root` with the
/// config file that discovery finds, `threads` worker threads, no parse
/// cache, JSON output and no progress output. This is not a supported API.
///
/// # Errors
///
/// Prints a resolve error as JSON and gives exit code 2.
pub fn benchmark_run(
    root: &std::path::Path,
    command: CommandKind,
    threads: usize,
) -> Result<ResolvedRun, ExitCode> {
    fallow_engine::resolved_run::resolve_run(&benchmark_inputs(root, command, threads))
        .map_err(|err| crate::error::emit_input_error(&err.message(), OutputFormat::Json))
}

/// The run of a unit test: [`benchmark_run`] with one thread and the output
/// format `output`. The run is leaked, so an options struct can borrow it.
///
/// # Panics
///
/// Panics when the run does not resolve.
#[cfg(test)]
pub fn test_run(
    root: &std::path::Path,
    command: CommandKind,
    output: OutputFormat,
) -> &'static ResolvedRun {
    let mut inputs = benchmark_inputs(root, command, 1);
    inputs.output = output;
    let run = fallow_engine::resolved_run::resolve_run(&inputs)
        .unwrap_or_else(|err| panic!("the test run does not resolve: {}", err.message()));
    Box::leak(Box::new(run))
}

/// The directory of this crate, for a unit test run that reads only the
/// options.
///
/// # Panics
///
/// Panics when cargo did not set `CARGO_MANIFEST_DIR`.
#[cfg(test)]
pub fn crate_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
}

/// The analysis that [`benchmark_run`] selects for `command`: the analysis
/// of a single-analysis command, else dead code.
const fn benchmark_analysis(command: CommandKind) -> PlannedAnalysis {
    match command {
        CommandKind::Duplication => PlannedAnalysis::Duplication,
        CommandKind::Health => PlannedAnalysis::Health,
        _ => PlannedAnalysis::DeadCode,
    }
}

/// The run inputs of [`benchmark_run`].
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
        fallow_config::SelectionInput::Single(benchmark_analysis(command)),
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

/// The dead-code analysis of `run` and its resolved config.
pub fn dead_code_config(run: DeadCodeRun<'_>) -> Result<(Runnable<'_>, ResolvedConfig), ExitCode> {
    let runnable = run.runnable()?;
    Ok((runnable, runnable.config().clone()))
}

/// Commands with a separate report config keep their fallible session
/// interface. A check passes its adjustments directly.
pub trait SessionOptions {
    type Output;
    fn open(self, run: Runnable<'_>) -> Self::Output;
}

impl SessionOptions for &ResolvedConfig {
    type Output = fallow_engine::EngineResult<AnalysisSession>;

    fn open(self, run: Runnable<'_>) -> Self::Output {
        Ok(run.open_session_adjusted(SessionAdjustments {
            rules: Some(self.rules.clone()),
            type_aware: Some(self.type_aware.clone()),
            flags: fallow_types::flag_set!(SessionAdjustmentsFlags {
                SHOW_CASCADE: self.show_cascade(),
                QUIET: self.quiet(),
                FEATURE_FLAGS_REQUESTED: self
                    .runtime
                    .contains(ResolvedConfigFlags::FEATURE_FLAGS_REQUESTED),
                HUMAN_OUTPUT: matches!(self.output, OutputFormat::Human),
            }),
            ..Default::default()
        }))
    }
}

impl SessionOptions for SessionAdjustments {
    type Output = AnalysisSession;

    fn open(self, run: Runnable<'_>) -> Self::Output {
        run.open_session_adjusted(self)
    }
}

/// Open the session of a CLI command.
pub fn open_session<T: SessionOptions>(run: Runnable<'_>, options: T) -> T::Output {
    options.open(run)
}

/// The analysis of a resolved run, when the run executes it.
pub fn runnable(run: &ResolvedRun, analysis: PlannedAnalysis) -> Option<Runnable<'_>> {
    match run.analysis(analysis) {
        AnalysisSlot::Runs(runnable) => Some(runnable),
        AnalysisSlot::Skipped { .. } => None,
    }
}

/// The run plan of a resolved run: the selection of each analysis.
pub fn run_plan(run: &ResolvedRun) -> RunPlan {
    let selection = |analysis| match run.analysis(analysis) {
        AnalysisSlot::Runs(_) => AnalysisSelection::Run,
        AnalysisSlot::Skipped { reason } => *reason.value(),
    };
    RunPlan {
        dead_code: selection(PlannedAnalysis::DeadCode),
        duplication: selection(PlannedAnalysis::Duplication),
        health: selection(PlannedAnalysis::Health),
    }
}

/// The CLI text of a run that selects no analysis.
const fn nothing_selected_message(command: CommandKind, cause: EmptyCause) -> Option<&'static str> {
    match (command, cause) {
        (CommandKind::Combined, EmptyCause::Request) => Some(
            "--skip-analyses leaves no analysis to run: keep at least one of dead-code, architecture, duplication and health",
        ),
        (CommandKind::Combined, EmptyCause::Config) => Some(
            "--skip-analyses leaves no analysis to run: duplication.enabled is false in the config, so duplication does not run. Keep dead-code, architecture or health, or pass --only-analyses duplication",
        ),
        (CommandKind::Audit, _) => Some(
            "this audit selects no sub-analysis: --skip-analyses, the audit.deadCode, audit.health and audit.duplication config keys, and duplication.enabled leave nothing to run",
        ),
        _ => None,
    }
}

#[cfg(test)]
#[path = "selection_key_guard_tests.rs"]
mod selection_key_guard_tests;

#[cfg(test)]
#[path = "config_load_guard_tests.rs"]
mod config_load_guard_tests;

#[cfg(test)]
#[path = "env_read_guard_tests.rs"]
mod env_read_guard_tests;

#[cfg(test)]
#[path = "testing_feature_tests.rs"]
mod testing_feature_tests;

#[cfg(test)]
#[path = "runs_by_default_owner_tests.rs"]
mod runs_by_default_owner_tests;
