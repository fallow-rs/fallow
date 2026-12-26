//! The config that each command of the project reads. A command can start in
//! the directory of another config or name its config with an option.

use super::config::{DuplicationFiles, V3TestPatterns};
use super::files::Plan;
use super::gates::{Command, GateSettings, duplication_gates};
use super::health_gates::{HealthGateOptions, SecurityScope};
use super::invocations::gate_runs::{CONFIG, FallowRun, ROOT};
use super::support::{self, ConfigFormat};
use super::{config_format, config_names, config_paths};
use fallow_io::path_guard::{lexically_normalized, outside_link};
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_inside};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The config that a command reads.
#[derive(PartialEq, Eq)]
enum Source {
    /// The config of this migration.
    Own,
    Other {
        config: PathBuf,
        scan_root: PathBuf,
    },
    /// A variable has the path.
    Unknown,
}

/// The commands that read one config, with the settings of that config.
struct Group<'a> {
    source: Source,
    settings: std::borrow::Cow<'a, GateSettings>,
    files: DuplicationFiles,
    commands: Vec<Command>,
}

/// Add the steps for the gates of the project files to the plan.
pub(super) fn add_steps(
    plan: &mut Plan,
    gates: &GateSettings,
    files: DuplicationFiles,
) -> Result<(), String> {
    let commands = std::mem::take(&mut plan.commands);
    for group in by_config(&plan.root, gates, files, plan.v3_test_patterns, commands)? {
        for step in group
            .settings
            .steps(&group.commands, group.files, &plan.notes)
        {
            plan.require(step);
        }
    }
    Ok(())
}

/// Put the commands in one group for each config.
fn by_config<'a>(
    root: &Path,
    own: &'a GateSettings,
    files: DuplicationFiles,
    live: V3TestPatterns,
    commands: Vec<Command>,
) -> Result<Vec<Group<'a>>, String> {
    let own_path = own
        .config
        .as_ref()
        .map(|path| lexically_normalized(&root.join(path)));
    let mut groups = vec![Group {
        source: Source::Own,
        settings: std::borrow::Cow::Borrowed(own),
        files,
        commands: Vec::new(),
    }];
    for mut command in commands {
        for run in std::mem::take(&mut command.runs) {
            let source = source_of(root, own_path.as_deref(), &run);
            let index = groups.iter().position(|group| group.source == source);
            let index = match index {
                Some(index) => index,
                None => {
                    let (settings, files) = load(root, &source, live)?;
                    groups.push(Group {
                        source,
                        settings: std::borrow::Cow::Owned(settings),
                        files,
                        commands: Vec::new(),
                    });
                    groups.len() - 1
                }
            };
            let commands = &mut groups[index].commands;
            match commands
                .last_mut()
                .filter(|last| last.file == command.file && last.line == command.line)
            {
                Some(last) if last.origin == command.origin && last.unit == command.unit => {
                    last.runs.push(run);
                }
                _ => commands.push(Command {
                    runs: vec![run],
                    ..command.clone()
                }),
            }
        }
    }
    Ok(groups)
}

/// The options for the edits of the project files. The edit of a line does not
/// know its config, so it adds no option when another config selects the
/// matches of `fallow security`. The step for that line knows the config.
pub(super) fn edit_options(
    root: &Path,
    gates: &GateSettings,
    mut options: HealthGateOptions,
    files: &[PathBuf],
) -> HealthGateOptions {
    if another_selects_security(root, gates.config.as_deref(), files) {
        options.security = SecurityScope::Selected;
    }
    options
}

/// Whether a config other than `own` selects the matches of `fallow security`.
fn another_selects_security(root: &Path, own: Option<&str>, files: &[PathBuf]) -> bool {
    let own = own.map(|own| lexically_normalized(&root.join(own)));
    files
        .iter()
        .filter(|path| {
            let extension = path.extension().and_then(|extension| extension.to_str());
            matches!(extension, Some("json" | "jsonc" | "toml")) || path.ends_with(".fallowrc")
        })
        .filter(|path| Some(path.as_path()) != own.as_deref())
        .filter_map(|path| read_to_string_inside(root, path, MAX_CONFIG_BYTES).ok())
        .any(|text| {
            let key = |line: &str| {
                let line = line.trim_start().trim_start_matches("security.");
                line.split_once("candidates").is_some_and(|(before, rest)| {
                    (before.is_empty() || before.contains('{'))
                        && rest.trim_start().starts_with('=')
                })
            };
            text.contains("security") && (text.contains("\"candidates\"") || text.lines().any(key))
        })
}

/// A larger file is data and not a config.
const MAX_CONFIG_BYTES: u64 = 256 * 1024;

fn source_of(root: &Path, own: Option<&Path>, run: &FallowRun) -> Source {
    let is_known = |text: &str| !text.contains(['$', '`']);
    let Some(dir) = run.dir() else {
        return Source::Unknown;
    };
    let cwd = root.join(dir);
    let base = run
        .value(ROOT)
        .filter(|base| is_known(base))
        .map_or_else(|| cwd.clone(), |base| cwd.join(base));
    let base = lexically_normalized(&base);
    let scan_root = if base.starts_with(root) && outside_link(root, &base).is_none() {
        base.clone()
    } else {
        root.to_path_buf()
    };
    let path = if let Some(config) = run.value(CONFIG) {
        if !is_known(config) {
            return Source::Unknown;
        }
        Some(cwd.join(config))
    } else {
        // The run of this directory reads the config of this migration.
        (base != root && base.starts_with(root))
            .then(|| support::find_config_file(&base))
            .flatten()
    };
    let Some(path) = path.map(|path| lexically_normalized(&path)) else {
        return Source::Own;
    };
    if Some(&*path) == own || !path.starts_with(root) || outside_link(root, &path).is_some() {
        return Source::Own;
    }
    Source::Other {
        config: path,
        scan_root,
    }
}

/// The settings of a config that this run does not change.
fn load(
    root: &Path,
    source: &Source,
    live: V3TestPatterns,
) -> Result<(GateSettings, DuplicationFiles), String> {
    let Source::Other {
        config: path,
        scan_root,
    } = source
    else {
        let mut settings = GateSettings::new(&Value::Null, None, ConfigFormat::Json)?;
        settings.place = Some("the config that the command reads".to_owned());
        return Ok((settings, DuplicationFiles::from_config(&Value::Null, live)));
    };
    let shown = super::shown_path(root, path);
    let mut config = read_to_string_inside(root, path, DEFAULT_MAX_READ_BYTES)
        .ok()
        .and_then(|text| config_paths::merged(root, path, &text).ok())
        .unwrap_or_default();
    // The run in the directory of that config reports a conflict of its names.
    let _ = config_names::to_v4(&mut config);
    let mut settings = GateSettings::new(&config, Some(shown), config_format(path))?;
    settings.unpinned = !duplication_gates(&config).is_empty();
    let live_for_source = if scan_root == root {
        live
    } else {
        V3TestPatterns::matching_in(scan_root)
    };
    Ok((
        settings,
        DuplicationFiles::from_config(&config, live_for_source),
    ))
}
