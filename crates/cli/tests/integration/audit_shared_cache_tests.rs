//! End-to-end tests for shared audit base-snapshot caching across linked
//! worktrees, isolated sibling `.cache` storage, 0-byte binary asset stubs,
//! `--staged` binary parity, and pre-upgrade cache cleanup.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::common::{commit_all, exit_code, fallow_bin, git, scrub_analysis_env};

fn run_fallow_in_tmp(
    root: &Path,
    tmp_dir: &Path,
    args: &[&str],
) -> (i32, serde_json::Value, String) {
    let mut cmd = Command::new(fallow_bin());
    cmd.env("RUST_LOG", "").env("NO_COLOR", "1");
    scrub_analysis_env(&mut cmd);
    cmd.env_remove("GIT_INDEX_FILE")
        .env("TMPDIR", tmp_dir)
        .env("TMP", tmp_dir)
        .env("TEMP", tmp_dir)
        .arg("--root")
        .arg(root)
        .args(args)
        .args(["--format", "json", "--quiet"]);
    let output = cmd.output().expect("failed to run fallow binary");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let json = serde_json::from_str(&stdout).unwrap_or_else(|err| {
        panic!("invalid JSON ({err})\nstdout: {stdout}\nstderr: {stderr}");
    });
    (exit_code(&output), json, stderr)
}

fn reusable_cache_dirs(tmp_dir: &Path) -> Vec<PathBuf> {
    let mut scan_roots = vec![tmp_dir.to_path_buf()];
    if let Ok(entries) = fs::read_dir(tmp_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(|n| n.starts_with(fallow_io::audit_snapshot::SNAPSHOT_DIR_PREFIX))
                && entry.file_type().is_ok_and(|ft| ft.is_dir())
            {
                scan_roots.push(entry.path());
            }
        }
    }
    let mut dirs = Vec::new();
    for root in scan_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with("fallow-audit-base-cache-")
                && !name.ends_with(fallow_engine::repo_refs::REUSABLE_CACHE_DIR_SUFFIX)
                && entry.file_type().is_ok_and(|ft| ft.is_dir())
            {
                dirs.push(entry.path());
            }
        }
    }
    dirs.sort();
    dirs
}

fn init_shared_binary_repo(fixture: &Path) -> (PathBuf, PathBuf) {
    let main_wt = fixture.join("main-wt");
    let linked_wt = fixture.join("linked-wt");
    fs::create_dir_all(main_wt.join("src")).unwrap();
    fs::create_dir_all(main_wt.join("assets")).unwrap();

    fs::write(
        main_wt.join("package.json"),
        r#"{"name":"shared-cache-test","private":true,"main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        main_wt.join("assets/logo.png"),
        b"\x89PNG\r\n\x1a\nfake-png-content-bytes",
    )
    .unwrap();
    fs::write(main_wt.join("assets/mod.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
    let mut large_tri = vec![b'T'; 1_100_000];
    large_tri[8] = 0;
    fs::write(main_wt.join("assets/map.tri"), &large_tri).unwrap();
    fs::write(
        main_wt.join("assets/icon.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>\n",
    )
    .unwrap();
    fs::write(
        main_wt.join("src/index.ts"),
        concat!(
            "import logo from '../assets/logo.png';\n",
            "import wasm from '../assets/mod.wasm';\n",
            "import map from '../assets/map.tri';\n",
            "import icon from '../assets/icon.svg';\n",
            "export const assets = [logo, wasm, map, icon];\n",
        ),
    )
    .unwrap();

    git(&main_wt, &["init", "-b", "main"]);
    git(&main_wt, &["config", "core.autocrlf", "false"]);
    commit_all(&main_wt, "base");
    git(
        &main_wt,
        &[
            "worktree",
            "add",
            "-b",
            "feature-a",
            linked_wt.to_str().unwrap(),
        ],
    );
    (main_wt, linked_wt)
}

/// Two linked git worktrees of the same repository share a single base-snapshot
/// cache directory, keep mutable `.fallow` caches in a sibling `.cache` folder
/// outside the materialized tree, and stub binary assets to 0 bytes while
/// preserving `unresolved-import` parity (with a missing-asset positive control).
#[test]
fn linked_worktrees_share_cache_isolate_fallow_dir_and_stub_binaries_with_resolution_parity() {
    let fixture = TempDir::new().unwrap();
    let scan_tmp = TempDir::new().unwrap();
    let (main_wt, linked_wt) = init_shared_binary_repo(fixture.path());

    let changed_entry = |tag: &str| {
        format!(
            "import logo from '../assets/logo.png';\n\
             import wasm from '../assets/mod.wasm';\n\
             import map from '../assets/map.tri';\n\
             import icon from '../assets/icon.svg';\n\
             import {{ extraTag }} from './extra';\n\
             export const assets = [logo, wasm, map, icon, extraTag, '{tag}'];\n"
        )
    };
    // Adding a new file requires materializing the reusable base worktree,
    // exercising shared cache storage and binary asset stubbing.
    fs::write(
        main_wt.join("src/extra.ts"),
        "export const extraTag = 'main';\n",
    )
    .unwrap();
    fs::write(main_wt.join("src/index.ts"), changed_entry("changed-main")).unwrap();

    let (code_main, json_main, stderr_main) =
        run_fallow_in_tmp(&main_wt, scan_tmp.path(), &["audit", "--base", "HEAD"]);
    assert_eq!(
        code_main, 0,
        "main audit failed: {json_main}\n{stderr_main}"
    );
    assert_eq!(json_main["verdict"], "pass", "{json_main}");

    let dirs_after_main = reusable_cache_dirs(scan_tmp.path());
    assert_eq!(dirs_after_main.len(), 1, "{dirs_after_main:?}");
    let shared_dir = &dirs_after_main[0];

    for stub in ["assets/logo.png", "assets/mod.wasm", "assets/map.tri"] {
        assert_eq!(fs::metadata(shared_dir.join(stub)).unwrap().len(), 0);
    }
    assert!(
        fs::metadata(shared_dir.join("assets/icon.svg"))
            .unwrap()
            .len()
            > 0
    );
    assert!(!shared_dir.join(".fallow").exists());
    let sibling_cache = fallow_engine::repo_refs::reusable_worktree_cache_dir(shared_dir);
    assert!(sibling_cache.is_dir(), "{}", sibling_cache.display());

    fs::write(
        linked_wt.join("src/extra.ts"),
        "export const extraTag = 'linked';\n",
    )
    .unwrap();
    fs::write(
        linked_wt.join("src/index.ts"),
        changed_entry("changed-linked"),
    )
    .unwrap();
    let (code_linked, json_linked, stderr_linked) =
        run_fallow_in_tmp(&linked_wt, scan_tmp.path(), &["audit", "--base", "HEAD"]);
    assert_eq!(
        code_linked, 0,
        "linked audit failed: {json_linked}\n{stderr_linked}"
    );
    assert_eq!(json_linked["verdict"], "pass", "{json_linked}");
    assert_eq!(reusable_cache_dirs(scan_tmp.path()), dirs_after_main);
    assert!(!shared_dir.join(".fallow").exists());

    fs::write(
        linked_wt.join("src/index.ts"),
        "import logo from '../assets/logo.png';\nimport missing from '../assets/missing.png';\nexport const assets = [logo, missing];\n",
    )
    .unwrap();
    let (_code_missing, json_missing, _stderr_missing) =
        run_fallow_in_tmp(&linked_wt, scan_tmp.path(), &["audit", "--base", "HEAD"]);
    assert_eq!(json_missing["verdict"], "warn", "{json_missing}");
}

/// `fallow audit --staged` must keep full binary bytes in the staged worktree
/// so git diff does not see stubbed binaries as modified.
#[test]
fn audit_staged_keeps_binary_assets_full_and_passes() {
    let fixture = TempDir::new().unwrap();
    let scan_tmp = TempDir::new().unwrap();
    let root = fixture.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"staged-binary-test","private":true,"main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("assets/logo.png"), b"\x89PNG\r\n\x1a\npayload").unwrap();
    let mut large_tri = vec![b'T'; 1_100_000];
    large_tri[4] = 0;
    fs::write(root.join("assets/map.tri"), &large_tri).unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import logo from '../assets/logo.png';\nexport const v = logo;\n",
    )
    .unwrap();

    git(root, &["init", "-b", "main"]);
    git(root, &["config", "core.autocrlf", "false"]);
    commit_all(root, "initial");

    // Stage a clean edit to src/index.ts only; binary assets stay untouched.
    fs::write(
        root.join("src/index.ts"),
        "import logo from '../assets/logo.png';\nexport const v = [logo, 2];\n",
    )
    .unwrap();
    git(root, &["add", "src/index.ts"]);

    let (code, json, stderr) = run_fallow_in_tmp(root, scan_tmp.path(), &["audit", "--staged"]);
    assert_eq!(code, 0, "staged audit failed: {json}\n{stderr}");
    assert_eq!(json["verdict"], "pass", "{json}");
    assert_eq!(
        json["changed_files_count"], 1,
        "only src/index.ts should be changed in staged diff, not binary assets: {json}"
    );
}

/// `fallow config cache prune` reclaims aged pre-upgrade `<toplevel16>-root-<root16>`
/// entries belonging to sibling linked worktrees of the same repository instead
/// of stranding them under `owner-live`.
#[test]
fn audit_cache_prune_reclaims_pre_upgrade_root_entries_of_sibling_worktrees() {
    let fixture = TempDir::new().unwrap();
    let scan_tmp = TempDir::new().unwrap();
    let main_wt = fixture.path().join("main-wt");
    let linked_wt = fixture.path().join("linked-wt");
    fs::create_dir_all(main_wt.join("src")).unwrap();
    fs::write(main_wt.join("src/index.ts"), "export const v = 1;\n").unwrap();

    git(&main_wt, &["init", "-b", "main"]);
    commit_all(&main_wt, "initial");
    git(
        &main_wt,
        &[
            "worktree",
            "add",
            "-b",
            "feature-b",
            linked_wt.to_str().unwrap(),
        ],
    );

    let linked_hash = fallow_cli::canonical_root_hash(&linked_wt);
    let legacy_entry = scan_tmp.path().join(format!(
        "fallow-audit-base-cache-{linked_hash:016x}-root-{linked_hash:016x}"
    ));
    fs::create_dir_all(&legacy_entry).unwrap();
    fs::write(legacy_entry.join("blob.dat"), vec![0u8; 4096]).unwrap();
    let sha_sidecar = scan_tmp.path().join(format!(
        "fallow-audit-base-cache-{linked_hash:016x}-root-{linked_hash:016x}.sha"
    ));
    let last_used = scan_tmp.path().join(format!(
        "fallow-audit-base-cache-{linked_hash:016x}-root-{linked_hash:016x}.last-used"
    ));
    fs::write(&sha_sidecar, "0123456789abcdef0123456789abcdef01234567\n").unwrap();
    fs::write(&last_used, format!("{}\n", linked_wt.display())).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_hours(40 * 24);
    fs::OpenOptions::new()
        .write(true)
        .open(&last_used)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let (code, json, stderr) =
        run_fallow_in_tmp(&main_wt, scan_tmp.path(), &["config", "cache", "prune"]);
    assert_eq!(code, 0, "prune failed: {json}\n{stderr}");
    assert!(
        !legacy_entry.exists(),
        "aged pre-upgrade sibling worktree entry must be removed: {json}"
    );
    let entries = json["entries"].as_array().expect("entries array");
    let reported = entries
        .iter()
        .find(|entry| entry["path"] == serde_json::json!(&legacy_entry))
        .unwrap_or_else(|| panic!("legacy entry missing from prune report: {json}"));
    assert_eq!(reported["pass"], "legacy");
    assert_eq!(reported["disposition"], "removed");
    assert_eq!(reported["reason"], "aged-out");
}

#[test]
fn concurrent_audits_across_distinct_tmpdirs_serialize_worktree_mutations() {
    const WORKERS: usize = 8;
    const ROUNDS: usize = 6;

    let fixture = TempDir::new().unwrap();
    let tmp_a = TempDir::new().unwrap();
    let tmp_b = TempDir::new().unwrap();
    let main_wt = fixture.path().join("main-wt");
    let linked_wt = fixture.path().join("linked-wt");
    fs::create_dir_all(main_wt.join("src")).unwrap();
    fs::write(
        main_wt.join("package.json"),
        r#"{"name":"t","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(main_wt.join("src/index.ts"), "export const used = 1;\n").unwrap();

    git(&main_wt, &["init", "-b", "main"]);
    commit_all(&main_wt, "initial");
    fs::write(
        main_wt.join("src/index.ts"),
        "export const used = 1;\nexport const extra = 2;\n",
    )
    .unwrap();
    commit_all(&main_wt, "second");
    git(
        &main_wt,
        &[
            "worktree",
            "add",
            "-b",
            "feature-concurrent",
            linked_wt.to_str().unwrap(),
        ],
    );

    for _ in 0..ROUNDS {
        let barrier = std::sync::Barrier::new(WORKERS);
        std::thread::scope(|scope| {
            for worker in 0..WORKERS {
                let barrier = &barrier;
                let root = if worker % 2 == 0 {
                    &main_wt
                } else {
                    &linked_wt
                };
                let tmp_dir = if (worker / 2) % 2 == 0 {
                    tmp_a.path()
                } else {
                    tmp_b.path()
                };
                scope.spawn(move || {
                    barrier.wait();
                    let (code, json, stderr) =
                        run_fallow_in_tmp(root, tmp_dir, &["audit", "--base", "HEAD~1"]);
                    assert!(
                        matches!(code, 0 | 1),
                        "concurrent cross-TMPDIR audit exited {code}: {json}\n{stderr}",
                    );
                });
            }
        });
    }
}
