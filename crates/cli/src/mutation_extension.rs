//! Host for a signed sibling mutation extension. A project and its executable
//! search path cannot select the extension.

use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::programmatic::mutation::{
    MutationTestRunPreparation, Operation, Request, Response, RunOptions,
};
use fallow_output::ProgrammaticError;
use fallow_process::extension::{ClientOptions, ExtensionEnv, VerifiedExtension};
use serde::Deserialize as _;
use serde_json::Value;

#[path = "mutation_options.rs"]
mod options;
pub use options::*;
#[path = "mutation_cli_diff.rs"]
mod diff;

type MutationRunOptions = RunOptions<Option<Vec<String>>, Vec<Value>>;

const HINT: &str =
    "Rebuild with --features mutation or install the signed fallow-mutation extension";

pub fn installed() -> Result<VerifiedExtension, ProgrammaticError> {
    crate::ext_dispatch::find("fallow-mutation", "mutation").map_err(extension_error)
}

fn extension_error(error: impl std::fmt::Display) -> ProgrammaticError {
    ProgrammaticError::new(error.to_string(), INPUT_EXIT_CODE)
        .with_code("FALLOW_MUTATION_EXTENSION")
        .with_help(HINT)
}

fn invoke(
    extension: &VerifiedExtension,
    request: &Request<MutationRunOptions>,
) -> Result<Response, ProgrammaticError> {
    let request = serde_json::to_vec(request).map_err(extension_error)?;
    let bytes = crate::ext_dispatch::provider_exchange(
        extension,
        "mutation",
        &request,
        ClientOptions {
            env: ExtensionEnv::from_host(&["PATH"], &[]),
            max_stream_bytes: 256 * 1024 * 1024,
            ..ClientOptions::default()
        },
    )
    .map_err(extension_error)?;
    serde_json::from_slice::<Result<Response, ProgrammaticError>>(&bytes)
        .map_err(extension_error)?
}

fn operation(input: &MutationCliInput<'_>) -> Result<Operation, ProgrammaticError> {
    if input.args.recheck || input.args.compare.is_some() {
        return Err(input_error(
            "Recheck and comparison require --features mutation",
            "mutation",
        ));
    }
    if input.args.plan {
        refuse_run_flags_in_plan(&input.args)?;
        if input.subcommand.is_some() {
            return Err(input_error(
                "--plan cannot run a mutation subcommand",
                "mutation.plan",
            ));
        }
        return Ok(Operation::Plan);
    }
    match &input.subcommand {
        None => Ok(Operation::Run),
        Some(MutationSubcommand::Claims { claims }) => {
            Ok(Operation::Claims(absolute_output_path(claims)))
        }
        Some(MutationSubcommand::Laws { laws }) => Ok(Operation::Laws(absolute_output_path(laws))),
        Some(MutationSubcommand::VerifyTests) => Ok(Operation::VerifyTests),
        Some(MutationSubcommand::TestRun { .. }) => Ok(Operation::PrepareTestRun),
        Some(
            MutationSubcommand::Inspect(_)
            | MutationSubcommand::Tasks { .. }
            | MutationSubcommand::Export { .. },
        ) => Err(input_error(
            "Saved report commands require --features mutation",
            "mutation",
        )),
    }
}

fn execute(
    input: &MutationCliInput<'_>,
    extension: &VerifiedExtension,
    operation: Operation,
) -> Result<Response, ProgrammaticError> {
    let mut options = run_options(input)?;
    let patch = diff::prepare(&mut options, input.root)?;
    options.analysis.root = Some(absolute_output_path(input.root));
    options.analysis.config_path = input.config_path.map(absolute_output_path);
    if let Some(runtime) = &options.runtime
        && runtime.file_name() != Some(runtime.as_os_str())
    {
        options.runtime = Some(absolute_output_path(runtime));
    }
    let request = Request {
        operation,
        options,
        authored_path: input
            .args
            .authored_mutants
            .as_deref()
            .map(absolute_output_path),
        verdicts: input.args.verdicts.as_deref().map(absolute_output_path),
        min_score: min_score(input)?,
        min_coverage: min_coverage(input)?,
        report_only: crate::gates::report_only(),
    };
    invoke(extension, &request).map_err(|error| diff::contextualize(error, patch.as_ref()))
}

pub fn prepare(
    input: &MutationCliInput<'_>,
    extension: &VerifiedExtension,
) -> Result<MutationTestRunPreparation, ProgrammaticError> {
    let response = execute(input, extension, Operation::PrepareTestRun)?;
    serde_json::from_value(response.document).map_err(extension_error)
}

pub fn run(input: &MutationCliInput<'_>, extension: &VerifiedExtension) -> ExitCode {
    if let Err(message) = check_output_format(input) {
        return crate::error::emit_input_error_with_style(message, input.output, input.json_style);
    }
    // Before the run: the extension saves its report, so a destination that
    // does not open must stop the command before that.
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, input.output)
    {
        return code;
    }
    let result = operation(input).and_then(|op| execute(input, extension, op));
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            crate::report::sink::discard();
            return crate::error::emit_programmatic_error(&error, input.output, input.json_style);
        }
    };
    crate::signal::commit_exit_code(response.exit_code);
    let value = response.document;
    if matches!(input.output, OutputFormat::Sarif) {
        if let Err(error) = crate::report::sarif_mutation::print_mutation_sarif(value, input.root) {
            crate::report::sink::discard();
            return crate::error::emit_programmatic_error(&error, input.output, input.json_style);
        }
    } else if matches!(input.output, OutputFormat::Human) && value["kind"] == "mutation-plan" {
        crate::report::sink::outln!(
            "Mutation plan: {} planned, {} pending",
            value["counts"]["planned"],
            value["counts"]["pending"]
        );
        if let Ok(skipped) = Vec::deserialize(&value["skipped"]) {
            let mut section = String::new();
            crate::mutation_human_skipped::write_skipped(&mut section, &skipped);
            for line in section.lines() {
                crate::report::sink::outln!("{line}");
            }
        }
    } else if matches!(input.output, OutputFormat::Human) && value["kind"] == "mutation" {
        let counts = &value["summary"]["counts"];
        crate::report::sink::outln!(
            "Mutation report: {} killed, {} survived",
            counts["killed"],
            counts["survived"]
        );
    } else {
        match input.json_style.serialize_report(value) {
            Ok(json) => crate::report::sink::outln!("{json}"),
            Err(error) => {
                return crate::error::emit_programmatic_error(
                    &extension_error(error),
                    input.output,
                    input.json_style,
                );
            }
        }
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, input.output)
    {
        return code;
    }
    ExitCode::from(response.exit_code)
}
