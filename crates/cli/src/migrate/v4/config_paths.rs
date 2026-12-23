//! Report root-sensitive invocations without changing shared path settings.

use rustc_hash::FxHashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::files::Edit;
use super::invocation_files::{Kind, Note, line_of, script_values};
use super::support::{self, yaml::YamlNode};
use serde_json::Value;

pub(super) fn merged(dir: &Path, path: &Path, source: &str) -> Result<Value, String> {
    let format = super::config_format(path);
    let mut value = super::parse(source, format)?;
    if value.get("extends").is_some() {
        value = support::effective_migration_input(dir, path, |_, _, _| Ok(()))?.0;
    }
    Ok(value)
}

#[derive(Default)]
pub(super) struct PathSettings {
    keys: Vec<String>,
    plugins: Vec<String>,
    baselines: Vec<String>,
}

/// A copy of `value` with the v4 names of its members and paths.
fn with_v4_paths(value: &Value) -> Result<Value, String> {
    let mut paths = value.clone();
    super::config_names::to_v4(&mut paths)?;
    super::config::move_paths(&mut paths, &mut Vec::new())?;
    Ok(paths)
}

/// Whether `root` has the file of a baseline that the v3 config names.
pub(super) fn has_saved_baseline(root: &Path, value: &Value) -> Result<bool, String> {
    let mut paths = with_v4_paths(value)?;
    retain_saved(root, &mut paths);
    Ok(paths["baselines"]
        .as_object()
        .is_some_and(|baselines| !baselines.is_empty()))
}

pub(super) fn root_sensitive(value: &Value) -> Result<PathSettings, String> {
    let paths = with_v4_paths(value)?;
    let baselines = paths["baselines"]
        .as_object()
        .into_iter()
        .flat_map(|map| map.values())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let plugins = paths["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    Ok(PathSettings {
        keys: support::root_sensitive_paths(&paths),
        plugins,
        baselines,
    })
}

/// Leave unreadable or unsafe paths to the guarded reader. Only a file
/// known to be absent can be omitted from this root's migration.
fn saved(root: &Path, name: &str) -> Option<bool> {
    let path = fallow_io::path_guard::lexically_normalized(&root.join(name));
    if !path.starts_with(root) || fallow_io::path_guard::outside_link(root, &path).is_some() {
        return None;
    }
    path.try_exists().ok()
}

pub(super) fn retain_saved(root: &Path, settings: &mut Value) {
    if let Some(paths) = settings.get_mut("baselines").and_then(Value::as_object_mut) {
        paths.retain(|key, value| {
            !matches!(key.as_str(), "deadCode" | "health" | "duplication")
                || value.as_str().and_then(|name| saved(root, name)) != Some(false)
        });
    }
}

fn state_note(project: &Path, root: &Path, settings: &PathSettings) -> Option<String> {
    if project == root
        || !settings
            .baselines
            .iter()
            .map(String::as_str)
            .chain([super::REGRESSION_FILE])
            .any(|name| saved(root, name) == Some(true))
    {
        return None;
    }
    let path = root
        .strip_prefix(project)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    let arg = if path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
    {
        path
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    };
    Some(format!(
        "Run `fallow migrate v4 --root {arg}` to upgrade the baselines of that root."
    ))
}

fn note(project: &Path, root: &Path, file: &Path, settings: &PathSettings) -> Option<String> {
    let base = file.parent()?;
    let ignored = support::unlisted_package_plugins(root, base, &settings.plugins);
    let state = state_note(project, root, settings);
    if settings.keys.is_empty() && ignored.is_empty() {
        return state;
    }
    let root = root
        .strip_prefix(base)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    let file = file.file_name()?.to_string_lossy();
    let mut message =
        format!("For root `{root}`, v4 reads paths and path globs from the directory of `{file}`.");
    if !settings.keys.is_empty() {
        let fields = settings.keys.join("`, `");
        let _ = write!(
            message,
            " Check `{fields}`. The migration keeps the paths unchanged."
        );
    }
    if !ignored.is_empty() {
        let files = ignored.join("`, `");
        let _ = write!(
            message,
            " No run with this config loads `{files}`. List these files in `plugins` in the config to load them."
        );
    }
    if let Some(state) = state {
        message.push(' ');
        message.push_str(&state);
    }
    Some(message)
}

/// The path from a package to the directory of the shared config above it.
fn owner_dir(root: &Path, file: &Path) -> String {
    let dir = file.parent().unwrap_or(file);
    root.strip_prefix(dir)
        .unwrap_or(root)
        .components()
        .map(|_| "..")
        .collect::<Vec<_>>()
        .join("/")
}

/// The path from a package to the shared config above it.
pub(super) fn owner_path(root: &Path, file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    format!("{}/{name}", owner_dir(root, file))
}

pub(super) fn owner_note(root: &Path, file: &Path, settings: &PathSettings) -> String {
    let owner = owner_dir(root, file);
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut message = format!(
        "`{owner}/{name}` belongs to `{owner}`. This run does not change it. Run `fallow migrate v4` in that directory."
    );
    if let Some(detail) = note(root, root, file, settings) {
        message.push(' ');
        message.push_str(&detail);
    }
    message
}

/// Cache the list of affected keys once for each shared config, and record
/// explicit `--config` paths referenced in scanned project files.
#[derive(Default)]
pub(super) struct SharedConfigs {
    affected: FxHashMap<PathBuf, PathSettings>,
    referenced_configs: Vec<PathBuf>,
}

impl SharedConfigs {
    pub(super) fn remember(&mut self, path: PathBuf, settings: PathSettings) {
        self.affected.insert(path, settings);
    }

    pub(super) fn referenced_configs(&self) -> &[PathBuf] {
        &self.referenced_configs
    }

    fn record_config(&mut self, project: &Path, cwd: &Path, config: &str) {
        if config.is_empty()
            || config.contains(['$', '`'])
            || cwd.to_string_lossy().contains(['$', '`'])
        {
            return;
        }
        let path = fallow_io::path_guard::lexically_normalized(&cwd.join(config));
        if path.starts_with(project)
            && fallow_io::path_guard::outside_link(project, &path).is_none()
        {
            self.referenced_configs.push(path);
        }
    }

    fn affected(
        &mut self,
        project: &Path,
        cwd: &Path,
        root: &str,
        config: Option<&str>,
    ) -> Option<String> {
        if root.contains(['$', '`']) || cwd.to_string_lossy().contains(['$', '`']) {
            return None;
        }
        let root = fallow_io::path_guard::lexically_normalized(&cwd.join(root));
        if !root.starts_with(project)
            || fallow_io::path_guard::outside_link(project, &root).is_some()
        {
            return None;
        }
        let path = match config {
            Some(file) => fallow_io::path_guard::lexically_normalized(&cwd.join(file)),
            None => support::find_config_file(&root)?,
        };
        let base = path.parent()?;
        if base == root || !root.starts_with(base) {
            return None;
        }
        // Reuse the ancestor already read for the migration itself. A
        // command in a project file cannot authorize more reads outside it.
        if !base.starts_with(project) {
            return note(project, &root, &path, self.affected.get(&path)?);
        }
        let affected = self.affected.entry(path.clone()).or_insert_with(|| {
            Edit::read(project, &path)
                .ok()
                .and_then(|file| merged(project, &path, file.before()).ok())
                .and_then(|doc| root_sensitive(&doc).ok())
                .unwrap_or_default()
        });
        note(project, &root, &path, affected)
    }

    pub(super) fn source_notes(&mut self, project: &Path, path: &Path, source: &str) -> Vec<Note> {
        let mut notes = Vec::new();
        if path.file_name().is_some_and(|name| name == "package.json") {
            self.collect(project, path, Kind::PackageJson, source, &mut notes);
            return notes;
        }
        if let Some(commands) = super::invocation_files::task_runner_commands(path, source) {
            for (line_no, command) in commands {
                if command.contains("--root")
                    || command.contains("--config")
                    || command.contains(" -c ")
                {
                    for note in self.script_notes(project, project, &command) {
                        notes.push((line_no, note));
                    }
                }
            }
            return unique(notes).collect();
        }
        for (index, line) in source
            .lines()
            .enumerate()
            .filter(|(_, s)| s.contains("--root") || s.contains("--config") || s.contains(" -c "))
        {
            for note in self.script_notes(project, project, line) {
                notes.push((index + 1, note));
            }
        }
        unique(notes).collect()
    }

    fn script_notes(&mut self, project: &Path, cwd: &Path, script: &str) -> Vec<String> {
        let mut notes = Vec::new();
        for (root, config) in super::invocations::project_paths(script) {
            if let Some(file) = config.as_deref() {
                self.record_config(project, cwd, file);
            }
            if let Some(note) = self.affected(project, cwd, &root, config.as_deref()) {
                notes.push(note);
            }
        }
        notes
    }

    pub(super) fn collect(
        &mut self,
        project: &Path,
        path: &Path,
        kind: Kind,
        source: &str,
        notes: &mut Vec<Note>,
    ) {
        let mut found = Vec::new();
        self.collect_invocations(project, path, kind, source, &mut found);
        notes.extend(unique(found));
    }

    fn collect_invocations(
        &mut self,
        project: &Path,
        path: &Path,
        kind: Kind,
        source: &str,
        notes: &mut Vec<Note>,
    ) {
        if matches!(kind, Kind::PackageJson) {
            for (start, end) in script_values(source) {
                if let Ok(script) = serde_json::from_str::<String>(&source[start..end]) {
                    let cwd = path.parent().unwrap_or(project);
                    for note in self.script_notes(project, cwd, &script) {
                        notes.push((line_of(source, start), note));
                    }
                }
            }
            return;
        }
        let Ok(document) = support::yaml::parse_with_locations(source) else {
            return;
        };
        let root = document.root();
        if matches!(kind, Kind::Workflow) {
            self.workflow(project, source, root, notes);
            return;
        }
        for parent in
            std::iter::once(root).chain(root.as_mapping().into_iter().flat_map(|map| map.values()))
        {
            if let Some(vars) = parent.get("variables") {
                self.input(
                    project,
                    source,
                    vars,
                    ("FALLOW_ROOT", "FALLOW_CONFIG"),
                    notes,
                );
            }
        }
        let lines: Vec<_> = source.lines().map(str::to_owned).collect();
        let keys = &["script", "before_script", "after_script"];
        for span in super::yaml_commands::command_spans(&lines, keys, |_| true) {
            if let super::yaml_commands::Found::Command { line, start, end } = span {
                for note in self.script_notes(project, project, &lines[line][start..end]) {
                    notes.push((line + 1, note));
                }
            }
        }
    }

    fn input(
        &mut self,
        project: &Path,
        source: &str,
        node: YamlNode<'_>,
        keys: (&str, &str),
        notes: &mut Vec<Note>,
    ) {
        let config = node.get(keys.1).and_then(|n| n.as_str());
        if let Some(file) = config {
            self.record_config(project, project, file);
        }
        let Some(value) = node.get(keys.0) else {
            return;
        };
        if let Some(note) = value
            .as_str()
            .and_then(|v| self.affected(project, project, v, config))
        {
            notes.push((node_line(source, value), note));
        }
    }

    fn workflow(
        &mut self,
        project: &Path,
        source: &str,
        root: YamlNode<'_>,
        notes: &mut Vec<Note>,
    ) {
        let defaults = default_dir(root).unwrap_or(".");
        for job in root
            .get("jobs")
            .and_then(|jobs| jobs.as_mapping())
            .into_iter()
            .flat_map(|map| map.values())
        {
            let job_dir = default_dir(job).unwrap_or(defaults);
            for step in job
                .get("steps")
                .and_then(|steps| steps.as_sequence())
                .into_iter()
                .flatten()
            {
                if step
                    .get("uses")
                    .and_then(|u| u.as_str())
                    .is_some_and(|u| u.starts_with("fallow-rs/fallow@"))
                    && let Some(inputs) = step.get("with")
                {
                    self.input(project, source, inputs, ("root", "config"), notes);
                }
                if let Some(run) = step.get("run")
                    && let Some(script) = run.as_str()
                {
                    let dir = step
                        .get("working-directory")
                        .and_then(|n| n.as_str())
                        .unwrap_or(job_dir);
                    for note in self.script_notes(project, &project.join(dir), script) {
                        notes.push((node_line(source, run), note));
                    }
                }
            }
        }
    }
}

fn unique(notes: Vec<Note>) -> impl Iterator<Item = Note> {
    let mut seen = rustc_hash::FxHashSet::default();
    notes
        .into_iter()
        .filter(move |note| seen.insert(note.clone()))
}

fn node_line(source: &str, value: YamlNode<'_>) -> usize {
    value.byte_range().map_or(1, |r| line_of(source, r.start))
}

fn default_dir(node: YamlNode<'_>) -> Option<&str> {
    node.get("defaults")?
        .get("run")?
        .get("working-directory")?
        .as_str()
}
