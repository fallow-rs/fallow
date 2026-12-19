//! The base snapshot cache of `fallow audit` keys each snapshot on the inputs
//! of the base pass, so a run never reads a snapshot of other inputs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::common::{
    commit_all, git, parse_json, run_fallow_raw, run_fallow_raw_with_type_aware_sidecar,
};

/// The base snapshot files in the cache of `dir`.
fn snapshots(dir: &Path) -> Vec<PathBuf> {
    let cache = dir.join(".fallow/cache");
    let snapshots = fs::read_dir(&cache)
        .expect("the cache dir should exist")
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("audit-base-v")
        })
        .expect("the base snapshot dir should exist")
        .path();
    fs::read_dir(snapshots)
        .expect("the base snapshot dir should be readable")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "bin"))
        .collect()
}

#[test]
fn a_syntactic_audit_does_not_read_the_type_aware_base_snapshot() {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "audit-base-identity", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions": {"strict": true}}"#,
    )
    .unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"typeAware": {"enabled": true}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { used } from './utils';\nused();\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/utils.ts"),
        "export const used = () => 42;\nexport const unusedBase = () => 0;\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "initial");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(
        dir.join("src/utils.ts"),
        "export const used = () => 42;\nexport const unusedBase = () => 0;\nexport const unusedNew = () => 2;\n",
    )
    .unwrap();
    commit_all(dir, "add new unused export to an existing file");

    let root = dir.to_str().unwrap();
    let type_aware = [
        "audit", "--root", root, "--base", "main", "--format", "json", "--quiet",
    ];
    let syntactic = [
        "audit",
        "--root",
        root,
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-type-aware",
    ];

    run_fallow_raw_with_type_aware_sidecar(&type_aware);
    assert_eq!(
        snapshots(dir).len(),
        1,
        "a type-aware run stores its base snapshot"
    );
    run_fallow_raw_with_type_aware_sidecar(&syntactic);
    assert_eq!(
        snapshots(dir).len(),
        2,
        "a syntactic run must store its own base snapshot"
    );
    run_fallow_raw_with_type_aware_sidecar(&type_aware);
    assert_eq!(snapshots(dir).len(), 2, "a cache hit adds no snapshot");
}

/// The base pass uses the config of the head, so a rule that the head enables
/// gives an inherited finding. A run that reads the stored snapshot must give
/// the same answer. A save replaces the file, so an equal inode shows that the
/// second run read the snapshot and did not compute it again.
#[test]
fn a_cache_hit_keeps_the_attribution_of_the_current_config() {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    let write = |version: &str, severity: &str| {
        fs::write(
            dir.join("package.json"),
            format!(
                r#"{{"name": "app", "main": "src/index.ts", "dependencies": {{"left-pad": "{version}"}}}}"#
            ),
        )
        .unwrap();
        fs::write(
            dir.join(".fallowrc.json"),
            format!(r#"{{"rules": {{"unused-dependencies": "{severity}"}}}}"#),
        )
        .unwrap();
    };
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/index.ts"), "export const used = 1;\n").unwrap();
    write("1.3.0", "off");
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "initial");
    write("1.3.1", "error");
    let audit = || {
        let output = run_fallow_raw(&[
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--base",
            "HEAD",
            "--format",
            "json",
            "--quiet",
        ]);
        let attribution = &parse_json(&output)["attribution"];
        (
            attribution["dead_code_introduced"].as_u64(),
            attribution["dead_code_inherited"].as_u64(),
        )
    };

    let first = audit();
    let stored = snapshots(dir);
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&stored[0]).unwrap());
    let second = audit();

    assert_eq!(first, (Some(0), Some(1)));
    assert_eq!(second, first);
    assert_eq!(stored.len(), 1);
    assert_eq!(snapshots(dir), stored);
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&fs::metadata(&stored[0]).unwrap()),
        inode,
        "the second run reads the stored snapshot"
    );
}
