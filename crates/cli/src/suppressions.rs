//! `fallow project suppressions` subcommand: read-only suppression inventory.
//!
//! Lists every `fallow-ignore-next-line` / `fallow-ignore-file` marker present
//! in analyzed files, grouped per file with line, kind, level, and reason,
//! plus project totals and a stale cross-reference. A governance surface, not
//! a detector: exits 0 on normal inventory output, and exits 2 on invalid
//! input or when `--type-aware-require complete` fails.

use fallow_engine::programmatic::{self, SuppressionScope, SuppressionsError};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use fallow_config::{OutputFormat, ResolvedConfig};
use fallow_output::{
    SuppressionInventoryFile, SuppressionInventoryLevel, SuppressionInventoryOutput,
    serialize_suppression_inventory_json_output,
};
use fallow_types::results::AnalysisResults;

use crate::error::emit_input_error;
use crate::report::sink::outln;

/// Options for the `fallow project suppressions` subcommand.
pub struct SuppressionsOptions<'a> {
    pub root: &'a Path,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub quiet: bool,
    /// The resolved run of the command. `None` in a test or a benchmark hook,
    /// which loads the config without production mode.
    pub run: crate::cli_production::DeadCodeRun<'a>,
    pub workspace: Option<&'a [String]>,
    pub changed_workspaces: Option<&'a str>,
    pub changed_since: Option<&'a str>,
    pub file: &'a [PathBuf],
    /// `--type-aware` / `--no-type-aware` override.
    pub type_aware: Option<bool>,
    /// Explicit `--type-aware-project` paths.
    pub type_aware_projects: &'a [PathBuf],
    /// Explicit `--type-aware-require` completeness policy.
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
}

/// Dispatch `fallow project suppressions` from the parsed CLI context.
pub fn run_from_dispatch(dispatch: &crate::DispatchContext<'_>, file: &[PathBuf]) -> ExitCode {
    let pending = match dispatch.begin_run() {
        Ok(pending) => pending,
        Err(code) => return code,
    };
    let cli = dispatch.cli;
    run_suppressions(&SuppressionsOptions {
        root: dispatch.root,
        output: dispatch.output,
        json_style: dispatch.json_style,
        quiet: dispatch.quiet,
        run: crate::cli_production::DeadCodeRun::new(dispatch, &pending),
        workspace: cli.workspace.as_deref(),
        changed_workspaces: cli.changed_workspaces.as_deref(),
        changed_since: cli.changed_since.as_deref(),
        file,
        type_aware: cli.type_aware_override(),
        type_aware_projects: &cli.type_aware_project,
        type_aware_require: cli.type_aware_require.map(Into::into),
    })
}

/// Run the `fallow project suppressions` subcommand. Read-only inventory: exits 0
/// whenever the analysis itself succeeds, regardless of what it lists.
pub fn run_suppressions(opts: &SuppressionsOptions<'_>) -> ExitCode {
    let start = Instant::now();

    if let Err(code) = validate_suppressions_output(opts.output) {
        return code;
    }
    let (run, mut config) = match load_suppressions_config(opts) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    if let Err(code) = crate::check::apply_type_aware_overrides_from(
        Some(run.run()),
        opts.output,
        &crate::check::TypeAwareRequest {
            enabled: opts.type_aware,
            config_override: None,
            projects: opts.type_aware_projects,
            require: opts.type_aware_require,
            finding_filters_active: false,
        },
        &mut config,
    ) {
        return code;
    }
    let session = match crate::cli_production::open_session(run, &config) {
        Ok(session) => session,
        Err(err) => return emit_input_error(&format!("Analysis error: {err}"), opts.output),
    };
    let scope = match suppression_scope(opts, session.config()) {
        Ok(scope) => scope,
        Err(code) => return code,
    };
    crate::requests::measure_changed_since_scope(session.files());
    let request = programmatic::SuppressionsOptions {
        session: &session,
        scope,
        request_outcomes: crate::requests::changed_since_request_outcomes(),
    };
    let output = match programmatic::suppressions::run_suppressions(request, |results| {
        refine_suppressed_staleness(&mut config, results, opts)
    }) {
        Ok(output) => output,
        Err(SuppressionsError::Analysis(error)) => {
            return emit_input_error(&format!("Analysis error: {error}"), opts.output);
        }
        Err(SuppressionsError::Refinement(code)) => return code,
        Err(SuppressionsError::Incomplete(unchecked)) => {
            return crate::error::emit_input_error_with_style(
                &SuppressionsError::<std::convert::Infallible>::Incomplete(unchecked).to_string(),
                opts.output,
                opts.json_style,
            );
        }
    };
    crate::run_facts::observe(|facts| facts.note_result_count(output.summary.total));

    let elapsed = start.elapsed();
    match opts.output {
        OutputFormat::Human => print_suppressions_human(&output, elapsed, opts.quiet),
        OutputFormat::Json => print_suppressions_json(output, opts.json_style),
        _ => unreachable!("validated above"),
    }

    ExitCode::SUCCESS
}

fn validate_suppressions_output(output: OutputFormat) -> Result<(), ExitCode> {
    if matches!(output, OutputFormat::Human | OutputFormat::Json) {
        Ok(())
    } else {
        Err(emit_input_error(
            "fallow project suppressions supports --format human or json only.",
            output,
        ))
    }
}

fn load_suppressions_config<'a>(
    opts: &SuppressionsOptions<'a>,
) -> Result<(fallow_engine::resolved_run::Runnable<'a>, ResolvedConfig), ExitCode> {
    crate::cli_production::dead_code_config(opts.run)
}

fn refine_suppressed_staleness(
    config: &mut ResolvedConfig,
    results: &mut AnalysisResults,
    opts: &SuppressionsOptions<'_>,
) -> Result<(), ExitCode> {
    let type_aware_projects: Vec<PathBuf> = config
        .type_aware
        .projects
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Err(error) = fallow_type_aware::refine_type_aware_results_with_config(
        config,
        results,
        &type_aware_projects,
        &[],
        true,
        false,
        false,
    ) {
        crate::type_aware_degrade::degrade_dead_code(&error, config, opts.quiet, opts.output)?;
    }

    Ok(())
}

fn suppression_scope(
    opts: &SuppressionsOptions<'_>,
    config: &fallow_config::ResolvedConfig,
) -> Result<SuppressionScope, ExitCode> {
    let changed = opts
        .changed_since
        .and_then(|git_ref| crate::requests::resolve_changed_since(opts.root, git_ref));
    let workspaces = crate::check::resolve_workspace_scope(
        opts.root,
        opts.workspace,
        opts.changed_workspaces,
        &config.workspace_patterns,
        &config.ignore_workspaces,
        opts.output,
    )?;
    let files = (!opts.file.is_empty()).then(|| {
        crate::path_util::resolve_file_inputs(opts.root, opts.file, opts.quiet)
            .into_iter()
            .collect()
    });
    Ok(SuppressionScope {
        changed,
        workspaces,
        files,
    })
}

/// Human-facing kind label: blanket markers read as the word "blanket". The
/// JSON contract deliberately keeps `null` instead (machine consumers branch
/// on `null`); this asymmetry is by design.
fn kind_label(kind: Option<&str>) -> &str {
    kind.unwrap_or("blanket")
}

/// Print a file path with dimmed directory and bold filename.
fn print_file_path(display: &str) {
    use crate::report::colorize::Colorize;
    if let Some(parent) = Path::new(display).parent() {
        let parent_str = parent.to_string_lossy();
        let file_name = Path::new(display)
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().to_string());
        if parent_str.is_empty() {
            outln!("  {}", file_name.bold());
        } else {
            outln!(
                "  {}{}{}",
                parent_str.dimmed(),
                "/".dimmed(),
                file_name.bold()
            );
        }
    } else {
        outln!("  {}", display.bold());
    }
}

/// Human-readable output for `fallow project suppressions`.
fn print_suppressions_human(
    output: &SuppressionInventoryOutput,
    elapsed: std::time::Duration,
    quiet: bool,
) {
    use crate::report::colorize::Colorize;

    if output.summary.total == 0 {
        if !quiet {
            eprintln!(
                "{} No suppression markers found ({:.2}s)",
                "\u{2713}".green().bold(),
                elapsed.as_secs_f64()
            );
        }
        return;
    }

    let label = format!("Suppression inventory ({})", output.summary.total);
    outln!("{} {}", "\u{25cf}".cyan(), label.cyan().bold());
    for file in &output.files {
        print_suppression_file(file);
    }

    outln!();
    outln!("{} {}", "\u{25cf}".cyan(), "Totals by kind".cyan().bold());
    for row in &output.summary.by_kind {
        outln!("  {}: {}", kind_label(row.kind.as_deref()), row.count);
    }

    if !quiet {
        let elapsed_str = format!("{:.2}s", elapsed.as_secs_f64());
        eprintln!(
            "\n{} {} suppression{} in {} file{}, {} without reason{}, {} stale ({})",
            "\u{2713}".green().bold(),
            output.summary.total,
            crate::report::plural(output.summary.total),
            output.summary.files,
            crate::report::plural(output.summary.files),
            output.summary.without_reason,
            crate::report::plural(output.summary.without_reason),
            output.summary.stale,
            elapsed_str.dimmed(),
        );
        let (non_core_unchecked, type_aware_unchecked): (Vec<&str>, Vec<&str>) = output
            .summary
            .stale_unchecked_kinds
            .iter()
            .map(String::as_str)
            .partition(|kind| {
                use fallow_types::rules::RuleSurface;
                fallow_types::suppress::Rule::parse(kind).is_some_and(|rule| {
                    rule.is_non_core_stale_kind()
                        || matches!(rule.descriptor().surface(), Some(RuleSurface::Security))
                }) || fallow_types::suppress::RuleGroup::parse(kind).is_some_and(|group| {
                    group.members().iter().all(|rule| {
                        rule.is_non_core_stale_kind()
                            || matches!(rule.descriptor().surface(), Some(RuleSurface::Security))
                    })
                })
            });
        if let Some(note) = format_non_core_unchecked_note(&non_core_unchecked) {
            eprintln!("  {}", note.dimmed());
        }
        if !type_aware_unchecked.is_empty() {
            eprintln!(
                "  {}",
                format!(
                    "The stale count could not verify type-aware staleness for: {}.",
                    type_aware_unchecked.join(", ")
                )
                .dimmed()
            );
        }
    }
}

/// Build the stderr note explaining which marker kinds the dead-code stale
/// check skips, or `None` when none are present in scope.
fn format_non_core_unchecked_note(kinds: &[&str]) -> Option<String> {
    if kinds.is_empty() {
        return None;
    }
    if kinds == ["code-duplication"] {
        return Some(
            "The stale count leaves out code-duplication markers: `fallow duplication` checks them."
                .to_owned(),
        );
    }
    let list = kinds.join(", ");
    if kinds.contains(&"code-duplication") {
        Some(format!(
            "The stale count leaves out unchecked marker kinds: {list} (`fallow duplication` checks code-duplication markers)."
        ))
    } else {
        Some(format!(
            "The stale count leaves out unchecked marker kinds: {list}."
        ))
    }
}

/// Print one file's suppression listing (human format).
fn print_suppression_file(file: &SuppressionInventoryFile) {
    use crate::report::colorize::Colorize;

    let display = file.path.to_string_lossy().replace('\\', "/");
    print_file_path(&display);

    for entry in &file.suppressions {
        let level_tag = inventory_level_tag(entry);
        let reason = match entry.problem {
            Some(problem) => problem.description().to_string(),
            None => entry
                .reason
                .as_deref()
                .map_or_else(|| "reason: missing".to_string(), |r| format!("reason: {r}")),
        };
        outln!(
            "    {} {}{} {}",
            format!(":{}", entry.line).dimmed(),
            kind_label(entry.kind.as_deref()).bold(),
            level_tag.dimmed(),
            reason.dimmed(),
        );
    }
}

/// The dimmed scope tag after the kind: file-wide, the range end, or a
/// range marker with a problem.
fn inventory_level_tag(entry: &fallow_output::SuppressionInventoryEntry) -> String {
    match (entry.level, entry.end_line, entry.kind_known) {
        (SuppressionInventoryLevel::File, _, false) => {
            " (file-wide, unknown kind, no effect)".to_string()
        }
        (SuppressionInventoryLevel::Line, _, false) => " (unknown kind, no effect)".to_string(),
        (SuppressionInventoryLevel::File, _, true) => " (file-wide)".to_string(),
        (SuppressionInventoryLevel::Range, Some(end), _) => format!(" (range to :{end})"),
        (SuppressionInventoryLevel::Range, None, _) => " (range marker, no effect)".to_string(),
        (SuppressionInventoryLevel::Line, _, true) => String::new(),
    }
}

/// JSON output for `fallow project suppressions`.
#[expect(
    clippy::expect_used,
    reason = "suppression inventory JSON output is built from serializable literals"
)]
fn print_suppressions_json(
    output: SuppressionInventoryOutput,
    json_style: crate::json_style::JsonStyle,
) {
    let value = serialize_suppression_inventory_json_output(
        output,
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    )
    .expect("JSON serialization should not fail");

    outln!(
        "{}",
        json_style
            .serialize_report(value)
            .expect("JSON serialization should not fail")
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_codes::exit_invalid_input;

    fn fixture_root() -> PathBuf {
        std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("../../tests/fixtures/suppression-reasons")
    }

    fn suppressions_opts(root: &Path, output: OutputFormat) -> SuppressionsOptions<'_> {
        SuppressionsOptions {
            root,
            output,
            json_style: crate::json_style::JsonStyle::Compact,
            quiet: true,
            run: crate::cli_production::DeadCodeRun::resolved(crate::cli_production::test_run(
                root,
                fallow_config::CommandKind::Suppressions,
                output,
            )),
            workspace: None,
            changed_workspaces: None,
            changed_since: None,
            file: &[],
            type_aware: None,
            type_aware_projects: &[],
            type_aware_require: None,
        }
    }

    #[test]
    fn run_suppressions_renders_human_and_json() {
        colored::control::set_override(false);
        let root = fixture_root();
        for output in [OutputFormat::Human, OutputFormat::Json] {
            assert_eq!(
                run_suppressions(&suppressions_opts(&root, output)),
                ExitCode::SUCCESS,
                "format {output:?} should render and exit 0"
            );
        }
    }

    #[test]
    fn run_suppressions_rejects_unsupported_format() {
        let root = fixture_root();
        for output in [
            OutputFormat::Sarif,
            OutputFormat::Markdown,
            OutputFormat::Badge,
        ] {
            assert_eq!(
                run_suppressions(&suppressions_opts(&root, output)),
                exit_invalid_input(),
                "format {output:?} should be rejected"
            );
        }
    }

    #[test]
    fn file_scope_retains_matching_paths_only() {
        let root = Path::new("/proj");

        let files = vec![PathBuf::from("src/a.ts")];
        let fixture = fixture_root();
        let opts = SuppressionsOptions {
            root,
            file: &files,
            ..suppressions_opts(&fixture, OutputFormat::Json)
        };

        let scope = suppression_scope(
            &opts,
            &fallow_config::FallowConfig::default().resolve(
                root.to_path_buf(),
                OutputFormat::Json,
                1,
                true,
                true,
                None,
            ),
        )
        .unwrap();
        let paths = scope.files.unwrap();
        assert_eq!(paths.len(), 1);
        assert!(paths.contains(Path::new("/proj/src/a.ts")));
    }

    #[test]
    fn kind_label_renders_blanket_for_none() {
        assert_eq!(kind_label(None), "blanket");
        assert_eq!(kind_label(Some("unused-export")), "unused-export");
    }

    #[test]
    fn format_non_core_unchecked_note_covers_duplication_mixed_and_other_kinds() {
        assert_eq!(format_non_core_unchecked_note(&[]), None);

        let duplication_only = format_non_core_unchecked_note(&["code-duplication"])
            .expect("duplication-only note should be emitted");
        assert!(duplication_only.contains("code-duplication"));
        assert!(duplication_only.contains("`fallow duplication`"));

        let mixed = format_non_core_unchecked_note(&["code-duplication", "unused-dependency"])
            .expect("mixed note should be emitted");
        assert!(mixed.contains("code-duplication, unused-dependency"));
        assert!(mixed.contains("`fallow duplication`"));

        let other_only = format_non_core_unchecked_note(&["complexity", "unused-dependency"])
            .expect("other-only note should be emitted");
        assert!(other_only.contains("complexity, unused-dependency"));
        assert!(!other_only.contains("`fallow duplication`"));
    }
}
