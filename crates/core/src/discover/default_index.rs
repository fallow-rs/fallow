//! The default index entry points of a package with no other entry point,
//! and the files of one package in the sorted file list.

use std::path::Path;

use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};

/// Default index patterns used when no other entry points are found.
///
/// A root `index.html` is the entry of a static site with no package
/// manifest. The browser loads it, and it links the scripts and stylesheets.
const DEFAULT_INDEX_PATTERNS: &[&str] = &[
    "src/index.{ts,tsx,js,jsx}",
    "src/main.{ts,tsx,js,jsx}",
    "index.{ts,tsx,js,jsx}",
    "main.{ts,tsx,js,jsx}",
    "index.html",
];

/// Process-wide matcher for the compile-time default index patterns.
pub fn default_index_matchers() -> &'static globset::GlobSet {
    static MATCHERS: std::sync::OnceLock<globset::GlobSet> = std::sync::OnceLock::new();
    MATCHERS.get_or_init(|| {
        let mut builder = globset::GlobSetBuilder::new();
        for pattern in DEFAULT_INDEX_PATTERNS {
            if let Ok(glob) = globset::Glob::new(pattern) {
                builder.add(glob);
            }
        }
        builder.build().unwrap_or_default()
    })
}

/// The discovered files, for the default index fallback of many workspace
/// packages. The order check runs once, and only when a package needs the
/// fallback, because most packages declare an entry and need no file list.
pub struct PackageFiles<'a> {
    files: &'a [DiscoveredFile],
    sorted: std::sync::OnceLock<bool>,
}

impl<'a> PackageFiles<'a> {
    #[must_use]
    pub const fn new(files: &'a [DiscoveredFile]) -> Self {
        Self {
            files,
            sorted: std::sync::OnceLock::new(),
        }
    }

    /// The files below `dir`, or all files when they are not in path order.
    #[must_use]
    pub fn below(&self, dir: &Path) -> &'a [DiscoveredFile] {
        if *self.sorted.get_or_init(|| files_are_sorted(self.files)) {
            files_below(self.files, dir)
        } else {
            self.files
        }
    }
}

/// Whether `files` is in path order, as discovery gives it.
#[must_use]
fn files_are_sorted(files: &[DiscoveredFile]) -> bool {
    files.is_sorted_by(|a, b| a.path <= b.path)
}

/// The files below `dir` in `files`, which must be in path order (see
/// [`files_are_sorted`]). Path order compares paths component by component,
/// so the files below one directory form one run.
#[must_use]
fn files_below<'a>(files: &'a [DiscoveredFile], dir: &Path) -> &'a [DiscoveredFile] {
    let start = files.partition_point(|file| file.path.as_path() < dir);
    let len = files[start..].partition_point(|file| file.path.starts_with(dir));
    &files[start..start + len]
}

/// Fall back to default index patterns if no entries were found.
///
/// When `ws_filter` is `Some`, only files whose path starts with the given
/// workspace root are considered (used for workspace-scoped discovery).
pub fn apply_default_fallback(
    files: &[DiscoveredFile],
    root: &Path,
    ws_filter: Option<&Path>,
) -> Vec<EntryPoint> {
    let default_matchers = default_index_matchers();

    let mut entries = Vec::new();
    for file in files {
        if let Some(ws_root) = ws_filter
            && file.path.strip_prefix(ws_root).is_err()
        {
            continue;
        }
        let relative = file.path.strip_prefix(root).unwrap_or(&file.path);
        let relative_str = relative.to_string_lossy();
        if default_matchers.is_match(relative_str.as_ref()) {
            entries.push(EntryPoint {
                path: file.path.clone(),
                source: EntryPointSource::DefaultIndex,
            });
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::discover::FileId;

    use super::*;

    /// A sibling whose name starts with the directory name, such as
    /// `packages/a-b` next to `packages/a`, is not below the directory.
    #[test]
    fn files_below_gives_the_run_below_one_directory() {
        let paths = [
            "/p/packages/a-b/index.ts",
            "/p/packages/a/index.ts",
            "/p/packages/a/src/index.ts",
            "/p/packages/a/src/nested/index.ts",
            "/p/packages/a.ts",
            "/p/packages/b/index.ts",
        ];
        let mut files: Vec<DiscoveredFile> = paths
            .iter()
            .enumerate()
            .map(|(idx, path)| DiscoveredFile {
                id: FileId(idx as u32),
                path: PathBuf::from(path),
                size_bytes: 0,
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        assert!(files_are_sorted(&files));
        let dir = Path::new("/p/packages/a");
        let below: Vec<&Path> = files_below(&files, dir)
            .iter()
            .map(|file| file.path.as_path())
            .collect();
        let expected: Vec<&Path> = files
            .iter()
            .map(|file| file.path.as_path())
            .filter(|path| path.starts_with(dir))
            .collect();
        assert_eq!(below, expected);
        assert_eq!(below.len(), 3);
        assert!(files_below(&files, Path::new("/p/packages/c")).is_empty());
    }

    #[test]
    fn default_index_matchers_preserve_patterns_and_are_shared() {
        let matchers = default_index_matchers();
        for path in [
            "src/index.ts",
            "src/index.tsx",
            "src/index.js",
            "src/index.jsx",
            "src/main.ts",
            "src/main.tsx",
            "src/main.js",
            "src/main.jsx",
            "index.ts",
            "index.tsx",
            "index.js",
            "index.jsx",
            "main.ts",
            "main.tsx",
            "main.js",
            "main.jsx",
            "index.html",
        ] {
            assert!(
                matchers.is_match(path),
                "default index did not match {path}"
            );
        }
        for path in [
            "src/index.mts",
            "src/nested/index.ts",
            "packages/app/src/index.ts",
            "custom-entry.ts",
            "src/index.html",
            "public/index.html",
        ] {
            assert!(!matchers.is_match(path), "non-default index matched {path}");
        }

        std::thread::scope(|scope| {
            let handles = std::iter::repeat_with(|| scope.spawn(default_index_matchers))
                .take(4)
                .collect::<Vec<_>>();
            for handle in handles {
                let from_thread = handle.join().expect("fallback matcher thread");
                assert!(std::ptr::eq(matchers, from_thread));
            }
        });
    }
}
