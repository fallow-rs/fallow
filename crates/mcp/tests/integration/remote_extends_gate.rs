#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! End-to-end tests for `FALLOW_MCP_ALLOW_REMOTE_EXTENDS` over stdio.
//!
//! Spins up a real local TCP listener and verifies that:
//! - with `FALLOW_MCP_ALLOW_REMOTE_EXTENDS` unset, `allow_remote_extends: true`
//!   is refused with `FALLOW_MCP_REMOTE_EXTENDS_DISABLED` and makes zero
//!   connections (on both direct tools and Code Mode);
//! - with `FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1`, `allow_remote_extends: true` is
//!   honored and reaches the config loader (listener receives a connection).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

struct LocalListener {
    port: u16,
    connections: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LocalListener {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local listener");
        let port = listener.local_addr().expect("local addr").port();
        listener
            .set_nonblocking(true)
            .expect("set nonblocking listener");
        let connections = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let conns_clone = Arc::clone(&connections);
        let stop_clone = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_clone.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        conns_clone.fetch_add(1, Ordering::SeqCst);
                        drop(stream);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            connections,
            stop,
            handle: Some(handle),
        }
    }

    fn count(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

impl Drop for LocalListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct McpSession {
    child: Child,
    stdin: ChildStdin,
    incoming: Receiver<serde_json::Value>,
    next_id: u64,
}

impl McpSession {
    fn start(allow_remote_extends_env: Option<&str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fallow-mcp"));
        command
            .env("FALLOW_TELEMETRY_DISABLED", "1")
            .env("FALLOW_MCP_ALLOW_ANY_ROOT", "1")
            .env("RUST_LOG", "off")
            .env_remove("FALLOW_MCP_ALLOW_REMOTE_EXTENDS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(value) = allow_remote_extends_env {
            command.env("FALLOW_MCP_ALLOW_REMOTE_EXTENDS", value);
        }
        let mut child = command.spawn().expect("spawn fallow-mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else {
                    break;
                };
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line)
                    && tx.send(value).is_err()
                {
                    break;
                }
            }
        });
        let mut session = Self {
            child,
            stdin,
            incoming: rx,
            next_id: 1,
        };
        let id = session.send_request(
            "initialize",
            &serde_json::json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "remote-extends-test", "version": "0" }
            }),
        );
        let init = session.read_response(id);
        assert!(init.get("result").is_some(), "{init}");
        writeln!(
            session.stdin,
            "{}",
            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
        )
        .expect("write initialized");
        session.stdin.flush().expect("flush");
        session
    }

    fn send_request(&mut self, method: &str, params: &serde_json::Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(
            self.stdin,
            "{}",
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            })
        )
        .expect("write request");
        self.stdin.flush().expect("flush");
        id
    }

    fn read_response(&self, id: u64) -> serde_json::Value {
        let deadline = std::time::Instant::now() + RESPONSE_TIMEOUT;
        loop {
            let remaining = deadline
                .checked_duration_since(std::time::Instant::now())
                .expect("timeout waiting for MCP response");
            let msg = self
                .incoming
                .recv_timeout(remaining)
                .expect("MCP server closed stream");
            if msg.get("method").is_none() && msg["id"] == id {
                return msg;
            }
        }
    }

    fn call(&mut self, name: &str, arguments: &serde_json::Value) -> serde_json::Value {
        let id = self.send_request(
            "tools/call",
            &serde_json::json!({ "name": name, "arguments": arguments }),
        );
        self.read_response(id)
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn project_extending_local(port: u16) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    write_project(dir.path(), port);
    dir
}

fn write_project(root: &Path, port: u16) {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"remote-extends-fixture","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("write index.ts");
    std::fs::write(
        root.join(".fallowrc.json"),
        serde_json::json!({
            "extends": format!("https://127.0.0.1:{port}/base.json")
        })
        .to_string(),
    )
    .expect("write .fallowrc.json");
}

#[test]
fn allow_remote_extends_is_refused_without_server_opt_in() {
    let listener = LocalListener::start();
    let project = project_extending_local(listener.port);
    let mut session = McpSession::start(None);

    let direct = session.call(
        "analyze",
        &serde_json::json!({
            "kind": "dead-code",
            "root": project.path(),
            "allow_remote_extends": true
        }),
    );
    assert_eq!(direct["result"]["isError"], true, "{direct}");
    let text = direct["result"]["content"][0]["text"]
        .as_str()
        .expect("error text");
    let body: serde_json::Value = serde_json::from_str(text).expect("json error");
    assert_eq!(body["code"], "FALLOW_MCP_REMOTE_EXTENDS_DISABLED", "{body}");
    assert_eq!(body["exit_code"], 2, "{body}");
    assert_eq!(
        listener.count(),
        0,
        "refused direct call must make zero network connections"
    );

    let code_mode = session.call(
        "code_execute",
        &serde_json::json!({
            "root": project.path(),
            "code": "return fallow.analyze({ kind: 'dead-code', allow_remote_extends: true });"
        }),
    );
    assert_eq!(code_mode["result"]["isError"], true, "{code_mode}");
    let cm_text = code_mode["result"]["content"][0]["text"]
        .as_str()
        .expect("code mode error text");
    assert!(
        cm_text.contains("FALLOW_MCP_REMOTE_EXTENDS_DISABLED"),
        "{cm_text}"
    );
    assert_eq!(
        listener.count(),
        0,
        "refused Code Mode call must make zero network connections"
    );
}

#[test]
fn allow_remote_extends_works_with_server_opt_in() {
    let listener = LocalListener::start();
    let project = project_extending_local(listener.port);
    let mut session = McpSession::start(Some("1"));

    let response = session.call(
        "analyze",
        &serde_json::json!({
            "kind": "dead-code",
            "root": project.path(),
            "allow_remote_extends": true
        }),
    );
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("response text");
    assert!(
        !text.contains("FALLOW_MCP_REMOTE_EXTENDS_DISABLED"),
        "server opt-in must permit allow_remote_extends: {text}"
    );
    assert!(
        listener.count() >= 1,
        "expected outbound fetch attempt when FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1, got {} connections",
        listener.count()
    );
}
