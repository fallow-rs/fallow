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

use std::collections::hash_map::Entry;
use std::fs::Metadata;
use std::hash::BuildHasher as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use rustc_hash::{FxBuildHasher, FxHashMap};
use xxhash_rust::xxh3::xxh3_64;

static RECORDINGS: AtomicUsize = AtomicUsize::new(0);
static LOOKUPS: Mutex<Option<LookupMap>> = Mutex::new(None);
static CONFLICT: AtomicBool = AtomicBool::new(false);

/// The reads by the path that the reader asked for. All worker threads read
/// the same installed manifests once for each workspace package, so one lock
/// for all paths would make them wait for each other.
static READS: [Mutex<Option<FxHashMap<PathBuf, SeenRead>>>; READ_SHARDS] =
    [const { Mutex::new(None) }; READ_SHARDS];
const READ_SHARDS: usize = 64;

type LookupMap = FxHashMap<(PathBuf, String), Option<PathBuf>>;

/// One path that a reader asked for.
struct SeenRead {
    /// The path of the checkout, or `None` when the file comes from the base
    /// commit.
    place: Option<PathBuf>,
    read: InstalledFileRead,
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

/// Collects the guarded reads of installed files of this process until it is
/// dropped. Recordings that overlap share one collection.
#[derive(Debug)]
#[must_use = "the recording stops when this value is dropped"]
pub struct InstalledReadRecording(());

impl InstalledReadRecording {
    /// Start to collect.
    pub fn start() -> Self {
        // The last recording holds this lock while it clears the collection,
        // so it does not clear the reads of a recording that starts then.
        let lookups = lock(&LOOKUPS);
        RECORDINGS.fetch_add(1, Ordering::SeqCst);
        drop(lookups);
        Self(())
    }
}

impl Drop for InstalledReadRecording {
    fn drop(&mut self) {
        let mut lookups = lock(&LOOKUPS);
        if RECORDINGS.fetch_sub(1, Ordering::SeqCst) == 1 {
            *lookups = None;
            for shard in &READS {
                *lock(shard) = None;
            }
            CONFLICT.store(false, Ordering::SeqCst);
        }
        drop(lookups);
    }
}

/// The reads that the open recordings collected, or `None` when no recording
/// is open.
#[must_use]
pub fn recorded_installed_reads() -> Option<InstalledReads> {
    if !is_recording() {
        return None;
    }
    let mut record = InstalledReads {
        files: FxHashMap::default(),
        lookups: lock(&LOOKUPS).clone().unwrap_or_default(),
        conflict: CONFLICT.load(Ordering::SeqCst),
    };
    for shard in &READS {
        for seen in lock(shard).iter().flat_map(FxHashMap::values) {
            let Some(place) = &seen.place else {
                continue;
            };
            // A path of the checkout and a path of the snapshot can give the
            // same place.
            let known = record
                .files
                .entry(place.clone())
                .or_insert_with(|| seen.read.clone());
            record.conflict |= known.content_hash != seen.read.content_hash;
        }
    }
    Some(record)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
pub fn record_lookup(config_dir: PathBuf, specifier: &str, target: Option<PathBuf>) {
    let mut lookups = lock(&LOOKUPS);
    if !is_recording() {
        return;
    }
    let key = (config_dir, specifier.to_owned());
    match lookups.get_or_insert_default().entry(key) {
        Entry::Occupied(known) => {
            if *known.get() != target {
                CONFLICT.store(true, Ordering::SeqCst);
            }
        }
        Entry::Vacant(slot) => {
            slot.insert(target);
        }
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
    metadata: Metadata,
    started: SystemTime,
    bytes: &[u8],
) {
    let content_hash = xxh3_64(bytes);
    let shard = &READS[shard_of(path)];
    if let Some(seen) = lock(shard).as_ref().and_then(|seen| seen.get(path)) {
        if seen.place.is_some() && seen.read.content_hash != content_hash {
            CONFLICT.store(true, Ordering::SeqCst);
        }
        return;
    }
    let seen = SeenRead {
        place: checkout_place(path, resolved),
        read: InstalledFileRead {
            metadata,
            started,
            content_hash,
        },
    };
    let mut reads = lock(shard);
    if !is_recording() {
        return;
    }
    let known = reads
        .get_or_insert_default()
        .entry(path.to_path_buf())
        .or_insert(seen);
    let conflict = known.place.is_some() && known.read.content_hash != content_hash;
    drop(reads);
    if conflict {
        CONFLICT.store(true, Ordering::SeqCst);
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
