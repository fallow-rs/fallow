use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use fallow_config::OutputFormat;

use crate::exit_codes::{ErrorExitCode, INVALID_INPUT};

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
    if crate::signal::exit_pending() {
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
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    emit_error_with_style(message, INVALID_INPUT, output, json_style)
}

pub fn requested_json_style() -> crate::json_style::JsonStyle {
    if std::env::args_os().any(|arg| arg == "--pretty") {
        crate::json_style::JsonStyle::Pretty
    } else {
        crate::json_style::JsonStyle::Compact
    }
}

/// Emit a structured API failure without flattening it into a message string.
///
/// A [`fallow_api::ProgrammaticError`] already carries the stable `code` and
/// the remediation `help` an agent needs; routing it through [`emit_error`]
/// dropped both and left the caller parsing prose. JSON callers get all three
/// fields, human callers get the message with the hint appended. The style is
/// a parameter rather than sniffed from argv because every programmatic-error
/// call site already has it in hand.
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "structured error emission for CLI surfaces"
)]
pub fn emit_programmatic_error(
    error: &fallow_api::ProgrammaticError,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    match error_target(&error.message, output) {
        ErrorTarget::Nothing => {}
        ErrorTarget::Json => {
            let error_obj = fallow_output::ErrorOutput::new(&error.message, error.exit_code)
                .with_code(error.code.clone())
                .with_help(error.help.clone());
            if let Ok(json) = json_style.serialize(&error_obj) {
                println!("{json}");
            }
        }
        ErrorTarget::Text => {
            if let Some(help) = &error.help {
                eprintln!("Error: {}\n  hint: {help}", error.message);
            } else {
                eprintln!("Error: {}", error.message);
            }
        }
    }
    ExitCode::from(error.exit_code)
}

/// Emit a failure together with the remedy for it.
///
/// The same shape [`emit_programmatic_error`] uses, for the call sites that
/// have a hint in hand but no [`fallow_api::ProgrammaticError`]: JSON callers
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
    match error_target(message, output) {
        ErrorTarget::Nothing => {}
        ErrorTarget::Json => {
            let error_obj = fallow_output::ErrorOutput::new(message, exit_code.get())
                .with_help(Some(hint.to_string()));
            if let Ok(json) = requested_json_style().serialize(&error_obj) {
                println!("{json}");
            }
        }
        ErrorTarget::Text => {
            eprintln!("Error: {message}\n  hint: {hint}");
        }
    }
    ExitCode::from(exit_code)
}

pub fn emit_error_with_style(
    message: &str,
    exit_code: ErrorExitCode,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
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
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    match error_target(message, output) {
        ErrorTarget::Nothing => {}
        ErrorTarget::Json => {
            let error_obj = fallow_output::ErrorOutput::new(message, exit_code.get())
                .with_code(code.map(str::to_owned));
            if let Ok(json) = json_style.serialize(&error_obj) {
                println!("{json}");
            }
        }
        ErrorTarget::Text => {
            eprintln!("Error: {message}");
        }
    }
    ExitCode::from(exit_code)
}

#[cfg(not(feature = "network"))]
pub fn network_required(output: OutputFormat) -> ExitCode {
    emit_error_with_hint(
        "This build does not support network operations.",
        "Rebuild `fallow-cli` with `--features network`.",
        crate::exit_codes::INVALID_INPUT,
        output,
    )
}

#[cfg(not(feature = "coverage"))]
pub fn coverage_required(output: OutputFormat) -> ExitCode {
    emit_error_with_hint(
        "This build does not support runtime coverage, licenses or Fallow Cloud.",
        "Rebuild `fallow-cli` with `--features coverage`.",
        crate::exit_codes::INVALID_INPUT,
        output,
    )
}
