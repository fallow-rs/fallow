//! pnpm 12 override selectors (issue #6224).
//!
//! pnpm 12.17.0 and later accept a `:prod`, `:optional` or `:peer` suffix on
//! the target of an override key, and a `*` wildcard in the parent and target
//! names. A `"-"` value removes the matched dependency. The removed package
//! then is absent from `pnpm-lock.yaml`, so no lockfile entry can show whether
//! the override matched. pnpm itself does not report an unmatched removal.

use std::fs;

use fallow_config::{FallowConfig, OutputFormat};
use fallow_types::results::DependencyOverrideMisconfigReason;
use rustc_hash::FxHashSet;

/// A pnpm 9 lockfile in the shape that pnpm 12 writes after the removal of
/// the optional dependencies `canvg` and `core-js` of `jspdf`.
const LOCKFILE: &str = "lockfileVersion: '9.0'

settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false

overrides:
  canvg:optional: '-'
  core-js:optional: '-'

importers:

  .:
    dependencies:
      jspdf:
        specifier: ^4.2.1
        version: 4.2.1

packages:

  '@babel/runtime@7.29.17':
    resolution: {integrity: sha512-AAAA}

  jspdf@4.2.1:
    resolution: {integrity: sha512-BBBB}

snapshots:

  '@babel/runtime@7.29.17': {}

  jspdf@4.2.1:
    dependencies:
      '@babel/runtime': 7.29.17
";

const JSPDF_MANIFEST: &str = r#"{ "name": "pnpm-override-selectors", "private": true, "dependencies": { "jspdf": "^4.2.1" } }"#;

const OVERRIDES: &str = r#"overrides:
  "canvg:optional": "-"
  "core-js:optional": "-"
  "left-pad": "-"
  "absent-parent>canvg:optional": "-"
  "jspdf:prod": ^4.2.1
  "jspdf@^4:optional": ^4.2.1
  "@babel/*:peer": "*"
  "is-even:optional": 1.0.0
  "@nothing/*": ^1.0.0
  "@mui/*>react:peer": "18"
  "jsp*f>canvg": ^3.0.0
  "jspdf:optional>canvg": ^3.0.0
  "jsp?f>canvg": ^3.0.0
  "jspdf>canvg>core-js": ^3.0.0
  "jspdf@:peer": ^4.2.1
"#;

#[derive(Debug)]
struct Outcome {
    unused: FxHashSet<String>,
    misconfigured: FxHashSet<(String, DependencyOverrideMisconfigReason)>,
    unresolved_catalog_references: FxHashSet<String>,
}

fn analyze(manifest: &str, workspace_yaml: &str, lockfile: Option<&str>) -> Outcome {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::write(root.join("package.json"), manifest).expect("write package.json");
    fs::write(root.join("pnpm-workspace.yaml"), workspace_yaml).expect("write pnpm-workspace.yaml");
    fs::write(root.join("index.js"), "export {};\n").expect("write index.js");
    if let Some(lockfile) = lockfile {
        fs::write(root.join("pnpm-lock.yaml"), lockfile).expect("write pnpm-lock.yaml");
    }
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        true,
        true,
        None,
    );
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    Outcome {
        unused: results
            .unused_dependency_overrides
            .iter()
            .map(|finding| finding.entry.raw_key.clone())
            .collect(),
        misconfigured: results
            .misconfigured_dependency_overrides
            .iter()
            .map(|finding| (finding.entry.raw_key.clone(), finding.entry.reason))
            .collect(),
        unresolved_catalog_references: results
            .unresolved_catalog_references
            .iter()
            .map(|finding| finding.reference.entry_name.clone())
            .collect(),
    }
}

fn keys(items: &[&str]) -> FxHashSet<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

fn unparsable(items: &[&str]) -> FxHashSet<(String, DependencyOverrideMisconfigReason)> {
    items
        .iter()
        .map(|item| {
            (
                (*item).to_string(),
                DependencyOverrideMisconfigReason::UnparsableKey,
            )
        })
        .collect()
}

/// The keys that pnpm 12.29.0 rejects with `Cannot parse the "..." selector`.
const REJECTED: [&str; 4] = [
    "jspdf:optional>canvg",
    "jsp?f>canvg",
    "jspdf>canvg>core-js",
    "jspdf@:peer",
];

#[test]
fn selector_overrides_with_lockfile() {
    let outcome = analyze(JSPDF_MANIFEST, OVERRIDES, Some(LOCKFILE));
    assert_eq!(
        outcome.unused,
        keys(&[
            "absent-parent>canvg:optional",
            "is-even:optional",
            "@nothing/*",
            "@mui/*>react:peer",
        ]),
    );
    assert_eq!(outcome.misconfigured, unparsable(&REJECTED));
}

#[test]
fn selector_overrides_without_lockfile() {
    let outcome = analyze(JSPDF_MANIFEST, OVERRIDES, None);
    assert_eq!(
        outcome.unused,
        keys(&[
            "absent-parent>canvg:optional",
            "@babel/*:peer",
            "is-even:optional",
            "@nothing/*",
            "@mui/*>react:peer",
        ]),
    );
}

/// pnpm before 12.17.0 rejects a dependency-group suffix and reads `*` as a
/// plain character of the name.
#[test]
fn pinned_pnpm_before_selectors_reads_keys_literally() {
    let manifest = r#"{ "name": "old-pnpm", "private": true, "packageManager": "pnpm@12.16.1", "dependencies": { "jspdf": "^4.2.1" } }"#;
    let outcome = analyze(
        manifest,
        "overrides:\n  \"canvg:optional\": \"-\"\n  \"jsp*\": ^4.2.1\n",
        Some(LOCKFILE),
    );
    assert_eq!(outcome.unused, keys(&["jsp*"]));
    assert_eq!(outcome.misconfigured, unparsable(&["canvg:optional"]));
}

/// npm and bun have no removal value and match override names by equality.
#[test]
fn npm_overrides_keep_literal_names_and_removals() {
    let manifest = r#"{ "name": "npm-overrides", "private": true, "packageManager": "npm@11.6.0", "dependencies": { "jspdf": "^4.2.1" }, "overrides": { "left-pad": "-", "jsp*": "^4.2.1" } }"#;
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::write(root.join("package.json"), manifest).expect("write package.json");
    fs::write(root.join("index.js"), "export {};\n").expect("write index.js");
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        true,
        true,
        None,
    );
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused: FxHashSet<String> = results
        .unused_dependency_overrides
        .iter()
        .map(|finding| finding.entry.raw_key.clone())
        .collect();
    assert_eq!(unused, keys(&["left-pad", "jsp*"]));
}

/// A typed override replaces a `catalog:` reference of its own dependency
/// group before pnpm resolves the catalog, and a wildcard key replaces a
/// reference in any group.
#[test]
fn typed_and_wildcard_overrides_replace_catalog_references() {
    let manifest = r#"{ "name": "catalog-overrides", "private": true,
  "dependencies": { "prod-pkg": "catalog:missing", "dev-pkg": "catalog:missing" },
  "devDependencies": { "dev-only": "catalog:missing" },
  "optionalDependencies": { "opt-pkg": "catalog:missing", "glob-pkg": "catalog:missing" } }"#;
    let outcome = analyze(
        manifest,
        "catalogs:\n  other:\n    prod-pkg: ^1.0.0\noverrides:\n  \"prod-pkg:prod\": \"-\"\n  \"dev-only:prod\": \"-\"\n  \"opt-pkg:optional\": \"-\"\n  \"glob-*\": \"-\"\n",
        None,
    );
    assert_eq!(
        outcome.unresolved_catalog_references,
        keys(&["dev-pkg", "dev-only"]),
    );
}

#[test]
fn unused_finding_reports_the_package_name_without_the_selector() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::write(
        root.join("package.json"),
        r#"{ "name": "selector-target", "private": true }"#,
    )
    .expect("write package.json");
    fs::write(
        root.join("pnpm-workspace.yaml"),
        "overrides:\n  \"is-even@^1:optional\": 1.0.0\n",
    )
    .expect("write pnpm-workspace.yaml");
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        true,
        true,
        None,
    );
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let [finding] = results.unused_dependency_overrides.as_slice() else {
        panic!(
            "expected one finding, got {:?}",
            results.unused_dependency_overrides
        );
    };
    assert_eq!(finding.entry.target_package, "is-even");
    assert_eq!(finding.entry.version_constraint.as_deref(), Some("^1"));
}
