//! The stdio transport of the server.
//!
//! `rmcp` skips a line that is not JSON and tells the client nothing, so a
//! client with a framing error waits for an answer that never comes. This
//! transport answers each such line with one JSON-RPC parse error and keeps
//! the session open. All other framing stays with `rmcp`.

use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};

use rmcp::ErrorData;
use rmcp::RoleServer;
use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use rmcp::transport::async_rw::{AsyncRwTransport, DEFAULT_MAX_LINE_LENGTH};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::task::JoinHandle;

/// The `rmcp` line transport with an answer for each line that is not JSON.
pub struct StdioTransport<R: AsyncRead + Unpin, W: AsyncWrite> {
    inner: AsyncRwTransport<RoleServer, LineCheck<R>, W>,
    /// The malformed lines that have no answer yet.
    malformed: Arc<AtomicUsize>,
    /// The write of the last parse error. A task owns the write, because the
    /// service loop can drop a `receive` call at each await point, and a
    /// dropped write could hold the writer lock or lose the answer.
    report: Option<JoinHandle<()>>,
    /// The client closed the stream.
    closed: bool,
}

impl<R, W> StdioTransport<R, W>
where
    R: AsyncRead + Send + Unpin,
    W: AsyncWrite + Send + Unpin + 'static,
{
    pub fn new(read: R, write: W) -> Self {
        let malformed = Arc::new(AtomicUsize::new(0));
        let read = LineCheck {
            inner: read,
            line: Vec::new(),
            oversized: false,
            malformed: Arc::clone(&malformed),
        };
        Self {
            inner: AsyncRwTransport::new(read, write),
            malformed,
            report: None,
            closed: false,
        }
    }

    /// Take one malformed line that has no answer yet.
    fn take_malformed(&self) -> bool {
        self.malformed
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                count.checked_sub(1)
            })
            .is_ok()
    }

    /// The next message, or `None` when a malformed line needs an answer
    /// first. A message that is ready comes before the answer, so no message
    /// is lost.
    async fn message_or_malformed(&mut self) -> Option<Option<RxJsonRpcMessage<RoleServer>>> {
        let malformed = Arc::clone(&self.malformed);
        let mut receive = pin!(self.inner.receive());
        std::future::poll_fn(|context| match receive.as_mut().poll(context) {
            Poll::Ready(message) => Poll::Ready(Some(message)),
            Poll::Pending if malformed.load(Ordering::Relaxed) > 0 => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        })
        .await
    }
}

impl<R, W> Transport<RoleServer> for StdioTransport<R, W>
where
    R: AsyncRead + Send + Unpin,
    W: AsyncWrite + Send + Unpin + 'static,
{
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        loop {
            // One write at a time, so a client that sends only malformed
            // lines and reads nothing cannot make the answers pile up.
            if let Some(report) = self.report.as_mut() {
                let _ = report.await;
                self.report = None;
            }
            if self.take_malformed() {
                // The MCP schema has no `null` id, so the error has no `id`.
                let write = self.inner.send(TxJsonRpcMessage::<RoleServer>::error(
                    ErrorData::parse_error("Parse error", None),
                    None,
                ));
                self.report = Some(tokio::spawn(async move {
                    if let Err(error) = write.await {
                        tracing::debug!("the parse error was not sent: {error}");
                    }
                }));
                continue;
            }
            if self.closed {
                return None;
            }
            match self.message_or_malformed().await {
                Some(Some(message)) => return Some(message),
                Some(None) => self.closed = true,
                None => {}
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.inner.close().await
    }
}

/// A reader that counts the lines that are not JSON while the bytes pass
/// through unchanged.
struct LineCheck<R> {
    inner: R,
    /// The bytes of the current line.
    line: Vec<u8>,
    /// The current line is longer than `rmcp` accepts. `rmcp` answers it.
    oversized: bool,
    malformed: Arc<AtomicUsize>,
}

impl<R> LineCheck<R> {
    fn feed(&mut self, bytes: &[u8]) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.oversized || self.line.len() + part.len() > DEFAULT_MAX_LINE_LENGTH {
                self.oversized = true;
                self.line.clear();
            } else {
                self.line.extend_from_slice(part);
            }
            if part.ends_with(b"\n") {
                if !self.oversized && is_malformed(&self.line) {
                    self.malformed.fetch_add(1, Ordering::Relaxed);
                }
                self.line.clear();
                self.oversized = false;
            }
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for LineCheck<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        let before = buffer.filled().len();
        let read = Pin::new(&mut this.inner).poll_read(context, buffer);
        if matches!(read, Poll::Ready(Ok(()))) {
            this.feed(&buffer.filled()[before..]);
        }
        read
    }
}

/// Whether `line` has text that is not one JSON value. `rmcp` answers a line
/// that is JSON, also when it is not a JSON-RPC message.
fn is_malformed(line: &[u8]) -> bool {
    let line = line.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(line);
    !line.trim_ascii().is_empty() && serde_json::from_slice::<serde_json::Value>(line).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Send `input` in one write, close the stream, and give the ids of the
    /// received messages and the lines that the transport wrote.
    async fn exchange(input: &[u8]) -> (Vec<String>, Vec<serde_json::Value>) {
        let (mut client, server_read) = tokio::io::duplex(1 << 16);
        let (server_write, client_read) = tokio::io::duplex(1 << 16);
        client.write_all(input).await.unwrap();
        drop(client);

        let mut transport = StdioTransport::new(server_read, server_write);
        let mut ids = Vec::new();
        while let Some(message) = transport.receive().await {
            let message = serde_json::to_value(&message).unwrap();
            ids.push(message["id"].to_string());
        }
        transport.close().await.unwrap();
        drop(transport);

        let mut lines = BufReader::new(client_read).lines();
        let mut answers = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            answers.push(serde_json::from_str(&line).unwrap());
        }
        (ids, answers)
    }

    #[tokio::test]
    async fn each_malformed_line_gets_one_parse_error_and_no_message_is_lost() {
        let (ids, answers) = exchange(
            b"{not json\n\n  \r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\"\xff\"\n{\"id\":2,\"method\":5,bad\n{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n{bad\n",
        )
        .await;
        assert_eq!(ids, ["1", "3"]);
        assert_eq!(
            answers,
            vec![
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "error": { "code": -32700, "message": "Parse error" }
                });
                4
            ]
        );
    }

    #[tokio::test]
    async fn a_json_line_that_is_no_message_keeps_the_rmcp_answer() {
        let (ids, answers) = exchange(b"{\"jsonrpc\":\"2.0\",\"id\":8,\"foo\":1}\n[1]\n").await;
        assert!(ids.is_empty(), "{ids:?}");
        let codes: Vec<_> = answers
            .iter()
            .map(|answer| answer["error"]["code"].clone())
            .collect();
        assert_eq!(codes, [-32600, -32600]);
    }

    #[test]
    fn a_line_over_the_length_limit_is_left_to_rmcp() {
        let malformed = Arc::new(AtomicUsize::new(0));
        let mut check = LineCheck {
            inner: (),
            line: Vec::new(),
            oversized: false,
            malformed: Arc::clone(&malformed),
        };
        check.feed(&vec![b'x'; DEFAULT_MAX_LINE_LENGTH]);
        check.feed(b"x\n");
        assert_eq!(malformed.load(Ordering::Relaxed), 0);
        check.feed(b"{ba");
        check.feed(b"d\n");
        assert_eq!(malformed.load(Ordering::Relaxed), 1);
    }
}
