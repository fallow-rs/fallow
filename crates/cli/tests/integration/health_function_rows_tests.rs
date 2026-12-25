//! A function over several limits has one row in the text reports of
//! `fallow health` and `fallow inspect`. JSON has one finding for each limit.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{parse_json, run_fallow_raw};

const MARKDOWN_ROW: &str =
    "| `src/big.js:1` | `big` | critical | 43 **!** | 84 **!** | 1892.0 **!** | 17 |";

/// A function over the cyclomatic, the cognitive and the CRAP limit.
fn nested(name: &str, branches: usize) -> String {
    let mut source = format!("export function {name}(a, b, c) {{\n");
    for branch in 0..branches {
        writeln!(
            source,
            "  if (a === {branch}) {{ if (b > {branch}) {{ if (c) {{ return {branch}; }} }} }}"
        )
        .unwrap();
    }
    source.push_str("  return a;\n}\n");
    source
}

fn project() -> TempDir {
    let tmp = TempDir::new().expect("create temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "function-rows", "private": true}"#,
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), r#"{"entry": ["src/*.js"]}"#).unwrap();
    fs::write(dir.join("src/big.js"), nested("big", 14)).unwrap();
    fs::write(dir.join("src/mid.js"), nested("mid", 10)).unwrap();
    tmp
}

fn health(dir: &Path, format: &str, extra: &[&str]) -> crate::common::CommandOutput {
    let mut args = vec![
        "health",
        "--root",
        dir.to_str().unwrap(),
        "--complexity",
        "--quiet",
        "--no-cache",
        "--format",
        format,
    ];
    args.extend_from_slice(extra);
    run_fallow_raw(&args)
}

#[test]
fn the_human_report_has_one_block_for_a_function() {
    let tmp = project();
    let all = health(tmp.path(), "human", &[]).stdout;
    assert_eq!(all.matches(" big CRITICAL").count(), 1, "{all}");
    assert!(
        all.contains("43 ! cyclomatic   84 ! cognitive   17 lines"),
        "{all}"
    );
    assert!(all.contains("1892.0 ! CRAP"), "{all}");
    assert!(all.contains("High complexity functions (2)"), "{all}");

    let top = health(tmp.path(), "human", &["--top", "1"]).stdout;
    assert!(top.contains("(1 shown, 2 total)"), "{top}");
    assert!(top.contains("use --top 2 to see all"), "{top}");
}

#[test]
fn the_markdown_report_has_one_row_for_a_function() {
    let tmp = project();
    let args = ["--group-by", "directory", "--top", "1"];
    let out = health(tmp.path(), "markdown", &args).stdout;
    assert!(
        out.contains("## Fallow: 2 high complexity functions (1 shown)"),
        "{out}"
    );
    assert_eq!(out.matches(MARKDOWN_ROW).count(), 1, "{out}");
    assert!(
        out.contains("<summary><code>src</code>: 2 findings</summary>"),
        "{out}"
    );
    assert_eq!(out.matches("| `big` |").count(), 2, "{out}");
    assert!(out.contains("... and 1 more."), "{out}");
}

#[test]
fn the_job_summary_has_one_row_for_a_function() {
    let tmp = project();
    let out = health(tmp.path(), "github-summary", &["--top", "1"]).stdout;
    assert_eq!(out.matches("| `big` |").count(), 1, "{out}");
    assert!(out.contains("| **43** | **84** | **1892** | 17 |"), "{out}");
}

#[test]
fn the_compact_inspect_report_has_one_line_for_a_function() {
    let tmp = project();
    let root = tmp.path().to_str().unwrap();
    let args = ["inspect", "--root", root, "--file", "src/big.js"];
    let out = run_fallow_raw(&[&args[..], &["--format", "compact"]].concat()).stdout;
    assert_eq!(out.matches("finding complexity ").count(), 1, "{out}");
}

#[test]
fn the_json_report_has_one_finding_for_each_limit() {
    let tmp = project();
    let json = parse_json(&health(tmp.path(), "json", &["--top", "1"]));
    let rules: Vec<&str> = json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter_map(|finding| finding["rule"].as_str())
        .collect();
    assert_eq!(
        rules,
        [
            "high-cyclomatic-complexity",
            "high-cognitive-complexity",
            "high-crap-score"
        ]
    );
}
