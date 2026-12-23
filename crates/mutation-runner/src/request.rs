//! Execute a validated request without writing to the protocol pipes.

use std::io::Read as _;
use std::path::Path;

use fallow_config::{EnvSnapshot, HostInputs, Surface};
use fallow_engine::programmatic::mutation::{
    Operation, Request, Response, mutation_gate_outcomes, run_exit_code,
};
use fallow_mutation_runner::{
    self as runner, MutationClaimsOptions, MutationLawsOptions, MutationRunOptions,
    MutationRunScope, MutationVerifyTestsOptions, ProgrammaticError,
};
use fallow_output::{
    serialize_mutation_claims_json_output, serialize_mutation_json_output,
    serialize_mutation_laws_json_output, serialize_mutation_plan_json_output,
    serialize_mutation_verify_tests_json_output,
};
use serde_json::Value;

fn invalid(error: impl std::fmt::Display) -> ProgrammaticError {
    ProgrammaticError::new(error.to_string(), 2).with_code("FALLOW_INVALID_MUTATION_REQUEST")
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>, ProgrammaticError> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(invalid)?;
    Ok(bytes)
}

/// Sets the exit code of the process in `document`. The serializer reads the
/// gates only, and a failed run or a failed check also has an exit code.
fn with_exit_code(mut document: Value, exit_code: u8) -> Value {
    document["exit_code"] = exit_code.into();
    document
}

pub fn execute(payload: Value) -> Result<Response, ProgrammaticError> {
    let request: Request<MutationRunOptions> = serde_json::from_value(payload).map_err(invalid)?;
    let mut options = request.options;
    if !options
        .analysis
        .root
        .as_deref()
        .is_some_and(Path::is_absolute)
    {
        return Err(invalid(
            "The mutation request requires an absolute project root",
        ));
    }
    options.analysis.host = Some(HostInputs {
        surface: Surface::Cli,
        env: EnvSnapshot::capture(),
    });
    if let Some(path) = request.authored_path {
        options.authored =
            runner::parse_authored_mutants(&read(&path, runner::MAX_AUTHORED_INPUT_BYTES)?)?;
    }
    let mut exit_code = 0;
    let document = match request.operation {
        Operation::Plan => serialize_mutation_plan_json_output(runner::plan_mutation(&options)?),
        Operation::Run => {
            return run(
                &options,
                request.verdicts.as_deref(),
                request.min_score,
                request.min_coverage,
                request.report_only,
            );
        }
        Operation::Claims(path) => {
            let result = runner::validate_mutation_claims(&MutationClaimsOptions {
                document: read(&path, runner::MAX_CLAIMS_INPUT_BYTES)?,
                analysis: options.analysis,
                runtime: options.runtime,
                runner_config: options.runner_config,
                runner_projects: options.runner_projects,
                runner_timeout: options.runner_timeout,
            })?;
            serialize_mutation_claims_json_output(result)
        }
        Operation::Laws(path) => {
            let result = runner::validate_mutation_laws(&MutationLawsOptions {
                document: read(&path, runner::MAX_LAWS_INPUT_BYTES)?,
                analysis: options.analysis,
                runtime: options.runtime,
                runner_config: options.runner_config,
                runner_projects: options.runner_projects,
                runner_timeout: options.runner_timeout,
            })?;
            serialize_mutation_laws_json_output(result)
        }
        Operation::VerifyTests => {
            let MutationRunScope::Changed { base } = options.scope else {
                return Err(invalid("verify-tests requires a changed scope"));
            };
            let result = runner::verify_mutation_tests(&MutationVerifyTestsOptions {
                base,
                analysis: options.analysis,
                runtime: options.runtime,
                runner_config: options.runner_config,
                runner_projects: options.runner_projects,
                runner_timeout: options.runner_timeout,
            })?;
            exit_code = u8::from(!result.summary.passed && !request.report_only);
            serialize_mutation_verify_tests_json_output(result)
                .map(|document| with_exit_code(document, exit_code))
        }
        Operation::PrepareTestRun => {
            serde_json::to_value(runner::prepare_mutation_test_run(&options)?)
        }
    }
    .map_err(invalid)?;
    Ok(Response {
        exit_code,
        document,
    })
}

fn run(
    options: &MutationRunOptions,
    verdicts: Option<&Path>,
    min_score: Option<f64>,
    min_coverage: Option<f64>,
    report_only: bool,
) -> Result<Response, ProgrammaticError> {
    let verdicts = verdicts
        .map(|path| read(path, runner::mutation::MAX_VERDICT_INPUT_BYTES))
        .transpose()?;
    if let Some(bytes) = &verdicts {
        runner::validate_mutation_verdicts(bytes)?;
    }
    let mut report = runner::run_mutation(options)?;
    if let Some(root) = &options.analysis.root {
        runner::mutation::complete_file_digests(&mut report, root);
    }
    let blocked = runner::mutation::baseline_blocked_run_error(&report);
    if let Some(bytes) = &verdicts {
        runner::apply_mutation_verdicts(&mut report, bytes)?;
    }
    let (score, coverage) = runner::mutation::gate_measurements(&report);
    report.gate_outcomes = mutation_gate_outcomes(score, min_score, coverage, min_coverage);
    if report_only && let Some(gates) = &mut report.gate_outcomes {
        gates.make_advisory();
    }
    let blocked = runner::mutation::unreliable_gate_error(&report).or(blocked);
    let exit_code = blocked
        .as_ref()
        .map_or_else(|| run_exit_code(&report), |error| error.exit_code);
    let document = serialize_mutation_json_output(report.clone())
        .map(|document| with_exit_code(document, exit_code))
        .map_err(invalid)?;
    if runner::mutation::save_last_mutation_report(&options.analysis, &document).is_ok() {
        let _ = runner::mutation::remove_finished_mutation_journal(&options.analysis, &report);
    }
    if let Some(error) = blocked {
        return Err(error);
    }
    Ok(Response {
        exit_code,
        document,
    })
}
