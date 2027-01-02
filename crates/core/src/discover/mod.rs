mod bin_scripts;
mod default_index;
mod dockerfile_paths;
mod dotdir_scan;
mod entry_points;
mod entry_report;
mod hidden_dir_scope;
mod infrastructure;
mod marked_entries;
mod orphan_declarations;
mod output_entry_source;
mod parse_scripts;
mod production_excludes;
pub(crate) mod project_read;
mod project_read_io;
mod source_partition;
mod source_probe;
mod static_site_index;

mod walk;
#[cfg(test)]
mod walk_prune_tests;
mod walk_types;
mod web_server_apps;

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use fallow_config::{PackageJson, ResolvedConfig};
use rustc_hash::FxHashSet;

/// Print each discovery note once across the analyses in a combined run.
fn should_emit_note_once(key: String) -> bool {
    static EMITTED: OnceLock<Mutex<FxHashSet<String>>> = OnceLock::new();
    EMITTED
        .get_or_init(|| Mutex::new(FxHashSet::default()))
        .lock()
        .map_or(true, |mut set| set.insert(key))
}

pub use bin_scripts::BinScripts;
pub(crate) use default_index::PackageFiles;
pub(crate) use entry_points::entry_output_dir::is_source_index_fallback;
pub use entry_points::{
    CategorizedEntryPoints, discover_entry_points, discover_plugin_entry_points,
};
pub(crate) use entry_points::{
    DiscoveredPaths, EntryPointDiscovery, ScriptWorkspaces, collect_workspace_packages,
    discover_dynamically_loaded_entry_points, discover_plugin_entry_point_sets_timed,
    discover_root_entry_points, discover_workspace_package_entry_points, is_below_fixture_dir,
    resolve_entry_path_with_tracking, warn_skipped_entry_summary, workspace_runtime_script_seeds,
};

/// Compile validated `dynamicallyLoaded` glob patterns into a `GlobSet`.
///
/// Returns `None` when `patterns` is empty or fails to build.
///
/// # Panics
///
/// Panics if a `dynamicallyLoaded` glob pattern is invalid. Config loading
/// validates these patterns first.
#[expect(
    clippy::expect_used,
    reason = "dynamicallyLoaded glob patterns are validated before entry point discovery"
)]
#[must_use]
pub(crate) fn compile_dynamically_loaded_glob_set(patterns: &[String]) -> Option<globset::GlobSet> {
    if patterns.is_empty() {
        return None;
    }

    let mut builder = globset::GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(
            fallow_config::compile_path_glob(pattern)
                .expect("dynamicallyLoaded pattern was validated at config load time"),
        );
    }
    let glob_set = builder.build().ok()?;
    (!glob_set.is_empty()).then_some(glob_set)
}
pub(crate) use entry_report::{record_entry_pattern_effect, summarize_entry_points};
pub use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
pub use hidden_dir_scope::{HiddenDirMatch, HiddenDirScope};
pub(crate) use infrastructure::discover_infrastructure_entry_points;
pub(crate) use infrastructure::has_production_only_install_dockerfile;
pub(crate) use infrastructure::read_infrastructure_commands;
pub(crate) use marked_entries::discover_marked_entry_points;
pub(crate) use orphan_declarations::find_declaration_seeding;
pub(crate) use output_entry_source::{
    LazyTsconfigOutputMap, output_entry_source_file,
    resolve_entry_path_with_discovered_and_output_map,
};
pub(crate) use parse_scripts::CommandRefContext;
pub(crate) use production_excludes::production_exclude_globs;
pub use production_excludes::{PRODUCTION_EXCLUDE_PATTERNS, test_file_patterns};
pub use project_read::ListingScope;
pub use source_partition::{ProductionExcludedSources, filter_production_excluded_sources};
pub(crate) use source_probe::{
    probe_directory_index, probe_directory_index_where, probe_runnable_file,
    probe_runnable_file_where,
};
pub use walk::{
    DiscoveredSources, SOURCE_EXTENSIONS, discover_files, discover_files_and_config_candidates,
    discover_files_config_candidates_and_diagnostics, is_allowed_hidden_dir,
};
pub(crate) use walk::{
    discover_files_with_additional_hidden_dirs, has_source_extension, is_allowed_hidden_with_scopes,
};
pub(crate) use web_server_apps::move_web_server_app_entries;

/// The paths of `entries` that a source other than the `entry` config
/// declares. The root pass collects them before its dedup, which keeps the
/// manual entry and drops the other source of the same path.
fn non_manual_paths(entries: &[EntryPoint]) -> FxHashSet<PathBuf> {
    entries
        .iter()
        .filter(|entry| !matches!(entry.source, EntryPointSource::ManualEntry))
        .map(|entry| entry.path.clone())
        .collect()
}

/// Collect package-scoped hidden directory traversal rules for active plugins.
///
/// Source discovery runs before full plugin execution, so this consults
/// package-activation checks and static plugin metadata only. Callers that
/// also need script-derived scopes should use `collect_hidden_dir_scopes`
/// instead, which loads each workspace's `package.json` once and feeds both
/// passes; standalone CLI command paths can use
/// [`discover_files_with_plugin_scopes`] when they have neither already.
#[must_use]
pub fn collect_plugin_hidden_dir_scopes(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<HiddenDirScope> {
    let registry = crate::plugins::PluginRegistry::new(config.external_plugins.clone());
    let mut scopes = Vec::new();

    if let Some(pkg) = root_pkg {
        push_plugin_hidden_dir_scope(&mut scopes, &registry, pkg, &config.root);
    }

    for ws in workspaces {
        if let Some(pkg) = fallow_config::load_dir_package_json(&ws.root) {
            push_plugin_hidden_dir_scope(&mut scopes, &registry, &pkg, &ws.root);
        }
    }

    scopes
}

/// Combined plugin-derived and script-derived hidden directory scopes.
///
/// Loads each workspace's `package.json` ONCE and feeds both the plugin
/// registry's `discovery_hidden_dirs` check and the
/// `package.json#scripts` extractor. Prefer this over calling
/// [`collect_plugin_hidden_dir_scopes`] and
/// [`collect_script_hidden_dir_scopes`] back-to-back: on monorepos with
/// many workspace packages, doing the workspace `package.json` read once
/// avoids quadratic I/O.
#[must_use]
pub(crate) fn collect_hidden_dir_scopes(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<HiddenDirScope> {
    let _span = tracing::info_span!("collect_hidden_dir_scopes").entered();
    let registry = crate::plugins::PluginRegistry::new(config.external_plugins.clone());
    let mut scopes = Vec::new();

    if let Some(pkg) = root_pkg {
        push_plugin_hidden_dir_scope(&mut scopes, &registry, pkg, &config.root);
        if let Some(scope) = build_package_path_scope(pkg, &config.root, config) {
            scopes.push(scope);
        }
    }

    for ws in workspaces {
        if let Some(pkg) = fallow_config::load_dir_package_json(&ws.root) {
            push_plugin_hidden_dir_scope(&mut scopes, &registry, &pkg, &ws.root);
            if let Some(scope) = build_package_path_scope(&pkg, &ws.root, config) {
                scopes.push(scope);
            }
        }
    }

    scopes
}

fn push_plugin_hidden_dir_scope(
    scopes: &mut Vec<HiddenDirScope>,
    registry: &crate::plugins::PluginRegistry,
    pkg: &PackageJson,
    root: &Path,
) {
    let dirs = registry.discovery_hidden_dirs(pkg, root);
    if !dirs.is_empty() {
        scopes.push(HiddenDirScope::new(root.to_path_buf(), dirs));
    }
}

/// Discover files with plugin-aware hidden directory traversal.
///
/// Convenience wrapper for command paths (list, duplication, health, flags, coverage)
/// that don't already have workspaces / root `package.json` on hand. Internally
/// loads the root `package.json` and discovers workspaces so plugin-contributed
/// hidden directories (e.g. React Router's `.client` / `.server` folders) AND
/// hidden directories referenced from `package.json#scripts` (e.g.
/// `eslint -c .config/eslint.config.js`) are traversed consistently across
/// every command.
#[must_use]
pub fn discover_files_with_plugin_scopes(config: &ResolvedConfig) -> Vec<DiscoveredFile> {
    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let workspaces = fallow_config::discover_workspaces_for_patterns_and_ignores(
        &config.root,
        &config.workspace_patterns,
        &config.ignore_workspaces,
    );
    let scopes = collect_hidden_dir_scopes(config, root_pkg.as_ref(), &workspaces);
    discover_files_with_additional_hidden_dirs(config, &scopes)
}

/// Hidden (dot-prefixed) directories that should be included in file discovery.
///
/// Most hidden directories (`.git`, `.cache`, etc.) should be skipped, but certain
/// convention directories contain source or config files that fallow needs to see:
/// - `.storybook` — Storybook configuration (the Storybook plugin depends on this)
/// - `.vitepress` — VitePress configuration and theme files
/// - `.well-known` — Standard web convention directory
/// - `.changeset` — Changesets configuration
/// - `.github` — GitHub workflows and CI scripts
pub const ALLOWED_HIDDEN_DIRS: &[&str] = &[
    ".storybook",
    ".vitepress",
    ".well-known",
    ".changeset",
    ".github",
];

/// Hidden directories that must NEVER be auto-scoped from a `package.json#scripts`
/// reference. These are build caches, VCS metadata, IDE state, or package-manager
/// state where walking would tank performance or pollute analysis. A script that
/// happens to read or write into one of these directories (e.g. `nx run ... && cp
/// dist/foo .nx/cache/`) must not pull the entire directory into source discovery.
const SCRIPT_SCOPE_DENYLIST: &[&str] = &[
    ".angular",
    ".astro",
    ".cache",
    ".contentlayer",
    ".docusaurus",
    ".expo",
    ".fallow",
    ".git",
    ".hg",
    ".husky",
    ".idea",
    ".jj",
    ".netlify",
    ".next",
    ".nuxt",
    ".nx",
    ".output",
    ".parcel-cache",
    ".pnpm",
    ".pnpm-store",
    ".react-router",
    ".rollup.cache",
    ".sst",
    ".svelte-kit",
    ".svn",
    ".swc",
    ".tanstack",
    ".turbo",
    ".velite",
    ".vercel",
    ".vinxi",
    ".vite",
    ".vscode",
    ".wrangler",
    ".wxt",
    ".yalc",
    ".yarn",
];

/// Collect package-scoped hidden directory traversal rules from
/// `package.json#scripts` references and package entry fields.
///
/// Many tools accept custom config paths via `--config` / `-c` flags or positional
/// file arguments (e.g. `eslint -c .config/eslint.config.js`,
/// `vitest --config .config/vitest.config.ts`, `tsx ./.scripts/build.ts`). The file
/// walker's hidden-directory filter would otherwise skip `.config/` and friends,
/// leaving the referenced file out of the file registry. The file is detected as
/// an entry point but never parsed, so its imports are never credited.
///
/// Guardrails:
/// - Only the structured outputs of `crate::scripts::parse_script`
///   (`config_args`, `file_args`) are inspected. Arbitrary script tokens are not
///   scanned, so a logging path like `.nx/cache/result.json` in a script body
///   cannot pull `.nx/` into scope.
/// - Paths containing `..` are skipped. A workspace script referencing
///   `../../.config/...` should not generate a scope rooted at that workspace.
/// - `SCRIPT_SCOPE_DENYLIST` excludes known build-cache, VCS, IDE, and
///   package-manager state directories regardless of script content.
#[must_use]
pub fn collect_script_hidden_dir_scopes(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<HiddenDirScope> {
    let _span = tracing::info_span!("collect_script_hidden_dir_scopes").entered();
    let mut scopes = Vec::new();

    if let Some(pkg) = root_pkg
        && let Some(scope) = build_package_path_scope(pkg, &config.root, config)
    {
        scopes.push(scope);
    }
    for ws in workspaces {
        if let Some(pkg) = fallow_config::load_dir_package_json(&ws.root)
            && let Some(scope) = build_package_path_scope(&pkg, &ws.root, config)
        {
            scopes.push(scope);
        }
    }
    scopes
}

/// Build the exact-path scope for the hidden directories that a package
/// names: the paths in `package.json#scripts` and the targets of its package
/// entry fields (`main`, `bin`, `exports` and the other fields of
/// `PackageJson::entry_points`).
///
/// A package entry is an entry point, so the walker must reach its file. The
/// file is otherwise never parsed, and each module that it imports is
/// reported as unused. `SCRIPT_SCOPE_DENYLIST` applies to both sources, so an
/// entry under a build output directory such as `.output/` stays unwalked.
fn build_package_path_scope(
    pkg: &PackageJson,
    root: &Path,
    config: &ResolvedConfig,
) -> Option<HiddenDirScope> {
    let mut seen = FxHashSet::default();
    let mut dirs: Vec<String> = Vec::new();
    let mut admit = |path: &str, source: &str| {
        for hidden in extract_hidden_dir_paths(path) {
            if hidden_dir_path_is_denied(&hidden) {
                continue;
            }
            if seen.insert(hidden.clone()) {
                tracing::debug!(
                    dir = %hidden,
                    source = %source,
                    package_root = %root.display(),
                    "inferred hidden_dir_scope from package.json"
                );
                dirs.push(hidden);
            }
        }
    };

    if let Some(scripts) = pkg.run_commands() {
        for (script_name, script_value) in scripts.iter() {
            for cmd in crate::scripts::parse_script(script_value) {
                for path in cmd.config_args.iter().chain(cmd.file_args.iter()) {
                    admit(path, script_name);
                }
            }
        }
    }
    // The ignore patterns take root-relative paths, and a workspace entry is
    // relative to the workspace.
    let package_prefix = root
        .strip_prefix(&config.root)
        .unwrap_or_else(|_| Path::new(""));
    for entry in pkg.entry_points() {
        let Some(dir_path) = entry_dir_path(&entry) else {
            continue;
        };
        // The walk never reaches an ignored entry file, so its hidden
        // parents stay closed. A `.vite/build/main.js` entry thus does not
        // open the rest of `.vite/`.
        if config
            .ignore_patterns
            .is_match(package_prefix.join(&dir_path))
        {
            continue;
        }
        admit(&format!("{dir_path}/_"), "package entry");
    }

    if dirs.is_empty() {
        None
    } else {
        Some(HiddenDirScope::new_exact_paths(root.to_path_buf(), dirs))
    }
}

/// The part of a package entry path that names concrete directories.
///
/// The path stops before the first component with a `*` wildcard, because an
/// exact-path scope cannot match a pattern: `./src/*/.tools/x.js` gives
/// `src`. A final component stays in the path, because an entry such as
/// `./.tools` can name a directory that resolves to `.tools/index.js`.
/// Returns `None` for an absolute path, or when no concrete component
/// remains.
fn entry_dir_path(entry: &str) -> Option<String> {
    if entry.starts_with(['/', '\\']) || Path::new(entry).is_absolute() {
        return None;
    }
    let mut out = String::new();
    for component in entry.split(['/', '\\']) {
        if component.contains('*') {
            break;
        }
        if component.is_empty() || component == "." {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(component);
    }
    (!out.is_empty()).then_some(out)
}

/// Whether the last component of a root-relative hidden directory path is on
/// [`SCRIPT_SCOPE_DENYLIST`].
///
/// The denylist names directories, so it is matched against the directory's
/// own name rather than the path that reaches it. Each hidden component on a
/// path is tested separately, so a denied `.git` under an admitted `.tools`
/// keeps `.tools` traversable and stops there.
fn hidden_dir_path_is_denied(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SCRIPT_SCOPE_DENYLIST.contains(&name))
}

/// Extract the root-relative path of every hidden (dot-prefixed) directory
/// component on a relative path.
///
/// Returns an empty vec when the path is absolute or contains any `..`
/// component, so scopes cannot escape a package root. Trailing file
/// components are not included (a path like `.config/eslint.config.js`
/// yields `[".config"]`, not `[".config", "eslint.config.js"]`).
///
/// Each hidden directory on the path gets its own entry, because the walker
/// filters one component at a time and every hidden level has to be admitted
/// for the next one to be reached: `.foo/.bar/x.js` yields `[".foo",
/// ".foo/.bar"]`. A hidden directory under a visible parent keeps that parent
/// in its entry, so `tools/.bar/x.js` yields `["tools/.bar"]` and admits
/// nothing named `.bar` anywhere else in the tree (issue #461).
///
/// A bare single-component path like `.env` is treated as a file (not a
/// directory) and yields empty. Real-world tools that accept a directory
/// as the value of `-c` are vanishingly rare; the common case is a file
/// path. Conflating the two would over-eagerly scope hidden filenames.
fn extract_hidden_dir_paths(path: &str) -> Vec<String> {
    let p = Path::new(path);
    if p.is_absolute() {
        return Vec::new();
    }
    let components: Vec<Component> = p.components().collect();
    // `RootDir` as well as `ParentDir`: on Windows a rooted path with no drive
    // prefix (`\.config\build.js`) reports `is_absolute() == false` while
    // carrying a leading `RootDir`, so the absolute check above does not catch
    // it. Mirrors the guard in `fallow_engine::discover`.
    if components
        .iter()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut prefix = std::path::PathBuf::new();
    let upto = components.len().saturating_sub(1);
    for component in &components[..upto] {
        let Component::Normal(name) = component else {
            continue;
        };
        prefix.push(name);
        let s = name.to_string_lossy();
        if s.starts_with('.') && s.len() > 1 {
            out.push(prefix.to_string_lossy().into_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::MAIN_SEPARATOR;

    use super::*;

    #[test]
    fn extract_hidden_dir_paths_single_segment() {
        assert_eq!(
            extract_hidden_dir_paths(".config/eslint.config.js"),
            vec![".config".to_string()]
        );
    }

    #[test]
    fn extract_hidden_dir_paths_with_leading_dot_slash() {
        assert_eq!(
            extract_hidden_dir_paths("./.config/eslint.config.js"),
            vec![".config".to_string()]
        );
    }

    #[test]
    fn extract_hidden_dir_paths_nested_hidden() {
        // Every hidden level needs its own entry: the walker filters one
        // component at a time, so `.foo` must be admitted for `.foo/.bar` to
        // be reached at all.
        assert_eq!(
            extract_hidden_dir_paths(".foo/.bar/x.js"),
            vec![".foo".to_string(), format!(".foo{MAIN_SEPARATOR}.bar")]
        );
    }

    #[test]
    fn extract_hidden_dir_paths_hidden_inside_normal_parent() {
        // The visible parent stays in the entry, so this admits `sub/.config`
        // and nothing else named `.config` elsewhere in the tree (issue #461).
        assert_eq!(
            extract_hidden_dir_paths("sub/.config/eslint.config.js"),
            vec![format!("sub{MAIN_SEPARATOR}.config")]
        );
    }

    #[test]
    fn extract_hidden_dir_paths_skips_trailing_filename() {
        assert!(extract_hidden_dir_paths(".env").is_empty());
        assert!(extract_hidden_dir_paths("src/.eslintrc.js").is_empty());
    }

    #[test]
    fn extract_hidden_dir_paths_skips_paths_with_parent_dir() {
        assert!(extract_hidden_dir_paths("../.config/eslint.config.js").is_empty());
        assert!(extract_hidden_dir_paths(".config/../other/x.js").is_empty());
        assert!(extract_hidden_dir_paths("../../.config/eslint.config.js").is_empty());
    }

    #[test]
    fn extract_hidden_dir_paths_skips_absolute_paths() {
        #[cfg(unix)]
        {
            assert!(extract_hidden_dir_paths("/etc/.config/eslint.config.js").is_empty());
        }
        #[cfg(windows)]
        {
            assert!(extract_hidden_dir_paths(r"C:\etc\.config\eslint.config.js").is_empty());
        }
    }

    #[test]
    fn extract_hidden_dir_paths_ignores_bare_dot() {
        assert!(extract_hidden_dir_paths(".").is_empty());
        assert!(extract_hidden_dir_paths("./src/index.ts").is_empty());
    }

    #[expect(
        clippy::disallowed_types,
        reason = "PackageJson::scripts uses std HashMap for serde compatibility"
    )]
    fn make_pkg_with_scripts(entries: &[(&str, &str)]) -> PackageJson {
        let mut pkg = PackageJson::default();
        let mut scripts: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for (name, value) in entries {
            scripts.insert((*name).to_string(), (*value).to_string());
        }
        pkg.scripts = Some(scripts);
        pkg
    }

    fn make_config(root: std::path::PathBuf) -> ResolvedConfig {
        fallow_config::FallowConfig::default().resolve(
            root,
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        )
    }

    #[test]
    fn script_scope_extracts_dash_c_config_arg() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = make_pkg_with_scripts(&[("lint", "eslint -c .config/eslint.config.js")]);
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);

        assert_eq!(scopes.len(), 1, "one scope for the root package");
        let target_dir = dir.path().join(".config");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(target_dir.join("eslint.config.js"), "export default {};").unwrap();
        let files = discover_files_with_additional_hidden_dirs(&config, &scopes);
        let names: Vec<String> = files
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(dir.path())
                    .unwrap_or(&f.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert!(
            names.contains(&".config/eslint.config.js".to_string()),
            "expected .config/eslint.config.js to be discovered; got {names:?}"
        );
    }

    #[test]
    fn script_scope_extracts_positional_file_arg() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = make_pkg_with_scripts(&[("build", "tsx ./.scripts/build.ts")]);
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);
        assert_eq!(scopes.len(), 1);
    }

    #[test]
    fn script_scope_mixes_denied_and_allowed_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = make_pkg_with_scripts(&[(
            "lint",
            "nx run-many --target=lint && eslint -c .config/eslint.config.js",
        )]);
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);
        assert_eq!(scopes.len(), 1, "one scope for the .config reference");

        std::fs::create_dir_all(dir.path().join(".config")).unwrap();
        std::fs::write(
            dir.path().join(".config/eslint.config.js"),
            "export default {};",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join(".nx/cache")).unwrap();
        std::fs::write(dir.path().join(".nx/cache/build.js"), "// cache").unwrap();

        let files = discover_files_with_additional_hidden_dirs(&config, &scopes);
        let names: Vec<String> = files
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(dir.path())
                    .unwrap_or(&f.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert!(names.contains(&".config/eslint.config.js".to_string()));
        assert!(
            !names.contains(&".nx/cache/build.js".to_string()),
            "denylisted .nx must stay hidden"
        );
    }

    #[test]
    fn script_scope_skips_parent_dir_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = make_pkg_with_scripts(&[("lint", "eslint -c ../../.config/eslint.config.js")]);
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);
        assert!(
            scopes.is_empty(),
            "paths with .. must not generate scopes; got {scopes:?}"
        );
    }

    #[test]
    fn script_scope_no_scripts_returns_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = PackageJson::default();
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);
        assert!(scopes.is_empty());
    }

    #[test]
    fn script_scope_no_hidden_paths_returns_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = make_pkg_with_scripts(&[
            ("build", "tsc -p tsconfig.json"),
            ("lint", "eslint -c eslint.config.js"),
        ]);
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);
        assert!(scopes.is_empty());
    }

    #[test]
    fn script_scope_dedupes_within_package() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let pkg = make_pkg_with_scripts(&[
            ("lint", "eslint -c .config/eslint.config.js"),
            ("test", "vitest --config .config/vitest.config.ts"),
        ]);
        let scopes = collect_script_hidden_dir_scopes(&config, Some(&pkg), &[]);
        assert_eq!(scopes.len(), 1);
    }

    #[test]
    fn script_scope_workspace_packages_have_own_scope_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = make_config(dir.path().to_path_buf());
        let ws_root = dir.path().join("packages/app");
        std::fs::create_dir_all(&ws_root).unwrap();
        let ws_pkg_path = ws_root.join("package.json");
        std::fs::write(
            &ws_pkg_path,
            r#"{"name":"app","scripts":{"lint":"eslint -c .config/eslint.config.js"}}"#,
        )
        .unwrap();
        let ws = fallow_config::WorkspaceInfo {
            root: ws_root.clone(),
            name: "app".to_string(),
            is_internal_dependency: false,
        };
        let scopes = collect_script_hidden_dir_scopes(&config, None, &[ws]);
        assert_eq!(scopes.len(), 1);

        std::fs::create_dir_all(ws_root.join(".config")).unwrap();
        std::fs::write(
            ws_root.join(".config/eslint.config.js"),
            "export default {};",
        )
        .unwrap();
        let other_root = dir.path().join("packages/other");
        std::fs::create_dir_all(other_root.join(".config")).unwrap();
        std::fs::write(
            other_root.join(".config/eslint.config.js"),
            "export default {};",
        )
        .unwrap();

        let files = discover_files_with_additional_hidden_dirs(&config, &scopes);
        let names: Vec<String> = files
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(dir.path())
                    .unwrap_or(&f.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert!(names.contains(&"packages/app/.config/eslint.config.js".to_string()));
        assert!(
            !names.contains(&"packages/other/.config/eslint.config.js".to_string()),
            "unscoped workspace must not get .config traversed"
        );
    }
}
