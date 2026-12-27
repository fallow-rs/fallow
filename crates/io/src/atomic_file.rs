//! Atomic replacement of a cache file.
//!
//! The extraction cache and the graph cache both live in `.fallow/`, and more
//! than one fallow process can write there at the same time: an editor server
//! beside a CLI run, or a pre-commit hook beside an editor. A fixed temp name
//! (`cache.bin.tmp`) let those writers truncate and interleave bytes in one
//! shared file, so the renamed result could hold parts of two payloads, and a
//! writer whose temp file another writer had already renamed failed outright.
//! Each write here gets its own uniquely named temp file in the target
//! directory, so the rename always moves one complete payload into place.

use std::io::Write as _;
use std::path::Path;

/// The mode `File::create` requests on Unix, before the umask applies.
#[cfg(unix)]
const DEFAULT_FILE_MODE: u32 = 0o666;

/// Replace `path` with `data` atomically, without `fsync`.
///
/// The data goes to a uniquely named temp file beside `path` and is then
/// renamed over `path`. Readers see the old file or the new file, never a
/// mix. Concurrent writers each move their own complete payload into place,
/// and the last rename wins. A failed write removes its temp file.
///
/// Use this function only for a cache that fallow can build again. After a
/// crash or a power loss, the file can be empty or cut short. The cache
/// loaders refuse such a file when its framing or its payload does not
/// decode. On macOS, `File::sync_all` flushes the drive cache. That flush was
/// 60% to 90% of the parse cache save after a one-file edit. For data that
/// fallow cannot build again, use [`write_atomic_synced`].
///
/// # Errors
///
/// Returns the IO error when `path` has no parent directory or file name, or
/// when the temp file cannot be created, written, or renamed into place.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    write_atomic_parts(path, &[data])
}

/// [`write_atomic`] for data in more than one slice. The file holds the
/// slices one after the other, so a caller with a header and a large payload
/// does not copy them into one buffer.
///
/// # Errors
///
/// Returns the errors of [`write_atomic`].
pub fn write_atomic_parts(path: &Path, parts: &[&[u8]]) -> std::io::Result<()> {
    write_through_temp(path, parts, TempWrite::Cache)
}

/// [`write_atomic`] with a best-effort `fsync` of the temp file before the
/// rename, for data that fallow cannot build again.
///
/// # Errors
///
/// Returns the errors of [`write_atomic`].
pub fn write_atomic_synced(path: &Path, data: &[u8]) -> std::io::Result<()> {
    write_through_temp(path, &[data], TempWrite::Synced)
}

/// [`write_atomic_synced`] for a file that the user owns, such as a baseline
/// or a config file. On Unix the new file gets the permission bits of the
/// file it replaces, so a rewrite does not widen or narrow its access. An
/// access control list of the old file is lost.
///
/// # Errors
///
/// Returns the errors of [`write_atomic`], and the error of a failed `fsync`.
/// Some filesystems report a full disk only there, and the old file must stay.
pub fn replace_user_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    write_through_temp(path, &[data], TempWrite::UserFile)
}

/// What a write through a temp file guarantees.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TempWrite {
    /// No `fsync`.
    Cache,
    /// A best-effort `fsync`.
    Synced,
    /// An `fsync` that must succeed, and the permission bits of the old file.
    UserFile,
}

/// Whether a filesystem without `fsync` support gave this error.
fn is_unsupported_sync(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::Unsupported | std::io::ErrorKind::InvalidInput
    )
}

/// The longest target name that the temp file name repeats. Most filesystems
/// limit a name to 255 bytes, and the temp name adds a random part.
const MAX_REPEATED_NAME: usize = 200;

fn write_through_temp(path: &Path, parts: &[&[u8]], write: TempWrite) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache file path has no parent directory or file name",
        ));
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let mut prefix = if name.len() > MAX_REPEATED_NAME {
        std::ffi::OsString::from(".fallow")
    } else {
        name.to_os_string()
    };
    prefix.push(".");
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix).suffix(".tmp");
    // A temp file is private (0600) by default. Ask for the mode that
    // `File::create` uses, so the umask decides as before and a cache that
    // another user or a CI container reads stays readable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(
            old_mode(path, write).unwrap_or(DEFAULT_FILE_MODE),
        ));
    }
    let mut tmp = builder.tempfile_in(dir)?;
    // The umask applies to the mode of a new file, so set the old mode again.
    #[cfg(unix)]
    if let Some(mode) = old_mode(path, write) {
        use std::os::unix::fs::PermissionsExt as _;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    for part in parts {
        tmp.write_all(part)?;
    }
    match write {
        TempWrite::Cache => {}
        // A filesystem without fsync support still gets the rename.
        TempWrite::Synced => {
            let _ = tmp.as_file().sync_all();
        }
        TempWrite::UserFile => match tmp.as_file().sync_all() {
            Err(error) if !is_unsupported_sync(&error) => return Err(error),
            _ => {}
        },
    }
    persist(tmp, path)
}

/// The permission bits that a rewrite of the user file at `path` keeps.
#[cfg(unix)]
fn old_mode(path: &Path, write: TempWrite) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    (write == TempWrite::UserFile)
        .then(|| std::fs::metadata(path).ok())
        .flatten()
        .map(|metadata| metadata.permissions().mode() & 0o7777)
}

/// How often a rename over `path` is tried when another writer holds it.
#[cfg(windows)]
const PERSIST_ATTEMPTS: u32 = 20;

/// The pause between two rename attempts.
#[cfg(windows)]
const PERSIST_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(5);

#[cfg(not(windows))]
fn persist(tmp: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
    tmp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// `ERROR_ACCESS_DENIED`: another writer replaces the target at this moment.
#[cfg(windows)]
const ERROR_ACCESS_DENIED: i32 = 5;
/// `ERROR_SHARING_VIOLATION`: a reader holds the target open.
#[cfg(windows)]
const ERROR_SHARING_VIOLATION: i32 = 32;
/// `ERROR_LOCK_VIOLATION`: a process holds a lock on part of the target.
#[cfg(windows)]
const ERROR_LOCK_VIOLATION: i32 = 33;

/// Whether a failed rename is a short-lived conflict with another process.
#[cfg(windows)]
fn is_transient_rename_error(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    )
}

/// Windows refuses a rename over a file that another writer is replacing at
/// the same moment (`ERROR_ACCESS_DENIED`), or that a reader or a scanner
/// holds open. Those conflicts end within milliseconds, so a short bounded
/// retry lets each writer move its payload into place.
#[cfg(windows)]
fn persist(mut tmp: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
    let mut attempt = 1;
    loop {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if is_transient_rename_error(&error.error) && attempt < PERSIST_ATTEMPTS => {
                tmp = error.file;
                attempt += 1;
                std::thread::sleep(PERSIST_RETRY_DELAY);
            }
            Err(error) => return Err(error.error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn write_replaces_the_file_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.bin");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second payload").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second payload");
        assert_eq!(dir_names(dir.path()), ["cache.bin"]);
    }

    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn concurrent_writers_each_move_one_whole_payload_into_place() {
        const WRITERS: u8 = 8;
        const ROUNDS: usize = 50;
        const PAYLOAD_LEN: usize = 256 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.bin");
        let errors = std::sync::Mutex::new(Vec::<std::io::Error>::new());
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let (path, errors) = (&path, &errors);
                scope.spawn(move || {
                    let payload = vec![writer; PAYLOAD_LEN];
                    for _ in 0..ROUNDS {
                        if let Err(error) = write_atomic(path, &payload) {
                            errors.lock().unwrap().push(error);
                        }
                    }
                });
            }
        });
        let errors = errors.into_inner().unwrap();
        assert!(errors.is_empty(), "writes failed: {errors:?}");

        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len(), PAYLOAD_LEN, "the file holds one whole payload");
        assert!(
            data.iter().all(|byte| *byte == data[0]),
            "the file holds bytes from more than one writer"
        );
        assert_eq!(dir_names(dir.path()), ["cache.bin"]);
    }

    /// A cache that another user or a CI container reads must keep the mode a
    /// plain `File::create` gives, not the private mode of a temp file.
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn the_file_gets_the_mode_that_file_create_gives() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let reference = dir.path().join("reference");
        std::fs::File::create(&reference).unwrap();
        let path = dir.path().join("cache.bin");
        write_atomic(&path, b"data").unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), mode(&reference));
    }

    #[test]
    fn a_path_without_a_file_name_is_refused() {
        let error = write_atomic(Path::new("/"), b"data").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
