//! Analyze the project once and write the rendered document through the CLI guard.

use fallow_config::ResolvedConfigFlags;
use fallow_engine::health::HealthExecutionFlags;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use fallow_config::OutputFormat;
use fallow_engine::baseline::HealthBaselineMode;
use fallow_engine::dead_code::enable_security_rules;
use fallow_engine::flags::analyze_feature_flags_with_session_and_results;
use fallow_engine::health::{
    HealthCoverageInputs, HealthExecutionOptions, HealthGateOptions, HealthSort,
    HealthThresholdOverrides, run_ungrouped_health_with_session_artifacts,
};
use fallow_engine::programmatic::{ProjectAnalysisArtifactOptions, SessionProject};
use fallow_engine::viz::{
    VizAvailabilityState, VizBuildInput, VizData, apply_health_report, build_viz_data,
};
use fallow_types::semantic::SemanticAnalysisIdentity;

use crate::DispatchContext;
use crate::cli_production::DeadCodeRun;
use crate::dispatch::resolve_coverage_inputs;
use crate::error::emit_input_error;

use super::VizFormat;

impl From<VizFormat> for fallow_viz::Format {
    fn from(value: VizFormat) -> Self {
        match value {
            VizFormat::Html => Self::Html,
            VizFormat::Dot => Self::Dot,
            VizFormat::Mermaid => Self::Mermaid,
        }
    }
}

fallow_types::flag_set! {
    /// Flags for [`VizOptions`].
    struct VizFlags {
        NO_CACHE,
        QUIET,
        ALLOW_REMOTE_EXTENDS,
        NO_OPEN,
    }
}

/// Options threaded from the CLI dispatch into [`run_viz`].
struct VizOptions<'a> {
    root: &'a Path,
    config_path: &'a Option<PathBuf>,
    /// Flags for this request.
    flags: VizFlags,
    threads: usize,
    /// The resolved run of the command. `None` in a test or a benchmark hook,
    /// which loads the config without production mode.
    run: crate::cli_production::DeadCodeRun<'a>,
    output_path: Option<&'a Path>,
    format: VizFormat,
}

// ── Entry point ─────────────────────────────────────────────────

pub fn dispatch(
    dispatch: &DispatchContext<'_>,
    output_path: Option<&Path>,
    no_open: bool,
    format: VizFormat,
) -> ExitCode {
    #[cfg(feature = "viz")]
    let render = fallow_viz::render;
    #[cfg(not(feature = "viz"))]
    let render = {
        let renderer = match discover_renderer(dispatch.output) {
            Ok(renderer) => renderer,
            Err(code) => return code,
        };
        move |format, value| renderer.render(format, &value)
    };
    let cli = dispatch.cli;
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    // `fallow viz` prints a config error as text in each output format.
    let human = DispatchContext {
        output: OutputFormat::Human,
        ..*dispatch
    };
    run_viz(
        &VizOptions {
            root: dispatch.root,
            config_path: &cli.config,
            flags: fallow_types::flag_set!(VizFlags {
                NO_CACHE: cli.no_cache,
                QUIET: dispatch.quiet,
                ALLOW_REMOTE_EXTENDS: cli.allow_remote_extends,
                NO_OPEN: no_open,
            }),
            threads: dispatch.threads,
            run: DeadCodeRun::new(&human, &pending),
            output_path,
            format,
        },
        render,
        dispatch.output,
    )
}

#[cfg(not(feature = "viz"))]
fn discover_renderer(output: OutputFormat) -> Result<fallow_viz::Renderer, ExitCode> {
    crate::ext_dispatch::find("fallow-viz", "viz")
        .map(fallow_viz::Renderer::new)
        .map_err(|error| {
            crate::error::emit_error_with_hint(
                &error.message,
                "Install the signed fallow-viz extension beside fallow or rebuild fallow-cli with `--features viz`.",
                crate::exit_codes::INVALID_INPUT,
                output,
            )
        })
}

fn run_viz(
    opts: &VizOptions<'_>,
    render: impl FnOnce(fallow_viz::Format, serde_json::Value) -> std::io::Result<String>,
    output: OutputFormat,
) -> ExitCode {
    let start = Instant::now();

    let data = match build_viz_data_from_options(opts) {
        Ok(data) => data,
        Err(code) => return code,
    };
    let elapsed = start.elapsed();

    let document = render_input(opts.format, &data)
        .map_err(std::io::Error::from)
        .and_then(|value| render(opts.format.into(), value));
    let content = match document {
        Ok(content) => content,
        Err(error) => {
            return emit_input_error(&format!("Failed to render visualization: {error}"), output);
        }
    };
    match opts.format {
        VizFormat::Html => write_html(opts, &data, elapsed, &content, output),
        VizFormat::Dot | VizFormat::Mermaid => write_text_format(opts, &content, output),
    }
}

/// Keep clone previews and analysis details out of text diagram requests.
fn render_input(format: VizFormat, data: &VizData) -> serde_json::Result<serde_json::Value> {
    if format == VizFormat::Html {
        return serde_json::to_value(data);
    }
    let files = data
        .files
        .iter()
        .map(|file| serde_json::json!({"path": file.path, "status": file.status}))
        .collect();
    let mut graph = serde_json::json!({"edges": data.edges});
    graph["files"] = serde_json::Value::Array(files);
    Ok(graph)
}

#[cfg(feature = "viz")]
/// Benchmark hook for the production Viz analysis, payload, and HTML
/// rendering pipeline. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_viz_html(root: &Path, threads: usize) -> Result<(usize, usize, usize), ExitCode> {
    let config_path = None;
    let run = crate::cli_production::benchmark_run(root, fallow_config::CommandKind::Viz, threads)?;
    let opts = VizOptions {
        root,
        config_path: &config_path,
        flags: fallow_types::flag_set!(VizFlags {
            NO_CACHE: true,
            QUIET: true,
            NO_OPEN: true,
        }),
        threads,
        run: crate::cli_production::DeadCodeRun::resolved(&run),
        output_path: None,
        format: VizFormat::Html,
    };
    let data = build_viz_data_from_options(&opts)?;
    let file_count = data.files.len();
    let edge_count = data.edges.len();
    let html = serde_json::to_value(&data)
        .map_err(std::io::Error::from)
        .and_then(|value| fallow_viz::render(fallow_viz::Format::Html, value))
        .map_err(|message| {
            emit_input_error(
                &format!("Failed to serialize viz data: {message}"),
                OutputFormat::Human,
            )
        })?;
    Ok((file_count, edge_count, html.len()))
}

fn build_viz_data_from_options(opts: &VizOptions<'_>) -> Result<VizData, ExitCode> {
    let (run, mut config) = crate::cli_production::dead_code_config(opts.run)?;
    config.output = OutputFormat::Human;

    // The Security lens reports candidates, so it needs the advisory rules on.
    // Text formats emit the import graph alone and never read them.
    // The HTML output also holds the feature flag report.
    if opts.format == VizFormat::Html {
        enable_security_rules(&mut config);
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::FEATURE_FLAGS_REQUESTED);
    }

    // Coverage feeds the Health lens through the shared precedence order
    // (flag, then env, then `health.coverage`), reusing the config already
    // loaded here so viz performs no second config load. Viz has no coverage
    // flags of its own, and auto-detection stays in the engine.
    let coverage_inputs = resolve_coverage_inputs(None, None, OutputFormat::Human, || {
        Ok(config.health.clone())
    })?;

    // The session runs duplication on the files of the duplication
    // production mode of the run.
    let session = match crate::cli_production::open_session(run, &config) {
        Ok(session) => session,
        Err(e) => {
            return Err(emit_input_error(
                &format!("Analysis error: {e}"),
                OutputFormat::Human,
            ));
        }
    };
    let duplication_config = session.config().duplication.clone();
    let artifacts = match fallow_engine::programmatic::run_combined(SessionProject {
        session: &session,
        duplication: Some(&duplication_config),
        artifacts: ProjectAnalysisArtifactOptions {
            retain_complexity_artifacts: true,
            retain_graph: true,
            ..ProjectAnalysisArtifactOptions::default()
        },
    }) {
        Ok(artifacts) => artifacts,
        Err(e) => {
            return Err(emit_input_error(
                &format!("Analysis error: {e}"),
                OutputFormat::Human,
            ));
        }
    };

    let Some(graph) = artifacts.dead_code.graph.as_ref() else {
        return Err(emit_input_error("Graph not available", OutputFormat::Human));
    };

    let feature_flags = if opts.format == VizFormat::Html {
        analyze_feature_flags_with_session_and_results(&session, &artifacts.dead_code.results).flags
    } else {
        Vec::new()
    };
    let mut data = build_viz_data(&VizBuildInput {
        results: &artifacts.dead_code.results,
        graph,
        modules: artifacts.dead_code.modules.as_deref(),
        files: session.files(),
        duplication: &artifacts.duplication,
        workspaces: session.workspaces(),
        config: session.config(),
        feature_flags: &feature_flags,
        include_analysis_details: opts.format == VizFormat::Html,
    });

    // The text formats render the import graph alone, so the Health run and
    // everything it derives is pure cost for them.
    if opts.format != VizFormat::Html {
        return Ok(data);
    }

    let health_options = viz_health_options(
        opts,
        session.config().production(),
        coverage_inputs.coverage.as_deref(),
        coverage_inputs.coverage_root.as_deref(),
    );
    match run_ungrouped_health_with_session_artifacts(
        &health_options,
        None,
        &session,
        None,
        Some(artifacts.dead_code),
        Some(std::sync::Arc::new(artifacts.duplication)),
    ) {
        Ok(result) => {
            data.health.shared_parse = result.timings.as_ref().map(|timings| timings.shared_parse);
            apply_health_report(&mut data, &result.report, session.config().root.as_path());
        }
        Err(error) => {
            data.health.availability.state = VizAvailabilityState::Unavailable;
            data.health.availability.reason =
                Some(format!("Health analysis unavailable: {error:?}"));
            data.styling.availability.state = VizAvailabilityState::Unavailable;
            data.styling.availability.reason =
                Some("Styling analysis depends on the Health runner".to_string());
        }
    }

    Ok(data)
}

fn viz_health_options<'a>(
    opts: &'a VizOptions<'a>,
    production: bool,
    coverage: Option<&'a Path>,
    coverage_root: Option<&'a Path>,
) -> HealthExecutionOptions<'a> {
    HealthExecutionOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root: opts.root,
        config_path: opts.config_path,
        output: OutputFormat::Human,
        // Churn and ownership require a full git-history walk. Keep Viz on the
        // retained single-session artifacts and report those capabilities as
        // unavailable unless a future Viz input supplies them explicitly.
        flags: fallow_types::flag_set!(HealthExecutionFlags {
            NO_CACHE: opts.flags.contains(VizFlags::NO_CACHE),
            QUIET: true,
            PRODUCTION: production,
            ALLOW_REMOTE_EXTENDS: opts.flags.contains(VizFlags::ALLOW_REMOTE_EXTENDS),
            COMPLEXITY: true,
            FILE_SCORES: true,
            COVERAGE_GAPS: true,
            CSS: true,
            FORCE_FULL: true,
            SCORE: true,
            PERFORMANCE: true,
        }),
        threads: opts.threads,
        thresholds: HealthThresholdOverrides::default(),
        top: None,
        sort: HealthSort::Severity,
        production_override: None,
        changed_since: None,
        changed_files: None,
        diff_index: None,
        workspace: None,
        changed_workspaces: None,
        baseline: None,
        save_baseline: None,
        baseline_mode: HealthBaselineMode::default(),
        ownership_emails: None,
        effort: None,
        gates: HealthGateOptions::default(),
        since: None,
        min_commits: None,
        save_snapshot: None,
        coverage_inputs: HealthCoverageInputs {
            coverage,
            coverage_root,
            coverage_relocated: false,
            crap_coverage: fallow_engine::health::CrapCoverageChoice::Config,
        },
        runtime_coverage: None,
        churn_file: None,
        analysis_identity: SemanticAnalysisIdentity::default(),
        group_by: None,
        group_filter: None,
        trend_from: None,
        scope: None,
    }
}

/// Emit a DOT/Mermaid document: to `--out` when given (symlink-safe,
/// parent-creating, like the HTML path), otherwise to stdout.
fn write_text_format(opts: &VizOptions<'_>, content: &str, output: OutputFormat) -> ExitCode {
    let Some(path) = opts.output_path else {
        crate::report::sink::stdoutln!("{content}");
        return ExitCode::SUCCESS;
    };
    if let Err(message) = write_output(path, content) {
        return emit_input_error(&message, output);
    }
    if !opts.flags.contains(VizFlags::QUIET) {
        eprintln!("  → {}", path.display());
    }
    ExitCode::SUCCESS
}

/// Write the rendered HTML, refusing to follow a planted symlink and
/// creating missing `--out` parent directories. The write goes through
/// [`fallow_engine::write_guard`], so it stays in the scope that the command
/// line check recorded for `--out`. A failed write keeps an earlier file.
fn write_output(path: &Path, content: &str) -> Result<(), String> {
    if let Ok(meta) = path.symlink_metadata()
        && meta.file_type().is_symlink()
    {
        return Err(format!(
            "Refusing to write through symlink: {}",
            path.display()
        ));
    }
    fallow_engine::write_guard::replace_file(
        path,
        content.as_bytes(),
        fallow_engine::write_guard::WriteTarget::Path,
    )
    .map_err(|failure| {
        if failure.is_directory() {
            let parent = path.parent().unwrap_or(path);
            format!(
                "Failed to create output directory {}: {failure}",
                parent.display()
            )
        } else {
            format!("Failed to write output file: {failure}")
        }
    })
}

fn write_html(
    opts: &VizOptions<'_>,
    data: &VizData,
    elapsed: std::time::Duration,
    html: &str,
    output: OutputFormat,
) -> ExitCode {
    let output_path = opts
        .output_path
        .map_or_else(|| opts.root.join("fallow-viz.html"), Path::to_path_buf);

    if let Err(message) = write_output(&output_path, html) {
        return emit_input_error(&message, output);
    }

    if !opts.flags.contains(VizFlags::QUIET) {
        let file_count = data.summary.total_files;
        let finding_count = data.summary.unused_files
            + data.summary.unused_exports
            + data.summary.unused_deps
            + data.summary.unresolved_imports
            + data.summary.circular_deps
            + data.summary.clone_groups
            + data.summary.boundary_violations;
        eprintln!(
            "Visualization generated in {:.0}ms ({file_count} files, {finding_count} findings)",
            elapsed.as_secs_f64() * 1000.0,
        );
        eprintln!("  → {}", output_path.display());
    }

    #[cfg(feature = "viz")]
    if !opts.flags.contains(VizFlags::NO_OPEN)
        && let Err(e) = fallow_viz::open_browser(&output_path)
    {
        eprintln!("Could not open browser: {e}");
        eprintln!("Open manually: {}", output_path.display());
    }

    #[cfg(not(feature = "viz"))]
    if !opts.flags.contains(VizFlags::NO_OPEN) && !opts.flags.contains(VizFlags::QUIET) {
        eprintln!("Open the map in your browser: {}", output_path.display());
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn write_refuses_symlink_target() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real = temp.path().join("real.txt");
        std::fs::write(&real, "secret").expect("write real target");
        let link = temp.path().join("fallow-viz.html");
        std::os::unix::fs::symlink(&real, &link).expect("plant symlink");

        let result = write_output(&link, "<html></html>");

        let message = result.expect_err("symlink target must be refused");
        assert!(message.contains("Refusing to write through symlink"));
        assert_eq!(
            std::fs::read_to_string(&real).expect("read real target"),
            "secret"
        );
    }

    #[test]
    fn write_creates_parent_dirs() {
        let temp = tempfile::tempdir().expect("tempdir");
        let target = temp.path().join("nested/dir/out.html");

        write_output(&target, "<html></html>").expect("write with parent creation");

        assert_eq!(
            std::fs::read_to_string(&target).expect("read output"),
            "<html></html>"
        );
    }

    #[test]
    fn text_format_honors_out_path() {
        let temp = tempfile::tempdir().expect("tempdir");
        let target = temp.path().join("graph.dot");
        let config_path = None;
        let opts = VizOptions {
            root: temp.path(),
            config_path: &config_path,
            flags: VizFlags::QUIET.with(VizFlags::NO_OPEN),
            threads: 1,
            run: crate::cli_production::DeadCodeRun::resolved(crate::cli_production::test_run(
                temp.path(),
                fallow_config::CommandKind::Viz,
                OutputFormat::Human,
            )),
            output_path: Some(target.as_path()),
            format: VizFormat::Dot,
        };

        let _ = write_text_format(&opts, "digraph fallow {}\n", OutputFormat::Human);

        assert_eq!(
            std::fs::read_to_string(&target).expect("--out should have been written"),
            "digraph fallow {}\n"
        );
    }

    fn assert_json_write_failure(format: VizFormat, format_label: &str, target: &Path) {
        let root = target.parent().expect("target parent");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"viz-json-err","main":"src/index.ts"}"#,
        )
        .expect("write package.json");
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("write index");

        let config_path = None;
        let opts = VizOptions {
            root,
            config_path: &config_path,
            flags: VizFlags::NO_CACHE
                .with(VizFlags::QUIET)
                .with(VizFlags::NO_OPEN),
            threads: 1,
            run: crate::cli_production::DeadCodeRun::resolved(crate::cli_production::test_run(
                root,
                fallow_config::CommandKind::Viz,
                OutputFormat::Json,
            )),
            output_path: Some(target),
            format,
        };
        let code = run_viz(&opts, |_, _| Ok("rendered".to_owned()), OutputFormat::Json);
        assert_eq!(
            code,
            crate::exit_codes::INVALID_INPUT.into(),
            "format={format_label} must exit 2 on write failure"
        );
    }

    #[test]
    fn viz_json_returns_invalid_input_when_out_is_directory() {
        let temp = tempfile::tempdir().expect("tempdir");
        let existing_dir = temp.path().join("existing-dir");
        std::fs::create_dir(&existing_dir).expect("create directory");

        for (format, label) in [
            (VizFormat::Html, "html"),
            (VizFormat::Dot, "dot"),
            (VizFormat::Mermaid, "mermaid"),
        ] {
            assert_json_write_failure(format, label, &existing_dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn viz_json_returns_invalid_input_when_out_is_in_project_symlink() {
        let temp = tempfile::tempdir().expect("tempdir");
        let real = temp.path().join("real.txt");
        std::fs::write(&real, "secret").expect("write real target");
        let link = temp.path().join("out-link");
        std::os::unix::fs::symlink(&real, &link).expect("plant symlink");

        for (format, label) in [
            (VizFormat::Html, "html"),
            (VizFormat::Dot, "dot"),
            (VizFormat::Mermaid, "mermaid"),
        ] {
            assert_json_write_failure(format, label, &link);
        }
        assert_eq!(
            std::fs::read_to_string(&real).expect("read real target"),
            "secret"
        );
    }
}
