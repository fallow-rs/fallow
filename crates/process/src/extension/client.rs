use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read};
use std::path::Path;
use std::process::{ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use super::wire::{ControlFrame, Frame, Wire};
use super::{ExtensionEnv, ExtensionTrustError, PROTOCOL_VERSION, VerifiedExtension};
use crate::ScopedChild;

pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
pub const CANCEL_GRACE: Duration = Duration::from_millis(250);
pub const STDERR_TAIL_CAP: usize = 64 * 1024;
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(1);
/// A busy machine can need more than a second to reap a terminated child.
const REAP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Only these host variables reach the child.
    pub env: ExtensionEnv,
    pub handshake_timeout: Duration,
    pub cancel_grace: Duration,
    /// Maximum declared size of each binary stream, in either direction.
    pub max_stream_bytes: u64,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            env: ExtensionEnv::default(),
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            cancel_grace: CANCEL_GRACE,
            max_stream_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug)]
pub enum ClientError {
    Trust(ExtensionTrustError),
    Io(io::Error),
    HandshakeTimeout { pid: u32 },
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trust(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::HandshakeTimeout { pid } => {
                write!(f, "Extension {pid} exceeded the handshake deadline")
            }
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Status and the last bytes of stderr after cancellation. The tail is empty
/// when a descendant outside the process tree keeps stderr open.
#[derive(Debug)]
pub struct ExtensionExit {
    pub status: ExitStatus,
    /// The extension did not exit in the grace period, and the client terminated it.
    pub forced: bool,
    pub stderr_tail: Vec<u8>,
}

impl fmt::Display for ExtensionExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.forced {
            f.write_str("forced stop")
        } else {
            self.status.fmt(f)
        }
    }
}

/// Combine the result of a request with the result of [`ExtensionClient::cancel`].
///
/// A complete response passed every wire check, so a slow or forced stop does
/// not discard it. A failure status that the extension returns by itself does,
/// because a provider also reports a protocol error in this way.
pub fn finish_exchange<T>(
    name: &str,
    response: io::Result<T>,
    exit: io::Result<ExtensionExit>,
) -> io::Result<T> {
    match (response, exit) {
        (Ok(_), Ok(exit)) if !exit.forced && !exit.status.success() => Err(io::Error::other(
            format!("{name} failed after a complete response ({exit})"),
        )),
        // The exit status is not known, so it can be a failure.
        (Ok(_), Err(error)) => Err(io::Error::other(format!(
            "{name} did not stop after a complete response ({error})"
        ))),
        (Err(error), Ok(exit))
            if matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
            ) =>
        {
            Err(io::Error::new(
                error.kind(),
                format!("{name} stopped before its response was complete ({exit})"),
            ))
        }
        (response, _) => response,
    }
}

/// The client owns the process and the three private pipes.
/// Drop terminates the child. Use [`Self::cancel`] for a cooperative exit.
pub struct ExtensionClient {
    process: ExtensionProcess,
    outgoing: SyncSender<Outgoing>,
    incoming: Receiver<io::Result<Frame>>,
    stderr: Receiver<io::Result<Vec<u8>>>,
}

struct ExtensionProcess {
    child: ScopedChild,
    cancel_grace: Duration,
}

struct Outgoing {
    frame: Frame,
    completion: SyncSender<io::Result<()>>,
}

impl ExtensionClient {
    /// Start a verified extension in its installation folder with a clean environment.
    pub fn spawn(
        extension: &VerifiedExtension,
        args: &[OsString],
        options: ClientOptions,
    ) -> Result<Self, ClientError> {
        let mut command = extension.command(args).map_err(ClientError::Trust)?;
        command.current_dir(extension.root());
        Self::spawn_command(command, options)
    }

    /// Start a provider bundled in the current executable with a clean filtered
    /// environment, closed inherited file descriptors, and a bounded handshake.
    pub fn spawn_bundled(
        program: &Path,
        args: &[OsString],
        options: ClientOptions,
    ) -> Result<Self, ClientError> {
        let mut command = Command::new(program);
        command.args(args).env_clear();
        Self::spawn_command(command, options)
    }

    fn spawn_command(mut command: Command, options: ClientOptions) -> Result<Self, ClientError> {
        command
            .envs(options.env.into_vars())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::close_inherited_descriptors(&mut command);
        let mut child = ScopedChild::spawn_process_tree(&mut command)?;
        let started = Instant::now();
        let stdin = child.take_stdin().ok_or_else(missing_pipe)?;
        let stdout = child.take_stdout().ok_or_else(missing_pipe)?;
        let stderr = child.take_stderr().ok_or_else(missing_pipe)?;
        let (tail_tx, tail_rx) = mpsc::sync_channel(1);
        thread::Builder::new().spawn(move || {
            let _ = tail_tx.send(stderr_tail(stderr));
        })?;
        let mut client = Self {
            process: ExtensionProcess {
                child,
                cancel_grace: options.cancel_grace,
            },
            outgoing: write_pipe(stdin, options.max_stream_bytes)?,
            incoming: read_pipe(stdout, options.max_stream_bytes)?,
            stderr: tail_rx,
        };
        client.handshake(started, options.handshake_timeout)?;
        Ok(client)
    }

    fn handshake(&mut self, started: Instant, timeout: Duration) -> Result<(), ClientError> {
        let hello = Frame::Control(ControlFrame::Hello {
            protocol_version: PROTOCOL_VERSION,
        });
        let result = self
            .send(hello, timeout.saturating_sub(started.elapsed()))
            .and_then(|()| self.receive(timeout.saturating_sub(started.elapsed())));
        if started.elapsed() >= timeout
            || result
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
        {
            return Err(ClientError::HandshakeTimeout { pid: self.id() });
        }
        if !matches!(result?, Frame::Control(ControlFrame::Ready { .. })) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Expected Ready").into());
        }
        Ok(())
    }

    pub fn id(&self) -> u32 {
        self.process.child.id()
    }

    /// Wait for the writer to flush this frame. Cancel or drop the client
    /// after a timeout because the peer can still receive a partial write.
    pub fn send(&mut self, frame: Frame, timeout: Duration) -> io::Result<()> {
        receive(&self.enqueue(frame)?, timeout)
    }

    /// Wait for the writer to flush this frame before `deadline` or
    /// cooperative `cancellation`.
    pub fn send_until(
        &mut self,
        frame: Frame,
        deadline: Instant,
        cancellation: Option<&AtomicBool>,
    ) -> io::Result<()> {
        receive_until(&self.enqueue(frame)?, deadline, cancellation)
    }

    fn enqueue(&self, frame: Frame) -> io::Result<Receiver<io::Result<()>>> {
        let (completion, result) = mpsc::sync_channel(1);
        self.outgoing
            .try_send(Outgoing { frame, completion })
            .map_err(|error| match error {
                mpsc::TrySendError::Disconnected(_) => missing_pipe(),
                mpsc::TrySendError::Full(_) => io::ErrorKind::WouldBlock.into(),
            })?;
        Ok(result)
    }

    /// Wait for one complete frame. A timeout preserves partial input on the reader thread.
    pub fn receive(&mut self, timeout: Duration) -> io::Result<Frame> {
        receive(&self.incoming, timeout)
    }

    /// Wait for one complete frame before `deadline` or cooperative `cancellation`.
    pub fn receive_until(
        &mut self,
        deadline: Instant,
        cancellation: Option<&AtomicBool>,
    ) -> io::Result<Frame> {
        receive_until(&self.incoming, deadline, cancellation)
    }

    /// Ask the extension to stop. A blocked stdin cannot delay forced cleanup.
    pub fn cancel(self) -> io::Result<ExtensionExit> {
        let _ = self.enqueue(Frame::Control(ControlFrame::Cancel {
            protocol_version: PROTOCOL_VERSION,
        }));
        // Release the Windows Job Object before the last stderr read.
        let (status, forced) = self.process.stop()?;
        let stderr_tail = match receive(&self.stderr, CLEANUP_TIMEOUT) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Vec::new(),
            tail => tail?,
        };
        Ok(ExtensionExit {
            status,
            forced,
            stderr_tail,
        })
    }
}

impl ExtensionProcess {
    fn stop(mut self) -> io::Result<(ExitStatus, bool)> {
        #[cfg(unix)]
        let forced = {
            // Reserve the leader PID until termination also reaches its descendants.
            let tree = crate::ProcessTree::for_pid(self.child.id())?;
            let start = Instant::now();
            while !tree.has_exited_without_reaping()? && start.elapsed() < self.cancel_grace {
                thread::sleep(
                    Duration::from_millis(2).min(self.cancel_grace.saturating_sub(start.elapsed())),
                );
            }
            !tree.has_exited_without_reaping()?
        };
        #[cfg(not(unix))]
        let forced = match self.child.wait_timeout(self.cancel_grace)? {
            Some(status) => return Ok((status, false)),
            None => true,
        };
        self.terminate()?;
        let status = self
            .child
            .wait_timeout(REAP_TIMEOUT)?
            .ok_or(io::ErrorKind::TimedOut)?;
        Ok((status, forced && ended_by_termination(status)))
    }

    fn terminate(&self) -> io::Result<()> {
        self.child
            .process_tree_terminator()
            .ok_or_else(missing_pipe)?
            .terminate()
    }
}

/// Whether [`ExtensionProcess::terminate`] can have caused this status. The
/// extension can also exit by itself between the grace period and termination.
fn ended_by_termination(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal() == Some(libc::SIGKILL)
    }
    #[cfg(not(unix))]
    {
        status.code() == Some(crate::process_tree::TERMINATION_EXIT_CODE.cast_signed())
    }
}

impl Drop for ExtensionProcess {
    fn drop(&mut self) {
        if self.child.id() != 0 {
            // The leader can already have exited with descendants that still hold pipes.
            let _ = self.terminate();
        }
    }
}

fn missing_pipe() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}

fn receive<T>(rx: &Receiver<io::Result<T>>, timeout: Duration) -> io::Result<T> {
    rx.recv_timeout(timeout).map_err(|error| match error {
        mpsc::RecvTimeoutError::Disconnected => missing_pipe(),
        mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut.into(),
    })?
}

fn receive_until<T>(
    rx: &Receiver<io::Result<T>>,
    deadline: Instant,
    cancellation: Option<&AtomicBool>,
) -> io::Result<T> {
    const POLL: Duration = Duration::from_millis(50);
    loop {
        if cancellation.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Extension request cancelled",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match rx.recv_timeout(remaining.min(POLL)) {
            Ok(value) => return value,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(missing_pipe()),
        }
    }
}

fn write_pipe(stdin: ChildStdin, limit: u64) -> io::Result<SyncSender<Outgoing>> {
    let (tx, rx) = mpsc::sync_channel::<Outgoing>(1);
    thread::Builder::new().spawn(move || {
        let mut writer = Wire::new(stdin, limit);
        for outgoing in rx {
            let result = writer.write_frame(&outgoing.frame);
            let failed = result.is_err();
            let _ = outgoing.completion.send(result);
            if failed {
                break;
            }
        }
    })?;
    Ok(tx)
}

fn read_pipe(stdout: ChildStdout, limit: u64) -> io::Result<Receiver<io::Result<Frame>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new().spawn(move || {
        let mut reader = Wire::new(stdout, limit);
        loop {
            let result = reader.read_frame();
            let failed = result.is_err();
            if tx.send(result).is_err() || failed {
                break;
            }
        }
    })?;
    Ok(rx)
}

fn stderr_tail(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut tail = VecDeque::with_capacity(STDERR_TAIL_CAP);
    let mut buffer = [0; 8192];
    loop {
        let count = match pipe.read(&mut buffer) {
            Ok(0) => return Ok(tail.into()),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        tail.drain(..(tail.len() + count).saturating_sub(STDERR_TAIL_CAP));
        tail.extend(&buffer[..count]);
    }
}
