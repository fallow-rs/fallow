//! Project the paths of the merged config onto the analysis root. The
//! projection runs before defaults are added, so built-in globs stay local.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::glob_validation::{brace_expansions, compile_path_glob, try_compile_matcher};
use super::{FallowConfig, OutsideKeys};

/// The directory that supplies the base of project paths. A shared file
/// outside the ancestor chain describes the project that loads it.
#[must_use]
pub fn config_path_base(root: &Path, file: &Path) -> PathBuf {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    file.parent()
        .and_then(|dir| {
            dunce::canonicalize(if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            })
            .ok()
        })
        .filter(|dir| root.starts_with(dir))
        .unwrap_or(root)
}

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
    // Plugin globs have the folder of each active package as their base,
    // like the globs of a file in `.fallow/plugins/`.
    PackageGlob,
    // These have their own base (the manifest, declaring file or coverage producer).
    Local,
    // Baselines and caches describe one run at one analysis root.
    State,
}

use Kind::{
    AutoDiscover, Cycle, Exact, File, Glob, Keys, Local, PackageGlob, State, Workspace, ZoneRoot,
};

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
    ("contractConsumers.spec", File),
    ("contractConsumers.clients", Glob),
    ("contractConsumers.handlers", Glob),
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
    ("baselines.deadCode", State),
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
    ("rulePacks.rules.allowedFiles", Local),
    ("rulePacks.rules.exclude", Local),
    ("rulePacks.rules.factories.module", Local),
    ("rulePacks.rules.files", Local),
    ("rulePacks.rules.proofTypes.module", Local),
    ("framework.entryPoints", PackageGlob),
    ("framework.configPatterns", PackageGlob),
    ("framework.configDefaultExportOptOut", PackageGlob),
    ("framework.alwaysUsed", PackageGlob),
    ("framework.usedExports.pattern", PackageGlob),
    ("framework.detection.pattern", PackageGlob),
    ("framework.manifestEntries.manifests", PackageGlob),
    ("framework.manifestEntries.entries.path", Local),
];

/// Information about the ancestor config, excluded from config serialization.
#[derive(Clone, Debug, Default)]
pub struct ConfigPaths {
    /// Directory of the config when it is above the analysis root.
    pub config_root: Option<PathBuf>,
    /// Globs that cannot select a file below the analysis root.
    pub dropped: Vec<String>,
    /// The entries of `framework` that are a second copy of the plugin before
    /// them.
    plugin_copies: Vec<usize>,
}

impl FallowConfig {
    /// Store the result of [`project`] and mark the plugin copies.
    pub(super) fn set_paths(&mut self, paths: ConfigPaths) {
        for &index in &paths.plugin_copies {
            self.framework[index].is_copy = true;
        }
        self.paths = paths;
    }

    /// The config keys that name one file, with their values.
    pub(super) fn file_path_keys(&self) -> [(Option<String>, &'static str); 5] {
        let coverage = self
            .health
            .coverage
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        [
            (self.codeowners.clone(), "codeowners"),
            (coverage, "health.coverage"),
            (self.baselines.dead_code.clone(), "baselines.deadCode"),
            (self.baselines.health.clone(), "baselines.health"),
            (self.baselines.duplication.clone(), "baselines.duplication"),
        ]
    }

    /// Check that each config key that names one file resolves inside the
    /// project scope base of `root` (see [`crate::project_scope_base`]). A
    /// relative path is taken from `root`, so a config of a monorepo package
    /// can name `../../.github/CODEOWNERS`. An absolute path is allowed too.
    /// A key whose path leaves the scope base, by text or through a link,
    /// is refused. A path that does not exist yet passes, so a later read
    /// can report it as missing. When `root` does not resolve, each key that
    /// is set is refused. CLI flags and environment variables that override
    /// these keys are not checked here.
    ///
    /// # Errors
    ///
    /// Returns one message for each refused key. A message names the key and
    /// its value, never a resolved path outside `root`.
    pub fn check_file_path_keys_inside(&self, root: &Path) -> Result<(), Vec<String>> {
        let canonical_root = dunce::canonicalize(root).ok();
        let base = crate::project_scope_base(root);
        let given_base = canonical_root.as_deref().map_or_else(
            || base.clone(),
            |canonical_root| crate::project_read::base_as_given(root, canonical_root, &base),
        );
        let errors: Vec<String> = self
            .file_path_keys()
            .into_iter()
            .filter_map(|(value, field)| value.map(|value| (value, field)))
            .filter(|(value, _)| {
                canonical_root.as_deref().is_none_or(|canonical_root| {
                    crate::project_read::project_path_entry(
                        &base,
                        &given_base,
                        canonical_root,
                        Path::new(value),
                    ) == crate::project_read::ProjectEntry::Outside
                })
            })
            .map(|(value, field)| {
                if self.outside_keys.covers(field) {
                    format!(
                        "{field}: a value from a config file outside the project ({}) resolves \
                         to a location outside the project scope base. The text of a file \
                         outside the project is not shown",
                        self.outside_keys.file_list()
                    )
                } else {
                    format!(
                        "{field}: '{value}' resolves to a location outside the project scope base"
                    )
                }
            })
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Project the merged, upgraded settings before deriving the thresholds
    /// that a package run compares with its saved baseline.
    #[must_use]
    pub fn project_migration_paths(value: &mut Value, base: &Path, root: &Path) -> ConfigPaths {
        project(value, base.to_owned(), root, base, &OutsideKeys::default())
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
                Local | State | PackageGlob => false,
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

    /// A single warning for the files in the package that no run with
    /// the ancestor config discovers automatically.
    #[must_use]
    pub fn plugin_notice(&self, root: &Path) -> Option<crate::WorkspaceDiagnostic> {
        let files = crate::unlisted_package_plugins(root, self.config_base(root), &self.plugins);
        (!files.is_empty()).then(|| {
            crate::WorkspaceDiagnostic::new(
                root,
                root.to_owned(),
                crate::WorkspaceDiagnosticKind::PluginFilesIgnored { files },
            )
            .into_root_relative(root)
        })
    }

    /// The directory that the `rulePacks` entries of a run at `root` are
    /// relative to. A caller that reads the packs from another tree gives the
    /// directory in that tree as `rule_pack_root`.
    #[must_use]
    pub fn rule_pack_base<'a>(&'a self, root: &'a Path, rule_pack_root: &'a Path) -> &'a Path {
        if rule_pack_root == root {
            self.config_base(root)
        } else {
            rule_pack_root
        }
    }

    /// The base for file reads that must stay in the project.
    #[must_use]
    pub fn config_base<'a>(&'a self, root: &'a Path) -> &'a Path {
        input_base(root, self.paths.config_root.as_deref())
    }
}

impl super::ResolvedConfig {
    /// The same project input base used during config resolution.
    #[must_use]
    pub fn config_base(&self) -> &Path {
        input_base(&self.root, self.config_root.as_deref())
    }
}

fn input_base<'a>(root: &'a Path, config_root: Option<&'a Path>) -> &'a Path {
    config_root
        .filter(|base| base.starts_with(crate::project_scope_base(root)))
        .unwrap_or(root)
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

pub(super) fn normalize_anchors(value: &mut Value) {
    visit_paths(value, &mut |_, kind, text, _| {
        // A leading slash anchors a glob. Literal absolute paths still
        // go through the path validator (issue #463).
        if matches!(kind, Glob | PackageGlob | Workspace | Keys)
            && text.contains(['*', '?', '[', '{'])
        {
            if let Some(rest) = text.strip_prefix("!/") {
                return Some(format!("!{rest}"));
            }
            if let Some(rest) = text.strip_prefix('/') {
                return Some(rest.to_owned());
            }
        }
        Some(text.to_owned())
    });
}

/// Keep the package prefix of a head config in a temporary base checkout.
/// An unrelated checkout cannot supply an ancestor for that prefix.
pub(super) fn checkout_base(root: &Path, source: &Path, base: &Path) -> PathBuf {
    if source == root {
        return base.to_owned();
    }
    source
        .strip_prefix(base)
        .ok()
        .filter(|prefix| root.ends_with(prefix))
        .and_then(|prefix| root.ancestors().nth(prefix.components().count()))
        .unwrap_or(root)
        .to_owned()
}

fn project_file(field: &str, text: &str, base: &Path, root: &Path, policy_base: &Path) -> String {
    // Both sides of an audit use the head rule packs. Other inputs,
    // including automatic plugins, belong to the checkout under analysis.
    let path = match field {
        "rulePacks" => policy_base.join(text),
        "plugins" => base.join(text),
        _ => {
            let path = base.join(text);
            path.strip_prefix(root)
                .map_or_else(|_| path.clone(), Path::to_owned)
        }
    };
    path.to_string_lossy().replace('\\', "/")
}

pub(super) fn project(
    value: &mut Value,
    base: PathBuf,
    root: &Path,
    policy_base: &Path,
    outside: &OutsideKeys,
) -> ConfigPaths {
    let mut dropped = Vec::new();
    let mut plugin_copies = Vec::new();
    let prefix = root.strip_prefix(&base).unwrap_or(root);
    let package = prefix.to_string_lossy().replace('\\', "/");
    let mut rewrite = |field: &str, kind: Kind, text: &str, zone: Option<&Path>| {
        if kind == File {
            return Some(project_file(field, text, &base, root, policy_base));
        }
        if kind == PackageGlob {
            // A repository run adds the package folder to a plugin glob unless
            // the glob starts with it. Remove only that written prefix, so
            // that both runs select the same files of the package.
            let anchored = text.strip_prefix('/').unwrap_or(text);
            if !anchored.starts_with(&package) {
                return Some(anchored.to_owned());
            }
        }
        let prefix = if let Some(zone) = zone {
            // Zone patterns are relative to the zone root. Keep that base
            // when the entire zone is inside the analysis root.
            if zone.starts_with(prefix) {
                return Some(text.to_owned());
            }
            let Ok(within_zone) = prefix.strip_prefix(zone) else {
                if kind == Glob && !outside.covers(field) {
                    dropped.push(text.to_owned());
                }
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
        let result = project_glob(text, prefix, directory);
        if result.is_none() && !outside.covers(field) {
            dropped.push(text.to_owned());
        }
        result
    };
    let plugins = value
        .get_mut("framework")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    visit_paths(value, &mut rewrite);
    for plugin in plugins {
        let copies = plugin_copies_of(plugin, prefix, &package);
        let both = copies.len() == 2;
        for (copy, glob_kind) in copies {
            let mut document = serde_json::json!({ "framework": [copy] });
            visit_paths(&mut document, &mut |field, _, text, zone| {
                if field == "framework.detection.pattern" {
                    return Some(text.to_owned());
                }
                if both && glob_kind == Glob {
                    // The other copy keeps the globs that this copy drops.
                    return project_glob(text, prefix, false);
                }
                rewrite(field, glob_kind, text, zone)
            });
            if let (Some(kept), Some(Value::Array(projected))) = (
                value.get_mut("framework").and_then(Value::as_array_mut),
                document.get_mut("framework"),
            ) {
                if both && glob_kind == Glob {
                    plugin_copies.push(kept.len());
                }
                kept.append(projected);
            }
        }
    }
    dropped.sort();
    dropped.dedup();
    ConfigPaths {
        config_root: Some(base),
        dropped,
        plugin_copies,
    }
}

/// The copies of an inline plugin with the kind of their globs. A repository
/// run can activate a plugin in the package and in the config directory. Each
/// place gives its own base to the globs, so a package run gets one copy of
/// the plugin for each place.
fn plugin_copies_of(plugin: Value, prefix: &Path, package: &str) -> Vec<(Value, Kind)> {
    let mut from_config_dir = plugin.clone();
    let detects_from_config_dir = from_config_dir
        .get_mut("detection")
        .is_some_and(|detection| project_detection(detection, prefix));
    let detects_in_package = plugin
        .get("detection")
        .is_none_or(|detection| can_detect_in_package(detection, package));
    let has_config_dir_glob = !detects_from_config_dir
        && detects_in_package
        && has_projected_package_glob(&plugin, prefix, package);
    let mut copies = Vec::new();
    if detects_in_package || !detects_from_config_dir {
        copies.push((plugin, PackageGlob));
    }
    if detects_from_config_dir || has_config_dir_glob {
        copies.push((from_config_dir, Glob));
    }
    copies
}

/// Whether any plugin glob reaches `prefix` from the config directory through
/// a wildcard or brace group rather than starting with the literal `package`
/// prefix.
fn has_projected_package_glob(plugin: &Value, prefix: &Path, package: &str) -> bool {
    let mut document = serde_json::json!({ "framework": [plugin.clone()] });
    let mut found = false;
    visit_paths(&mut document, &mut |field, kind, text, _| {
        if !found && kind == PackageGlob && field != "framework.detection.pattern" {
            let text_anchored = anchored(body(text));
            let starts_with_package = text_anchored
                .strip_prefix(package)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            if !starts_with_package
                && project_glob(text, prefix, false)
                    .as_deref()
                    .is_some_and(|projected| body(projected) != text_anchored)
            {
                found = true;
            }
        }
        Some(text.to_owned())
    });
    found
}

/// Whether a repository run can detect a plugin in the folder `package`. It
/// looks for each file relative to that folder, so a pattern that starts with
/// `package/` matches only from the config directory.
fn can_detect_in_package(detection: &Value, package: &str) -> bool {
    if let Some(conditions) = detection.get("conditions").and_then(Value::as_array) {
        let mut results = conditions
            .iter()
            .map(|condition| can_detect_in_package(condition, package));
        return if detection["type"] == "any" {
            results.any(|holds| holds)
        } else {
            results.all(|holds| holds)
        };
    }
    detection["pattern"].as_str().is_none_or(|pattern| {
        anchored(pattern)
            .strip_prefix(package)
            .is_none_or(|rest| !rest.starts_with('/'))
    })
}

/// Rewrite the file patterns of a detection in the config directory for a run
/// in the package. A pattern that selects no file of the package becomes
/// `[.]`, which matches nothing. Returns whether a pattern that names the
/// package was rewritten.
fn project_detection(detection: &mut Value, prefix: &Path) -> bool {
    if let Some(conditions) = detection
        .get_mut("conditions")
        .and_then(Value::as_array_mut)
    {
        let mut found = false;
        for condition in conditions {
            found |= project_detection(condition, prefix);
        }
        return found;
    }
    let Some(Value::String(pattern)) = detection.get_mut("pattern") else {
        return false;
    };
    let projected = project_glob(anchored(pattern), prefix, false);
    let found = projected
        .as_deref()
        .is_some_and(|text| text != anchored(pattern));
    *pattern = projected.unwrap_or_else(|| "[.]".to_owned());
    found
}

/// A detection pattern without a leading `/` or `./`.
fn anchored(pattern: &str) -> &str {
    let mut pattern = pattern;
    while let Some(rest) = pattern
        .strip_prefix("./")
        .or_else(|| pattern.strip_prefix('/'))
    {
        pattern = rest;
    }
    pattern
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

#[cfg(test)]
#[path = "path_base_tests.rs"]
mod tests;
