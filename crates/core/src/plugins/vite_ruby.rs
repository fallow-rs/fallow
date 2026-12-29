//! Vite Ruby plugin.
//!
//! Vite Ruby (`vite-plugin-ruby` and `vite-plugin-rails`) builds entry points
//! that Ruby views load through tags such as `vite_typescript_tag` and
//! `vite_javascript_tag`, so no JavaScript module imports them.
//!
//! Configuration lives in `config/vite.json`, organized under `"all"` and
//! environment keys such as `"development"`, `"production"`, and `"test"`.
//! Defaults match Vite Ruby's `default.vite.json`:
//!
//! - `sourceCodeDir`: `"app/frontend"`
//! - `entrypointsDir`: `"entrypoints"` (relative to `sourceCodeDir`)
//! - `additionalEntrypoints`: `["~/{assets,fonts,icons,images}/**/*"]`
//! - `ssrBuildEnabled`: `false`
//! - `ssrEntrypoint`: `"~/ssr/ssr.{js,ts,jsx,tsx}"`
//!
//! Vite Ruby also maps `~/` and `@/` to `sourceCodeDir`. When environments
//! configure distinct `sourceCodeDir` roots, directory-scoped aliases resolve
//! each tree to its own root.
//!
//! Static `build.ssr` overrides in `vite.config.*` stay unread; only JSON
//! configuration in `config/vite.json` is parsed.

use std::path::Path;

use fallow_config::EntryPointRole;
use fallow_graph::resolve::ScopedPathAlias;
use oxc_ast::ast::{CallExpression, ImportDeclaration, ImportExpression};
use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use super::vite_plus::VITE_CONFIG_FILES;
use super::{PathRule, Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["vite-plugin-ruby", "vite-plugin-rails"];

const CONFIG_PATH: &str = "config/vite.json";

const CONFIG_PATTERNS: &[&str] = &[CONFIG_PATH];

const ALWAYS_USED: &[&str] = &[CONFIG_PATH, "config/vite.rb"];

const TOOLING_DEPENDENCIES: &[&str] = ENABLERS;

const DEFAULT_SOURCE_CODE_DIR: &str = "app/frontend";

const DEFAULT_ENTRYPOINTS_DIR: &str = "entrypoints";

const DEFAULT_ADDITIONAL_ENTRYPOINTS: &[&str] = &["~/{assets,fonts,icons,images}/**/*"];

const DEFAULT_SSR_ENTRYPOINT: &str = "~/ssr/ssr.{js,ts,jsx,tsx}";

const STANDARD_ENVIRONMENTS: &[&str] = &["development", "production", "test"];

const ENTRY_PATTERNS: &[&str] = &[
    "app/frontend/entrypoints/**/*",
    "app/frontend/{assets,fonts,icons,images}/**/*",
];

/// Parsed overrides from a single `config/vite.json` environment block.
#[derive(Default)]
struct PartialEnvConfig {
    source_code_dir: Option<String>,
    entrypoints_dir: Option<String>,
    additional_entrypoints: Option<Vec<String>>,
    ssr_build_enabled: Option<bool>,
    ssr_entrypoint: Option<String>,
}

/// Borrowed view of the effective Vite Ruby path configuration for one
/// environment, avoiding clones of inherited glob lists across modes.
#[derive(Clone, Copy)]
struct ResolvedEnvConfig<'a> {
    source_code_dir: &'a str,
    entrypoints_dir: &'a str,
    additional_entrypoints: &'a [String],
    ssr_build_enabled: bool,
    ssr_entrypoint: &'a str,
}

impl<'a> ResolvedEnvConfig<'a> {
    fn with_overrides(&self, overrides: &'a PartialEnvConfig) -> Self {
        Self {
            source_code_dir: overrides
                .source_code_dir
                .as_deref()
                .unwrap_or(self.source_code_dir),
            entrypoints_dir: overrides
                .entrypoints_dir
                .as_deref()
                .unwrap_or(self.entrypoints_dir),
            additional_entrypoints: overrides
                .additional_entrypoints
                .as_deref()
                .unwrap_or(self.additional_entrypoints),
            ssr_build_enabled: overrides
                .ssr_build_enabled
                .unwrap_or(self.ssr_build_enabled),
            ssr_entrypoint: overrides
                .ssr_entrypoint
                .as_deref()
                .unwrap_or(self.ssr_entrypoint),
        }
    }
}

pub struct ViteRubyPlugin;

impl Plugin for ViteRubyPlugin {
    fn name(&self) -> &'static str {
        "vite-ruby"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    /// Activate on `vite-plugin-ruby` or `vite-plugin-rails` in `package.json`,
    /// or when a root `vite.config.*` imports or requires either package.
    fn is_enabled_with_deps(&self, deps: &[String], root: &Path) -> bool {
        deps.iter().any(|dep| ENABLERS.contains(&dep.as_str()))
            || VITE_CONFIG_FILES.iter().any(|name| {
                let path = root.join(name);
                crate::discover::project_read::read_project_file(root, &path)
                    .is_some_and(|source| imports_vite_ruby(&source, &path))
            })
    }

    fn entry_point_role(&self) -> EntryPointRole {
        EntryPointRole::Runtime
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn entry_pattern_rules(&self) -> Vec<PathRule> {
        ENTRY_PATTERNS
            .iter()
            .map(|pattern| {
                let mut rule = PathRule::from_static(pattern);
                rule.package_relative = true;
                rule
            })
            .collect()
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn path_aliases(&self, root: &Path) -> Vec<(&'static str, String)> {
        let dirs = effective_source_code_dirs(root);
        let default_dir = dirs
            .into_iter()
            .next()
            .unwrap_or_else(|| DEFAULT_SOURCE_CODE_DIR.to_string());
        vec![("~/", default_dir.clone()), ("@/", default_dir)]
    }

    fn scoped_path_aliases(&self, root: &Path) -> Vec<ScopedPathAlias> {
        let dirs = effective_source_code_dirs(root);
        if dirs.len() <= 1 {
            return Vec::new();
        }
        let mut aliases = Vec::with_capacity(dirs.len() * 2);
        for dir in dirs {
            if dir.is_empty() {
                continue;
            }
            aliases.push(ScopedPathAlias {
                scope: dir.clone(),
                prefix: "~/".to_string(),
                replacement: dir.clone(),
                fallback_scope: None,
            });
            aliases.push(ScopedPathAlias {
                scope: dir.clone(),
                prefix: "@/".to_string(),
                replacement: dir,
                fallback_scope: None,
            });
        }
        aliases
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let source = ast.source;
        if !is_root_vite_json(config_path, root) {
            return PluginResult::default();
        }
        resolve_vite_json(source)
    }
}

/// Whether `source` imports or requires `vite-plugin-ruby` or `vite-plugin-rails`.
fn imports_vite_ruby(source: &str, path: &Path) -> bool {
    if !source.contains("vite-plugin-ruby") && !source.contains("vite-plugin-rails") {
        return false;
    }
    config_parser::ParsedConfigAst::with(source, path, |ast| {
        ast.read(|program| {
            let mut detector = EnablerImportDetector { found: false };
            detector.visit_program(program);
            Some(detector.found)
        })
    })
    .unwrap_or(false)
}

struct EnablerImportDetector {
    found: bool,
}

impl EnablerImportDetector {
    fn check_specifier(&mut self, specifier: &str) {
        let package = crate::resolve::extract_package_name(specifier);
        if ENABLERS.contains(&package.as_str()) {
            self.found = true;
        }
    }
}

impl<'a> Visit<'a> for EnablerImportDetector {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        if self.found {
            return;
        }
        if let Some(specifier) = decl.source.value.as_str() {
            self.check_specifier(specifier);
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.found {
            return;
        }
        if config_parser::is_require_call(call)
            && let Some(arg) = call.arguments.first().and_then(|arg| arg.as_expression())
            && let Some(specifier) = config_parser::expression_to_string(arg)
        {
            self.check_specifier(&specifier);
        }
        if !self.found {
            walk::walk_call_expression(self, call);
        }
    }

    fn visit_import_expression(&mut self, expr: &ImportExpression<'a>) {
        if self.found {
            return;
        }
        if let Some(specifier) = config_parser::expression_to_string(&expr.source) {
            self.check_specifier(&specifier);
        }
        if !self.found {
            walk::walk_import_expression(self, expr);
        }
    }
}

/// Vite Ruby reads `config/vite.json` from the project root only. Nested files
/// (such as test fixtures) must not replace the project's entry points.
fn is_root_vite_json(config_path: &Path, root: &Path) -> bool {
    config_path
        .strip_prefix(root)
        .is_ok_and(|rel| rel == Path::new("config").join("vite.json"))
}

/// Read the effective normalized `sourceCodeDir` roots from `<root>/config/vite.json`.
/// Falls back to the default `app/frontend` when the file is absent or invalid.
fn effective_source_code_dirs(root: &Path) -> Vec<String> {
    let config_path = root.join("config").join("vite.json");
    let Some(source) = crate::discover::project_read::read_project_file(root, &config_path) else {
        return vec![DEFAULT_SOURCE_CODE_DIR.to_string()];
    };
    let dirs = source_code_dirs_from_json(&source);
    if dirs.is_empty() {
        vec![DEFAULT_SOURCE_CODE_DIR.to_string()]
    } else {
        dirs
    }
}

fn source_code_dirs_from_json(source: &str) -> Vec<String> {
    let Some(root_obj) = parse_json_object(source) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut seen = FxHashSet::default();
    visit_resolved_environments(&root_obj, |env| {
        if let Some(normalized) = normalize_relative_dir(env.source_code_dir)
            && seen.insert(normalized.clone())
        {
            dirs.push(normalized);
        }
    });
    dirs
}

fn resolve_vite_json(source: &str) -> PluginResult {
    let mut result = PluginResult::default();
    let Some(root_obj) = parse_json_object(source) else {
        return result;
    };

    let mut seen = FxHashSet::default();
    visit_resolved_environments(&root_obj, |env| {
        push_environment_rules(env, &mut result, &mut seen);
    });

    if !result.entry_patterns.is_empty() {
        result.replace_entry_patterns = true;
    }
    result
}

fn parse_json_object(source: &str) -> Option<Map<String, Value>> {
    let trimmed = source.trim_start_matches('\u{feff}');
    match serde_json::from_str::<Value>(trimmed).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Stream every effective environment configuration from `config/vite.json`.
///
/// Vite Ruby merges `{ ...defaultConfig, ...all, ...mode }` for the active
/// mode. Any omitted standard environment (`development`, `production`, `test`)
/// inherits `{ ...defaultConfig, ...all }`, so the base configuration is kept
/// unless every standard mode supplies its own block.
fn visit_resolved_environments(
    root_obj: &Map<String, Value>,
    mut visit: impl FnMut(ResolvedEnvConfig<'_>),
) {
    let default_additional: Vec<String> = DEFAULT_ADDITIONAL_ENTRYPOINTS
        .iter()
        .map(|pattern| (*pattern).to_string())
        .collect();
    let defaults = ResolvedEnvConfig {
        source_code_dir: DEFAULT_SOURCE_CODE_DIR,
        entrypoints_dir: DEFAULT_ENTRYPOINTS_DIR,
        additional_entrypoints: &default_additional,
        ssr_build_enabled: false,
        ssr_entrypoint: DEFAULT_SSR_ENTRYPOINT,
    };
    let all_overrides = root_obj
        .get("all")
        .and_then(Value::as_object)
        .map(parse_env_config);
    let base = all_overrides
        .as_ref()
        .map_or(defaults, |overrides| defaults.with_overrides(overrides));

    let mut env_keys: Vec<&String> = root_obj
        .iter()
        .filter_map(|(key, val)| (key != "all" && val.is_object()).then_some(key))
        .collect();
    env_keys.sort_unstable();

    let all_standard_modes_present = STANDARD_ENVIRONMENTS
        .iter()
        .all(|mode| env_keys.iter().any(|key| key.as_str() == *mode));

    if all_overrides.is_some() || !all_standard_modes_present {
        visit(base);
    }
    for key in env_keys {
        if let Some(env_obj) = root_obj.get(key).and_then(Value::as_object) {
            let overrides = parse_env_config(env_obj);
            visit(base.with_overrides(&overrides));
        }
    }
}

fn parse_env_config(obj: &Map<String, Value>) -> PartialEnvConfig {
    let additional_entrypoints = obj
        .get("additionalEntrypoints")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        });
    PartialEnvConfig {
        source_code_dir: non_empty_string(obj, "sourceCodeDir"),
        entrypoints_dir: non_empty_string(obj, "entrypointsDir"),
        additional_entrypoints,
        ssr_build_enabled: obj.get("ssrBuildEnabled").and_then(Value::as_bool),
        ssr_entrypoint: non_empty_string(obj, "ssrEntrypoint"),
    }
}

fn non_empty_string(obj: &Map<String, Value>, key: &str) -> Option<String> {
    let value = obj.get(key)?.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn push_environment_rules(
    env: ResolvedEnvConfig<'_>,
    result: &mut PluginResult,
    seen: &mut FxHashSet<PathRule>,
) {
    let Some(source_code_dir) = normalize_relative_dir(env.source_code_dir) else {
        return;
    };

    if let Some(entrypoints_dir) = join_relative_dir(&source_code_dir, env.entrypoints_dir) {
        let pattern = if entrypoints_dir.is_empty() {
            "**/*".to_string()
        } else {
            format!("{}/**/*", globset::escape(&entrypoints_dir))
        };
        push_unique_rule(result, seen, package_relative_rule(PathRule::new(pattern)));
    }

    for raw_pattern in env.additional_entrypoints {
        if let Some(pattern) = resolve_glob_pattern(raw_pattern, &source_code_dir) {
            push_unique_rule(
                result,
                seen,
                package_relative_rule(PathRule::from_extglob(&pattern)),
            );
        }
    }

    if env.ssr_build_enabled
        && let Some(pattern) = resolve_glob_pattern(env.ssr_entrypoint, &source_code_dir)
    {
        push_unique_rule(
            result,
            seen,
            package_relative_rule(PathRule::from_extglob(&pattern)),
        );
    }
}

const fn package_relative_rule(mut rule: PathRule) -> PathRule {
    rule.package_relative = true;
    rule
}

fn push_unique_rule(result: &mut PluginResult, seen: &mut FxHashSet<PathRule>, rule: PathRule) {
    if seen.insert(rule.clone()) {
        result.entry_patterns.push(rule);
    }
}

/// Normalize a literal relative directory path to forward-slash segments.
/// Returns `None` for absolute paths or paths that escape the project root.
fn normalize_relative_dir(raw: &str) -> Option<String> {
    let normalized = raw.trim().replace('\\', "/");
    if is_absolute_config_path(&normalized) {
        return None;
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in normalized.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/"))
}

/// Join a literal `child` directory onto an already-normalized `base` directory.
fn join_relative_dir(base: &str, child: &str) -> Option<String> {
    let normalized_child = child.trim().replace('\\', "/");
    if is_absolute_config_path(&normalized_child) {
        return None;
    }
    let mut segments: Vec<&str> = if base.is_empty() {
        Vec::new()
    } else {
        base.split('/').collect()
    };
    for segment in normalized_child.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/"))
}

/// Resolve a Vite Ruby glob pattern (from `additionalEntrypoints` or
/// `ssrEntrypoint`), expanding a leading `~/` to `source_code_dir`.
fn resolve_glob_pattern(raw: &str, source_code_dir: &str) -> Option<String> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() {
        return None;
    }
    let (use_source_dir, remainder) = match normalized.strip_prefix("~/") {
        Some(rest) => (true, rest),
        None => (false, normalized.as_str()),
    };
    if is_absolute_config_path(remainder) {
        return None;
    }

    let mut literal_segments: Vec<&str> = if use_source_dir && !source_code_dir.is_empty() {
        source_code_dir.split('/').collect()
    } else {
        Vec::new()
    };
    let mut glob_segments: Vec<&str> = Vec::new();
    let mut in_glob = false;

    for segment in remainder.split('/') {
        if !in_glob {
            match segment {
                "" | "." => {}
                ".." => {
                    literal_segments.pop()?;
                }
                other if segment_has_glob_syntax(other) => {
                    in_glob = true;
                    glob_segments.push(other);
                }
                other => literal_segments.push(other),
            }
        } else if segment == ".." {
            return None;
        } else if !segment.is_empty() && segment != "." {
            glob_segments.push(segment);
        }
    }

    if literal_segments.is_empty() && glob_segments.is_empty() {
        return None;
    }

    let mut parts: Vec<String> = literal_segments.into_iter().map(globset::escape).collect();
    parts.extend(glob_segments.into_iter().map(ToOwned::to_owned));
    Some(parts.join("/"))
}

fn is_absolute_config_path(path: &str) -> bool {
    path.starts_with('/')
        || (path.len() >= 2
            && path.as_bytes()[0].is_ascii_alphabetic()
            && path.as_bytes()[1] == b':')
}

fn segment_has_glob_syntax(segment: &str) -> bool {
    segment.contains(['*', '?', '[', ']', '{', '}', '('])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(source: &str) -> Vec<String> {
        ViteRubyPlugin
            .resolve_fixture(
                Path::new("/project/config/vite.json"),
                source,
                Path::new("/project"),
            )
            .entry_patterns
            .into_iter()
            .map(|rule| rule.pattern)
            .collect()
    }

    #[test]
    fn default_all_block_produces_entrypoints_and_default_additional_entrypoints() {
        let source =
            r#"{ "all": { "sourceCodeDir": "app/frontend", "watchAdditionalPaths": [] } }"#;
        assert_eq!(
            patterns(source),
            vec![
                "app/frontend/entrypoints/**/*",
                "app/frontend/{assets,fonts,icons,images}/**/*",
            ]
        );
    }

    #[test]
    fn custom_dirs_and_additional_entrypoints_expand_tilde_and_escape_literal_dir() {
        let source = r#"{
            "all": {
                "sourceCodeDir": "app/[v2]",
                "entrypointsDir": "packs",
                "additionalEntrypoints": [
                    "~/widgets/*.ts",
                    "~/../shared/boot.ts",
                    "app/components/**/*_component.js"
                ]
            }
        }"#;
        assert_eq!(
            patterns(source),
            vec![
                "app/[[]v2[]]/packs/**/*",
                "app/[[]v2[]]/widgets/*.ts",
                "app/shared/boot.ts",
                "app/components/**/*_component.js",
            ]
        );
    }

    #[test]
    fn empty_additional_entrypoints_disables_default_asset_globs() {
        let source = r#"{ "all": { "additionalEntrypoints": [] } }"#;
        assert_eq!(patterns(source), vec!["app/frontend/entrypoints/**/*"]);
    }

    #[test]
    fn environment_blocks_merge_over_all_and_defaults() {
        let source = r#"{
            "all": {
                "sourceCodeDir": "client",
                "additionalEntrypoints": []
            },
            "development": {
                "additionalEntrypoints": ["~/dev/**/*.ts"]
            },
            "production": {
                "entrypointsDir": "prod_entries",
                "ssrBuildEnabled": true
            }
        }"#;
        assert_eq!(
            patterns(source),
            vec![
                "client/entrypoints/**/*",
                "client/dev/**/*.ts",
                "client/prod_entries/**/*",
                "client/ssr/ssr.{js,ts,jsx,tsx}",
            ]
        );
    }

    #[test]
    fn omitted_standard_environments_keep_defaults_equivalently_with_or_without_empty_all() {
        let without_all =
            r#"{ "production": { "sourceCodeDir": "client", "additionalEntrypoints": [] } }"#;
        let with_empty_all = r#"{ "all": {}, "production": { "sourceCodeDir": "client", "additionalEntrypoints": [] } }"#;
        let expected = vec![
            "app/frontend/entrypoints/**/*",
            "app/frontend/{assets,fonts,icons,images}/**/*",
            "client/entrypoints/**/*",
        ];
        assert_eq!(patterns(without_all), expected);
        assert_eq!(patterns(with_empty_all), expected);
    }

    #[test]
    fn overriding_all_standard_environments_drops_unconfigured_default_dir() {
        let source = r#"{
            "development": { "sourceCodeDir": "client", "additionalEntrypoints": [] },
            "production": { "sourceCodeDir": "client", "additionalEntrypoints": [] },
            "test": { "sourceCodeDir": "client", "additionalEntrypoints": [] }
        }"#;
        assert_eq!(patterns(source), vec!["client/entrypoints/**/*"]);
    }

    #[test]
    fn static_and_dynamic_entry_rules_are_package_relative() {
        assert!(
            ViteRubyPlugin
                .entry_pattern_rules()
                .iter()
                .all(|rule| rule.package_relative)
        );
        let resolved = ViteRubyPlugin.resolve_fixture(
            Path::new("/project/config/vite.json"),
            r#"{ "all": { "sourceCodeDir": "app/frontend" } }"#,
            Path::new("/project"),
        );
        assert!(!resolved.entry_patterns.is_empty());
        assert!(
            resolved
                .entry_patterns
                .iter()
                .all(|rule| rule.package_relative)
        );
    }

    #[test]
    fn nested_vite_json_and_escaping_paths_are_ignored() {
        let nested = ViteRubyPlugin.resolve_fixture(
            Path::new("/project/spec/fixtures/config/vite.json"),
            r#"{ "all": { "sourceCodeDir": "fixture/src" } }"#,
            Path::new("/project"),
        );
        assert!(nested.entry_patterns.is_empty());
        assert!(!nested.replace_entry_patterns);

        let escaping = r#"{
            "all": {
                "sourceCodeDir": "app/frontend",
                "additionalEntrypoints": ["../../outside/**/*.ts", "/etc/passwd", "~/../../../escape.ts"]
            }
        }"#;
        assert_eq!(patterns(escaping), vec!["app/frontend/entrypoints/**/*"]);
    }

    #[test]
    fn source_code_dirs_for_aliases_cover_all_effective_environments() {
        assert_eq!(
            source_code_dirs_from_json(r#"{ "all": { "sourceCodeDir": "./client/" } }"#),
            vec!["client".to_string()]
        );
        assert_eq!(
            source_code_dirs_from_json(
                r#"{ "all": { "sourceCodeDir": "client" }, "production": { "sourceCodeDir": "release" } }"#
            ),
            vec!["client".to_string(), "release".to_string()]
        );
        assert_eq!(
            source_code_dirs_from_json(r#"{ "production": { "sourceCodeDir": "release" } }"#),
            vec!["app/frontend".to_string(), "release".to_string()]
        );
        assert_eq!(
            source_code_dirs_from_json(
                r#"{ "development": { "sourceCodeDir": "." }, "production": { "sourceCodeDir": "." }, "test": { "sourceCodeDir": "." } }"#
            ),
            vec![String::new()]
        );
    }

    #[test]
    fn vite_config_import_detection_matches_ruby_and_rails_packages() {
        let path = Path::new("/project/vite.config.ts");
        assert!(imports_vite_ruby(
            "import RubyPlugin from 'vite-plugin-ruby';\nexport default { plugins: [RubyPlugin()] };",
            path
        ));
        assert!(imports_vite_ruby(
            "const { default: RubyPlugin } = require('vite-plugin-ruby');",
            path
        ));
        assert!(imports_vite_ruby(
            "import ViteRails from 'vite-plugin-rails';",
            path
        ));
        assert!(!imports_vite_ruby(
            "// vite-plugin-ruby\nimport vue from '@vitejs/plugin-vue';",
            path
        ));
    }
}
