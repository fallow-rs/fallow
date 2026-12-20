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
#[cfg(any(feature = "mutation", test))]
use std::fmt::Write as _;
use std::process::{Command, ExitCode, ExitStatus};

use fallow_engine::programmatic::mutation::{MutationTestRunPreparation, TEST_RUN_PLAN_ENV};
#[cfg(feature = "mutation")]
use fallow_mutation_runner::prepare_mutation_test_run;
#[cfg(any(feature = "mutation", test))]
use fallow_output::{MutationTestRunFactsOutput, test_run_reason};
#[cfg(not(feature = "mutation"))]
use fallow_process::extension::VerifiedExtension;

use crate::mutation_cli::MutationCliInput;
#[cfg(feature = "mutation")]
use crate::mutation_cli::run_options;

use crate::mutation_cli::TEST_RUN_COMMAND;

/// The exit code when the test command does not start.
const NOT_STARTED_EXIT_CODE: u8 = 2;

/// The plan of the test run: the plan file to give to the command, or why
/// the command runs without one.
fn prepare(
    input: &MutationCliInput<'_>,
    #[cfg(not(feature = "mutation"))] extension: &VerifiedExtension,
) -> Result<(OsString, String), String> {
    #[cfg(feature = "mutation")]
    let result = run_options(input).and_then(|options| prepare_mutation_test_run(&options));
    #[cfg(not(feature = "mutation"))]
    let result = crate::mutation_cli::prepare(input, extension);
    match result.map_err(|error| error.message)? {
        MutationTestRunPreparation::Armed {
            plan_file,
            mutants,
            test_files,
            ..
        } => Ok((
            plan_file.into_os_string(),
            format!(
                "the plan covers {mutants} {} in {test_files} test {}; the Vitest config writes the facts when it loads fallowMutation() from fallow/vitest",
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
pub fn run(
    input: &MutationCliInput<'_>,
    command: &[String],
    #[cfg(not(feature = "mutation"))] extension: &VerifiedExtension,
) -> ExitCode {
    let Some((program, args)) = command.split_first() else {
        eprintln!("fallow mutation {TEST_RUN_COMMAND}: give the test command after `--`");
        return ExitCode::from(NOT_STARTED_EXIT_CODE);
    };
    let mut process = Command::new(program);
    process.args(args).env_remove(TEST_RUN_PLAN_ENV);
    match prepare(
        input,
        #[cfg(not(feature = "mutation"))]
        extension,
    ) {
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
    match start(process) {
        Ok(status) => exit_code(status),
        Err(error) => {
            eprintln!("fallow mutation {TEST_RUN_COMMAND}: cannot start `{program}`: {error}");
            ExitCode::from(NOT_STARTED_EXIT_CODE)
        }
    }
}

/// Replaces this process with the command on Unix, so the memory of the
/// plan step (several hundred MB on a large project) is not held during the
/// test run, and the exit status and the signals are the ones of the
/// command. Returns only when the command does not start.
#[cfg(unix)]
fn start(mut process: Command) -> std::io::Result<ExitStatus> {
    use std::os::unix::process::CommandExt as _;
    Err(process.exec())
}

/// Runs the command as a child and waits for it.
#[cfg(not(unix))]
fn start(mut process: Command) -> std::io::Result<ExitStatus> {
    process.status()
}

/// The human line of a run that found the facts of a test run.
#[cfg(any(feature = "mutation", test))]
pub fn human_line(test_run: &MutationTestRunFactsOutput) -> String {
    if let Some(reason) = &test_run.refused {
        let mut line = format!(
            "Test run: the facts of the test step were not used ({reason}), so the run did its own dry run."
        );
        if let Some(known) = test_run_reason(reason) {
            let _ = write!(line, "\n  hint: {}; {}.", known.cause, known.action);
        }
        return line;
    }
    let files = test_run.used.saturating_add(test_run.fell_back);
    let mut line = format!(
        "Test run: {} of {files} test {} took their dry-run facts from the test step.",
        test_run.used,
        if files == 1 { "file" } else { "files" },
    );
    if let Some((reason, count)) = test_run
        .fallback_reasons
        .iter()
        .max_by_key(|(reason, count)| (**count, std::cmp::Reverse(reason.as_str())))
    {
        let _ = write!(line, " Most common fallback: {reason} ({count}).");
    }
    line
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn output(
        used: usize,
        reasons: &[(&str, usize)],
        refused: Option<&str>,
    ) -> MutationTestRunFactsOutput {
        let fallback_reasons: BTreeMap<String, usize> = reasons
            .iter()
            .map(|(reason, count)| ((*reason).to_owned(), *count))
            .collect();
        MutationTestRunFactsOutput {
            used,
            fell_back: fallback_reasons.values().sum(),
            fallback_reasons,
            refused: refused.map(str::to_owned),
        }
    }

    #[test]
    fn the_line_counts_the_files_that_came_from_the_test_run() {
        assert_eq!(
            human_line(&output(7, &[], None)),
            "Test run: 7 of 7 test files took their dry-run facts from the test step."
        );
        assert_eq!(
            human_line(&output(
                3,
                &[("failed-test", 1), ("not-in-test-run", 2)],
                None
            )),
            "Test run: 3 of 6 test files took their dry-run facts from the test step. Most common fallback: not-in-test-run (2)."
        );
    }

    #[test]
    fn counts_of_a_hostile_report_do_not_overflow() {
        let mut test_run = output(usize::MAX, &[], None);
        test_run.fell_back = 1;
        assert!(human_line(&test_run).contains(&format!("of {} test files", usize::MAX)));
    }

    #[test]
    fn a_refused_test_run_names_its_reason() {
        assert_eq!(
            human_line(&output(0, &[("isolate-false", 1)], Some("isolate-false"))),
            "Test run: the facts of the test step were not used (isolate-false), so the run did its own dry run.\n  hint: the config sets isolate: false, so module state crosses test files; no fix; do not wrap such a test step."
        );
    }
}
