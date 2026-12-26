#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! Typed tool calls share parsed modules across calls in one server process.
//! The store must not change any answer. This test drives two built
//! `fallow-mcp` servers over stdio: one with the store on (the default) and
//! one with `FALLOW_MCP_WARM_SESSION=0`. Both servers get the same calls on
//! the same project, with edits between the rounds. The text of each answer
//! must be the same bytes. The only exception is the `elapsed_ms` wall clock,
//! which differs between any two runs and is set to 0 on both sides.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

const RESPONSE_TIMEOUT: Duration = Duration::from_mins(3);

#[test]
fn typed_tool_answers_are_the_same_bytes_with_and_without_the_warm_store() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_project(root);

    let mut warm = McpServer::start(None);
    let mut cold = McpServer::start(Some("0"));
    let mut compare = |step: &str, tool: &str, extra: &serde_json::Value| {
        let warm_text = without_wall_clock(&warm.call_text(tool, &arguments(root, extra)));
        let cold_text = without_wall_clock(&cold.call_text(tool, &arguments(root, extra)));
        assert_eq!(
            warm_text, cold_text,
            "`{tool}` ({step}) must answer the same bytes with the warm store"
        );
    };

    let trace_file = serde_json::json!({"kind":"file", "file": "src/index.ts" });
    let trace_export =
        serde_json::json!({"kind":"export", "file": "src/utils.ts", "export_name": "used" });
    let inspect_file_target = serde_json::json!({
        "kind": "target",
        "target": { "type": "file", "file": "src/utils.ts" }
    });
    let inspect_symbol_target = serde_json::json!({
        "kind": "target",
        "target": { "type": "symbol", "file": "src/utils.ts", "export_name": "used" }
    });
    let sequence = |compare: &mut dyn FnMut(&str, &str, &serde_json::Value), step: &str| {
        compare(step, "analyze", &serde_json::json!({"kind":"dead-code"}));
        compare(step, "analyze", &serde_json::json!({"kind": "duplication"}));
        compare(step, "analyze", &serde_json::json!({"kind":"health"}));
        compare(step, "inspect", &trace_file);
        compare(step, "inspect", &trace_export);
        compare(step, "inspect", &inspect_file_target);
        compare(step, "inspect", &inspect_symbol_target);
        compare(step, "analyze", &serde_json::json!({"kind":"flags"}));
        compare(
            step,
            "analyze",
            &serde_json::json!({"kind":"dead-code", "production": true }),
        );
    };

    sequence(&mut compare, "first calls");
    sequence(&mut compare, "repeated calls");

    std::fs::write(
        root.join("src/utils.ts"),
        "export const used = () => 42;\nexport const renamed = 2;\n",
    )
    .expect("edit utils");
    sequence(&mut compare, "after an edit");

    std::fs::write(root.join("src/added.ts"), "export const added = 3;\n").expect("add a file");
    std::fs::remove_file(root.join("src/orphan.ts")).expect("remove a file");
    sequence(&mut compare, "after an added and a removed file");
}

#[test]
fn inspect_target_runs_in_process_without_cli_binary_and_reflects_edits() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_project(root);

    // Point FALLOW_BIN at a nonexistent path so any CLI subprocess spawn fails.
    let missing_cli = root.join("nonexistent-fallow-cli");
    let mut server = McpServer::start_with_env(
        None,
        &[("FALLOW_BIN", missing_cli.to_string_lossy().as_ref())],
    );

    let file_args = arguments(
        root,
        &serde_json::json!({
            "kind": "target",
            "target": { "type": "file", "file": "src/utils.ts" }
        }),
    );
    let first: serde_json::Value =
        serde_json::from_str(&server.call_text("inspect", &file_args)).expect("inspect JSON");
    assert_eq!(first["target"]["file"], "src/utils.ts");
    assert_eq!(first["evidence"]["dead_code"]["status"], "ok");
    assert_eq!(first["evidence"]["trace_file"]["status"], "ok");
    let first_dc = first["evidence"]["dead_code"]["data"].to_string();
    assert!(
        first_dc.contains("\"unused\""),
        "expected unused export in initial inspect: {first:#}"
    );

    // Symbol target also runs completely in-process.
    let symbol_args = arguments(
        root,
        &serde_json::json!({
            "kind": "target",
            "target": { "type": "symbol", "file": "src/utils.ts", "export_name": "used" }
        }),
    );
    let symbol: serde_json::Value =
        serde_json::from_str(&server.call_text("inspect", &symbol_args)).expect("symbol JSON");
    assert_eq!(symbol["target"]["export_name"], "used");
    assert_eq!(symbol["evidence"]["trace_export"]["status"], "ok");

    // Mutate src/utils.ts and verify warm inspect immediately reflects the new export name.
    std::fs::write(
        root.join("src/utils.ts"),
        "export const used = () => 42;\nexport const renamedUnused = 99;\n",
    )
    .expect("edit utils");
    let after: serde_json::Value =
        serde_json::from_str(&server.call_text("inspect", &file_args)).expect("inspect JSON 2");
    let after_dc = after["evidence"]["dead_code"]["data"].to_string();
    assert!(
        after_dc.contains("\"renamedUnused\""),
        "expected renamedUnused after edit: {after:#}"
    );
    assert!(
        !after_dc.contains("\"unused\""),
        "stale unused export must not remain after edit: {after:#}"
    );
}

#[cfg(unix)]
const FAKE_SIDECAR_TEMPLATE: &str = r#"#!/usr/bin/env node
import fs from "node:fs";
import readline from "node:readline";
const logPath = __LOG_PATH__;
const isSession = process.argv.includes("--session");
function buildResponse(req, revision) {
  const results = (req.queries || []).map((q) => {
    if (q.operation === "symbol_use" || q.operation === "symbol-use") {
      return {
        query_id: q.id, operation: q.operation, assertion: "exact", status: "complete",
        reason_code: null, actions: [], evidence: [], total_evidence_count: 0,
        truncated: false, omissions: [],
        data: {
          symbol: q.symbol, selected_project: "tsconfig.json", used: false,
          reference_count: 0, direct_reference_count: 0, indirect_reference_count: 0,
          dynamic_reference_count: 0, structural_reference_count: 0,
          contract_preserved: false, fix_eligible: false, abstention_reason: null,
        },
      };
    }
    return {
      query_id: q.id, operation: q.operation, assertion: "exact", status: "unavailable",
      reason_code: null, actions: [], evidence: [], total_evidence_count: 0,
      truncated: false, omissions: [], data: {},
    };
  });
  const project = {
    config: "tsconfig.json", effective_config_hash: "fake-hash", source: "auto",
    status: "complete", reason_code: null, blocking_diagnostic_count: 0,
    source_file_count: 5, program_reused: (req.queries || []).length > 1,
  };
  if (isSession) {
    project.program_reused_from_previous_snapshot = revision > 1;
    project.snapshot_revision = revision;
    project.invalidation_kind = revision === 1 ? "full" : "none";
  }
  return {
    protocol_version: req.protocol_version, operation: req.operation,
    sidecar_version: __PKG_VERSION__, backend: "typescript", backend_version: "5.9.3",
    selected_tsconfigs: ["tsconfig.json"],
    projects: [project],
    results, phase_timings_ms: { project_setup: 1, diagnostics: 1, semantic_queries: 1 },
    warnings: [], elapsed_ms: 1,
  };
}
if (isSession) {
  const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
  rl.on("line", (line) => {
    if (!line.trim()) return;
    const msg = JSON.parse(line);
    if (msg.type === "shutdown") process.exit(0);
    fs.appendFileSync(logPath, JSON.stringify({ pid: process.pid, mode: "session", file_changes: msg.file_changes ?? null }) + "\n");
    process.stdout.write(JSON.stringify({ request_id: msg.request_id, revision: msg.revision, response: buildResponse(msg.request, msg.revision) }) + "\n");
  });
} else {
  let body = "";
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk) => { body += chunk; });
  process.stdin.on("end", () => {
    const req = JSON.parse(body);
    fs.appendFileSync(logPath, JSON.stringify({ pid: process.pid, mode: "oneshot", file_changes: null }) + "\n");
    process.stdout.write(JSON.stringify(buildResponse(req, 1)) + "\n");
  });
}
"#;

#[cfg(unix)]
fn write_fake_type_aware_sidecar(script_path: &Path, log_path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let log_json = serde_json::to_string(&log_path.to_string_lossy().into_owned()).unwrap();
    let ver_json = serde_json::to_string(env!("CARGO_PKG_VERSION")).unwrap();
    let script = FAKE_SIDECAR_TEMPLATE
        .replace("__LOG_PATH__", &log_json)
        .replace("__PKG_VERSION__", &ver_json);
    std::fs::write(script_path, script).expect("write fake sidecar");
    let mut perms = std::fs::metadata(script_path).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(script_path, perms).expect("chmod");
}

#[cfg(unix)]
fn parse_sidecar_log(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .expect("read sidecar log")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("log line JSON"))
        .collect()
}

#[cfg(unix)]
fn assert_process_exits(pid: u64) {
    for _ in 0..40 {
        let alive = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success());
        if !alive {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("persistent sidecar PID {pid} must terminate when MCP server shuts down");
}

#[cfg(unix)]
#[test]
fn warm_type_aware_session_reuses_sidecar_and_invalidates_on_edit() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_project(root);
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext"}}"#,
    )
    .expect("write tsconfig");

    let log_dir = tempfile::tempdir().expect("log dir");
    let warm_log = log_dir.path().join("warm.jsonl");
    let cold_log = log_dir.path().join("cold.jsonl");
    let warm_sidecar = log_dir.path().join("warm-type-aware.mjs");
    let cold_sidecar = log_dir.path().join("cold-type-aware.mjs");
    write_fake_type_aware_sidecar(&warm_sidecar, &warm_log);
    write_fake_type_aware_sidecar(&cold_sidecar, &cold_log);

    let analyze_ta = arguments(
        root,
        &serde_json::json!({ "kind": "dead-code", "type_aware": true }),
    );
    let warm_sidecar_str = warm_sidecar.to_string_lossy().into_owned();
    let cold_sidecar_str = cold_sidecar.to_string_lossy().into_owned();

    let mut warm = McpServer::start_with_env(
        None,
        &[("FALLOW_TYPE_AWARE_BIN", warm_sidecar_str.as_str())],
    );
    let mut cold = McpServer::start_with_env(
        Some("0"),
        &[("FALLOW_TYPE_AWARE_BIN", cold_sidecar_str.as_str())],
    );

    // Two calls on unchanged project, then edit source, then edit tsconfig.json.
    // Assert exact byte-for-byte parity between warm and cold on every call.
    let w1 = without_wall_clock(&warm.call_text("analyze", &analyze_ta));
    let c1 = without_wall_clock(&cold.call_text("analyze", &analyze_ta));
    assert_eq!(w1, c1, "first warm vs cold type-aware answer must match");
    assert!(w1.contains("\"unused\""));

    let w2 = without_wall_clock(&warm.call_text("analyze", &analyze_ta));
    let c2 = without_wall_clock(&cold.call_text("analyze", &analyze_ta));
    assert_eq!(w2, c2, "repeated warm vs cold type-aware answer must match");

    std::fs::write(
        root.join("src/utils.ts"),
        "export const used = () => 42;\nexport const editedExport = 7;\n",
    )
    .expect("edit utils");
    let w3 = without_wall_clock(&warm.call_text("analyze", &analyze_ta));
    let c3 = without_wall_clock(&cold.call_text("analyze", &analyze_ta));
    assert_eq!(
        w3, c3,
        "post-edit warm vs cold type-aware answer must match"
    );
    assert!(w3.contains("\"editedExport\"") && !w3.contains("\"unused\""));

    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","strict":true}}"#,
    )
    .expect("edit tsconfig");
    let w4 = without_wall_clock(&warm.call_text("analyze", &analyze_ta));
    let c4 = without_wall_clock(&cold.call_text("analyze", &analyze_ta));
    assert_eq!(
        w4, c4,
        "post-tsconfig-edit warm vs cold type-aware answer must match"
    );

    let warm_entries = parse_sidecar_log(&warm_log);
    let cold_entries = parse_sidecar_log(&cold_log);
    assert_eq!(warm_entries.len(), 4, "warm log: {warm_entries:#?}");
    assert_eq!(cold_entries.len(), 4, "cold log: {cold_entries:#?}");

    let p0 = warm_entries[0]["pid"].as_u64().expect("pid 0");
    let p1 = warm_entries[1]["pid"].as_u64().expect("pid 1");
    let p2 = warm_entries[2]["pid"].as_u64().expect("pid 2");
    let p3 = warm_entries[3]["pid"].as_u64().expect("pid 3");
    assert_eq!(
        (p0, p1, p2),
        (p0, p0, p0),
        "warm MCP server must reuse one persistent sidecar PID across unchanged and source-edited calls: {warm_entries:#?}"
    );
    assert_ne!(
        p3, p0,
        "editing tsconfig.json must respawn a fresh sidecar process: {warm_entries:#?}"
    );
    let cold_pids: std::collections::BTreeSet<u64> = cold_entries
        .iter()
        .map(|e| e["pid"].as_u64().expect("pid"))
        .collect();
    assert_eq!(
        cold_pids.len(),
        4,
        "cold MCP server spawns a fresh sidecar per call: {cold_entries:#?}"
    );
    assert!(
        warm_entries[2]["file_changes"]["changed"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "src/utils.ts")),
        "editing src/utils.ts must send incremental changed path: {:#?}",
        warm_entries[2]
    );
    assert!(
        warm_entries[3]["file_changes"].is_null(),
        "respawned sidecar after tsconfig edit starts fresh with null file_changes: {:#?}",
        warm_entries[3]
    );

    // Clean EOF shutdown of the MCP server terminates its active pooled sidecar process.
    warm.shutdown_cleanly();
    assert_process_exits(p3);
}

/// `text` with the digits of each `"elapsed_ms":` value replaced by `0`.
fn without_wall_clock(text: &str) -> String {
    const FIELD: &str = "\"elapsed_ms\":";
    let mut normalized = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(FIELD) {
        let value_start = start + FIELD.len();
        normalized.push_str(&rest[..value_start]);
        normalized.push('0');
        rest = rest[value_start..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    }
    normalized.push_str(rest);
    normalized
}

fn arguments(root: &Path, extra: &serde_json::Value) -> serde_json::Value {
    let mut arguments = serde_json::json!({ "root": root.display().to_string() });
    if let (Some(target), Some(source)) = (arguments.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    arguments
}

/// A small project with a finding for each tool in the sequence: an unused
/// file and export, a duplicate block, a complex function, a feature flag, a
/// test file that production mode leaves out, and a file that is not valid
/// UTF-8, which gives a read-failure diagnostic.
fn write_project(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"mcp-warm-session","type":"module","main":"src/index.ts","dependencies":{"left-pad":"1.0.0"}}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './utils';\n\
         import { first } from './first';\n\
         import { second } from './second';\n\
         if (process.env.FEATURE_NEW_CHECKOUT === 'on') { used(); }\n\
         export function branchy(n: number): number {\n\
           if (n < 0) return -1;\n\
           if (n === 0) return 0;\n\
           if (n < 10) return 1;\n\
           if (n < 100) return 2;\n\
           if (n < 1000) return first(n) + second(n);\n\
           return 5;\n\
         }\n\
         branchy(used());\n",
    )
    .expect("write index");
    std::fs::write(
        root.join("src/utils.ts"),
        "export const used = () => 42;\nexport const unused = 1;\n",
    )
    .expect("write utils");
    let block = "  const values = [n, n + 1, n + 2, n + 3, n + 4];\n\
                 \x20 let total = 0;\n\
                 \x20 for (const value of values) {\n\
                 \x20   if (value % 2 === 0) { total += value * 2; } else { total -= value; }\n\
                 \x20 }\n\
                 \x20 return total + values.length;\n";
    std::fs::write(
        root.join("src/first.ts"),
        format!("export function first(n: number): number {{\n{block}}}\n"),
    )
    .expect("write first");
    std::fs::write(
        root.join("src/second.ts"),
        format!("export function second(n: number): number {{\n{block}}}\n"),
    )
    .expect("write second");
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = true;\n")
        .expect("write orphan");
    std::fs::write(
        root.join("src/utils.test.ts"),
        "import { used } from './utils';\nused();\n",
    )
    .expect("write test file");
    std::fs::write(root.join("src/broken.ts"), [0xff, 0xfe, 0x00]).expect("write invalid UTF-8");
}

/// The built `fallow-mcp` binary as a child process, spoken to over the stdio
/// transport's newline-delimited JSON-RPC.
struct McpServer {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: u64,
}

impl McpServer {
    fn start(warm_session: Option<&str>) -> Self {
        Self::start_with_env(warm_session, &[])
    }

    fn start_with_env(warm_session: Option<&str>, extra_env: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_fallow-mcp"));
        command
            .env("FALLOW_BIN", crate::fallow_binary())
            .env("FALLOW_MCP_ALLOW_ANY_ROOT", "1");
        for name in [
            "FALLOW_COVERAGE",
            "FALLOW_COVERAGE_ROOT",
            "FALLOW_DIFF_FILE",
            "FALLOW_CHANGED_SINCE",
            "FALLOW_MAX_FILE_SIZE",
        ] {
            command.env_remove(name);
        }
        match warm_session {
            Some(value) => command.env("FALLOW_MCP_WARM_SESSION", value),
            None => command.env_remove("FALLOW_MCP_WARM_SESSION"),
        };
        for (key, value) in extra_env {
            command.env(key, value);
        }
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
            child,
            stdin: Some(stdin),
            lines,
            next_id: 1,
        };
        server.initialize();
        server
    }

    #[cfg(unix)]
    fn shutdown_cleanly(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for fallow-mcp exit");
        assert!(
            status.success(),
            "fallow-mcp clean shutdown failed: {status}"
        );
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
                "clientInfo": { "name": "warm-session", "version": "0" }
            }
        }));
        let response = self.response(id);
        assert!(
            response["result"]["serverInfo"].is_object(),
            "initialize must return server info: {response}"
        );
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
    }

    /// The text of the answer to `tool`. The call must succeed.
    fn call_text(&mut self, tool: &str, arguments: &serde_json::Value) -> String {
        let id = self.take_id();
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments }
        }));
        let response = self.response(id);
        let result = &response["result"];
        assert_ne!(result["isError"], true, "`{tool}` must succeed: {response}");
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("text content: {response}"))
            .to_string()
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send(&mut self, message: &serde_json::Value) {
        let stdin = self.stdin.as_mut().expect("server stdin open");
        writeln!(stdin, "{message}").expect("write message");
        stdin.flush().expect("flush message");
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
