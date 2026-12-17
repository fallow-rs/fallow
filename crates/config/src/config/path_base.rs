//! Project the paths of the merged config onto the analysis root. The
//! projection runs before defaults are added, so built-in globs stay local.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::FallowConfig;
use super::glob_validation::{brace_expansions, compile_path_glob, try_compile_matcher};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Glob,
    Workspace,
    Keys,
    File,
    Exact,
    Cycle,
    ZoneRoot,
    AutoDiscover,
    // These have their own base (the manifest, declaring file or coverage producer).
    Local,
    // Baselines and caches describe one run at one analysis root.
    State,
}

use Kind::{AutoDiscover, Cycle, Exact, File, Glob, Keys, Local, State, Workspace, ZoneRoot};

// Array items inherit the field path. A star selects the values of a map.
const PATHS: &[(&str, Kind)] = &[
    ("extends", Local),
    ("entry", Glob),
    ("supportEntry", Glob),
    ("ignorePatterns", Glob),
    ("ignoreFindings", Glob),
    ("ignoreWorkspaces", Workspace),
    ("ignoreExports.file", Glob),
    ("ignoreCatalogReferences.consumer", Glob),
    ("overrides.files", Glob),
    ("production.ignore", Glob),
    ("dynamicallyLoaded", Glob),
    ("duplication.ignore", Glob),
    ("duplication.tests.patterns", Glob),
    ("similarCode.ignore", Glob),
    ("mutation.include", Glob),
    ("mutation.ignore", Glob),
    ("mutation.runnerConfig", File),
    ("health.ignore", Glob),
    ("health.shallowDirectories.ignore", Glob),
    ("health.thresholdOverrides.files", Glob),
    ("health.coverage", File),
    ("health.coverageRoot", Local),
    ("typeAware.projects", File),
    ("typeAware.apiEntryPoints", Glob),
    ("lowSignalTests.keep", Glob),
    ("circularDependencies.allow", Cycle),
    ("boundaries.zones.patterns", Glob),
    ("boundaries.zones.publicFiles", Glob),
    ("boundaries.zones.autoDiscover", AutoDiscover),
    ("boundaries.zones.root", ZoneRoot),
    ("boundaries.coverage.allowUnmatched", Glob),
    ("codeowners", File),
    ("baselines.dead_code", State),
    ("baselines.health", State),
    ("baselines.duplication", State),
    ("cache.dir", State),
    ("workspaces.patterns", Glob),
    ("workspaces.settings", Keys),
    ("workspaces.changedSince", Keys),
    ("audit.approvedDependencies.manifest", Exact),
    ("bannedDependencies.*.files", Glob),
    ("bannedDependencies.*.exclude", Glob),
    ("bannedDependencies.*.workspaces", Workspace),
    ("bannedDependencies.*.allowWorkspaces", Workspace),
    ("plugins", File),
    ("rulePacks", File),
    ("framework.entryPoints", Glob),
    ("framework.configPatterns", Glob),
    ("framework.configDefaultExportOptOut", Glob),
    ("framework.alwaysUsed", Glob),
    ("framework.usedExports.pattern", Glob),
    ("framework.detection.pattern", Glob),
    ("framework.manifestEntries.manifests", Glob),
    ("framework.manifestEntries.entries.path", Local),
];

pub(super) fn warn_narrow_root(root: Option<&Path>, path: &Path, merged: &Value) {
    let Some(root) = root else { return };
    let Some(base) = path.parent().and_then(|dir| dunce::canonicalize(dir).ok()) else {
        return;
    };
    let Ok(root) = dunce::canonicalize(root) else {
        return;
    };
    if root == base || !root.starts_with(&base) {
        return;
    }
    let configured: Vec<_> = merged["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let plugins = crate::unlisted_package_plugins(&root, &base, &configured);
    let keys = FallowConfig::root_sensitive_paths(merged);
    if !keys.is_empty() {
        tracing::warn!(
            "With this narrower --root, Fallow v4 resolves these paths from the ancestor config directory: {}",
            keys.join(", ")
        );
    }
    if !plugins.is_empty() {
        tracing::warn!(
            "Fallow v4 stops loading these package plugin files automatically. List them in the ancestor config: {}",
            plugins.join(", ")
        );
    }
}

impl FallowConfig {
    /// Project the merged, upgraded settings before deriving the thresholds
    /// that a package run compares with its saved baseline.
    pub fn project_migration_paths(value: &mut Value, base: &Path, root: &Path) {
        project(value, base, root);
    }

    /// Config keys whose paths can change meaning under a narrower root.
    /// Migration reads the merged document before it upgrades v3 keys.
    #[must_use]
    pub fn root_sensitive_paths(value: &Value) -> Vec<String> {
        let mut document = value.clone();
        let mut affected = std::collections::BTreeSet::new();
        visit_paths(&mut document, &mut |field, kind, text, _| {
            let body = body(text).trim_start_matches('/');
            let changes = match kind {
                Local | State => false,
                File => Path::new(text).is_relative(),
                Glob | Workspace | Keys => !package_name(kind, body) && !recursive(body),
                Cycle | Exact | AutoDiscover | ZoneRoot => true,
            };
            if changes {
                affected.insert(field.to_owned());
            }
            Some(text.to_owned())
        });
        affected.into_iter().collect()
    }
}
fn recursive(text: &str) -> bool {
    text == "**" || text.starts_with("**/")
}

fn body(text: &str) -> &str {
    text.strip_prefix('!')
        .unwrap_or(text)
        .trim_start_matches("./")
}

fn package_name(kind: Kind, text: &str) -> bool {
    kind == Workspace && (text.starts_with('@') || (!text.contains('/') && text != "."))
}

fn project_file(field: &str, text: &str, base: &Path, root: &Path) -> String {
    let path = match field {
        "rulePacks" | "plugins" => base.join(text),
        _ => {
            let path = base.join(text);
            path.strip_prefix(root)
                .map_or_else(|_| path.clone(), Path::to_owned)
        }
    };
    path.to_string_lossy().replace('\\', "/")
}

fn project(value: &mut Value, base: &Path, root: &Path) {
    let prefix = root.strip_prefix(base).unwrap_or(root);
    visit_paths(value, &mut |field, kind, text, zone| {
        if kind == File {
            return Some(project_file(field, text, base, root));
        }
        let prefix = if let Some(zone) = zone {
            // Zone patterns are relative to the zone root. Keep that base
            // when the entire zone is inside the analysis root.
            if zone.starts_with(prefix) {
                return Some(text.to_owned());
            }
            let Ok(within_zone) = prefix.strip_prefix(zone) else {
                return None;
            };
            within_zone
        } else {
            prefix
        };
        let relative = Path::new(text);
        if matches!(kind, Exact | AutoDiscover | ZoneRoot | Cycle)
            || field == "workspaces.changedSince"
        {
            if kind == ZoneRoot && prefix.starts_with(relative) {
                return None;
            }
            let rest = relative.strip_prefix(prefix).ok()?;
            return Some(if rest.as_os_str().is_empty() {
                ".".into()
            } else {
                rest.to_string_lossy().replace('\\', "/")
            });
        }
        if package_name(kind, body(text)) {
            return Some(text.to_owned());
        }
        let directory = matches!(kind, Keys | Workspace);
        project_glob(text, prefix, directory)
    });
}

fn project_glob(text: &str, prefix: &Path, directory: bool) -> Option<String> {
    let pattern = body(text).trim_start_matches('/');
    if recursive(pattern) {
        return Some(if text.starts_with('!') {
            format!("!{pattern}")
        } else {
            pattern.to_owned()
        });
    }
    let sign = if text.starts_with('!') { "!" } else { "" };
    // Match a whole segment at a time so braces in the surviving
    // suffix keep their original syntax and size. Expand only groups
    // whose alternatives cross a separator in the consumed prefix.
    if let Some(rest) = suffix(pattern, prefix, directory) {
        return Some(format!("{sign}{rest}"));
    }
    let alternatives = brace_expansions(pattern)?;
    let mut matches = Vec::new();
    for candidate in &alternatives {
        if let Some(rest) = suffix(candidate, prefix, directory)
            && !matches.contains(&rest)
        {
            matches.push(rest);
        }
    }
    match matches.as_slice() {
        [] => None,
        [only] => Some(format!("{sign}{only}")),
        _ => Some(format!("{sign}{{{}}}", matches.join(","))),
    }
}

fn suffix<'a>(mut pattern: &'a str, prefix: &Path, directory: bool) -> Option<&'a str> {
    for component in prefix {
        if recursive(pattern) {
            return Some(pattern);
        }
        let (segment, rest) = pattern.split_once('/').unwrap_or((pattern, ""));
        if segment != component.to_str()? {
            if !segment.contains(['*', '?', '[', '{', '\\']) {
                return None;
            }
            let matcher = try_compile_matcher(&compile_path_glob(segment).ok()?).ok()?;
            if !matcher.is_match(component) {
                return None;
            }
        }
        pattern = rest;
    }
    if pattern.is_empty() {
        directory.then_some(".")
    } else {
        Some(pattern)
    }
}

type Visit<'a> = dyn FnMut(&str, Kind, &str, Option<&Path>) -> Option<String> + 'a;

fn visit_paths(document: &mut Value, visit: &mut Visit<'_>) {
    for &(field, kind) in PATHS {
        if !matches!(kind, Local | State) {
            visit_field(document, field, field, kind, visit);
        }
    }
}

// Returning false removes the enclosing rule. Removing only its selector
// could turn an exception for a different package into a global exception.
fn visit_field(
    value: &mut Value,
    path: &str,
    field: &str,
    kind: Kind,
    visit: &mut Visit<'_>,
) -> bool {
    if let Some(items) = value.as_array_mut() {
        items.retain_mut(|item| visit_field(item, path, field, kind, visit));
        return true;
    }
    let (key, tail) = path.split_once('.').unwrap_or((path, ""));
    if key == "*" {
        if let Some(map) = value.as_object_mut() {
            map.retain(|_, item| visit_field(item, tail, field, kind, visit));
        }
        return true;
    }
    if field == "framework.detection.pattern"
        && key == "pattern"
        && let Some(children) = value.get_mut("conditions")
    {
        visit_field(children, path, field, kind, visit);
    }
    if !tail.is_empty() {
        if let Some(child) = value.get_mut(key) {
            return visit_field(child, tail, field, kind, visit);
        }
        return true;
    }
    let zone = if field.starts_with("boundaries.zones.") && kind != ZoneRoot {
        if key == "publicFiles"
            && value["autoDiscover"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        {
            return true;
        }
        value["root"].as_str().map(PathBuf::from)
    } else {
        None
    };
    let Some(child) = value.get_mut(key) else {
        return true;
    };
    let mut rewrite = |text: &str| visit(field, kind, text, zone.as_deref());
    if kind == Keys {
        rewrite_keys(child, &mut rewrite);
        return true;
    }
    if let Some(items) = child.as_array_mut() {
        return rewrite_items(items, field, kind, &mut rewrite);
    }
    if update(child, &mut rewrite) {
        return true;
    }
    match kind {
        ZoneRoot => {
            // Keep the zone name for rules that refer to it.
            if let Some(map) = value.as_object_mut() {
                map.remove("root");
            }
            true
        }
        _ if field == "framework.detection.pattern" => {
            *child = Value::from("[.]");
            true
        }
        _ => false,
    }
}

fn rewrite_keys(child: &mut Value, rewrite: &mut impl FnMut(&str) -> Option<String>) {
    if let Some(map) = child.as_object_mut() {
        for (name, settings) in std::mem::take(map) {
            if let Some(key) = rewrite(&name) {
                map.insert(key, settings);
            }
        }
    }
}

fn rewrite_items(
    items: &mut Vec<Value>,
    field: &str,
    kind: Kind,
    rewrite: &mut impl FnMut(&str) -> Option<String>,
) -> bool {
    let had_items = !items.is_empty();
    let only_exceptions = |list: &[Value]| {
        list.iter()
            .all(|v| v.as_str().is_some_and(|text| text.starts_with('!')))
    };
    let report_only = field == "ignoreFindings" && had_items && only_exceptions(items);
    items.retain_mut(|item| {
        if kind == Cycle {
            return item
                .as_array_mut()
                .is_none_or(|files| files.iter_mut().all(|file| update(file, rewrite)));
        }
        update(item, rewrite)
    });
    if had_items && items.is_empty() {
        match field {
            "health.thresholdOverrides.files"
            | "overrides.files"
            | "bannedDependencies.*.files"
            | "bannedDependencies.*.workspaces" => return false,
            // An empty include list means all files. No file has a
            // final component that is a single dot.
            "mutation.include" | "typeAware.apiEntryPoints" | "boundaries.zones.publicFiles" => {
                items.push(Value::from("[.]"));
            }
            _ => {}
        }
    }

    // A list of only exceptions hides everything except those paths.
    // Dropping the last positive or the last exception must preserve that mode.
    if report_only && items.is_empty() {
        items.push(Value::from("**"));
    } else if field == "ignoreFindings" && !report_only && only_exceptions(items) {
        items.clear();
    }
    true
}

fn update(value: &mut Value, rewrite: &mut impl FnMut(&str) -> Option<String>) -> bool {
    let Value::String(text) = value else {
        return true;
    };
    let Some(next) = rewrite(text) else {
        return false;
    };
    *text = next;
    true
}
