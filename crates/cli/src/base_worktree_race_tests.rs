//! Cross-process races of the reusable audit cache, run in a fixed order.
//! A race hook acts as the second process at one pause point. Two open file
//! descriptions in one process contend for a flock like two processes do.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use super::race_points::install_race_hook;
use super::*;

const DAY: Duration = Duration::from_hours(24);

fn cache_path(dir: &Path) -> PathBuf {
    dir.join("fallow-audit-base-cache-0123456789abcdef-root-0123456789abcdef")
}

/// A removable cache entry whose `.last-used` sidecar names `owner` and is
/// `age` old.
fn aged_entry(dir: &Path, owner: &Path, age: Duration) -> PathBuf {
    let path = cache_path(dir);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("index.ts"), "export const v = 1;\n").unwrap();
    std::fs::write(reusable_worktree_sha_path(&path), "abc\n").unwrap();
    record_last_used(&path, owner);
    std::fs::OpenOptions::new()
        .write(true)
        .open(reusable_worktree_last_used_path(&path))
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
    path
}

/// Run `action` the first time the code reaches `point` for `path`.
fn once_at(
    point: RacePoint,
    path: PathBuf,
    action: impl FnOnce() + 'static,
) -> (race_points::HookGuard, Rc<Cell<bool>>) {
    let fired = Rc::new(Cell::new(false));
    let seen = Rc::clone(&fired);
    let mut action = Some(action);
    let guard = install_race_hook(move |at, at_path| {
        if at == point
            && at_path == path
            && let Some(action) = action.take()
        {
            action();
            seen.set(true);
        }
    });
    (guard, fired)
}

/// Two processes find no lock file and both try to create it. The loser of
/// the create must open the winner's file, not fall back to a slow
/// non-reusable worktree.
#[test]
fn lock_acquirer_that_loses_the_create_race_opens_the_existing_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let cache = cache_path(tmp.path());
    let lock_path = reusable_worktree_lock_path(&cache);
    let winner_path = lock_path.clone();
    let (_guard, fired) = once_at(RacePoint::SidecarProbed, lock_path.clone(), move || {
        open_or_create_owned_sidecar(&winner_path).unwrap();
    });

    let lock = ReusableWorktreeLock::try_acquire(&cache, "test");

    assert!(fired.get(), "the race window was not reached");
    assert!(
        lock.is_some(),
        "losing the create race must not give up the lock"
    );
    assert!(lock_path.is_file());
}

/// A sweep unlinks the lock file after an acquirer probed it and before it
/// opens it. The acquirer must create a new lock file, not give up.
#[test]
fn lock_acquirer_recreates_a_lock_file_unlinked_after_the_probe() {
    let tmp = tempfile::TempDir::new().unwrap();
    let cache = cache_path(tmp.path());
    let lock_path = reusable_worktree_lock_path(&cache);
    open_or_create_owned_sidecar(&lock_path).unwrap();
    let unlinked = lock_path.clone();
    let (_guard, fired) = once_at(RacePoint::SidecarProbed, lock_path.clone(), move || {
        std::fs::remove_file(&unlinked).unwrap();
    });

    let lock = ReusableWorktreeLock::try_acquire(&cache, "test");

    assert!(fired.get(), "the race window was not reached");
    assert!(
        lock.is_some(),
        "an unlinked lock file must not make the acquirer give up"
    );
    assert!(lock_path.is_file());
}

/// The race of #4021, run through `try_acquire`: a sweep locks, unlinks and
/// releases the lock file between the open and the flock of an acquirer. The
/// acquirer must not count its flock on the unlinked inode as the lock.
#[cfg(unix)]
#[test]
fn lock_acquirer_never_holds_a_flock_on_an_unlinked_inode() {
    let tmp = tempfile::TempDir::new().unwrap();
    let cache = cache_path(tmp.path());
    let lock_path = reusable_worktree_lock_path(&cache);
    open_or_create_owned_sidecar(&lock_path).unwrap();
    let sweep_cache = cache.clone();
    let (_guard, fired) = once_at(RacePoint::LockOpened, lock_path.clone(), move || {
        let sweep = ReusableWorktreeLock::try_acquire(&sweep_cache, "sweep").unwrap();
        assert!(sweep.remove_lock_file().unwrap());
    });

    let lock = ReusableWorktreeLock::try_acquire(&cache, "test").expect("the acquirer retries");

    assert!(fired.get(), "the race window was not reached");
    assert!(lock_file_is_current(&lock.file, &lock_path));
    assert!(
        ReusableWorktreeLock::try_acquire(&cache, "other").is_none(),
        "a second acquirer must see the lock as held",
    );
}

/// An audit uses an entry after the sweep found it too old and before the
/// sweep takes its lock. The sweep must keep the entry the audit just used.
#[test]
fn sweep_keeps_an_entry_used_after_the_age_decision() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let path = aged_entry(tmp.path(), &repo, 40 * DAY);
    let audit_path = path.clone();
    let audit_owner = repo.clone();
    let (_guard, fired) = once_at(RacePoint::RemovalDecided, path.clone(), move || {
        record_last_used(&audit_path, &audit_owner);
    });

    let disposition = reclaim_aged_cache_entry(&repo, &path, 30 * DAY, SystemTime::now());

    assert!(fired.get(), "the race window was not reached");
    assert_eq!(disposition, SweepDisposition::KeptFresh);
    assert!(path.is_dir(), "the entry the audit just used must stay");
}

/// A foreign entry whose owner is gone is reclaimed outright when age GC is
/// off. When an audit of a live owner uses the entry after that decision,
/// the sweep must keep it.
#[test]
fn sweep_keeps_a_dead_owner_entry_that_a_live_owner_used_after_the_decision() {
    let tmp = tempfile::TempDir::new().unwrap();
    let sweeping_repo = tmp.path().join("sweeping");
    let live_owner = tmp.path().join("live");
    std::fs::create_dir(&sweeping_repo).unwrap();
    std::fs::create_dir(&live_owner).unwrap();
    let path = aged_entry(tmp.path(), &tmp.path().join("deleted"), DAY);
    let audit_path = path.clone();
    let (_guard, fired) = once_at(RacePoint::RemovalDecided, path.clone(), move || {
        record_last_used(&audit_path, &live_owner);
    });

    let disposition = reclaim_foreign_cache_entry(&sweeping_repo, &path, None, SystemTime::now());

    assert!(fired.get(), "the race window was not reached");
    assert_eq!(disposition, SweepDisposition::KeptFresh);
    assert!(path.is_dir(), "the entry the audit just used must stay");
}

/// Without a race the same sweeps still remove the entries.
#[test]
fn sweep_removes_an_aged_entry_that_nobody_used_after_the_decision() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let path = aged_entry(tmp.path(), &repo, 40 * DAY);

    let disposition = reclaim_aged_cache_entry(&repo, &path, 30 * DAY, SystemTime::now());

    assert_eq!(disposition, SweepDisposition::ReclaimedAged);
    assert!(!path.exists());
}

/// A concurrent builder writes a live owner's `.last-used` while a foreign
/// sweep acquires the lock to seed a missing sidecar. Under the lock the
/// sweep sees the live owner and keeps the entry without overwriting it.
#[test]
fn foreign_sweep_seed_rechecks_live_owner_under_lock() {
    let tmp = tempfile::TempDir::new().unwrap();
    let sweeping_repo = tmp.path().join("sweeping");
    let live_owner = tmp.path().join("live-owner");
    std::fs::create_dir(&sweeping_repo).unwrap();
    std::fs::create_dir(&live_owner).unwrap();
    let path = cache_path(tmp.path());
    std::fs::create_dir_all(&path).unwrap();
    let lock_path = reusable_worktree_lock_path(&path);
    let builder_path = path.clone();
    let builder_owner = live_owner.clone();
    let (_guard, fired) = once_at(RacePoint::LockOpened, lock_path, move || {
        record_last_used(&builder_path, &builder_owner);
    });

    let disposition =
        reclaim_foreign_cache_entry(&sweeping_repo, &path, Some(30 * DAY), SystemTime::now());

    assert!(fired.get(), "the race window was not reached");
    assert_eq!(disposition, SweepDisposition::KeptOwnerLive);
    assert_eq!(read_last_used_owner(&path), Some(live_owner));
}

/// A concurrent audit publishes an aged `.last-used` while an owned sweep
/// acquires the lock to seed a missing sidecar. The sweep releases its lock
/// before delegating to `remove_entry_past_max_age`, avoiding self-contention.
#[test]
fn owned_sweep_seed_releases_lock_before_reclaiming_newly_visible_aged_entry() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let path = cache_path(tmp.path());
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("index.ts"), "export const v = 1;\n").unwrap();
    let lock_path = reusable_worktree_lock_path(&path);
    let writer_path = path.clone();
    let writer_owner = repo.clone();
    let (_guard, fired) = once_at(RacePoint::LockOpened, lock_path, move || {
        record_last_used(&writer_path, &writer_owner);
        std::fs::OpenOptions::new()
            .write(true)
            .open(reusable_worktree_last_used_path(&writer_path))
            .unwrap()
            .set_modified(SystemTime::now() - 40 * DAY)
            .unwrap();
    });

    let disposition = reclaim_aged_cache_entry(&repo, &path, 30 * DAY, SystemTime::now());

    assert!(fired.get(), "the race window was not reached");
    assert_eq!(disposition, SweepDisposition::ReclaimedAged);
    assert!(!path.exists());
}
