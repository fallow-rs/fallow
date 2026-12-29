use std::process::ExitCode;

use fallow_config::OutputFormat;

use crate::exit_codes::{exit_gate_failed, exit_invalid_input};
use crate::report::format_display_path;
use fallow_engine::programmatic::BoundaryData;
use fallow_output::host::format_entry_weight_bytes as format_bytes;
use fallow_output::{ListJsonEnvelope, ListJsonOutputInput};
use fallow_output::{WorkspaceInfo, display_text};

#[path = "list_affected_tests.rs"]
mod affected_tests;
#[path = "list_entry_weight_base.rs"]
mod entry_weight_base;
#[path = "list_workflow_paths.rs"]
mod workflow_paths;

fallow_types::flag_set! {
    /// Flags for [`ListOptions`].
    pub(crate) struct ListFlags {
        ENTRY_POINTS,
        FILES,
        PLUGINS,
        BOUNDARIES,
        WORKSPACES,
        /// Show the startup import weight of each runtime entry point.
        ENTRY_WEIGHT,
        /// Check the path filters of the GitHub Actions workflows.
        WORKFLOW_PATHS,
    }
}

pub struct ListOptions<'a> {
    pub root: &'a std::path::Path,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: ListFlags,
    /// Regression baseline flags for `--entry-weight`; `None` ignores them.
    pub entry_weight_gate: Option<crate::regression::EntryWeightGate<'a>>,
    /// `--base <REF>` of `--entry-weight`: compare the eager closure of each
    /// runtime entry with this git ref. `None` skips the comparison.
    pub entry_weight_base: Option<&'a str>,
    /// The arguments of `--affected-tests`. `Some` exactly when the run
    /// lists the affected tests.
    pub affected_tests: Option<AffectedTestsArgs<'a>>,
    /// The resolved run of the command. `None` in a benchmark hook, which
    /// loads the config without production mode.
    pub run: crate::cli_production::DeadCodeRun<'a>,
    /// Positional `[PATH]` scope: root-joined absolute file or directory inside
    /// the root. Narrows the file and entry-point inventory to the scope;
    /// plugins, boundaries metadata, and workspaces stay whole-project.
    /// `None` means whole-project scope.
    pub scope: Option<std::path::PathBuf>,
}

/// The arguments of `fallow project info --affected-tests`.
#[derive(Clone, Copy)]
pub struct AffectedTestsArgs<'a> {
    /// The `--base` ref.
    pub base: &'a str,
    /// `--committed-only`: read only the commits since the merge base.
    pub committed_only: bool,
    /// The `--workspace` patterns.
    pub workspace: Option<&'a [String]>,
}

/// Owned listing data assembled by [`collect_list_data`] and borrowed by the
/// JSON / human renderers.
struct ListData {
    show_all: bool,
    plugin_result: Option<fallow_engine::plugins::AggregatedPluginResult>,
    discovered: Option<Vec<fallow_engine::discover::DiscoveredFile>>,
    entry_points: Option<Vec<fallow_engine::discover::EntryPoint>>,
    boundary_data: Option<BoundaryData>,
    entry_weight: Option<fallow_output::EntryWeightListing>,
    workspace_data: Option<WorkspaceData>,
    affected_tests: Option<fallow_engine::affected_tests::AffectedTests>,
    workflow_paths: Option<fallow_output::WorkflowPathsListing>,
}

pub fn run_list(opts: &ListOptions<'_>) -> ExitCode {
    if let Err(code) = validate_list_output(opts) {
        return code;
    }

    let (run, config) = match list_config(opts) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };

    let gate = opts
        .entry_weight_gate
        .as_ref()
        .filter(|_| opts.flags.contains(ListFlags::ENTRY_WEIGHT));
    if let Some(gate) = gate
        && let Err(code) = validate_entry_weight_gate(opts, gate)
    {
        return code;
    }

    let mut data = match collect_list_data(opts, &config, run) {
        Ok(data) => data,
        Err(code) => return code,
    };
    let gate_failed = match (gate, data.entry_weight.as_mut()) {
        (Some(gate), Some(listing)) => match apply_entry_weight_gate(opts, gate, listing) {
            Ok(failed) => failed,
            Err(code) => return code,
        },
        _ => false,
    };

    match opts.output {
        OutputFormat::Json => print_list_json(&ListJsonInput {
            gate_failed,
            opts,
            show_all: data.show_all,
            plugin_result: data.plugin_result.as_ref(),
            discovered: data.discovered.as_deref(),
            entry_points: data.entry_points.as_deref(),
            boundary_data: data.boundary_data.as_ref(),
            entry_weight: data.entry_weight.as_ref(),
            affected_tests: data.affected_tests.as_ref(),
            workflow_paths: data.workflow_paths.as_ref(),
            workspace_data: data.workspace_data.as_ref(),
        })
        .map_or_else(|code| code, |()| gate_exit(gate_failed)),
        OutputFormat::Human => {
            print_list_human(&ListHumanInput {
                opts,
                show_all: data.show_all,
                plugin_result: data.plugin_result.as_ref(),
                discovered: data.discovered.as_deref(),
                entry_points: data.entry_points.as_deref(),
                boundary_data: data.boundary_data.as_ref(),
                entry_weight: data.entry_weight.as_ref(),
                affected_tests: data.affected_tests.as_ref(),
                workflow_paths: data.workflow_paths.as_ref(),
                workspace_data: data.workspace_data.as_ref(),
            });
            gate_exit(gate_failed)
        }
        _ => unreachable!("validated above"),
    }
}

fn validate_list_output(opts: &ListOptions<'_>) -> Result<(), ExitCode> {
    if matches!(opts.output, OutputFormat::Human | OutputFormat::Json) {
        Ok(())
    } else {
        let command = if opts.flags.contains(ListFlags::BOUNDARIES) {
            "fallow project boundaries"
        } else if opts.flags.contains(ListFlags::WORKSPACES) {
            "fallow project workspaces"
        } else {
            "fallow project info"
        };
        Err(crate::error::emit_input_error(
            &format!("`{command}` supports only `--format human` or `--format json`."),
            opts.output,
        ))
    }
}

/// Benchmark hook for the production list inventory and JSON rendering
/// pipeline. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_list_json(
    root: &std::path::Path,
    threads: usize,
) -> Result<(usize, usize, usize, usize), ExitCode> {
    let run =
        crate::cli_production::benchmark_run(root, fallow_config::CommandKind::List, threads)?;
    let opts = ListOptions {
        root,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: ListFlags::empty(),
        entry_weight_gate: None,
        entry_weight_base: None,
        affected_tests: None,
        run: crate::cli_production::DeadCodeRun::resolved(&run),
        scope: None,
    };
    let (data, rendered_bytes) = benchmark_list_data_json(&opts)?;
    let file_count = data.discovered.as_deref().map_or(0, <[_]>::len);
    let entry_point_count = data.entry_points.as_deref().map_or(0, <[_]>::len);
    let workspace_count = data
        .workspace_data
        .as_ref()
        .map_or(0, |data| data.workspaces.len());
    Ok((
        file_count,
        entry_point_count,
        workspace_count,
        rendered_bytes,
    ))
}

/// Benchmark hook for the production boundaries listing and JSON rendering
/// pipeline. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_list_boundaries_json(
    root: &std::path::Path,
    threads: usize,
) -> Result<(usize, usize, usize, usize), ExitCode> {
    let run =
        crate::cli_production::benchmark_run(root, fallow_config::CommandKind::List, threads)?;
    let opts = ListOptions {
        root,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        flags: ListFlags::BOUNDARIES,
        entry_weight_gate: None,
        entry_weight_base: None,
        affected_tests: None,
        run: crate::cli_production::DeadCodeRun::resolved(&run),
        scope: None,
    };
    let (data, rendered_bytes) = benchmark_list_data_json(&opts)?;
    let Some(boundary_data) = data.boundary_data else {
        return Err(exit_invalid_input());
    };
    let matched_file_count = boundary_data.zones.iter().map(|zone| zone.file_count).sum();
    Ok((
        boundary_data.zones.len(),
        boundary_data.rules.len(),
        matched_file_count,
        rendered_bytes,
    ))
}

/// The config of a list run. The list command shows no progress bars.
fn list_config<'a>(
    opts: &ListOptions<'a>,
) -> Result<
    (
        fallow_engine::resolved_run::Runnable<'a>,
        fallow_config::ResolvedConfig,
    ),
    ExitCode,
> {
    let (run, mut config) = crate::cli_production::dead_code_config(opts.run)?;
    config.runtime = config
        .runtime
        .with(fallow_config::ResolvedConfigFlags::QUIET);
    Ok((run, config))
}

fn benchmark_list_data_json(opts: &ListOptions<'_>) -> Result<(ListData, usize), ExitCode> {
    let (run, config) = list_config(opts)?;
    let data = collect_list_data(opts, &config, run)?;
    let rendered = render_list_json(&ListJsonInput {
        gate_failed: false,
        opts,
        show_all: data.show_all,
        plugin_result: data.plugin_result.as_ref(),
        discovered: data.discovered.as_deref(),
        entry_points: data.entry_points.as_deref(),
        boundary_data: data.boundary_data.as_ref(),
        entry_weight: data.entry_weight.as_ref(),
        affected_tests: data.affected_tests.as_ref(),
        workflow_paths: data.workflow_paths.as_ref(),
        workspace_data: data.workspace_data.as_ref(),
    })
    .map_err(|err| {
        crate::error::emit_input_error(
            &format!("failed to serialize list output: {err}"),
            OutputFormat::Json,
        )
    })?;
    Ok((data, rendered.len()))
}

/// Collect plugins, files, entry points, boundary, and workspace data for a
/// `fallow project info` run, honoring which listing modes are active.
fn collect_list_data(
    opts: &ListOptions<'_>,
    config: &fallow_config::ResolvedConfig,
    run: fallow_engine::resolved_run::Runnable<'_>,
) -> Result<ListData, ExitCode> {
    let show_all = should_show_all(opts);

    let need_plugin_result = opts.flags.contains(ListFlags::PLUGINS)
        || opts.flags.contains(ListFlags::ENTRY_POINTS)
        || opts.flags.contains(ListFlags::ENTRY_WEIGHT)
        || show_all;
    let need_files = needs_file_discovery(opts.flags, show_all)
        || opts.flags.contains(ListFlags::ENTRY_WEIGHT)
        || opts.flags.contains(ListFlags::WORKFLOW_PATHS)
        || opts.affected_tests.is_some();
    // The workspace listing opens the session for its source walk too: the
    // walk records `skipped-source-dotdir` and the other walk diagnostics,
    // which degrade the analysis as much as an undeclared workspace does.
    // Without them `fallow project workspaces` showed a partial list (issue #5127).
    // A session error stops only a listing that needs the session. The
    // workspace listing then falls back to workspace discovery alone, as it
    // did before it read the walk diagnostics.
    let session = if need_files || need_plugin_result {
        match crate::cli_production::open_session(run, config) {
            Ok(session) => Some(session),
            Err(err) => return Err(crate::error::emit_input_error(err.message(), opts.output)),
        }
    } else if opts.flags.contains(ListFlags::WORKSPACES) {
        crate::cli_production::open_session(run, config).ok()
    } else {
        None
    };
    let mut discovered = session.as_ref().map(|session| session.files().to_vec());
    if let Some(scope) = opts.scope.as_deref() {
        discovered = discovered.map(|files| {
            files
                .into_iter()
                .filter(|file| crate::scope_path::scope_covers(scope, &file.path))
                .collect()
        });
    }
    let session_workspaces = session.as_ref().map(|session| session.workspaces());
    let session_workspace_diagnostics = session
        .as_ref()
        .map(|session| session.workspace_diagnostics().to_vec());

    let inventory = collect_inventory(opts, show_all, session.as_ref())?;
    let (plugin_result, all_entry_points) = match inventory {
        Some(inventory) => (Some(inventory.plugins), inventory.entry_points),
        None => (None, None),
    };
    let entry_weight = match (
        opts.flags.contains(ListFlags::ENTRY_WEIGHT),
        session.as_ref(),
    ) {
        (true, Some(session)) => Some(collect_entry_weight(
            opts,
            config,
            run,
            session,
            all_entry_points.as_deref().unwrap_or_default(),
        )?),
        _ => None,
    };
    let affected_tests = match (opts.affected_tests, session.as_ref()) {
        (Some(args), Some(session)) => Some(affected_tests::collect(opts, session, &args)?),
        _ => None,
    };
    let workflow_paths = match (
        opts.flags.contains(ListFlags::WORKFLOW_PATHS),
        session.as_ref(),
    ) {
        (true, Some(session)) => Some(workflow_paths::collect(opts, session)?),
        _ => None,
    };
    let entry_points = if opts.flags.contains(ListFlags::ENTRY_POINTS) || show_all {
        all_entry_points.map(|entries| scoped_entry_points(entries, opts.scope.as_deref()))
    } else {
        None
    };

    let boundary_data = if opts.flags.contains(ListFlags::BOUNDARIES) {
        Some(fallow_engine::programmatic::compute_boundary_data(
            config,
            session.as_ref().map(|session| session.files()),
        ))
    } else {
        None
    };

    let workspace_data = collect_list_workspace_data(
        opts,
        config,
        show_all,
        session_workspaces,
        session_workspace_diagnostics.as_deref(),
    )?;

    Ok(ListData {
        show_all,
        plugin_result,
        discovered,
        entry_points,
        boundary_data,
        entry_weight,
        workspace_data,
        affected_tests,
        workflow_paths,
    })
}

/// Compute the startup import weight of each runtime entry point. The
/// positional scope keeps the entries inside it; the graph stays whole.
///
/// With `--base`, the listing also compares the eager closure of each
/// runtime entry with the base revision.
fn collect_entry_weight(
    opts: &ListOptions<'_>,
    config: &fallow_config::ResolvedConfig,
    run: fallow_engine::resolved_run::Runnable<'_>,
    session: &fallow_engine::programmatic::AnalysisSession,
    entry_points: &[fallow_engine::discover::EntryPoint],
) -> Result<fallow_output::EntryWeightListing, ExitCode> {
    let (mut listing, graph) =
        fallow_engine::entry_weight::compute_entry_weight(session, entry_points).map_err(
            |err| crate::error::emit_input_error(&format!("Analysis error: {err}"), opts.output),
        )?;
    if let Some(base_ref) = opts.entry_weight_base {
        let input = entry_weight_base::BaseComparisonInput {
            head_run: run.run(),
            config,
            head_graph: &graph,
            base_ref,
        };
        let comparison = entry_weight_base::compare_with_base(&input)
            .map_err(|message| crate::error::emit_input_error(&message, opts.output))?;
        listing.base_comparison = Some(comparison);
    }
    if let Some(scope) = opts.scope.as_deref() {
        let covers = |path: &str| crate::scope_path::scope_covers(scope, &opts.root.join(path));
        listing.entries.retain(|entry| covers(&entry.path));
        listing.entry_count = listing.entries.len();
        if let Some(comparison) = listing.base_comparison.as_mut() {
            comparison.entries.retain(|entry| covers(&entry.selector));
        }
    }
    Ok(listing)
}

/// Keep the entry points inside the positional scope, the way the listed
/// files are kept. The analysis found them over the whole project.
fn scoped_entry_points(
    entry_points: Vec<fallow_engine::discover::EntryPoint>,
    scope: Option<&std::path::Path>,
) -> Vec<fallow_engine::discover::EntryPoint> {
    let Some(scope) = scope else {
        return entry_points;
    };
    entry_points
        .into_iter()
        .filter(|entry| crate::scope_path::scope_covers(scope, &entry.path))
        .collect()
}

fn collect_list_workspace_data(
    opts: &ListOptions<'_>,
    config: &fallow_config::ResolvedConfig,
    show_all: bool,
    workspaces: Option<&[fallow_config::WorkspaceInfo]>,
    workspace_diagnostics: Option<&[fallow_config::WorkspaceDiagnostic]>,
) -> Result<Option<WorkspaceData>, ExitCode> {
    if !(opts.flags.contains(ListFlags::WORKSPACES) || show_all) {
        return Ok(None);
    }
    if let Some(workspaces) = workspaces {
        return Ok(Some(WorkspaceData {
            workspaces: workspaces.to_vec(),
            diagnostics: workspace_diagnostics.unwrap_or(&[]).to_vec(),
        }));
    }
    match fallow_engine::discover::discover_workspace_packages_for_config(opts.root, config) {
        Ok((workspaces, mut diagnostics)) => {
            append_undeclared_workspace_diagnostics(
                opts.root,
                config,
                &workspaces,
                &mut diagnostics,
            );
            Ok(Some(WorkspaceData {
                workspaces,
                diagnostics,
            }))
        }
        Err(err) => Err(crate::error::emit_input_error(err.message(), opts.output)),
    }
}

fn append_undeclared_workspace_diagnostics(
    root: &std::path::Path,
    config: &fallow_config::ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
    diagnostics: &mut Vec<fallow_config::WorkspaceDiagnostic>,
) {
    let mut undeclared = fallow_config::find_undeclared_workspaces_with_workspace_ignores(
        root,
        workspaces,
        &config.ignore_patterns,
        &config.ignore_workspaces,
    );
    let already_flagged: rustc_hash::FxHashSet<std::path::PathBuf> = diagnostics
        .iter()
        .map(|d| dunce::canonicalize(&d.path).unwrap_or_else(|_| d.path.clone()))
        .collect();
    undeclared.retain(|diag| {
        let canonical = dunce::canonicalize(&diag.path).unwrap_or_else(|_| diag.path.clone());
        !already_flagged.contains(&canonical)
    });
    fallow_config::sort_undeclared_workspaces(&mut undeclared);
    diagnostics.extend(undeclared);
}

/// Determine whether all listing modes should be shown.
///
/// When none of the specific flags is set, the command defaults to
/// showing everything.
const fn should_show_all(opts: &ListOptions<'_>) -> bool {
    !opts.flags.contains(ListFlags::ENTRY_POINTS)
        && !opts.flags.contains(ListFlags::FILES)
        && !opts.flags.contains(ListFlags::PLUGINS)
        && !opts.flags.contains(ListFlags::BOUNDARIES)
        && !opts.flags.contains(ListFlags::WORKSPACES)
        && !opts.flags.contains(ListFlags::ENTRY_WEIGHT)
        && !opts.flags.contains(ListFlags::WORKFLOW_PATHS)
        && opts.affected_tests.is_none()
}

/// Determine whether file discovery is needed.
///
/// Files must be discovered when showing files, when showing all,
/// when computing entry points, or when computing boundary file counts.
const fn needs_file_discovery(flags: ListFlags, show_all: bool) -> bool {
    flags.contains(ListFlags::FILES)
        || show_all
        || flags.contains(ListFlags::ENTRY_POINTS)
        || flags.contains(ListFlags::BOUNDARIES)
}

/// Run the analysis prelude and entry-point discovery when the listing needs
/// plugins or entry points. It runs over the session's whole discovery: the
/// positional scope narrows the listed files and entry points, never which
/// plugins are active.
fn collect_inventory(
    opts: &ListOptions<'_>,
    show_all: bool,
    session: Option<&fallow_engine::programmatic::AnalysisSession>,
) -> Result<Option<fallow_engine::list_inventory::ListingInventory>, ExitCode> {
    if !(opts.flags.contains(ListFlags::PLUGINS)
        || opts.flags.contains(ListFlags::ENTRY_POINTS)
        || opts.flags.contains(ListFlags::ENTRY_WEIGHT)
        || show_all)
    {
        return Ok(None);
    }
    let Some(session) = session else {
        return Ok(None);
    };
    fallow_engine::list_inventory::collect_listing_inventory(
        session,
        opts.flags.contains(ListFlags::ENTRY_POINTS)
            || opts.flags.contains(ListFlags::ENTRY_WEIGHT)
            || show_all,
    )
    .map(Some)
    .map_err(|err| crate::error::emit_input_error(err.message(), opts.output))
}

/// Print list results as JSON and return the appropriate exit code.
struct ListJsonInput<'a> {
    gate_failed: bool,
    opts: &'a ListOptions<'a>,
    show_all: bool,
    plugin_result: Option<&'a fallow_engine::plugins::AggregatedPluginResult>,
    discovered: Option<&'a [fallow_engine::discover::DiscoveredFile]>,
    entry_points: Option<&'a [fallow_engine::discover::EntryPoint]>,
    boundary_data: Option<&'a BoundaryData>,
    entry_weight: Option<&'a fallow_output::EntryWeightListing>,
    affected_tests: Option<&'a fallow_engine::affected_tests::AffectedTests>,
    workflow_paths: Option<&'a fallow_output::WorkflowPathsListing>,
    workspace_data: Option<&'a WorkspaceData>,
}

fn print_list_json(input: &ListJsonInput<'_>) -> Result<(), ExitCode> {
    match render_list_json(input) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            Ok(())
        }
        Err(err) => {
            errln!("Error: failed to serialize list output: {err}");
            Err(exit_invalid_input())
        }
    }
}

/// Exit code 1 when the enforced entry weight gate found an entry that grew
/// more than the tolerance allows.
fn gate_exit(gate_failed: bool) -> ExitCode {
    if gate_failed {
        exit_gate_failed()
    } else {
        ExitCode::SUCCESS
    }
}

/// Refuse gate flags that cannot work before the analysis runs.
fn validate_entry_weight_gate(
    opts: &ListOptions<'_>,
    gate: &crate::regression::EntryWeightGate<'_>,
) -> Result<(), ExitCode> {
    gate.validate(opts.output)?;
    if gate.save_file.is_some() && opts.scope.is_some() {
        return Err(crate::error::emit_input_error(
            "project info --entry-weight --save-regression-baseline saves every entry; drop the PATH \
             scope to save a baseline",
            opts.output,
        ));
    }
    Ok(())
}

/// Compare the listing with the regression baseline and save a new one.
/// Returns whether the enforced gate failed.
fn apply_entry_weight_gate(
    opts: &ListOptions<'_>,
    gate: &crate::regression::EntryWeightGate<'_>,
    listing: &mut fallow_output::EntryWeightListing,
) -> Result<bool, ExitCode> {
    let mut failed = false;
    if let Some(path) = gate.baseline_file {
        let baseline = crate::regression::load_entry_weight_baseline(path, opts.output, gate.args)?;
        let regression = crate::regression::compare_entry_weight(
            listing,
            &baseline,
            gate.tolerance,
            gate.fail_on_regression && !crate::gates::report_only(),
            |entry_path| {
                opts.scope.as_deref().is_none_or(|scope| {
                    crate::scope_path::scope_covers(scope, &opts.root.join(entry_path))
                })
            },
        );
        failed = regression.enforced && regression.exceeded;
        listing.regression = Some(regression);
    }
    if let Some(path) = gate.save_file {
        if gate.fail_on_regression
            && listing
                .regression
                .as_ref()
                .is_some_and(|comparison| comparison.exceeded)
        {
            crate::regression::note_kept_regression_baseline(path);
            return Ok(failed);
        }
        crate::regression::save_entry_weight_baseline(
            path,
            opts.root,
            crate::regression::EntryWeightCounts::from_listing(listing),
            opts.output,
            gate.args,
        )?;
    }
    Ok(failed)
}

fn render_list_json(input: &ListJsonInput<'_>) -> Result<String, String> {
    let has_boundaries = input.boundary_data.is_some();
    let workspace_only = input.opts.flags.contains(ListFlags::WORKSPACES)
        && !input.opts.flags.contains(ListFlags::PLUGINS)
        && !input.opts.flags.contains(ListFlags::FILES)
        && !input.opts.flags.contains(ListFlags::ENTRY_POINTS)
        && !input.opts.flags.contains(ListFlags::BOUNDARIES);
    let envelope = if has_boundaries {
        ListJsonEnvelope::Boundaries
    } else if workspace_only {
        ListJsonEnvelope::Workspaces
    } else {
        ListJsonEnvelope::ProjectInfo
    };

    let mut output =
        fallow_output::serialize_list_json_output(build_list_json_output_input(input), envelope)
            .map_err(|err| err.to_string())?;

    if input.gate_failed {
        output["exit_code"] = fallow_output::exit_code::EXIT_GATE_FAILED.into();
    }
    input
        .opts
        .json_style
        .serialize_report(output)
        .map_err(|err| err.to_string())
}

/// Assemble the typed JSON body for a `fallow project info` run, one section per
/// active listing mode.
fn build_list_json_output_input(
    input: &ListJsonInput<'_>,
) -> ListJsonOutputInput<
    fallow_output::output_contracts::BoundariesListing,
    fallow_config::WorkspaceDiagnostic,
> {
    let opts = input.opts;
    let show_all = input.show_all;

    let plugins = if opts.flags.contains(ListFlags::PLUGINS) || show_all {
        input
            .plugin_result
            .map(|plugin_result| plugin_result.active_plugins().to_vec())
    } else {
        None
    };

    let files = if opts.flags.contains(ListFlags::FILES) || show_all {
        input.discovered.map(|discovered| {
            discovered
                .iter()
                .map(|file| format_display_path(&file.path, opts.root))
                .collect()
        })
    } else {
        None
    };

    let entry_points = input.entry_points.map(|entries| {
        entries
            .iter()
            .map(
                |entry| fallow_output::output_contracts::ListEntryPointOutput {
                    path: format_display_path(&entry.path, opts.root),
                    source: entry.source.to_string(),
                    script: entry.source.script().map(str::to_string),
                },
            )
            .collect()
    });

    // The plugin stage's diagnostics explain the plugins and entry points
    // above, so they travel whenever the stage ran, like on the analysis
    // envelopes (issue #2804).
    let plugin_diagnostics = input.plugin_result.map_or_default(|plugin_result| {
        plugin_result
            .plugin_diagnostics(opts.root)
            .into_iter()
            .map(|diagnostic| diagnostic.into_root_relative(opts.root))
            .collect()
    });

    ListJsonOutputInput {
        plugins,
        files,
        entry_points,
        boundaries: input
            .boundary_data
            .map(fallow_engine::programmatic::boundary_data_to_output),
        entry_weight: input.entry_weight.cloned(),
        affected_tests: input
            .affected_tests
            .map(|affected| affected.listing.clone()),
        workflow_paths: input.workflow_paths.cloned(),
        workspaces: input
            .workspace_data
            .map(|workspaces| workspace_data_to_output(opts.root, workspaces)),
        plugin_diagnostics,
    }
}

fn workspace_data_to_output(
    root: &std::path::Path,
    ws: &WorkspaceData,
) -> fallow_output::output_contracts::WorkspacesOutput {
    let workspaces = ws
        .workspaces
        .iter()
        .map(|w| {
            let relative = w.root.strip_prefix(root).unwrap_or(&w.root);
            WorkspaceInfo {
                name: w.name.clone(),
                path: relative.display().to_string().replace('\\', "/"),
                is_internal_dependency: w.is_internal_dependency,
            }
        })
        .collect::<Vec<_>>();
    fallow_output::output_contracts::WorkspacesOutput {
        workspace_count: workspaces.len(),
        workspaces,
        // Project-relative like the sibling `workspaces[].path` and like every
        // analysis envelope's `workspace_diagnostics[]`. The list envelope has
        // no post-serialization `strip_root_prefix` pass, so it normalises here.
        workspace_diagnostics: ws
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.clone().into_root_relative(root))
            .collect(),
    }
}

/// Print list results in human-readable format.
struct ListHumanInput<'a> {
    opts: &'a ListOptions<'a>,
    show_all: bool,
    plugin_result: Option<&'a fallow_engine::plugins::AggregatedPluginResult>,
    discovered: Option<&'a [fallow_engine::discover::DiscoveredFile]>,
    entry_points: Option<&'a [fallow_engine::discover::EntryPoint]>,
    boundary_data: Option<&'a BoundaryData>,
    entry_weight: Option<&'a fallow_output::EntryWeightListing>,
    affected_tests: Option<&'a fallow_engine::affected_tests::AffectedTests>,
    workflow_paths: Option<&'a fallow_output::WorkflowPathsListing>,
    workspace_data: Option<&'a WorkspaceData>,
}

fn print_list_human(input: &ListHumanInput<'_>) {
    let opts = input.opts;
    let show_all = input.show_all;
    let plugin_result = input.plugin_result;
    let discovered = input.discovered;
    let entry_points = input.entry_points;
    let boundary_data = input.boundary_data;
    let workspace_data = input.workspace_data;
    if (opts.flags.contains(ListFlags::PLUGINS) || show_all)
        && let Some(pr) = plugin_result
    {
        errln!("Active plugins:");
        for name in pr.active_plugins() {
            crate::report::sink::etextln!("  - {name}");
        }
    }

    if (opts.flags.contains(ListFlags::FILES) || show_all)
        && let Some(disc) = discovered
    {
        errln!("Discovered {} files", disc.len());
        for file in disc {
            let path = format_display_path(&file.path, opts.root);
            crate::report::sink::stdoutln!("{}", display_text(&path));
        }
    }

    if let Some(entries) = entry_points {
        errln!("Found {} entry points", entries.len());
        for ep in entries {
            let path = format_display_path(&ep.path, opts.root);
            let line = match ep.source.script() {
                Some(script) => format!("{path} ({} `{script}`)", ep.source),
                None => format!("{path} ({})", ep.source),
            };
            crate::report::sink::stdoutln!("{}", display_text(&line));
        }
    }

    if let Some(bd) = boundary_data {
        print_boundary_data_human(bd);
    }

    if let Some(weight) = input.entry_weight {
        print_entry_weight_human(weight);
    }

    if let Some(affected) = input.affected_tests {
        affected_tests::print_human(affected);
    }

    if let Some(listing) = input.workflow_paths {
        workflow_paths::print_human(listing);
    }

    if let Some(ws) = workspace_data {
        print_workspace_data_human(opts.root, ws, opts.flags.contains(ListFlags::WORKSPACES));
    }
}

/// Human-mode render for the entry weight section.
fn print_entry_weight_human(weight: &fallow_output::EntryWeightListing) {
    errln!(
        "Startup import weight of {} runtime {} (source bytes on disk, not bundle size)",
        weight.entry_count,
        if weight.entry_count == 1 {
            "entry"
        } else {
            "entries"
        }
    );
    for entry in &weight.entries {
        let line = format!("{} ({})", entry.path, entry.source);
        crate::report::sink::stdoutln!("{}", display_text(&line));
        crate::report::sink::stdoutln!(
            "  eager          {} {}, {}{}",
            entry.eager_modules,
            pluralize("module", entry.eager_modules),
            format_bytes(entry.eager_bytes),
            if entry.eager_css_bytes > 0 {
                format!(" ({} CSS)", format_bytes(entry.eager_css_bytes))
            } else {
                String::new()
            }
        );
        crate::report::sink::stdoutln!(
            "  deferred       {} {}, {}",
            entry.deferred_modules,
            pluralize("module", entry.deferred_modules),
            format_bytes(entry.deferred_bytes)
        );
        crate::report::sink::stdoutln!(
            "  out of thread  {} {}, {}",
            entry.out_of_thread_modules,
            pluralize("module", entry.out_of_thread_modules),
            format_bytes(entry.out_of_thread_bytes)
        );
        if !entry.eager_packages.is_empty() {
            let names: Vec<&str> = entry
                .eager_packages
                .iter()
                .map(|package| package.name.as_str())
                .collect();
            crate::report::sink::stdoutln!(
                "  eager packages {}: {}",
                entry.eager_package_count,
                display_text(&names.join(", "))
            );
        }
        if !entry.dominating_imports.is_empty() {
            crate::report::sink::stdoutln!("  imports that keep the most bytes eager:");
            for import in &entry.dominating_imports {
                let location = import.line.map_or_else(
                    || import.importer.clone(),
                    |line| format!("{}:{line}", import.importer),
                );
                crate::report::sink::stdoutln!(
                    "    {} -> {}  {}, {} {}",
                    display_text(&location),
                    display_text(&import.target),
                    format_bytes(import.exclusive_bytes),
                    import.exclusive_modules,
                    pluralize("module", import.exclusive_modules)
                );
            }
        }
    }
    if let Some(regression) = &weight.regression {
        print_entry_weight_regression_human(regression);
    }
    if let Some(comparison) = &weight.base_comparison {
        print_entry_weight_base_human(comparison);
    }
}

/// Human-mode render for the comparison with `--base`. An entry without an
/// eager change counts in one closing line.
fn print_entry_weight_base_human(comparison: &fallow_output::EntryWeightBaseComparison) {
    errln!(
        "Eager closure change since {} (project modules, static imports)",
        display_text(&comparison.base_ref)
    );
    let unchanged = |entry: &&fallow_output::CriticalEntry| {
        entry.status == fallow_output::CriticalEntryStatus::Measured
            && entry.added_eager_count == Some(0)
            && entry.removed_eager_count == Some(0)
    };
    for entry in comparison.entries.iter().filter(|entry| !unchanged(entry)) {
        for line in crate::audit::critical_entries::entry_lines(entry, "") {
            crate::report::sink::stdoutln!("{}", display_text(&line));
        }
    }
    let quiet = comparison.entries.iter().filter(unchanged).count();
    if quiet > 0 {
        crate::report::sink::stdoutln!(
            "{quiet} {} with no eager change",
            if quiet == 1 { "entry" } else { "entries" }
        );
    }
}

/// Human-mode render for the entry weight regression comparison.
fn print_entry_weight_regression_human(regression: &fallow_output::EntryWeightRegression) {
    let verdict = match (regression.exceeded, regression.enforced) {
        (false, _) => "passed",
        (true, true) => "failed",
        (true, false) => "exceeded (report-only; add --fail-on-regression to enforce)",
    };
    errln!(
        "Entry weight regression check {verdict} (tolerance {})",
        regression.tolerance
    );
    for delta in &regression.entries {
        let line = match (delta.baseline_eager_bytes, delta.current_eager_bytes) {
            (Some(before), Some(now)) if before == now && delta.new_eager_packages.is_empty() => {
                continue;
            }
            (Some(before), Some(now)) => {
                let change = i128::from(now) - i128::from(before);
                format!(
                    "eager {} -> {} ({}{change} B)",
                    format_bytes(before),
                    format_bytes(now),
                    if change >= 0 { "+" } else { "" }
                )
            }
            (None, Some(now)) => format!("new entry, eager {}", format_bytes(now)),
            (Some(before), None) => format!("gone, was eager {}", format_bytes(before)),
            (None, None) => continue,
        };
        let packages = if delta.new_eager_packages.is_empty() {
            String::new()
        } else {
            format!(
                ", new eager packages: {}",
                delta.new_eager_packages.join(", ")
            )
        };
        let mark = if delta.exceeded { "  [exceeded]" } else { "" };
        let line = format!("  {}  {line}{packages}{mark}", delta.path);
        errln!("{}", display_text(&line));
    }
}

/// Human-mode render for the workspaces section.
///
/// When the user opted into `--workspaces` explicitly (or via the
/// `fallow project workspaces` alias), the renderer always emits SOMETHING so the
/// user is not staring at silence on a non-monorepo. When the section is
/// rendered as part of the implicit show-all default, an empty result stays
/// silent to avoid noise on single-package projects.
///
/// The `explicit` flag distinguishes the two cases.
fn print_workspace_data_human(root: &std::path::Path, ws: &WorkspaceData, explicit: bool) {
    // A run notice is a decision of the run, not of workspace discovery. The
    // run already printed it as a note.
    let diagnostics: Vec<_> = ws
        .diagnostics
        .iter()
        .filter(|diagnostic| !diagnostic.kind.is_run_notice())
        .collect();
    if ws.workspaces.is_empty() && diagnostics.is_empty() {
        if explicit {
            errln!("No workspaces declared (single-package project).");
        }
        return;
    }
    if ws.workspaces.is_empty() {
        errln!("No workspaces discovered.");
    } else {
        errln!("Discovered {} workspaces", ws.workspaces.len());
        for w in &ws.workspaces {
            let relative = w.root.strip_prefix(root).unwrap_or(&w.root);
            let path_str = relative.display().to_string().replace('\\', "/");
            let suffix = if w.is_internal_dependency {
                " (internal dep)"
            } else {
                ""
            };
            let line = format!("  {} -> {path_str}{suffix}", w.name);
            crate::report::sink::stdoutln!("{}", display_text(&line));
        }
    }
    if !diagnostics.is_empty() {
        errln!(
            "{} discovery diagnostic{}:",
            diagnostics.len(),
            if diagnostics.len() == 1 { "" } else { "s" }
        );
        for d in diagnostics {
            crate::report::sink::etextln!("  - {}", d.message);
        }
        errln!(
            "Read and parse failures of source files are not in this list. `fallow dead-code` reports them."
        );
    }
}

/// View-model carrying discovered workspaces alongside any diagnostics
/// produced during discovery (malformed package.json, unreachable glob
/// matches, missing tsconfig references, undeclared workspaces).
struct WorkspaceData {
    workspaces: Vec<fallow_config::WorkspaceInfo>,
    diagnostics: Vec<fallow_config::WorkspaceDiagnostic>,
}

#[cfg(test)]
fn boundary_data_to_json(bd: &BoundaryData) -> serde_json::Value {
    match serde_json::to_value(fallow_engine::programmatic::boundary_data_to_output(bd)) {
        Ok(value) => value,
        Err(error) => panic!("boundary list output should serialize: {error}"),
    }
}

fn print_boundary_data_human(bd: &BoundaryData) {
    if bd.is_empty {
        crate::report::sink::stdoutln!("Boundaries: not configured");
        return;
    }

    print_boundary_header(bd);
    print_boundary_zones(&bd.zones);
    print_boundary_rules(&bd.rules);
    print_boundary_logical_groups(&bd.logical_groups);
}

/// Print the `Boundaries: N zones, M rules[, K logical groups]` summary line.
fn print_boundary_header(bd: &BoundaryData) {
    let mut header_parts = vec![
        format!("{} {}", bd.zones.len(), pluralize("zone", bd.zones.len())),
        format!("{} {}", bd.rules.len(), pluralize("rule", bd.rules.len())),
    ];
    if !bd.logical_groups.is_empty() {
        header_parts.push(format!(
            "{} logical {}",
            bd.logical_groups.len(),
            pluralize("group", bd.logical_groups.len())
        ));
    }
    crate::report::sink::stdoutln!("Boundaries: {}", header_parts.join(", "));
}

/// Print the per-zone name / file-count / patterns section.
fn print_boundary_zones(zones: &[fallow_engine::programmatic::ZoneInfo]) {
    if zones.is_empty() {
        return;
    }
    crate::report::sink::stdoutln!("\nZones:");
    for zone in zones {
        let root = zone.root.as_deref().map_or_else(String::new, |root| {
            format!(" (root {})", display_text(root))
        });
        let patterns = zone.patterns.join(", ");
        crate::report::sink::stdoutln!(
            "  {:<20} {} {}  {}{root}",
            display_text(&zone.name),
            zone.file_count,
            pluralize("file", zone.file_count),
            display_text(&patterns),
        );
        if !zone.public_files.is_empty() {
            crate::report::sink::stdoutln!(
                "  {:<20} public files: {}",
                "",
                display_text(&zone.public_files.join(", "))
            );
        }
    }
}

/// Print the per-rule from-zone / allowed-zones section.
fn print_boundary_rules(rules: &[fallow_engine::programmatic::RuleInfo]) {
    if rules.is_empty() {
        return;
    }
    crate::report::sink::stdoutln!("\nRules:");
    for rule in rules {
        if rule.allow.is_empty() {
            crate::report::sink::stdoutln!(
                "  {:<20} (isolated, no imports allowed)",
                display_text(&rule.from)
            );
        } else {
            crate::report::sink::stdoutln!(
                "  {:<20} → {}",
                display_text(&rule.from),
                display_text(&rule.allow.join(", "))
            );
        }
    }
}

/// Print the status-ordered logical-groups section.
fn print_boundary_logical_groups(logical_groups: &[fallow_engine::programmatic::LogicalGroupInfo]) {
    if logical_groups.is_empty() {
        return;
    }
    crate::report::sink::stdoutln!("\nLogical groups:");
    let mut ordered: Vec<&fallow_engine::programmatic::LogicalGroupInfo> =
        logical_groups.iter().collect();
    ordered.sort_by_key(|g| match g.status {
        fallow_config::LogicalGroupStatus::InvalidPath => 0,
        fallow_config::LogicalGroupStatus::Empty => 1,
        fallow_config::LogicalGroupStatus::Ok => 2,
    });
    for g in ordered {
        print_logical_group_row(g);
    }
}

/// Print one logical-group row plus its optional children line.
fn print_logical_group_row(g: &fallow_engine::programmatic::LogicalGroupInfo) {
    let status_suffix = match g.status {
        fallow_config::LogicalGroupStatus::Ok => String::new(),
        fallow_config::LogicalGroupStatus::Empty => " (empty)".to_owned(),
        fallow_config::LogicalGroupStatus::InvalidPath => " (invalid path)".to_owned(),
    };
    let file_count_render = if g.fallback_zone.is_some() {
        format!(
            "{} {} ({} children + {} fallback)",
            g.file_count,
            pluralize("file", g.file_count),
            g.child_file_count,
            g.fallback_file_count
        )
    } else {
        format!("{} {}", g.file_count, pluralize("file", g.file_count))
    };
    crate::report::sink::stdoutln!(
        "  {:<20} {}  autoDiscover: {}{}",
        display_text(&g.name),
        file_count_render,
        display_text(&g.auto_discover.join(", ")),
        status_suffix
    );
    if !g.children.is_empty() {
        crate::report::sink::stdoutln!("    children: {}", display_text(&g.children.join(", ")));
    }
}

/// Naive English pluralizer: `(noun, 1)` -> `noun`, otherwise `noun + "s"`.
/// Covers `zone`, `rule`, `group`, `file`; intentionally NOT general-purpose
/// (would need irregulars `boundary`/`boundaries` if used more broadly).
fn pluralize(noun: &str, count: usize) -> String {
    if count == 1 {
        noun.to_owned()
    } else {
        format!("{noun}s")
    }
}

#[cfg(test)]
mod tests {
    use fallow_engine::programmatic::{LogicalGroupInfo, ZoneInfo};

    use super::*;

    fn make_opts(flags: ListFlags) -> ListOptions<'static> {
        ListOptions {
            root: std::path::Path::new("/project"),
            output: OutputFormat::Human,
            json_style: crate::json_style::JsonStyle::Compact,
            flags,
            entry_weight_gate: None,
            entry_weight_base: None,
            affected_tests: None,
            run: crate::cli_production::DeadCodeRun::resolved(crate::cli_production::test_run(
                &crate::cli_production::crate_dir(),
                fallow_config::CommandKind::List,
                OutputFormat::Human,
            )),
            scope: None,
        }
    }

    #[test]
    fn show_all_when_no_flags_set() {
        assert!(should_show_all(&make_opts(ListFlags::empty())));
    }

    #[test]
    fn not_show_all_when_entry_weight_set() {
        let opts = ListOptions {
            flags: ListFlags::ENTRY_WEIGHT,
            ..make_opts(ListFlags::empty())
        };
        assert!(!should_show_all(&opts));
    }

    #[test]
    fn not_show_all_when_entry_points_set() {
        assert!(!should_show_all(&make_opts(ListFlags::ENTRY_POINTS)));
    }

    #[test]
    fn not_show_all_when_files_set() {
        assert!(!should_show_all(&make_opts(ListFlags::FILES)));
    }

    #[test]
    fn not_show_all_when_plugins_set() {
        assert!(!should_show_all(&make_opts(ListFlags::PLUGINS)));
    }

    #[test]
    fn not_show_all_when_boundaries_set() {
        assert!(!should_show_all(&make_opts(ListFlags::BOUNDARIES)));
    }

    #[test]
    fn needs_discovery_when_files_requested() {
        assert!(needs_file_discovery(ListFlags::FILES, false));
    }

    #[test]
    fn needs_discovery_when_show_all() {
        assert!(needs_file_discovery(ListFlags::empty(), true));
    }

    #[test]
    fn needs_discovery_when_entry_points_requested() {
        assert!(needs_file_discovery(ListFlags::ENTRY_POINTS, false));
    }

    #[test]
    fn needs_discovery_when_boundaries_requested() {
        assert!(needs_file_discovery(ListFlags::BOUNDARIES, false));
    }

    #[test]
    fn no_discovery_when_only_plugins() {
        assert!(!needs_file_discovery(ListFlags::empty(), false));
    }

    fn empty_boundary_data() -> BoundaryData {
        BoundaryData {
            zones: vec![],
            rules: vec![],
            logical_groups: vec![],
            is_empty: true,
        }
    }

    #[test]
    fn boundary_json_empty_includes_logical_groups_key() {
        let json = boundary_data_to_json(&empty_boundary_data());
        assert_eq!(json["configured"], false);
        assert!(json["logical_groups"].is_array());
        assert_eq!(json["logical_groups"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn boundary_json_empty_branch_includes_all_count_fields() {
        let json = boundary_data_to_json(&empty_boundary_data());
        assert_eq!(json["zone_count"], 0);
        assert_eq!(json["rule_count"], 0);
        assert_eq!(json["logical_group_count"], 0);
    }

    #[test]
    fn pluralize_singular_plural() {
        assert_eq!(pluralize("file", 0), "files");
        assert_eq!(pluralize("file", 1), "file");
        assert_eq!(pluralize("file", 2), "files");
        assert_eq!(pluralize("zone", 1), "zone");
        assert_eq!(pluralize("group", 1), "group");
    }

    #[test]
    fn boundary_json_logical_group_carries_all_fields() {
        let bd = BoundaryData {
            zones: vec![
                ZoneInfo {
                    name: "features/auth".to_string(),
                    patterns: vec!["src/features/auth/**".to_string()],
                    root: None,
                    file_count: 3,
                    public_files: vec![],
                },
                ZoneInfo {
                    name: "features/billing".to_string(),
                    patterns: vec!["src/features/billing/**".to_string()],
                    root: None,
                    file_count: 5,
                    public_files: vec![],
                },
            ],
            rules: vec![],
            logical_groups: vec![LogicalGroupInfo {
                name: "features".to_string(),
                children: vec!["features/auth".to_string(), "features/billing".to_string()],
                auto_discover: vec!["./src/features/".to_string()],
                authored_rule: Some(fallow_config::AuthoredRule {
                    allow: vec!["shared".to_string()],
                    allow_type_only: vec!["types".to_string()],
                }),
                fallback_zone: None,
                source_zone_index: 1,
                status: fallow_config::LogicalGroupStatus::Ok,
                file_count: 8,
                child_file_count: 8,
                fallback_file_count: 0,
                merged_from: None,
                original_zone_root: None,
                child_source_indices: vec![],
            }],
            is_empty: false,
        };
        let json = boundary_data_to_json(&bd);

        assert_eq!(json["logical_group_count"], 1);
        let groups = json["logical_groups"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g["name"], "features");
        assert_eq!(g["children"][0], "features/auth");
        assert_eq!(g["children"][1], "features/billing");
        assert_eq!(g["auto_discover"][0], "./src/features/");
        assert_eq!(g["status"], "ok");
        assert_eq!(g["source_zone_index"], 1);
        assert_eq!(g["file_count"], 8);
        assert_eq!(g["authored_rule"]["allow"][0], "shared");
        assert_eq!(g["authored_rule"]["allow_type_only"][0], "types");
        assert!(g.get("fallback_zone").is_none());
        assert!(g.get("merged_from").is_none());
        assert!(g.get("original_zone_root").is_none());
        assert!(g.get("child_source_indices").is_none());
    }

    #[test]
    fn boundary_json_logical_group_status_serializations() {
        for (status, expected) in [
            (fallow_config::LogicalGroupStatus::Ok, "ok"),
            (fallow_config::LogicalGroupStatus::Empty, "empty"),
            (
                fallow_config::LogicalGroupStatus::InvalidPath,
                "invalid_path",
            ),
        ] {
            let bd = BoundaryData {
                zones: vec![],
                rules: vec![],
                logical_groups: vec![LogicalGroupInfo {
                    name: "features".to_string(),
                    children: vec![],
                    auto_discover: vec!["src/features".to_string()],
                    authored_rule: None,
                    fallback_zone: None,
                    source_zone_index: 0,
                    status,
                    file_count: 0,
                    child_file_count: 0,
                    fallback_file_count: 0,
                    merged_from: None,
                    original_zone_root: None,
                    child_source_indices: vec![],
                }],
                is_empty: false,
            };
            let json = boundary_data_to_json(&bd);
            assert_eq!(json["logical_groups"][0]["status"], expected);
        }
    }

    #[test]
    fn boundary_json_logical_group_fallback_zone_round_trip() {
        let bd = BoundaryData {
            zones: vec![ZoneInfo {
                name: "features".to_string(),
                patterns: vec!["src/features/**".to_string()],
                root: None,
                file_count: 2,
                public_files: vec![],
            }],
            rules: vec![],
            logical_groups: vec![LogicalGroupInfo {
                name: "features".to_string(),
                children: vec![],
                auto_discover: vec!["src/features".to_string()],
                authored_rule: None,
                fallback_zone: Some("features".to_string()),
                source_zone_index: 0,
                status: fallow_config::LogicalGroupStatus::Empty,
                file_count: 2,
                child_file_count: 0,
                fallback_file_count: 2,
                merged_from: None,
                original_zone_root: None,
                child_source_indices: vec![],
            }],
            is_empty: false,
        };
        let json = boundary_data_to_json(&bd);
        assert_eq!(json["logical_groups"][0]["fallback_zone"], "features");
    }

    #[test]
    fn boundary_json_logical_group_authored_rule_omits_empty_allow_type_only() {
        let bd = BoundaryData {
            zones: vec![],
            rules: vec![],
            logical_groups: vec![LogicalGroupInfo {
                name: "features".to_string(),
                children: vec![],
                auto_discover: vec!["src/features".to_string()],
                authored_rule: Some(fallow_config::AuthoredRule {
                    allow: vec!["shared".to_string()],
                    allow_type_only: vec![],
                }),
                fallback_zone: None,
                source_zone_index: 0,
                status: fallow_config::LogicalGroupStatus::Empty,
                file_count: 0,
                child_file_count: 0,
                fallback_file_count: 0,
                merged_from: None,
                original_zone_root: None,
                child_source_indices: vec![],
            }],
            is_empty: false,
        };
        let json = boundary_data_to_json(&bd);
        let rule = &json["logical_groups"][0]["authored_rule"];
        assert_eq!(rule["allow"][0], "shared");
        assert!(rule.get("allow_type_only").is_none());
    }

    #[test]
    fn boundary_json_logical_group_merged_from_when_duplicates() {
        let bd = BoundaryData {
            zones: vec![],
            rules: vec![],
            logical_groups: vec![LogicalGroupInfo {
                name: "features".to_string(),
                children: vec![],
                auto_discover: vec!["src/features".to_string(), "src/modules".to_string()],
                authored_rule: None,
                fallback_zone: None,
                source_zone_index: 0,
                status: fallow_config::LogicalGroupStatus::Ok,
                file_count: 0,
                child_file_count: 0,
                fallback_file_count: 0,
                merged_from: Some(vec![0, 3]),
                original_zone_root: None,
                child_source_indices: vec![],
            }],
            is_empty: false,
        };
        let json = boundary_data_to_json(&bd);
        let g = &json["logical_groups"][0];
        assert_eq!(g["merged_from"][0], 0);
        assert_eq!(g["merged_from"][1], 3);
    }

    #[test]
    fn boundary_json_logical_group_original_zone_root_emitted() {
        let bd = BoundaryData {
            zones: vec![],
            rules: vec![],
            logical_groups: vec![LogicalGroupInfo {
                name: "features".to_string(),
                children: vec![],
                auto_discover: vec!["src/features".to_string()],
                authored_rule: None,
                fallback_zone: None,
                source_zone_index: 0,
                status: fallow_config::LogicalGroupStatus::Ok,
                file_count: 0,
                child_file_count: 0,
                fallback_file_count: 0,
                merged_from: None,
                original_zone_root: Some("packages/app/".to_string()),
                child_source_indices: vec![],
            }],
            is_empty: false,
        };
        let json = boundary_data_to_json(&bd);
        assert_eq!(
            json["logical_groups"][0]["original_zone_root"],
            "packages/app/"
        );
    }

    #[test]
    fn boundary_json_logical_group_child_source_indices_emitted_for_multi_path() {
        let bd = BoundaryData {
            zones: vec![],
            rules: vec![],
            logical_groups: vec![LogicalGroupInfo {
                name: "features".to_string(),
                children: vec!["features/auth".to_string(), "features/billing".to_string()],
                auto_discover: vec!["src/features".to_string(), "src/modules".to_string()],
                authored_rule: None,
                fallback_zone: None,
                source_zone_index: 0,
                status: fallow_config::LogicalGroupStatus::Ok,
                file_count: 0,
                child_file_count: 0,
                fallback_file_count: 0,
                merged_from: None,
                original_zone_root: None,
                child_source_indices: vec![0, 1],
            }],
            is_empty: false,
        };
        let json = boundary_data_to_json(&bd);
        assert_eq!(json["logical_groups"][0]["child_source_indices"][0], 0);
        assert_eq!(json["logical_groups"][0]["child_source_indices"][1], 1);
    }

    #[test]
    fn validate_list_output_allows_only_human_and_json() {
        for flags in [
            ListFlags::empty(),
            ListFlags::WORKSPACES,
            ListFlags::BOUNDARIES,
        ] {
            for allowed in [OutputFormat::Human, OutputFormat::Json] {
                let mut opts = make_opts(flags);
                opts.output = allowed;
                assert!(validate_list_output(&opts).is_ok());
            }
            for rejected in [
                OutputFormat::Sarif,
                OutputFormat::Compact,
                OutputFormat::CodeClimate,
                OutputFormat::Badge,
            ] {
                let mut opts = make_opts(flags);
                opts.output = rejected;
                assert_eq!(validate_list_output(&opts), Err(exit_invalid_input()));
            }
        }
    }
}
