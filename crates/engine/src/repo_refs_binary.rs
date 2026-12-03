//! Binary asset stubbing policy for unregistered audit base snapshots.
//!
//! Base snapshots only feed static analysis (discovery, extraction, module
//! resolution, duplication, and health). Non-analyzed binary assets are still
//! written as 0-byte regular files so file-existence checks in module
//! resolution stay identical to the host checkout. Known binary extensions
//! bypass `git cat-file --batch` completely, so blobless partial clones
//! (`--filter=blob:none`) never trigger lazy promisor fetches for them.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use crate::{EngineError, EngineResult};

use super::{git_command, materialization_error};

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

/// Copy `size` bytes from a `git cat-file --batch` stream into `target`, or
/// drain to sink and leave `target` at 0 bytes when `mode` is
/// [`BlobMaterializationMode::StubBinaries`] and the blob is a large
/// unknown-extension binary (size > 1 MiB, not protected text/source, and a
/// NUL byte appears in the first 8 KiB).
pub(super) fn copy_blob_body(
    stdout: &mut BufReader<ChildStdout>,
    path: &Path,
    size: u64,
    target: &mut File,
    mode: BlobMaterializationMode,
) -> EngineResult<()> {
    if mode == BlobMaterializationMode::StubBinaries
        && size > UNKNOWN_BINARY_SNIFF_MIN_BYTES
        && !is_protected_text_or_source_path(path)
    {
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
        return Ok(());
    }

    let copied = std::io::copy(&mut stdout.by_ref().take(size), target)
        .map_err(|error| materialization_error(path, error))?;
    if copied != size {
        return Err(EngineError::new(format!(
            "Git object reader returned {copied} of {size} bytes for `{}`",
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
    pub(super) fn spawn(repo_root: &Path) -> EngineResult<Self> {
        let mut command = git_command(repo_root);
        command
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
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

    pub(super) fn copy_blob(
        &mut self,
        object_id: &str,
        path: &Path,
        target: &mut File,
        mode: BlobMaterializationMode,
    ) -> EngineResult<()> {
        let size = self.request_blob(object_id, path)?;
        copy_blob_body(&mut self.stdout, path, size, target, mode)?;
        self.consume_blob_terminator(path)
    }

    pub(super) fn read_blob(&mut self, object_id: &str, path: &Path) -> EngineResult<Vec<u8>> {
        let size = self.request_blob(object_id, path)?;
        let size = usize::try_from(size).map_err(|error| materialization_error(path, error))?;
        let mut bytes = vec![0; size];
        self.stdout
            .read_exact(&mut bytes)
            .map_err(|error| materialization_error(path, error))?;
        self.consume_blob_terminator(path)?;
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
        let header = std::str::from_utf8(&header)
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

    fn consume_blob_terminator(&mut self, path: &Path) -> EngineResult<()> {
        let mut terminator = [0; 1];
        self.stdout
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
}
