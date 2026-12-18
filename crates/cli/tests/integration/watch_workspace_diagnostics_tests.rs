//! `fallow watch --format json` frames carry the `workspace_diagnostics[]`
//! entries of a one-shot `fallow dead-code` run on the same project.
//!
//! Issue #6254: without them, a consumer of the watch stream cannot see why
//! the results of a frame are degraded, for example `node-modules-missing`.

use std::io::Read;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use crate::common::{copy_fixture, fallow_command, parse_json, run_fallow_raw};

/// How long the test waits for the first watch frame.
const FRAME_TIMEOUT: Duration = Duration::from_secs(120);

/// Read stdout of `fallow watch` until it holds one complete JSON value.
fn first_watch_frame(root: &std::path::Path) -> serde_json::Value {
    let mut command = fallow_command();
    command
        .args(["--root", root.to_str().expect("utf8 path")])
        .args(["watch", "--format", "json", "--quiet", "--no-cache"]);
    read_frame(command).0
}

pub fn read_frame(mut command: std::process::Command) -> (serde_json::Value, String) {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start fallow watch");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).expect("watch stderr");
        text
    });
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 8192];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            let mut values =
                serde_json::Deserializer::from_slice(&buffer).into_iter::<serde_json::Value>();
            if let Some(Ok(value)) = values.next() {
                let _ = tx.send(value);
                return;
            }
        }
    });
    let frame = rx.recv_timeout(FRAME_TIMEOUT);
    let _ = child.kill();
    let _ = child.wait();
    (
        frame.expect("fallow watch prints a JSON frame"),
        errors.join().expect("read watch stderr"),
    )
}

fn diagnostics(json: &serde_json::Value) -> &[serde_json::Value] {
    json["workspace_diagnostics"]
        .as_array()
        .expect("the envelope carries workspace_diagnostics[]")
}

fn has_kind(diagnostics: &[serde_json::Value], kind: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic["kind"] == kind)
}

#[test]
fn watch_json_frame_carries_the_workspace_diagnostics_of_dead_code() {
    let project = copy_fixture("basic-project");
    // `**/dist/**` is a default ignore pattern, so the run adds a
    // config-pattern note next to the discovery diagnostics.
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"ignorePatterns":["**/dist/**"]}"#,
    )
    .expect("write config");
    let root = project.path().to_str().expect("utf8 path");

    let one_shot = parse_json(&run_fallow_raw(&[
        "--root",
        root,
        "dead-code",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]));
    let expected = diagnostics(&one_shot);
    assert!(
        has_kind(expected, "node-modules-missing")
            && has_kind(expected, "ignore-patterns-entry-redundant"),
        "dead-code reports the missing node_modules and the redundant pattern: {expected:?}"
    );

    let frame = first_watch_frame(project.path());
    assert_eq!(
        diagnostics(&frame),
        expected,
        "the watch frame carries the same diagnostics as dead-code"
    );
}
