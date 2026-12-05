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
//! process can hold the file busy. The `sh` child does not fork while the
//! file is open, and it exits before the function returns.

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
        .spawn()
        .expect("start sh to write the stub executable");
    let mut stdin = child.stdin.take().expect("stdin of the writer process");
    stdin
        .write_all(content.as_bytes())
        .expect("send the stub content to the writer process");
    drop(stdin);
    let status = child.wait().expect("wait for the writer process");
    assert!(
        status.success(),
        "the writer process failed for {}: {status}",
        path.display()
    );
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::Command;

    use super::write_stub_executable;

    /// Several threads write a script and run it at once. Each fork of one
    /// thread can hold the script of another thread open for writing. With a
    /// write in the test process, Linux rejects some of the runs.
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
}
