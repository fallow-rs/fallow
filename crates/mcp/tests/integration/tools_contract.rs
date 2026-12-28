#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! The wire contract of every advertised tool, and of the server options that
//! hide tools. The tests read the tool names from `tools/list` of the built
//! `fallow-mcp` binary, so a new tool without a row in [`contract_case`] fails.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const RESPONSE_TIMEOUT: Duration = Duration::from_mins(2);
/// How long a server with an invalid configuration may take to exit.
const EXIT_TIMEOUT: Duration = Duration::from_secs(30);
const UNKNOWN_ARGUMENT: &str = "__unknown_contract_arg__";
const MISSING_ROOT: &str = "/nonexistent/path/that/must/not/be/touched";
const INVALID_PARAMS: i64 = -32602;

/// What a valid call must return.
enum Expected {
    /// A success whose JSON holds a non-null value at this pointer.
    Report(&'static str),
    /// The same success, or one of these specific error codes when the machine
    /// does not have the optional component that the tool needs.
    ReportOrMissingComponent(&'static str, &'static [&'static str]),
}

struct ContractCase {
    arguments: Value,
    expected: Expected,
    /// The signed extension that runs the call, with its commands.
    extension: Option<(&'static str, &'static [&'static str])>,
}

/// A valid call of `tool` on the fixture projects.
fn contract_case(tool: &str, workspace: &Workspace, server: &mut McpServer) -> ContractCase {
    use Expected::{Report, ReportOrMissingComponent};
    let root = workspace.project();
    let (arguments, expected) = match tool {
        "analyze" => (
            json!({"root": root, "kind": "dead-code"}),
            Report("/findings/0"),
        ),
        "audit" => (json!({"root": root, "base": "HEAD"}), Report("/verdict")),
        "inspect" => (
            json!({"root": root, "kind": "file", "file": "src/utils.ts"}),
            Report("/file"),
        ),
        "trace" => (
            json!({"root": root, "kind": "import-path", "from": "src/index.ts", "to": "src/utils.ts"}),
            Report("/kind"),
        ),
        "guard" => (
            json!({"root": root, "files": ["src/index.ts"]}),
            Report("/files"),
        ),
        "fix_preview" => (json!({"root": root}), Report("/fixes/0")),
        "fix_apply" => {
            let root = workspace.fix_project();
            let plan = server.tool_json("fix_preview", &json!({"root": root}));
            (json!({"root": root, "plan": plan}), Report("/fixes/0"))
        }
        "explain" => (json!({"rule": "unused-export"}), Report("/id")),
        "security" => (json!({"root": root}), Report("/kind")),
        "mutation" => (
            json!({"root": root, "kind": "plan", "all": true}),
            Report("/mutants"),
        ),
        "similar_code" => (
            json!({"root": root, "kind": "find", "files": ["src/utils.ts"]}),
            ReportOrMissingComponent(
                "/kind",
                &[
                    "FALLOW_SIMILAR_CODE_NOT_READY",
                    "FALLOW_SIMILAR_CODE_PROVIDER_FAILED",
                ],
            ),
        ),
        "coverage" => (
            json!({"root": root, "coverage": workspace.v8_coverage()}),
            ReportOrMissingComponent("/kind", &["FALLOW_RUNTIME_COVERAGE_SIDECAR"]),
        ),
        "project" => (
            json!({"root": root, "sections": ["files"]}),
            Report("/files/0"),
        ),
        "code_execute" => (
            json!({"root": root, "code": "return fallow.project({ sections: ['files'] }).files.length;"}),
            Report("/result"),
        ),
        // Without `submit`, the tool only prepares a preview.
        "feedback" => (
            json!({"message": "Contract test preview"}),
            Report("/feedback/digest"),
        ),
        _ => panic!("tools/list advertises '{tool}', which has no contract case"),
    };
    let extension = match tool {
        "coverage" => Some(("fallow-coverage", &["coverage"][..])),
        "feedback" => Some(("fallow-connect", &["telemetry", "feedback"][..])),
        _ => None,
    };
    ContractCase {
        arguments,
        expected,
        extension,
    }
}

#[test]
fn dynamic_tools_list_covers_every_advertised_tool_and_rejects_unknown_args() {
    let workspace = Workspace::new();
    let mut server = McpServer::start(workspace.path(), &[], &[]);
    let tools = server.list_tools();
    assert!(!tools.is_empty());

    for tool in &tools {
        let name = tool["name"].as_str().expect("tool name");
        let description = tool["description"].as_str().expect("tool description");
        assert!(
            !description.is_empty() && description.chars().count() <= 250,
            "{name}: description has {} chars",
            description.chars().count()
        );
        let annotations = tool["annotations"].as_object().expect("tool annotations");
        for hint in ["readOnlyHint", "destructiveHint", "openWorldHint"] {
            assert!(
                annotations.get(hint).and_then(Value::as_bool).is_some(),
                "{name}: missing boolean annotation {hint}: {annotations:?}"
            );
        }
        assert_flat_schema(name, &tool["inputSchema"]);
        assert!(
            server.instructed_tools().contains(name),
            "the instructions do not name {name}"
        );

        let case = contract_case(name, &workspace, &mut server);
        // The other arguments are valid, so only the unknown name can cause
        // the refusal. A call that reaches the root check gets another code.
        let mut unknown = case.arguments.clone();
        if tool["inputSchema"]["properties"].get("root").is_some() {
            unknown["root"] = json!(MISSING_ROOT);
        }
        unknown[UNKNOWN_ARGUMENT] = json!(true);
        let refused = server.call(name, &unknown);
        assert_eq!(refused["result"]["isError"], true, "{name}: {refused}");
        let body = tool_body(name, &refused);
        assert_eq!(
            body["code"], "FALLOW_MCP_INVALID_ARGUMENT",
            "{name}: {body}"
        );
        assert_eq!(body["context"], UNKNOWN_ARGUMENT, "{name}: {body}");

        let response = match case.extension {
            Some((extension, commands)) => {
                McpServer::start_with_extension(workspace.path(), extension, commands)
                    .call(name, &case.arguments)
            }
            None => server.call(name, &case.arguments),
        };
        let body = tool_body(name, &response);
        let failed = response["result"]["isError"] == true;
        match case.expected {
            Expected::ReportOrMissingComponent(_, allowed_codes) if failed => {
                let code = body["code"].as_str().unwrap_or_default();
                assert!(
                    allowed_codes.contains(&code),
                    "{name}: expected one of {allowed_codes:?}, got {body}"
                );
            }
            Expected::Report(pointer) | Expected::ReportOrMissingComponent(pointer, _) => {
                assert!(!failed, "{name}: {body}");
                assert!(
                    body.pointer(pointer).is_some_and(|value| !value.is_null()),
                    "{name} {pointer}: {body}"
                );
            }
        }
    }

    let fixed = std::fs::read_to_string(Path::new(&workspace.fix_project()).join("src/utils.ts"))
        .expect("read the fixed file");
    assert!(
        !fixed.contains("export const unusedFunction"),
        "fix_apply must edit its project: {fixed}"
    );
}

fn assert_bundled_feedback_provider(label: &str, server: &mut McpServer) {
    #[cfg(feature = "connect")]
    {
        let preview = server.tool_json("feedback", &json!({"message": "Bundled preview test"}));
        assert_eq!(
            preview["feedback"]["status"], "preview",
            "{label}: {preview}"
        );
        assert!(
            preview["feedback"]["digest"]
                .as_str()
                .is_some_and(|digest| !digest.is_empty()),
            "{label}: {preview}"
        );

        let missing_confirm = server.call(
            "feedback",
            &json!({"message": "Bundled confirm test", "submit": true}),
        );
        assert_eq!(
            missing_confirm["result"]["isError"], true,
            "{label}: {missing_confirm}"
        );
        let confirm_body = tool_body("feedback", &missing_confirm);
        let confirm_msg = confirm_body["message"].as_str().expect("confirm message");
        assert!(
            confirm_msg.contains("call feedback without submit"),
            "{label}: {confirm_msg}"
        );
    }
    #[cfg(not(feature = "connect"))]
    {
        let preview = server.call("feedback", &json!({"message": "Unbundled preview test"}));
        assert_eq!(preview["result"]["isError"], true, "{label}: {preview}");
        let preview_body = tool_body("feedback", &preview);
        assert_eq!(
            preview_body["code"], "FALLOW_EXTENSION",
            "{label}: {preview_body}"
        );
    }
}

fn assert_bundled_coverage_provider(
    label: &str,
    server: &mut McpServer,
    root: &str,
    coverage: &str,
) {
    let cloud = server.call(
        "coverage",
        &json!({"kind": "cloud-context", "root": root, "repo": "owner/repo"}),
    );
    assert_eq!(cloud["result"]["isError"], true, "{label}: {cloud}");
    let cloud_body = tool_body("coverage", &cloud);
    #[cfg(feature = "coverage")]
    assert_eq!(
        cloud_body["code"], "cloud_api_key_missing",
        "{label}: {cloud_body}"
    );
    #[cfg(not(feature = "coverage"))]
    assert_eq!(
        cloud_body["code"], "FALLOW_EXTENSION",
        "{label}: {cloud_body}"
    );

    let summary = server.call(
        "coverage",
        &json!({"kind": "summary", "root": root, "coverage": coverage}),
    );
    let summary_body = tool_body("coverage", &summary);
    #[cfg(feature = "coverage")]
    {
        let failed = summary["result"]["isError"] == true;
        if failed {
            assert_eq!(
                summary_body["code"], "FALLOW_RUNTIME_COVERAGE_SIDECAR",
                "{label}: {summary_body}"
            );
            assert_eq!(summary_body["exit_code"], 4, "{label}: {summary_body}");
            assert!(
                summary_body["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("fallow-cov")),
                "{label}: {summary_body}"
            );
        } else {
            assert!(
                summary_body["runtime_coverage"].is_object(),
                "{label}: {summary_body}"
            );
        }
    }
    #[cfg(not(feature = "coverage"))]
    {
        assert_eq!(summary["result"]["isError"], true, "{label}: {summary}");
        assert_eq!(
            summary_body["code"], "FALLOW_EXTENSION",
            "{label}: {summary_body}"
        );
    }
}

#[test]
fn bundled_providers_work_from_standalone_and_node_modules_install_paths() {
    let workspace = Workspace::new();
    let root = workspace.project();
    let coverage = workspace.v8_coverage();

    let npm_dir = tempfile::tempdir().expect("npm tempdir");
    let platform_dir = npm_dir
        .path()
        .join("node_modules")
        .join("@fallow-cli")
        .join("darwin-arm64");
    std::fs::create_dir_all(&platform_dir).expect("create node_modules platform dir");
    let copied = platform_dir.join(format!("fallow-mcp{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_fallow-mcp"), &copied).expect("copy fallow-mcp");

    let mut npm_cmd = Command::new(&copied);
    isolate(&mut npm_cmd);
    let servers = [
        ("standalone", McpServer::start(workspace.path(), &[], &[])),
        (
            "node_modules",
            McpServer::spawn(npm_cmd, workspace.path(), None),
        ),
    ];

    for (label, mut server) in servers {
        assert_bundled_feedback_provider(label, &mut server);
        assert_bundled_coverage_provider(label, &mut server, &root, &coverage);
    }
}

#[test]
fn read_only_flag_and_env_hide_write_tools_and_update_instructions() {
    let workspace = Workspace::new();
    for (args, env) in [
        (&["--read-only"][..], &[][..]),
        (&["mcp-server", "--read-only"], &[]),
        (&[], &[("FALLOW_MCP_READ_ONLY", "1")]),
    ] {
        let mut server = McpServer::start(workspace.path(), args, env);
        let names = server.tool_names();
        assert_eq!(names.len(), 13, "{names:?}");
        assert_eq!(server.instructed_tools(), names);
        for hidden in ["fix_apply", "feedback"] {
            assert!(!names.contains(hidden), "{names:?}");
            assert!(
                !server.instructions().contains(hidden),
                "{}",
                server.instructions()
            );
            server.assert_disabled(hidden);
        }
    }
}

#[test]
fn toolsets_flag_and_env_scope_tools_instructions_and_code_execute() {
    let workspace = Workspace::new();
    let mut server = McpServer::start(
        workspace.path(),
        &["--toolsets=composition,introspection"],
        &[("FALLOW_MCP_TOOLSETS", "analysis")],
    );
    let expected = names(&["code_execute", "explain", "project"]);
    assert_eq!(server.tool_names(), expected);
    assert_eq!(server.instructed_tools(), expected);
    for hidden in ["analyze", "audit", "fix_apply", "fix_preview", "feedback"] {
        assert!(
            !server.instructions().contains(hidden),
            "{}",
            server.instructions()
        );
    }
    server.assert_disabled("analyze");

    let root = workspace.project();
    let allowed = server.tool_json(
        "code_execute",
        &json!({"root": root, "code": "return fallow.project({ sections: ['files'] }).files.length;"}),
    );
    assert!(
        allowed["result"].as_u64().is_some_and(|files| files > 0),
        "{allowed}"
    );
    for code in [
        "return fallow.analyze({});",
        "return fallow.run('analyze', {});",
    ] {
        let response = server.call("code_execute", &json!({"root": root, "code": code}));
        assert_eq!(response["result"]["isError"], true, "{response}");
        let body = tool_body("code_execute", &response);
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|error| error.contains("tool 'analyze' is disabled")),
            "{body}"
        );
        assert_eq!(body["calls"][0]["error_kind"], "unsupported_tool", "{body}");
    }
    let batch = server.tool_json(
        "code_execute",
        &json!({
            "root": root,
            "code": "return fallow.all([{ tool: 'project', params: {} }, { tool: 'analyze', params: {} }]);",
        }),
    );
    assert_eq!(batch["result"][0]["ok"], true, "{batch}");
    assert_eq!(batch["result"][1]["ok"], false, "{batch}");

    // Disabled tool refusals spend the rejection budget, never the 8-call
    // analysis budget, for both direct calls and batches.
    let direct_after_refusals = server.tool_json(
        "code_execute",
        &json!({
            "root": root,
            "code": "for (let i = 0; i < 8; i++) { try { fallow.analyze({ kind: 'dead-code', threads: i + 1 }); } catch {} } return fallow.explain({ rule: 'unused-export' }).id;",
        }),
    );
    assert_eq!(
        direct_after_refusals["result"], "fallow/unused-export",
        "{direct_after_refusals}"
    );
    let batch_after_refusals = server.tool_json(
        "code_execute",
        &json!({
            "root": root,
            "code": "fallow.all(Array.from({ length: 8 }, (_, i) => ({ tool: 'analyze', params: { kind: 'dead-code', threads: i + 1 } }))); return fallow.explain({ rule: 'unused-export' }).id;",
        }),
    );
    assert_eq!(
        batch_after_refusals["result"], "fallow/unused-export",
        "{batch_after_refusals}"
    );

    // Feature-flag reports omit the static `_meta.feature_flags` block on both
    // direct MCP calls and Code Mode so `_meta.feature_flags` is never left
    // without its required `docs` field.
    let mut full = McpServer::start(workspace.path(), &[], &[]);
    let flags_direct = full.tool_json("analyze", &json!({"root": root, "kind": "flags"}));
    assert!(
        flags_direct.pointer("/_meta/feature_flags").is_none(),
        "{flags_direct}"
    );
    let flags_code_mode = full.tool_json(
        "code_execute",
        &json!({"root": root, "code": "return fallow.analyze({ kind: 'flags' });"}),
    );
    assert!(
        flags_code_mode
            .pointer("/result/_meta/feature_flags")
            .is_none(),
        "{flags_code_mode}"
    );

    let mut server = McpServer::start(
        workspace.path(),
        &[],
        &[("FALLOW_MCP_TOOLSETS", "analysis")],
    );
    let expected = names(&["analyze", "audit", "guard", "security"]);
    assert_eq!(server.tool_names(), expected);
    assert_eq!(server.instructed_tools(), expected);
    server.assert_disabled("code_execute");
}

#[test]
fn invalid_scoping_flags_fail_fast() {
    for (args, env, expected) in [
        (&["--toolsets=nonexistent"][..], &[][..], "'nonexistent'"),
        (&["--unknown-flag"], &[], "'--unknown-flag'"),
        (&["--toolsets"], &[], "needs a value"),
        (&["--read-only", "--toolsets=feedback"], &[], "no tool"),
        (
            &[],
            &[("FALLOW_MCP_READ_ONLY", "maybe")],
            "FALLOW_MCP_READ_ONLY",
        ),
    ] {
        let output = exit_output(args, env);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.starts_with("fallow-mcp: ") && stderr.contains(expected),
            "{args:?}: {stderr}"
        );
    }
}

fn names(tools: &[&str]) -> BTreeSet<String> {
    tools.iter().map(ToString::to_string).collect()
}

fn assert_flat_schema(tool: &str, schema: &Value) {
    assert_eq!(schema["type"], "object", "{tool}");
    assert_eq!(schema["additionalProperties"], false, "{tool}");
    for keyword in ["anyOf", "oneOf"] {
        assert!(schema.get(keyword).is_none(), "{tool} has a root {keyword}");
    }
    for name in schema["properties"].as_object().expect("properties").keys() {
        let counts_tokens = matches!(name.as_str(), "min_tokens" | "duplication_min_tokens");
        assert!(
            counts_tokens
                || !["api_key", "secret", "password", "token"]
                    .iter()
                    .any(|word| name.contains(word)),
            "{tool}.{name} looks like a secret"
        );
    }
}

/// The JSON document in the text of a tool result.
fn tool_body(tool: &str, response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool} returned no text: {response}"));
    serde_json::from_str(text).unwrap_or_else(|error| panic!("{tool}: {error}: {text}"))
}

/// Two copies of the fixture project in one directory. The server runs in that
/// directory, so its root check accepts both copies and nothing else.
struct Workspace {
    dir: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let fixture = PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("../../tests/fixtures/basic-project");
        for copy in ["project", "fix-project"] {
            let root = dir.path().join(copy);
            std::fs::create_dir_all(root.join("src")).expect("create src");
            for file in [
                "package.json",
                "src/index.ts",
                "src/orphan.ts",
                "src/types.ts",
                "src/utils.ts",
            ] {
                std::fs::copy(fixture.join(file), root.join(file)).expect("copy the fixture");
            }
        }
        let workspace = Self { dir };
        let root = workspace.dir.path().join("project");
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "initial"]);
        let url = url::Url::from_file_path(root.join("src/utils.ts")).expect("file URL");
        std::fs::write(
            workspace.v8_coverage(),
            json!({"result": [{
                "scriptId": "1",
                "url": url.as_str(),
                "functions": [{
                    "functionName": "usedFunction",
                    "isBlockCoverage": true,
                    "ranges": [{"startOffset": 28, "endOffset": 49, "count": 3}],
                }],
            }]})
            .to_string(),
        )
        .expect("write the V8 coverage");
        workspace
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn project(&self) -> String {
        self.path().join("project").display().to_string()
    }

    fn fix_project(&self) -> String {
        self.path().join("fix-project").display().to_string()
    }

    fn v8_coverage(&self) -> String {
        self.path().join("coverage.json").display().to_string()
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Fallow Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn server_command(args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fallow-mcp"));
    command.args(args);
    isolate(&mut command);
    command.envs(env.iter().copied());
    command
}

/// Remove the settings of the calling environment from `command`.
fn isolate(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("FALLOW_") {
            command.env_remove(name);
        }
    }
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(name);
    }
    command
        .env("FALLOW_BIN", super::fallow_binary())
        .env("FALLOW_TELEMETRY_DISABLED", "1")
        .env("FALLOW_CREDENTIAL_STORE", "none")
        .env("RUST_LOG", "");
}

/// Run a server that must exit by itself, with its stdin open.
fn exit_output(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut child = server_command(args, env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fallow-mcp");
    let _stdin = child.stdin.take();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll fallow-mcp") {
            break status;
        }
        if started.elapsed() > EXIT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fallow-mcp {args:?} did not exit");
        }
        thread::sleep(Duration::from_millis(10));
    };
    let mut output = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    let mut stdout = child.stdout.take().expect("child stdout");
    let mut stderr = child.stderr.take().expect("child stderr");
    stdout.read_to_end(&mut output.stdout).expect("read stdout");
    stderr.read_to_end(&mut output.stderr).expect("read stderr");
    output
}

struct McpServer {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
    initialize_result: Value,
    /// The signed extension of the server, removed after the server ends.
    _installation: Option<tempfile::TempDir>,
}

impl Drop for McpServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl McpServer {
    fn start(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Self {
        Self::spawn(server_command(args, env), cwd, None)
    }

    fn start_with_extension(cwd: &Path, name: &str, commands: &[&str]) -> Self {
        let executable = crate::signed_extensions::binary(name);
        let (mut command, installation) =
            crate::signed_extensions::server(&executable, name, commands);
        isolate(&mut command);
        Self::spawn(command, cwd, Some(installation))
    }

    fn spawn(mut command: Command, cwd: &Path, installation: Option<tempfile::TempDir>) -> Self {
        let mut child = command
            .current_dir(cwd)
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
            next_id: 0,
            initialize_result: Value::Null,
            _installation: installation,
        };
        let initialized = server.request(
            "initialize",
            &json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "tools-contract-test", "version": "0"},
            }),
        );
        server.initialize_result = initialized["result"].clone();
        server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        server
    }

    fn instructions(&self) -> &str {
        self.initialize_result["instructions"]
            .as_str()
            .expect("server instructions")
    }

    /// The tools that the instructions route to, from the `-> <tool>` lines.
    fn instructed_tools(&self) -> BTreeSet<String> {
        self.instructions()
            .lines()
            .filter_map(|line| line.rsplit_once(" -> "))
            .map(|(_, tool)| tool.to_owned())
            .collect()
    }

    fn list_tools(&mut self) -> Vec<Value> {
        let response = self.request("tools/list", &json!({}));
        response["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools array: {response}"))
            .clone()
    }

    fn tool_names(&mut self) -> BTreeSet<String> {
        self.list_tools()
            .iter()
            .map(|tool| tool["name"].as_str().expect("tool name").to_owned())
            .collect()
    }

    fn call(&mut self, tool: &str, arguments: &Value) -> Value {
        self.request("tools/call", &json!({"name": tool, "arguments": arguments}))
    }

    /// The JSON document of a call that must succeed.
    fn tool_json(&mut self, tool: &str, arguments: &Value) -> Value {
        let response = self.call(tool, arguments);
        assert_ne!(response["result"]["isError"], true, "{tool}: {response}");
        tool_body(tool, &response)
    }

    /// A call to a hidden tool is a protocol error that names the tool.
    fn assert_disabled(&mut self, tool: &str) {
        let response = self.call(tool, &json!({}));
        assert_eq!(response["error"]["code"], INVALID_PARAMS, "{response}");
        assert_eq!(
            response["error"]["message"],
            format!("tool '{tool}' is disabled by server configuration."),
        );
    }

    fn request(&mut self, method: &str, params: &Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self
                .lines
                .recv_timeout(RESPONSE_TIMEOUT)
                .unwrap_or_else(|error| panic!("no response to {method} {params}: {error}"));
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message["id"].as_u64() == Some(id) {
                return message;
            }
        }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").expect("write message");
        self.stdin.flush().expect("flush message");
    }
}

#[test]
fn mcp_fix_preview_withholds_for_member_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let member = root.join("packages/a");
    std::fs::create_dir_all(member.join("src")).unwrap();
    std::fs::create_dir_all(root.join("packages/b/src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        member.join("package.json"),
        r#"{"name":"@m/a","main":"src/index.js"}"#,
    )
    .unwrap();
    std::fs::write(member.join("src/index.js"), "import './internal.js';\n").unwrap();
    let source = "export const helper = 2;\nconsole.log(1);\n";
    std::fs::write(member.join("src/internal.js"), source).unwrap();
    std::fs::write(
        root.join("packages/b/src/index.js"),
        "import { helper } from '@m/a/src/internal.js'; console.log(helper);\n",
    )
    .unwrap();

    let mut server = McpServer::start(root, &[], &[]);
    let doc = server.tool_json("fix_preview", &json!({"root": member}));
    assert_eq!(doc["skipped_excluded_importers"], 1, "{doc}");
    assert_eq!(doc["fixes"][0]["name"], "helper");
    assert_eq!(doc["fixes"][0]["skip_reason"], "excluded_importer");
    assert!(
        doc["fixes"][0]["help"]
            .as_str()
            .unwrap()
            .contains("packages/b/src/index.js")
    );
    assert_eq!(doc["plan"]["files"], json!([]));
    assert_eq!(
        std::fs::read_to_string(member.join("src/internal.js")).unwrap(),
        source
    );
}
