//! Integration tests for `--production --performance` test-side scan stage reporting.

use crate::common::run_fallow_in_root;

fn performance_timings(output: &crate::common::CommandOutput) -> serde_json::Value {
    output
        .stderr
        .lines()
        .filter(|line| line.trim_start().starts_with('{'))
        .find_map(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .filter(|value| value.get("total_ms").is_some())
        })
        .unwrap_or_else(|| panic!("no performance timings on stderr:\n{}", output.stderr))
}

fn span<'a>(spans: &'a [serde_json::Value], name: &str) -> &'a serde_json::Value {
    spans
        .iter()
        .find(|span| span["name"] == name)
        .unwrap_or_else(|| panic!("span {name} missing: {spans:#?}"))
}

#[test]
fn production_performance_reports_test_side_scan_stage_in_json_and_human() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"prod-perf-stage","type":"module","main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
    )
    .expect("write manifest");
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './lib';\nconsole.log(used());\n",
    )
    .expect("write index");
    std::fs::write(
        root.join("src/lib.ts"),
        "export const used = () => 1;\nexport const testedOnly = () => 2;\n",
    )
    .expect("write lib");
    std::fs::write(
        root.join("src/lib.test.ts"),
        "import { testedOnly } from './lib';\nconsole.log(testedOnly());\n",
    )
    .expect("write test");

    let prod_json = run_fallow_in_root(
        "dead-code",
        root,
        &[
            "--production",
            "--no-cache",
            "--performance",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let timings = performance_timings(&prod_json);
    let scan_ms = timings["test_side_scan_ms"]
        .as_f64()
        .unwrap_or_else(|| panic!("test_side_scan_ms missing: {timings}"));
    let total_ms = timings["total_ms"].as_f64().expect("total_ms");
    assert!(scan_ms >= 0.0, "scan_ms must be non-negative: {timings}");
    assert!(
        scan_ms <= total_ms + 0.05,
        "test_side_scan_ms must sit inside total_ms: {timings}"
    );
    let spans = timings["spans"].as_array().expect("spans array");
    let scan_span = span(spans, "test_side_scan");
    assert_eq!(scan_span["parent"], "pipeline");
    assert_eq!(scan_span["concurrent"], false);

    let prod_human = run_fallow_in_root(
        "dead-code",
        root,
        &[
            "--production",
            "--no-cache",
            "--performance",
            "--format",
            "human",
            "--quiet",
        ],
    );
    assert!(
        prod_human.stderr.contains("test-side scan:"),
        "human production performance table must show test-side scan: {}",
        prod_human.stderr
    );

    let default_json = run_fallow_in_root(
        "dead-code",
        root,
        &["--no-cache", "--performance", "--format", "json", "--quiet"],
    );
    let default_timings = performance_timings(&default_json);
    assert!(
        default_timings.get("test_side_scan_ms").is_none(),
        "default run must omit test_side_scan_ms: {default_timings}"
    );
    let default_spans = default_timings["spans"].as_array().expect("spans array");
    assert!(
        default_spans
            .iter()
            .all(|span| span["name"] != "test_side_scan"),
        "default run must omit test_side_scan span: {default_timings}"
    );
}
