//! Differential parity tests for `release_dead_code_module_payloads`.
//!
//! Runs dead-code analysis twice on each fixture: once with the post-resolution
//! module payload release enabled (the one-shot `fallow dead-code` path) and
//! once with the release skipped. Asserts identical findings on every fixture,
//! including off-by-default rules (`constant-parameter`, `thin-wrapper`,
//! `policy-violation`, `security`).

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, ResolvedConfigFlags};

use super::{POST_RESOLUTION_RELEASE_COUNT, SKIP_POST_RESOLUTION_RELEASE};
use crate::session::AnalysisSession;

fn fixtures_root() -> PathBuf {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    PathBuf::from(manifest_dir)
        .join("../..")
        .join("tests/fixtures")
}

fn run_dead_code_json(
    root: &Path,
    skip_release: bool,
    configure: impl FnOnce(&mut ResolvedConfig),
) -> (serde_json::Value, usize) {
    POST_RESOLUTION_RELEASE_COUNT.with(|count| count.set(0));
    SKIP_POST_RESOLUTION_RELEASE.with(|flag| flag.set(skip_release));

    let session = AnalysisSession::load_with_config(root, None, |config| {
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::FRESH_DISCOVERY)
            .with(ResolvedConfigFlags::NO_CACHE);
        configure(config);
    })
    .unwrap_or_else(|err| panic!("failed to load session for {}: {err}", root.display()));

    let analysis = session
        .analyze_dead_code()
        .unwrap_or_else(|err| panic!("dead-code analysis failed for {}: {err}", root.display()));

    let release_count = POST_RESOLUTION_RELEASE_COUNT.with(std::cell::Cell::get);
    SKIP_POST_RESOLUTION_RELEASE.with(|flag| flag.set(false));

    let json = serde_json::to_value(&analysis.results).expect("serialize dead-code results");
    (json, release_count)
}

fn assert_release_parity(label: &str, root: &Path, configure: impl Fn(&mut ResolvedConfig)) {
    let (with_release, release_count) = run_dead_code_json(root, false, &configure);
    assert!(
        release_count > 0,
        "{label}: post-resolution release did not run (Arc::get_mut failed or skipped)"
    );
    let (without_release, skipped_count) = run_dead_code_json(root, true, &configure);
    assert_eq!(skipped_count, 0, "{label}: release ran when disabled");
    assert_eq!(
        with_release, without_release,
        "{label}: dead-code findings differ with post-resolution release enabled vs disabled"
    );
}

#[test]
fn post_resolution_release_matches_unreleased_on_rule_fixtures() {
    let base = fixtures_root();
    let fixture_names = [
        "basic-project",
        "duplicate-exports",
        "circular-re-export",
        "enum-class-members",
        "constant-parameter",
        "thin-wrapper",
        "thin-wrapper-abstain",
        "policy-node-bindings",
        "rule-packs",
        "effect-dead-code",
        "sveltekit-load-data",
        "sveltekit-load-data-global-abstain",
        "sveltekit-virtual-module-credit",
        "react-router-loader-data",
        "angular-unrendered-component",
        "issue-336-unused-overrides",
        "security-client-server-leak",
        "security-command-injection",
    ];

    for name in fixture_names {
        let dir = base.join(name);
        assert!(dir.is_dir(), "missing fixture directory {}", dir.display());
        assert_release_parity(name, &dir, |_| {});
    }
}

#[test]
fn post_resolution_release_preserves_constant_parameter_escaping_imports() {
    let project = tempfile::tempdir().expect("tempdir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "cp-escape", "private": true, "main": "src/main.ts", "exports": {".": "./src/main.ts", "./alias": "./src/alias.ts"} }"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"constant-parameter":"warn"}}"#,
    )
    .expect("write config");
    std::fs::write(
        root.join("src/format.ts"),
        "export function format(value: number, compact: boolean, locale?: string): string {\n  if (compact) return String(value);\n  return value.toLocaleString(locale);\n}\n",
    )
    .expect("write format.ts");
    std::fs::write(
        root.join("src/main.ts"),
        "import * as fmt from './format';\nexport const first = fmt.format(1, true);\nexport const second = fmt.format(2, true);\nexport const api = fmt;\n",
    )
    .expect("write main.ts");
    std::fs::write(
        root.join("src/pad.ts"),
        "export function pad(text: string, width: number): string {\n  return text.padStart(width);\n}\n",
    )
    .expect("write pad.ts");
    std::fs::write(
        root.join("src/alias.ts"),
        "import { pad } from './pad';\nexport const a = pad('x', 2);\nexport const b = pad('y', 2);\nexport const left = pad;\n",
    )
    .expect("write alias.ts");

    assert_release_parity("cp-escape-ns", root, |_| {});
}

#[test]
fn post_resolution_release_preserves_dynamic_virtual_module_credits() {
    let project = tempfile::tempdir().expect("tempdir");
    let root = project.path();
    std::fs::create_dir_all(root.join("src/routes")).expect("create routes");
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "sk-dyn", "private": true, "dependencies": { "@sveltejs/kit": "2.0.0" } }"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("svelte.config.js"), "export default {};\n")
        .expect("write svelte.config.js");
    std::fs::write(
        root.join("src/routes/+page.ts"),
        "export async function load() {\n  const env = await import('$app/environment');\n  return { dev: env.dev };\n}\n",
    )
    .expect("write +page.ts");

    assert_release_parity("sveltekit-dynamic-virtual-module", root, |_| {});
}
