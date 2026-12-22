//! A stdio line that is not JSON gets one JSON-RPC parse error, and the
//! session stays usable (#7119).

#![expect(
    clippy::expect_used,
    reason = "integration tests unwrap process setup and JSON assertions"
)]

use std::io::Write;
use std::process::{Command, Stdio};

/// The whole input goes in before the end of input, so the server answers it
/// and exits, and the output is complete without a timeout.
#[test]
fn malformed_lines_get_one_parse_error_each_and_the_session_continues() {
    let root = tempfile::tempdir().expect("server root");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fallow-mcp"))
        .current_dir(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn fallow-mcp");
    let initialize = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "malformed-stdio-test", "version": "0" }
        }
    });
    let mut stdin = child.stdin.take().expect("server stdin");
    writeln!(stdin, "{initialize}").expect("write initialize");
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
              {not json\n\
              \n\
              {}x\n\
              {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\n\
              {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n",
        )
        .expect("write messages");
    drop(stdin);
    let output = child.wait_with_output().expect("server output");
    assert!(output.status.success(), "{}", output.status);

    let messages: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .expect("UTF-8 output")
        .lines()
        .map(|line| serde_json::from_str(line).expect("each output line is JSON"))
        .collect();
    let parse_errors: Vec<_> = messages
        .iter()
        .filter(|message| message["error"]["code"] == -32700)
        .collect();
    assert_eq!(parse_errors.len(), 3, "{messages:?}");
    assert_eq!(
        messages.len(),
        5,
        "two results and one error for each malformed line: {messages:?}"
    );
    // The `id` of an MCP error is a string or a number. It is absent when the
    // server cannot read it, and a `null` id does not match the schema.
    assert!(
        parse_errors
            .iter()
            .all(|message| message.get("id").is_none()),
        "{parse_errors:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message["id"] == 3 && message["result"].is_object()),
        "the request after the malformed lines gets its answer: {messages:?}"
    );
}
