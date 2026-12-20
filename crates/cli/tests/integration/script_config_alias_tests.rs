//! A script that passes a config file to a tool adds the plugin result of
//! that file. The script stage runs beside plugin detection, and its result
//! must still reach the import resolution (issue #5701).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::run_fallow;

/// `vitest run --config vitest.unit.ts` is the only source of the `@lib`
/// alias. Without the alias, `@lib/helper` is unresolved and
/// `src/lib/helper.ts` is unused.
#[test]
fn an_alias_from_a_script_config_file_resolves_the_import() {
    let output = run_fallow(
        "dead-code",
        "script-config-path-alias",
        &["--no-cache", "--format", "json", "--quiet"],
    );
    let json = crate::common::parse_analysis(&output);
    assert_eq!(json["unresolved_imports"], serde_json::json!([]), "{json}");
    assert_eq!(json["unused_files"], serde_json::json!([]), "{json}");
    assert_eq!(json["total_findings"], 0, "{json}");
}
