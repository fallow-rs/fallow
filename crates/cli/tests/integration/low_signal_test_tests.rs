#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::common::{commit_all, copy_fixture, git, parse_analysis, run_fallow_in_root};

const FIXTURE: &str = "low-signal-tests";

fn dead_code(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json", "--quiet", "--no-cache"];
    args.extend_from_slice(extra);
    parse_analysis(&run_fallow_in_root("dead-code", root, &args))
}

fn write_config(root: &Path, config: &str) {
    std::fs::write(root.join(".fallowrc.json"), config).expect("write config");
}

#[test]
fn a_project_runs_the_full_category_set_only_where_it_sets_the_rule() {
    const ON_BY_DEFAULT: [&str; 3] = [
        "discarded-test-result",
        "duplicate-table-case",
        "empty-test-body",
    ];
    let dir = copy_fixture(FIXTURE);
    std::fs::write(
        dir.path().join("src/unfinished.test.ts"),
        "import { expect, it } from 'vitest';\n\
         it('is empty', () => {});\n\
         it('has no matcher', () => { expect(1); });\n",
    )
    .expect("write test file");
    let categories = |config: &str, extra: &[&str], path_part: &str| -> BTreeSet<String> {
        write_config(dir.path(), config);
        let json = dead_code(dir.path(), extra);
        json["low_signal_tests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|finding| finding["path"].as_str().unwrap().contains(path_part))
            .map(|finding| finding["category"].as_str().unwrap().to_owned())
            .collect()
    };

    assert!(categories("{}", &[], "").iter().eq(ON_BY_DEFAULT));

    let set = categories(r#"{ "rules": { "low-signal-test": "warn" } }"#, &[], "");
    assert_eq!(set.len(), 8, "{set:?}");
    let selected = categories("{}", &["--only-rules", "low-signal-test"], "");
    assert_eq!(selected, set);

    let off = r#"{ "rules": { "low-signal-test": "off" } }"#;
    assert!(categories(off, &[], "").is_empty());

    let listed = r#"{ "lowSignalTests": { "categories": ["smoke"] } }"#;
    assert!(categories(listed, &[], "").iter().eq(["smoke"]));

    let override_one = r#"{ "overrides": [{ "files": ["src/price.test.ts"], "rules": { "low-signal-test": "warn" } }] }"#;
    assert!(categories(override_one, &[], "src/price.test.ts").contains("smoke"));
    let elsewhere: BTreeSet<_> = {
        let json = dead_code(dir.path(), &[]);
        json["low_signal_tests"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["path"] != "src/price.test.ts")
            .map(|finding| finding["category"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(
        elsewhere
            .iter()
            .all(|name| ON_BY_DEFAULT.contains(&name.as_str())),
        "{elsewhere:?}"
    );
}

/// `src/price.test.ts` has a marker above a smoke test. The default categories
/// do not include `smoke`, so no finding uses the marker in a project that
/// leaves the rule unset.
#[test]
fn a_marker_for_a_category_that_is_not_on_by_default_is_not_stale() {
    let dir = copy_fixture(FIXTURE);
    let stale = |config: &str| -> usize {
        write_config(dir.path(), config);
        let json = dead_code(dir.path(), &[]);
        json["stale_suppressions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["origin"]["finding_kind"] == "low-signal-test")
            .count()
    };

    assert_eq!(stale("{}"), 0);
    assert_eq!(
        stale(r#"{ "rules": { "low-signal-test": "warn" } }"#),
        0,
        "the smoke finding uses the marker"
    );
    let without_smoke = r#"{ "lowSignalTests": { "categories": ["empty-test-body"] } }"#;
    assert_eq!(stale(without_smoke), 1, "the project left smoke out");
}

#[test]
fn warn_rule_reports_all_five_categories_with_title_path_and_honors_suppression() {
    let dir = copy_fixture(FIXTURE);
    write_config(dir.path(), r#"{ "rules": { "low-signal-test": "warn" } }"#);
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");

    let price_findings: Vec<&Value> = findings
        .iter()
        .filter(|f| f["path"] == "src/price.test.ts")
        .collect();
    let categories: Vec<&str> = price_findings
        .iter()
        .map(|f| f["category"].as_str().unwrap())
        .collect();
    assert_eq!(
        categories,
        vec![
            "smoke",
            "mock-call-mirror",
            "real-timer-wait",
            "wall-clock-perf",
            "duplicate-table-case",
        ],
        "expected one finding per category in src/price.test.ts (suppressed test excluded)"
    );

    let smoke = price_findings[0];
    assert_eq!(smoke["evidence"], "no assertion");
    assert_eq!(
        smoke["title_path"],
        serde_json::json!(["checkout", "applies the discount"])
    );
    assert_eq!(smoke["actions"][0]["type"], "suppress-line");
    assert_eq!(
        smoke["test_id"],
        "src/price.test.ts::checkout > applies the discount"
    );
    assert_eq!(smoke["test_id_exact"], true);
    assert!(smoke.get("table_row").is_none());

    let duplicate = price_findings[4];
    assert_eq!(duplicate["table_row"], 3);
    assert_eq!(
        duplicate["test_id"],
        "src/price.test.ts::checkout > adds %i + %i"
    );
    assert_eq!(duplicate["test_id_exact"], false);

    assert!(
        findings.iter().any(|f| f["path"] == "src/critical.test.ts"),
        "critical.test.ts should report before keep is configured"
    );
}

#[test]
fn keep_glob_silences_test_file_that_reaches_matching_source() {
    let dir = copy_fixture(FIXTURE);
    // A type-only import runs no code of the kept file in a test.
    std::fs::write(
        dir.path().join("src/types.test.ts"),
        "import type { verifyToken } from \"./critical\";\nimport { it } from \"vitest\";\n\nit(\"only types\", () => {});\n",
    )
    .expect("write type-only test");
    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-test": "warn" },
          "lowSignalTests": { "keep": ["src/critical.ts"] }
        }"#,
    );
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");
    assert!(
        !findings.iter().any(|f| f["path"] == "src/critical.test.ts"),
        "keep glob must silence src/critical.test.ts"
    );
    assert!(
        findings.iter().any(|f| f["path"] == "src/price.test.ts"),
        "keep glob must not silence unrelated test files"
    );
    assert!(
        findings.iter().any(|f| f["path"] == "src/types.test.ts"),
        "a type-only import of a kept file must not silence the test file"
    );
}

#[test]
fn categories_filter_restricts_reported_categories() {
    let dir = copy_fixture(FIXTURE);
    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-test": "warn" },
          "lowSignalTests": { "categories": ["smoke", "duplicate-table-case"] }
        }"#,
    );
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");
    let price_categories: Vec<&str> = findings
        .iter()
        .filter(|f| f["path"] == "src/price.test.ts")
        .map(|f| f["category"].as_str().unwrap())
        .collect();
    assert_eq!(price_categories, vec!["smoke", "duplicate-table-case"]);
}

#[test]
fn unknown_category_returns_config_error_with_suggestion() {
    let dir = copy_fixture(FIXTURE);
    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-test": "warn" },
          "lowSignalTests": { "categories": ["smok"] }
        }"#,
    );
    let output = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--no-cache"]);
    assert_ne!(output.code, 0, "unknown category must fail config load");
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    assert!(
        combined.contains("did you mean 'smoke'"),
        "expected suggestion for typo 'smok', got: {combined}"
    );
}

#[test]
fn production_mode_is_silent_and_keeps_suppression_valid() {
    let dir = copy_fixture(FIXTURE);
    // Production mode analyzes `src/index.ts`, so its marker reaches the
    // stale-suppression check.
    let index = dir.path().join("src/index.ts");
    let source = std::fs::read_to_string(&index).expect("read index");
    std::fs::write(
        &index,
        format!("// fallow-ignore-next-line low-signal-test\n{source}"),
    )
    .expect("write index");
    write_config(dir.path(), r#"{ "rules": { "low-signal-test": "warn" } }"#);
    let json = dead_code(dir.path(), &["--production"]);
    assert!(
        json.get("low_signal_tests").is_none()
            || json["low_signal_tests"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "production mode must report no low-signal-tests"
    );
    let stale = json["stale_suppressions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !stale
            .iter()
            .any(|s| s["origin"]["finding_kind"] == "low-signal-test"),
        "low-signal-test suppression must not become stale in production mode"
    );
}

#[test]
fn audit_marks_new_low_signal_test_as_introduced_and_gates_at_error() {
    let dir = copy_fixture(FIXTURE);
    write_config(dir.path(), r#"{ "rules": { "low-signal-test": "error" } }"#);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    commit_all(dir.path(), "base");
    git(dir.path(), &["checkout", "-q", "-b", "feat/add-test"]);

    // Append a new smoke test to src/critical.test.ts while leaving the existing one intact.
    let updated = r#"import { describe, it } from "vitest";
import { verifyToken } from "./critical";

describe("auth", () => {
  it("smoke checks critical module", () => {
    verifyToken("abc");
  });

  it("newly introduced smoke test", () => {
    verifyToken("xyz");
  });
});
"#;
    std::fs::write(dir.path().join("src/critical.test.ts"), updated).expect("update test file");
    commit_all(dir.path(), "add smoke test");

    let output = run_fallow_in_root(
        "audit",
        dir.path(),
        &[
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = parse_analysis(&output);
    assert_eq!(
        output.code, 1,
        "audit must fail when a new low-signal-test finding is introduced at error severity; output: {}",
        output.stdout
    );
    let findings = json["dead_code"]["low_signal_tests"]
        .as_array()
        .expect("audit dead_code.low_signal_tests array");
    let introduced = findings
        .iter()
        .find(|f| f["title_path"] == serde_json::json!(["auth", "newly introduced smoke test"]))
        .expect("newly introduced smoke test finding");
    assert_eq!(introduced["introduced"], true);
    let inherited = findings
        .iter()
        .find(|f| f["title_path"] == serde_json::json!(["auth", "smoke checks critical module"]))
        .expect("inherited smoke test finding");
    assert_eq!(inherited["introduced"], false);
}

/// `{}` and `"low-signal-test": "warn"` serialize to the same rules, but only
/// the second one reports smoke tests. The cached base of one must not serve
/// the other, because each old smoke test then counts as introduced.
#[test]
fn audit_does_not_reuse_the_base_of_a_config_that_leaves_the_rule_unset() {
    let dir = copy_fixture(FIXTURE);
    // The cache key holds the names of the changed files. This text differs
    // from both configs below, so the config file is changed in both runs.
    write_config(dir.path(), r#"{ "rules": {} }"#);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    commit_all(dir.path(), "base");
    let test_file = dir.path().join("src/critical.test.ts");
    let source = std::fs::read_to_string(&test_file).expect("read test file");
    std::fs::write(&test_file, format!("{source}// edited\n")).expect("edit test file");

    let introduced = |config: &str| -> Vec<bool> {
        write_config(dir.path(), config);
        let output = run_fallow_in_root(
            "audit",
            dir.path(),
            &["--base", "main", "--format", "json", "--quiet"],
        );
        parse_analysis(&output)["dead_code"]["low_signal_tests"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|finding| finding["introduced"].as_bool().expect("introduced flag"))
            .collect()
    };

    assert!(introduced("{}").is_empty());
    let set = introduced(r#"{ "rules": { "low-signal-test": "warn" } }"#);
    assert!(!set.is_empty() && !set.contains(&true), "{set:?}");
}

#[test]
fn no_production_reach_flags_isolated_tests_and_respects_barrels_helpers_and_exclusions() {
    let dir = copy_fixture(FIXTURE);
    std::fs::write(
        dir.path().join("src/isolated.test.ts"),
        r#"import { expect, it } from "vitest";

it("never imports production code", () => {
  expect(1 + 1).toBe(2);
});
"#,
    )
    .expect("write isolated test");
    std::fs::write(
        dir.path().join("src/test-helper.ts"),
        r#"import { add } from "./index";

export function addViaHelper(a: number, b: number) {
  return add(a, b);
}
"#,
    )
    .expect("write test helper");
    std::fs::write(
        dir.path().join("src/via-helper.test.ts"),
        r#"import { expect, it } from "vitest";
import { addViaHelper } from "./test-helper";

it("reaches production code through a test helper", () => {
  expect(addViaHelper(1, 2)).toBe(3);
});
"#,
    )
    .expect("write helper-backed test");
    std::fs::write(
        dir.path().join("src/types.test-d.ts"),
        r#"import type { add } from "./index";
import { expectTypeOf, it } from "vitest";

it("checks types only", () => {
  expectTypeOf<typeof add>().toBeFunction();
});
"#,
    )
    .expect("write type test");
    std::fs::write(
        dir.path().join("src/app.e2e.ts"),
        r#"import { expect, it } from "vitest";

it("drives running app", () => {
  expect(true).toBe(true);
});
"#,
    )
    .expect("write e2e test");
    std::fs::write(
        dir.path().join("src/suppressed-isolated.test.ts"),
        r#"import { expect, it } from "vitest";

// fallow-ignore-next-line low-signal-test
it("intentionally isolated", () => {
  expect(1 + 1).toBe(2);
});
"#,
    )
    .expect("write suppressed isolated test");

    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-test": "warn" },
          "lowSignalTests": { "categories": ["no-production-reach"] }
        }"#,
    );
    let json = dead_code(dir.path(), &[]);
    let findings = json["low_signal_tests"]
        .as_array()
        .expect("low_signal_tests array");
    let flagged_paths: Vec<&str> = findings
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(flagged_paths, vec!["src/isolated.test.ts"]);
    assert_eq!(findings[0]["category"], "no-production-reach");
    assert_eq!(
        findings[0]["evidence"],
        "test file reaches no production modules"
    );
}

#[test]
fn no_production_reach_exempts_playwright_cli_opaque_loads_and_unresolved_reexports() {
    let dir = copy_fixture(FIXTURE);
    std::fs::create_dir_all(dir.path().join("tests")).expect("create tests dir");
    let files = [
        (
            "tests/checkout.spec.ts",
            "import { expect, test } from \"@playwright/test\";\ntest(\"drives checkout\", async ({ page }) => { await expect(page).toHaveTitle(\"Checkout\"); });\n",
        ),
        (
            "src/cli.test.ts",
            "import { execFileSync } from \"node:child_process\";\nimport { expect, it } from \"vitest\";\nit(\"runs binary\", () => { expect(execFileSync(\"node\", [\"--version\"], { encoding: \"utf8\" }).length).toBeGreaterThan(0); });\n",
        ),
        (
            "src/cli-test-helper.ts",
            "import { execFileSync } from \"node:child_process\";\nexport function runCli(args: string[]) { return execFileSync(\"node\", args, { encoding: \"utf8\" }); }\n",
        ),
        (
            "src/cli-via-helper.test.ts",
            "import { expect, it } from \"vitest\";\nimport { runCli } from \"./cli-test-helper\";\nit(\"runs via helper\", () => { expect(runCli([\"--version\"]).length).toBeGreaterThan(0); });\n",
        ),
        (
            "src/opaque-load.test.ts",
            "import { expect, it } from \"vitest\";\nit(\"loads dynamically\", async () => { const mod = await import(process.env.TARGET!); expect(mod).toBeDefined(); });\n",
        ),
        (
            "src/opaque-test-helper.ts",
            "export async function loadTarget() { return import(process.env.TARGET!); }\n",
        ),
        (
            "src/opaque-via-helper.test.ts",
            "import { expect, it } from \"vitest\";\nimport { loadTarget } from \"./opaque-test-helper\";\nit(\"loads via helper\", async () => { const mod = await loadTarget(); expect(mod).toBeDefined(); });\n",
        ),
        (
            "src/opaque-load-discarded.test.ts",
            "import { expect, it } from \"vitest\";\nit(\"side-effect import\", async () => { await import(process.env.TARGET!); expect(1).toBe(1); });\n",
        ),
        (
            "src/reexport-unresolved.test.ts",
            "import { expect, it } from \"vitest\";\nexport * from \"../generated/client\";\nit(\"unresolved re-export\", () => { expect(1 + 1).toBe(2); });\n",
        ),
    ];
    for (rel, content) in files {
        std::fs::write(dir.path().join(rel), content).expect("write fixture file");
    }

    write_config(
        dir.path(),
        r#"{
          "rules": { "low-signal-test": "warn" },
          "lowSignalTests": { "categories": ["no-production-reach"] }
        }"#,
    );
    let json = dead_code(dir.path(), &[]);
    assert!(
        json.get("low_signal_tests").is_none()
            || json["low_signal_tests"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "playwright, child_process, opaque load, and unresolved re-export tests must be exempt: {json}"
    );
}
