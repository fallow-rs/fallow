//! `fallow audit --brief` reports the public exports that a change removes
//! from a published package, with the workspace files that imported them at
//! the base.

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// A monorepo with the published package `@ws/lib` and the private app
/// `@ws/app`. The app imports `used` from the package, which re-exports it
/// from an internal module. A file inside the package imports `used` from
/// that module directly, so it is not a consumer of the public surface. The
/// package also exports `unused`, which no workspace file imports. The
/// published package `@ws/kit` re-exports everything from `@ws/lib`, but no
/// file imports from `@ws/kit`.
fn write_monorepo(root: &Path) {
    for dir in ["packages/lib/src", "packages/app/src", "packages/kit/src"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("package.json"),
        r#"{"name": "monorepo", "private": true, "workspaces": ["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"publicPackages": ["@ws/lib", "@ws/kit"]}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/kit/package.json"),
        r#"{"name": "@ws/kit", "version": "1.0.0", "exports": {".": "./src/index.ts"}, "dependencies": {"@ws/lib": "workspace:*"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/kit/src/index.ts"),
        "export * from \"@ws/lib\";\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/lib/package.json"),
        r#"{"name": "@ws/lib", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/lib/src/index.ts"),
        "export const kept = 1;\nexport { used } from \"./impl\";\nexport const unused = 3;\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/lib/src/impl.ts"),
        "export const used = 2;\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/lib/src/internal.ts"),
        "import { used } from \"./impl\";\nexport const twice = used * 2;\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/app/package.json"),
        r#"{"name": "@ws/app", "private": true, "main": "src/main.ts", "dependencies": {"@ws/lib": "workspace:*"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/app/src/main.ts"),
        "import { kept, used } from \"@ws/lib\";\nconsole.log(kept, used);\n",
    )
    .unwrap();
}

fn removed_entries(json: &serde_json::Value) -> Vec<(String, Vec<String>)> {
    json["deltas"]["public_api_removed"]
        .as_array()
        .unwrap_or_else(|| panic!("brief must carry public_api_removed: {json}"))
        .iter()
        .map(|entry| {
            let export = entry["export"].as_str().unwrap_or_default().to_string();
            let consumers = entry["consumers"]
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            (export, consumers)
        })
        .collect()
}

#[test]
fn audit_brief_reports_removed_public_exports_with_base_consumers() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_monorepo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    fs::write(
        root.join("packages/lib/src/index.ts"),
        "export const kept = 1;\nexport const added = 4;\n",
    )
    .unwrap();
    let root_arg = root.to_str().expect("root should be utf-8");
    // `@ws/kit` loses the names too, but no file imports them through it, and
    // its `export *` forwards the names without a use.
    let expected = [
        ("packages/kit/src/index.ts::unused".to_string(), Vec::new()),
        ("packages/kit/src/index.ts::used".to_string(), Vec::new()),
        ("packages/lib/src/index.ts::unused".to_string(), Vec::new()),
        (
            "packages/lib/src/index.ts::used".to_string(),
            vec!["packages/app/src/main.ts".to_string()],
        ),
    ];

    // The second run reads the base snapshot from the cache.
    for run in ["cold cache", "warm cache"] {
        let output = run_fallow_raw(&[
            "audit", "--root", root_arg, "--base", "HEAD", "--brief", "--format", "json", "--quiet",
        ]);

        assert!(
            output.code <= 1,
            "{run}: brief audit failed: {}",
            output.stderr
        );
        let json = parse_json(&output);
        assert_eq!(
            removed_entries(&json),
            expected,
            "{run}: removed exports must list the base consumers in other packages: {json}"
        );
        assert_eq!(json["graph_facts"]["exports_added"], 2, "{run}: {json}");
        assert_eq!(json["graph_facts"]["exports_removed"], 4, "{run}: {json}");
        assert_eq!(json["graph_facts"]["api_width_delta"], -2, "{run}: {json}");
        let removal_decision = json["decisions"]["decisions"]
            .as_array()
            .and_then(|decisions| {
                decisions.iter().find(|decision| {
                    decision["signal_key"]
                        .as_str()
                        .is_some_and(|key| key.starts_with("removed:"))
                })
            })
            .unwrap_or_else(|| panic!("{run}: a removal must raise one decision: {json}"));
        assert_eq!(
            removal_decision["internal_consumer_count"], 1,
            "{run}: {json}"
        );
    }
}

#[test]
fn audit_brief_omits_removed_exports_of_an_unpublished_package() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_monorepo(root);
    fs::write(root.join(".fallowrc.json"), "{}").unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    fs::write(
        root.join("packages/lib/src/index.ts"),
        "export const kept = 1;\n",
    )
    .unwrap();
    let root_arg = root.to_str().expect("root should be utf-8");

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root_arg,
        "--base",
        "HEAD",
        "--brief",
        "--no-cache",
        "--format",
        "json",
        "--quiet",
    ]);

    assert!(output.code <= 1, "brief audit failed: {}", output.stderr);
    let json = parse_json(&output);
    assert!(
        json["deltas"].get("public_api_removed").is_none(),
        "a package outside publicPackages has no public API delta: {json}"
    );
}

#[test]
fn audit_brief_removal_decision_skips_a_consumer_that_the_change_renamed() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_monorepo(root);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    fs::write(
        root.join("packages/lib/src/index.ts"),
        "export const kept = 1;\nexport const unused = 3;\n",
    )
    .unwrap();
    git(
        root,
        &[
            "mv",
            "packages/app/src/main.ts",
            "packages/app/src/start.ts",
        ],
    );
    fs::write(
        root.join("packages/app/package.json"),
        r#"{"name": "@ws/app", "private": true, "main": "src/start.ts", "dependencies": {"@ws/lib": "workspace:*"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/app/src/start.ts"),
        "import { kept } from \"@ws/lib\";\nconsole.log(kept);\n",
    )
    .unwrap();
    let root_arg = root.to_str().expect("root should be utf-8");

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root_arg,
        "--base",
        "HEAD",
        "--brief",
        "--no-cache",
        "--format",
        "json",
        "--quiet",
    ]);

    assert!(output.code <= 1, "brief audit failed: {}", output.stderr);
    let json = parse_json(&output);
    let removed = removed_entries(&json);
    assert!(
        removed.contains(&(
            "packages/lib/src/index.ts::used".to_string(),
            vec!["packages/app/src/main.ts".to_string()],
        )),
        "the consumer keeps its base path: {json}"
    );
    let removal_decision = json["decisions"]["decisions"]
        .as_array()
        .and_then(|decisions| {
            decisions.iter().find(|decision| {
                decision["signal_key"]
                    .as_str()
                    .is_some_and(|key| key.starts_with("removed:"))
            })
        })
        .unwrap_or_else(|| panic!("a removal must raise one decision: {json}"));
    assert_eq!(
        removal_decision["internal_consumer_count"], 0,
        "the renamed consumer is part of the diff: {json}"
    );
}
