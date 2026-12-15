//! `run_audit` reports the facts about a cleared complexity finding, as
//! `fallow audit` does. The MCP server and the Node bindings use this route.

use std::path::Path;

use fallow_config::AuditGate;

use super::audit::run_fixture_audit;
use crate::programmatic::AnalysisOptions;
use crate::programmatic::AuditOptions;

use crate::git_fixture::fixture_git as git;

/// Cognitive 25: two nested loops below a loop.
const BASE: &str = "export function parse(items, out) {
  for (const item of items) {
    if (item.a) {
      for (const part of item.parts) {
        if (part.x) {
          if (part.y) { out.push(part); } else { out.push(null); }
        }
      }
    }
    if (item.b) {
      for (const part of item.parts) {
        if (part.z) { out.push(part.z); }
      }
    }
  }
  return out;
}
";

/// Each inner loop is a helper, called at the old depth.
const SPLIT: &str = "export function parse(items, out) {
  for (const item of items) {
    if (item.a) { readA(item, out); }
    if (item.b) { readB(item, out); }
  }
  return out;
}
function readA(item, out) {
  for (const part of item.parts) {
    if (part.x) {
      if (part.y) { out.push(part); } else { out.push(null); }
    }
  }
}
function readB(item, out) {
  for (const part of item.parts) {
    if (part.z) { out.push(part.z); }
  }
}
";

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    std::fs::write(path, contents).expect("write file");
}

/// The audit JSON of the split, with every analysis or with health alone.
/// The two selections take different paths through the typed route.
fn audit_json(health_only: bool) -> serde_json::Value {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write(
        root,
        "package.json",
        r#"{"name":"cleared","type":"module","main":"src/index.js"}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999}}"#,
    );
    write(root, "src/index.js", BASE);
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "base",
        ],
    );
    write(root, "src/index.js", SPLIT);

    let output = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::NewOnly),
        dead_code: Some(!health_only),
        health: Some(true),
        duplication: Some(!health_only),
        ..AuditOptions::default()
    })
    .expect("audit output");

    crate::programmatic::serialize_audit_programmatic_json(output).expect("audit json")
}

fn assert_cleared_facts(json: &serde_json::Value) {
    let function = &json["cleared_complexity"]["functions"][0];
    assert_eq!(function["name"], "parse", "{json:#}");
    assert_eq!(function["path"], "src/index.js");
    assert_eq!(function["expanded_cognitive"]["previous"], 25);
    assert_eq!(function["expanded_cognitive"]["current"], 25);
    assert_eq!(function["flat_total"], true);
    assert_eq!(function["new_helpers"][0]["name"], "readA");
    assert_eq!(json["cleared_complexity"]["flat_total_percent"], 90);
}

#[test]
fn run_audit_reports_the_cleared_complexity_facts_on_the_typed_route() {
    assert_cleared_facts(&audit_json(false));
}

#[test]
fn run_audit_reports_the_cleared_complexity_facts_with_health_alone() {
    assert_cleared_facts(&audit_json(true));
}
