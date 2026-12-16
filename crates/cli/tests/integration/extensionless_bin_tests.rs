//! A package `bin` script without a file extension is parsed as JavaScript
//! (issue #6475).
//!
//! Without the script in the module graph, each module that it imports is
//! reported as an unused file.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_analysis, parse_json, run_fallow_in_root};
use std::path::Path;
use tempfile::TempDir;

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    std::fs::write(path, contents).expect("write file");
}

#[test]
fn extensionless_node_bin_scripts_reach_their_imports() {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{
            "name": "cli-app",
            "private": true,
            "workspaces": ["packages/*"],
            "bin": { "app": "./bin/app", "shell": "./bin/shell" }
        }"#,
    );
    write(
        root,
        "bin/app",
        "#!/usr/bin/env node\nrequire(\"./main.js\");\n",
    );
    write(root, "bin/main.js", "console.log(\"hi\");\n");
    write(
        root,
        "bin/shell",
        "#!/bin/sh\nexec node \"$(dirname \"$0\")/shell-impl.js\"\n",
    );
    write(root, "bin/shell-impl.js", "console.log(\"shell\");\n");
    write(
        root,
        "packages/tool/package.json",
        r#"{ "name": "tool", "type": "module", "bin": "bin/tool" }"#,
    );
    write(
        root,
        "packages/tool/bin/tool",
        "#!/usr/bin/env -S node --no-warnings\nimport { run } from \"../src/run.js\";\nrun();\n",
    );
    write(
        root,
        "packages/tool/src/run.js",
        "export function run() {}\nexport const unused = 1;\n",
    );

    let listed = run_fallow_in_root(
        "project info",
        root,
        &["--files", "--format", "json", "--quiet"],
    );
    let listed = parse_json(&listed);
    let files: Vec<&str> = listed["files"]
        .as_array()
        .expect("files array")
        .iter()
        .map(|file| file.as_str().expect("file path"))
        .collect();
    assert!(files.contains(&"bin/app"), "files: {files:?}");
    assert!(
        files.contains(&"packages/tool/bin/tool"),
        "files: {files:?}"
    );
    // A shell script is not JavaScript, so discovery leaves it out.
    assert!(!files.contains(&"bin/shell"), "files: {files:?}");

    let output = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    let json = parse_analysis(&output);
    let unused_files: Vec<&str> = json["unused_files"]
        .as_array()
        .expect("unused_files array")
        .iter()
        .map(|file| file["path"].as_str().expect("path"))
        .collect();
    // Nothing parses the shell script, so its sibling stays unused.
    assert_eq!(unused_files, ["bin/shell-impl.js"]);
    let unused_exports: Vec<&str> = json["unused_exports"]
        .as_array()
        .expect("unused_exports array")
        .iter()
        .map(|export| export["export_name"].as_str().expect("export_name"))
        .collect();
    assert_eq!(unused_exports, ["unused"]);
}
