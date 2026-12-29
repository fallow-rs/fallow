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

fn assert_excluded(doc: &Value, name: &str, importer: &str) {
    let entry = doc["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["name"] == name)
        .unwrap_or_else(|| panic!("{doc}"));
    assert_eq!(entry["skip_reason"], "excluded_importer", "{doc}");
    assert_eq!(entry["skipped"], true);
    assert!(entry.get("applied").is_none());
    assert!(
        entry["help"].as_str().unwrap().contains(importer),
        "{entry}"
    );
}

#[test]
fn fix_withholds_export_imported_by_gitignored_file() {
    for rule in [
        ".gitignore",
        ".ignore",
        ".git/info/exclude",
        "ignorePatterns",
        "dist",
    ] {
        let dir = project();
        let root = dir.path();
        crate::common::git(root, &["init", "-q"]);
        let folder = if rule == "dist" { "dist" } else { "generated" };
        match rule {
            "dist" => {}
            "ignorePatterns" => fs::write(
                root.join(".fallowrc.json"),
                r#"{"ignorePatterns":["generated/**"]}"#,
            )
            .unwrap(),
            _ => fs::write(root.join(rule), "generated/\n").unwrap(),
        }
        let importer = format!("{folder}/client.js");
        fs::create_dir(root.join(folder)).unwrap();
        fs::write(
            root.join(&importer),
            "import { spare as value } from '../lib.js'; console.log(value);\n",
        )
        .unwrap();
        fs::write(
            root.join("index.js"),
            format!("{ENTRY}import './{importer}';\n"),
        )
        .unwrap();
        let doc = preview(root);
        assert_excluded(&doc, "spare", &importer);
        assert_eq!(doc["skipped_excluded_importers"], 1, "{rule}: {doc}");
        assert_eq!(doc["skipped"], 0);
        let result = apply(root, &[]);
        assert_eq!(result.code, 0, "{rule}: {}", result.stdout);
        assert_eq!(
            fs::read_to_string(root.join("lib.js")).unwrap(),
            LIB,
            "{rule}"
        );
    }
}

#[test]
fn fix_removes_export_when_excluded_file_imports_another_module() {
    let dir = project();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(root.join("dist/lib.js"), "export const spare = 2;\n").unwrap();
    fs::write(
        root.join("dist/app.js"),
        "import { spare } from './lib.js'; console.log(spare);\n",
    )
    .unwrap();
    let doc = preview(root);
    assert!(
        doc["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|fix| { fix["name"] == "spare" && fix.get("skipped").is_none() }),
        "{doc}"
    );
    let result = apply(root, &[]);
    assert_eq!(result.code, 0, "{}", result.stdout);
    assert!(
        !fs::read_to_string(root.join("lib.js"))
            .unwrap()
            .contains("export const spare")
    );
}

#[test]
fn fix_rechecks_excluded_importers_before_apply() {
    let dir = project();
    let root = dir.path();
    let doc = preview(root);
    assert_eq!(doc["plan"]["files"][0]["path"], "lib.js");
    fs::create_dir(root.join("dist")).unwrap();
    fs::write(
        root.join("dist/client.js"),
        "export { spare } from '../lib.js';\n",
    )
    .unwrap();
    reject(root, &[]);
    assert_excluded(&preview(root), "spare", "dist/client.js");
}

#[test]
fn fix_withholds_export_imported_by_sibling_package() {
    for specifier in ["../../a/src/internal.js", "@m/a/src/internal.js"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let member = root.join("packages/a");
        fs::create_dir_all(member.join("src")).unwrap();
        fs::create_dir_all(root.join("packages/b/src")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"private":true,"workspaces":["packages/*"]}"#,
        )
        .unwrap();
        fs::write(
            member.join("package.json"),
            r#"{"name":"@m/a","type":"module","main":"src/index.js"}"#,
        )
        .unwrap();
        fs::write(
            member.join("src/index.js"),
            "import './internal.js'; export const api = 1;\n",
        )
        .unwrap();
        let source = "export const helper = 2;\nconsole.log(1);\n";
        fs::write(member.join("src/internal.js"), source).unwrap();
        fs::write(
            root.join("packages/b/src/index.js"),
            format!("import {{ helper }} from '{specifier}'; console.log(helper);\n"),
        )
        .unwrap();

        let doc = preview(&member);
        assert_excluded(&doc, "helper", "packages/b/src/index.js");
        assert_eq!(doc["plan"]["files"], json!([]), "{doc}");
        assert_eq!(apply(&member, &[]).code, 0);
        assert_eq!(
            fs::read_to_string(member.join("src/internal.js")).unwrap(),
            source
        );
        let report = parse_json(&run_fallow_in_root(
            "dead-code",
            &member,
            &["--format", "json", "--quiet"],
        ));
        assert!(
            report["workspace_diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["kind"] == "root-inside-workspace"),
            "{report}"
        );
    }
}

#[test]
fn fix_withholds_all_exports_above_the_scan_limit() {
    let dir = project();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    for file in ["a.js", "b.js"] {
        fs::write(root.join("dist").join(file), "console.log(1);\n").unwrap();
    }
    fs::write(root.join("colors.ts"), "export enum Color { Red, Blue }\n").unwrap();
    fs::write(
        root.join("index.js"),
        format!("{ENTRY}import {{ Color }} from './colors'; console.log(Color.Red);\n"),
    )
    .unwrap();
    let output = crate::common::run_fallow_raw_in_dir_with_env(
        root,
        &["fix", "--dry-run", "--format", "json", "--quiet"],
        &[("FALLOW_TEST_EXCLUDED_IMPORTER_LIMIT", "1")],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let doc = parse_json(&output);
    assert!(
        doc["fixes"].as_array().unwrap().iter().any(|fix| {
            fix["path"] == "lib.js" && fix["skip_reason"] == "low_confidence_incomplete_analysis"
        }),
        "{doc}"
    );
    assert_eq!(doc["skipped_low_confidence_exports"], 1);
    assert_eq!(doc["skipped_low_confidence_members"], 1);
    assert!(
        doc["fixes"].as_array().unwrap().iter().any(|fix| {
            fix["name"] == "Blue"
                && fix["skip_reason"] == "low_confidence_incomplete_analysis"
                && fix["help"].as_str().unwrap().contains("dist/b.js")
        }),
        "{doc}"
    );
    assert_eq!(doc["plan"]["files"].as_array().unwrap().len(), 1);
    assert_eq!(doc["plan"]["files"][0]["path"], "package.json");
}

#[test]
fn fix_distinguishes_named_and_whole_module_imports() {
    for (statement, whole) in [
        ("import { spare } from '../lib';", false),
        ("import * as lib from '../lib.js';", true),
        ("const { spare } = await import('../lib.js');", true),
        ("const { spare } = require('../lib.js');", true),
        ("const files = import.meta.glob('../lib.*');", true),
    ] {
        let dir = project();
        let root = dir.path();
        fs::write(
            root.join("lib.js"),
            format!("{LIB}export const other = 3;\n"),
        )
        .unwrap();
        fs::create_dir(root.join("dist")).unwrap();
        fs::write(root.join("dist/client.js"), statement).unwrap();
        let doc = preview(root);
        assert_excluded(&doc, "spare", "dist/client.js");
        if whole {
            assert_excluded(&doc, "other", "dist/client.js");
        } else {
            assert!(
                doc["fixes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|fix| { fix["name"] == "other" && fix.get("skipped").is_none() }),
                "{doc}"
            );
        }
        let result = apply(root, &[]);
        assert_eq!(result.code, 0, "{}", result.stdout);
        let source = fs::read_to_string(root.join("lib.js")).unwrap();
        assert!(
            source.contains("export const spare"),
            "{statement}: {source}"
        );
        assert_eq!(
            source.contains("export const other"),
            whole,
            "{statement}: {source}"
        );
    }
}

#[test]
fn fix_withholds_enum_members_when_only_an_excluded_file_reads_them() {
    for (entry, forwards) in [
        ("colors", ""),
        ("barrel", "export { Color } from './colors';\n"),
        ("barrel", "export * from './colors';\n"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("dist")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name":"colors","main":"index.ts"}"#,
        )
        .unwrap();
        fs::write(
            root.join("index.ts"),
            format!("import {{ Color }} from './{entry}'; console.log(Color.Red);\n"),
        )
        .unwrap();
        if entry == "barrel" {
            fs::write(root.join("barrel.ts"), forwards).unwrap();
        }
        let source = "export enum Color { Red, Blue }\n";
        fs::write(root.join("colors.ts"), source).unwrap();
        fs::write(
            root.join("dist/client.js"),
            format!("import {{ Color }} from '../{entry}.js'; console.log(Color.Blue);\n"),
        )
        .unwrap();
        let doc = preview(root);
        assert_excluded(&doc, "Blue", "dist/client.js");
        assert_eq!(doc["plan"]["files"], json!([]));
        assert_eq!(apply(root, &[]).code, 0);
        assert_eq!(fs::read_to_string(root.join("colors.ts")).unwrap(), source);
    }
}

#[test]
fn fix_withholds_imports_through_package_and_typescript_aliases() {
    for specifier in ["#util", "@utils"] {
        let dir = project();
        let root = dir.path();
        fs::write(
            root.join("package.json"),
            r##"{"name":"app","main":"index.js","imports":{"#util":"./lib.js"}}"##,
        )
        .unwrap();
        fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"paths":{"@utils":["./lib.js"]}}}"#,
        )
        .unwrap();
        fs::create_dir(root.join("dist")).unwrap();
        fs::write(
            root.join("dist/client.js"),
            format!("import {{ spare }} from '{specifier}'; console.log(spare);\n"),
        )
        .unwrap();
        assert_excluded(&preview(root), "spare", "dist/client.js");
    }
}

#[test]
fn fix_checks_the_bytes_before_it_requires_utf8() {
    let dir = project();
    let root = dir.path();
    fs::create_dir(root.join("dist")).unwrap();
    let path = root.join("dist/legacy.js");
    fs::write(&path, b"// caf\xe9\n").unwrap();
    let doc = preview(root);
    assert_eq!(doc["plan"]["files"][0]["path"], "lib.js", "{doc}");
    fs::write(path, b"// caf\xe9\nimport {spare} from '../lib.js';").unwrap();
    let doc = preview(root);
    let entry = doc["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["name"] == "spare")
        .unwrap();
    assert_eq!(entry["skip_reason"], "low_confidence_incomplete_analysis");
    assert!(entry["help"].as_str().unwrap().contains("dist/legacy.js"));
}

#[test]
fn fix_withholds_member_access_through_an_alias_or_a_production_test() {
    for (client, flags) in [
        ("dist/client.js", &[][..]),
        ("colors.test.ts", &["--production"][..]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("dist")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name":"colors","main":"index.ts"}"#,
        )
        .unwrap();
        fs::write(
            root.join("index.ts"),
            "import { Color } from './colors'; console.log(Color.Red);\n",
        )
        .unwrap();
        fs::write(
            root.join("colors.ts"),
            "export enum Color { Red, Blue }\nexport {Color as Palette};\n",
        )
        .unwrap();
        let specifier = if flags.is_empty() {
            "../colors.js"
        } else {
            "./colors.js"
        };
        let source =
            format!("import {{ Palette }} from '{specifier}'; console.log(Palette.Blue);\n");
        fs::write(root.join(client), source).unwrap();
        let mut args = vec!["--dry-run", "--format", "json", "--quiet"];
        args.extend_from_slice(flags);
        let doc = parse_json(&run_fallow_in_root("fix", root, &args));
        if flags.is_empty() {
            assert_excluded(&doc, "Blue", client);
            continue;
        }
        let entries: Vec<&Value> = doc["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|fix| fix["name"] == "Blue")
            .collect();
        for entry in &entries {
            assert_eq!(entry["skip_reason"], "test_importers", "{doc}");
            assert_eq!(entry["skipped"], true, "{doc}");
            assert_eq!(entry["applied"], false, "{doc}");
            assert!(entry["help"].as_str().unwrap().contains("reads this enum"));
        }
        assert_eq!(entries.len(), 1, "{doc}");
        // The count includes the export `Palette`, which the test imports.
        assert_eq!(doc["skipped_test_importers"], 2, "{doc}");
        assert_eq!(doc["plan"]["files"], serde_json::json!([]), "{doc}");
        let report = run_fallow_in_root(
            "dead-code",
            root,
            &["--production", "--format", "json", "--quiet"],
        );
        let report = crate::common::parse_analysis(&report);
        let blue = report["unused_enum_members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding["member_name"] == "Blue")
            .unwrap();
        assert_eq!(
            blue["test_importers"],
            serde_json::json!({ "files": [client], "remaining": 0 })
        );
    }
}
