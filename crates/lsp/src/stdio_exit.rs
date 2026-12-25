//! The process exit code of a stdio session.
//!
//! The LSP specification asks for exit code 0 when `exit` follows `shutdown`
//! and for 1 otherwise. A client that closes stdin between two messages also
//! ends the session with 0. A frame that does not decode or that is cut off
//! gives 1, so an editor can start the server again.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};
use tower::Service;
use tower_lsp_server::jsonrpc::{Request, Response};

/// What happened before the session ended.
#[derive(Default)]
struct Seen {
    /// The server answered `initialize` without an error.
    initialized: AtomicBool,
    /// The client sent `shutdown` to an initialized server. The server
    /// rejects an earlier `shutdown`.
    shutdown: AtomicBool,
    exit: AtomicBool,
    /// Stdin ended between two frames. The transport stops at a frame that
    /// does not decode, so it does not reach the end of stdin.
    clean_end_of_input: AtomicBool,
}

/// The record of one session. Read [`Self::exit_code`] when the server ends.
#[derive(Clone, Default)]
pub struct SessionRecord(Arc<Seen>);

impl SessionRecord {
    /// `input` that records its end.
    pub fn input<R>(&self, input: R) -> RecordedInput<R> {
        RecordedInput {
            input,
            position: FramePosition::default(),
            seen: Arc::clone(&self.0),
        }
    }

    /// `service` that records the `shutdown` and `exit` messages.
    pub fn service<S>(&self, service: S) -> RecordedService<S> {
        RecordedService {
            service,
            seen: Arc::clone(&self.0),
        }
    }

    pub fn exit_code(&self) -> ExitCode {
        let seen = |flag: &AtomicBool| flag.load(Ordering::SeqCst);
        let is_clean = if seen(&self.0.exit) {
            seen(&self.0.shutdown)
        } else {
            seen(&self.0.clean_end_of_input)
        };
        if is_clean {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

/// Where the input is in the sequence of frames.
///
/// The transport ends in the same way for a cut frame and for a complete one,
/// so the record follows the frames itself.
#[derive(Default)]
enum FramePosition {
    #[default]
    Between,
    /// In the headers, with the text of the current line.
    Headers {
        line: Vec<u8>,
        content_length: usize,
    },
    /// In the body, with the number of bytes that must still arrive.
    Body(usize),
}

impl FramePosition {
    fn advance(&mut self, mut bytes: &[u8]) {
        while let Some(&byte) = bytes.first() {
            match self {
                Self::Between => {
                    *self = Self::Headers {
                        line: Vec::new(),
                        content_length: 0,
                    };
                }
                Self::Headers {
                    line,
                    content_length,
                } => {
                    bytes = &bytes[1..];
                    if byte != b'\n' {
                        line.push(byte);
                        continue;
                    }
                    let text = std::str::from_utf8(line).unwrap_or_default().trim();
                    if text.is_empty() {
                        *self = Self::body(*content_length);
                        continue;
                    }
                    if let Some(length) = text
                        .strip_prefix("Content-Length:")
                        .and_then(|value| value.trim().parse().ok())
                    {
                        *content_length = length;
                    }
                    line.clear();
                }
                Self::Body(missing) => {
                    let read = bytes.len().min(*missing);
                    bytes = &bytes[read..];
                    *self = Self::body(*missing - read);
                }
            }
        }
    }

    const fn body(missing: usize) -> Self {
        if missing == 0 {
            Self::Between
        } else {
            Self::Body(missing)
        }
    }
}

pub struct RecordedInput<R> {
    input: R,
    position: FramePosition,
    seen: Arc<Seen>,
}

impl<R: AsyncRead + Unpin> AsyncRead for RecordedInput<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let filled = buffer.filled().len();
        let has_room = buffer.remaining() > 0;
        let read = Pin::new(&mut self.input).poll_read(context, buffer);
        if has_room && matches!(read, Poll::Ready(Ok(()))) {
            let bytes = &buffer.filled()[filled..];
            if !bytes.is_empty() {
                self.position.advance(bytes);
            } else if matches!(self.position, FramePosition::Between) {
                self.seen.clean_end_of_input.store(true, Ordering::SeqCst);
            }
        }
        read
    }
}

pub struct RecordedService<S> {
    service: S,
    seen: Arc<Seen>,
}

impl<S> Service<Request> for RecordedService<S>
where
    S: Service<Request, Response = Option<Response>>,
    S::Future: Unpin,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = RecordedResponse<S::Future>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.service.poll_ready(context)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let mut initialize = None;
        match request.method() {
            "initialize" => initialize = Some(Arc::clone(&self.seen)),
            "shutdown" if self.seen.initialized.load(Ordering::SeqCst) => {
                self.seen.shutdown.store(true, Ordering::SeqCst);
            }
            "exit" => self.seen.exit.store(true, Ordering::SeqCst),
            _ => {}
        }
        RecordedResponse {
            response: self.service.call(request),
            initialize,
        }
    }
}

/// The response to one message.
pub struct RecordedResponse<F> {
    response: F,
    /// The record to update when the message is `initialize`.
    initialize: Option<Arc<Seen>>,
}

impl<F, E> Future for RecordedResponse<F>
where
    F: Future<Output = Result<Option<Response>, E>> + Unpin,
{
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let polled = Pin::new(&mut self.response).poll(context);
        if let Some(seen) = &self.initialize
            && let Poll::Ready(Ok(Some(response))) = &polled
            && response.is_ok()
        {
            seen.initialized.store(true, Ordering::SeqCst);
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read can end at each byte, so the position must not depend on how
    /// the input is split.
    #[test]
    fn the_position_does_not_depend_on_the_size_of_a_read() {
        let input = b"Content-Length: 2\r\n\r\n{}Content-Type: x; charset=utf-8\r\nContent-Length: 3\r\n\r\n[1]";
        let ends = [23, input.len()];
        for size in 1..=input.len() {
            let mut position = FramePosition::default();
            let mut read = 0;
            for chunk in input.chunks(size) {
                position.advance(chunk);
                read += chunk.len();
                assert_eq!(
                    matches!(position, FramePosition::Between),
                    ends.contains(&read),
                    "{read} bytes in reads of {size}"
                );
            }
        }
    }
}
