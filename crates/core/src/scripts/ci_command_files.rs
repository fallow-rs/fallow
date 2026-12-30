//! Commands in project files other than CI workflows.
//!
//! - A development container (`devcontainer.json`) runs its lifecycle
//!   commands when the container is created or started.
//! - A `t3.json` project file lists scripts that the T3 Code app runs.
//! - The CI systems and task runners of `ci_command_formats.rs` list their
//!   commands in YAML.
//! - A `Makefile` and a `justfile` (`ci_makefile.rs`) run recipe commands.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::scripts::shell::quote_word;
use crate::scripts::shell_helpers::without_shell_comment;

/// The lifecycle keys of `devcontainer.json`. Each holds a command string,
/// an argument array, or an object whose values are one of those.
const DEVCONTAINER_COMMAND_KEYS: &[&str] = &[
    "initializeCommand",
    "onCreateCommand",
    "updateContentCommand",
    "postCreateCommand",
    "postStartCommand",
    "postAttachCommand",
];

const T3_PROJECT_FILE: &str = "t3.json";

/// A project file and the commands that it runs.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct CommandFile {
    /// The path of the file, relative to the project root.
    pub(super) file: String,
    pub(super) commands: Vec<LocatedCommand>,
    /// Whether each command runs in a shell of its own. A `cd` then moves only
    /// the commands after it in the same command text.
    pub(super) own_shell: bool,
}

/// A command and the directory in which it runs.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::scripts) struct LocatedCommand {
    /// The directory as the file writes it. `None` for the project root.
    pub(in crate::scripts) dir: Option<String>,
    pub(in crate::scripts) text: String,
}

/// The most commands that Fallow reads from one file.
const MAX_COMMANDS: usize = 10_000;

/// The most command text that Fallow reads from one file. An alias or a
/// variable can repeat a long text many times.
const MAX_COMMAND_BYTES: usize = 1024 * 1024;

/// The commands of one file, up to a fixed amount.
#[derive(Default)]
pub(super) struct CommandList {
    commands: Vec<LocatedCommand>,
    bytes: usize,
}

impl CommandList {
    /// Whether the list takes no more commands.
    pub(super) const fn is_full(&self) -> bool {
        self.commands.len() >= MAX_COMMANDS || self.bytes >= MAX_COMMAND_BYTES
    }

    /// Add a command. A text of one line gets no comment.
    pub(super) fn push(&mut self, dir: Option<&str>, mut text: String) {
        if self.is_full() {
            return;
        }
        if !text.trim_end().contains('\n') {
            text.truncate(without_shell_comment(&text).len());
        }
        self.bytes += text.len() + dir.map_or(0, str::len);
        self.commands.push(LocatedCommand {
            dir: dir.map(str::to_string),
            text,
        });
    }

    pub(super) fn into_commands(self) -> Vec<LocatedCommand> {
        self.commands
    }
}

/// The files of the project at `root` that run commands.
pub(super) fn read_command_files(root: &Path) -> Vec<CommandFile> {
    let mut files = Vec::new();
    for path in devcontainer_files(root) {
        let Some(config) = read_jsonc(root, &path) else {
            continue;
        };
        let mut commands = Vec::new();
        for key in DEVCONTAINER_COMMAND_KEYS {
            if let Some(value) = config.get(key) {
                push_lifecycle_commands(value, &mut commands);
            }
        }
        push_file_commands(root, &path, commands, &mut files);
    }
    let project_file = root.join(T3_PROJECT_FILE);
    if let Some(project) = read_jsonc(root, &project_file) {
        let mut commands = Vec::new();
        push_t3_script_commands(&project, &mut commands);
        push_file_commands(root, &project_file, commands, &mut files);
    }
    files.extend(super::command_formats::read_command_lists(root));
    files.extend(super::makefile::read_recipe_files(root));
    files
}

fn push_file_commands(
    root: &Path,
    path: &Path,
    commands: Vec<String>,
    files: &mut Vec<CommandFile>,
) {
    if commands.is_empty() {
        return;
    }
    let relative = path.strip_prefix(root).unwrap_or(path);
    files.push(CommandFile {
        file: relative.to_string_lossy().replace('\\', "/"),
        commands: commands
            .into_iter()
            .map(|text| LocatedCommand { dir: None, text })
            .collect(),
        own_shell: false,
    });
}

/// The locations that the development container specification defines:
/// `.devcontainer.json`, `.devcontainer/devcontainer.json`, and one
/// `devcontainer.json` in each folder directly below `.devcontainer/`.
fn devcontainer_files(root: &Path) -> Vec<PathBuf> {
    let dir = root.join(".devcontainer");
    let mut files = vec![
        root.join(".devcontainer.json"),
        dir.join("devcontainer.json"),
    ];
    if let Some(entries) = crate::discover::project_read::read_project_dir(root, &dir) {
        let mut nested: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path().join("devcontainer.json"))
            .filter(|path| crate::discover::project_read::is_project_file(root, path))
            .collect();
        nested.sort();
        files.extend(nested);
    }
    files
}

fn read_jsonc(root: &Path, path: &Path) -> Option<Value> {
    let content = crate::discover::project_read::read_project_file(root, path)?;
    fallow_config::jsonc::parse_to_value(content.trim_start_matches('\u{FEFF}')).ok()
}

fn push_lifecycle_commands(value: &Value, commands: &mut Vec<String>) {
    match value {
        Value::Object(named) => {
            for command in named.values() {
                commands.extend(lifecycle_command(command));
            }
        }
        _ => commands.extend(lifecycle_command(value)),
    }
}

/// A command string, or the words of an argument array (`["node", "x.mjs"]`).
/// The container runs an array without a shell, so each word is quoted when
/// the shell parser would split it or read an operator in it.
fn lifecycle_command(value: &Value) -> Option<String> {
    match value {
        Value::String(command) => Some(command.clone()),
        Value::Array(words) => {
            let words: Vec<String> = words
                .iter()
                .filter_map(Value::as_str)
                .map(quote_word)
                .collect();
            (!words.is_empty()).then(|| words.join(" "))
        }
        _ => None,
    }
}

fn push_t3_script_commands(project: &Value, commands: &mut Vec<String>) {
    let Some(scripts) = project.get("scripts").and_then(Value::as_array) else {
        return;
    };
    commands.extend(
        scripts
            .iter()
            .filter_map(|script| script.get("command").and_then(Value::as_str))
            .map(str::to_string),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lifecycle(value: &Value) -> Vec<String> {
        let mut commands = Vec::new();
        push_lifecycle_commands(value, &mut commands);
        commands
    }

    /// A development container file or a `t3.json` that links out of the
    /// project is not read.
    #[test]
    #[cfg(unix)]
    fn command_files_that_link_out_of_the_project_are_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(outside.join("nested")).expect("mkdir");
        let config = r#"{"postCreateCommand": "node outside.mjs", "scripts": [{"command": "node outside.mjs"}]}"#;
        std::fs::write(outside.join("devcontainer.json"), config).expect("write");
        std::fs::write(outside.join("nested/devcontainer.json"), config).expect("write");
        std::os::unix::fs::symlink(
            outside.join("devcontainer.json"),
            root.join(".devcontainer.json"),
        )
        .expect("link");
        std::os::unix::fs::symlink(outside.join("devcontainer.json"), root.join("t3.json"))
            .expect("link");
        std::os::unix::fs::symlink(&outside, root.join(".devcontainer")).expect("link");

        assert_eq!(read_command_files(&root), []);
    }

    #[test]
    fn a_lifecycle_command_is_a_string_an_array_or_an_object_of_those() {
        assert_eq!(lifecycle(&json!("bash setup.sh")), ["bash setup.sh"]);
        assert_eq!(lifecycle(&json!(["node", "a.mjs"])), ["node a.mjs"]);
        assert_eq!(
            lifecycle(&json!({ "a": "node a.mjs", "b": ["node", "b.mjs"], "c": 1 })),
            ["node a.mjs", "node b.mjs"]
        );
        assert!(lifecycle(&json!(null)).is_empty());
    }

    #[test]
    fn an_array_word_with_a_space_or_an_operator_stays_one_word() {
        assert_eq!(
            lifecycle(&json!(["node", "my scripts/a b.mjs"])),
            ["node 'my scripts/a b.mjs'"]
        );
        assert_eq!(
            lifecycle(&json!(["sh", "-c", "tsc && echo it's"])),
            [r"sh -c 'tsc && echo it'\''s'"]
        );
    }

    #[test]
    fn each_file_gives_its_path_from_the_project_root() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        std::fs::create_dir_all(root.join(".devcontainer/api")).expect("devcontainer dir");
        std::fs::write(
            root.join(".devcontainer/api/devcontainer.json"),
            r#"{ "postCreateCommand": "node scripts/api.mjs" }"#,
        )
        .expect("devcontainer file");
        std::fs::write(root.join(".devcontainer.json"), r#"{ "image": "node:24" }"#)
            .expect("devcontainer file without a command");
        std::fs::write(
            root.join("t3.json"),
            r#"{ "scripts": [{ "command": "node scripts/setup.mjs" }] }"#,
        )
        .expect("project file");

        let files: Vec<_> = read_command_files(root)
            .into_iter()
            .map(|file| {
                let commands: Vec<_> = file.commands.into_iter().map(|c| c.text).collect();
                (file.file, commands)
            })
            .collect();
        assert_eq!(
            files,
            [
                (
                    ".devcontainer/api/devcontainer.json".to_string(),
                    vec!["node scripts/api.mjs".to_string()]
                ),
                (
                    "t3.json".to_string(),
                    vec!["node scripts/setup.mjs".to_string()]
                ),
            ]
        );
    }

    #[test]
    fn t3_scripts_give_their_commands() {
        let mut commands = Vec::new();
        push_t3_script_commands(
            &json!({ "scripts": [{ "name": "Dev", "command": "vp run dev" }, { "name": "x" }] }),
            &mut commands,
        );
        assert_eq!(commands, ["vp run dev"]);
    }
}
