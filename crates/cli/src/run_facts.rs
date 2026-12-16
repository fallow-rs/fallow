use std::cell::RefCell;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use fallow_config::OutputFormat;

use super::{Cli, Command, setup_tracing};
use crate::cli_format::FormatConfig;
use crate::exit_codes::{
    COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE, RESOURCE_UNAVAILABLE_EXIT_CODE, exit_gate_failed,
};
use crate::{cache_notice, claude_code_hint, output_runtime, telemetry};

use fallow_output::host::{HostContext, RunFacts};

// The CLI owns one record per dispatch. A scoped binding lets callbacks
// contribute without retaining the record after the command returns.
type SharedFacts = Arc<Mutex<RunFacts>>;

thread_local! {
    static CURRENT: RefCell<Option<SharedFacts>> = const { RefCell::new(None) };
}

fn with_facts<T>(facts: Option<SharedFacts>, work: impl FnOnce() -> T) -> T {
    // Rayon can run nested jobs on the same thread, including during a join.
    struct Restore(Option<SharedFacts>);

    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0.take());
        }
    }

    let _restore = Restore(CURRENT.replace(facts));
    work()
}

/// Carry the dispatch binding into an analysis worker.
pub struct Worker(Option<SharedFacts>);

impl Worker {
    pub fn capture() -> Self {
        Self(CURRENT.with_borrow(Clone::clone))
    }

    pub fn collect<T>(&self, work: impl FnOnce() -> T) -> T {
        with_facts(self.0.clone(), work)
    }
}

pub fn join<A: Send, B: Send>(
    left: impl FnOnce() -> A + Send,
    right: impl FnOnce() -> B + Send,
) -> (A, B) {
    let worker = Worker::capture();
    rayon::join(|| worker.collect(left), || worker.collect(right))
}

pub fn observe(update: impl FnOnce(&mut telemetry::Observations)) {
    if let Some(facts) = CURRENT.with_borrow(Clone::clone) {
        let mut facts = facts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        update(&mut facts.observations);
    }
}

pub struct TelemetryRun {
    pub host: HostContext,
    start: std::time::Instant,
    facts: SharedFacts,
}

impl TelemetryRun {
    pub fn collect<T>(&self, work: impl FnOnce() -> T) -> T {
        with_facts(Some(Arc::clone(&self.facts)), work)
    }
}

pub fn record_run_epilogue(
    run: &TelemetryRun,
    exit_code: ExitCode,
    failure_reason: Option<telemetry::FailureReason>,
    parent_run: Option<&str>,
    hint_root: Option<&std::path::Path>,
) -> ExitCode {
    let mut facts = run
        .facts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    facts.notice_printed = cache_notice::maybe_print_created_notice();
    facts.observations.failure_reason = failure_reason
        .or(facts.observations.failure_reason)
        .or_else(|| fallback_failure_reason_for(facts.context, exit_code));
    facts.exit_code = exit_code;
    facts.elapsed = run.start.elapsed();
    if let Some(root) = hint_root {
        let _ = crate::ext_dispatch::after_run_with_hint(&facts, &run.host, || {
            claude_code_hint::maybe_emit(
                run.host.output,
                run.host.quiet,
                Some(root),
                parent_run.is_some(),
                exit_code == ExitCode::SUCCESS || exit_code == exit_gate_failed(),
            )
        });
    } else {
        let _ = crate::ext_dispatch::after_run(&facts, &run.host);
    }
    drop(facts);
    exit_code
}

pub fn fallback_failure_reason_for(
    run: telemetry::WorkflowContext,
    exit_code: ExitCode,
) -> Option<telemetry::FailureReason> {
    if matches!(exit_code, ExitCode::SUCCESS) || exit_code == exit_gate_failed() {
        return None;
    }
    if exit_code == ExitCode::from(crate::exit_codes::NETWORK_EXIT_CODE) {
        return Some(telemetry::FailureReason::Network);
    }
    if exit_code == ExitCode::from(COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE) {
        return Some(telemetry::FailureReason::Auth);
    }
    if matches!(
        run.analysis_mode,
        telemetry::AnalysisMode::ProductionCoverage
    ) && exit_code == ExitCode::from(RESOURCE_UNAVAILABLE_EXIT_CODE)
    {
        return Some(telemetry::FailureReason::Auth);
    }
    if matches!(
        run.analysis_mode,
        telemetry::AnalysisMode::Static
            | telemetry::AnalysisMode::Security
            | telemetry::AnalysisMode::Fix
            | telemetry::AnalysisMode::RuntimeCoverage
            | telemetry::AnalysisMode::ProductionCoverage
    ) {
        return Some(telemetry::FailureReason::Analysis);
    }
    Some(telemetry::FailureReason::Unknown)
}

pub fn start_telemetry_run(cli: &Cli, fmt: &FormatConfig) -> TelemetryRun {
    setup_tracing(fmt.quiet);
    crate::ext_dispatch::before_run();
    let run = make_run(cli, fmt);
    output_runtime::reset_run_state();
    output_runtime::set_telemetry_analysis_run_id(
        matches!(fmt.output, OutputFormat::Json).then(fallow_output::host::new_analysis_run_id),
    );
    run
}

#[cfg(test)]
pub fn test_run(cli: &Cli) -> TelemetryRun {
    make_run(cli, &crate::cli_format::resolve_format(cli))
}

fn make_run(cli: &Cli, fmt: &FormatConfig) -> TelemetryRun {
    TelemetryRun {
        host: crate::ext_dispatch::host_context(cli, fmt),
        start: std::time::Instant::now(),
        facts: Arc::new(Mutex::new(RunFacts {
            workflow: telemetry_workflow_for_command(cli.command.as_ref(), fmt.output),
            context: telemetry_context_for_command(cli, cli.command.as_ref(), fmt.output),
            parent_run: cli.parent_run.clone(),
            elapsed: std::time::Duration::ZERO,
            exit_code: ExitCode::SUCCESS,
            notice_printed: false,
            observations: telemetry::Observations::default(),
        })),
    }
}

fn telemetry_context_for_command(
    cli: &Cli,
    command: Option<&Command>,
    output: OutputFormat,
) -> telemetry::WorkflowContext {
    telemetry::WorkflowContext {
        run_scope: telemetry_run_scope_for_command(cli, command),
        config_shape: telemetry_config_shape_for_cli(cli),
        output_destination: telemetry_output_destination_for_command(cli, command, output),
        analysis_mode: telemetry_analysis_mode_for_command(command),
        audit_mode: telemetry_audit_mode_for_command(command),
    }
}

/// The entry point of an audit run, read from the parsed flags. The flags
/// `--walkthrough-guide`, `--walkthrough` and `--walkthrough-file` exclude each
/// other and each one implies the brief, so the brief comes last.
fn telemetry_audit_mode_for_command(command: Option<&Command>) -> Option<telemetry::AuditMode> {
    match command? {
        Command::Audit(args) if args.decisions => Some(telemetry::AuditMode::DecisionSurface),
        Command::Audit(args) => Some(if args.walkthrough_file.is_some() {
            telemetry::AuditMode::WalkthroughValidate
        } else if args.walkthrough_guide {
            telemetry::AuditMode::WalkthroughGuide
        } else if args.walkthrough {
            telemetry::AuditMode::Walkthrough
        } else if args.brief {
            telemetry::AuditMode::Brief
        } else {
            telemetry::AuditMode::Gate
        }),
        _ => None,
    }
}

fn telemetry_run_scope_for_command(cli: &Cli, command: Option<&Command>) -> telemetry::RunScope {
    if command_is_file_scoped(command) {
        return telemetry::RunScope::FileScoped;
    }
    if cli
        .workspace
        .as_ref()
        .is_some_and(|workspaces| !workspaces.is_empty())
        || cli.changed_workspaces.is_some()
    {
        return telemetry::RunScope::WorkspaceScoped;
    }
    if cli.changed_since.is_some()
        || cli.diff_file.is_some()
        || cli.diff_stdin
        || matches!(command, Some(Command::Audit(args)) if !args.decisions)
    {
        return telemetry::RunScope::ChangedOnly;
    }
    if command_runs_full_project_analysis(command) {
        return telemetry::RunScope::FullProject;
    }
    telemetry::RunScope::Unknown
}

fn command_is_file_scoped(command: Option<&Command>) -> bool {
    match command {
        Some(Command::Check(args)) => !args.file.is_empty(),
        Some(Command::Architecture(args)) => !args.file.is_empty(),
        Some(Command::Security(args)) => !args.file.is_empty(),
        Some(Command::Project(crate::cli_args::ProjectCli::Suppressions { file })) => {
            !file.is_empty()
        }
        _ => false,
    }
}

fn command_runs_full_project_analysis(command: Option<&Command>) -> bool {
    matches!(
        command,
        None | Some(
            Command::Check(_)
                | Command::Architecture(_)
                | Command::Duplication(_)
                | Command::Health(_)
                | Command::Flags(_)
                | Command::Project(crate::cli_args::ProjectCli::Suppressions { .. })
                | Command::Security(_)
                | Command::Fix(_)
                | Command::Watch { .. },
        )
    )
}

fn telemetry_config_shape_for_cli(cli: &Cli) -> telemetry::ConfigShape {
    if cli.config.is_some() {
        telemetry::ConfigShape::CustomConfig
    } else {
        telemetry::ConfigShape::Unknown
    }
}

fn telemetry_output_destination_for_command(
    cli: &Cli,
    command: Option<&Command>,
    output: OutputFormat,
) -> telemetry::OutputDestination {
    if crate::ext_dispatch::command_name(command) == Some("ci")
        || matches!(
            output,
            OutputFormat::PrCommentGithub
                | OutputFormat::PrCommentGitlab
                | OutputFormat::ReviewGithub
                | OutputFormat::CodeClimate
        )
    {
        return telemetry::OutputDestination::CiComment;
    }
    if cli.output_file.is_some() || cli.sarif_file.is_some() || cli.json_file.is_some() {
        return telemetry::OutputDestination::File;
    }
    telemetry::OutputDestination::Stdout
}

fn telemetry_analysis_mode_for_command(command: Option<&Command>) -> telemetry::AnalysisMode {
    match command {
        Some(Command::Audit(args)) if args.decisions => telemetry::AnalysisMode::Unknown,
        Some(Command::Security(_)) => telemetry::AnalysisMode::Security,
        Some(Command::SimilarCode { .. }) => telemetry::AnalysisMode::SimilarCode,
        Some(Command::Fix(_)) => telemetry::AnalysisMode::Fix,
        Some(Command::Health(args)) if args.runtime_coverage.is_some() => {
            telemetry::AnalysisMode::ProductionCoverage
        }
        Some(Command::Audit(args)) if args.runtime_coverage.is_some() => {
            telemetry::AnalysisMode::ProductionCoverage
        }
        Some(Command::Runtime(_))
            if crate::ext_dispatch::command_name(command) == Some("coverage") =>
        {
            telemetry::AnalysisMode::ProductionCoverage
        }
        Some(Command::Health(args)) if args.coverage.is_some() => {
            telemetry::AnalysisMode::RuntimeCoverage
        }
        Some(Command::Audit(args)) if args.coverage.is_some() => {
            telemetry::AnalysisMode::RuntimeCoverage
        }
        None
        | Some(
            Command::Check(_)
            | Command::Architecture(_)
            | Command::Duplication(_)
            | Command::Health(_)
            | Command::Audit(_)
            | Command::Flags(_)
            | Command::Project(crate::cli_args::ProjectCli::Suppressions { .. })
            | Command::Watch { .. },
        ) => telemetry::AnalysisMode::Static,
        _ => telemetry::AnalysisMode::Unknown,
    }
}

fn ci_workflow(output: OutputFormat) -> telemetry::Workflow {
    match output {
        OutputFormat::ReviewGitlab | OutputFormat::PrCommentGitlab | OutputFormat::CodeClimate => {
            telemetry::Workflow::GitlabCi
        }
        _ => telemetry::Workflow::GithubAction,
    }
}

pub fn telemetry_workflow_for_command(
    command: Option<&Command>,
    output: OutputFormat,
) -> telemetry::Workflow {
    match command {
        None | Some(Command::Flags(_) | Command::Watch { .. }) => {
            telemetry::Workflow::CodeQualityReview
        }
        Some(Command::Check(_)) => telemetry::Workflow::DeadCode,
        Some(Command::Architecture(_)) => telemetry::Workflow::Architecture,
        Some(Command::Duplication(_)) => telemetry::Workflow::Duplication,
        Some(Command::Health(_)) => telemetry::Workflow::Health,
        Some(Command::Audit(_)) => telemetry::Workflow::Audit,
        Some(Command::Connect(_) | Command::Runtime(_) | Command::Extension(_)) => {
            match crate::ext_dispatch::command_name(command) {
                Some("ci") => ci_workflow(output),
                Some("cloud" | "license") => telemetry::Workflow::License,
                Some("coverage") => telemetry::Workflow::RuntimeCoverageSetup,
                _ => telemetry::Workflow::Setup,
            }
        }

        // `report` re-renders a saved envelope for a GitHub workflow surface
        // (github-annotations / github-summary are the only accepted formats).
        Some(Command::Report { .. }) => telemetry::Workflow::GithubAction,
        Some(Command::Project(crate::cli_args::ProjectCli::Impact { .. })) => {
            telemetry::Workflow::Impact
        }
        Some(Command::Security(_)) => telemetry::Workflow::Security,
        Some(Command::SimilarCode {
            subcommand:
                None
                | Some(
                    crate::similar_code_cli::SimilarCodeSubcommand::Inspect { .. }
                    | crate::similar_code_cli::SimilarCodeSubcommand::Review { .. },
                ),
            ..
        }) => telemetry::Workflow::SimilarCode,
        // Mutation testing has no telemetry workflow yet; adding one changes
        // the telemetry contract.
        Some(Command::Mutation { .. }) => telemetry::Workflow::Unknown,
        Some(Command::Fix(_)) => telemetry::Workflow::Fix,
        Some(Command::Explain { .. }) => telemetry::Workflow::Explain,
        Some(
            Command::Inspect(_)
            | Command::Guard { .. }
            | Command::Trace(_)
            | Command::Project(
                crate::cli_args::ProjectCli::Info(_)
                | crate::cli_args::ProjectCli::Workspaces { .. }
                | crate::cli_args::ProjectCli::Boundaries { .. }
                | crate::cli_args::ProjectCli::Suppressions { .. },
            )
            | Command::Schema(crate::schema::SchemaArgs { target: None, .. })
            | Command::Viz(_),
        ) => telemetry::Workflow::ProjectInventory,

        Some(
            Command::SimilarCode { .. }
            | Command::Init(_)
            | Command::Hooks(_)
            | Command::Migrate(_)
            | Command::Doctor
            | Command::Schema(crate::schema::SchemaArgs {
                target: Some(_), ..
            })
            | Command::Setup(_)
            | Command::Config(_),
        ) => telemetry::Workflow::Setup,
    }
}

#[cfg(test)]
#[test]
fn decisions_keep_the_standalone_telemetry() {
    use clap::Parser as _;
    let cli = Cli::try_parse_from(["fallow", "audit", "--decisions"]).unwrap();
    let command = cli.command.as_ref();
    assert_eq!(
        telemetry_run_scope_for_command(&cli, command),
        telemetry::RunScope::Unknown
    );
    assert_eq!(
        telemetry_analysis_mode_for_command(command),
        telemetry::AnalysisMode::Unknown
    );
    assert_eq!(
        telemetry_audit_mode_for_command(command),
        Some(telemetry::AuditMode::DecisionSurface)
    );
}
