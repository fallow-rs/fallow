//! Approval checks use separate CLI processes for preview and apply.

use std::fs;
use std::path::Path;

use crate::common::{CommandOutput, parse_json, run_fallow_in_root};
use serde_json::{Value, json};

const PACKAGE: &str = r#"{"name":"approval","main":"index.js","dependencies":{"unused-pkg":"1"}}"#;
const ENTRY: &str = "import { used } from './lib.js';\nconsole.log(used);\n";
const LIB: &str = "export const used = 1;\nexport const spare = 2;\n";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("package.json"), PACKAGE).unwrap();
    fs::write(root.join("index.js"), ENTRY).unwrap();
    fs::write(root.join("lib.js"), LIB).unwrap();
    dir
}

fn preview(root: &Path) -> Value {
    let output = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    let doc = parse_json(&output);
    fs::write(root.join("plan.json"), output.stdout).unwrap();
    doc
}

fn apply(root: &Path, flags: &[&str]) -> CommandOutput {
    let path = root.join("plan.json");
    let mut args = vec![
        "--plan",
        path.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ];
    args.extend_from_slice(flags);
    run_fallow_in_root("fix", root, &args)
}

fn reject(root: &Path, flags: &[&str]) -> Value {
    let snapshot = || {
        ["package.json", "lib.js", "index.js", ".fallowrc.json"]
            .map(|file| fs::read(root.join(file)).ok())
    };
    let before = snapshot();
    let output = apply(root, flags);
    assert_eq!(output.code, 2, "{} {}", output.stdout, output.stderr);
    assert_eq!(before, snapshot());
    let error = parse_json(&output);
    assert_eq!(error["exit_code"], 2);
    assert!(
        error["message"].as_str().unwrap().contains("--dry-run"),
        "{error}"
    );
    error
}

#[test]
fn fix_plan_applies_exact_preview_and_rechecks_ids() {
    let dir = project();
    let root = dir.path();
    let doc = preview(root);
    assert_eq!(doc, preview(root));
    let plan = &doc["plan"];
    assert_eq!(plan["files"].as_array().unwrap().len(), 2, "{doc}");
    assert_eq!(plan["files"][0]["path"], "lib.js");
    assert_eq!(plan["files"][1]["path"], "package.json");
    let ids = plan["finding_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2, "{doc}");
    assert!(
        ids.iter()
            .all(|id| id.as_str().unwrap().starts_with("dc1:"))
    );
    assert_eq!(fs::read_to_string(root.join("lib.js")).unwrap(), LIB);
    let result = apply(root, &[]);
    assert_eq!(result.code, 0, "{} {}", result.stdout, result.stderr);
    assert!(!result.stderr.contains("unattended"));
    let report = parse_json(&result);
    assert_eq!(report["total_fixed"], 2);
    assert_eq!(report["recheck"]["absent"], plan["finding_ids"]);
    assert_eq!(report["recheck"]["hidden"], json!([]));
    assert!(
        !fs::read_to_string(root.join("lib.js"))
            .unwrap()
            .contains("export const spare")
    );
    assert!(
        !fs::read_to_string(root.join("package.json"))
            .unwrap()
            .contains("unused-pkg")
    );
    reject(root, &[]);
    let empty = preview(root);
    assert_eq!(empty["plan"]["files"], json!([]));
    assert_eq!(apply(root, &[]).code, 0);
}

fn with_byte_order_mark(text: &str, encoding: &str) -> Vec<u8> {
    let text = format!("\u{feff}{text}");
    let units = text.encode_utf16();
    match encoding {
        "UTF-16LE" => units.flat_map(u16::to_le_bytes).collect(),
        "UTF-16BE" => units.flat_map(u16::to_be_bytes).collect(),
        _ => text.into_bytes(),
    }
}

/// Windows PowerShell 5.1 writes the output of `>` as UTF-16 with a byte order
/// mark, and other editors add one to UTF-8 (issue #7399).
#[test]
fn fix_plan_accepts_a_byte_order_mark() {
    for encoding in ["UTF-8", "UTF-16LE", "UTF-16BE"] {
        let dir = project();
        let root = dir.path();
        // A character outside the basic plane is two units in UTF-16.
        fs::write(root.join("\u{1F600}.js"), "export const extra = 1;\n").unwrap();
        let entry = format!("import './\u{1F600}.js';\n{ENTRY}");
        fs::write(root.join("index.js"), entry).unwrap();
        preview(root);
        let path = root.join("plan.json");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains('\u{1F600}'), "{text}");
        fs::write(&path, with_byte_order_mark(&text, encoding)).unwrap();
        let result = apply(root, &[]);
        assert_eq!(result.code, 0, "{encoding}: {}", result.stdout);
        assert_eq!(parse_json(&result)["total_fixed"], 3);
    }
}

#[test]
fn fix_plan_refuses_a_truncated_utf16_file() {
    let dir = project();
    let root = dir.path();
    preview(root);
    let path = root.join("plan.json");
    let text = fs::read_to_string(&path).unwrap();
    let mut bytes = with_byte_order_mark(&text, "UTF-16LE");
    bytes.pop();
    fs::write(&path, bytes).unwrap();
    let error = reject(root, &[]);
    assert!(
        error["message"].as_str().unwrap().contains("UTF-16"),
        "{error}"
    );
}

#[test]
fn fix_plan_refuses_a_byte_change_with_the_same_findings_before_any_write() {
    let dir = project();
    let root = dir.path();
    preview(root);
    fs::write(root.join("lib.js"), format!("{LIB}// updated\n")).unwrap();
    let error = reject(root, &["--yes"]);
    assert!(
        error["message"].as_str().unwrap().contains("file content"),
        "{error}"
    );
}

#[test]
fn fix_plan_rejects_policy_drift_even_when_the_edits_match() {
    let dir = project();
    let root = dir.path();
    fs::write(root.join(".fallowrc.json"), r#"{"extends":"./base.json"}"#).unwrap();
    fs::write(root.join("base.json"), "{}").unwrap();
    preview(root);
    reject(root, &["--no-create-config"]);
    reject(root, &["--show-cascade"]);
    fs::write(
        root.join("base.json"),
        r#"{"fix":{"catalog":{"deletePrecedingComments":"never"}}}"#,
    )
    .unwrap();
    reject(root, &[]);
}

#[test]
fn fix_plan_rejects_finding_drift_outside_the_edit_targets() {
    let dir = project();
    let root = dir.path();
    preview(root);
    fs::write(
        root.join("index.js"),
        "import {used, spare} from './lib.js';\nconsole.log(used, spare);\n",
    )
    .unwrap();
    let error = reject(root, &[]);
    assert!(
        error["message"].as_str().unwrap().contains("finding set"),
        "{error}"
    );
    fs::write(root.join("index.js"), ENTRY).unwrap();
    fs::write(root.join("extra.js"), "export const extra = 1;\n").unwrap();
    reject(root, &[]);
}

#[test]
fn fix_plan_rejects_invalid_or_modified_approvals() {
    let dir = project();
    let root = dir.path();
    let doc = preview(root);
    for pointer in [
        "/plan/version",
        "/plan/finding_ids/0",
        "/plan/files/0/path",
        "/plan/files/0/edits/0/text",
        "/fixes",
    ] {
        let mut modified = doc.clone();
        *modified.pointer_mut(pointer).unwrap() = json!("invalid");
        fs::write(root.join("plan.json"), modified.to_string()).unwrap();
        reject(root, &[]);
    }
    fs::write(root.join("plan.json"), "{").unwrap();
    reject(root, &[]);
    fs::remove_file(root.join("plan.json")).unwrap();
    reject(root, &[]);
}

#[test]
fn fix_plan_reports_hidden_duplicate_after_config_creation() {
    let dir = project();
    let root = dir.path();
    fs::write(
        root.join("index.js"),
        "export { Button } from './one';\nexport { Button as Second } from './two';\n",
    )
    .unwrap();
    for file in ["one.js", "two.js"] {
        fs::write(root.join(file), "export const Button = 1;\n").unwrap();
    }
    let doc = preview(root);
    assert_eq!(doc["plan"]["files"][0]["content_hash"], "missing", "{doc}");
    let result = apply(root, &[]);
    assert_eq!(result.code, 0, "{} {}", result.stdout, result.stderr);
    assert!(root.join(".fallowrc.json").exists());
    let report = parse_json(&result);
    assert!(
        report["recheck"]["hidden"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id.as_str().unwrap().starts_with("dc1:duplicate-export:")),
        "{report}"
    );
}

#[test]
fn unattended_fix_requires_a_plan_before_writing() {
    let dir = project();
    let root = dir.path();
    for flag in ["--yes", "--force"] {
        let result = run_fallow_in_root("fix", root, &[flag, "--format", "json", "--quiet"]);
        assert_eq!(result.code, 2, "{}", result.stderr);
        let report = parse_json(&result);
        assert_eq!(report["exit_code"], 2);
        assert!(report["help"].as_str().unwrap().contains("--plan"));
        assert_eq!(fs::read_to_string(root.join("lib.js")).unwrap(), LIB);
        assert_eq!(
            fs::read_to_string(root.join("package.json")).unwrap(),
            PACKAGE
        );
    }
}

#[test]
fn fix_plan_preserves_inputs_when_output_redirect_would_truncate_them() {
    let dir = project();
    let root = dir.path();
    preview(root);
    for path in ["lib.js", "plan.json"] {
        let target = root.join(path);
        let before = fs::read(&target).unwrap();
        let plan = root.join("plan.json");
        for approval in [&["--plan", plan.to_str().unwrap()][..], &["--yes"]] {
            let args = [
                "--format",
                "github-summary",
                "--output-file",
                target.to_str().unwrap(),
            ];
            let result = run_fallow_in_root("fix", root, &[approval, &args].concat());
            assert_eq!(result.code, 2, "{}", result.stderr);
            let expected = if approval[0] == "--plan" {
                "--output-file"
            } else {
                "fallow fix --dry-run --format json > plan.json"
            };
            assert!(result.stderr.contains(expected), "{}", result.stderr);
            assert_eq!(fs::read(&target).unwrap(), before);
        }
    }
}

#[test]
fn fix_plan_accepts_the_plan_object_alone_in_human_mode() {
    let dir = project();
    let root = dir.path();
    let doc = preview(root);
    let path = root.join("plan.json");
    fs::write(&path, doc["plan"].to_string()).unwrap();
    let result = run_fallow_in_root("fix", root, &["--plan", path.to_str().unwrap()]);
    assert_eq!(result.code, 0, "{}", result.stderr);
    assert!(result.stderr.contains("Recheck"));
    assert!(
        !fs::read_to_string(root.join("lib.js"))
            .unwrap()
            .contains("export const spare")
    );
}

#[cfg(unix)]
#[test]
fn fix_plan_rejects_a_config_link_to_an_identical_file() {
    let dir = project();
    let root = dir.path();
    fs::write(
        root.join("index.js"),
        "export { Button } from './one';\nexport { Button as Second } from './two';\n",
    )
    .unwrap();
    for file in ["one.js", "two.js"] {
        fs::write(root.join(file), "export const Button = 1;\n").unwrap();
    }
    let link = root.join(".fallowrc.json");
    for name in ["first.json", "second.json"] {
        fs::write(root.join(name), "{}").unwrap();
    }
    std::os::unix::fs::symlink("first.json", &link).unwrap();
    let doc = preview(root);
    assert_eq!(doc["plan"]["files"][0]["resolved_path"], "first.json");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("second.json", &link).unwrap();
    reject(root, &[]);
    assert_eq!(fs::read_to_string(root.join("second.json")).unwrap(), "{}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_terminal_requires_a_plan_for_yes_and_an_answer_for_interactive_fixes() {
    use rustix::pty::{OpenptFlags, ioctl_tiocgptpeer, openpt, unlockpt};
    use std::io::{IsTerminal, Write};

    let dir = project();
    let root = dir.path();
    let run = |args: &[&str], answer: &[u8]| {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let mut master = fs::File::from(openpt(flags).unwrap());
        unlockpt(&master).unwrap();
        let terminal = fs::File::from(ioctl_tiocgptpeer(&master, flags).unwrap());
        assert!(terminal.is_terminal());
        master.write_all(answer).unwrap();
        crate::common::fallow_command()
            .current_dir(root)
            .args(["fix", "--format", "json", "--quiet"])
            .args(args)
            .stdin(terminal)
            .output()
            .unwrap()
    };
    for args in [&["--yes"][..], &["--force"], &["--yes", "--dry-run"]] {
        let output = run(args, b"y\n");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["code"], "FALLOW_FIX_CONFIRMATION_REQUIRED");
        assert!(
            report["help"]
                .as_str()
                .unwrap()
                .contains("fallow fix --dry-run --format json > plan.json")
        );
    }
    let declined = run(&[], b"n\n");
    assert_eq!(declined.status.code(), Some(2));
    let prompt = String::from_utf8_lossy(&declined.stderr);
    let (preview, _) = prompt.split_once("[y/N]").expect("confirmation prompt");
    assert!(preview.contains("Would remove `unused-pkg`"), "{preview}");
    assert!(
        preview.contains("Would remove export from lib.js:2 `spare`"),
        "{preview}"
    );
    assert_eq!(fs::read_to_string(root.join("lib.js")).unwrap(), LIB);
    assert_eq!(
        fs::read_to_string(root.join("package.json")).unwrap(),
        PACKAGE
    );
    let accepted = run(&[], b"y\n");
    assert!(accepted.status.success(), "{accepted:?}");
    let report: Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(report["total_fixed"], 2);
}

#[test]
fn a_plan_on_standard_input_has_the_same_drift_checks_as_a_file() {
    let dir = project();
    let root = dir.path();
    let doc = preview(root);
    let run = |flags: &[&str]| {
        crate::common::fallow_command()
            .current_dir(root)
            .args(["fix", "--yes", "--plan", "-", "--format", "json", "--quiet"])
            .args(flags)
            .stdin(fs::File::open(root.join("plan.json")).unwrap())
            .output()
            .unwrap()
    };
    for flags in [&["--diff-stdin"][..], &["--diff-file", "-"]] {
        let rejected = run(flags);
        assert_eq!(rejected.status.code(), Some(2));
        let error: Value = serde_json::from_slice(&rejected.stdout).unwrap();
        assert!(error["message"].as_str().unwrap().contains("--plan -"));
    }
    let source = root.join("lib.js");
    fs::write(&source, format!("{LIB}// updated\n")).unwrap();
    let rejected = run(&[]);
    assert_eq!(rejected.status.code(), Some(2));
    assert_eq!(
        fs::read_to_string(root.join("package.json")).unwrap(),
        PACKAGE
    );
    fs::write(source, LIB).unwrap();
    let result = run(&[]);
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["recheck"]["absent"], doc["plan"]["finding_ids"]);
    assert_eq!(report["total_fixed"], 2);
}
