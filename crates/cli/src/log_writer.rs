//! The stderr writer of the log output.
//!
//! A log event can hold a project string: a path, a config value or a name.
//! A line break in such a value starts a new stderr line, and a CI runner
//! reads some line prefixes (for example `::warning`) as commands. The writer
//! escapes each control character of an event (see
//! [`fallow_output::display_text`]), except the line end of the event.

use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

static DEFERRED_DEPTH: AtomicUsize = AtomicUsize::new(0);
static DEFERRED_STDERR: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Holds tracing stderr output until dropped, preserving warning order when
/// discovery overlaps with ref resolution.
pub struct DeferredTracingGuard;

/// Buffer tracing events written through [`EscapedStderr`] until the returned
/// guard drops, then flush them to stderr in order.
#[must_use]
pub fn defer_tracing_stderr() -> DeferredTracingGuard {
    DEFERRED_DEPTH.fetch_add(1, Ordering::AcqRel);
    DeferredTracingGuard
}

impl Drop for DeferredTracingGuard {
    fn drop(&mut self) {
        let mut buf = DEFERRED_STDERR
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if DEFERRED_DEPTH.fetch_sub(1, Ordering::AcqRel) == 1 && !buf.is_empty() {
            let _ = io::stderr().write_all(&buf);
            buf.clear();
        }
    }
}

/// A stderr writer for one log event at a time. With `ansi` on, the color
/// sequences of the log formatter stay (see [`fallow_output::display_line`]);
/// the formatter itself writes an escape character of the event text as
/// `\x1b`, so a value cannot add a sequence.
pub struct EscapedStderr {
    ansi: bool,
}

impl EscapedStderr {
    /// The writer for a log formatter that adds colors when `ansi` is on.
    pub const fn new(ansi: bool) -> Self {
        Self { ansi }
    }
}

/// One log event as stderr text: each control character escaped, and the
/// line end of the event kept.
fn escaped_event(event: &[u8], ansi: bool) -> Vec<u8> {
    let text = String::from_utf8_lossy(event);
    let (body, line_end) = text
        .strip_suffix('\n')
        .map_or((&*text, ""), |body| (body, "\n"));
    let body = if ansi {
        fallow_output::display_line(body)
    } else {
        fallow_output::display_text(body)
    };
    format!("{body}{line_end}").into_bytes()
}

impl Write for EscapedStderr {
    fn write(&mut self, event: &[u8]) -> io::Result<usize> {
        let bytes = escaped_event(event, self.ansi);
        if DEFERRED_DEPTH.load(Ordering::Acquire) > 0
            && let Ok(mut buf) = DEFERRED_STDERR.lock()
            && DEFERRED_DEPTH.load(Ordering::Acquire) > 0
        {
            buf.extend_from_slice(&bytes);
            return Ok(event.len());
        }
        io::stderr().write_all(&bytes)?;
        Ok(event.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::{DEFERRED_STDERR, EscapedStderr, defer_tracing_stderr, escaped_event};

    #[test]
    fn an_event_keeps_its_line_end_and_escapes_other_line_breaks() {
        let event = b"WARN plugin path 'a\n::notice::x' skipped\n";
        assert_eq!(
            escaped_event(event, false),
            b"WARN plugin path 'a\\n::notice::x' skipped\n".to_vec()
        );
    }

    #[test]
    fn the_formatter_colors_stay_only_with_ansi() {
        let event = b"\x1b[33mWARN\x1b[0m a\rb\n";
        assert_eq!(
            escaped_event(event, true),
            b"\x1b[33mWARN\x1b[0m a\\rb\n".to_vec()
        );
        assert_eq!(
            escaped_event(event, false),
            b"\\u{001B}[33mWARN\\u{001B}[0m a\\rb\n".to_vec()
        );
    }

    #[test]
    fn defer_tracing_stderr_buffers_events_until_drop() {
        let guard = defer_tracing_stderr();
        let mut writer = EscapedStderr::new(false);
        writer
            .write_all(b"WARN discovery line\n")
            .expect("buffer event");
        {
            let buf = DEFERRED_STDERR.lock().expect("lock deferred buffer");
            assert!(
                String::from_utf8_lossy(&buf).contains("WARN discovery line\n"),
                "buffered tracing output should stay queued while guard is held"
            );
        }
        drop(guard);
        assert!(
            DEFERRED_STDERR
                .lock()
                .expect("lock deferred buffer")
                .is_empty(),
            "dropping the last guard should drain the buffer"
        );
    }
}
