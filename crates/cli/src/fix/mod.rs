use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;
pub use fallow_engine::fix_plan::confidence::FixScope;
use fallow_engine::fix_plan::{SkipReason, confidence::is_incomplete_analysis_skip};
use fallow_engine::programmatic::{self, FixMode, FixOutput, FixRequest, ProgrammaticError};
use fallow_output::{FixJsonOutput, IncompleteAnalysisDiagnostic};
mod approval;
use crate::exit_codes::exit_invalid_input;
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

fn execute(opts: &FixOptions<'_>, fix_count: &mut usize) -> Result<ExitCode, ExitCode> {
    let approved = opts
        .plan
        .map(approval::read)
        .transpose()
        .map_err(|error| approval::error(opts, &error))?;
    let (run, config) = approval::configured_run(opts, opts.run)?;

    let workspace = crate::check::filtering::resolve_workspace_scope(
        opts.root,
        opts.scope.workspace,
        opts.scope.changed_workspaces,
        &config.workspace_patterns,
        opts.output,
    )?;
    if crate::requests::comparison_failed() {
        return Err(crate::error::emit_input_error(
            "Cannot limit fixes to the requested files. Fetch the base ref or correct the workspace baselines.",
            opts.output,
        ));
    }
    let mode = if let Some(approval) = &approved {
        FixMode::Apply(approval)
    } else if opts.flags.contains(FixFlags::DRY_RUN) {
        FixMode::Preview
    } else {
        FixMode::Interactive
    };
    let reload = || {
        let refreshed = opts
            .run
            .reload()
            .map_err(|_| ProgrammaticError::new("Cannot reload the edited config.", 2))?;
        let (_, config) = approval::configured_run(
            opts,
            crate::cli_production::DeadCodeRun::resolved(&refreshed),
        )
        .map_err(|_| ProgrammaticError::new("Cannot resolve the edited config.", 2))?;
        Ok((refreshed, config))
    };
    let result = programmatic::fix::run(&FixRequest {
        run,
        config: &config,
        config_path: opts.config_path.as_ref(),
        mode,
        output: opts.output,
        scope: &opts.scope,
        workspace,
        diff: crate::report::ci::diff_filter::shared_diff_index()
            .zip(crate::report::ci::diff_filter::shared_diff_raw()),
        changed_since: crate::requests::resolve_changed_since,
        report_baselines: crate::requests::warn_if_package_baselines_stood_down,
        baselines: crate::requests::package_baseline_cache(),
        no_create_config: opts.flags.contains(FixFlags::NO_CREATE_CONFIG),
        seed: approval::config_seed,
        refine: approval::refine,
        reload: &reload,
    })
    .map_err(|error| crate::error::emit_programmatic_error(&error, opts.output, opts.json_style))?;
    *fix_count = result.fixes.len();
    for message in &result.messages {
        eprintln!("{message}");
    }
    if !opts.flags.contains(FixFlags::QUIET)
        && !matches!(opts.output, OutputFormat::Json)
        && let Some(recheck) = &result.recheck
    {
        eprintln!(
            "Recheck: {} absent, {} hidden, {} still reported.",
            recheck.absent.len(),
            recheck.hidden.len(),
            recheck.remaining.len()
        );
    }
    if opts.flags.contains(FixFlags::EMIT_OUTPUT) {
        emit_fix_output(opts, &result)?;
    }
    Ok(ExitCode::from(result.exit_code))
}

fn emit_fix_output(opts: &FixOptions<'_>, result: &FixOutput) -> Result<(), ExitCode> {
    let report = result.report();
    if matches!(
        opts.output,
        OutputFormat::Json | OutputFormat::GithubSummary
    ) {
        match report.into_envelope() {
            Ok(envelope) if matches!(opts.output, OutputFormat::GithubSummary) => {
                let _ = crate::report::github_summary::print_fix_summary(&envelope);
            }
            Ok(mut envelope) => {
                if result.exit_code != 0 {
                    envelope["exit_code"] = fallow_output::exit_code::EXIT_INVALID_INPUT.into();
                }
                match opts.json_style.serialize(&envelope) {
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
    } else if matches!(opts.output, OutputFormat::GithubAnnotations) {
        // A fix plan has no annotations.
    } else {
        let quiet = opts.flags.contains(FixFlags::QUIET);
        if result.has_findings || result.plan.is_some() || opts.plan.is_some() {
            emit_human_summary(&report, &result.catalog, quiet);
        } else if !quiet {
            eprintln!("No findings to fix.");
        }
    }
    Ok(())
}

/// Emit the human fix summary, split by what `--quiet` may drop.
///
/// `--quiet` drops progress: the created-config notices, the `Fixed N finding(s)`
/// / `Dry run complete` line, and the post-fix `pnpm install` reminder. It does
/// NOT drop what fallow refused to change. `Would remove` lines are gated on
/// format alone, so suppressing only the withheld half turned a quiet plan that
/// is partial into one that reads as complete.
fn emit_human_summary(
    input: &FixJsonOutput<'_>,
    catalog: &fallow_engine::fix_plan::catalog::CatalogFixSummary,
    quiet: bool,
) {
    if !quiet {
        emit_created_config_messages(input.fixes);
        emit_fix_count_line(input.dry_run, input.fixes, catalog.comment_lines_removed);
        if !input.dry_run && catalog.applied > 0 {
            eprintln!(
                "Catalog entries were removed from pnpm-workspace.yaml. Run `pnpm install` to refresh pnpm-lock.yaml.",
            );
        }
    }
    emit_residual_skip_warnings(input, catalog.skipped);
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
fn emit_residual_skip_warnings(input: &FixJsonOutput<'_>, catalog_skipped: usize) {
    for warning in residual_skip_warnings(input, catalog_skipped) {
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

fn residual_skip_warnings(input: &FixJsonOutput<'_>, catalog_skipped: usize) -> [SkipWarning; 10] {
    [
        SkipWarning {
            count: catalog_skipped,
            prefix: "Skipped ",
            singular: "catalog entry",
            plural: "catalog entries",
            suffix: " with hardcoded consumers or other guards (run with --format json for details).",
        },
        SkipWarning {
            count: input.skipped_content_changed,
            prefix: "Skipped ",
            singular: "file",
            plural: "files",
            suffix: " that changed since `fallow dead-code` ran. Re-run `fallow fix` to refresh the analysis.",
        },
        SkipWarning {
            count: input.skipped_mixed_line_endings,
            prefix: "Skipped ",
            singular: "file",
            plural: "files",
            suffix: " with mixed CRLF/LF line endings or a bare CR line ending. Normalize each file (`dos2unix <path>` or `git config core.autocrlf input` + re-checkout) before re-running.",
        },
        SkipWarning {
            count: input.skipped_low_confidence_exports,
            prefix: "Kept unused exports in ",
            singular: "file",
            plural: "files",
            suffix: " where consumers may be invisible to fallow (test, mock, and fixture directories, files with unresolved imports, or files whose verdict rests on a source the run did not fully analyze). Still listed by `fallow dead-code`; remove by hand if you have confirmed they are unused.",
        },
        SkipWarning {
            count: input.skipped_low_confidence_dependencies,
            prefix: "Kept ",
            singular: "declared package",
            plural: "declared packages",
            suffix: " whose only import may sit in a file this run did not fully read. Resolve the paths listed below, then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.skipped_low_confidence_members,
            prefix: "Kept ",
            singular: "unused enum member",
            plural: "unused enum members",
            suffix: " whose only reference may sit in a file this run did not fully analyze. Resolve the paths listed below, then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.skipped_kept_re_exports,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a kept re-export still names. Removing them would break that re-export. Remove the re-export first (run with --format json for each entry), then re-run `fallow fix`.",
        },
        SkipWarning {
            count: input.skipped_shared_declarations,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " whose `export` keyword also exports a name that is in use, as in `export const { a, b } = x;`. Move each unused name to a declaration without `export` by hand (run with --format json for each entry).",
        },
        SkipWarning {
            count: input.skipped_test_importers,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a test, story, fixture or other file outside the production scope imports. Removing them would break that import. Change or remove the import first (run with --format json for each entry), then re-run `fallow fix --production`.",
        },
        SkipWarning {
            count: input.skipped_kept_imports,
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
