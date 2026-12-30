//! `--json-file <PATH>`: write the JSON report of the run to a file, while
//! stdout keeps the output of `--format`.
//!
//! Before dispatch, [`arm`] creates the file empty. A path that cannot be
//! written then fails the run before the analysis, and a report of an earlier
//! run does not stay in the file when this run writes none.
//!
//! The command that owns the report calls [`write()`] with the renderer of its
//! `--format json` output. The first call takes the request. A bare run and
//! `audit` call [`write()`] before they print their sections, so a section
//! printer that calls [`write()`] later writes nothing.
//!
//! [`finish`] changes the exit code to 2 when the write failed, or when the
//! run reached its end and no command wrote the report. [`settle`] corrects
//! the `exit_code` in the file when a later step fails the run.

use std::fs::File;
use std::hash::Hasher as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;

use fallow_engine::write_guard::{self, WriteTarget};
use fallow_output::host::error_emit::write_stderr_line;

use crate::exit_codes::{EXIT_INVALID_INPUT, exit_invalid_input};
use crate::json_style::JsonStyle;

struct Request {
    path: PathBuf,
    style: JsonStyle,
    quiet: bool,
    /// The open device or named pipe. The reader of a pipe sees the end of
    /// the file when the last writer closes it, so a second open for the
    /// report would find no reader.
    stream: Option<File>,
}

enum State {
    Idle,
    Armed(Request),
    /// The report is in a regular file, which [`settle`] can correct.
    Written(Request, Fingerprint),
    Failed,
}

/// The length and the hash of the report that this run wrote.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fingerprint(usize, u64);

impl Fingerprint {
    fn of(bytes: &[u8]) -> Self {
        let mut hasher = rustc_hash::FxHasher::default();
        hasher.write(bytes);
        Self(bytes.len(), hasher.finish())
    }
}

static STATE: Mutex<State> = Mutex::new(State::Idle);

fn lock() -> std::sync::MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Create the file of `--json-file` empty and record the request.
///
/// The file is always the full document: `--lean` styles stdout only,
/// because `fallow report --from` refuses a lean document. `--pretty`
/// indents the file.
///
/// # Errors
///
/// Returns the message for the user when the file or its directory cannot be
/// created.
pub fn arm(path: &Path, pretty: bool, quiet: bool) -> Result<(), String> {
    match write_guard::create_file(path, WriteTarget::Path) {
        Ok(file) => {
            *lock() = State::Armed(Request {
                path: path.to_path_buf(),
                style: if pretty {
                    JsonStyle::Pretty
                } else {
                    JsonStyle::Compact
                },
                quiet,
                stream: file
                    .metadata()
                    .is_ok_and(|metadata| !metadata.is_file())
                    .then_some(file),
            });
            Ok(())
        }
        Err(error) if error.is_directory() => Err(format!(
            "failed to create the directory of {} for --json-file: {error}",
            path.display()
        )),
        Err(error) => Err(format!(
            "failed to create {} for --json-file: {error}",
            path.display()
        )),
    }
}

/// Render the JSON report with `render` and write it to the file of
/// `--json-file`. Does nothing when the run has no request, or when an
/// earlier call took it.
///
/// `render` is the `--format json` renderer of the command. It writes through
/// the report sink, which [`crate::report::sink::capture`] collects, so the
/// file holds the same bytes that `--format json` prints.
///
/// The code that `render` returns says only whether the report rendered. A
/// gate code belongs in the document and in the result of the command, not
/// here: every other code than 0 leaves the file empty.
pub fn write(render: impl FnOnce(JsonStyle) -> ExitCode) {
    let state = std::mem::replace(&mut *lock(), State::Idle);
    let mut request = match state {
        State::Armed(request) => request,
        other => {
            *lock() = other;
            return;
        }
    };
    let is_stream = request.stream.is_some();
    let (document, code) = render_with_run_id(|| render(request.style));
    let result = if code == ExitCode::SUCCESS && !document.is_empty() {
        write_document(&mut request, &document)
    } else {
        Err(io::Error::other("the JSON report could not be rendered"))
    };
    match result {
        Ok(()) => {
            if !request.quiet {
                write_stderr_line(format_args!(
                    "JSON report written to {}",
                    request.path.display()
                ));
            }
            if !is_stream {
                let fingerprint = Fingerprint::of(document.as_bytes());
                *lock() = State::Written(request, fingerprint);
            }
        }
        // A reader that closes its pipe early got what it wanted, as on stdout.
        Err(error) if is_stream && error.kind() == io::ErrorKind::BrokenPipe => {}
        Err(message) => {
            write_stderr_line(format_args!(
                "Error: failed to write {} for --json-file: {message}",
                request.path.display()
            ));
            // The report on stdout prints after this write and carries the
            // exit code of the run.
            crate::requests::unwritten_report_file();
            *lock() = State::Failed;
        }
    }
}

fn write_document(request: &mut Request, document: &str) -> io::Result<()> {
    match request.stream.take() {
        Some(mut stream) => stream
            .write_all(document.as_bytes())
            .and_then(|()| stream.flush()),
        None => write_guard::replace_file(&request.path, document.as_bytes(), WriteTarget::Path)
            .map_err(io::Error::from),
    }
}

/// Capture the output of `render` with an analysis run ID in place.
///
/// A run with `--format json` has a run ID for `_meta.telemetry`. Another
/// run gets one only for the file, so the output on stdout of that run does
/// not change.
fn render_with_run_id(render: impl FnOnce() -> ExitCode) -> (String, ExitCode) {
    let has_run_id = crate::output_runtime::telemetry_analysis_run_id().is_some();
    if !has_run_id {
        crate::output_runtime::set_telemetry_analysis_run_id(Some(
            fallow_output::host::new_analysis_run_id(),
        ));
    }
    let captured = crate::report::sink::capture(render);
    if !has_run_id {
        crate::output_runtime::set_telemetry_analysis_run_id(None);
    }
    captured
}

/// [`write()`] for a command whose renderer returns the JSON text. A renderer
/// error is printed on stderr.
pub fn write_rendered(render: impl FnOnce(JsonStyle) -> Result<String, String>) {
    write(|style| match render(style) {
        Ok(json) => {
            crate::report::sink::write_fmt_line(format_args!("{json}"));
            ExitCode::SUCCESS
        }
        Err(message) => {
            errln!("Error: {message}");
            exit_invalid_input()
        }
    });
}

/// The exit code of the run after the `--json-file` request.
///
/// A failed write gives exit code 2. A request that no command took gives
/// exit code 2 too, unless the run already failed with exit code 2 and
/// printed its own error.
pub fn finish(code: ExitCode) -> ExitCode {
    let state = std::mem::replace(&mut *lock(), State::Idle);
    match state {
        written @ State::Written(..) => {
            *lock() = written;
            code
        }
        State::Failed => exit_invalid_input(),
        State::Armed(request) if code != exit_invalid_input() => {
            errln!(
                "Error: this run printed no JSON report, so --json-file {} is empty. Remove the options that replace the report, such as a trace option.",
                request.path.display()
            );
            exit_invalid_input()
        }
        State::Idle | State::Armed(_) => code,
    }
}

/// Make the `exit_code` in the file agree with `code`, the exit code of the
/// process, and return `code`.
///
/// The file is complete before the run writes its other output. A failed
/// write of `--output-file`, of a pull request file or of stdout then gives
/// exit code 2 after the report recorded the result of the gates. When the
/// correction fails too, the file becomes empty, so a reader cannot take it
/// for the report of a passed run.
///
/// Another process can replace the file while this run prints its report. A
/// file without the bytes of this run stays as it is.
pub fn settle(code: ExitCode) -> ExitCode {
    let state = std::mem::replace(&mut *lock(), State::Idle);
    if code == exit_invalid_input()
        && let State::Written(request, fingerprint) = state
        && let Some(text) = read_own_report(&request.path, fingerprint)
        && let Err(error) = record_failed_run(&request, &text)
    {
        let emptied = write_guard::create_file(&request.path, WriteTarget::Path).is_ok();
        write_stderr_line(format_args!(
            "Error: failed to record exit code 2 in {} for --json-file: {error}.{}",
            request.path.display(),
            if emptied {
                " The file is now empty."
            } else {
                " Do not use the file."
            }
        ));
    }
    code
}

/// The content of the file when it still is the report of this run. The check
/// for a regular file comes first, because a read of a named pipe waits.
fn read_own_report(path: &Path, fingerprint: Fingerprint) -> Option<Vec<u8>> {
    let is_file = std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file());
    is_file
        .then(|| std::fs::read(path).ok())
        .flatten()
        .filter(|bytes| Fingerprint::of(bytes) == fingerprint)
}

fn record_failed_run(request: &Request, report: &[u8]) -> io::Result<()> {
    let mut document: serde_json::Value =
        serde_json::from_slice(report).map_err(io::Error::from)?;
    let failed = serde_json::Value::from(EXIT_INVALID_INPUT);
    match document.get_mut("exit_code") {
        Some(recorded) if *recorded != failed => *recorded = failed,
        _ => return Ok(()),
    }
    let mut text = request
        .style
        .serialize_document(&document)
        .map_err(io::Error::from)?;
    text.push('\n');
    write_guard::replace_file(&request.path, text.as_bytes(), WriteTarget::Path)
        .map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`arm`] and [`write()`] change the process-wide request, the telemetry
    /// run ID and the incomplete-run flag. Other tests read this state and can
    /// take the request, so each test that arms a request runs alone.
    fn runs_alone(test: &str) -> bool {
        crate::isolated_test::is_isolated_child(&format!("json_file::tests::{test}"))
    }

    #[test]
    fn first_write_takes_the_request_and_a_later_write_does_nothing() {
        if !runs_alone("first_write_takes_the_request_and_a_later_write_does_nothing") {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested/report.json");
        arm(&path, false, true).expect("arm");
        assert_eq!(std::fs::read_to_string(&path).expect("created"), "");

        write(|style| {
            assert_eq!(style, JsonStyle::Compact);
            crate::report::sink::write_fmt_line(format_args!("{{\"first\":true}}"));
            ExitCode::SUCCESS
        });
        write(|_| panic!("a taken request does not render again"));

        assert_eq!(
            std::fs::read_to_string(&path).expect("written"),
            "{\"first\":true}\n"
        );
        assert_eq!(
            finish(crate::exit_codes::exit_gate_failed()),
            crate::exit_codes::exit_gate_failed()
        );
    }

    #[test]
    fn pretty_selects_the_pretty_style() {
        if !runs_alone("pretty_selects_the_pretty_style") {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        arm(&dir.path().join("report.json"), true, true).expect("arm");
        write(|style| {
            assert_eq!(style, JsonStyle::Pretty);
            crate::report::sink::write_fmt_line(format_args!("{{}}"));
            ExitCode::SUCCESS
        });
        assert_eq!(finish(ExitCode::SUCCESS), ExitCode::SUCCESS);
    }

    #[test]
    fn a_failed_render_gives_exit_code_2() {
        if !runs_alone("a_failed_render_gives_exit_code_2") {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        arm(&dir.path().join("report.json"), false, true).expect("arm");
        write(|_| exit_invalid_input());
        assert_eq!(finish(ExitCode::SUCCESS), exit_invalid_input());
    }

    #[test]
    fn a_request_that_no_command_took_gives_exit_code_2() {
        if !runs_alone("a_request_that_no_command_took_gives_exit_code_2") {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        arm(&dir.path().join("report.json"), false, true).expect("arm");
        assert_eq!(
            finish(crate::exit_codes::exit_gate_failed()),
            exit_invalid_input()
        );

        arm(&dir.path().join("report.json"), false, true).expect("arm");
        assert_eq!(finish(exit_invalid_input()), exit_invalid_input());
        assert_eq!(finish(ExitCode::SUCCESS), ExitCode::SUCCESS);
    }

    #[test]
    fn a_parent_that_is_a_file_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "x").expect("write");
        let error = arm(&blocker.join("report.json"), false, true).expect_err("refused");
        assert!(error.contains("for --json-file"), "{error}");
        assert_eq!(finish(ExitCode::SUCCESS), ExitCode::SUCCESS);
    }
}
