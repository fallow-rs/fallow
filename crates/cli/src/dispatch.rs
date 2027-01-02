//! Subcommand dispatch for the `fallow` command line.

use crate::audit::AuditFlags;
use crate::check::CheckFlags;
use crate::duplication::DuplicationFlags;
use crate::fix::FixFlags;
use crate::init::InitFlags;
use crate::security::SecurityFlags;
use crate::watch::WatchFlags;
use fallow_engine::health::HealthExecutionFlags;
use fallow_engine::health::HealthRunOptionsInputFlags;

/// The path in the environment variable `name`, when it is set and not empty.
fn path_from_env(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

#[path = "dispatch_cache.rs"]
mod cache;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::check::{CheckOptions, FindingFilters, TraceOptions};
use crate::cli_agent::{AgentCli, run_agent_command};
use crate::cli_args::{
    AuditGateArg, AuditWorsenedArg, BaselinesCli, CiTemplateCli, Cli, Command, CrapCoverageArg,
    EffortFilter, EmailModeArg, HealthSeverityCli, RulePackCli, SecuritySubcommand, TypeAwareCli,
    TypeAwareRequireArg,
};
use crate::cli_hooks::run_hooks_command;
use crate::cli_impact::{ImpactCrossRepoOpts, dispatch_impact};
use crate::cli_production::{DeadCodeRun, ProductionModes};
use crate::duplication::{DuplicationOptions, DuplicationOverrides};
use crate::error::emit_input_error;
use crate::health::HealthOptions;
use crate::list::ListOptions;
use crate::runtime_support::AnalysisKind;
use crate::{
    DEFAULT_MIN_INVOCATIONS_HOT, DispatchContext, audit, baseline_gate, baseline_growth, baselines,
    check, ci_template, cli_report, combined, config, duplication, explain, fix, flags, guard,
    health, init, json_style, list, migrate, onboarding, plugin_check, regression,
    resolve_audit_baseline_path, rule_pack, security, suppressions, trace_chain, trace_dependency,
    trace_error, trace_path, watch,
};
use fallow_config::PlannedAnalysis;
use fallow_engine::resolved_run::ResolvedRun;

#[path = "dispatch_inspect.rs"]
mod inspect_dispatch;
#[path = "dispatch_type_aware_check.rs"]
mod type_aware_check;
#[path = "dispatch_type_aware.rs"]
mod type_aware_status;

use type_aware_check::validate_type_aware_check_options;
#[path = "dispatch_health_options.rs"]
mod health_options;
use health_options::{
    health_coverage_inputs, health_gate_options, health_threshold_overrides,
    stale_threshold_override_choice,
};
#[path = "dispatch_baselines.rs"]
mod baselines_dispatch;
use baselines_dispatch::dispatch_baselines_command;
#[path = "dispatch_audit_inputs.rs"]
mod audit_inputs;
use audit_inputs::{
    ResolvedAuditInputs, audit_css_deep_enabled, audit_css_enabled, audit_fail_on_findings,
    audit_fail_on_weakening, audit_gate_test_files, audit_growth_switch, audit_renders_brief,
    is_agent_gate, note_inert_health_flags, resolve_audit_inputs,
};
#[path = "dispatch_audit_command.rs"]
mod audit_command;
use audit_command::dispatch_audit_command;
#[path = "dispatch_audit_staged.rs"]
mod audit_staged;

#[path = "dispatch_list.rs"]
mod list_dispatch;
#[path = "dispatch_mutation.rs"]
mod mutation_dispatch;
use list_dispatch::dispatch_list_command;
#[path = "dispatch_rule_pack.rs"]
mod rule_pack_dispatch;
use mutation_dispatch::{dispatch_mutation_command, dispatch_similar_code};
use rule_pack_dispatch::dispatch_rule_pack_command;

#[expect(
    clippy::too_many_lines,
    reason = "the command router is intentionally an exhaustive top-level dispatch table"
)]
pub fn dispatch_subcommand(command: Command, dispatch: &DispatchContext<'_>) -> ExitCode {
    let cli = dispatch.cli;
    let root = dispatch.root;
    let output = dispatch.output;
    let quiet = dispatch.quiet;
    match command {
        Command::Extension(argv) => crate::ext_dispatch::dispatch(argv, dispatch),
        Command::Check(args) => dispatch_check_command(*args, dispatch),
        Command::Architecture(args) => dispatch_architecture_command(*args, dispatch),
        Command::Watch { no_clear } => dispatch_watch(dispatch, no_clear),
        Command::Setup(crate::cli_args::SetupCli::TypeAware { subcommand }) => match subcommand {
            TypeAwareCli::Install(command) => {
                crate::ext_dispatch::dispatch_install(command, dispatch)
            }
            TypeAwareCli::Status => type_aware_status::dispatch_status(dispatch),
        },
        Command::Doctor => unreachable!("doctor bypasses the normal dispatch epilogue"),
        similar @ Command::SimilarCode { .. } => dispatch_similar_code(dispatch, similar),
        Command::Mutation { subcommand, args } => {
            dispatch_mutation_command(dispatch, subcommand, *args)
        }
        Command::Inspect(args) => inspect_dispatch::dispatch_inspect(dispatch, *args),
        Command::Trace(args) => match *args {
            crate::cli_args::TraceArgs {
                subcommand: None,
                symbol,
                dependency,
                specifier,
                sites,
                limit,
                cursor,
                path,
                eager_only,
                callers,
                callees,
                depth,
            } => {
                if let Some(package_name) = dependency {
                    return dispatch_trace_dependency(
                        dispatch,
                        trace_dependency::TraceDependencyTarget {
                            package_name,
                            specifiers: specifier,
                            sites,
                            limit,
                            cursor,
                            callers,
                            depth,
                        },
                    );
                }
                dispatch_trace_command(
                    dispatch,
                    symbol,
                    &path,
                    eager_only,
                    TraceChainFlags {
                        callers,
                        callees,
                        depth,
                        limit,
                    },
                )
            }
            crate::cli_args::TraceArgs {
                subcommand: Some(crate::cli_args::TraceCli::Error { trace_file }),
                ..
            } => trace_error::run_trace_error(&trace_error::TraceErrorOptions {
                root: dispatch.root,
                output: dispatch.output,
                json_style: dispatch.json_style,
                quiet: dispatch.quiet,
                resolve: &|| dispatch.resolve_run(),
                trace_file: trace_file.as_deref(),
            }),
        },
        Command::Fix(args) => dispatch_fix_command(&args, dispatch),
        Command::Init(args) => dispatch_init_command(&args, root, quiet),
        Command::Hooks(gate) => crate::cli_hooks::run_gate(gate),
        Command::Setup(crate::cli_args::SetupCli::Hooks { subcommand }) => {
            run_hooks_command(root, subcommand, output, dispatch.json_style)
        }
        Command::Setup(crate::cli_args::SetupCli::Agent { subcommand }) => {
            dispatch_agent_command(dispatch, subcommand)
        }
        Command::Connect(command) => crate::ext_dispatch::dispatch_connect(command, dispatch),
        Command::Config(crate::cli_args::ConfigCli::Plugins) => {
            plugin_check::run_plugin_check(dispatch)
        }
        Command::Config(crate::cli_args::ConfigCli::RulePack { subcommand }) => {
            dispatch_rule_pack_command(dispatch, subcommand)
        }
        Command::Guard { files } => dispatch_guard_command(dispatch, &files),
        Command::Setup(crate::cli_args::SetupCli::CiTemplate { subcommand }) => {
            dispatch_ci_template_command(subcommand)
        }
        Command::Config(crate::cli_args::ConfigCli::Show(args)) => {
            config::run_config_command(dispatch, &args)
        }
        Command::Setup(crate::cli_args::SetupCli::Recommend) => {
            onboarding::run_recommend(root, output, dispatch.json_style)
        }
        list @ Command::Project(
            crate::cli_args::ProjectCli::Workspaces { .. }
            | crate::cli_args::ProjectCli::Boundaries { .. }
            | crate::cli_args::ProjectCli::Info(_),
        ) => dispatch_list_command(&list, dispatch),
        Command::Duplication(args) => dispatch_duplication_command(*args, dispatch),
        Command::Health(args) => dispatch_health_command(*args, dispatch),
        Command::Flags(args) => {
            let crate::cli_args::FlagsArgs {
                top,
                retirement,
                reasons,
                sort,
                flag_age,
                min_age,
                flag_state,
                max_flag_age,
            } = *args;
            dispatch_flags_command(
                dispatch,
                top,
                retirement.then_some(flags::RetirementArgs {
                    reasons,
                    sort,
                    flag_age,
                    min_age,
                    flag_state,
                    max_flag_age,
                }),
            )
        }
        Command::Project(crate::cli_args::ProjectCli::Suppressions { file }) => {
            dispatch_suppressions_command(dispatch, &file)
        }
        Command::Explain { rule } => {
            explain::run_explain(&rule.join(" "), output, dispatch.json_style)
        }
        Command::Audit(args) if args.decisions => {
            dispatch_decision_surface(dispatch, args.max_decisions)
        }
        Command::Audit(args) => dispatch_audit_command(*args, dispatch),
        Command::Config(crate::cli_args::ConfigCli::Cache { subcommand }) => {
            cache::run(dispatch, &subcommand)
        }
        Command::Config(crate::cli_args::ConfigCli::Baselines { subcommand }) => {
            dispatch_baselines_command(dispatch, &subcommand)
        }
        Command::Project(crate::cli_args::ProjectCli::Impact {
            subcommand,
            all,
            sort,
            limit,
        }) => dispatch_impact(
            root,
            quiet,
            output,
            dispatch.json_style,
            subcommand,
            ImpactCrossRepoOpts { all, sort, limit },
        ),
        Command::Security(args) => dispatch_security_command(*args, dispatch),
        Command::Viz(args) => crate::viz::dispatch(
            dispatch,
            args.output.as_deref(),
            args.no_open,
            args.viz_format,
        ),
        Command::Report {
            from,
            changed_files,
            mutation_report,
            mutation_not_run,
        } => {
            if let Some(paths) = changed_files {
                return cli_report::scope_saved(&from, &paths, root, output);
            }
            let input = mutation_report
                .as_deref()
                .map(cli_report::MutationInput::Report)
                .or_else(|| mutation_not_run.map(cli_report::MutationInput::NotRun));
            cli_report::run_report(
                &from,
                output,
                root,
                crate::runtime_support::ConfigFlags::from_cli(cli),
                cli.quiet,
                input.map(|input| cli_report::MutationRequest {
                    input,
                    root_flag: cli.root.as_deref(),
                }),
            )
        }
        Command::Schema(_) => unreachable!("handled above"),
        Command::Migrate(args) => dispatch_migrate_command(*args, dispatch),
        Command::Runtime(command) => crate::ext_dispatch::dispatch_coverage(command, dispatch),
    }
}

pub fn type_aware_status_output(
    root: &Path,
    status: fallow_type_aware::TypeAwareStatus,
    policy: &fallow_config::TypeAwareConfig,
) -> fallow_output::TypeAwareStatusOutput {
    let companion_path = status.companion_path.as_deref().map(|path| {
        if let Ok(relative) = path.strip_prefix(root)
            && !relative.as_os_str().is_empty()
        {
            relative.to_string_lossy().replace('\\', "/")
        } else {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        }
    });
    let remediation = status.remediation.map(|message| {
        let without_root = message.replace(root.to_string_lossy().as_ref(), ".");
        status.companion_path.as_deref().map_or_else(
            || without_root.clone(),
            |path| {
                without_root.replace(
                    path.to_string_lossy().as_ref(),
                    companion_path.as_deref().unwrap_or("fallow-type-aware"),
                )
            },
        )
    });
    fallow_output::TypeAwareStatusOutput {
        schema_version: fallow_types::envelope::SchemaVersion(
            fallow_output::TYPE_AWARE_STATUS_SCHEMA_VERSION,
        ),
        version: fallow_types::envelope::ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
        available: status.available,
        discovery_source: status.discovery_source.map(str::to_string),
        companion_path,
        package_version: status.package_version,
        protocol_version: status.protocol_version,
        backend_family: status.backend_family,
        backend_version: status.backend_version,
        remediation,
        require: policy.require,
        unresolved_types: policy.unresolved_types,
    }
}

/// Destructure the `Command::Check` arm and forward to `dispatch_check`.
fn dispatch_check_command(
    args: crate::cli_args::CheckArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let filters = check_finding_filters(&args);
    let crate::cli_args::CheckArgs {
        include_duplication,
        trace,
        trace_file,
        trace_dependency,
        impact_closure,
        symbol_impact,
        top,
        file,
        finding_id,
        path,
        ..
    } = args;

    let finding_ids = match fallow_engine::dead_code::FindingIdFilter::parse(&finding_id) {
        Ok(filter) => filter,
        Err(message) => {
            return emit_input_error(&format!("--finding-id: {message}"), dispatch.output);
        }
    };

    let scope = match crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)
    {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    dispatch_check(
        dispatch,
        &CheckDispatchArgs {
            filters,
            trace_opts: TraceOptions {
                trace_export: trace,
                trace_file,
                trace_dependency,
                impact_closure,
                symbol_impact,
                performance: dispatch.cli.performance,
            },
            include_duplication,
            type_aware: dispatch.cli.type_aware_override(),
            type_aware_project: dispatch.cli.type_aware_project.clone(),
            type_aware_require: dispatch.cli.type_aware_require,
            top,
            file,
            scope,
            finding_ids,
            surface: check::CheckSurface::DeadCode,
        },
    )
}

#[path = "dispatch_architecture.rs"]
mod architecture;
use architecture::dispatch_architecture_command;
pub fn check_finding_filters(args: &crate::cli_args::CheckArgs) -> FindingFilters {
    FindingFilters {
        selection: args.selectors.0,
        architecture_selection: check::ArchitectureSelection::Exclude,
    }
}

/// The call-chain flags of `fallow trace FILE:SYMBOL`.
#[derive(Clone, Copy)]
struct TraceChainFlags {
    callers: bool,
    callees: bool,
    depth: Option<u32>,
    limit: Option<u16>,
}

fn dispatch_trace_dependency(
    dispatch: &DispatchContext<'_>,
    target: trace_dependency::TraceDependencyTarget,
) -> ExitCode {
    trace_dependency::run_trace_dependency(&trace_dependency::TraceDependencyOptions {
        output: dispatch.output,
        json_style: dispatch.json_style,
        quiet: dispatch.quiet,
        resolve: &|| dispatch.resolve_run(),
        target,
    })
}

fn dispatch_trace_command(
    dispatch: &DispatchContext<'_>,
    symbol: Option<String>,
    path: &[String],
    eager_only: bool,
    chain: TraceChainFlags,
) -> ExitCode {
    let TraceChainFlags {
        callers,
        callees,
        depth,
        limit,
    } = chain;
    if let [from, to] = path {
        return trace_path::run_trace_path(&trace_path::TracePathOptions {
            output: dispatch.output,
            json_style: dispatch.json_style,
            quiet: dispatch.quiet,
            resolve: &|| dispatch.resolve_run(),
            from,
            to,
            eager_only,
        });
    }
    let Some(symbol) = symbol else {
        return emit_input_error(
            "trace requires a FILE:SYMBOL target or --path <FROM> <TO>",
            dispatch.output,
        );
    };
    trace_chain::run_trace(&trace_chain::TraceChainOptions {
        output: dispatch.output,
        json_style: dispatch.json_style,
        quiet: dispatch.quiet,
        resolve: &|| dispatch.resolve_run(),
        target: symbol,
        callers,
        callees,
        depth: depth.unwrap_or(fallow_types::trace_chain::DEFAULT_TRACE_DEPTH),
        limit,
    })
}

fn dispatch_security_command(
    args: crate::cli_args::SecurityArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::SecurityArgs {
        selectors,
        subcommand,
        runtime_coverage,
        min_invocations_hot,
        file,
        gate,
        candidates,
        surface,
        path,
    } = args;

    let scope = match crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)
    {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    let gate = gate.map(security::SecurityGateArg::into_mode);
    let output = dispatch.output;
    let derived_flags = SecurityDerivedFlagState {
        output,
        json_style: dispatch.json_style,
        runtime_coverage: runtime_coverage.as_deref(),
        min_invocations_hot,
        file: file.as_slice(),
        gate,
        candidates,
        surface,
    };
    if let Some(code) = try_run_security_survivors(subcommand.as_ref(), &derived_flags) {
        return code;
    }

    let scoped_files = scoped_security_files(&file, subcommand.as_ref());
    run_security_blind_spots_or_default(
        dispatch,
        &SecurityRunInputs {
            selection: selectors.0,
            scoped_files: &scoped_files,
            subcommand: &subcommand,
            runtime_coverage: runtime_coverage.as_deref(),
            min_invocations_hot,
            gate,
            surface,
            scope,
        },
        &derived_flags,
    )
}

/// Inputs threaded from the security dispatcher into the run step. Borrows the
/// scoped file list and subcommand so they outlive the `SecurityOptions`.
struct SecurityRunInputs<'a> {
    selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
    scoped_files: &'a [PathBuf],
    subcommand: &'a Option<SecuritySubcommand>,
    runtime_coverage: Option<&'a Path>,
    min_invocations_hot: u64,
    gate: Option<security::SecurityGateMode>,
    surface: bool,
    scope: Option<PathBuf>,
}

/// Build `SecurityOptions` and run either the blind-spots or default analysis.
fn run_security_blind_spots_or_default(
    dispatch: &DispatchContext<'_>,
    inputs: &SecurityRunInputs<'_>,
    derived_flags: &SecurityDerivedFlagState<'_>,
) -> ExitCode {
    let blind_spots = matches!(
        inputs.subcommand,
        Some(SecuritySubcommand::BlindSpots { .. })
    );
    if blind_spots && let Some(code) = validate_security_blind_spots_flags(derived_flags) {
        return code;
    }
    // The format error comes before a config error.
    let format = if blind_spots {
        security::validate_derived_security_output(dispatch.output, "blind-spots")
    } else {
        security::validate_security_output(dispatch.output)
    };
    if let Err(code) = format {
        return code;
    }
    dispatch.run_resolved(|run| {
        let opts = security::SecurityOptions {
            selection: inputs.selection,
            root: dispatch.root,
            run,
            output: dispatch.output,
            json_style: dispatch.json_style,
            flags: fallow_types::flag_set!(SecurityFlags {
                NO_CACHE: dispatch.cli.no_cache,
                QUIET: dispatch.quiet,
                ALLOW_REMOTE_EXTENDS: dispatch.cli.allow_remote_extends,
                FAIL_ON_FINDINGS: dispatch.fail_on_findings,
                SUMMARY: dispatch.cli.summary,
                USE_SHARED_DIFF_INDEX: true,
                CANDIDATES: blind_spots || derived_flags.candidates,
                SURFACE: inputs.surface,
                EXPLAIN: dispatch.cli.explain,
            }),
            threads: dispatch.threads,
            sarif_file: dispatch.cli.sarif_file.as_deref(),
            changed_since: dispatch.cli.changed_since.as_deref(),
            workspace: dispatch.cli.workspace.as_deref(),
            changed_workspaces: dispatch.cli.changed_workspaces.as_deref(),
            file: inputs.scoped_files,
            scope: inputs.scope.clone(),
            gate: inputs.gate,
            runtime_coverage: inputs.runtime_coverage,
            min_invocations_hot: inputs.min_invocations_hot,
        };
        if blind_spots {
            security::run_blind_spots(&opts)
        } else {
            security::run(&opts)
        }
    })
}

/// Handle `fallow security survivors` as an early return. Returns `Some(code)`
/// when the subcommand is `survivors` (validated then run); `None` otherwise.
fn try_run_security_survivors(
    subcommand: Option<&SecuritySubcommand>,
    flags: &SecurityDerivedFlagState<'_>,
) -> Option<ExitCode> {
    let Some(SecuritySubcommand::Survivors {
        candidates,
        verdicts,
        require_verdict_for_each_candidate,
    }) = subcommand
    else {
        return None;
    };
    if let Some(code) = validate_security_survivors_flags(flags) {
        return Some(code);
    }
    Some(security::run_survivors(
        &security::SecuritySurvivorsOptions {
            output: flags.output,
            json_style: flags.json_style,
            candidates,
            verdicts,
            require_verdict_for_each_candidate: *require_verdict_for_each_candidate,
        },
    ))
}

/// Build the scoped file list, folding in `blind-spots` extra `--file` values.
fn scoped_security_files(
    file: &[PathBuf],
    subcommand: Option<&SecuritySubcommand>,
) -> Vec<PathBuf> {
    let mut scoped_files = file.to_vec();
    if let Some(SecuritySubcommand::BlindSpots {
        file: blind_spot_files,
    }) = subcommand
    {
        scoped_files.extend(blind_spot_files.iter().cloned());
    }
    scoped_files
}

struct SecurityDerivedFlagState<'a> {
    output: fallow_config::OutputFormat,
    json_style: json_style::JsonStyle,
    runtime_coverage: Option<&'a Path>,
    min_invocations_hot: u64,
    file: &'a [PathBuf],
    gate: Option<security::SecurityGateMode>,
    candidates: bool,
    surface: bool,
}

fn validate_security_survivors_flags(flags: &SecurityDerivedFlagState<'_>) -> Option<ExitCode> {
    let flag = if flags.runtime_coverage.is_some() {
        Some("--runtime-coverage")
    } else if flags.min_invocations_hot != DEFAULT_MIN_INVOCATIONS_HOT {
        Some("--min-invocations-hot")
    } else if !flags.file.is_empty() {
        Some("--file")
    } else if flags.gate.is_some() {
        Some("--gate")
    } else if flags.candidates {
        Some("--candidates")
    } else if flags.surface {
        Some("--surface")
    } else {
        None
    }?;
    Some(emit_input_error(
        &format!("{flag} is not valid with `fallow security survivors`."),
        flags.output,
    ))
}

fn validate_security_blind_spots_flags(flags: &SecurityDerivedFlagState<'_>) -> Option<ExitCode> {
    let flag = if flags.runtime_coverage.is_some() {
        Some("--runtime-coverage")
    } else if flags.min_invocations_hot != DEFAULT_MIN_INVOCATIONS_HOT {
        Some("--min-invocations-hot")
    } else if flags.gate.is_some() {
        Some("--gate")
    } else if flags.candidates {
        Some("--candidates")
    } else if flags.surface {
        Some("--surface")
    } else {
        None
    }?;
    Some(emit_input_error(
        &format!("{flag} is not valid with `fallow security blind-spots`."),
        flags.output,
    ))
}

fn dispatch_duplication_command(
    args: crate::cli_args::DuplicationArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::DuplicationArgs {
        rules,
        mode,
        near,
        min_tokens,
        min_lines,
        min_occurrences,
        threshold,
        skip_local,
        ignore_symlinks,
        no_ignore_symlinks,
        test_profile,
        cross_language,
        ignore_imports,
        no_ignore_imports,
        top,
        no_fragments,
        trace,
        path,
    } = args;

    let scope = match crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)
    {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    dispatch_duplication(
        dispatch,
        &DuplicationDispatchArgs {
            overrides: DuplicationOverrides {
                rules: rules.0,
                mode,
                near,
                threshold,
                min_tokens,
                min_lines,
                min_occurrences,
                skip_local,
                ignore_symlinks: resolve_negatable_flag(ignore_symlinks, no_ignore_symlinks),
                cross_language,
                ignore_imports: resolve_negatable_flag(ignore_imports, no_ignore_imports),
                test_profile,
            },
            top,
            no_fragments,
            trace,
            scope,
        },
    )
}

fn dispatch_agent_command(dispatch: &DispatchContext<'_>, subcommand: AgentCli) -> ExitCode {
    run_agent_command(
        dispatch.root,
        dispatch.cli.root.is_some(),
        subcommand,
        dispatch.output,
        dispatch.json_style,
    )
}

fn dispatch_init_command(args: &crate::cli_args::InitArgs, root: &Path, quiet: bool) -> ExitCode {
    let crate::cli_args::InitArgs {
        toml,
        agents,
        hooks,
        decline,
    } = *args;

    init::run_init(&init::InitOptions {
        root,
        flags: fallow_types::flag_set!(InitFlags {
            USE_TOML: toml,
            AGENTS: agents,
            HOOKS: hooks,
            DECLINE: decline,
            QUIET: quiet,
        }),
    })
}

fn dispatch_fix_command(
    args: &crate::cli_args::FixArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::FixArgs {
        plan,
        dry_run,
        journal,
        yes: _,
        no_create_config,
        path,
    } = args;

    if let Some(action) = journal.action() {
        return dispatch_fix_journal(dispatch, action);
    }

    let scope = match crate::scope_path::resolve_command_scope(
        dispatch.root,
        dispatch.output,
        path.clone(),
    ) {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    dispatch_fix(
        dispatch,
        &FixDispatchArgs {
            plan: plan.as_deref(),
            dry_run: *dry_run,
            no_create_config: *no_create_config,
            scope,
        },
    )
}

fn dispatch_fix_journal(dispatch: &DispatchContext<'_>, action: fix::JournalAction) -> ExitCode {
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    fix::run_journal_action(
        action,
        dispatch.root,
        dispatch.output,
        dispatch.json_style,
        dispatch.quiet,
        DeadCodeRun::new(dispatch, &pending),
    )
}

fn dispatch_migrate_command(
    args: crate::cli_args::MigrateArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::MigrateArgs {
        upgrade,
        toml,
        jsonc,
        dry_run,
        from,
    } = args;

    if let Some(command) = upgrade {
        return migrate::v4::run(dispatch, command);
    }
    migrate::run_migrate(
        dispatch.root,
        toml,
        jsonc,
        dry_run,
        from.as_deref(),
        dispatch.output,
    )
}

fn dispatch_ci_template_command(subcommand: CiTemplateCli) -> ExitCode {
    match subcommand {
        CiTemplateCli::Gitlab { vendor, force } => {
            ci_template::run_gitlab_template(&ci_template::GitlabTemplateOptions {
                vendor_dir: vendor,
                force,
            })
        }
    }
}

fn dispatch_health_command(
    args: crate::cli_args::HealthArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::HealthArgs {
        selectors,
        max_cyclomatic,
        max_cognitive,
        max_crap,
        max_file_lines,
        top,
        sort,
        complexity,
        complexity_breakdown,
        file_scores,
        coverage_gaps,
        shallow_directories,
        hotspots,
        ownership,
        ownership_emails,
        targets,
        type_coupling,
        css,
        effort,
        score,
        min_score,
        min_severity,
        fail_on_stale_threshold_override,
        no_fail_on_stale_threshold_override,
        since,
        churn_file,
        min_commits,
        save_snapshot,
        trend,
        trend_from,
        coverage,
        coverage_root,
        crap_coverage,
        fail_on_unmatched_coverage,
        runtime_coverage,
        mutation_report,
        min_invocations_hot,
        min_observation_volume,
        low_traffic_threshold,
        path,
    } = args;

    let scope = match crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)
    {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    let ownership = ownership || ownership_emails.is_some();
    let hotspots = hotspots || ownership;
    let args = HealthDispatchArgs {
        selection: selectors.0,
        max_cyclomatic,
        max_cognitive,
        max_crap,
        max_file_lines,
        top,
        sort,
        flags: fallow_types::flag_set!(HealthDispatchArgsFlags {
            COMPLEXITY: complexity,
            COMPLEXITY_BREAKDOWN: complexity_breakdown,
            FILE_SCORES: file_scores,
            COVERAGE_GAPS: coverage_gaps,
            SHALLOW_DIRECTORIES: shallow_directories,
            HOTSPOTS: hotspots,
            OWNERSHIP: ownership,
            TARGETS: targets,
            TYPE_COUPLING: type_coupling,
            CSS: css,
            SCORE: score,
            REPORT_ONLY: dispatch.cli.report_only,
            TREND: trend || trend_from.is_some(),
            FAIL_ON_STALE_BASELINE: dispatch.cli.fail_on_stale_baseline,
            FAIL_ON_PARSE_ERROR: dispatch.cli.fail_on_parse_error,
            FAIL_ON_UNMATCHED_COVERAGE: fail_on_unmatched_coverage,
        }),
        ownership_emails: ownership_emails.map(EmailModeArg::to_config),
        effort,
        min_score,
        min_severity: min_severity.map(HealthSeverityCli::to_health_severity),
        stale_threshold_override: stale_threshold_override_choice(
            fail_on_stale_threshold_override,
            no_fail_on_stale_threshold_override,
        ),
        since: since.as_deref(),
        churn_file: churn_file.as_deref(),
        min_commits,
        save_snapshot: save_snapshot.as_ref(),
        trend_from: trend_from.as_deref(),
        coverage: coverage.as_deref(),
        coverage_root: coverage_root.as_deref(),
        crap_coverage: crap_coverage.map(CrapCoverageArg::to_config),
        runtime_coverage: runtime_coverage.as_deref(),
        mutation_report: mutation_report.as_deref(),
        min_invocations_hot,
        min_observation_volume,
        low_traffic_threshold,
        scope,
    };
    dispatch_health(dispatch, &args)
}

fn dispatch_flags_command(
    dispatch: &DispatchContext<'_>,
    top: Option<usize>,
    retirement: Option<flags::RetirementArgs>,
) -> ExitCode {
    let cli = dispatch.cli;
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    flags::run_flags(&flags::FlagsOptions {
        root: dispatch.root,
        output: dispatch.output,
        json_style: dispatch.json_style,
        no_cache: cli.no_cache,
        quiet: dispatch.quiet,
        run: DeadCodeRun::new(dispatch, &pending),
        workspace: cli.workspace.as_deref(),
        changed_workspaces: cli.changed_workspaces.as_deref(),
        changed_since: cli.changed_since.as_deref(),
        explain: cli.explain,
        top,
        retirement,
        regression: dispatch.regression_opts(false),
        regression_flag: first_regression_flag(cli),
    })
}

/// The first regression-gate option on the command line, if any.
pub fn first_regression_flag(cli: &Cli) -> Option<&'static str> {
    [
        (cli.fail_on_regression, "--fail-on-regression"),
        (cli.regression_baseline.is_some(), "--regression-baseline"),
        (
            cli.save_regression_baseline.is_some(),
            "--save-regression-baseline",
        ),
        (cli.tolerance != "0", "--tolerance"),
    ]
    .into_iter()
    .find_map(|(used, flag)| used.then_some(flag))
}

fn dispatch_suppressions_command(
    dispatch: &DispatchContext<'_>,
    file: &[std::path::PathBuf],
) -> ExitCode {
    suppressions::run_from_dispatch(dispatch, file)
}

fn dispatch_guard_command(dispatch: &DispatchContext<'_>, files: &[String]) -> ExitCode {
    guard::run_guard(&guard::GuardOptions {
        output: dispatch.output,
        json_style: dispatch.json_style,
        resolve: &|| dispatch.resolve_run(),
        files,
    })
}

struct CheckDispatchArgs {
    filters: FindingFilters,
    trace_opts: TraceOptions,
    include_duplication: bool,
    type_aware: Option<bool>,
    type_aware_project: Vec<std::path::PathBuf>,
    type_aware_require: Option<TypeAwareRequireArg>,
    top: Option<usize>,
    file: Vec<std::path::PathBuf>,
    scope: Option<std::path::PathBuf>,
    finding_ids: Option<fallow_engine::dead_code::FindingIdFilter>,
    surface: check::CheckSurface,
}

fn dispatch_watch(dispatch: &DispatchContext<'_>, no_clear: bool) -> ExitCode {
    let cli = dispatch.cli;
    watch::run_watch(&watch::WatchOptions {
        root: dispatch.root,
        config_path: &cli.config,
        output: dispatch.output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(WatchFlags {
            QUIET: dispatch.quiet,
            CLEAR_SCREEN: !no_clear,
            EXPLAIN: cli.explain,
            SHOW_CASCADE: cli.show_cascade,
        }),
        resolve: &|| dispatch.resolve_run(),
        type_aware: cli.type_aware_override(),
        type_aware_projects: &cli.type_aware_project,
        type_aware_require: cli.type_aware_require.map(Into::into),
        baseline: cli.baseline.as_deref(),
        no_baseline: cli.no_baseline,
    })
}

struct FixDispatchArgs<'a> {
    plan: Option<&'a std::path::Path>,
    dry_run: bool,
    no_create_config: bool,
    scope: Option<std::path::PathBuf>,
}

fn dispatch_fix(dispatch: &DispatchContext<'_>, args: &FixDispatchArgs<'_>) -> ExitCode {
    let cli = dispatch.cli;
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    fix::run_fix(&fix::FixOptions {
        plan: args.plan,
        root: dispatch.root,
        config_path: &cli.config,
        output: dispatch.output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(FixFlags {
            QUIET: dispatch.quiet,
            EMIT_OUTPUT: true,
            DRY_RUN: args.dry_run,
            NO_CREATE_CONFIG: args.no_create_config,
            SHOW_CASCADE: cli.show_cascade,
        }),
        run: DeadCodeRun::new(dispatch, &pending),
        type_aware: cli.type_aware_override(),
        type_aware_projects: &cli.type_aware_project,
        type_aware_require: cli.type_aware_require.map(Into::into),
        scope: fix::FixScope::of_cli(cli, args.scope.clone()),
    })
}

fn dispatch_check(dispatch: &DispatchContext<'_>, args: &CheckDispatchArgs) -> ExitCode {
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    if let Some(code) = validate_type_aware_check_options(dispatch, args) {
        return code;
    }
    dispatch.gated_command_run(
        &pending,
        fallow_engine::baseline::BaselineKind::DeadCode,
        baseline_growth::GrowthOwner::DeadCode,
        |run, baseline| dispatch_check_run(dispatch, args, run, baseline),
    )
}

fn dispatch_check_run(
    dispatch: &DispatchContext<'_>,
    args: &CheckDispatchArgs,
    run: &ResolvedRun,
    baseline: Option<&Path>,
) -> ExitCode {
    let cli = dispatch.cli;
    let dead_code = match crate::cli_production::dead_code_runnable(run, dispatch.output) {
        Ok(dead_code) => dead_code,
        Err(code) => return code,
    };
    check::run_check(&CheckOptions {
        root: dispatch.root,
        config_path: &cli.config,
        output: dispatch.output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(CheckFlags {
            QUIET: dispatch.quiet,
            FAIL_ON_FINDINGS: dispatch.fail_on_findings,
            NO_PACKAGE_BASELINES: cli.no_package_baselines,
            USE_SHARED_DIFF_INDEX: true,
            FAIL_ON_STALE_BASELINE: cli.fail_on_stale_baseline,
            INCLUDE_DUPLICATION: args.include_duplication,
            EXPLAIN: cli.explain,
            INCLUDE_ENTRY_EXPORTS: cli.include_entry_exports,
            SHOW_CASCADE: cli.show_cascade,
            FAIL_ON_PARSE_ERROR: cli.fail_on_parse_error,
            SUMMARY: cli.summary,
            DEFER_PERFORMANCE: true,
            EXPLAIN_SKIPPED: cli.explain_skipped,
        }),
        filters: &args.filters,
        changed_since: cli.changed_since.as_deref(),
        changed_files: None,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        diff_index: None,
        baseline,
        save_baseline: cli.save_baseline.as_deref(),
        sarif_file: cli.sarif_file.as_deref(),
        run: dead_code,
        workspace: cli.workspace.as_deref(),
        changed_workspaces: cli.changed_workspaces.as_deref(),
        group_by: cli.group_by,
        type_aware: args.type_aware,
        type_aware_config_override: None,
        type_aware_projects: &args.type_aware_project,
        type_aware_require: args.type_aware_require.map(Into::into),
        trace_opts: &args.trace_opts,
        top: args.top,
        file: &args.file,
        scope: args.scope.clone(),
        finding_ids: args.finding_ids.as_ref(),
        regression_opts: dispatch.regression_opts(
            cli.changed_since.is_some()
                || cli.workspace.is_some()
                || cli.changed_workspaces.is_some()
                || !args.file.is_empty()
                || args.scope.is_some(),
        ),
        handover: crate::check::RunHandover::default(),
        analysis_snapshot: fallow_config::AnalysisSnapshot::Current,
        surface: args.surface,
    })
}

/// Resolve a `--flag` / `--no-flag` pair: `Some(false)` for the opt-out,
/// `Some(true)` for the opt-in, `None` to defer to config. clap's
/// `conflicts_with` guarantees that the two are never both set.
pub const fn resolve_negatable_flag(opt_in: bool, opt_out: bool) -> Option<bool> {
    if opt_out {
        Some(false)
    } else if opt_in {
        Some(true)
    } else {
        None
    }
}

struct DuplicationDispatchArgs {
    overrides: DuplicationOverrides,
    top: Option<usize>,
    no_fragments: bool,
    trace: Option<String>,
    scope: Option<std::path::PathBuf>,
}

fn dispatch_duplication(
    dispatch: &DispatchContext<'_>,
    args: &DuplicationDispatchArgs,
) -> ExitCode {
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    dispatch.gated_command_run(
        &pending,
        fallow_engine::baseline::BaselineKind::Duplication,
        baseline_growth::GrowthOwner::Duplication,
        |run, baseline| dispatch_duplication_run(dispatch, args, run, baseline),
    )
}

fn dispatch_duplication_run(
    dispatch: &DispatchContext<'_>,
    args: &DuplicationDispatchArgs,
    run: &ResolvedRun,
    baseline: Option<&Path>,
) -> ExitCode {
    let cli = dispatch.cli;
    let (output, quiet) = (dispatch.output, dispatch.quiet);
    let duplication =
        match crate::cli_production::required_runnable(run, PlannedAnalysis::Duplication, output) {
            Ok(duplication) => duplication,
            Err(code) => return code,
        };
    duplication::run_duplication(&DuplicationOptions {
        root: dispatch.root,
        output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(DuplicationFlags {
            NO_CACHE: cli.no_cache,
            QUIET: quiet,
            FAIL_ON_STALE_BASELINE: cli.fail_on_stale_baseline,
            FAIL_ON_FINDINGS: dispatch.fail_on_findings,
            FAIL_ON_PARSE_ERROR: cli.fail_on_parse_error,
            USE_SHARED_DIFF_INDEX: true,
            NO_PACKAGE_BASELINES: cli.no_package_baselines,
            EXPLAIN: cli.explain,
            EXPLAIN_SKIPPED: cli.explain_skipped,
            SUMMARY: cli.summary,
            PERFORMANCE: cli.performance,
            INCLUDE_FRAGMENTS: !args.no_fragments,
        }),
        overrides: args.overrides,
        top: args.top,
        baseline_path: baseline,
        save_baseline_path: cli.save_baseline.as_deref(),
        run: duplication,
        trace: args.trace.as_deref(),
        changed_since: cli.changed_since.as_deref(),
        diff_index: None,
        changed_files: None,
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Run,
        workspace: cli.workspace.as_deref(),
        changed_workspaces: cli.changed_workspaces.as_deref(),
        group_by: cli.group_by,
        scope: args.scope.clone(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FlagOverride {
    Inherit,
    Enable,
    Disable,
}

impl FlagOverride {
    const fn from_switches(enable: bool, disable: bool) -> Self {
        if disable {
            Self::Disable
        } else if enable {
            Self::Enable
        } else {
            Self::Inherit
        }
    }
}

fallow_types::flag_set! {
    /// Flags for [`AuditDispatchArgs`].
    struct AuditDispatchArgsFlags {
        NO_CSS,
        /// `--no-fail-on-weakening`.
        NO_FAIL_ON_WEAKENING,
        NO_FAIL_ON_BASELINE_GROWTH,
        BRIEF,
        /// Emit the agent-contract walkthrough guide instead of the brief body.
        WALKTHROUGH_GUIDE,
        /// Render the existing walkthrough guide as a staged human/markdown tour.
        WALKTHROUGH,
        /// Expand the Cleared panel (de-prioritized + viewed) in the tour.
        SHOW_CLEARED,
        /// Expand the de-prioritized units in the human focus map.
        SHOW_DEPRIORITIZED,
    }
}

struct AuditDispatchArgs {
    dead_code_baseline: Option<PathBuf>,
    health_baseline: Option<PathBuf>,
    duplication_baseline: Option<PathBuf>,
    max_crap: Option<f64>,
    coverage: Option<PathBuf>,
    coverage_root: Option<PathBuf>,
    only: Vec<AnalysisKind>,
    skip: Vec<AnalysisKind>,
    flags: AuditDispatchArgsFlags,
    css_deep: FlagOverride,
    gate: Option<AuditGateArg>,
    worsened: Option<AuditWorsenedArg>,
    fail_on_findings: FlagOverride,
    /// `--fail-on-weakening`, with the listed kinds. A bare flag gives `all`.
    fail_on_weakening: Option<Vec<crate::cli_args::WeakeningKindArg>>,
    /// `--gate-test-files` (`Some(true)`) or `--no-gate-test-files`.
    gate_test_files: Option<bool>,
    /// Validated scoped config-change approvals from CLI or Action handoff file.
    config_approvals: Vec<fallow_engine::diff_risk::approvals::ScopedConfigApproval>,
    runtime_coverage: Option<PathBuf>,
    min_invocations_hot: u64,
    /// Saved `fallow mutation` report for the `mutation` focus component.
    mutation_report: Option<PathBuf>,
    gate_marker: Option<String>,
    max_decisions: usize,
    /// Post-validate an agent's judgment JSON from this path against the
    /// live graph.
    walkthrough_file: Option<PathBuf>,
    /// Changed files to record as viewed before rendering the tour.
    mark_viewed: Vec<PathBuf>,
    /// Normalized `--critical-entry` selectors.
    critical_entries: Vec<String>,
    scope: Option<PathBuf>,
    /// The checkout of `--staged`. The dispatch root is then the temporary
    /// worktree that holds the staged index.
    staged_host: Option<PathBuf>,
}

fn dispatch_audit(dispatch: &DispatchContext<'_>, args: &AuditDispatchArgs) -> ExitCode {
    let cli = dispatch.cli;

    let mut inputs = match resolve_audit_inputs(dispatch, args) {
        Ok(inputs) => inputs,
        Err(code) => return code,
    };
    // Drop writes the parse cache of a staged audit back to the checkout.
    let _staged_parse_cache = audit_staged::lend_parse_cache(dispatch, args, &mut inputs);
    note_inert_health_flags(args, inputs.analyses);

    // The brief and the walkthrough cannot compare baseline growth.
    if cli.fail_on_baseline_growth && audit_renders_brief(args) {
        crate::requests::incomplete_comparison();
        baseline_growth::note_stood_down(
            dispatch.growth_flags(),
            "the review brief does not compare baseline growth",
        );
        return run_resolved_audit(dispatch, args, &inputs);
    }
    let mut growth_ctx = dispatch.growth_ctx(baseline_growth::GrowthOwner::Audit);
    growth_ctx.flags.switch =
        audit_growth_switch(&inputs.audit_cfg, args, cli.fail_on_baseline_growth);
    // The flag has its own base rule, which refuses HEAD.
    if args.staged_host.is_some() && growth_ctx.flags.switch != baseline_growth::GrowthSwitch::Flag
    {
        growth_ctx.flags.changed_since = Some("HEAD");
        growth_ctx.staged_host = args.staged_host.as_deref();
    }
    let growth_targets = baseline_growth::targets(&[
        (
            inputs.dead_code_baseline.as_deref(),
            fallow_engine::baseline::BaselineKind::DeadCode,
        ),
        (
            inputs.health_baseline.as_deref(),
            fallow_engine::baseline::BaselineKind::Health,
        ),
        (
            inputs.duplication_baseline.as_deref(),
            fallow_engine::baseline::BaselineKind::Duplication,
        ),
    ]);
    baseline_growth::run_gated(&growth_ctx, &growth_targets, || {
        run_resolved_audit(dispatch, args, &inputs)
    })
}

fn run_resolved_audit(
    dispatch: &DispatchContext<'_>,
    args: &AuditDispatchArgs,
    inputs: &ResolvedAuditInputs,
) -> ExitCode {
    let cli = dispatch.cli;
    let mutation_report = match args
        .mutation_report
        .as_deref()
        .map(crate::audit_focus::mutation::read_audit_mutation_report)
    {
        Some(Err(error)) => {
            return crate::error::emit_programmatic_error(
                &error,
                dispatch.output,
                dispatch.json_style,
            );
        }
        report => report.and_then(Result::ok),
    };
    audit::run_audit_with_type_aware(
        &audit::AuditOptions {
            root: dispatch.root,
            config_path: &cli.config,
            cache_dir: &inputs.cache_dir,
            output: dispatch.output,
            json_style: dispatch.json_style,
            flags: fallow_types::flag_set!(AuditFlags {
                NO_CACHE: cli.no_cache,
                QUIET: dispatch.quiet,
                ALLOW_REMOTE_EXTENDS: cli.allow_remote_extends,
                CODE_CONFIG_ALLOW: matches!(
                    cli.code_config,
                    Some(crate::cli_args::CodeConfigArg::Allow)
                ),
                CODE_CONFIG_DENY: matches!(
                    cli.code_config,
                    Some(crate::cli_args::CodeConfigArg::Deny)
                ),
                PRODUCTION: cli.production,
                EXPLAIN: cli.explain,
                EXPLAIN_SKIPPED: cli.explain_skipped,
                PERFORMANCE: cli.performance,
                FAIL_ON_STALE_BASELINE: cli.fail_on_stale_baseline,
                FILE_LINES_CHECK: inputs.file_lines_check,
                GATE_TEST_FILES: audit_gate_test_files(&inputs.audit_cfg, args),
                INCLUDE_ENTRY_EXPORTS: cli.include_entry_exports,
                SHOW_CASCADE: cli.show_cascade,
                FAIL_ON_PARSE_ERROR: cli.fail_on_parse_error,
                // Styling analytics, including deep cross-file reachability, is on
                // by default in `fallow audit`; both layers remain verdict-neutral
                // unless a user escalates a styling rule to error.
                CSS: audit_css_enabled(&inputs.audit_cfg, args),
                CSS_DEEP: audit_css_deep_enabled(&inputs.audit_cfg, args),
                BRIEF: args.flags.contains(AuditDispatchArgsFlags::BRIEF),
                WALKTHROUGH_GUIDE: args
                    .flags
                    .contains(AuditDispatchArgsFlags::WALKTHROUGH_GUIDE),
                WALKTHROUGH: args.flags.contains(AuditDispatchArgsFlags::WALKTHROUGH),
                SHOW_CLEARED: args.flags.contains(AuditDispatchArgsFlags::SHOW_CLEARED),
                SHOW_DEPRIORITIZED: args
                    .flags
                    .contains(AuditDispatchArgsFlags::SHOW_DEPRIORITIZED),
                AGENT_GATE: is_agent_gate(args),
            }),
            threads: dispatch.threads,
            changed_since: if args.staged_host.is_some() {
                Some("HEAD")
            } else {
                cli.changed_since.as_deref()
            },
            production_dead_code: Some(inputs.production.dead_code),
            production_health: Some(inputs.production.health),
            production_duplication: Some(inputs.production.duplication),
            workspace: cli.workspace.as_deref(),
            changed_workspaces: cli.changed_workspaces.as_deref(),
            group_by: cli.group_by,
            dead_code_baseline: inputs.dead_code_baseline.as_deref(),
            health_baseline: inputs.health_baseline.as_deref(),
            duplication_baseline: inputs.duplication_baseline.as_deref(),
            health_baseline_mode: cli.baseline_mode.unwrap_or_default().into(),
            max_crap: args.max_crap,
            coverage: inputs.coverage.as_deref(),
            coverage_root: inputs.coverage_root.as_deref(),
            gate: args.gate.map_or(inputs.audit_cfg.gate, Into::into),
            worsened: args.worsened.map_or(inputs.audit_cfg.worsened, Into::into),
            fail_on_findings: audit_fail_on_findings(&inputs.audit_cfg, args),
            fail_on_weakening: audit_fail_on_weakening(&inputs.audit_cfg, args),
            analyses: inputs.analyses,
            runtime_coverage: args.runtime_coverage.as_deref(),
            min_invocations_hot: args.min_invocations_hot,
            mutation_report: mutation_report.as_ref(),
            max_decisions: args.max_decisions,
            mark_viewed: &args.mark_viewed,
            walkthrough_file: args.walkthrough_file.as_deref(),
            critical_entries: &args.critical_entries,
            config_approvals: if args.gate_marker.as_deref() == Some("agent") {
                &[]
            } else {
                &args.config_approvals
            },
            scope: args.scope.clone(),
        },
        &inputs.run,
        args.gate_marker.as_deref(),
        inputs.type_aware_options(cli),
        args.staged_host.as_deref(),
    )
}

/// Dispatch `fallow audit --decisions`: the separable apex. Reuses the audit
/// input resolution in brief mode (changed-code scope) with all gating /
/// coverage / baseline knobs defaulted, then renders ONLY the decision surface.
fn dispatch_decision_surface(dispatch: &DispatchContext<'_>, max_decisions: usize) -> ExitCode {
    let args = decision_surface_audit_args(max_decisions);
    let inputs = match resolve_audit_inputs(dispatch, &args) {
        Ok(inputs) => inputs,
        Err(code) => return code,
    };
    // The brief owns no exit gates (see `decision_surface_audit_options`), so
    // an opted-in stale-baseline gate stands down here and says so for every
    // baseline the config supplied, like every other path that skips it.
    if dispatch.cli.fail_on_stale_baseline {
        for path in [
            &inputs.dead_code_baseline,
            &inputs.health_baseline,
            &inputs.duplication_baseline,
        ] {
            if path.is_some() {
                crate::requests::incomplete_comparison();
            }
            baseline_gate::note_stood_down(
                path.as_deref(),
                true,
                "decision-surface renders a brief without exit gates",
            );
        }
    }
    let opts = decision_surface_audit_options(dispatch, &inputs, max_decisions);
    audit::run_decision_surface(&opts, &inputs.run, inputs.type_aware_options(dispatch.cli))
}

#[path = "dispatch_decision_surface.rs"]
mod decision_surface_options;
use decision_surface_options::*;

fallow_types::flag_set! {
    /// Flags for [`HealthDispatchArgs`].
    struct HealthDispatchArgsFlags {
        COMPLEXITY,
        COMPLEXITY_BREAKDOWN,
        FILE_SCORES,
        COVERAGE_GAPS,
        SHALLOW_DIRECTORIES,
        HOTSPOTS,
        OWNERSHIP,
        TARGETS,
        TYPE_COUPLING,
        CSS,
        SCORE,
        REPORT_ONLY,
        FAIL_ON_STALE_BASELINE,
        FAIL_ON_PARSE_ERROR,
        TREND,
        FAIL_ON_UNMATCHED_COVERAGE,
    }
}

struct HealthDispatchArgs<'a> {
    selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
    max_cyclomatic: Option<u16>,
    max_cognitive: Option<u16>,
    max_crap: Option<f64>,
    max_file_lines: Option<u32>,
    top: Option<usize>,
    sort: health::SortBy,
    flags: HealthDispatchArgsFlags,
    ownership_emails: Option<fallow_config::EmailMode>,
    effort: Option<EffortFilter>,
    min_score: Option<f64>,
    min_severity: Option<fallow_output::FindingSeverity>,
    stale_threshold_override: Option<fallow_config::FailOnStaleThresholdOverride>,
    since: Option<&'a str>,
    churn_file: Option<&'a std::path::Path>,
    min_commits: Option<u32>,
    save_snapshot: Option<&'a Option<String>>,
    trend_from: Option<&'a std::path::Path>,
    coverage: Option<&'a std::path::Path>,
    coverage_root: Option<&'a std::path::Path>,
    crap_coverage: Option<fallow_config::CrapCoverage>,
    runtime_coverage: Option<&'a std::path::Path>,
    mutation_report: Option<&'a std::path::Path>,
    min_invocations_hot: u64,
    min_observation_volume: Option<u32>,
    low_traffic_threshold: Option<f64>,
    scope: Option<std::path::PathBuf>,
}

pub type ResolvedHealthCoverageInputs = fallow_engine::programmatic::CoverageInputs;

/// Resolve Istanbul coverage inputs for `health`, bare combined mode, and
/// `audit` (#2359) with the precedence owned by
/// [`fallow_engine::programmatic::resolve_coverage_inputs`]: the CLI flag, then
/// `FALLOW_COVERAGE` / `FALLOW_COVERAGE_ROOT` (read here, at the CLI
/// boundary), then `health.coverage` / `health.coverageRoot`. Auto-detection
/// of `coverage/coverage-final.json` stays in the engine and only applies when
/// every layer is empty. `config_health` is consulted only when both a flag
/// and an env var are absent for at least one input, so a command that has
/// not loaded config yet can defer that load. A relative winning root is a
/// structured exit 2 before any analysis starts.
pub fn resolve_coverage_inputs(
    cli_coverage: Option<&std::path::Path>,
    cli_coverage_root: Option<&std::path::Path>,
    output: fallow_config::OutputFormat,
    config_health: impl FnOnce() -> Result<fallow_config::HealthConfig, ExitCode>,
) -> Result<ResolvedHealthCoverageInputs, ExitCode> {
    let explicit = fallow_engine::programmatic::CoverageInputs {
        coverage: cli_coverage.map(std::path::Path::to_path_buf),
        coverage_root: cli_coverage_root.map(std::path::Path::to_path_buf),
    };
    let env = fallow_engine::programmatic::CoverageInputs {
        coverage: path_from_env("FALLOW_COVERAGE"),
        coverage_root: path_from_env("FALLOW_COVERAGE_ROOT"),
    };
    let config_health =
        if fallow_engine::programmatic::CoverageInputs::needs_config_layer(&explicit, &env) {
            Some(config_health()?)
        } else {
            None
        };

    fallow_engine::programmatic::resolve_coverage_inputs(explicit, env, config_health.as_ref())
        .map_err(|err| emit_input_error(&err.to_string(), output))
}

fn resolve_runtime_coverage_options(
    runtime_coverage: Option<&std::path::Path>,
    min_invocations_hot: u64,
    min_observation_volume: Option<u32>,
    low_traffic_threshold: Option<f64>,
    output: fallow_config::OutputFormat,
) -> Result<Option<fallow_engine::health::RuntimeCoverageOptions>, ExitCode> {
    let Some(path) = runtime_coverage else {
        return Ok(None);
    };

    crate::ext_dispatch::validate_coverage(output)?;
    Ok(Some(fallow_engine::health::RuntimeCoverageOptions {
        path: path.to_owned(),
        min_invocations_hot,
        min_observation_volume,
        low_traffic_threshold,
    }))
}

fn dispatch_health(dispatch: &DispatchContext<'_>, args: &HealthDispatchArgs<'_>) -> ExitCode {
    let output = dispatch.output;
    let runtime_coverage = match resolve_runtime_coverage_options(
        args.runtime_coverage,
        args.min_invocations_hot,
        args.min_observation_volume,
        args.low_traffic_threshold,
        output,
    ) {
        Ok(options) => options,
        Err(code) => return code,
    };
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    let (cov, cov_root) = (args.coverage, args.coverage_root);
    let coverage_inputs = match dispatch.health_coverage_inputs(&pending, cov, cov_root) {
        Ok(inputs) => inputs,
        Err(code) => return code,
    };
    let baseline =
        match dispatch.command_baseline(&pending, fallow_engine::baseline::BaselineKind::Health) {
            Ok(baseline) => baseline,
            Err(code) => return code,
        };
    let run = derive_health_dispatch_run(args, output, &coverage_inputs, runtime_coverage);
    let resolved = ResolvedHealthDispatch { run };
    let growth_targets = baseline_growth::targets(&[(
        baseline.as_deref(),
        fallow_engine::baseline::BaselineKind::Health,
    )]);
    baseline_growth::run_gated(
        &dispatch.growth_ctx(baseline_growth::GrowthOwner::Health),
        &growth_targets,
        || {
            dispatch.with_run(&pending, |run| {
                run_health_dispatch(dispatch, args, resolved, run, baseline.as_deref())
            })
        },
    )
}

fn derive_health_dispatch_run<'a>(
    args: &'a HealthDispatchArgs<'a>,
    output: fallow_config::OutputFormat,
    coverage_inputs: &'a ResolvedHealthCoverageInputs,
    runtime_coverage: Option<fallow_engine::health::RuntimeCoverageOptions>,
) -> fallow_engine::health::HealthRunOptions<'a> {
    let mut run = fallow_engine::health::derive_health_run_options(
        fallow_engine::health::HealthRunOptionsInput {
            output,
            thresholds: health_threshold_overrides(args),
            top: args.top,
            sort: args.sort.clone().into(),
            flags: fallow_types::flag_set!(HealthRunOptionsInputFlags {
                COMPLEXITY: args.flags.contains(HealthDispatchArgsFlags::COMPLEXITY),
                FILE_SCORES: args.flags.contains(HealthDispatchArgsFlags::FILE_SCORES),
                COVERAGE_GAPS: args.flags.contains(HealthDispatchArgsFlags::COVERAGE_GAPS),
                SHALLOW_DIRECTORIES: args
                    .flags
                    .contains(HealthDispatchArgsFlags::SHALLOW_DIRECTORIES),
                HOTSPOTS: args.flags.contains(HealthDispatchArgsFlags::HOTSPOTS),
                OWNERSHIP: args.flags.contains(HealthDispatchArgsFlags::OWNERSHIP),
                TARGETS: args.flags.contains(HealthDispatchArgsFlags::TARGETS),
                CSS: args.flags.contains(HealthDispatchArgsFlags::CSS),
                SCORE: args.flags.contains(HealthDispatchArgsFlags::SCORE),
                SNAPSHOT_REQUESTED: args.save_snapshot.is_some(),
                TREND: args.flags.contains(HealthDispatchArgsFlags::TREND),
            }),
            ownership_emails: args.ownership_emails,
            effort: args.effort.map(EffortFilter::to_estimate),
            gates: health_gate_options(args),
            since: args.since,
            min_commits: args.min_commits,
            coverage_inputs: health_coverage_inputs(args, coverage_inputs),
            runtime_coverage,
        },
    );
    run.sections = fallow_engine::programmatic::gates::health::with_type_coupling(
        run.sections,
        args.flags.contains(HealthDispatchArgsFlags::TYPE_COUPLING),
    );
    run
}

/// Resolved inputs threaded from `dispatch_health` into the `HealthOptions`
/// builder. Owns the normalized engine run contract.
struct ResolvedHealthDispatch<'a> {
    run: fallow_engine::health::HealthRunOptions<'a>,
}

/// Build `HealthOptions` from the parsed args plus the resolved dispatch inputs,
/// then run the health analysis of `resolved_run`.
fn run_health_dispatch(
    dispatch: &DispatchContext<'_>,
    args: &HealthDispatchArgs<'_>,
    resolved: ResolvedHealthDispatch<'_>,
    resolved_run: &ResolvedRun,
    baseline: Option<&Path>,
) -> ExitCode {
    use fallow_engine::health::DerivedHealthSections as Sections;
    let cli = dispatch.cli;
    let (output, quiet, fail_on_findings) =
        (dispatch.output, dispatch.quiet, dispatch.fail_on_findings);
    let mut run = resolved.run;
    run.gates.flags = run.gates.flags.with_value(
        fallow_engine::health::HealthGateFlags::FAIL_ON_FINDINGS,
        fail_on_findings,
    );
    let sections = run.sections;
    let health = match crate::cli_production::required_runnable(
        resolved_run,
        PlannedAnalysis::Health,
        output,
    ) {
        Ok(health) => health,
        Err(code) => return code,
    };
    let production = *health.production().value();
    health::run_health(
        &HealthOptions {
            selection: args.selection,
            root: dispatch.root,
            config_path: &cli.config,
            output,
            flags: fallow_types::flag_set!(HealthExecutionFlags {
                NO_CACHE: cli.no_cache,
                QUIET: quiet,
                PRODUCTION: production,
                ALLOW_REMOTE_EXTENDS: cli.allow_remote_extends,
                USE_SHARED_DIFF_INDEX: true,
                BASELINE_MODE_EXPLICIT: cli.baseline_mode.is_some(),
                STANDALONE: true,
                SECTION_SELECTED: sections.contains(Sections::ANY_SECTION),
                COMPLEXITY: sections.contains(Sections::COMPLEXITY),
                FILE_SCORES: sections.contains(Sections::FILE_SCORES),
                COVERAGE_GAPS: sections.contains(Sections::COVERAGE_GAPS),
                SHALLOW_DIRECTORIES: sections.contains(Sections::SHALLOW_DIRECTORIES,),
                CONFIG_ACTIVATES_COVERAGE_GAPS: !sections.contains(Sections::ANY_SECTION),
                HOTSPOTS: sections.contains(Sections::HOTSPOTS),
                OWNERSHIP: run.ownership,
                TARGETS: sections.contains(Sections::TARGETS),
                CSS: sections.contains(Sections::CSS),
                CSS_DEEP: sections.contains(Sections::CSS),
                FORCE_FULL: sections.contains(Sections::FORCE_FULL),
                SCORE_ONLY_OUTPUT: sections.contains(Sections::SCORE_ONLY_OUTPUT),
                ENFORCE_COVERAGE_GAP_GATE: true,
                SCORE: sections.contains(Sections::SCORE),
                EXPLAIN: cli.explain,
                SUMMARY: cli.summary,
                TREND: args.flags.contains(HealthDispatchArgsFlags::TREND),
                PERFORMANCE: cli.performance,
                COMPLEXITY_BREAKDOWN: args
                    .flags
                    .contains(HealthDispatchArgsFlags::COMPLEXITY_BREAKDOWN),
            }),
            threads: dispatch.threads,
            thresholds: run.thresholds,
            top: run.top,
            sort: run.sort,
            production_override: Some(production),
            changed_since: cli.changed_since.as_deref(),
            changed_files: None,
            diff_index: None,
            workspace: cli.workspace.as_deref(),
            changed_workspaces: cli.changed_workspaces.as_deref(),
            baseline,
            save_baseline: cli.save_baseline.as_deref(),
            baseline_mode: cli.baseline_mode.unwrap_or_default().into(),
            ownership_emails: run.ownership_emails,
            effort: run.effort,
            gates: run.gates,
            since: run.since,
            min_commits: run.min_commits,
            save_snapshot: args
                .save_snapshot
                .map(|opt| PathBuf::from(opt.as_deref().unwrap_or_default())),
            coverage_inputs: run.coverage_inputs,
            runtime_coverage: run.runtime_coverage,
            churn_file: args.churn_file,
            analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
            group_by: cli.group_by.map(Into::into),
            group_filter: cli.group.as_deref(),
            trend_from: args.trend_from,
            scope: args.scope.clone(),
        },
        health,
        dispatch.json_style,
        &health::TypeAwareHealthOptions {
            enabled: cli.type_aware_override(),
            requested: args.flags.contains(HealthDispatchArgsFlags::TYPE_COUPLING),
            unfiltered: health_type_coupling_is_default_section(args),
            projects: &cli.type_aware_project,
            require: cli.type_aware_require.map(Into::into),
        },
        args.mutation_report,
    )
}

fn health_type_coupling_is_default_section(args: &HealthDispatchArgs<'_>) -> bool {
    !args.flags.contains(HealthDispatchArgsFlags::COMPLEXITY)
        && !args.flags.contains(HealthDispatchArgsFlags::FILE_SCORES)
        && !args.flags.contains(HealthDispatchArgsFlags::COVERAGE_GAPS)
        && !args
            .flags
            .contains(HealthDispatchArgsFlags::SHALLOW_DIRECTORIES)
        && !args.flags.contains(HealthDispatchArgsFlags::HOTSPOTS)
        && !args.flags.contains(HealthDispatchArgsFlags::OWNERSHIP)
        && !args.flags.contains(HealthDispatchArgsFlags::TARGETS)
        && !args.flags.contains(HealthDispatchArgsFlags::CSS)
        && !args.flags.contains(HealthDispatchArgsFlags::SCORE)
        && args.min_score.is_none()
        && args.min_severity.is_none()
        && args.runtime_coverage.is_none()
}
