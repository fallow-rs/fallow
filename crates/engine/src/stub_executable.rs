//! Stub executables for tests that run a program they wrote.
//!
//! Linux refuses `exec` of a file while any process holds it open for
//! writing (`ETXTBSY`, "Text file busy"). A test binary runs tests on many
//! threads. When one thread writes a program and another thread forks a child
//! at that moment, the child keeps a copy of the write descriptor until its
//! own `exec`. `O_CLOEXEC` does not close the copy earlier. A write to a
//! temporary file and a rename do not help, because the copy refers to the
//! same file. The first thread can then fail to run its program, and so can
//! a `fallow` or `git` child that runs it.
//!
//! [`write_stub_executable`] and [`copy_stub_executable`] write the file in a
//! short-lived `sh` child. The test process never opens the file for writing,
//! so no fork of the test process can hold the file busy. Only `cat` or `cp`
//! holds the file open for writing, neither of them forks, and each exits
//! before the function returns.
//!
//! A file that a test only reads, or gives to a shell as an argument
//! (`sh <script>`), has no risk and needs no helper.

use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `content` to `path` with mode `0o755`, through a separate process.
///
/// Use this function for each script that a test later runs, directly or
/// through a child process. A direct `std::fs::write` in the test process can
/// make the run fail on Linux with "Text file busy".
///
/// # Panics
///
/// Panics when the writer process fails, for example when the parent
/// directory of `path` does not exist.
pub fn write_stub_executable(path: &Path, content: &str) {
    run_writer(
        "cat > \"$1\" && chmod 755 \"$1\"",
        &[path.as_os_str()],
        path,
        content.as_bytes(),
    );
}

/// Copy the program at `source` to `target` with mode `0o755`, through a
/// separate process.
///
/// Use this function in place of `std::fs::copy` for a program that a test
/// later runs, for example a stub binary from `CARGO_BIN_EXE_<name>`.
///
/// # Panics
///
/// Panics when the copy process fails, for example when `source` does not
/// exist.
pub fn copy_stub_executable(source: &Path, target: &Path) {
    run_writer(
        "cp \"$1\" \"$2\" && chmod 755 \"$2\"",
        &[source.as_os_str(), target.as_os_str()],
        target,
        &[],
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "a test helper starts the writer process without the analysis wrapper"
)]
#[cfg_attr(
    not(test),
    expect(
        clippy::expect_used,
        reason = "a test helper panics on a setup failure"
    )
)]
fn run_writer(script: &str, args: &[&OsStr], target: &Path, stdin_content: &[u8]) {
    let mut child = Command::new("sh")
        .args(["-c", script, "sh"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start sh to write the stub executable");
    let mut stdin = child.stdin.take().expect("stdin of the writer process");
    // A writer that exits early closes the pipe. Its exit status and stderr
    // name the cause, so the write error is reported only after them.
    let sent = stdin.write_all(stdin_content);
    drop(stdin);
    let output = child
        .wait_with_output()
        .expect("wait for the writer process");
    assert!(
        output.status.success(),
        "the writer process failed for {}: {}: {}",
        target.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    sent.expect("send the stub content to the writer process");
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::{copy_stub_executable, write_stub_executable};

    #[test]
    fn a_stub_keeps_its_content_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("stub with space.sh");
        let content = "#!/bin/sh\nprintf '%s\\n' \"$1\"\n";
        write_stub_executable(&script, content);
        assert_eq!(std::fs::read_to_string(&script).unwrap(), content);
        let mode = std::fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        let out = Command::new(&script).arg("hello").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "hello\n");
    }

    #[test]
    fn a_copied_stub_keeps_its_content_and_runs() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source.sh");
        std::fs::write(&source, "#!/bin/sh\necho copied\n").unwrap();
        let target = tmp.path().join("target dir/stub");
        std::fs::create_dir(target.parent().unwrap()).unwrap();
        copy_stub_executable(&source, &target);
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        let out = Command::new(&target).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "copied\n");
    }

    #[test]
    #[should_panic(expected = "the writer process failed for")]
    fn a_failed_copy_names_the_writer_failure() {
        let tmp = tempfile::tempdir().unwrap();
        copy_stub_executable(&tmp.path().join("missing"), &tmp.path().join("stub"));
    }

    /// The content is larger than a pipe buffer, so the send fails with a
    /// broken pipe after the writer exits. The panic still names the path and
    /// the exit status of the writer.
    #[test]
    #[should_panic(expected = "the writer process failed for")]
    fn a_failed_write_names_the_writer_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let content = format!("#!/bin/sh\n{}", "#\n".repeat(1 << 17));
        write_stub_executable(&tmp.path().join("missing/stub.sh"), &content);
    }
}
