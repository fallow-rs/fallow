//! `fallow suppressions` subcommand: read-only suppression inventory.
//!
//! Lists every `fallow-ignore-next-line` / `fallow-ignore-file` marker present
//! in analyzed files, grouped per file with line, kind, level, and reason,
//! plus project totals and a stale cross-reference. A governance surface, not
//! a detector: exits 0 on normal inventory output, and exits 2 on invalid
//! input or when `--type-aware-require complete` fails.

use fallow_engine::programmatic::{SessionDeadCode, run_dead_code};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use fallow_config::{OutputFormat, ResolvedConfig, Severity};
use fallow_output::{
    SuppressionInventoryFile, SuppressionInventoryLevel, SuppressionInventoryOutput,
    SuppressionInventoryOutputInput, build_suppression_inventory_output,
    serialize_suppression_inventory_json_output,
};
use fallow_types::results::{ActiveSuppression, AnalysisResults};

use crate::error::emit_input_error;

/// Options for the `fallow suppressions` subcommand.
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

/// Dispatch `fallow suppressions` from the parsed CLI context.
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

/// Run the `fallow suppressions` subcommand. Read-only inventory: exits 0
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
    // The dead-code execute path is what populates `active_suppressions` and
    // `stale_suppressions`; presence capture is uniform across all suppression
    // kinds (complexity and code-duplication markers included).
    let mut results = match run_dead_code(SessionDeadCode::findings(&session)) {
        Ok(artifacts) => artifacts.results,
        Err(err) => return emit_input_error(&format!("Analysis error: {err}"), opts.output),
    };

    let mut active = std::mem::take(&mut results.active_suppressions);
    if let Err(code) =
        apply_suppression_scopes(&mut active, opts, &session.config().workspace_patterns)
    {
        return code;
    }
    let stale_unchecked_kinds =
        match refine_suppressed_staleness(&mut config, &mut results, &active, opts) {
            Ok(kinds) => kinds,
            Err(code) => return code,
        };
    crate::requests::measure_changed_since_scope(session.files());
    crate::run_facts::observe(|facts| facts.note_result_count(active.len()));

    let output = build_suppression_inventory_output(SuppressionInventoryOutputInput {
        active: &active,
        // The stale join keys on the scoped active set, so the raw run-level
        // findings are safe to pass unscoped.
        stale: &results.stale_suppressions,
        root: &session.config().root,
        // The `changed-since` channel only: `init_cli_diff_filter` runs before
        // dispatch for every command, so the broader reader would publish an
        // applied `diff-filter` this command never consulted.
        request_outcomes: crate::requests::changed_since_request_outcomes(),
        stale_unchecked_kinds,
    });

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
            "fallow suppressions supports --format human or json only.",
            output,
        ))
    }
}

fn load_suppressions_config<'a>(
    opts: &SuppressionsOptions<'a>,
) -> Result<(fallow_engine::resolved_run::Runnable<'a>, ResolvedConfig), ExitCode> {
    crate::cli_production::dead_code_config(opts.run)
}

/// Refine scoped suppressed refinable candidates via the type-aware companion
/// when `typeAware.enabled` is active, returning any candidate kinds whose
/// type-aware staleness could not be verified (degradation, capacity, or
/// unresolved project/symbol).
///
/// When `typeAware.require` is `complete` and any suppressed group remains
/// unchecked after refinement, emits a completeness error and returns exit
/// code 2.
fn refine_suppressed_staleness(
    config: &mut ResolvedConfig,
    results: &mut AnalysisResults,
    active: &[ActiveSuppression],
    opts: &SuppressionsOptions<'_>,
) -> Result<Vec<String>, ExitCode> {
    if !config.type_aware.enabled || results.suppressed_semantic_groups.is_empty() {
        return Ok(Vec::new());
    }
    let scoped_markers: rustc_hash::FxHashSet<(&Path, u32)> = active
        .iter()
        .map(|s| (s.path.as_path(), s.comment_line))
        .collect();
    results.suppressed_semantic_groups.retain(|group| {
        scoped_markers.contains(&(group.stale_entry.path.as_path(), group.stale_entry.line))
            && config
                .resolve_rules_for_path(&group.stale_entry.path)
                .stale_suppressions
                != Severity::Off
    });
    if results.suppressed_semantic_groups.is_empty() {
        return Ok(Vec::new());
    }
    // `fallow suppressions` reports only the suppression inventory, so drop
    // unsuppressed candidates before refinement to dedicate the full query
    // budget to scoped suppressed markers.
    results.unused_class_members.clear();
    results.unused_exports.clear();
    results.unused_types.clear();
    results.test_only_exports.clear();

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

    let mut unchecked: Vec<String> = results
        .suppressed_semantic_groups
        .iter()
        .flat_map(|group| {
            group
                .candidates
                .iter()
                .map(|c| c.finding_kind_kebab().to_owned())
        })
        .collect();
    unchecked.sort_unstable();
    unchecked.dedup();
    if config.type_aware.require == fallow_config::TypeAwareRequire::Complete
        && !unchecked.is_empty()
    {
        return Err(crate::error::emit_input_error_with_style(
            &format!(
                "Type-aware completeness failed: Fallow could not verify type-aware staleness for: {}. Pass --type-aware-require best-effort to report unchecked kinds instead.",
                unchecked.join(", ")
            ),
            opts.output,
            opts.json_style,
        ));
    }
    Ok(unchecked)
}

/// Apply `--changed-since`, `--workspace` / `--changed-workspaces`, and
/// `--file` scoping to the active suppression set, mirroring `fallow flags`.
fn apply_suppression_scopes(
    active: &mut Vec<ActiveSuppression>,
    opts: &SuppressionsOptions<'_>,
    workspace_patterns: &[String],
) -> Result<(), ExitCode> {
    // The recording resolver, for the same reason `fallow flags` uses it: an
    // unresolvable ref widens this inventory to the whole project, and only the
    // envelope survives `--quiet` (issue #2734).
    if let Some(git_ref) = opts.changed_since
        && let Some(changed) = crate::requests::resolve_changed_since(opts.root, git_ref)
    {
        active.retain(|s| changed.contains(&s.path));
    }

    let ws_scope = crate::check::resolve_workspace_scope(
        opts.root,
        opts.workspace,
        opts.changed_workspaces,
        workspace_patterns,
        opts.output,
    )?;
    if let Some(ref ws_roots) = ws_scope {
        active.retain(|s| ws_roots.contains(&s.path));
    }

    apply_file_scope(active, opts);
    Ok(())
}

/// Retain only suppressions in the `--file` selection. Relative paths resolve
/// against the project root; a missing file warns but never errors.
fn apply_file_scope(active: &mut Vec<ActiveSuppression>, opts: &SuppressionsOptions<'_>) {
    if opts.file.is_empty() {
        return;
    }

    let resolved_files = crate::path_util::resolve_file_inputs(opts.root, opts.file, opts.quiet);
    let file_set: rustc_hash::FxHashSet<PathBuf> = resolved_files.into_iter().collect();
    active.retain(|s| file_set.contains(&s.path));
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
            println!("  {}", file_name.bold());
        } else {
            println!(
                "  {}{}{}",
                parent_str.dimmed(),
                "/".dimmed(),
                file_name.bold()
            );
        }
    } else {
        println!("  {}", display.bold());
    }
}

/// Human-readable output for `fallow suppressions`.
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
    println!("{} {}", "\u{25cf}".cyan(), label.cyan().bold());
    for file in &output.files {
        print_suppression_file(file);
    }

    println!();
    println!("{} {}", "\u{25cf}".cyan(), "Totals by kind".cyan().bold());
    for row in &output.summary.by_kind {
        println!("  {}: {}", kind_label(row.kind.as_deref()), row.count);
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
                fallow_types::suppress::Rule::parse(kind)
                    .is_some_and(fallow_types::suppress::Rule::is_non_core_stale_kind)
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
        println!(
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
    match (entry.level, entry.end_line) {
        (SuppressionInventoryLevel::File, _) => " (file-wide)".to_string(),
        (SuppressionInventoryLevel::Range, Some(end)) => format!(" (range to :{end})"),
        (SuppressionInventoryLevel::Range, None) => " (range marker, no effect)".to_string(),
        (SuppressionInventoryLevel::Line, _) => String::new(),
    }
}

/// JSON output for `fallow suppressions`.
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

    println!(
        "{}",
        json_style
            .serialize(&value)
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
        let mut active = vec![supp("/proj/src/a.ts"), supp("/proj/src/b.ts")];
        let files = vec![PathBuf::from("src/a.ts")];
        let fixture = fixture_root();
        let opts = SuppressionsOptions {
            root,
            file: &files,
            ..suppressions_opts(&fixture, OutputFormat::Json)
        };

        apply_file_scope(&mut active, &opts);

        assert_eq!(active.len(), 1);
        assert!(active[0].path.ends_with("src/a.ts"));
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

    fn supp(path: &str) -> ActiveSuppression {
        ActiveSuppression {
            path: PathBuf::from(path),
            kind: Some("unused-export".to_owned()),
            is_file_level: false,
            reason: None,
            comment_line: 1,
            range_end_line: None,
            range_problem: None,
        }
    }
}
