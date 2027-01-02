//! The process of one persistent session: its pipes, health, and teardown.

use std::collections::VecDeque;

use super::*;

/// How long a session waits for the end of stderr after it ends the process
/// tree. A stderr that is still open then belongs to a process outside the
/// tree.
const POST_KILL_STDERR_GRACE: Duration = Duration::from_millis(500);
/// The same wait when the session drops the process and nobody reads stderr.
const DROP_STDERR_GRACE: Duration = Duration::from_millis(50);
/// How long a session waits for the end of a write after the companion
/// answered or closed stdout.
const POST_EXIT_ACK_GRACE: Duration = Duration::from_millis(500);
/// How long a session waits until the shutdown message is written.
const SHUTDOWN_ACK_GRACE: Duration = Duration::from_millis(75);
const SHUTDOWN_LINE: &[u8] = b"{\"type\":\"shutdown\"}\n";
const READ_BUFFER_BYTES: usize = 8192;

/// A failed request of a persistent session.
#[derive(Debug)]
pub(super) enum SessionExchangeError {
    /// A new process can answer the same request.
    Retryable(TypeAwareError),
    /// A new process gives the same failure, or the time of the request is
    /// used up.
    NonRetryable(TypeAwareError),
}

impl SessionExchangeError {
    pub(super) fn into_error(self) -> TypeAwareError {
        match self {
            Self::Retryable(error) | Self::NonRetryable(error) => error,
        }
    }
}

type WriteAck = mpsc::Receiver<std::io::Result<()>>;

enum StdinCommand {
    Write {
        bytes: Vec<u8>,
        ack: mpsc::SyncSender<std::io::Result<()>>,
    },
}

/// Write each command to `stdin` until the session drops its sender. The
/// thread owns the pipe, so a process outside the tree that holds the other
/// end can block only this thread.
fn spawn_stdin_writer(
    mut stdin: std::process::ChildStdin,
    sidecar_id: u64,
) -> mpsc::SyncSender<StdinCommand> {
    let (sender, commands) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for StdinCommand::Write { bytes, ack } in commands {
            let written = stdin.write_all(&bytes).and_then(|()| stdin.flush());
            if written.is_err() {
                // A companion that does not read the request cannot answer
                // it, so the session must not wait for the timeout.
                terminate_active_sidecar(sidecar_id);
            }
            let _ = ack.send(written);
        }
    });
    sender
}

/// Reads stderr for the whole life of a session and keeps its last bytes.
/// The total of all warnings has no limit, so it must not end the process.
struct RollingStderrReader {
    tail: mpsc::Receiver<Vec<u8>>,
}

impl RollingStderrReader {
    fn spawn(stderr: std::process::ChildStderr) -> Self {
        let (sender, tail) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(read_tail(stderr, MAX_STDERR_BYTES));
        });
        Self { tail }
    }

    /// The last bytes of stderr, or none when stderr stays open.
    fn finish(self, grace: Duration) -> Vec<u8> {
        self.tail.recv_timeout(grace).unwrap_or_default()
    }
}

/// Read `reader` to its end and return its last `limit` bytes.
pub(super) fn read_tail(mut reader: impl Read, limit: usize) -> Vec<u8> {
    let mut tail = VecDeque::new();
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                tail.extend(&buffer[..read]);
                tail.drain(..tail.len().saturating_sub(limit));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    tail.into()
}

pub(super) struct TypeAwareSessionProcess {
    /// The read scope base that the process got at its start.
    pub(super) scope_root: PathBuf,
    /// False when the process cannot take another request.
    pub(super) healthy: bool,
    stdin_tx: Option<mpsc::SyncSender<StdinCommand>>,
    stdout: BufReader<std::process::ChildStdout>,
    stderr: Option<RollingStderrReader>,
    terminator: fallow_process::ProcessTreeTerminator,
    // Fields drop in this order. `_active` must go before `_child`, which
    // reaps the process: after that the system can reuse its process group,
    // and a signal through the registry would hit another program.
    _active: ActiveSidecarGuard,
    _child: fallow_process::ScopedChild,
}

impl TypeAwareSessionProcess {
    pub(super) fn spawn(
        sidecar: SidecarTarget<'_>,
        root: &Path,
        run_external_code: bool,
    ) -> Result<Self, TypeAwareError> {
        let termination_epoch = SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst);
        // Read before the command reads it. A checkout that appears between
        // the two reads then costs one more restart, not a stale process.
        let scope_root = fallow_config::project_scope_base(root);
        let mut command =
            sidecar_command(sidecar, root, run_external_code).map_err(TypeAwareError::from)?;
        command.arg("--session");
        let mut child =
            fallow_process::ScopedChild::spawn_process_tree(&mut command).map_err(|error| {
                TypeAwareError::from(format!(
                    "failed to spawn persistent {}: {error}",
                    sidecar.path.display()
                ))
            })?;
        let terminator = child.process_tree_terminator().ok_or_else(|| {
            TypeAwareError::from(
                "persistent type-aware sidecar process tree was not available".to_string(),
            )
        })?;
        let active = ActiveSidecarGuard::register(terminator.clone());
        if SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst) != termination_epoch {
            return Err(TypeAwareError::from(
                "persistent type-aware sidecar start was cancelled".to_string(),
            ));
        }
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.take_stdin(), child.take_stdout(), child.take_stderr())
        else {
            return Err(TypeAwareError::from(
                "persistent type-aware pipes were unavailable".to_string(),
            ));
        };
        Ok(Self {
            scope_root,
            healthy: true,
            stdin_tx: Some(spawn_stdin_writer(stdin, active.id)),
            stdout: BufReader::new(stdout),
            stderr: Some(RollingStderrReader::spawn(stderr)),
            terminator,
            _active: active,
            _child: child,
        })
    }

    /// Write one request line and read the response line within `limit`.
    ///
    /// After a failure the process ends and takes no other request.
    pub(super) fn exchange_line(
        &mut self,
        line: Vec<u8>,
        limit: Duration,
    ) -> Result<Vec<u8>, SessionExchangeError> {
        // The limit covers the write too: a companion that does not read
        // blocks a request larger than the pipe buffer.
        let timeout = SidecarTimeout::start(self.terminator.clone(), limit);
        let ack = self.queue_write(line);
        let mut response = Vec::new();
        let read = if ack.is_some() {
            self.stdout
                .by_ref()
                .take((MAX_SEMANTIC_RESPONSE_BYTES + 1) as u64)
                .read_until(b'\n', &mut response)
        } else {
            Ok(0)
        };
        if let Err(error) = timeout.finish() {
            self.healthy = false;
            return Err(SessionExchangeError::NonRetryable(error.into()));
        }
        let written = ack.and_then(|ack| ack.recv_timeout(POST_EXIT_ACK_GRACE).ok());
        let oversized = response.len() > MAX_SEMANTIC_RESPONSE_BYTES;
        let answered = read.is_ok() && !response.is_empty() && !oversized;
        if !answered || !matches!(written, Some(Ok(()))) {
            self.healthy = false;
            let _ = self.terminator.terminate();
        }
        if oversized {
            return Err(SessionExchangeError::NonRetryable(
                format!(
                    "persistent type-aware response exceeded the {MAX_SEMANTIC_RESPONSE_BYTES} byte limit"
                )
                .into(),
            ));
        }
        if answered {
            return Ok(response);
        }
        let cause = match (read, written) {
            (Err(error), _) => format!("failed to read persistent type-aware response: {error}"),
            // A companion that exits at startup breaks the pipe. Its stderr
            // names the cause (fallow-rs/fallow#6343).
            (_, Some(Err(error))) => {
                format!("failed to write persistent type-aware request: {error}")
            }
            _ => "persistent type-aware sidecar closed without a response".to_string(),
        };
        let stderr = self.terminate_and_read_stderr();
        let separator = if stderr.is_empty() { "" } else { ": " };
        Err(SessionExchangeError::Retryable(
            format!("{cause}{separator}{stderr}").into(),
        ))
    }

    /// Give `bytes` to the writer thread without a wait. `None` when the
    /// writer is gone or still has an earlier write.
    fn queue_write(&self, bytes: Vec<u8>) -> Option<WriteAck> {
        let (ack, written) = mpsc::sync_channel(1);
        self.stdin_tx
            .as_ref()?
            .try_send(StdinCommand::Write { bytes, ack })
            .ok()?;
        Some(written)
    }

    /// Tell a healthy companion to stop, with a short wait for the write. The
    /// drop then ends the process.
    pub(super) fn shut_down(self) {
        if self.healthy
            && let Some(written) = self.queue_write(SHUTDOWN_LINE.to_vec())
        {
            let _ = written.recv_timeout(SHUTDOWN_ACK_GRACE);
        }
    }

    /// End the process and return the last part of its stderr.
    fn terminate_and_read_stderr(&mut self) -> String {
        let _ = self.terminator.terminate();
        self.stderr.take().map_or_default(|stderr| {
            bounded_text_tail(&stderr.finish(POST_KILL_STDERR_GRACE), MAX_STDERR_CHARS)
        })
    }
}

impl Drop for TypeAwareSessionProcess {
    fn drop(&mut self) {
        drop(self.stdin_tx.take());
        let _ = self.terminator.terminate();
        if let Some(stderr) = self.stderr.take() {
            stderr.finish(DROP_STDERR_GRACE);
        }
    }
}
