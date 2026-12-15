use fallow_engine::programmatic::{DeadCodeRetention, SessionDeadCode, run_dead_code};
use rustc_hash::FxHashSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;
pub use fallow_engine::fix_plan::confidence::FixScope;
use fallow_engine::fix_plan::{
    self, ConfigHost, FixSelection, PlanRequest, SkipReason, SkippedFile,
    catalog::CatalogFixSummary, confidence::*,
};
use fallow_output::IncompleteAnalysisDiagnostic;
use fallow_types::output_dead_code::ReachabilityCaveat;
mod approval;
mod commit;
use crate::exit_codes::exit_invalid_input;
use approval::{AnalyzedProject, configured_run};
use commit::{CommitBatch, commit_fix_plan, strip_target_sidechannel};
pub use fallow_config::is_config_fixable;

fallow_types::flag_set! {
    /// Flags for [`FixOptions`].
    pub(crate) struct FixFlags {
        QUIET,
        EMIT_OUTPUT,
        DRY_RUN,
        YES,
        /// Refuse to create a new fallow config file when none exists. The
        /// duplicate-export config-add path is skipped with an explanatory
        /// entry; source-file fixes proceed normally. Honored by
        /// `fallow_engine::fix_plan::plan`.
        NO_CREATE_CONFIG,
        /// `--show-cascade`: also fix the export and member findings of unused
        /// files. By default `fix` skips them, as the report hides them.
        SHOW_CASCADE,
    }
}

#[derive(Clone)]
pub struct FixOptions<'a> {
    pub plan: Option<&'a Path>,
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: FixFlags,
    /// The resolved run of the command. `None` in a test or a benchmark hook,
    /// which loads the config without production mode.
    pub run: crate::cli_production::DeadCodeRun<'a>,
    pub type_aware: Option<bool>,
    pub type_aware_projects: &'a [PathBuf],
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    /// The positional path and the global scope flags. `fix` plans only the
    /// findings that `dead-code` reports with the same scope; the analysis
    /// itself still runs whole-project so fixability stays sound.
    pub scope: FixScope<'a>,
}

pub fn run_fix(opts: &FixOptions<'_>) -> ExitCode {
    run_fix_with_count(opts).0
}

pub fn run_fix_with_count(opts: &FixOptions<'_>) -> (ExitCode, usize) {
    let mut fix_count = 0;
    let exit_code = run_fix_impl(opts, &mut fix_count);
    (exit_code, fix_count)
}

fn run_fix_impl(opts: &FixOptions<'_>, fix_count: &mut usize) -> ExitCode {
    let unattended = !opts.flags.contains(FixFlags::DRY_RUN)
        && opts.plan.is_none()
        && !std::io::stdin().is_terminal();
    if unattended {
        let msg = if opts.flags.contains(FixFlags::YES) {
            "Unattended fixes require --plan <FILE>. The --yes and --force flags cannot approve edits."
        } else {
            "Unattended fixes require --plan <FILE>."
        };
        return crate::error::emit_programmatic_error(
            &fallow_output::ProgrammaticError::new(msg, 2)
                .with_code("FALLOW_FIX_CONFIRMATION_REQUIRED")
                .with_help(
                    "Save `fallow fix --dry-run --format json`, review the preview, then run `fallow fix --plan <FILE>` with the same options.",
                ),
            opts.output,
            crate::error::requested_json_style(),
        );
    }

    match execute(opts, fix_count) {
        Ok(code) | Err(code) => code,
    }
}

fn run_analyze(
    run: fallow_engine::resolved_run::Runnable<'_>,
    config: &fallow_config::ResolvedConfig,
    output: OutputFormat,
    quiet: bool,
) -> Result<AnalyzedProject, ExitCode> {
    let session = crate::cli_production::open_session(run, config)
        .map_err(|e| crate::error::emit_input_error(&format!("Analysis error: {e}"), output))?;
    let output_struct = run_dead_code(SessionDeadCode {
        session: &session,
        retention: DeadCodeRetention::Graph,
    })
    .map_err(|e| crate::error::emit_input_error(&format!("Analysis error: {e}"), output))?;
    let diagnostics = session.current_workspace_diagnostics();
    let file_hashes = output_struct.file_hashes;
    let (results, graph_facts) = approval::checked_results(
        output_struct.results,
        output_struct.graph.as_ref(),
        config,
        output,
        quiet,
    )?;
    Ok(AnalyzedProject {
        results,
        file_hashes,
        graph_facts,
        diagnostics,
        workspaces: session.workspaces().to_vec(),
    })
}

fn execute(opts: &FixOptions<'_>, fix_count: &mut usize) -> Result<ExitCode, ExitCode> {
    let approved = opts
        .plan
        .map(approval::read)
        .transpose()
        .map_err(|error| approval::error(opts, &error))?;
    let (run, config) = configured_run(opts, opts.run)?;
    let AnalyzedProject {
        mut results,
        file_hashes,
        graph_facts,
        diagnostics,
        workspaces,
    } = run_analyze(
        run,
        &config,
        opts.output,
        opts.flags.contains(FixFlags::QUIET),
    )?;
    approval::narrow_to_report(opts, &config, &workspaces, &mut results)?;
    let bound = opts.plan.is_some()
        || (opts.flags.contains(FixFlags::EMIT_OUTPUT)
            && opts.flags.contains(FixFlags::DRY_RUN)
            && matches!(opts.output, OutputFormat::Json));
    if results.total_findings() == 0 && !bound {
        return Ok(if opts.flags.contains(FixFlags::EMIT_OUTPUT) {
            emit_empty_fix_output(opts)
        } else {
            ExitCode::SUCCESS
        });
    }

    let config_target = (!results.duplicate_exports.is_empty()).then(|| {
        fallow_config::classify_config_fix_plan(
            opts.root,
            opts.config_path.as_ref(),
            opts.flags.contains(FixFlags::NO_CREATE_CONFIG),
        )
    });
    let config_file = match &config_target {
        Some(fallow_config::ConfigFixPlan::Edit { config_path }) => Some(config_path.clone()),
        _ => None,
    };
    let reader = commit::DiskReader::new(opts.root, config_file).map_err(|error| {
        crate::error::emit_input_error(&format!("Failed to resolve fix root: {error}"), opts.output)
    })?;
    let mut edits = fix_plan::plan(&PlanRequest {
        root: opts.root,
        results: &results,
        config: Some(&config),
        scope: None,
        captured_hashes: &file_hashes,
        reader: &reader,
        graph: &graph_facts,
        selection: FixSelection::Project(ConfigHost {
            seed: approval::config_seed,
            diff: approval::render_unified_diff,
        }),
        config_target: config_target.as_ref(),
        dry_run: opts.flags.contains(FixFlags::DRY_RUN) || opts.plan.is_some(),
        output: if opts.plan.is_some() {
            OutputFormat::Json
        } else {
            opts.output
        },
    });
    let had_write_error = edits.had_error;
    let catalog_totals = std::mem::take(&mut edits.catalog);
    let mut fixes = std::mem::take(&mut edits.records);
    for line in edits.previews.drain(..) {
        eprintln!("{line}");
    }
    let plan = reader.bind(edits);
    let ids = fallow_types::identity::dead_code_finding_ids(&mut results);
    let preview = if bound {
        Some(
            approval::build(opts, run, &config, ids.clone(), &plan)
                .map_err(|error| approval::error(opts, &error))?,
        )
    } else {
        None
    };

    let exit_code = finalize_fix_run(
        opts,
        plan,
        &mut fixes,
        had_write_error,
        &FinalizeContext {
            run,
            approved,
            ids: &ids,
            preview,
            catalog_totals: &catalog_totals,
            config: &config,
            diagnostics: &diagnostics,
        },
    );
    *fix_count = fixes.len();
    Ok(exit_code)
}

/// The run facts that [`finalize_fix_run`] reads besides the plan.
struct FinalizeContext<'a> {
    run: fallow_engine::resolved_run::Runnable<'a>,
    approved: Option<approval::Approval>,
    ids: &'a [String],
    preview: Option<fallow_output::FixEditPlan>,
    catalog_totals: &'a CatalogFixSummary,
    config: &'a fallow_config::ResolvedConfig,
    diagnostics: &'a [fallow_config::WorkspaceDiagnostic],
}

/// Commit the plan, emit output, and compute the exit code after every fixer ran.
fn finalize_fix_run(
    opts: &FixOptions<'_>,
    plan: CommitBatch,
    fixes: &mut Vec<serde_json::Value>,
    mut had_write_error: bool,
    context: &FinalizeContext<'_>,
) -> ExitCode {
    let catalog_totals = context.catalog_totals;
    let plan_skip_records = build_skipped_records(opts.root, &plan.skipped, opts.output);
    fixes.extend(plan_skip_records.iter().cloned());

    let has_recoverable_skip = plan
        .skipped
        .iter()
        .any(|skip| !skip.reason.is_intentional());

    let blocking = blocking_diagnostics(context.config, context.diagnostics, fixes);
    name_blocking_diagnostics_in_help(fixes, &blocking);

    if let (Some(approved), Some(current)) = (&context.approved, &context.preview) {
        if had_write_error || has_recoverable_skip || context.run.run().sources_changed() {
            return approval::error(opts, &"The analysis inputs changed or planning failed");
        }
        if let Err(error) = approval::validate(approved, current, fixes) {
            return approval::error(opts, &error);
        }
        // Planning collects config diagnostics in the JSON preview.
        if matches!(opts.output, OutputFormat::Human) {
            for fix in fixes
                .iter()
                .filter(|fix| fix["type"] == "add_ignore_exports" && fix["skipped"] == true)
            {
                if let Some(message) = fix["description"].as_str() {
                    eprintln!("{message}");
                }
            }
        }
    }
    let commit_outcome = commit_fix_plan(opts, plan, fixes);
    strip_target_sidechannel(fixes);
    let recheck = if commit_outcome.written.is_empty() {
        None
    } else {
        match approval::recheck(opts, context, fixes) {
            Ok(report) => Some(report),
            Err(code) => {
                eprintln!("Fixes were written, but the finding recheck failed.");
                return code;
            }
        }
    };
    let skip_counts = count_fix_skips(&plan_skip_records);
    if commit_outcome.had_failures() {
        had_write_error = true;
    }
    if has_recoverable_skip {
        had_write_error = true;
    }

    if opts.flags.contains(FixFlags::EMIT_OUTPUT)
        && let Err(code) = emit_fix_output(&FixOutputInput {
            had_write_error,
            output: opts.output,
            json_style: opts.json_style,
            quiet: opts.flags.contains(FixFlags::QUIET),
            dry_run: opts.flags.contains(FixFlags::DRY_RUN),
            fixes,
            plan: context
                .preview
                .as_ref()
                .filter(|_| opts.flags.contains(FixFlags::DRY_RUN)),
            recheck: recheck.as_ref(),
            catalog_applied: catalog_totals.applied,
            catalog_skipped: catalog_totals.skipped,
            catalog_comment_lines_removed: catalog_totals.comment_lines_removed,
            content_changed_count: skip_counts.content_changed,
            mixed_line_endings_count: skip_counts.mixed_line_endings,
            low_confidence_count: skip_counts.low_confidence,
            low_confidence_dependency_count: count_withheld_dependency_fixes(fixes),
            low_confidence_member_count: count_withheld_member_fixes(fixes),
            kept_re_export_count: count_withheld_export_fixes(fixes, SkipReason::KeptReExport),
            shared_declaration_count: count_withheld_export_fixes(
                fixes,
                SkipReason::SharedDeclarationInUse,
            ),
            test_importer_count: count_withheld_export_fixes(fixes, SkipReason::TestImporters),
            kept_import_count: count_withheld_export_fixes(fixes, SkipReason::KeptImport),
            incomplete_analysis_diagnostics: &blocking,
        })
    {
        return code;
    }

    if had_write_error {
        exit_invalid_input()
    } else {
        ExitCode::SUCCESS
    }
}

fn emit_empty_fix_output(opts: &FixOptions<'_>) -> ExitCode {
    if matches!(
        opts.output,
        OutputFormat::Json | OutputFormat::GithubSummary
    ) {
        let fixes = [];
        match fallow_output::serialize_fix_json_output(fallow_output::FixJsonOutputInput {
            dry_run: opts.flags.contains(FixFlags::DRY_RUN),
            fixes: &fixes,
            skipped_content_changed: 0,
            skipped_mixed_line_endings: 0,
            skipped_low_confidence_exports: 0,
            skipped_low_confidence_dependencies: 0,
            skipped_low_confidence_members: 0,
            skipped_kept_re_exports: 0,
            skipped_shared_declarations: 0,
            skipped_test_importers: 0,
            skipped_kept_imports: 0,
            incomplete_analysis_diagnostics: &[],
        }) {
            Ok(envelope) if matches!(opts.output, OutputFormat::GithubSummary) => {
                return crate::report::github_summary::print_fix_summary(&envelope);
            }
            Ok(envelope) => match opts.json_style.serialize(&envelope) {
                Ok(json) => crate::report::sink::stdoutln!("{json}"),
                Err(e) => {
                    eprintln!("Error: failed to serialize fix output: {e}");
                    return exit_invalid_input();
                }
            },
            Err(e) => {
                eprintln!("Error: failed to serialize fix output: {e}");
                return exit_invalid_input();
            }
        }
    } else if matches!(opts.output, OutputFormat::GithubAnnotations) {
        // The jq layer emits no annotations for `fix` (annotate.sh's `fix)`
        // case is empty); keep the annotation stream empty.
    } else if !opts.flags.contains(FixFlags::QUIET) {
        eprintln!("No findings to fix.");
    }
    ExitCode::SUCCESS
}

struct FixOutputInput<'a> {
    had_write_error: bool,
    plan: Option<&'a fallow_output::FixEditPlan>,
    recheck: Option<&'a fallow_output::FixRecheck>,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    quiet: bool,
    dry_run: bool,
    fixes: &'a [serde_json::Value],
    catalog_applied: usize,
    catalog_skipped: usize,
    catalog_comment_lines_removed: usize,
    content_changed_count: usize,
    mixed_line_endings_count: usize,
    low_confidence_count: usize,
    low_confidence_dependency_count: usize,
    low_confidence_member_count: usize,
    kept_re_export_count: usize,
    shared_declaration_count: usize,
    test_importer_count: usize,
    kept_import_count: usize,
    incomplete_analysis_diagnostics: &'a [fallow_output::IncompleteAnalysisDiagnostic],
}

fn emit_fix_output(input: &FixOutputInput<'_>) -> Result<(), ExitCode> {
    if matches!(
        input.output,
        OutputFormat::Json | OutputFormat::GithubSummary
    ) {
        let mut report = fallow_output::build_fix_json_output(fallow_output::FixJsonOutputInput {
            dry_run: input.dry_run,
            fixes: input.fixes,
            skipped_content_changed: input.content_changed_count,
            skipped_mixed_line_endings: input.mixed_line_endings_count,
            skipped_low_confidence_exports: input.low_confidence_count,
            skipped_low_confidence_dependencies: input.low_confidence_dependency_count,
            skipped_low_confidence_members: input.low_confidence_member_count,
            skipped_kept_re_exports: input.kept_re_export_count,
            skipped_shared_declarations: input.shared_declaration_count,
            skipped_test_importers: input.test_importer_count,
            skipped_kept_imports: input.kept_import_count,
            incomplete_analysis_diagnostics: input.incomplete_analysis_diagnostics,
        });
        report.plan = input.plan;
        report.recheck = input.recheck;
        match serde_json::to_value(report) {
            Ok(envelope) if matches!(input.output, OutputFormat::GithubSummary) => {
                let _ = crate::report::github_summary::print_fix_summary(&envelope);
            }
            Ok(mut envelope) => {
                if input.had_write_error {
                    envelope["exit_code"] = fallow_output::exit_code::EXIT_INVALID_INPUT.into();
                }
                match input.json_style.serialize(&envelope) {
                    Ok(json) => crate::report::sink::stdoutln!("{json}"),
                    Err(e) => {
                        eprintln!("Error: failed to serialize fix output: {e}");
                        return Err(exit_invalid_input());
                    }
                }
            }
            Err(e) => {
                eprintln!("Error: failed to serialize fix output: {e}");
                return Err(exit_invalid_input());
            }
        }
    } else if matches!(input.output, OutputFormat::GithubAnnotations) {
        // The jq layer emits no annotations for `fix` (annotate.sh's `fix)`
        // case is empty); keep the annotation stream empty.
    } else {
        emit_human_summary(input);
    }
    Ok(())
}

/// Build JSON entries for files the CommitBatch decided to skip during the
/// hash-precondition check. One entry per skipped file; the orchestrator
/// surfaces them in the same `fixes` array used for applied fixes so
/// downstream consumers (JSON renderer, human summary, jq scripts) see
/// the diagnostic in one stream.
///
/// The per-file stderr diagnostic is gated on format, never on `--quiet`: a
/// JSON consumer reads the same records off the returned vec, and a human
/// caller must see every mutation fallow refused even when it asked for quiet
/// output. The `Would remove` lines it sits beside are gated the same way.
fn build_skipped_records(
    root: &Path,
    skipped: &[SkippedFile],
    output: OutputFormat,
) -> Vec<serde_json::Value> {
    skipped
        .iter()
        .map(|skip| {
            let relative = skip.path.strip_prefix(root).unwrap_or(&skip.path);
            if !matches!(output, OutputFormat::Json) {
                eprintln!("{}", skip.reason.human_message(relative));
            }
            let mut record = serde_json::json!({
                "type": "skipped",
                "path": relative.to_string_lossy().replace('\\', "/"),
                "skipped": true,
                "skip_reason": skip.reason.as_wire_str(),
                "help": skip.reason.help(),
            });
            if !skip.caveats.is_empty() {
                let tokens: Vec<&str> = skip
                    .caveats
                    .iter()
                    .map(|caveat| ReachabilityCaveat::token(*caveat))
                    .collect();
                record["reachability_caveats"] = serde_json::json!(tokens);
            }
            record
        })
        .collect()
}

/// Emit the human fix summary, split by what `--quiet` may drop.
///
/// `--quiet` drops progress: the created-config notices, the `Fixed N finding(s)`
/// / `Dry run complete` line, and the post-fix `pnpm install` reminder. It does
/// NOT drop what fallow refused to change. `Would remove` lines are gated on
/// format alone, so suppressing only the withheld half turned a quiet plan that
/// is partial into one that reads as complete.
fn emit_human_summary(input: &FixOutputInput<'_>) {
    if !input.quiet {
        emit_created_config_messages(input.fixes);
        emit_fix_count_line(
            input.dry_run,
            input.fixes,
            input.catalog_comment_lines_removed,
        );
        if !input.dry_run && input.catalog_applied > 0 {
            eprintln!(
                "Catalog entries were removed from pnpm-workspace.yaml. Run `pnpm install` to refresh pnpm-lock.yaml.",
            );
        }
    }
    emit_residual_skip_warnings(input);
    print_blocking_diagnostics(input.fixes, input.incomplete_analysis_diagnostics);
}

fn emit_created_config_messages(fixes: &[serde_json::Value]) {
    for fix in fixes {
        if fix.get("type").and_then(serde_json::Value::as_str) != Some("add_ignore_exports")
            || fix.get("applied").and_then(serde_json::Value::as_bool) != Some(true)
        {
            continue;
        }
        let Some(target) = fix
            .get("created_files")
            .and_then(serde_json::Value::as_array)
            .and_then(|files| files.first())
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let entry_count = fix
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len);
        eprintln!(
            "Created {target} with {entry_count} ignoreExports rule(s). Check it in alongside the source edits."
        );
    }
}

/// Print the leading dry-run notice or `Fixed N finding(s)` count line.
fn emit_fix_count_line(
    dry_run: bool,
    fixes: &[serde_json::Value],
    catalog_comment_lines_removed: usize,
) {
    if dry_run {
        eprintln!("Dry run complete. No files were modified.");
        return;
    }
    let fixed_count = fallow_output::count_applied_fixes(fixes);
    if catalog_comment_lines_removed > 0 {
        let line_word = if catalog_comment_lines_removed == 1 {
            "line"
        } else {
            "lines"
        };
        eprintln!(
            "Fixed {fixed_count} finding(s) (+{catalog_comment_lines_removed} catalog comment {line_word})."
        );
    } else {
        eprintln!("Fixed {fixed_count} finding(s).");
    }
}

/// Print the trailing skipped-entry warning lines (catalog guards, hash
/// mismatch, mixed line endings, low-confidence exports).
///
/// Every line here names a mutation fallow declined to make, so none of them
/// honour `--quiet`. See [`emit_human_summary`].
fn emit_residual_skip_warnings(input: &FixOutputInput<'_>) {
    for warning in residual_skip_warnings(input) {
        if let Some(line) = warning.render() {
            eprintln!("{line}");
        }
    }
}

/// One residual skip line: `{prefix}{count} {noun}{suffix}`, printed only
/// when `count` is above zero.
struct SkipWarning {
    count: usize,
    prefix: &'static str,
    singular: &'static str,
    plural: &'static str,
    suffix: &'static str,
}

impl SkipWarning {
    fn render(&self) -> Option<String> {
        if self.count == 0 {
            return None;
        }
        let noun = if self.count == 1 {
            self.singular
        } else {
            self.plural
        };
        Some(format!(
            "{}{} {noun}{}",
            self.prefix, self.count, self.suffix
        ))
    }
}

fn residual_skip_warnings(input: &FixOutputInput<'_>) -> [SkipWarning; 10] {
    [
        SkipWarning {
            count: input.catalog_skipped,
            prefix: "Skipped ",
            singular: "catalog entry",
            plural: "catalog entries",
            suffix: " with hardcoded consumers or other guards (run with --format json for details).",
        },
        SkipWarning {
            count: input.content_changed_count,
            prefix: "Skipped ",
            singular: "file",
            plural: "files",
            suffix: " that changed since `fallow dead-code` ran. Re-run `fallow fix` to refresh the analysis.",
        },
        SkipWarning {
            count: input.mixed_line_endings_count,
            prefix: "Skipped ",
            singular: "file",
            plural: "files",
            suffix: " with mixed CRLF/LF line endings or a bare CR line ending. Normalize each file (`dos2unix <path>` or `git config core.autocrlf input` + re-checkout) before re-running.",
        },
        SkipWarning {
            count: input.low_confidence_count,
            prefix: "Kept unused exports in ",
            singular: "file",
            plural: "files",
            suffix: " where consumers may be invisible to fallow (test, mock, and fixture directories, files with unresolved imports, or files whose verdict rests on a source the run did not fully analyze). Still listed by `fallow dead-code`; remove by hand if you have confirmed they are unused.",
        },
        SkipWarning {
            count: input.low_confidence_dependency_count,
            prefix: "Kept ",
            singular: "declared package",
            plural: "declared packages",
            suffix: " whose only import may sit in a file this run did not fully read. Resolve the paths listed below, then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.low_confidence_member_count,
            prefix: "Kept ",
            singular: "unused enum member",
            plural: "unused enum members",
            suffix: " whose only reference may sit in a file this run did not fully analyze. Resolve the paths listed below, then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.kept_re_export_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a kept re-export still names. Removing them would break that re-export. Remove the re-export first (run with --format json for each entry), then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.shared_declaration_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " whose `export` keyword also exports a name that is in use, as in `export const { a, b } = x;`. Move each unused name to a declaration without `export` by hand (run with --format json for each entry).",
        },
        SkipWarning {
            count: input.test_importer_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a test, story, fixture or other file outside the production scope imports. Removing them would break that import. Change or remove the import first (run with --format json for each entry), then re-run `fallow fix --production`.",
        },
        SkipWarning {
            count: input.kept_import_count,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a file still imports without a read of the binding, where fix cannot remove that import. Remove the import by hand (run with --format json for each entry), then re-run `fallow fix`.",
        },
    ]
}

/// Lines of the human list before the rest collapses into one count line.
const HUMAN_LIST_CAP: usize = 10;

/// Print the blocking diagnostics with their actions on stderr. This names a
/// fix that fallow refused to make, so `--quiet` does not drop it.
fn print_blocking_diagnostics(
    fixes: &[serde_json::Value],
    blocking: &[IncompleteAnalysisDiagnostic],
) {
    if blocking.is_empty() {
        if fixes.iter().any(is_incomplete_analysis_skip) {
            eprintln!("{}", SkipReason::LowConfidenceIncompleteAnalysis.help());
        }
        return;
    }
    eprintln!(
        "Fixes were held back because fallow did not fully analyze {}:",
        if blocking.len() == 1 {
            "this path"
        } else {
            "these paths"
        }
    );
    for entry in blocking.iter().take(HUMAN_LIST_CAP) {
        eprintln!(
            "  - {} ({}): {}",
            display(&entry.diagnostic.path),
            entry.diagnostic.kind.id(),
            entry.action
        );
    }
    if blocking.len() > HUMAN_LIST_CAP {
        eprintln!(
            "  - and {} more (run with --format json for each one).",
            blocking.len() - HUMAN_LIST_CAP
        );
    }
    eprintln!("Then run `fallow fix --dry-run` and review the new preview.");
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
