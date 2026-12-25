//! The installed files that a run reads.
//!
//! An audit keeps the result of its base pass in a cache. That result depends
//! on installed files, such as a tsconfig preset or the manifest of a package.
//! A lockfile or a package manager marker does not show an edit of such a
//! file, so the cache entry also names the files that the run read. A
//! recording collects them, and the owner of the cache checks them before it
//! uses the entry (issue #7016).
//!
//! Each record has the path that the reader asked for, not the link target. A
//! link that gets another target then gives other content at that path. A
//! lookup that found no file has no read, so a recording also collects the
//! `extends` lookups of installed tsconfig presets.

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::fs::Metadata;
use std::hash::BuildHasher as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::SystemTime;

use rustc_hash::{FxBuildHasher, FxHashMap};
use xxhash_rust::xxh3::xxh3_64;

/// The number of entries in [`OPEN`], so a read without a recording takes no
/// lock.
static RECORDINGS: AtomicUsize = AtomicUsize::new(0);
static OPEN: RwLock<Vec<Arc<Collection>>> = RwLock::new(Vec::new());

thread_local! {
    static CURRENT_POOL: RefCell<Option<PoolId>> = const { RefCell::new(None) };
}

const READ_SHARDS: usize = 64;

type LookupMap = FxHashMap<(PathBuf, String), Option<PathBuf>>;

/// The identity of one worker pool. Each programmatic run has its own pool, so
/// the pool of a thread tells which run a read belongs to.
///
/// A pool also knows the pool whose thread built it. A run can build a pool for
/// a part of its work, before or after its recording starts, and the reads of
/// that pool belong to the run. Two runs that one outer pool starts are
/// siblings, so neither run has the reads of the other one.
#[derive(Debug, Clone)]
pub struct PoolId(Arc<PoolNode>);

#[derive(Debug)]
struct PoolNode {
    built_by: Option<PoolId>,
}

impl PoolId {
    /// The identity for a pool that the current thread builds.
    #[must_use]
    pub fn for_new_pool() -> Self {
        Self(Arc::new(PoolNode {
            built_by: Self::current(),
        }))
    }

    /// The pool that the current thread works for, if it is known.
    #[must_use]
    pub fn current() -> Option<Self> {
        CURRENT_POOL.with_borrow(Clone::clone)
    }

    /// Mark the current thread as a thread that works only for `pool`.
    pub fn enter(pool: Option<Self>) {
        CURRENT_POOL.set(pool);
    }

    /// True for `run` itself, and for a pool that `run` or a pool below it
    /// built.
    fn works_for(&self, run: &Self) -> bool {
        std::iter::successors(Some(self), |pool| pool.0.built_by.as_ref())
            .any(|pool| Arc::ptr_eq(&pool.0, &run.0))
    }
}

/// The reads and lookups of one open recording.
#[derive(Debug)]
struct Collection {
    /// The pool of the thread that started the recording.
    pool: Option<PoolId>,
    /// The reads by the path that the reader asked for. All worker threads
    /// read the same installed manifests once for each workspace package, so
    /// one lock for all paths would make them wait for each other.
    reads: [Mutex<FxHashMap<PathBuf, SeenRead>>; READ_SHARDS],
    lookups: Mutex<LookupMap>,
    conflict: AtomicBool,
}

/// One path that a reader asked for.
#[derive(Debug, Clone)]
struct SeenRead {
    /// The path of the checkout, or `None` when the file comes from the base
    /// commit.
    place: Option<PathBuf>,
    read: InstalledFileRead,
}

impl SeenRead {
    /// True when a later read of this path gave other content.
    fn conflicts_with(&self, content_hash: u64) -> bool {
        self.place.is_some() && self.read.content_hash != content_hash
    }
}

/// The installed files that a run depends on.
#[derive(Debug, Clone, Default)]
pub struct InstalledReads {
    /// Each file that the run read, by the path that the reader asked for.
    pub files: FxHashMap<PathBuf, InstalledFileRead>,
    /// The resolved target of each `extends` lookup, by the folder of the
    /// config and the specifier. `None` for a lookup that found no file.
    pub lookups: LookupMap,
    /// True when two reads or two lookups gave different results. The run
    /// then depends on two states, and no record describes it.
    pub conflict: bool,
}

/// One installed file, as a read saw it.
#[derive(Debug, Clone)]
pub struct InstalledFileRead {
    /// The metadata of the opened file.
    pub metadata: Metadata,
    /// The time before the read started.
    pub started: SystemTime,
    /// The xxh3 hash of the content.
    pub content_hash: u64,
}

/// Collects the guarded reads of installed files until it is dropped.
///
/// Recordings can overlap in one process. A thread with a known pool adds its
/// reads only to the recordings of that pool and of the pools above it (see
/// [`PoolId`]). This is also true when none of them has an open recording,
/// because the run did not start one yet. A read on another thread goes to
/// every open recording: its run is not known, and a missed read would keep a
/// stale cache entry valid.
#[derive(Debug)]
#[must_use = "the recording stops when this value is dropped"]
pub struct InstalledReadRecording(Arc<Collection>);

impl InstalledReadRecording {
    /// Start to collect for the pool of the current thread. On a thread
    /// without a known pool, the recording collects each read of the process.
    pub fn start() -> Self {
        let collection = Arc::new(Collection::new(PoolId::current()));
        let mut open = write_open();
        open.push(Arc::clone(&collection));
        RECORDINGS.store(open.len(), Ordering::SeqCst);
        drop(open);
        Self(collection)
    }

    /// The reads that this recording collected so far.
    #[must_use]
    pub fn reads(&self) -> InstalledReads {
        self.0.to_reads()
    }
}

impl Drop for InstalledReadRecording {
    fn drop(&mut self) {
        let mut open = write_open();
        open.retain(|collection| !Arc::ptr_eq(collection, &self.0));
        RECORDINGS.store(open.len(), Ordering::SeqCst);
    }
}

/// The reads of the open recording, or `None` when no recording is open or
/// when more than one is open. A host that runs one command for each process
/// can use this without the [`InstalledReadRecording`].
#[must_use]
pub fn recorded_installed_reads() -> Option<InstalledReads> {
    match read_open().as_slice() {
        [collection] => Some(collection.to_reads()),
        _ => None,
    }
}

fn read_open() -> RwLockReadGuard<'static, Vec<Arc<Collection>>> {
    OPEN.read().unwrap_or_else(PoisonError::into_inner)
}

fn write_open() -> RwLockWriteGuard<'static, Vec<Arc<Collection>>> {
    OPEN.write().unwrap_or_else(PoisonError::into_inner)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Each open recording that must have a read of the current thread. See
/// [`InstalledReadRecording`] for the rule.
fn owners() -> Vec<Arc<Collection>> {
    let open = read_open();
    let pool = PoolId::current();
    open.iter()
        // A recording without a pool cannot tell which threads work for it.
        .filter(|collection| match (&pool, &collection.pool) {
            (Some(pool), Some(run)) => pool.works_for(run),
            _ => true,
        })
        .map(Arc::clone)
        .collect()
}

impl Collection {
    fn new(pool: Option<PoolId>) -> Self {
        Self {
            pool,
            reads: [const { Mutex::new(FxHashMap::with_hasher(FxBuildHasher)) }; READ_SHARDS],
            lookups: Mutex::default(),
            conflict: AtomicBool::new(false),
        }
    }

    fn to_reads(&self) -> InstalledReads {
        let mut record = InstalledReads {
            files: FxHashMap::default(),
            lookups: lock(&self.lookups).clone(),
            conflict: self.conflict.load(Ordering::SeqCst),
        };
        for shard in &self.reads {
            for seen in lock(shard).values() {
                let Some(place) = &seen.place else {
                    continue;
                };
                // A path of the checkout and a path of the snapshot can give
                // the same place.
                let known = record
                    .files
                    .entry(place.clone())
                    .or_insert_with(|| seen.read.clone());
                record.conflict |= known.content_hash != seen.read.content_hash;
            }
        }
        record
    }

    fn add_lookup(&self, key: (PathBuf, String), target: Option<PathBuf>) {
        match lock(&self.lookups).entry(key) {
            Entry::Occupied(known) => {
                if *known.get() != target {
                    self.conflict.store(true, Ordering::SeqCst);
                }
            }
            Entry::Vacant(slot) => {
                slot.insert(target);
            }
        }
    }

    /// Compare a read with the known read of `path`. False when the path has
    /// no read yet.
    fn check_known(&self, path: &Path, content_hash: u64) -> bool {
        let conflict = lock(&self.reads[shard_of(path)])
            .get(path)
            .map(|seen| seen.conflicts_with(content_hash));
        if conflict == Some(true) {
            self.conflict.store(true, Ordering::SeqCst);
        }
        conflict.is_some()
    }

    fn add_read(&self, path: &Path, seen: SeenRead) {
        let content_hash = seen.read.content_hash;
        let conflict = lock(&self.reads[shard_of(path)])
            .entry(path.to_path_buf())
            .or_insert(seen)
            .conflicts_with(content_hash);
        if conflict {
            self.conflict.store(true, Ordering::SeqCst);
        }
    }
}

/// True while a recording is open.
#[must_use]
pub fn is_recording() -> bool {
    RECORDINGS.load(Ordering::SeqCst) > 0
}

/// True when `path` has a `node_modules` directory in its text.
#[must_use]
pub fn is_installed_path(path: &Path) -> bool {
    path.components()
        .any(|part| matches!(part, Component::Normal(name) if name == "node_modules"))
}

/// Record the resolved `target` of the `extends` lookup of `specifier` from
/// the folder `config_dir`.
pub fn record_lookup(config_dir: &Path, specifier: &str, target: Option<&Path>) {
    for collection in owners() {
        collection.add_lookup(
            (config_dir.to_path_buf(), specifier.to_owned()),
            target.map(Path::to_path_buf),
        );
    }
}

/// The start time of a read of `path` that [`record`] must get, or `None` when
/// no recording is open or the read opens no installed file. `resolved` is the
/// path that the read opens. Either path can be the one that shows the
/// `node_modules` directory, because both can be links.
pub(crate) fn start_read(path: &Path, resolved: &Path) -> Option<SystemTime> {
    (is_recording() && (is_installed_path(path) || is_installed_path(resolved)))
        .then(SystemTime::now)
}

/// Record one finished read of a file that the reader asked for as `path`.
/// `resolved` is the same path, or the path without links.
pub(crate) fn record(
    path: &Path,
    resolved: &Path,
    metadata: &Metadata,
    started: SystemTime,
    bytes: &[u8],
) {
    let content_hash = xxh3_64(bytes);
    // The place of a path costs more than the rest of the record, so only the
    // first read of a path finds it.
    let mut place = None;
    for collection in owners() {
        if collection.check_known(path, content_hash) {
            continue;
        }
        let place = place
            .get_or_insert_with(|| checkout_place(path, resolved))
            .clone();
        let read = InstalledFileRead {
            metadata: metadata.clone(),
            started,
            content_hash,
        };
        collection.add_read(path, SeenRead { place, read });
    }
}

fn shard_of(path: &Path) -> usize {
    let hash = FxBuildHasher.hash_one(path);
    usize::try_from(hash % READ_SHARDS as u64).unwrap_or(0)
}

/// The path that a later run can open to see the same file. A base snapshot is
/// removed after the run, so a path in it gives the path of the checkout.
/// `None` for a file that the snapshot holds itself: it comes from the base
/// commit.
fn checkout_place(path: &Path, resolved: &Path) -> Option<PathBuf> {
    let plain = path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir));
    if plain && crate::audit_snapshot::snapshot_root(path).is_none() {
        return Some(path.to_path_buf());
    }
    // A read guard with a root gives the resolved path. A second resolve of
    // each installed manifest would cost more than the rest of the record.
    let target = if resolved == path {
        dunce::canonicalize(resolved).ok()?
    } else {
        dunce::simplified(resolved).to_path_buf()
    };
    if crate::audit_snapshot::snapshot_root(&target).is_some() {
        return None;
    }
    plain
        .then(|| crate::snapshot_checkout::path_in_checkout(path))
        .flatten()
        .or(Some(target))
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;
    use crate::read_guard::{DEFAULT_MAX_READ_BYTES, read_bytes_bounded};

    /// Run `work` on a thread of `pool`, as a pool worker does.
    fn on<T: Send>(pool: Option<PoolId>, work: impl FnOnce() -> T + Send) -> T {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    PoolId::enter(pool);
                    work()
                })
                .join()
                .expect("worker")
        })
    }

    /// Three runs overlap, each on its own pool, and one has no recording yet.
    /// One outer pool starts all of them. Each recording has the reads of its
    /// own run, and also each read whose run is not known: a missed read would
    /// keep a stale cache entry valid.
    #[test]
    fn overlapping_recordings_share_only_the_reads_without_an_owner() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = |name: &str| {
            let path = dir.path().join("node_modules").join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(&path, name).expect("write");
            path
        };
        let paths = [
            "a",
            "b",
            "early-part-of-a",
            "late-part-of-a",
            "plain-thread",
            "no-recording",
        ]
        .map(file);
        let [a, b, early_part, late_part, plain_thread, no_recording] = &paths;
        let read = |path: &Path| {
            read_bytes_bounded(path, DEFAULT_MAX_READ_BYTES).expect("read");
            record_lookup(dir.path(), &path.display().to_string(), None);
        };
        let pool_built_by = |pool: &PoolId| on(Some(pool.clone()), PoolId::for_new_pool);
        let outer = PoolId::for_new_pool();
        let [pool_a, pool_b, pool_c] = [(); 3].map(|()| pool_built_by(&outer));
        let early_pool = pool_built_by(&pool_a);
        let run_a = on(Some(pool_a.clone()), InstalledReadRecording::start);
        let run_b = on(Some(pool_b.clone()), InstalledReadRecording::start);
        let late_pool = pool_built_by(&early_pool);

        on(Some(pool_a), || read(a));
        on(Some(pool_b), || read(b));
        on(Some(early_pool), || read(early_part));
        on(Some(late_pool), || read(late_part));
        on(None, || read(plain_thread));
        on(Some(pool_c), || read(no_recording));

        for (recording, own) in [(&run_a, a), (&run_b, b)] {
            let reads = recording.reads();
            // `cargo test` runs other tests in this process, so the check
            // looks only at the files of this test.
            let seen = paths.each_ref().map(|path| {
                let lookup = (dir.path().to_path_buf(), path.display().to_string());
                assert_eq!(
                    reads.files.contains_key(path),
                    reads.lookups.contains_key(&lookup)
                );
                reads.files.contains_key(path)
            });
            let is_a = own == a;
            assert_eq!(seen, [is_a, !is_a, is_a, is_a, true, false]);
        }
        let (weak_a, weak_b) = (Arc::downgrade(&run_a.0), Arc::downgrade(&run_b.0));
        drop((run_a, run_b));
        assert!(weak_a.upgrade().is_none() && weak_b.upgrade().is_none());
    }
}
