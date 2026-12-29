//! Binary asset stubbing policy for unregistered audit base snapshots.
//!
//! Base snapshots only feed static analysis (discovery, extraction, module
//! resolution, duplication, and health). Non-analyzed binary assets are still
//! written as 0-byte regular files so file-existence checks in module
//! resolution stay identical to the host checkout. Known binary extensions
//! bypass `git cat-file --batch` completely, so blobless partial clones
//! (`--filter=blob:none`) never trigger lazy promisor fetches for them.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use rayon::prelude::*;

use crate::{EngineError, EngineResult};

use super::{git_command, materialization_error, unsafe_tree_path};

/// How committed regular blobs are written into a materialized tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlobMaterializationMode {
    /// Materialize every blob in full. Required for `--staged`, where
    /// `git diff` compares working-tree file bytes against `HEAD`.
    Full,
    /// Replace non-analyzed binary blobs with 0-byte presence stubs. Used
    /// only for unregistered audit base snapshots.
    StubBinaries,
}

/// Minimum blob size before an unknown extension is sniffed for NUL bytes.
const UNKNOWN_BINARY_SNIFF_MIN_BYTES: u64 = 1024 * 1024;

/// Prefix length inspected for NUL bytes on large unknown-extension blobs.
const UNKNOWN_BINARY_SNIFF_PREFIX_BYTES: usize = 8 * 1024;

/// Sorted, ASCII-lowercase denylist of non-analyzed binary extensions.
///
/// Must never contain any extension in [`crate::discover::SOURCE_EXTENSIONS`]
/// or text/config/lockfile formats (such as `svg`, `html`, `css`, `json`,
/// `yaml`, `toml`, `xml`, `md`, `lock`).
const KNOWN_BINARY_EXTENSIONS: &[&str] = &[
    "3gp",
    "7z",
    "a",
    "aac",
    "aiff",
    "apk",
    "arrow",
    "avi",
    "avif",
    "beam",
    "blend",
    "bmp",
    "br",
    "bz2",
    "cab",
    "ckpt",
    "class",
    "crx",
    "cur",
    "db",
    "dbf",
    "dds",
    "deb",
    "dll",
    "dmg",
    "doc",
    "docx",
    "dylib",
    "ear",
    "egg",
    "eot",
    "epub",
    "exe",
    "exr",
    "fbx",
    "feather",
    "flac",
    "flv",
    "gguf",
    "gif",
    "glb",
    "gz",
    "h5",
    "hdf5",
    "hdr",
    "heic",
    "heif",
    "icns",
    "ico",
    "ipa",
    "iso",
    "jar",
    "jpeg",
    "jpg",
    "jxl",
    "ktx",
    "ktx2",
    "lib",
    "lz4",
    "m4a",
    "m4v",
    "mbtiles",
    "mid",
    "midi",
    "mkv",
    "mov",
    "mp3",
    "mp4",
    "mpeg",
    "mpg",
    "node",
    "npy",
    "npz",
    "nupkg",
    "o",
    "obj",
    "odp",
    "ods",
    "odt",
    "oga",
    "ogg",
    "ogv",
    "onnx",
    "opus",
    "otf",
    "parquet",
    "pbf",
    "pdb",
    "pdf",
    "pickle",
    "pkl",
    "pmtiles",
    "png",
    "ppt",
    "pptx",
    "psd",
    "pt",
    "pth",
    "pyc",
    "pyo",
    "rar",
    "rlib",
    "rpm",
    "safetensors",
    "shp",
    "shx",
    "so",
    "sqlite",
    "sqlite3",
    "stl",
    "tar",
    "tga",
    "tgz",
    "tif",
    "tiff",
    "ttf",
    "usdz",
    "vsix",
    "war",
    "wasm",
    "wav",
    "webm",
    "webp",
    "whl",
    "wma",
    "wmv",
    "woff",
    "woff2",
    "xls",
    "xlsx",
    "xz",
    "zip",
    "zst",
];

/// Sorted, ASCII-lowercase text, config, and lockfile extensions that must
/// stay materialized in full even when larger than 1 MiB.
const PROTECTED_TEXT_EXTENSIONS: &[&str] = &[
    "bash",
    "bat",
    "c",
    "cfg",
    "cmd",
    "conf",
    "cpp",
    "cs",
    "csv",
    "env",
    "fish",
    "go",
    "h",
    "hpp",
    "ini",
    "java",
    "json",
    "json5",
    "jsonc",
    "kt",
    "lock",
    "lua",
    "map",
    "markdown",
    "md",
    "nix",
    "php",
    "prisma",
    "properties",
    "proto",
    "ps1",
    "py",
    "rb",
    "rs",
    "sh",
    "sql",
    "svg",
    "swift",
    "toml",
    "tsv",
    "txt",
    "xml",
    "yaml",
    "yml",
    "zig",
    "zsh",
];

const PROTECTED_LOCKFILE_NAMES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
];

/// Return whether `path` has a known non-analyzed binary extension.
pub(super) fn is_known_binary_asset_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    KNOWN_BINARY_EXTENSIONS
        .binary_search(&lower.as_str())
        .is_ok()
}

/// Return whether `path` is an analyzed source, config, text, or lockfile
/// path that must never be stubbed by the large unknown-extension fallback.
fn is_protected_text_or_source_path(path: &Path) -> bool {
    if path
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            PROTECTED_LOCKFILE_NAMES
                .iter()
                .any(|lockfile| name.eq_ignore_ascii_case(lockfile))
        })
    {
        return true;
    }
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    crate::discover::SOURCE_EXTENSIONS.contains(&lower.as_str())
        || PROTECTED_TEXT_EXTENSIONS
            .binary_search(&lower.as_str())
            .is_ok()
}

/// Reusable buffer size for streaming blobs from `git cat-file --batch`.
const BLOB_COPY_BUF_BYTES: usize = 64 * 1024;

/// Maximum parallel `git cat-file --batch` workers for tree materialization.
const MAX_MATERIALIZE_WORKERS: usize = 4;

/// Minimum blob count before fanning out across multiple git workers.
const PARALLEL_MATERIALIZE_THRESHOLD: usize = 64;

/// One committed regular or executable blob to materialize under a worktree.
pub(super) struct BlobMaterializeEntry<'a> {
    pub(super) object_id: &'a str,
    pub(super) path: &'a Path,
    pub(super) executable: bool,
}

/// Create parent directories for `relative` under `root`. Verified prefixes
/// stay in `verified` so repeated siblings skip ancestor metadata lookups.
pub(super) fn create_safe_parent_directories_cached(
    root: &Path,
    relative: &Path,
    verified: &mut rustc_hash::FxHashSet<PathBuf>,
) -> EngineResult<()> {
    let Some(parent) = relative.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() || verified.contains(parent) {
        return Ok(());
    }
    let mut current = root.to_path_buf();
    let mut rel_prefix = PathBuf::new();
    for component in parent.components() {
        let Component::Normal(segment) = component else {
            return Err(unsafe_tree_path(relative));
        };
        current.push(segment);
        rel_prefix.push(segment);
        if verified.contains(&rel_prefix) {
            continue;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(EngineError::new(format!(
                    "refusing to materialize through non-directory path `{}`",
                    current.display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&current)
                    .map_err(|error| materialization_error(relative, error))?;
            }
            Err(error) => return Err(materialization_error(relative, error)),
        }
        verified.insert(rel_prefix.clone());
    }
    Ok(())
}

/// Create a new file at `path` with owner-appropriate mode.
///
/// Sets `0o644` or `0o755` at creation time on Unix. Executable files also
/// apply `0o755` on the open descriptor so restrictive umasks keep the execute
/// bit.
fn create_materialized_regular_file(path: &Path, executable: bool) -> EngineResult<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(if executable { 0o755 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let file = options
        .open(path)
        .map_err(|error| materialization_error(path, error))?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt as _;
        let permissions = std::fs::Permissions::from_mode(0o755);
        file.set_permissions(permissions)
            .map_err(|error| materialization_error(path, error))?;
    }
    Ok(file)
}

/// Materialize regular blobs in parallel using pipelined `git cat-file --batch`
/// workers and pre-verified parent directories.
pub(super) fn materialize_blob_entries(
    repo_root: &Path,
    destination: &Path,
    stubs: &[BlobMaterializeEntry<'_>],
    blobs: &[BlobMaterializeEntry<'_>],
    mode: BlobMaterializationMode,
) -> EngineResult<()> {
    if !stubs.is_empty() {
        stubs.par_iter().try_for_each(|entry| {
            let output_path = destination.join(entry.path);
            let _ = create_materialized_regular_file(&output_path, entry.executable)?;
            Ok::<(), EngineError>(())
        })?;
    }
    if blobs.is_empty() {
        return Ok(());
    }
    if crate::churn::prefetch::repo_has_promisor_pack(repo_root) {
        let mut ids: Vec<String> = blobs
            .iter()
            .map(|entry| entry.object_id.to_owned())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let _ = crate::churn::prefetch::prefetch_missing_blobs(repo_root, &ids);
    }
    let workers = if blobs.len() < PARALLEL_MATERIALIZE_THRESHOLD {
        1
    } else {
        rayon::current_num_threads().clamp(1, MAX_MATERIALIZE_WORKERS)
    };
    if workers == 1 {
        return materialize_blob_chunk(repo_root, destination, blobs, mode);
    }
    let chunk_size = blobs.len().div_ceil(workers);
    blobs
        .par_chunks(chunk_size)
        .try_for_each(|chunk| materialize_blob_chunk(repo_root, destination, chunk, mode))
}

struct ChildKillGuard(Option<Child>);

impl ChildKillGuard {
    fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn wait_checked(mut self) -> EngineResult<()> {
        let status = self
            .0
            .take()
            .ok_or_else(|| EngineError::new("Git object reader is already closed"))?
            .wait()
            .map_err(|error| {
                EngineError::new(format!("could not wait for Git object reader: {error}"))
            })?;
        if !status.success() {
            return Err(EngineError::new(format!(
                "Git object reader exited with status {status}"
            )));
        }
        Ok(())
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

fn materialize_blob_chunk(
    repo_root: &Path,
    destination: &Path,
    chunk: &[BlobMaterializeEntry<'_>],
    mode: BlobMaterializationMode,
) -> EngineResult<()> {
    let mut command = git_command(repo_root);
    command
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    fallow_process::close_inherited_descriptors(&mut command);
    let child = command
        .spawn()
        .map_err(|error| EngineError::new(format!("could not start Git object reader: {error}")))?;
    let mut guard = ChildKillGuard(Some(child));
    let stdin = guard
        .0
        .as_mut()
        .and_then(|child| child.stdin.take())
        .ok_or_else(|| EngineError::new("Git object reader has no stdin pipe"))?;
    let stdout = guard
        .0
        .as_mut()
        .and_then(|child| child.stdout.take())
        .ok_or_else(|| EngineError::new("Git object reader has no stdout pipe"))?;

    let read_result = std::thread::scope(|scope| {
        // Feeder only writes OIDs to the git pipe and never touches Rayon.
        let feeder = std::thread::Builder::new()
            .name("fallow-git-blob-feeder".to_owned())
            .spawn_scoped(scope, move || -> std::io::Result<()> {
                let mut writer = BufWriter::with_capacity(64 * 1024, stdin);
                for entry in chunk {
                    writer.write_all(entry.object_id.as_bytes())?;
                    writer.write_all(b"\n")?;
                }
                writer.flush()
            })
            .map_err(|error| {
                guard.kill_and_wait();
                EngineError::new(format!("could not spawn Git object feeder thread: {error}"))
            })?;
        let result = stream_blob_chunk_stdout(stdout, destination, chunk, mode);
        if result.is_err() {
            // Kill the child before joining the feeder so a full stdin pipe
            // returns BrokenPipe immediately instead of blocking.
            guard.kill_and_wait();
        }
        let feeder_res = feeder.join();
        if result.is_ok() {
            match feeder_res {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return Err(EngineError::new(format!(
                        "could not feed Git object reader: {error}"
                    )));
                }
                Err(_) => {
                    return Err(EngineError::new("Git object feeder thread panicked"));
                }
            }
        }
        result
    });
    read_result?;
    guard.wait_checked()
}

fn stream_blob_chunk_stdout(
    stdout: ChildStdout,
    destination: &Path,
    chunk: &[BlobMaterializeEntry<'_>],
    mode: BlobMaterializationMode,
) -> EngineResult<()> {
    let mut reader = BufReader::with_capacity(256 * 1024, stdout);
    let mut header = Vec::with_capacity(96);
    let mut copy_buf = vec![0u8; BLOB_COPY_BUF_BYTES];

    for entry in chunk {
        header.clear();
        reader
            .read_until(b'\n', &mut header)
            .map_err(|error| materialization_error(entry.path, error))?;
        let size = parse_blob_header(&header, entry.object_id, entry.path)?;
        let output_path = destination.join(entry.path);
        let mut file = create_materialized_regular_file(&output_path, entry.executable)?;
        copy_blob_body_buffered(
            &mut reader,
            entry.path,
            size,
            &mut file,
            mode,
            &mut copy_buf,
        )?;
        consume_terminator(&mut reader, entry.path)?;
    }
    Ok(())
}

fn parse_blob_header(header: &[u8], object_id: &str, path: &Path) -> EngineResult<u64> {
    let header = std::str::from_utf8(header)
        .map_err(|error| materialization_error(path, error))?
        .trim_end();
    let mut fields = header.split_ascii_whitespace();
    let returned_id = fields.next().unwrap_or_default();
    let object_type = fields.next().unwrap_or_default();
    let size = fields.next().unwrap_or_default();
    if returned_id != object_id || object_type != "blob" || fields.next().is_some() {
        return Err(EngineError::new(format!(
            "unexpected Git object response `{header}` for `{}`",
            path.display()
        )));
    }
    size.parse::<u64>()
        .map_err(|error| materialization_error(path, error))
}

fn consume_terminator(stdout: &mut BufReader<ChildStdout>, path: &Path) -> EngineResult<()> {
    let mut terminator = [0; 1];
    stdout
        .read_exact(&mut terminator)
        .map_err(|error| materialization_error(path, error))?;
    if terminator != *b"\n" {
        return Err(EngineError::new(format!(
            "Git object response for `{}` had no terminator",
            path.display()
        )));
    }
    Ok(())
}

/// Copy `size` bytes from `stdout` into `target` with `copy_buf`.
///
/// Under [`BlobMaterializationMode::StubBinaries`], large unknown-extension
/// blobs with a NUL byte in the first 8 KiB drain to sink and stay 0 bytes.
fn copy_blob_body_buffered(
    stdout: &mut BufReader<ChildStdout>,
    path: &Path,
    size: u64,
    target: &mut File,
    mode: BlobMaterializationMode,
    copy_buf: &mut [u8],
) -> EngineResult<()> {
    if mode == BlobMaterializationMode::StubBinaries
        && size > UNKNOWN_BINARY_SNIFF_MIN_BYTES
        && !is_protected_text_or_source_path(path)
    {
        return copy_or_stub_large_unknown_blob(stdout, path, size, target);
    }
    let mut remaining = size;
    while remaining > 0 {
        let to_read =
            usize::try_from(remaining.min(copy_buf.len() as u64)).unwrap_or(copy_buf.len());
        stdout
            .read_exact(&mut copy_buf[..to_read])
            .map_err(|error| materialization_error(path, error))?;
        target
            .write_all(&copy_buf[..to_read])
            .map_err(|error| materialization_error(path, error))?;
        remaining -= to_read as u64;
    }
    Ok(())
}

fn copy_or_stub_large_unknown_blob(
    stdout: &mut BufReader<ChildStdout>,
    path: &Path,
    size: u64,
    target: &mut File,
) -> EngineResult<()> {
    let mut prefix = [0u8; UNKNOWN_BINARY_SNIFF_PREFIX_BYTES];
    stdout
        .read_exact(&mut prefix)
        .map_err(|error| materialization_error(path, error))?;
    let remaining = size - u64::try_from(prefix.len()).unwrap_or(0);
    if prefix.contains(&0) {
        let drained = std::io::copy(&mut stdout.by_ref().take(remaining), &mut std::io::sink())
            .map_err(|error| materialization_error(path, error))?;
        if drained != remaining {
            return Err(EngineError::new(format!(
                "Git object reader returned {} of {size} bytes for `{}`",
                drained + u64::try_from(prefix.len()).unwrap_or(0),
                path.display()
            )));
        }
        return Ok(());
    }
    target
        .write_all(&prefix)
        .map_err(|error| materialization_error(path, error))?;
    let copied = std::io::copy(&mut stdout.by_ref().take(remaining), target)
        .map_err(|error| materialization_error(path, error))?;
    if copied != remaining {
        return Err(EngineError::new(format!(
            "Git object reader returned {} of {size} bytes for `{}`",
            copied + u64::try_from(prefix.len()).unwrap_or(0),
            path.display()
        )));
    }
    Ok(())
}

pub(super) struct BatchBlobReader {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl BatchBlobReader {
    pub(super) fn read_all(
        repo_root: &Path,
        entries: &[(&str, &Path)],
    ) -> EngineResult<Vec<Vec<u8>>> {
        if crate::churn::prefetch::repo_has_promisor_pack(repo_root) {
            let mut ids: Vec<String> = entries.iter().map(|(id, _)| (*id).to_owned()).collect();
            ids.sort_unstable();
            ids.dedup();
            let _ = crate::churn::prefetch::prefetch_missing_blobs(repo_root, &ids);
        }
        let mut reader = Self::spawn(repo_root)?;
        let mut out = Vec::with_capacity(entries.len());
        for (object_id, path) in entries {
            out.push(reader.read_blob(object_id, path)?);
        }
        reader.finish()?;
        Ok(out)
    }

    pub(super) fn spawn(repo_root: &Path) -> EngineResult<Self> {
        let mut command = git_command(repo_root);
        command
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        fallow_process::close_inherited_descriptors(&mut command);
        let mut child = command.spawn().map_err(|error| {
            EngineError::new(format!("could not start Git object reader: {error}"))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::new("Git object reader has no stdin pipe"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::new("Git object reader has no stdout pipe"))?;
        Ok(Self {
            child: Some(child),
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
        })
    }

    pub(super) fn read_blob(&mut self, object_id: &str, path: &Path) -> EngineResult<Vec<u8>> {
        let size = self.request_blob(object_id, path)?;
        let size = usize::try_from(size).map_err(|error| materialization_error(path, error))?;
        let mut bytes = vec![0; size];
        self.stdout
            .read_exact(&mut bytes)
            .map_err(|error| materialization_error(path, error))?;
        consume_terminator(&mut self.stdout, path)?;
        Ok(bytes)
    }

    fn request_blob(&mut self, object_id: &str, path: &Path) -> EngineResult<u64> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| EngineError::new("Git object reader stdin is closed"))?;
        writeln!(stdin, "{object_id}").map_err(|error| materialization_error(path, error))?;
        stdin
            .flush()
            .map_err(|error| materialization_error(path, error))?;

        let mut header = Vec::new();
        self.stdout
            .read_until(b'\n', &mut header)
            .map_err(|error| materialization_error(path, error))?;
        parse_blob_header(&header, object_id, path)
    }

    pub(super) fn finish(mut self) -> EngineResult<()> {
        self.stdin.take();
        let status = self
            .child
            .take()
            .ok_or_else(|| EngineError::new("Git object reader is already closed"))?
            .wait()
            .map_err(|error| {
                EngineError::new(format!("could not wait for Git object reader: {error}"))
            })?;
        if !status.success() {
            return Err(EngineError::new(format!(
                "Git object reader exited with status {status}"
            )));
        }
        Ok(())
    }
}

impl Drop for BatchBlobReader {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::{
        create_detached_base_worktree, create_staged_index_worktree, remove_staged_index_worktree,
        write_index_tree,
    };
    use super::*;
    use crate::git_fixture::fixture_git;

    #[test]
    fn extension_tables_are_sorted_unique_and_disjoint() {
        for window in KNOWN_BINARY_EXTENSIONS.windows(2) {
            assert!(
                window[0] < window[1],
                "KNOWN_BINARY_EXTENSIONS must be strictly sorted: {:?} >= {:?}",
                window[0],
                window[1]
            );
        }
        for window in PROTECTED_TEXT_EXTENSIONS.windows(2) {
            assert!(
                window[0] < window[1],
                "PROTECTED_TEXT_EXTENSIONS must be strictly sorted: {:?} >= {:?}",
                window[0],
                window[1]
            );
        }
        for &ext in crate::discover::SOURCE_EXTENSIONS {
            assert!(
                KNOWN_BINARY_EXTENSIONS.binary_search(&ext).is_err(),
                "source extension `{ext}` must never appear in KNOWN_BINARY_EXTENSIONS"
            );
        }
        for &ext in PROTECTED_TEXT_EXTENSIONS {
            assert!(
                KNOWN_BINARY_EXTENSIONS.binary_search(&ext).is_err(),
                "protected text extension `{ext}` must never appear in KNOWN_BINARY_EXTENSIONS"
            );
        }
        assert!(is_known_binary_asset_path(Path::new("logo.PNG")));
        assert!(is_known_binary_asset_path(Path::new("dir/mod.wasm")));
        assert!(!is_known_binary_asset_path(Path::new("icon.svg")));
        assert!(!is_known_binary_asset_path(Path::new("package-lock.json")));
        assert!(is_protected_text_or_source_path(Path::new("src/app.TSX")));
        assert!(is_protected_text_or_source_path(Path::new("yarn.lock")));
    }

    struct BinaryFixture {
        _temp: tempfile::TempDir,
        repo: std::path::PathBuf,
        source_bytes: &'static [u8],
        png_bytes: &'static [u8],
        svg_bytes: &'static [u8],
        small_tri: &'static [u8],
        large_len: u64,
    }

    fn create_binary_fixture() -> BinaryFixture {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("repo");
        fs::create_dir_all(repo.join("src")).expect("src dir");
        fs::create_dir_all(repo.join("assets")).expect("assets dir");

        let source_bytes = b"export const answer = 42;\n";
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-payload-bytes";
        let svg_bytes = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>\n";
        let small_tri = b"TRI\x00small-payload";

        let mut large_tri = vec![b'T'; 1_100_000];
        large_tri[16] = 0;
        let large_text = vec![b'a'; 1_100_000];
        let mut large_js = vec![b' '; 1_100_000];
        large_js[..12].copy_from_slice(b"export const");
        large_js[20] = 0;
        let mut large_lock = vec![b' '; 1_100_000];
        large_lock[0] = b'{';
        large_lock[1_099_999] = b'}';

        fs::write(repo.join("src/index.ts"), source_bytes).expect("write source");
        fs::write(repo.join("src/large.js"), &large_js).expect("write large js");
        fs::write(repo.join("assets/logo.png"), png_bytes).expect("write png");
        fs::write(repo.join("assets/photo.PNG"), png_bytes).expect("write PNG");
        fs::write(repo.join("assets/icon.svg"), svg_bytes).expect("write svg");
        fs::write(repo.join("assets/map.tri"), &large_tri).expect("write large tri");
        fs::write(repo.join("assets/small.tri"), small_tri).expect("write small tri");
        fs::write(repo.join("assets/big.customtext"), &large_text).expect("write large text");
        fs::write(repo.join("package-lock.json"), &large_lock).expect("write lockfile");

        fixture_git(&repo, &["init", "-q", "-b", "main"]);
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["commit", "-q", "-m", "initial"]);

        BinaryFixture {
            _temp: temp,
            repo,
            source_bytes,
            png_bytes,
            svg_bytes,
            small_tri,
            large_len: large_tri.len() as u64,
        }
    }

    #[test]
    fn detached_base_worktree_stubs_binaries_while_staged_worktree_keeps_full_bytes() {
        let fixture = create_binary_fixture();
        let base_dest = fixture.repo.parent().unwrap().join("base-snapshot");
        create_detached_base_worktree(&fixture.repo, &base_dest, "HEAD").expect("base snapshot");

        for stub in ["assets/logo.png", "assets/photo.PNG", "assets/map.tri"] {
            assert!(base_dest.join(stub).is_file(), "{stub} must exist");
            assert_eq!(
                fs::metadata(base_dest.join(stub)).expect("meta").len(),
                0,
                "{stub} must be stubbed to 0 bytes in base snapshot"
            );
        }
        assert_eq!(
            fs::read(base_dest.join("src/index.ts")).unwrap(),
            fixture.source_bytes
        );
        assert_eq!(
            fs::read(base_dest.join("assets/icon.svg")).unwrap(),
            fixture.svg_bytes
        );
        assert_eq!(
            fs::read(base_dest.join("assets/small.tri")).unwrap(),
            fixture.small_tri
        );
        for kept in ["src/large.js", "assets/big.customtext", "package-lock.json"] {
            assert_eq!(
                fs::metadata(base_dest.join(kept)).expect("meta").len(),
                fixture.large_len,
                "{kept} must keep full bytes"
            );
        }

        let staged_tree = write_index_tree(&fixture.repo, None).expect("write index tree");
        let staged_dest = fixture.repo.parent().unwrap().join("staged-worktree");
        create_staged_index_worktree(&fixture.repo, &staged_dest, &staged_tree)
            .expect("staged worktree");
        assert_eq!(
            fs::read(staged_dest.join("assets/logo.png")).unwrap(),
            fixture.png_bytes
        );
        assert_eq!(
            fs::metadata(staged_dest.join("assets/map.tri"))
                .unwrap()
                .len(),
            fixture.large_len
        );
        let diff = crate::git_fixture::fixture_git_command(&staged_dest)
            .args(["diff", "--name-only", "HEAD"])
            .output()
            .expect("git diff");
        assert!(
            diff.stdout.is_empty(),
            "staged worktree must not mark binary files modified: {}",
            String::from_utf8_lossy(&diff.stdout)
        );
        remove_staged_index_worktree(&fixture.repo, &staged_dest);
    }

    /// Known binary extensions must never be requested from `git cat-file --batch`,
    /// so blobless partial clones (`--filter=blob:none`) do not fetch them.
    /// Deleting the loose blob object proves the reader never touched it.
    #[test]
    fn known_binary_extensions_skip_git_object_reads() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("repo");
        fs::create_dir_all(repo.join("src")).expect("src dir");
        fs::write(repo.join("src/index.ts"), "export const x = 1;\n").expect("write source");
        fs::write(repo.join("logo.png"), b"\x89PNG\r\n\x1a\npromisor-blob").expect("write png");

        fixture_git(&repo, &["init", "-q", "-b", "main"]);
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["commit", "-q", "-m", "initial"]);

        let oid = super::super::run_git(&repo, &["rev-parse", "HEAD:logo.png"])
            .expect("logo.png object id");
        let loose_object = repo.join(".git/objects").join(&oid[..2]).join(&oid[2..]);
        assert!(loose_object.is_file(), "loose object exists before removal");
        fs::remove_file(&loose_object).expect("remove loose png object");

        let dest = temp.path().join("base-snapshot");
        create_detached_base_worktree(&repo, &dest, "HEAD")
            .expect("known binary stub must succeed without reading the blob object");
        assert!(dest.join("logo.png").is_file());
        assert_eq!(fs::metadata(dest.join("logo.png")).unwrap().len(), 0);
        assert_eq!(
            fs::read_to_string(dest.join("src/index.ts")).unwrap(),
            "export const x = 1;\n"
        );
    }

    #[test]
    fn parallel_blob_materialization_preserves_contents_and_stubs() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("repo");
        for idx in 0..80usize {
            let dir = repo.join(format!("packages/pkg-{}/src", idx % 8));
            fs::create_dir_all(&dir).expect("create package dir");
            fs::write(
                dir.join(format!("mod_{idx}.ts")),
                format!("export const value_{idx} = {idx};\n"),
            )
            .expect("write source");
        }
        fs::create_dir_all(repo.join("assets")).expect("assets dir");
        fs::write(repo.join("assets/icon.png"), b"\x89PNG\r\n\x1a\ndata").expect("write png");
        fs::write(repo.join("empty.txt"), b"").expect("write empty");
        fs::write(repo.join("tool.sh"), "#!/bin/sh\necho ok\n").expect("write script");

        fixture_git(&repo, &["init", "-q", "-b", "main"]);
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["update-index", "--chmod=+x", "tool.sh"]);
        fixture_git(&repo, &["commit", "-q", "-m", "seed"]);

        let dest = temp.path().join("base-parallel");
        create_detached_base_worktree(&repo, &dest, "HEAD")
            .expect("parallel materialization succeeds");

        for idx in 0..80usize {
            let rel = format!("packages/pkg-{}/src/mod_{idx}.ts", idx % 8);
            assert_eq!(
                fs::read_to_string(dest.join(&rel)).expect("read materialized file"),
                format!("export const value_{idx} = {idx};\n")
            );
        }
        assert_eq!(
            fs::metadata(dest.join("assets/icon.png"))
                .expect("png stub")
                .len(),
            0
        );
        assert_eq!(fs::read(dest.join("empty.txt")).expect("empty file"), b"");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_ne!(
                fs::metadata(dest.join("tool.sh"))
                    .expect("script meta")
                    .permissions()
                    .mode()
                    & 0o111,
                0
            );
        }
    }

    #[test]
    fn pipelined_blob_chunk_cleans_up_on_missing_object() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).expect("repo dir");
        fs::write(repo.join("a.txt"), "hello\n").expect("write");
        fixture_git(&repo, &["init", "-q", "-b", "main"]);
        fixture_git(&repo, &["add", "."]);
        fixture_git(&repo, &["commit", "-q", "-m", "seed"]);

        let dest = temp.path().join("out");
        fs::create_dir_all(&dest).expect("dest dir");
        let missing_oid = "0".repeat(40);
        let path = Path::new("missing.txt");
        let entries = vec![BlobMaterializeEntry {
            object_id: &missing_oid,
            path,
            executable: false,
        }];
        let err = materialize_blob_chunk(&repo, &dest, &entries, BlobMaterializationMode::Full)
            .expect_err("missing object must return an error without hanging");
        assert!(err.to_string().contains("unexpected Git object response"));
    }
}
