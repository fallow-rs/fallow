//! The config that each command of the project reads. A command can start in
//! the directory of another config or name its config with an option.

use super::config::DuplicationFiles;
use super::gates::{Command, GateSettings, duplication_gates};
use super::invocations::gate_runs::FallowRun;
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
    Other(PathBuf),
    /// A variable has the path.
    Unknown,
}

/// The commands that read one config, with the settings of that config.
pub(super) struct Group<'a> {
    source: Source,
    pub settings: std::borrow::Cow<'a, GateSettings>,
    pub files: DuplicationFiles,
    pub commands: Vec<Command>,
}

/// Put the commands in one group for each config.
pub(super) fn by_config<'a>(
    root: &Path,
    own: &'a GateSettings,
    files: DuplicationFiles,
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
                    let (settings, files) = load(root, &source)?;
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
                Some(last) if last.origin == command.origin => last.runs.push(run),
                _ => commands.push(Command {
                    runs: vec![run],
                    ..command.clone()
                }),
            }
        }
    }
    Ok(groups)
}

fn source_of(root: &Path, own: Option<&Path>, run: &FallowRun) -> Source {
    let is_known = |text: &str| !text.contains(['$', '`']);
    let cwd = root.join(run.dir());
    let path = if let Some(config) = run.value(&["--config", "-c"]) {
        if !is_known(config) {
            return Source::Unknown;
        }
        Some(cwd.join(config))
    } else {
        let base = run
            .value(&["--root", "-r"])
            .filter(|base| is_known(base))
            .map_or_else(|| cwd.clone(), |base| cwd.join(base));
        let base = lexically_normalized(&base);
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
    Source::Other(path)
}

/// The settings of a config that this run does not change.
fn load(root: &Path, source: &Source) -> Result<(GateSettings, DuplicationFiles), String> {
    let Source::Other(path) = source else {
        let mut settings = GateSettings::new(&Value::Null, None, ConfigFormat::Json)?;
        settings.place = Some("the config that the command reads".to_owned());
        return Ok((settings, DuplicationFiles::from_config(&Value::Null)));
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
    Ok((settings, DuplicationFiles::from_config(&config)))
}
