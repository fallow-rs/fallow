//! Map a package entry in build output back to its source file.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use fallow_config::{TsconfigOutputMap, TsconfigOutputResolution};
use fallow_types::discover::{EntryPoint, EntryPointSource};

use super::entry_points::{
    EntryProbe, EntryTargets, IsDiscovered, OutputDirEntry, entry_has_parent_dir,
    resolve_entry_path_with_output_map, resolve_entry_via_output_dir,
};
use crate::plugins::config_parser::lexical_normalize;

/// Lazily initialized [`TsconfigOutputMap`] for one package root.
///
/// Packages whose entry points are source files (or empty) never read `tsconfig`
/// files from disk, and packages with multiple output entries read them once.
pub struct LazyTsconfigOutputMap<'a> {
    root: &'a Path,
    map: OnceCell<TsconfigOutputMap>,
}

impl<'a> LazyTsconfigOutputMap<'a> {
    #[must_use]
    pub const fn new(root: &'a Path) -> Self {
        Self {
            root,
            map: OnceCell::new(),
        }
    }

    /// Resolve a generated entry, skipping `tsconfig` reads when `entry` cannot
    /// be an emitted JavaScript or declaration path.
    #[must_use]
    pub fn resolve_source_for_entry(
        &self,
        entry: &str,
        source_extensions: &[&str],
    ) -> TsconfigOutputResolution {
        if !TsconfigOutputMap::entry_has_output_suffix(entry) {
            return TsconfigOutputResolution::Unconfigured;
        }
        self.map
            .get_or_init(|| TsconfigOutputMap::from_project(self.root))
            .resolve_source_for_entry(entry, source_extensions)
    }
}

/// Resolve a package entry path against analyzed files, reusing `output_map`
/// across all entries of the same package.
pub fn resolve_entry_path_with_discovered_and_output_map(
    base: &Path,
    entry: &str,
    canonical_root: &Path,
    source: EntryPointSource,
    is_discovered: IsDiscovered<'_>,
    output_map: &LazyTsconfigOutputMap<'_>,
) -> Option<EntryPoint> {
    resolve_entry_path_with_output_map(
        base,
        entry,
        canonical_root,
        source,
        None,
        EntryTargets {
            output_map,
            discovered: Some(is_discovered),
            probe: EntryProbe::Package,
        },
    )
}

/// Map a package entry that points at build output to its source file.
///
/// This runs only the output-directory step of package entry resolution,
/// so `tsconfig` `rootDir` and `outDir` apply. `base` is the package
/// directory and is also the boundary for the result. Returns `None` when
/// the entry is not build output or no source file exists.
pub fn output_entry_source_file(base: &Path, entry: &str) -> Option<PathBuf> {
    if entry.contains('*') || entry_has_parent_dir(entry) {
        return None;
    }
    let canonical_base = dunce::canonicalize(base).ok()?;
    let output_map = LazyTsconfigOutputMap::new(base);
    let targets = EntryTargets {
        output_map: &output_map,
        discovered: None,
        probe: EntryProbe::Package,
    };
    match resolve_entry_via_output_dir(
        base,
        entry,
        &canonical_base,
        EntryPointSource::PackageJsonMain,
        None,
        targets,
    ) {
        OutputDirEntry::ShortCircuit(entry_point) => {
            entry_point.map(|entry_point| lexical_normalize(&entry_point.path))
        }
        OutputDirEntry::Continue => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_output_map_skips_initialization_for_non_output_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("tsconfig.json"),
            r#"{"compilerOptions":{"rootDir":"src","outDir":"dist"}}"#,
        )
        .expect("write tsconfig");
        std::fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        std::fs::write(dir.path().join("src/index.ts"), "export const a = 1;").expect("write src");

        let lazy = LazyTsconfigOutputMap::new(dir.path());
        assert_eq!(
            lazy.resolve_source_for_entry("./src/index.ts", &["ts"]),
            TsconfigOutputResolution::Unconfigured
        );
        assert!(
            lazy.map.get().is_none(),
            "non-output entry must not initialize TsconfigOutputMap"
        );
        assert_eq!(
            lazy.resolve_source_for_entry("./dist/index.js", &["ts"]),
            TsconfigOutputResolution::Resolved(dir.path().join("src/index.ts"))
        );
        assert!(lazy.map.get().is_some());
        assert_eq!(
            lazy.resolve_source_for_entry("./dist/missing.js", &["ts"]),
            TsconfigOutputResolution::ConfiguredWithoutSource
        );
    }
}
