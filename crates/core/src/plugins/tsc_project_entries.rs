//! The files that a `tsc -p <project>` script type-checks.
//!
//! A package script such as `tsc -p test/types` type-checks the files that
//! the `include` and `files` of `test/types/tsconfig.json` select. A type
//! test has no importer: the compiler is its only consumer. These files are
//! entry points of the package.
//!
//! The rule applies only to a project that checks its own files in place:
//!
//! - The config is in a directory below the package root. A config in the
//!   package root usually selects all the source files of the package, and
//!   these files reach the package through its entry points.
//! - The config directory is not a package. A directory with a named
//!   `package.json` has its own entry points, as in `tsc -b packages/a`. A
//!   manifest without a `name`, such as `{ "type": "commonjs" }`, only sets
//!   the module format of the directory.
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

/// The binaries of the TypeScript compiler: `tsc`, the native preview
/// `tsgo`, and the native port `tsrs`. A script that runs one of them names
/// its project with `-p` or `-b`.
pub const COMPILER_BINARIES: &[&str] = &["tsc", "tsgo", "tsrs"];

/// The extensions that the compiler selects for a pattern without an
/// extension, such as `**/*`.
const TS_EXTENSIONS: &str = "ts,tsx,mts,cts";

/// The extensions that the compiler also selects with `allowJs`.
const JS_EXTENSIONS: &str = "js,jsx,mjs,cjs";

/// The `include` that the compiler uses when a config sets neither `include`
/// nor `files`.
const DEFAULT_INCLUDE: &str = "**/*";

/// Add the files that the project of `merged` selects as entry patterns
/// relative to `root`, the directory that the script runs in.
pub(super) fn add_project_entries(merged: &MergedTsconfig, root: &Path, result: &mut PluginResult) {
    let root = lexical_normalize(root);
    let config_dir = lexical_normalize(merged.config_dir());
    if config_dir == root
        || !config_dir.starts_with(&root)
        || is_named_package(&config_dir, &root)
        || builds_output(merged)
    {
        return;
    }
    let scope = ProjectScope {
        root: &root,
        config_dir: &config_dir,
    };

    let excludes: Vec<String> = merged
        .file_set_patterns(TsconfigFileSet::Exclude)
        .unwrap_or_default()
        .iter()
        .filter_map(|pattern| scope.exclude_globs(&pattern.base, &pattern.pattern))
        .flatten()
        .collect();

    let files = merged.file_set(TsconfigFileSet::Files);
    let includes = match merged.file_set_patterns(TsconfigFileSet::Include) {
        Some(includes) => includes
            .into_iter()
            .map(|pattern| (pattern.base, pattern.pattern))
            .collect(),
        None if files.is_some() => Vec::new(),
        None => vec![(config_dir.clone(), DEFAULT_INCLUDE.to_owned())],
    };
    let extensions = if allows_js(merged) {
        format!("{TS_EXTENSIONS},{JS_EXTENSIONS}")
    } else {
        TS_EXTENSIONS.to_owned()
    };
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

/// Whether `dir` holds a `package.json` with a `name`.
fn is_named_package(dir: &Path, root: &Path) -> bool {
    let manifest = dir.join("package.json");
    crate::discover::project_read::read_project_file(root, &manifest)
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        .is_some_and(|json| json.get("name").is_some_and(serde_json::Value::is_string))
}

/// The compiler options that make a project a build of the package: an
/// `outDir`, or declaration files for other projects to read.
const BUILD_FLAGS: &[&str] = &["composite", "declaration", "emitDeclarationOnly"];

/// Whether the project builds output for the package: it emits, and it sets
/// an `outDir` or one of [`BUILD_FLAGS`].
fn builds_output(merged: &MergedTsconfig) -> bool {
    !compiler_flag(merged, "noEmit")
        && (merged.path_option("outDir").is_some()
            || BUILD_FLAGS.iter().any(|flag| compiler_flag(merged, flag)))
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
            glob.push_str("/**/*");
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
        let below = format!("{glob}/**");
        Some([glob, below])
    }
}

fn is_directory(path: &Path) -> bool {
    !path.to_string_lossy().contains(['*', '?']) && path.is_dir()
}
