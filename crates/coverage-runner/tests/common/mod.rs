#![allow(dead_code, reason = "shared harness included by multiple test crates")]

use std::path::{Path, PathBuf};
use std::process::Command;

/// Typed return from a CLI binary invocation.
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// The exit code of a finished process.
///
/// # Panics
///
/// Panics when a signal ended the process, so an abort cannot pass an
/// assertion such as `code <= 1`.
pub fn exit_code(output: &std::process::Output) -> i32 {
    output.status.code().unwrap_or_else(|| {
        panic!(
            "the process was ended by a signal: {}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

impl CommandOutput {
    /// Convert the output of a finished process. Panics on a signal exit,
    /// see [`exit_code`].
    pub fn from_process(output: std::process::Output) -> Self {
        let code = exit_code(&output);
        let std::process::Output { stdout, stderr, .. } = output;
        Self {
            code,
            stdout: lossy_string(stdout),
            stderr: lossy_string(stderr),
        }
    }
}

/// Convert process output to a string, and replace each invalid UTF-8
/// sequence with U+FFFD.
fn lossy_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// Cargo only exports binary paths for the package under test. Build the
/// actual host once with the same test keys as the signed sidecar.
pub fn fallow_bin() -> PathBuf {
    static HOST: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let output = Command::new(env!("CARGO"))
            .args([
                "build",
                "-p",
                "fallow-cli",
                "--features",
                "test-sidecar-key",
                "--bin",
                "fallow",
                "--message-format=json",
            ])
            .output()
            .expect("build test host");
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find_map(|value| {
                (value["target"]["name"] == "fallow")
                    .then(|| value["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("Cargo emitted the test host")
    })
    .clone()
}

pub fn fixture_path(name: &str) -> PathBuf {
    let mut path = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    path.pop(); // crates/
    path.pop(); // project root
    path.push("tests/fixtures");
    path.push(name);
    path
}

pub fn git(dir: &Path, args: &[&str]) {
    fallow_engine::git_fixture::fixture_git(dir, args);
}
