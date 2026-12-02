//! `cleared_complexity` of `fallow audit`: facts about a complexity finding
//! that the change cleared.
//!
//! The base function `parse` is over the cognitive threshold. Each head
//! version takes it under the threshold in another way. The facts must show
//! the difference, and must not change the verdict or the exit code.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};

const CONFIG: &str = r#"{"entry": ["src/*.js"], "health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999, "maxUnitSize": 999999}}"#;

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

/// Each inner loop is now a helper, called at the old depth.
const FLAT_SPLIT: &str = "export function parse(items, out) {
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

/// The loops are gone, and one helper without nesting decides per part.
const LESS_NESTING: &str = "export function parse(items) {
  return items.flatMap((item) => item.parts.map((part) => pick(item, part)));
}
function pick(item, part) {
  if (item.a && part.x) return part.y ? part : null;
  if (item.b && part.z) return part.z;
  return undefined;
}
";

/// One helper serves both branches.
const SHARED_HELPER: &str = "export function parse(items, out) {
  for (const item of items) {
    if (item.a) { read(item.parts, out); }
    if (item.b) { read(item.parts, out); }
  }
  return out;
}
function read(parts, out) {
  for (const part of parts) {
    if (part.x) { out.push(part); }
  }
}
";

/// Cognitive 21 in `parse`, and 10 more in its callback.
const CALLBACK_BASE: &str = "export function parse(items, out) {
  items.forEach((item) => {
    if (item.a) {
      for (const part of item.parts) {
        if (part.x) {
          if (part.y) { out.push(part); }
        }
      }
    }
  });
  for (const item of items) {
    if (item.b) {
      for (const part of item.parts) {
        if (part.z) {
          if (part.w) {
            if (part.v) { out.push(part); }
          }
        }
      }
    }
  }
  return out;
}
";

/// The callback and the loop are now named functions with the same code.
const CALLBACK_NAMED: &str = "export function parse(items, out) {
  items.forEach((item) => readA(item, out));
  readB(items, out);
  return out;
}
function readA(item, out) {
  if (item.a) {
    for (const part of item.parts) {
      if (part.x) {
        if (part.y) { out.push(part); }
      }
    }
  }
}
function readB(items, out) {
  for (const item of items) {
    if (item.b) {
      for (const part of item.parts) {
        if (part.z) {
          if (part.w) {
            if (part.v) { out.push(part); }
          }
        }
      }
    }
  }
}
";

/// A repository with `src/index.js` holding `base` on `main`, and a `head`
/// branch that holds `head`, committed.
fn fixture(base: &str, head: &str) -> TempDir {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "audit-cleared", "private": true}"#,
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), CONFIG).unwrap();
    fs::write(dir.join("src/index.js"), base).unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    fs::write(dir.join("src/index.js"), head).unwrap();
    commit_all(dir, "head");
    tmp
}

fn audit_args<'a>(dir: &'a Path, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--base",
        "main",
        "--no-css",
        "--skip",
        "dupes",
    ];
    args.extend_from_slice(extra);
    args
}

fn audit_json(dir: &Path, extra: &[&str]) -> serde_json::Value {
    let mut flags = vec!["--format", "json", "--quiet"];
    flags.extend_from_slice(extra);
    let output = run_fallow_raw(&audit_args(dir, &flags));
    assert!(
        output.code == 0 || output.code == 1,
        "{}\n{}",
        output.stdout,
        output.stderr
    );
    parse_json(&output)
}

/// The one cleared function of a run.
fn cleared(json: &serde_json::Value) -> &serde_json::Value {
    let findings = json["cleared_complexity"]["functions"]
        .as_array()
        .unwrap_or_else(|| panic!("no cleared_complexity: {json:#}"));
    assert_eq!(findings.len(), 1, "{json:#}");
    &findings[0]
}

fn totals(finding: &serde_json::Value) -> (u64, u64) {
    (
        finding["expanded_cognitive"]["previous"].as_u64().unwrap(),
        finding["expanded_cognitive"]["current"].as_u64().unwrap(),
    )
}

#[test]
fn a_split_with_a_flat_total_reports_the_same_total_and_the_coupling() {
    let tmp = fixture(BASE, FLAT_SPLIT);
    let json = audit_json(tmp.path(), &["--no-cache"]);

    let finding = cleared(&json);
    assert_eq!(finding["path"], "src/index.js");
    assert_eq!(finding["name"], "parse");
    assert_eq!(finding["cognitive"]["previous"], 25);
    assert_eq!(finding["cognitive"]["current"], 5);
    assert_eq!(totals(finding), (25, 25), "{finding:#}");
    assert_eq!(finding["inlined_helpers"], 2);
    assert_eq!(finding["flat_total"], true);
    assert_eq!(finding["coupled_helper"], true);
    let helpers = finding["new_helpers"].as_array().unwrap();
    assert_eq!(helpers.len(), 2, "{finding:#}");
    assert_eq!(helpers[0]["name"], "readA");
    assert_eq!(helpers[0]["call_sites"], 1);
    assert_eq!(helpers[0]["parameters"], 2);
    assert_eq!(helpers[0]["read_inline"], true);
    assert_eq!(json["cleared_complexity"]["not_compared"], 0);
    assert_eq!(
        helpers[0]["writes_to_argument"], true,
        "`out.push` writes to the argument `out`"
    );
    assert_eq!(helpers[0]["writes_to_outer_binding"], false);
    assert_eq!(helpers[0]["status_code_return"], false);
    assert_eq!(json["cleared_complexity"]["flat_total_percent"], 90);
    assert_eq!(json["cleared_complexity"]["coupled_helper_parameters"], 4);

    assert_eq!(json["verdict"], "pass", "the facts do not gate: {json:#}");
    assert!(
        json["complexity"]["findings"]
            .as_array()
            .unwrap()
            .is_empty(),
        "the finding is cleared: {json:#}"
    );
}

#[test]
fn a_split_that_removes_nesting_reports_a_lower_total() {
    let tmp = fixture(BASE, LESS_NESTING);
    let json = audit_json(tmp.path(), &["--no-cache"]);

    let finding = cleared(&json);
    assert_eq!(totals(finding), (25, 12), "{finding:#}");
    assert_eq!(finding["flat_total"], false);
    assert_eq!(finding["coupled_helper"], false);
    assert_eq!(finding["new_helpers"][0]["name"], "pick");

    let human = run_fallow_raw(&audit_args(tmp.path(), &["--no-cache"]));
    assert!(
        !human.stdout.contains("Complexity cleared")
            && !human.stderr.contains("Complexity cleared"),
        "a finding without a true flag has no line:\n{}\n{}",
        human.stdout,
        human.stderr
    );
}

#[test]
fn a_helper_with_two_call_sites_is_not_read_inline() {
    let tmp = fixture(BASE, SHARED_HELPER);
    let json = audit_json(tmp.path(), &["--no-cache"]);

    let finding = cleared(&json);
    assert_eq!(totals(finding), (25, 5), "{finding:#}");
    assert_eq!(finding["inlined_helpers"], 0);
    assert_eq!(finding["flat_total"], false);
    let helper = &finding["new_helpers"][0];
    assert_eq!(helper["name"], "read");
    assert_eq!(helper["call_sites"], 2);
    assert_eq!(helper["read_inline"], false);
    assert_eq!(helper["writes_to_argument"], true);
    assert_eq!(finding["coupled_helper"], true);
}

#[test]
fn a_callback_that_becomes_a_named_function_keeps_the_total() {
    let tmp = fixture(CALLBACK_BASE, CALLBACK_NAMED);
    let json = audit_json(tmp.path(), &["--no-cache"]);

    let finding = cleared(&json);
    assert_eq!(finding["cognitive"]["previous"], 21);
    assert_eq!(finding["cognitive"]["current"], 0);
    assert_eq!(
        totals(finding),
        (35, 35),
        "the callback counts on both revisions: {finding:#}"
    );
    assert_eq!(finding["flat_total"], true);
    assert_eq!(
        json["complexity"]["findings"][0]["name"], "readB",
        "the new helper has a finding of its own, and that finding gates"
    );
}

#[test]
fn the_human_output_states_the_facts_without_a_verdict() {
    let tmp = fixture(BASE, FLAT_SPLIT);
    let output = run_fallow_raw(&audit_args(tmp.path(), &["--no-cache"]));
    assert_eq!(output.code, 0, "{}\n{}", output.stdout, output.stderr);
    let text = format!("{}\n{}", output.stdout, output.stderr);

    assert!(
        text.contains(
            "src/index.js:1 parse  cognitive 25 -> 5; \
             25 -> 25 counted with its 2 single-use helpers; \
             2 new helpers change an object they receive (readA, readB)"
        ),
        "{text}"
    );
    assert!(
        text.contains("They are not findings, do not gate, and need no action."),
        "{text}"
    );
}

#[test]
fn the_review_brief_carries_the_same_facts() {
    let tmp = fixture(BASE, FLAT_SPLIT);
    let json = audit_json(tmp.path(), &["--no-cache", "--brief"]);
    assert_eq!(totals(cleared(&json)), (25, 25));

    let human = run_fallow_raw(&audit_args(tmp.path(), &["--no-cache", "--brief"]));
    assert!(
        human
            .stderr
            .contains("cleared complexity: facts, no action needed")
            && human
                .stderr
                .contains("25 -> 25 counted with its 2 single-use helpers"),
        "{}",
        human.stderr
    );
}

#[test]
fn a_cached_base_snapshot_gives_the_same_facts() {
    let tmp = fixture(BASE, FLAT_SPLIT);
    let first = audit_json(tmp.path(), &[]);
    let second = audit_json(tmp.path(), &[]);
    assert_eq!(totals(cleared(&first)), (25, 25));
    assert_eq!(
        first["cleared_complexity"], second["cleared_complexity"],
        "the second run reads the base snapshot from the cache"
    );
}

#[test]
fn sarif_and_codeclimate_do_not_hold_the_facts() {
    let tmp = fixture(BASE, FLAT_SPLIT);
    for format in ["sarif", "codeclimate"] {
        let output = run_fallow_raw(&audit_args(
            tmp.path(),
            &["--no-cache", "--quiet", "--format", format],
        ));
        assert_eq!(output.code, 0, "{format}: {}", output.stderr);
        assert!(
            !output.stdout.contains("cleared") && !output.stdout.contains("readA"),
            "{format}: {}",
            output.stdout
        );
    }
}

#[test]
fn a_change_that_clears_no_finding_has_no_block() {
    let tmp = fixture(BASE, &format!("{BASE}\nexport const other = 1;\n"));
    let output = run_fallow_raw(&audit_args(
        tmp.path(),
        &["--no-cache", "--quiet", "--format", "json", "--gate", "all"],
    ));
    let json = parse_json(&output);
    assert!(json.get("cleared_complexity").is_none(), "{json:#}");
}
