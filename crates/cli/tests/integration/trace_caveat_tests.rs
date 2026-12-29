use std::{fs, io, path::Path};

use crate::common::{copy_fixture, parse_json, run_fallow_in_root};
use serde_json::{Value, json};

const CONSUMER: &str = "src/consumer.ts";
const VALID: &str =
    "import { price } from './a'; import pad from 'left-pad'; console.log(pad(String(price), 5));";
const EXPORT: &[&str] = &["dead-code", "--trace", "src/a.ts:price"];
const DEPENDENCY: &[&str] = &["dead-code", "--trace-dependency", "left-pad"];
const FILE: &[&str] = &["dead-code", "--trace-file", "src/a.ts"];
const CLOSURE: &[&str] = &["dead-code", "--impact-closure", "src/a.ts"];
const CHAIN: &[&str] = &["trace", "src/a.ts:price"];
const PATH: &[&str] = &["trace", "--path", CONSUMER, "src/a.ts"];
const MEMBER: &[&str] = &["dead-code", "--trace", "src/a.ts:total"];
const INSPECT: &[&str] = &["inspect", "--symbol", "src/a.ts:price", "--symbol-chain"];

fn project() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("src"))?;
    fs::write(
        root.join("package.json"),
        r#"{"name":"shop","private":true,"type":"module","dependencies":{"left-pad":"1.3.0"}}"#,
    )?;
    fs::write(root.join(".fallowrc.json"), r#"{"entry":["src/index.ts"]}"#)?;
    fs::write(
        root.join("src/index.ts"),
        "import './consumer'; import { other } from './a'; console.log(other);",
    )?;
    fs::write(
        root.join("src/a.ts"),
        "export const price = 1; export const other = 2; export class Cart { total() { return price; } }",
    )?;
    fs::write(root.join(CONSUMER), format!("{VALID}\nconst broken = ;"))?;
    Ok(dir)
}

fn trace(root: &Path, args: &[&str]) -> Value {
    let mut flags = args[1..].to_vec();
    flags.extend(["--format", "json", "--quiet", "--no-cache"]);
    let output = run_fallow_in_root(args[0], root, &flags);
    assert_eq!(output.code, 0, "{args:?} {}", output.stderr);
    parse_json(&output)
}

fn incomplete(answer: &Value, path: &str) {
    assert!(
        answer["reachability_caveats"]
            .as_array()
            .is_some_and(|tokens| tokens.contains(&json!("incomplete-import-graph"))),
        "{answer}"
    );
    assert_eq!(answer["unread_sources"], json!([path]), "{answer}");
}

fn complete(answer: &Value) {
    assert!(answer.get("reachability_caveats").is_none(), "{answer}");
    assert!(answer.get("unread_sources").is_none(), "{answer}");
}

#[test]
fn broken_imports_qualify_traces_until_the_consumer_parses() -> io::Result<()> {
    let dir = project()?;
    let root = dir.path();
    let commands = [EXPORT, DEPENDENCY, FILE, CLOSURE, PATH, MEMBER, CHAIN];
    for args in commands {
        let answer = trace(root, args);
        incomplete(&answer, CONSUMER);
        let reason = answer["reason"].as_str().unwrap_or_default();
        if args == EXPORT {
            assert_eq!(answer["is_used"], false);
            assert!(!reason.contains("export is unused"));
            assert!(reason.contains(CONSUMER));
        } else if args == PATH {
            assert_eq!(answer["reachable"], false);
            assert!(reason.contains("did not fully read"));
        } else if args == MEMBER {
            assert!(reason.contains(CONSUMER));
            assert!(
                !reason.contains("are dead") && !reason.contains("is reported as an unused export")
            );
        }
    }
    let source = trace(root, &["dead-code", "--trace-file", CONSUMER]);
    assert_eq!(
        source["reachability_caveats"],
        json!(["incomplete-file-analysis", "incomplete-import-graph"])
    );
    let inspected = trace(root, INSPECT);
    for section in [
        "trace_export",
        "trace_file",
        "impact_closure",
        "symbol_chain",
    ] {
        incomplete(&inspected["evidence"][section]["data"], CONSUMER);
    }
    assert!(
        inspected["identity"]["reason"]
            .as_str()
            .is_some_and(|s| s.contains(CONSUMER))
    );
    fs::write(root.join(CONSUMER), VALID)?;
    for args in commands {
        let answer = trace(root, args);
        complete(&answer);
        if args == EXPORT || args == DEPENDENCY {
            assert_eq!(answer["is_used"], true);
        } else if args == PATH {
            assert_eq!(answer["reachable"], true);
        }
    }
    Ok(())
}

#[test]
fn skipped_directory_can_hide_export_and_package_uses() -> io::Result<()> {
    let dir = project()?;
    let root = dir.path();
    fs::create_dir(root.join(".scripts"))?;
    fs::rename(root.join(CONSUMER), root.join(".scripts/consumer.ts"))?;
    fs::write(
        root.join("src/index.ts"),
        "import { other } from './a'; console.log(other);",
    )?;
    for args in [EXPORT, DEPENDENCY] {
        incomplete(&trace(root, args), ".scripts");
    }
    Ok(())
}

#[test]
fn an_unreachable_parse_error_can_hide_edges_but_cannot_make_an_export_live() -> io::Result<()> {
    let dir = project()?;
    let root = dir.path();
    fs::write(root.join("src/index.ts"), "export const start = 1;")?;
    fs::rename(root.join(CONSUMER), root.join("src/middle.ts"))?;
    fs::write(root.join("src/origin.ts"), "import './middle';")?;
    for args in [
        FILE,
        CLOSURE,
        CHAIN,
        &["trace", "--path", "src/origin.ts", "src/a.ts"],
    ] {
        incomplete(&trace(root, args), "src/middle.ts");
    }
    complete(&trace(root, EXPORT));
    Ok(())
}

#[test]
fn inspect_qualifies_findings_and_warns_once_for_a_used_export() -> io::Result<()> {
    let dir = project()?;
    let output = run_fallow_in_root(
        "inspect",
        dir.path(),
        &["--symbol", "src/a.ts:price", "--format", "compact"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert!(
        !output.stdout.contains("is never imported"),
        "{}",
        output.stdout
    );
    assert!(
        output.stdout.contains("incomplete import graph"),
        "{}",
        output.stdout
    );
    let used = trace(dir.path(), &["dead-code", "--trace", "src/a.ts:other"]);
    assert_eq!(used["is_used"], true);
    complete(&used);
    let human = run_fallow_in_root(
        "inspect",
        dir.path(),
        &["--symbol", "src/a.ts:other", "--format", "human"],
    );
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert_eq!(
        human.stdout.matches("Caveat:").count(),
        1,
        "{}",
        human.stdout
    );
    assert!(
        human
            .stdout
            .contains("Caveat: incomplete import graph. Not fully read: src/consumer.ts"),
        "{}",
        human.stdout
    );
    Ok(())
}

#[test]
fn a_used_package_keeps_the_caveat_of_an_unused_declaration() -> io::Result<()> {
    let dir = copy_fixture("optional-peer-in-workspace-install");
    let file = "packages/b/index.js";
    fs::write(dir.path().join(file), "const broken = ;")?;
    let args = ["dead-code", "--trace-dependency", "opt-peer"];
    let result = trace(dir.path(), &args);
    assert_eq!(result["is_used"], true);
    assert_eq!(result["unused_in"], json!(["packages/b/package.json"]));
    incomplete(&result, file);
    let human = run_fallow_in_root(args[0], dir.path(), &args[1..]);
    assert!(human.stderr.contains("USED opt-peer") && !human.stderr.contains("UNUSED"));
    assert!(human.stderr.contains("Caveat: incomplete import graph"));

    fs::write(
        dir.path().join(file),
        "import 'missing-host'; export const b = 2;",
    )?;
    fs::write(
        dir.path().join("packages/b/package.json"),
        r#"{"name":"b","main":"index.js","dependencies":{"opt-peer":"1.0.0","missing-host":"1.0.0"}}"#,
    )?;
    let peer = trace(dir.path(), &args);
    assert_eq!(peer["is_used"], true);
    assert_eq!(
        peer["reachability_caveats"],
        json!(["incomplete-peer-dependencies"])
    );
    assert!(peer.get("unread_sources").is_none());
    let human = run_fallow_in_root(args[0], dir.path(), &args[1..]);
    assert!(
        human
            .stderr
            .contains("Caveat: incomplete peer dependencies")
    );
    assert!(!human.stderr.contains("Not fully read"));
    Ok(())
}
