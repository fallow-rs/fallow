//! Report unused `package.json#imports` keys and missing local target files
//! referenced by `package.json#imports` or `package.json#exports`.

use std::path::Path;

use fallow_config::{PackageJson, Severity};
use fallow_types::extract::DynamicImportPattern;
use fallow_types::output_dead_code::{MissingPackageTargetFinding, UnusedPackageImportFinding};
use fallow_types::results::{MissingPackageTarget, UnusedPackageImport};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

use crate::discover::output_entry_source_file;
use crate::plugins::config_parser::lexical_normalize;

use super::DeadCodeDetectorInput;
use super::gitignored_targets::GitignoredTargets;
use super::package_json_utils::{dep_line, read_pkg_json_content};
use super::workspace_index::WorkspaceRootIndex;

/// Collected `#...` references owned by one package directory.
#[derive(Default)]
struct PackageHashReferences<'a> {
    exact: FxHashSet<&'a str>,
    patterns: Vec<(&'a str, Option<&'a str>, &'a [String])>,
    has_opaque_load: bool,
}

/// Find `#...` subpath mappings in `package.json#imports` that no file in the
/// owning package imports.
///
/// Skipped in `--production` mode and when the rule is `off`.
pub(super) fn run_unused_package_import_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<UnusedPackageImportFinding> {
    let config = input.config;
    if config.production() || config.rules.unused_package_imports == Severity::Off {
        return Vec::new();
    }

    let package_dirs = collect_package_dirs(&config.root, input.workspaces);
    let package_index = WorkspaceRootIndex::from_roots(package_dirs.iter().copied());
    let refs_by_package = collect_hash_references_by_package(input, &package_index);

    let mut findings = Vec::new();
    for pkg_dir in package_dirs {
        let Some(pkg) = load_package_json(pkg_dir, &config.root, input.pkg) else {
            continue;
        };
        let Some(imports_obj) = pkg.imports.as_ref().and_then(Value::as_object) else {
            continue;
        };

        let refs = refs_by_package.get(pkg_dir);
        let used_keys = collect_used_import_keys(imports_obj, refs);
        let has_opaque_load = refs.is_some_and(|r| r.has_opaque_load);
        let manifest_path = pkg_dir.join("package.json");
        let manifest_content = read_pkg_json_content(&manifest_path);
        let package_name = resolve_package_name(pkg_dir, &pkg);

        for (key, value) in imports_obj {
            if !key.starts_with('#')
                || value.is_null()
                || matches!(value, Value::Bool(false))
                || used_keys.contains(key.as_str())
                || (has_opaque_load && key.contains('*'))
            {
                continue;
            }
            let Some(target) = first_target_string(value) else {
                continue;
            };
            let line = dep_line(manifest_content.as_deref(), key, "imports");
            findings.push(UnusedPackageImportFinding::with_actions(
                UnusedPackageImport {
                    path: manifest_path.clone(),
                    package_name: package_name.clone(),
                    specifier: key.clone(),
                    target,
                    line,
                },
            ));
        }
    }

    fallow_types::sort_rows(&mut findings, |a, b| {
        a.import
            .path
            .cmp(&b.import.path)
            .then(a.import.line.cmp(&b.import.line))
            .then(a.import.specifier.cmp(&b.import.specifier))
    });
    findings
}

/// Find local target files referenced by `package.json#imports` or
/// `package.json#exports` that do not exist on disk and map to no build-output
/// source file or gitignored build output.
pub(super) fn run_missing_package_target_detector(
    input: DeadCodeDetectorInput<'_>,
) -> Vec<MissingPackageTargetFinding> {
    let config = input.config;
    if config.rules.missing_package_targets == Severity::Off {
        return Vec::new();
    }

    let package_dirs = collect_package_dirs(&config.root, input.workspaces);
    let mut gitignored = GitignoredTargets::new(&config.root);

    let mut findings = Vec::new();
    for pkg_dir in package_dirs {
        let Some(pkg) = load_package_json(pkg_dir, &config.root, input.pkg) else {
            continue;
        };
        if pkg.imports.is_none() && pkg.exports.is_none() {
            continue;
        }
        check_package_missing_targets(pkg_dir, &pkg, &mut gitignored, &mut findings);
    }

    fallow_types::sort_rows(&mut findings, |a, b| {
        a.target
            .path
            .cmp(&b.target.path)
            .then(a.target.line.cmp(&b.target.line))
            .then(a.target.field.cmp(&b.target.field))
            .then(a.target.specifier.cmp(&b.target.specifier))
            .then(a.target.target.cmp(&b.target.target))
    });
    findings
}

fn check_package_missing_targets(
    pkg_dir: &Path,
    pkg: &PackageJson,
    gitignored: &mut GitignoredTargets<'_>,
    findings: &mut Vec<MissingPackageTargetFinding>,
) {
    let mut entries: Vec<(&'static str, String, Vec<String>)> = Vec::new();
    if let Some(imports) = pkg.imports.as_ref() {
        for (specifier, targets) in collect_concrete_import_targets(imports) {
            entries.push(("imports", specifier, targets));
        }
    }
    if let Some(exports) = pkg.exports.as_ref() {
        for (specifier, targets) in collect_concrete_export_targets(exports) {
            entries.push(("exports", specifier, targets));
        }
    }
    if entries.is_empty() {
        return;
    }

    let manifest_path = pkg_dir.join("package.json");
    let manifest_content = read_pkg_json_content(&manifest_path);
    let package_name = resolve_package_name(pkg_dir, pkg);

    for (field, specifier, targets) in entries {
        for target in targets {
            if target_exists_or_is_build_output(pkg_dir, &target, gitignored) {
                continue;
            }
            let line = entry_line(manifest_content.as_deref(), &specifier, field);
            findings.push(MissingPackageTargetFinding::with_actions(
                MissingPackageTarget {
                    path: manifest_path.clone(),
                    package_name: package_name.clone(),
                    field: field.to_owned(),
                    specifier: specifier.clone(),
                    target,
                    line,
                },
            ));
        }
    }
}

fn target_exists_or_is_build_output(
    pkg_dir: &Path,
    target: &str,
    gitignored: &mut GitignoredTargets<'_>,
) -> bool {
    let pathname = target
        .split_once(['?', '#'])
        .map_or(target, |(path, _)| path);
    let rel = pathname.trim_start_matches("./");
    let candidate = lexical_normalize(&pkg_dir.join(rel));
    if !candidate.starts_with(pkg_dir) {
        return true;
    }
    if candidate.is_file() {
        return true;
    }
    if output_entry_source_file(pkg_dir, pathname).is_some() {
        return true;
    }
    gitignored.is_gitignored_path(&candidate)
}

fn collect_package_dirs<'a>(
    root: &'a Path,
    workspaces: &'a [fallow_config::WorkspaceInfo],
) -> Vec<&'a Path> {
    let mut dirs: Vec<&Path> = workspaces.iter().map(|ws| ws.root.as_path()).collect();
    dirs.push(root);
    dirs.sort_unstable();
    dirs.dedup();
    dirs
}

fn load_package_json<'a>(
    pkg_dir: &Path,
    root: &Path,
    root_pkg: Option<&'a PackageJson>,
) -> Option<std::borrow::Cow<'a, PackageJson>> {
    if pkg_dir == root
        && let Some(pkg) = root_pkg
    {
        return Some(std::borrow::Cow::Borrowed(pkg));
    }
    fallow_config::load_dir_package_json(pkg_dir).map(std::borrow::Cow::Owned)
}

fn resolve_package_name(pkg_dir: &Path, pkg: &PackageJson) -> String {
    pkg.name
        .as_deref()
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            pkg_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "package".to_owned())
}

fn record_dynamic_pattern<'a>(
    entry: &mut PackageHashReferences<'a>,
    pattern: &'a DynamicImportPattern,
) {
    if pattern.prefix.starts_with('#') {
        entry.patterns.push((
            pattern.prefix.as_str(),
            pattern.suffix.as_deref(),
            pattern.excludes.as_slice(),
        ));
    }
}

fn collect_hash_references_by_package<'a>(
    input: DeadCodeDetectorInput<'a>,
    package_index: &WorkspaceRootIndex<'a>,
) -> FxHashMap<&'a Path, PackageHashReferences<'a>> {
    let mut by_pkg: FxHashMap<&'a Path, PackageHashReferences<'a>> = FxHashMap::default();

    for resolved in input.resolved_modules {
        let Some(owner) = package_index.deepest_ancestor(&resolved.path) else {
            continue;
        };
        let entry = by_pkg.entry(owner).or_default();
        let sources = resolved
            .resolved_imports
            .iter()
            .map(|imp| imp.info.source.as_str())
            .chain(resolved.re_exports.iter().map(|re| re.info.source.as_str()))
            .chain(
                resolved
                    .resolved_dynamic_imports
                    .iter()
                    .map(|dyn_imp| dyn_imp.info.source.as_str()),
            )
            .chain(
                resolved
                    .resolved_augmentations
                    .iter()
                    .map(|aug| aug.info.source.as_str()),
            );
        for source in sources {
            if source.starts_with('#') {
                entry.exact.insert(source);
            }
        }
        for (pattern, _) in &resolved.resolved_dynamic_patterns {
            record_dynamic_pattern(entry, pattern);
        }
    }

    for module in input.modules {
        let Some(node) = input.graph.module(module.file_id) else {
            continue;
        };
        let Some(owner) = package_index.deepest_ancestor(&node.path) else {
            continue;
        };
        let entry = by_pkg.entry(owner).or_default();
        for (specifier, _) in module.package_resolve_specifiers() {
            if specifier.starts_with('#') {
                entry.exact.insert(specifier.as_str());
            }
        }
        for pattern in &module.dynamic_import_patterns {
            record_dynamic_pattern(entry, pattern);
        }
        if module.has_opaque_module_load() {
            entry.has_opaque_load = true;
        }
    }

    by_pkg
}

fn collect_used_import_keys<'a>(
    imports_obj: &'a Map<String, Value>,
    refs: Option<&PackageHashReferences<'_>>,
) -> FxHashSet<&'a str> {
    let mut used = FxHashSet::default();
    let Some(refs) = refs else {
        return used;
    };
    for &specifier in &refs.exact {
        if let Some(matched) = match_imports_key(imports_obj, specifier) {
            used.insert(matched);
        }
    }
    for &(prefix, suffix, excludes) in &refs.patterns {
        let compiled = CompiledDynamicPattern::new(prefix, suffix, excludes);
        for key in imports_obj.keys() {
            if compiled.matches_key(key) {
                used.insert(key.as_str());
            }
        }
    }
    used
}

struct CompiledDynamicPattern<'a> {
    prefix: &'a str,
    suffix: Option<&'a str>,
    first_glob: Option<usize>,
    include_matcher: Option<fallow_config::PathMatcher>,
    exclude_patterns: &'a [String],
    exclude_matchers: Vec<fallow_config::PathMatcher>,
}

impl<'a> CompiledDynamicPattern<'a> {
    fn new(prefix: &'a str, suffix: Option<&'a str>, excludes: &'a [String]) -> Self {
        let first_glob = if suffix.is_none() {
            prefix.find(['*', '?', '[', '{'])
        } else {
            None
        };
        let include_matcher = first_glob.and_then(|_| compile_safe_glob_matcher(prefix));
        let exclude_matchers = excludes
            .iter()
            .filter_map(|pat| compile_safe_glob_matcher(pat))
            .collect();
        Self {
            prefix,
            suffix,
            first_glob,
            include_matcher,
            exclude_patterns: excludes,
            exclude_matchers,
        }
    }

    fn is_excluded(&self, key: &str) -> bool {
        if key.contains('*') {
            self.exclude_patterns
                .iter()
                .any(|ex| exclusion_covers_wildcard_key(ex, key))
        } else {
            self.exclude_matchers.iter().any(|ex| ex.is_match(key))
        }
    }

    fn matches_key(&self, key: &str) -> bool {
        if !key.starts_with('#') || self.is_excluded(key) {
            return false;
        }
        if let Some(first_glob) = self.first_glob {
            if let Some(star) = key.find('*') {
                if key[star + 1..].contains('*') {
                    return false;
                }
                let glob_prefix = &self.prefix[..first_glob];
                let key_prefix = &key[..star];
                return glob_prefix.starts_with(key_prefix) || key_prefix.starts_with(glob_prefix);
            }
            return self
                .include_matcher
                .as_ref()
                .is_some_and(|matcher| matcher.is_match(key));
        }
        let clean_prefix = self.prefix.strip_suffix("**/").unwrap_or(self.prefix);
        let suffix = self.suffix.unwrap_or("");
        if let Some(star) = key.find('*') {
            if key[star + 1..].contains('*') {
                return false;
            }
            let key_prefix = &key[..star];
            let key_suffix = &key[star + 1..];
            let prefix_compatible =
                clean_prefix.starts_with(key_prefix) || key_prefix.starts_with(clean_prefix);
            let suffix_compatible = suffix.is_empty()
                || key_suffix.is_empty()
                || suffix.ends_with(key_suffix)
                || key_suffix.ends_with(suffix);
            prefix_compatible && suffix_compatible
        } else {
            key.starts_with(clean_prefix) && key.ends_with(suffix)
        }
    }
}

/// Whether an exclusion glob covers every possible specifier matched by a
/// wildcard manifest key such as `#pages/*.ts`. Narrower exclusions like
/// `#pages/?.ts` leave multi-character matches eligible and must not exclude
/// the wildcard key.
fn exclusion_covers_wildcard_key(exclude: &str, key: &str) -> bool {
    if exclude == key {
        return true;
    }
    if exclude.contains(['?', '[', '{']) {
        return false;
    }
    if let Some(ex_prefix) = exclude.strip_suffix("**") {
        return key.starts_with(ex_prefix);
    }
    if let Some((ex_prefix, ex_suffix)) = exclude.split_once('*')
        && !ex_suffix.contains('*')
        && let Some((key_prefix, key_suffix)) = key.split_once('*')
    {
        return key_prefix.starts_with(ex_prefix) && key_suffix.ends_with(ex_suffix);
    }
    false
}

fn compile_safe_glob_matcher(pattern: &str) -> Option<fallow_config::PathMatcher> {
    fallow_config::compile_path_glob(pattern)
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
}

#[cfg(test)]
fn dynamic_pattern_matches_key(prefix: &str, suffix: Option<&str>, key: &str) -> bool {
    CompiledDynamicPattern::new(prefix, suffix, &[]).matches_key(key)
}

/// Match a `#...` specifier against `package.json#imports` using Node.js
/// precedence: exact key match beats wildcard patterns, and among wildcard
/// patterns the longest prefix before `*` (then longest pattern) wins.
fn match_imports_key<'a>(imports_obj: &'a Map<String, Value>, specifier: &str) -> Option<&'a str> {
    if let Some((key, _)) = imports_obj.get_key_value(specifier) {
        return Some(key.as_str());
    }
    imports_obj
        .keys()
        .filter(|pattern| pattern_matches(pattern, specifier))
        .max_by_key(|pattern| pattern_specificity(pattern))
        .map(String::as_str)
}

fn pattern_matches(pattern: &str, specifier: &str) -> bool {
    let Some(star) = pattern.find('*') else {
        return false;
    };
    if pattern[star + 1..].contains('*') {
        return false;
    }
    let prefix = &pattern[..star];
    let suffix = &pattern[star + 1..];
    specifier
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .is_some()
}

fn pattern_specificity(pattern: &str) -> (usize, usize) {
    let star = pattern.find('*').unwrap_or(pattern.len());
    (star, pattern.len())
}

fn first_target_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Array(items) => items.iter().find_map(first_target_string),
        Value::Object(map) => map.values().find_map(first_target_string),
        _ => None,
    }
}

fn collect_concrete_import_targets(imports: &Value) -> Vec<(String, Vec<String>)> {
    let Some(map) = imports.as_object() else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for (key, value) in map {
        if !key.starts_with('#') || value.is_null() || matches!(value, Value::Bool(false)) {
            continue;
        }
        let mut targets = Vec::new();
        collect_local_target_strings(value, &mut targets);
        if !targets.is_empty() {
            entries.push((key.clone(), targets));
        }
    }
    entries
}

fn collect_concrete_export_targets(exports: &Value) -> Vec<(String, Vec<String>)> {
    let mut entries = Vec::new();
    match exports {
        Value::String(target) => {
            if target.starts_with("./") && !target.contains('*') {
                entries.push((".".to_owned(), vec![target.clone()]));
            }
        }
        Value::Array(_) => {
            let mut targets = Vec::new();
            collect_local_target_strings(exports, &mut targets);
            if !targets.is_empty() {
                entries.push((".".to_owned(), targets));
            }
        }
        Value::Object(map) => {
            if map.keys().any(|key| key.starts_with('.')) {
                for (key, value) in map {
                    if !key.starts_with('.')
                        || key == "./package.json"
                        || value.is_null()
                        || matches!(value, Value::Bool(false))
                    {
                        continue;
                    }
                    let mut targets = Vec::new();
                    collect_local_target_strings(value, &mut targets);
                    if !targets.is_empty() {
                        entries.push((key.clone(), targets));
                    }
                }
            } else {
                let mut targets = Vec::new();
                collect_local_target_strings(exports, &mut targets);
                if !targets.is_empty() {
                    entries.push((".".to_owned(), targets));
                }
            }
        }
        _ => {}
    }
    entries
}

fn collect_local_target_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => {
            if s.starts_with("./") && !s.contains('*') && !out.contains(s) {
                out.push(s.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_local_target_strings(item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_local_target_strings(val, out);
            }
        }
        _ => {}
    }
}

fn entry_line(content: Option<&str>, specifier: &str, field: &str) -> u32 {
    let line = dep_line(content, specifier, field);
    if line > 1 || specifier != "." {
        return line;
    }
    // Shorthand `"exports": "./missing.js"` or `"exports": { "import": ... }`
    // has no `"."` key; fall back to the line of the top-level `"exports"` key.
    let Some(text) = content else {
        return 1;
    };
    let needle = format!("\"{field}\"");
    for (idx, row) in text.lines().enumerate() {
        if row.contains(&needle) {
            return u32::try_from(idx + 1).unwrap_or(1);
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        collect_concrete_export_targets, collect_concrete_import_targets,
        dynamic_pattern_matches_key, match_imports_key,
    };

    #[test]
    fn match_imports_key_prefers_exact_then_most_specific_wildcard() {
        let imports = json!({
            "#utils": "./src/utils/index.ts",
            "#utils/*": "./src/utils/*.ts",
            "#utils/internal/*": "./src/utils/internal/*.ts"
        });
        let map = imports.as_object().expect("imports object");
        assert_eq!(match_imports_key(map, "#utils"), Some("#utils"));
        assert_eq!(match_imports_key(map, "#utils/math"), Some("#utils/*"));
        assert_eq!(
            match_imports_key(map, "#utils/internal/secret"),
            Some("#utils/internal/*")
        );
        assert_eq!(match_imports_key(map, "#other"), None);
    }

    #[test]
    fn dynamic_pattern_matches_exact_and_wildcard_import_keys() {
        assert!(dynamic_pattern_matches_key(
            "#locales/",
            Some(".js"),
            "#locales/*"
        ));
        assert!(dynamic_pattern_matches_key(
            "#locales/",
            Some(".js"),
            "#locales/*.js"
        ));
        assert!(dynamic_pattern_matches_key(
            "#locales/",
            Some(".js"),
            "#locales/en.js"
        ));
        assert!(!dynamic_pattern_matches_key(
            "#locales/",
            Some(".js"),
            "#locales/*.css"
        ));
        assert!(!dynamic_pattern_matches_key(
            "#locales/",
            Some(".js"),
            "#other/*"
        ));
    }

    #[test]
    fn collect_concrete_import_targets_skips_wildcards_null_and_bare_packages() {
        let imports = json!({
            "#local": "./src/local.ts",
            "#cond": { "node": "./src/node.ts", "default": "fallback-pkg" },
            "#wild/*": "./src/wild/*.ts",
            "#blocked": null
        });
        let entries = collect_concrete_import_targets(&imports);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "#local");
        assert_eq!(entries[0].1, vec!["./src/local.ts".to_owned()]);
        assert_eq!(entries[1].0, "#cond");
        assert_eq!(entries[1].1, vec!["./src/node.ts".to_owned()]);
    }

    #[test]
    fn collect_concrete_export_targets_handles_shorthand_and_subpaths() {
        let shorthand = json!("./src/index.ts");
        assert_eq!(
            collect_concrete_export_targets(&shorthand),
            vec![(".".to_owned(), vec!["./src/index.ts".to_owned()])]
        );

        let subpaths = json!({
            ".": { "types": "./dist/index.d.ts", "import": "./dist/index.js" },
            "./sub": "./src/sub.ts",
            "./wild/*": "./src/wild/*.ts",
            "./internal": null,
            "./package.json": "./package.json"
        });
        let entries = collect_concrete_export_targets(&subpaths);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, ".");
        assert_eq!(
            entries[0].1,
            vec!["./dist/index.d.ts".to_owned(), "./dist/index.js".to_owned()]
        );
        assert_eq!(entries[1].0, "./sub");
        assert_eq!(entries[1].1, vec!["./src/sub.ts".to_owned()]);
    }

    #[test]
    fn dynamic_glob_pattern_matches_exact_hash_import_keys() {
        assert!(dynamic_pattern_matches_key(
            "#pages/*.ts",
            None,
            "#pages/en.ts"
        ));
        assert!(!dynamic_pattern_matches_key(
            "#pages/*.ts",
            None,
            "#pages/en.js"
        ));
        assert!(dynamic_pattern_matches_key("#pages/*.ts", None, "#pages/*"));

        let secret = ["#pages/secret.ts".to_owned()];
        let with_exclude = super::CompiledDynamicPattern::new("#pages/*.ts", None, &secret);
        assert!(with_exclude.matches_key("#pages/en.ts"));
        assert!(!with_exclude.matches_key("#pages/secret.ts"));

        let narrow = ["#pages/?.ts".to_owned()];
        let narrow_exclude = super::CompiledDynamicPattern::new("#pages/*.ts", None, &narrow);
        assert!(narrow_exclude.matches_key("#pages/*.ts"));
        assert!(!narrow_exclude.matches_key("#pages/a.ts"));

        let superset = ["#pages/**".to_owned()];
        let superset_exclude = super::CompiledDynamicPattern::new("#pages/*.ts", None, &superset);
        assert!(!superset_exclude.matches_key("#pages/*.ts"));
    }

    #[test]
    fn collects_top_level_array_exports_and_fixed_targets_under_wildcard_keys() {
        let arr = json!(["./missing.js", "./index.js"]);
        assert_eq!(
            collect_concrete_export_targets(&arr),
            vec![(
                ".".to_owned(),
                vec!["./missing.js".to_owned(), "./index.js".to_owned()]
            )]
        );

        let imports = json!({
            "#alias/*": "./missing.js",
            "#glob/*": "./src/*.js"
        });
        assert_eq!(
            collect_concrete_import_targets(&imports),
            vec![("#alias/*".to_owned(), vec!["./missing.js".to_owned()])]
        );

        let exports = json!({
            "./alias/*": "./missing.js",
            "./glob/*": "./src/*.js"
        });
        assert_eq!(
            collect_concrete_export_targets(&exports),
            vec![("./alias/*".to_owned(), vec!["./missing.js".to_owned()])]
        );
    }

    #[test]
    fn missing_package_target_strips_query_and_fragment_and_rejects_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("target")).expect("mkdir target");
        std::fs::write(root.join("ok.js"), "export const ok = 1;\n").expect("write ok.js");
        std::fs::write(root.join("target/ok.js"), "export const x = 1;\n")
            .expect("write target/ok.js");
        std::fs::write(
            root.join("package.json"),
            r##"{"name":"app","private":true,"type":"module","main":"index.js","imports":{"#q":"./ok.js?a=1","#f":"./ok.js#active","#dir":"./target","#alias/*":"./missing.js"},"exports":["./missing-export.js","./ok.js"]}"##,
        )
        .expect("write package.json");
        std::fs::write(
            root.join("index.js"),
            "import '#q'; import '#f'; import '#dir'; import '#alias/one';\n",
        )
        .expect("write index.js");

        let mut fallow_config = fallow_config::FallowConfig::default();
        fallow_config.rules.missing_package_targets = fallow_config::Severity::Warn;
        let config = fallow_config.resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            2,
            true,
            false,
            None,
        );
        let results = crate::test_config::analyze(config);
        let missing: Vec<(&str, &str)> = results
            .missing_package_targets
            .iter()
            .map(|f| (f.target.specifier.as_str(), f.target.target.as_str()))
            .collect();
        assert_eq!(
            missing,
            vec![
                (".", "./missing-export.js"),
                ("#alias/*", "./missing.js"),
                ("#dir", "./target"),
            ],
            "query/fragment targets must resolve, directories and fixed wildcard/array targets must be checked"
        );
    }
}
