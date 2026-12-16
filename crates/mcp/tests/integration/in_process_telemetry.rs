#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! Each tool call gives one telemetry event: from the CLI run when the call
//! runs the CLI, or from the server when the call runs in its process. The
//! test drives the MCP server over stdio with `FALLOW_TELEMETRY=inspect`,
//! which prints each event on stderr instead of sending it.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const RESPONSE_TIMEOUT: Duration = Duration::from_mins(3);
/// The record process ends after the answer; this bounds the wait for it.
const EVENT_WAIT: Duration = Duration::from_secs(20);
/// How long a test waits after the last expected event for an extra one.
const SETTLE: Duration = Duration::from_secs(2);

#[test]
fn an_in_process_call_and_a_cli_call_each_give_one_event() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let mut server = McpServer::start(home.path(), Some("on"));
    let root = serde_json::json!({ "root": project.path() });

    server.call("project", &root);
    server.call(
        "project",
        &serde_json::json!({"root":project.path(),"view":"suppressions"}),
    );
    wait_for_spool(home.path(), &["project", "project"]);

    thread::sleep(SETTLE);
    let spool = spool_text(home.path());
    assert_eq!(count(&spool, "\"mcp_tool\":\"project\""), 2, "{spool}");
    assert_eq!(
        count(&spool, "\"mcp_operation\":\"suppressions\""),
        1,
        "{spool}"
    );
    assert_eq!(
        count(&spool, "\"integration_surface\":\"mcp\""),
        2,
        "{spool}"
    );
}

/// Each counted tool reads its count from its real output. The project is a
/// Git repository with one commit and one change, so the change-scoped
/// tools have a base.
#[test]
fn every_counted_tool_reports_a_count_from_its_real_output() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let git = |args: &[&str]| fallow_engine::git_fixture::fixture_git(project.path(), args);
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.email=test@example.com",
        "-c",
        "user.name=Test",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "base",
    ]);
    std::fs::write(
        project.path().join("src/orphan.ts"),
        "export const lost = 2;\n",
    )
    .expect("orphan");
    let home = tempfile::tempdir().expect("home");
    let mut server = McpServer::start(home.path(), Some("on"));
    let root = project.path().to_string_lossy().into_owned();
    let calls = [
        (
            "analyze",
            serde_json::json!({ "root": root,"kind":"dead-code" }),
        ),
        (
            "analyze",
            serde_json::json!({ "root": root,"kind":"architecture" }),
        ),
        (
            "analyze",
            serde_json::json!({ "root": root,"kind": "duplication" }),
        ),
        (
            "analyze",
            serde_json::json!({ "root": root,"kind":"health" }),
        ),
        ("audit", serde_json::json!({ "root": root, "base": "HEAD" })),
    ];
    for (tool, arguments) in &calls {
        server.call(tool, arguments);
    }
    wait_for_spool(
        home.path(),
        &["analyze", "analyze", "analyze", "analyze", "audit"],
    );
    let spool = spool_text(home.path());
    for operation in [
        "dead-code",
        "architecture",
        "duplication",
        "health",
        "report",
    ] {
        let event = spool
            .lines()
            .find(|line| line.contains(&format!("\"mcp_operation\":\"{operation}\"")))
            .unwrap_or_else(|| panic!("Missing {operation} in {spool}"));
        assert!(event.contains("\"result_count_bucket\""), "{event}");
    }
    let analyze = spool
        .lines()
        .find(|line| line.contains("\"mcp_operation\":\"dead-code\""))
        .unwrap();
    // `run_scope: unknown` marks the event of the server, not of a CLI run.
    assert!(analyze.contains("\"run_scope\":\"unknown\""), "{analyze}");
    assert!(analyze.contains("\"findings_present\":true"), "{analyze}");
}

#[test]
fn a_task_call_gives_one_event() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let mut server = McpServer::start(home.path(), Some("on"));
    server.call_as_task("audit", &serde_json::json!({ "root": project.path() }));
    wait_for_spool(home.path(), &["audit"]);
    thread::sleep(SETTLE);
    let spool = spool_text(home.path());
    assert_eq!(count(&spool, "\"mcp_tool\":\"audit\""), 1, "{spool}");
}

#[test]
fn in_inspect_mode_an_in_process_call_prints_its_event() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let mut server = McpServer::start(home.path(), Some("inspect"));
    server.call("project", &serde_json::json!({ "root": project.path() }));
    server.wait_for_events("\"mcp_tool\": \"project\"", 1);
    thread::sleep(SETTLE);
    let stderr = server.stderr();
    assert_eq!(count(&stderr, "\"mcp_tool\": \"project\""), 1, "{stderr}");
    assert!(
        stderr.contains("\"workflow\": \"project_inventory\""),
        "{stderr}"
    );
}

/// The spool lines of the temporary home. The CLI run of a fallback call
/// and the record process of an in-process call both append to it.
fn spool_text(home: &Path) -> String {
    find_spool(home)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
}

/// The config folder differs per platform, so the test searches the home.
fn find_spool(dir: &Path) -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_spool(&path) {
                return Some(found);
            }
        } else if path.ends_with("telemetry-spool.jsonl") {
            return Some(path);
        }
    }
    None
}

fn wait_for_spool(home: &Path, tools: &[&str]) {
    let deadline = Instant::now() + EVENT_WAIT;
    loop {
        let spool = spool_text(home);
        let missing: Vec<&&str> = tools
            .iter()
            .filter(|tool| !spool.contains(&format!("\"mcp_tool\":\"{tool}\"")))
            .collect();
        if missing.is_empty() && spool.lines().count() >= tools.len() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no spooled event for {missing:?}; spool: {spool}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_failed_in_process_call_gives_a_failed_event() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let mut server = McpServer::start(home.path(), Some("on"));
    // `inspect` with kind=file and no `file` parameter fails in the server process.
    server.call_raw(
        "inspect",
        &serde_json::json!({"kind":"file", "root": project.path() }),
    );
    wait_for_spool(home.path(), &["inspect"]);
    let spool = spool_text(home.path());
    assert!(spool.contains("\"outcome\":\"failed\""), "{spool}");
    assert!(
        spool.contains("\"failure_reason\":\"validation\""),
        "{spool}"
    );
}

#[test]
fn validation_refusals_removed_tools_truncation_and_code_execute_record_friction_events() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let mut server = McpServer::start_with(
        home.path(),
        Some("inspect"),
        &crate::signed_extensions::binary("fallow-connect"),
        &[("FALLOW_MCP_MAX_OUTPUT_BYTES", "64")],
    );

    // 1. `group.validate` failure records against the requested operation with `validation`.
    server.call_raw(
        "analyze",
        &serde_json::json!({ "kind": "health", "bogus_param": true }),
    );
    server.wait_for_events("\"mcp_tool\": \"analyze\"", 1);
    let stderr = server.stderr();
    assert!(
        stderr.contains("\"workflow\": \"health\"")
            && stderr.contains("\"failure_reason\": \"validation\""),
        "expected health validation event on group.validate failure: {stderr}"
    );

    // 2. Retired v3 tool name records against its static v4 replacement as `validation`.
    let before_removed = stderr.len();
    server.call_raw("find_dupes", &serde_json::json!({ "root": project.path() }));
    server.wait_for_events("\"workflow\": \"duplication\"", 1);
    let stderr = server.stderr();
    let removed_chunk = &stderr[before_removed..];
    assert!(
        removed_chunk.contains("\"mcp_tool\": \"analyze\"")
            && removed_chunk.contains("\"workflow\": \"duplication\"")
            && removed_chunk.contains("\"failure_reason\": \"validation\""),
        "expected static replacement validation event for removed v3 tool: {removed_chunk}"
    );

    // 3. Over-limit refusal records `report_truncated: true` and `size_limit`.
    let before_limit = stderr.len();
    server.call_raw(
        "project",
        &serde_json::json!({ "view": "info", "root": project.path() }),
    );
    server.wait_for_events("\"mcp_tool\": \"project\"", 1);
    let stderr = server.stderr();
    let limit_chunk = &stderr[before_limit..];
    assert!(
        limit_chunk.contains("\"report_truncated\": true")
            && limit_chunk.contains("\"truncation_reason\": \"size_limit\""),
        "expected over-limit truncation event: {limit_chunk}"
    );

    // 4. `code_execute` is tracked and classifies validation refusals.
    let before_code_execute = stderr.len();
    let code_execute_resp = server.call_raw(
        "code_execute",
        &serde_json::json!({
            "root": project.path(),
            "code": "return 1;",
            "bogus_param": true,
        }),
    );
    server.wait_for_events("\"mcp_tool\": \"code_execute\"", 1);
    let stderr = server.stderr();
    let code_execute_chunk = &stderr[before_code_execute..];
    assert!(
        code_execute_chunk.contains("\"mcp_tool\": \"code_execute\"")
            && code_execute_chunk.contains("\"workflow\": \"unknown\"")
            && code_execute_chunk.contains("\"failure_reason\": \"validation\""),
        "expected code_execute validation telemetry event:\nresp={code_execute_resp}\nevent={code_execute_chunk}"
    );
}

/// A `fallow` wrapper that logs each argument list, so a test sees which
/// telemetry processes the server starts.
#[cfg(unix)]
fn logging_binary(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let log = dir.join("calls.log");
    let script = dir.join("fallow-logged");
    fallow_engine::stub_executable::write_stub_executable(
        &script,
        &format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            crate::signed_extensions::binary("fallow-connect").display()
        ),
    );
    (script, log)
}

#[cfg(unix)]
#[test]
fn a_kill_switch_starts_no_telemetry_process() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let (binary, log) = logging_binary(home.path());
    let mut server =
        McpServer::start_with(home.path(), Some("on"), &binary, &[("DO_NOT_TRACK", "yes")]);
    server.call("project", &serde_json::json!({ "root": project.path() }));
    thread::sleep(SETTLE);
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(!calls.contains("telemetry"), "{calls}");
}

#[cfg(unix)]
#[test]
fn with_telemetry_off_the_server_reads_the_state_once_and_records_nothing() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let (binary, log) = logging_binary(home.path());
    let mut server = McpServer::start_with(home.path(), None, &binary, &[]);
    let root = serde_json::json!({ "root": project.path() });
    server.call("project", &root);
    server.call("project", &root);
    thread::sleep(SETTLE);
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(count(&calls, "telemetry status"), 1, "{calls}");
    assert_eq!(count(&calls, "telemetry record"), 0, "{calls}");
}

/// The answer of a call must not wait for the telemetry state. The wrapper
/// makes `fallow telemetry status` take four seconds; a project this small
/// answers well within two.
#[cfg(unix)]
#[test]
fn a_slow_status_read_does_not_delay_the_answer() {
    let project = tempfile::tempdir().expect("project");
    write_project(project.path());
    let home = tempfile::tempdir().expect("home");
    let script = home.path().join("fallow-slow-status");
    fallow_engine::stub_executable::write_stub_executable(
        &script,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = telemetry ]; then sleep 4; fi\nexec '{}' \"$@\"\n",
            crate::signed_extensions::binary("fallow-connect").display()
        ),
    );
    let mut server = McpServer::start_with(home.path(), Some("on"), &script, &[]);
    let root = serde_json::json!({ "root": project.path() });
    let started = Instant::now();
    server.call("project", &root);
    server.call("project", &root);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the answer waited {:?}",
        started.elapsed()
    );
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

fn write_project(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"telemetry-probe","main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("index");
}

/// The MCP server with its stderr collected.
struct McpServer {
    _installation: tempfile::TempDir,
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    stderr: Arc<Mutex<String>>,
    next_id: u64,
}

impl McpServer {
    fn start(home: &Path, telemetry: Option<&str>) -> Self {
        Self::start_with(
            home,
            telemetry,
            &crate::signed_extensions::binary("fallow-connect"),
            &[],
        )
    }

    fn start_with(
        home: &Path,
        telemetry: Option<&str>,
        binary: &Path,
        extra_env: &[(&str, &str)],
    ) -> Self {
        let (mut command, installation) =
            crate::signed_extensions::server(binary, "fallow-connect", &["telemetry", "feedback"]);
        command.env("FALLOW_MCP_ALLOW_ANY_ROOT", "1");
        for name in [
            "CI",
            "GITHUB_ACTIONS",
            "GITLAB_CI",
            "DO_NOT_TRACK",
            "FALLOW_TELEMETRY",
            "FALLOW_TELEMETRY_DEBUG",
            "FALLOW_TELEMETRY_DISABLED",
            "FALLOW_INTEGRATION_SURFACE",
            "FALLOW_MCP_TOOL",
        ] {
            command.env_remove(name);
        }
        if let Some(mode) = telemetry {
            command.env("FALLOW_TELEMETRY", mode);
        }
        for (key, value) in extra_env {
            command.env(key, value);
        }
        command
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("APPDATA", home.join("AppData"))
            .env("RUST_LOG", "off")
            // An unreachable host keeps every drain from a real upload, so
            // the spooled events stay on disk for the assertions.
            .env("FALLOW_API_URL", "http://127.0.0.1:9");
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn fallow-mcp");

        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        let stderr_pipe = child.stderr.take().expect("child stderr");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&stderr);
        thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                let mut text = sink.lock().expect("stderr lock");
                text.push_str(&line);
                text.push('\n');
            }
        });

        let mut server = Self {
            _installation: installation,
            child,
            stdin,
            lines,
            stderr,
            next_id: 1,
        };
        server.initialize();
        server
    }

    fn initialize(&mut self) {
        let id = self.take_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "telemetry-probe", "version": "0" }
            }
        }));
        let response = self.response(id);
        assert!(response["result"]["serverInfo"].is_object(), "{response}");
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
    }

    fn call(&mut self, tool: &str, arguments: &serde_json::Value) {
        let id = self.take_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments }
        }));
        let response = self.response(id);
        assert_ne!(
            response["result"]["isError"], true,
            "`{tool}` must succeed: {response}"
        );
    }

    /// Call `tool` and return the raw JSON-RPC response regardless of `isError`.
    fn call_raw(&mut self, tool: &str, arguments: &serde_json::Value) -> serde_json::Value {
        let id = self.take_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments }
        }));
        self.response(id)
    }

    /// Call `tool` as an MCP task and poll `tasks/get` until it settles.
    /// The call may fail: the test counts its event, not its answer.
    fn call_as_task(&mut self, tool: &str, arguments: &serde_json::Value) {
        let meta = serde_json::json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "telemetry-probe", "version": "0" },
            "io.modelcontextprotocol/clientCapabilities": {
                "extensions": { "io.modelcontextprotocol/tasks": {} }
            },
        });
        let id = self.take_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments, "_meta": meta }
        }));
        let created = self.response(id);
        assert_eq!(created["result"]["resultType"], "task", "{created}");
        let task_id = created["result"]["taskId"]
            .as_str()
            .expect("a task id")
            .to_owned();
        let deadline = Instant::now() + RESPONSE_TIMEOUT;
        loop {
            let id = self.take_id();
            self.send(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tasks/get",
                "params": { "taskId": task_id, "_meta": meta }
            }));
            let status = self.response(id)["result"]["status"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if matches!(status.as_str(), "completed" | "failed" | "cancelled") {
                return;
            }
            assert!(Instant::now() < deadline, "the task never settled");
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn stderr(&self) -> String {
        self.stderr.lock().expect("stderr lock").clone()
    }

    fn wait_for_events(&self, needle: &str, expected: usize) {
        let deadline = Instant::now() + EVENT_WAIT;
        while count(&self.stderr(), needle) < expected {
            assert!(
                Instant::now() < deadline,
                "no event with {needle}; stderr: {}",
                self.stderr()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send(&mut self, message: &serde_json::Value) {
        writeln!(self.stdin, "{message}").expect("write message");
        self.stdin.flush().expect("flush message");
    }

    fn response(&self, id: u64) -> serde_json::Value {
        loop {
            let line = self
                .lines
                .recv_timeout(RESPONSE_TIMEOUT)
                .unwrap_or_else(|err| panic!("no response for id {id}: {err}"));
            let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if message["id"].as_u64() == Some(id) {
                return message;
            }
        }
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
