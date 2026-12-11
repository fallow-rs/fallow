//! pnpm 12 override selectors (issue #6224).
//!
//! pnpm 12 accepts a `:prod`, `:optional` or `:peer` suffix on the target of
//! an override key, and `*` or `?` wildcards in the parent and target names.
//! A `"-"` value removes the matched dependency. The removed package then is
//! absent from `pnpm-lock.yaml`, so no lockfile entry can show whether the
//! override matched. pnpm itself does not report an unmatched removal.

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

const OVERRIDES: &str = r#"overrides:
  "canvg:optional": "-"
  "core-js:optional": "-"
  "left-pad": "-"
  "jspdf:prod": ^4.2.1
  "jspdf@^4:optional": ^4.2.1
  "@babel/*:peer": "*"
  "is-even:optional": 1.0.0
  "@nothing/*": ^1.0.0
  "@mui/*>react:peer": "18"
  "jsp?f>canvg": ^3.0.0
  "jspdf:optional>canvg": ^3.0.0
"#;

struct Outcome {
    unused: FxHashSet<String>,
    misconfigured: Vec<(String, DependencyOverrideMisconfigReason)>,
}

fn analyze(with_lockfile: bool) -> Outcome {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::write(
        root.join("package.json"),
        r#"{ "name": "pnpm-override-selectors", "private": true, "dependencies": { "jspdf": "^4.2.1" } }"#,
    )
    .expect("write package.json");
    fs::write(root.join("pnpm-workspace.yaml"), OVERRIDES).expect("write pnpm-workspace.yaml");
    fs::write(root.join("index.js"), "import 'jspdf';\n").expect("write index.js");
    if with_lockfile {
        fs::write(root.join("pnpm-lock.yaml"), LOCKFILE).expect("write pnpm-lock.yaml");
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
    }
}

fn keys(items: &[&str]) -> FxHashSet<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

#[test]
fn selector_overrides_with_lockfile() {
    let outcome = analyze(true);
    assert_eq!(
        outcome.unused,
        keys(&["is-even:optional", "@nothing/*", "@mui/*>react:peer"]),
    );
    assert_eq!(
        outcome.misconfigured,
        vec![(
            "jspdf:optional>canvg".to_string(),
            DependencyOverrideMisconfigReason::UnparsableKey
        )],
    );
}

#[test]
fn selector_overrides_without_lockfile() {
    let outcome = analyze(false);
    assert_eq!(
        outcome.unused,
        keys(&[
            "@babel/*:peer",
            "is-even:optional",
            "@nothing/*",
            "@mui/*>react:peer",
        ]),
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
