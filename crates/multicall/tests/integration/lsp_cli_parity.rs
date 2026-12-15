// The test builds `file://` URIs from Unix paths.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

//! An editor session must report the findings of the CLI.
//!
//! The language server keeps its own analysis session. It resolves the run
//! inputs, the production mode of each analysis, and the duplication config
//! in another code path than the CLI. When the two paths differ, the editor
//! shows other findings than `fallow dead-code` and `fallow duplication`.
//!
//! The test runs both from the packaged multicall binary on the same fixture
//! copy. Each dead-code finding of the CLI has a `finding_id`, and each
//! diagnostic of the server carries the same ID in `data.findingId`. Each
//! clone instance of the CLI is a `code-duplication` diagnostic at the same
//! file and line.
//!
//! The comparison covers every dead-code finding of the CLI. A new kind of
//! dead-code finding needs a diagnostic of the server, or these tests fail
//! on a fixture that has the new kind.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const MULTICALL: &str = env!("CARGO_BIN_EXE_fallow-multicall");
const ANALYSIS_COMPLETE: &str = "fallow/analysisComplete";
const ANALYSIS_TIMEOUT: Duration = Duration::from_mins(2);

/// The findings of one run: the dead-code finding IDs and the clone
/// instances as `path:line`.
#[derive(Debug, PartialEq, Eq)]
struct Findings {
    dead_code: BTreeSet<String>,
    clones: BTreeSet<String>,
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

/// Copy `from` into `to` without the `.fallow` cache and without symlinks.
/// Other tests write cache files into the shared fixtures.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create fixture copy dir");
    for entry in std::fs::read_dir(from).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let file_type = entry.file_type().expect("fixture entry type");
        if entry.file_name() == ".fallow" || file_type.is_symlink() {
            continue;
        }
        let target = to.join(entry.file_name());
        if file_type.is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

/// A canonical copy of `fixture`. The server reports canonical paths.
fn copy_fixture(fixture: &str) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = std::fs::canonicalize(tmp.path()).expect("canonical root");
    copy_tree(&fixture_path(fixture), &root);
    (tmp, root)
}

fn cli_json(root: &Path, command: &str) -> Value {
    let output = Command::new(MULTICALL)
        .arg(command)
        .arg("--root")
        .arg(root)
        .args(["--format", "json", "--quiet"])
        .env("NO_COLOR", "1")
        .output()
        .expect("run the CLI");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "`{command}` must print JSON ({error}): {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn collect_finding_ids(value: &Value, ids: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(id)) = map.get("finding_id") {
                ids.insert(id.clone());
            }
            map.values()
                .for_each(|child| collect_finding_ids(child, ids));
        }
        Value::Array(items) => items
            .iter()
            .for_each(|child| collect_finding_ids(child, ids)),
        _ => {}
    }
}

fn cli_findings(root: &Path) -> Findings {
    let mut dead_code = BTreeSet::new();
    collect_finding_ids(&cli_json(root, "dead-code"), &mut dead_code);
    let duplication = cli_json(root, "duplication");
    let clones = duplication["findings"]
        .as_array()
        .expect("findings must be an array")
        .iter()
        .filter(|row| row["rule"] == "code-duplication")
        .flat_map(|group| {
            group["details"]["instances"]
                .as_array()
                .expect("instances must be an array")
        })
        .map(|instance| {
            let file = instance["file"].as_str().expect("instance file");
            format!("{file}:{}", instance["start_line"])
        })
        .collect();
    Findings { dead_code, clones }
}

fn send(stdin: &mut ChildStdin, message: &Value) {
    let body = message.to_string();
    write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write message");
    stdin.flush().expect("flush message");
}

/// Read framed server messages on a thread and forward each one.
fn spawn_reader(child: &mut Child) -> mpsc::Receiver<Value> {
    let stdout = child.stdout.take().expect("server stdout");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut length = None;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    length = value.parse::<usize>().ok();
                }
            }
            let Some(length) = length else { return };
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            let message = serde_json::from_slice(&body).expect("server message is JSON");
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    receiver
}

fn file_uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// Ask the server to shut down and exit, and stop it when it does not exit.
fn shut_down(mut child: Child, mut stdin: ChildStdin) {
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": null}),
    );
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "exit", "params": null}),
    );
    drop(stdin);
    let exited = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        child.try_wait().ok().flatten().is_some()
    });
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Run one editor session on `root` until the startup analysis completes,
/// and return the last diagnostics of each file.
fn editor_diagnostics(root: &Path, opened: &str, options: &Value) -> Vec<(String, Value)> {
    let mut child = Command::new(MULTICALL)
        .arg("lsp-server")
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the language server");
    let messages = spawn_reader(&mut child);
    let mut stdin = child.stdin.take().expect("server stdin");

    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": file_uri(root),
                "capabilities": {},
                "initializationOptions": options,
            },
        }),
    );
    // The server drops notifications that arrive before it answers
    // `initialize`.
    let initialized = std::iter::from_fn(|| messages.recv_timeout(ANALYSIS_TIMEOUT).ok())
        .any(|message| message.get("id") == Some(&json!(1)));
    assert!(initialized, "the server must answer initialize");
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
    );
    let opened = root.join(opened);
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": file_uri(&opened),
                    "languageId": "typescript",
                    "version": 1,
                    "text": std::fs::read_to_string(&opened).expect("opened source"),
                },
            },
        }),
    );

    let mut published = std::collections::BTreeMap::new();
    let deadline = Instant::now() + ANALYSIS_TIMEOUT;
    let mut completed = false;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        let Ok(message) = messages.recv_timeout(remaining) else {
            break;
        };
        match message.get("method").and_then(Value::as_str) {
            Some("textDocument/publishDiagnostics") => {
                let params = &message["params"];
                let uri = params["uri"].as_str().expect("uri").to_owned();
                published.insert(uri, params["diagnostics"].clone());
            }
            Some(ANALYSIS_COMPLETE) => {
                completed = true;
                break;
            }
            // The server waits for answers to its own requests, such as
            // `client/registerCapability`.
            Some(_) if message.get("id").is_some() => send(
                &mut stdin,
                &json!({"jsonrpc": "2.0", "id": message["id"], "result": null}),
            ),
            _ => {}
        }
    }

    shut_down(child, stdin);
    assert!(completed, "the server must finish the startup analysis");

    let prefix = format!("{}/", file_uri(root));
    published
        .into_iter()
        .flat_map(|(uri, diagnostics)| {
            let path = uri.strip_prefix(&prefix).unwrap_or(&uri).to_owned();
            diagnostics
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(move |diagnostic| (path.clone(), diagnostic))
        })
        .collect()
}

fn editor_findings(root: &Path, opened: &str, options: &Value) -> Findings {
    let mut dead_code = BTreeSet::new();
    let mut clones = BTreeSet::new();
    for (path, diagnostic) in editor_diagnostics(root, opened, options) {
        if diagnostic["code"] == "code-duplication" {
            let line = diagnostic["range"]["start"]["line"]
                .as_u64()
                .expect("diagnostic line");
            clones.insert(format!("{path}:{}", line + 1));
        } else if let Some(id) = diagnostic["data"]["findingId"].as_str() {
            dead_code.insert(id.to_owned());
        }
    }
    Findings { dead_code, clones }
}

fn assert_editor_matches_cli(fixture: &str, opened: &str) {
    let (_tmp, root) = copy_fixture(fixture);
    let cli = cli_findings(&root);
    assert!(
        !cli.dead_code.is_empty(),
        "{fixture}: the fixture must have dead code, or the comparison proves nothing"
    );
    let editor = editor_findings(&root, opened, &json!({}));
    assert_eq!(
        editor, cli,
        "{fixture}: the editor must report the CLI findings"
    );
}

#[test]
fn editor_matches_cli_on_a_project_with_an_installed_alias_and_a_production_object() {
    assert_editor_matches_cli("derived-run-parity", "packages/app/src/index.ts");
}

#[test]
fn editor_matches_cli_on_a_workspace() {
    assert_editor_matches_cli("finding-ids-workspaces", "packages/a/src/utils.ts");
}

#[test]
fn editor_matches_cli_on_a_framework_workspace_with_installed_packages() {
    assert_editor_matches_cli(
        "issue-546-storybook-runtime-resources",
        "packages/ui/.storybook/main.ts",
    );
}

#[test]
fn editor_matches_cli_on_a_plugin_monorepo() {
    assert_editor_matches_cli("pinia-store-members-monorepo", "packages/app/src/main.ts");
}

/// The comparison must detect a difference. The editor setting
/// `production` turns production mode on for duplication too, so the clone
/// pair between `src/` and `tests/` leaves the editor findings.
#[test]
fn an_editor_setting_that_the_cli_run_lacks_removes_the_clone_pair() {
    let (_tmp, root) = copy_fixture("derived-run-parity");
    let cli = cli_findings(&root);
    assert!(!cli.clones.is_empty(), "the fixture must have a clone pair");
    let editor = editor_findings(
        &root,
        "packages/app/src/index.ts",
        &json!({"production": true}),
    );
    assert!(editor.clones.is_empty(), "{editor:?}");
    assert_eq!(editor.dead_code, cli.dead_code);
}
