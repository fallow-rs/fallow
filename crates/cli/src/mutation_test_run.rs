//! `fallow mutation test-run -- <command>`: runs the test command of the
//! project with the mutation plan of the scope, so that the Vitest plugin of
//! `fallow/vitest` writes the dry-run facts of a later `fallow mutation` run
//! (issue #5535).
//!
//! The command never fails the tests of the user for a fault of fallow. When
//! fallow cannot plan, or the plan gives no facts, it prints one line that
//! says why and runs the command without the plan. The exit code is always
//! the exit code of the command.

use std::ffi::OsString;
use std::process::{Command, ExitCode, ExitStatus};

use fallow_api::{MutationTestRunPreparation, TEST_RUN_PLAN_ENV, prepare_mutation_test_run};

use crate::mutation_cli::{MutationCliInput, run_options};

/// The name of the subcommand. The help texts and the notes use it.
pub const TEST_RUN_COMMAND: &str = "test-run";

/// The exit code when the test command does not start.
const NOT_STARTED_EXIT_CODE: u8 = 2;

/// The plan of the test run: the plan file to give to the command, or why
/// the command runs without one.
fn prepare(input: &MutationCliInput<'_>) -> Result<(OsString, String), String> {
    let options = run_options(input).map_err(|error| error.message)?;
    match prepare_mutation_test_run(&options).map_err(|error| error.message)? {
        MutationTestRunPreparation::Armed {
            plan_file,
            mutants,
            test_files,
            ..
        } => Ok((
            plan_file.into_os_string(),
            format!(
                "the test run records the dry-run facts of {mutants} {} in {test_files} test {}",
                if mutants == 1 { "mutant" } else { "mutants" },
                if test_files == 1 { "file" } else { "files" },
            ),
        )),
        MutationTestRunPreparation::Unarmed { reason } => Err(reason),
    }
}

/// The exit code of a finished command. A command that a signal ended
/// gives `128 + signal`, as a shell does.
fn exit_code(status: ExitStatus) -> ExitCode {
    if let Some(code) = status.code() {
        return ExitCode::from(u8::try_from(code & 0xff).unwrap_or(1));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return ExitCode::from(u8::try_from((128 + signal) & 0xff).unwrap_or(1));
        }
    }
    ExitCode::FAILURE
}

/// Runs `command` with the plan of the scope of `input`.
#[expect(
    clippy::print_stderr,
    reason = "the one-line note goes to stderr next to the output of the test command"
)]
pub fn run(input: &MutationCliInput<'_>, command: &[String]) -> ExitCode {
    let Some((program, args)) = command.split_first() else {
        eprintln!("fallow mutation {TEST_RUN_COMMAND}: give the test command after `--`");
        return ExitCode::from(NOT_STARTED_EXIT_CODE);
    };
    let mut process = Command::new(program);
    process.args(args).env_remove(TEST_RUN_PLAN_ENV);
    match prepare(input) {
        Ok((plan_file, note)) => {
            process.env(TEST_RUN_PLAN_ENV, plan_file);
            if !input.quiet {
                eprintln!("fallow mutation {TEST_RUN_COMMAND}: {note}");
            }
        }
        Err(reason) => {
            eprintln!(
                "fallow mutation {TEST_RUN_COMMAND}: {reason}; the tests run without mutation facts"
            );
        }
    }
    match process.status() {
        Ok(status) => exit_code(status),
        Err(error) => {
            eprintln!("fallow mutation {TEST_RUN_COMMAND}: cannot start `{program}`: {error}");
            ExitCode::from(NOT_STARTED_EXIT_CODE)
        }
    }
}
