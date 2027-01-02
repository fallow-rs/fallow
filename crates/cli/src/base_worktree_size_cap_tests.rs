use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::super::{SweepEntry, reusable_worktree_last_used_path, reusable_worktree_sha_path};
use super::*;

const MB: u64 = 1024 * 1024;

/// Build a cache entry with a `.size` sidecar and a `.last-used` sidecar that
/// is `age_days` old. The directory holds one small file, so a test can tell
/// a sidecar read from a walk.
fn cache_entry(dir: &Path, name: &str, recorded_size: Option<u64>, age_days: u64) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("index.ts"), "export const v = 1;\n").unwrap();
    std::fs::write(reusable_worktree_sha_path(&path), "abc\n").unwrap();
    if let Some(size) = recorded_size {
        std::fs::write(reusable_worktree_size_path(&path), format!("{size}\n")).unwrap();
    }
    let last_used = reusable_worktree_last_used_path(&path);
    std::fs::write(&last_used, "").unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&last_used)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(age_days * 86_400))
        .unwrap();
    path
}

fn kept(path: &Path, pass: SweepPass) -> SweepEntry {
    SweepEntry {
        path: path.to_path_buf(),
        pass,
        disposition: SweepDisposition::KeptFresh,
        age_days: None,
        owner_root: None,
        size_bytes: None,
    }
}

fn report_of(entries: Vec<SweepEntry>) -> SweepReport {
    SweepReport {
        entries,
        removed: 0,
    }
}

fn disposition_of(report: &SweepReport, path: &Path) -> SweepDisposition {
    report
        .entries
        .iter()
        .find(|entry| entry.path == path)
        .unwrap()
        .disposition
}

#[test]
fn least_recently_used_entries_go_first_until_the_rest_fits() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let current = cache_entry(tmp.path(), "current", Some(6 * MB), 0);
    let recent = cache_entry(tmp.path(), "recent", Some(3 * MB), 1);
    let large_old = cache_entry(tmp.path(), "large-old", Some(4 * MB), 2);
    let small_oldest = cache_entry(tmp.path(), "small-oldest", Some(MB), 3);
    let mut report = report_of(vec![
        kept(&large_old, SweepPass::Owned),
        kept(&current, SweepPass::Owned),
        kept(&small_oldest, SweepPass::Legacy),
        kept(&recent, SweepPass::Owned),
    ]);

    apply_size_cap_with_current(
        &repo,
        &current,
        &mut report,
        Some(10 * MB),
        SweepMode::Apply,
    );

    assert_eq!(
        disposition_of(&report, &current),
        SweepDisposition::KeptFresh
    );
    assert_eq!(
        disposition_of(&report, &recent),
        SweepDisposition::KeptFresh
    );
    assert_eq!(
        disposition_of(&report, &small_oldest),
        SweepDisposition::ReclaimedOverCapacity,
        "the oldest entry goes first, also when it is small",
    );
    assert_eq!(
        disposition_of(&report, &large_old),
        SweepDisposition::ReclaimedOverCapacity
    );
    assert_eq!(report.removed, 2);
    assert!(current.is_dir() && recent.is_dir());
    assert!(!large_old.exists() && !small_oldest.exists());
    assert!(!reusable_worktree_size_path(&large_old).exists());
    assert!(!reusable_worktree_last_used_path(&large_old).exists());
}

#[test]
fn the_current_entry_stays_when_it_alone_exceeds_the_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let current = cache_entry(tmp.path(), "current", Some(50 * MB), 5);
    let other = cache_entry(tmp.path(), "other", Some(MB), 0);
    let mut report = report_of(vec![
        kept(&current, SweepPass::Owned),
        kept(&other, SweepPass::Owned),
    ]);

    apply_size_cap_with_current(
        tmp.path(),
        &current,
        &mut report,
        Some(10 * MB),
        SweepMode::Apply,
    );

    assert!(current.is_dir());
    assert_eq!(
        disposition_of(&report, &current),
        SweepDisposition::KeptFresh
    );
    assert_eq!(
        disposition_of(&report, &other),
        SweepDisposition::ReclaimedOverCapacity
    );
}

#[test]
fn foreign_and_non_kept_entries_never_count_or_go() {
    let tmp = tempfile::tempdir().unwrap();
    let current = tmp.path().join("current-missing");
    let foreign = cache_entry(tmp.path(), "foreign", Some(50 * MB), 9);
    let owner_live = cache_entry(tmp.path(), "owner-live", Some(50 * MB), 9);
    let mut live_entry = kept(&owner_live, SweepPass::Owned);
    live_entry.disposition = SweepDisposition::KeptOwnerLive;
    let mut report = report_of(vec![kept(&foreign, SweepPass::Foreign), live_entry]);

    apply_size_cap_with_current(
        tmp.path(),
        &current,
        &mut report,
        Some(MB),
        SweepMode::Apply,
    );

    assert!(foreign.is_dir() && owner_live.is_dir());
    assert_eq!(
        disposition_of(&report, &foreign),
        SweepDisposition::KeptFresh
    );
    assert_eq!(
        disposition_of(&report, &owner_live),
        SweepDisposition::KeptOwnerLive
    );
    assert_eq!(report.removed, 0);
}

#[test]
fn dry_run_reports_the_removal_and_keeps_the_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let current = tmp.path().join("current-missing");
    let entry = cache_entry(tmp.path(), "entry", Some(5 * MB), 3);
    let mut report = report_of(vec![kept(&entry, SweepPass::Owned)]);

    apply_size_cap_with_current(
        tmp.path(),
        &current,
        &mut report,
        Some(MB),
        SweepMode::DryRun,
    );

    assert!(entry.is_dir());
    assert!(reusable_worktree_size_path(&entry).exists());
    assert_eq!(
        disposition_of(&report, &entry),
        SweepDisposition::ReclaimedOverCapacity
    );
    assert_eq!(report.entries[0].size_bytes, Some(5 * MB));
}

#[test]
fn a_zero_cap_disables_size_reclaim() {
    let tmp = tempfile::tempdir().unwrap();
    let entry = cache_entry(tmp.path(), "entry", Some(5 * MB), 3);
    let mut report = report_of(vec![kept(&entry, SweepPass::Owned)]);
    let disabled = ResolvedCacheMaxSize::from_mb(0, CacheLimitSource::Config);
    assert_eq!(disabled.max_bytes, None);

    apply_size_cap_with_current(
        tmp.path(),
        &tmp.path().join("current-missing"),
        &mut report,
        disabled.max_bytes,
        SweepMode::Apply,
    );

    assert!(entry.is_dir());
    assert_eq!(disposition_of(&report, &entry), SweepDisposition::KeptFresh);
}

#[test]
fn an_entry_without_a_size_sidecar_is_measured_and_seeded() {
    let tmp = tempfile::tempdir().unwrap();
    let entry = cache_entry(tmp.path(), "entry", None, 3);
    let mut report = report_of(vec![kept(&entry, SweepPass::Owned)]);

    apply_size_cap_with_current(
        tmp.path(),
        &tmp.path().join("current-missing"),
        &mut report,
        Some(MB),
        SweepMode::Apply,
    );

    assert!(entry.is_dir(), "a small entry fits the cap");
    assert_eq!(read_entry_size(&entry), Some(20));
}

#[test]
fn a_malformed_size_sidecar_reads_as_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let entry = cache_entry(tmp.path(), "entry", None, 0);
    std::fs::write(reusable_worktree_size_path(&entry), "not a number\n").unwrap();
    assert_eq!(read_entry_size(&entry), None);
    std::fs::write(reusable_worktree_size_path(&entry), "1".repeat(64)).unwrap();
    assert_eq!(read_entry_size(&entry), None);
}

#[test]
fn record_entry_size_counts_the_sibling_cache_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let entry = cache_entry(tmp.path(), "entry", None, 0);
    let sibling = fallow_engine::repo_refs::reusable_worktree_cache_dir(&entry);
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join("cache.bin"), vec![0u8; 100]).unwrap();

    assert_eq!(record_entry_size(&entry), Some(120));
    assert_eq!(
        read_entry_size(&entry),
        Some(20),
        "the sidecar records the tree; the sweep measures the growing `.cache` sibling",
    );
}

#[test]
fn the_config_key_sets_the_cap_and_a_flag_wins_over_it() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{ "audit": { "cacheMaxSizeMb": 7 } }"#,
    )
    .unwrap();

    let from_config = super::super::limits::resolve_cache_limits_with_env(
        tmp.path(),
        None,
        false,
        super::super::CacheLimitFlags::default(),
        |_| None,
    );
    assert_eq!(from_config.size.mb, 7);
    assert_eq!(from_config.size.source, CacheLimitSource::Config);
    assert_eq!(from_config.size.max_bytes, Some(7 * MB));

    let from_env = super::super::limits::resolve_cache_limits_with_env(
        tmp.path(),
        None,
        false,
        super::super::CacheLimitFlags::default(),
        |name| (name == AUDIT_CACHE_MAX_SIZE_ENV).then(|| "12".to_owned()),
    );
    assert_eq!(from_env.size.mb, 12);
    assert_eq!(from_env.size.source, CacheLimitSource::Env);
    assert_eq!(from_env.size.max_bytes, Some(12 * MB));

    let from_flag = super::super::limits::resolve_cache_limits_with_env(
        tmp.path(),
        None,
        false,
        super::super::CacheLimitFlags {
            max_age_days: None,
            max_size_mb: Some(0),
        },
        |name| (name == AUDIT_CACHE_MAX_SIZE_ENV).then(|| "12".to_owned()),
    );
    assert_eq!(from_flag.size.source, CacheLimitSource::Flag);
    assert_eq!(from_flag.size.max_bytes, None);
}

#[test]
fn the_default_cap_applies_without_a_setting() {
    let tmp = tempfile::tempdir().unwrap();
    let limits = super::super::limits::resolve_cache_limits_with_env(
        tmp.path(),
        None,
        false,
        super::super::CacheLimitFlags::default(),
        |_| None,
    );
    assert_eq!(limits.size.mb, DEFAULT_AUDIT_CACHE_MAX_SIZE_MB);
    assert_eq!(limits.size.source, CacheLimitSource::Default);
}

#[test]
fn growth_of_the_cache_sibling_after_the_build_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let entry = cache_entry(tmp.path(), "entry", Some(10), 1);
    let sibling = fallow_engine::repo_refs::reusable_worktree_cache_dir(&entry);
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join("cache.bin"), vec![0u8; 500]).unwrap();
    let mut report = report_of(vec![kept(&entry, SweepPass::Owned)]);

    apply_size_cap_with_current(
        tmp.path(),
        &tmp.path().join("current-missing"),
        &mut report,
        Some(100),
        SweepMode::Apply,
    );

    assert!(!entry.exists());
    assert_eq!(report.entries[0].size_bytes, Some(510));
}

#[test]
fn the_current_entry_matches_through_a_non_canonical_path() {
    let tmp = tempfile::tempdir().unwrap();
    let current = cache_entry(tmp.path(), "current", Some(50 * MB), 5);
    std::fs::create_dir_all(tmp.path().join("other-dir")).unwrap();
    let spelled = tmp.path().join("other-dir").join("..").join("current");
    let mut report = report_of(vec![kept(&current, SweepPass::Owned)]);

    apply_size_cap_with_current(
        tmp.path(),
        &spelled,
        &mut report,
        Some(MB),
        SweepMode::Apply,
    );

    assert!(current.is_dir());
    assert_eq!(
        disposition_of(&report, &current),
        SweepDisposition::KeptFresh
    );
}

#[test]
fn an_entry_that_must_stay_still_counts_toward_the_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let not_owned = cache_entry(tmp.path(), "not-owned", Some(9 * MB), 0);
    let other = cache_entry(tmp.path(), "other", Some(2 * MB), 1);
    let mut pinned = kept(&not_owned, SweepPass::Owned);
    pinned.disposition = SweepDisposition::KeptNotOwned;
    let mut report = report_of(vec![pinned, kept(&other, SweepPass::Owned)]);

    apply_size_cap_with_current(
        tmp.path(),
        &tmp.path().join("current-missing"),
        &mut report,
        Some(10 * MB),
        SweepMode::Apply,
    );

    assert!(not_owned.is_dir());
    assert!(!other.exists());
}

#[test]
fn the_audit_sweep_applies_the_cap_to_the_entries_of_the_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let scan_root = tmp.path().join("scan");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&scan_root).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let name = super::super::legacy_root_owned_audit_worktree_path(&repo)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let entry = cache_entry(&scan_root, &name, Some(5 * MB), 1);

    super::super::sweep_old_reusable_caches_in(
        &repo,
        Some(Duration::from_hours(30 * 24)),
        None,
        true,
        &scan_root,
    );
    assert!(entry.is_dir(), "without a cap the fresh entry stays");

    super::super::sweep_old_reusable_caches_in(
        &repo,
        Some(Duration::from_hours(30 * 24)),
        Some(MB),
        true,
        &scan_root,
    );
    assert!(!entry.exists());
    assert!(!reusable_worktree_size_path(&entry).exists());
}

/// An audit uses an over-capacity entry after the cap picked it and before
/// the cap takes its lock. The entry stays, and its report keeps the reason
/// of the age pass.
#[test]
fn size_cap_keeps_an_entry_used_after_the_pick_with_its_age_pass_reason() {
    use super::super::race_points::{RacePoint, install_race_hook};

    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let current = cache_entry(tmp.path(), "current", Some(6 * MB), 0);
    let used = cache_entry(tmp.path(), "used", Some(6 * MB), 3);
    let mut used_entry = kept(&used, SweepPass::Owned);
    used_entry.disposition = SweepDisposition::KeptAgeGcDisabled;
    let mut report = report_of(vec![kept(&current, SweepPass::Owned), used_entry]);
    let stamped = used.clone();
    let _guard = install_race_hook(move |point, path| {
        if point == RacePoint::RemovalDecided && path == stamped {
            super::super::touch_last_used(&stamped);
        }
    });

    apply_size_cap_with_current(
        &repo,
        &current,
        &mut report,
        Some(10 * MB),
        SweepMode::Apply,
    );

    assert!(used.is_dir(), "the entry the audit just used must stay");
    assert_eq!(
        disposition_of(&report, &used),
        SweepDisposition::KeptAgeGcDisabled
    );
    assert_eq!(report.removed, 0);
}

#[test]
fn apply_size_cap_does_not_seed_size_sidecar_for_locked_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let current = tmp.path().join("current-missing");
    let locked = cache_entry(tmp.path(), "locked-entry", None, 0);
    let other = cache_entry(tmp.path(), "other-entry", Some(2 * MB), 2);
    let held = super::super::ReusableWorktreeLock::try_acquire(&locked, "test").unwrap();

    let mut report = report_of(vec![
        kept(&locked, SweepPass::Owned),
        kept(&other, SweepPass::Owned),
    ]);

    apply_size_cap_with_current(
        tmp.path(),
        &current,
        &mut report,
        Some(MB),
        SweepMode::Apply,
    );

    assert!(
        !reusable_worktree_size_path(&locked).exists(),
        "apply_size_cap must not persist .size while an active builder holds the lock",
    );
    assert!(
        !other.exists(),
        "over-capacity unlocked entry is still reclaimed while locked entry is accounted read-only",
    );
    drop(held);
}

#[cfg(unix)]
#[test]
fn write_entry_size_refuses_symlink_sidecar_without_modifying_target() {
    let tmp = tempfile::tempdir().unwrap();
    let entry = cache_entry(tmp.path(), "symlink-size", None, 0);
    let target = tmp.path().join("outside-size-target");
    std::fs::write(&target, "untouched\n").unwrap();
    let size_path = reusable_worktree_size_path(&entry);
    std::os::unix::fs::symlink(&target, &size_path).unwrap();

    write_entry_size(&entry, 1234);

    assert!(
        std::fs::symlink_metadata(&size_path)
            .unwrap()
            .file_type()
            .is_symlink(),
        ".size symlink must not be replaced",
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched\n");
}
