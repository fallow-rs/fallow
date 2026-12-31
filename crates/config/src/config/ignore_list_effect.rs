//! Which entries of `ignoreExports`, `duplication.ignore`, `health.ignore`,
//! `overrides[].files`, `entry`, `supportEntry` and `dynamicallyLoaded`
//! matched a file or an export in the latest dead-code pass (issues #5167,
//! #5227 and #8147).

use std::path::Path;

use rustc_hash::FxHashMap;

use crate::PathMatcher;

use super::{EntryEffectRecord, ResolvedConfig};

/// The export name of an `ignoreExports` rule that covers every export of
/// its files. It names no single export, so it can only miss as a file glob.
const ALL_EXPORTS: &str = "*";

/// One answer per entry of each list. The dead-code pass writes them from
/// the module graph, and the dead-code envelope reads them.
#[derive(Debug, Clone, Default)]
pub struct IgnoreListEffect {
    /// One flag per `ignoreExports` rule: its `file` glob matched a file.
    pub ignore_export_files: EntryEffectRecord,
    /// One flag per name of [`ResolvedConfig::ignore_export_names`]: a file
    /// of its rule declares the name.
    pub ignore_export_names: EntryEffectRecord,
    /// One flag per `duplication.ignore` glob: it matched a file.
    pub duplication_ignore: EntryEffectRecord,
    /// One flag per `health.ignore` glob: it matched a file.
    pub health_ignore: EntryEffectRecord,
    /// One flag per glob of [`ResolvedConfig::override_globs`]: it matched a
    /// file.
    pub override_files: EntryEffectRecord,
    /// One flag per `entry` pattern: it matched a file.
    pub entry_files: EntryEffectRecord,
    /// One flag per `supportEntry` pattern: it matched a file.
    pub support_entry_files: EntryEffectRecord,
    /// One flag per `dynamicallyLoaded` pattern: it matched a file.
    pub dynamically_loaded_files: EntryEffectRecord,
}

/// One glob of an `overrides[].files` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverrideGlob<'a> {
    /// The index of the override in `overrides`.
    pub entry: usize,
    /// The glob, as written in the config.
    pub pattern: &'a str,
}

/// An export name of an `ignoreExports` rule, with the `file` glob of the
/// rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IgnoreExportName<'a> {
    /// The index of the rule in `ignoreExports`.
    pub rule: usize,
    /// The `file` glob of the rule, as written in the config.
    pub file: &'a str,
    /// The export name, as written in the config.
    pub export: &'a str,
}

impl ResolvedConfig {
    /// The export names of every `ignoreExports` rule in config order,
    /// without `*`. [`IgnoreListEffect::ignore_export_names`] has one flag
    /// per entry of this list.
    #[must_use]
    pub fn ignore_export_names(&self) -> Vec<IgnoreExportName<'_>> {
        self.ignore_export_rules
            .iter()
            .enumerate()
            .flat_map(|(rule, entry)| {
                entry
                    .exports
                    .iter()
                    .filter(|export| export.as_str() != ALL_EXPORTS)
                    .map(move |export| IgnoreExportName {
                        rule,
                        file: entry.file.as_str(),
                        export: export.as_str(),
                    })
            })
            .collect()
    }

    /// The `files` globs of every `overrides` entry, in config order.
    /// [`IgnoreListEffect::override_files`] has one flag per entry of this
    /// list.
    #[must_use]
    pub fn override_globs(&self) -> Vec<OverrideGlob<'_>> {
        self.overrides
            .iter()
            .enumerate()
            .flat_map(|(entry, resolved)| {
                resolved.files.iter().map(move |pattern| OverrideGlob {
                    entry,
                    pattern: pattern.as_str(),
                })
            })
            .collect()
    }
}

/// Directory names that the project walk does not enter. No analysis reads
/// files there, so a glob that matches only such files has no effect.
const SKIPPED_DIRECTORIES: [&str; 2] = ["node_modules", ".git"];

/// The characters with a meaning in a glob. A glob without them matches only
/// the path that it spells.
const GLOB_SYNTAX: [char; 7] = ['*', '?', '[', ']', '{', '}', '\\'];

impl ResolvedConfig {
    /// One flag list per glob list of `lists`, with one flag per glob: `true`
    /// when the glob matches the root-relative path of one of `paths`, or of
    /// another project file.
    ///
    /// The duplication and health pipelines apply their `ignore` globs to more
    /// files than the analysis input, for example Markdown and template
    /// files, so `paths` alone does not prove that a glob matches nothing. A
    /// project walk with the ignore files of source discovery checks the globs
    /// that matched none of `paths`, and it ends once every glob has an
    /// effect. A config without stale globs does not start the walk, and
    /// neither does a stale glob that is a plain path to a missing file.
    #[must_use]
    pub fn path_glob_effect<'p>(
        &self,
        lists: &[&[String]],
        paths: impl IntoIterator<Item = &'p Path>,
    ) -> Vec<Vec<bool>> {
        let mut hits: Vec<Vec<bool>> = lists.iter().map(|list| vec![false; list.len()]).collect();
        let unique = compile_unique(lists, &mut hits);
        let mut remaining: Vec<usize> = (0..unique.len()).collect();
        if remaining.is_empty() {
            return hits;
        }
        for path in paths {
            let rel = path.strip_prefix(&self.root).unwrap_or(path);
            let lossy = rel.to_string_lossy();
            let normalized = crate::normalize_match_path(Path::new(lossy.as_ref()));
            mark_remaining(&unique, &normalized, &mut remaining, &mut hits);
            if remaining.is_empty() {
                return hits;
            }
        }
        // The walk can only match a plain path that exists. A path that does
        // exist still needs the walk, which obeys the ignore files and
        // compares the letter case.
        remaining.retain(|&index| {
            let glob = unique[index].matcher.glob().glob();
            glob.contains(GLOB_SYNTAX) || self.root.join(glob).symlink_metadata().is_ok()
        });
        if !remaining.is_empty() {
            self.mark_project_files(&unique, &mut remaining, &mut hits);
        }
        hits
    }

    fn mark_project_files(
        &self,
        unique: &[UniqueGlob],
        remaining: &mut Vec<usize>,
        hits: &mut [Vec<bool>],
    ) {
        let builder = crate::source_walk_builder(&self.root, |entry| {
            entry
                .file_name()
                .to_str()
                .is_none_or(|name| !SKIPPED_DIRECTORIES.contains(&name))
        });
        for entry in builder.build().flatten() {
            if entry.file_type().is_none_or(|kind| kind.is_dir()) {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(&self.root)
                .unwrap_or_else(|_| entry.path());
            let lossy = rel.to_string_lossy();
            let normalized = crate::normalize_match_path(Path::new(lossy.as_ref()));
            mark_remaining(unique, &normalized, remaining, hits);
            if remaining.is_empty() {
                return;
            }
        }
    }
}

struct UniqueGlob {
    matcher: PathMatcher,
    targets: Vec<(usize, usize)>,
}

fn mark_remaining(
    unique: &[UniqueGlob],
    normalized_relative: &[u8],
    remaining: &mut Vec<usize>,
    hits: &mut [Vec<bool>],
) {
    remaining.retain(|&index| {
        if unique[index]
            .matcher
            .is_match_normalized(normalized_relative)
        {
            for &(list_index, glob_index) in &unique[index].targets {
                hits[list_index][glob_index] = true;
            }
            false
        } else {
            true
        }
    });
}

/// Compile each unique glob across `lists` once.
///
/// Config validation rejects a glob that does not compile; any pattern that
/// fails to compile here starts as matched in `hits` so the check reports
/// nothing for it.
fn compile_unique(lists: &[&[String]], hits: &mut [Vec<bool>]) -> Vec<UniqueGlob> {
    let mut seen: FxHashMap<&str, Option<usize>> = FxHashMap::default();
    let mut unique: Vec<UniqueGlob> = Vec::new();
    for (list_index, list) in lists.iter().enumerate() {
        for (glob_index, pattern) in list.iter().enumerate() {
            match seen.get(pattern.as_str()).copied() {
                Some(Some(unique_index)) => {
                    unique[unique_index].targets.push((list_index, glob_index));
                }
                Some(None) => {
                    hits[list_index][glob_index] = true;
                }
                None => {
                    let compiled = crate::compile_path_glob(pattern)
                        .ok()
                        .and_then(|glob| crate::try_compile_matcher(&glob).ok());
                    if let Some(matcher) = compiled {
                        let unique_index = unique.len();
                        unique.push(UniqueGlob {
                            matcher,
                            targets: vec![(list_index, glob_index)],
                        });
                        seen.insert(pattern.as_str(), Some(unique_index));
                    } else {
                        hits[list_index][glob_index] = true;
                        seen.insert(pattern.as_str(), None);
                    }
                }
            }
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use crate::{FallowConfig, OutputFormat};

    #[test]
    fn path_glob_effect_deduplicates_patterns_and_walks_only_unmatched() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("docs")).expect("create docs");
        fs::write(dir.path().join("docs/guide.md"), "# Guide\n").expect("write md");
        fs::create_dir_all(dir.path().join("node_modules/pkg")).expect("create node_modules");
        fs::write(dir.path().join("node_modules/pkg/ignored.md"), "").expect("write ignored");

        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let module_path: PathBuf = dir.path().join("src/index.ts");
        let list_a = vec![
            "src/**/*.ts".to_owned(),
            "docs/**/*.md".to_owned(),
            "**/__mocks__/**".to_owned(),
            "[invalid".to_owned(),
        ];
        let list_b = vec![
            "src/**/*.ts".to_owned(),
            "docs/**/*.md".to_owned(),
            "node_modules/**".to_owned(),
            "[invalid".to_owned(),
        ];

        let hits = config.path_glob_effect(&[&list_a, &list_b], [module_path.as_path()]);
        assert_eq!(
            hits,
            vec![vec![true, true, false, true], vec![true, true, false, true]]
        );
    }

    #[test]
    fn path_glob_effect_returns_empty_lists_without_scanning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let empty: Vec<String> = Vec::new();
        let panic_iter = std::iter::from_fn::<&std::path::Path, _>(|| {
            panic!("paths iterator must not be polled when no globs remain");
        });
        let hits = config.path_glob_effect(&[&empty, &empty], panic_iter);
        assert_eq!(hits, vec![Vec::<bool>::new(), Vec::<bool>::new()]);
    }

    #[cfg(unix)]
    #[test]
    fn path_glob_effect_matches_lossy_utf8_like_rule_consumers() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let non_utf8 = dir.path().join(OsStr::from_bytes(b"src/\xff.ts"));
        let list = vec!["src/???.ts".to_owned()];
        let hits = config.path_glob_effect(&[&list], [non_utf8.as_path()]);
        assert_eq!(hits, vec![vec![true]]);
    }
}
