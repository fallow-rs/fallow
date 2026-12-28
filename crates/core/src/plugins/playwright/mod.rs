//! Playwright test runner plugin.
//!
//! Detects Playwright projects and marks test files and config as entry points.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, Expression, LogicalOperator, ObjectExpression,
    ObjectPropertyKind, RegExpFlags,
};

use super::config_parser;
use super::{PathRule, Plugin, PluginResult, web_server_app};
use crate::scripts;
use fallow_extract::JsText;
use oxc_span::GetSpan;

mod test_regex;

/// Test entry patterns for a project without a config, or with a config whose
/// test locations are not statically known. The directory patterns also keep
/// the helpers in the conventional test directories.
const DEFAULT_TEST_ENTRY_PATTERNS: &[&str] = &[
    "**/*.spec.{ts,tsx,js,jsx}",
    "**/*.test.{ts,tsx,js,jsx}",
    "tests/**/*.{ts,tsx,js,jsx}",
    "e2e/**/*.{ts,tsx,js,jsx}",
];

/// The file-name patterns of [`DEFAULT_TEST_ENTRY_PATTERNS`]. A config with a
/// static `testDir` keeps them, because other test runners (for example
/// `node --test`) select files with the same names and do not always have
/// their own plugin.
const TEST_FILE_NAME_PATTERNS: &[&str] =
    &["**/*.spec.{ts,tsx,js,jsx}", "**/*.test.{ts,tsx,js,jsx}"];

/// The file extensions of the Playwright default `testMatch`,
/// `**/*.@(spec|test).?(c|m)[jt]s?(x)`.
const TEST_FILE_EXTENSIONS: &str = "{ts,tsx,js,jsx,mts,cts,mjs,cjs}";

/// The test runner package. It activates the plugin by itself.
const TEST_RUNNER_PACKAGE: &str = "@playwright/test";

/// The core package. It also exports the test runner at `playwright/test`, but
/// Vitest and Rstest browser modes and automation scripts use it without the
/// runner. It activates the plugin only together with a Playwright config.
const CORE_PACKAGE: &str = "playwright";

/// The default root config files. One of them together with the core package
/// shows that the project uses the test runner.
const CONFIG_FILES: &[&str] = &["playwright.config.ts", "playwright.config.js"];

/// The default config and the configs named `playwright.<name>.config.*`,
/// which projects select with `--config` for separate suites, for example
/// `playwright.e2e.config.ts`. A config with any other name is read when a
/// package script passes it with `--config` or `-c`.
const CONFIG_PATTERNS: &[&str] = &[
    "playwright.config.{ts,js,mts,mjs,cts,cjs}",
    "playwright.*.config.{ts,js,mts,mjs,cts,cjs}",
];

/// The binary whose `--config` / `-c` script argument names a Playwright
/// config.
const SCRIPT_CONFIG_BINARIES: &[&str] = &["playwright"];

pub struct PlaywrightPlugin;

impl Plugin for PlaywrightPlugin {
    fn name(&self) -> &'static str {
        "playwright"
    }

    fn enablers(&self) -> &'static [&'static str] {
        &[TEST_RUNNER_PACKAGE]
    }

    fn is_enabled_with_deps(&self, deps: &[String], root: &Path) -> bool {
        let has = |name: &str| deps.iter().any(|dep| dep == name);
        has(TEST_RUNNER_PACKAGE)
            || (has(CORE_PACKAGE)
                && CONFIG_FILES
                    .iter()
                    .any(|file| crate::discover::project_read::is_probed_file(&root.join(file))))
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        DEFAULT_TEST_ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        &[TEST_RUNNER_PACKAGE, CORE_PACKAGE]
    }

    fn script_config_binaries(&self) -> &'static [&'static str] {
        SCRIPT_CONFIG_BINARIES
    }

    fn fixture_glob_patterns(&self) -> &'static [&'static str] {
        &[
            "**/fixtures/**/*.{ts,tsx,js,jsx,json}",
            "e2e/fixtures/**/*.{ts,tsx,js,jsx,json}",
        ]
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let mut result = PluginResult::default();

        let config_dir = config_path
            .parent()
            .filter(|parent| parent.is_absolute())
            .unwrap_or(root);

        let imports = ast.imports();
        for imp in &imports {
            let dep = crate::resolve::extract_package_name(imp);
            result.referenced_dependencies.push(dep);
        }

        for key in ["globalSetup", "globalTeardown"] {
            for file in branch_strings(ast, key) {
                add_loaded_module(&mut result, &file, root, config_dir);
            }
        }

        add_reporters(&mut result, ast, root, config_dir);

        let web_server = collect_web_server(ast, root, config_dir);
        result
            .referenced_dependencies
            .extend(web_server.referenced_dependencies);
        result.setup_files.extend(web_server.setup_files);
        result.web_server_app_dirs.extend(web_server.app_dirs);

        // Every config states its full set of test entries, so that two
        // configs in one project keep the entries of both. A config without
        // static test locations restates the defaults.
        match test_entry_patterns(ast, root, config_dir) {
            Some(entries) => {
                result.extend_entry_patterns(TEST_FILE_NAME_PATTERNS.iter().copied());
                result.entry_patterns.extend(entries.patterns);
                if entries.untranslated_regex {
                    result
                        .config_diagnostics
                        .push(super::PluginConfigDiagnostic::unreadable(
                            config_path,
                            "playwright",
                            "testMatch",
                            "regex-not-translated",
                        ));
                }
            }
            None => result.extend_entry_patterns(DEFAULT_TEST_ENTRY_PATTERNS.iter().copied()),
        }
        result.replace_entry_patterns = true;
        result.accumulate_config_entry_patterns = true;

        result
    }
}

/// The reporters that Playwright ships. Any other name is a package.
const BUILTIN_REPORTERS: &[&str] = &[
    "blob", "coverage", "dot", "failures", "github", "html", "json", "junit", "line", "list",
    "null", "perfetto",
];

/// Whether a reporter value is a file path, not a package name: a relative
/// path, or an absolute path in POSIX or Windows form (`C:/r.ts` or `C:\r.ts`).
fn is_reporter_path(reporter: &str) -> bool {
    let bytes = reporter.as_bytes();
    reporter.starts_with('.')
        || reporter.starts_with('/')
        || reporter.starts_with('\\')
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

/// Credit the custom reporters of a config. Playwright loads a reporter path
/// relative to the config directory as a module, so the file is used. Any
/// other name that is not a built-in reporter is a package.
fn add_reporters(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    config_dir: &Path,
) {
    for reporter in branch_strings(ast, "reporter") {
        if BUILTIN_REPORTERS.contains(&reporter.as_str()) {
            continue;
        }
        if is_reporter_path(&reporter) {
            add_loaded_module(result, &reporter, root, config_dir);
            continue;
        }
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(&reporter));
    }
}

/// The top-level string values of `key` in each config object, as
/// `ParsedConfigAst::shallow_strings` gives them. This reader also reads each
/// branch of `a ? x : y` and the operands of `a || x` and `a ?? x`, because
/// a config can pick a reporter or a setup file by environment. A branch
/// without a static string, such as `undefined`, adds nothing.
fn branch_strings(ast: &config_parser::ParsedConfigAst<'_, '_>, key: &str) -> Vec<String> {
    ast.read(|program| {
        let mut values = Vec::new();
        for object in config_parser::find_config_objects(program) {
            if let Some(prop) = config_parser::find_property(object, key) {
                collect_branch_strings(&prop.value, &mut values);
            }
        }
        Some(values)
    })
    .unwrap_or_default()
}

fn collect_branch_strings(expr: &Expression<'_>, values: &mut Vec<String>) {
    match expr.get_inner_expression() {
        Expression::ConditionalExpression(conditional) => {
            collect_branch_strings(&conditional.consequent, values);
            collect_branch_strings(&conditional.alternate, values);
        }
        Expression::LogicalExpression(logical) => {
            if logical.operator != LogicalOperator::And {
                collect_branch_strings(&logical.left, values);
            }
            collect_branch_strings(&logical.right, values);
        }
        inner => match config_parser::expression_to_string(inner) {
            // A template literal without expressions, such as `./setup.ts`.
            Some(value) => values.push(value),
            None => values.extend(config_parser::collect_shallow_string_values(inner)),
        },
    }
}

/// Mark a module that Playwright loads from the config, such as a reporter
/// or a `globalSetup` file, as used. Playwright reads the default export of
/// the module, so that export counts as used under `includeEntryExports`.
/// Other exports of the module stay reportable.
fn add_loaded_module(result: &mut PluginResult, file: &str, root: &Path, config_dir: &Path) {
    let path = config_parser::lexical_normalize(&config_dir.join(file.trim_start_matches("./")));
    if let Ok(relative) = path.strip_prefix(root) {
        let pattern = globset::escape(&config_parser::path_to_config_string(relative));
        if relative.extension().is_none() {
            // Playwright resolves a path without an extension as a module.
            result.push_entry_export_credit(format!("{pattern}.*"), ["default"]);
        }
        result.push_entry_export_credit(pattern, ["default"]);
        // A TypeScript project can name the source `reporter.ts` with the
        // ESM specifier `./reporter.js`. The resolver maps the specifier to
        // the source, so the credit must name the source too.
        for source_ext in typescript_source_extensions(relative) {
            let source = relative.with_extension(source_ext);
            let pattern = globset::escape(&config_parser::path_to_config_string(&source));
            result.push_entry_export_credit(pattern, ["default"]);
        }
    }
    result.setup_files.push(path);
}

/// The TypeScript source extensions of a JavaScript module specifier.
fn typescript_source_extensions(path: &Path) -> &'static [&'static str] {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("js") => &["ts", "tsx"],
        Some("jsx") => &["tsx"],
        Some("mjs") => &["mts"],
        Some("cjs") => &["cts"],
        _ => &[],
    }
}

/// A `testDir` or `testMatch` value of one config scope.
#[derive(Clone, Copy)]
enum ScopeValue<T> {
    Absent,
    Static(T),
    Dynamic,
}

impl<T: Clone> ScopeValue<T> {
    /// The value of a project, which inherits the top-level value when it
    /// does not set its own.
    fn or_inherit(&self, top: &Self) -> Self {
        match self {
            Self::Absent => top.clone(),
            other => other.clone(),
        }
    }
}

/// The `testMatch` items that the plugin reads.
#[derive(Clone, Default)]
struct Matchers {
    /// Globs relative to `testDir`.
    globs: Vec<String>,
    /// The names that the regular expressions match.
    names: Vec<test_regex::RegexName>,
}

/// A `testMatch` value that the plugin can read.
#[derive(Clone)]
enum TestMatch {
    /// Every item. An empty array selects no file.
    Known(Matchers),
    /// The items of an array that also has items that the plugin cannot
    /// read, such as a call or a spread of a variable.
    Partial(Matchers),
    /// A regular expression or a glob that a `testDir`-relative glob cannot
    /// show. Any script file below `testDir` can match it.
    AnyScript {
        /// Whether a regular expression without a translation caused it.
        untranslated_regex: bool,
    },
}

/// The test locations of the top-level config or of one project.
#[derive(Clone)]
struct TestScope {
    dir: ScopeValue<String>,
    matcher: ScopeValue<TestMatch>,
    /// The `testIgnore` globs, relative to `testDir`.
    ignore: ScopeValue<IgnoreGlobs>,
}

/// The `testIgnore` globs of a scope.
#[derive(Clone)]
struct IgnoreGlobs {
    /// Globs relative to `testDir`.
    globs: Vec<String>,
    /// The span of the `testIgnore` value in the config source.
    span: oxc_span::Span,
}

/// The test entry patterns of a config.
struct TestEntries {
    patterns: Vec<PathRule>,
    /// Whether a regular-expression `testMatch` without a translation made
    /// every script file below `testDir` an entry point.
    untranslated_regex: bool,
}

/// Entry patterns for the test files that the config selects, as project-root
/// relative globs.
///
/// Playwright collects test files only below `testDir`. Each scope (the
/// top-level config, or each `projects[]` element) gives one directory. A
/// project inherits `testDir` and `testMatch` from the top level. A glob
/// `testMatch` applies below `testDir`, with a `**/` prefix as Playwright adds
/// one. A regular expression that matches inside one path segment becomes
/// globs (see [`test_regex`]). Any other regular expression keeps every script
/// file below `testDir`, and so
/// does a computed `testMatch` with a dedicated `testDir` below the config
/// directory. A computed `testMatch` with a `testDir` that holds the config,
/// such as `testDir: '.'`, keeps the files that the Playwright default
/// `testMatch` selects: every script file of the package would otherwise be
/// an entry point, and no unused file could be reported. A `testIgnore` that
/// the plugin reads removes its files from the entries of its scope. Unknown
/// scopes add the conventional test directories while preserving entry
/// patterns from known scopes.
fn test_entry_patterns(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    config_dir: &Path,
) -> Option<TestEntries> {
    let scopes = ast.read(|program| {
        if let Some(arguments) = config_parser::find_config_merge_arguments(program) {
            return Some(config_test_scopes(
                scope_from(
                    merged_property(&arguments, "testDir"),
                    merged_property(&arguments, "testMatch"),
                    merged_property(&arguments, "testIgnore"),
                ),
                merged_projects(&arguments),
            ));
        }
        let config = config_parser::find_config_object(program)?;
        Some(config_test_scopes(
            scope_of(config),
            scope_property(config, "projects"),
        ))
    })?;

    let mut patterns = Vec::new();
    let mut untranslated_regex = false;
    for scope in scopes {
        let test_dir = match (scope.dir, &scope.matcher) {
            (ScopeValue::Static(test_dir), _) => test_dir,
            // Playwright uses the config directory when `testDir` is not set.
            // Only `testMatch` globs narrow that directory enough to give
            // entries; the conventional directories stay as a fallback. A
            // regular expression without a translation can select any script
            // file there, and records an advisory.
            (
                ScopeValue::Absent,
                ScopeValue::Static(
                    TestMatch::Known(_)
                    | TestMatch::Partial(_)
                    | TestMatch::AnyScript {
                        untranslated_regex: true,
                    },
                ),
            ) => {
                patterns.extend(conventional_test_dir_patterns());
                ".".to_string()
            }
            _ => {
                patterns.extend(conventional_test_dir_patterns());
                continue;
            }
        };
        let Some(prefix) = test_dir_prefix(&test_dir, root, config_dir) else {
            patterns.extend(conventional_test_dir_patterns());
            continue;
        };
        let test_dir_path = config_parser::lexical_normalize(
            &config_dir.join(config_parser::path_from_config_string(&test_dir)),
        );
        let holds_config = config_parser::lexical_normalize(config_dir).starts_with(&test_dir_path);
        let test_dir_names = path_names(&test_dir_path);
        let default_test_files = || {
            let glob = case_insensitive_glob(DEFAULT_TEST_MATCH_GLOB);
            PathRule::new(format!("{prefix}**/{glob}"))
        };
        let below_test_dir = |matchers: &Matchers| {
            let fits = matchers
                .globs
                .iter()
                .all(|glob| matches_only_below_test_dir(glob, &test_dir_names))
                && !matchers
                    .names
                    .iter()
                    .any(|name| name.can_match_above(&test_dir_names));
            fits.then(|| test_match_rules(matchers, &prefix))
        };
        let rules = match &scope.matcher {
            ScopeValue::Absent => Some(vec![default_test_files()]),
            ScopeValue::Dynamic if holds_config => Some(vec![default_test_files()]),
            ScopeValue::Static(TestMatch::Known(matchers)) => below_test_dir(matchers),
            ScopeValue::Static(TestMatch::Partial(matchers)) if holds_config => {
                below_test_dir(matchers).map(|mut rules| {
                    rules.push(default_test_files());
                    rules
                })
            }
            ScopeValue::Static(_) | ScopeValue::Dynamic => None,
        };
        let rules = rules.unwrap_or_else(|| {
            untranslated_regex |= matches!(
                scope.matcher,
                ScopeValue::Static(TestMatch::AnyScript {
                    untranslated_regex: true
                })
            );
            vec![PathRule::new(format!(
                "{prefix}**/*.{TEST_FILE_EXTENSIONS}"
            ))]
        });
        // The config reader puts the elements of a spread array into the
        // array, also each branch of a conditional spread. A branch applies
        // only in some runs, so a `testIgnore` with a spread excludes nothing.
        let ignored: Vec<String> = match &scope.ignore {
            ScopeValue::Static(ignore)
                if !ast
                    .source
                    .get(ignore.span.start as usize..ignore.span.end as usize)
                    .is_none_or(|text| text.contains("...")) =>
            {
                ignore
                    .globs
                    .iter()
                    .map(|glob| format!("{prefix}{glob}"))
                    .collect()
            }
            ScopeValue::Static(_) | ScopeValue::Absent | ScopeValue::Dynamic => Vec::new(),
        };
        patterns.extend(
            rules
                .into_iter()
                .map(|rule| rule.with_excluded_globs(ignored.iter().cloned())),
        );
    }
    Some(TestEntries {
        patterns,
        untranslated_regex,
    })
}

/// The entry rules of `testMatch` matchers below the `testDir` prefix.
fn test_match_rules(matchers: &Matchers, prefix: &str) -> Vec<PathRule> {
    let globs = matchers.globs.iter().map(|glob| {
        let glob = glob.strip_prefix("**/").unwrap_or(glob);
        let rewritten = fallow_config::extglob::rewrite_include(glob);
        let below_test_dir = |glob: &str| format!("{prefix}**/{}", case_insensitive_glob(glob));
        PathRule::new(below_test_dir(&rewritten.include)).with_excluded_globs(
            rewritten
                .excludes
                .iter()
                .map(|exclude| below_test_dir(exclude)),
        )
    });
    // Playwright collects only script files, and then applies `testMatch`.
    // A name glob can also select another source file, such as a `.vue`
    // file, so the rule leaves out the other source extensions.
    let other_sources = format!("{prefix}**/*.{{{}}}", OTHER_SOURCE_EXTENSIONS.join(","));
    let names = matchers.names.iter().flat_map(|name| {
        name.match_globs().into_iter().map(|glob| {
            PathRule::new(format!("{prefix}{glob}")).with_excluded_globs([other_sources.clone()])
        })
    });
    globs.chain(names).collect()
}

/// The source extensions that fallow reads and Playwright does not collect
/// as test files.
const OTHER_SOURCE_EXTENSIONS: &[&str] = &[
    "gts", "gjs", "vue", "svelte", "astro", "mdx", "css", "scss", "sass", "less", "html",
    "graphql", "gql",
];

/// The lowercase directory names of the absolute `testDir` and of each
/// parent directory. A Windows UNC prefix such as `\\server\share` gives
/// its server and share names, because a glob can match them too.
fn path_names(test_dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for component in test_dir.components() {
        match component {
            std::path::Component::Normal(name) => {
                names.push(name.to_string_lossy().to_lowercase());
            }
            std::path::Component::Prefix(prefix) => names.extend(
                prefix
                    .as_os_str()
                    .to_string_lossy()
                    .split(['\\', '/'])
                    .filter(|name| !name.is_empty())
                    .map(str::to_lowercase),
            ),
            _ => {}
        }
    }
    names
}

/// Whether a `testMatch` glob selects only files that a glob below `testDir`
/// can show. Playwright adds a `**/` prefix and matches the glob against the
/// absolute file path, so a directory part such as `tests/` in
/// `tests/**/*.e2e.ts` can match `testDir` itself or a parent directory. A
/// directory part with only literal names that `testDir` and its parents do
/// not have, and `**`, matches only below `testDir`.
fn matches_only_below_test_dir(glob: &str, test_dir_names: &[String]) -> bool {
    let glob = glob.strip_prefix("**/").unwrap_or(glob);
    let Some((dirs, _)) = glob.rsplit_once('/') else {
        return true;
    };
    dirs.split('/').all(|name| {
        name == "**"
            || (!name.is_empty()
                && !name.contains(['*', '?', '{', '}', '(', ')', '!', '@', '+'])
                && !test_dir_names.contains(&name.to_lowercase()))
    })
}

/// The conventional test directory patterns of [`DEFAULT_TEST_ENTRY_PATTERNS`].
fn conventional_test_dir_patterns() -> impl Iterator<Item = PathRule> {
    DEFAULT_TEST_ENTRY_PATTERNS
        .iter()
        .skip(TEST_FILE_NAME_PATTERNS.len())
        .map(|pattern| PathRule::new(*pattern))
}

/// The value of `key` in a `defineConfig(a, b, ...)` call. Playwright merges
/// the arguments from left to right, so the last argument that sets the key
/// wins. An unresolved argument can set the key, so it makes the value
/// dynamic unless a later argument sets the key.
fn merged_property<'a>(
    arguments: &[Option<&'a ObjectExpression<'a>>],
    key: &str,
) -> ScopeValue<&'a Expression<'a>> {
    for argument in arguments.iter().rev() {
        let Some(object) = argument else {
            return ScopeValue::Dynamic;
        };
        match scope_property(object, key) {
            ScopeValue::Absent => {}
            value => return value,
        }
    }
    ScopeValue::Absent
}

/// The `projects` of a `defineConfig(a, b, ...)` call. Playwright merges the
/// projects of the arguments by name, so the projects are static only when
/// one argument gives them.
fn merged_projects<'a>(
    arguments: &[Option<&'a ObjectExpression<'a>>],
) -> ScopeValue<&'a Expression<'a>> {
    let mut projects = ScopeValue::Absent;
    for argument in arguments {
        let Some(object) = argument else {
            return ScopeValue::Dynamic;
        };
        match (scope_property(object, "projects"), &projects) {
            (ScopeValue::Absent, _) => {}
            (value, ScopeValue::Absent) => projects = value,
            _ => return ScopeValue::Dynamic,
        }
    }
    projects
}

/// Known projects keep their entries even when another project is dynamic.
/// An unknown project can inherit the top-level `testDir` and `testMatch`, or
/// set its own values. It keeps the top-level scope, the default test files
/// below the top-level `testDir`, and the conventional defaults.
fn config_test_scopes<'a>(
    top: TestScope,
    projects: ScopeValue<&'a Expression<'a>>,
) -> Vec<TestScope> {
    let mut unknown = vec![
        TestScope {
            dir: top.dir.clone(),
            matcher: ScopeValue::Dynamic,
            ignore: ScopeValue::Dynamic,
        },
        TestScope {
            dir: ScopeValue::Dynamic,
            matcher: ScopeValue::Dynamic,
            ignore: ScopeValue::Dynamic,
        },
    ];
    if matches!(top.matcher, ScopeValue::Static(_)) {
        unknown.push(top.clone());
    }
    let projects = match projects {
        ScopeValue::Absent => return vec![top],
        ScopeValue::Static(expr) => expr,
        ScopeValue::Dynamic => return unknown,
    };
    let Some(projects) = array_items(projects) else {
        return unknown;
    };
    if projects.complete && projects.items.is_empty() {
        return vec![top];
    }
    let mut scopes = Vec::new();
    if !projects.complete {
        scopes.extend(unknown.iter().cloned());
    }
    for element in projects.items {
        let mut branches = Vec::new();
        if !branch_objects(element, &mut branches) {
            scopes.extend(unknown.iter().cloned());
        }
        for project in branches {
            scopes.extend(project_scopes(&top, project));
        }
    }
    scopes
}

/// The objects of a project element: the object itself, or each object
/// branch of `a ? x : y`, `a || x`, `a ?? x` and `a && x`, because a config
/// can pick a project by environment. Returns false when a branch is not an
/// object literal; the other branches still give their objects.
fn branch_objects<'a>(
    expr: &'a Expression<'a>,
    objects: &mut Vec<&'a ObjectExpression<'a>>,
) -> bool {
    match expr.get_inner_expression() {
        Expression::ConditionalExpression(conditional) => {
            let consequent = branch_objects(&conditional.consequent, objects);
            branch_objects(&conditional.alternate, objects) && consequent
        }
        // A falsy `a && x` is no project, so only `x` can be one.
        Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
            branch_objects(&logical.right, objects)
        }
        Expression::LogicalExpression(logical) => {
            let left = branch_objects(&logical.left, objects);
            branch_objects(&logical.right, objects) && left
        }
        inner => config_parser::object_expression(inner).is_some_and(|object| {
            objects.push(object);
            true
        }),
    }
}

/// The scopes of one project, which inherits `testDir`, `testMatch` and
/// `testIgnore` from the top level.
fn project_scopes(top: &TestScope, project: &ObjectExpression<'_>) -> Vec<TestScope> {
    let own = scope_of(project);
    let test_match = own.matcher.or_inherit(&top.matcher);
    let test_ignore = own.ignore.or_inherit(&top.ignore);
    let mut scopes = Vec::new();
    if matches!(own.dir, ScopeValue::Dynamic) {
        scopes.push(TestScope {
            dir: top.dir.clone(),
            matcher: test_match.clone(),
            ignore: test_ignore.clone(),
        });
    }
    scopes.push(TestScope {
        dir: own.dir.or_inherit(&top.dir),
        matcher: test_match,
        ignore: test_ignore,
    });
    scopes
}

fn scope_of(obj: &ObjectExpression<'_>) -> TestScope {
    scope_from(
        scope_property(obj, "testDir"),
        scope_property(obj, "testMatch"),
        scope_property(obj, "testIgnore"),
    )
}

fn scope_from(
    test_dir: ScopeValue<&Expression<'_>>,
    test_match: ScopeValue<&Expression<'_>>,
    test_ignore: ScopeValue<&Expression<'_>>,
) -> TestScope {
    let test_dir = match test_dir {
        ScopeValue::Absent => ScopeValue::Absent,
        ScopeValue::Dynamic => ScopeValue::Dynamic,
        ScopeValue::Static(expr) => config_parser::expression_to_path_string(expr)
            .map_or(ScopeValue::Dynamic, ScopeValue::Static),
    };
    let test_match = match test_match {
        ScopeValue::Absent => ScopeValue::Absent,
        ScopeValue::Dynamic => ScopeValue::Dynamic,
        ScopeValue::Static(expr) => read_test_match(expr),
    };
    let test_ignore = match test_ignore {
        ScopeValue::Absent => ScopeValue::Absent,
        ScopeValue::Dynamic => ScopeValue::Dynamic,
        ScopeValue::Static(expr) => ScopeValue::Static(read_test_ignore(expr)),
    };
    TestScope {
        dir: test_dir,
        matcher: test_match,
        ignore: test_ignore,
    }
}

/// The last assignment wins. A later unresolved spread or computed key can
/// override this field, so it cannot safely narrow the test entries.
fn scope_property<'a>(obj: &'a ObjectExpression<'a>, key: &str) -> ScopeValue<&'a Expression<'a>> {
    for property in obj.properties.iter().rev() {
        match property {
            ObjectPropertyKind::SpreadProperty(_) => return ScopeValue::Dynamic,
            ObjectPropertyKind::ObjectProperty(property) => {
                if property.key.is_computed() {
                    return ScopeValue::Dynamic;
                }
                if property.key.static_name().is_some_and(|name| name == key) {
                    return ScopeValue::Static(&property.value);
                }
            }
            ObjectPropertyKind::MethodProperty(property) => {
                if property.key.is_computed()
                    || property.key.static_name().is_some_and(|name| name == key)
                {
                    return ScopeValue::Dynamic;
                }
            }
        }
    }
    ScopeValue::Absent
}

/// The items that the plugin can read from an array literal.
struct ArrayItems<'a> {
    items: Vec<&'a Expression<'a>>,
    /// False when a spread gives items that the plugin cannot read.
    complete: bool,
}

/// The items of an array literal, with the items of each spread array. A
/// spread of `a ? x : y`, `a || x`, `a ?? x` or `a && x` gives the items of
/// each array branch, because a config can pick projects or globs by
/// environment. Returns `None` when `expr` is not an array literal.
fn array_items<'a>(expr: &'a Expression<'a>) -> Option<ArrayItems<'a>> {
    let mut items = ArrayItems {
        items: Vec::new(),
        complete: true,
    };
    push_array_items(config_parser::array_expression(expr)?, &mut items);
    Some(items)
}

fn push_array_items<'a>(array: &'a ArrayExpression<'a>, items: &mut ArrayItems<'a>) {
    for element in &array.elements {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                push_spread_items(&spread.argument, items);
            }
            ArrayExpressionElement::Elision(_) => {}
            element => {
                if let Some(expr) = element.as_expression() {
                    items.items.push(expr);
                }
            }
        }
    }
}

fn push_spread_items<'a>(expr: &'a Expression<'a>, items: &mut ArrayItems<'a>) {
    match expr.get_inner_expression() {
        Expression::ConditionalExpression(conditional) => {
            push_spread_items(&conditional.consequent, items);
            push_spread_items(&conditional.alternate, items);
        }
        // A spread of a falsy `a && x` throws, so only `x` can give items.
        Expression::LogicalExpression(logical) => {
            if logical.operator != LogicalOperator::And {
                push_spread_items(&logical.left, items);
            }
            push_spread_items(&logical.right, items);
        }
        inner => match config_parser::array_expression(inner) {
            Some(array) => push_array_items(array, items),
            None => items.complete = false,
        },
    }
}

/// The Playwright default `testMatch`, `**/*.@(spec|test).?(c|m)[jt]s?(x)`, as a glob.
const DEFAULT_TEST_MATCH_GLOB: &str = "*.{spec,test}.{ts,tsx,js,jsx,mts,cts,mjs,cjs}";

/// The items of a `testMatch` or `testIgnore` value: the items of an array
/// literal, or the value itself. The flag is false when an array has items
/// that the plugin cannot read.
fn matcher_items<'a>(expr: &'a Expression<'a>) -> (Vec<&'a Expression<'a>>, bool) {
    match array_items(expr) {
        Some(array) => (array.items, array.complete),
        None => (vec![expr], true),
    }
}

/// Read a `testMatch` value. A string, a regular expression, or an array of
/// them is static. An array with an item that the plugin cannot read, such as
/// a call or a spread of a variable, keeps the other items as
/// [`TestMatch::Partial`]. Any other value is dynamic.
fn read_test_match(expr: &Expression<'_>) -> ScopeValue<TestMatch> {
    let (items, mut complete) = matcher_items(expr);
    let mut matchers = Matchers::default();
    for item in items {
        if let Expression::RegExpLiteral(regex) = item.get_inner_expression() {
            let Some(names) = test_regex::translate(regex.regex.pattern.text.as_str()) else {
                return ScopeValue::Static(TestMatch::AnyScript {
                    untranslated_regex: true,
                });
            };
            // With the `m` flag, `$` also matches before a line break inside
            // the path, so a name can end before the end of the file name.
            let multiline = regex.regex.flags.contains(RegExpFlags::M);
            matchers
                .names
                .extend(names.into_iter().map(|name| test_regex::RegexName {
                    at_end: name.at_end && !multiline,
                    ..name
                }));
        } else if let Some(glob) = config_parser::expression_to_path_string(item) {
            if !is_usable_glob(&glob) {
                return ScopeValue::Static(TestMatch::AnyScript {
                    untranslated_regex: false,
                });
            }
            matchers.globs.push(glob);
        } else {
            complete = false;
        }
    }
    match (complete, config_parser::array_expression(expr).is_some()) {
        (true, _) => ScopeValue::Static(TestMatch::Known(matchers)),
        (false, true) => ScopeValue::Static(TestMatch::Partial(matchers)),
        (false, false) => ScopeValue::Dynamic,
    }
}

/// Read a `testIgnore` value as globs relative to `testDir`. An item without
/// a translation is left out, so the plugin keeps more files as entry
/// points, never fewer. Playwright matches a glob without case sensitivity,
/// and a regular expression with its own case unless it has the `i` flag.
///
/// Only an item that applies on every run counts: a direct array item, not
/// the item of a spread, because a spread can pick its items by environment.
/// A string counts only as a literal, not as the result of a call such as
/// `path.join`. A glob with braces, and a regular expression with the `y` or
/// `g` flag, are left out: minimatch reads a brace group without a comma as
/// literal text, and those flags make the match depend on state.
fn read_test_ignore(expr: &Expression<'_>) -> IgnoreGlobs {
    let items: Vec<&Expression<'_>> = match config_parser::array_expression(expr) {
        Some(array) => array
            .elements
            .iter()
            .filter(|element| !matches!(element, ArrayExpressionElement::SpreadElement(_)))
            .filter_map(ArrayExpressionElement::as_expression)
            .collect(),
        None => vec![expr],
    };
    let mut globs = Vec::new();
    for item in items {
        match item.get_inner_expression() {
            Expression::RegExpLiteral(regex) => {
                let flags = regex.regex.flags;
                if flags.intersects(RegExpFlags::Y | RegExpFlags::G) {
                    continue;
                }
                let case_insensitive = flags.contains(RegExpFlags::I);
                for name in
                    test_regex::translate(regex.regex.pattern.text.as_str()).unwrap_or_default()
                {
                    globs.extend(name.ignore_globs(case_insensitive).unwrap_or_default());
                }
            }
            Expression::StringLiteral(literal) => {
                let text = literal.value.text();
                let glob: &str = &text;
                if is_usable_glob(glob) && !glob.contains(['(', '!', '@', '+', '{', '}']) {
                    let glob = glob.strip_prefix("**/").unwrap_or(glob);
                    globs.push(format!("**/{}", case_insensitive_glob(glob)));
                }
            }
            _ => {}
        }
    }
    IgnoreGlobs {
        globs,
        span: expr.span(),
    }
}

/// Whether a `testMatch` glob can become an entry glob below `testDir`. A
/// glob that names a path outside `testDir`, a glob with a character class
/// or an escape, and a glob with `..` (such as the numeric range `{1..2}`,
/// which globset does not expand) cannot. A glob can have extglob groups,
/// such as `*.@(spec|test).ts`. [`matches_only_below_test_dir`] checks a
/// directory part of a glob.
fn is_usable_glob(glob: &str) -> bool {
    !glob.is_empty()
        && !glob.starts_with('/')
        && !glob.contains("..")
        && glob.is_ascii()
        && !glob.contains(['[', '\\'])
        && glob.split('{').skip(1).all(|group| {
            group
                .split_once('}')
                .is_some_and(|(inner, _)| inner.contains(','))
        })
}

/// Playwright matches filenames without case sensitivity. Globset has no
/// per-pattern flag in entry rules, so expand ASCII letters into character
/// classes. Patterns with existing classes or escapes use the broad fallback.
fn case_insensitive_glob(glob: &str) -> String {
    let mut pattern = String::new();
    for ch in glob.chars() {
        if ch.is_ascii_alphabetic() {
            pattern.push('[');
            pattern.push(ch.to_ascii_lowercase());
            pattern.push(ch.to_ascii_uppercase());
            pattern.push(']');
        } else {
            pattern.push(ch);
        }
    }
    pattern
}

/// `testDir` as a project-root-relative directory prefix with a trailing `/`,
/// or an empty prefix for the root itself. `testDir` is relative to the
/// config file directory. Returns `None` for a directory outside the root.
fn test_dir_prefix(test_dir: &str, root: &Path, config_dir: &Path) -> Option<String> {
    let dir = config_parser::lexical_normalize(
        &config_dir.join(config_parser::path_from_config_string(test_dir)),
    );
    let relative = dir
        .strip_prefix(config_parser::lexical_normalize(root))
        .ok()?;
    let relative = globset::escape(&config_parser::path_to_config_string(relative));
    Some(if relative.is_empty() {
        String::new()
    } else {
        format!("{relative}/")
    })
}

/// Parse Playwright `webServer.command` entries (object and array forms) into
/// referenced dependencies and reachable setup files.
///
/// Each command is run through the shared script parser ([`scripts::analyze_command`]),
/// so invoked npm binaries are credited as dependencies and local file arguments are
/// seeded as support entry files exactly as they would be in a package.json script.
/// `config_dir` is the directory of the config file: file arguments resolve there by
/// default, matching Playwright's `webServer.cwd` default. A `webServer.cwd` (per
/// object, or per array element) overrides that base, resolved relative to `config_dir`
/// (an absolute cwd replaces it). `root` is the project root, used only for
/// binary-to-package resolution (it owns `node_modules`). Commands that delegate to a
/// package manager (`npm run start`, `yarn dev`) credit nothing, since the underlying
/// script's own dependencies are analyzed separately.
///
/// The directories of the apps that the commands start below `config_dir`
/// go to `app_dirs` (see [`super::web_server_app`]).
fn collect_web_server(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    config_dir: &Path,
) -> WebServer {
    let mut commands: Vec<(String, Option<String>)> = Vec::new();

    if let Some(command) = ast.command(&["webServer", "command"]) {
        let cwd = ast.string(&["webServer", "cwd"]);
        commands.push((command, cwd));
    }

    commands.extend(ast.array_object_command_pairs(&["webServer"], "command", "cwd"));

    let mut referenced_dependencies = Vec::new();
    let mut setup_files = Vec::new();
    let mut app_dirs = Vec::new();

    for (command, cwd) in commands {
        let analysis = scripts::analyze_command(&command, root, &FxHashMap::default());
        referenced_dependencies.extend(analysis.used_packages);

        let base = cwd.map_or_else(
            || config_dir.to_path_buf(),
            |dir| config_dir.join(dir.trim_start_matches("./")),
        );
        app_dirs.extend(web_server_app::entered_app_dirs(
            &command, &base, config_dir,
        ));
        for file in analysis
            .config_files
            .into_iter()
            .chain(analysis.entry_files)
        {
            setup_files.push(base.join(file.trim_start_matches("./")));
        }
    }

    WebServer {
        referenced_dependencies,
        setup_files,
        app_dirs,
    }
}

/// What the `webServer` commands of a Playwright config contribute.
struct WebServer {
    referenced_dependencies: Vec<String>,
    setup_files: Vec<PathBuf>,
    app_dirs: Vec<PathBuf>,
}

#[cfg(test)]
mod tests;
