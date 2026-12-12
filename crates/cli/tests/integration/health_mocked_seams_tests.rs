//! Mocked seams in `fallow health --coverage-gaps` (issue #6073).
//!
//! `src/checkout.test.ts` mocks `./pricing`, `./client` and `./badge`, and it
//! is the only test that reaches `src/checkout.ts`. Each of the three modules
//! has a test of its own. `pricing.ts` is plain logic, so the import of it in
//! `checkout.ts` is a mocked seam. `client.ts` calls `fetch`, and `badge.tsx`
//! is a UI component, so their mocks are a normal test practice. `cart.ts`
//! imports `pricing.ts` too, but its test runs the real module.

use crate::common::{parse_json, run_fallow, run_fallow_in_root};

#[test]
fn health_reports_the_import_that_every_reaching_test_mocks() {
    let output = run_fallow(
        "health",
        "health-mocked-seams",
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        output.code, 0,
        "mocked seams are advisory: {}",
        output.stderr
    );

    let json = parse_json(&output);
    let coverage = &json["coverage_gaps"];
    let seams = coverage["mocked_seams"]
        .as_array()
        .expect("coverage_gaps.mocked_seams should be an array");
    assert_eq!(seams.len(), 1, "{seams:#?}");
    let seam = &seams[0];
    assert_eq!(seam["importer"], "src/checkout.ts");
    assert_eq!(seam["line"], 3);
    assert_eq!(seam["mocked_module"], "src/pricing.ts");
    assert_eq!(
        seam["mocking_tests"],
        serde_json::json!(["src/checkout.test.ts"])
    );
    assert_eq!(seam["actions"][0]["type"], "add-integration-test");
    assert_eq!(seam["actions"][1]["type"], "suppress-file");
    assert_eq!(coverage["summary"]["mocked_seams"], 1);
}

#[test]
fn health_human_output_lists_the_mocked_seam() {
    let output = run_fallow(
        "health",
        "health-mocked-seams",
        &["--coverage-gaps", "--quiet", "--no-cache"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert!(
        output
            .stdout
            .contains("Mocked seams (1): no test runs these imports with the real module"),
        "{}",
        output.stdout
    );
    assert!(
        output
            .stdout
            .contains("src/checkout.ts:3 \u{2192} src/pricing.ts"),
        "{}",
        output.stdout
    );
}

fn write(root: &std::path::Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write file");
}

/// `src/a.ts` imports a type from `./b` on line 1 and the value on line 3.
/// `src/a.test.ts` mocks `./b`, and `src/b.test.ts` tests `b`.
fn seam_project(test_body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"seam","private":true,"type":"module","main":"src/entry.ts","devDependencies":{"vitest":"^3.2.4"}}"#,
    );
    write(
        root,
        "src/entry.ts",
        "import { a } from \"./a\";\nexport const run = () => a();\n",
    );
    write(
        root,
        "src/a.ts",
        "import type { B } from \"./b\";\n\nimport { b } from \"./b\";\nexport const a = (): B => b();\n",
    );
    write(
        root,
        "src/b.ts",
        "export type B = number;\nexport const b = (): B => 1;\n",
    );
    write(root, "src/b.test.ts", "import { b } from \"./b\";\nb();\n");
    write(root, "src/a.test.ts", test_body);
    dir
}

fn seams_of(root: &std::path::Path) -> Vec<serde_json::Value> {
    let output = run_fallow_in_root(
        "health",
        root,
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    parse_json(&output)["coverage_gaps"]["mocked_seams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn the_seam_points_at_the_runtime_import() {
    let project = seam_project(
        "import { vi } from \"vitest\";\nimport { a } from \"./a\";\nvi.mock(\"./b\", () => ({ b: () => 2 }));\na();\n",
    );
    let seams = seams_of(project.path());
    assert_eq!(seams.len(), 1, "{seams:#?}");
    assert_eq!(seams[0]["line"], 3);
}

#[test]
fn a_test_that_can_unmock_gives_no_seam() {
    let project = seam_project(
        "import { it, vi } from \"vitest\";\nvi.mock(\"./b\", () => ({ b: () => 2 }));\nit(\"real\", async () => {\n  vi.doUnmock(\"./b\");\n  const { a } = await import(\"./a\");\n  a();\n});\n",
    );
    assert!(seams_of(project.path()).is_empty());
}
