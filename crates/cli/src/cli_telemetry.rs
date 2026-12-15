use std::process::ExitCode;

use fallow_config::OutputFormat;

use super::{Cli, Command, setup_tracing};
use crate::cli_format::FormatConfig;
use crate::exit_codes::{
    COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE, RESOURCE_UNAVAILABLE_EXIT_CODE, exit_gate_failed,
};
use crate::{cache_notice, claude_code_hint, output_runtime, telemetry};

#[derive(Clone, Copy)]
pub struct TelemetryRun {
    pub workflow: telemetry::Workflow,
    pub output: OutputFormat,
    pub quiet: bool,
    pub start: std::time::Instant,
    pub context: telemetry::WorkflowContext,
}

pub fn record_run_epilogue(
    run: TelemetryRun,
    exit_code: ExitCode,
    failure_reason: Option<telemetry::FailureReason>,
    parent_run: Option<&str>,
    hint_root: Option<&std::path::Path>,
) -> ExitCode {
    let cache_notice_printed = cache_notice::maybe_print_created_notice();
    let effective_failure_reason = failure_reason
        .or_else(telemetry::noted_failure_reason)
        .or_else(|| fallback_failure_reason_for(&run, exit_code));
    telemetry::record_workflow(&telemetry::WorkflowRecord {
        workflow: run.workflow,
        output: run.output,
        quiet: run.quiet,
        elapsed: run.start.elapsed(),
        exit_code,
        failure_reason: effective_failure_reason,
        parent_run,
        context: run.context,
    });
    let success = exit_code == ExitCode::SUCCESS;
    let note_printed = cfg!(feature = "network")
        && success
        && telemetry::maybe_print_opt_in_note(run.output, run.quiet);
    let notice_printed = note_printed
        || cache_notice_printed
        || claude_code_hint::maybe_emit(
            run.output,
            run.quiet,
            hint_root,
            parent_run.is_some(),
            success || exit_code == exit_gate_failed(),
        );
    if !success || notice_printed {
        return exit_code;
    }
    #[cfg(feature = "network")]
    crate::update_check::maybe_nudge(run.output, run.quiet);
    exit_code
}

pub fn fallback_failure_reason_for(
    run: &TelemetryRun,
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
        run.context.analysis_mode,
        telemetry::AnalysisMode::ProductionCoverage
    ) && exit_code == ExitCode::from(RESOURCE_UNAVAILABLE_EXIT_CODE)
    {
        return Some(telemetry::FailureReason::Auth);
    }
    if matches!(
        run.context.analysis_mode,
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
    let run = TelemetryRun {
        workflow: telemetry_workflow_for_command(cli.command.as_ref(), fmt.output),
        output: fmt.output,
        quiet: fmt.quiet,
        start: std::time::Instant::now(),
        context: telemetry_context_for_command(cli, cli.command.as_ref(), fmt.output),
    };
    output_runtime::reset_run_state();
    output_runtime::set_telemetry_analysis_run_id(
        matches!(fmt.output, OutputFormat::Json).then(telemetry::new_analysis_run_id),
    );
    telemetry::flush_spool_in_background();
    run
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
        Command::DecisionSurface { .. } => Some(telemetry::AuditMode::DecisionSurface),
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
        || matches!(command, Some(Command::Audit(_)))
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
        Some(Command::Suppressions { file }) => !file.is_empty(),
        _ => false,
    }
}

fn command_runs_full_project_analysis(command: Option<&Command>) -> bool {
    matches!(
        command,
        None | Some(
            Command::Check(_)
                | Command::Architecture(_)
                | Command::Dupes(_)
                | Command::Health(_)
                | Command::Flags(_)
                | Command::Suppressions { .. }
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
    if matches!(command, Some(Command::Ci { .. }))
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
        Some(Command::Security(_)) => telemetry::AnalysisMode::Security,
        Some(Command::SimilarCode { .. }) => telemetry::AnalysisMode::SimilarCode,
        Some(Command::Fix(_)) => telemetry::AnalysisMode::Fix,
        Some(Command::Health(args)) if args.runtime_coverage.is_some() => {
            telemetry::AnalysisMode::ProductionCoverage
        }
        Some(Command::Audit(args)) if args.runtime_coverage.is_some() => {
            telemetry::AnalysisMode::ProductionCoverage
        }
        Some(Command::Coverage { .. }) => telemetry::AnalysisMode::ProductionCoverage,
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
            | Command::Dupes(_)
            | Command::Health(_)
            | Command::Audit(_)
            | Command::Flags(_)
            | Command::Suppressions { .. }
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
        Some(Command::Dupes(_)) => telemetry::Workflow::Dupes,
        Some(Command::Health(_)) => telemetry::Workflow::Health,
        Some(Command::Audit(_) | Command::DecisionSurface { .. }) => telemetry::Workflow::Audit,
        Some(Command::Ci { .. }) => ci_workflow(output),
        Some(Command::Coverage { .. }) => telemetry::Workflow::RuntimeCoverageSetup,
        // `report` re-renders a saved envelope for a GitHub workflow surface
        // (github-annotations / github-summary are the only accepted formats).
        Some(Command::Report { .. }) => telemetry::Workflow::GithubAction,
        Some(Command::Impact { .. }) => telemetry::Workflow::Impact,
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
        Some(Command::Mutation { .. } | Command::Extension(_)) => telemetry::Workflow::Unknown,
        Some(Command::Fix(_)) => telemetry::Workflow::Fix,
        Some(Command::Explain { .. }) => telemetry::Workflow::Explain,
        Some(
            Command::Inspect(_)
            | Command::Guard { .. }
            | Command::Trace(_)
            | Command::List(_)
            | Command::Workspaces
            | Command::Suppressions { .. }
            | Command::Schema(crate::schema::SchemaArgs { target: None, .. })
            | Command::Viz(_),
        ) => telemetry::Workflow::ProjectInventory,
        Some(Command::License { .. } | Command::Cloud { .. }) => telemetry::Workflow::License,
        Some(
            Command::SimilarCode { .. }
            | Command::Init(_)
            | Command::Hooks { .. }
            | Command::Agent { .. }
            | Command::PluginCheck
            | Command::RulePack { .. }
            | Command::Config(_)
            | Command::Recommend
            | Command::CiTemplate { .. }
            | Command::Migrate(_)
            | Command::Telemetry { .. }
            | Command::Feedback(_)
            | Command::TypeAware { .. }
            | Command::Doctor
            | Command::Schema(crate::schema::SchemaArgs {
                target: Some(_), ..
            })
            | Command::Cache { .. }
            | Command::Baselines { .. },
        ) => telemetry::Workflow::Setup,
    }
}

pub fn run_telemetry_command_if_requested(
    cli: &mut Cli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Option<ExitCode> {
    if matches!(cli.command, Some(Command::Telemetry { .. }))
        && let Some(Command::Telemetry { subcommand }) = cli.command.take()
    {
        return Some(telemetry::run(subcommand.into(), output, json_style));
    }
    None
}
