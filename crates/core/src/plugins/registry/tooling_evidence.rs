//! Evidence that a project uses the tool behind an active plugin.
//!
//! A declared package activates a plugin, so an active plugin alone does not
//! show that the project runs the tool. The unused devDependency check credits
//! a plugin's tooling dependencies only when the plugin found a config file of
//! its own, its config in package.json, or a script, CI or git hook reference
//! to the tool. This module records the config side of that evidence; the
//! reference side is the script-used package set, which script, CI and hook
//! analysis fill after the plugin run.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use dashmap::DashMap;
use fallow_config::ExternalPluginDef;
use rayon::prelude::*;
use rustc_hash::{FxBuildHasher, FxHashSet};

type DirExistsCache = DashMap<PathBuf, bool, FxBuildHasher>;

use super::helpers::{
    ConfigCandidateIndex, expand_brace_pattern, is_external_plugin_active, pattern_needs_filesystem,
};
use super::{AggregatedPluginResult, PluginToolingDependencies};
use crate::plugins::Plugin;

/// The inputs of one plugin run that the evidence checks read.
pub(super) struct ToolingEvidenceInput<'a> {
    /// The active built-in plugins.
    pub active: &'a [&'a dyn Plugin],
    /// Every external plugin definition; the active ones are recorded.
    pub external_plugins: &'a [ExternalPluginDef],
    /// The dependency names that activated the plugins.
    pub all_deps: &'a [String],
    /// The package root of the run first, then any other directory whose
    /// config files apply to it (the project root for a workspace run).
    pub roots: &'a [&'a Path],
    /// More directories to probe for a root-anchored config file when `roots`
    /// hold none. The root run passes the plugin config search roots, so a
    /// config file in a workspace package credits a tool that only the root
    /// manifest declares.
    pub extra_roots: &'a [&'a Path],
    /// The in-memory file index of the discovery walk. It is `None` in
    /// production mode, which passes no `extra_roots`.
    pub candidate_index: Option<&'a ConfigCandidateIndex>,
    /// The files the discovery walk collected.
    pub discovered_files: &'a [PathBuf],
}

/// Record the tooling dependencies of every active plugin, built-in and
/// external, together with whether the plugin found its own config.
pub(super) fn record_plugin_tooling(
    input: &ToolingEvidenceInput<'_>,
    result: &mut AggregatedPluginResult,
) {
    result.plugin_tooling.extend(collect_plugin_tooling(input));
}

/// Collect the tooling dependencies of every active plugin in deterministic
/// plugin-index order.
///
/// The root run probes `extra_roots` across many directories, so it evaluates
/// plugins in parallel while `filter_map().collect()` preserves input order.
pub(super) fn collect_plugin_tooling(
    input: &ToolingEvidenceInput<'_>,
) -> Vec<PluginToolingDependencies> {
    let Some(&package_root) = input.roots.first() else {
        return Vec::new();
    };
    let manifest = read_manifest(package_root);
    let dir_exists = DirExistsCache::with_hasher(FxBuildHasher);
    let parallel = !input.extra_roots.is_empty();
    let trace = parallel.then(crate::trace_context::TraceContext::current);

    let mut entries: Vec<PluginToolingDependencies> = if let Some(ref trace) = trace
        && input.active.len() > 1
    {
        input
            .active
            .par_iter()
            .filter_map(|plugin| {
                trace.run(|| {
                    builtin_tooling_entry(
                        *plugin,
                        manifest.as_ref(),
                        package_root,
                        input,
                        &dir_exists,
                    )
                })
            })
            .collect()
    } else {
        input
            .active
            .iter()
            .filter_map(|plugin| {
                builtin_tooling_entry(*plugin, manifest.as_ref(), package_root, input, &dir_exists)
            })
            .collect()
    };

    let external_entries: Vec<PluginToolingDependencies> = if let Some(ref trace) = trace
        && input.external_plugins.len() > 1
    {
        input
            .external_plugins
            .par_iter()
            .filter_map(|ext| {
                trace.run(|| {
                    external_tooling_entry(ext, manifest.as_ref(), package_root, input, &dir_exists)
                })
            })
            .collect()
    } else {
        input
            .external_plugins
            .iter()
            .filter_map(|ext| {
                external_tooling_entry(ext, manifest.as_ref(), package_root, input, &dir_exists)
            })
            .collect()
    };
    entries.extend(external_entries);
    entries
}

fn builtin_tooling_entry(
    plugin: &dyn Plugin,
    manifest: Option<&serde_json::Value>,
    package_root: &Path,
    input: &ToolingEvidenceInput<'_>,
    dir_exists: &DirExistsCache,
) -> Option<PluginToolingDependencies> {
    let dependencies = plugin.tooling_dependencies();
    if dependencies.is_empty() {
        return None;
    }
    let mut config_keys = vec![plugin.name()];
    if let Some(key) = plugin.package_json_config_key() {
        config_keys.push(key);
    }
    let own_config = manifest_config(manifest, package_root, &config_keys).or_else(|| {
        find_own_file(
            plugin
                .config_patterns()
                .iter()
                .chain(plugin.always_used())
                .copied(),
            input,
            dir_exists,
        )
    });
    Some(PluginToolingDependencies {
        plugin: plugin.name().to_string(),
        dependencies: dependencies.iter().map(|dep| (*dep).to_string()).collect(),
        references: reference_packages(
            dependencies.iter().copied(),
            plugin.enablers().iter().copied(),
        ),
        own_config,
    })
}

fn external_tooling_entry(
    ext: &ExternalPluginDef,
    manifest: Option<&serde_json::Value>,
    package_root: &Path,
    input: &ToolingEvidenceInput<'_>,
    dir_exists: &DirExistsCache,
) -> Option<PluginToolingDependencies> {
    if ext.tooling_dependencies.is_empty()
        || !is_external_plugin_active(ext, input.all_deps, package_root, input.discovered_files)
    {
        return None;
    }
    let own_config = manifest_config(manifest, package_root, &[ext.name.as_str()]).or_else(|| {
        find_own_file(
            ext.config_patterns
                .iter()
                .chain(&ext.always_used)
                .map(String::as_str),
            input,
            dir_exists,
        )
    });
    Some(PluginToolingDependencies {
        plugin: ext.name.clone(),
        dependencies: ext.tooling_dependencies.clone(),
        references: reference_packages(
            ext.tooling_dependencies.iter().map(String::as_str),
            ext.enablers.iter().map(String::as_str),
        ),
        own_config,
    })
}

/// The tooling dependencies plus the exact enablers. A prefix enabler such as
/// `@scope/` names no package a command can invoke.
fn reference_packages<'a>(
    dependencies: impl Iterator<Item = &'a str>,
    enablers: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut references: Vec<String> = Vec::new();
    for name in dependencies.chain(enablers.filter(|enabler| !enabler.ends_with('/'))) {
        if !references.iter().any(|existing| existing == name) {
            references.push(name.to_string());
        }
    }
    references
}

fn read_manifest(root: &Path) -> Option<serde_json::Value> {
    let content =
        crate::discover::project_read::read_project_file(root, &root.join("package.json"))?;
    serde_json::from_str(&content).ok()
}

/// The package.json path when it holds the tool's config under a top-level
/// key named after it, or under `config.<key>`.
fn manifest_config(
    manifest: Option<&serde_json::Value>,
    package_root: &Path,
    keys: &[&str],
) -> Option<PathBuf> {
    let manifest = manifest?;
    keys.iter()
        .any(|key| {
            manifest.get(*key).is_some()
                || manifest
                    .get("config")
                    .and_then(|config| config.get(*key))
                    .is_some()
        })
        .then(|| package_root.join("package.json"))
}

fn has_glob_syntax(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

/// The first existing file under one of `roots` that one of the root-anchored
/// `patterns` names.
pub fn find_config_file<'a>(
    patterns: impl Iterator<Item = &'a str>,
    roots: &[&Path],
) -> Option<PathBuf> {
    find_file_in_roots(patterns, roots, &[])
}

/// The plugin's own config file: first under `roots`, then under the
/// `extra_roots` that `roots` do not already cover.
fn find_own_file<'a>(
    patterns: impl Iterator<Item = &'a str>,
    input: &ToolingEvidenceInput<'_>,
    dir_exists: &DirExistsCache,
) -> Option<PathBuf> {
    let patterns: Vec<&str> = patterns.collect();
    find_file_in_roots(
        patterns.iter().copied(),
        input.roots,
        input.discovered_files,
    )
    .or_else(|| find_file_in_extra_roots(&patterns, input, dir_exists))
}

/// The first file under one of the `extra_roots` that one of the root-anchored
/// `patterns` names.
///
/// A monorepo can have thousands of extra roots, so a pattern resolves against
/// the in-memory candidate index of the discovery walk when the run has one.
/// The filesystem probe stays for a run without an index and for a pattern
/// under a directory that the walk does not enter. Each pattern is compiled
/// once, not once per root.
fn find_file_in_extra_roots(
    patterns: &[&str],
    input: &ToolingEvidenceInput<'_>,
    dir_exists: &DirExistsCache,
) -> Option<PathBuf> {
    let probes: Vec<ExtraRootProbe> = patterns
        .iter()
        .filter(|pattern| !pattern.starts_with('!') && !pattern.starts_with("**"))
        .flat_map(|pattern| expand_brace_pattern(pattern))
        .filter_map(|pattern| ExtraRootProbe::new(pattern, input.candidate_index.is_some()))
        .collect();
    if probes.is_empty() {
        return None;
    }
    let probe_root = |root: &&Path| {
        let root_names = input
            .candidate_index
            .and_then(|index| index.names_in_dir(root));
        probes
            .iter()
            .find_map(|probe| probe.find(root, root_names, input.candidate_index, dir_exists))
    };
    if input.extra_roots.len() >= 16 {
        input
            .extra_roots
            .par_iter()
            .filter(|root| !input.roots.contains(root))
            .find_map_first(probe_root)
    } else {
        input
            .extra_roots
            .iter()
            .filter(|root| !input.roots.contains(root))
            .find_map(probe_root)
    }
}

/// The leading literal directory components of `pattern` before either the
/// basename or the first glob component (such as `.storybook` for
/// `.storybook/main.ts` or `.hooks` for `.hooks/**/*`). `None` when `pattern`
/// has no leading literal directory component.
fn literal_dir_prefix(pattern: &str) -> Option<PathBuf> {
    if fallow_config::glob_validation::escapes_project_root(pattern) {
        return None;
    }
    let (parent, _) = pattern.rsplit_once('/')?;
    let literal: Vec<&str> = parent
        .split('/')
        .take_while(|component| !has_glob_syntax(component))
        .collect();
    (!literal.is_empty()).then(|| literal.iter().collect())
}

/// One expanded pattern, prepared for the probe of many extra roots.
enum ExtraRootProbe {
    /// A literal file name, read from the candidate index. `dir` is the
    /// literal directory below the root, if the pattern has one.
    IndexedName {
        dir: Option<PathBuf>,
        name: OsString,
    },
    /// A file-name glob, read from the candidate index.
    IndexedGlob {
        dir: Option<PathBuf>,
        matcher: fallow_config::PathMatcher,
    },
    /// A pattern that only the filesystem can answer. `dir` is the leading
    /// literal directory prefix of the pattern. One cached `is_dir` check on
    /// it skips a root before probing files or expanding globs.
    Filesystem {
        pattern: String,
        dir: Option<PathBuf>,
    },
}

impl ExtraRootProbe {
    /// `None` when the index cannot answer the pattern and the filesystem probe
    /// does not apply: a glob in a directory component, which the index
    /// fast path of plugin config discovery does not match either.
    fn new(pattern: String, has_index: bool) -> Option<Self> {
        if !has_index || pattern_needs_filesystem(&pattern) {
            let dir = literal_dir_prefix(&pattern);
            return Some(Self::Filesystem { pattern, dir });
        }
        let (dir, name) = match pattern.rsplit_once('/') {
            Some((dir, name)) => (Some(dir), name),
            None => (None, pattern.as_str()),
        };
        if dir.is_some_and(has_glob_syntax) {
            return None;
        }
        let dir = dir.map(PathBuf::from);
        if !has_glob_syntax(name) {
            return Some(Self::IndexedName {
                dir,
                name: OsString::from(name),
            });
        }
        let matcher = fallow_config::try_compile_matcher(&globset::Glob::new(name).ok()?).ok()?;
        Some(Self::IndexedGlob { dir, matcher })
    }

    fn find(
        &self,
        root: &Path,
        root_names: Option<&FxHashSet<OsString>>,
        index: Option<&ConfigCandidateIndex>,
        dir_exists: &DirExistsCache,
    ) -> Option<PathBuf> {
        match (self, index) {
            (Self::IndexedName { dir: None, name }, _) => {
                root_names?.contains(name).then(|| root.join(name))
            }
            (
                Self::IndexedName {
                    dir: Some(dir),
                    name,
                },
                Some(index),
            ) => {
                let path = root.join(dir).join(name);
                index.contains_file(&path).then_some(path)
            }
            (Self::IndexedGlob { dir: None, matcher }, _) => root_names?
                .iter()
                .filter(|name| matcher.is_match(Path::new(name)))
                .min()
                .map(|name| root.join(name)),
            (
                Self::IndexedGlob {
                    dir: Some(dir),
                    matcher,
                },
                Some(index),
            ) => index
                .glob_matches_in_dir(&root.join(dir), matcher)
                .into_iter()
                .min(),
            (Self::Filesystem { pattern, dir }, _) => {
                if let Some(dir) = dir {
                    let target_dir = root.join(dir);
                    let exists = if let Some(cached) = dir_exists.get(&target_dir) {
                        *cached
                    } else {
                        let is_dir =
                            crate::discover::project_read::is_probed_dir_if_cached(&target_dir);
                        dir_exists.insert(target_dir, is_dir);
                        is_dir
                    };
                    if !exists {
                        return None;
                    }
                }
                first_expanded_file_match(root, pattern)
            }
            (Self::IndexedName { .. } | Self::IndexedGlob { .. }, None) => None,
        }
    }
}

/// The first existing file under one of `roots` that one of `patterns` names.
///
/// A root-anchored pattern is probed on the filesystem and stops at the first
/// hit, so a hidden config file or a hook directory the discovery walk does
/// not collect still counts. A pattern that starts with `**` would walk the
/// whole tree, `node_modules` included, so it is matched against the
/// discovered files only.
fn find_file_in_roots<'a>(
    patterns: impl Iterator<Item = &'a str>,
    roots: &[&Path],
    discovered_files: &[PathBuf],
) -> Option<PathBuf> {
    let mut deep: Vec<&str> = Vec::new();
    for pattern in patterns {
        if pattern.starts_with('!') {
            continue;
        }
        if pattern.starts_with("**") {
            deep.push(pattern);
            continue;
        }
        if let Some(found) = roots
            .iter()
            .find_map(|root| first_file_match(root, pattern))
        {
            return Some(found);
        }
    }
    if deep.is_empty() {
        return None;
    }
    with_deep_glob_set(&deep, |deep| {
        discovered_files
            .iter()
            .find(|file| {
                roots.iter().any(|root| {
                    file.strip_prefix(root)
                        .is_ok_and(|relative| deep.is_match(relative))
                })
            })
            .cloned()
    })
    .flatten()
}

/// Run `find` with the glob set of the `**` patterns `deep`. The patterns of
/// a plugin are the same for each workspace package, so each thread compiles
/// one list once. A pattern that does not compile is left out, and `None`
/// means that the set does not build.
fn with_deep_glob_set<T>(deep: &[&str], find: impl FnOnce(&globset::GlobSet) -> T) -> Option<T> {
    // The length prefix keeps two different lists from giving one key.
    let mut key = String::new();
    for pattern in deep {
        key.push_str(&pattern.len().to_string());
        key.push(':');
        key.push_str(pattern);
    }
    DEEP_GLOB_SETS
        .try_with(|sets| {
            let mut sets = sets.borrow_mut();
            let set = sets.entry(key).or_insert_with(|| {
                let mut builder = globset::GlobSetBuilder::new();
                for pattern in deep {
                    if let Ok(glob) = fallow_config::compile_path_glob(pattern) {
                        builder.add(glob);
                    }
                }
                builder.build().ok()
            });
            set.as_ref().map(find)
        })
        .ok()
        .flatten()
}

std::thread_local! {
    /// The glob set of each list of `**` patterns that this thread compiled.
    static DEEP_GLOB_SETS: std::cell::RefCell<rustc_hash::FxHashMap<String, Option<globset::GlobSet>>> =
        std::cell::RefCell::default();
}

fn is_file_inside(root: &Path, path: &Path) -> bool {
    crate::discover::project_read::is_project_file(root, path)
}

fn first_file_match(root: &Path, pattern: &str) -> Option<PathBuf> {
    if listing_rules_out(root, pattern) {
        return None;
    }
    probe_expansions(root, pattern)
}

/// Probe each `{a,b}` expansion of `pattern` under `root`.
fn probe_expansions(root: &Path, pattern: &str) -> Option<PathBuf> {
    expand_brace_pattern(pattern)
        .into_iter()
        .find_map(|expanded| first_expanded_file_match(root, &expanded))
}

/// The widest listing that [`listing_rules_out`] scans. The scan compares each
/// entry, so in a wider directory the probes cost less.
const MAX_SCANNED_ENTRIES: usize = 512;

/// Whether the cached listing of `root` shows that no expansion of `pattern`
/// matches a file. Each expansion starts with the literal text before the
/// first wildcard, brace or separator, so a match needs an entry with that
/// prefix. One comparison replaces the probe of each expansion.
///
/// The prefix compares without ASCII case, and a name that is not ASCII gives
/// no answer, as in [`crate::discover::project_read::is_listed_absent`].
///
/// The answer comes from the listing of the current epoch. A file or folder
/// that appears during a run counts from the next run.
fn listing_rules_out(root: &Path, pattern: &str) -> bool {
    let end = pattern
        .find(['{', '*', '?', '[', '/', '\\'])
        .unwrap_or(pattern.len());
    let prefix = &pattern.as_bytes()[..end];
    // `.` and `..` name a directory that no listing holds.
    if !prefix.is_ascii() || prefix.iter().all(|byte| *byte == b'.') {
        return false;
    }
    crate::discover::project_read::with_listed_dir_entries(root, |entries| {
        entries.len() <= MAX_SCANNED_ENTRIES
            && entries.iter().all(|entry| {
                entry.name.is_ascii()
                    && !entry
                        .name
                        .as_bytes()
                        .get(..prefix.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            })
    })
    .unwrap_or(false)
}

fn first_expanded_file_match(root: &Path, expanded: &str) -> Option<PathBuf> {
    // A pattern that can lead above the root never matches.
    if fallow_config::glob_validation::escapes_project_root(expanded) {
        return None;
    }
    if !has_glob_syntax(expanded) {
        let path = root.join(expanded);
        return is_file_inside(root, &path).then_some(path);
    }
    // A match through a link that leaves the read scope is skipped.
    crate::discover::project_read::expand_traced_disk_glob(root, expanded)?
        .into_iter()
        .find(|path| is_file_inside(root, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A glob match through a directory link that leaves the root is not a
    /// match, and the result does not depend on the files in the target
    /// directory.
    #[test]
    #[cfg(unix)]
    fn a_glob_match_through_a_link_out_of_the_root_is_skipped() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("found.json"), "{}").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("config")).expect("link");

        assert_eq!(first_file_match(&root, "config/*.json"), None);
        assert_eq!(first_file_match(&root, "config/found.json"), None);
    }

    /// A package root inside a Git work tree may link a shared config of the
    /// work tree.
    #[test]
    #[cfg(unix)]
    fn a_link_to_a_shared_config_of_the_work_tree_is_a_match() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dir.path().join("repo");
        let root = top.join("packages/app");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir(top.join(".git")).expect("mkdir");
        std::fs::write(top.join("jest.base.js"), "").expect("write");
        std::os::unix::fs::symlink("../../jest.base.js", root.join("jest.config.js"))
            .expect("link");

        assert_eq!(
            first_file_match(&root, "jest.config.js"),
            Some(root.join("jest.config.js"))
        );
        assert_eq!(
            first_file_match(&root, "jest.config.*"),
            Some(root.join("jest.config.js"))
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_brace_expansion_never_probes_outside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(dir.path().join("outside.txt"), "").unwrap();
        // Write every file before the first probe: a listing scope that a
        // parallel test opens can cache the directory listing of `root`.
        std::fs::write(root.join("inside.txt"), "").unwrap();
        let absolute = dir.path().join("outside.txt");
        assert_eq!(first_file_match(&root, "{..,x}/outside.txt"), None);
        assert_eq!(
            first_file_match(&root, &format!("{{{},x}}", absolute.display())),
            None
        );
        assert_eq!(first_file_match(&root, "{..,x}/outside.*"), None);
        assert_eq!(
            first_file_match(&root, "{inside,x}.txt"),
            Some(root.join("inside.txt"))
        );
    }

    /// Compare the listing check with the probe of each expansion, with and
    /// without an open listing scope. A wrong answer turns a plugin off
    /// without a message.
    fn assert_listing_agrees(root: &Path, patterns: &[&str]) {
        let probed: Vec<_> = patterns
            .iter()
            .map(|pattern| probe_expansions(root, pattern))
            .collect();
        for (pattern, expected) in patterns.iter().zip(&probed) {
            assert_eq!(&first_file_match(root, pattern), expected, "{pattern}");
        }
        let _scope = crate::discover::project_read::ListingScope::open();
        for (pattern, expected) in patterns.iter().zip(&probed) {
            assert_eq!(&first_file_match(root, pattern), expected, "{pattern}");
        }
    }

    const PROBE_PATTERNS: &[&str] = &[
        "postcss.config.{ts,js}",
        ".postcssrc",
        ".postcssrc.{json,yaml}",
        "./tool.config.mts",
        "{other,tool}.config.mts",
        "*.config.mts",
        "too?.config.mts",
        "to[o]l.config.mts",
        "config/{tool,x}.json",
        "config\\tool.json",
        "conf*/tool.json",
        ".hidden/tool.json",
        "dist/tool.json",
        "linked.config.{ts,js}",
        "broken.config.js",
        "absent.config.{ts,js}",
    ];

    fn write_probe_project(root: &Path) {
        for dir in ["config", ".hidden", "dist"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("tool.json"), "").unwrap();
        }
        for file in ["PostCSS.config.js", ".postcssrc", "tool.config.mts"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "dist\n").unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn the_listing_check_agrees_with_the_probes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        write_probe_project(&root);
        #[cfg(unix)]
        for (target, link) in [
            ("tool.config.mts", "linked.config.ts"),
            ("gone.js", "broken.config.js"),
        ] {
            std::os::unix::fs::symlink(target, root.join(link)).unwrap();
        }
        assert_listing_agrees(&root, PROBE_PATTERNS);
        // No entry of `config` starts with a dot.
        assert_listing_agrees(&root.join("config"), &["./tool.json"]);

        let _scope = crate::discover::project_read::ListingScope::open();
        let found = |pattern: &str| first_file_match(&root, pattern).is_some();
        assert!(found("too?.config.mts") && found("to[o]l.config.mts"));
        assert!(first_file_match(&root.join("config"), "./tool.json").is_some());
        assert!(found(".postcssrc") && found(".hidden/tool.json") && found("dist/tool.json"));
        assert_eq!(found("linked.config.{ts,js}"), cfg!(unix));
        // The file system decides whether `PostCSS.config.js` has this name.
        assert!(!listing_rules_out(&root, "postcss.config.{ts,js}"));
        assert!(listing_rules_out(&root, "absent.config.{ts,js}"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_listing_that_cannot_answer_leaves_the_probes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        write_probe_project(&root);
        std::fs::write(root.join("\u{e9}t\u{e9}.ts"), "").unwrap();
        assert_listing_agrees(&root, PROBE_PATTERNS);
        {
            let _scope = crate::discover::project_read::ListingScope::open();
            assert!(!listing_rules_out(&root, "absent.config.{ts,js}"));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let closed = root.join("config");
            let set_mode = |mode| {
                std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(mode)).unwrap();
            };
            // The owner can open a file by name, but cannot list the directory.
            set_mode(0o300);
            let unreadable = std::fs::read_dir(&closed).is_err();
            let result = std::panic::catch_unwind(|| {
                assert_listing_agrees(&closed, &["tool.json", "absent.json"]);
                let _scope = crate::discover::project_read::ListingScope::open();
                assert!(first_file_match(&closed, "tool.json").is_some());
                assert!(!unreadable || !listing_rules_out(&closed, "absent.json"));
            });
            set_mode(0o700);
            result.unwrap();
        }
    }

    #[test]
    fn manifest_config_key_counts_top_level_and_config_section() {
        let manifest = serde_json::json!({
            "simple-git-hooks": { "pre-commit": "npx tool" },
            "config": { "commitizen": { "path": "./adapter" } }
        });
        let root = Path::new("/project");
        let package_json = Some(root.join("package.json"));
        assert_eq!(
            manifest_config(Some(&manifest), root, &["simple-git-hooks"]),
            package_json
        );
        assert_eq!(
            manifest_config(Some(&manifest), root, &["commitizen"]),
            package_json
        );
        assert_eq!(manifest_config(Some(&manifest), root, &["karma"]), None);
        assert_eq!(manifest_config(None, root, &["karma"]), None);
    }

    #[test]
    fn reference_packages_skip_prefix_enablers_and_duplicates() {
        let references = reference_packages(
            ["tool", "tool-cli"].into_iter(),
            ["tool", "@tool/"].into_iter(),
        );
        assert_eq!(references, vec!["tool".to_string(), "tool-cli".to_string()]);
    }

    #[test]
    fn own_file_found_on_disk_for_hidden_and_nested_patterns() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join(".hooks/inner")).expect("mkdir");
        std::fs::write(root.join(".hooks/inner/pre-commit"), "run\n").expect("write");
        std::fs::write(root.join(".toolrc.json"), "{}").expect("write");

        assert_eq!(
            find_file_in_roots([".toolrc.{yaml,json}"].into_iter(), &[root], &[]),
            Some(root.join(".toolrc.json"))
        );
        assert_eq!(
            find_file_in_roots([".hooks/**/*"].into_iter(), &[root], &[]),
            Some(root.join(".hooks/inner/pre-commit"))
        );
        assert_eq!(
            find_file_in_roots(
                ["tool.config.{js,ts}", ".other/**/*"].into_iter(),
                &[root],
                &[]
            ),
            None
        );
    }

    #[test]
    fn deep_patterns_match_discovered_files_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let discovered = vec![root.join("packages/app/tool.config.ts")];
        assert_eq!(
            find_file_in_roots(["**/tool.config.ts"].into_iter(), &[root], &discovered),
            Some(root.join("packages/app/tool.config.ts"))
        );
        assert_eq!(
            find_file_in_roots(["**/other.config.ts"].into_iter(), &[root], &discovered),
            None
        );
    }

    fn extra_roots_input<'a>(
        roots: &'a [&'a Path],
        extra_roots: &'a [&'a Path],
        candidate_index: Option<&'a ConfigCandidateIndex>,
    ) -> ToolingEvidenceInput<'a> {
        ToolingEvidenceInput {
            active: &[],
            external_plugins: &[],
            all_deps: &[],
            roots,
            extra_roots,
            candidate_index,
            discovered_files: &[],
        }
    }

    #[test]
    fn extra_roots_resolve_against_the_index_when_one_exists() {
        let root = Path::new("/project");
        let package = root.join("packages/app");
        let indexed = package.join(".toolrc.json");
        let index = ConfigCandidateIndex::build([indexed.as_path()]);
        let roots = [root];
        let extra_roots = [root, package.as_path()];

        // The index holds the file, so the probe does not read the disk.
        let input = extra_roots_input(&roots, &extra_roots, Some(&index));
        let dir_exists = DirExistsCache::with_hasher(FxBuildHasher);
        assert_eq!(
            find_own_file([".toolrc.{yaml,json}"].into_iter(), &input, &dir_exists),
            Some(indexed)
        );
        assert_eq!(
            find_own_file(["tool.config.js"].into_iter(), &input, &dir_exists),
            None
        );
    }

    #[test]
    fn extra_roots_probe_the_disk_without_an_index() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let package = root.join("packages/app");
        std::fs::create_dir_all(&package).expect("create package");
        std::fs::write(package.join(".toolrc.json"), "{}").expect("write");
        let roots = [root];
        let extra_roots = [root, package.as_path()];

        let input = extra_roots_input(&roots, &extra_roots, None);
        let dir_exists = DirExistsCache::with_hasher(FxBuildHasher);
        assert_eq!(
            find_own_file([".toolrc.{yaml,json}"].into_iter(), &input, &dir_exists),
            Some(package.join(".toolrc.json"))
        );

        // An empty index does not hold the file, so the fast path misses it.
        let empty = ConfigCandidateIndex::build(std::iter::empty::<&Path>());
        let input = extra_roots_input(&roots, &extra_roots, Some(&empty));
        assert_eq!(
            find_own_file([".toolrc.{yaml,json}"].into_iter(), &input, &dir_exists),
            None
        );
    }

    #[test]
    fn extra_roots_probe_the_disk_for_a_directory_the_walk_skips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let package = root.join("packages/app");
        std::fs::create_dir_all(package.join(".hooks/inner")).expect("create hooks");
        std::fs::write(package.join(".hooks/inner/pre-commit"), "").expect("write");
        let roots = [root];
        let extra_roots = [root, package.as_path()];
        let empty = ConfigCandidateIndex::build(std::iter::empty::<&Path>());

        // `.hooks` is a hidden directory that the walk does not enter, so the
        // probe reads the disk even when an index exists.
        let input = extra_roots_input(&roots, &extra_roots, Some(&empty));
        let dir_exists = DirExistsCache::with_hasher(FxBuildHasher);
        assert_eq!(
            find_own_file([".hooks/**/*"].into_iter(), &input, &dir_exists),
            Some(package.join(".hooks/inner/pre-commit"))
        );
        assert_eq!(
            find_own_file([".other/**/*"].into_iter(), &input, &dir_exists),
            None
        );
    }

    #[test]
    fn literal_dir_prefix_keeps_the_components_before_the_first_glob() {
        assert_eq!(
            literal_dir_prefix(".hooks/**/*"),
            Some(PathBuf::from(".hooks"))
        );
        assert_eq!(
            literal_dir_prefix(".config/tool/*.json"),
            Some(PathBuf::from(".config/tool"))
        );
        assert_eq!(
            literal_dir_prefix(".storybook/main.ts"),
            Some(PathBuf::from(".storybook"))
        );
        assert_eq!(literal_dir_prefix("tool.config.*"), None);
        assert_eq!(literal_dir_prefix(".toolrc.json"), None);
    }
}
