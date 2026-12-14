//! A root `type-only-dependencies` finding names the workspaces whose own
//! declaration serves their imports, and `--trace-dependency` names the
//! manifest that the type-only check flags.
//!
//! The `app` workspace declares `zod` and imports it at runtime. The `types`
//! workspace has no declaration, so its type-only import uses the root
//! declaration.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_json, run_fallow};
use serde_json::json;

const FIXTURE: &str = "type-only-nearer-manifest";

#[test]
fn root_finding_names_the_workspace_that_declares_and_imports_the_package() {
    let output = crate::common::parse_analysis(&run_fallow(
        "dead-code",
        FIXTURE,
        &["--production", "--format", "json", "--quiet", "--no-cache"],
    ));
    let findings = output["type_only_dependencies"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{output:#}");
    assert_eq!(findings[0]["package_name"], "zod", "{output:#}");
    assert_eq!(findings[0]["path"], "package.json", "{output:#}");
    assert_eq!(
        findings[0]["declared_and_imported_in"],
        json!(["packages/app"]),
        "{output:#}"
    );
}

#[test]
fn trace_names_the_manifest_that_the_type_only_check_flags() {
    let trace = parse_json(&run_fallow(
        "dead-code",
        FIXTURE,
        &[
            "--production",
            "--trace-dependency",
            "zod",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    ));
    assert_eq!(trace["type_only_in"], json!(["package.json"]), "{trace:#}");
}
