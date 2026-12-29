use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{OutputFormat, PackageManager};
pub use fallow_engine::fix_plan::confidence::FixScope;
use fallow_engine::fix_plan::{SkipReason, confidence::is_incomplete_analysis_skip};
use fallow_engine::programmatic::{
    self, FixApproval, FixMode, FixOutput, FixRequest, ProgrammaticError,
};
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
    let exit_code = match execute(opts, &mut fix_count) {
        Ok(code) | Err(code) => code,
    };
    (exit_code, fix_count)
}

/// Journal recovery operation requested on the command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalAction {
    /// Restore files from a pending fix journal (`--restore-journal`).
    Restore,
    /// Remove a pending fix journal without modifying files (`--discard-journal`).
    Discard,
}

/// Run `--restore-journal` or `--discard-journal`.
pub fn run_journal_action(
    action: JournalAction,
    root: &Path,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    quiet: bool,
    run: crate::cli_production::DeadCodeRun<'_>,
) -> ExitCode {
    let (_, config) = match crate::cli_production::dead_code_config(run) {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    match action {
        JournalAction::Restore => {
            run_restore_journal(&config.cache_dir, root, output, json_style, quiet)
        }
        JournalAction::Discard => {
            run_discard_journal(&config.cache_dir, root, output, json_style, quiet)
        }
    }
}

fn run_restore_journal(
    cache_dir: &Path,
    root: &Path,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    quiet: bool,
) -> ExitCode {
    let report = match programmatic::restore_pending_journal(cache_dir, root) {
        Ok(report) => report,
        Err(error) => {
            return crate::error::emit_programmatic_error(&error, output, json_style);
        }
    };
    let exit_code = if report.not_restored.is_empty() {
        ExitCode::SUCCESS
    } else {
        exit_invalid_input()
    };
    if matches!(output, OutputFormat::Json) {
        let payload = serde_json::json!({
            "action": "restore_journal",
            "restored": report.restored,
            "already_restored": report.already_restored,
            "not_restored": report.not_restored,
        });
        return emit_journal_json(payload, json_style, exit_code, "restore journal");
    }
    emit_restore_journal_human(&report, quiet);
    exit_code
}

fn emit_restore_journal_human(report: &programmatic::JournalRestoreReport, quiet: bool) {
    if !quiet {
        let restored_noun = file_noun(report.restored.len());
        errln!(
            "Restored {} {restored_noun} from the fix journal ({} already at pre-apply state).",
            report.restored.len(),
            report.already_restored.len()
        );
    }
    if !report.not_restored.is_empty() {
        let skipped_noun = file_noun(report.not_restored.len());
        errln!(
            "Left {} {skipped_noun} untouched because they changed externally or could not be verified:",
            report.not_restored.len()
        );
        for path in &report.not_restored {
            crate::report::sink::etextln!("  - {path}");
        }
        errln!("Review those files, then run `fallow fix --discard-journal` to clear the journal.");
    }
}

fn run_discard_journal(
    cache_dir: &Path,
    root: &Path,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
    quiet: bool,
) -> ExitCode {
    let report = match programmatic::discard_pending_journals(cache_dir, root) {
        Ok(report) => report,
        Err(error) => {
            return crate::error::emit_programmatic_error(&error, output, json_style);
        }
    };
    if matches!(output, OutputFormat::Json) {
        let payload = serde_json::json!({
            "action": "discard_journal",
            "discarded": report.discarded,
            "journal_count": report.journal_count,
        });
        return emit_journal_json(payload, json_style, ExitCode::SUCCESS, "discard journal");
    }
    if !quiet {
        if report.discarded {
            errln!("Discarded pending fix journal. Workspace files were not modified.");
        } else {
            errln!("No pending fix journal found.");
        }
    }
    ExitCode::SUCCESS
}

fn emit_journal_json(
    payload: serde_json::Value,
    json_style: crate::json_style::JsonStyle,
    exit_code: ExitCode,
    label: &str,
) -> ExitCode {
    match json_style.serialize_report(payload) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            exit_code
        }
        Err(error) => {
            errln!("Error: failed to serialize {label} output: {error}");
            exit_invalid_input()
        }
    }
}

const fn file_noun(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}

/// Check approval before a diff can consume stdin or a report can truncate a target.
pub fn validate_inputs(
    cli: &crate::Cli,
    args: &crate::cli_args::FixArgs,
) -> Result<(), ProgrammaticError> {
    if args.journal.action().is_some() {
        if args.yes {
            return Err(ProgrammaticError::new(
                "Cannot combine --yes or --force with --restore-journal or --discard-journal.",
                2,
            ));
        }
        if args.path.is_some() {
            return Err(ProgrammaticError::new(
                "Cannot pass a positional path with --restore-journal or --discard-journal.",
                2,
            ));
        }
        if cli.output_file.is_some() {
            return Err(ProgrammaticError::new(
                "Cannot use --output-file with --restore-journal or --discard-journal.",
                2,
            ));
        }
        if !matches!(
            cli.format,
            crate::cli_format::Format::Human | crate::cli_format::Format::Json
        ) {
            return Err(ProgrammaticError::new(
                "--restore-journal and --discard-journal only support human and json output formats.",
                2,
            ));
        }
        return Ok(());
    }
    let stdin_diff = cli.diff_stdin || cli.diff_file.as_deref() == Some(Path::new("-"));
    if args.plan.is_none()
        && (args.yes || (!args.dry_run && (stdin_diff || !std::io::stdin().is_terminal())))
    {
        let message = if args.dry_run {
            "Remove --yes or --force from the dry run. These flags require an approved plan."
        } else if args.yes {
            "The --yes and --force flags require --plan <FILE> or --plan -."
        } else {
            "Unattended fixes require --plan <FILE>."
        };
        return Err(ProgrammaticError::new(message, 2)
            .with_code("FALLOW_FIX_CONFIRMATION_REQUIRED")
            .with_help("Save `fallow fix --dry-run --format json > plan.json`, review the edits, then run `fallow fix --plan plan.json` with the same options."));
    }
    if stdin_diff && args.plan.as_deref() == Some(Path::new("-")) {
        return Err(ProgrammaticError::new(
            "Cannot use --plan - and a diff from standard input together. Use --diff-file <FILE> or --plan <FILE>.",
            2,
        ));
    }
    if !args.dry_run && cli.output_file.is_some() {
        return Err(ProgrammaticError::new(
            "Cannot use --output-file when applying fixes. Read the report from stdout so the output file cannot overwrite an input before approval.",
            2,
        ));
    }
    Ok(())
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
        &config.ignore_workspaces,
        opts.output,
    )?;
    if crate::requests::run_incomplete() {
        return Err(crate::error::emit_input_error(
            "Cannot limit fixes to the requested files. Fetch the base ref or correct the workspace baselines.",
            opts.output,
        ));
    }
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
    let mode = match (approved.as_ref(), opts.output) {
        (Some(approval), _) => FixMode::Apply(approval),
        (None, OutputFormat::Json) if opts.flags.contains(FixFlags::EMIT_OUTPUT) => {
            FixMode::PreviewForApproval
        }
        (None, _) => FixMode::Preview,
    };
    let request = FixRequest {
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
        stop: programmatic::FixStop::default(),
    };
    let result = if approved.is_none() && !opts.flags.contains(FixFlags::DRY_RUN) {
        programmatic::ensure_no_pending(&config.cache_dir, opts.root).map_err(|error| {
            crate::error::emit_programmatic_error(&error, opts.output, opts.json_style)
        })?;
        confirm_and_apply(request)
    } else {
        programmatic::fix::run(&request)
    }
    .map_err(|error| crate::error::emit_programmatic_error(&error, opts.output, opts.json_style))?;
    *fix_count = result.fixes.len();
    for message in &result.messages {
        crate::report::sink::etextln!("{message}");
    }
    if !opts.flags.contains(FixFlags::QUIET)
        && !matches!(opts.output, OutputFormat::Json)
        && let Some(recheck) = &result.recheck
    {
        errln!(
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

/// A terminal approves the same bound edits as a saved JSON preview. A change
/// during the prompt invalidates the plan before the first write.
fn confirm_and_apply(mut request: FixRequest<'_>) -> Result<FixOutput, ProgrammaticError> {
    let output = request.output;
    request.output = OutputFormat::Human;
    request.mode = FixMode::PreviewForApproval;
    let preview = programmatic::fix::run(&request)?;
    for message in &preview.messages {
        crate::report::sink::etextln!("{message}");
    }
    let Some(plan) = preview.plan else {
        return Err(ProgrammaticError::new(
            "Cannot confirm fixes without a preview.",
            2,
        ));
    };
    if preview.exit_code != 0 {
        return Err(ProgrammaticError::new(
            "Cannot apply an incomplete preview. Resolve the skipped edits or narrow the scope and try again.",
            2,
        ));
    }
    if !plan.files.is_empty() {
        errprint!("Apply the proposed fixes? [y/N] ");
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err()
            || !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
        {
            return Err(ProgrammaticError::new(
                "Fixes cancelled. No files were modified.",
                2,
            ));
        }
    }
    let approved = FixApproval::Preview {
        dry_run: true,
        fixes: preview.fixes,
        plan,
    };
    programmatic::fix::run(&FixRequest {
        mode: FixMode::Apply(&approved),
        output,
        ..request
    })
}

fn emit_fix_output(opts: &FixOptions<'_>, result: &FixOutput) -> Result<(), ExitCode> {
    let mut report = result.report();
    report.request_outcomes = crate::requests::request_outcomes();
    if matches!(
        opts.output,
        OutputFormat::Json | OutputFormat::GithubSummary
    ) {
        match report.into_envelope() {
            Ok(envelope) if matches!(opts.output, OutputFormat::GithubSummary) => {
                let _ = crate::report::github_summary::print_fix_summary(&envelope, opts.root);
            }
            Ok(mut envelope) => {
                if result.exit_code != 0 {
                    envelope["exit_code"] = fallow_output::exit_code::EXIT_INVALID_INPUT.into();
                }
                match opts.json_style.serialize_report(envelope) {
                    Ok(json) => crate::report::sink::stdoutln!("{json}"),
                    Err(e) => {
                        errln!("Error: failed to serialize fix output: {e}");
                        return Err(exit_invalid_input());
                    }
                }
            }
            Err(e) => {
                errln!("Error: failed to serialize fix output: {e}");
                return Err(exit_invalid_input());
            }
        }
    } else {
        let quiet = opts.flags.contains(FixFlags::QUIET);
        if result.has_findings || result.plan.is_some() || opts.plan.is_some() {
            emit_human_summary(&report, opts.root, &result.catalog, quiet);
        } else if !quiet {
            errln!("No findings to fix.");
        }
    }
    Ok(())
}

/// Emit the human fix summary, split by what `--quiet` may drop.
///
/// `--quiet` drops progress: the created-config notices, the `Fixed N finding(s)`
/// / `Dry run complete` line, and the post-fix lockfile reminder. It does
/// NOT drop what fallow refused to change. `Would remove` lines are gated on
/// format alone, so suppressing only the withheld half turned a quiet plan that
/// is partial into one that reads as complete.
fn emit_human_summary(
    input: &FixJsonOutput<'_>,
    root: &Path,
    catalog: &fallow_engine::fix_plan::catalog::CatalogFixSummary,
    quiet: bool,
) {
    if !quiet {
        emit_created_config_messages(input.fixes);
        emit_fix_count_line(input.dry_run, input.fixes, catalog.comment_lines_removed);
        if !input.dry_run {
            for reminder in lockfile_reminders(root, input.fixes, catalog.applied > 0) {
                errln!("{reminder}");
            }
        }
    }
    emit_residual_skip_warnings(input, catalog.skipped);
    print_blocking_diagnostics(input.fixes, input.incomplete_analysis_diagnostics);
}

/// The lines that tell the user to update the lockfiles after a fix, one for
/// each package manager of a changed manifest.
///
/// A frozen install, the default in CI, stops when the lockfile has a
/// dependency that no manifest declares. `npm ci` accepts such a lockfile, so
/// npm gets no reminder.
fn lockfile_reminders(
    root: &Path,
    fixes: &[serde_json::Value],
    catalog_changed: bool,
) -> Vec<String> {
    let mut managers: Vec<PackageManager> = Vec::new();
    for fix in fixes {
        if fix["type"] != "remove_dependency" || fix["applied"] != true {
            continue;
        }
        let Some(manifest) = fix["file"].as_str() else {
            continue;
        };
        let manifest = root.join(manifest);
        let dir = manifest.parent().unwrap_or(root);
        // Outside a Git repository, the nearest search reads only `dir`.
        let manager = PackageManager::detect_nearest(dir).or_else(|| {
            dir.ancestors()
                .take_while(|parent| parent.starts_with(root))
                .find_map(PackageManager::detect)
        });
        if let Some(manager) = manager
            && manager != PackageManager::Npm
            && !(catalog_changed && manager == PackageManager::Pnpm)
            && !managers.contains(&manager)
        {
            managers.push(manager);
        }
    }
    let catalog = catalog_changed.then(|| {
        "Catalog entries were removed from pnpm-workspace.yaml. Run `pnpm install` to refresh pnpm-lock.yaml.".to_owned()
    });
    catalog
        .into_iter()
        .chain(managers.into_iter().map(|manager| {
            format!(
                "Dependencies were removed from package.json. Run `{}` to update the lockfile.",
                manager.install_command()
            )
        }))
        .collect()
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
        crate::report::sink::etextln!(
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
        errln!("Dry run complete. No files were modified.");
        return;
    }
    let fixed_count = fallow_output::count_applied_fixes(fixes);
    if catalog_comment_lines_removed > 0 {
        let line_word = if catalog_comment_lines_removed == 1 {
            "line"
        } else {
            "lines"
        };
        errln!(
            "Fixed {fixed_count} finding(s) (+{catalog_comment_lines_removed} catalog comment {line_word})."
        );
    } else {
        errln!("Fixed {fixed_count} finding(s).");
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
            errln!("{line}");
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

fn residual_skip_warnings(input: &FixJsonOutput<'_>, catalog_skipped: usize) -> [SkipWarning; 11] {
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
            suffix: " that a partly read file, a package script or a pnpm patch may still need. Run with `--format json` for the reason of each entry.",
        },
        SkipWarning {
            count: input.skipped_low_confidence_members,
            prefix: "Kept ",
            singular: "unused enum or class member",
            plural: "unused enum or class members",
            suffix: " because Fallow could not check all consumers. Run with `--format json` for details.",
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
            singular: "unused export, enum member or dependency",
            plural: "unused exports, enum members or dependencies",
            suffix: " that a test, story, fixture or other file outside the production scope uses. Removing them would break that file. Change or remove the use first (run with --format json for each entry), then re-run `fallow fix --production`.",
        },
        SkipWarning {
            count: input.skipped_excluded_importers,
            prefix: "Kept ",
            singular: "export or member",
            plural: "exports or members",
            suffix: " because an excluded file imports the code. Run with `--format json` to see the importer.",
        },
        SkipWarning {
            count: input.skipped_kept_imports,
            prefix: "Kept ",
            singular: "unused export",
            plural: "unused exports",
            suffix: " that a file still imports without a read of the binding, where fix cannot remove that import. Remove the import, and each `export { }` entry that uses it, by hand (run with --format json for each entry), then re-run `fallow fix`.",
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
        if let Some(fix) = fixes.iter().find(|fix| {
            is_incomplete_analysis_skip(fix)
                && fallow_engine::fix_plan::confidence::fix_has_source_caveat(fix)
        }) {
            let help = fix["help"]
                .as_str()
                .unwrap_or_else(|| SkipReason::LowConfidenceIncompleteAnalysis.help());
            errln!("{}", fallow_types::display_text::display_text(help));
        } else if let Some(help) = fixes
            .iter()
            .find(|fix| {
                is_incomplete_analysis_skip(fix)
                    && fallow_engine::fix_plan::confidence::fix_has_peer_caveat(fix)
            })
            .and_then(|fix| fix.get("help").and_then(serde_json::Value::as_str))
        {
            errln!("{help}");
        }
        return;
    }
    errln!(
        "Fixes were held back because fallow did not fully analyze {}:",
        if blocking.len() == 1 {
            "this path"
        } else {
            "these paths"
        }
    );
    for entry in blocking.iter().take(HUMAN_LIST_CAP) {
        crate::report::sink::etextln!(
            "  - {} ({}): {}",
            display(&entry.diagnostic.path),
            entry.diagnostic.kind.id(),
            entry.action
        );
    }
    if blocking.len() > HUMAN_LIST_CAP {
        errln!(
            "  - and {} more (run with --format json for each one).",
            blocking.len() - HUMAN_LIST_CAP
        );
    }
    errln!("Then run `fallow fix --dry-run` and review the new preview.");
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod proptests;

#[cfg(test)]
mod lockfile_reminder_tests {
    use std::path::Path;

    use super::lockfile_reminders;

    fn removal(file: &str, applied: bool) -> serde_json::Value {
        serde_json::json!({ "type": "remove_dependency", "file": file, "applied": applied })
    }

    fn reminders(root: &Path, fixes: &[serde_json::Value], catalog_changed: bool) -> String {
        lockfile_reminders(root, fixes, catalog_changed).join("\n")
    }

    #[test]
    fn a_removed_dependency_gives_a_reminder_unless_npm_installs() {
        for (lockfile, command) in [
            ("pnpm-lock.yaml", "`pnpm install`"),
            ("yarn.lock", "`yarn install`"),
            ("bun.lock", "`bun install`"),
            ("package-lock.json", ""),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(dir.path().join(lockfile), "").expect("write lockfile");
            let applied = reminders(dir.path(), &[removal("package.json", true)], false);
            assert_eq!(applied.is_empty(), command.is_empty(), "{applied}");
            assert!(applied.contains(command), "{applied}");
            assert_eq!(
                reminders(dir.path(), &[removal("package.json", false)], false),
                ""
            );
        }
    }

    #[test]
    fn each_package_manager_of_a_changed_manifest_gives_one_line() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).expect("create .git");
        std::fs::write(root.join("pnpm-lock.yaml"), "").expect("write lockfile");
        for name in ["app", "tool"] {
            std::fs::create_dir(root.join(name)).expect("create package");
        }
        std::fs::write(root.join("tool/yarn.lock"), "").expect("write nested lockfile");
        let fixes = [
            removal("package.json", true),
            removal("app/package.json", true),
            removal("tool/package.json", true),
        ];
        let text = reminders(root, &fixes, false);
        assert_eq!(text.matches("`pnpm install`").count(), 1, "{text}");
        assert_eq!(text.matches("`yarn install`").count(), 1, "{text}");

        // The workspace package has no lockfile, and the root has no `.git`.
        std::fs::remove_dir(root.join(".git")).expect("remove .git");
        let text = reminders(root, &fixes[1..2], false);
        assert_eq!(text.matches("`pnpm install`").count(), 1, "{text}");

        let text = reminders(root, &fixes, true);
        assert!(text.contains("Catalog entries"), "{text}");
        assert_eq!(text.matches("`pnpm install`").count(), 1, "{text}");
        assert_eq!(text.matches("`yarn install`").count(), 1, "{text}");
    }
}
