//! The installed files that a cached base result depends on.
//!
//! See [`fallow_io::installed_reads`]: a run records the installed files that
//! it reads. The cache of a base result stores that record and is valid only
//! while each file has the same content.

use std::path::{Component, Path, Prefix};

use fallow_io::installed_reads::{InstalledReads, recorded_installed_reads};
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_bytes_bounded};
use fallow_types::audit_cache::{
    InstalledContextRecord, InstalledFileRecord, InstalledLookupRecord,
};
use fallow_types::source_fingerprint::SourceFingerprint;
use rayon::prelude::*;
use xxhash_rust::xxh3::xxh3_64;

pub use fallow_io::installed_reads::InstalledReadRecording;

/// The installed files that the run used since the only open
/// [`InstalledReadRecording`] started, for a process that runs one command.
/// `None` when no recording or more than one is open, and when
/// [`recording_context_record`] gives no record. A caller then stores no cache
/// entry.
#[must_use]
pub fn installed_context_record() -> Option<InstalledContextRecord> {
    context_record(recorded_installed_reads()?)
}

/// The installed files that `recording` collected. `None` when no record can
/// describe the run: a file changed during the run, or
/// [`installed_context_is_current`] would refuse a path. A caller then stores
/// no cache entry.
#[must_use]
pub fn recording_context_record(
    recording: &InstalledReadRecording,
) -> Option<InstalledContextRecord> {
    context_record(recording.reads())
}

fn context_record(reads: InstalledReads) -> Option<InstalledContextRecord> {
    if reads.conflict {
        return None;
    }
    let mut files = reads
        .files
        .into_iter()
        .map(|(path, read)| {
            let started_ns = read
                .started
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok())
                .unwrap_or(0);
            let source =
                SourceFingerprint::from_metadata(&read.metadata).for_content_read_at(started_ns);
            Some(InstalledFileRecord {
                path: checked_path(&path)?.to_owned(),
                mtime_ns: source.mtime_ns,
                ctime_ns: source.ctime_ns,
                file_size: source.file_size,
                content_hash: read.content_hash,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut lookups = reads
        .lookups
        .into_iter()
        .map(|((config_dir, specifier), target)| {
            Some(InstalledLookupRecord {
                config_dir: checked_path(&config_dir)?.to_owned(),
                specifier: is_checked_specifier(&specifier).then_some(specifier)?,
                target: match target {
                    Some(target) => Some(target.to_str()?.to_owned()),
                    None => None,
                },
            })
        })
        .collect::<Option<Vec<_>>>()?;
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    lookups.sort_unstable();
    Some(InstalledContextRecord { files, lookups })
}

/// True when each installed file of `record` still has the recorded content,
/// and each lookup still gives the recorded file. A file is not read again
/// when its metadata is the same and proves the content.
#[must_use]
pub fn installed_context_is_current(record: &InstalledContextRecord) -> bool {
    record.lookups.par_iter().all(lookup_is_current) && record.files.par_iter().all(file_is_current)
}

/// The text of `path` when the cache may name it. The cache file is input from
/// the disk. A Windows path to a network share or a device would contact
/// another system, and `..` would leave the directory that the text names.
fn checked_path(path: &Path) -> Option<&str> {
    let plain = path.is_absolute()
        && path.components().all(|part| match part {
            Component::Prefix(prefix) => matches!(prefix.kind(), Prefix::Disk(_)),
            Component::ParentDir => false,
            _ => true,
        });
    plain.then(|| path.to_str()).flatten()
}

/// False for a specifier that can replace the folder that it is joined to: an
/// absolute path, or a Windows share or device path.
fn is_checked_specifier(specifier: &str) -> bool {
    !Path::new(specifier).is_absolute() && !specifier.contains('\\')
}

fn lookup_is_current(record: &InstalledLookupRecord) -> bool {
    let config_dir = Path::new(&record.config_dir);
    if checked_path(config_dir).is_none() || !is_checked_specifier(&record.specifier) {
        return false;
    }
    let target = fallow_config::installed_extends_target(config_dir, &record.specifier);
    target.as_deref() == record.target.as_deref().map(Path::new)
}

fn file_is_current(record: &InstalledFileRecord) -> bool {
    let path = Path::new(&record.path);
    if checked_path(path).is_none() {
        return false;
    }
    let stored = SourceFingerprint::with_ctime(record.mtime_ns, record.ctime_ns, record.file_size);
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if stored.is_trustworthy_without_content()
        && SourceFingerprint::from_metadata(&metadata) == stored
    {
        return true;
    }
    metadata.len() == record.file_size
        && read_bytes_bounded(path, DEFAULT_MAX_READ_BYTES)
            .is_ok_and(|bytes| xxh3_64(&bytes) == record.content_hash)
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    /// Writes `content` and restores the modification time.
    fn edit_and_restore_mtime(path: &Path, content: &str) {
        let modified = std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .expect("mtime");
        std::fs::write(path, content).expect("edit");
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(modified))
            .expect("restore mtime");
    }

    /// An edit that keeps the length and restores the modification time still
    /// makes the record stale. The content hash shows the edit when the file
    /// was new at the read. The change time shows it when the file was old.
    #[test]
    fn a_record_is_current_until_the_content_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let preset = dir.path().join("node_modules/p/base.json");
        std::fs::create_dir_all(preset.parent().expect("parent")).expect("mkdir");
        std::fs::write(&preset, r#"{"a":1}"#).expect("write");
        let recording = InstalledReadRecording::start();
        read_bytes_bounded(&preset, DEFAULT_MAX_READ_BYTES).expect("read");
        // `cargo test` runs the other tests in this process, and their reads can
        // be in this recording. So the record here has the preset only.
        let mut reads = recording.reads();
        drop(recording);
        reads.files.retain(|path, _| *path == preset);
        reads.lookups.clear();
        reads.conflict = false;
        let read_at = |started: std::time::SystemTime| {
            let mut reads = reads.clone();
            for read in reads.files.values_mut() {
                read.started = started;
            }
            context_record(reads).expect("a record")
        };
        let written = std::fs::metadata(&preset)
            .and_then(|metadata| metadata.modified())
            .expect("mtime");
        let new_file = read_at(written);
        let old_file = read_at(written + std::time::Duration::from_mins(1));
        assert_eq!(new_file.files.len(), 1);
        assert_eq!(new_file.files[0].ctime_ns, 0, "the hash decides");
        assert!(installed_context_is_current(&new_file));
        assert!(installed_context_is_current(&old_file));

        edit_and_restore_mtime(&preset, r#"{"a":2}"#);
        assert!(!installed_context_is_current(&new_file));

        // The kernel clock for file times is coarse, so the edit can have the
        // change time of the first write. A real old file cannot: a record
        // keeps the change time only when it is seconds older than the read.
        #[cfg(unix)]
        {
            let stored = old_file.files[0].ctime_ns;
            assert_ne!(stored, 0, "the change time decides");
            let change_time = || {
                let metadata = std::fs::metadata(&preset).expect("metadata");
                SourceFingerprint::from_metadata(&metadata).ctime_ns
            };
            for _ in 0..1_000 {
                if change_time() != stored {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                edit_and_restore_mtime(&preset, r#"{"a":2}"#);
            }
            assert_ne!(change_time(), stored, "the change time does not move");
        }
        assert!(!installed_context_is_current(&old_file));
    }

    /// A cache file can name any path. A path that leaves its directory, or
    /// that can contact another system, is refused before a file access.
    #[test]
    fn a_path_that_the_cache_may_not_name_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(checked_path(dir.path()).is_some());
        assert!(checked_path(&dir.path().join("a/../b")).is_none());
        assert!(checked_path(Path::new("node_modules/p/base.json")).is_none());
        assert!(!is_checked_specifier(r"\\host\share\base.json"));
        assert!(!is_checked_specifier(r"@scope/\\host\share"));
        #[cfg(windows)]
        for path in [r"\\host\share\node_modules\a", r"\\.\pipe\node_modules\a"] {
            assert!(checked_path(Path::new(path)).is_none());
        }
    }
}
