//! The files that a `tsc -p <project>`, `tsc -b`, or `tsc --noEmit` script
//! type-checks.
//!
//! A package script such as `tsc -p test/types` type-checks the files that
//! the `include` and `files` of `test/types/tsconfig.json` select. A type
//! test has no importer: the compiler is its only consumer. These files are
//! entry points of the package.
//!
//! For a project below the package root, the rule applies when the project
//! checks its own files in place:
//!
//! - The config directory is not a regular package. A directory with a named
//!   `package.json` has its own entry points, as in `tsc -b packages/a`. A
//!   manifest without a `name`, such as `{ "type": "commonjs" }`, only sets
//!   the module format of the directory. A private manifest without runtime
//!   entry points inside a dedicated type-test directory (such as `dts-test`,
//!   `test-d`, or `types-test`) still qualifies.
//! - The project does not build output. A project with an `outDir`, or
//!   with `composite`, `declaration` or `emitDeclarationOnly`, builds the
//!   package. Its files reach the package through the entry points of the
//!   build output.
//! - Every pattern and file stays inside the config directory. A project
//!   that also includes `../shared` or `../src` type-checks a part of the
//!   package source, as in `tsc -p src/node`. Fallow analyzes its files as
//!   ordinary source. An entry point would make all of their exports public.
//!   A type test in such a project needs an importer or its own project.
//!
//! For a config in the package root (such as `tsconfig.test.json` or
//! `tsconfig.json` invoked by `tsc --noEmit`), only narrow type-test patterns
//! become entry points so ordinary package source files are never exempted:
//!
//! - Explicit `.test-d.*` patterns and files stay as written.
//! - Dedicated type-test directory patterns (such as `test/types/**/*` or
//!   `test-d/**/*`) qualify when the project does not build output.
//! - Broader includes (such as `src`, `test`, or `**/*`) narrow to
//!   `*.test-d.{ts,tsx,mts,cts}` under those directories while keeping the
//!   config `exclude` patterns.
//!
//! A project that stays in its config directory can still hold program
//! source, such as `tsc -p scripts` over a release script that imports a
//! helper file. Each entry rule of the project is therefore
//! [`PathRule::fixture_like`]: a project file that a module from outside the
//! project imports by name is a module of the program, and its exports need
//! an importer (issue #5673). A type test that only another type test
//! imports keeps public exports, as a fixture file does.

use std::path::Path;

use fallow_config::{MergedTsconfig, TsconfigFileSet};

use super::config_parser::{lexical_normalize, path_to_config_string};
use super::{PathRule, PluginResult};
use crate::scripts::TscEmitOverride;

/// Required suffix glob for `.test-d.*` TypeScript declaration tests.
const TEST_D_REQUIRED_GLOB: &str = "**/*.test-d.{ts,tsx,mts,cts}";

/// The binaries of the TypeScript compiler: `tsc`, the native preview
/// `tsgo`, and the native port `tsrs`. A script that runs one of them names
/// its project with `-p`, `-b`, or an implicit `--noEmit`.
pub const COMPILER_BINARIES: &[&str] = &["tsc", "tsgo", "tsrs"];

/// The extensions that the compiler selects for a pattern without an
/// extension, such as `**/*`.
const TS_EXTENSIONS: &str = "ts,tsx,mts,cts";

/// The extensions that the compiler also selects with `allowJs`.
const JS_EXTENSIONS: &str = "js,jsx,mjs,cjs";

/// The `include` that the compiler uses when a config sets neither `include`
/// nor `files`.
const DEFAULT_INCLUDE: &str = "**/*";

/// Directory names that identify a dedicated type-test package or folder.
const TYPE_TEST_DIR_NAMES: &[&str] = &[
    "dts-test",
    "dts-tests",
    "test-d",
    "type-test",
    "type-tests",
    "types-test",
    "types-tests",
    "__type-tests__",
];

/// Package manifest fields that declare runtime entry points.
const RUNTIME_MANIFEST_FIELDS: &[&str] = &["main", "module", "exports", "bin", "browser"];

/// Add the files that the project of `merged` selects as entry patterns
/// relative to `root`, the directory that the script runs in.
pub(super) fn add_project_entries(
    merged: &MergedTsconfig,
    root: &Path,
    emit_override: TscEmitOverride,
    result: &mut PluginResult,
) {
    let root = lexical_normalize(root);
    let config_dir = lexical_normalize(merged.config_dir());
    if !config_dir.starts_with(&root) {
        return;
    }
    let scope = ProjectScope {
        root: &root,
        config_dir: &config_dir,
    };
    if config_dir == root {
        if !builds_output(merged, emit_override)
            && is_dedicated_type_test_package(&config_dir, &root)
        {
            add_nested_project_entries(merged, &scope, result);
        } else {
            add_root_type_test_entries(merged, &scope, emit_override, result);
        }
        return;
    }
    if (is_named_package(&config_dir, &root) && !is_dedicated_type_test_package(&config_dir, &root))
        || builds_output(merged, emit_override)
    {
        return;
    }
    add_nested_project_entries(merged, &scope, result);
}

fn add_nested_project_entries(
    merged: &MergedTsconfig,
    scope: &ProjectScope<'_>,
    result: &mut PluginResult,
) {
    let excludes = collect_excludes(merged, scope);
    let files = merged.file_set(TsconfigFileSet::Files);
    let includes = collect_includes(merged, scope.config_dir, files.is_some());
    let extensions = project_extensions(merged);
    let Some(include_globs) = includes
        .iter()
        .map(|(base, pattern)| scope.include_glob(base, pattern, &extensions))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let file_paths = match &files {
        Some(files) => files
            .strings()
            .unwrap_or_default()
            .iter()
            .map(|file| {
                merged
                    .resolve_path(file, files.origin())
                    .and_then(|path| scope.relative(&path))
            })
            .collect::<Option<Vec<_>>>(),
        None => Some(Vec::new()),
    };
    let Some(file_paths) = file_paths else {
        return;
    };

    for glob in include_globs {
        result.entry_patterns.push(
            PathRule::new(glob)
                .with_excluded_globs(excludes.iter().cloned())
                .into_fixture_like(),
        );
    }
    result.entry_patterns.extend(
        file_paths
            .into_iter()
            .map(|path| PathRule::new(path).into_fixture_like()),
    );
}

/// Add narrow type-test entry patterns for a root-level tsconfig invoked by a
/// compiler script.
fn add_root_type_test_entries(
    merged: &MergedTsconfig,
    scope: &ProjectScope<'_>,
    emit_override: TscEmitOverride,
    result: &mut PluginResult,
) {
    let excludes = collect_excludes(merged, scope);
    let files = merged.file_set(TsconfigFileSet::Files);
    let includes = collect_includes(merged, scope.config_dir, files.is_some());
    let extensions = project_extensions(merged);
    let allow_dedicated_dirs = !builds_output(merged, emit_override);

    for (base, pattern) in &includes {
        let Some(glob) = scope.include_glob(base, pattern, &extensions) else {
            continue;
        };
        if is_explicit_test_d_glob(&glob)
            || (allow_dedicated_dirs && is_dedicated_type_test_glob_in_scope(&glob, scope.root))
        {
            result.entry_patterns.push(
                PathRule::new(glob)
                    .with_excluded_globs(excludes.iter().cloned())
                    .into_fixture_like(),
            );
        } else if glob.contains(['*', '?', '{']) {
            // Preserve the exact compiler include and exclude globs while
            // intersecting with `*.test-d.{ts,tsx,mts,cts}`.
            result.entry_patterns.push(
                PathRule::new(glob)
                    .with_excluded_globs(excludes.iter().cloned())
                    .with_required_glob(TEST_D_REQUIRED_GLOB)
                    .into_fixture_like(),
            );
        }
    }

    if let Some(files) = &files {
        for file in files.strings().unwrap_or_default() {
            let Some(rel) = merged
                .resolve_path(file, files.origin())
                .and_then(|path| scope.relative(&path))
            else {
                continue;
            };
            if is_explicit_test_d_glob(&rel)
                || (allow_dedicated_dirs && is_dedicated_type_test_glob_in_scope(&rel, scope.root))
            {
                result
                    .entry_patterns
                    .push(PathRule::new(rel).into_fixture_like());
            }
        }
    }
}

fn collect_excludes(merged: &MergedTsconfig, scope: &ProjectScope<'_>) -> Vec<String> {
    merged
        .file_set_patterns(TsconfigFileSet::Exclude)
        .unwrap_or_default()
        .iter()
        .filter_map(|pattern| scope.exclude_globs(&pattern.base, &pattern.pattern))
        .flatten()
        .collect()
}

fn collect_includes(
    merged: &MergedTsconfig,
    config_dir: &Path,
    has_files: bool,
) -> Vec<(std::path::PathBuf, String)> {
    match merged.file_set_patterns(TsconfigFileSet::Include) {
        Some(includes) => includes
            .into_iter()
            .map(|pattern| (pattern.base, pattern.pattern))
            .collect(),
        None if has_files => Vec::new(),
        None => vec![(config_dir.to_path_buf(), DEFAULT_INCLUDE.to_owned())],
    }
}

fn project_extensions(merged: &MergedTsconfig) -> String {
    if allows_js(merged) {
        format!("{TS_EXTENSIONS},{JS_EXTENSIONS}")
    } else {
        TS_EXTENSIONS.to_owned()
    }
}

/// Whether `dir` holds a `package.json` with a `name`.
fn is_named_package(dir: &Path, root: &Path) -> bool {
    read_package_manifest(dir, root)
        .is_some_and(|json| json.get("name").is_some_and(serde_json::Value::is_string))
}

/// Whether `dir` is a private package with no runtime entry points whose
/// directory name marks a dedicated type-test project (such as `dts-test`).
fn is_dedicated_type_test_package(dir: &Path, root: &Path) -> bool {
    let is_type_test_dir = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_type_test_dir_name);
    if !is_type_test_dir {
        return false;
    }
    let Some(json) = read_package_manifest(dir, root) else {
        return false;
    };
    let is_private = json
        .get("private")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let has_runtime_entry = RUNTIME_MANIFEST_FIELDS
        .iter()
        .any(|field| json.get(*field).is_some());
    is_private && !has_runtime_entry
}

fn read_package_manifest(dir: &Path, root: &Path) -> Option<serde_json::Value> {
    let manifest = dir.join("package.json");
    crate::discover::project_read::read_project_file(root, &manifest)
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
}

fn is_type_test_dir_name(segment: &str) -> bool {
    TYPE_TEST_DIR_NAMES
        .iter()
        .any(|name| segment.eq_ignore_ascii_case(name))
}

fn is_explicit_test_d_glob(glob: &str) -> bool {
    let file_part = glob.rsplit('/').next().unwrap_or(glob);
    file_part.contains(".test-d.")
}

/// Whether `glob` targets a dedicated type-test directory such as
/// `test/types/**/*`, `tests/types/**/*`, or `test-d/**/*`, without matching
/// a runtime or non-private package manifest at or below that directory.
fn is_dedicated_type_test_glob_in_scope(glob: &str, root: &Path) -> bool {
    let segments: Vec<&str> = glob.split('/').collect();
    if let Some(pair_end) = segments.windows(2).position(|pair| {
        let first_is_test = matches!(
            pair[0].to_ascii_lowercase().as_str(),
            "test" | "tests" | "__tests__"
        );
        let second_is_types = matches!(
            pair[1].to_ascii_lowercase().as_str(),
            "types" | "type" | "dts" | "typing" | "typings"
        );
        first_is_test && second_is_types
    }) {
        let matched_end = pair_end + 1;
        return !has_non_type_test_package_manifest(&segments, matched_end, root);
    }
    if let Some(idx) = segments
        .iter()
        .position(|segment| is_type_test_dir_name(segment))
    {
        return !has_non_type_test_package_manifest(&segments, idx, root);
    }
    false
}

/// Whether the matched type-test directory (or any concrete subdirectory after
/// it in `segments`) contains a `package.json` that is not a private
/// dedicated type-test package.
fn has_non_type_test_package_manifest(segments: &[&str], matched_idx: usize, root: &Path) -> bool {
    if segments[..=matched_idx]
        .iter()
        .any(|segment| segment.contains(['*', '?', '{']))
    {
        return false;
    }
    let mut dir = root.to_path_buf();
    for segment in &segments[..=matched_idx] {
        dir.push(segment);
    }
    if is_disallowed_package_manifest(&dir, root) {
        return true;
    }
    for segment in &segments[matched_idx + 1..] {
        if segment.contains(['*', '?', '{']) {
            break;
        }
        dir.push(segment);
        if is_disallowed_package_manifest(&dir, root) {
            return true;
        }
    }
    false
}

/// Whether `dir/package.json` declares a package (named, non-private, or with
/// runtime entry fields) that does not qualify as a private dedicated
/// type-test package.
fn is_disallowed_package_manifest(dir: &Path, root: &Path) -> bool {
    let Some(json) = read_package_manifest(dir, root) else {
        return false;
    };
    let has_name = json.get("name").is_some_and(serde_json::Value::is_string);
    let has_runtime_entry = RUNTIME_MANIFEST_FIELDS
        .iter()
        .any(|field| json.get(*field).is_some());
    let explicitly_public = json.get("private").and_then(serde_json::Value::as_bool) == Some(false);
    if !has_name && !has_runtime_entry && !explicitly_public {
        return false;
    }
    !is_dedicated_type_test_package(dir, root)
}

/// The compiler options that make a project a build of the package: an
/// `outDir`, or declaration files for other projects to read.
const BUILD_FLAGS: &[&str] = &["composite", "declaration", "emitDeclarationOnly"];

/// Whether the project builds output for the package, honoring CLI emit
/// overrides from the invoking script.
fn builds_output(merged: &MergedTsconfig, emit_override: TscEmitOverride) -> bool {
    match emit_override {
        TscEmitOverride::NoEmit | TscEmitOverride::ImplicitNoEmit => false,
        TscEmitOverride::BuildsOutput => true,
        TscEmitOverride::AllowEmit => {
            merged.path_option("outDir").is_some()
                || BUILD_FLAGS.iter().any(|flag| compiler_flag(merged, flag))
        }
        TscEmitOverride::None => {
            !compiler_flag(merged, "noEmit")
                && (merged.path_option("outDir").is_some()
                    || BUILD_FLAGS.iter().any(|flag| compiler_flag(merged, flag)))
        }
    }
}

/// Whether the project selects JavaScript files too.
fn allows_js(merged: &MergedTsconfig) -> bool {
    compiler_flag(merged, "allowJs")
}

fn compiler_flag(merged: &MergedTsconfig, name: &str) -> bool {
    merged
        .compiler_option(name)
        .and_then(|option| option.value().as_bool())
        .unwrap_or(false)
}

/// The package root and the config directory of one project.
struct ProjectScope<'a> {
    root: &'a Path,
    config_dir: &'a Path,
}

impl ProjectScope<'_> {
    /// The path relative to the package root with `/` separators, or `None`
    /// when the path is outside the config directory.
    fn relative(&self, path: &Path) -> Option<String> {
        let path = lexical_normalize(path);
        if !path.starts_with(self.config_dir) {
            return None;
        }
        let relative = path.strip_prefix(self.root).ok()?;
        Some(path_to_config_string(relative))
    }

    /// The entry glob for one `include` pattern. A pattern that names a
    /// directory selects all the files below it. A last path segment with a
    /// wildcard and no extension selects only the compiler extensions.
    fn include_glob(&self, base: &Path, pattern: &str, extensions: &str) -> Option<String> {
        let path = base.join(pattern);
        let mut glob = self.relative(&path)?;
        if is_directory(&path) {
            if glob.is_empty() {
                glob.push_str("**/*");
            } else {
                glob.push_str("/**/*");
            }
        }
        let (dir, last) = glob.rsplit_once('/').unwrap_or(("", glob.as_str()));
        if last.contains(['*', '?']) && !last.contains('.') {
            let last = format!("{last}.{{{extensions}}}");
            glob = if dir.is_empty() {
                last
            } else {
                format!("{dir}/{last}")
            };
        }
        Some(glob)
    }

    /// The exclude globs for one `exclude` pattern. The compiler excludes a
    /// path that the pattern matches and every path below it, so a pattern
    /// such as `**/fixtures` also excludes `a/fixtures/b.ts`.
    fn exclude_globs(&self, base: &Path, pattern: &str) -> Option<[String; 2]> {
        let path = lexical_normalize(&base.join(pattern));
        let glob = path_to_config_string(path.strip_prefix(self.root).ok()?);
        if glob.is_empty() {
            return Some(["*".to_owned(), "**/*".to_owned()]);
        }
        let below = format!("{glob}/**");
        Some([glob, below])
    }
}

fn is_directory(path: &Path) -> bool {
    !path.to_string_lossy().contains(['*', '?'])
        && crate::discover::project_read::is_probed_dir_if_cached(path)
}
