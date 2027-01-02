#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

//! Server-subcommand dispatch for the multicall binary.
//!
//! `fallow-multicall lsp-server` / `mcp-server` must reach the bundled LSP and
//! MCP server entries. The `--version` routing tests prove each subcommand
//! lands in the correct server (each prints its own binary name), and the LSP
//! handshake test proves the server actually serves protocol when started as a
//! multicall subcommand, not just that the entry was called.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const MULTICALL: &str = env!("CARGO_BIN_EXE_fallow-multicall");

#[test]
fn lsp_server_subcommand_reports_lsp_version() {
    let out = Command::new(MULTICALL)
        .args(["lsp-server", "--version"])
        .output()
        .expect("run lsp-server --version");
    assert!(out.status.success(), "lsp-server --version exited non-zero");
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    assert!(
        stdout.trim().starts_with("fallow-lsp "),
        "lsp-server --version must route to the LSP entry: {stdout:?}"
    );
}

#[test]
fn mcp_server_subcommand_reports_mcp_version() {
    let out = Command::new(MULTICALL)
        .args(["mcp-server", "--version"])
        .output()
        .expect("run mcp-server --version");
    assert!(out.status.success(), "mcp-server --version exited non-zero");
    let stdout = String::from_utf8(out.stdout).expect("utf8 stdout");
    assert!(
        stdout.trim().starts_with("fallow-mcp "),
        "mcp-server --version must route to the MCP entry: {stdout:?}"
    );
}

#[test]
fn lsp_server_subcommand_completes_initialize_handshake() {
    let mut child = Command::new(MULTICALL)
        .arg("lsp-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lsp-server");

    // Keep `stdin` in scope through the read so the server does not see EOF and
    // shut down before it answers the request.
    let mut stdin = child.stdin.take().expect("child stdin");
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{},"processId":null,"rootUri":null}}"#;
    write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).expect("write initialize");
    stdin.flush().expect("flush initialize");

    let mut stdout = child.stdout.take().expect("child stdout");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(read_lsp_message(&mut stdout));
    });

    let Ok(response) = rx.recv_timeout(Duration::from_secs(20)) else {
        let _ = child.kill();
        panic!("timed out waiting for the LSP initialize response");
    };
    let _ = child.kill();
    let _ = child.wait();

    assert!(
        response.contains("\"result\""),
        "initialize reply must carry a result: {response}"
    );
    assert!(
        response.contains("\"capabilities\""),
        "initialize reply must advertise capabilities: {response}"
    );
}

/// A project, a home directory and a copy of the multicall binary under the
/// file name `exe_name`. The copy has its own directory, so a `fallow-mcp` of
/// the same build directory is not on `PATH`. That directory is outside the
/// project, because a user-level launcher must not be a file of the project.
struct AgentSetup {
    scratch: tempfile::TempDir,
    exe: std::path::PathBuf,
}

impl AgentSetup {
    fn new(exe_name: &str) -> Self {
        let scratch = tempfile::tempdir().expect("create scratch directory");
        for dir in ["project", "home", "bin"] {
            std::fs::create_dir_all(scratch.path().join(dir)).expect("create scratch folder");
        }
        std::fs::write(
            scratch.path().join("project/package.json"),
            r#"{"name": "scratch"}"#,
        )
        .expect("write package.json");
        let exe = scratch
            .path()
            .join("bin")
            .join(format!("{exe_name}{}", std::env::consts::EXE_SUFFIX));
        let source = std::path::Path::new(MULTICALL);
        #[cfg(unix)]
        fallow_engine::stub_executable::copy_stub_executable(source, &exe);
        #[cfg(not(unix))]
        std::fs::copy(source, &exe).expect("copy multicall binary");
        Self { scratch, exe }
    }

    /// The same setup, started through the symlink `link_name` in the
    /// directory of the binary.
    #[cfg(unix)]
    fn through_symlink(exe_name: &str, link_name: &str) -> Self {
        let Self { scratch, exe } = Self::new(exe_name);
        let link = exe.with_file_name(link_name);
        std::os::unix::fs::symlink(&exe, &link).expect("link multicall binary");
        Self { scratch, exe: link }
    }

    /// Setup writes an entry, and the later runs recognize it.
    fn assert_owns_entry(&self, scope: &[&str]) {
        for (action, status) in [
            ("install", "written"),
            ("install", "unchanged"),
            ("uninstall", "removed"),
        ] {
            assert_eq!(
                self.run(action, scope),
                (Some(0), status.to_string(), None),
                "{action} {scope:?}"
            );
        }
    }

    /// Setup writes no entry, and the later runs find no foreign one.
    fn assert_writes_no_entry(&self, scope: &[&str]) {
        for _ in 0..2 {
            let (_, status, reason) = self.run("install", scope);
            assert_eq!(
                (status.as_str(), reason.as_deref()),
                ("skipped", Some("mcp_entry_unavailable")),
                "{scope:?}"
            );
        }
        let (code, _, reason) = self.run("uninstall", scope);
        assert_eq!(code, Some(0), "{scope:?}");
        assert_ne!(reason.as_deref(), Some("mcp_entry_foreign"), "{scope:?}");
    }

    /// Run `fallow setup agent <action>` for Codex. Returns the exit code and
    /// the `status` and `reason` of the MCP step.
    fn run(&self, action: &str, scope: &[&str]) -> (Option<i32>, String, Option<String>) {
        let home = self.scratch.path().join("home");
        let out = Command::new(&self.exe)
            .args(["setup", "agent", action, "--harness", "codex"])
            .args(scope)
            .arg("--root")
            .arg(self.scratch.path().join("project"))
            .args(["--format", "json"])
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("PATH", self.exe.parent().expect("binary directory"))
            .env_remove("CODEX_HOME")
            .env("CLAUDECODE", "")
            .env("CODEX_THREAD_ID", "")
            .env("CURSOR_AGENT", "")
            .output()
            .expect("run fallow setup agent");
        let report: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("setup agent prints JSON");
        let step = report["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .find(|step| step["step"] == "mcp")
            .unwrap_or_else(|| panic!("no MCP step: {report}"));
        (
            out.status.code(),
            step["status"].as_str().expect("status").to_string(),
            step["reason"].as_str().map(str::to_string),
        )
    }
}

const AGENT_SCOPES: [&[&str]; 2] = [&[], &["--user"]];

/// `fallow setup agent` accepts the running binary as the MCP launcher when
/// `mcp-server --version` prints the MCP server version. A later run must
/// recognize the entry, or it refuses to update it and uninstall leaves it.
#[test]
fn agent_setup_owns_the_mcp_entry_of_a_binary_named_fallow() {
    let setup = AgentSetup::new("fallow");
    for scope in AGENT_SCOPES {
        setup.assert_owns_entry(scope);
    }
}

/// A release asset keeps its download name until the user renames it. Setup
/// recognizes its own entry by the file name `fallow`, so it must not write
/// an entry for another name.
#[test]
fn agent_setup_writes_no_mcp_entry_for_a_binary_with_another_name() {
    let setup = AgentSetup::new("fallow-darwin-arm64");
    for scope in AGENT_SCOPES {
        setup.assert_writes_no_entry(scope);
    }
}

/// The file name that counts is the one in the written command. A project
/// entry uses the resolved path. A user-level entry uses the path that the
/// system reports for the process: macOS keeps the symlink, Linux resolves it.
#[cfg(unix)]
#[test]
fn agent_setup_judges_a_symlinked_binary_by_the_name_in_the_entry() {
    let setup = AgentSetup::through_symlink("fallow-darwin-arm64", "fallow");
    setup.assert_writes_no_entry(&[]);
    if cfg!(target_os = "macos") {
        setup.assert_owns_entry(&["--user"]);
    } else {
        setup.assert_writes_no_entry(&["--user"]);
    }
}

/// Read one `Content-Length` framed LSP message body from `reader`.
fn read_lsp_message(reader: &mut impl Read) -> String {
    let mut buffered = BufReader::new(reader);
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if buffered.read_line(&mut line).expect("read header line") == 0 {
            return String::new();
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("Content-Length:") {
            content_length = value.trim().parse().expect("parse Content-Length");
        }
    }
    let mut body = vec![0u8; content_length];
    buffered.read_exact(&mut body).expect("read message body");
    String::from_utf8(body).expect("utf8 message body")
}
