//! The stdio transport of the server.
//!
//! `rmcp` sends no answer for most lines that are not JSON. A client with a
//! framing error then waits without end. This transport removes each such line
//! before `rmcp` reads it. It answers the line with one JSON-RPC
//! parse error, and the session stays open. All other framing stays with
//! `rmcp`.

use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, ready};

use rmcp::ErrorData;
use rmcp::RoleServer;
use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use rmcp::transport::async_rw::{AsyncRwTransport, DEFAULT_MAX_LINE_LENGTH};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::task::JoinHandle;

/// The `rmcp` line transport with an answer for each line that is not JSON.
pub struct StdioTransport<R: AsyncRead + Unpin, W: AsyncWrite> {
    inner: AsyncRwTransport<RoleServer, LineFilter<R>, W>,
    /// The malformed lines that have no answer yet.
    malformed: Arc<AtomicUsize>,
    /// The write of the last parse error. A task owns the write, because the
    /// service loop can drop a `receive` call at each await point. A dropped
    /// write could lose the answer.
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
        let read = LineFilter {
            inner: read,
            lines: FilteredLines::new(Arc::clone(&malformed)),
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
            // One write at a time. A client that sends only malformed lines
            // and reads nothing then cannot fill the memory with answers.
            if let Some(report) = self.report.as_mut() {
                let _ = report.await;
                self.report = None;
            }
            if self.take_malformed() {
                // JSON-RPC 2.0 uses a `null` id here. The MCP schema permits
                // only a string or a number, or no `id`, so the error has none.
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

/// The size of one read from the client.
const READ_SIZE: usize = 8 * 1024;

/// A reader that passes on only the lines that `rmcp` can answer.
struct LineFilter<R> {
    inner: R,
    lines: FilteredLines,
}

impl<R: AsyncRead + Unpin> AsyncRead for LineFilter<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        // An empty result means the end of the stream. So read on until a line
        // is accepted or the client closes.
        while !this.lines.has_accepted() {
            let mut bytes = [0; READ_SIZE];
            let mut chunk = ReadBuf::new(&mut bytes);
            ready!(Pin::new(&mut this.inner).poll_read(context, &mut chunk))?;
            if chunk.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
            this.lines.feed(chunk.filled());
        }
        this.lines.take_into(buffer);
        Poll::Ready(Ok(()))
    }
}

/// The lines of the client, without the lines that are not JSON.
struct FilteredLines {
    /// The start of a line whose end did not arrive yet.
    line: Vec<u8>,
    /// The accepted bytes. The first `taken` of them are with `rmcp`.
    accepted: Vec<u8>,
    taken: usize,
    /// The current line is longer than `rmcp` accepts. It passes unchecked,
    /// because `rmcp` drops it and can answer its id.
    oversized: bool,
    /// The number of removed lines that have no answer yet.
    malformed: Arc<AtomicUsize>,
}

impl FilteredLines {
    const fn new(malformed: Arc<AtomicUsize>) -> Self {
        Self {
            line: Vec::new(),
            accepted: Vec::new(),
            taken: 0,
            oversized: false,
            malformed,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(part);
            self.oversized |= self.line.len() > DEFAULT_MAX_LINE_LENGTH;
            let ended = part.ends_with(b"\n");
            if self.oversized {
                self.accepted.append(&mut self.line);
            } else if ended {
                if is_malformed(&self.line) {
                    self.malformed.fetch_add(1, Ordering::Relaxed);
                    self.line.clear();
                } else {
                    self.accepted.append(&mut self.line);
                }
            }
            if ended {
                self.oversized = false;
            }
        }
    }

    const fn has_accepted(&self) -> bool {
        self.taken < self.accepted.len()
    }

    fn take_into(&mut self, buffer: &mut ReadBuf<'_>) {
        let rest = &self.accepted[self.taken..];
        let count = rest.len().min(buffer.remaining());
        buffer.put_slice(&rest[..count]);
        self.taken += count;
        if !self.has_accepted() {
            self.accepted.clear();
            self.taken = 0;
        }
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

    /// Send `input` in one write and close the stream. Give the ids of the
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
            b"{not json\n\n  \r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\"\xff\"\n{\"id\":2,\"method\":5,bad\n{}x\n{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n{bad\n",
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
                5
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

    /// `rmcp` answers a JSON value of the wrong shape before it reads the text
    /// after the value. Such a line must not reach it, or it gets two answers.
    #[tokio::test]
    async fn a_json_value_with_text_after_it_gets_only_the_parse_error() {
        for line in ["{}x\n", "[1] 2\n", "{\"jsonrpc\":\"2.0\",\"id\":4}}\n"] {
            let (ids, answers) = exchange(line.as_bytes()).await;
            assert!(ids.is_empty(), "{line}: {ids:?}");
            let codes: Vec<_> = answers
                .iter()
                .map(|answer| answer["error"]["code"].clone())
                .collect();
            assert_eq!(codes, [-32700], "{line}");
        }
    }

    #[test]
    fn a_line_over_the_length_limit_is_left_to_rmcp() {
        let malformed = Arc::new(AtomicUsize::new(0));
        let mut lines = FilteredLines::new(Arc::clone(&malformed));
        lines.feed(&vec![b'x'; DEFAULT_MAX_LINE_LENGTH]);
        lines.feed(b"x\n");
        assert_eq!(lines.accepted.len(), DEFAULT_MAX_LINE_LENGTH + 2);
        assert_eq!(malformed.load(Ordering::Relaxed), 0);
        lines.accepted.clear();
        lines.feed(b"{ba");
        lines.feed(b"d\n");
        assert_eq!(malformed.load(Ordering::Relaxed), 1);
        assert!(!lines.has_accepted());
    }
}
