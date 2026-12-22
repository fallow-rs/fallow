#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! Guards the crates.io publish list in `.github/workflows/release.yml` against
//! the set of publishable workspace crates.
//!
//! The `publish-crates` job iterates a HARDCODED `for crate in ...; do` list.
//! When a new publishable crate joins the workspace (or one is retired / marked
//! `publish = false`) without updating that list, a release silently stops
//! publishing at the first crate whose dependency is missing from the index.
//!
//! This test fails loudly the moment the list and the publishable set diverge.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Repo root: `crates/cli` is two directories below it.
fn repo_root() -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .parent()
    .and_then(Path::parent)
    .expect("crates/cli sits two levels below the repo root")
    .to_path_buf()
}

/// Package name from a `Cargo.toml`'s first `name = "..."` line (the `[package]`
/// table precedes any `[[bin]]`/`[lib]` table in every workspace manifest).
fn package_name(manifest: &str) -> Option<String> {
    manifest.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("name")?.trim_start();
        let value = rest.strip_prefix('=')?.trim();
        Some(value.trim_matches('"').to_string())
    })
}

/// `true` when a manifest sets `publish = false` (the key only ever appears in
/// the `[package]` table).
fn is_publish_false(manifest: &str) -> bool {
    manifest.lines().any(|line| {
        let t = line.trim();
        t.starts_with("publish") && t.contains("false")
    })
}

/// Workspace crates that crates.io would accept (`publish` not set to `false`).
/// `members = ["crates/*"]`, so every workspace crate is a `crates/<name>` dir.
fn publishable_crates(root: &Path) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for entry in fs::read_dir(root.join("crates")).expect("read crates/ dir") {
        let manifest_path = entry.expect("crates/ dir entry").path().join("Cargo.toml");
        let Ok(manifest) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        if is_publish_false(&manifest) {
            continue;
        }
        set.insert(package_name(&manifest).unwrap_or_else(|| {
            panic!("no package name in {}", manifest_path.display());
        }));
    }
    set
}

/// Crate names from the `for crate in ...; do` publish loop in `release.yml`.
fn release_publish_list(root: &Path) -> BTreeSet<String> {
    release_publish_sequence(root).into_iter().collect()
}

fn release_publish_sequence(root: &Path) -> Vec<String> {
    let yml = fs::read_to_string(root.join(".github/workflows/release.yml"))
        .expect("read .github/workflows/release.yml");
    yml.lines()
        .find_map(|line| {
            let spec = line
                .trim()
                .strip_prefix("for crate in ")?
                .split(';')
                .next()?;
            Some(spec.split_whitespace().map(String::from).collect())
        })
        .unwrap_or_default()
}

fn local_publishable_dependencies(
    manifest: &str,
    publishable: &BTreeSet<String>,
) -> BTreeSet<String> {
    let manifest = toml::from_str::<toml::Table>(manifest).expect("parse Cargo.toml");
    let targets = manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(toml::Table::values)
        .filter_map(toml::Value::as_table);
    let mut dependencies = BTreeSet::new();
    for table in std::iter::once(&manifest).chain(targets) {
        for section in ["dependencies", "build-dependencies", "dev-dependencies"] {
            let Some(entries) = table.get(section).and_then(toml::Value::as_table) else {
                continue;
            };
            for (key, spec) in entries {
                let name = spec
                    .get("package")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(key);
                // Cargo can resolve the engine for core tests from crates.io
                // if the requirement accepts the published 3.58.0 release. A
                // release candidate publishes no crate, so it names its own
                // version. A stable version must have the first form again.
                if section == "dev-dependencies"
                    && name == "fallow-engine"
                    && spec
                        .get("version")
                        .and_then(toml::Value::as_str)
                        .is_some_and(|version| {
                            let workspace = env!("CARGO_PKG_VERSION");
                            let candidate = workspace.contains("-rc.") && version == workspace;
                            candidate
                                || semver::VersionReq::parse(version)
                                    .expect("valid engine version requirement")
                                    .matches(&semver::Version::new(3, 58, 0))
                        })
                {
                    continue;
                }
                if publishable.contains(name) {
                    dependencies.insert(name.to_owned());
                }
            }
        }
    }
    dependencies
}

#[test]
fn release_publish_list_matches_publishable_workspace_crates() {
    let root = repo_root();
    let listed = release_publish_list(&root);
    let publishable = publishable_crates(&root);
    assert!(
        listed.contains("fallow-coverage-runner"),
        "publish the coverage extension"
    );
    assert!(
        listed.contains("fallow-connect"),
        "publish the interactive Connect extension"
    );

    for client in ["fallow-similar", "fallow-type-aware"] {
        assert!(listed.contains(client), "publish {client}");
    }

    assert!(
        !listed.is_empty(),
        "could not parse the `for crate in ...; do` publish loop out of \
         .github/workflows/release.yml; the loop format may have changed"
    );

    let missing_from_list: Vec<&String> = publishable.difference(&listed).collect();
    let extra_in_list: Vec<&String> = listed.difference(&publishable).collect();
    assert!(
        missing_from_list.is_empty() && extra_in_list.is_empty(),
        "release.yml crates.io publish list has drifted from the workspace's \
         publishable crates.\n  publishable but NOT in the list (add them in \
         dependency order): {missing_from_list:?}\n  listed but NOT publishable \
         (drop them, or remove `publish = false`): {extra_in_list:?}"
    );
}

#[test]
fn release_publish_list_orders_workspace_dependencies_first() {
    let root = repo_root();
    let publishable = publishable_crates(&root);
    let sequence = release_publish_sequence(&root);
    assert!(
        !sequence.is_empty(),
        "could not parse the `for crate in ...; do` publish loop out of \
         .github/workflows/release.yml; the loop format may have changed"
    );

    for entry in fs::read_dir(root.join("crates")).expect("read crates/ dir") {
        let manifest_path = entry.expect("crates/ dir entry").path().join("Cargo.toml");
        let Ok(manifest) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        if is_publish_false(&manifest) {
            continue;
        }
        let crate_name = package_name(&manifest).unwrap_or_else(|| {
            panic!("no package name in {}", manifest_path.display());
        });
        let Some(crate_index) = sequence.iter().position(|name| name == &crate_name) else {
            continue;
        };
        for dependency in local_publishable_dependencies(&manifest, &publishable) {
            // A crate can name itself as a path-only dev-dependency to turn on
            // a test feature. Cargo drops that entry at publish, so it sets no
            // publish order.
            if dependency == crate_name {
                continue;
            }
            let dependency_index = sequence
                .iter()
                .position(|name| name == &dependency)
                .unwrap_or_else(|| {
                    panic!("{crate_name} depends on publishable crate {dependency}, but it is missing from release.yml")
                });
            assert!(
                dependency_index < crate_index,
                "{crate_name} depends on {dependency}, so release.yml must publish {dependency} first"
            );
        }
    }
}
