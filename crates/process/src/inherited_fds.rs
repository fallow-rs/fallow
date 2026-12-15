//! Keep a long-lived child from holding descriptors that it did not ask for.
//!
//! On Apple targets, std creates a pipe with `pipe()` and then sets
//! close-on-exec on each end. Between those two calls both ends are
//! inheritable, so a child that another thread spawns in that window gets a
//! copy of them. A short-lived child releases the copy when it exits. A
//! long-lived child, such as `git cat-file --batch`, keeps the write end while
//! it waits for its next request. The reader of the other pipe then never sees
//! end-of-file, and when that reader is the thread that would send the next
//! request, the run hangs (issue #6461).
//!
//! [`close_inherited_descriptors`] closes that window for one command: just
//! before `exec`, the child marks every descriptor above stderr close-on-exec.
//! After `fork` the child has one thread, so no new descriptor can appear
//! between the scan and `exec`. On Linux std creates pipes with `pipe2` and
//! `O_CLOEXEC`, which has no such window, so the function does nothing there.

use std::process::Command;

/// Make `command` start its child without any descriptor above stderr that it
/// did not configure.
///
/// Use it for a child that lives while Fallow waits on other pipes, for
/// example a batch reader or a companion process. On Apple targets the spawn
/// then uses `fork` and `exec` instead of `posix_spawn`, so do not use it for
/// many short-lived commands. On other targets it does nothing.
pub fn close_inherited_descriptors(command: &mut Command) {
    #[cfg(target_vendor = "apple")]
    apple::install(command);
    #[cfg(not(target_vendor = "apple"))]
    let _ = command;
}

#[cfg(target_vendor = "apple")]
#[expect(
    unsafe_code,
    reason = "pre_exec and the descriptor calls in the child are FFI"
)]
mod apple {
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    /// Room for descriptors that other threads open between the size probe in
    /// the parent and the scan in the child.
    const LIST_HEADROOM: usize = 256;

    /// Scan limit for the fallback when the soft descriptor limit is
    /// unlimited.
    const UNLIMITED_SCAN_LIMIT: libc::c_int = 1 << 20;

    pub(super) fn install(command: &mut Command) {
        let mut listing = vec![EMPTY_FDINFO; open_descriptor_count() + LIST_HEADROOM];
        let scan_limit = descriptor_scan_limit();
        let hook = move || {
            mark_all_close_on_exec(&mut listing, scan_limit);
            Ok(())
        };
        // SAFETY: the hook runs in the child between `fork` and `exec`. It
        // calls only `getpid`, `proc_pidinfo` and `fcntl`, which are system
        // calls with no locks, and it writes only into a buffer that the
        // parent allocated before the fork.
        unsafe {
            command.pre_exec(hook);
        }
    }

    const EMPTY_FDINFO: libc::proc_fdinfo = libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };

    fn open_descriptor_count() -> usize {
        let pid = current_pid();
        // SAFETY: a null buffer with size zero asks only for the size of the
        // listing, so the kernel writes nothing.
        let bytes =
            unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        usize::try_from(bytes).unwrap_or(0) / size_of::<libc::proc_fdinfo>()
    }

    fn current_pid() -> libc::pid_t {
        // SAFETY: `getpid` has no preconditions and cannot fail.
        unsafe { libc::getpid() }
    }

    fn descriptor_scan_limit() -> libc::c_int {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a valid, writable `rlimit`.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
            return UNLIMITED_SCAN_LIMIT;
        }
        libc::c_int::try_from(limit.rlim_cur)
            .map_or(UNLIMITED_SCAN_LIMIT, |cur| cur.min(UNLIMITED_SCAN_LIMIT))
    }

    /// Runs in the child after `fork`. It must not allocate or take a lock.
    fn mark_all_close_on_exec(listing: &mut [libc::proc_fdinfo], scan_limit: libc::c_int) {
        let capacity = size_of_val(listing);
        let Ok(capacity_arg) = libc::c_int::try_from(capacity) else {
            mark_range_close_on_exec(scan_limit);
            return;
        };
        let pid = current_pid();
        // SAFETY: `listing` is a writable buffer of `capacity` bytes.
        let bytes = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                listing.as_mut_ptr().cast(),
                capacity_arg,
            )
        };
        let Ok(bytes) = usize::try_from(bytes) else {
            mark_range_close_on_exec(scan_limit);
            return;
        };
        // A full buffer can mean that the listing did not fit.
        if bytes == 0 || bytes >= capacity {
            mark_range_close_on_exec(scan_limit);
            return;
        }
        let count = bytes / size_of::<libc::proc_fdinfo>();
        for entry in &listing[..count] {
            mark_close_on_exec(entry.proc_fd);
        }
    }

    fn mark_range_close_on_exec(scan_limit: libc::c_int) {
        for fd in 3..scan_limit {
            mark_close_on_exec(fd);
        }
    }

    fn mark_close_on_exec(fd: libc::c_int) {
        if fd <= libc::STDERR_FILENO {
            return;
        }
        // SAFETY: `fcntl` with `F_GETFD` only reads the flags of `fd` and fails
        // with `EBADF` when `fd` is not open.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || flags & libc::FD_CLOEXEC != 0 {
            return;
        }
        // SAFETY: `fd` is open, and setting `FD_CLOEXEC` changes only its
        // flags in this child.
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    }
}

#[cfg(all(test, target_vendor = "apple"))]
#[expect(
    unsafe_code,
    clippy::expect_used,
    reason = "the test makes an inheritable pipe through FFI and fails at the exact setup step"
)]
mod tests {
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::close_inherited_descriptors;

    /// An inheritable pipe, as std leaves it between `pipe()` and
    /// `set_cloexec()`.
    fn inheritable_pipe() -> (File, File) {
        let mut fds = [0; 2];
        // SAFETY: `fds` has room for the two descriptors that `pipe` writes.
        let result = unsafe { libc::pipe(fds.as_mut_ptr()) };
        assert_eq!(result, 0, "pipe failed");
        // SAFETY: `pipe` returned this descriptor and nothing else owns it.
        let read_end = unsafe { File::from_raw_fd(fds[0]) };
        // SAFETY: `pipe` returned this descriptor and nothing else owns it.
        let write_end = unsafe { File::from_raw_fd(fds[1]) };
        (read_end, write_end)
    }

    /// Spawn a child that waits on stdin while an inheritable pipe is open,
    /// close the parent's write end, and report whether the reader sees
    /// end-of-file while the child is still alive.
    fn reader_sees_eof(isolate: bool) -> bool {
        let (mut read_end, write_end) = inheritable_pipe();
        let mut command = Command::new("/bin/cat");
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if isolate {
            close_inherited_descriptors(&mut command);
        }
        let mut child = command.spawn().expect("spawn cat");
        drop(write_end);

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = read_end.read_to_end(&mut buf);
            let _ = tx.send(());
        });
        let eof = rx.recv_timeout(Duration::from_secs(2)).is_ok();

        drop(child.stdin.take());
        let _ = child.wait();
        eof
    }

    /// Selects the scenario of [`inherited_pipe_probe`] in a child test run.
    const PROBE_ENV: &str = "FALLOW_INHERITED_FDS_PROBE";

    /// The scenario opens an inheritable pipe, which any other test thread
    /// that spawns a child would inherit. It runs alone in a new test process
    /// so that no other test can hold the pipe or receive it.
    fn run_probe(mode: &str) {
        let output = Command::new(std::env::current_exe().expect("test binary path"))
            .args([
                "--exact",
                "inherited_fds::tests::inherited_pipe_probe",
                "--ignored",
                "--test-threads=1",
            ])
            .env(PROBE_ENV, mode)
            .output()
            .expect("run the probe");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "the {mode} probe failed: {stdout}"
        );
    }

    #[test]
    #[ignore = "runs only as a child of the inherited pipe tests"]
    fn inherited_pipe_probe() {
        match std::env::var(PROBE_ENV).as_deref() {
            Ok("isolate") => assert!(
                reader_sees_eof(true),
                "the child kept the write end of a pipe it inherited"
            ),
            Ok("control") => assert!(
                !reader_sees_eof(false),
                "the control should show that the child inherits the pipe"
            ),
            _ => panic!("set {PROBE_ENV} to isolate or control"),
        }
    }

    #[test]
    fn a_long_lived_child_does_not_hold_an_inherited_pipe() {
        run_probe("isolate");
    }

    #[test]
    fn an_unisolated_child_holds_the_inherited_pipe() {
        run_probe("control");
    }

    #[test]
    fn an_isolated_child_keeps_its_configured_stdio() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "read line; echo \"got $line\""])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        close_inherited_descriptors(&mut command);
        let mut child = command.spawn().expect("spawn sh");
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().expect("stdin pipe");
            writeln!(stdin, "ping").expect("write request");
        }
        let output = child.wait_with_output().expect("wait for sh");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "got ping\n");
    }

    #[test]
    fn a_missing_executable_still_reports_not_found() {
        let mut command = Command::new("/nonexistent/fallow-test-binary");
        close_inherited_descriptors(&mut command);
        let error = command.spawn().expect_err("the binary does not exist");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}
