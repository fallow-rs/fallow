#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! A runtime use that only the type checker can see credits the export in
//! every surface (issues #5689 and #5690).
//!
//! `main.ts` imports the virtual module `virtual:api`. The `declare module`
//! block in `virtual.d.ts` gives its default export the type of `api.ts`. The
//! module graph credits only the file for a type in such a block, so only the
//! type checker sees that `api.used()` uses the export of `api.ts`.

use std::path::Path;

use crate::common::run_fallow_raw_with_type_aware_sidecar;

fn write_project(root: &Path, entries: &str) {
    let files = [
        ("package.json", r#"{"name":"probe","type":"module"}"#.to_string()),
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"module":"NodeNext","target":"ES2024","strict":true,"allowImportingTsExtensions":true,"noEmit":true},"include":["*.ts"]}"#
                .to_string(),
        ),
        (
            "api.ts",
            "export const used = (): number => 42;\nexport const onlyTests = (): number => 1;\n"
                .to_string(),
        ),
        (
            "main.ts",
            "import api from 'virtual:api';\nconsole.log(api.used());\n".to_string(),
        ),
        (
            "virtual.d.ts",
            "declare module 'virtual:api' {\n\
             \x20 const api: typeof import('./api.ts');\n\
             \x20 export default api;\n\
             }\n"
                .to_string(),
        ),
        (
            "api.test.ts",
            "import { onlyTests, used } from './api.ts';\n\
             if (used() !== 42 || onlyTests() !== 1) throw new Error('unexpected value');\n"
                .to_string(),
        ),
        (
            ".fallowrc.json",
            format!(
                r#"{{"entry":[{entries}],"typeAware":{{"enabled":true}},"rules":{{"test-only-export":"warn"}}}}"#
            ),
        ),
    ];
    for (name, content) in files {
        std::fs::write(root.join(name), content).expect("write probe file");
    }
}

fn test_only_names(root: &Path, extra: &[&str]) -> Vec<String> {
    let root_arg = root.to_string_lossy();
    let mut args = vec!["dead-code", "--root", &root_arg];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--format", "json", "--quiet", "--no-cache"]);
    let output = run_fallow_raw_with_type_aware_sidecar(&args);
    let json = crate::common::parse_analysis(&output);
    let mut names: Vec<String> = json["test_only_exports"]
        .as_array()
        .unwrap_or_else(|| panic!("test_only_exports array; stderr: {}", output.stderr))
        .iter()
        .map(|finding| finding["export_name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

#[test]
fn test_only_export_credits_a_runtime_reference_from_type_aware_analysis() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write_project(root, r#""main.ts","api.test.ts""#);

    assert_eq!(
        test_only_names(root, &["--only-rules=test-only-export"]),
        ["onlyTests"],
        "the filtered run keeps only the export that no production file uses"
    );
    assert_eq!(
        test_only_names(root, &[]),
        ["onlyTests"],
        "the full run gives the same verdict"
    );
}

#[test]
fn trace_credits_a_runtime_reference_from_type_aware_analysis() {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write_project(root, r#""main.ts""#);
    let root_arg = root.to_string_lossy();

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "dead-code",
        "--root",
        &root_arg,
        "--trace",
        "api.ts:used",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    let trace = crate::common::parse_analysis(&output);
    assert_eq!(
        trace["semantic"]["assertion"], "references-found",
        "stderr: {}",
        output.stderr
    );
    assert_eq!(trace["is_used"], true, "trace: {trace}");
    assert_eq!(
        trace["direct_references"],
        serde_json::json!([]),
        "the module graph still has no import of the export"
    );
    assert_eq!(
        trace["reason"],
        "Type-aware analysis found a use in 1 reachable file(s). The module graph has no import of the export"
    );

    let unused = run_fallow_raw_with_type_aware_sidecar(&[
        "dead-code",
        "--root",
        &root_arg,
        "--only-rules=unused-export",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    let unused_json = crate::common::parse_analysis(&unused);
    let unused_names: Vec<&str> = unused_json["unused_exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["export_name"].as_str().unwrap())
        .collect();
    assert!(
        !unused_names.contains(&"used"),
        "the trace and the scan agree: {unused_names:?}"
    );
}
