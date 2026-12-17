#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! `coverage cloud-context` end to end, against a stubbed cloud.
//!
//! The tool is the only one in the runtime-coverage family whose evidence
//! comes over the network, so the parts worth pinning are the ones a unit test
//! on the argument builder cannot reach: that a `tools/call` with a key
//! actually reaches the runtime-context endpoint and comes back as the same
//! `runtime_coverage` block the local tools return, and that a server started
//! without a key refuses the call with a typed body. Both use the stdio server with a signed coverage extension
//! and a local HTTP server for Fallow Cloud.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const RESPONSE_TIMEOUT: Duration = Duration::from_mins(3);

/// A runtime-context payload for the `coverage-gaps` fixture: one function the
/// cloud saw called often enough to be a hot path, and one it tracked but
/// never saw called.
const RUNTIME_CONTEXT_BODY: &str = r#"{
  "data": {
    "repo": "acme/web",
    "window": { "period_days": 30 },
    "summary": {
      "trace_count": 20000,
      "deployments_seen": 2,
      "functions_tracked": 2,
      "functions_hit": 1,
      "functions_unhit": 1,
      "functions_untracked": 0,
      "coverage_percent": 50,
      "last_received_at": "2026-04-30T10:00:00.000Z"
    },
    "functions": [
      {
        "file_path": "src/covered.ts",
        "function_name": "covered",
        "line_number": 1,
        "start_line": 1,
        "end_line": 3,
        "hit_count": 5000,
        "tracking_state": "called",
        "deployments_observed": 2
      },
      {
        "file_path": "src/covered.ts",
        "function_name": "indirectlyCovered",
        "line_number": 5,
        "start_line": 5,
        "end_line": 7,
        "hit_count": 0,
        "tracking_state": "never_called",
        "never_called_source": "runtime_observed",
        "deployments_observed": 2
      }
    ],
    "warnings": []
  }
}"#;

#[test]
fn tools_list_advertises_the_cloud_tool_and_its_inputs() {
    let mut server = McpServer::start(None);
    let tools = server.list_tools();
    let tool = tools
        .as_array()
        .expect("tools array")
        .iter()
        .find(|tool| tool["name"] == "coverage")
        .expect("coverage must be registered");

    let properties = tool["inputSchema"]["properties"]
        .as_object()
        .expect("input schema properties");
    for parameter in [
        "repo",
        "project_id",
        "period_days",
        "environment",
        "commit_sha",
        "production",
        "top",
        "min_invocations_hot",
    ] {
        assert!(
            properties.contains_key(parameter),
            "{parameter} must be on the published input schema: {properties:?}"
        );
    }
    assert!(
        !properties.contains_key("api_key"),
        "the key is server environment, never a call argument: {properties:?}"
    );
}

#[test]
fn cloud_context_production_precedence() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"web","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/covered.ts"),
        include_str!("../../../../tests/fixtures/coverage-gaps/src/covered.ts"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { covered } from './covered'; covered();",
    )
    .unwrap();
    std::fs::write(
        root.join("src/caller.test.ts"),
        "import { indirectlyCovered } from './covered'; indirectlyCovered();",
    )
    .unwrap();
    for config in [false, true] {
        std::fs::write(
            root.join(".fallowrc.json"),
            format!(r#"{{"production":{config}}}"#),
        )
        .unwrap();
        for (production, variable) in [
            (None, None),
            (Some(true), None),
            (Some(false), None),
            (None, Some(!config)),
            (Some(config), Some(!config)),
        ] {
            let (endpoint, _, handle) = serve_once(RUNTIME_CONTEXT_BODY);
            let mut server = McpServer::start_with_production(Some(&endpoint), variable);
            let mut args = serde_json::json!({"kind":"cloud-context","repo":"acme/web","root":root,"no_cache":true});
            if let Some(value) = production {
                args["production"] = value.into();
            }
            let result = server.call_tool("coverage", &args);
            assert_ne!(result["isError"], true, "{result}");
            handle.join().expect("stub server joins");
            let payload = tool_payload(&result);
            let finding = payload["runtime_coverage"]["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .find(|f| f["function"] == "indirectlyCovered")
                .expect("test-only function");
            assert_eq!(
                finding["evidence"]["test_only_reference"],
                serde_json::json!(production.or(variable).unwrap_or(config).then_some(true)),
                "{args} {payload}"
            );
        }
    }
}

#[test]
fn a_call_with_a_key_returns_the_runtime_coverage_block() {
    let (endpoint, request, handle) = serve_once(RUNTIME_CONTEXT_BODY);
    let mut server = McpServer::start(Some(&endpoint));
    let result = server.call_cloud_runtime_context();
    handle.join().expect("stub server joins");

    assert_ne!(
        result["isError"], true,
        "call with a key must succeed: {result}"
    );
    let payload = tool_payload(&result);
    let runtime = &payload["runtime_coverage"];

    assert_eq!(runtime["summary"]["data_source"], "cloud");
    let findings = runtime["findings"].as_array().expect("findings array");
    assert!(
        findings
            .iter()
            .any(|finding| finding["function"] == "indirectlyCovered"),
        "the never-called function must surface as a finding: {runtime}"
    );
    let hot_paths = runtime["hot_paths"].as_array().expect("hot_paths array");
    assert!(
        hot_paths.iter().any(|path| path["function"] == "covered"),
        "the frequently called function must surface as a hot path: {runtime}"
    );

    let request = request.lock().expect("request lock").clone();
    assert!(
        request.starts_with("GET /v1/coverage/acme%2Fweb/runtime-context?"),
        "the tool must reach the runtime-context endpoint: {request}"
    );
    assert!(
        request.to_lowercase().contains("authorization: bearer "),
        "the request must carry the server's key: {request}"
    );
}

/// A runtime-context answer in the shape that Fallow Cloud sends, shared with
/// the CLI tests of `coverage analyze --cloud`.
const RECORDED_RUNTIME_CONTEXT: &str =
    include_str!("../../../cli/tests/integration/fixtures/cloud-runtime-context-recorded.json");

#[test]
fn a_call_returns_the_production_signals_of_each_row() {
    let (endpoint, _request, handle) = serve_once(RECORDED_RUNTIME_CONTEXT);
    let mut server = McpServer::start(Some(&endpoint));
    let result = server.call_cloud_runtime_context();
    handle.join().expect("stub server joins");
    assert_ne!(result["isError"], true, "call must succeed: {result}");
    let payload = tool_payload(&result);
    let runtime = &payload["runtime_coverage"];

    let capabilities = runtime["cloud_context"]["capabilities"]
        .as_array()
        .expect("capabilities array");
    assert!(
        capabilities.iter().any(|item| item == "function_errors"),
        "{runtime}"
    );
    let hot = runtime["hot_paths"]
        .as_array()
        .expect("hot_paths array")
        .iter()
        .find(|path| path["function"] == "covered")
        .expect("covered is a hot path");
    let context = &hot["cloud_context"];
    assert_eq!(context["performance"]["cpu"]["state"], "tracked");
    assert_eq!(context["errors"]["state"], "tracked");
    assert_eq!(context["branches"]["state"], "observed");
    assert_eq!(context["covered_by_test"], true);
    let blast = &runtime["blast_radius"][0]["cloud_context"];
    assert_eq!(blast["production_callers"][0]["function"], "app");
}

#[test]
fn a_call_without_a_key_is_refused_with_a_typed_body() {
    let mut server = McpServer::start(None);
    let result = server.call_cloud_runtime_context();

    assert_eq!(
        result["isError"], true,
        "a missing key must fail the call: {result}"
    );
    let payload = tool_payload(&result);
    assert_eq!(payload["error"], true);
    assert_eq!(payload["exit_code"], 2);
    assert_eq!(payload["code"], "cloud_api_key_missing", "{payload}");
    assert_eq!(payload["context"], "get_cloud_runtime_context.api_key");
    assert_eq!(
        payload["message"],
        fallow_types::cloud::cloud_api_key_missing_message(
            fallow_types::cloud::CloudCommand::Analyze
        ),
        "the refusal must read exactly as the CLI's does"
    );
}

#[test]
fn the_cloud_pull_names_the_agent_that_runs_the_server() {
    let (endpoint, request, handle) = serve_once(RUNTIME_CONTEXT_BODY);
    let mut server = McpServer::start(Some(&endpoint));
    let result = server.call_cloud_runtime_context();
    handle.join().expect("stub server joins");
    assert_ne!(result["isError"], true, "call must succeed: {result}");
    let request = request.lock().expect("request lock").to_lowercase();
    assert!(
        request.contains("x-fallow-agent-source: grok_build"),
        "the read must carry the allowlisted agent source: {request}"
    );
}

#[test]
fn get_cloud_review_packet_posts_the_scope_and_returns_the_packet() {
    let body = r#"{"data":{"repo":"acme/web","actionable":true,"functions":[{"file_path":"/app/src/a.ts","repo_path":"src/a.ts","function_name":"a","hit_count":12}]}}"#;
    let (endpoint, request, handle) = serve_once(body);
    let mut server = McpServer::start(Some(&endpoint));
    let result = server.call_tool(
        "coverage",
        &serde_json::json!({"kind":"cloud-review-packet",
            "repo": "acme/web",
            "files": ["src/a.ts"],
            "functions": [{ "file": "src/b.ts", "name": "handler", "line": 3 }],
            "period_days": 7
        }),
    );
    handle.join().expect("stub server joins");
    assert_ne!(result["isError"], true, "call must succeed: {result}");
    let payload = tool_payload(&result);
    assert_eq!(payload["data"]["functions"][0]["repo_path"], "src/a.ts");
    let request = request.lock().expect("request lock").clone();
    assert!(
        request.starts_with("POST /v1/coverage/acme%2Fweb/review-packet "),
        "the tool must reach the review-packet endpoint: {request}"
    );
    let (_, posted) = request
        .split_once("\r\n\r\n")
        .expect("the request has a body");
    let posted: serde_json::Value = serde_json::from_str(posted).expect("the body is JSON");
    assert_eq!(
        posted["files"],
        serde_json::json!(["src/a.ts"]),
        "the body must carry the scope: {posted}"
    );
}

#[test]
fn get_cloud_deployment_changes_reads_the_change_report() {
    let body = r#"{"comparable":true,"functions":[{"change":"heated_up","function_name":"a"}],"meta":{"cursor":null,"hasMore":false,"totalCount":1}}"#;
    let (endpoint, request, handle) = serve_once(body);
    let mut server = McpServer::start(Some(&endpoint));
    let result = server.call_tool(
        "coverage",
        &serde_json::json!({"kind":"cloud-deployment-changes",  "repo": "acme/web", "sha": "abc1234", "base": "def5678" }),
    );
    handle.join().expect("stub server joins");
    assert_ne!(result["isError"], true, "call must succeed: {result}");
    let payload = tool_payload(&result);
    assert_eq!(payload["functions"][0]["change"], "heated_up");
    let request = request.lock().expect("request lock").clone();
    assert!(
        request
            .starts_with("GET /v1/coverage/acme%2Fweb/deployments/abc1234/changes?base=def5678 "),
        "the tool must reach the change report: {request}"
    );
}

/// The CLI reads the key, so a key that `fallow cloud login` stored works
/// without `FALLOW_API_KEY` in the server environment.
#[test]
fn a_key_from_cloud_login_reaches_the_cloud_without_the_environment_variable() {
    let (endpoint, request, handle) = serve_once(RUNTIME_CONTEXT_BODY);
    let config_home = tempfile::tempdir().expect("config home");
    let credentials = config_home.path().join("fallow");
    std::fs::create_dir_all(&credentials).expect("credentials dir");
    std::fs::write(
        credentials.join("credentials"),
        serde_json::json!({ "version": 1, "keys": { endpoint.clone(): "fallow_read_k1_stored" } })
            .to_string(),
    )
    .expect("credentials file");
    let mut server = McpServer::start_with_stored_key(&endpoint, config_home.path());
    let result = server.call_cloud_runtime_context();
    handle.join().expect("stub server joins");
    assert_ne!(result["isError"], true, "call must succeed: {result}");
    let request = request.lock().expect("request lock").to_lowercase();
    assert!(
        request.contains("authorization: bearer fallow_read_k1_stored"),
        "the request must carry the stored key: {request}"
    );
}

#[test]
fn the_scoped_cloud_tools_refuse_without_a_key() {
    let mut server = McpServer::start(None);
    for (tool, arguments) in [
        (
            "coverage",
            serde_json::json!({"kind":"cloud-review-packet",  "repo": "acme/web", "files": ["src/a.ts"] }),
        ),
        (
            "coverage",
            serde_json::json!({"kind":"cloud-deployment-changes",  "repo": "acme/web", "sha": "abc1234" }),
        ),
    ] {
        let result = server.call_tool(tool, &arguments);
        assert_eq!(result["isError"], true, "{tool} must refuse: {result}");
        let payload = tool_payload(&result);
        assert_eq!(payload["code"], "cloud_api_key_missing");
        assert_eq!(
            payload["context"],
            format!(
                "get_{}.api_key",
                arguments["kind"].as_str().unwrap().replace('-', "_")
            )
        );
    }
}

/// The JSON body of a `tools/call` result, parsed out of its text content.
pub fn tool_payload(result: &serde_json::Value) -> serde_json::Value {
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("text content: {result}"));
    serde_json::from_str(text).unwrap_or_else(|err| panic!("tool body is JSON: {err}\n{text}"))
}

/// A single-request HTTP server standing in for Fallow Cloud. Returns its base
/// URL, the captured request, and the thread to join once the call is done.
pub fn serve_once(body: &'static str) -> (String, Arc<Mutex<String>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub cloud");
    let addr = listener.local_addr().expect("stub cloud address");
    let request = Arc::new(Mutex::new(String::new()));
    let captured = Arc::clone(&request);
    let handle = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let start = std::time::Instant::now();
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < RESPONSE_TIMEOUT =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("No cloud request arrived: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(RESPONSE_TIMEOUT)).unwrap();
        *captured.lock().expect("capture lock") = read_request(&mut stream);
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
    });
    (format!("http://{addr}"), request, handle)
}

/// Read one whole HTTP request: the headers, then `content-length` bytes of
/// body. A POST body can arrive after the headers. A stub that answers and
/// closes with unread bytes makes Windows reset the connection, and the
/// client then fails with os error 10053.
fn read_request(stream: &mut std::net::TcpStream) -> String {
    const HEADER_END: &[u8] = b"\r\n\r\n";
    let mut data = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_len = loop {
        if let Some(pos) = data.windows(HEADER_END.len()).position(|w| w == HEADER_END) {
            break pos + HEADER_END.len();
        }
        let read = stream.read(&mut chunk).expect("read request headers");
        assert_ne!(read, 0, "the client closed before the headers ended");
        data.extend_from_slice(&chunk[..read]);
    };
    let headers = String::from_utf8_lossy(&data[..header_len]).to_ascii_lowercase();
    let body_len = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .map_or(0, |value| {
            value.trim().parse::<usize>().expect("content-length")
        });
    while data.len() < header_len + body_len {
        let read = stream.read(&mut chunk).expect("read request body");
        assert_ne!(read, 0, "the client closed before the body ended");
        data.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8_lossy(&data).into_owned()
}

/// The workspace root, two levels above this crate.
fn workspace_root() -> PathBuf {
    let mut path = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    path.pop();
    path.pop();
    path
}

/// The MCP server as a child process, spoken to over the stdio
/// transport's newline-delimited JSON-RPC.
pub struct McpServer {
    _installation: tempfile::TempDir,
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl McpServer {
    /// Start a server that reaches `api_endpoint` as Fallow Cloud and holds an
    /// API key, or, with `None`, one with neither, which is the shape the
    /// refusal path needs.
    pub fn start(api_endpoint: Option<&str>) -> Self {
        Self::start_with_production(api_endpoint, None)
    }

    fn start_with_production(api_endpoint: Option<&str>, production: Option<bool>) -> Self {
        let (mut command, installation) = Self::command();
        if let Some(on) = production {
            command.env("FALLOW_PRODUCTION", if on { "1" } else { "0" });
        }
        match api_endpoint {
            Some(endpoint) => {
                command
                    .env("FALLOW_API_URL", endpoint)
                    .env("FALLOW_API_KEY", "fallow_live_test")
                    .env("FALLOW_AGENT_SOURCE", "cursor");
            }
            None => {
                command
                    .env_remove("FALLOW_API_URL")
                    .env_remove("FALLOW_API_KEY")
                    .env("FALLOW_CREDENTIAL_STORE", "none");
            }
        }
        Self::spawn(command, installation)
    }

    /// Start a server without `FALLOW_API_KEY` whose only key is the one
    /// `fallow cloud login` wrote to the credentials file under `config_home`.
    fn start_with_stored_key(api_endpoint: &str, config_home: &std::path::Path) -> Self {
        let (mut command, installation) = Self::command();
        command
            .env("FALLOW_API_URL", api_endpoint)
            .env_remove("FALLOW_API_KEY")
            .env("FALLOW_CREDENTIAL_STORE", "file")
            .env("XDG_CONFIG_HOME", config_home);
        Self::spawn(command, installation)
    }

    fn command() -> (Command, tempfile::TempDir) {
        let (mut command, installation) = crate::signed_extensions::server(
            crate::signed_extensions::binary("fallow-coverage").as_path(),
            "fallow-coverage",
            &["coverage"],
        );
        command
            .env("FALLOW_MCP_ALLOW_ANY_ROOT", "1")
            .env("FALLOW_TELEMETRY_DISABLED", "1")
            .env("NO_COLOR", "1")
            .env("RUST_LOG", "")
            .env_remove("FALLOW_PRODUCTION")
            .env_remove("FALLOW_PRODUCTION_DEAD_CODE")
            .env_remove("FALLOW_REPO")
            .env_remove("FALLOW_COV_BIN")
            .env_remove("FALLOW_COV_BINARY_PATH")
            .env_remove("FALLOW_RUNTIME_COVERAGE_SOURCE");
        (command, installation)
    }

    fn spawn(mut command: Command, installation: tempfile::TempDir) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn fallow-mcp");

        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });

        let mut server = Self {
            _installation: installation,
            child,
            stdin,
            lines,
            next_id: 1,
        };
        server.initialize();
        server
    }

    fn initialize(&mut self) {
        let id = self.request(&serde_json::json!({
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "cloud-runtime-context", "version": "0" }
            }
        }));
        let response = self.response(id);
        assert!(
            response["result"]["serverInfo"].is_object(),
            "initialize must return server info: {response}"
        );
        self.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    }

    fn list_tools(&mut self) -> serde_json::Value {
        let id = self.request(&serde_json::json!({ "method": "tools/list", "params": {} }));
        self.response(id)["result"]["tools"].clone()
    }

    pub fn call_tool(&mut self, name: &str, arguments: &serde_json::Value) -> serde_json::Value {
        let id = self.request(&serde_json::json!({
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }));
        self.response(id)["result"].clone()
    }

    /// Call the tool against the `coverage-gaps` fixture, whose `covered.ts`
    /// holds both functions the stubbed cloud reports.
    fn call_cloud_runtime_context(&mut self) -> serde_json::Value {
        let root = workspace_root().join("tests/fixtures/coverage-gaps");
        let id = self.request(&serde_json::json!({
                   "method": "tools/call",
                   "params": {
                       "name":"coverage",
        "arguments":{"kind":"cloud-context",
                           "repo": "acme/web",
                           "root": root.display().to_string(),
                           "no_cache": true
                       }
                   }
               }));
        self.response(id)["result"].clone()
    }

    /// Send one request with the next free id and return that id.
    fn request(&mut self, body: &serde_json::Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut message = body.clone();
        message["jsonrpc"] = serde_json::Value::from("2.0");
        message["id"] = serde_json::Value::from(id);
        self.send(&serde_json::to_string(&message).expect("serialize request"));
        id
    }

    fn send(&mut self, message: &str) {
        writeln!(self.stdin, "{message}").expect("write message");
        self.stdin.flush().expect("flush message");
    }

    /// The response carrying `id`, skipping any notification the server emits
    /// while the analysis runs.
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
