//! Plugin-derived entry points: compile each active plugin's entry and support
//! globs once, match them against the discovered files, and sort each hit into
//! the runtime, test or support role.

use std::path::{Path, PathBuf};

use fallow_config::{EntryPointRole, PluginEntryFilter, ResolvedConfig, WorkspaceInfo};
use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
use fallow_types::path_util::is_absolute_path_any_platform;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::walk::SOURCE_EXTENSIONS;
use super::{CategorizedEntryPoints, relative_paths_for};
use crate::plugins::{IndexGlob, PrefixGlobIndex};

impl CategorizedEntryPoints {
    pub(crate) fn extend_runtime<I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = EntryPoint>,
    {
        for entry in entries {
            self.push_runtime(entry);
        }
    }

    pub(crate) fn extend_support<I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = EntryPoint>,
    {
        for entry in entries {
            self.push_support(entry);
        }
    }
}

/// Discover entry points from plugin results (dynamic config parsing).
///
/// Converts plugin-discovered patterns and setup files into concrete entry points
/// by matching them against the discovered file list.
#[must_use]
pub fn discover_plugin_entry_points(
    plugin_result: &crate::plugins::AggregatedPluginResult,
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> Vec<EntryPoint> {
    discover_plugin_entry_point_sets_timed(plugin_result, config, files, workspaces)
        .entries
        .all
}

/// Discover plugin-derived entry points with runtime/test/support roles preserved.
///
/// No workspace is known here, so `workspaces.settings[].ignorePluginEntries`
/// removes nothing.
#[cfg(test)]
#[must_use]
pub fn discover_plugin_entry_point_sets(
    plugin_result: &crate::plugins::AggregatedPluginResult,
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
) -> CategorizedEntryPoints {
    discover_plugin_entry_point_sets_timed(plugin_result, config, files, &[]).entries
}

/// Plugin entry discovery split into the two halves that scale differently:
/// compiling the glob index once, and matching it against every discovered file.
pub struct TimedPluginEntryPoints {
    pub entries: CategorizedEntryPoints,
    /// Compiling plugin patterns into a glob index plus per-glob rules. Scales
    /// with the number of active plugin patterns, not with project size.
    pub build_ms: f64,
    /// Matching the compiled index against every discovered file. Scales with
    /// file count times pattern count.
    pub match_ms: f64,
}

///
/// `workspaces` binds `workspaces.settings[].ignorePluginEntries`: a plugin
/// entry or fixture pattern that an item of the deepest workspace of a file
/// names does not seed that file. Plugin `alwaysUsed` rules and setup files
/// still apply.
pub fn discover_plugin_entry_point_sets_timed(
    plugin_result: &crate::plugins::AggregatedPluginResult,
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> TimedPluginEntryPoints {
    let mut entries = CategorizedEntryPoints::default();

    let build_start = std::time::Instant::now();
    let relative_paths = relative_paths_for(files, &config.root);
    let production_skip = production_skipped_plugins(config);
    let (glob_index, glob_meta) = build_plugin_glob_meta(plugin_result, production_skip.as_ref());
    let build_ms = build_start.elapsed().as_secs_f64() * 1000.0;

    let match_start = std::time::Instant::now();
    if !config.markdown_sources.is_empty() {
        entries.extend_runtime(files.iter().filter_map(|file| {
            let rule = config.markdown_sources.rule(&file.path)?;
            Some(EntryPoint {
                path: file.path.clone(),
                source: EntryPointSource::Plugin {
                    name: rule.plugin.to_owned(),
                },
            })
        }));
    }
    let filter = config
        .workspace_settings
        .plugin_entry_filter(&config.root, workspaces);
    if !glob_index.is_empty() {
        match_plugin_entry_files(
            &mut entries,
            &PluginGlobs {
                index: &glob_index,
                meta: &glob_meta,
                filter: filter.as_ref(),
                unloaded: &plugin_result.unloaded_config_files,
            },
            &relative_paths,
            files,
        );
    }
    if let Some(filter) = &filter {
        filter.warn_unused();
    }
    let match_ms = match_start.elapsed().as_secs_f64() * 1000.0;

    push_plugin_setup_files(&mut entries, &config.root, plugin_result, files);
    if !entries.fixture_seeds.fixture_only.is_empty() {
        let mut fixture_cache = FixtureProjectCache::default();
        entries
            .fixture_seeds
            .fixture_only
            .retain(|path| !fixture_cache.is_in_fixture_project(path, &config.root));
    }

    TimedPluginEntryPoints {
        entries: entries.dedup(),
        build_ms,
        match_ms,
    }
}

/// Names of the user plugins (inline `framework[]` entries and plugin files)
/// whose `entryPoints` have the `support` role, in production mode only.
///
/// Production mode leaves dev-only files out of the analysis. A user support
/// entry is a dev tool by declaration, so a file that only such a rule matches
/// is left out too. Built-in plugin support entries do not change.
///
/// Entry rules carry only the plugin name. A user plugin that has the name of
/// a built-in plugin or of an internal entry source shares its rules, so such
/// a name is kept out of the set.
fn production_skipped_plugins(config: &ResolvedConfig) -> Option<FxHashSet<&str>> {
    if !config.production() {
        return None;
    }
    let mut names: FxHashSet<&str> = config
        .external_plugins
        .iter()
        .filter(|plugin| plugin.has_explicit_support_role())
        .map(|plugin| plugin.name.as_str())
        .collect();
    if names.is_empty() {
        return None;
    }
    for reserved in crate::plugins::registry::builtin_plugin_names()
        .into_iter()
        .chain(INTERNAL_ENTRY_SOURCES.iter().copied())
    {
        names.remove(reserved);
    }
    (!names.is_empty()).then_some(names)
}

/// The plugin that marks its config files as used by their name.
const TAILWIND_PLUGIN: &str = "tailwind";

/// Plugin names that the script analysis gives to its own entry rules.
const INTERNAL_ENTRY_SOURCES: &[&str] = &["scripts", "script-tests"];

/// Compile plugin entry-pattern and support globs into a glob index plus per-glob metadata.
fn build_plugin_glob_meta<'a>(
    plugin_result: &'a crate::plugins::AggregatedPluginResult,
    production_skip: Option<&FxHashSet<&str>>,
) -> (PrefixGlobIndex, Vec<CompiledEntryRule<'a>>) {
    let mut globs: Vec<IndexGlob> = Vec::new();
    let mut glob_meta: Vec<CompiledEntryRule<'a>> = Vec::new();
    let mut excludes = crate::plugins::ExcludeCache::default();
    // A monorepo gives thousands of rules, so their include globs validate in
    // parallel and drop immediately on each worker instead of holding all
    // parsed Glob trees in memory at once. The rules still compile in order, so
    // the warnings and the shared exclude cache see the same sequence.
    let entry_rules: Vec<&(crate::plugins::PathRule, String)> =
        plugin_result.unique_entry_patterns().collect();
    let entry_valid: Vec<Result<(), String>> = entry_rules
        .par_iter()
        .map(|(rule, _)| validate_entry_rule_glob(&rule.pattern))
        .collect();
    for ((rule, pname), valid) in entry_rules.into_iter().zip(entry_valid) {
        if let Some(mut compiled) =
            compile_entry_rule(rule, valid, pname, plugin_result, &mut excludes)
        {
            compiled.production_excluded = compiled.role == EntryPointRole::Support
                && production_skip.is_some_and(|names| names.contains(pname.as_str()));
            globs.push(IndexGlob {
                text: rule.pattern.clone(),
                empty_alternates: true,
            });
            glob_meta.push(compiled);
        }
    }
    let support_patterns = plugin_result
        .discovered_always_used
        .iter()
        .chain(plugin_result.always_used.iter())
        .chain(plugin_result.project_root_always_used.iter())
        .map(|(pattern, pname)| (pattern, pname, None, ExportCheck::Public));
    let fixture_patterns = plugin_result
        .fixture_patterns
        .iter()
        .map(|(pattern, pname, name)| (pattern, pname, name.as_deref(), ExportCheck::Fixture));
    let support_rules: Vec<_> = support_patterns.chain(fixture_patterns).collect();
    let support_globs: Vec<SupportGlobValidation> = support_rules
        .par_iter()
        .map(|(pattern, _, _, _)| validate_support_glob(pattern))
        .collect();
    for ((pattern, pname, default_name, export_check), validation) in
        support_rules.into_iter().zip(support_globs)
    {
        let path = match validation {
            SupportGlobValidation::Skip => continue,
            SupportGlobValidation::InvalidEntry(err) => {
                tracing::warn!("invalid support entry pattern '{pattern}': {err}");
                continue;
            }
            SupportGlobValidation::IndexOnly => {
                EntryRuleMatch::Excludes(excludes.empty_rule_excludes())
            }
            SupportGlobValidation::Whole(entry_glob) => {
                let rule = crate::plugins::PathRule::new(pattern.clone());
                let Some(compiled) = crate::plugins::CompiledPathRule::for_entry_glob_cached(
                    &rule,
                    entry_glob,
                    "support entry pattern",
                    &mut excludes,
                ) else {
                    continue;
                };
                EntryRuleMatch::Whole(compiled)
            }
        };
        globs.push(IndexGlob {
            text: pattern.clone(),
            empty_alternates: false,
        });
        glob_meta.push(CompiledEntryRule {
            path,
            plugin_name: pname,
            role: EntryPointRole::Support,
            production_excluded: false,
            default_name,
            export_check,
        });
    }
    drop(excludes);
    (
        PrefixGlobIndex::build(globs, "plugin entry pattern"),
        glob_meta,
    )
}

/// The compiled plugin globs of one pass and the `ignorePluginEntries`
/// filter of its workspaces.
struct PluginGlobs<'g, 'a> {
    index: &'g PrefixGlobIndex,
    meta: &'g [CompiledEntryRule<'a>],
    filter: Option<&'g PluginEntryFilter>,
    /// The Tailwind config files that nothing loads.
    unloaded: &'g FxHashSet<PathBuf>,
}

/// Match each file against the compiled plugin glob index, categorizing hits by role.
fn match_plugin_entry_files(
    entries: &mut CategorizedEntryPoints,
    globs: &PluginGlobs<'_, '_>,
    relative_paths: &[String],
    files: &[DiscoveredFile],
) {
    let glob_meta = globs.meta;
    let file_matches: Vec<(usize, Vec<usize>)> = relative_paths
        .par_iter()
        .enumerate()
        .filter_map(|(idx, rel)| {
            let mut matches = globs.index.matches(rel);
            matches.retain(|match_idx| glob_meta[*match_idx].matches_index_hit(rel));
            if globs.unloaded.contains(&files[idx].path) {
                matches.retain(|&match_idx| glob_meta[match_idx].plugin_name != TAILWIND_PLUGIN);
            }
            if let Some(scope) = globs
                .filter
                .and_then(|filter| filter.scope_of(&files[idx].path))
            {
                matches.retain(|&match_idx| {
                    glob_meta[match_idx]
                        .default_name
                        .is_none_or(|name| !scope.removes(name))
                });
            }
            (!matches.is_empty()).then_some((idx, matches))
        })
        .collect();
    for (idx, matches) in file_matches {
        let name = glob_meta[matches[0]].plugin_name;
        let entry = EntryPoint {
            path: files[idx].path.clone(),
            source: EntryPointSource::Plugin {
                name: name.to_string(),
            },
        };
        categorize_plugin_match(entries, entry, glob_meta, &matches);
    }
}

/// Push a matched entry into the runtime/test/support buckets implied by its roles.
fn categorize_plugin_match(
    entries: &mut CategorizedEntryPoints,
    entry: EntryPoint,
    glob_meta: &[CompiledEntryRule<'_>],
    matches: &[usize],
) {
    if matches
        .iter()
        .all(|&match_idx| glob_meta[match_idx].production_excluded)
    {
        entries.production_excluded.push(entry.path);
        return;
    }
    let has_check = |kind: ExportCheck| {
        matches
            .iter()
            .any(|&match_idx| glob_meta[match_idx].export_check == kind)
    };
    // A file that a fixture pattern also seeds stays a fixture file, so a
    // tool can still load its default export by path.
    if !has_check(ExportCheck::Public) {
        let seeds = &mut entries.fixture_seeds;
        if has_check(ExportCheck::Fixture) {
            seeds.fixture_only.push(entry.path.clone());
        } else {
            seeds.fixture_like_only.push(entry.path.clone());
        }
    }
    let mut has_runtime = false;
    let mut has_test = false;
    let mut has_support = false;
    for &match_idx in matches {
        match glob_meta[match_idx].role {
            EntryPointRole::Runtime => has_runtime = true,
            EntryPointRole::Test => has_test = true,
            EntryPointRole::Support => has_support = true,
        }
    }

    if has_runtime {
        entries.push_runtime(entry.clone());
    }
    if has_test {
        entries.push_test(entry.clone());
    }
    if has_support || (!has_runtime && !has_test) {
        entries.push_support(entry);
    }
}

/// Directory names that start the data of a fixture.
const FIXTURE_DIR_NAMES: &[&str] = &["fixtures", "__fixtures__"];

fn is_fixture_dir_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| FIXTURE_DIR_NAMES.contains(&name))
}

/// Whether a directory below `root` on the way to `path` is a fixture
/// directory, such as `test/fixtures/`.
pub fn is_below_fixture_dir(path: &Path, root: &Path) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .parent()
        .is_some_and(|dir| dir.iter().any(is_fixture_dir_name))
}

/// Memoized directory lookup for fixture-project detection.
///
/// A file belongs to a fixture project when any directory between the file and
/// the outermost fixture directory above it holds a `package.json`. Caching by
/// parent directory avoids repeated ancestor walks and `package.json` stats.
#[derive(Default)]
struct FixtureProjectCache {
    dir_in_fixture_project: FxHashMap<PathBuf, bool>,
    dir_has_package_json: FxHashMap<PathBuf, bool>,
}

impl FixtureProjectCache {
    fn is_in_fixture_project(&mut self, path: &Path, root: &Path) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        if let Some(&cached) = self.dir_in_fixture_project.get(parent) {
            return cached;
        }
        let dirs: Vec<&Path> = parent
            .ancestors()
            .take_while(|dir| *dir != root && dir.starts_with(root))
            .collect();
        let result = dirs
            .iter()
            .rposition(|dir| dir.file_name().is_some_and(is_fixture_dir_name))
            .is_some_and(|outermost| {
                dirs[..=outermost]
                    .iter()
                    .any(|dir| self.has_package_json(dir))
            });
        self.dir_in_fixture_project
            .insert(parent.to_path_buf(), result);
        result
    }

    fn has_package_json(&mut self, dir: &Path) -> bool {
        if let Some(&cached) = self.dir_has_package_json.get(dir) {
            return cached;
        }
        let found = crate::discover::project_read::is_probed_file(&dir.join("package.json"));
        self.dir_has_package_json.insert(dir.to_path_buf(), found);
        found
    }
}

/// Resolve plugin-declared setup files and test alias files (with
/// source-extension fallback) into support entries.
///
/// A file counts only when it resolves inside the read scope of
/// `root`. A file out of the scope is never an entry point, whether it
/// exists or not.
fn push_plugin_setup_files(
    entries: &mut CategorizedEntryPoints,
    root: &Path,
    plugin_result: &crate::plugins::AggregatedPluginResult,
    files: &[DiscoveredFile],
) {
    if plugin_result.setup_files.is_empty() && plugin_result.test_alias_files.is_empty() {
        return;
    }
    let files_sorted = files.is_sorted_by(|a, b| a.path <= b.path);
    let mut exists_cache: FxHashMap<PathBuf, bool> = FxHashMap::default();
    let mut exists = |path: &Path| -> bool {
        if let Some(&cached) = exists_cache.get(path) {
            return cached;
        }
        let in_discovered = files_sorted
            && files
                .binary_search_by(|file| file.path.as_path().cmp(path))
                .is_ok();
        let found = if in_discovered {
            crate::discover::project_read::is_inside_scope(root, path)
        } else {
            !crate::discover::project_read::is_listed_absent(path)
                && path.symlink_metadata().is_ok()
                && crate::discover::project_read::is_inside_scope(root, path)
        };
        exists_cache.insert(path.to_path_buf(), found);
        found
    };
    for (setup_file, pname) in plugin_result
        .setup_files
        .iter()
        .chain(&plugin_result.test_alias_files)
    {
        let resolved = resolve_plugin_setup_file(root, setup_file);
        if exists(&resolved) {
            entries.push_support(EntryPoint {
                path: resolved,
                source: EntryPointSource::Plugin {
                    name: pname.clone(),
                },
            });
            continue;
        }
        for ext in SOURCE_EXTENSIONS {
            let with_ext = resolved.with_extension(ext);
            if exists(&with_ext) {
                entries.push_support(EntryPoint {
                    path: with_ext,
                    source: EntryPointSource::Plugin {
                        name: pname.clone(),
                    },
                });
                break;
            }
        }
    }
}

pub(super) fn resolve_plugin_setup_file(root: &Path, setup_file: &Path) -> PathBuf {
    if is_absolute_path_any_platform(setup_file) {
        setup_file.to_path_buf()
    } else {
        root.join(setup_file)
    }
}

struct CompiledEntryRule<'a> {
    path: EntryRuleMatch,
    plugin_name: &'a str,
    role: EntryPointRole,
    /// A user `support` entry rule in production mode. See
    /// [`production_skipped_plugins`].
    production_excluded: bool,
    /// The name of a static entry or fixture pattern of a built-in plugin,
    /// which `workspaces.settings[].ignorePluginEntries` can remove. See
    /// [`crate::plugins::PathRule::default_name`].
    default_name: Option<&'a str>,
    export_check: ExportCheck,
}

/// When the exports of a file that an entry rule seeds need a consumer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportCheck {
    /// Never: each export of the entry point is public.
    Public,
    /// A plugin fixture pattern, such as `**/fixtures/**`: when a module
    /// outside the fixture directories imports a name from the file.
    Fixture,
    /// A [`PathRule::fixture_like`](crate::plugins::PathRule::fixture_like)
    /// rule: as for a fixture, but a tool loads no default export by path.
    FixtureLike,
}

/// How a rule tests a path that the [`PrefixGlobIndex`] matched for it.
enum EntryRuleMatch {
    /// The index glob has the same regex as the include of the rule, so the
    /// hit proves the include match and only the excludes apply. A large
    /// monorepo has thousands of rules, so a second include regex for each
    /// costs much memory.
    Excludes(crate::plugins::RuleExcludes),
    /// The index glob differs from the include of the rule, so the whole
    /// rule tests the path.
    Whole(crate::plugins::CompiledPathRule),
}

impl CompiledEntryRule<'_> {
    /// Whether `path`, which the [`PrefixGlobIndex`] matched for this rule,
    /// is an entry of the rule.
    fn matches_index_hit(&self, path: &str) -> bool {
        match &self.path {
            EntryRuleMatch::Excludes(excludes) => !excludes.is_excluded(path),
            EntryRuleMatch::Whole(rule) => rule.matches(path),
        }
    }
}

enum SupportGlobValidation {
    Skip,
    InvalidEntry(String),
    IndexOnly,
    Whole(globset::Glob),
}

fn validate_entry_rule_glob(pattern: &str) -> Result<(), String> {
    let glob = crate::plugins::entry_rule_glob(pattern).map_err(|err| err.to_string())?;
    if !fallow_config::always_compiles(&glob) {
        fallow_config::try_compile_matcher(&glob).map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn validate_support_glob(pattern: &str) -> SupportGlobValidation {
    let Ok(path_glob) = fallow_config::compile_path_glob(pattern) else {
        return SupportGlobValidation::Skip;
    };
    let entry_glob = match crate::plugins::entry_rule_glob(pattern) {
        Ok(glob) => glob,
        Err(err) => return SupportGlobValidation::InvalidEntry(err.to_string()),
    };
    // The rule compiles the pattern as an entry glob, and the index as a
    // path glob. Only when both give the same regex does an index hit
    // prove that the include of the rule matches.
    if entry_glob.regex() == path_glob.regex() {
        if !fallow_config::always_compiles(&entry_glob)
            && let Err(err) = fallow_config::try_compile_matcher(&entry_glob)
        {
            return SupportGlobValidation::InvalidEntry(err.to_string());
        }
        SupportGlobValidation::IndexOnly
    } else {
        SupportGlobValidation::Whole(entry_glob)
    }
}

fn compile_entry_rule<'a>(
    rule: &'a crate::plugins::PathRule,
    valid: Result<(), String>,
    plugin_name: &'a str,
    plugin_result: &'a crate::plugins::AggregatedPluginResult,
    excludes: &mut crate::plugins::ExcludeCache,
) -> Option<CompiledEntryRule<'a>> {
    if let Err(err) = valid {
        tracing::warn!("invalid entry pattern '{}': {err}", rule.pattern);
        return None;
    }
    let role = plugin_result
        .entry_point_roles
        .get(plugin_name)
        .copied()
        .unwrap_or(EntryPointRole::Support);
    Some(CompiledEntryRule {
        path: EntryRuleMatch::Excludes(excludes.rule_excludes_of(rule, "entry pattern")),
        plugin_name,
        role,
        production_excluded: false,
        default_name: rule.default_name.as_deref(),
        export_check: if rule.fixture_like {
            ExportCheck::FixtureLike
        } else {
            ExportCheck::Public
        },
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_config::{EntryPointRole, FallowConfig, OutputFormat, ResolvedConfig};
    use fallow_types::discover::{DiscoveredFile, FileId};

    use super::discover_plugin_entry_point_sets;
    use crate::plugins::prefix_glob_index::tests::{MANY_WORKSPACES, WORKSPACE_PATTERNS};
    use crate::plugins::{AggregatedPluginResult, PathRule};

    fn config_for(root: &Path) -> ResolvedConfig {
        FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Human,
            1,
            true,
            true,
            None,
        )
    }

    #[test]
    fn plugin_entries_apply_with_many_workspaces() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let config = config_for(root);

        let mut plugin_result = AggregatedPluginResult::default();
        plugin_result
            .entry_point_roles
            .insert("vitest".to_string(), EntryPointRole::Test);
        let mut files = Vec::new();
        for ws in 0..MANY_WORKSPACES {
            for pattern in WORKSPACE_PATTERNS {
                plugin_result.entry_patterns.push((
                    PathRule::new(format!("packages/p{ws}/{pattern}")),
                    "vitest".to_string(),
                ));
            }
            files.push(DiscoveredFile {
                id: FileId(ws),
                path: root.join(format!("packages/p{ws}/src/a.test.ts")),
                size_bytes: 1,
            });
        }

        let entries = discover_plugin_entry_point_sets(&plugin_result, &config, &files);

        assert_eq!(entries.test.len(), files.len());
        assert!(entries.runtime.is_empty());
    }

    #[test]
    fn entry_rules_with_shared_excludes_compile_the_excludes_once() {
        const RULES: usize = 800;
        let mut plugin_result = AggregatedPluginResult::default();
        let excludes: Vec<String> = (0..RULES)
            .map(|index| format!("spec/x{index}.js"))
            .collect();
        for index in 0..RULES {
            plugin_result.entry_patterns.push((
                PathRule::new(format!("spec/i{index}.js")).with_excluded_globs(excludes.clone()),
                "jasmine".to_string(),
            ));
        }

        let start = std::time::Instant::now();
        let (_, rules) = super::build_plugin_glob_meta(&plugin_result, None);
        let elapsed = start.elapsed();

        assert_eq!(rules.len(), RULES);
        assert!(rules[0].matches_index_hit("spec/i0.js"));
        assert!(
            elapsed < std::time::Duration::from_secs(3),
            "{RULES} rules took {elapsed:?}"
        );
    }

    /// The glob index already matched the include glob of a rule, so the
    /// rule keeps only its excludes, and they still apply. A support pattern
    /// that compiles differently as an index glob keeps the whole rule.
    #[test]
    fn an_index_hit_keeps_only_the_excludes_of_the_rule() {
        let mut plugin_result = AggregatedPluginResult::default();
        plugin_result.entry_patterns.push((
            PathRule::new("packages/app/**/*.test.ts")
                .with_excluded_globs(vec!["packages/app/skip/**".to_string()]),
            "vitest".to_string(),
        ));
        plugin_result.always_used.push((
            "packages/app/setup.{,m}ts".to_string(),
            "vitest".to_string(),
        ));
        let (index, rules) = super::build_plugin_glob_meta(&plugin_result, None);

        let hit = |path: &str| {
            let mut matches = index.matches(path);
            matches.retain(|idx| rules[*idx].matches_index_hit(path));
            matches
        };

        assert_eq!(hit("packages/app/src/a.test.ts"), vec![0]);
        assert!(hit("packages/app/skip/a.test.ts").is_empty());
        assert!(matches!(rules[0].path, super::EntryRuleMatch::Excludes(_)));
        assert!(
            matches!(rules[1].path, super::EntryRuleMatch::Whole(_)),
            "the patterns compile differently"
        );
        assert_eq!(hit("packages/app/setup.mts"), vec![1]);
    }

    #[test]
    fn plugin_entry_name_comes_from_the_first_matching_rule() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let config = config_for(root);

        let mut plugin_result = AggregatedPluginResult::default();
        plugin_result.entry_patterns.push((
            PathRule::new("packages/app/**/*.test.ts"),
            "first".to_string(),
        ));
        plugin_result
            .entry_patterns
            .push((PathRule::new("**/*.test.ts"), "second".to_string()));
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: root.join("packages/app/src/a.test.ts"),
            size_bytes: 1,
        }];

        let entries = discover_plugin_entry_point_sets(&plugin_result, &config, &files);

        assert_eq!(entries.all.len(), 1);
        assert!(matches!(
            &entries.all[0].source,
            fallow_types::discover::EntryPointSource::Plugin { name } if name == "first"
        ));
    }

    /// A setup file out of the project is not an entry point, whether it
    /// exists or not.
    #[test]
    fn plugin_setup_file_out_of_the_project_is_not_an_entry_point() {
        let sandbox = tempfile::tempdir().expect("temp dir");
        let root = sandbox.path().join("project");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::write(root.join("setup.ts"), "").expect("write setup");
        std::fs::create_dir_all(sandbox.path().join("other")).expect("create other");
        std::fs::write(sandbox.path().join("other/setup.ts"), "").expect("write setup");
        let mut plugin_result = AggregatedPluginResult::default();
        for setup_file in [
            sandbox.path().join("other/setup.ts"),
            sandbox.path().join("other/setup"),
            std::path::PathBuf::from("../other/setup.ts"),
            std::path::PathBuf::from("setup"),
        ] {
            plugin_result
                .setup_files
                .push((setup_file, "vitest".to_string()));
        }

        let mut entries = super::CategorizedEntryPoints::default();
        super::push_plugin_setup_files(&mut entries, &root, &plugin_result, &[]);

        let paths: Vec<&Path> = entries
            .support
            .iter()
            .map(|entry| entry.path.as_path())
            .collect();
        assert_eq!(paths, [root.join("setup.ts")]);
    }
}
