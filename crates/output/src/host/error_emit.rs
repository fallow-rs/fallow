//! Human and JSON errors for command hosts.

use std::process::ExitCode;
use std::sync::{Mutex, OnceLock, PoisonError};

pub use fallow_report_protocol::InfoKind;
use fallow_report_protocol::InfoOutput;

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

/// The errors that a [`SingleError`] let through.
enum ErrorLimit {
    /// No limit: each error is printed as it is.
    Off,
    /// The limit is on, and no error was printed yet.
    NoError,
    /// The limit is on, and the error with this message was printed.
    Printed(String),
}

static ERROR_LIMIT: Mutex<ErrorLimit> = Mutex::new(ErrorLimit::Off);

/// While this value lives, stdout gets one JSON error document, because two
/// documents are not valid JSON.
///
/// Use it around two passes that can both fail: the head and the base of
/// `fallow audit`, or the dead-code and the duplication pass of a combined run.
/// An error with the message of the first error is not printed: one cause can
/// fail both passes. Another error is printed as text on stderr.
#[must_use = "the limit ends when this value is dropped"]
pub struct SingleError(());

impl SingleError {
    /// Start the limit for the two passes.
    pub fn start() -> Self {
        set_limit(ErrorLimit::NoError);
        Self(())
    }
}

impl Drop for SingleError {
    fn drop(&mut self) {
        set_limit(ErrorLimit::Off);
    }
}

fn set_limit(limit: ErrorLimit) {
    *ERROR_LIMIT.lock().unwrap_or_else(PoisonError::into_inner) = limit;
}

/// Where an emitter prints its error.
enum ErrorTarget {
    /// A JSON document on stdout.
    Json,
    /// Text on stderr.
    Text,
    /// Nowhere: a signal handler ends the process, or the error repeats the
    /// first error of a [`SingleError`].
    Nothing,
}

fn error_target(message: &str, output: OutputFormat) -> ErrorTarget {
    if exit_pending() {
        return ErrorTarget::Nothing;
    }
    let mut limit = ERROR_LIMIT.lock().unwrap_or_else(PoisonError::into_inner);
    match &*limit {
        ErrorLimit::Printed(first) if first == message => return ErrorTarget::Nothing,
        ErrorLimit::Printed(_) => return ErrorTarget::Text,
        ErrorLimit::NoError => *limit = ErrorLimit::Printed(message.to_owned()),
        ErrorLimit::Off => {}
    }
    if matches!(output, OutputFormat::Json) {
        ErrorTarget::Json
    } else {
        ErrorTarget::Text
    }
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

/// Write one line to stderr without a panic when stderr is closed or full.
pub fn write_stderr_line(args: std::fmt::Arguments<'_>) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr().lock(), "{args}");
}

/// Preserve the error code and remediation hint in JSON. In human output,
/// print the hint on a separate line after the message.
pub fn emit_programmatic_error(
    error: &crate::ProgrammaticError,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    match error_target(&error.message, output) {
        ErrorTarget::Nothing => {}
        ErrorTarget::Json => {
            let error_obj = crate::ErrorOutput::new(&error.message, error.exit_code)
                .with_code(error.code.clone())
                .with_help(error.help.clone());
            if let Ok(json) = json_style.serialize(&error_obj) {
                super::sink::stdoutln!("{json}");
            }
        }
        ErrorTarget::Text => {
            if let Some(help) = &error.help {
                write_stderr_line(format_args!("Error: {}\n  hint: {help}", error.message));
            } else {
                write_stderr_line(format_args!("Error: {}", error.message));
            }
        }
    }
    ExitCode::from(error.exit_code)
}

/// Emit a failure together with the remedy for it.
///
/// The same shape [`emit_programmatic_error`] uses, for the call sites that
/// have a hint in hand but no [`crate::ProgrammaticError`]: JSON callers
/// read the remedy off `help`, human callers get it on its own `hint:` line
/// instead of one long sentence that soft-wraps.
pub fn emit_error_with_hint(
    message: &str,
    hint: &str,
    exit_code: ErrorExitCode,
    output: OutputFormat,
) -> ExitCode {
    match error_target(message, output) {
        ErrorTarget::Nothing => {}
        ErrorTarget::Json => {
            let error_obj =
                crate::ErrorOutput::new(message, exit_code.get()).with_help(Some(hint.to_string()));
            if let Ok(json) = requested_json_style().serialize(&error_obj) {
                super::sink::stdoutln!("{json}");
            }
        }
        ErrorTarget::Text => {
            write_stderr_line(format_args!("Error: {message}\n  hint: {hint}"));
        }
    }
    ExitCode::from(exit_code)
}

/// Write the text of `--help` or `--version` as a JSON success document.
pub fn emit_info_with_style(kind: InfoKind, message: &str, json_style: JsonStyle) -> ExitCode {
    match json_style.serialize(&InfoOutput::new(kind, message)) {
        Ok(json) => {
            super::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => emit_input_error_with_style(
            &format!("failed to serialize the output: {error}"),
            OutputFormat::Json,
            json_style,
        ),
    }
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
pub fn emit_coded_error_with_style(
    message: &str,
    code: Option<&str>,
    exit_code: ErrorExitCode,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    match error_target(message, output) {
        ErrorTarget::Nothing => {}
        ErrorTarget::Json => {
            let error_obj = crate::ErrorOutput::new(message, exit_code.get())
                .with_code(code.map(str::to_owned));
            if let Ok(json) = json_style.serialize(&error_obj) {
                super::sink::stdoutln!("{json}");
            }
        }
        ErrorTarget::Text => {
            write_stderr_line(format_args!("Error: {message}"));
        }
    }
    ExitCode::from(exit_code)
}
