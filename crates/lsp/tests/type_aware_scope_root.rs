#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! A checkout that appears above an open project moves the scope root of the
//! type-aware sidecar without a restart of `fallow-lsp` (#6990).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const MESSAGE_TIMEOUT: Duration = Duration::from_secs(60);

fn send(stdin: &mut ChildStdin, message: &serde_json::Value) {
    let body = message.to_string();
    write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write message");
    stdin.flush().expect("flush message");
}

fn spawn_reader(child: &mut Child) -> mpsc::Receiver<serde_json::Value> {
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
            let message: serde_json::Value =
                serde_json::from_slice(&body).expect("server message is JSON");
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    receiver
}

fn write(root: &Path, path: &str, content: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, content).unwrap();
}

/// A project with one unused export for the sidecar to check.
fn write_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"scope-root","private":true,"main":"src/index.ts"}"#,
    );
    write(
        root,
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler"},"include":["src"]}"#,
    );
    write(
        root,
        "src/index.ts",
        "import { used } from './lib';\nconsole.log(used);\n",
    );
    write(
        root,
        "src/lib.ts",
        "export const used = 1;\nexport const unused = 2;\n",
    );
}

/// A sidecar that logs the scope root of its environment and then runs the
/// real sidecar.
fn logging_sidecar(dir: &Path, log: &Path) -> PathBuf {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets the manifest path");
    let real = Path::new(&manifest).join("../../tools/type-aware-sidecar/fallow-type-aware.mjs");
    let sidecar = dir.join("sidecar.sh");
    fallow_engine::stub_executable::write_stub_executable(
        &sidecar,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$FALLOW_TYPE_AWARE_SCOPE_ROOT\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.display()
        ),
    );
    sidecar
}

/// Read messages until the end of an analysis, and answer the requests of the
/// server.
fn wait_for_analysis(stdin: &mut ChildStdin, messages: &mpsc::Receiver<serde_json::Value>) {
    loop {
        let message = messages
            .recv_timeout(MESSAGE_TIMEOUT)
            .expect("the server must complete an analysis");
        if message["method"] == "fallow/analysisComplete" {
            return;
        }
        if message.get("method").is_some() && message.get("id").is_some() {
            send(
                stdin,
                &serde_json::json!({"jsonrpc": "2.0", "id": message["id"], "result": null}),
            );
        }
    }
}

#[test]
fn a_new_checkout_moves_the_scope_root_of_the_running_sidecar() {
    let checkout = tempfile::tempdir().expect("checkout dir");
    let checkout_root = dunce::canonicalize(checkout.path()).expect("canonical checkout");
    let root = checkout_root.join("app");
    write_project(&root);
    let tools = tempfile::tempdir().expect("sidecar dir");
    let log = tools.path().join("scope-roots.log");
    let sidecar = logging_sidecar(tools.path(), &log);

    let mut child = Command::new(env!("CARGO_BIN_EXE_fallow-lsp"))
        .current_dir(&root)
        .env("FALLOW_TYPE_AWARE_BIN", &sidecar)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start fallow-lsp");
    let messages = spawn_reader(&mut child);
    let mut stdin = child.stdin.take().expect("server stdin");
    send(
        &mut stdin,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": format!("file://{}", root.display()),
                "capabilities": {},
                "initializationOptions": {
                    "typeAware": { "enabled": true, "projects": [], "require": "best-effort" }
                }
            }
        }),
    );
    let initialized = std::iter::from_fn(|| messages.recv_timeout(MESSAGE_TIMEOUT).ok())
        .any(|message| message["id"] == 1);
    assert!(initialized, "server must answer initialize");
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
    );
    let lib_uri = format!("file://{}/src/lib.ts", root.display());
    send(
        &mut stdin,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": lib_uri,
                    "languageId": "typescript",
                    "version": 1,
                    "text": fs::read_to_string(root.join("src/lib.ts")).unwrap()
                }
            }
        }),
    );
    wait_for_analysis(&mut stdin, &messages);

    let git = Command::new("git")
        .args(["init", "--quiet"])
        .arg(&checkout_root)
        .status()
        .expect("run git init");
    assert!(git.success());
    write(
        &root,
        "src/lib.ts",
        "export const used = 1;\nexport const unused = 3;\n",
    );
    send(
        &mut stdin,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": "workspace/didChangeWatchedFiles",
            "params": {
                "changes": [{ "uri": lib_uri, "type": 2 }]
            }
        }),
    );
    wait_for_analysis(&mut stdin, &messages);

    let _ = child.kill();
    let _ = child.wait();
    let scope_roots: Vec<PathBuf> = fs::read_to_string(&log)
        .expect("the sidecar ran")
        .lines()
        .map(PathBuf::from)
        .collect();
    assert_eq!(scope_roots, [root, checkout_root]);
}
