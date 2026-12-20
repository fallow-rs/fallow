//! `fallow mutation verify-tests [--base <ref>]`: whether the changed test
//! files fail on the base code and pass on the head code.

use std::fmt::Write as _;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_mutation_runner::MutationVerifyTestsOptions;
use fallow_output::ProgrammaticError;
use fallow_output::{
    MutationClaimRunOutcome, MutationClaimSide, MutationVerifyFileRun,
    MutationVerifyTestFileStatus, MutationVerifyTestVerdict, MutationVerifyTestsOutput,
    serialize_mutation_verify_tests_json_output,
};

use super::{INPUT_EXIT_CODE, MutationCliInput, emit_json, run_options};

fn verify(input: &MutationCliInput<'_>) -> Result<MutationVerifyTestsOutput, ProgrammaticError> {
    let options = run_options(input)?;
    fallow_mutation_runner::verify_mutation_tests(&MutationVerifyTestsOptions {
        analysis: options.analysis,
        base: input.changed_since.map(str::to_owned),
        runtime: options.runtime,
        runner_config: options.runner_config,
        runner_projects: options.runner_projects,
        runner_timeout: options.runner_timeout,
    })
}

const fn verdict_label(verdict: MutationVerifyTestVerdict) -> &'static str {
    match verdict {
        MutationVerifyTestVerdict::FailToPass => "fail-to-pass",
        MutationVerifyTestVerdict::PassesOnBase => "passes-on-base",
        MutationVerifyTestVerdict::FailsOnHead => "fails-on-head",
        MutationVerifyTestVerdict::SetupOrImportError => "setup-or-import-error",
        MutationVerifyTestVerdict::Timeout => "timeout",
        MutationVerifyTestVerdict::Flaky => "flaky",
    }
}

const fn outcome_label(outcome: MutationClaimRunOutcome) -> &'static str {
    match outcome {
        MutationClaimRunOutcome::Pass => "pass",
        MutationClaimRunOutcome::Assertion => "assertion",
        MutationClaimRunOutcome::Error => "error",
        MutationClaimRunOutcome::Timeout => "timeout",
        MutationClaimRunOutcome::Missing => "missing",
    }
}

const fn file_run_label(run: MutationVerifyFileRun) -> &'static str {
    match run {
        MutationVerifyFileRun::NoTests => "no tests",
        MutationVerifyFileRun::Timeout => "timeout",
        MutationVerifyFileRun::Error => "error",
    }
}

fn side_text(side: &MutationClaimSide) -> String {
    side.runs
        .iter()
        .map(|outcome| outcome_label(*outcome))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The human output: a summary line, then one block for each test file.
/// The tests that pass on both sides are one count, because a changed test
/// file often holds many tests that the change does not touch. The JSON
/// output lists each test.
pub(super) fn render_text(output: &MutationVerifyTestsOutput) -> String {
    let summary = &output.summary;
    let base = format!(
        "{} ({})",
        output.base.git_ref,
        &output.base.commit[..output.base.commit.len().min(12)]
    );
    let mut text = if output.test_files.is_empty() {
        format!("Mutation verify-tests: no runner test file changed against {base}\n")
    } else if !output.production_changed {
        format!(
            "Mutation verify-tests: only test files changed against {base}, so the tests ran on HEAD only ({} runs)\n",
            output.runs_per_side
        )
    } else {
        format!(
            "Mutation verify-tests: {} of {} tests fail on {base} and pass on HEAD ({} runs on each side)\n",
            summary.fail_to_pass, summary.tests, output.runs_per_side
        )
    };
    if !output.changed_paths.is_empty() {
        let _ = writeln!(
            text,
            "\nWarning: the test runs changed these project paths: {}",
            output.changed_paths.join(", ")
        );
    }
    for file in &output.test_files {
        let _ = write!(text, "\n{}\n", file.file);
        if file.status == MutationVerifyTestFileStatus::NoTests {
            let runs: Vec<_> = file
                .head_runs
                .iter()
                .map(|run| file_run_label(*run))
                .collect();
            let _ = writeln!(
                text,
                "  no test ran on HEAD (runs: {}); check that the file loads",
                runs.join(", ")
            );
        }
        let unchanged = file
            .tests
            .iter()
            .filter(|test| test.verdict == MutationVerifyTestVerdict::PassesOnBase)
            .count();
        for test in file
            .tests
            .iter()
            .filter(|test| test.verdict != MutationVerifyTestVerdict::PassesOnBase)
        {
            let _ = write!(
                text,
                "  {}  {}\n    head  {}\n",
                verdict_label(test.verdict),
                test.test_id,
                side_text(&test.head)
            );
            if let Some(base) = &test.base {
                let _ = writeln!(text, "    base  {}", side_text(base));
            }
        }
        if unchanged > 0 {
            let _ = writeln!(
                text,
                "  passes-on-base  {unchanged} {} also pass on the base code",
                if unchanged == 1 { "test" } else { "tests" }
            );
        }
    }
    let verdict = if summary.passed { "passed" } else { "failed" };
    let _ = write!(text, "\nResult: {verdict}");
    if !summary.passed {
        text.push_str(
            ": each test must pass on HEAD, and at least one test must fail on the base code",
        );
    }
    text.push('\n');
    text
}

pub(super) fn run_verify_tests(input: &MutationCliInput<'_>) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    let result = match verify(input) {
        Ok(result) => result,
        Err(error) => return crate::error::emit_programmatic_error(&error, output, style),
    };
    crate::run_facts::observe(|facts| facts.note_result_count(result.summary.tests));
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    let code = if result.summary.passed || crate::gates::report_only() {
        crate::exit_codes::EXIT_OK
    } else {
        crate::exit_codes::EXIT_GATE_FAILED
    };
    if matches!(output, OutputFormat::Json) {
        let emitted = serialize_mutation_verify_tests_json_output(result)
            .map_err(|error| {
                ProgrammaticError::new(
                    format!("failed to serialize the verify-tests result: {error}"),
                    INPUT_EXIT_CODE,
                )
            })
            .and_then(|mut value| {
                value["exit_code"] = code.into();
                emit_json(&value, style)
            });
        if let Err(error) = emitted {
            return crate::error::emit_programmatic_error(&error, output, style);
        }
    } else {
        for line in render_text(&result).lines() {
            crate::report::sink::outln!("{line}");
        }
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, output)
    {
        return code;
    }
    ExitCode::from(code)
}
