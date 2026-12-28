#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! End-to-end confirmation tests for the MCP `feedback` tool over stdio.
//!
//! Drives the built `fallow-mcp` binary with a stub `gh` on `PATH` that
//! records every invocation to a log file, proving that:
//! - form elicitation shows the title and body before `gh` starts (accept -> 1
//!   start, decline -> 0 starts, on both protocol revisions);
//! - a client without form elicitation starts zero `gh` processes and receives
//!   the prefilled `new_issue_url`.

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Child, ChildStdin, Command, Stdio};
#[cfg(unix)]
use std::sync::mpsc::{self, Receiver};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(unix)]
struct McpClient {
    child: Child,
    stdin: ChildStdin,
    incoming: Receiver<serde_json::Value>,
    next_id: u64,
}

#[cfg(unix)]
impl McpClient {
    fn start(bin_dir: &Path, home: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fallow-mcp"));
        // Put the stub `gh` first on PATH while keeping standard tools for `/bin/sh`.
        let path_env = match std::env::var_os("PATH") {
            Some(existing) => {
                let mut joined = std::ffi::OsString::from(bin_dir.as_os_str());
                joined.push(":");
                joined.push(existing);
                joined
            }
            None => std::ffi::OsString::from(bin_dir.as_os_str()),
        };
        command
            .env("PATH", path_env)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("FALLOW_TELEMETRY_DISABLED", "1")
            .env("FALLOW_MCP_ALLOW_ANY_ROOT", "1")
            .env("RUST_LOG", "off")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().expect("spawn fallow-mcp");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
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
        Self {
            child,
            stdin,
            incoming: rx,
            next_id: 1,
        }
    }

    fn send(&mut self, value: &serde_json::Value) {
        writeln!(self.stdin, "{value}").expect("write json-rpc line");
        self.stdin.flush().expect("flush stdin");
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn next_message(&self, id: u64) -> serde_json::Value {
        let deadline = std::time::Instant::now() + RESPONSE_TIMEOUT;
        loop {
            let remaining = deadline
                .checked_duration_since(std::time::Instant::now())
                .expect("timed out waiting for MCP server message");
            let msg = self
                .incoming
                .recv_timeout(remaining)
                .expect("MCP server closed stream before answering");
            let is_server_request = msg.get("method").is_some() && msg["id"].is_number();
            let is_response = msg.get("method").is_none() && msg["id"] == id;
            if is_server_request || is_response {
                return msg;
            }
        }
    }

    fn initialize(&mut self, capabilities: &serde_json::Value) {
        let id = self.alloc_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": capabilities,
                "clientInfo": { "name": "feedback-confirmation-test", "version": "0" }
            }
        }));
        let init = self.next_message(id);
        assert!(init.get("result").is_some(), "initialize failed: {init}");
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
    }

    fn call_tool(&mut self, name: &str, arguments: &serde_json::Value) -> u64 {
        let id = self.alloc_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        }));
        id
    }
}

#[cfg(unix)]
impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
fn install_stub_gh(bin_dir: &Path) -> PathBuf {
    let log_path = bin_dir.join("gh-invocations.log");
    let gh_path = bin_dir.join("gh");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\necho 'https://github.com/fallow-rs/fallow/issues/4242'\n",
        log_path.display()
    );
    fallow_engine::stub_executable::write_stub_executable(&gh_path, &script);
    log_path
}

#[cfg(unix)]
fn gh_invocations(log_path: &Path) -> Vec<String> {
    match std::fs::read_to_string(log_path) {
        Ok(content) => content
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(unix)]
fn body(response: &serde_json::Value) -> serde_json::Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected text content: {response}"));
    serde_json::from_str(text).unwrap_or_else(|err| panic!("invalid JSON body: {err}\n{text}"))
}

#[cfg(unix)]
fn assert_inline_feedback_confirmation(
    bin: &Path,
    home: &Path,
    log_path: &Path,
    digest: &str,
    expected_title: &str,
) {
    let mut inline = McpClient::start(bin, home);
    let first_id = inline.alloc_id();
    let meta = serde_json::json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": { "elicitation": { "form": {} } },
        "io.modelcontextprotocol/clientInfo": { "name": "feedback-inline-test", "version": "0" }
    });
    inline.send(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": first_id,
        "method": "tools/call",
        "params": {
            "name": "feedback",
            "arguments": {
                "message": "Export check flagged a used helper",
                "type": "false-positive",
                "submit": true,
                "confirm": digest
            },
            "_meta": meta
        }
    }));
    let first_resp = inline.next_message(first_id);
    assert_eq!(
        first_resp["result"]["resultType"], "input_required",
        "{first_resp}"
    );
    let form_req = &first_resp["result"]["inputRequests"]["confirm_feedback_submit"];
    assert_eq!(form_req["method"], "elicitation/create", "{first_resp}");
    let inline_msg = form_req["params"]["message"].as_str().unwrap_or_default();
    assert!(inline_msg.contains(expected_title), "{inline_msg}");
    assert_eq!(gh_invocations(log_path).len(), 1);

    let state = first_resp["result"]["requestState"]
        .as_str()
        .expect("requestState")
        .to_owned();
    let retry_id = inline.alloc_id();
    inline.send(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": retry_id,
        "method": "tools/call",
        "params": {
            "name": "feedback",
            "arguments": {
                "message": "Export check flagged a used helper",
                "type": "false-positive",
                "submit": true,
                "confirm": digest
            },
            "inputResponses": {
                "confirm_feedback_submit": { "action": "accept", "content": { "submit": true } }
            },
            "requestState": state,
            "_meta": meta
        }
    }));
    let retry_resp = inline.next_message(retry_id);
    assert_ne!(retry_resp["result"]["isError"], true, "{retry_resp}");
    assert_eq!(
        body(&retry_resp)["feedback"]["status"],
        "created",
        "{retry_resp}"
    );
    assert_eq!(gh_invocations(log_path).len(), 2);

    // Replaying the same accepted `requestState` must require fresh
    // confirmation and start zero additional `gh` processes.
    let replay_id = inline.alloc_id();
    inline.send(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": replay_id,
        "method": "tools/call",
        "params": {
            "name": "feedback",
            "arguments": {
                "message": "Export check flagged a used helper",
                "type": "false-positive",
                "submit": true,
                "confirm": digest
            },
            "inputResponses": {
                "confirm_feedback_submit": { "action": "accept", "content": { "submit": true } }
            },
            "requestState": state,
            "_meta": meta
        }
    }));
    let replay_resp = inline.next_message(replay_id);
    assert_eq!(
        replay_resp["result"]["resultType"], "input_required",
        "replayed requestState must not submit a duplicate issue: {replay_resp}"
    );
    assert_eq!(gh_invocations(log_path).len(), 2);
}

#[cfg(unix)]
fn submit_feedback_args(digest: &str) -> serde_json::Value {
    serde_json::json!({
        "message": "Export check flagged a used helper",
        "type": "false-positive",
        "submit": true,
        "confirm": digest
    })
}

#[cfg(unix)]
#[test]
fn feedback_submit_asks_the_person() {
    let bin = tempfile::tempdir().expect("bin dir");
    let home = tempfile::tempdir().expect("home dir");
    let log_path = install_stub_gh(bin.path());

    // 1. Legacy protocol (2025-11-25) with form elicitation: decline -> 0 gh starts,
    // accept -> 1 gh start.
    let mut client = McpClient::start(bin.path(), home.path());
    client.initialize(&serde_json::json!({ "elicitation": { "form": {} } }));

    let preview_id = client.call_tool(
        "feedback",
        &serde_json::json!({
            "message": "Export check flagged a used helper",
            "type": "false-positive"
        }),
    );
    let preview_resp = client.next_message(preview_id);
    assert_ne!(preview_resp["result"]["isError"], true, "{preview_resp}");
    let preview_body = body(&preview_resp);
    let digest = preview_body["feedback"]["digest"]
        .as_str()
        .expect("preview digest")
        .to_owned();
    let expected_title = preview_body["feedback"]["title"]
        .as_str()
        .expect("preview title")
        .to_owned();
    assert!(gh_invocations(&log_path).is_empty(), "preview starts no gh");

    // Decline the confirmation form -> 0 gh starts.
    let args = submit_feedback_args(&digest);
    let decline_id = client.call_tool("feedback", &args);
    let form = client.next_message(decline_id);
    assert_eq!(form["method"], "elicitation/create", "{form}");
    assert_eq!(form["params"]["mode"], "form", "{form}");
    let form_message = form["params"]["message"].as_str().unwrap_or_default();
    assert!(form_message.contains(&expected_title), "{form_message}");
    assert!(
        form_message.contains("Export check flagged a used helper"),
        "{form_message}"
    );
    assert!(gh_invocations(&log_path).is_empty());
    client.send(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": form["id"],
        "result": { "action": "decline" }
    }));
    let decline_resp = client.next_message(decline_id);
    assert_ne!(decline_resp["result"]["isError"], true, "{decline_resp}");
    let decline_body = body(&decline_resp);
    assert_eq!(decline_body["submitted"], false, "{decline_body}");
    assert_eq!(decline_body["confirmation"], "declined", "{decline_body}");
    assert!(gh_invocations(&log_path).is_empty());

    // Accept the confirmation form -> 1 gh start.
    let accept_id = client.call_tool("feedback", &args);
    let form = client.next_message(accept_id);
    assert_eq!(form["method"], "elicitation/create", "{form}");
    client.send(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": form["id"],
        "result": { "action": "accept", "content": { "submit": true } }
    }));
    let accept_resp = client.next_message(accept_id);
    assert_ne!(accept_resp["result"]["isError"], true, "{accept_resp}");
    let accept_body = body(&accept_resp);
    assert_eq!(
        accept_body["feedback"]["status"], "created",
        "{accept_body}"
    );
    assert_eq!(
        accept_body["feedback"]["issue_url"], "https://github.com/fallow-rs/fallow/issues/4242",
        "{accept_body}"
    );
    let invocations = gh_invocations(&log_path);
    assert_eq!(invocations.len(), 1, "expected 1 gh start: {invocations:?}");
    assert!(invocations[0].contains("issue create"), "{invocations:?}");
    drop(client);

    // 2. Protocol 2026-07-28 (`input_required` route).
    assert_inline_feedback_confirmation(
        bin.path(),
        home.path(),
        &log_path,
        &digest,
        &expected_title,
    );
}

#[cfg(unix)]
#[test]
fn feedback_submit_without_elicitation_starts_no_process() {
    let bin = tempfile::tempdir().expect("bin dir");
    let home = tempfile::tempdir().expect("home dir");
    let log_path = install_stub_gh(bin.path());

    let mut client = McpClient::start(bin.path(), home.path());
    // Client declares no elicitation support.
    client.initialize(&serde_json::json!({}));

    let preview_id = client.call_tool(
        "feedback",
        &serde_json::json!({
            "message": "Needs manual browser link"
        }),
    );
    let preview_resp = client.next_message(preview_id);
    let preview_body = body(&preview_resp);
    let digest = preview_body["feedback"]["digest"]
        .as_str()
        .expect("preview digest")
        .to_owned();

    let submit_id = client.call_tool(
        "feedback",
        &serde_json::json!({
            "message": "Needs manual browser link",
            "submit": true,
            "confirm": digest
        }),
    );
    let submit_resp = client.next_message(submit_id);
    assert_ne!(submit_resp["result"]["isError"], true, "{submit_resp}");
    let submit_body = body(&submit_resp);
    assert_eq!(submit_body["submitted"], false, "{submit_body}");
    assert_eq!(submit_body["confirmation"], "unsupported", "{submit_body}");
    let url = submit_body["new_issue_url"]
        .as_str()
        .expect("prefilled new_issue_url");
    assert!(
        url.starts_with("https://github.com/fallow-rs/fallow/issues/new?title="),
        "{url}"
    );
    assert_eq!(
        submit_body["feedback"]["new_issue_url"].as_str(),
        Some(url),
        "{submit_body}"
    );
    assert!(
        gh_invocations(&log_path).is_empty(),
        "a client without elicitation must start 0 gh processes"
    );

    // Code Mode must also keep feedback excluded on a JavaScript project root.
    let js_project = tempfile::tempdir().expect("js project");
    std::fs::write(
        js_project.path().join("package.json"),
        r#"{"name":"feedback-cm-test"}"#,
    )
    .expect("write package.json");
    let cm_id = client.call_tool(
        "code_execute",
        &serde_json::json!({
            "root": js_project.path(),
            "code": "return fallow.run('feedback', { message: 'nope' });"
        }),
    );
    let cm_resp = client.next_message(cm_id);
    assert_eq!(cm_resp["result"]["isError"], true, "{cm_resp}");
    let cm_text = cm_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        !cm_text.contains("FALLOW_RUST_UNSUPPORTED_TOOL"),
        "Code Mode test must hit feedback exclusion, not Rust root refusal: {cm_text}"
    );
    assert!(
        cm_text.contains("feedback"),
        "Code Mode refusal must name feedback: {cm_text}"
    );
    assert!(gh_invocations(&log_path).is_empty());
}
