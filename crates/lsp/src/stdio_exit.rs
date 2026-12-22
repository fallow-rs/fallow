//! The process exit code of a stdio session.
//!
//! The LSP specification asks for exit code 0 when `exit` follows `shutdown`
//! and for 1 otherwise. A client that closes stdin without `exit` also ends
//! the session with 0. After a frame that does not decode, the transport
//! reads no more input, so the session ends without `exit` and without the
//! end of stdin. That is a failure, and an editor can start the server again.

use std::io;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};
use tower::Service;
use tower_lsp_server::jsonrpc::Request;

/// What the client sent before the session ended.
#[derive(Default)]
struct Seen {
    shutdown: AtomicBool,
    exit: AtomicBool,
    end_of_input: AtomicBool,
}

/// The record of one session. Read [`Self::exit_code`] when the server ends.
#[derive(Clone, Default)]
pub struct SessionRecord(Arc<Seen>);

impl SessionRecord {
    /// `input` that records its end.
    pub fn input<R>(&self, input: R) -> RecordedInput<R> {
        RecordedInput {
            input,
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
        if self.ended_cleanly() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    fn ended_cleanly(&self) -> bool {
        let seen = |flag: &AtomicBool| flag.load(Ordering::SeqCst);
        seen(&self.0.shutdown) || (seen(&self.0.end_of_input) && !seen(&self.0.exit))
    }
}

pub struct RecordedInput<R> {
    input: R,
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
        if has_room && matches!(read, Poll::Ready(Ok(()))) && buffer.filled().len() == filled {
            self.seen.end_of_input.store(true, Ordering::SeqCst);
        }
        read
    }
}

pub struct RecordedService<S> {
    service: S,
    seen: Arc<Seen>,
}

impl<S: Service<Request>> Service<Request> for RecordedService<S> {
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.service.poll_ready(context)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        match request.method() {
            "shutdown" => self.seen.shutdown.store(true, Ordering::SeqCst),
            "exit" => self.seen.exit.store(true, Ordering::SeqCst),
            _ => {}
        }
        self.service.call(request)
    }
}
