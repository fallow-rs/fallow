#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_analysis, run_fallow_in_root};
use tempfile::tempdir;

#[test]
fn duplication_ranks_drifted_copies_above_exact_clones() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");

    let exact_large = "\
export function exactLargeHelper(input: number): number {
  const step1 = input * 2;
  const step2 = step1 + 3;
  const step3 = step2 * 4;
  const step4 = step3 - 5;
  const step5 = step4 + 6;
  const step6 = step5 * 7;
  return step6 + input;
}
";
    let drifted_a = "\
export function formatInvoiceA(order: { total: number; tax: number }): string {
  const gross = order.total + order.tax;
  const rounded = Math.round(gross * 100) / 100;
  return \"INV-\" + String(rounded);
}
";
    let drifted_b = "\
export function formatReceiptB(bill: { amount: number; fee: number }): string {
  const total = bill.amount + bill.fee;
  const normalized = Math.round(total * 100) / 100;
  return \"RCP-\" + String(normalized);
}
";
    std::fs::write(root.join("src/exact_a.ts"), exact_large).expect("write exact a");
    std::fs::write(root.join("src/exact_b.ts"), exact_large).expect("write exact b");
    std::fs::write(root.join("src/drifted_a.ts"), drifted_a).expect("write drifted a");
    std::fs::write(root.join("src/drifted_b.ts"), drifted_b).expect("write drifted b");

    let output = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--mode",
            "loose",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_analysis(&output);
    let groups = json["clone_groups"].as_array().expect("clone_groups array");
    assert_eq!(groups.len(), 2, "expected drifted and exact clone groups");
    assert_eq!(groups[0]["drifted"], true);
    assert!(groups[0]["drift_score"].as_f64().is_some_and(|s| s > 0.0));
    assert!(groups[1].get("drifted").is_none());
    assert!(groups[1].get("drift_score").is_none());
}

#[test]
fn duplication_test_harness_profile_is_report_only_and_non_gating() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::create_dir_all(root.join("tests")).expect("create tests");

    let prod = "\
export function sumValues(values: number[]): number {
  let total = 0;
  for (const value of values) {
    total += value;
  }
  return total;
}
";
    let test_harness = "\
export function setupHarness(seed: number): { id: number; tag: string } {
  const base = seed * 10;
  const adjusted = base + 5;
  const tag = \"case-\" + String(adjusted);
  return { id: adjusted, tag };
}
";
    std::fs::write(root.join("src/math.ts"), prod).expect("write prod");
    std::fs::write(root.join("tests/one.test.ts"), test_harness).expect("write test 1");
    std::fs::write(root.join("tests/two.test.ts"), test_harness).expect("write test 2");

    let output = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--threshold",
            "0",
            "--fail-on-findings",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        output.code, 0,
        "report-only test-harness profile must not fail threshold or --fail-on-findings gates. stderr: {}",
        output.stderr
    );
    let json = parse_analysis(&output);
    assert_eq!(json["clone_groups"], serde_json::json!([]));
    assert_eq!(json["stats"]["duplication_percentage"], 0.0);
    assert_eq!(json["test_harness_profile"]["report_only"], true);
    assert_eq!(
        json["test_harness_profile"]["clone_groups"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert!(
        json["test_harness_profile"]["stats"]["duplication_percentage"]
            .as_f64()
            .is_some_and(|pct| pct > 0.0)
    );

    // Adding a production clone must still fail the threshold gate.
    std::fs::write(root.join("src/math_copy.ts"), prod).expect("write prod copy");
    let gated = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--threshold",
            "0",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        gated.code, 1,
        "production clones must still fail --threshold 0 when test-harness profile is active"
    );
    let gated_json = parse_analysis(&gated);
    assert_eq!(gated_json["clone_groups"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        gated_json["test_harness_profile"]["clone_groups"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
}

#[test]
fn duplication_test_harness_profile_trace_resolves_harness_clones() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("tests")).expect("create tests");

    let test_harness = "\
export function setupHarness(seed: number): { id: number; tag: string } {
  const base = seed * 10;
  const adjusted = base + 5;
  const tag = \"case-\" + String(adjusted);
  return { id: adjusted, tag };
}
";
    std::fs::write(root.join("tests/one.test.ts"), test_harness).expect("write test 1");
    std::fs::write(root.join("tests/two.test.ts"), test_harness).expect("write test 2");

    let report_out = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(report_out.code, 0, "{}", report_out.stderr);
    let json = parse_analysis(&report_out);
    let handle = json["test_harness_profile"]["clone_groups"][0]["fingerprint"]
        .as_str()
        .expect("harness clone fingerprint");

    let traced_by_handle = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--trace",
            handle,
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        traced_by_handle.code, 0,
        "tracing a test-harness clone handle must succeed. stderr: {}",
        traced_by_handle.stderr
    );

    let traced_by_location = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--trace",
            "tests/one.test.ts:2",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        traced_by_location.code, 0,
        "tracing a test-harness clone location must succeed. stderr: {}",
        traced_by_location.stderr
    );
}

#[test]
fn duplication_report_from_changed_files_scopes_harness_and_preserves_mixed_stats() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::create_dir_all(root.join("tests")).expect("create tests");

    let mixed_body = "\
export function buildOrderSummary(items: number[], rate: number): number {
  let total = 0;
  for (const item of items) {
    total += item * rate;
  }
  return Math.round(total * 100) / 100;
}
";
    let dropped_prod = "\
export function computeDiscount(price: number, tier: number): number {
  const base = price * tier;
  const clamped = Math.max(base, 0);
  return clamped / 10;
}
";
    let kept_test = "\
export function setupKeepHarness(seed: number): { id: number; tag: string } {
  const base = seed * 10;
  const adjusted = base + 5;
  return { id: adjusted, tag: \"keep-\" + String(adjusted) };
}
";
    let dropped_test = "\
export function setupDropHarness(count: number): { total: number; name: string } {
  const scaled = count * 20;
  const offset = scaled - 3;
  return { total: offset, name: \"drop-\" + String(offset) };
}
";
    std::fs::write(root.join("src/order.ts"), mixed_body).expect("write order");
    std::fs::write(root.join("tests/order_a.test.ts"), mixed_body).expect("write order test a");
    std::fs::write(root.join("tests/order_b.test.ts"), mixed_body).expect("write order test b");
    std::fs::write(root.join("src/other_a.ts"), dropped_prod).expect("write other a");
    std::fs::write(root.join("src/other_b.ts"), dropped_prod).expect("write other b");
    std::fs::write(root.join("tests/keep_a.test.ts"), kept_test).expect("write keep a");
    std::fs::write(root.join("tests/keep_b.test.ts"), kept_test).expect("write keep b");
    std::fs::write(root.join("tests/drop_a.test.ts"), dropped_test).expect("write drop a");
    std::fs::write(root.join("tests/drop_b.test.ts"), dropped_test).expect("write drop b");

    let saved = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    let saved_path = root.join("saved-duplication.json");
    std::fs::write(&saved_path, &saved.stdout).expect("write saved report");

    let changed_list = root.join("changed.json");
    std::fs::write(
        &changed_list,
        serde_json::json!(["src/order.ts", "tests/keep_a.test.ts"]).to_string(),
    )
    .expect("write changed list");

    let scoped = run_fallow_in_root(
        "report",
        root,
        &[
            "--from",
            saved_path.to_str().expect("utf8 path"),
            "--changed-files",
            changed_list.to_str().expect("utf8 path"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(scoped.code, 0, "{}", scoped.stderr);
    let json = parse_analysis(&scoped);
    assert_eq!(json["clone_groups"].as_array().map(Vec::len), Some(1));
    assert_eq!(json["stats"]["files_with_clones"], 1);
    assert!(
        json["stats"]["duplication_percentage"]
            .as_f64()
            .is_some_and(|pct| pct <= 100.0),
        "mixed group test instances must not inflate production percentage: {}",
        json["stats"]["duplication_percentage"]
    );
    assert_eq!(
        json["test_harness_profile"]["clone_groups"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(json["test_harness_profile"]["stats"]["clone_groups"], 1);
}

#[test]
fn duplication_group_by_excludes_test_instances_of_mixed_group() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");

    let shared = "\
export function buildOrderSummary(items: number[], rate: number): number {
  let total = 0;
  for (const item of items) {
    total += item * rate;
  }
  return Math.round(total * 100) / 100;
}
";
    std::fs::write(root.join("src/order.ts"), shared).expect("write prod");
    std::fs::write(root.join("src/order_a.test.ts"), shared).expect("write test a");
    std::fs::write(root.join("src/order_b.test.ts"), shared).expect("write test b");

    let output = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--group-by",
            "directory",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_analysis(&output);
    let groups = json["groups"].as_array().expect("groups array");
    let src_bucket = groups
        .iter()
        .find(|bucket| bucket["key"] == "src")
        .expect("src bucket");
    assert_eq!(src_bucket["stats"]["files_with_clones"], 1);
    assert!(
        src_bucket["stats"]["duplication_percentage"]
            .as_f64()
            .is_some_and(|pct| pct <= 100.0),
        "grouped bucket must not exceed 100%: {}",
        src_bucket["stats"]["duplication_percentage"]
    );
}

#[test]
fn duplication_code_duplication_off_drops_test_harness_groups() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("tests")).expect("create tests");

    let test_harness = "\
export function setupHarness(seed: number): { id: number; tag: string } {
  const base = seed * 10;
  const adjusted = base + 5;
  const tag = \"case-\" + String(adjusted);
  return { id: adjusted, tag };
}
";
    std::fs::write(root.join("tests/one.test.ts"), test_harness).expect("write test 1");
    std::fs::write(root.join("tests/two.test.ts"), test_harness).expect("write test 2");
    std::fs::write(
        root.join(".fallowrc.json"),
        serde_json::json!({
            "duplication": {
                "tests": { "profile": "report-only" }
            },
            "overrides": [
                {
                    "files": ["tests/**"],
                    "rules": { "code-duplication": "off" }
                }
            ]
        })
        .to_string(),
    )
    .expect("write config");

    let output = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_analysis(&output);
    assert_eq!(
        json["test_harness_profile"]["clone_groups"],
        serde_json::json!([])
    );
    assert_eq!(json["test_harness_profile"]["stats"]["clone_groups"], 0);
}

#[test]
fn duplication_grouped_report_from_changed_files_preserves_mixed_bucket_stats() {
    let dir = tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");

    let kept_mixed = "\
export function buildOrderSummary(items: number[], rate: number): number {
  let total = 0;
  for (const item of items) {
    total += item * rate;
  }
  return Math.round(total * 100) / 100;
}
";
    let dropped_mixed = "\
export function computeDiscount(price: number, tier: number): number {
  const base = price * tier;
  const clamped = Math.max(base, 0);
  return clamped / 10;
}
";
    std::fs::write(root.join("src/order.ts"), kept_mixed).expect("write order");
    std::fs::write(root.join("src/order_a.test.ts"), kept_mixed).expect("write order test a");
    std::fs::write(root.join("src/order_b.test.ts"), kept_mixed).expect("write order test b");
    std::fs::write(root.join("src/discount.ts"), dropped_mixed).expect("write discount");
    std::fs::write(root.join("src/discount_a.test.ts"), dropped_mixed)
        .expect("write discount test a");
    std::fs::write(root.join("src/discount_b.test.ts"), dropped_mixed)
        .expect("write discount test b");

    let saved = run_fallow_in_root(
        "duplication",
        root,
        &[
            "--test-profile",
            "report-only",
            "--group-by",
            "directory",
            "--min-tokens",
            "15",
            "--min-lines",
            "3",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    let saved_path = root.join("saved-grouped-duplication.json");
    std::fs::write(&saved_path, &saved.stdout).expect("write saved grouped report");

    let changed_list = root.join("changed.json");
    std::fs::write(
        &changed_list,
        serde_json::json!(["src/order.ts"]).to_string(),
    )
    .expect("write changed list");

    let scoped = run_fallow_in_root(
        "report",
        root,
        &[
            "--from",
            saved_path.to_str().expect("utf8 path"),
            "--changed-files",
            changed_list.to_str().expect("utf8 path"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(scoped.code, 0, "{}", scoped.stderr);
    let json = parse_analysis(&scoped);

    let groups = json["groups"].as_array().expect("groups array");
    let src_bucket = groups
        .iter()
        .find(|bucket| bucket["key"] == "src")
        .expect("src bucket");
    assert_eq!(src_bucket["clone_groups"].as_array().map(Vec::len), Some(1));
    assert_eq!(src_bucket["stats"]["files_with_clones"], 1);
    assert!(
        src_bucket["stats"]["duplication_percentage"]
            .as_f64()
            .is_some_and(|pct| pct <= 100.0),
        "scoped bucket must not exceed 100%: {}",
        src_bucket["stats"]["duplication_percentage"]
    );
    assert!(
        src_bucket.get("test_harness_profile").is_none(),
        "bucket JSON must not emit test_harness_profile"
    );

    let mixed_test_files = json["test_harness_profile"]["mixed_test_files"]
        .as_array()
        .expect("pruned mixed_test_files array");
    let mixed_paths: Vec<&str> = mixed_test_files
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(
        mixed_paths,
        vec!["src/order_a.test.ts", "src/order_b.test.ts"]
    );
}
