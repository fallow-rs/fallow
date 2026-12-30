//! Mocha test runner plugin.
//!
//! Detects Mocha projects and marks test files as entry points. Parses
//! `.mocharc.*` (JSON, JSONC, YAML, and JS/CJS/MJS) and the `mocha` key of
//! `package.json` for `spec`, `ignore`, `exclude`, `file`, `require`,
//! `node-option`, `reporter`, and `ui`.

use std::path::{Path, PathBuf};

use oxc_ast::ast::Expression;

use super::config_modules::{node_option_modules, package_dir, read_data_config};
use super::config_parser::{self, ParsedConfigAst};
use super::module_request::{
    has_glob_syntax, has_source_extension, is_local_module_specifier, names_project_file,
    push_local_module, resolve_local_module,
};
use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["mocha"];

const ENTRY_PATTERNS: &[&str] = &[
    "test/**/*.{ts,tsx,js,jsx}",
    "test/**/*.{cjs,mjs}",
    "tests/**/*.{ts,tsx,js,jsx}",
    "spec/**/*.{ts,tsx,js,jsx}",
    "**/*.test.{ts,tsx,js,jsx}",
    "**/*.spec.{ts,tsx,js,jsx}",
];

const CONFIG_PATTERNS: &[&str] = &[".mocharc.{json,jsonc,yaml,yml,js,cjs,mjs}"];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &["mocha", "@types/mocha", "ts-mocha"];

const SCRIPT_CONFIG_BINARIES: &[&str] = &["mocha"];

/// Extensions Mocha tries when a `spec` path has no source extension.
const SPEC_FILE_EXTENSIONS: &str = "js,cjs,mjs,jsx,ts,tsx,mts,cts";

/// Config keys whose values are modules that Mocha requires.
const REQUIRE_KEYS: &[&str] = &["require"];

/// Config keys whose values are Node.js options without the leading dashes.
const NODE_OPTION_KEYS: &[&str] = &["node-option", "nodeOption"];

/// Built-in Mocha reporters (from `mocha/lib/reporters/index.js`, lowercase).
const BUILTIN_REPORTERS: &[&str] = &[
    "base",
    "doc",
    "dot",
    "github-actions",
    "githubactions",
    "html",
    "json",
    "json-stream",
    "jsonstream",
    "landing",
    "list",
    "markdown",
    "min",
    "nyan",
    "progress",
    "spec",
    "tap",
    "xunit",
];

/// Built-in Mocha test interfaces (from `mocha/lib/interfaces/index.js`).
const BUILTIN_UIS: &[&str] = &["bdd", "tdd", "qunit", "exports"];

define_plugin! {
    struct MochaPlugin => "mocha",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "mocha",
    script_config_binaries: SCRIPT_CONFIG_BINARIES,
    resolve_config(ast, root) {
        resolve_mocha_config(ast, root, package_dir(ast, root))
    },
    resolve_script_config(ast, root, _project_root) {
        resolve_mocha_config(ast, root, root)
    },
}

/// The test files of one Mocha config. The plugin also keeps the default
/// entries for other commands that can run with a different config.
#[derive(Debug, Clone)]
pub struct MochaFiles {
    root: PathBuf,
    dir: PathBuf,
    raw_patterns: Vec<PathRule>,
    patterns: super::PathRuleIndex<()>,
    /// Files that Mocha loads before the rest of the suite.
    pub ordered: Vec<PathBuf>,
    /// The exports interface reads tests from an object.
    pub exports: bool,
}

impl MochaFiles {
    /// Construct from raw rules so cache replay rebuilds the compiled glob index.
    #[must_use]
    pub(crate) fn from_parts(
        root: PathBuf,
        dir: PathBuf,
        raw_patterns: Vec<PathRule>,
        ordered: Vec<PathBuf>,
        exports: bool,
    ) -> Self {
        let patterns =
            super::PathRuleIndex::build(raw_patterns.iter().map(|rule| (rule, ())), "Mocha test");
        Self {
            root,
            dir,
            raw_patterns,
            patterns,
            ordered,
            exports,
        }
    }

    /// The files that one of two configs of the same run selects.
    pub(super) fn join(files: &Self, other: &Self) -> Self {
        let mut raw_patterns = files.raw_patterns.clone();
        let mut ordered = files.ordered.clone();
        if raw_patterns.is_empty() || other.raw_patterns.is_empty() {
            // No pattern selects each file.
            raw_patterns.clear();
        } else {
            super::registry::push_missing(&mut raw_patterns, other.raw_patterns.clone());
        }
        super::registry::push_missing(&mut ordered, other.ordered.clone());
        Self::from_parts(
            files.root.clone(),
            files.dir.clone(),
            raw_patterns,
            ordered,
            files.exports || other.exports,
        )
    }

    #[must_use]
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub(crate) fn raw_patterns(&self) -> &[PathRule] {
        &self.raw_patterns
    }

    /// Whether this config selects a file in its package.
    #[must_use]
    pub fn selects(&self, path: &Path) -> Option<bool> {
        path.strip_prefix(&self.dir).ok()?;
        let relative = config_parser::path_to_config_string(path.strip_prefix(&self.root).ok()?);
        Some(self.patterns.is_empty() || self.patterns.any_match(&relative))
    }
}

/// Resolve a Mocha config against its working directory `dir`.
///
/// Mocha resolves `spec`, `ignore`/`exclude`, `file`, `require`, `reporter`,
/// and `ui` relative to the working directory running Mocha (the package root
/// for `--config`, or the nearest package directory for a discovered config).
fn resolve_mocha_config(ast: &ParsedConfigAst<'_, '_>, root: &Path, dir: &Path) -> PluginResult {
    let mut result = PluginResult::default();
    super::add_import_referenced_dependencies(&mut result, ast);

    let parsed = read_data_config(ast, extract_mocha_config);

    add_test_files(&mut result, &parsed, root, dir);

    for module in &parsed.modules {
        credit_mocha_module(&mut result, dir, module);
    }

    if let Some(reporter) = &parsed.reporter {
        let trimmed = reporter.trim();
        if !trimmed.is_empty()
            && !BUILTIN_REPORTERS.contains(&trimmed.to_ascii_lowercase().as_str())
        {
            credit_mocha_module(&mut result, dir, trimmed);
        }
    }

    if let Some(ui) = &parsed.ui {
        let trimmed = ui.trim();
        if !trimmed.is_empty() && !BUILTIN_UIS.contains(&trimmed.to_ascii_lowercase().as_str()) {
            credit_mocha_module(&mut result, dir, trimmed);
        }
    }

    result
}

fn add_test_files(result: &mut PluginResult, parsed: &MochaConfig, root: &Path, dir: &Path) {
    let excludes: Vec<String> = parsed
        .exclude
        .iter()
        .filter_map(|pattern| normalize_mocha_path(pattern))
        .map(|pattern| config_parser::pattern_from_root(dir, root, &pattern))
        .collect();

    result.accumulate_config_entry_patterns = true;
    for spec in &parsed.spec {
        for pattern in normalize_spec_patterns(dir, root, spec) {
            result
                .entry_patterns
                .push(PathRule::from_extglob(&pattern).with_excluded_extglobs(&excludes));
        }
    }

    for file in &parsed.file {
        let Some(normalized) = normalize_mocha_path(file) else {
            continue;
        };
        if has_glob_syntax(&normalized) {
            let pattern = config_parser::pattern_from_root(dir, root, &normalized);
            result.entry_patterns.push(PathRule::from_extglob(&pattern));
        } else {
            // Mocha loads ordered files before the rest of the suite. They
            // can declare tests or install hooks for every test.
            let path = resolve_local_module(dir, &normalized);
            if let Ok(relative) = path.strip_prefix(root) {
                let pattern = globset::escape(&config_parser::path_to_config_string(relative));
                result.entry_patterns.push(PathRule::new(pattern));
            }
            if !result.setup_files.contains(&path) {
                result.setup_files.push(path);
            }
        }
    }

    let exports = parsed.ui.as_deref() == Some("exports");
    if !result.entry_patterns.is_empty() || !excludes.is_empty() || exports {
        let defaults = PathRule::new("**/*").with_excluded_extglobs(&excludes);
        let raw_patterns: Vec<PathRule> = result
            .entry_patterns
            .iter()
            .chain((!parsed.fixed_tests).then_some(&defaults))
            .cloned()
            .collect();
        result.mocha_files = Some(Box::new(MochaFiles::from_parts(
            root.to_owned(),
            dir.to_owned(),
            raw_patterns,
            result.setup_files.clone(),
            exports,
        )));
    }
}

#[derive(Default)]
struct MochaConfig {
    spec: Vec<String>,
    fixed_tests: bool,
    exclude: Vec<String>,
    file: Vec<String>,
    modules: Vec<String>,
    reporter: Option<String>,
    ui: Option<String>,
}

fn extract_mocha_config(ast: &ParsedConfigAst<'_, '_>) -> MochaConfig {
    let mut modules: Vec<String> = REQUIRE_KEYS
        .iter()
        .flat_map(|key| ast.string_or_array(&[key]))
        .collect();
    for key in NODE_OPTION_KEYS {
        modules.extend(
            node_option_modules(&ast.string_or_array(&[key]))
                .into_iter()
                .map(str::to_owned),
        );
    }
    let spec = extract_spec_values(ast);
    // A dynamic list can select more files than its literal branches.
    let fixed_tests = !spec.is_empty()
        && ast
            .read(|program| {
                let obj = config_parser::find_config_object(program)?;
                let value = config_parser::property_expr(obj, "spec")?.without_parentheses();
                Some(match value {
                    Expression::ArrayExpression(array) => array.elements.iter().all(|element| {
                        matches!(element.as_expression(), Some(Expression::StringLiteral(_)))
                    }),
                    _ => matches!(value, Expression::StringLiteral(_)),
                })
            })
            .unwrap_or(false);
    let mut exclude = ast.string_or_array(&["ignore"]);
    exclude.extend(ast.string_or_array(&["exclude"]));
    MochaConfig {
        spec,
        fixed_tests,
        exclude,
        file: ast.string_or_array(&["file"]),
        modules,
        reporter: ast.string(&["reporter"]),
        ui: ast.string(&["ui"]),
    }
}

/// Extract `spec` patterns from `ast`, including branches of top-level or
/// array-nested ternary and logical expressions.
fn extract_spec_values(ast: &ParsedConfigAst<'_, '_>) -> Vec<String> {
    let mut specs = ast.string_or_array(&["spec"]);
    let extra = ast
        .read(|program| {
            let obj = config_parser::find_config_object(program)?;
            let value = config_parser::property_expr(obj, "spec")?;
            let mut branch_specs = Vec::new();
            collect_spec_leaf(value, &mut branch_specs);
            Some(branch_specs)
        })
        .unwrap_or_default();
    for spec in extra {
        if !specs.contains(&spec) {
            specs.push(spec);
        }
    }
    specs
}

fn collect_spec_leaf(expr: &Expression<'_>, out: &mut Vec<String>) {
    match expr.without_parentheses() {
        Expression::ArrayExpression(arr) => {
            for element in &arr.elements {
                if let Some(item) = element.as_expression() {
                    collect_spec_leaf(item, out);
                }
            }
        }
        Expression::ConditionalExpression(cond) => {
            collect_spec_leaf(&cond.consequent, out);
            collect_spec_leaf(&cond.alternate, out);
        }
        Expression::LogicalExpression(logic) => {
            collect_spec_leaf(&logic.left, out);
            collect_spec_leaf(&logic.right, out);
        }
        other => {
            if let Some(s) = config_parser::expression_to_string(other) {
                out.push(s);
            } else if let Some(path) = config_parser::expression_to_path(other) {
                out.push(config_parser::path_to_config_string(&path));
            }
        }
    }
}

/// Trim whitespace and normalize Windows path separators to POSIX slashes.
fn normalize_mocha_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.replace('\\', "/"))
}

/// Convert one Mocha `spec` value into root-relative glob patterns.
///
/// Mocha's `lookup-files.js` tries `<spec>.<ext>` when a non-glob path without
/// a source extension does not exist as a file, and walks it when it is a
/// directory (including dotted directories such as `checks.d` or `.`).
fn normalize_spec_patterns(dir: &Path, root: &Path, raw: &str) -> Vec<String> {
    let Some(normalized) = normalize_mocha_path(raw) else {
        return Vec::new();
    };
    let base = if let Ok(rel_dir) = dir.strip_prefix(root) {
        root.join(globset::escape(&config_parser::path_to_config_string(
            rel_dir,
        )))
    } else {
        dir.to_path_buf()
    };
    let joined = if Path::new(&normalized).is_absolute() {
        config_parser::path_from_config_string(&normalized)
    } else {
        base.join(config_parser::path_from_config_string(&normalized))
    };
    let lexical = config_parser::lexical_normalize(&joined);
    let Ok(relative) = lexical.strip_prefix(root) else {
        return Vec::new();
    };
    let pattern = config_parser::path_to_config_string(relative);
    if has_glob_syntax(&normalized) {
        return vec![pattern];
    }
    let trimmed = pattern.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return vec!["**/*".to_owned()];
    }
    if has_source_extension(trimmed) {
        return vec![trimmed.to_owned()];
    }
    vec![
        format!("{trimmed}.{{{SPEC_FILE_EXTENSIONS}}}"),
        format!("{trimmed}/**/*"),
    ]
}

/// Credit a module that Mocha loads from `dir`: a local file (with or without
/// a leading `./` when it exists in `dir`) or an npm package.
fn credit_mocha_module(result: &mut PluginResult, dir: &Path, specifier: &str) {
    let Some(normalized) = normalize_mocha_path(specifier) else {
        return;
    };
    if is_local_module_specifier(&normalized) || names_project_file(dir, &normalized) {
        push_local_module(result, dir, &normalized);
    } else if config_parser::is_package_specifier(&normalized) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(&normalized));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn resolve(path: &str, source: &str) -> PluginResult {
        MochaPlugin.resolve_fixture(Path::new(path), source, Path::new("/project"))
    }

    fn referenced(path: &str, source: &str) -> Vec<String> {
        let mut deps = resolve(path, source).referenced_dependencies;
        deps.sort_unstable();
        deps
    }

    #[test]
    fn require_string_credits_the_package() {
        assert_eq!(
            referenced("/project/.mocharc.json", r#"{"require":"tsx"}"#),
            ["tsx"]
        );
    }

    #[test]
    fn require_array_credits_packages_and_local_setup_files() {
        let result = resolve(
            "/project/.mocharc.json",
            r#"{"require":["ts-node/register","./test/setup.ts","@scope/hooks/register"]}"#,
        );
        let mut deps = result.referenced_dependencies;
        deps.sort_unstable();
        assert_eq!(deps, ["@scope/hooks", "ts-node"]);
        assert_eq!(result.setup_files, [Path::new("/project/test/setup.ts")]);
    }

    #[test]
    fn node_option_loaders_credit_the_package() {
        assert_eq!(
            referenced(
                "/project/.mocharc.json",
                r#"{"node-option":["import=tsx","loader=ts-node/esm","enable-source-maps"]}"#
            ),
            ["ts-node", "tsx"]
        );
    }

    #[test]
    fn ordered_files_and_test_patterns_select_entries_but_required_modules_do_not() {
        let result = resolve(
            "/project/.mocharc.json",
            r#"{"file":"./checks/first.js","spec":["checks/unit/*.js","checks/last.js"],
                "ignore":"checks/unit/skip.js","require":"./checks/hooks.js"}"#,
        );
        for path in ["checks/first.js", "checks/unit/math.js", "checks/last.js"] {
            assert!(super::super::entry_rules_match(&result, path), "{path}");
        }
        for path in ["checks/unit/skip.js", "checks/hooks.js"] {
            assert!(!super::super::entry_rules_match(&result, path), "{path}");
        }
    }

    #[test]
    fn javascript_config_credits_required_packages_and_spec() {
        let result = resolve(
            "/project/.mocharc.cjs",
            "module.exports = { require: ['tsx'], spec: 'checks/**/*.ts' };",
        );
        assert_eq!(result.referenced_dependencies, ["tsx"]);
        assert!(!result.replace_entry_patterns);
        assert!(super::super::entry_rules_match(&result, "checks/unit/a.ts"));
        assert!(!super::super::entry_rules_match(&result, "other/dead.ts"));
    }

    #[test]
    fn yaml_config_reads_require_spec_file_reporter_and_ui() {
        let source = "\
require:
  - ts-node/register
  - ./setup/hooks.js
file:
  - ./setup/bootstrap.js
spec: checks/**/*.js
ignore:
  - checks/fixtures/**/*.js
reporter: mochawesome
ui: mocha-ui-custom
";
        let result = resolve("/project/.mocharc.yml", source);
        let mut deps = result.referenced_dependencies.clone();
        deps.sort_unstable();
        assert_eq!(deps, ["mocha-ui-custom", "mochawesome", "ts-node"]);
        assert_eq!(
            result.setup_files,
            [
                Path::new("/project/setup/bootstrap.js"),
                Path::new("/project/setup/hooks.js"),
            ]
        );
        assert!(super::super::entry_rules_match(&result, "checks/a.js"));
        assert!(!super::super::entry_rules_match(
            &result,
            "checks/fixtures/helper.js"
        ));
    }

    #[test]
    fn spec_without_extension_and_dotted_dirs_and_dot_match_files() {
        let extless = resolve("/project/.mocharc.json", r#"{"spec":"checks/index"}"#);
        assert!(super::super::entry_rules_match(&extless, "checks/index.js"));
        assert!(super::super::entry_rules_match(
            &extless,
            "checks/index/a.js"
        ));
        assert!(!super::super::entry_rules_match(&extless, "checks/dead.js"));

        let dotted = resolve("/project/.mocharc.json", r#"{"spec":"checks.d"}"#);
        assert!(super::super::entry_rules_match(&dotted, "checks.d/a.js"));
        assert!(super::super::entry_rules_match(&dotted, "checks.d.js"));

        let dot = resolve("/project/.mocharc.json", r#"{"spec":"."}"#);
        assert!(super::super::entry_rules_match(&dot, "a.js"));
        assert!(super::super::entry_rules_match(&dot, "nested/a.js"));

        let tmp = tempfile::tempdir().expect("temp dir");
        let pkg_a = tmp.path().join("packages/a");
        std::fs::create_dir_all(&pkg_a).expect("create pkg dir");
        std::fs::write(pkg_a.join("package.json"), "{}").expect("write pkg");
        let nested_dot = MochaPlugin.resolve_fixture(
            &pkg_a.join(".mocharc.json"),
            r#"{"spec":"."}"#,
            tmp.path(),
        );
        assert!(super::super::entry_rules_match(
            &nested_dot,
            "packages/a/checks/x.js"
        ));
        assert!(!super::super::entry_rules_match(
            &nested_dot,
            "packages/b/checks/x.js"
        ));

        let bracket_pkg = tmp.path().join("packages/[a]");
        std::fs::create_dir_all(&bracket_pkg).expect("create bracket pkg dir");
        std::fs::write(bracket_pkg.join("package.json"), "{}").expect("write pkg");
        for spec_json in [r#"{"spec":"checks/**/*.js"}"#, r#"{"spec":"checks"}"#] {
            let bracket_result = MochaPlugin.resolve_fixture(
                &bracket_pkg.join(".mocharc.json"),
                spec_json,
                tmp.path(),
            );
            assert!(
                super::super::entry_rules_match(&bracket_result, "packages/[a]/checks/x.js"),
                "{spec_json}"
            );
        }
    }

    #[test]
    fn dynamic_and_ternary_specs_credit_readable_branches_and_keep_defaults() {
        let spread = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: ['checks/**/*.js', ...more] };",
        );
        assert!(!spread.replace_entry_patterns);
        assert!(super::super::entry_rules_match(&spread, "checks/a.js"));

        let conditional = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: ['e2e/*.js', process.env.ONLY || 'checks/**/*.js'] };",
        );
        assert!(!conditional.replace_entry_patterns);
        assert!(super::super::entry_rules_match(&conditional, "e2e/a.js"));
        assert!(super::super::entry_rules_match(&conditional, "checks/a.js"));

        let ternary = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: process.env.CI ? 'checks/ci/**/*.js' : 'checks/local/**/*.js' };",
        );
        assert!(super::super::entry_rules_match(&ternary, "checks/ci/a.js"));
        assert!(super::super::entry_rules_match(
            &ternary,
            "checks/local/a.js"
        ));

        let array_ternary = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: ['checks/a/**/*.js', process.env.CI ? 'e2e/ci/**/*.js' : 'e2e/local/**/*.js'] };",
        );
        assert!(super::super::entry_rules_match(
            &array_ternary,
            "checks/a/one.js"
        ));
        assert!(super::super::entry_rules_match(
            &array_ternary,
            "e2e/ci/two.js"
        ));
        assert!(super::super::entry_rules_match(
            &array_ternary,
            "e2e/local/three.js"
        ));

        let path_join = resolve(
            "/project/.mocharc.js",
            "const path = require('path'); module.exports = { spec: path.join(__dirname, 'checks/**/*.js') };",
        );
        assert!(super::super::entry_rules_match(&path_join, "checks/a.js"));

        let top_or = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: process.env.S || 'e2e/ci/**/*.js' };",
        );
        assert!(super::super::entry_rules_match(&top_or, "e2e/ci/x.js"));

        let top_nullish = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: process.env.S ?? 'e2e/nullish/**/*.js' };",
        );
        assert!(super::super::entry_rules_match(
            &top_nullish,
            "e2e/nullish/x.js"
        ));

        let top_or_array = resolve(
            "/project/.mocharc.js",
            "module.exports = { spec: process.env.S || ['e2e/a/**/*.js', 'e2e/b/**/*.js'] };",
        );
        assert!(super::super::entry_rules_match(&top_or_array, "e2e/a/x.js"));
        assert!(super::super::entry_rules_match(&top_or_array, "e2e/b/y.js"));
    }

    #[test]
    fn windows_separators_normalize_in_spec_and_local_modules() {
        let result = resolve(
            "/project/.mocharc.json",
            r#"{"spec":"checks\\**\\*.js","require":[".\\setup\\hooks.js"]}"#,
        );
        assert!(super::super::entry_rules_match(&result, "checks/unit/a.js"));
        assert_eq!(result.setup_files, [Path::new("/project/setup/hooks.js")]);
    }

    #[test]
    fn builtin_reporter_and_ui_are_not_credited_as_packages() {
        let result = resolve(
            "/project/.mocharc.json",
            r#"{"reporter":"spec","ui":"bdd"}"#,
        );
        assert!(result.referenced_dependencies.is_empty());
        assert!(result.setup_files.is_empty());
        assert!(!result.replace_entry_patterns);

        for reporter in [
            "github-actions",
            "GithubActions",
            "JSONStream",
            "json-stream",
        ] {
            let r = resolve(
                "/project/.mocharc.json",
                &format!(r#"{{"reporter":"{reporter}"}}"#),
            );
            assert!(r.referenced_dependencies.is_empty(), "{reporter}");
        }
    }

    #[test]
    fn local_reporter_and_ui_are_credited_as_setup_files() {
        let result = resolve(
            "/project/.mocharc.json",
            r#"{"reporter":"./reporters/custom.js","ui":"./ui/custom.js"}"#,
        );
        assert!(result.referenced_dependencies.is_empty());
        assert_eq!(
            result.setup_files,
            [
                Path::new("/project/reporters/custom.js"),
                Path::new("/project/ui/custom.js"),
            ]
        );
    }
}
