//! Sidecar path helpers, trust checks, and atomic publishers for reusable
//! audit base-snapshot worktrees.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use super::{RacePoint, race_point};

/// Sidecar filename suffix used to track last-use of a reusable worktree.
pub(super) const REUSABLE_LAST_USED_SUFFIX: &str = ".last-used";

/// Sidecar filename suffix recording the base SHA a reusable cache holds.
pub(super) const REUSABLE_SHA_SUFFIX: &str = ".sha";

/// Sidecar filename suffix of the reuse-lock file.
pub(super) const REUSABLE_LOCK_SUFFIX: &str = ".lock";

pub fn reusable_worktree_lock_path(reusable_path: &Path) -> PathBuf {
    sidecar_path(reusable_path, REUSABLE_LOCK_SUFFIX)
}

/// Build a sidecar path `<cache dir name><suffix>` next to (NOT inside) the
/// reusable cache directory, so the sidecar survives `git worktree`
/// operations and directory materialization on the cache dir itself.
pub(super) fn sidecar_path(reusable_path: &Path, suffix: &str) -> PathBuf {
    let mut name = reusable_path
        .file_name()
        .map_or_default(std::ffi::OsString::from);
    name.push(suffix);
    reusable_path
        .parent()
        .map_or_else(|| PathBuf::from(&name), |parent| parent.join(&name))
}

/// Sidecar path for the "last used" timestamp of a reusable cache entry.
///
/// Lives next to the cache directory (NOT inside it) so the sidecar is
/// untouched by `git worktree add/remove` on the cache directory itself.
pub fn reusable_worktree_last_used_path(reusable_path: &Path) -> PathBuf {
    sidecar_path(reusable_path, REUSABLE_LAST_USED_SUFFIX)
}

/// Stamp the sidecar `.last-used` file's mtime to now.
///
/// Called on every cache-hit reuse (and from the pre-upgrade-grace branch
/// of the GC sweep) so the staleness signal stays current even when the
/// cache directory itself is not mutated. Failures are surfaced at
/// `warn!` so a persistent ENOSPC / read-only-tmp condition is visible at
/// default `RUST_LOG=warn`; the caller does not abort the audit.
pub fn touch_last_used(reusable_path: &Path) {
    stamp_last_used(reusable_path, None);
}

/// Stamp `.last-used` like [`touch_last_used`] and additionally record
/// `owner_root` (the requested analysis root that owns this cache) as the
/// sidecar's content. The cross-repo GC pass reads it back to decide whether
/// an entry outside the current repo's scope is still owned by a live project
/// (issue #2169): caches whose recorded owner no longer exists on disk are
/// abandoned and become eligible for age-based reclaim from any repo's sweep.
pub fn record_last_used(reusable_path: &Path, owner_root: &Path) {
    stamp_last_used(reusable_path, Some(owner_root));
}

/// Atomically publish `body` to `sidecar_path(reusable_path, suffix)` via
/// a `0o600` temp file, `sync_all`, and `rename`, refusing to replace an
/// existing untrusted sidecar (wrong owner or non-regular file / symlink).
pub(super) fn write_trusted_sidecar_atomic(
    reusable_path: &Path,
    suffix: &str,
    body: &[u8],
) -> std::io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let sidecar = sidecar_path(reusable_path, suffix);
    ensure_sidecar_is_trusted_or_absent(&sidecar, suffix)?;

    let sequence = SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_path = sidecar_path(
        reusable_path,
        &format!("{suffix}.tmp-{}-{sequence}", std::process::id()),
    );
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        file.write_all(body)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, &sidecar)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

/// Verify that a sidecar path either does not exist or refers to a trusted
/// regular file owned by this user.
pub(super) fn ensure_sidecar_is_trusted_or_absent(
    sidecar: &Path,
    suffix: &str,
) -> std::io::Result<()> {
    match std::fs::symlink_metadata(sidecar) {
        Ok(metadata) if sidecar_metadata_is_trusted(&metadata) => Ok(()),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("refusing to replace an untrusted audit cache {suffix} sidecar"),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn stamp_last_used(reusable_path: &Path, owner_root: Option<&Path>) {
    let last_used = reusable_worktree_last_used_path(reusable_path);
    let result = match owner_root {
        Some(owner_root) => write_trusted_sidecar_atomic(
            reusable_path,
            REUSABLE_LAST_USED_SUFFIX,
            format!("{}\n", owner_root.display()).as_bytes(),
        ),
        None => touch_existing_or_publish_last_used(reusable_path, &last_used),
    };
    if let Err(err) = result {
        tracing::warn!(
            path = %last_used.display(),
            error = %err,
            "failed to touch reusable audit worktree sidecar; staleness signal may not update",
        );
    }
}

fn touch_existing_or_publish_last_used(
    reusable_path: &Path,
    last_used: &Path,
) -> std::io::Result<()> {
    match std::fs::symlink_metadata(last_used) {
        Ok(metadata) if sidecar_metadata_is_trusted(&metadata) => {
            let mut options = std::fs::OpenOptions::new();
            options.write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
                options.custom_flags(flags.bits().cast_signed());
            }
            match options.open(last_used) {
                Ok(file) => {
                    let opened_meta = file.metadata()?;
                    if !sidecar_metadata_is_trusted(&opened_meta) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "refusing to touch an untrusted audit cache .last-used sidecar",
                        ));
                    }
                    file.set_modified(SystemTime::now())
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    write_trusted_sidecar_atomic(reusable_path, REUSABLE_LAST_USED_SUFFIX, b"")
                }
                Err(error) => Err(error),
            }
        }
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to touch an untrusted audit cache .last-used sidecar",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            write_trusted_sidecar_atomic(reusable_path, REUSABLE_LAST_USED_SUFFIX, b"")
        }
        Err(error) => Err(error),
    }
}

/// Read the owner root recorded in a cache entry's `.last-used` sidecar.
/// Returns `None` for missing, empty (pre-#2169), oversized, or non-file
/// sidecars. The path is only ever used for an existence probe, never as a
/// removal target, so untrusted content cannot redirect the sweep.
pub(super) fn read_last_used_owner(reusable_path: &Path) -> Option<PathBuf> {
    const MAX_OWNER_SIDECAR_BYTES: u64 = 4096;

    let contents = read_trusted_sidecar(
        &reusable_worktree_last_used_path(reusable_path),
        MAX_OWNER_SIDECAR_BYTES,
    )?;
    let owner = contents.trim();
    if owner.is_empty() {
        return None;
    }
    Some(PathBuf::from(owner))
}

/// Read a sidecar of at most `max_bytes`. A sidecar that is not a regular
/// file of this user (see [`sidecar_metadata_is_trusted`]) reads as absent:
/// in a shared temp dir another user can create a file at a sidecar path.
pub(super) fn read_trusted_sidecar(sidecar: &Path, max_bytes: u64) -> Option<String> {
    let metadata = std::fs::symlink_metadata(sidecar).ok()?;
    if !sidecar_metadata_is_trusted(&metadata) || metadata.len() > max_bytes {
        return None;
    }
    let mut contents = String::new();
    std::fs::File::open(sidecar)
        .ok()?
        .take(max_bytes)
        .read_to_string(&mut contents)
        .ok()?;
    Some(contents)
}

pub(super) fn open_or_create_owned_sidecar(path: &Path) -> std::io::Result<std::fs::File> {
    let mut last_error = None;
    for _ in 0..3 {
        let probe = std::fs::symlink_metadata(path);
        race_point(RacePoint::SidecarProbed, path);
        match probe {
            Ok(metadata) if sidecar_metadata_is_trusted(&metadata) => {
                let mut options = std::fs::OpenOptions::new();
                options.write(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt as _;
                    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
                    options.custom_flags(flags.bits().cast_signed());
                }
                match options.open(path) {
                    Ok(file) => return Ok(file),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        last_error = Some(error);
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "refusing to open an untrusted audit cache sidecar",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut options = std::fs::OpenOptions::new();
                options.create_new(true).write(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt as _;
                    options.mode(0o600);
                }
                match options.open(path) {
                    Ok(file) => return Ok(file),
                    Err(create_err) if create_err.kind() == std::io::ErrorKind::AlreadyExists => {
                        last_error = Some(create_err);
                    }
                    Err(create_err) => return Err(create_err),
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "concurrent audit cache sidecar creation did not converge",
        )
    }))
}

#[cfg(unix)]
pub(super) fn sidecar_metadata_is_trusted(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    metadata_is_regular_file(metadata) && metadata.uid() == sidecar_owner_uid()
}

/// The user that must own a sidecar before fallow trusts it: the effective
/// user. A test can name another user, because a test cannot create a file
/// that another user owns.
#[cfg(unix)]
fn sidecar_owner_uid() -> u32 {
    #[cfg(test)]
    if let Some(uid) = SIDECAR_OWNER_OVERRIDE.with(std::cell::Cell::get) {
        return uid;
    }
    rustix::process::geteuid().as_raw()
}

#[cfg(all(test, unix))]
thread_local! {
    pub(super) static SIDECAR_OWNER_OVERRIDE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(not(unix))]
pub(super) fn sidecar_metadata_is_trusted(metadata: &std::fs::Metadata) -> bool {
    metadata_is_regular_file(metadata)
}

#[expect(
    clippy::filetype_is_file,
    reason = "security-sensitive sidecars and gitfiles must be regular files, not arbitrary non-directories"
)]
pub(super) fn metadata_is_regular_file(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_file()
}
