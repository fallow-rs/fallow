//! Jest test runner plugin.
//!
//! Detects Jest projects and marks test files as entry points.
//! Parses jest.config to extract setupFiles, testMatch, preset and
//! globalSetup/Teardown. `jest_modules.rs` reads the options that name a
//! module, such as transform, reporters and testEnvironment.
//!
//! Monorepo Jest configs that delegate test discovery to per-project
//! configs via the `projects` field are followed in two shapes:
//!
//! 1. String paths / globs (`<rootDir>/packages/*` or
//!    `<rootDir>/packages/*/jest.config.js`). Each match is resolved to a
//!    concrete config file (`jest.config.{ts,js,mjs,mts,cjs,cts,json}` inside a
//!    matched directory, or the matched file itself) or a per-package
//!    `package.json` carrying a top-level `"jest"` key. The resolved
//!    config is parsed recursively.
//! 2. Inline `ProjectConfig` objects
//!    (`projects: [{ preset: "ts-jest", runner: "jest-runner-eslint" }]`).
//!    Each object's package-typed fields are credited as referenced
//!    dependencies and its setup files are credited as setup entry points.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::config_parser;
use super::{Plugin, PluginResult};

#[path = "jest_module_name_mapper.rs"]
mod module_name_mapper;
#[path = "jest_modules.rs"]
mod modules;
#[path = "jest_preset.rs"]
mod preset;
#[path = "jest_test_match.rs"]
mod test_match;

/// The package Jest uses to load a TypeScript config file when the file names
/// no other loader.
const DEFAULT_TS_CONFIG_LOADER: &str = "ts-node";

/// The docblock pragma that names the loader for a TypeScript config file.
const CONFIG_LOADER_PRAGMA: &str = "@jest-config-loader";

/// Config file extensions that Jest loads through a TypeScript loader.
const TS_CONFIG_EXTENSIONS: &[&str] = &["ts", "mts", "cts"];

/// Maximum depth for following `projects` chains across nested Jest configs.
/// Real monorepos rarely chain more than 2 levels (root, then per-package);
/// 4 is a generous ceiling that also bounds pathological inputs.
const MAX_PROJECTS_DEPTH: usize = 4;

/// Maximum number of child configs accepted from a single `projects` entry.
/// Real monorepos contain dozens of packages, not thousands; this ceiling
/// keeps pathological globs (`projects: ["**/*"]`) bounded.
/// Scope is per-entry: a config with N entries can still resolve up to
/// N * MAX_EXPANDED_PROJECTS children. That is fine in practice because
/// real configs use a small handful of focused globs, not many broad ones.
const MAX_EXPANDED_PROJECTS: usize = 64;

/// Hard cap on raw glob iterations (matches inspected, accepted or not).
/// `MAX_EXPANDED_PROJECTS` only bounds accepted child configs, so a `**/*`
/// across a tree of non-config files would otherwise still iterate every
/// match. This cap bounds the iteration itself.
const MAX_GLOB_ITERATIONS: usize = 1024;

/// Filenames a Jest project directory may contain, in resolution order
/// (matches Jest's own `--config` lookup precedence). `package.json` is
/// probed last because Jest uses it only when no dedicated config is found.
const JEST_CONFIG_FILENAMES: &[&str] = &[
    "jest.config.ts",
    "jest.config.js",
    "jest.config.mjs",
    "jest.config.mts",
    "jest.config.cjs",
    "jest.config.cts",
    "jest.config.json",
];

/// Filename whose top-level `"jest"` key holds an embedded Jest config.
const PACKAGE_JSON_FILENAME: &str = "package.json";

/// The manual mocks that `jest.mock` reads. Jest reads them whatever
/// `testMatch` or `testRegex` names.
const MOCK_ENTRY_PATTERN: &str = "**/__mocks__/**/*.{ts,tsx,js,jsx,mjs,cjs}";

/// Test files that Jest runs when a config sets no `testMatch` or `testRegex`,
/// and the manual mocks.
const DEFAULT_TEST_ENTRY_PATTERNS: &[&str] = &[
    "**/*.test.{ts,tsx,js,jsx}",
    "**/*.spec.{ts,tsx,js,jsx}",
    "**/__tests__/**/*.{ts,tsx,js,jsx}",
    MOCK_ENTRY_PATTERN,
];

define_plugin!(
    struct JestPlugin => "jest",
    enablers: &["jest"],
    entry_patterns: DEFAULT_TEST_ENTRY_PATTERNS,
    config_patterns: &[
        "jest.config.{ts,js,mjs,cjs,mts,cts}",
        "jest.config.json",
        "jest-*.config.{ts,js,mjs,cjs,mts,cts}",
        "jest.*.config.{ts,js,mjs,cjs,mts,cts}",
    ],
    always_used: &[
        "jest.config.{ts,js,mjs,cjs,mts,cts}",
        "jest-*.config.{ts,js,mjs,cjs,mts,cts}",
        "jest.*.config.{ts,js,mjs,cjs,mts,cts}",
        "jest.setup.{ts,js,tsx,jsx}",
    ],
    tooling_dependencies: &["jest", "jest-environment-jsdom", "ts-jest", "babel-jest"],
    fixture_glob_patterns: &[
        "**/__fixtures__/**/*.{ts,tsx,js,jsx,json}",
        "**/fixtures/**/*.{ts,tsx,js,jsx,json}",
    ],
    package_json_config_key: "jest",
    script_config_binaries: &["jest"],
    resolve_config(ast, root) {
        resolve_jest_config(ast, root, root)
    },
    resolve_package_json(_pkg, root) {
        let project_root = crate::discover::project_read::config_project_root(root);
        let mut result = PluginResult::default();
        add_module_defaults(&mut result, root, &project_root, &[]);
        result
    },
    resolve_config_in_project(ast, root, project_root) {
        resolve_jest_config(ast, root, project_root)
    },
);

/// Jest 30 added module extensions to its default test selection. Package
/// defaults are replaced when a config supplies its own test patterns.
fn add_module_defaults(
    result: &mut PluginResult,
    root: &Path,
    project_root: &Path,
    extensions: &[String],
) {
    if !super::package_major::package_major_is_at_least("jest", root, project_root, 30) {
        return;
    }
    for ext in ["mjs", "cjs", "mts", "cts"] {
        if extensions.is_empty() || extensions.iter().any(|allowed| allowed == ext) {
            result.push_entry_pattern(format!("**/{{test,spec,*.test,*.spec}}.{ext}"));
            result.push_entry_pattern(format!("**/__tests__/**/*.{ext}"));
        }
    }
}

/// Resolve a Jest config. Every config file that a `projects` entry names
/// must be inside `project_root`.
fn resolve_jest_config(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
) -> PluginResult {
    let mut result = PluginResult::default();
    let mut walk = ProjectWalk {
        project_root,
        visited: FxHashSet::default(),
        preset_root_dir: None,
    };
    extract_jest_config(ast, root, &mut result, &mut walk, 0);
    // Every config states which files it runs, so the configs of one
    // project (unit, integration, e2e) add up instead of the last one
    // replacing the defaults for all of them.
    result.replace_entry_patterns = true;
    result.accumulate_config_entry_patterns = true;
    result
}

/// The state of one walk over `projects` entries: the containment boundary,
/// the configs already parsed, and the root directory of the config that
/// names the preset while the walk reads a preset file.
struct ProjectWalk<'a> {
    project_root: &'a Path,
    visited: FxHashSet<PathBuf>,
    preset_root_dir: Option<PathBuf>,
}

/// The package that Jest needs to load `config_path` when it is a TypeScript
/// file: the package that the `@jest-config-loader` pragma names, else
/// `ts-node`.
fn ts_config_loader(config_path: &Path, source: &str) -> Option<String> {
    let extension = config_path.extension().and_then(|ext| ext.to_str())?;
    if !TS_CONFIG_EXTENSIONS.contains(&extension) {
        return None;
    }
    let pragma_loader = source
        .match_indices(CONFIG_LOADER_PRAGMA)
        .find_map(|(at, _)| {
            let rest = &source[at + CONFIG_LOADER_PRAGMA.len()..];
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            rest.split_whitespace()
                .next()
                .filter(|name| config_parser::is_package_specifier(name))
        });
    Some(pragma_loader.map_or_else(
        || DEFAULT_TS_CONFIG_LOADER.to_string(),
        crate::resolve::extract_package_name,
    ))
}

/// Parse a Jest config and recurse into any `projects` entries.
///
/// The visited set is keyed by canonicalized config path so cycles
/// (`a` referencing `b` referencing `a`) terminate after one full pass
/// across each file.
fn extract_jest_config(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    result: &mut PluginResult,
    walk: &mut ProjectWalk<'_>,
    depth: usize,
) {
    let source = ast.source;
    let config_path = ast.path;
    let key = std::fs::canonicalize(config_path).unwrap_or_else(|_| config_path.to_path_buf());
    if !walk.visited.insert(key) {
        return;
    }

    let filename = config_path.file_name().and_then(|n| n.to_str());
    if let Some(loader) = ts_config_loader(config_path, source) {
        result.referenced_dependencies.push(loader);
    }

    let mut collect = |ast: &config_parser::ParsedConfigAst<'_, '_>| {
        for imp in ast.imports() {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&imp));
        }
        extract_jest_setup_files(
            ast,
            root,
            walk.preset_root_dir.as_deref(),
            walk.project_root,
            result,
        );
        let root_dir = walk
            .preset_root_dir
            .clone()
            .unwrap_or_else(|| jest_root_dir(ast, root));
        let module_roots: Vec<PathBuf> = if walk.preset_root_dir.is_none() {
            test_match::effective_roots(ast.path, &root_dir, root, walk.project_root)
                .into_iter()
                .collect()
        } else {
            vec![root_dir.clone()]
        };
        modules::credit_config_modules(ast, root, &root_dir, &module_roots, result);
        preset::follow_relative_preset(ast, root, result, walk, depth);
        if depth == 0 {
            complete_test_patterns(result, ast, root, walk.project_root);
        }
        if depth < MAX_PROJECTS_DEPTH {
            extract_jest_inline_projects(ast, root, result);
            extract_jest_string_projects(ast, root, result, walk, depth);
        }
    };
    if filename == Some(PACKAGE_JSON_FILENAME) {
        if let Some(inline) = extract_package_json_jest_value(source) {
            config_parser::ParsedConfigAst::with(&inline, config_path, collect);
        }
    } else {
        collect(ast);
    }
}

/// Apply defaults after resolving the preset. In package.json, read the
/// selection options from the embedded Jest object.
fn complete_test_patterns(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    project_root: &Path,
) {
    if result.entry_patterns.is_empty() {
        result.extend_entry_patterns(DEFAULT_TEST_ENTRY_PATTERNS.iter().copied());
        if ast.string_or_array(&["testRegex"]).is_empty() {
            add_module_defaults(
                result,
                root,
                project_root,
                &ast.string_array(&["moduleFileExtensions"]),
            );
        }
    } else {
        result.push_entry_pattern(MOCK_ENTRY_PATTERN);
    }
}

/// Resolve string-shaped `projects:` entries to concrete child configs, parse
/// each recursively, and merge only their deps and setup files into `result`.
///
/// Child `replace_entry_patterns` / `testMatch` flags are intentionally not
/// merged: Jest scopes those per-project. See the leak-guard test.
fn extract_jest_string_projects(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    result: &mut PluginResult,
    walk: &mut ProjectWalk<'_>,
    depth: usize,
) {
    let config_path = ast.path;
    let project_entries = ast.string_array(&["projects"]);
    if project_entries.is_empty() {
        return;
    }
    let root_dir = jest_root_dir(ast, root);
    for entry in &project_entries {
        let configs = expand_project_entry(entry, &root_dir, config_path, root, walk.project_root);
        for child_config in configs {
            let Some(child_source) =
                crate::discover::project_read::read_project_file(walk.project_root, &child_config)
            else {
                continue;
            };
            let child_root = child_config
                .parent()
                .map_or_else(|| root.to_path_buf(), Path::to_path_buf);

            let mut child_result = PluginResult::default();
            config_parser::ParsedConfigAst::with(&child_source, &child_config, |ast| {
                extract_jest_config(ast, &child_root, &mut child_result, walk, depth + 1);
            });
            result
                .referenced_dependencies
                .extend(child_result.referenced_dependencies);
            result.setup_files.extend(child_result.setup_files);
        }
    }
}

/// Parse `package.json` source and return its top-level `"jest"` value
/// re-serialised as a JSON string suitable for wrapping in parentheses
/// and feeding to the existing AST-based config helpers.
fn extract_package_json_jest_value(source: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(source).ok()?;
    let jest_val = parsed.get("jest")?;
    if !jest_val.is_object() {
        return None;
    }
    serde_json::to_string(jest_val).ok()
}

/// Credit the modules and setup files of the inline `ProjectConfig` objects
/// in a `projects: [...]` array, such as
/// `projects: [{ preset: "ts-jest", runner: "jest-runner-eslint" }]`.
///
/// Each field follows the rules of the top-level config. The path expansion
/// step handles strings such as `"<rootDir>/packages/*"`.
fn extract_jest_inline_projects(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    result: &mut PluginResult,
) {
    for value in ast.array_nested_string_or_array(&["projects"], &["preset"]) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(&value));
    }
    credit_inline_project_setup_files(ast, root, result);
    modules::credit_inline_project_modules(ast, jest_config_dir(ast.path, root), root, result);
}

/// Keys of an inline `ProjectConfig` that name setup entry points.
const INLINE_PROJECT_SETUP_KEYS: [&str; 4] = [
    "setupFiles",
    "setupFilesAfterEnv",
    "globalSetup",
    "globalTeardown",
];

/// Credit setup / global setup-teardown files of an inline `ProjectConfig` as
/// setup entry points.
///
/// A `<rootDir>` path resolves against the root directory of that project
/// ([`inline_project_root_dir`]). Other paths keep the project-root behavior
/// of the top-level extraction.
fn credit_inline_project_setup_files(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    result: &mut PluginResult,
) {
    let parse_path = ast.path;
    let mut keys = vec!["rootDir"];
    keys.extend(INLINE_PROJECT_SETUP_KEYS);
    let config_dir = jest_config_dir(parse_path, root);
    for fields in ast.array_object_fields(&["projects"], &keys) {
        let Some((root_dir_values, setup_values)) = fields.split_first() else {
            continue;
        };
        let root_dir = inline_project_root_dir(root_dir_values.first(), config_dir);
        for value in setup_values.iter().flatten() {
            result
                .setup_files
                .push(resolve_setup_path(value, &root_dir, root));
        }
    }
}

/// The directory that Jest substitutes for `<rootDir>` in an inline project.
///
/// Jest gives an inline project the directory of the parent config as its
/// default `rootDir`. It does not use the `rootDir` option of the parent. A
/// `rootDir` that starts with `<rootDir>` resolves against that directory.
/// Jest resolves a relative `rootDir` without the token against the working
/// directory of the process. Fallow does not know that directory, so it uses
/// the config directory, where Jest usually runs.
fn inline_project_root_dir(raw: Option<&String>, config_dir: &Path) -> PathBuf {
    raw.map_or_else(
        || config_dir.to_path_buf(),
        |raw| {
            let relative = raw
                .strip_prefix("<rootDir>")
                .map_or(raw.as_str(), |rest| rest.trim_start_matches(['/', '\\']));
            config_parser::lexical_normalize(&config_dir.join(relative))
        },
    )
}

/// Resolve a `projects:` entry to one or more concrete Jest config files.
///
/// Accepts directories (probed for any `jest.config.{ts,js,mjs,mts,cjs,cts,json}`,
/// then `package.json` with a `"jest"` key), direct config file paths,
/// and glob patterns of either form.
///
/// Two caps bound the work: `MAX_GLOB_ITERATIONS` limits the raw number
/// of matches inspected (so `**/*` on a deep tree of non-config files
/// still terminates promptly), and `MAX_EXPANDED_PROJECTS` limits the
/// number of accepted child configs.
///
/// The glob walk does not enter `node_modules`, `.git`, or a gitignored
/// path. The config comes from the analyzed repository, so a match outside
/// `project_root` is not read. The check also stops absolute entries,
/// `..` segments, and symlinks that point out of the project.
fn expand_project_entry(
    entry: &str,
    root_dir: &Path,
    config_path: &Path,
    root: &Path,
    project_root: &Path,
) -> Vec<PathBuf> {
    let (base, pattern) = resolve_project_pattern(entry, root_dir, config_path, root);
    let mut configs = Vec::new();

    if !config_parser::glob_base_is_inside_root(base, pattern, project_root) {
        return configs;
    }
    let mut iterations = 0_usize;
    for matched in super::project_glob::expand(base, pattern, project_root).paths {
        iterations += 1;
        if iterations > MAX_GLOB_ITERATIONS || configs.len() >= MAX_EXPANDED_PROJECTS {
            break;
        }
        if !config_parser::is_inside_root(&matched, project_root) {
            continue;
        }
        if crate::discover::project_read::is_probed_dir_if_cached(&matched) {
            if let Some(found) = probe_directory_for_jest_config(&matched, project_root) {
                configs.push(found);
            }
        } else if crate::discover::project_read::is_probed_file_if_cached(&matched)
            && is_recognised_config_path(&matched, project_root)
        {
            configs.push(matched);
        }
    }
    configs
}

/// Probe a matched directory for a recognised Jest config in resolution
/// order: dedicated `jest.config.{ts,js,mjs,mts,cjs,cts,json}` first, then
/// `package.json` carrying a top-level `"jest"` key. A candidate that is a
/// symlink to a file outside `project_root` is skipped.
fn probe_directory_for_jest_config(dir: &Path, project_root: &Path) -> Option<PathBuf> {
    for filename in JEST_CONFIG_FILENAMES {
        let candidate = dir.join(filename);
        if crate::discover::project_read::is_probed_file_if_cached(&candidate)
            && config_parser::is_inside_root(&candidate, project_root)
        {
            return Some(candidate);
        }
    }
    let pkg = dir.join(PACKAGE_JSON_FILENAME);
    if crate::discover::project_read::is_probed_file_if_cached(&pkg)
        && config_parser::is_inside_root(&pkg, project_root)
        && package_json_has_jest_key(&pkg, project_root)
    {
        return Some(pkg);
    }
    None
}

/// True when `package.json` exists and has a top-level `"jest"` object.
/// Reading + parsing the file is cheap relative to the cost of recursing
/// into a synthesised config that turns out to be empty. The read is a
/// project read in the read scope of `project_root`.
fn package_json_has_jest_key(path: &Path, project_root: &Path) -> bool {
    let Some(raw) = crate::discover::project_read::read_project_file(project_root, path) else {
        return false;
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    parsed.get("jest").is_some_and(serde_json::Value::is_object)
}

/// True when `path`'s filename is a recognised Jest config (dedicated
/// config file or `package.json` whose `"jest"` key holds an object).
fn is_recognised_config_path(path: &Path, project_root: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if JEST_CONFIG_FILENAMES.contains(&name) {
        return true;
    }
    name == PACKAGE_JSON_FILENAME && package_json_has_jest_key(path, project_root)
}

/// Split a `projects` entry into the directory that it resolves against and
/// the glob pattern relative to that directory. An absolute entry keeps its
/// own path as the pattern.
///
/// Jest replaces `<rootDir>` in a string `projects` entry with the `rootDir`
/// option of the config ([`jest_root_dir`]). Other relative entries resolve
/// against the config directory. The directory stays apart from the pattern,
/// so a glob character in its path is not read as glob syntax.
fn resolve_project_pattern<'a>(
    entry: &'a str,
    root_dir: &'a Path,
    config_path: &'a Path,
    root: &'a Path,
) -> (&'a Path, &'a str) {
    if let Some(rest) = entry.strip_prefix("<rootDir>") {
        return (root_dir, rest.trim_start_matches(['/', '\\']));
    }
    (config_path.parent().unwrap_or(root), entry)
}

/// The directory that Jest substitutes for `<rootDir>`. Jest resolves the
/// `rootDir` option against the config directory, and uses the config
/// directory when the option is absent. A config path without a directory
/// falls back to `root`.
fn jest_root_dir(ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) -> PathBuf {
    let parse_path = ast.path;
    let config_dir = jest_config_dir(parse_path, root);
    ast.string(&["rootDir"]).map_or_else(
        || config_dir.to_path_buf(),
        |dir| config_parser::lexical_normalize(&config_dir.join(dir)),
    )
}

/// The directory of the Jest config. A config path without a directory falls
/// back to `root`.
fn jest_config_dir<'a>(parse_path: &'a Path, root: &'a Path) -> &'a Path {
    parse_path
        .parent()
        .filter(|dir| dir.is_absolute())
        .unwrap_or(root)
}

/// Resolve one setup file path. A `<rootDir>` path resolves against the Jest
/// root directory. Other paths keep the project-root behavior.
fn resolve_setup_path(entry: &str, root_dir: &Path, root: &Path) -> PathBuf {
    if let Some(rest) = entry.strip_prefix("<rootDir>") {
        return root_dir.join(rest.trim_start_matches(['/', '\\']));
    }
    root.join(entry.trim_start_matches("./"))
}

/// Mark a setup entry as used. Jest loads an entry such as
/// `test-utils/setup` from a package when no project file has that path, so
/// the package is credited.
fn push_setup_entry(entry: &str, root_dir: &Path, root: &Path, result: &mut PluginResult) {
    let path = resolve_setup_path(entry, root_dir, root);
    if config_parser::is_package_specifier(entry)
        && !crate::discover::project_read::probed_exists_if_cached(&path)
    {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(entry));
    }
    result.setup_files.push(path);
}

fn push_setup_entry_for_roots(
    entry: &str,
    root_dir: &Path,
    effective_roots: &[PathBuf],
    root: &Path,
    result: &mut PluginResult,
) {
    if entry.contains("<rootDir>") {
        for dir in effective_roots {
            push_setup_entry(entry, dir, root, result);
        }
    } else {
        push_setup_entry(entry, root_dir, root, result);
    }
}

fn push_mapper_target_for_roots(
    target: &str,
    root_dir: &Path,
    effective_roots: &[PathBuf],
    root: &Path,
    result: &mut PluginResult,
) {
    if target.contains("<rootDir>") {
        for dir in effective_roots {
            result
                .setup_files
                .push(resolve_setup_path(target, dir, root));
        }
    } else {
        result
            .setup_files
            .push(resolve_setup_path(target, root_dir, root));
    }
}

/// Extract setup files from Jest config (setupFiles, setupFilesAfterEnv, globalSetup, globalTeardown).
/// `preset_root_dir` is the root directory of the config that names a preset
/// file, when the config is that preset.
fn extract_jest_setup_files(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    preset_root_dir: Option<&Path>,
    project_root: &Path,
    result: &mut PluginResult,
) {
    if let Some(preset) = ast.string(&["preset"])
        && !preset::is_relative_preset(&preset)
    {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(&preset));
    }

    let root_dir = preset_root_dir.map_or_else(|| jest_root_dir(ast, root), Path::to_path_buf);
    let setup_arrays: Vec<Vec<String>> = ["setupFiles", "setupFilesAfterEnv"]
        .iter()
        .map(|key| ast.string_array(&[key]))
        .collect();
    let global_hooks: Vec<String> = ["globalSetup", "globalTeardown"]
        .iter()
        .filter_map(|key| ast.string(&[key]))
        .collect();
    let mapper = module_name_mapper::targets(ast);

    let needs_script_roots = preset_root_dir.is_none()
        && setup_arrays
            .iter()
            .flatten()
            .chain(global_hooks.iter())
            .chain(mapper.files.iter())
            .any(|path| path.contains("<rootDir>"));
    let effective_roots: Vec<PathBuf> = if needs_script_roots {
        test_match::effective_roots(ast.path, &root_dir, root, project_root)
            .into_iter()
            .collect()
    } else {
        vec![root_dir.clone()]
    };

    for path in setup_arrays.iter().flatten().chain(global_hooks.iter()) {
        push_setup_entry_for_roots(path, &root_dir, &effective_roots, root, result);
    }

    for target in mapper.files {
        push_mapper_target_for_roots(&target, &root_dir, &effective_roots, root, result);
    }
    result.referenced_dependencies.extend(mapper.packages);

    let test_match = ast.string_array(&["testMatch"]);
    if !test_match.is_empty() {
        result.entry_patterns.extend(test_match::rules(
            &test_match,
            ast.path,
            &root_dir,
            root,
            project_root,
        ));
    }

    if result.entry_patterns.is_empty() {
        add_test_regex_entries(&ast.string_or_array(&["testRegex"]), result);
    }
}

fn add_test_regex_entries(expressions: &[String], result: &mut PluginResult) {
    let mut needs_defaults = false;
    for regex in expressions {
        if let Some(glob) = test_regex_to_glob(regex).or_else(|| literal_suffix_glob(regex)) {
            result.push_entry_pattern(glob);
        } else {
            needs_defaults = true;
        }
    }
    // An unsupported alternative must not lose the default tests just
    // because another expression in the array translated successfully.
    if needs_defaults && !result.entry_patterns.is_empty() {
        result.extend_entry_patterns(
            DEFAULT_TEST_ENTRY_PATTERNS
                .iter()
                .copied()
                .filter(|p| *p != MOCK_ENTRY_PATTERN),
        );
    }
}

/// Glob prefix for a Jest `testRegex` directory fragment.
///
/// Jest matches `testRegex` against full file paths without anchoring at the
/// project root. A leading `/` requires a path separator before the directory
/// (`**/`), while an unanchored directory such as `test/` also matches a
/// directory suffix such as `unit-test/` (`**/*`).
fn regex_directory_anchor(raw_dir: &str) -> (&'static str, &str) {
    let had_leading_slash = raw_dir.starts_with('/');
    let directory = raw_dir.trim_start_matches('/');
    let anchor = if directory.is_empty() {
        ""
    } else if had_leading_slash {
        "**/"
    } else {
        "**/*"
    };
    (anchor, directory)
}

/// Structured conversion for `testRegex` patterns with a known test/spec
/// filename and extension, such as `\.test\.m?js$`, `test.mts$`, or
/// `src/.*\.(test|spec)\.(jsx?|tsx?)$`. The optional directory group before
/// `.*` adds no constraint because `.*` spans slashes.
fn structured_test_glob(regex: &str, literal_prefix: &str) -> Option<String> {
    let (raw_dir, pattern) = regex.split_at(literal_prefix.rfind('/').map_or(0, |index| index + 1));
    let (dir_anchor, directory) = regex_directory_anchor(raw_dir);
    let (wildcard, tail) = if let Some(tail) = pattern
        .strip_prefix("(.*?/)?.*")
        .or_else(|| pattern.strip_prefix(".*"))
    {
        ("**/*", tail)
    } else if directory.is_empty() {
        ("**/*", pattern)
    } else {
        ("", pattern)
    };
    let (name, extension) = tail.strip_suffix('$')?.rsplit_once('.')?;
    let (extension, is_module_ext) = match extension {
        "m?ts" => ("{ts,mts}", true),
        "m?js" => ("{js,mjs}", true),
        "c?ts" => ("{ts,cts}", true),
        "c?js" => ("{js,cjs}", true),
        "mts" | "mjs" | "cts" | "cjs" => (extension, true),
        "ts" | "tsx" | "js" | "jsx" => (extension, false),
        "tsx?" | "(ts|tsx)" | "(tsx|ts)" => ("{ts,tsx}", false),
        "jsx?" | "(js|jsx)" | "(jsx|js)" => ("{js,jsx}", false),
        "[jt]sx?" | "[tj]sx?" | "(jsx?|tsx?)" | "(tsx?|jsx?)" | "(js|jsx|ts|tsx)"
        | "(ts|tsx|js|jsx)" => ("{ts,tsx,js,jsx}", false),
        "(js|ts)" | "(ts|js)" => ("{js,ts}", false),
        _ => return None,
    };
    if directory.is_empty() && !is_module_ext {
        return None;
    }
    let (name, separator) = name
        .strip_suffix('\\')
        .map_or((name, "?"), |stem| (stem, "."));
    let (name, dot) = name
        .strip_prefix(r"\.")
        .map_or((name, ""), |stem| (stem, "."));
    let name = match name {
        "(test|spec)" | "(spec|test)" => "{test,spec}",
        "test" | "spec" => name,
        _ => return None,
    };
    Some(format!(
        "{dir_anchor}{directory}{wildcard}{dot}{name}{separator}{extension}"
    ))
}

/// Best-effort conversion of a Jest `testRegex` to a glob pattern.
///
/// Jest matches `testRegex` against full file paths without anchoring at the
/// project root. A leading `/` is stripped and mapped to `**/`, while an
/// unanchored directory prefix is mapped to `**/*`. Returns `None` when the
/// filename or extension pattern is not understood, so callers fall back to
/// Jest's default test patterns.
///
/// Handles common patterns like:
/// - `"src/.*\\.test\\.ts$"` -> `"**/*src/**/*.test.ts"`
/// - `"/__tests__/.*\\.test\\.ts$"` -> `"**/__tests__/**/*.test.ts"`
/// - `".*\\.(test|spec)\\.tsx?$"` -> `None` (stays as defaults)
fn test_regex_to_glob(regex: &str) -> Option<String> {
    let meta_chars = ['.', '*', '+', '?', '(', '[', '|', '^', '$', '{', '\\'];
    let prefix_end = regex
        .find(|c: char| meta_chars.contains(&c))
        .unwrap_or(regex.len());
    let prefix = &regex[..prefix_end];

    if let Some(glob) = structured_test_glob(regex, prefix) {
        return Some(glob);
    }

    let (dir_anchor, dir_prefix) = regex_directory_anchor(prefix);
    if dir_prefix.is_empty() || !dir_prefix.ends_with('/') {
        return None;
    }

    let glob = literal_suffix_glob(&regex[prefix_end..])?;
    Some(format!("{dir_anchor}{dir_prefix}{glob}"))
}

/// Glob for a `testRegex` that is only a literal file suffix such as
/// `\\.integration-spec\\.ts$` or `.*\\.spec\\.ts$`, mapping to
/// `**/*.integration-spec.ts` or `**/*.spec.ts`. Returns `None` when the
/// suffix contains other regex metacharacters.
fn literal_suffix_glob(regex: &str) -> Option<String> {
    let tail = regex
        .strip_prefix(".*")
        .unwrap_or(regex)
        .strip_suffix('$')?;
    let segments: Vec<&str> = tail.strip_prefix("\\.")?.split("\\.").collect();
    let literal = |segment: &&str| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if segments.len() < 2 || !segments.iter().all(literal) {
        return None;
    }
    Some(format!("**/*.{}", segments.join(".")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project root that is absolute on every platform. `/project` has no
    /// drive letter, so it is not absolute on Windows, and the plugin then
    /// does not use the config directory for `<rootDir>`.
    fn absolute_project_root() -> PathBuf {
        std::env::temp_dir().join("fallow-jest-project")
    }

    #[test]
    fn resolve_config_module_name_mapper_credits_only_single_root_dir_files() {
        let source = r#"
            module.exports = {
                rootDir: "..",
                moduleNameMapper: {
                    "^inquirer$": "<rootDir>/mocks/inquirer.js",
                    "^prompts$": ["./local.js", "<rootDir>/mocks/prompts"],
                    "^@/(.*)$": "<rootDir>/src/$1",
                    "\\.css$": "identity-obj-proxy"
                }
            };
        "#;
        let root = absolute_project_root();
        let result = JestPlugin.resolve_fixture(&root.join("config/jest.config.js"), source, &root);
        assert_eq!(
            result.setup_files,
            vec![root.join("mocks/inquirer.js"), root.join("mocks/prompts")]
        );
    }

    #[test]
    fn resolve_config_root_dir_token_uses_the_root_dir_option() {
        // Kibana layout: a nested config sets `rootDir` to the repository
        // root and names its setup file from there.
        let source = r#"
            module.exports = {
                rootDir: "../../..",
                setupFilesAfterEnv: ["<rootDir>/src/packages/pkg/setup_test.ts"],
                globalSetup: "<rootDir>/src/packages/pkg/global_setup.ts"
            };
        "#;
        let root = absolute_project_root();
        let result = JestPlugin.resolve_fixture(
            &root.join("src/packages/pkg/jest.config.js"),
            source,
            &root,
        );
        assert!(
            result
                .setup_files
                .contains(&root.join("src/packages/pkg/setup_test.ts")),
            "setup files: {:?}",
            result.setup_files
        );
        assert!(
            result
                .setup_files
                .contains(&root.join("src/packages/pkg/global_setup.ts"))
        );
    }

    #[test]
    fn resolve_config_inline_project_root_dir_token_uses_the_project_root_dir() {
        // Jest gives an inline project the directory of the parent config as
        // its default `rootDir`, not the `rootDir` option of the parent. A
        // `<rootDir>` value in the project resolves against that directory.
        // Fallow also resolves a plain relative value there.
        let source = r#"
            module.exports = {
                rootDir: "../..",
                projects: [
                    {
                        rootDir: "<rootDir>/pkg-a",
                        setupFiles: ["<rootDir>/setup.ts"]
                    },
                    {
                        rootDir: "pkg-b",
                        globalTeardown: "<rootDir>/teardown.ts"
                    },
                    {
                        setupFilesAfterEnv: ["<rootDir>/after.ts", "./plain.ts"],
                        globalSetup: "<rootDir>/global.ts"
                    }
                ]
            };
        "#;
        let root = absolute_project_root();
        let result =
            JestPlugin.resolve_fixture(&root.join("apps/web/jest.config.js"), source, &root);
        let mut setup_files = result.setup_files;
        setup_files.sort();
        assert_eq!(
            setup_files,
            [
                "apps/web/after.ts",
                "apps/web/global.ts",
                "apps/web/pkg-a/setup.ts",
                "apps/web/pkg-b/teardown.ts",
                "plain.ts",
            ]
            .map(|rel| root.join(rel))
        );
    }

    fn write_jest_child(dir: &Path, preset: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("jest.config.js"),
            format!(r#"module.exports = {{ preset: "{preset}" }};"#),
        )
        .unwrap();
    }

    #[test]
    fn resolve_config_string_projects_root_dir_token_uses_the_root_dir_option() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_jest_child(&root.join("apps/web/packages/a"), "preset-config-dir");
        write_jest_child(&root.join("packages/b"), "preset-root-dir-option");

        let default_source = r#"module.exports = { projects: ["<rootDir>/packages/*"] };"#;
        let default_path = root.join("apps/web/jest.config.js");
        let result = JestPlugin.resolve_fixture(&default_path, default_source, root);
        assert_eq!(result.referenced_dependencies, ["preset-config-dir"]);

        let option_source =
            r#"module.exports = { rootDir: "../..", projects: ["<rootDir>/packages/*"] };"#;
        let option_path = root.join("apps/other/jest.config.js");
        let result = JestPlugin.resolve_fixture(&option_path, option_source, root);
        assert_eq!(result.referenced_dependencies, ["preset-root-dir-option"]);
    }

    #[test]
    fn resolve_config_global_setup_teardown() {
        let source = r#"
            module.exports = {
                globalSetup: "./test/global-setup.ts",
                globalTeardown: "./test/global-teardown.ts"
            };
        "#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .setup_files
                .contains(&std::path::PathBuf::from("/project/test/global-setup.ts"))
        );
        assert!(result.setup_files.contains(&std::path::PathBuf::from(
            "/project/test/global-teardown.ts"
        )));
    }

    #[test]
    fn resolve_config_watch_plugins() {
        let source = r#"
            module.exports = {
                watchPlugins: [
                    "jest-watch-typeahead/filename",
                    "jest-watch-typeahead/testname"
                ]
            };
        "#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"jest-watch-typeahead".to_string()));
    }

    #[test]
    fn resolve_config_resolver() {
        let source = r#"module.exports = { resolver: "jest-resolver-enhanced" };"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"jest-resolver-enhanced".to_string())
        );
    }

    #[test]
    fn resolve_config_resolver_relative_not_added() {
        let source = r#"module.exports = { resolver: "./custom-resolver.js" };"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            !result
                .referenced_dependencies
                .iter()
                .any(|d| d.contains("custom-resolver"))
        );
    }

    #[test]
    fn resolve_config_snapshot_serializers() {
        let source = r#"
            module.exports = {
                snapshotSerializers: ["enzyme-to-json/serializer"]
            };
        "#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"enzyme-to-json".to_string())
        );
    }

    #[test]
    fn resolve_config_test_runner_builtin() {
        let source = r#"module.exports = { testRunner: "jest-circus/runner" };"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            !result
                .referenced_dependencies
                .iter()
                .any(|d| d.contains("jest-circus"))
        );
    }

    #[test]
    fn resolve_config_custom_runner() {
        let source = r#"module.exports = { runner: "jest-runner-eslint" };"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"jest-runner-eslint".to_string())
        );
    }

    #[test]
    fn resolve_config_json() {
        let source = r#"{"preset": "ts-jest", "testEnvironment": "jsdom"}"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string())
        );
    }

    #[test]
    fn mixed_test_regex_array_keeps_defaults_for_an_untranslated_expression() {
        let mut result = PluginResult::default();
        add_test_regex_entries(
            &[r".*\.test\.mjs$".into(), r".*\.(test|spec)\.tsx?$".into()],
            &mut result,
        );
        assert!(super::super::entry_rules_match(&result, "index.test.mjs"));
        assert!(super::super::entry_rules_match(&result, "index.spec.tsx"));
        assert!(!super::super::entry_rules_match(&result, "helper.mjs"));
    }

    #[test]
    fn test_regex_without_directory_prefix() {
        assert_eq!(
            test_regex_to_glob(r".*\.test\.ts$"),
            None,
            "a plain suffix without a directory goes to literal_suffix_glob"
        );
    }

    #[test]
    fn test_regex_literal_suffix_outside_default_names() {
        assert_eq!(
            literal_suffix_glob(r".*\.integration-spec\.ts$"),
            Some("**/*.integration-spec.ts".to_string())
        );
        assert_eq!(
            literal_suffix_glob(r"\.e2e-spec\.ts$"),
            Some("**/*.e2e-spec.ts".to_string())
        );
    }

    #[test]
    fn test_regex_with_prefix_keeps_the_literal_suffix() {
        assert_eq!(
            test_regex_to_glob(r"test/integration/secure/.*\.integration-spec\.ts$"),
            Some("**/*test/integration/secure/**/*.integration-spec.ts".to_string())
        );
    }

    #[test]
    fn test_regex_prefix_without_a_trailing_slash_gives_no_glob() {
        assert_eq!(test_regex_to_glob(r"test/helper\.int\.ts$"), None);
    }

    #[test]
    fn test_regex_literal_suffix_keeps_the_extension() {
        assert_eq!(
            literal_suffix_glob(r".*\.spec\.ts$").as_deref(),
            Some("**/*.spec.ts")
        );
        assert_eq!(literal_suffix_glob(r".*\.(test|spec)\.tsx?$"), None);
    }

    #[test]
    fn test_regex_fixed_module_name_stays_in_its_directory() {
        assert_eq!(
            test_regex_to_glob(r"unit/(test|spec)\.mts$").as_deref(),
            Some("**/*unit/{test,spec}.mts")
        );
        assert_eq!(
            test_regex_to_glob(r"unit/test\.cts$").as_deref(),
            Some("**/*unit/test.cts")
        );
        assert_eq!(
            test_regex_to_glob(r"src/(test|spec)\.ts$").as_deref(),
            Some("**/*src/{test,spec}.ts")
        );
    }

    #[test]
    fn test_regex_unanchored_directories_and_unknown_filename_patterns() {
        assert_eq!(
            test_regex_to_glob(r"/__tests__/.*\.test\.ts$").as_deref(),
            Some("**/__tests__/**/*.test.ts")
        );
        assert_eq!(
            test_regex_to_glob(r"__tests__/.*\.test\.ts$").as_deref(),
            Some("**/*__tests__/**/*.test.ts")
        );
        assert_eq!(
            test_regex_to_glob(r"/test/.*\.test.m?ts$").as_deref(),
            Some("**/test/**/*.test?{ts,mts}")
        );
        assert_eq!(
            test_regex_to_glob(r"src/.*\.(test|spec)\.(jsx?|tsx?)$").as_deref(),
            Some("**/*src/**/*.{test,spec}.{ts,tsx,js,jsx}")
        );
        assert_eq!(
            test_regex_to_glob(r"src/.*\.(test|spec)\.tsx$").as_deref(),
            Some("**/*src/**/*.{test,spec}.tsx")
        );
        assert_eq!(
            test_regex_to_glob(r"src/.*\.(test|spec)\.jsx$").as_deref(),
            Some("**/*src/**/*.{test,spec}.jsx")
        );
        assert_eq!(
            test_regex_to_glob(r"src/.*\.test\.ts$|lib/.*\.test\.ts$"),
            None
        );
        assert_eq!(test_regex_to_glob(r"__tests__/.*\.ts$"), None);
        assert_eq!(test_regex_to_glob(r"/__tests__/.*\.ts$"), None);
    }

    #[test]
    fn test_regex_array_handles_exact_extensions_alternation_and_suffix_dirs() {
        let mut mixed_ext = PluginResult::default();
        add_test_regex_entries(
            &[r"src/.*\.(test|spec)\.(jsx?|tsx?)$".into()],
            &mut mixed_ext,
        );
        assert!(super::super::entry_rules_match(&mixed_ext, "src/a.test.js"));
        assert!(super::super::entry_rules_match(
            &mixed_ext,
            "src/a.spec.jsx"
        ));
        assert!(super::super::entry_rules_match(&mixed_ext, "src/a.test.ts"));
        assert!(super::super::entry_rules_match(
            &mixed_ext,
            "src/a.spec.tsx"
        ));

        let mut tsx_only = PluginResult::default();
        add_test_regex_entries(&[r"src/.*\.(test|spec)\.tsx$".into()], &mut tsx_only);
        assert!(super::super::entry_rules_match(&tsx_only, "src/a.test.tsx"));
        assert!(!super::super::entry_rules_match(&tsx_only, "src/a.test.ts"));

        let mut jsx_only = PluginResult::default();
        add_test_regex_entries(&[r"src/.*\.(test|spec)\.jsx$".into()], &mut jsx_only);
        assert!(super::super::entry_rules_match(&jsx_only, "src/a.spec.jsx"));
        assert!(!super::super::entry_rules_match(&jsx_only, "src/a.spec.js"));

        let mut top_level_alt = PluginResult::default();
        add_test_regex_entries(
            &[
                r"src/.*\.test\.ts$|lib/.*\.test\.ts$".into(),
                r"test/.*\.test\.ts$".into(),
            ],
            &mut top_level_alt,
        );
        assert!(super::super::entry_rules_match(
            &top_level_alt,
            "lib/a.test.ts"
        ));
        assert!(super::super::entry_rules_match(
            &top_level_alt,
            "unit-test/a.test.ts"
        ));
    }

    #[test]
    fn test_regex_array_with_unrecognised_filename_pattern_keeps_defaults() {
        let mut result = PluginResult::default();
        add_test_regex_entries(
            &[r"__tests__/.*\.ts$".into(), r"test/.*\.test.m?ts$".into()],
            &mut result,
        );
        assert!(super::super::entry_rules_match(
            &result,
            "__tests__/plain.ts"
        ));
        assert!(super::super::entry_rules_match(
            &result,
            "src/__tests__/nested.ts"
        ));
        assert!(super::super::entry_rules_match(
            &result,
            "test/prepare.test.mts"
        ));
        assert!(!super::super::entry_rules_match(&result, "src/helper.ts"));
    }

    #[test]
    fn test_regex_tsx_extension() {
        assert_eq!(
            test_regex_to_glob(r"src/.*\.test\.tsx?$"),
            Some("**/*src/**/*.test.{ts,tsx}".to_string())
        );
    }

    #[test]
    fn test_regex_test_or_spec() {
        assert_eq!(
            test_regex_to_glob(r"src/.*(test|spec)\.ts$"),
            Some("**/*src/**/*{test,spec}.ts".to_string())
        );
    }

    #[test]
    fn resolve_config_test_regex_replaces_defaults() {
        let source =
            r#"{"testRegex": "src/.*\\.test\\.ts$", "transform": {"^.+\\.tsx?$": "ts-jest"}}"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result.replace_entry_patterns,
            "testRegex with directory prefix should trigger replacement"
        );
        assert_eq!(
            result.entry_patterns,
            vec!["**/*src/**/*.test.ts", MOCK_ENTRY_PATTERN]
        );
    }

    #[test]
    fn resolve_config_literal_suffix_test_regex_is_an_entry_pattern() {
        let source = r#"{"testRegex": ".*\\.integration-spec\\.ts$"}"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest-integration.config.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(result.replace_entry_patterns);
        assert!(result.accumulate_config_entry_patterns);
        assert_eq!(
            result.entry_patterns,
            vec!["**/*.integration-spec.ts", MOCK_ENTRY_PATTERN]
        );
    }

    #[test]
    fn resolve_config_without_test_settings_contributes_the_defaults() {
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.json"),
            r#"{"transform": {}}"#,
            std::path::Path::new("/project"),
        );
        assert!(result.replace_entry_patterns);
        assert!(result.accumulate_config_entry_patterns);
        assert_eq!(result.entry_patterns, DEFAULT_TEST_ENTRY_PATTERNS);
    }

    #[test]
    fn resolve_config_json_transform_object_values() {
        let source = r#"{"transform": {"^.+\\.tsx?$": "ts-jest"}}"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.json"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "should extract transform values from object"
        );
    }

    /// `<rootDir>/packages/*` should expand to every package directory and
    /// pick up each child's `jest.config.*` so the children's deps are credited.
    #[test]
    fn resolve_config_projects_directory_glob() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let pkg_a = root.join("packages/a");
        let pkg_b = root.join("packages/b");
        fs::create_dir_all(&pkg_a).unwrap();
        fs::create_dir_all(&pkg_b).unwrap();
        fs::write(
            pkg_a.join("jest.config.js"),
            r#"module.exports = { preset: "ts-jest" };"#,
        )
        .unwrap();
        fs::write(
            pkg_b.join("jest.config.js"),
            r#"module.exports = { preset: "babel-jest" };"#,
        )
        .unwrap();

        let parent_source = r#"module.exports = { projects: ["<rootDir>/packages/*"] };"#;
        let parent_path = root.join("jest.config.js");
        fs::write(&parent_path, parent_source).unwrap();

        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "child a's preset must be credited, got: {:?}",
            result.referenced_dependencies,
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"babel-jest".to_string()),
            "child b's preset must be credited, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// `<rootDir>/packages/*/jest.config.ts` (file-shaped glob) should still
    /// expand and recurse into every match.
    #[test]
    fn resolve_config_projects_file_glob() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg_a = root.join("packages/a");
        fs::create_dir_all(&pkg_a).unwrap();
        fs::write(
            pkg_a.join("jest.config.ts"),
            r#"export default { reporters: ["jest-junit"] };"#,
        )
        .unwrap();

        let parent_source =
            r#"module.exports = { projects: ["<rootDir>/packages/*/jest.config.ts"] };"#;
        let parent_path = root.join("jest.config.js");
        fs::write(&parent_path, parent_source).unwrap();

        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"jest-junit".to_string()),
            "child reporter must be credited, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A directory glob that matches a package without a jest config must
    /// not crash and must not affect parent-config extraction.
    #[test]
    fn resolve_config_projects_missing_child_config_ignored() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg = root.join("packages/empty");
        fs::create_dir_all(&pkg).unwrap();

        let parent_source =
            r#"module.exports = { projects: ["<rootDir>/packages/*"], preset: "ts-jest" };"#;
        let parent_path = root.join("jest.config.js");
        fs::write(&parent_path, parent_source).unwrap();

        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "parent's own preset must still be credited",
        );
    }

    /// Two configs that reference each other must terminate after both are
    /// parsed once. Both presets get credited; the cycle does not loop.
    #[test]
    fn resolve_config_projects_cycle_guard() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a_dir = root.join("a");
        let b_dir = root.join("b");
        fs::create_dir_all(&a_dir).unwrap();
        fs::create_dir_all(&b_dir).unwrap();
        let a_path = a_dir.join("jest.config.js");
        let b_path = b_dir.join("jest.config.js");

        fs::write(
            &a_path,
            format!(
                r#"module.exports = {{ projects: ["{}"], preset: "ts-jest" }};"#,
                b_path.to_string_lossy().replace('\\', "/"),
            ),
        )
        .unwrap();
        fs::write(
            &b_path,
            format!(
                r#"module.exports = {{ projects: ["{}"], preset: "babel-jest" }};"#,
                a_path.to_string_lossy().replace('\\', "/"),
            ),
        )
        .unwrap();

        let plugin = JestPlugin;
        let source_a = std::fs::read_to_string(&a_path).unwrap();
        let result = plugin.resolve_fixture(&a_path, &source_a, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"babel-jest".to_string()),
        );
    }

    /// A child config's `testMatch` / `replace_entry_patterns` must NOT bleed
    /// into the parent's result. Jest scopes those flags per-project; if they
    /// propagated, a narrow `testMatch` in one package would silently drop
    /// every other package's tests from the parent's entry-point list.
    #[test]
    fn resolve_config_projects_child_entry_patterns_do_not_leak_to_parent() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg = root.join("packages/a");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(
            pkg.join("jest.config.js"),
            r#"module.exports = { testMatch: ["src/**/only-here.test.ts"], preset: "ts-jest" };"#,
        )
        .unwrap();

        let parent_source = r#"module.exports = { projects: ["<rootDir>/packages/*"] };"#;
        let parent_path = root.join("jest.config.js");
        fs::write(&parent_path, parent_source).unwrap();

        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(&parent_path, parent_source, root);

        assert_eq!(
            result.entry_patterns, DEFAULT_TEST_ENTRY_PATTERNS,
            "the parent contributes only the defaults, not the child's testMatch",
        );
        assert!(
            !result
                .entry_patterns
                .iter()
                .any(|p| p.pattern == "src/**/only-here.test.ts"),
            "child's testMatch entry pattern must NOT appear in the parent's entry list, got: {:?}",
            result.entry_patterns,
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "child's preset must still be credited via the merge",
        );
    }

    /// Metadata-only inline `ProjectConfig` fields (`displayName`,
    /// `rootDir`, etc.) must not pollute referenced deps. String entries
    /// pointing at a non-existent root resolve to no child configs and
    /// must not crash.
    #[test]
    fn resolve_config_projects_metadata_only_inline_object_no_deps() {
        let source =
            r#"module.exports = { projects: [{ displayName: "foo" }, "<rootDir>/packages/a"] };"#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/tmp/fallow-jest-projects-nonexistent-zzz"),
        );
        assert!(
            result.referenced_dependencies.is_empty(),
            "metadata-only field must not be credited as a dep, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// Inline `ProjectConfig` objects must credit their package-typed
    /// fields (preset, runner, testRunner, testEnvironment, etc.) and
    /// setup files just like a standalone child config would.
    #[test]
    fn resolve_config_projects_inline_object_credits_dependencies() {
        let source = r#"
            module.exports = {
                projects: [
                    { preset: "ts-jest", runner: "jest-runner-eslint" },
                    {
                        displayName: "browser",
                        testEnvironment: "jest-environment-puppeteer",
                        snapshotSerializers: ["enzyme-to-json/serializer"],
                        reporters: ["default", "jest-junit"]
                    },
                    {
                        setupFiles: ["./setup-browser.ts"],
                        globalSetup: "./global-setup.ts"
                    }
                ]
            };
        "#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"ts-jest".to_string()),
            "preset must be credited, got: {deps:?}",
        );
        assert!(
            deps.contains(&"jest-runner-eslint".to_string()),
            "custom runner must be credited, got: {deps:?}",
        );
        assert!(
            deps.contains(&"jest-environment-puppeteer".to_string()),
            "testEnvironment must surface as a dep, got: {deps:?}",
        );
        assert!(
            deps.contains(&"enzyme-to-json".to_string()),
            "snapshotSerializer package must be credited, got: {deps:?}",
        );
        assert!(
            deps.contains(&"jest-junit".to_string()),
            "non-builtin reporter must be credited, got: {deps:?}",
        );
        assert!(
            !deps.iter().any(|d| d == "default"),
            "builtin reporter `default` must not be credited as a dep, got: {deps:?}",
        );
        assert!(
            result
                .setup_files
                .contains(&std::path::PathBuf::from("/project/setup-browser.ts")),
            "inline setupFiles must be added to result.setup_files, got: {:?}",
            result.setup_files,
        );
        assert!(
            result
                .setup_files
                .contains(&std::path::PathBuf::from("/project/global-setup.ts")),
            "inline globalSetup must be added to result.setup_files, got: {:?}",
            result.setup_files,
        );
    }

    /// Built-in test runners and environments must NOT be credited as
    /// referenced deps even when they appear inside an inline ProjectConfig.
    #[test]
    fn resolve_config_projects_inline_object_filters_builtins() {
        let source = r#"
            module.exports = {
                projects: [
                    { testRunner: "jest-circus", testEnvironment: "node", runner: "jest-runner" }
                ]
            };
        "#;
        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("jest.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            !result
                .referenced_dependencies
                .iter()
                .any(|d| d.contains("jest-circus") || d.contains("jest-runner") || d == "node"),
            "built-in testRunner / runner / testEnvironment must not be credited, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A monorepo where each package keeps its Jest config under
    /// `package.json#jest` (instead of a dedicated `jest.config.*` file)
    /// must still have its child deps credited when the parent uses a
    /// directory-shaped `projects` glob.
    #[test]
    fn resolve_config_projects_directory_glob_picks_up_package_json_jest_key() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let pkg = root.join("packages/a");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(
            pkg.join("package.json"),
            r#"{ "name": "a", "jest": { "preset": "ts-jest" } }"#,
        )
        .unwrap();

        let parent_source = r#"module.exports = { projects: ["<rootDir>/packages/*"] };"#;
        let parent_path = root.join("jest.config.js");
        fs::write(&parent_path, parent_source).unwrap();

        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "preset from package.json#jest must be credited, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A directory entry whose `package.json` has no `jest` key must be
    /// treated as having no child config (silently skipped, not an error).
    #[test]
    fn resolve_config_projects_package_json_without_jest_key_skipped() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pkg = root.join("packages/a");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("package.json"), r#"{ "name": "a" }"#).unwrap();

        let parent_source =
            r#"module.exports = { projects: ["<rootDir>/packages/*"], preset: "ts-jest" };"#;
        let parent_path = root.join("jest.config.js");
        fs::write(&parent_path, parent_source).unwrap();

        let plugin = JestPlugin;
        let result = plugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
        );
        assert_eq!(
            result.referenced_dependencies.len(),
            1,
            "no extra deps should be credited from a package.json with no jest key, got: {:?}",
            result.referenced_dependencies,
        );
    }

    #[test]
    fn typescript_config_credits_the_loader_that_the_pragma_names() {
        let source = "/** @jest-config-loader esbuild-register */\nexport default {};";
        assert_eq!(
            ts_config_loader(Path::new("/project/jest.config.ts"), source),
            Some("esbuild-register".to_string())
        );
    }

    #[test]
    fn loader_options_pragma_does_not_name_the_loader() {
        let source =
            "/** @jest-config-loader-options {\"transpileOnly\": true} */\nexport default {};";
        assert_eq!(
            ts_config_loader(Path::new("/project/jest.config.ts"), source),
            Some("ts-node".to_string())
        );
    }

    #[test]
    fn javascript_config_needs_no_loader() {
        assert_eq!(
            ts_config_loader(Path::new("/project/jest.config.js"), "module.exports = {};"),
            None
        );
    }

    #[test]
    fn resolve_config_credits_the_typescript_config_loader() {
        let result = JestPlugin.resolve_fixture(
            Path::new("/project/jest.config.ts"),
            "export default { testEnvironment: 'node' };",
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .iter()
                .any(|dep| dep == "ts-node"),
            "jest.config.ts must credit ts-node, got: {:?}",
            result.referenced_dependencies,
        );
    }

    fn write_preset_config(dir: &Path, preset: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("jest.config.js"),
            format!(r#"module.exports = {{ preset: "{preset}" }};"#),
        )
        .unwrap();
    }

    /// A `projects` entry that names a config outside the project root is not
    /// read: absolute paths, `..` segments, and a `.*` segment that the glob
    /// matcher also matches against `..`.
    #[test]
    fn resolve_config_projects_outside_root_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        write_preset_config(&outside.join("a"), "outside-preset");
        std::fs::create_dir_all(outside.join("b")).unwrap();
        std::fs::write(
            outside.join("b/package.json"),
            r#"{ "jest": { "preset": "outside-pkg" } }"#,
        )
        .unwrap();
        std::fs::create_dir_all(&root).unwrap();

        let absolute = format!("{}/*", outside.display()).replace('\\', "/");
        let parent_source = format!(
            r#"module.exports = {{ projects: ["../outside/*", "{absolute}", ".*/outside/*", "<rootDir>/../outside/a"] }};"#
        );
        let parent_path = root.join("jest.config.js");
        std::fs::write(&parent_path, &parent_source).unwrap();

        let result = JestPlugin.resolve_fixture(&parent_path, &parent_source, &root);

        for preset in ["outside-preset", "outside-pkg"] {
            assert!(
                !result.referenced_dependencies.contains(&preset.to_string()),
                "a config outside the project root must not be read, got: {:?}",
                result.referenced_dependencies,
            );
        }
    }

    /// A symlink inside the project root that points to a directory outside it
    /// does not make that directory's config readable.
    #[cfg(unix)]
    #[test]
    fn resolve_config_projects_symlink_outside_root_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        write_preset_config(&outside, "outside-preset");
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

        let parent_source = r#"module.exports = { projects: ["<rootDir>/link", "<rootDir>/*"] };"#;
        let parent_path = root.join("jest.config.js");
        std::fs::write(&parent_path, parent_source).unwrap();

        let result = JestPlugin.resolve_fixture(&parent_path, parent_source, &root);

        assert!(
            !result
                .referenced_dependencies
                .contains(&"outside-preset".to_string()),
            "a symlink to a config outside the project root must not be read, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// `<rootDir>/../packages/*` from a config in a subdirectory stays inside
    /// the project root and is still followed.
    #[test]
    fn resolve_config_projects_parent_segment_inside_root_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_preset_config(&root.join("packages/a"), "ts-jest");
        std::fs::create_dir_all(root.join("config")).unwrap();

        let parent_source = r#"module.exports = { projects: ["<rootDir>/../packages/*"] };"#;
        let parent_path = root.join("config/jest.config.js");
        std::fs::write(&parent_path, parent_source).unwrap();

        let result = JestPlugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "an in-root `..` project must be followed, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A workspace package config can name a sibling package. The sibling is
    /// outside the workspace root but inside the project root.
    #[test]
    fn resolve_config_projects_workspace_sibling_inside_project_root_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let web = root.join("packages/web");
        write_preset_config(&root.join("packages/shared"), "ts-jest");
        std::fs::create_dir_all(&web).unwrap();

        let parent_source = r#"module.exports = { projects: ["<rootDir>/../shared"] };"#;
        let parent_path = web.join("jest.config.js");
        std::fs::write(&parent_path, parent_source).unwrap();

        let result = JestPlugin.resolve_project_fixture(&parent_path, parent_source, &web, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "a sibling inside the project root must be followed, got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A `.*` segment still matches a dot directory inside the project root.
    #[test]
    fn resolve_config_projects_dot_wildcard_matches_dot_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_preset_config(&root.join(".jest/a"), "ts-jest");

        let parent_source = r#"module.exports = { projects: ["<rootDir>/.*/a"] };"#;
        let parent_path = root.join("jest.config.js");
        std::fs::write(&parent_path, parent_source).unwrap();

        let result = JestPlugin.resolve_fixture(&parent_path, parent_source, root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A glob character in the path of the project root is not glob syntax.
    #[test]
    fn resolve_config_projects_root_path_with_glob_characters_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work{team}[1]");
        write_preset_config(&root.join("packages/a"), "ts-jest");

        let parent_source = r#"module.exports = { projects: ["<rootDir>/packages/*"] };"#;
        let parent_path = root.join("jest.config.js");
        std::fs::write(&parent_path, parent_source).unwrap();

        let result = JestPlugin.resolve_fixture(&parent_path, parent_source, &root);

        assert!(
            result
                .referenced_dependencies
                .contains(&"ts-jest".to_string()),
            "got: {:?}",
            result.referenced_dependencies,
        );
    }

    /// A `package.json` that links to a device has no `jest` key.
    #[test]
    #[cfg(unix)]
    fn a_package_json_that_links_to_a_device_has_no_jest_key() {
        let dir = tempfile::tempdir().expect("temp dir");
        let manifest = dir.path().join("package.json");
        std::os::unix::fs::symlink("/dev/zero", &manifest).expect("link");
        assert!(!package_json_has_jest_key(&manifest, dir.path()));
    }
}
