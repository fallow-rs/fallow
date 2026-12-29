//! Dispatch of `fallow project info` and `fallow project workspaces`: maps the listing flags
//! and the regression flags to the list runner.

use super::*;
use crate::list::ListFlags;

pub(super) fn dispatch_list_command(command: &Command, dispatch: &DispatchContext<'_>) -> ExitCode {
    use crate::cli_args::ProjectCli;
    let (flags, path) = match command {
        Command::Project(ProjectCli::Workspaces { path }) => {
            (ListDispatchArgsFlags::WORKSPACES, path)
        }
        Command::Project(ProjectCli::Boundaries { path }) => {
            (ListDispatchArgsFlags::BOUNDARIES, path)
        }
        Command::Project(ProjectCli::Info(args)) => (
            fallow_types::flag_set!(ListDispatchArgsFlags {
                ENTRY_POINTS: args.entry_points,
                FILES: args.files,
                PLUGINS: args.plugins,
                ENTRY_WEIGHT: args.entry_weight,
                AFFECTED_TESTS: args.affected_tests,
                COMMITTED_ONLY: args.committed_only,
                WORKFLOW_PATHS: args.workflow_paths,
            }),
            &args.path,
        ),
        _ => unreachable!("list dispatcher only handles list commands"),
    };
    let scope = match crate::scope_path::resolve_command_scope(
        dispatch.root,
        dispatch.output,
        path.clone(),
    ) {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };
    dispatch_list(dispatch, &ListDispatchArgs { flags, scope })
}

fallow_types::flag_set! {
    /// Flags for [`ListDispatchArgs`].
    struct ListDispatchArgsFlags {
        ENTRY_POINTS,
        FILES,
        PLUGINS,
        BOUNDARIES,
        WORKSPACES,
        ENTRY_WEIGHT,
        AFFECTED_TESTS,
        COMMITTED_ONLY,
        WORKFLOW_PATHS,
    }
}

#[derive(Clone)]
struct ListDispatchArgs {
    flags: ListDispatchArgsFlags,
    scope: Option<std::path::PathBuf>,
}

fn dispatch_list(dispatch: &DispatchContext<'_>, args: &ListDispatchArgs) -> ExitCode {
    let cli = dispatch.cli;
    let entry_weight_gate = if args.flags.contains(ListDispatchArgsFlags::ENTRY_WEIGHT) {
        let tolerance = match regression::Tolerance::parse(&cli.tolerance) {
            Ok(tolerance) => tolerance,
            Err(message) => {
                return emit_input_error(
                    &format!("invalid --tolerance: {message}"),
                    dispatch.output,
                );
            }
        };
        Some(regression::EntryWeightGate {
            fail_on_regression: cli.fail_on_regression,
            tolerance,
            baseline_file: cli.regression_baseline.as_deref(),
            save_file: dispatch.save_regression_file.map(PathBuf::as_path),
            save_to_config: dispatch.save_to_config,
            args: cli.into(),
        })
    } else {
        None
    };
    // `--base` (`--changed-since`) compares the entry weights with a base
    // revision. The other listings have no use for it.
    let entry_weight_base = cli
        .changed_since
        .as_deref()
        .filter(|_| args.flags.contains(ListDispatchArgsFlags::ENTRY_WEIGHT));
    let affected_tests_base = cli
        .changed_since
        .as_deref()
        .filter(|_| args.flags.contains(ListDispatchArgsFlags::AFFECTED_TESTS));
    if args.flags.contains(ListDispatchArgsFlags::AFFECTED_TESTS) && affected_tests_base.is_none() {
        return emit_input_error(
            "project info --affected-tests requires --base <REF>, the git ref to compare with (for example `--base main`)",
            dispatch.output,
        );
    }
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    // `fallow project info` prints no `loaded config` line and no workspace notice.
    let quiet = DispatchContext {
        quiet: true,
        ..*dispatch
    };
    list::run_list(&ListOptions {
        root: dispatch.root,
        output: dispatch.output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(ListFlags {
            ENTRY_POINTS: args.flags.contains(ListDispatchArgsFlags::ENTRY_POINTS),
            FILES: args.flags.contains(ListDispatchArgsFlags::FILES),
            PLUGINS: args.flags.contains(ListDispatchArgsFlags::PLUGINS),
            BOUNDARIES: args.flags.contains(ListDispatchArgsFlags::BOUNDARIES),
            WORKSPACES: args.flags.contains(ListDispatchArgsFlags::WORKSPACES),
            ENTRY_WEIGHT: args.flags.contains(ListDispatchArgsFlags::ENTRY_WEIGHT),
            WORKFLOW_PATHS: args.flags.contains(ListDispatchArgsFlags::WORKFLOW_PATHS),
        }),
        entry_weight_gate,
        entry_weight_base,
        affected_tests: affected_tests_base.map(|base| list::AffectedTestsArgs {
            base,
            committed_only: args.flags.contains(ListDispatchArgsFlags::COMMITTED_ONLY),
            workspace: cli.workspace.as_deref(),
        }),
        run: DeadCodeRun::new(&quiet, &pending),
        scope: args.scope.clone(),
    })
}
