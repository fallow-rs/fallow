//! Source locations of a framework that its config can move.
//!
//! A framework loads files by convention, for example the pages in
//! `src/pages`. A config option can move such a location (`srcDir` of Astro,
//! `files.routes` of SvelteKit). The static patterns of a plugin name the
//! default locations. This module gives the same patterns for the configured
//! locations, so the two never differ in names, extensions or exports.

use std::path::{Path, PathBuf};

use oxc_ast::ast::{Expression, ObjectExpression};

use super::{Plugin, PluginResult, UsedExportRule, config_parser};
use crate::discover::project_read;

/// Extensions of a location that names one source file, not a directory or an
/// extensionless module path.
const SOURCE_EXTENSIONS: &[&str] = &[".js", ".ts", ".mjs", ".mts", ".cjs", ".cts"];

/// The files that Vite reads as its config, in its search order.
pub(super) const VITE_CONFIG_FILES: &[&str] = &[
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.ts",
    "vite.config.cjs",
    "vite.config.mts",
    "vite.config.cts",
];

/// Whether the tool loads the config at `config_path`: no sibling comes before
/// it in `names`, the search order of the tool. A config with another name loads
/// only when the user names it.
pub(super) fn is_active_config(config_path: &Path, names: &[&str]) -> bool {
    let Some(name) = config_path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    names
        .iter()
        .position(|other| *other == name)
        .is_none_or(|position| {
            !names[..position]
                .iter()
                .any(|other| project_read::is_probed_file(&config_path.with_file_name(other)))
        })
}

/// Whether the Vite config in `dir` has a call to the export `export` of
/// `package` in its `plugins`, with options that `accepts` takes. A call with
/// options that are not static does not count.
pub(super) fn has_vite_plugin_call(
    dir: &Path,
    root: &Path,
    package: &str,
    export: &'static str,
    accepts: impl Fn(Option<&ObjectExpression<'_>>) -> bool + Send + Sync,
) -> bool {
    let Some(vite_config) = VITE_CONFIG_FILES
        .iter()
        .map(|name| dir.join(name))
        .find(|path| project_read::is_probed_file(path))
    else {
        return false;
    };
    let scope = fallow_config::project_scope_base(root);
    let Some(source) = project_read::read_project_file(&scope, &vite_config)
        .filter(|source| source.contains(package))
    else {
        return false;
    };
    config_parser::ParsedConfigAst::with(&source, &vite_config, |ast| {
        ast.read_each_vite_plugin_call(package, export, |_, options| accepts(options).then_some(()))
            .is_some()
    })
}

/// The package-relative folder that the `root` option of the Vite config
/// names. `__dirname` and `import.meta.dirname` name the folder of the
/// config. A config without a static `root` returns `None`.
pub(super) fn vite_root_dir(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) -> Option<String> {
    let config_path = ast.path;
    let raw = ast.read(|program| {
        let config = config_parser::find_config_object(program)?;
        let value = &config_parser::find_property(config, "root")?.value;
        root_value_path(value)
    })?;
    let dir = config_parser::normalize_filesystem_config_path(&raw, config_path, root)?;
    Some(
        dir.trim_end_matches('/')
            .trim_start_matches("./")
            .to_string(),
    )
}

fn root_value_path(value: &Expression<'_>) -> Option<PathBuf> {
    if config_parser::is_dirname_anchor(value.get_inner_expression()) {
        return Some(PathBuf::from("."));
    }
    config_parser::expression_to_path(value)
}

/// One default location and the locations that the config gives for it.
struct Location {
    /// The default as the static patterns spell it, such as `src/routes`.
    default: &'static str,
    /// The default relative to the plugin root, resolved from the config
    /// directory.
    resolved_default: String,
    /// The possible locations, relative to the plugin root. An empty string is
    /// the plugin root itself. A path that climbs out of the root keeps its
    /// leading `../` segments.
    paths: Vec<String>,
}

/// The locations that one config file sets.
pub(super) struct SourceLocations<'a> {
    config_path: &'a Path,
    root: &'a Path,
    entries: Vec<Location>,
}

impl<'a> SourceLocations<'a> {
    pub(super) const fn new(config_path: &'a Path, root: &'a Path) -> Self {
        Self {
            config_path,
            root,
            entries: Vec::new(),
        }
    }

    /// Record the possible `values` of the option that moves `default`. `None`
    /// stands for the default of the tool. A default below an added location
    /// moves with it, so add `src` before `src/routes`.
    pub(super) fn add(&mut self, default: &'static str, values: &[Option<String>]) {
        let resolved_default = self.resolve(default).unwrap_or_default();
        let parent = self.entries.iter().find_map(|entry| {
            let name = default.strip_prefix(entry.default)?.strip_prefix('/')?;
            Some(entry.paths.iter().map(|path| join(path, name)).collect())
        });
        let defaults: Vec<String> = parent.unwrap_or_else(|| vec![resolved_default.clone()]);
        let mut paths = Vec::new();
        let mut push = |path: String| {
            if !paths.contains(&path) {
                paths.push(path);
            }
        };
        for value in values {
            match value.as_deref().and_then(|value| self.resolve(value)) {
                Some(path) => push(path),
                None => defaults.iter().cloned().for_each(&mut push),
            }
        }
        if values.is_empty() {
            defaults.into_iter().for_each(&mut push);
        }
        self.entries.push(Location {
            default,
            resolved_default,
            paths,
        });
    }

    /// The possible locations of an added `default`, relative to the root.
    pub(super) fn paths(&self, default: &str) -> &[String] {
        self.entries
            .iter()
            .find(|entry| entry.default == default)
            .map_or(&[], |entry| entry.paths.as_slice())
    }

    /// Whether the config moves at least one location.
    fn has_moved(&self) -> bool {
        self.entries.iter().any(Location::has_moved)
    }

    /// Whether the config moves `default`.
    pub(super) fn is_moved(&self, default: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.default == default && entry.has_moved())
    }

    /// Add the static patterns of `plugin` for the configured locations to
    /// `result`. The patterns replace the static defaults only for a config in
    /// the plugin root, because a config below the root is another project. The
    /// static patterns do not match the files of that project, so it gets its
    /// default locations too.
    pub(super) fn apply(&self, plugin: &dyn Plugin, result: &mut PluginResult) {
        let config_dir = self.config_path.parent().unwrap_or(self.root);
        let is_root_config = config_parser::lexical_normalize(config_dir)
            == config_parser::lexical_normalize(self.root);
        if is_root_config && !self.has_moved() {
            return;
        }
        result.accumulate_config_entry_patterns = true;
        result.replace_entry_patterns = is_root_config;
        result.replace_used_export_rules = is_root_config;
        for rule in plugin.entry_pattern_rules() {
            for pattern in self.patterns(&rule.pattern) {
                let mut moved = rule.clone();
                moved.parent_relative = pattern.starts_with("../");
                moved.package_relative = !moved.parent_relative;
                moved.default_name = (pattern == rule.pattern).then(|| pattern.clone());
                moved.pattern = pattern;
                result.entry_patterns.push(moved);
            }
        }
        for rule in plugin.used_export_rules() {
            for pattern in self.patterns(&rule.path.pattern) {
                let mut moved = UsedExportRule::new(pattern, rule.exports.iter().cloned());
                moved.path.parent_relative = moved.path.pattern.starts_with("../");
                moved.path.package_relative = !moved.path.parent_relative;
                result.used_exports.push(moved);
            }
        }
        for pattern in plugin.always_used() {
            result.always_used_files.extend(
                self.patterns(pattern)
                    .into_iter()
                    .filter(|moved| moved != pattern && !moved.starts_with("../")),
            );
        }
        if !is_root_config && let Ok(config) = self.config_path.strip_prefix(self.root) {
            let config = config.to_string_lossy().replace('\\', "/");
            result.always_used_files.push(globset::escape(&config));
        }
    }

    /// `pattern` for each configured location. A pattern outside the added
    /// locations stays as it is.
    fn patterns(&self, pattern: &str) -> Vec<String> {
        let Some((location, rest)) = self.find(pattern) else {
            return vec![pattern.to_owned()];
        };
        location
            .paths
            .iter()
            .filter_map(|path| {
                let names_file = SOURCE_EXTENSIONS
                    .iter()
                    .any(|extension| path.ends_with(extension))
                    && !project_read::is_probed_dir(&self.root.join(path));
                match rest.strip_prefix('/') {
                    Some(_) if names_file => None,
                    Some(tail) => {
                        Some(fallow_config::glob_validation::literal_dir_glob(path, tail))
                    }
                    None if names_file => Some(globset::escape(path)),
                    None => Some(format!("{}{rest}", globset::escape(path))),
                }
            })
            .collect()
    }

    /// The most specific added location that holds `path`, and the rest of
    /// `path` after it.
    fn find<'p>(&self, path: &'p str) -> Option<(&Location, &'p str)> {
        self.entries
            .iter()
            .filter_map(|entry| Some((entry, path.strip_prefix(entry.default)?)))
            .filter(|(_, rest)| rest.is_empty() || rest.starts_with(['/', '.']))
            .max_by_key(|(entry, _)| entry.default.len())
    }

    /// `value` relative to the plugin root. A leading slash starts a filesystem
    /// path. `None` for a path that names no project location.
    fn resolve(&self, value: &str) -> Option<String> {
        config_parser::normalize_filesystem_config_path(value, self.config_path, self.root)
            .or_else(|| {
                config_parser::parent_relative_config_path(value, self.config_path, self.root)
            })
            .or_else(|| {
                let directory = self.config_path.parent().unwrap_or(self.root);
                let is_root = !value.is_empty()
                    && config_parser::lexical_normalize(&directory.join(value))
                        == config_parser::lexical_normalize(self.root);
                is_root.then(String::new)
            })
    }
}

impl Location {
    fn has_moved(&self) -> bool {
        self.paths != [self.resolved_default.as_str()]
    }
}

fn join(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}
