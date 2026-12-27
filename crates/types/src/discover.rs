//! File discovery types: discovered files, file IDs, and entry points.

use std::path::{Path, PathBuf};

/// Syntax that a plugin selects for a Markdown page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkdownDialect {
    /// Vue scripts in `<script>` and `<script setup>` blocks.
    VueScriptBlocks,
    /// Top-level MDX import and export statements.
    Mdx,
}

/// Maximum size of a Markdown source in bytes.
pub const MAX_MARKDOWN_BYTES: u64 = 1024 * 1024;

/// A discovered source file on disk.
///
/// # Examples
///
/// ```
/// use fallow_types::discover::{DiscoveredFile, FileId};
/// use std::path::PathBuf;
///
/// let file = DiscoveredFile {
///     id: FileId(0),
///     path: PathBuf::from("/project/src/index.ts"),
///     size_bytes: 2048,
/// };
/// assert_eq!(file.id, FileId(0));
/// assert_eq!(file.size_bytes, 2048);
/// ```
#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    /// Unique file index.
    pub id: FileId,
    /// Absolute path.
    pub path: PathBuf,
    /// File size in bytes (for sorting largest-first).
    pub size_bytes: u64,
}

/// Symlink canonicalization state recorded during source discovery.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DiscoveredSymlinks {
    /// Exact symlink targets were not recorded (default for direct callers
    /// or filesystems that omit directory entry types).
    #[default]
    Unknown,
    /// Every discovered source symlink has its `(link_path, canonical_target)`
    /// pair recorded; an empty list means no discovered source file was a symlink.
    Known(Vec<(PathBuf, PathBuf)>),
}

impl DiscoveredSymlinks {
    /// Start an empty exact symlink tracker for a fresh filesystem walk.
    #[must_use]
    pub const fn empty_known() -> Self {
        Self::Known(Vec::new())
    }

    /// Record one discovered source symlink and its canonical target.
    pub fn record(&mut self, link_path: PathBuf, canonical_target: PathBuf) {
        if let Self::Known(targets) = self {
            targets.push((link_path, canonical_target));
        }
    }

    /// Fall back to `Unknown` when entry file types are unavailable.
    pub fn mark_unknown(&mut self) {
        *self = Self::Unknown;
    }

    /// Merge another worker's symlink state into this one.
    pub fn merge(&mut self, other: Self) {
        match (self, other) {
            (Self::Known(dst), Self::Known(mut src)) => dst.append(&mut src),
            (dst, _) => *dst = Self::Unknown,
        }
    }

    /// Sort recorded symlink pairs deterministically by link path.
    pub fn sort(&mut self) {
        if let Self::Known(targets) = self {
            targets.sort_unstable();
        }
    }

    /// Whether any source file may be a symlink.
    #[must_use]
    pub const fn has_symlinks(&self) -> bool {
        !matches!(self, Self::Known(targets) if targets.is_empty())
    }
}

/// Compact file identifier.
///
/// A newtype wrapper around `u32` used as a stable index into file arrays.
/// `FileId`s are path-sorted (not insertion order) for stable cross-run identity.
///
/// # Examples
///
/// ```
/// use fallow_types::discover::FileId;
///
/// let id = FileId(42);
/// assert_eq!(id.0, 42);
///
/// // Implements Copy
/// let copy = id;
/// assert_eq!(id, copy);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct FileId(pub u32);

const _: () = assert!(std::mem::size_of::<FileId>() == 4);
#[cfg(all(target_pointer_width = "64", unix))]
const _: () = assert!(std::mem::size_of::<DiscoveredFile>() == 40);

/// Persistable file identity for cache entries that need to survive `FileId`
/// churn across runs.
///
/// `FileId` remains a dense in-memory index. This key is path-derived, root
/// relative where possible, and uses `/` separators so graph-cache metadata can
/// compare file identity without relying on platform path display quirks.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct StableFileKey(String);

impl StableFileKey {
    /// Build a stable key from an absolute path and the analysis root.
    #[must_use]
    pub fn from_root_relative(root: &Path, path: &Path) -> Self {
        let relative = crate::strip_path_prefix(path, root).unwrap_or(path);
        Self(normalize_path(relative))
    }

    /// Build a key that is different for each file of the current host.
    ///
    /// On Unix a backslash is part of a file name, so `a\b.ts` and `a/b.ts`
    /// are two files. The other constructors give both the same key, so that a
    /// finding has one identity on each platform. A cache that stays on its
    /// host must keep the two files apart, and uses this key.
    #[must_use]
    pub fn host_exact(root: &Path, path: &Path) -> Self {
        Self(host_path_text(
            crate::strip_path_prefix(path, root).unwrap_or(path),
        ))
    }

    /// Build a stable key from an already-root-relative path.
    #[must_use]
    pub fn from_relative(path: &Path) -> Self {
        Self(normalize_path(path))
    }

    /// Stable string used in persisted cache manifests.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text of `path` with forward slashes as separators. Only Windows uses a
/// backslash as a separator, so a backslash stays on the other hosts.
#[must_use]
pub fn host_path_text(path: &Path) -> String {
    if cfg!(windows) {
        normalize_path(path)
    } else {
        path.to_string_lossy().into_owned()
    }
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// An entry point into the module graph.
#[derive(Debug, Clone)]
pub struct EntryPoint {
    /// Absolute path to the entry point file.
    pub path: PathBuf,
    /// How this entry point was discovered.
    pub source: EntryPointSource,
}

impl std::fmt::Display for EntryPointSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PackageJsonMain => f.write_str("package.json main"),
            Self::PackageJsonModule => f.write_str("package.json module"),
            Self::PackageJsonExports => f.write_str("package.json exports"),
            Self::PackageJsonBin => f.write_str("package.json bin"),
            Self::PackageJsonTypes => f.write_str("package.json types"),
            Self::PackageJsonTypings => f.write_str("package.json typings"),
            Self::PackageJsonSource => f.write_str("package.json source"),
            Self::PackageJsonBrowser => f.write_str("package.json browser"),
            Self::PackageJsonScript { .. } => f.write_str("package.json script"),
            Self::Plugin { name } => write!(f, "{name}"),
            Self::TestFile => f.write_str("test file"),
            Self::DefaultIndex => f.write_str("default index"),
            Self::ManualEntry => f.write_str("manual entry"),
            Self::InfrastructureConfig => f.write_str("infrastructure config"),
            Self::DynamicallyLoaded => f.write_str("dynamically loaded"),
            Self::ContractConsumer => f.write_str("contract consumer"),
        }
    }
}

impl EntryPointSource {
    /// A script entry point that the package.json script `script` runs.
    #[must_use]
    pub fn package_json_script(script: impl Into<String>) -> Self {
        Self::PackageJsonScript {
            script: script.into(),
        }
    }

    /// The package.json script key of a script entry point. `None` for every
    /// other source.
    #[must_use]
    pub fn script(&self) -> Option<&str> {
        if let Self::PackageJsonScript { script } = self {
            Some(script)
        } else {
            None
        }
    }
}

/// Where an entry point was discovered from.
#[derive(Debug, Clone)]
pub enum EntryPointSource {
    /// The `main` field in package.json.
    PackageJsonMain,
    /// The `module` field in package.json.
    PackageJsonModule,
    /// The `exports` field in package.json.
    PackageJsonExports,
    /// The `bin` field in package.json.
    PackageJsonBin,
    /// The `types` field in package.json.
    PackageJsonTypes,
    /// The `typings` field in package.json.
    PackageJsonTypings,
    /// The `source` field in package.json.
    PackageJsonSource,
    /// The `browser` field in package.json.
    PackageJsonBrowser,
    /// A script command in package.json.
    PackageJsonScript {
        /// The key of the script in `scripts`, e.g. `build`.
        script: String,
    },
    /// Detected by a framework plugin.
    Plugin {
        /// Name of the plugin that detected this entry point.
        name: String,
    },
    /// A test file (e.g., `*.test.ts`, `*.spec.ts`).
    TestFile,
    /// A default index file (e.g., `src/index.ts`).
    DefaultIndex,
    /// Manually configured in fallow config.
    ManualEntry,
    /// Discovered from infrastructure config files (Dockerfile, Procfile, fly.toml).
    InfrastructureConfig,
    /// Declared in `dynamicallyLoaded` config as a runtime-loaded file.
    DynamicallyLoaded,
    /// Exported handler referenced by a non-JS client via `contractConsumers`.
    ContractConsumer,
}

/// How the test patterns of the end-to-end runners select a file. Playwright
/// also selects each `.spec.` and `.test.` file, so a match does not prove
/// that the file is an end-to-end spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndToEndMatch {
    /// No pattern of an end-to-end runner selects the file.
    None,
    /// A pattern of another test runner also selects the file.
    Shared,
    /// Only patterns of end-to-end runners select the file.
    Exclusive,
}

#[cfg(test)]
mod stable_file_key_tests {
    use super::*;

    #[test]
    fn stable_file_key_strips_root_prefix() {
        let key = StableFileKey::from_root_relative(
            Path::new("/project"),
            Path::new("/project/src/index.ts"),
        );

        assert_eq!(key.as_str(), "src/index.ts");
    }

    #[test]
    fn stable_file_key_keeps_path_when_outside_root() {
        let key =
            StableFileKey::from_root_relative(Path::new("/project"), Path::new("/other/file.ts"));

        assert_eq!(key.as_str(), "/other/file.ts");
    }

    /// On Unix both paths name different files, so a cache needs two keys.
    #[cfg(unix)]
    #[test]
    fn host_exact_key_keeps_a_literal_backslash_apart_from_a_separator() {
        let key = |path: &str| StableFileKey::host_exact(Path::new("/project"), Path::new(path));

        assert_eq!(key("/project/a/b.ts").as_str(), "a/b.ts");
        assert_eq!(key(r"/project/a\b.ts").as_str(), r"a\b.ts");
    }

    #[test]
    fn stable_file_key_normalizes_windows_separators() {
        let key = StableFileKey::from_relative(Path::new(r"src\feature\file.ts"));

        assert_eq!(key.as_str(), "src/feature/file.ts");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_point_source_display_all_variants() {
        assert_eq!(
            EntryPointSource::PackageJsonMain.to_string(),
            "package.json main"
        );
        assert_eq!(
            EntryPointSource::PackageJsonModule.to_string(),
            "package.json module"
        );
        assert_eq!(
            EntryPointSource::PackageJsonExports.to_string(),
            "package.json exports"
        );
        assert_eq!(
            EntryPointSource::PackageJsonBin.to_string(),
            "package.json bin"
        );
        assert_eq!(
            EntryPointSource::PackageJsonTypes.to_string(),
            "package.json types"
        );
        assert_eq!(
            EntryPointSource::PackageJsonTypings.to_string(),
            "package.json typings"
        );
        assert_eq!(
            EntryPointSource::PackageJsonSource.to_string(),
            "package.json source"
        );
        assert_eq!(
            EntryPointSource::PackageJsonBrowser.to_string(),
            "package.json browser"
        );
        assert_eq!(
            EntryPointSource::PackageJsonScript {
                script: "build".to_string()
            }
            .to_string(),
            "package.json script"
        );
        assert_eq!(
            EntryPointSource::Plugin {
                name: "vitest".to_string()
            }
            .to_string(),
            "vitest"
        );
        assert_eq!(EntryPointSource::TestFile.to_string(), "test file");
        assert_eq!(EntryPointSource::DefaultIndex.to_string(), "default index");
        assert_eq!(EntryPointSource::ManualEntry.to_string(), "manual entry");
        assert_eq!(
            EntryPointSource::InfrastructureConfig.to_string(),
            "infrastructure config"
        );
        assert_eq!(
            EntryPointSource::DynamicallyLoaded.to_string(),
            "dynamically loaded"
        );
    }

    #[test]
    fn discovered_symlinks_tracks_known_targets_and_unknown_transitions() {
        let mut a = DiscoveredSymlinks::empty_known();
        assert!(!a.has_symlinks());
        a.record(PathBuf::from("b.ts"), PathBuf::from("real_b.ts"));
        a.record(PathBuf::from("a.ts"), PathBuf::from("real_a.ts"));
        assert!(a.has_symlinks());
        a.sort();
        assert_eq!(
            a,
            DiscoveredSymlinks::Known(vec![
                (PathBuf::from("a.ts"), PathBuf::from("real_a.ts")),
                (PathBuf::from("b.ts"), PathBuf::from("real_b.ts")),
            ])
        );

        // Merging Known + Known combines targets.
        let mut b = DiscoveredSymlinks::empty_known();
        b.record(PathBuf::from("c.ts"), PathBuf::from("real_c.ts"));
        a.merge(b);
        assert!(matches!(&a, DiscoveredSymlinks::Known(v) if v.len() == 3));

        // Merging Known + Unknown or Unknown + Known collapses to Unknown.
        a.merge(DiscoveredSymlinks::Unknown);
        assert_eq!(a, DiscoveredSymlinks::Unknown);
        assert!(a.has_symlinks());

        let mut u = DiscoveredSymlinks::Unknown;
        u.record(PathBuf::from("ignored.ts"), PathBuf::from("real.ts"));
        u.merge(DiscoveredSymlinks::empty_known());
        assert_eq!(u, DiscoveredSymlinks::Unknown);

        let mut u2 = DiscoveredSymlinks::Unknown;
        u2.merge(DiscoveredSymlinks::Unknown);
        assert_eq!(u2, DiscoveredSymlinks::Unknown);

        let mut marked = DiscoveredSymlinks::empty_known();
        marked.mark_unknown();
        assert_eq!(marked, DiscoveredSymlinks::Unknown);
    }
}
