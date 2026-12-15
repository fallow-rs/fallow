//! MCP output tests for whole-file overlay authored mutants in
//! `mutation tasks` and `mutation inspect`.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests unwrap fixture setup and JSON assertions"
)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use fallow_mutation_runner::{AuthoredMutantSpec, authored_patch_sha256};

const TIMEOUT: Duration = Duration::from_secs(15);

struct McpHarness {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl McpHarness {
    fn start(root: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fallow-mcp"))
            .current_dir(root)
            .env("FALLOW_BIN", crate::fallow_binary())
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
            child,
            stdin,
            lines,
        };
        let init = server.request(
            1,
            "initialize",
            &serde_json::json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "mutation-overlay-test", "version": "0" }
            }),
        );
        assert!(init["result"]["serverInfo"].is_object(), "{init}");
        server.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        server
    }

    fn send(&mut self, message: &str) {
        writeln!(self.stdin, "{message}").expect("write message");
        self.stdin.flush().expect("flush message");
    }

    fn request(&mut self, id: u64, method: &str, params: &serde_json::Value) -> serde_json::Value {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.send(&serde_json::to_string(&request).expect("serialize request"));
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("timed out waiting for MCP response {id}"));
            let value: serde_json::Value = serde_json::from_str(&line).expect("jsonrpc line");
            if value.get("id").and_then(serde_json::Value::as_u64) == Some(id) {
                return value;
            }
        }
        panic!("did not receive MCP response {id}");
    }

    fn call_tool(
        &mut self,
        id: u64,
        name: &str,
        arguments: &serde_json::Value,
    ) -> serde_json::Value {
        let response = self.request(
            id,
            "tools/call",
            &serde_json::json!({ "name": name, "arguments": arguments }),
        );
        assert_ne!(
            response["result"]["isError"],
            serde_json::Value::Bool(true),
            "{name} returned an error: {response}"
        );
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("text content for {name}: {response}"));
        serde_json::from_str(text).expect("tool JSON output")
    }
}

impl Drop for McpHarness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const SOURCE: &str =
    "export const LIMIT = 3;\nexport function ok(n: number) {\n  return n > 0;\n}\n";
const SOURCE_SHA256: &str = "9642aa03208d69cad3629f7a27528aebe15a772118a9e0e37c7f93b8a47e4bba";

fn write_fixture(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"ov-mcp","private":true}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/retry.ts"), SOURCE).unwrap();

    let overlay_spec = AuthoredMutantSpec {
        id: "limit-raised".to_owned(),
        source: "src/retry.ts".to_owned(),
        find: "export const LIMIT = 3;".to_owned(),
        replace: "export const LIMIT = 4;".to_owned(),
        intent: "the retry admits a fourth attempt".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    };
    let switch_spec = AuthoredMutantSpec {
        id: "ok-zero".to_owned(),
        source: "src/retry.ts".to_owned(),
        find: "n > 0".to_owned(),
        replace: "n >= 0".to_owned(),
        intent: "zero passes ok".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    };
    let authored_doc = serde_json::json!([
        {
            "id": overlay_spec.id,
            "source": overlay_spec.source,
            "find": overlay_spec.find,
            "replace": overlay_spec.replace,
            "intent": overlay_spec.intent,
            "author": overlay_spec.author
        },
        {
            "id": switch_spec.id,
            "source": switch_spec.source,
            "find": switch_spec.find,
            "replace": switch_spec.replace,
            "intent": switch_spec.intent,
            "author": switch_spec.author
        }
    ]);
    std::fs::write(
        root.join("authored.json"),
        serde_json::to_vec(&authored_doc).unwrap(),
    )
    .unwrap();

    let switch_start = u32::try_from(SOURCE.find("n > 0").unwrap()).unwrap();
    let report = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [],
        "authored": {
            "counts": { "total": 2, "detected": 0, "survived": 2, "does_not_apply": 0, "other": 0 },
            "mutants": [
                {
                    "id": "limit-raised",
                    "author": "reviewer",
                    "intent": "the retry admits a fourth attempt",
                    "file": "src/retry.ts",
                    "patch_sha256": authored_patch_sha256(&overlay_spec),
                    "source_sha256": SOURCE_SHA256,
                    "status": "survived",
                    "result": {
                        "mutant_id": "9c1f0a2b7d3e4f56",
                        "line": 1,
                        "column": 0,
                        "span": [0, 23],
                        "mode": "overlay",
                        "covering_tests": ["test/retry.test.ts::retries"]
                    }
                },
                {
                    "id": "ok-zero",
                    "author": "reviewer",
                    "intent": "zero passes ok",
                    "file": "src/retry.ts",
                    "patch_sha256": authored_patch_sha256(&switch_spec),
                    "source_sha256": SOURCE_SHA256,
                    "status": "survived",
                    "result": {
                        "mutant_id": "00000000000000bb",
                        "line": 3,
                        "column": 9,
                        "span": [switch_start, switch_start + 5],
                        "function": "ok",
                        "covering_tests": ["test/retry.test.ts::ok"]
                    }
                }
            ]
        }
    });
    std::fs::write(
        root.join("report.json"),
        serde_json::to_vec(&report).unwrap(),
    )
    .unwrap();
}

#[test]
fn mutation_tasks_and_inspect_expose_overlay_mode_over_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_fixture(root);

    let root_str = root.to_string_lossy().into_owned();
    let mut server = McpHarness::start(root);

    let tasks = server.call_tool(
        2,
        "mutation",
        &serde_json::json!({"action":"tasks",
            "root": root_str,
            "report": "report.json",
            "mutants": "authored.json"
        }),
    );
    let list = tasks["tasks"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{tasks}");
    let overlay_task = list
        .iter()
        .find(|task| task["mutant_id"] == "9c1f0a2b7d3e4f56")
        .unwrap();
    assert_eq!(
        overlay_task["authored"]["mode"], "overlay",
        "{overlay_task}"
    );
    assert_eq!(
        overlay_task["mutated_lines"], "export const LIMIT = 4;",
        "{overlay_task}"
    );
    let switch_task = list
        .iter()
        .find(|task| task["mutant_id"] == "00000000000000bb")
        .unwrap();
    assert!(
        switch_task["authored"].get("mode").is_none(),
        "switch tasks omit mode: {switch_task}"
    );

    let packet = server.call_tool(
        3,
        "mutation",
        &serde_json::json!({"action":"inspect",
            "root": root_str,
            "mutant_id": "limit-raised",
            "report": "report.json",
            "mutants": "authored.json"
        }),
    );
    assert_eq!(packet["status"], "fresh", "{packet}");
    assert_eq!(packet["authored"]["mode"], "overlay", "{packet}");
    assert_eq!(packet["code"]["mutated_lines"], "export const LIMIT = 4;");
}
