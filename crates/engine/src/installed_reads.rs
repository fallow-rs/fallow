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

    /// An edit that keeps the length and restores the modification time still
    /// makes the record stale.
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
        let reads = recording.reads();
        drop(recording);
        let read = &reads.files[&preset];
        let source = SourceFingerprint::from_metadata(&read.metadata);
        let record = InstalledContextRecord {
            files: vec![InstalledFileRecord {
                path: preset.to_str().expect("UTF-8 path").to_owned(),
                mtime_ns: source.mtime_ns,
                ctime_ns: source.ctime_ns,
                file_size: source.file_size,
                content_hash: read.content_hash,
            }],
            lookups: Vec::new(),
        };
        assert!(installed_context_is_current(&record));

        let modified = std::fs::metadata(&preset)
            .and_then(|metadata| metadata.modified())
            .expect("mtime");
        std::fs::write(&preset, r#"{"a":2}"#).expect("edit");
        std::fs::File::options()
            .write(true)
            .open(&preset)
            .and_then(|file| file.set_modified(modified))
            .expect("restore mtime");
        assert!(!installed_context_is_current(&record));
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
