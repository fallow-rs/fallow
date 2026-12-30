//! oclif plugin.
//!
//! oclif loads the packages of `plugins` and `devPlugins` by name, and the
//! command, hook and help modules by path, so no source file imports them. The
//! config is the `oclif` key of `package.json`, or an `.oclifrc` or
//! `oclif.config` file in the package root.

use std::path::{Component, Path};

use fallow_config::PackageJson;
use fallow_graph::resolve::{MISSING_ONLY_OUTPUT_DIRS, OUTPUT_DIRS, output_source_dirs};

use super::config_parser::ParsedConfigAst;
use super::module_request::has_glob_syntax;
use super::registry::ConfigBase;
use super::{PathRule, Plugin, PluginResult, UsedExportRule};
use crate::discover::project_read::read_project_file;

const ENABLERS: &[&str] = &["@oclif/core"];

const CONFIG_PATTERNS: &[&str] = &[
    ".oclifrc",
    ".oclifrc.{json,js,mjs,cjs}",
    "oclif.config.{js,mjs,cjs}",
];

/// The extensions of the files that oclif loads.
const MODULE_EXTENSIONS: &str = "{js,cjs,mjs,ts,tsx,mts,cts}";

/// The files of a command directory that oclif does not load.
const SKIPPED_COMMAND_FILES: &str =
    "{d.ts,d.mts,d.cts,test.ts,test.tsx,test.js,spec.ts,spec.tsx,spec.js}";

/// A module that oclif loads by path, and the export that it uses. `*` stands
/// for a config without `identifier`: oclif then takes `default`, or for a hook
/// any function of the module.
type Module = (String, String);

pub struct OclifPlugin;

impl Plugin for OclifPlugin {
    fn name(&self) -> &'static str {
        "oclif"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn is_enabled_with_package_json(&self, pkg: &PackageJson, _root: &Path) -> bool {
        pkg.inline_tool_config("oclif").is_some()
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn config_base(&self) -> ConfigBase {
        // oclif reads a config file from the package that holds it.
        ConfigBase::WorkingDirectory
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        self.resolve_config_in_project(ast, root, root)
    }

    fn resolve_config_in_project(
        &self,
        ast: &ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        // A traced read, so an edit of a manifest outside the workspaces also
        // invalidates the plugin cache.
        let pkg = read_project_file(project_root, &root.join("package.json"))
            .and_then(|source| PackageJson::parse(&source).ok())
            .unwrap_or_default();
        add_config(&mut result, ast, &pkg);
        result
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some("oclif")
    }
}

/// Add what one oclif config loads in the package of `pkg`.
fn add_config(result: &mut PluginResult, ast: &ParsedConfigAst<'_, '_>, pkg: &PackageJson) {
    credit_plugins(result, ast, pkg);

    let mut modules = hook_modules(ast);
    modules.extend(ast.string(&["helpClass"]).map(any_export));
    modules.extend(module_object(ast, &["helpClass"]));
    let commands_dir = ast.string(&["commands"]).or_else(|| {
        let target = ast.string(&["commands", "target"])?;
        match ast.string(&["commands", "strategy"]).as_deref() {
            Some("explicit") => {
                modules.extend(module_object(ast, &["commands"]));
                None
            }
            Some("single") => {
                modules.push(any_export(target));
                None
            }
            _ => Some(target),
        }
    });
    if let Some(dir) = commands_dir {
        add_command_dir(result, &dir);
    }
    for (target, export) in &modules {
        add_module(result, target, export);
    }
}

/// Credit the packages of `plugins` and `devPlugins`.
///
/// oclif matches each value as a pattern against the dependency names:
/// `plugins` against `dependencies`, and `devPlugins` against
/// `devDependencies` too. A plain name is credited as written, so a plugin in
/// an unexpected section is not removed.
fn credit_plugins(result: &mut PluginResult, ast: &ParsedConfigAst<'_, '_>, pkg: &PackageJson) {
    let production = pkg.production_dependency_names();
    let mut with_dev = production.clone();
    with_dev.extend(pkg.dev_dependency_names());

    let mut credited = Vec::new();
    for (key, names) in [("plugins", &production), ("devPlugins", &with_dev)] {
        for value in ast.string_or_array(&[key]) {
            if is_pattern(&value) {
                credited.extend(matching_names(&value, names));
            } else {
                credited.push(value);
            }
        }
    }
    credited.sort_unstable();
    credited.dedup();
    result.referenced_dependencies.extend(credited);
}

fn is_pattern(value: &str) -> bool {
    value.starts_with('!')
        || has_glob_syntax(value)
        || fallow_config::extglob::has_extglob_group(value)
}

/// The names that `pattern` matches, close to `minimatch` in oclif: `*` stops
/// at `/`, and each leading `!` negates the rest, also before `(`.
fn matching_names(pattern: &str, names: &[String]) -> Vec<String> {
    let rest = pattern.trim_start_matches('!');
    let negated = (pattern.len() - rest.len()) % 2 == 1;
    let glob = fallow_config::extglob::rewrite_include(rest);
    let compile = |glob: &str| {
        let glob = globset::GlobBuilder::new(glob)
            .literal_separator(true)
            .empty_alternates(true)
            .build();
        Some(glob.ok()?.compile_matcher())
    };
    let Some(include) = compile(&glob.include) else {
        return Vec::new();
    };
    let excludes: Vec<_> = glob
        .excludes
        .iter()
        .filter_map(|glob| compile(glob))
        .collect();
    let matches = |name: &str| {
        include.is_match(name) && !excludes.iter().any(|exclude| exclude.is_match(name))
    };
    names
        .iter()
        .filter(|name| matches(name) != negated)
        .cloned()
        .collect()
}

fn any_export(target: String) -> Module {
    module(target, None)
}

/// oclif falls back to another function of a hook that has no `default` export.
fn module(target: String, identifier: Option<&str>) -> Module {
    let export = identifier.filter(|name| *name != "default");
    (target, export.unwrap_or("*").to_owned())
}

/// The module of a `{ target, identifier }` object at `path`.
fn module_object(ast: &ParsedConfigAst<'_, '_>, path: &[&str]) -> Option<Module> {
    let field = |name| ast.string(&[path, &[name]].concat());
    Some(module(field("target")?, field("identifier").as_deref()))
}

/// The modules of `hooks`. A hook is a path, a `{ target, identifier }` object,
/// or a list of these.
fn hook_modules(ast: &ParsedConfigAst<'_, '_>) -> Vec<Module> {
    let mut modules = Vec::new();
    for event in ast.object_keys(&["hooks"]) {
        let path = ["hooks", event.as_str()];
        if !ast.object_keys(&path).is_empty() {
            modules.extend(module_object(ast, &path));
            continue;
        }
        modules.extend(ast.string_or_array(&path).into_iter().map(any_export));
        for fields in ast.array_object_fields(&path, &["target", "identifier"]) {
            if let [targets, identifiers] = fields.as_slice()
                && let Some(target) = targets.first()
            {
                let identifier = identifiers.first().map(String::as_str);
                modules.push(module(target.clone(), identifier));
            }
        }
    }
    modules
}

/// `target` without `.` segments. oclif joins it to the package root, also when
/// it starts with `/`. `None` for the package root and for a path with `..`.
fn package_path(target: &str) -> Option<String> {
    let mut names = Vec::new();
    for component in Path::new(target).components() {
        match component {
            Component::Normal(name) => names.push(name.to_str()?),
            Component::CurDir | Component::RootDir => {}
            _ => return None,
        }
    }
    (!names.is_empty()).then(|| names.join("/"))
}

/// The sources that a build can make the directory `path` from, for a `path`
/// below an output directory. `dist/commands` comes from `src/commands`, or
/// from `commands` when `rootDir` is the package root. The latter is empty for
/// the output directory itself.
fn source_dirs(path: &str) -> Vec<String> {
    output_source_dirs(Path::new(path), &[OUTPUT_DIRS, MISSING_ONLY_OUTPUT_DIRS])
        .flat_map(|source| {
            let source = source.to_string_lossy().replace('\\', "/");
            let source = source.trim_end_matches('/');
            // The index of the `src` segment that replaced the output directory.
            let src = path
                .split('/')
                .zip(source.split('/'))
                .take_while(|(output, source)| output == source)
                .count();
            let without_src: Vec<&str> = source
                .split('/')
                .enumerate()
                .filter_map(|(index, segment)| (index != src).then_some(segment))
                .collect();
            [source.to_owned(), without_src.join("/")]
        })
        .collect()
}

/// The sources of the module `stem`. Only its directory is mapped, so a module
/// with the name of an output directory, such as `build`, keeps its name.
fn source_modules(stem: &str) -> Vec<String> {
    match stem.rsplit_once('/') {
        Some((dir, name)) => source_dirs(dir)
            .into_iter()
            .map(|dir| Path::new(&dir).join(name))
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect(),
        None => source_dirs(stem),
    }
}

/// Make the files of `rule` entry points. `export` stays used under
/// `includeEntryExports`.
fn add_entry(result: &mut PluginResult, rule: PathRule, export: &str) {
    result.entry_export_credits.push(UsedExportRule {
        path: rule.clone(),
        exports: vec![export.to_owned()],
    });
    result.entry_patterns.push(rule);
}

/// Make the files of a command directory entry points, as written and as
/// source.
fn add_command_dir(result: &mut PluginResult, target: &str) {
    let Some(target) = package_path(target) else {
        return;
    };
    let sources = source_dirs(&target);
    let dirs = std::iter::once(target).chain(sources);
    // An empty source is the package root, which holds more than commands.
    for dir in dirs.filter(|dir| !dir.is_empty()) {
        let dir = globset::escape(&dir);
        let rule = PathRule::new(format!("{dir}/**/*.{MODULE_EXTENSIONS}"))
            .with_excluded_globs([format!("{dir}/**/*.{SKIPPED_COMMAND_FILES}")]);
        // oclif scans a command file for its class.
        add_entry(result, rule, "*");
    }
}

/// Make one module that oclif loads an entry point. The path can omit the
/// extension or name a directory with an index file.
fn add_module(result: &mut PluginResult, target: &str, export: &str) {
    let Some(target) = package_path(target) else {
        return;
    };
    let stem = [".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|extension| target.strip_suffix(extension))
        .unwrap_or(&target);
    let stems = source_modules(stem);
    let stems = stems.iter().map(String::as_str).chain([stem]);
    for stem in stems.filter(|stem| !stem.is_empty()) {
        let stem = globset::escape(stem);
        for file in [stem.clone(), format!("{stem}/index")] {
            let rule = PathRule::new(format!("{file}.{MODULE_EXTENSIONS}"));
            add_entry(result, rule, export);
        }
    }
    // The path can name a source file, such as `./src/hooks/init.ts`.
    add_entry(result, PathRule::new(globset::escape(&target)), export);
}
