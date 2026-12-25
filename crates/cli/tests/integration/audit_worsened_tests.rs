//! `audit --gate new-only` classes of complexity findings: introduced,
//! worsened and inherited.
//!
//! A matched finding can exceed its saved budget. Without an anchor,
//! growth is measured from the change base. A new threshold violation
//! or a higher severity tier takes precedence over the budget.
//! `--worsened warn` (the default) gives a `warn` verdict for it. `--worsened
//! error` and `audit.worsened: "error"` count it like an introduced finding.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw, run_fallow_raw_with_env};

const CONFIG: &str = r#"{"entry": ["src/*.js"], "rules": {"high-cyclomatic-complexity": "error", "high-cognitive-complexity": "error"}, "health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999, "maxUnitSize": 999999}}"#;

/// A function with `branches` early returns and `padding` plain statements:
/// cyclomatic `branches + 1`, cognitive `branches`.
fn hotspot(name: &str, branches: usize, padding: usize) -> String {
    let mut source = format!("export function {name}(x) {{\n  let total = 0;\n");
    for line in 0..padding {
        writeln!(source, "  total += {line};").unwrap();
    }
    for branch in 0..branches {
        writeln!(source, "  if (x === {branch}) return {branch} + total;").unwrap();
    }
    source.push_str("  return -1;\n}\n");
    source
}

/// A simple function that never reaches a threshold.
fn simple(name: &str) -> String {
    format!("export function {name}(x) {{\n  return x + 1;\n}}\n")
}

/// A repository with `src/index.js` holding `base` on `main`, and a `head`
/// branch that holds `head`, committed.
fn fixture(base: &str, head: &str, config: &str) -> TempDir {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "audit-worsened", "private": true}"#,
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    fs::write(dir.join("src/index.js"), base).unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    fs::write(dir.join("src/index.js"), head).unwrap();
    commit_all(dir, "head");
    tmp
}

struct Run {
    code: i32,
    json: serde_json::Value,
}

impl Run {
    fn verdict(&self) -> &str {
        self.json["verdict"].as_str().unwrap()
    }

    fn finding(&self, name: &str) -> &serde_json::Value {
        self.json["complexity"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("no finding named {name}: {:#}", self.json))
    }

    fn worsened_count(&self) -> u64 {
        self.json["attribution"]["complexity_worsened"]
            .as_u64()
            .unwrap()
    }
}

fn audit(dir: &Path, extra: &[&str]) -> Run {
    let mut args = vec![
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--no-css",
        "--skip-analyses",
        "duplication",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    assert!(
        output.code == 0 || output.code == 1,
        "audit failed. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    Run {
        code: output.code,
        json: crate::common::parse_analysis(&output),
    }
}

#[test]
fn grown_function_is_worsened_and_warns_by_default() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let run = audit(tmp.path(), &[]);
    let finding = run.finding("work");
    assert_eq!(finding["attribution"], "worsened", "{:#}", run.json);
    assert_eq!(finding["introduced"], false);
    let metrics = finding["worsened_metrics"].as_array().unwrap();
    assert_eq!(metrics.len(), 1, "{:#}", run.json);
    assert_eq!(metrics[0]["metric"], "line_count");
    assert!(metrics[0]["head"].as_u64().unwrap() > metrics[0]["base"].as_u64().unwrap());
    assert_eq!(run.worsened_count(), 2);
    assert_eq!(run.json["attribution"]["complexity_inherited"], 2);
    assert_eq!(run.verdict(), "warn");
    assert_eq!(run.code, 0, "a worsened finding must not fail by default");
}

#[test]
fn worsened_off_keeps_the_grown_function_inherited_and_the_verdict_pass() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let run = audit(tmp.path(), &["--worsened", "off"]);
    let finding = run.finding("work");
    assert_eq!(finding["attribution"], "inherited", "{:#}", run.json);
    assert!(
        finding
            .get("worsened_metrics")
            .is_none_or(|metrics| metrics.as_array().unwrap().is_empty())
    );
    assert_eq!(run.json["attribution"]["worsened"], "off");
    assert_eq!(
        run.json["attribution"]["complexity_worsened"]
            .as_u64()
            .unwrap_or(0),
        0
    );
    assert_eq!(run.verdict(), "pass");
    assert_eq!(run.code, 0);
}

#[test]
fn config_worsened_error_gates_and_the_flag_overrides_it() {
    let config = r#"{"entry": ["src/*.js"], "rules": {"high-cyclomatic-complexity": "error", "high-cognitive-complexity": "error"}, "audit": {"worsened": "error"}, "health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999, "maxUnitSize": 999999}}"#;
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), config);
    assert_eq!(audit(tmp.path(), &[]).code, 1);
    let overridden = audit(tmp.path(), &["--worsened", "warn"]);
    assert_eq!(overridden.verdict(), "warn");
    assert_eq!(overridden.code, 0);
}

#[test]
fn growth_of_an_exceeded_metric_in_the_same_tier_is_worsened() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 22, 2), CONFIG);
    let run = audit(tmp.path(), &[]);
    let finding = run.finding("work");
    assert_eq!(finding["attribution"], "worsened", "{:#}", run.json);
    assert_eq!(finding["introduced"], false);
    let cyclomatic = finding["worsened_metrics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|metric| metric["metric"] == "cyclomatic")
        .expect("cyclomatic grew");
    assert_eq!(cyclomatic["base"], 21);
    assert_eq!(cyclomatic["head"], 23);
    assert_eq!(run.worsened_count(), 2);
    assert_eq!(run.verdict(), "warn");
    assert_eq!(run.code, 0);
    let strict = audit(tmp.path(), &["--worsened", "error"]);
    assert_eq!(strict.verdict(), "fail", "{:#}", strict.json);
    assert_eq!(strict.code, 1);
}

#[test]
fn worsened_off_keeps_growth_of_an_exceeded_metric_visible() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 22, 2), CONFIG);
    let run = audit(tmp.path(), &["--worsened", "off"]);
    assert_eq!(
        run.finding("work")["attribution"],
        "worsened",
        "{:#}",
        run.json
    );
    assert_eq!(run.worsened_count(), 2);
    assert_eq!(run.verdict(), "warn");
    assert_eq!(run.code, 0);
}

#[test]
fn gate_all_has_no_attribution_classes() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let run = audit(tmp.path(), &["--gate", "all"]);
    assert!(run.finding("work").get("attribution").is_none());
    assert_eq!(run.worsened_count(), 0);
}

#[test]
fn human_compact_and_markdown_name_the_grown_values() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let dir = tmp.path().to_str().unwrap();
    let base = [
        "audit",
        "--root",
        dir,
        "--base",
        "main",
        "--no-cache",
        "--no-css",
        "--skip-analyses",
        "duplication",
    ];
    let compact = run_fallow_raw(&[&base[..], &["--format", "compact"]].concat());
    assert_eq!(
        compact
            .stdout
            .lines()
            .filter(|line| line.starts_with("worse-than-base:src/index.js:")
                && line.contains(":work:attribution=worsened,line_count="))
            .count(),
        1,
        "compact: {}",
        compact.stdout
    );
    let markdown = run_fallow_raw(&[&base[..], &["--format", "markdown"]].concat());
    assert!(
        markdown.stdout.contains("### Worse than base"),
        "{}",
        markdown.stdout
    );
    let row = "| `work` | worsened | lines ";
    assert_eq!(
        markdown.stdout.matches(row).count(),
        1,
        "{}",
        markdown.stdout
    );
    let human = run_fallow_raw(&[&base[..], &["--format", "human"]].concat());
    let all = format!("{}{}", human.stdout, human.stderr);
    assert_eq!(all.matches("work  lines ").count(), 1, "{all}");
    assert!(
        all.contains("2 inherited complexity findings got worse since main"),
        "{all}"
    );
    let summary = run_fallow_raw(&[&base[..], &["--format", "github-summary"]].concat()).stdout;
    assert_eq!(
        summary.matches("| `work` | worsened |").count(),
        1,
        "{summary}"
    );
    assert!(summary.contains("| **21** | **20** | - | - |"), "{summary}");
}

#[test]
fn sarif_and_codeclimate_carry_the_attribution() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let dir = tmp.path().to_str().unwrap();
    let base = [
        "audit",
        "--root",
        dir,
        "--base",
        "main",
        "--no-cache",
        "--no-css",
        "--skip-analyses",
        "duplication",
        "--quiet",
    ];
    let sarif = parse_json(&run_fallow_raw(
        &[&base[..], &["--format", "sarif"]].concat(),
    ));
    let result = sarif["runs"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|run| run["results"].as_array().unwrap())
        .find(|result| result["properties"]["attribution"] == "worsened")
        .unwrap_or_else(|| panic!("no worsened SARIF result: {sarif:#}"));
    assert_eq!(
        result["properties"]["worsened_metrics"][0]["metric"],
        "line_count"
    );
    let codeclimate = parse_json(&run_fallow_raw(
        &[&base[..], &["--format", "codeclimate"]].concat(),
    ));
    assert!(
        codeclimate
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["description"]
                .as_str()
                .unwrap()
                .contains("(worsened against the base: lines ")),
        "{codeclimate:#}"
    );
}

#[test]
fn report_from_a_saved_run_keeps_the_worsened_values() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let dir = tmp.path();
    let run = audit(dir, &[]);
    let saved = dir.join("saved-audit.json");
    fs::write(&saved, serde_json::to_string(&run.json).unwrap()).unwrap();
    let report = |format: &str| {
        parse_json(&run_fallow_raw(&[
            "report",
            "--from",
            saved.to_str().unwrap(),
            "--root",
            dir.to_str().unwrap(),
            "--format",
            format,
            "--quiet",
        ]))
    };
    let sarif = report("sarif");
    let result = sarif["runs"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|run| run["results"].as_array().unwrap())
        .find(|result| result["properties"]["attribution"] == "worsened")
        .unwrap_or_else(|| panic!("no worsened SARIF result: {sarif:#}"));
    assert_eq!(
        result["properties"]["worsened_metrics"][0]["metric"],
        "line_count"
    );
    for field in ["anchor", "tolerance", "anchor_source"] {
        assert_eq!(result["properties"][field], run.finding("work")[field]);
    }
    let codeclimate = report("codeclimate");
    assert!(
        codeclimate
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["description"]
                .as_str()
                .unwrap()
                .contains("(worsened against the base: lines ")),
        "{codeclimate:#}"
    );
    let summary = run_fallow_raw(&[
        "report",
        "--from",
        saved.to_str().unwrap(),
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "github-summary",
        "--quiet",
    ])
    .stdout;
    assert!(summary.contains("| `work` | worsened |"), "{summary}");
    assert!(summary.contains("anchor_source=base,"), "{summary}");
    assert!(
        summary.contains("2 inherited complexity findings got worse than the base"),
        "{summary}"
    );
}

/// A feature branch merges the default branch, and the default branch grew
/// `work` after the merge base. The merge brings the grown function in, so it
/// is inherited from the merged commit, not worsened.
#[test]
fn growth_that_a_merge_brings_in_from_main_is_not_worsened() {
    let base = hotspot("work", 20, 2);
    let tmp = fixture(&base, &format!("{base}{}", simple("unused")), CONFIG);
    let dir = tmp.path();
    git(dir, &["checkout", "-q", "main"]);
    git(dir, &["branch", "-D", "head"]);
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(dir, &["checkout", "-q", "-b", "feature"]);
    fs::write(dir.join("src/other.js"), simple("other")).unwrap();
    commit_all(dir, "feature: other work");
    git(dir, &["checkout", "-q", "main"]);
    fs::write(dir.join("src/index.js"), hotspot("work", 20, 40)).unwrap();
    commit_all(dir, "main: work grew");
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(dir, &["checkout", "-q", "feature"]);
    git(dir, &["merge", "--no-commit", "--no-ff", "origin/main"]);

    let output = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--no-css",
            "--skip-analyses",
            "duplication",
            "--worsened",
            "error",
        ],
        &[("FALLOW_AUDIT_BASE", "")],
    );
    let json = crate::common::parse_analysis(&output);
    assert_eq!(
        json["base_description"], "merge-base with origin/main",
        "{json:#}"
    );
    let finding = json["complexity"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "work")
        .unwrap_or_else(|| panic!("no work finding: {json:#}"));
    assert_eq!(finding["attribution"], "inherited", "{json:#}");
    assert_eq!(json["attribution"]["complexity_worsened"], 0);
    assert_eq!(json["verdict"], "pass", "{json:#}");
}

/// The comment body of the inline review comment for the function `name`.
fn review_comment_body<'a>(review: &'a serde_json::Value, name: &str) -> &'a str {
    review["comments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|comment| comment["body"].as_str())
        .find(|body| body.contains(&format!("`{name}`")))
        .unwrap_or_else(|| panic!("no review comment for {name}: {review:#}"))
}

/// Issue #4189: an inline review comment states the attribution of a
/// complexity finding, and states when the audit gate does not count it. The
/// live render and the render from a saved audit give the same text, for
/// GitHub and for GitLab.
#[test]
fn review_comments_carry_the_attribution_and_the_gate_context() {
    let base = format!("{}{}", hotspot("work", 20, 2), hotspot("old", 20, 2));
    let head = format!(
        "{}{}{}",
        hotspot("work", 20, 40),
        hotspot("old", 20, 2),
        hotspot("fresh", 20, 2)
    );
    let tmp = fixture(&base, &head, CONFIG);
    let dir = tmp.path();
    let run = audit(dir, &[]);
    assert_eq!(run.finding("old")["attribution"], "inherited");
    let saved = dir.join("saved-audit.json");
    fs::write(&saved, serde_json::to_string(&run.json).unwrap()).unwrap();
    let root = dir.to_str().unwrap();
    let saved_path = saved.to_str().unwrap();
    for format in ["review-github", "review-gitlab"] {
        let live = parse_json(&run_fallow_raw(&[
            "audit",
            "--root",
            root,
            "--base",
            "main",
            "--format",
            format,
            "--quiet",
            "--no-cache",
            "--no-css",
            "--skip-analyses",
            "duplication",
        ]));
        let from_saved = parse_json(&run_fallow_raw(&[
            "report", "--from", saved_path, "--root", root, "--format", format, "--quiet",
        ]));
        for review in [&live, &from_saved] {
            let old = review_comment_body(review, "old");
            assert!(
                old.starts_with("**error** (inherited, not gated: `--gate new-only`) "),
                "{format}: {old}"
            );
            let work = review_comment_body(review, "work");
            assert!(
                work.starts_with("**error** (worsened, not gated: `--worsened warn`) "),
                "{format}: {work}"
            );
            let fresh = review_comment_body(review, "fresh");
            assert!(
                fresh.starts_with("**error** (introduced) "),
                "{format}: {fresh}"
            );
        }
    }
}

/// Under `--gate all` the audit has no attribution classes, so the inline
/// comment keeps the plain severity label.
#[test]
fn review_comments_under_gate_all_keep_the_plain_label() {
    let tmp = fixture(&hotspot("old", 20, 2), &hotspot("old", 20, 3), CONFIG);
    let dir = tmp.path();
    let review = parse_json(&run_fallow_raw(&[
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--base",
        "main",
        "--gate",
        "all",
        "--format",
        "review-github",
        "--quiet",
        "--no-cache",
        "--no-css",
        "--skip-analyses",
        "duplication",
    ]));
    let old = review_comment_body(&review, "old");
    assert!(old.starts_with("**error** [`"), "{old}");
}

/// The `review-github` output of an audit of `dir` against `main`.
fn live_review(dir: &Path) -> serde_json::Value {
    parse_json(&run_fallow_raw(&[
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--base",
        "main",
        "--format",
        "review-github",
        "--quiet",
        "--no-cache",
        "--no-css",
        "--skip-analyses",
        "duplication",
    ]))
}

/// Issue #4196: the inline comment of an inherited finding names each
/// exceeded metric with the base value and the head value. The comment body
/// escapes Markdown characters.
#[test]
fn inherited_review_comment_names_the_base_values() {
    let base = hotspot("old", 20, 2);
    let tmp = fixture(&base, &format!("{}{base}", simple("a")), CONFIG);
    let review = live_review(tmp.path());
    let old = review_comment_body(&review, "old");
    assert!(
        old.contains("(inherited from the base: cyclomatic 21 -> 21)")
            && old.contains("(inherited from the base: cognitive 20 -> 20)"),
        "{old}"
    );
}

/// `--fail-on-findings` fails only on a finding that the gate counts. A
/// worsened finding under `--worsened warn` does not count, so the verdict
/// stays `warn`.
#[test]
fn fail_on_findings_keeps_an_uncounted_worsened_finding_at_warn() {
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), CONFIG);
    let run = audit(tmp.path(), &["--fail-on-findings"]);
    assert_eq!(run.finding("work")["attribution"], "worsened");
    assert_eq!(run.verdict(), "warn", "{:#}", run.json);
    assert_eq!(run.code, 0);
}

/// Under `--worsened error`, the worsened finding counts. With its
/// complexity rules at `warn`, `--fail-on-findings` fails the verdict.
#[test]
fn fail_on_findings_fails_a_counted_worsened_warn_finding() {
    let config = r#"{"entry": ["src/*.js"], "health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999, "maxUnitSize": 999999}, "rules": {"high-cyclomatic-complexity": "warn", "high-cognitive-complexity": "warn"}}"#;
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 20, 40), config);
    let run = audit(tmp.path(), &["--worsened", "error"]);
    assert_eq!(run.verdict(), "warn", "{:#}", run.json);
    let run = audit(tmp.path(), &["--worsened", "error", "--fail-on-findings"]);
    assert_eq!(run.verdict(), "fail", "{:#}", run.json);
    assert_eq!(run.code, 1);
}

#[test]
fn prune_lowers_saved_values_without_raising_others_or_adding_anchors() {
    let tmp = fixture(&hotspot("work", 22, 2), &hotspot("work", 22, 3), CONFIG);
    let root = tmp.path();
    let path = root.join("health.json");
    let run = |args: &[&str]| {
        let output = run_fallow_raw(
            &[
                args,
                &[
                    "--root",
                    root.to_str().unwrap(),
                    "--format",
                    "json",
                    "--quiet",
                ],
            ]
            .concat(),
        );
        assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    };
    run(&[
        "health",
        "--report-only",
        "--save-baseline",
        path.to_str().unwrap(),
    ]);
    let read = || {
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap()["health"]["anchors"].clone()
    };
    let key = "src/index.js\0work";
    let saved = read();
    assert_eq!(saved[key]["cognitive"], 22);
    let prune = || {
        run(&[
            "config",
            "baselines",
            "prune",
            "--only-analyses",
            "health",
            "--health-baseline",
            path.to_str().unwrap(),
        ]);
    };
    fs::write(
        root.join("src/index.js"),
        format!("{}{}", hotspot("work", 20, 10), hotspot("other", 22, 0)),
    )
    .unwrap();
    prune();
    let lower = read();
    assert_eq!(lower.as_object().unwrap().len(), 1);
    assert_eq!(lower[key]["cognitive"], 20);
    assert_eq!(lower[key]["cyclomatic"], 21);
    assert_eq!(lower[key]["lines"], saved[key]["lines"]);
    fs::write(root.join("src/index.js"), hotspot("work", 22, 10)).unwrap();
    prune();
    assert_eq!(read(), lower);
}

#[test]
fn upgraded_v3_health_baseline_keeps_the_base_comparison() {
    let config = CONFIG.replacen('{', r#"{"audit":{"healthBaseline":"health.json"},"#, 1);
    let tmp = fixture(&hotspot("work", 20, 2), &hotspot("work", 21, 2), &config);
    let root = tmp.path();
    let path = root.join("health.json");
    fs::write(&path, r#"{"file_lines_categories":true,"identity_finding_counts":{"src/index.js\u0000work":{"complexity_high":{"count":1}}}}"#).unwrap();
    let migrated = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(migrated.code, 0, "{} {}", migrated.stdout, migrated.stderr);
    assert!(!fs::read_to_string(path).unwrap().contains("\"anchors\""));
    let run = audit(root, &["--worsened", "error"]);
    assert_eq!(run.verdict(), "fail");
    assert_eq!(run.finding("work")["anchor_source"], "base");
    assert_eq!(
        run.finding("work")["worsened_metrics"],
        audit(root, &["--no-baseline", "--worsened", "error"]).finding("work")["worsened_metrics"]
    );
}
