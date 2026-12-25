//! Report output for a command host.
//!
//! The `outln!` macro writes reports to stdout by default. A host that
//! accepts `--output-file` calls [`set_file_sink`] once before dispatch to
//! redirect reports for the process. Progress messages, errors and file
//! confirmations stay on stderr. Check [`is_redirected`] before writing
//! interactive hints or headers to the report.
//!
//! A parent process can make the stdout pipe non-blocking (Bun does this,
//! issue #3276). On `WouldBlock`, the sink waits until stdout is writable
//! and writes the remaining bytes. A closed reader (`BrokenPipe`) stops
//! further stdout output without an error. The sink keeps any other stdout
//! write error, and [`finish_stdout`] returns exit code 2 at the end of the run.

use crate::exit_code::exit_invalid_input;
use fallow_io::staged_file::StagedFile;
use std::fmt;
use std::io::{self, BufWriter, Write};
#[cfg(not(any(test, feature = "testing")))]
use std::sync::Mutex;

struct SinkInner {
    /// `Some` once `--output-file` redirected output. `None` means stdout.
    file: Option<BufWriter<StagedFile>>,
    /// First write error seen against the file sink, surfaced by [`flush`] so a
    /// truncated / failed write does not masquerade as a successful report.
    error: Option<io::Error>,
    /// Whether any report content was written to the file sink. Lets the caller
    /// suppress the "Report written" confirmation when a command errored out
    /// before rendering anything (the error went to stdout, the file is empty).
    wrote: bool,
    /// Whether a report renderer completed for the current run, even when the
    /// rendered report has zero lines (for example `--format compact` with no
    /// findings and a failed parse-error gate).
    rendered: bool,
    /// State of stdout after the last report write.
    stdout: StdoutState,
    /// `Some` while [`capture`] collects report content. Takes precedence over
    /// the file sink and stdout.
    capture: Option<Vec<u8>>,
}

/// Result of the stdout writes so far.
enum StdoutState {
    /// All writes succeeded.
    Open,
    /// The reader closed the pipe. The sink drops further output without an
    /// error, so `fallow ... | head` stays clean.
    Closed,
    /// A write failed with an error other than `BrokenPipe`. The sink drops
    /// further output, and [`finish_stdout`] reports the error.
    Failed(io::Error),
}

const EMPTY_SINK: SinkInner = SinkInner {
    file: None,
    error: None,
    wrote: false,
    rendered: false,
    stdout: StdoutState::Open,
    capture: None,
};

#[cfg(not(any(test, feature = "testing")))]
fn with_sink<R>(f: impl FnOnce(&mut SinkInner) -> R) -> R {
    static SINK: Mutex<SinkInner> = Mutex::new(EMPTY_SINK);
    let mut inner = SINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut inner)
}

// Concurrent tests can print unrelated reports while a test captures or
// redirects its own output. Give each test thread a separate writer (#6727).
#[cfg(any(test, feature = "testing"))]
fn with_sink<R>(f: impl FnOnce(&mut SinkInner) -> R) -> R {
    thread_local! {
        static SINK: std::cell::RefCell<SinkInner> = const { std::cell::RefCell::new(EMPTY_SINK) };
    }
    SINK.with_borrow_mut(f)
}

/// Redirect all subsequent report content to `file`. Call once, before any
/// rendering. Also resets any prior sticky write error.
pub fn set_file_sink(file: StagedFile) {
    with_sink(|inner| {
        inner.file = Some(BufWriter::new(file));
        inner.error = None;
        inner.wrote = false;
        inner.rendered = false;
    });
}

/// Whether report content is currently being redirected to a file. Used to gate
/// interactive terminal chrome that must not land in the file.
pub fn is_redirected() -> bool {
    with_sink(|inner| inner.file.is_some())
}

/// Whether any report content was written to the file sink. False when stdout
/// was the target, or when a command errored before rendering anything.
pub fn wrote() -> bool {
    with_sink(|inner| inner.wrote)
}

/// Record that a report renderer completed, even if it emitted zero bytes.
pub fn mark_rendered() {
    with_sink(|inner| inner.rendered = true);
}

/// Whether a report renderer recorded completion for the current run.
pub fn rendered() -> bool {
    with_sink(|inner| inner.rendered)
}

/// Discard the staged file sink without committing any content, leaving the
/// destination as it was before the run. No-op when writing to stdout.
pub fn discard() {
    with_sink(|inner| {
        inner.error = None;
        inner.wrote = false;
        inner.rendered = false;
        if let Some(mut writer) = inner.file.take() {
            writer.get_mut().discard();
        }
    });
}

/// Commit the file sink and surface the first write error, if any. No-op (Ok)
/// when writing to stdout. Call after rendering, before the confirmation.
///
/// After a write error, the file stays as it was before the report.
pub fn flush() -> io::Result<()> {
    with_sink(|inner| {
        let error = inner.error.take();
        let Some(writer) = inner.file.as_mut() else {
            return error.map_or(Ok(()), Err);
        };
        let result = error
            .map_or_else(|| writer.flush(), Err)
            .and_then(|()| writer.get_mut().commit());
        if result.is_err() {
            writer.get_mut().discard();
        }
        result
    })
}

/// Stream a line of report content directly to the active sink (capture
/// buffer, file sink, or buffered retrying stdout) followed by a trailing
/// newline.
///
/// Avoids materializing a full serialized `String` in memory for large JSON
/// reports while preserving `--output-file`, `--json-file` capture,
/// non-blocking pipe retries, and `BrokenPipe` handling.
///
/// # Errors
///
/// Propagates any error returned by `write`.
pub fn write_streamed_line<E>(
    write: impl FnOnce(&mut dyn Write) -> Result<(), E>,
) -> Result<(), E> {
    with_sink(|inner| write_streamed_line_to(inner, write))
}

fn write_streamed_line_to<E>(
    inner: &mut SinkInner,
    write: impl FnOnce(&mut dyn Write) -> Result<(), E>,
) -> Result<(), E> {
    if let Some(buffer) = inner.capture.as_mut() {
        let start = buffer.len();
        if let Err(error) = write(buffer) {
            buffer.truncate(start);
            return Err(error);
        }
        buffer.push(b'\n');
        return Ok(());
    }
    if inner.error.is_some() {
        return Ok(());
    }
    if inner.file.is_some() {
        let mut file_error: Option<io::Error> = None;
        let mut flushed_any = false;
        let result = {
            let Some(file_writer) = inner.file.as_mut() else {
                return Ok(());
            };
            let mut adapter = StickyWriter {
                inner: file_writer,
                error: &mut file_error,
            };
            let mut chunked = AbortableChunkWriter::new(&mut adapter, &mut flushed_any);
            let res = write(&mut chunked);
            if res.is_ok() {
                let _ = chunked.write_all(b"\n");
                let _ = chunked.flush();
            }
            res
        };
        if result.is_ok() || flushed_any {
            inner.wrote = true;
        }
        if let Some(error) = file_error {
            inner.error = Some(error);
        }
        return result;
    }
    if !matches!(inner.stdout, StdoutState::Open) {
        return Ok(());
    }
    {
        let stdout = io::stdout();
        let mut retrying = RetryingStdoutWriter {
            handle: stdout.lock(),
            state: &mut inner.stdout,
        };
        let mut flushed_any = false;
        let mut chunked = AbortableChunkWriter::new(&mut retrying, &mut flushed_any);
        let res = write(&mut chunked);
        if res.is_ok() {
            let _ = chunked.write_all(b"\n");
            let _ = chunked.flush();
        }
        res
    }
}

const STREAM_CHUNK_CAPACITY: usize = 64 * 1024;

/// Buffered writer that drops unflushed bytes without writing to the inner
/// writer if dropped before [`Write::flush`] is called.
struct AbortableChunkWriter<'a, W> {
    inner: &'a mut W,
    buf: Vec<u8>,
    flushed_any: &'a mut bool,
}

impl<'a, W: Write> AbortableChunkWriter<'a, W> {
    fn new(inner: &'a mut W, flushed_any: &'a mut bool) -> Self {
        Self {
            inner,
            buf: Vec::with_capacity(STREAM_CHUNK_CAPACITY),
            flushed_any,
        }
    }

    fn flush_buf(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        *self.flushed_any = true;
        let result = self.inner.write_all(&self.buf);
        self.buf.clear();
        result
    }
}

impl<W: Write> Write for AbortableChunkWriter<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buf.len() + data.len() > STREAM_CHUNK_CAPACITY {
            self.flush_buf()?;
            if data.len() >= STREAM_CHUNK_CAPACITY {
                *self.flushed_any = true;
                self.inner.write_all(data)?;
                return Ok(data.len());
            }
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buf()?;
        self.inner.flush()
    }
}

struct StickyWriter<'a, W> {
    inner: &'a mut W,
    error: &'a mut Option<io::Error>,
}

impl<W: Write> Write for StickyWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.error.is_some() {
            return Ok(buf.len());
        }
        match self.inner.write_all(buf) {
            Ok(()) => Ok(buf.len()),
            Err(error) => {
                *self.error = Some(error);
                Ok(buf.len())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.error.is_some() {
            return Ok(());
        }
        if let Err(error) = self.inner.flush() {
            *self.error = Some(error);
        }
        Ok(())
    }
}

struct RetryingStdoutWriter<'a> {
    handle: io::StdoutLock<'static>,
    state: &'a mut StdoutState,
}

impl Write for RetryingStdoutWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !matches!(self.state, StdoutState::Open) {
            return Ok(buf.len());
        }
        match write_chunk_retrying(&mut self.handle, buf, wait_until_stdout_writable) {
            Ok(()) => Ok(buf.len()),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                *self.state = StdoutState::Closed;
                Ok(buf.len())
            }
            Err(error) => {
                *self.state = StdoutState::Failed(error);
                Ok(buf.len())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if !matches!(self.state, StdoutState::Open) {
            return Ok(());
        }
        loop {
            match self.handle.flush() {
                Ok(()) => return Ok(()),
                Err(error) => match retry_or_fail(error, &wait_until_stdout_writable) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::BrokenPipe => {
                        *self.state = StdoutState::Closed;
                        return Ok(());
                    }
                    Err(err) => {
                        *self.state = StdoutState::Failed(err);
                        return Ok(());
                    }
                },
            }
        }
    }
}

/// Write a line of report content (a trailing newline is added). Routed to the
/// file sink when redirected, else stdout. Backs the `outln!` macro.
pub fn write_fmt_line(args: fmt::Arguments<'_>) {
    with_sink(|inner| write_line_to(inner, args));
}

fn write_line_to(inner: &mut SinkInner, args: fmt::Arguments<'_>) {
    if let Some(buffer) = inner.capture.as_mut() {
        buffer.extend_from_slice(fmt::format(args).as_bytes());
        buffer.push(b'\n');
        return;
    }
    if inner.error.is_some() {
        return;
    }
    let Some(writer) = inner.file.as_mut() else {
        write_stdout_line(inner, args);
        return;
    };
    let result = writeln!(writer, "{args}");
    inner.wrote = true;
    if let Err(error) = result {
        inner.error = Some(error);
    }
}

/// Run `render` and return the report content that it wrote through
/// `outln!`, instead of the file sink or stdout. Backs `--json-file`, which
/// writes the output of the `--format json` renderer of a command to its own
/// file.
pub fn capture<R>(render: impl FnOnce() -> R) -> (String, R) {
    let (bytes, value) = capture_bytes(render);
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    (text, value)
}

/// Collect raw report bytes, including the final newline, before UTF-8 conversion.
pub fn capture_bytes<R>(render: impl FnOnce() -> R) -> (Vec<u8>, R) {
    let previous = with_sink(|inner| inner.capture.replace(Vec::new()));
    let value = render();
    let bytes =
        with_sink(|inner| std::mem::replace(&mut inner.capture, previous)).unwrap_or_default();
    (bytes, value)
}

/// Write a line to stdout, also when `--output-file` is set. Backs the
/// `stdoutln!` macro for command output that does not use the file sink.
pub fn write_stdout_fmt_line(args: fmt::Arguments<'_>) {
    with_sink(|inner| write_stdout_line(inner, args));
}

/// Write `text` to stdout as it is, without an added newline. Like
/// `stdoutln!`, it handles a non-blocking pipe and a closed reader.
pub fn write_stdout_str(text: &str) {
    with_sink(|inner| write_stdout_bytes(inner, text.as_bytes()));
}

fn write_stdout_line(inner: &mut SinkInner, args: fmt::Arguments<'_>) {
    if !matches!(inner.stdout, StdoutState::Open) {
        return;
    }
    let mut line = fmt::format(args);
    line.push('\n');
    write_stdout_bytes(inner, line.as_bytes());
}

fn write_stdout_bytes(inner: &mut SinkInner, bytes: &[u8]) {
    if !matches!(inner.stdout, StdoutState::Open) {
        return;
    }
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    match write_all_retrying(&mut handle, bytes, wait_until_stdout_writable) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            inner.stdout = StdoutState::Closed;
        }
        Err(error) => inner.stdout = StdoutState::Failed(error),
    }
}

/// Write all of `buf` without flushing. On `WouldBlock`, call `wait` and try
/// again with the remaining bytes. Retry on `Interrupted`. Return any other
/// error.
fn write_chunk_retrying<W: Write>(
    writer: &mut W,
    mut buf: &[u8],
    wait: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    while !buf.is_empty() {
        match writer.write(buf) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => buf = &buf[written..],
            Err(error) => retry_or_fail(error, &wait)?,
        }
    }
    Ok(())
}

/// Write all of `buf` and flush `writer`. On `WouldBlock`, call `wait` and try
/// again with the remaining bytes. Retry on `Interrupted`. Return any other
/// error.
fn write_all_retrying<W: Write>(
    writer: &mut W,
    buf: &[u8],
    wait: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    write_chunk_retrying(writer, buf, &wait)?;
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(error) => retry_or_fail(error, &wait)?,
        }
    }
}

fn retry_or_fail(error: io::Error, wait: &impl Fn() -> io::Result<()>) -> io::Result<()> {
    match error.kind() {
        io::ErrorKind::Interrupted => Ok(()),
        io::ErrorKind::WouldBlock => wait(),
        _ => Err(error),
    }
}

/// Block until stdout accepts more bytes. A hang-up or an error on the fd also
/// ends the wait, so that the next write returns the real error.
#[cfg(unix)]
fn wait_until_stdout_writable() -> io::Result<()> {
    use rustix::event::{PollFd, PollFlags, poll};
    use std::os::fd::AsFd;

    let stdout = io::stdout();
    let fd = stdout.as_fd();
    let mut fds = [PollFd::new(&fd, PollFlags::OUT)];
    match poll(&mut fds, None) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
        Err(errno) => Err(errno.into()),
    }
}

/// A parent process on Windows does not give a non-blocking stdout pipe. If a
/// write still returns `WouldBlock`, wait a short time before the next try.
#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature matches the unix version, which can return a poll error"
)]
fn wait_until_stdout_writable() -> io::Result<()> {
    const RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(1);
    std::thread::sleep(RETRY_DELAY);
    Ok(())
}

/// Report a stdout write failure at the end of the run. A failed write gives
/// exit code 2 and a message on stderr, so that a cut-off report never looks
/// like a successful run. A closed reader keeps `code`.
pub fn finish_stdout(code: std::process::ExitCode) -> std::process::ExitCode {
    let error = with_sink(|inner| {
        if !matches!(inner.stdout, StdoutState::Failed(_)) {
            return None;
        }
        match std::mem::replace(&mut inner.stdout, StdoutState::Closed) {
            StdoutState::Failed(error) => Some(error),
            _ => None,
        }
    });
    let Some(error) = error else {
        return code;
    };
    fallow_io::errln!("Error: failed to write the report to stdout: {error}");
    exit_invalid_input()
}

/// Write a line of report content to the sink. Drop-in replacement for
/// `println!` on report CONTENT (not progress / errors / interactive chrome).
#[macro_export]
macro_rules! outln {
    () => {
        $crate::host::sink::write_fmt_line(::std::format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::host::sink::write_fmt_line(::std::format_args!($($arg)*))
    };
}

pub use crate::outln;

/// Write one line of plain text, with the control characters of its values
/// escaped (see [`crate::display_text`]). Use it in place of [`outln!`] for a
/// line without colors that holds a value from the analyzed project.
#[macro_export]
macro_rules! textln {
    ($($arg:tt)*) => {
        $crate::host::sink::write_fmt_line(::std::format_args!(
            "{}",
            $crate::display_text(&::std::format!($($arg)*))
        ))
    };
}

pub use crate::textln;

/// The form of [`textln!`] for stderr.
#[macro_export]
macro_rules! etextln {
    ($($arg:tt)*) => {
        $crate::host::error_emit::write_stderr_line(::std::format_args!(
            "{}",
            $crate::display_text(&::std::format!($($arg)*))
        ))
    };
}

pub use crate::etextln;

/// Write a line to stdout through the sink, also when `--output-file` is set.
/// Drop-in replacement for `println!` on large command output that does not
/// use the file sink. Unlike `println!`, it writes the full line to a
/// non-blocking stdout pipe and does not panic on a closed reader.
#[macro_export]
macro_rules! stdoutln {
    ($($arg:tt)*) => {
        $crate::host::sink::write_stdout_fmt_line(::std::format_args!($($arg)*))
    };
}

pub use crate::stdoutln;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn reset() {
        with_sink(|inner| {
            inner.file = None;
            inner.error = None;
            inner.wrote = false;
            inner.rendered = false;
        });
    }

    fn new_report(path: &std::path::Path) -> StagedFile {
        StagedFile::replacing(std::fs::File::create(path).expect("create"), None)
    }

    /// A writer that accepts at most `chunk` bytes per call and returns
    /// `error_kind` before each accepted chunk.
    struct ChokedWriter {
        data: Vec<u8>,
        chunk: usize,
        calls: usize,
        error_kind: io::ErrorKind,
        flushed: bool,
    }

    impl Write for ChokedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            if self.calls % 2 == 1 {
                return Err(self.error_kind.into());
            }
            let len = buf.len().min(self.chunk);
            self.data.extend_from_slice(&buf[..len]);
            Ok(len)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            Ok(())
        }
    }

    fn choked(error_kind: io::ErrorKind) -> ChokedWriter {
        ChokedWriter {
            data: Vec::new(),
            chunk: 7,
            calls: 0,
            error_kind,
            flushed: false,
        }
    }

    #[test]
    fn retries_would_block_until_all_bytes_are_written() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let mut writer = choked(io::ErrorKind::WouldBlock);
        let waits = std::cell::Cell::new(0);
        write_all_retrying(&mut writer, &payload, || {
            waits.set(waits.get() + 1);
            Ok(())
        })
        .expect("write succeeds after retries");
        assert_eq!(writer.data, payload);
        assert!(writer.flushed);
        assert!(waits.get() > 0, "WouldBlock must call the wait function");
    }

    #[test]
    fn retries_interrupted_without_waiting() {
        let mut writer = choked(io::ErrorKind::Interrupted);
        write_all_retrying(&mut writer, b"hello world", || {
            panic!("Interrupted must not call the wait function")
        })
        .expect("write succeeds after retries");
        assert_eq!(writer.data, b"hello world");
    }

    #[test]
    fn returns_other_write_errors() {
        let mut writer = choked(io::ErrorKind::BrokenPipe);
        let error = write_all_retrying(&mut writer, b"x", || Ok(())).expect_err("error");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn returns_the_wait_error() {
        let mut writer = choked(io::ErrorKind::WouldBlock);
        let error = write_all_retrying(&mut writer, b"x", || Err(io::Error::other("poll failed")))
            .expect_err("error");
        assert_eq!(error.to_string(), "poll failed");
    }

    #[test]
    fn redirects_content_to_file_and_reports_flush_state() {
        reset();
        assert!(!is_redirected());

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("out.txt");
        set_file_sink(new_report(&path));
        assert!(is_redirected());

        outln!("line one");
        outln!("end");
        flush().expect("flush ok");

        let mut contents = String::new();
        std::fs::File::open(&path)
            .expect("open")
            .read_to_string(&mut contents)
            .expect("read");
        assert_eq!(contents, "line one\nend\n");
        assert!(!contents.contains('\u{1b}'), "no ANSI escapes in file");

        reset();
        assert!(!is_redirected());
    }

    #[test]
    fn capture_collects_content_and_restores_the_sink() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("out.txt");
        set_file_sink(new_report(&path));

        let (text, value) = capture(|| {
            outln!("{{\"a\":1}}");
            7
        });
        assert_eq!(text, "{\"a\":1}\n");
        assert_eq!(value, 7);

        outln!("after");
        flush().expect("flush ok");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "after\n");
        reset();
    }

    #[test]
    fn write_streamed_line_supports_capture_and_file_sink() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("streamed.json");
        set_file_sink(new_report(&path));

        let (captured, res) =
            capture(|| write_streamed_line(|writer| writer.write_all(br#"{"ok":true}"#)));
        assert!(res.is_ok());
        assert_eq!(captured, "{\"ok\":true}\n");

        write_streamed_line(|writer| writer.write_all(br#"{"file":1}"#)).expect("file write");
        assert!(wrote());
        flush().expect("flush ok");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "{\"file\":1}\n"
        );
        reset();
    }

    #[test]
    fn write_streamed_line_discards_unflushed_bytes_on_error() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("failed.json");
        set_file_sink(new_report(&path));

        let res: Result<(), &'static str> = write_streamed_line(|writer| {
            let _ = writer.write_all(b"{");
            Err("boom")
        });
        assert_eq!(res, Err("boom"));
        assert!(!wrote());
        flush().expect("flush ok");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "");
        reset();
    }

    #[test]
    fn discard_preserves_existing_file_and_clears_sink_state() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("existing.json");
        std::fs::write(&path, "previous report\n").expect("seed");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open");
        set_file_sink(StagedFile::replacing(file, None));
        assert!(is_redirected());
        assert!(!wrote());

        discard();
        assert!(!is_redirected());
        assert!(!wrote());
        assert_eq!(
            std::fs::read(&path).expect("read"),
            b"previous report\n",
            "discard must preserve existing file bytes"
        );
        reset();
    }

    #[test]
    fn discard_removes_newly_created_empty_file() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("new.json");
        let file = std::fs::File::create(&path).expect("create");
        set_file_sink(StagedFile::replacing(file, Some(path.clone())));
        assert!(path.exists());

        discard();
        assert!(!is_redirected());
        assert!(
            !path.exists(),
            "discard must remove a newly created empty file"
        );
        reset();
    }

    #[test]
    fn discard_drops_buffered_writes_without_modifying_existing_file() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("existing.json");
        std::fs::write(&path, "previous report\n").expect("seed");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open");
        set_file_sink(StagedFile::replacing(file, None));

        outln!("uncommitted partial output");
        assert!(wrote());
        discard();

        assert!(!is_redirected());
        assert!(!wrote());
        assert_eq!(
            std::fs::read(&path).expect("read"),
            b"previous report\n",
            "discard must drop buffered bytes without modifying the destination"
        );
        reset();
    }

    #[test]
    fn flush_commits_empty_report_when_nothing_was_written() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("empty.txt");
        std::fs::write(&path, "previous report\n").expect("seed");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open");
        set_file_sink(StagedFile::replacing(file, None));

        assert!(!wrote());
        flush().expect("flush ok");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "",
            "flush must commit an empty report on a successful run"
        );
        reset();
    }

    #[test]
    fn mark_rendered_tracks_empty_report_independently_of_wrote() {
        reset();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("empty.txt");
        set_file_sink(new_report(&path));
        assert!(!wrote());
        assert!(!rendered());

        mark_rendered();
        assert!(!wrote());
        assert!(rendered());

        discard();
        assert!(!rendered());
        reset();
    }
}
