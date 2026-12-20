//! File-name globs that select the files of the source discovery walk.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fallow_types::discover::DiscoveredSymlinks;
use rustc_hash::FxHashSet;

use super::walk::SOURCE_EXTENSIONS;

/// Resolve a symlinked walk entry inside `canonical_root`, returning its
/// canonical target path and regular-file byte length.
pub(super) fn contained_symlink_file_size(
    path: &Path,
    canonical_root: Option<&Path>,
) -> Option<(PathBuf, u64)> {
    let root = canonical_root?;
    let target = path.canonicalize().ok()?;
    if !target.starts_with(root) {
        return None;
    }
    let metadata = target.metadata().ok()?;
    metadata.is_file().then_some((target, metadata.len()))
}

/// Whether `entry` is a symlink below the walk root.
pub(super) fn is_symlink_below_root(entry: &ignore::DirEntry) -> bool {
    entry.depth() > 0 && entry.path_is_symlink()
}

/// Return `true` when `entry` is a directory, falling back to `Unknown` when
/// directory entry types are unavailable or a symlinked directory is traversed.
pub(super) fn record_directory_entry(
    entry: &ignore::DirEntry,
    symlinks: &mut DiscoveredSymlinks,
) -> bool {
    let Some(ft) = entry.file_type() else {
        symlinks.mark_unknown();
        return false;
    };
    if ft.is_dir() {
        if is_symlink_below_root(entry) {
            symlinks.mark_unknown();
        }
        return true;
    }
    false
}

/// Record symlink metadata for a discovered source entry and return its byte size.
pub(super) fn record_source_entry_size(
    entry: &ignore::DirEntry,
    symlink_info: Option<(PathBuf, u64)>,
    symlinks: &mut DiscoveredSymlinks,
) -> u64 {
    match symlink_info {
        Some((target, size)) => {
            symlinks.record(entry.path().to_path_buf(), target);
            size
        }
        None => {
            if entry.file_type().is_none() {
                symlinks.mark_unknown();
            }
            entry.metadata().map_or(0, |m| m.len())
        }
    }
}

/// The set of config-file basenames (last path component of every built-in
/// plugin `config_patterns()` entry, brace forms preserved) that the walk should
/// additionally admit so non-source configs (`tsconfig.json`, `bunfig.toml`,
/// `.eslintrc.json`, ...) can be captured in one traversal instead of being
/// re-discovered by a filesystem re-walk in `discover_config_files`.
///
/// A source-extension config normally goes to the source channel. When
/// `ignorePatterns` excludes it, the config channel can still carry it.
fn config_candidate_basename_globs() -> &'static [String] {
    static GLOBS: OnceLock<Vec<String>> = OnceLock::new();
    GLOBS.get_or_init(|| {
        let mut set: FxHashSet<String> = FxHashSet::default();
        for plugin in crate::plugins::registry::builtin::create_builtin_plugins() {
            for pattern in plugin.config_patterns() {
                let basename = pattern.rsplit('/').next().unwrap_or(pattern);
                set.insert(basename.to_string());
            }
            // Tooling evidence resolves always-used files, such as `.c8rc.json`,
            // in workspace directories against the candidate index. A wildcard
            // basename such as `*` would capture every file, so it stays out.
            if plugin.tooling_dependencies().is_empty() {
                continue;
            }
            for pattern in plugin.always_used() {
                let basename = pattern.rsplit('/').next().unwrap_or(pattern);
                if !basename.starts_with('!') && !basename.contains(['*', '?', '[']) {
                    set.insert(basename.to_string());
                }
            }
        }
        let mut globs: Vec<String> = set.into_iter().collect();
        globs.sort_unstable();
        globs
    })
}

/// Only a full config pattern can admit an ignored source. A basename
/// such as `main.ts` alone would also admit unrelated application files.
pub(super) fn matches_plugin_config(relative: &Path) -> bool {
    static BASENAMES: OnceLock<globset::GlobSet> = OnceLock::new();
    static PATTERNS: OnceLock<globset::GlobSet> = OnceLock::new();
    let names = BASENAMES.get_or_init(|| {
        let mut builder = globset::GlobSetBuilder::new();
        add_config_basenames(&mut builder);
        builder.build().unwrap_or_default()
    });
    if !walk_admits_file(names, relative) {
        return false;
    }
    PATTERNS
        .get_or_init(|| {
            let mut builder = globset::GlobSetBuilder::new();
            for pattern in crate::plugins::registry::builtin_config_patterns() {
                let nested = format!("**/{}", pattern.trim_start_matches("**/"));
                if let Ok(glob) = fallow_config::compile_path_glob(&nested) {
                    builder.add(glob);
                }
            }
            builder.build().unwrap_or_default()
        })
        .is_match(relative)
}

fn add_config_basenames(builder: &mut globset::GlobSetBuilder) {
    for name in config_candidate_basename_globs() {
        if let Ok(glob) = fallow_config::compile_path_glob(name) {
            builder.add(glob);
        }
    }
}

/// File-name globs that decide which files the walk yields. Always holds the
/// known source extensions. When `capture_config` is set, it also holds the
/// config-candidate basenames, so the walk yields them for the second
/// collection channel.
///
/// The walk filter reads the set by reference. `WalkBuilder::types` takes an owned
/// `Types`, and since globset 0.4.22 a copy of its `GlobSet` copies every glob
/// on each walk (issue #5839).
#[expect(
    clippy::expect_used,
    reason = "source file globs are hard-coded compile-time constants"
)]
pub(super) fn walk_file_types(capture_config: bool) -> &'static globset::GlobSet {
    static SOURCE_TYPES: OnceLock<globset::GlobSet> = OnceLock::new();
    static SOURCE_AND_CONFIG_TYPES: OnceLock<globset::GlobSet> = OnceLock::new();

    let cache = if capture_config {
        &SOURCE_AND_CONFIG_TYPES
    } else {
        &SOURCE_TYPES
    };
    cache.get_or_init(|| {
        let mut builder = globset::GlobSetBuilder::new();
        let source_glob = format!("*.{{{}}}", SOURCE_EXTENSIONS.join(","));
        builder.add(fallow_config::compile_path_glob(&source_glob).expect("valid glob"));
        if capture_config {
            add_config_basenames(&mut builder);
        }
        builder.build().expect("valid types")
    })
}

/// Whether the walk drops `entry`: a file whose name matches none of `types`.
pub(super) fn walk_skips_file(types: &globset::GlobSet, entry: &ignore::DirEntry) -> bool {
    !entry.file_type().is_some_and(|kind| kind.is_dir()) && !walk_admits_file(types, entry.path())
}

/// Whether the walk yields `path`: its file name matches one of `types`.
fn walk_admits_file(types: &globset::GlobSet, path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| types.is_match(Path::new(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_types_match_every_supported_source_extension() {
        for capture_config in [false, true] {
            let types = walk_file_types(capture_config);
            for extension in SOURCE_EXTENSIONS {
                let path = format!("packages/ui/src/nested/component.{extension}");
                assert!(
                    walk_admits_file(types, Path::new(&path)),
                    "expected source match for {path} with capture_config={capture_config}"
                );
            }
        }
    }

    #[test]
    fn walk_types_match_typescript_declaration_files() {
        let types = walk_file_types(true);
        for path in [
            "src/env.d.ts",
            "packages/app/types/generated.d.mts",
            "packages/app/types/compat.d.cts",
        ] {
            assert!(
                walk_admits_file(types, Path::new(path)),
                "expected declaration source match for {path}"
            );
        }
    }

    #[test]
    fn walk_types_reject_source_extension_near_misses() {
        for capture_config in [false, true] {
            let types = walk_file_types(capture_config);
            for path in [
                "src/component.tsx.bak",
                "src/component.tsxmap",
                "src/component.TS",
                "src/component.gqlx",
                "src/component.htm",
                "src/component",
                "assets/component.png",
            ] {
                assert!(
                    !walk_admits_file(types, Path::new(path)),
                    "expected non-source rejection for {path} with capture_config={capture_config}"
                );
            }
        }
    }

    #[test]
    fn walk_types_keep_config_candidate_selection_separate() {
        let tsconfig = Path::new("packages/app/tsconfig.json");
        assert!(walk_admits_file(walk_file_types(true), tsconfig));
        assert!(!walk_admits_file(walk_file_types(false), tsconfig));
    }

    #[cfg(unix)]
    #[test]
    fn discover_sources_reports_whether_any_source_file_is_a_symlink() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("mkdir");
        std::fs::write(src.join("real.ts"), "export const a = 1;").expect("write");

        let config = fallow_config::FallowConfig::default().resolve(
            root,
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let plain = crate::discover::discover_files_config_candidates_and_diagnostics(
            &config,
            &[],
            &crate::discover::BinScripts::default(),
        );
        assert!(!plain.symlinks.has_symlinks());

        std::os::unix::fs::symlink(src.join("real.ts"), src.join("alias.ts")).expect("symlink");
        let with_link = crate::discover::discover_files_config_candidates_and_diagnostics(
            &config,
            &[],
            &crate::discover::BinScripts::default(),
        );
        assert!(with_link.symlinks.has_symlinks());
        assert_eq!(
            with_link.symlinks,
            fallow_types::discover::DiscoveredSymlinks::Known(vec![(
                src.join("alias.ts"),
                src.join("real.ts"),
            )])
        );
    }
}
