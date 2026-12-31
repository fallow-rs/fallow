//! CLI adapter for `fallow mutation`.
//!
//! `fallow mutation --plan` and `fallow mutation inspect` run no project code.
//! `fallow mutation` without `--plan` runs the project tests against each
//! planned mutant. Only this explicit command starts a run; project config
//! cannot start one, and the side-effect override is a flag only.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[path = "mutation_options.rs"]
mod options;
pub use options::*;

use fallow_config::OutputFormat;
use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::mutation::run_exit_code;
use fallow_mutation_runner::mutation::complete_file_digests;
use fallow_mutation_runner::mutation::{
    MAX_VERDICT_INPUT_BYTES, Operator, baseline_blocked_run_error, gate_measurements,
    unreliable_gate_error,
};
use fallow_mutation_runner::{
    MutationReportOptions, MutationRunOptions, MutationRunScope, WitnessValues,
    apply_mutation_verdicts, inspect_mutation, list_mutation_tasks, plan_mutation,
    validate_mutation_verdicts,
};
use fallow_output::ProgrammaticError;
use fallow_output::{
    MutantStatus, MutationPlanOutput, MutationReport, serialize_mutation_inspect_json_output,
    serialize_mutation_json_output, serialize_mutation_plan_json_output,
    serialize_mutation_tasks_json_output,
};
use fallow_type_aware::{run_mutation, run_mutation_with_progress};

use crate::json_style::JsonStyle;
use crate::mutation_human::{
    CodeExcerpt, CodeLookup, RunReportOptions, render_inspect, render_plan, render_run,
};
use crate::mutation_progress::MutationProgressReporter;

/// The operators of the `--operators` flag. `None` when the flag is not
/// set: the API plan then applies the `mutation.operators` config key, so the
/// CLI and MCP share one rule.
fn parse_operators(names: &[String]) -> Result<Option<Vec<Operator>>, ProgrammaticError> {
    if names.is_empty() {
        return Ok(None);
    }
    names
        .iter()
        .map(|name| {
            Operator::from_name(name.trim()).ok_or_else(|| {
                let valid: Vec<&str> = Operator::ALL.iter().map(|op| op.as_str()).collect();
                input_error(
                    format!(
                        "unknown mutation operator `{name}`; valid operators: {}",
                        valid.join(", ")
                    ),
                    "mutation.operators",
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn path_argument(path: &Path) -> String {
    crate::similar_code_cli::render_cli_argument(&path.to_string_lossy())
}

/// The global flags that `fallow mutation inspect` needs to find the saved
/// report of this run: the root and the config, because the config can move
/// the cache directory. Each flag starts with a space.
pub fn inspect_flags(input: &MutationCliInput<'_>) -> String {
    let mut flags = String::new();
    if let Some(root) = input.root_flag {
        flags.push_str(" --root ");
        flags.push_str(&path_argument(root));
    }
    if let Some(config) = input.config_path {
        flags.push_str(" --config ");
        flags.push_str(&path_argument(config));
    }
    flags
}

/// The entries of `--mutants`, or none without the flag.
fn authored_mutants(
    input: &MutationCliInput<'_>,
) -> Result<Vec<fallow_mutation_runner::AuthoredMutantSpec>, ProgrammaticError> {
    input.args.authored_mutants.as_deref().map_or_else(
        || Ok(Vec::new()),
        crate::mutation_authored_saved::read_authored_document,
    )
}

fn read_verdicts(path: &Path) -> Result<Vec<u8>, ProgrammaticError> {
    let error = |message: String| {
        ProgrammaticError::new(message, INPUT_EXIT_CODE)
            .with_code("FALLOW_MUTATION_VERDICTS_INVALID")
            .with_context("mutation.verdicts")
    };
    let file = std::fs::File::open(path)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_VERDICT_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    if bytes.len() > MAX_VERDICT_INPUT_BYTES {
        return Err(error(
            "the mutation verdict document is larger than 16 MiB".to_owned(),
        ));
    }
    Ok(bytes)
}

/// The reproduced code of each survived and unreached mutant whose file
/// still has the digest of the run.
fn code_lookup(report: &MutationReport, root: &Path) -> CodeLookup {
    let mut lookup = CodeLookup::default();
    if report.id_epoch != fallow_mutation::IdEpoch::CURRENT.0 {
        return lookup;
    }
    let mut sources: rustc_hash::FxHashMap<&str, Option<String>> = rustc_hash::FxHashMap::default();
    for mutant in report.mutants.iter().filter(|mutant| {
        matches!(
            mutant.status,
            MutantStatus::Survived | MutantStatus::NoCoverage
        )
    }) {
        let file = mutant.location.file.as_str();
        let source = sources.entry(file).or_insert_with(|| {
            let expected = report.files.iter().find(|entry| entry.path == file)?;
            let bytes = crate::mutation_inspect::read_report_source(root, Path::new(file))?;
            (crate::mutation_inspect::sha256_hex(&bytes) == expected.source_sha256)
                .then(|| String::from_utf8(bytes).ok())
                .flatten()
        });
        let Some(source) = source.as_deref() else {
            continue;
        };
        if let Some(code) = crate::mutation_inspect::reproduce(
            source,
            file,
            &mutant.location.mutant_id,
            mutant.location.span,
            &mutant.location.operator,
        ) {
            let (before, after) =
                crate::mutation_inspect::line_context(source, mutant.location.span);
            lookup.insert(
                mutant.location.mutant_id.clone(),
                CodeExcerpt {
                    before: before.to_owned(),
                    original: code.original,
                    replacement: code.replacement,
                    after: after.to_owned(),
                },
            );
        }
    }
    lookup
}

pub fn run(input: &MutationCliInput<'_>) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    if let Some(MutationSubcommand::Tasks {
        report,
        authored_mutants,
    }) = &input.subcommand
    {
        return run_tasks(input, report.as_deref(), authored_mutants.as_deref());
    }
    if let Some(MutationSubcommand::Export {
        report,
        export_format,
    }) = &input.subcommand
    {
        return run_export(input, report.as_deref(), *export_format);
    }
    if let Err(message) = check_output_format(input) {
        return crate::error::emit_input_error_with_style(message, output, style);
    }
    if input.args.plan
        && let Some(
            MutationSubcommand::Claims { .. }
            | MutationSubcommand::Laws { .. }
            | MutationSubcommand::VerifyTests,
        ) = &input.subcommand
    {
        return crate::error::emit_input_error_with_style(
            "--plan runs no project code, and `fallow mutation claims`, `laws` and `verify-tests` run project code; leave out --plan",
            output,
            style,
        );
    }
    if let Some(MutationSubcommand::Claims { claims }) = &input.subcommand {
        return claims::run_claims(input, claims);
    }
    if let Some(MutationSubcommand::Laws { laws }) = &input.subcommand {
        return laws::run_laws(input, laws);
    }
    if matches!(&input.subcommand, Some(MutationSubcommand::VerifyTests)) {
        return verify_tests::run_verify_tests(input);
    }
    if let Some(MutationSubcommand::Inspect(args)) = &input.subcommand {
        let replay = args.replay.then_some(ReplayFlags {
            args: args.replay_args.as_deref(),
            export: args.replay_export.as_deref(),
            call_timeout: args.call_timeout.as_deref(),
        });
        return run_inspect(
            input,
            &args.mutant_id,
            args.report.as_deref(),
            args.authored_mutants.as_deref(),
            replay,
        );
    }
    match run_inner(input) {
        Ok(code) => code,
        Err(error) => crate::error::emit_programmatic_error(&error, output, style),
    }
}

/// Runs the mutation tests. Human output without `--quiet` shows the phase
/// progress on stderr. JSON output shows none, the same as the analysis
/// progress of the other commands.
fn run_with_progress(
    options: &MutationRunOptions,
    input: &MutationCliInput<'_>,
) -> Result<MutationReport, ProgrammaticError> {
    if input.quiet || !matches!(input.output, OutputFormat::Human) {
        return run_mutation(options);
    }
    let reporter = MutationProgressReporter::start();
    let report = run_mutation_with_progress(options, &|event| reporter.report(event));
    reporter.finish();
    report
}

#[path = "mutation_cli_diff.rs"]
mod diff;

/// The JSON document of the report, with the exit code of the process. The
/// serializer reads the gates only. A failed run exits 2, and a run that a
/// signal stops exits with the code of the signal. A signal after this call
/// does not change the exit code.
fn report_document(
    report: &MutationReport,
    exit: u8,
) -> Result<serde_json::Value, ProgrammaticError> {
    let mut value = serialize_mutation_json_output(report.clone()).map_err(|error| {
        ProgrammaticError::new(
            format!("failed to serialize the mutation report: {error}"),
            2,
        )
    })?;
    value["exit_code"] = crate::signal::commit_exit_code(exit).into();
    Ok(value)
}

/// The exit code of a run that cannot write its `--output-file`.
const OUTPUT_FAILURE: u8 = 2;

/// Writes the report to stdout or to the `--output-file`. The error is the
/// exit code of a failed write, after its message.
fn write_report(
    input: &MutationCliInput<'_>,
    report: &MutationReport,
    value: &serde_json::Value,
    thresholds: MutationThresholds,
    saved: bool,
) -> Result<(), ExitCode> {
    if let Some(path) = input.output_file {
        crate::redirect_report_to_file(path, input.output)?;
    }
    let written = match input.output {
        OutputFormat::Json => emit_json(value.clone(), input.json_style),
        OutputFormat::Sarif => write_run_sarif(input, value),
        _ => {
            emit_human(input, report, thresholds, saved);
            Ok(())
        }
    };
    if let Err(error) = written {
        crate::report::sink::discard();
        return Err(crate::error::emit_programmatic_error(
            &error,
            input.output,
            input.json_style,
        ));
    }
    if let Some(path) = input.output_file {
        crate::finalize_report_file(path, input.quiet, input.output)?;
    }
    Ok(())
}

fn run_inner(input: &MutationCliInput<'_>) -> Result<ExitCode, ProgrammaticError> {
    let mut options = run_options(input)?;
    let recheck = recheck_selection(input)?;
    let thresholds = apply_recheck(input, &mut options, recheck.as_ref())?;
    let stdin_diff = diff::prepare(&mut options, input.root)?;
    let baseline = input
        .args
        .compare
        .as_deref()
        .map(compare::load)
        .transpose()?;
    if let Some(baseline) = &baseline {
        baseline.guard_retry_scope(options.retry_scope)?;
    }
    if input.args.plan {
        refuse_run_flags_in_plan(&input.args)?;
        let plan = plan_mutation(&options)
            .map_err(|error| diff::contextualize(error, stdin_diff.as_ref()))?;
        return Ok(emit_plan(plan, input));
    }
    let verdicts = input
        .args
        .verdicts
        .as_deref()
        .map(read_verdicts)
        .transpose()?;
    if let Some(verdicts) = &verdicts {
        validate_mutation_verdicts(verdicts)?;
    }
    if !input.quiet {
        errln!(
            "fallow: mutation testing runs the project tests against each mutant. Fallow does not write to project files. The report lists any path that the tests changed."
        );
    }
    let mut report = run_with_progress(&options, input)
        .map_err(|error| diff::contextualize(error, stdin_diff.as_ref()))?;
    complete_file_digests(&mut report, input.root);
    // Before the verdicts: an equivalent verdict for a survivor does not make
    // the run one in which no mutant has a test result. Before the merge of
    // a recheck: an earlier result is no test result of this run.
    let blocked = baseline_blocked_run_error(&report);
    report.recheck = recheck
        .as_ref()
        .map(|selection| selection.merge_into(&mut report));
    if let Some(verdicts) = verdicts {
        apply_mutation_verdicts(&mut report, &verdicts)?;
    }
    // After the verdicts: an equivalent mutant is no lost detection.
    let compare_blocked = compare::apply(baseline.as_ref(), &mut report, input.compare_mode)?;
    report.gate_outcomes = crate::gates::mutation_gate_outcomes(
        gate_measurements(&report),
        thresholds.min_score,
        thresholds.min_coverage,
    );
    if input.compare_mode == CompareMode::Gate && baseline.is_some() {
        report.gate_outcomes = crate::gates::with_mutation_regression(
            report.gate_outcomes.take(),
            compare::regression_outcome(report.compare.as_ref()),
        );
    }
    // First: a run with no test result can have the same cause, and the other
    // errors then name a wrong repair.
    let blocked = unreliable_gate_error(&report)
        .or(blocked)
        .or(compare_blocked);
    let exit = blocked
        .as_ref()
        .map_or_else(|| run_exit_code(&report), |error| error.exit_code);
    crate::run_facts::observe(|facts| facts.note_result_count(report.summary.counts.survived));
    let mut value = report_document(&report, exit)?;
    let saved_path = save_reports(input, &options.analysis, &value);
    let saved = saved_path.is_some();
    if saved {
        remove_journal(&options.analysis, &report);
    }
    let json = matches!(input.output, OutputFormat::Json);
    // The JSON contract of exit code 2 is the error envelope on stdout. The
    // envelope replaces the report on stdout only when the report is in a
    // file: the saved report or the `--output-file`.
    let envelope_only = blocked.is_some() && json && input.output_file.is_none() && saved;
    // A SARIF run without test results would close the alert of each live
    // survivor, so a blocked run writes no SARIF.
    let no_sarif = blocked.is_some() && matches!(input.output, OutputFormat::Sarif);
    let written_report = input.output_file.filter(|_| !no_sarif);
    let blocked = blocked
        .map(|error| with_report_locations(error, saved_path.as_deref(), written_report, json));
    if !envelope_only
        && !no_sarif
        && let Err(code) = write_report(input, &report, &value, thresholds, saved)
    {
        value["exit_code"] = crate::signal::commit_exit_code(OUTPUT_FAILURE).into();
        save_reports(input, &options.analysis, &value);
        return Ok(code);
    }
    if let Some(error) = &blocked {
        // A JSON report on stdout keeps stdout one document, so the error
        // goes to stderr in that case.
        let report_on_stdout = json && input.output_file.is_none() && !envelope_only;
        let format = if report_on_stdout {
            OutputFormat::Human
        } else {
            input.output
        };
        return Ok(crate::error::emit_programmatic_error(
            error,
            format,
            input.json_style,
        ));
    }
    Ok(ExitCode::from(exit))
}

/// The flag or config key that set the worker count, `None` for the default.
const fn concurrency_source(input: &MutationCliInput<'_>) -> Option<&'static str> {
    if input.args.concurrency.is_some() {
        Some("--concurrency")
    } else if input.config.concurrency.is_some() {
        Some("mutation.concurrency")
    } else {
        None
    }
}

/// Prints the human run report, then the recheck or compare section.
fn emit_human(
    input: &MutationCliInput<'_>,
    report: &MutationReport,
    thresholds: MutationThresholds,
    saved: bool,
) {
    let code = code_lookup(report, input.root);
    let flags = inspect_flags(input);
    let text = render_run(
        report,
        &RunReportOptions {
            min_score: thresholds.min_score,
            min_coverage: thresholds.min_coverage,
            code: Some(&code),
            inspect_flags: saved.then_some(flags.as_str()),
            concurrency_source: concurrency_source(input),
        },
    );
    let section_text = report
        .recheck
        .as_ref()
        .map(recheck::render)
        .or_else(|| report.compare.as_ref().map(compare::render));
    let authored_text = report.authored.as_ref().map(authored_human::render);
    for line in text
        .lines()
        .chain(section_text.iter().flat_map(|text| text.lines()))
        .chain(authored_text.iter().flat_map(|text| text.lines()))
    {
        crate::report::sink::outln!("{line}");
    }
}

#[path = "mutation_recheck.rs"]
mod recheck;

#[path = "mutation_authored_human.rs"]
mod authored_human;

#[path = "mutation_compare.rs"]
mod compare;

/// Narrows the run options to the mutants of a recheck and gives the minimum
/// score and coverage thresholds. A recheck runs only the selected mutants,
/// and the other results come from the earlier report, so the project gates of
/// `mutation.minScore` and `mutation.minCoverage` do not apply to it.
fn apply_recheck(
    input: &MutationCliInput<'_>,
    options: &mut MutationRunOptions,
    recheck: Option<&recheck::Selection>,
) -> Result<MutationThresholds, ProgrammaticError> {
    let Some(selection) = recheck else {
        return Ok(MutationThresholds {
            min_score: min_score(input)?,
            min_coverage: min_coverage(input)?,
        });
    };
    options.scope = MutationRunScope::Paths(selection.files());
    options.mutant_ids = selection.mutant_ids();
    options.authored = selection.authored_specs();
    options.test_changes_only = true;
    options.mutants_per_line = None;
    options.function_scope = false;
    options.ignore_static = Some(false);
    Ok(MutationThresholds::default())
}

/// The mutants of a `--recheck` run, from the saved report. `None` without
/// `--recheck`.
fn recheck_selection(
    input: &MutationCliInput<'_>,
) -> Result<Option<recheck::Selection>, ProgrammaticError> {
    if !input.args.recheck {
        return Ok(None);
    }
    if input.changed_since.is_some() {
        return Err(input_error(
            "--recheck takes its mutants from the report; it cannot be combined with --changed-since",
            "mutation.recheck",
        ));
    }
    let (path, root) = report_options(input, input.args.report.as_deref(), None).resolve()?;
    let document = input
        .args
        .authored_mutants
        .as_deref()
        .map(|path| crate::mutation_authored_saved::authored_document(Some(path)))
        .transpose()?;
    recheck::select(&path, &root, &input.args.mutants, document.as_ref()).map(Some)
}

/// Saves the report for `fallow mutation inspect` and gives its path. A
/// failed save is a warning, not a run error.
fn save_report(analysis: &AnalysisOptions, value: &serde_json::Value) -> Option<PathBuf> {
    match fallow_mutation_runner::mutation::save_last_mutation_report(analysis, value) {
        Ok(path) => Some(path),
        Err(error) => {
            errln!(
                "fallow: warning: the mutation report was not saved for `fallow mutation inspect`: {}",
                error.message
            );
            None
        }
    }
}

/// Saves the report of the run and gives the path of the saved report of
/// the last run. A recheck also replaces its `--report` file. A recheck of
/// named mutants saves nothing, so the other open tasks stay in the saved
/// reports.
fn save_reports(
    input: &MutationCliInput<'_>,
    analysis: &AnalysisOptions,
    value: &serde_json::Value,
) -> Option<PathBuf> {
    if !input.args.mutants.is_empty() {
        return None;
    }
    let saved = save_report(analysis, value);
    if let Some(path) = recheck_report_file(input) {
        replace_report_file(path, value, input.json_style, saved.as_deref());
    }
    saved
}

/// Gives `temporary` the permissions of the file at `target`, when it
/// exists.
fn keep_permissions(target: &Path, temporary: &Path) -> std::io::Result<()> {
    match std::fs::metadata(target) {
        Ok(metadata) => std::fs::set_permissions(temporary, metadata.permissions()),
        Err(_) => Ok(()),
    }
}

/// Replaces the `--report` file of a recheck with the merged report, so a
/// later `fallow mutation tasks --report <file>` lists the open mutants. The
/// write goes to a temporary file in the directory of the target first, so
/// a reader never sees half a report. A symlink stays a symlink, and the
/// file keeps its permissions. A file that is the saved report `saved` has the
/// report already. A failed write is a warning, not a run error.
fn replace_report_file(
    path: &Path,
    value: &serde_json::Value,
    style: JsonStyle,
    saved: Option<&Path>,
) {
    let same = |saved: &Path| dunce::canonicalize(saved).ok() == dunce::canonicalize(path).ok();
    if saved.is_some_and(same) {
        return;
    }
    let result = style
        .serialize(value)
        .map_err(|error| error.to_string())
        .and_then(|json| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .ok_or_else(|| "the path has no file name".to_owned())?;
            let target = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let temporary = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
            std::fs::write(&temporary, format!("{json}\n"))
                .and_then(|()| keep_permissions(&target, &temporary))
                .and_then(|()| std::fs::rename(&temporary, &target))
                .map_err(|error| {
                    let _ = std::fs::remove_file(&temporary);
                    error.to_string()
                })
        });
    if let Err(error) = result {
        errln!(
            "fallow: warning: the recheck did not replace {}: {error}",
            path.display()
        );
    }
}

/// Removes the outcome journal after a complete run whose report is saved.
/// A failed removal is a warning: a later run without `--resume` replaces
/// the journal.
fn remove_journal(analysis: &AnalysisOptions, report: &MutationReport) {
    if let Err(error) =
        fallow_mutation_runner::mutation::remove_finished_mutation_journal(analysis, report)
    {
        errln!(
            "fallow: warning: the mutation journal of the complete run was not removed: {}",
            error.message
        );
    }
}

/// Adds the locations of the report to the help of a run error, so that a
/// JSON caller that gets the error envelope knows where to read the report.
fn with_report_locations(
    error: ProgrammaticError,
    saved: Option<&Path>,
    output_file: Option<&Path>,
    json: bool,
) -> ProgrammaticError {
    let locations: Vec<String> = saved
        .into_iter()
        .chain(output_file)
        .map(|path| path.display().to_string())
        .collect();
    let location = if locations.is_empty() {
        if !json {
            return error;
        }
        "the report of this run is on stdout".to_owned()
    } else {
        format!("the report of this run is in {}", locations.join(" and "))
    };
    let help = match &error.help {
        Some(help) => format!("{help}; {location}"),
        None => location,
    };
    error.with_help(help)
}

fn emit_json(value: serde_json::Value, style: JsonStyle) -> Result<(), ProgrammaticError> {
    let json = style.serialize_report(value).map_err(|error| {
        ProgrammaticError::new(format!("failed to serialize mutation JSON: {error}"), 2)
    })?;
    crate::report::sink::outln!("{json}");
    Ok(())
}

fn emit_plan(plan: MutationPlanOutput, input: &MutationCliInput<'_>) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    crate::run_facts::observe(|facts| facts.note_result_count(plan.counts.planned));
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    if matches!(output, OutputFormat::Json) {
        let result = serialize_mutation_plan_json_output(plan)
            .map_err(|error| {
                ProgrammaticError::new(format!("failed to serialize the mutation plan: {error}"), 2)
            })
            .and_then(|value| emit_json(value, style));
        if let Err(error) = result {
            return crate::error::emit_programmatic_error(&error, output, style);
        }
    } else {
        for line in render_plan(&plan).lines() {
            crate::report::sink::outln!("{line}");
        }
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, output)
    {
        return code;
    }
    ExitCode::SUCCESS
}

fn report_options(
    input: &MutationCliInput<'_>,
    report: Option<&Path>,
    authored_mutants: Option<&Path>,
) -> MutationReportOptions {
    MutationReportOptions {
        analysis: AnalysisOptions {
            root: Some(input.root.to_path_buf()),
            config_path: input.config_path.map(Path::to_path_buf),
            allow_remote_extends: input.allow_remote_extends,
            ..AnalysisOptions::default()
        },
        report: report.map(Path::to_path_buf),
        authored_mutants: authored_mutants.map(Path::to_path_buf),
        search_ancestors: input.root_flag.is_none(),
    }
}

/// The replay flags of `fallow mutation inspect`.
#[derive(Debug, Clone, Copy)]
struct ReplayFlags<'a> {
    args: Option<&'a str>,
    export: Option<&'a str>,
    call_timeout: Option<&'a str>,
}

/// Parses the `--args` value: a JSON array of replay values. Without
/// `--args`, the replay uses the recorded inputs.
fn replay_args(text: Option<&str>) -> Result<Option<Vec<serde_json::Value>>, ProgrammaticError> {
    let Some(text) = text else {
        return Ok(None);
    };
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Array(args)) => Ok(Some(args)),
        Ok(_) => Err(input_error(
            "--args must be a JSON array, for example [2, 3]",
            "mutation.replay.args",
        )),
        Err(error) => Err(input_error(
            format!("--args is not valid JSON: {error}"),
            "mutation.replay.args",
        )),
    }
}

/// Replays the mutant of a fresh packet and adds the result. A stale packet
/// cannot replay, because the current file no longer gives the mutant of
/// the report.
fn add_replay(
    input: &MutationCliInput<'_>,
    packet: &mut fallow_output::MutationInspectOutput,
    root: &Path,
    flags: ReplayFlags<'_>,
) -> Result<(), ProgrammaticError> {
    let args = replay_args(flags.args)?;
    if packet.status != fallow_output::MutationInspectStatus::Fresh {
        return Err(ProgrammaticError::new(
            format!(
                "the mutant `{}` is stale, so it cannot replay",
                packet.location.mutant_id
            ),
            INPUT_EXIT_CODE,
        )
        .with_code("FALLOW_MUTATION_REPLAY_STALE")
        .with_context("mutation.replay")
        .with_help("run `fallow mutation` again for a report of the current files"));
    }
    let call_timeout = match flags.call_timeout {
        Some(text) => Some(parse_duration(text).ok_or_else(|| {
            input_error(
                format!("--call-timeout `{text}` is not a duration such as 500ms, 30s or 2m"),
                "mutation.replay.callTimeout",
            )
        })?),
        None => None,
    };
    let options = run_options(input)?;
    let replay =
        fallow_mutation_runner::replay_mutation(&fallow_mutation_runner::MutationReplayOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                ..options.analysis
            },
            file: packet.location.file.clone(),
            mutant_id: packet.location.mutant_id.clone(),
            span: packet.location.span,
            operator: fallow_mutation_runner::mutation::Operator::from_name(
                &packet.location.operator,
            ),
            export: flags.export.map(str::to_owned),
            args,
            runtime: options.runtime,
            runner_config: options.runner_config,
            runner_projects: options.runner_projects,
            call_timeout,
            runner_timeout: options.runner_timeout,
        })?;
    packet.replay = Some(replay);
    Ok(())
}

fn run_inspect(
    input: &MutationCliInput<'_>,
    mutant_id: &str,
    report: Option<&Path>,
    authored_mutants: Option<&Path>,
    replay: Option<ReplayFlags<'_>>,
) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    let options = report_options(input, report, authored_mutants);
    let packet = if let Some(flags) = replay {
        options.load().and_then(|(saved, root)| {
            fallow_mutation_runner::mutation::id_epoch::require_current(
                saved.id_epoch,
                "replay report",
            )?;
            let document = crate::mutation_authored_saved::authored_document(authored_mutants)?;
            let mut packet = crate::mutation_inspect::inspect(&saved, mutant_id, &root, &document)?;
            add_replay(input, &mut packet, &root, flags)?;
            Ok(packet)
        })
    } else {
        inspect_mutation(&options, mutant_id)
    };
    let packet = match packet {
        Ok(packet) => packet,
        Err(error) => return crate::error::emit_programmatic_error(&error, output, style),
    };
    crate::run_facts::observe(|facts| facts.note_result_count(1));
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    if matches!(output, OutputFormat::Json) {
        let result = serialize_mutation_inspect_json_output(packet)
            .map_err(|error| {
                ProgrammaticError::new(
                    format!("failed to serialize the inspect packet: {error}"),
                    2,
                )
            })
            .and_then(|value| emit_json(value, style));
        if let Err(error) = result {
            return crate::error::emit_programmatic_error(&error, output, style);
        }
    } else {
        for line in render_inspect(&packet).lines() {
            crate::report::sink::outln!("{line}");
        }
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, output)
    {
        return code;
    }
    ExitCode::SUCCESS
}

#[path = "mutation_tasks.rs"]
mod tasks;

fn run_tasks(
    input: &MutationCliInput<'_>,
    report: Option<&Path>,
    authored_mutants: Option<&Path>,
) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    if !matches!(
        output,
        OutputFormat::Human | OutputFormat::Json | OutputFormat::Markdown
    ) {
        return crate::error::emit_input_error_with_style(
            "`fallow mutation tasks` supports only human, json and markdown output",
            output,
            style,
        );
    }
    // Markdown can go into a PR comment, so it never holds a value.
    let values = if matches!(output, OutputFormat::Markdown) {
        WitnessValues::Omit
    } else {
        WitnessValues::Include
    };
    let batch = list_mutation_tasks(&report_options(input, report, authored_mutants), values);
    let batch = match batch {
        Ok(batch) => batch,
        Err(error) => return crate::error::emit_programmatic_error(&error, output, style),
    };
    crate::run_facts::observe(|facts| facts.note_result_count(batch.tasks.len()));
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    let text = match output {
        OutputFormat::Json => {
            let result = serialize_mutation_tasks_json_output(batch)
                .map_err(|error| {
                    ProgrammaticError::new(
                        format!("failed to serialize the mutation tasks: {error}"),
                        INPUT_EXIT_CODE,
                    )
                })
                .and_then(|value| emit_json(value, style));
            if let Err(error) = result {
                return crate::error::emit_programmatic_error(&error, output, style);
            }
            None
        }
        OutputFormat::Markdown => Some(tasks::render_markdown(&batch)),
        _ => Some(tasks::render_text(&batch)),
    };
    for line in text.iter().flat_map(|text| text.lines()) {
        crate::report::sink::outln!("{line}");
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, output)
    {
        return code;
    }
    ExitCode::SUCCESS
}

#[path = "mutation_export.rs"]
mod export;

#[path = "mutation_export_html.rs"]
mod export_html;

#[path = "mutation_claims.rs"]
mod claims;

#[path = "mutation_laws.rs"]
mod laws;

#[path = "mutation_verify_tests.rs"]
mod verify_tests;

/// Writes the saved report as a `mutation-testing-report-schema` document.
/// `--export-format` selects JSON or HTML with both `--format human` and
/// `--format json`; `--format` selects the form of an error.
fn run_export(
    input: &MutationCliInput<'_>,
    report: Option<&Path>,
    format: MutationExportFormat,
) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    if !matches!(output, OutputFormat::Human | OutputFormat::Json) {
        return crate::error::emit_input_error_with_style(
            "`fallow mutation export` supports only human and json for --format; use --export-format to select json or html",
            output,
            style,
        );
    }
    let document = report_options(input, report, None)
        .load()
        .and_then(|(saved, root)| export::export(&saved, &root));
    let document = match document {
        Ok(document) => document,
        Err(error) => return crate::error::emit_programmatic_error(&error, output, style),
    };
    crate::run_facts::observe(|facts| {
        facts.note_result_count(document["files"].as_object().map_or(0, |files| {
            files
                .values()
                .filter_map(|file| file["mutants"].as_array())
                .map(Vec::len)
                .sum()
        }));
    });
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    let written = match format {
        MutationExportFormat::Json => emit_json(document, style),
        MutationExportFormat::Html => {
            crate::report::sink::outln!("{}", export_html::render(&document));
            Ok(())
        }
    };
    if let Err(error) = written {
        return crate::error::emit_programmatic_error(&error, output, style);
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, output)
    {
        return code;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
#[path = "mutation_cli_tests.rs"]
mod tests;
