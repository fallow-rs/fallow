//! Human and JSON errors for command hosts.

use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use super::JsonStyle;
use crate::OutputFormat;
use crate::exit_code::{ErrorExitCode, INVALID_INPUT};

static EXIT_PENDING: OnceLock<fn() -> bool> = OnceLock::new();

/// Install the host signal check once at startup.
pub fn set_exit_pending(check: fn() -> bool) {
    let _ = EXIT_PENDING.set(check);
}

fn exit_pending() -> bool {
    EXIT_PENDING.get().is_some_and(|check| check())
}

/// Each error is printed.
const PRINT_EACH: u8 = 0;
/// The next error is printed, and the errors after it are not.
const PRINT_NEXT: u8 = 1;
/// An error was printed, so no other error is printed.
const PRINTED: u8 = 2;

static ERROR_OUTPUT: AtomicU8 = AtomicU8::new(PRINT_EACH);

/// While this value lives, the process prints one error.
///
/// Use it around two passes that run at the same time: the head and the base of
/// `fallow audit`, or the dead-code and the duplication pass of a combined run.
/// One cause can fail both passes, and each pass reports it. Two JSON documents
/// on stdout are not valid JSON, so only the first error is printed.
#[must_use = "the limit ends when this value is dropped"]
pub struct SingleError(());

impl SingleError {
    /// Start the limit: the process prints the next error only.
    pub fn start() -> Self {
        ERROR_OUTPUT.store(PRINT_NEXT, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for SingleError {
    fn drop(&mut self) {
        ERROR_OUTPUT.store(PRINT_EACH, Ordering::SeqCst);
    }
}

/// True when an emitter must print nothing: a signal handler ends the process,
/// or a [`SingleError`] already let its one error through.
fn silenced() -> bool {
    exit_pending()
        || ERROR_OUTPUT.compare_exchange(PRINT_NEXT, PRINTED, Ordering::SeqCst, Ordering::SeqCst)
            == Err(PRINTED)
}

/// Emit an error as structured JSON on stdout when `--format json` is active,
/// then return the given exit code. For non-JSON formats, emit to stderr as usual.
///
/// Each emitter prints nothing while a signal handler ends the process: the
/// error then comes from the signal (a killed child), and the process exits
/// with `128 + signum`.
pub fn emit_error(message: &str, exit_code: ErrorExitCode, output: OutputFormat) -> ExitCode {
    emit_error_with_style(message, exit_code, output, requested_json_style())
}

/// Emit an error with exit code 2 ([`INVALID_INPUT`]): the input was not
/// valid, or the run could not complete.
pub fn emit_input_error(message: &str, output: OutputFormat) -> ExitCode {
    emit_error(message, INVALID_INPUT, output)
}

/// Emit an error with exit code 2 ([`INVALID_INPUT`]) in the given JSON style.
pub fn emit_input_error_with_style(
    message: &str,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    emit_error_with_style(message, INVALID_INPUT, output, json_style)
}

/// Read the JSON style before argument parsing completes.
pub fn requested_json_style() -> JsonStyle {
    if std::env::args_os().any(|arg| arg == "--pretty") {
        JsonStyle::Pretty
    } else {
        JsonStyle::Compact
    }
}

/// Preserve the error code and remediation hint in JSON. In human output,
/// print the hint on a separate line after the message.
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "structured error emission for CLI surfaces"
)]
pub fn emit_programmatic_error(
    error: &crate::ProgrammaticError,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    if silenced() {
        return ExitCode::from(error.exit_code);
    }
    if matches!(output, OutputFormat::Json) {
        let error_obj = crate::ErrorOutput::new(&error.message, error.exit_code)
            .with_code(error.code.clone())
            .with_help(error.help.clone());
        if let Ok(json) = json_style.serialize(&error_obj) {
            println!("{json}");
        }
    } else if let Some(help) = &error.help {
        eprintln!("Error: {}\n  hint: {help}", error.message);
    } else {
        eprintln!("Error: {}", error.message);
    }
    ExitCode::from(error.exit_code)
}

/// Emit a failure together with the remedy for it.
///
/// The same shape [`emit_programmatic_error`] uses, for the call sites that
/// have a hint in hand but no [`crate::ProgrammaticError`]: JSON callers
/// read the remedy off `help`, human callers get it on its own `hint:` line
/// instead of one long sentence that soft-wraps.
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "structured error emission for CLI surfaces"
)]
pub fn emit_error_with_hint(
    message: &str,
    hint: &str,
    exit_code: ErrorExitCode,
    output: OutputFormat,
) -> ExitCode {
    if silenced() {
        return ExitCode::from(exit_code);
    }
    if matches!(output, OutputFormat::Json) {
        let error_obj =
            crate::ErrorOutput::new(message, exit_code.get()).with_help(Some(hint.to_string()));
        if let Ok(json) = requested_json_style().serialize(&error_obj) {
            println!("{json}");
        }
    } else {
        eprintln!("Error: {message}\n  hint: {hint}");
    }
    ExitCode::from(exit_code)
}

/// Emit an error in the selected JSON style.
pub fn emit_error_with_style(
    message: &str,
    exit_code: ErrorExitCode,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    emit_coded_error_with_style(message, None, exit_code, output, json_style)
}

/// [`emit_error_with_style`] with the stable machine-readable `code` of the
/// error document. Human output prints only the message.
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "structured error emission for CLI surfaces"
)]
pub fn emit_coded_error_with_style(
    message: &str,
    code: Option<&str>,
    exit_code: ErrorExitCode,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    if silenced() {
        return ExitCode::from(exit_code);
    }
    if matches!(output, OutputFormat::Json) {
        let error_obj =
            crate::ErrorOutput::new(message, exit_code.get()).with_code(code.map(str::to_owned));
        if let Ok(json) = json_style.serialize(&error_obj) {
            println!("{json}");
        }
    } else {
        eprintln!("Error: {message}");
    }
    ExitCode::from(exit_code)
}
