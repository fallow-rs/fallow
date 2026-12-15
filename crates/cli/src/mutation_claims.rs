//! `fallow mutation claims --claims <file>`: the verdict of each defect
//! claim of a claim document.

use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_mutation_runner::{MAX_CLAIMS_INPUT_BYTES, MutationClaimsOptions};
use fallow_output::ProgrammaticError;
use fallow_output::{
    MutationClaimRunOutcome, MutationClaimSide, MutationClaimVerdict, MutationClaimsOutput,
    serialize_mutation_claims_json_output,
};

use super::{INPUT_EXIT_CODE, MutationCliInput, emit_json, run_options};

fn read_claims(path: &Path) -> Result<Vec<u8>, ProgrammaticError> {
    let error = |message: String| {
        ProgrammaticError::new(message, INPUT_EXIT_CODE)
            .with_code("FALLOW_MUTATION_CLAIMS_INVALID")
            .with_context("mutation.claims")
    };
    let file = std::fs::File::open(path)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_CLAIMS_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    Ok(bytes)
}

fn validate(
    input: &MutationCliInput<'_>,
    path: &Path,
) -> Result<MutationClaimsOutput, ProgrammaticError> {
    let document = read_claims(path)?;
    let options = run_options(input)?;
    fallow_mutation_runner::validate_mutation_claims(&MutationClaimsOptions {
        analysis: options.analysis,
        document,
        runtime: options.runtime,
        runner_config: options.runner_config,
        runner_projects: options.runner_projects,
        runner_timeout: options.runner_timeout,
    })
}

const fn verdict_label(verdict: MutationClaimVerdict) -> &'static str {
    match verdict {
        MutationClaimVerdict::ErrorNotAssertion => "error-not-assertion",
        MutationClaimVerdict::PassesOnCurrent => "passes-on-current",
        MutationClaimVerdict::Unstable => "unstable",
        MutationClaimVerdict::FailsOnControl => "fails-on-control",
        MutationClaimVerdict::StaleAuthority => "stale-authority",
        MutationClaimVerdict::PlaceboFlip => "placebo-flip",
        MutationClaimVerdict::Confirmed => "confirmed",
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

fn side_text(side: &MutationClaimSide) -> String {
    side.runs
        .iter()
        .map(|outcome| outcome_label(*outcome))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The human output: one block for each claim, in id order.
pub(super) fn render_text(output: &MutationClaimsOutput) -> String {
    let mut text = format!(
        "Mutation claims: {} of {} confirmed ({} runs on each side)\n",
        output.summary.confirmed, output.summary.claims, output.runs_per_side
    );
    if !output.changed_paths.is_empty() {
        let _ = writeln!(
            text,
            "\nWarning: the test runs changed these project paths: {}",
            output.changed_paths.join(", ")
        );
    }
    for claim in &output.claims {
        let _ = write!(
            text,
            "\n{}  {}\n  test     {}\n  current  {}\n",
            verdict_label(claim.verdict),
            claim.id,
            claim.test_id,
            side_text(&claim.current)
        );
        if let Some(control) = &claim.control {
            let _ = writeln!(text, "  control  {}", side_text(control));
        }
        if let Some(placebo) = &claim.placebo {
            let _ = writeln!(text, "  placebo  {}", side_text(placebo));
        }
        if !claim.authority_found {
            text.push_str("  authority  the quoted text does not start on the cited line\n");
        }
    }
    text
}

pub(super) fn run_claims(input: &MutationCliInput<'_>, path: &Path) -> ExitCode {
    let (output, style) = (input.output, input.json_style);
    let result = match validate(input, path) {
        Ok(result) => result,
        Err(error) => return crate::error::emit_programmatic_error(&error, output, style),
    };
    crate::run_facts::observe(|facts| facts.note_result_count(result.summary.claims));
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, output)
    {
        return code;
    }
    if matches!(output, OutputFormat::Json) {
        let emitted = serialize_mutation_claims_json_output(result)
            .map_err(|error| {
                ProgrammaticError::new(
                    format!("failed to serialize the claim verdicts: {error}"),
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
