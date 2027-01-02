use super::*;

/// A sidecar that another user owns says nothing about this user's
/// snapshot, so neither reader returns its text.
#[cfg(unix)]
#[test]
fn sidecar_readers_ignore_a_sidecar_of_another_user() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp
        .path()
        .join("fallow-audit-base-cache-0000000000000000-root-0000000000000000");
    std::fs::write(reusable_worktree_sha_path(&cache), "abc\n").unwrap();
    std::fs::write(reusable_worktree_last_used_path(&cache), "/owner/root\n").unwrap();
    assert_eq!(read_reusable_sha(&cache).as_deref(), Some("abc"));
    assert_eq!(
        read_last_used_owner(&cache),
        Some(PathBuf::from("/owner/root"))
    );

    let other_user = rustix::process::geteuid().as_raw().wrapping_add(1);
    SIDECAR_OWNER_OVERRIDE.with(|owner| owner.set(Some(other_user)));
    let sha = read_reusable_sha(&cache);
    let owner = read_last_used_owner(&cache);
    SIDECAR_OWNER_OVERRIDE.with(|owner| owner.set(None));

    assert_eq!(sha, None);
    assert_eq!(owner, None);
}

/// Git prints a top level that ends in a space as it is. Trimming the
/// space would name the sibling `web`, here a link to another project,
/// and canonicalizing would follow that link.
#[cfg(unix)]
#[test]
fn git_toplevel_keeps_trailing_blanks_of_the_path() {
    let tmp = tempfile::tempdir().unwrap();
    let base = dunce::canonicalize(tmp.path()).unwrap();
    let repo = base.join("web ");
    let other = base.join("other-project");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink("other-project", base.join("web")).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap();
    assert!(init.success());

    assert_eq!(git_toplevel(&repo), Some(repo.clone()));
    assert_eq!(
        crate::agent_install::resolve_root(&repo.join("."), false),
        repo
    );
}

/// Many threads minting a non-reusable worktree path at the same instant
/// must each get a distinct path. Before the monotonic counter, concurrent
/// callers read the same non-monotonic `nanos` and collided, so two parallel
/// `audit` runs in one process raced on `git worktree add` and one aborted
/// with a generic error (a flaky exit 2 under parallel unit tests).
#[test]
fn non_reusable_worktree_paths_are_unique_under_concurrency() {
    const N: usize = 64;
    let barrier = std::sync::Barrier::new(N);
    let paths = std::sync::Mutex::new(Vec::with_capacity(N));
    std::thread::scope(|s| {
        for _ in 0..N {
            let barrier = &barrier;
            let paths = &paths;
            s.spawn(move || {
                barrier.wait();
                let path = non_reusable_worktree_path().expect("path should build");
                paths.lock().unwrap().push(path);
            });
        }
    });
    let mut paths = paths.into_inner().unwrap();
    assert_eq!(paths.len(), N);
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), N, "non-reusable worktree paths collided");
}

/// The pid stays the first segment so orphan-sweep parsing keeps working.
#[test]
fn non_reusable_worktree_path_pid_is_parseable() {
    let path = non_reusable_worktree_path().expect("path should build");
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(is_fallow_audit_worktree_path(&path));
    assert!(!is_reusable_audit_worktree_path(&path));
    assert_eq!(audit_worktree_pid(name), Some(std::process::id()));
}

#[test]
fn directory_size_bytes_sums_regular_files_recursively() {
    let temp = tempfile::TempDir::new().expect("temp dir should be created");
    let root = temp.path().join("cache");
    std::fs::create_dir_all(root.join("node_modules/dep")).expect("tree should be created");
    std::fs::write(root.join("a.txt"), vec![0u8; 10]).expect("file should be written");
    std::fs::write(root.join("node_modules/dep/b.js"), vec![0u8; 32])
        .expect("nested file should be written");
    // A gitignore inside the snapshot must NOT hide the mass being
    // measured (the walk is deliberately ignore-crate-free).
    std::fs::write(root.join(".gitignore"), "node_modules\n").expect("gitignore should be written");

    let size = directory_size_bytes(&root).expect("size walk should succeed");
    assert_eq!(size, 10 + 32 + "node_modules\n".len() as u64);
    assert_eq!(
        directory_size_bytes(&temp.path().join("missing")),
        None,
        "an absent directory reports no size",
    );
}

#[cfg(unix)]
#[test]
fn directory_size_bytes_never_follows_symlinks() {
    let temp = tempfile::TempDir::new().expect("temp dir should be created");
    let root = temp.path().join("cache");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&root).expect("root should be created");
    std::fs::create_dir_all(&outside).expect("outside dir should be created");
    std::fs::write(outside.join("big.bin"), vec![0u8; 4096])
        .expect("outside file should be written");
    std::os::unix::fs::symlink(&outside, root.join("link-dir"))
        .expect("dir symlink should be created");
    std::os::unix::fs::symlink(outside.join("big.bin"), root.join("link-file"))
        .expect("file symlink should be created");

    assert_eq!(
        directory_size_bytes(&root),
        Some(0),
        "symlinked directories and files must not be traversed or counted",
    );

    let root_link = temp.path().join("link-root");
    std::os::unix::fs::symlink(&outside, &root_link).expect("root symlink should be created");
    assert_eq!(
        directory_size_bytes(&root_link),
        None,
        "a symlinked root directory must not be traversed",
    );
}

/// Coverage for wide sibling trees such as `node_modules`. Under a tight
/// descriptor limit (`ulimit -n 64`), holding one `ReadDir` per sibling fails
/// this test by dropping subtrees.
#[test]
fn directory_size_bytes_counts_wide_directory_trees() {
    let temp = tempfile::TempDir::new().expect("temp dir should be created");
    let root = temp.path().join("cache");
    let node_modules = root.join("node_modules");
    std::fs::create_dir_all(&node_modules).expect("node_modules should be created");
    for i in 0..200_u64 {
        let pkg = node_modules.join(format!("pkg-{i:03}"));
        std::fs::create_dir(&pkg).expect("package dir should be created");
        std::fs::write(pkg.join("index.js"), vec![b'x'; 10]).expect("file should be written");
    }

    assert_eq!(
        directory_size_bytes(&root),
        Some(200 * 10),
        "all 200 sibling subdirectories must be counted",
    );
}

#[cfg(unix)]
#[test]
fn cache_sidecar_open_does_not_follow_symlinks() {
    let temp = tempfile::TempDir::new().expect("temp dir should be created");
    let link_target = temp.path().join("link_target");
    let sidecar = temp.path().join("cache.lock");
    std::fs::write(&link_target, "unchanged\n").expect("link target should be written");
    std::os::unix::fs::symlink(&link_target, &sidecar).expect("sidecar symlink should be created");

    assert!(open_or_create_owned_sidecar(&sidecar).is_err());
    assert_eq!(
        std::fs::read_to_string(link_target).expect("link target should remain readable"),
        "unchanged\n",
    );
}

/// Audit snapshots live in a directory of this user inside the temp dir, not
/// in the shared temp dir itself, where other users can create files.
#[cfg(unix)]
#[test]
fn audit_snapshots_live_in_a_private_directory_of_this_user() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let tmp = tempfile::tempdir().unwrap();
    let non_reusable = non_reusable_worktree_path().expect("path should build");
    let reusable = reusable_audit_worktree_path(tmp.path());
    let dir = non_reusable.parent().expect("snapshot directory");
    assert_eq!(reusable.parent(), Some(dir));
    assert_ne!(dir, std::env::temp_dir());
    assert!(dir.starts_with(std::env::temp_dir()), "{}", dir.display());

    let metadata = std::fs::symlink_metadata(dir).expect("snapshot directory exists");
    assert!(metadata.file_type().is_dir());
    assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
}

fn run_fixture_git(dir: &Path, args: &[&str]) {
    let output = fallow_engine::git_fixture::fixture_git_command(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_fixture_repo(dir: &Path) {
    std::fs::create_dir_all(dir.join("src")).expect("create src");
    std::fs::write(dir.join("src/index.ts"), "export const v = 1;\n").expect("write source");
    run_fixture_git(dir, &["init", "-q", "-b", "main"]);
    run_fixture_git(dir, &["add", "."]);
    run_fixture_git(
        dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "initial",
        ],
    );
}

fn add_linked_worktree(main_repo: &Path, linked_wt: &Path, branch: &str) {
    run_fixture_git(
        main_repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            branch,
            linked_wt.to_str().expect("utf8 path"),
        ],
    );
}

#[test]
fn linked_worktrees_share_one_reusable_cache_slot_and_record_common_dir_owner() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let main_repo = tmp.path().join("main-repo");
    let linked_wt = tmp.path().join("linked-wt");
    init_fixture_repo(&main_repo);
    add_linked_worktree(&main_repo, &linked_wt, "feature");

    assert_eq!(
        reusable_audit_worktree_path(&main_repo),
        reusable_audit_worktree_path(&linked_wt),
        "linked worktrees of the same repository with equal scope must share one cache slot"
    );

    let base_sha = git_rev_parse(&main_repo, "HEAD").expect("HEAD sha");
    let first = BaseWorktree::reuse_or_create(&main_repo, &base_sha, &[])
        .expect("main worktree creates shared cache");
    let shared_path = first.path().to_path_buf();
    drop(first);

    let second = BaseWorktree::reuse_or_create(&linked_wt, &base_sha, &[])
        .expect("linked worktree reuses shared cache");
    assert_eq!(second.path(), shared_path.as_path());
    drop(second);

    let common_dir =
        fallow_engine::changed_files::resolve_git_common_dir(&main_repo).expect("common dir");
    assert_eq!(read_last_used_owner(&shared_path), Some(common_dir));

    let _ = remove_reusable_audit_caches(&main_repo, false);
}

#[cfg(unix)]
#[test]
fn shared_cache_cleans_stale_overlays_across_linked_worktrees() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let main_repo = tmp.path().join("main-repo");
    let linked_wt = tmp.path().join("linked-wt");
    init_fixture_repo(&main_repo);
    add_linked_worktree(&main_repo, &linked_wt, "feature");

    std::fs::create_dir_all(main_repo.join("node_modules/dep")).expect("nm");
    std::fs::write(main_repo.join("node_modules/dep/index.js"), "export {};").expect("dep");
    std::fs::create_dir_all(main_repo.join(".nuxt")).expect("nuxt");
    std::fs::create_dir_all(main_repo.join(".svelte-kit")).expect("svelte-kit");
    std::fs::write(
        main_repo.join(".svelte-kit/tsconfig.json"),
        r#"{"compilerOptions":{}}"#,
    )
    .expect("svelte tsconfig");

    let base_sha = git_rev_parse(&main_repo, "HEAD").expect("HEAD sha");
    let first =
        BaseWorktree::reuse_or_create(&main_repo, &base_sha, &[]).expect("main creates cache");
    let shared_path = first.path().to_path_buf();
    assert!(shared_path.join("node_modules").is_dir());
    assert!(shared_path.join(".nuxt").is_dir());
    assert!(shared_path.join(".svelte-kit/tsconfig.json").is_file());
    assert!(reusable_worktree_overlays_path(&shared_path).is_file());
    drop(first);

    let second =
        BaseWorktree::reuse_or_create(&linked_wt, &base_sha, &[]).expect("linked reuses cache");
    assert_eq!(second.path(), shared_path.as_path());
    assert!(std::fs::symlink_metadata(shared_path.join("node_modules")).is_err());
    assert!(std::fs::symlink_metadata(shared_path.join(".nuxt")).is_err());
    assert!(std::fs::symlink_metadata(shared_path.join(".svelte-kit")).is_err());
    assert!(!reusable_worktree_overlays_path(&shared_path).exists());
    assert!(main_repo.join("node_modules/dep/index.js").is_file());
    drop(second);

    let _ = remove_reusable_audit_caches(&main_repo, false);
}

#[test]
fn pre_upgrade_root_owned_entries_from_sibling_worktrees_reclaim_in_legacy_pass() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let scan_root = tmp.path().join("scan");
    std::fs::create_dir_all(&scan_root).expect("scan root");
    let main_repo = tmp.path().join("main-repo");
    let linked_wt = tmp.path().join("linked-wt");
    let unrelated_repo = tmp.path().join("unrelated-repo");
    init_fixture_repo(&main_repo);
    init_fixture_repo(&unrelated_repo);
    add_linked_worktree(&main_repo, &linked_wt, "feature");

    let write_aged_legacy_root_entry = |owner: &Path| -> PathBuf {
        let name = legacy_root_owned_audit_worktree_path(owner)
            .file_name()
            .expect("legacy name")
            .to_os_string();
        let entry = scan_root.join(name);
        std::fs::create_dir_all(&entry).expect("create legacy entry");
        std::fs::write(reusable_worktree_sha_path(&entry), "abc\n").expect("sha");
        let last_used = reusable_worktree_last_used_path(&entry);
        std::fs::write(&last_used, format!("{}\n", owner.display())).expect("last-used");
        let old = SystemTime::now() - Duration::from_hours(31 * 24);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&last_used)
            .unwrap()
            .set_modified(old)
            .unwrap();
        entry
    };

    let main_legacy = write_aged_legacy_root_entry(&main_repo);
    let linked_legacy = write_aged_legacy_root_entry(&linked_wt);
    let unrelated_legacy = write_aged_legacy_root_entry(&unrelated_repo);

    let report = sweep_reusable_caches_with_report(
        &main_repo,
        Some(Duration::from_hours(30 * 24)),
        &scan_root,
        SweepMode::Apply,
        SweepSizes::Measure,
        SweepScope::All,
    );

    assert!(!main_legacy.exists());
    assert!(!linked_legacy.exists());
    assert!(unrelated_legacy.is_dir());
    let linked_entry = report
        .entries
        .iter()
        .find(|entry| entry.path == linked_legacy)
        .expect("linked legacy entry reported");
    assert_eq!(linked_entry.pass, SweepPass::Legacy);
    assert_eq!(linked_entry.disposition, SweepDisposition::ReclaimedAged);
    let unrelated_entry = report
        .entries
        .iter()
        .find(|entry| entry.path == unrelated_legacy)
        .expect("unrelated legacy entry reported");
    assert_eq!(unrelated_entry.pass, SweepPass::Foreign);
    assert_eq!(unrelated_entry.disposition, SweepDisposition::KeptOwnerLive);
}

#[test]
fn shared_cache_stays_live_when_one_worktree_is_removed_and_reclaims_when_repo_is_deleted() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let scan_root = tmp.path().join("scan");
    std::fs::create_dir_all(&scan_root).expect("scan root");
    let other_repo = tmp.path().join("other-repo");
    let main_repo = tmp.path().join("main-repo");
    let linked_wt = tmp.path().join("linked-wt");
    init_fixture_repo(&other_repo);
    init_fixture_repo(&main_repo);
    add_linked_worktree(&main_repo, &linked_wt, "feature");

    let shared_name = reusable_audit_worktree_path(&linked_wt)
        .file_name()
        .expect("shared name")
        .to_os_string();
    let shared_entry = scan_root.join(shared_name);
    let sibling_cache = fallow_engine::repo_refs::reusable_worktree_cache_dir(&shared_entry);
    std::fs::create_dir_all(&shared_entry).expect("shared dir");
    std::fs::create_dir_all(&sibling_cache).expect("sibling cache dir");
    std::fs::write(sibling_cache.join("cache.bin"), vec![0u8; 512]).expect("cache bin");
    std::fs::write(reusable_worktree_sha_path(&shared_entry), "abc\n").expect("sha");
    record_last_used(&shared_entry, &cache_owner_path(&linked_wt));

    run_fixture_git(
        &main_repo,
        &[
            "worktree",
            "remove",
            "--force",
            linked_wt.to_str().expect("utf8"),
        ],
    );
    let while_live = sweep_reusable_caches_with_report(
        &other_repo,
        None,
        &scan_root,
        SweepMode::Apply,
        SweepSizes::Measure,
        SweepScope::All,
    );
    assert!(shared_entry.is_dir());
    let entry = while_live
        .entries
        .iter()
        .find(|e| e.path == shared_entry)
        .expect("shared entry reported");
    assert_eq!(entry.disposition, SweepDisposition::KeptOwnerLive);
    assert_eq!(entry.size_bytes, Some(512));

    std::fs::remove_dir_all(&main_repo).expect("delete main repo");
    let after_delete = sweep_reusable_caches_with_report(
        &other_repo,
        None,
        &scan_root,
        SweepMode::Apply,
        SweepSizes::Measure,
        SweepScope::All,
    );
    assert!(!shared_entry.exists());
    assert!(!sibling_cache.exists());
    let entry = after_delete
        .entries
        .iter()
        .find(|e| e.path == shared_entry)
        .expect("deleted entry reported");
    assert_eq!(entry.disposition, SweepDisposition::ReclaimedOwnerMissing);
}

#[cfg(unix)]
#[test]
fn overlays_sidecar_write_is_atomic_and_refuses_symlinks() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache = tmp
        .path()
        .join("fallow-audit-base-cache-0123456789abcdef-scope-fedcba9876543210");
    let sidecar = reusable_worktree_overlays_path(&cache);

    overlays::write_reusable_overlays(&cache, &[PathBuf::from("node_modules")]).unwrap();
    assert_eq!(
        overlays::read_reusable_overlays(&cache),
        vec![PathBuf::from("node_modules")]
    );
    overlays::write_reusable_overlays(&cache, &[PathBuf::from(".nuxt")]).unwrap();
    assert_eq!(
        overlays::read_reusable_overlays(&cache),
        vec![PathBuf::from(".nuxt")]
    );

    // Replace with a symlink to an external file; write must refuse without modifying target.
    let target = tmp.path().join("outside-target");
    std::fs::write(&target, "untouched\n").unwrap();
    std::fs::remove_file(&sidecar).unwrap();
    std::os::unix::fs::symlink(&target, &sidecar).unwrap();
    assert!(overlays::write_reusable_overlays(&cache, &[PathBuf::from(".astro")]).is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");
}

#[cfg(unix)]
#[test]
fn owner_common_dir_stops_at_nearest_broken_git_marker() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let outer = tmp.path().join("outer");
    init_fixture_repo(&outer);
    let outer_common = git_common_dir(&outer).expect("outer common dir");

    let inner = outer.join("nested-subrepo");
    std::fs::create_dir_all(&inner).unwrap();
    // Broken inner `.git` file must stop ancestor walk instead of matching outer repo.
    std::fs::write(inner.join(".git"), "not a gitdir line\n").unwrap();
    assert!(!scan::owner_belongs_to_common_dir(&inner, &outer_common));
}

#[test]
fn concurrent_open_or_create_owned_sidecar_succeeds_for_all_callers() {
    const THREADS: usize = 16;
    const ROUNDS: usize = 32;

    let tmp = tempfile::tempdir().expect("tempdir");
    for round in 0..ROUNDS {
        let sidecar = tmp.path().join(format!("sidecar-{round}.lock"));
        let barrier = std::sync::Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                let barrier = &barrier;
                let sidecar = &sidecar;
                scope.spawn(move || {
                    barrier.wait();
                    let _file = open_or_create_owned_sidecar(sidecar)
                        .expect("concurrent sidecar open_or_create should succeed");
                });
            }
        });
    }
}

#[test]
fn concurrent_base_worktree_creates_on_same_commit_all_succeed() {
    const THREADS: usize = 16;
    const ROUNDS: usize = 16;

    let tmp = tempfile::tempdir().expect("tempdir");
    let main_repo = tmp.path().join("main-repo");
    let linked_wt = tmp.path().join("linked-wt");
    init_fixture_repo(&main_repo);
    add_linked_worktree(&main_repo, &linked_wt, "feature");
    let base_sha = git_rev_parse(&main_repo, "HEAD").expect("HEAD sha");

    for _ in 0..ROUNDS {
        let barrier = std::sync::Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for worker in 0..THREADS {
                let barrier = &barrier;
                let checkout = if worker % 2 == 0 {
                    &main_repo
                } else {
                    &linked_wt
                };
                let sha = if worker % 4 == 0 {
                    None
                } else {
                    Some(base_sha.as_str())
                };
                scope.spawn(move || {
                    barrier.wait();
                    let wt = BaseWorktree::create(checkout, "HEAD", sha, &[])
                        .expect("concurrent BaseWorktree::create should succeed");
                    assert!(wt.path().join("src/index.ts").is_file());
                });
            }
        });
    }

    let _ = remove_reusable_audit_caches(&main_repo, false);
}

/// One command keeps its file reads by path for the full run. So a path that
/// held one base commit must not hold another one in the same process, also
/// after the first snapshot is dropped (issue #7015).
#[test]
fn one_process_does_not_put_two_base_snapshots_at_one_path() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    init_fixture_repo(&repo);
    let first_sha = git_rev_parse(&repo, "HEAD").expect("first sha");
    std::fs::write(repo.join("later.ts"), "export const later = 1;\n").expect("write");
    fallow_engine::git_fixture::fixture_git(&repo, &["add", "."]);
    fallow_engine::git_fixture::fixture_git(
        &repo,
        &["-c", "commit.gpgsign=false", "commit", "-m", "later"],
    );
    let second_sha = git_rev_parse(&repo, "HEAD").expect("second sha");

    let mut paths = Vec::new();
    for sha in [&first_sha, &second_sha, &first_sha] {
        let snapshot = BaseWorktree::create(&repo, sha, Some(sha), &[]).expect("snapshot");
        assert_eq!(
            snapshot.path().join("later.ts").exists(),
            sha == &second_sha
        );
        paths.push(snapshot.path().to_path_buf());
    }

    assert!(is_reusable_audit_worktree_path(&paths[0]));
    assert!(
        paths[0].is_dir(),
        "the next process reuses the first snapshot"
    );
    assert!(!is_reusable_audit_worktree_path(&paths[1]));
    assert!(!is_reusable_audit_worktree_path(&paths[2]));
    assert_ne!(paths[1], paths[2]);
    assert!(!paths[1].exists() && !paths[2].exists(), "removed on drop");

    let _ = remove_reusable_audit_caches(&repo, false);
}

/// The graph cache next to a snapshot without a cache version can hold edges
/// of another base commit (issue #7015). So a snapshot with the same commit
/// and scope, but without the version, is rebuilt without its caches.
#[test]
fn a_reusable_snapshot_without_a_cache_version_loses_its_caches() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    init_fixture_repo(&repo);
    let sha = git_rev_parse(&repo, "HEAD").expect("HEAD sha");
    let snapshot = BaseWorktree::reuse_or_create(&repo, &sha, &[]).expect("first snapshot");
    let path = snapshot.path().to_path_buf();
    drop(snapshot);
    let graph_cache = reusable_worktree_cache_dir(&path).join("graph-cache.bin");
    std::fs::create_dir_all(graph_cache.parent().unwrap()).expect("cache dir");
    std::fs::write(&graph_cache, "edges").expect("graph cache");

    let current = BaseWorktree::reuse_or_create(&repo, &sha, &[]).expect("same version");
    assert!(graph_cache.exists(), "the same version keeps the caches");
    drop(current);

    let scope = fallow_engine::repo_refs::materialization_scope_key(&repo);
    write_reusable_sha(&path, &format!("{sha}\nscope {scope}")).expect("unversioned identity");
    let rebuilt = BaseWorktree::reuse_or_create(&repo, &sha, &[]).expect("rebuilt snapshot");
    assert_eq!(rebuilt.path(), path);
    assert!(
        !graph_cache.exists(),
        "a snapshot without a version is rebuilt"
    );
    drop(rebuilt);

    let _ = remove_reusable_audit_caches(&repo, false);
}

#[test]
fn sweeps_skip_locked_entries_without_seeding_last_used_sidecar() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    let other_repo = tmp.path().join("other-repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&other_repo).unwrap();

    let entry = tmp
        .path()
        .join("fallow-audit-base-cache-0123456789abcdef-scope-fedcba9876543210");
    std::fs::create_dir_all(&entry).unwrap();
    std::fs::write(entry.join("index.ts"), "export const v = 1;\n").unwrap();
    let last_used = reusable_worktree_last_used_path(&entry);
    assert!(!last_used.exists());

    let held = ReusableWorktreeLock::try_acquire(&entry, "test").expect("lock held");

    let owned_disp = reclaim_aged_cache_entry(
        &repo,
        &entry,
        Duration::from_hours(30 * 24),
        SystemTime::now(),
    );
    assert_eq!(owned_disp, SweepDisposition::SkippedLocked);
    assert!(
        !last_used.exists(),
        "owned sweep must not seed .last-used while entry is locked",
    );

    let foreign_disp = reclaim_foreign_cache_entry(
        &other_repo,
        &entry,
        Some(Duration::from_hours(30 * 24)),
        SystemTime::now(),
    );
    assert_eq!(foreign_disp, SweepDisposition::SkippedLocked);
    assert!(
        !last_used.exists(),
        "foreign sweep must not seed .last-used while entry is locked",
    );

    drop(held);
}

#[cfg(unix)]
#[test]
fn sidecar_writers_refuse_symlink_sidecars_without_modifying_targets() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let entry = tmp
        .path()
        .join("fallow-audit-base-cache-0123456789abcdef-scope-fedcba9876543210");
    std::fs::create_dir_all(&entry).unwrap();

    let target = tmp.path().join("outside-target");
    std::fs::write(&target, "untouched\n").unwrap();

    let last_used = reusable_worktree_last_used_path(&entry);
    std::os::unix::fs::symlink(&target, &last_used).unwrap();
    let last_used_err =
        write_trusted_sidecar_atomic(&entry, REUSABLE_LAST_USED_SUFFIX, b"/owner\n")
            .expect_err(".last-used symlink must be refused with PermissionDenied");
    assert_eq!(last_used_err.kind(), std::io::ErrorKind::PermissionDenied);
    record_last_used(&entry, tmp.path());
    touch_last_used(&entry);
    assert!(
        std::fs::symlink_metadata(&last_used)
            .unwrap()
            .file_type()
            .is_symlink(),
        ".last-used symlink must not be replaced",
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");

    let size_path = reusable_worktree_size_path(&entry);
    std::os::unix::fs::symlink(&target, &size_path).unwrap();
    let size_err = write_trusted_sidecar_atomic(&entry, REUSABLE_SIZE_SUFFIX, b"42\n")
        .expect_err(".size symlink must be refused with PermissionDenied");
    assert_eq!(size_err.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(
        std::fs::symlink_metadata(&size_path)
            .unwrap()
            .file_type()
            .is_symlink(),
        ".size symlink must not be replaced",
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");

    let sha_path = reusable_worktree_sha_path(&entry);
    std::os::unix::fs::symlink(&target, &sha_path).unwrap();
    let sha_err = write_reusable_sha(&entry, "abc").expect_err(".sha symlink must be refused");
    assert_eq!(sha_err.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(
        std::fs::symlink_metadata(&sha_path)
            .unwrap()
            .file_type()
            .is_symlink(),
        ".sha symlink must not be replaced",
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");
}

#[test]
fn touch_last_used_preserves_recorded_owner_and_updates_mtime() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let owner = tmp.path().join("owner-repo");
    std::fs::create_dir_all(&owner).unwrap();
    let entry = tmp
        .path()
        .join("fallow-audit-base-cache-0123456789abcdef-scope-fedcba9876543210");
    std::fs::create_dir_all(&entry).unwrap();

    record_last_used(&entry, &owner);
    let last_used = reusable_worktree_last_used_path(&entry);
    let old_mtime = SystemTime::now() - Duration::from_hours(48);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&last_used)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();

    touch_last_used(&entry);

    assert_eq!(read_last_used_owner(&entry), Some(owner));
    let updated_mtime = last_used_mtime(&entry).expect("updated mtime");
    assert!(
        updated_mtime > old_mtime,
        "touch_last_used must advance mtime while preserving owner bytes",
    );
}

#[cfg(unix)]
#[test]
fn untrusted_overlays_sidecar_falls_back_to_non_reusable_worktree() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let main_repo = tmp.path().join("main-repo");
    let linked_wt = tmp.path().join("linked-wt");
    init_fixture_repo(&main_repo);
    add_linked_worktree(&main_repo, &linked_wt, "feature");

    std::fs::create_dir_all(main_repo.join("node_modules/from-w1")).expect("w1 nm");
    std::fs::write(
        main_repo.join("node_modules/from-w1/index.js"),
        "export const w1 = 1;\n",
    )
    .expect("w1 dep");
    std::fs::create_dir_all(linked_wt.join("node_modules/from-w2")).expect("w2 nm");
    std::fs::write(
        linked_wt.join("node_modules/from-w2/index.js"),
        "export const w2 = 2;\n",
    )
    .expect("w2 dep");

    let base_sha = git_rev_parse(&main_repo, "HEAD").expect("HEAD sha");
    let first =
        BaseWorktree::reuse_or_create(&main_repo, &base_sha, &[]).expect("W1 creates shared cache");
    let shared_path = first.path().to_path_buf();
    assert!(shared_path.join("node_modules/from-w1/index.js").is_file());
    drop(first);

    let overlays_path = reusable_worktree_overlays_path(&shared_path);

    // Case 1: `.overlays` is replaced with a directory (untrusted).
    std::fs::remove_file(&overlays_path).unwrap();
    std::fs::create_dir(&overlays_path).unwrap();

    assert!(
        BaseWorktree::reuse_or_create(&linked_wt, &base_sha, &[]).is_none(),
        "W2 must not silently reuse W1's cache when .overlays is a directory",
    );
    assert!(
        overlays_path.is_dir(),
        "W1's untrusted .overlays entry must not be overwritten",
    );
    assert!(
        shared_path.join("node_modules/from-w1/index.js").is_file(),
        "W1's overlay tree must remain undisturbed",
    );

    // BaseWorktree::create must fall back cleanly to a non-reusable worktree with W2's overlays.
    let fallback = BaseWorktree::create(&linked_wt, "HEAD", Some(&base_sha), &[])
        .expect("W2 falls back to non-reusable worktree");
    assert_ne!(fallback.path(), shared_path.as_path());
    assert!(
        fallback
            .path()
            .join("node_modules/from-w2/index.js")
            .is_file()
    );
    assert!(!fallback.path().join("node_modules/from-w1").exists());
    drop(fallback);

    // Case 2: `.overlays` is replaced with a symlink to an external file.
    std::fs::remove_dir(&overlays_path).unwrap();
    let target = tmp.path().join("overlays-symlink-target");
    std::fs::write(&target, "untouched\n").unwrap();
    std::os::unix::fs::symlink(&target, &overlays_path).unwrap();

    assert!(
        BaseWorktree::reuse_or_create(&linked_wt, &base_sha, &[]).is_none(),
        "W2 must not silently reuse W1's cache when .overlays is a symlink",
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");
    assert!(
        shared_path.join("node_modules/from-w1/index.js").is_file(),
        "W1's overlay tree must remain undisturbed when .overlays is a symlink",
    );

    std::fs::remove_file(&overlays_path).unwrap();
    let _ = remove_reusable_audit_caches(&main_repo, false);
}
