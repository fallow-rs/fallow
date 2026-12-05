//! Stub executables for tests that run a script they wrote.
//!
//! Linux refuses `exec` of a file while any process holds it open for
//! writing (`ETXTBSY`, "Text file busy"). The test binary runs tests on many
//! threads. When one thread writes a script and another thread forks a child
//! at that moment, the child keeps a copy of the write descriptor until its
//! own `exec`. `O_CLOEXEC` does not close the copy earlier. The first thread
//! can then fail to run its script.
//!
//! [`write_stub_executable`] writes the file in a short-lived `sh` child. The
//! test process never opens the file for writing, so no fork of the test
//! process can hold the file busy. Only `cat` holds the file open for
//! writing, `cat` does not fork, and it exits before the function returns.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `content` to `path` with mode `0o755`, through a separate process.
///
/// Use this function for each script that a test later runs. A direct
/// `std::fs::write` in the test process can make the run fail on Linux with
/// "Text file busy".
pub fn write_stub_executable(path: &Path, content: &str) {
    let mut child = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start sh to write the stub executable");
    let mut stdin = child.stdin.take().expect("stdin of the writer process");
    // A writer that exits early closes the pipe. Its exit status and stderr
    // name the cause, so the write error is reported only after them.
    let sent = stdin.write_all(content.as_bytes());
    drop(stdin);
    let output = child
        .wait_with_output()
        .expect("wait for the writer process");
    assert!(
        output.status.success(),
        "the writer process failed for {}: {}: {}",
        path.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    sent.expect("send the stub content to the writer process");
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::write_stub_executable;

    /// Several threads write a script and run it at once, so each write meets
    /// forks of other threads. On Linux, a write that a fork can inherit makes
    /// some runs fail with "Text file busy".
    #[test]
    fn a_stub_written_next_to_parallel_forks_runs() {
        const THREADS: usize = 8;
        const RUNS: usize = 50;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let failures: Vec<String> = std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(THREADS);
            for thread in 0..THREADS {
                handles.push(scope.spawn(move || {
                    let mut failures = Vec::new();
                    for run in 0..RUNS {
                        let script: PathBuf = dir.join(format!("stub-{thread}-{run}.sh"));
                        write_stub_executable(&script, "#!/bin/sh\nexit 0\n");
                        match Command::new(&script).status() {
                            Ok(status) if status.success() => {}
                            Ok(status) => failures.push(format!("{status}")),
                            Err(error) => failures.push(error.to_string()),
                        }
                    }
                    failures
                }));
            }
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap())
                .collect()
        });
        assert!(failures.is_empty(), "stub runs failed: {failures:?}");
    }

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
