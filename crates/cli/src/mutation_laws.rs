//! `fallow mutation laws --laws <file>`: the calibration and the case
//! verdicts of each law of a law document.

use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_mutation_runner::{MAX_LAWS_INPUT_BYTES, MutationLawsOptions};
use fallow_output::ProgrammaticError;
use fallow_output::{
    MutationLawCalibrationStatus, MutationLawCaseVerdict, MutationLawChallengeStatus,
    MutationLawPredicateKind, MutationLawsOutput, serialize_mutation_laws_json_output,
};

use super::{INPUT_EXIT_CODE, MutationCliInput, emit_json, run_options};

fn read_laws(path: &Path) -> Result<Vec<u8>, ProgrammaticError> {
    let error = |message: String| {
        ProgrammaticError::new(message, INPUT_EXIT_CODE)
            .with_code("FALLOW_MUTATION_LAWS_INVALID")
            .with_context("mutation.laws")
    };
    let file = std::fs::File::open(path)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_LAWS_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    Ok(bytes)
}

fn validate(
    input: &MutationCliInput<'_>,
    path: &Path,
) -> Result<MutationLawsOutput, ProgrammaticError> {
    let document = read_laws(path)?;
    let options = run_options(input)?;
    fallow_mutation_runner::validate_mutation_laws(&MutationLawsOptions {
        analysis: options.analysis,
        document,
        runtime: options.runtime,
        runner_config: options.runner_config,
        runner_projects: options.runner_projects,
        runner_timeout: options.runner_timeout,
    })
}

const fn predicate_label(kind: MutationLawPredicateKind) -> &'static str {
    match kind {
        MutationLawPredicateKind::Equals => "equals",
        MutationLawPredicateKind::Symmetry => "symmetry",
        MutationLawPredicateKind::RoundTrip => "round-trip",
        MutationLawPredicateKind::Idempotent => "idempotent",
    }
}

const fn verdict_label(verdict: MutationLawCaseVerdict) -> &'static str {
    match verdict {
        MutationLawCaseVerdict::NotChecked => "not-checked",
        MutationLawCaseVerdict::Error => "error",
        MutationLawCaseVerdict::Unstable => "unstable",
        MutationLawCaseVerdict::Violated => "violated",
        MutationLawCaseVerdict::Holds => "holds",
    }
}

const fn challenge_label(status: MutationLawChallengeStatus) -> &'static str {
    match status {
        MutationLawChallengeStatus::Caught => "caught",
        MutationLawChallengeStatus::ErrorNotPredicate => "error-not-predicate",
        MutationLawChallengeStatus::Missed => "missed",
    }
}

fn value_text(value: Option<&serde_json::Value>) -> String {
    value.map_or_else(String::new, serde_json::Value::to_string)
}

/// The human output: one block for each law, in id order.
pub(super) fn render_text(output: &MutationLawsOutput) -> String {
    let summary = &output.summary;
    let noun = |count: usize, one: &'static str, many: &'static str| {
        if count == 1 { one } else { many }
    };
    let mut text = format!(
        "Mutation laws: {} violated, {} hold, {} not decided ({} {}, {} {}, {} failed {})\n",
        summary.violated,
        summary.holds,
        summary.not_decided,
        summary.cases,
        noun(summary.cases, "case", "cases"),
        summary.laws,
        noun(summary.laws, "law", "laws"),
        summary.calibration_failed,
        noun(summary.calibration_failed, "calibration", "calibrations")
    );
    if !output.changed_paths.is_empty() {
        let _ = writeln!(
            text,
            "\nWarning: the calls changed these project paths: {}",
            output.changed_paths.join(", ")
        );
    }
    for law in &output.laws {
        let _ = write!(
            text,
            "\n{}  {}  {}#{}\n",
            law.id,
            predicate_label(law.predicate),
            law.target_file,
            law.export
        );
        match law.calibration.status {
            MutationLawCalibrationStatus::Passed => text.push_str("  calibration  passed\n"),
            MutationLawCalibrationStatus::Failed => {
                let _ = writeln!(
                    text,
                    "  calibration  failed: {}",
                    law.calibration.reason.as_deref().unwrap_or_default()
                );
            }
        }
        for case in &law.cases {
            let _ = write!(text, "  {:<11}  {}", verdict_label(case.verdict), case.id);
            if case.verdict == MutationLawCaseVerdict::Violated {
                let _ = write!(
                    text,
                    "  left {}  right {}",
                    value_text(case.left.as_ref()),
                    value_text(case.right.as_ref())
                );
            }
            if let Some(reason) = &case.reason {
                let _ = write!(text, "  ({reason})");
            }
            text.push('\n');
        }
        for entry in &law.challenge {
            let _ = write!(
                text,
                "  mutant {}  {}",
                challenge_label(entry.status),
                entry.id
            );
            if let Some(case) = &entry.case {
                let _ = write!(text, "  (case {case})");
            }
            text.push('\n');
        }
    }
    text
}

pub(super) fn run_laws(input: &MutationCliInput<'_>, path: &Path) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    let result = match validate(input, path) {
        Ok(result) => result,
        Err(error) => return crate::error::emit_programmatic_error(&error, output, style),
    };
    crate::run_facts::observe(|facts| facts.note_result_count(result.summary.cases));
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    if matches!(output, OutputFormat::Json) {
        let emitted = serialize_mutation_laws_json_output(result)
            .map_err(|error| {
                ProgrammaticError::new(
                    format!("failed to serialize the law verdicts: {error}"),
                    INPUT_EXIT_CODE,
                )
            })
            .and_then(|value| emit_json(&value, style));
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
    ExitCode::SUCCESS
}
