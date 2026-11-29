use super::*;

fn git(repo: &Path, args: &[&str]) -> String {
    let mut command = fallow_engine::git_fixture::fixture_git_command(repo);
    command.args(args);
    let output = command.output().expect("git should run");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git output should be UTF-8")
}

fn init_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "test fixture",
        ],
    );
    repo
}

fn register(repo: &Path, path: &Path) -> PathBuf {
    git(
        repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            path.to_str().unwrap(),
            "HEAD",
        ],
    );
    parse_worktree_gitdir(&std::fs::read_to_string(path.join(".git")).unwrap()).unwrap()
}

fn assert_unavailable_registration_preserved(repo: &Path, path: &Path, admin: &Path) {
    let listing = git(repo, &["worktree", "list", "--porcelain"]);
    assert!(
        listing.lines().any(|line| line
            .strip_prefix("worktree ")
            .is_some_and(|entry| paths_equal(Path::new(entry), path))),
        "unrelated unavailable worktree must stay registered: {listing}"
    );
    assert!(
        admin.join("gitdir").is_file(),
        "unrelated admin entry must remain available for repair"
    );
}

#[test]
fn legacy_cache_cleanup_preserves_unrelated_unavailable_registration() {
    assert_legacy_cache_cleanup_preserves_unrelated_registration(false);
}

#[test]
fn missing_legacy_cache_cleanup_preserves_unrelated_unavailable_registration() {
    assert_legacy_cache_cleanup_preserves_unrelated_registration(true);
}

#[test]
fn missing_legacy_cache_cleanup_reports_failed_git_removal() {
    let temp = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let repo = init_repo(temp.path());
    let candidate = temp.path().join("fallow-audit-base-cache-locked");
    let admin = register(&repo, &candidate);
    git(&repo, &["worktree", "lock", candidate.to_str().unwrap()]);
    std::fs::rename(&candidate, temp.path().join("parked-locked-cache")).unwrap();

    let applied = sweep_reusable_caches_with_report(
        &repo,
        None,
        temp.path(),
        SweepMode::Apply,
        SweepSizes::Skip,
        SweepScope::All,
    );

    assert!(
        applied
            .entries
            .iter()
            .any(|entry| entry.path.file_name() == candidate.file_name()
                && entry.disposition == SweepDisposition::RemoveFailed),
        "a failed targeted Git removal must not be reported as reclamation"
    );
    assert_unavailable_registration_preserved(&repo, &candidate, &admin);
    assert!(
        admin.join("locked").is_file(),
        "Git's worktree lock must remain"
    );
}

fn assert_legacy_cache_cleanup_preserves_unrelated_registration(missing: bool) {
    let temp = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let repo = init_repo(temp.path());
    let candidate = temp.path().join("fallow-audit-base-cache-legacy-owned");
    let owned_admin = register(&repo, &candidate);
    if missing {
        std::fs::rename(&candidate, temp.path().join("parked-owned-cache")).unwrap();
    }
    let unrelated = temp.path().join("user-worktree");
    let unrelated_admin = register(&repo, &unrelated);
    let parked = temp.path().join("parked-user-worktree");
    std::fs::rename(&unrelated, &parked).unwrap();
    assert_unavailable_registration_preserved(&repo, &unrelated, &unrelated_admin);

    let dry_run = sweep_reusable_caches_with_report(
        &repo,
        None,
        temp.path(),
        SweepMode::DryRun,
        SweepSizes::Skip,
        SweepScope::All,
    );
    assert!(
        dry_run
            .entries
            .iter()
            .any(|entry| entry.path.file_name() == candidate.file_name()
                && entry.disposition == SweepDisposition::ReclaimedLegacyRegistered)
    );
    assert!(
        owned_admin.is_dir() && candidate.is_dir() != missing,
        "dry run must preserve the owned registration and contents"
    );
    assert!(
        !reusable_worktree_lock_path(&candidate).exists(),
        "dry run must not create sidecars"
    );
    assert_unavailable_registration_preserved(&repo, &unrelated, &unrelated_admin);

    let applied = sweep_reusable_caches_with_report(
        &repo,
        None,
        temp.path(),
        SweepMode::Apply,
        SweepSizes::Skip,
        SweepScope::All,
    );
    assert!(
        applied
            .entries
            .iter()
            .any(|entry| entry.path.file_name() == candidate.file_name()
                && entry.disposition == SweepDisposition::ReclaimedLegacyRegistered)
    );
    assert!(
        !candidate.exists() && !owned_admin.exists(),
        "owned legacy cache must be removed and deregistered"
    );
    assert_unavailable_registration_preserved(&repo, &unrelated, &unrelated_admin);
    assert!(
        parked.join(".git").is_file(),
        "parked user contents must remain"
    );
}

#[test]
fn legacy_orphan_cleanup_preserves_unrelated_unavailable_registration() {
    const DEAD_PID: u32 = 99_999_998;
    assert!(!process_is_alive(DEAD_PID));
    let temp = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let repo = init_repo(temp.path());
    let candidate = temp
        .path()
        .join(format!("fallow-audit-base-{DEAD_PID}-1-0"));
    let owned_admin = register(&repo, &candidate);
    let missing = temp
        .path()
        .join(format!("fallow-audit-base-{DEAD_PID}-2-0"));
    let missing_admin = register(&repo, &missing);
    std::fs::rename(&missing, temp.path().join("parked-owned-worktree")).unwrap();
    let unrelated = temp.path().join("user-worktree");
    let unrelated_admin = register(&repo, &unrelated);
    let parked = temp.path().join("parked-user-worktree");
    std::fs::rename(&unrelated, &parked).unwrap();
    assert_unavailable_registration_preserved(&repo, &unrelated, &unrelated_admin);

    sweep_orphan_audit_worktrees_in(&repo, temp.path(), std::time::Duration::ZERO);

    assert!(
        !candidate.exists() && !owned_admin.exists(),
        "owned dead-process worktree must be removed and deregistered"
    );
    assert!(
        !missing_admin.exists(),
        "an unavailable owned dead-process worktree must still be deregistered"
    );
    assert_unavailable_registration_preserved(&repo, &unrelated, &unrelated_admin);
    assert!(
        parked.join(".git").is_file(),
        "parked user contents must remain"
    );
}

#[test]
fn deregistration_rejects_admin_entry_from_another_repository() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = init_repo(temp.path());
    let other_root = temp.path().join("other");
    std::fs::create_dir(&other_root).unwrap();
    let other_repo = init_repo(&other_root);
    let candidate = temp.path().join("fallow-audit-base-cache-other-repo");
    let other_admin = register(&other_repo, &candidate);
    let original = std::fs::read(candidate.join(".git")).unwrap();

    assert!(
        unregister_legacy_worktree_checked(&repo, &candidate).is_err(),
        "a correctly named admin entry in another repository must be rejected"
    );
    assert_eq!(std::fs::read(candidate.join(".git")).unwrap(), original);
    assert!(
        other_admin.join("gitdir").is_file(),
        "another repository's admin entry must survive"
    );

    unregister_legacy_worktree_checked(&other_repo, &candidate).unwrap();
    assert!(
        !other_admin.exists(),
        "the owning repository can deregister its entry"
    );
    assert_eq!(
        std::fs::read_to_string(candidate.join(".git")).unwrap(),
        unregistered_gitdir_stub(&candidate)
    );
}

#[test]
fn deregistration_rejects_admin_entry_with_another_worktree_backlink() {
    let temp = tempfile::TempDir::new().unwrap();
    let repo = init_repo(temp.path());
    let candidate = temp.path().join("fallow-audit-base-cache-candidate");
    let candidate_admin = register(&repo, &candidate);
    let other = temp.path().join("fallow-audit-base-cache-other");
    let other_admin = register(&repo, &other);
    let other_gitfile = std::fs::read(other.join(".git")).unwrap();
    std::fs::write(candidate.join(".git"), &other_gitfile).unwrap();

    assert!(
        unregister_legacy_worktree_checked(&repo, &candidate).is_err(),
        "an admin entry must link back to the selected worktree"
    );
    assert_eq!(
        std::fs::read(candidate.join(".git")).unwrap(),
        other_gitfile
    );
    assert!(
        candidate_admin.join("gitdir").is_file() && other_admin.join("gitdir").is_file(),
        "neither registration may be removed through the forged pointer"
    );

    unregister_legacy_worktree_checked(&repo, &other).unwrap();
    assert!(
        !other_admin.exists(),
        "the matching backlink allows owned deregistration"
    );
    assert!(
        candidate_admin.join("gitdir").is_file(),
        "the separate admin entry must remain"
    );
}

/// A process that opened the lock file before a sweep unlinked it can still
/// win the flock on the unlinked inode. The acquirer must see that its fd no
/// longer names the file at the path, or two processes hold the lock for one
/// cache path at once.
#[cfg(unix)]
#[test]
fn lock_acquirer_rejects_an_unlinked_lock_inode() {
    let tmp = tempfile::TempDir::new().unwrap();
    let cache_path = tmp
        .path()
        .join("fallow-audit-base-cache-0123456789abcdef-root-0123456789abcdef");
    let lock_path = reusable_worktree_lock_path(&cache_path);
    let stale = open_or_create_owned_sidecar(&lock_path).unwrap();
    assert!(lock_file_is_current(&stale, &lock_path));

    let sweep = ReusableWorktreeLock::try_acquire(&cache_path, "test").unwrap();
    assert!(sweep.remove_lock_file().unwrap());
    assert!(!lock_path.exists());
    drop(sweep);

    stale.try_lock().unwrap();
    assert!(
        !lock_file_is_current(&stale, &lock_path),
        "a flock on an unlinked inode must not count as the cache lock",
    );
    let fresh = ReusableWorktreeLock::try_acquire(&cache_path, "test")
        .expect("a new acquirer creates a new lock file");
    assert!(lock_file_is_current(&fresh.file, &lock_path));
    assert!(
        !lock_file_is_current(&stale, &lock_path),
        "the stale fd must not match the new lock file either",
    );
}

#[cfg(unix)]
#[test]
fn remove_lock_file_keeps_a_lock_file_that_replaced_the_held_one() {
    let tmp = tempfile::TempDir::new().unwrap();
    let cache_path = tmp
        .path()
        .join("fallow-audit-base-cache-0123456789abcdef-root-0123456789abcdef");
    let lock_path = reusable_worktree_lock_path(&cache_path);
    let held = ReusableWorktreeLock::try_acquire(&cache_path, "test").unwrap();
    std::fs::remove_file(&lock_path).unwrap();
    std::fs::write(&lock_path, "").unwrap();

    assert!(!held.remove_lock_file().unwrap());
    assert!(
        lock_path.exists(),
        "only the held inode may be unlinked, never a newer lock file",
    );
}

fn commit_file(repo: &Path, name: &str, body: &str) -> String {
    let file = repo.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, body).unwrap();
    git(repo, &["add", "."]);
    git(
        repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            name,
        ],
    );
    fallow_engine::repo_refs::head_sha(repo)
        .unwrap()
        .expect("the commit is HEAD")
}

/// The audit cache key holds the SHA that the base ref named when the key
/// was computed. When another process holds the reusable snapshot, the
/// fallback snapshot must check out that SHA, not the ref again, because the
/// ref can move in between and the result is cached under the key.
#[test]
fn fallback_snapshot_checks_out_the_requested_sha_when_the_ref_moved() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = init_repo(tmp.path());
    let base_sha = commit_file(&repo, "src/old.ts", "export const old = 1;\n");
    let moved_sha = commit_file(&repo, "src/new.ts", "export const moved = 2;\n");
    assert_ne!(base_sha, moved_sha);

    let reusable = reusable_audit_worktree_path(&repo);
    ensure_snapshot_dir().unwrap();
    let held = ReusableWorktreeLock::try_acquire(&reusable, "test")
        .expect("the test holds the reusable snapshot lock");

    let worktree = BaseWorktree::create(&repo, "HEAD", Some(&base_sha), &[])
        .expect("the fallback snapshot is created");
    assert_ne!(worktree.path(), reusable.as_path());
    assert!(
        worktree.path().join("src/old.ts").is_file(),
        "the snapshot holds the files of the requested SHA",
    );
    assert!(
        !worktree.path().join("src/new.ts").exists(),
        "the snapshot must not hold files of the commit that the ref moved to",
    );
    drop(worktree);
    drop(held);
}

/// A removal that stops inside the directory delete (an I/O error, or an
/// interrupt) must not leave a readiness sidecar that names the partial
/// directory as a complete snapshot.
#[cfg(unix)]
#[test]
fn failed_cache_removal_does_not_leave_the_snapshot_ready() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::TempDir::new().unwrap();
    let repo = init_repo(tmp.path());
    let base_sha = commit_file(&repo, "pkg/index.ts", "export const a = 1;\n");

    let worktree = BaseWorktree::create(&repo, "HEAD", Some(&base_sha), &[])
        .expect("the reusable snapshot is created");
    let path = worktree.path().to_path_buf();
    drop(worktree);
    let identity = reusable_snapshot_identity(&repo, &base_sha);
    assert!(reusable_audit_worktree_is_ready(&path, &identity));

    let locked_dir = path.join("pkg");
    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let probe = locked_dir.join(".probe");
    if std::fs::write(&probe, "").is_ok() {
        // The test runs with rights that ignore directory modes.
        let _ = std::fs::remove_file(&probe);
        std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = remove_reusable_cache_entry_locked(&repo, &path);
        return;
    }

    let held = ReusableWorktreeLock::try_acquire(&path, "test").unwrap();
    let removal = remove_reusable_cache_entry_locked(&repo, &path);
    drop(held);
    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(removal.is_err(), "the directory delete fails in this test");
    assert!(
        !reusable_audit_worktree_is_ready(&path, &identity),
        "a partly removed snapshot must not count as ready",
    );
    remove_reusable_cache_entry_locked(&repo, &path).unwrap();
}
