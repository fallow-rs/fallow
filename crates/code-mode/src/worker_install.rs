//! Embedded code-worker script installation and SHA-256 verification.
//!
//! The canonical source is `tools/code-worker/src/fallow-code-worker.mjs`. A
//! contract generator copies it to `crates/code-mode/src/worker/` because
//! `include_str!` cannot read outside a published crate.
//!
//! Install path policy:
//! - When a cache root is provided (resolved only from `FALLOW_CACHE_DIR` or
//!   `<root>/.fallow`, never from `cache.dir`), the worker installs to
//!   `<cache_root>/code-worker/<sha256>/` via atomic staging + rename and is
//!   verified by SHA-256 before every spawn.
//! - Fallow uses a private temporary directory for `--no-cache` or an unusable cache.
//!   On Unix this includes directories that permit group or world write access.

use std::collections::hash_map::RandomState;
use std::fs::{self, File, OpenOptions};
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// One embedded worker file.
#[derive(Debug, Clone, Copy)]
pub struct EmbeddedFile {
    pub path: &'static str,
    pub text: &'static str,
}

/// Entry file executed by the JS runtime.
pub const WORKER_ENTRY: &str = "fallow-code-worker.mjs";

/// All embedded files of the code-config worker.
pub const WORKER_FILES: &[EmbeddedFile] = &[EmbeddedFile {
    path: WORKER_ENTRY,
    text: include_str!("worker/fallow-code-worker.mjs"),
}];

const TEMP_PREFIX: &str = "fallow-cw-";
const LOCK_SUFFIX: &str = ".lock";
const CREATE_ATTEMPTS: u32 = 16;

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Computes the deterministic SHA-256 digest of the embedded worker bundle.
pub fn bundle_digest(files: &[EmbeddedFile]) -> String {
    let mut hasher = Sha256::new();
    for file in files {
        hasher.update((file.path.len() as u64).to_le_bytes());
        hasher.update(file.path.as_bytes());
        hasher.update((file.text.len() as u64).to_le_bytes());
        hasher.update(file.text.as_bytes());
    }
    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Where to install the embedded worker script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerInstallDir {
    /// Persistent cache directory (resolved from `FALLOW_CACHE_DIR` or `<root>/.fallow`).
    Cache(PathBuf),
    /// Ephemeral private temp directory (`--no-cache`).
    Ephemeral,
}

/// A private `0700` temp directory owned for one worker invocation.
#[derive(Debug)]
struct EphemeralInstall {
    dir: PathBuf,
    lock_path: PathBuf,
    lock: Option<File>,
    cleanup_id: u64,
}

impl Drop for EphemeralInstall {
    fn drop(&mut self) {
        let removed = match fs::remove_dir_all(&self.dir) {
            Ok(()) => true,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        drop(self.lock.take());
        if removed {
            let _ = fs::remove_file(&self.lock_path);
        }
        fallow_process::deregister_cleanup_paths(self.cleanup_id);
    }
}

/// An installed and verified worker directory.
#[derive(Debug)]
pub struct InstalledWorker {
    dir: PathBuf,
    files: Vec<(PathBuf, u64, String)>,
    _ephemeral: Option<EphemeralInstall>,
}

impl InstalledWorker {
    pub fn entry(&self) -> PathBuf {
        self.dir.join(WORKER_ENTRY)
    }

    pub fn verify(&self) -> Result<(), String> {
        for (path, expected_len, expected_sha) in &self.files {
            let meta = fs::symlink_metadata(path).map_err(|error| {
                format!(
                    "the code-config worker file {} cannot be read: {error}",
                    path.display()
                )
            })?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(format!(
                    "the code-config worker file {} is not a regular file. Delete {} to restore it from the binary.",
                    path.display(),
                    self.dir.display()
                ));
            }
            let rel_path = path.strip_prefix(&self.dir).unwrap_or(path);
            let bytes =
                fallow_io::read_guard::read_bytes_inside(&self.dir, rel_path, *expected_len)
                    .map_err(|error| match error {
                        fallow_io::read_guard::ReadRefusal::TooLarge { .. } => format!(
                            "the code-config worker file {} changed after install (file size exceeds {expected_len} bytes). Delete {} to restore it from the binary.",
                            path.display(),
                            self.dir.display()
                        ),
                        _ => format!(
                            "the code-config worker file {} cannot be read: {error}",
                            path.display()
                        ),
                    })?;
            let actual = sha256_hex(&bytes);
            if &actual != expected_sha {
                return Err(format!(
                    "the code-config worker file {} changed after install (sha256 {actual}, expected {expected_sha}). Delete {} to restore it from the binary.",
                    path.display(),
                    self.dir.display()
                ));
            }
        }
        Ok(())
    }
}

/// Installs and verifies the embedded worker according to `install_dir`.
pub fn install_worker(install_dir: &WorkerInstallDir) -> Result<InstalledWorker, String> {
    install_files(install_dir, WORKER_FILES)
}

fn install_files(
    install_dir: &WorkerInstallDir,
    files: &[EmbeddedFile],
) -> Result<InstalledWorker, String> {
    if let WorkerInstallDir::Cache(cache_root) = install_dir {
        match install_into_cache(cache_root, files) {
            Ok(installed) => return Ok(installed),
            Err(CacheInstallError::Tampered(message)) => return Err(message),
            Err(CacheInstallError::Unavailable) => {}
        }
    }
    install_ephemeral(&std::env::temp_dir(), files)
}

enum CacheInstallError {
    Unavailable,
    Tampered(String),
}

fn check_cache_directory(path: &Path) -> Result<(), CacheInstallError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| CacheInstallError::Unavailable)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(CacheInstallError::Unavailable);
    }
    // Run `symlink_metadata` before `only_owner_writes` because the latter
    // follows symlinks. Keep `only_owner_writes` Unix-only because it returns
    // `false` unconditionally on non-Unix targets.
    #[cfg(unix)]
    if !fallow_io::read_scope::only_owner_writes(path) {
        return Err(CacheInstallError::Unavailable);
    }
    Ok(())
}

fn ensure_private_cache_root(cache_root: &Path) -> Result<(), CacheInstallError> {
    let existing = cache_root
        .ancestors()
        .find(|p| p.as_os_str().is_empty() || fs::symlink_metadata(p).is_ok())
        .ok_or(CacheInstallError::Unavailable)?;
    let existing_check = if existing.as_os_str().is_empty() {
        Path::new(".")
    } else {
        existing
    };
    let existing_meta =
        fs::symlink_metadata(existing_check).map_err(|_| CacheInstallError::Unavailable)?;
    if existing_meta.file_type().is_symlink() || !existing_meta.is_dir() {
        return Err(CacheInstallError::Unavailable);
    }
    let rel = if existing.as_os_str().is_empty() {
        cache_root
    } else {
        cache_root
            .strip_prefix(existing)
            .map_err(|_| CacheInstallError::Unavailable)?
    };
    let mut cursor = existing.to_path_buf();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(part) => {
                cursor.push(part);
                ensure_private_subdir(&cursor)?;
            }
            std::path::Component::CurDir => {}
            _ => return Err(CacheInstallError::Unavailable),
        }
    }
    check_cache_directory(cache_root)
}

fn ensure_private_subdir(dir: &Path) -> Result<(), CacheInstallError> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if let Err(create_err) = private_dir_builder().create(dir)
                && create_err.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(CacheInstallError::Unavailable);
            }
        }
        Ok(_) | Err(_) => return Err(CacheInstallError::Unavailable),
    }
    check_cache_directory(dir)
}

fn install_into_cache(
    cache_root: &Path,
    files: &[EmbeddedFile],
) -> Result<InstalledWorker, CacheInstallError> {
    // Check each directory before use. Its writers can replace the next component.
    ensure_private_cache_root(cache_root)?;
    let parent = cache_root.join("code-worker");
    ensure_private_subdir(&parent)?;
    let dir = parent.join(bundle_digest(files));
    let installed = InstalledWorker {
        files: files
            .iter()
            .map(|file| {
                (
                    dir.join(file.path),
                    file.text.len() as u64,
                    sha256_hex(file.text.as_bytes()),
                )
            })
            .collect(),
        dir: dir.clone(),
        _ephemeral: None,
    };
    match fs::symlink_metadata(&dir) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            write_atomically(&parent, &dir, files).map_err(|_| CacheInstallError::Unavailable)?;
        }
        Ok(_) | Err(_) => return Err(CacheInstallError::Unavailable),
    }
    check_cache_directory(&dir)?;
    installed.verify().map_err(CacheInstallError::Tampered)?;
    Ok(installed)
}

fn write_atomically(parent: &Path, dir: &Path, files: &[EmbeddedFile]) -> Result<(), String> {
    let io_err = |error: io::Error| {
        format!(
            "cannot write the code-config worker to {}: {error}",
            dir.display()
        )
    };
    let staging = parent.join(format!(".staging-{}", unique_suffix()));
    let result = (|| {
        private_dir_builder().create(&staging)?;
        for file in files {
            let path = staging.join(file.path);
            if let Some(directory) = path.parent() {
                fs::create_dir_all(directory)?;
            }
            fs::write(&path, file.text)?;
        }
        fs::rename(&staging, dir)
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging);
        if matches!(
            fs::symlink_metadata(dir),
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir()
        ) {
            return Ok(());
        }
        return Err(io_err(error));
    }
    Ok(())
}

fn install_ephemeral(parent: &Path, files: &[EmbeddedFile]) -> Result<InstalledWorker, String> {
    for _ in 0..CREATE_ATTEMPTS {
        let name = format!("{TEMP_PREFIX}{}", unique_suffix());
        let dir = parent.join(&name);
        let lock_path = parent.join(format!("{name}{LOCK_SUFFIX}"));
        let created =
            fallow_process::create_cleanup_paths(vec![dir.clone(), lock_path.clone()], || {
                create_locked_dir(&dir, &lock_path)
            });
        let (lock, cleanup_id) = match created {
            Ok(pair) => pair,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "cannot create private temp dir for code-config worker: {error}"
                ));
            }
        };
        let ephemeral = EphemeralInstall {
            dir: dir.clone(),
            lock_path,
            lock: Some(lock),
            cleanup_id,
        };
        for file in files {
            let path = dir.join(file.path);
            if let Some(directory) = path.parent() {
                fs::create_dir_all(directory).map_err(|error| {
                    format!(
                        "cannot create worker subdirectory {}: {error}",
                        directory.display()
                    )
                })?;
            }
            fs::write(&path, file.text)
                .map_err(|error| format!("cannot write worker file {}: {error}", path.display()))?;
        }
        let installed = InstalledWorker {
            files: files
                .iter()
                .map(|file| {
                    (
                        dir.join(file.path),
                        file.text.len() as u64,
                        sha256_hex(file.text.as_bytes()),
                    )
                })
                .collect(),
            dir,
            _ephemeral: Some(ephemeral),
        };
        installed.verify()?;
        return Ok(installed);
    }
    Err("no free name for a code-config worker temp directory".to_owned())
}

fn create_locked_dir(dir: &Path, lock_path: &Path) -> io::Result<File> {
    let lock = private_options().create_new(true).open(lock_path)?;
    if let Err(error) = lock.lock().and_then(|()| private_dir_builder().create(dir)) {
        drop(lock);
        let _ = fs::remove_file(lock_path);
        return Err(error);
    }
    Ok(lock)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options
}

fn private_dir_builder() -> fs::DirBuilder {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(not(unix))]
    {
        fs::DirBuilder::new()
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let hash = RandomState::new().hash_one((nanos, std::process::id()));
    format!("{:x}-{:08x}", std::process::id(), hash as u32)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests use expect to keep assertions short"
)]
mod tests {
    use super::*;

    #[test]
    fn embedded_worker_list_matches_worker_directory() {
        let dir = Path::new(
            &std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("src/worker");
        let mut on_disk: Vec<String> = fs::read_dir(&dir)
            .expect("worker dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        on_disk.sort();
        let embedded: Vec<String> = WORKER_FILES.iter().map(|f| f.path.to_owned()).collect();
        assert_eq!(embedded, on_disk);
    }

    fn private_cache_root() -> tempfile::TempDir {
        let builder = &mut tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        builder.tempdir().expect("cache root")
    }

    #[test]
    fn cache_install_verifies_and_detects_tampering() {
        let temp = private_cache_root();
        let dir = WorkerInstallDir::Cache(temp.path().to_path_buf());
        let installed = install_worker(&dir).expect("install");
        assert!(installed.entry().is_file());
        assert!(installed.verify().is_ok());

        fs::write(installed.entry(), "// tampered\n").expect("tamper");
        let err = install_worker(&dir).expect_err("tampered worker must fail");
        assert!(err.contains("changed after install"), "{err}");

        // Appending past expected_len must also report tampering with recovery hint.
        let mut oversized = WORKER_FILES[0].text.to_owned();
        oversized.push_str("\n// appended\n");
        fs::write(installed.entry(), oversized).expect("append tamper");
        let err = install_worker(&dir).expect_err("oversized tampered worker must fail");
        assert!(err.contains("changed after install"), "{err}");
        assert!(err.contains("Delete "), "{err}");
    }

    #[test]
    fn relative_cache_path_verifies_without_double_joining() {
        let temp = tempfile::Builder::new()
            .prefix(".test-rel-cache-")
            .tempdir_in(".")
            .expect("relative tempdir");
        let rel = PathBuf::from(temp.path().file_name().expect("temp dir name")).join("nested");
        assert!(
            rel.is_relative(),
            "expected relative path: {}",
            rel.display()
        );
        let installed =
            install_worker(&WorkerInstallDir::Cache(rel.clone())).expect("relative cache install");
        assert!(
            installed.dir.starts_with(&rel),
            "expected cache install under {}, got {}",
            rel.display(),
            installed.dir.display()
        );
        installed.verify().expect("relative cache verify");
    }

    #[cfg(unix)]
    #[test]
    fn shared_cache_directories_use_a_private_install() {
        use std::os::unix::fs::PermissionsExt;

        let root = private_cache_root();
        let cache = WorkerInstallDir::Cache(root.path().to_owned());
        let installed = install_worker(&cache).expect("cache install");
        let parent = root.path().join("code-worker");
        assert!(installed.dir.starts_with(&parent));

        for path in [root.path(), &parent, &installed.dir] {
            for mode in [0o770, 0o707] {
                fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("shared mode");
                let fallback = install_worker(&cache).expect("private install");
                assert!(!fallback.dir.starts_with(root.path()), "{path:?} {mode:o}");
                assert_eq!(
                    fs::metadata(&fallback.dir)
                        .expect("metadata")
                        .permissions()
                        .mode()
                        & 0o777,
                    0o700
                );
                fallback.verify().expect("verified worker");
            }
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("private mode");
        }
    }

    #[cfg(unix)]
    #[test]
    fn ephemeral_install_is_private_and_cleaned_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let parent = tempfile::tempdir().expect("parent");
        let installed = install_ephemeral(parent.path(), WORKER_FILES).expect("ephemeral");
        let dir = installed.dir.clone();
        let mode = fs::metadata(&dir)
            .expect("dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        drop(installed);
        assert!(!dir.exists());
        assert_eq!(fs::read_dir(parent.path()).expect("parent dir").count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cache_ancestor_and_worker_file_are_rejected() {
        let root = private_cache_root();
        let target = private_cache_root();
        let link_root = root.path().join("link-root");
        std::os::unix::fs::symlink(target.path(), &link_root).expect("symlink root");

        // Nested path under a symlinked ancestor must fall back to ephemeral install
        // without creating directories through the symlink.
        let nested = link_root.join("nested");
        let installed = install_worker(&WorkerInstallDir::Cache(nested)).expect("ephemeral");
        assert!(!installed.dir.starts_with(&link_root));
        assert!(!target.path().join("nested").exists());

        // Replacing an installed worker file with a symlink (even to identical bytes)
        // must fail verify().
        let cache_dir = WorkerInstallDir::Cache(root.path().join("real-cache"));
        let cached = install_worker(&cache_dir).expect("cache install");
        let entry = cached.entry();
        let copy = target.path().join("copy.mjs");
        fs::copy(&entry, &copy).expect("copy worker");
        fs::remove_file(&entry).expect("remove original");
        std::os::unix::fs::symlink(&copy, &entry).expect("symlink worker");

        let err = cached.verify().expect_err("symlink worker file must fail");
        assert!(err.contains("not a regular file"), "{err}");
    }
}
