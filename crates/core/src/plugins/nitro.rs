//! Nitro plugin.
//!
//! Detects Nitro server engine projects. Credits the config files, the server
//! entry, the scan directories below `serverDir` and `scanDirs`, and the
//! modules that `nitro.config.*` names. The rules follow `nitro` 3 (`loadOptions`
//! and `scanHandlers`). Nitro 3 scans no directory by default. `nitropack` 2
//! scans the package root, so the static entry patterns are its defaults.
//! Nitro 3 loads its builder from the project by name, so no module imports the
//! builder package. The plugin credits the package that the build uses.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;
use oxc_ast::ast::ObjectPropertyKind;

use crate::discover::project_read;

use super::config_parser::{self, ParsedConfigAst};
use super::production_output::strict_static_config_object;
use super::registry::EmptyEntryPatterns;
use super::{PathRule, Plugin, PluginResult};
use crate::scripts::{split_shell_operators, split_unquoted_tokens};

const ENABLERS: &[&str] = &["nitropack", "nitro"];

/// The module extensions that Nitro scans for, as a brace group.
macro_rules! scan_extensions {
    () => {
        "{js,mjs,cjs,ts,mts,cts,tsx,jsx}"
    };
}

/// The files that Nitro 3 never loads from a scan directory.
const SCAN_IGNORE: &[&str] = &[
    concat!("**/*.{test,spec}.", scan_extensions!()),
    "**/*.d.{ts,mts,cts}",
];

/// The extensions of a detected server entry, in the order that Nitro tries
/// them. Nitro tries `server.<ext>` and then `server.node.<ext>` for each one.
const SERVER_ENTRY_EXTENSIONS: &[&str] = &["ts", "js", "mts", "mjs", "tsx", "jsx"];

/// The scan directories of `nitropack` 2. They also stay for a Nitro 3 package
/// whose `serverDir` the plugin cannot read. `ignorePluginEntries` items name
/// these patterns by their exact text.
const ENTRY_PATTERNS: &[&str] = &[
    "server/**/*.{ts,js}",
    "routes/**/*.{ts,js}",
    "api/**/*.{ts,js}",
    "middleware/**/*.{ts,js}",
];

/// The bundler configs that can set Nitro 3 options through the `nitro()`
/// plugin.
const BUNDLER_OPTION_SOURCES: &[(&str, &[&str])] = &[
    ("vite.config", MODULE_CONFIG_EXTENSIONS),
    ("rsbuild.config", MODULE_CONFIG_EXTENSIONS),
];

/// The files other than `nitro.config.*` that c12 merges into the options.
const MERGED_OPTION_SOURCES: &[(&str, &[&str])] = &[
    (".config/nitro", MODULE_CONFIG_EXTENSIONS),
    (
        ".config/nitro",
        &["json", "jsonc", "json5", "yaml", "yml", "toml"],
    ),
    ("", &["nitrorc"]),
];

const MODULE_CONFIG_EXTENSIONS: &[&str] = &["js", "ts", "mjs", "cjs", "mts", "cts"];

const CONFIG_PATTERNS: &[&str] = &[
    "nitro.config.{js,ts,mjs,cjs,mts,cts}",
    "nitro.config.{json,jsonc}",
];

// Nitro loads both module and data configs through c12, which reads only the
// first of these files that exists.
pub(super) const CONFIG_FILES: &[&str] = &[
    "nitro.config.js",
    "nitro.config.ts",
    "nitro.config.mjs",
    "nitro.config.cjs",
    "nitro.config.mts",
    "nitro.config.cts",
    "nitro.config.json",
    "nitro.config.jsonc",
    "nitro.config.json5",
    "nitro.config.yaml",
    "nitro.config.yml",
    "nitro.config.toml",
];

/// The formats of [`CONFIG_FILES`] that [`CONFIG_PATTERNS`] does not match.
const UNREAD_CONFIG_EXTENSIONS: &[&str] = &[".json5", ".yaml", ".yml", ".toml"];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] =
    &[("nitro.config.{js,ts,mjs,cjs,mts,cts}", &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = ENABLERS;

pub struct NitroPlugin;

impl Plugin for NitroPlugin {
    fn name(&self) -> &'static str {
        "nitro"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn config_file_exports(&self) -> &'static [(&'static str, &'static [&'static str])] {
        CONFIG_FILE_EXPORTS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_FILES
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        self.resolve_config_in_project(ast, root, root)
    }

    /// Nitro reads the config of the directory that it runs in. The root run
    /// also reads the config of a nested app, so each path resolves against the
    /// config directory, and only a config at `root` replaces the defaults.
    fn resolve_config_in_project(
        &self,
        ast: &ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        let Some(config_dir) = ast.path.parent() else {
            return result;
        };
        let Some(app_dir) = dir_below_root(config_dir, root).filter(|_| is_active_config(ast.path))
        else {
            return result;
        };

        result.accumulate_config_entry_patterns = true;
        for module in configured_modules(ast) {
            push_module_entry(&mut result, &module, ast.path, root);
        }
        let scan = ScanOptions::read(ast);
        for dir in ast.string_array(&["scanDirs"]) {
            if let Some(dir) = config_dir_value(Path::new(&dir), ast.path, root) {
                result.entry_patterns.extend(scan.rules(&dir));
            }
        }
        let version = NitroVersion::nearest(config_dir, project_root);
        if version != NitroVersion::Two {
            push_server_options(&mut result, ast, root, &app_dir, version, &scan);
        }
        if version == NitroVersion::Three {
            let builder = BuilderChoice::read(ast, config_dir);
            push_builder_credit(&mut result, &builder, config_dir, project_root);
        }

        for rule in &mut result.entry_patterns {
            rule.package_relative = true;
        }
        result
    }

    /// Nitro compiles production builds into a self-contained `.output`
    /// directory by bundling code and tracing external runtime packages.
    ///
    /// Without a config, Nitro 3 looks for the server entry in the package root
    /// and scans no directory.
    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let version = NitroVersion::of_manifest(pkg);
        let server_entry = (version != NitroVersion::Two)
            .then(|| detect_server_entry(root, None, ""))
            .flatten();
        result.set_production_output_bundling(super::production_output::nitro_package_bundling(
            root,
            server_entry.is_some(),
        ));
        result
            .entry_patterns
            .extend(server_entry.map(|entry| PathRule {
                package_relative: true,
                ..PathRule::new(entry)
            }));
        if version == NitroVersion::Three
            && !has_any_file(root, CONFIG_FILES.iter().copied())
            && !has_other_option_source(root)
        {
            result.replace_entry_patterns = true;
            result.empty_entry_patterns = EmptyEntryPatterns::RemoveDefaults;
        }
        if version == NitroVersion::Three
            && let Some(builder) = BuilderChoice::without_read_config(root)
        {
            let project_root = project_read::config_project_root(root);
            push_builder_credit(&mut result, &builder, root, &project_root);
        }
        result
    }
}

/// The Nitro major version that a manifest declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NitroVersion {
    /// Only `nitropack`: it scans the package root and has no server entry.
    Two,
    /// `nitro`: it detects a server entry and scans no directory by default.
    Three,
    /// No manifest names either package, so the defaults of both apply.
    Unknown,
}

impl NitroVersion {
    fn of_manifest(pkg: &PackageJson) -> Self {
        let deps = pkg.all_dependency_names();
        if deps.iter().any(|dep| dep == "nitro") {
            Self::Three
        } else if deps.iter().any(|dep| dep == "nitropack") {
            Self::Two
        } else {
            Self::Unknown
        }
    }

    /// The version in the nearest manifest that names a Nitro package, from
    /// `dir` up to `project_root`.
    fn nearest(dir: &Path, project_root: &Path) -> Self {
        manifests_above(dir, project_root)
            .map(|(_, pkg)| Self::of_manifest(&pkg))
            .find(|version| *version != Self::Unknown)
            .unwrap_or(Self::Unknown)
    }
}

/// Each manifest with its path, from `dir` up to `project_root`.
fn manifests_above(
    dir: &Path,
    project_root: &Path,
) -> impl Iterator<Item = (PathBuf, PackageJson)> {
    dir.ancestors()
        .take_while(move |dir| dir.starts_with(project_root))
        .filter_map(move |dir| {
            let path = dir.join("package.json");
            let source = project_read::read_project_file(project_root, &path)?;
            Some((path, PackageJson::parse(&source).ok()?))
        })
}

/// The builder that Nitro 3 selects, as in `resolveBuilder` of
/// `src/config/resolvers/builder.ts`. The `--builder` flag wins over the
/// config, and the config wins over `NITRO_BUILDER`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BuilderChoice {
    /// Nothing names a builder, so Nitro uses `vite` or `rolldown`.
    Implicit,
    Explicit(String),
    /// `false`: Nitro runs the server from its sources.
    Disabled,
    /// The plugin cannot read which builder a file or a script selects.
    Unreadable,
}

impl BuilderChoice {
    /// The choice of the Nitro config in `config_dir`.
    fn read(ast: &ParsedConfigAst<'_, '_>, config_dir: &Path) -> Self {
        const KEY: &str = "builder";
        if is_option_absent(ast, KEY) {
            return Self::without_option(config_dir);
        }
        // A spread or an environment block can replace a literal value.
        if !no_property_sets(ast, |name| name.starts_with('$')) {
            return Self::Unreadable;
        }
        match (ast.boolean(&[KEY]), ast.string(&[KEY])) {
            (Some(false), _) => Self::Disabled,
            (None, Some(name)) => Self::from_name(&name),
            _ => Self::Unreadable,
        }
    }

    /// The choice for an app in `dir` without a config that the plugin reads,
    /// or `None` when [`Self::read`] gives the choice.
    fn without_read_config(dir: &Path) -> Option<Self> {
        let active = CONFIG_FILES
            .iter()
            .find(|name| project_read::is_probed_file(&dir.join(name)));
        match active {
            None => Some(Self::without_option(dir)),
            Some(name) => UNREAD_CONFIG_EXTENSIONS
                .iter()
                .any(|ext| name.ends_with(ext))
                .then_some(Self::Unreadable),
        }
    }

    /// The choice when `nitro.config.*` in `dir` does not set the option.
    fn without_option(dir: &Path) -> Self {
        if has_option_source(dir, MERGED_OPTION_SOURCES) {
            Self::Unreadable
        } else {
            Self::Implicit
        }
    }

    /// The choice for a literal in a config or a script. A script can also
    /// pass a shell expansion.
    fn from_name(name: &str) -> Self {
        match name {
            "" => Self::Implicit,
            "false" => Self::Disabled,
            name if name.contains(['$', '`', '%']) => Self::Unreadable,
            name => Self::Explicit(name.to_owned()),
        }
    }

    /// The packages that Nitro loads from the project for this choice. Nitro
    /// does not need a package for `bun`, and the Vite plugin credits `vite`.
    fn packages(&self, implicit: &'static [&'static str]) -> &'static [&'static str] {
        match self {
            Self::Implicit => implicit,
            Self::Explicit(name) => match name.as_str() {
                "rolldown" => &["rolldown"],
                "rollup" => &["rollup"],
                "rspack" => &["@rspack/core"],
                _ => &[],
            },
            Self::Disabled => &[],
            Self::Unreadable => &["rolldown", "rollup", "@rspack/core"],
        }
    }
}

/// A command in a package script that selects a builder.
#[derive(Debug, PartialEq, Eq)]
struct BuilderCommand {
    /// `nitro dev`, which does not run Vite.
    is_dev: bool,
    choice: BuilderChoice,
}

/// The builder of each `nitro` command in `script` that bundles the server,
/// and of each command that sets `NITRO_BUILDER`. `configured` is the choice
/// of the config.
fn builder_commands(script: &str, configured: &BuilderChoice) -> Vec<BuilderCommand> {
    let mut commands = Vec::new();
    let mut variable = None;
    for segment in split_shell_operators(script) {
        let words: Vec<&str> = split_unquoted_tokens(segment)
            .into_iter()
            .map(unquote)
            .collect();
        let assigned = words
            .iter()
            .find_map(|word| word.strip_prefix("NITRO_BUILDER="))
            .map(|name| BuilderChoice::from_name(unquote(name)));
        let subcommand = words.windows(2).position(|pair| {
            pair[0].rsplit('/').next() == Some("nitro")
                && matches!(pair[1], "build" | "deploy" | "dev")
        });
        if assigned.is_none() && subcommand.is_none() {
            continue;
        }
        variable = assigned.or(variable);
        let arguments = subcommand.map_or(&[][..], |index| &words[index + 1..]);
        let choice = builder_flag(arguments).unwrap_or_else(|| match (configured, &variable) {
            (BuilderChoice::Implicit, Some(choice)) => choice.clone(),
            _ => configured.clone(),
        });
        commands.push(BuilderCommand {
            is_dev: arguments.first() == Some(&"dev"),
            choice,
        });
    }
    commands
}

/// The value of `--builder` in the arguments of a `nitro` command.
fn builder_flag(arguments: &[&str]) -> Option<BuilderChoice> {
    arguments.iter().enumerate().find_map(|(index, argument)| {
        let value = argument.strip_prefix("--builder")?;
        let name = match value.strip_prefix('=') {
            Some(name) => name,
            None if value.is_empty() => arguments.get(index + 1)?,
            None => return None,
        };
        Some(BuilderChoice::from_name(unquote(name)))
    })
}

fn unquote(word: &str) -> &str {
    word.trim_matches(['"', '\''])
}

/// Credit the builder packages of the app in `app_dir`. Nitro resolves a
/// builder from the app directory, so the credit goes to the manifest of the
/// app and to each manifest above it. A sibling package gets no credit.
fn push_builder_credit(
    result: &mut PluginResult,
    configured: &BuilderChoice,
    app_dir: &Path,
    project_root: &Path,
) {
    let manifests: Vec<_> = manifests_above(app_dir, project_root).collect();
    let mut commands: Vec<_> = manifests
        .first()
        .and_then(|(_, pkg)| pkg.scripts.as_ref())
        .into_iter()
        .flat_map(|scripts| scripts.values())
        .flat_map(|script| builder_commands(script, configured))
        .collect();
    if commands.is_empty() {
        commands.push(BuilderCommand {
            is_dev: false,
            choice: configured.clone(),
        });
    }
    let selects_vite = manifests.iter().any(|(_, pkg)| pkg.has_dependency("vite"))
        && has_nitro_vite_config(app_dir, project_root);
    let mut packages: Vec<&str> = commands
        .iter()
        .flat_map(|command| {
            let implicit: &[&str] = if selects_vite && !command.is_dev {
                &[]
            } else {
                &["rolldown"]
            };
            command.choice.packages(implicit)
        })
        .copied()
        .collect();
    packages.sort_unstable();
    packages.dedup();
    for (path, pkg) in &manifests {
        result.package_referenced_dependencies.extend(
            packages
                .iter()
                .filter(|package| pkg.has_dependency(package))
                .map(|package| (path.clone(), (*package).to_owned())),
        );
    }
}

/// Whether a Vite config in `dir` contains the text `nitro(`, the same check
/// that Nitro does.
fn has_nitro_vite_config(dir: &Path, project_root: &Path) -> bool {
    MODULE_CONFIG_EXTENSIONS.iter().any(|ext| {
        project_read::read_project_file(project_root, &dir.join(format!("vite.config.{ext}")))
            .is_some_and(|source| source.contains("nitro("))
    })
}

/// Add the entries that `serverDir` and `serverEntry` select for the app in
/// `app_dir`, which is relative to `root`.
fn push_server_options(
    result: &mut PluginResult,
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
    app_dir: &str,
    version: NitroVersion,
    scan: &ScanOptions,
) {
    let server_dir = ServerDir::read(ast, root);
    let server_entry = ServerEntry::read(ast);
    let keeps_defaults = match server_dir {
        ServerDir::Unreadable => true,
        ServerDir::Unset => {
            version == NitroVersion::Unknown || has_other_option_source(&root.join(app_dir))
        }
        ServerDir::NotInPackage | ServerDir::Path(_) => false,
    };
    let is_default = keeps_defaults && server_entry == ServerEntry::Detect;
    if app_dir.is_empty() && !is_default {
        result.replace_entry_patterns = true;
        result.empty_entry_patterns = EmptyEntryPatterns::RemoveDefaults;
        if keeps_defaults {
            result.entry_patterns.extend(default_scan_rules());
        }
    }

    let server_dir = match &server_dir {
        ServerDir::Path(dir) => Some(dir.as_str()),
        ServerDir::Unset | ServerDir::Unreadable | ServerDir::NotInPackage => None,
    };
    if let Some(dir) = server_dir {
        result.entry_patterns.extend(scan.rules(dir));
    }
    match server_entry {
        ServerEntry::Disabled => {}
        ServerEntry::Handler(handler) => push_module_entry(result, &handler, ast.path, root),
        ServerEntry::Detect => result.entry_patterns.extend(
            detect_server_entry(root, server_dir, app_dir)
                .map(|entry| PathRule::new(globset::escape(&entry))),
        ),
    }
}

/// The `serverDir` option, relative to the package root.
#[derive(Debug, PartialEq, Eq)]
enum ServerDir {
    /// The config object is static and does not have the option.
    Unset,
    /// The option can have a value that the plugin cannot read.
    Unreadable,
    /// `false`, or a directory outside the package. No file of the package is
    /// in it.
    NotInPackage,
    /// Empty for the package root.
    Path(String),
}

impl ServerDir {
    fn read(ast: &ParsedConfigAst<'_, '_>, root: &Path) -> Self {
        const KEY: &str = "serverDir";
        let raw = match ast.boolean(&[KEY]) {
            Some(false) => return Self::NotInPackage,
            Some(true) => PathBuf::from("server"),
            None => match ast.path(&[KEY]) {
                Some(raw) => raw,
                None if is_option_absent(ast, KEY) => return Self::Unset,
                None => return Self::Unreadable,
            },
        };
        config_dir_value(&raw, ast.path, root).map_or(Self::NotInPackage, Self::Path)
    }
}

/// Whether the config sets no `key`. A spread, a dynamic key, `extends` and an
/// environment block such as `$production` can each set it, so they give
/// `false`.
fn is_option_absent(ast: &ParsedConfigAst<'_, '_>, key: &str) -> bool {
    no_property_sets(ast, |name| {
        name == key || name == "extends" || name.starts_with('$')
    })
}

/// Whether the config is a static object without a spread, a dynamic key or a
/// key that `sets` accepts.
fn no_property_sets(ast: &ParsedConfigAst<'_, '_>, sets: impl Fn(&str) -> bool) -> bool {
    let is_json = ast
        .path
        .extension()
        .is_some_and(|ext| ext == "json" || ext == "jsonc");
    ast.read(|program| {
        let config = if is_json {
            config_parser::find_config_object(program)?
        } else {
            strict_static_config_object(program, &["defineConfig", "defineNitroConfig"])?
        };
        let can_set_key = config.properties.iter().any(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return true;
            };
            property
                .key
                .static_name()
                .is_none_or(|name| name.as_str().is_none_or(&sets))
        });
        Some(!can_set_key)
    })
    .unwrap_or(false)
}

/// The `serverEntry` option.
#[derive(Debug, PartialEq, Eq)]
enum ServerEntry {
    /// Nitro looks for a `server` module.
    Detect,
    Disabled,
    Handler(PathBuf),
}

impl ServerEntry {
    fn read(ast: &ParsedConfigAst<'_, '_>) -> Self {
        if ast.boolean(&["serverEntry"]) == Some(false) {
            return Self::Disabled;
        }
        ast.path(&["serverEntry"])
            .or_else(|| ast.path(&["serverEntry", "handler"]))
            .filter(|handler| !handler.as_os_str().is_empty())
            .map_or(Self::Detect, Self::Handler)
    }
}

/// The options that select the files of each scan directory.
struct ScanOptions {
    /// The directories that Nitro scans recursively.
    names: Vec<String>,
    /// The `ignore` globs, relative to each scan directory. A glob also ignores
    /// the files below a directory that it matches.
    ignore: Vec<String>,
}

impl ScanOptions {
    fn read(ast: &ParsedConfigAst<'_, '_>) -> Self {
        let configured = |key: &str, default: &str| {
            ast.string(&[key])
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        let mut names = vec![
            configured("apiDir", "api"),
            configured("routesDir", "routes"),
            "middleware".to_owned(),
            "plugins".to_owned(),
        ];
        if ast.boolean(&["experimental", "tasks"]) == Some(true) {
            names.push("tasks".to_owned());
        }
        let ignore = ast
            .string_array(&["ignore"])
            .iter()
            // Nitro drops each glob that names a parent directory.
            .filter(|glob| !glob.contains("../"))
            .map(|glob| glob.trim_start_matches("./").trim_end_matches('/'))
            .filter(|glob| !glob.is_empty() && !glob.starts_with('/'))
            .flat_map(|glob| [glob.to_owned(), format!("{glob}/**")])
            .collect();
        Self { names, ignore }
    }

    /// The rules for one scan directory, which is relative to the package root.
    /// Nitro loads a module only from `modules/<name>.<ext>` and
    /// `modules/<name>/index.<ext>`.
    fn rules(&self, scan_dir: &str) -> Vec<PathRule> {
        let below = |name: &str, glob: &str| {
            let dir = config_parser::lexical_normalize(&Path::new(scan_dir).join(name));
            let dir = globset::escape(&config_parser::path_to_config_string(&dir));
            join_relative(&dir, glob)
        };
        let ignore: Vec<String> = self
            .ignore
            .iter()
            .map(|glob| join_relative(&globset::escape(scan_dir), glob))
            .collect();
        self.names
            .iter()
            .map(|name| below(name, concat!("**/*.", scan_extensions!())))
            .chain([
                below("modules", concat!("*.", scan_extensions!())),
                below("modules", concat!("*/index.", scan_extensions!())),
            ])
            .map(|pattern| {
                PathRule::new(pattern)
                    .with_excluded_globs(SCAN_IGNORE.iter().copied())
                    .with_excluded_extglobs(&ignore)
            })
            .collect()
    }
}

/// The static defaults, for a config that changes only the server entry. They
/// keep their names, so `ignorePluginEntries` still removes them.
fn default_scan_rules() -> impl Iterator<Item = PathRule> {
    ENTRY_PATTERNS.iter().map(|pattern| PathRule {
        default_name: Some((*pattern).to_owned()),
        ..PathRule::new(*pattern)
    })
}

/// The server entry that Nitro detects, relative to `root`. Nitro looks in
/// `server_dir` before `app_dir`, the directory that it runs in. Both are
/// relative to `root`.
fn detect_server_entry(root: &Path, server_dir: Option<&str>, app_dir: &str) -> Option<String> {
    server_dir
        .into_iter()
        .chain([app_dir])
        .flat_map(|dir| {
            SERVER_ENTRY_EXTENSIONS.iter().flat_map(move |ext| {
                [format!("server.{ext}"), format!("server.node.{ext}")]
                    .map(|name| join_relative(dir, &name))
            })
        })
        .find(|entry| project_read::is_probed_file(&root.join(entry)))
}

/// The modules that a config names by path. A `modules` value that is not
/// relative or absolute can name a package, so it is not a path.
fn configured_modules(ast: &ParsedConfigAst<'_, '_>) -> Vec<PathBuf> {
    let mut modules = ast.array_object_strings(&["handlers"], "handler");
    modules.extend(ast.array_object_strings(&["devHandlers"], "handler"));
    modules.extend(ast.string_array(&["plugins"]));
    modules.extend(ast.string_or_array(&["errorHandler"]));
    modules.extend(ast.string_or_array(&["routes"]));
    modules.extend(ast.object_nested_strings(&["routes"], &["handler"]));
    modules.extend(ast.object_nested_strings(&["tasks"], &["handler"]));
    modules.extend(ast.string(&["renderer", "handler"]));
    modules.extend(
        ast.string_array(&["modules"])
            .into_iter()
            .filter(|module| module.starts_with(['.', '/']) || Path::new(module).is_absolute()),
    );
    modules.into_iter().map(PathBuf::from).collect()
}

fn push_module_entry(result: &mut PluginResult, module: &Path, config_path: &Path, root: &Path) {
    if let Some(path) = config_parser::normalize_filesystem_config_path(module, config_path, root) {
        result.push_entry_path(globset::escape(&path));
    }
}

/// Whether c12 reads this config: no config file with a higher priority exists
/// in the same directory.
fn is_active_config(config_path: &Path) -> bool {
    let own_name = config_path.file_name();
    let higher_priority = CONFIG_FILES
        .iter()
        .copied()
        .take_while(|name| Some(std::ffi::OsStr::new(name)) != own_name);
    !config_path
        .parent()
        .is_some_and(|dir| has_any_file(dir, higher_priority))
}

/// Whether a file next to the Nitro config can set options that the plugin
/// does not read.
fn has_other_option_source(dir: &Path) -> bool {
    has_option_source(dir, BUNDLER_OPTION_SOURCES) || has_option_source(dir, MERGED_OPTION_SOURCES)
}

fn has_option_source(dir: &Path, sources: &[(&str, &[&str])]) -> bool {
    has_any_file(
        dir,
        sources.iter().flat_map(|(stem, extensions)| {
            extensions.iter().map(move |ext| format!("{stem}.{ext}"))
        }),
    )
}

fn has_any_file(dir: &Path, names: impl IntoIterator<Item = impl AsRef<Path>>) -> bool {
    names
        .into_iter()
        .any(|name| project_read::is_probed_file(&dir.join(name)))
}

/// A directory option of the config, relative to `root`: empty for `root`
/// itself, `None` for a directory outside it. Nitro reads a leading `/` as a
/// filesystem path and an empty value as the config directory.
fn config_dir_value(raw: &Path, config_path: &Path, root: &Path) -> Option<String> {
    config_parser::normalize_filesystem_config_path(raw, config_path, root).or_else(|| {
        let dir = config_path
            .parent()?
            .join(config_parser::path_from_config_string(
                &config_parser::path_to_config_string(raw),
            ));
        dir_below_root(&dir, root)
    })
}

/// `dir` relative to `root`, or `None` when it is outside `root`.
fn dir_below_root(dir: &Path, root: &Path) -> Option<String> {
    config_parser::lexical_normalize(dir)
        .strip_prefix(root)
        .ok()
        .map(config_parser::path_to_config_string)
}

fn join_relative(dir: &str, path: &str) -> String {
    if dir.is_empty() {
        path.to_owned()
    } else {
        format!("{dir}/{path}")
    }
}

#[cfg(test)]
#[path = "nitro_tests.rs"]
mod tests;
