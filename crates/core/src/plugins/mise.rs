//! mise plugin.
//!
//! mise reads tasks from `mise.toml` and related config files. A task `run`
//! command can start a package binary or a local script, so the plugin credits
//! those commands. mise installs its own tools on `PATH`, so a bare command
//! such as `eslint .` can be a global tool. The plugin credits a bare command
//! only when the config puts `node_modules/.bin` of the task directory on
//! `PATH`. Explicit forms always count: a package manager runner
//! (`npx eslint`, `pnpm exec vitest`), a `node_modules/.bin/` path, a relative
//! script path, and `node <file>`.
//!
//! The plugin also reads the commands of `[hooks]` and `[[watch_files]]`, the
//! `file` of a task, and the scripts in the task directories.

use crate::plugins::config_parser::ParsedConfigAst;
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use super::config_parser::lexical_normalize;
use super::{Plugin, PluginResult};
use crate::discover::project_read::{
    is_inside_scope, is_probed_dir, is_probed_file, read_project_dir, read_project_file,
};
use crate::scripts;

const CONFIG_PATTERNS: &[&str] = &[
    "{mise,.mise}{,.*}.toml",
    "{mise,.mise}/config{,.*}.toml",
    ".config/mise{,.*}.toml",
    ".config/mise/config{,.*}.toml",
    ".config/mise/mise{,.local}.toml",
    "{mise,.mise}/conf.d/[!.]*.toml",
    ".config/mise/conf.d/[!.]*.toml",
];

/// mise loads every config file that it finds, so each one stays used.
const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

/// A package script that calls `mise` also activates the plugin.
const SCRIPT_ENABLERS: &[&str] = &["mise"];

/// The fixed config locations that activate the plugin in a project
/// directory. The glob forms in `CONFIG_PATTERNS` only add files to a project
/// that one of these files, or a `mise` script, already activates.
const ACTIVATION_FILES: &[&str] = &[
    "mise.toml",
    ".mise.toml",
    "mise/config.toml",
    ".mise/config.toml",
    ".config/mise.toml",
    ".config/mise/config.toml",
];

/// Commands that run a package binary from the project.
const PACKAGE_MANAGERS: &[&str] = &["npm", "npx", "pnpm", "pnpx", "yarn", "bun", "bunx"];

/// Commands that run another command from their arguments.
const WRAPPERS: &[&str] = &[
    "c8",
    "concurrently",
    "cross-env",
    "dotenv",
    "dotenvx",
    "env",
    "env-cmd",
    "mise",
    "nice",
    "nohup",
    "nyc",
    "op",
    "retry-cli",
    "time",
];

/// Wrappers that run the command after a `--` separator.
const END_OF_OPTIONS_WRAPPERS: &[&str] = &["dotenvx", "env-cmd", "mise", "op"];

/// The limit for nested wrappers and substitutions in one command.
const MAX_DEPTH: usize = 8;

/// The task directories of a config that sets no `task_config.includes`.
const DEFAULT_TASK_DIRS: &[&str] = &[
    "mise-tasks",
    ".mise-tasks",
    ".mise/tasks",
    ".config/mise/tasks",
    "mise/tasks",
];

/// The hooks that mise runs in the project root. A `cd` hook runs in the
/// directory of the shell, so its paths name no fixed file.
const ROOT_HOOKS: &[&str] = &[
    "enter",
    "leave",
    "preinstall",
    "postinstall",
    "preuninstall",
    "postuninstall",
];

const LOCAL_BIN_DIR: &str = "node_modules/.bin";

pub struct MisePlugin;

impl Plugin for MisePlugin {
    fn name(&self) -> &'static str {
        "mise"
    }

    fn script_enablers(&self) -> &'static [&'static str] {
        SCRIPT_ENABLERS
    }

    fn is_enabled_with_deps(&self, _deps: &[String], root: &Path) -> bool {
        ACTIVATION_FILES
            .iter()
            .any(|file| is_probed_file(&root.join(file)))
            || DEFAULT_TASK_DIRS
                .iter()
                .any(|dir| is_probed_dir(&root.join(dir)))
    }

    /// The task directories come from all the config files of a package
    /// together, and mise finds the default ones without a config file.
    fn resolve_package_json(&self, _pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let (dirs, excludes) = task_directories(root);
        let mut walk = TaskWalk {
            root,
            excludes: &excludes,
            entries_left: MAX_TASK_ENTRIES,
            files: &mut result.setup_files,
        };
        for dir in dirs {
            walk.collect(&dir, 0);
        }
        result
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let config_path = ast.path;
        let source = ast.source;
        let Ok(config) = fallow_config::toml_input::from_str::<toml::Table>(source) else {
            return PluginResult::default();
        };
        let mut credits = collect_task_credits(&config, config_path);
        // mise runs exactly this file, so a file with another extension does
        // not count.
        let task_files = std::mem::take(&mut credits.task_files);
        credits.files.extend(task_files.into_iter().filter(|file| {
            is_inside_scope(root, file)
                && crate::discover::project_read::is_probed_file_if_cached(file)
        }));
        let mut packages: Vec<String> = credits.packages.into_iter().collect();
        packages.sort_unstable();
        let mut result = PluginResult {
            referenced_dependencies: packages,
            setup_files: credits.files,
            ..PluginResult::default()
        };
        for pattern in credits.patterns {
            if let Ok(relative) = pattern.strip_prefix(root) {
                result.push_entry_pattern(relative.to_string_lossy().replace('\\', "/"));
            }
        }
        result
    }
}

/// The packages and files that the tasks of one config file use.
#[derive(Debug, Default)]
struct TaskCredits {
    packages: FxHashSet<String>,
    files: Vec<PathBuf>,
    /// The `file` of each task.
    task_files: Vec<PathBuf>,
    /// Absolute globs of the files that a task command reads, such as the
    /// template folder of `email dev`.
    patterns: Vec<PathBuf>,
}

fn collect_task_credits(config: &toml::Table, config_path: &Path) -> TaskCredits {
    let mut credits = TaskCredits::default();
    let Some(config_root) = config_root_of(config_path) else {
        return credits;
    };
    let default_dir = config
        .get("task_config")
        .and_then(|value| value.get("dir"))
        .and_then(toml::Value::as_str)
        .unwrap_or(".");
    let global_env = env_tables(config.get("env"));
    let task_templates = config.get("task_templates").and_then(toml::Value::as_table);

    let root_has_local_bin = has_local_bin_path(global_env.iter(), &config_root, &config_root);
    let mut root_collector = CommandCollector {
        dir: &config_root,
        credits: &mut credits,
    };
    for script in root_commands(config) {
        if !has_template(script) {
            root_collector.collect_script(script, root_has_local_bin, 0);
        }
    }

    let tasks = config.get("tasks").and_then(toml::Value::as_table);
    for task in tasks.into_iter().flat_map(toml::Table::values) {
        let ResolvedTask {
            runs,
            file,
            dir: task_dir,
            env: task_env,
        } = match task {
            toml::Value::String(_) | toml::Value::Array(_) => ResolvedTask {
                runs: vec![task],
                ..ResolvedTask::default()
            },
            toml::Value::Table(table) => resolve_task_inheritance(table, task_templates),
            _ => continue,
        };
        // mise resolves `file` from the config root, not from `dir`.
        // A task with `file` does not run its `run` commands.
        if let Some(file) = file {
            credits
                .task_files
                .extend(local_task_path(file, &config_root));
            continue;
        }
        let Some(dir) = resolve_task_path(task_dir.unwrap_or(default_dir), &config_root) else {
            continue;
        };
        let local = has_local_bin_path(global_env.iter().chain(&task_env), &dir, &config_root);
        let mut collector = CommandCollector {
            dir: &dir,
            credits: &mut credits,
        };
        for script in runs.into_iter().flat_map(run_scripts) {
            if !has_template(script) {
                collector.collect_script(script, local, 0);
            }
        }
    }

    credits
}

/// The commands of `[hooks]` and `[[watch_files]]` that run in the project
/// root. An entry with `task` runs that task and no command.
fn root_commands(config: &toml::Table) -> Vec<&str> {
    let mut commands = Vec::new();
    for name in ROOT_HOOKS {
        let hook = config.get("hooks").and_then(|hooks| hooks.get(*name));
        for item in hook.into_iter().flat_map(list_items) {
            commands.extend(hook_commands(name, item));
        }
    }
    let watch_files = config.get("watch_files").and_then(toml::Value::as_array);
    for item in watch_files.into_iter().flatten() {
        if item.get("task").is_none() {
            commands.extend(item.get("run").and_then(toml::Value::as_str));
        }
    }
    commands
}

/// The commands of one hook: a string, or a table with `run` and
/// `run_windows` strings, a `script`, or a `scripts` list.
fn hook_commands<'a>(name: &str, item: &'a toml::Value) -> Vec<&'a str> {
    let text = |key: &str| item.get(key).and_then(toml::Value::as_str);
    let mut commands: Vec<&str> = item
        .as_str()
        .into_iter()
        .chain(text("run"))
        .chain(text("run_windows"))
        .collect();
    // The script of an `enter` or `leave` hook with a `shell` runs in the
    // active shell.
    let in_active_shell = matches!(name, "enter" | "leave") && item.get("shell").is_some();
    if !in_active_shell {
        commands.extend(item.get("script").into_iter().flat_map(run_scripts));
        let scripts = item.get("scripts").filter(|scripts| scripts.is_array());
        commands.extend(scripts.into_iter().flat_map(run_scripts));
    }
    commands
}

/// The items of a list, or the value itself.
fn list_items(value: &toml::Value) -> &[toml::Value] {
    value
        .as_array()
        .map_or_else(|| std::slice::from_ref(value), Vec::as_slice)
}

/// A path of `task_config.excludes`. mise skips the path and all paths below
/// it.
enum Exclude {
    Path(PathBuf),
    /// A glob relative to the config root.
    Glob(globset::GlobMatcher),
}

impl Exclude {
    fn new(pattern: &str, root: &Path) -> Option<Self> {
        let path = resolve_task_path(pattern, root)?;
        if !scripts::is_glob(pattern) {
            return Some(Self::Path(path));
        }
        let relative = path.strip_prefix(root).ok()?;
        globset::GlobBuilder::new(&relative.to_string_lossy().replace('\\', "/"))
            .literal_separator(true)
            .build()
            .ok()
            .map(|glob| Self::Glob(glob.compile_matcher()))
    }

    fn contains(&self, path: &Path, root: &Path) -> bool {
        match self {
            Self::Path(exclude) => path.starts_with(exclude),
            Self::Glob(glob) => path.strip_prefix(root).is_ok_and(|relative| {
                relative
                    .ancestors()
                    .any(|part| !part.as_os_str().is_empty() && glob.is_match(part))
            }),
        }
    }
}

/// The task directories of the package in `root`, and the paths that task
/// discovery skips. The first config file with `task_config.includes` replaces
/// the default directories. `task_config.excludes` has its own first file.
fn task_directories(root: &Path) -> (Vec<PathBuf>, Vec<Exclude>) {
    let configs = configs_by_precedence(root);
    let first = |key: &str| -> Option<Vec<&str>> {
        configs.iter().find_map(|config| {
            let items = config.get("task_config")?.get(key)?.as_array()?;
            Some(items.iter().filter_map(toml::Value::as_str).collect())
        })
    };
    let dirs = first("includes")
        .unwrap_or_else(|| DEFAULT_TASK_DIRS.to_vec())
        .into_iter()
        .filter_map(|dir| local_task_path(dir, root))
        .collect();
    let excludes = first("excludes")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|pattern| Exclude::new(pattern, root))
        .collect();
    (dirs, excludes)
}

/// The config files of the package in `root`, the strongest first: each
/// `.local` file and then each shared file. A config for one `MISE_ENV` value
/// does not count, because the value is not known. `.config/mise/mise.toml` has
/// its own directory as the config root, so it does not count too.
fn configs_by_precedence(root: &Path) -> Vec<toml::Table> {
    const NAMES: &[&str] = &[
        ".mise{}.toml",
        "mise{}.toml",
        "mise/config{}.toml",
        "mise/conf.d",
        ".mise/config{}.toml",
        ".mise/conf.d",
        ".config/mise{}.toml",
        ".config/mise/config{}.toml",
        ".config/mise/conf.d",
    ];
    let mut paths = Vec::new();
    for suffix in [".local", ""] {
        for name in NAMES {
            if name.contains("{}") {
                paths.push(root.join(name.replace("{}", suffix)));
            } else if suffix.is_empty() {
                paths.extend(config_fragments(root, &root.join(name)));
            }
        }
    }
    paths
        .iter()
        .filter(|path| is_probed_file(path))
        .filter_map(|path| read_project_file(root, path))
        .filter_map(|source| fallow_config::toml_input::from_str(&source).ok())
        .collect()
}

/// The TOML files of a `conf.d` directory, the strongest first. mise ignores a
/// hidden file.
fn config_fragments(root: &Path, dir: &Path) -> Vec<PathBuf> {
    if !is_probed_dir(dir) {
        return Vec::new();
    }
    let mut fragments: Vec<PathBuf> = read_project_dir(root, dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
                && !path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        })
        .collect();
    fragments.sort_unstable_by(|left, right| right.cmp(left));
    fragments
}

/// The most entries that Fallow visits in the task directories of a package.
const MAX_TASK_ENTRIES: usize = 10_000;

/// The walk through the task directories of the package in `root`.
struct TaskWalk<'a> {
    root: &'a Path,
    excludes: &'a [Exclude],
    entries_left: usize,
    files: &'a mut Vec<PathBuf>,
}

impl TaskWalk<'_> {
    /// Add each script of a task directory. mise runs an executable file, and
    /// skips a hidden or an excluded entry.
    #[expect(
        clippy::filetype_is_file,
        reason = "only a regular file is a task here, and a link can leave the project"
    )]
    fn collect(&mut self, dir: &Path, depth: usize) {
        // A config can name a directory outside the project. The scope check
        // comes first, because the probe lists the parent directory.
        if depth > MAX_DEPTH
            || !is_inside_scope(self.root, dir)
            || !is_probed_dir(dir)
            || self.is_excluded(dir)
        {
            return;
        }
        let Some(entries) = read_project_dir(self.root, dir) else {
            return;
        };
        for entry in entries.flatten() {
            if self.entries_left == 0 {
                return;
            }
            self.entries_left -= 1;
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.')
                || name == "node_modules"
                || self.is_excluded(&path)
            {
                continue;
            }
            if kind.is_dir() {
                self.collect(&path, depth + 1);
            } else if kind.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        crate::discover::SOURCE_EXTENSIONS.contains(&extension)
                    })
                && is_executable_script(self.root, &path)
            {
                self.files.push(path);
            }
        }
    }

    fn is_excluded(&self, path: &Path) -> bool {
        self.excludes
            .iter()
            .any(|exclude| exclude.contains(path, self.root))
    }
}

/// Whether mise runs the script at `path`, a file inside `root`.
#[cfg(unix)]
fn is_executable_script(_root: &Path, path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    crate::discover::project_read::record_traced_file(path);
    path.metadata()
        .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

/// Whether mise runs the script at `path`, a file inside `root`. Windows has no
/// execute bit, so mise reads the shebang there.
#[cfg(not(unix))]
fn is_executable_script(root: &Path, path: &Path) -> bool {
    read_project_file(root, path)
        .is_some_and(|source| source.trim_start_matches('\u{feff}').starts_with("#!"))
}

/// Resolve a path that can also be a remote source, such as
/// `git::https://example.com/tasks.git`. A remote source gives `None`.
fn local_task_path(value: &str, config_root: &Path) -> Option<PathBuf> {
    if value.contains("::") || value.contains("://") || scripts::is_glob(value) {
        return None;
    }
    resolve_task_path(value, config_root)
}

/// The fields of a task after `extends`.
#[derive(Default)]
struct ResolvedTask<'a> {
    runs: Vec<&'a toml::Value>,
    file: Option<&'a str>,
    dir: Option<&'a str>,
    env: Vec<&'a toml::Table>,
}

/// Resolve `run`, `run_windows`, `file`, `dir`, and `env` for a task table, following
/// any `extends` chain into `[task_templates]` with cycle protection.
///
/// Child values override ancestor values for `run`, `run_windows`, `file`, and `dir`.
/// `env` tables are ordered from oldest ancestor to child so later entries
/// override earlier ones.
fn resolve_task_inheritance<'a>(
    task: &'a toml::Table,
    templates: Option<&'a toml::Table>,
) -> ResolvedTask<'a> {
    let mut chain = vec![task];
    if let Some(templates) = templates {
        let mut visited: FxHashSet<&str> = FxHashSet::default();
        let mut current = task;
        while let Some(parent_name) = current.get("extends").and_then(toml::Value::as_str) {
            if !visited.insert(parent_name) {
                break;
            }
            let Some(parent) = templates.get(parent_name).and_then(toml::Value::as_table) else {
                break;
            };
            chain.push(parent);
            current = parent;
        }
    }

    let runs = ["run", "run_windows"]
        .iter()
        .filter_map(|key| chain.iter().find_map(|table| table.get(*key)))
        .collect();
    let text = |key: &str| {
        chain
            .iter()
            .find_map(|table| table.get(key).and_then(toml::Value::as_str))
    };
    let mut task_env = Vec::new();
    for table in chain.iter().rev() {
        task_env.extend(env_tables(table.get("env")));
    }

    ResolvedTask {
        runs,
        file: text("file"),
        dir: text("dir"),
        env: task_env,
    }
}

fn config_root_of(config_path: &Path) -> Option<PathBuf> {
    let file_name = config_path.file_name()?.to_str()?;
    Some(config_root(config_path.parent()?, file_name))
}

/// Return the directory that mise uses for `{{ config_root }}` and for
/// relative task paths.
///
/// A file in a `mise/` or `.mise/` directory, and a fragment in `conf.d/`,
/// belongs to the parent of that directory. A file in `.config/` belongs to
/// the parent of `.config/`.
fn config_root(config_dir: &Path, file_name: &str) -> PathBuf {
    let dir_name = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map_or_default(str::to_owned)
    };
    let parent = |path: &Path| {
        path.parent()
            .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
    };

    let is_fragment = dir_name(config_dir) == "conf.d";
    let grouped_dir = if is_fragment {
        parent(config_dir)
    } else {
        config_dir.to_path_buf()
    };
    let grouped_name = dir_name(&grouped_dir);
    let root = if (is_fragment || file_name.starts_with("config."))
        && (grouped_name == "mise" || grouped_name == ".mise")
    {
        parent(&grouped_dir)
    } else {
        config_dir.to_path_buf()
    };
    if dir_name(&root) == ".config" {
        parent(&root)
    } else {
        root
    }
}

fn has_template(value: &str) -> bool {
    value.contains("{{") || value.contains("{%")
}

/// Resolve a task path against the config root. A path with a template that
/// is not `config_root`, a home path, or a variable gives `None`.
fn resolve_task_path(value: &str, config_root: &Path) -> Option<PathBuf> {
    let expanded = expand_config_root(value, config_root);
    if has_template(&expanded) || expanded.starts_with('~') || expanded.contains('$') {
        return None;
    }
    Some(lexical_normalize(&config_root.join(expanded)))
}

/// Replace each `{{ config_root }}` placeholder with the config root.
fn expand_config_root(value: &str, config_root: &Path) -> String {
    let mut expanded = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        expanded.push_str(&rest[..start]);
        if after[..end].trim() == "config_root" {
            expanded.push_str(&config_root.to_string_lossy());
        } else {
            expanded.push_str(&rest[start..start + 2 + end + 2]);
        }
        rest = &after[end + 2..];
    }
    expanded.push_str(rest);
    expanded
}

/// Return the env tables of an `env` value: one table or an array of tables.
fn env_tables(value: Option<&toml::Value>) -> Vec<&toml::Table> {
    match value {
        Some(toml::Value::Table(table)) => vec![table],
        Some(toml::Value::Array(items)) => items.iter().filter_map(toml::Value::as_table).collect(),
        _ => Vec::new(),
    }
}

/// Return true when the env tables put `node_modules/.bin` of the task
/// directory on `PATH`. A later `PATH` value resets an earlier entry.
fn has_local_bin_path<'a>(
    envs: impl Iterator<Item = &'a &'a toml::Table>,
    dir: &Path,
    config_root: &Path,
) -> bool {
    let local_bin = lexical_normalize(&dir.join(LOCAL_BIN_DIR));
    let mut local = false;
    for env in envs {
        if env.contains_key("PATH") {
            local = false;
        }
        let paths = env.get("_").and_then(|value| value.get("path"));
        let entries: Vec<&str> = match paths {
            Some(toml::Value::String(path)) => vec![path.as_str()],
            Some(toml::Value::Array(items)) => {
                items.iter().filter_map(toml::Value::as_str).collect()
            }
            _ => Vec::new(),
        };
        if entries
            .iter()
            .any(|path| resolve_task_path(path, config_root).as_deref() == Some(&local_bin))
        {
            local = true;
        }
    }
    local
}

/// Return the command strings of a `run` value. A task reference such as
/// `{ task = "lint" }` runs no command, so it gives nothing.
fn run_scripts(value: &toml::Value) -> Vec<&str> {
    match value {
        toml::Value::String(script) => vec![script.as_str()],
        toml::Value::Array(items) => items.iter().filter_map(toml::Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// One shell word, with its raw text and its value without quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    raw: String,
    value: String,
    quoted: bool,
}

struct CommandCollector<'a> {
    dir: &'a Path,
    credits: &'a mut TaskCredits,
}

impl CommandCollector<'_> {
    fn collect_script(&mut self, script: &str, local: bool, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for body in scripts::command_substitutions(script) {
            self.collect_script(body, local, depth + 1);
        }
        for segment in split_segments(script) {
            self.collect_segment(&split_words(segment), local, depth);
        }
    }

    fn collect_segment(&mut self, words: &[Word], local: bool, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let mut index = 0;
        let mut path_override = false;
        while let Some(word) = words.get(index) {
            if is_noise(word) {
                index += 1;
            } else if is_redirect(word) {
                index += if is_bare_redirect(word) { 2 } else { 1 };
            } else if let Some(name) = assignment_name(word) {
                path_override |= name == "PATH";
                index += 1;
            } else {
                break;
            }
        }
        let Some(command) = words.get(index) else {
            return;
        };
        let local = local && !path_override;
        let command_name = command.value.as_str();
        let binary = command_name.rsplit('/').next().unwrap_or(command_name);

        if PACKAGE_MANAGERS.contains(&binary) && !command_name.contains('/') {
            self.analyze(&words[index..]);
        } else if command_name.contains("node_modules/.bin/") {
            let mut rest = words[index..].to_vec();
            rest[0] = Word {
                raw: binary.to_string(),
                value: binary.to_string(),
                quoted: false,
            };
            self.analyze(&rest);
        } else if command_name.starts_with("./") || command_name.starts_with("../") {
            self.push_file(command_name);
        } else if WRAPPERS.contains(&binary) {
            if local {
                self.analyze(&words[index..=index]);
            }
            self.collect_wrapped(binary, &words[index + 1..], local, depth);
        } else if binary == "find" {
            if let Some(child) = find_exec_command(&words[index + 1..]) {
                self.collect_segment(child, local, depth + 1);
            }
        } else if binary == "node" || local {
            self.analyze(&words[index..]);
        }
    }

    /// Collect the command that a wrapper runs from its arguments.
    fn collect_wrapped(&mut self, wrapper: &str, args: &[Word], local: bool, depth: usize) {
        if wrapper == "concurrently" {
            for arg in args.iter().filter(|arg| !arg.value.starts_with('-')) {
                self.collect_script(&arg.value, local, depth + 1);
            }
            return;
        }
        let child = if END_OF_OPTIONS_WRAPPERS.contains(&wrapper) {
            args.iter()
                .position(|arg| arg.raw == "--")
                .map(|separator| separator + 1)
        } else {
            args.iter()
                .position(|arg| !arg.quoted && !arg.value.starts_with('-'))
        };
        if let Some(child) = child {
            self.collect_segment(&args[child..], local, depth + 1);
        }
    }

    /// Run one command through the shared script parser and keep its
    /// packages and local file arguments.
    fn analyze(&mut self, words: &[Word]) {
        // The caller reads substitutions on their own, and a word with a
        // substitution has no static value.
        let command = words
            .iter()
            .filter(|word| !word.raw.contains("$(") && !word.raw.contains('`'))
            .map(|word| word.raw.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let analysis = scripts::analyze_command(&command, self.dir, &FxHashMap::default());
        self.credits.packages.extend(analysis.used_packages);
        for file in analysis.config_files.iter().chain(&analysis.entry_files) {
            self.push_file(file);
        }
    }

    /// Credit a file that a task runs, relative to the task directory. A
    /// glob becomes an entry pattern. A file in the build output of a
    /// `tsconfig` `outDir` maps back to its source file, so
    /// `node ./dist/bin/sync.js` credits `src/bin/sync.ts`.
    fn push_file(&mut self, file: &str) {
        let path = lexical_normalize(&self.dir.join(file));
        if scripts::is_glob(file) {
            self.credits.patterns.push(path);
            return;
        }
        if let Some(source) = crate::discover::output_entry_source_file(self.dir, file) {
            self.credits.files.push(source);
            return;
        }
        self.credits.files.push(path);
    }
}

/// Return the command of a `find -exec` action, up to its terminator.
fn find_exec_command(args: &[Word]) -> Option<&[Word]> {
    let start = args
        .iter()
        .position(|arg| matches!(arg.value.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))?
        + 1;
    let rest = args.get(start..)?;
    let end = rest
        .iter()
        .position(|arg| matches!(arg.value.as_str(), ";" | "+"))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

fn is_noise(word: &Word) -> bool {
    !word.quoted && matches!(word.raw.as_str(), "!" | "{" | "}" | "(" | ")")
}

fn is_redirect(word: &Word) -> bool {
    if word.quoted {
        return false;
    }
    let rest = word.raw.trim_start_matches(|ch: char| ch.is_ascii_digit());
    rest.starts_with('>') || rest.starts_with('<') || rest.starts_with("&>")
}

/// Return true for a redirect operator whose target is the next word.
fn is_bare_redirect(word: &Word) -> bool {
    let rest = word.raw.trim_start_matches(|ch: char| ch.is_ascii_digit());
    matches!(rest, ">" | ">>" | "<" | "&>" | "&>>" | ">|")
}

/// Return the variable name of an environment assignment such as `KEY=value`.
fn assignment_name(word: &Word) -> Option<&str> {
    if word.quoted {
        return None;
    }
    let (name, _) = word.raw.split_once('=')?;
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut chars = name.chars();
    let first = chars.next()?;
    let valid = (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    valid.then_some(name)
}

/// The quote and substitution state of a shell scanner.
#[derive(Default)]
struct ScanState {
    single: bool,
    double: bool,
    depth: usize,
}

impl ScanState {
    fn is_plain(&self) -> bool {
        !self.single && !self.double && self.depth == 0
    }

    /// Update the state for the byte at `index` and return the number of
    /// bytes that the scanner consumes.
    fn advance(&mut self, bytes: &[u8], index: usize) -> usize {
        let byte = bytes[index];
        if self.single {
            self.single = byte != b'\'';
            return 1;
        }
        match byte {
            b'\\' => return 2,
            b'\'' if !self.double => self.single = true,
            b'"' => self.double = !self.double,
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                self.depth += 1;
                return 2;
            }
            b'(' if self.depth > 0 => self.depth += 1,
            b')' if self.depth > 0 => self.depth -= 1,
            _ => {}
        }
        1
    }
}

/// Split a script on the unquoted shell operators `&&`, `||`, `;`, `|`, `&`,
/// and on line breaks.
fn split_segments(script: &str) -> Vec<&str> {
    let bytes = script.as_bytes();
    let mut segments = Vec::new();
    let mut state = ScanState::default();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if state.is_plain() {
            let operator_len = match bytes[index] {
                b'&' | b'|' if bytes.get(index + 1) == Some(&bytes[index]) => 2,
                b'&' if bytes.get(index + 1) == Some(&b'>') => 0,
                b'&' if index > 0 && matches!(bytes[index - 1], b'>' | b'<') => 0,
                b'|' if index > 0 && bytes[index - 1] == b'>' => 0,
                b';' | b'|' | b'&' | b'\n' => 1,
                _ => 0,
            };
            if operator_len > 0 {
                segments.push(&script[start..index]);
                index += operator_len;
                start = index;
                continue;
            }
        }
        index += state.advance(bytes, index);
    }
    segments.push(&script[start.min(script.len())..]);
    segments.retain(|segment| !segment.trim().is_empty());
    segments
}

/// Split one command segment into words. Quotes and `$(...)` keep their
/// spaces inside one word.
fn split_words(segment: &str) -> Vec<Word> {
    let bytes = segment.as_bytes();
    let mut words = Vec::new();
    let mut state = ScanState::default();
    let mut start: Option<usize> = None;
    let mut index = 0;
    while index < bytes.len() {
        if state.is_plain() && bytes[index].is_ascii_whitespace() {
            if let Some(word_start) = start.take() {
                words.push(make_word(&segment[word_start..index]));
            }
            index += 1;
            continue;
        }
        start.get_or_insert(index);
        index += state.advance(bytes, index);
    }
    if let Some(word_start) = start {
        words.push(make_word(&segment[word_start.min(segment.len())..]));
    }
    words
}

fn make_word(raw: &str) -> Word {
    let quoted = raw.starts_with('"') || raw.starts_with('\'');
    let mut value = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(open), _) if ch == open => quote = None,
            (None | Some('"'), '\\') => {
                if let Some(next) = chars.next() {
                    value.push(next);
                }
            }
            _ => value.push(ch),
        }
    }
    Word {
        raw: raw.to_string(),
        value,
        quoted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a platform-absolute path from a logical `/`-rooted string.
    fn abs(logical: &str) -> PathBuf {
        #[cfg(windows)]
        {
            PathBuf::from(format!("C:{}", logical.replace('/', "\\")))
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(logical)
        }
    }

    fn resolve(config_path: &str, source: &str) -> (Vec<String>, Vec<PathBuf>) {
        let result = MisePlugin.resolve_fixture(&abs(config_path), source, &abs("/project"));
        let mut packages = result.referenced_dependencies;
        packages.sort();
        (packages, result.setup_files)
    }

    #[test]
    fn credits_package_manager_runners_and_node_entries() {
        let source = r#"
[tasks]
lint = "time -p npx --no-install eslint ."
check = ["node scripts/check.ts"]

[tasks.test]
run = "! npm exec -- vitest run"

[tasks.build]
run = [
  { task = "lint" },
  { tasks = ["test", "format"] },
  "{ yarn exec assets build; } >build.log",
]
run_windows = "pnpm exec windows-checker"
"#;
        let (packages, files) = resolve("/project/mise.toml", source);
        assert_eq!(packages, ["assets", "eslint", "vitest", "windows-checker"]);
        assert_eq!(files, [abs("/project/scripts/check.ts")]);
    }

    #[test]
    fn skips_bare_commands_without_a_local_bin_path() {
        let source = r#"
[tasks.lint]
run = "eslint ."

[tasks.global]
run = [
  'concurrently "assets build" "terraform apply"',
  "mise exec npm:eslint -- eslint .",
  'echo "pnpm exec assets"',
  'find . -exec assets {} \;',
  "node --version",
]
"#;
        let (packages, files) = resolve("/project/mise.toml", source);
        assert!(packages.is_empty(), "unexpected credits: {packages:?}");
        assert!(files.is_empty());
    }

    #[test]
    fn credits_explicit_commands_inside_wrappers_and_substitutions() {
        let source = r#"
[tasks.local]
run = "cross-env GIT_SHA=$(git rev-parse HEAD) pnpm exec formatter . && assets build"

[tasks.substitution]
run = 'export RESULT="$(pnpm exec substitute)"'

[tasks.missing]
run = [
  "dotenvx run -- API_URL=https://example.test pnpm exec dotenv-cli-tool",
  'concurrently "c8 pnpm exec concurrent-tool $(git diff --name-only)" "terraform apply"',
  'find . -exec c8 pnpm exec -- find-tool {} \;',
]
"#;
        let (packages, _) = resolve("/project/mise.toml", source);
        assert_eq!(
            packages,
            [
                "concurrent-tool",
                "dotenv-cli-tool",
                "find-tool",
                "formatter",
                "substitute"
            ]
        );
    }

    #[test]
    fn skips_templates() {
        let source = r#"
[tasks.template]
run = "pnpm exec assets {{arg(name='target')}}"

[tasks.dynamic]
dir = "{{env.TASK_DIR}}"
run = "pnpm exec assets"
"#;
        let (packages, _) = resolve("/project/mise.toml", source);
        assert!(packages.is_empty(), "unexpected credits: {packages:?}");
    }

    #[test]
    fn credits_bare_commands_with_a_local_bin_path() {
        let source = r#"
[env]
_.path = ["{{ config_root }}/node_modules/.bin/"]

[tasks.lint]
run = "eslint ."

[tasks.build]
run = ['>build.log NODE_OPTIONS="--require ./preload.ts" cross-env c8 assets build']

[tasks.override]
env.PATH = "/usr/bin"
run = "overridden"

[tasks.inline]
run = 'cross-env PATH=/usr/bin inline-override'

[tasks.format]
run = "formatter ."
env.PATH = "/usr/bin"
env._.path = "node_modules/.bin"
"#;
        let (packages, _) = resolve("/project/.mise.toml", source);
        assert_eq!(
            packages,
            ["assets", "c8", "cross-env", "eslint", "formatter"]
        );
    }

    #[test]
    fn resolves_task_directories_and_paths() {
        let source = r#"
[task_config]
dir = "packages/web"

[tasks.check]
run = "node scripts/package-entry.ts"

[tasks.direct]
run = "./scripts/direct-entry.ts"

[tasks.lint]
run = "../../node_modules/.bin/eslint ."

[tasks.root]
dir = "."
run = "node scripts/root-entry.ts"
"#;
        let (packages, files) = resolve("/project/.mise.toml", source);
        assert_eq!(packages, ["eslint"]);
        assert_eq!(
            files,
            [
                abs("/project/packages/web/scripts/package-entry.ts"),
                abs("/project/packages/web/scripts/direct-entry.ts"),
                abs("/project/scripts/root-entry.ts"),
            ]
        );
    }

    #[test]
    fn config_root_follows_mise_directory_conventions() {
        let cases = [
            ("/project", "mise.toml", "/project"),
            ("/project/.config", "mise.toml", "/project"),
            ("/project/.config/mise", "config.toml", "/project"),
            ("/project/.config/mise/conf.d", "tasks.toml", "/project"),
            ("/project/.mise/conf.d", "release.toml", "/project"),
            ("/project/mise", "config.ci.toml", "/project"),
            (
                "/project/.config/mise",
                "mise.toml",
                "/project/.config/mise",
            ),
        ];
        for (dir, file, expected) in cases {
            assert_eq!(config_root(&abs(dir), file), abs(expected), "{dir}/{file}");
        }
    }

    #[test]
    fn conf_d_fragment_resolves_config_root_template() {
        let source = r#"
[task_config]
dir = "{{ config_root }}/scripts"

[tasks.release]
run = "node release.ts"
"#;
        let (_, files) = resolve("/project/.mise/conf.d/release.toml", source);
        assert_eq!(files, [abs("/project/scripts/release.ts")]);
    }

    #[test]
    fn splits_segments_outside_quotes_and_substitutions() {
        assert_eq!(
            split_segments(r#"a "b && c" && d $(e; f) | g 2>&1; h"#),
            [r#"a "b && c" "#, " d $(e; f) ", " g 2>&1", " h"]
        );
    }

    #[test]
    fn splits_words_with_quotes() {
        let words = split_words(r#"echo "pnpm exec x" 'y z' A=$(b c)"#);
        let values: Vec<&str> = words.iter().map(|word| word.value.as_str()).collect();
        assert_eq!(values, ["echo", "pnpm exec x", "y z", "A=$(b c)"]);
        assert!(words[1].quoted && words[2].quoted && !words[3].quoted);
    }

    #[test]
    fn activates_from_root_config_file() {
        let _scope = crate::discover::project_read::ListingScope::open();
        let tmp = tempfile::tempdir().expect("temp dir");
        assert!(!MisePlugin.is_enabled_with_deps(&[], tmp.path()));

        let config_dir = tempfile::tempdir().expect("config dir");
        std::fs::write(config_dir.path().join(".mise.toml"), "").expect("write config");
        assert!(MisePlugin.is_enabled_with_deps(&[], config_dir.path()));
    }

    #[test]
    fn activates_from_config_in_a_config_directory() {
        let tmp = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(tmp.path().join(".config/mise")).expect("create dir");
        std::fs::write(tmp.path().join(".config/mise/config.toml"), "").expect("write config");
        assert!(MisePlugin.is_enabled_with_deps(&[], tmp.path()));
    }

    #[test]
    fn credits_commands_inherited_from_extended_task_templates() {
        let source = r#"
[task_templates.base]
dir = "packages/web"
env._.path = "packages/web/node_modules/.bin"
run = "esbuild src/index.ts --bundle --outfile=dist/index.js"

[task_templates.bundle]
extends = "base"

[task_templates.unused_template]
run = "pnpm exec unused-tool"

[tasks.build]
extends = "bundle"
"#;
        let (packages, files) = resolve("/project/mise.toml", source);
        assert_eq!(packages, ["esbuild"]);
        assert_eq!(files, [abs("/project/packages/web/src/index.ts")]);
    }

    #[test]
    fn child_task_run_overrides_extended_template_run() {
        let source = r#"
[task_templates.base]
run = "pnpm exec esbuild src/from-template.ts"

[tasks.build]
extends = "base"
run = "pnpm exec tsc --noEmit"
"#;
        let (packages, files) = resolve("/project/mise.toml", source);
        assert_eq!(packages, ["typescript"]);
        assert!(files.is_empty());
    }

    #[test]
    fn task_template_extends_cycle_and_missing_parent_do_not_loop() {
        let source = r#"
[task_templates.a]
extends = "b"

[task_templates.b]
extends = "a"

[tasks.cyclic]
extends = "a"

[tasks.missing]
extends = "does_not_exist"
run = "pnpm exec vitest"
"#;
        let (packages, _) = resolve("/project/mise.toml", source);
        assert_eq!(packages, ["vitest"]);
    }

    #[test]
    fn reads_hooks_watch_files_and_file_tasks() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        for (file, source) in [
            ("mise-tasks/deploy.js", "#!/usr/bin/env node\n"),
            ("mise-tasks/db/seed.ts", "#!/usr/bin/env tsx\n"),
            ("mise-tasks/helper.js", "export {};\n"),
            ("mise-tasks/old/dead.js", "#!/usr/bin/env node\n"),
            ("mise-tasks/.hidden.js", "#!/usr/bin/env node\n"),
            ("ci/check.js", "#!/usr/bin/env node\n"),
            ("tools/build.js", ""),
            ("tools/other.js", ""),
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(&path, source).expect("write file");
            #[cfg(unix)]
            if source.starts_with("#!") {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&path, mode).expect("set the execute bit");
            }
        }
        let relative = |files: Vec<PathBuf>| {
            let mut files: Vec<String> = files
                .iter()
                .map(|path| {
                    let relative = path.strip_prefix(root).expect("in the project");
                    relative.to_string_lossy().replace('\\', "/")
                })
                .collect();
            files.sort();
            files
        };
        let files = |source: &str| {
            let result = MisePlugin.resolve_fixture(&root.join("mise.toml"), source, root);
            relative(result.setup_files)
        };
        let task_files = || {
            let package = fallow_config::PackageJson::default();
            relative(MisePlugin.resolve_package_json(&package, root).setup_files)
        };
        assert_eq!(
            files(
                r#"
                [hooks]
                enter = "node tools/enter.js"
                cd = "node tools/cd.js"
                postinstall = [{ run = "node tools/post.js" }, { task = "build" }]
                leave = { script = "node tools/active.js", shell = "bash" }
                preinstall = { script = "node tools/pre.js", shell = "bash" }
                [[watch_files]]
                patterns = ["src/**"]
                run = "node tools/watch.js"
                run_windows = "node tools/dead.js"
                script = "node tools/dead.js"
                [[watch_files]]
                patterns = ["lib/**"]
                task = "build"
                run = "node tools/dead.js"
                [tasks.absent]
                file = "tools/other.sh"
                [tasks.build]
                file = "tools/build.js"
                run = "node tools/dead.js"
                dir = "packages/a"
                [tasks.remote]
                file = "git::https://example.com/tasks.git//build.js"
                "#
            ),
            [
                "tools/build.js",
                "tools/enter.js",
                "tools/post.js",
                "tools/pre.js",
                "tools/watch.js",
            ]
        );
        // The default directories count without a config file.
        assert!(MisePlugin.is_enabled_with_deps(&[], root));
        assert_eq!(
            task_files(),
            [
                "mise-tasks/db/seed.ts",
                "mise-tasks/deploy.js",
                "mise-tasks/old/dead.js"
            ]
        );
        let write = |file: &str, source: &str| {
            std::fs::write(root.join(file), source).expect("write config");
        };
        write(
            "mise.toml",
            "[task_config]\nexcludes = [\"mise-tasks/old\"]\n",
        );
        assert_eq!(
            task_files(),
            ["mise-tasks/db/seed.ts", "mise-tasks/deploy.js"]
        );
        // A stronger config without the key keeps the value of `mise.toml`.
        write("mise.local.toml", "[tasks]\n");
        write("mise.toml", "[task_config]\nincludes = [\"ci\"]\n");
        assert_eq!(task_files(), ["ci/check.js"]);
        // An exclude also removes a deeper task directory. A glob matches one
        // directory level.
        for exclude in ["mise-tasks/old", "mise-tasks/o*", "*-tasks"] {
            let source = format!(
                "[task_config]\nincludes = [\"mise-tasks/old\"]\nexcludes = [\"{exclude}\"]\n"
            );
            write("mise.toml", &source);
            assert!(task_files().is_empty(), "{exclude}");
        }
        write("mise.local.toml", "[task_config]\nincludes = []\n");
        assert!(task_files().is_empty());
        std::fs::remove_file(root.join("mise.local.toml")).expect("remove config");
        std::fs::remove_file(root.join("mise.toml")).expect("remove config");
        // mise ignores a hidden fragment. `.config/mise/mise.toml` configures
        // its own directory, not the project root.
        for file in [".mise/conf.d/.off.toml", ".config/mise/mise.toml"] {
            let dir = root.join(file);
            std::fs::create_dir_all(dir.parent().expect("parent")).expect("create dir");
            write(file, "[task_config]\nincludes = [\"ci\"]\n");
        }
        assert!(!task_files().contains(&"ci/check.js".to_owned()));
    }

    #[cfg(unix)]
    #[test]
    fn a_task_directory_outside_the_project_gives_no_file() {
        use std::os::unix::fs::PermissionsExt;
        let parent = tempfile::tempdir().expect("temp dir");
        let root = parent.path().join("[app]");
        let task = parent.path().join("shared/task.js");
        std::fs::create_dir_all(root.join("tasks/old")).expect("create dir");
        std::fs::create_dir_all(parent.path().join("shared")).expect("create dir");
        for path in [&task, &root.join("tasks/old/dead.js")] {
            std::fs::write(path, "#!/usr/bin/env node\n").expect("write file");
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .expect("set the execute bit");
        }
        std::fs::write(
            root.join("mise.toml"),
            "[task_config]\nincludes = [\"../shared\", \"tasks\"]\nexcludes = [\"tasks/old\"]\n",
        )
        .expect("write config");
        let package = fallow_config::PackageJson::default();
        let result = MisePlugin.resolve_package_json(&package, &root);
        assert!(result.setup_files.is_empty(), "{:?}", result.setup_files);
    }
}
