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
