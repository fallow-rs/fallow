//! Command lists in the YAML files of CI systems and task runners.
//!
//! Each [`CommandListFormat`] names the keys whose values are shell commands.
//! The reader walks the parsed document and does not check the full structure
//! of a format, so a command below a condition, a matrix or a YAML anchor
//! counts too. GitHub Actions and GitLab CI have their own reader in `ci.rs`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use fallow_config::yaml::{self, YamlNode};
use rustc_hash::FxHashMap;

use super::command_files::{CommandFile, CommandList, LocatedCommand};
use super::job_directories::JobDirectory;
use super::variables::{Variables, template_reference};
use crate::discover::project_read::{read_project_dir, read_project_file};
use crate::scripts::shell_helpers::{ROOT_ANCHOR, without_shell_comment};

/// The deepest nesting that the reader follows. The parser accepts a document
/// of any depth, and the reader is recursive.
const MAX_NESTING: usize = 128;

/// The key of the parameters of a template.
const PARAMETERS_KEY: &str = "parameters";

/// The key next to it that names the template file.
const TEMPLATE_KEY: &str = "template";

/// The deepest loops that the reader follows in a template.
const MAX_TEMPLATE_LOOPS: usize = 4;

/// The most template arguments that the reader checks in one file.
const MAX_ARGUMENT_CHECKS: usize = 1000;

/// The longest script that the reader makes from a list of commands.
const MAX_SCRIPT_BYTES: usize = 1024 * 1024;

/// The types of a CircleCI or Azure Pipelines parameter whose value holds
/// steps.
const STEP_PARAMETER_TYPES: &[&str] = &[
    "steps",
    "step",
    "stepList",
    "job",
    "jobList",
    "deployment",
    "deploymentList",
    "stage",
    "stageList",
];

/// The files and the command keys of one CI system or task runner.
struct CommandListFormat {
    /// The paths of the files, relative to the project root.
    files: &'static [&'static str],
    /// The directories whose YAML files all have this format.
    dirs: &'static [&'static str],
    /// The keys whose value is a command, a list of commands, or a mapping
    /// that holds one of these keys.
    command_keys: &'static [&'static str],
    /// The keys whose value is data and holds no command.
    data_keys: &'static [&'static str],
    /// The keys whose mapping has a name as each key, such as a job name. A
    /// name can be equal to one of the other keys.
    name_keys: &'static [&'static str],
    /// The key of a mapping whose values are commands or lists of commands.
    task_map_key: Option<&'static str>,
    /// The keys of a mapping of variables, where a value with a `sh` key is a
    /// command.
    variable_keys: &'static [&'static str],
    /// The command keys whose command runs in PowerShell. A `\` in such a
    /// command separates the parts of a path.
    powershell_keys: &'static [&'static str],
    /// The key next to a command key that sets the directory of the commands.
    dir_key: Option<&'static str>,
    /// Whether a job sets the directory of its steps, as a path of the machine
    /// that runs it.
    has_job_directory: bool,
    /// The spellings of the project root in a path.
    root_forms: &'static [&'static str],
    /// Whether one shell runs all commands of a list, so a `cd` also moves the
    /// commands after it. One shell always runs all lines of one command.
    one_shell: bool,
    /// The command keys that one shell runs for a job, in their order: one list
    /// for each course of the job. A job uses the keys of the file that it does
    /// not set. Empty when each command key has a shell of its own.
    courses: &'static [&'static [&'static str]],
}

/// The phases of a Travis CI job that succeeds.
const TRAVIS_SUCCESS: &[&str] = &[
    "before_install",
    "install",
    "before_script",
    "script",
    "before_cache",
    "after_success",
    "before_deploy",
    "after_deploy",
    "after_script",
];

/// The phases of a Travis CI job that fails.
const TRAVIS_FAILURE: &[&str] = &[
    "before_install",
    "install",
    "before_script",
    "script",
    "before_cache",
    "after_failure",
    "after_script",
];

const FORMATS: &[CommandListFormat] = &[
    CommandListFormat {
        files: &[".circleci/config.yml", ".circleci/config.yaml"],
        dirs: &[],
        command_keys: &["run", "command"],
        data_keys: &["environment"],
        name_keys: &["commands", "executors", "jobs", "workflows"],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: Some("working_directory"),
        has_job_directory: true,
        root_forms: &["~/project"],
        one_shell: true,
        courses: &[],
    },
    CommandListFormat {
        files: &["bitbucket-pipelines.yml"],
        dirs: &[],
        command_keys: &["script", "after-script"],
        data_keys: &["variables"],
        name_keys: &["branches", "bookmarks", "custom", "pull-requests", "tags"],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: None,
        has_job_directory: false,
        root_forms: &["$BITBUCKET_CLONE_DIR", "${BITBUCKET_CLONE_DIR}"],
        one_shell: true,
        courses: &[],
    },
    CommandListFormat {
        files: &[
            "azure-pipelines.yml",
            "azure-pipelines.yaml",
            ".azure-pipelines.yml",
        ],
        dirs: &[".azure-pipelines", "azure-pipelines"],
        command_keys: &["script", "bash", "pwsh", "powershell"],
        data_keys: &["env", "variables"],
        name_keys: &[],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &["pwsh", "powershell"],
        dir_key: Some("workingDirectory"),
        has_job_directory: false,
        root_forms: &[
            "$(Build.SourcesDirectory)",
            "$(System.DefaultWorkingDirectory)",
        ],
        one_shell: true,
        courses: &[],
    },
    CommandListFormat {
        files: &["buildkite.yml", "buildkite.yaml"],
        dirs: &[".buildkite"],
        command_keys: &["command", "commands"],
        data_keys: &["agents", "env"],
        name_keys: &[],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: None,
        has_job_directory: false,
        root_forms: &[
            "$BUILDKITE_BUILD_CHECKOUT_PATH",
            "${BUILDKITE_BUILD_CHECKOUT_PATH}",
        ],
        one_shell: true,
        courses: &[],
    },
    CommandListFormat {
        files: &[".drone.yml", ".drone.yaml"],
        dirs: &[],
        command_keys: &["commands"],
        data_keys: &["environment", "settings"],
        name_keys: &[],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: None,
        has_job_directory: false,
        root_forms: &["$DRONE_WORKSPACE", "${DRONE_WORKSPACE}"],
        one_shell: true,
        courses: &[],
    },
    CommandListFormat {
        files: &[".woodpecker.yml", ".woodpecker.yaml"],
        dirs: &[".woodpecker"],
        command_keys: &["commands"],
        data_keys: &["environment", "settings"],
        name_keys: &["pipeline", "services", "steps"],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: Some("directory"),
        has_job_directory: false,
        root_forms: &["$CI_WORKSPACE", "${CI_WORKSPACE}"],
        one_shell: true,
        courses: &[],
    },
    CommandListFormat {
        files: &[".travis.yml"],
        dirs: &[],
        command_keys: &[
            "before_install",
            "install",
            "before_script",
            "script",
            "before_cache",
            "after_success",
            "after_failure",
            "before_deploy",
            "after_deploy",
            "after_script",
        ],
        data_keys: &["env"],
        name_keys: &[],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: None,
        has_job_directory: false,
        root_forms: &["$TRAVIS_BUILD_DIR", "${TRAVIS_BUILD_DIR}"],
        one_shell: true,
        courses: &[TRAVIS_SUCCESS, TRAVIS_FAILURE],
    },
    CommandListFormat {
        files: &[
            "Taskfile.yml",
            "taskfile.yml",
            "Taskfile.yaml",
            "taskfile.yaml",
            "Taskfile.dist.yml",
            "Taskfile.dist.yaml",
        ],
        dirs: &[],
        command_keys: &["cmds", "cmd", "defer", "sh"],
        data_keys: &["includes"],
        name_keys: &[],
        task_map_key: Some("tasks"),
        variable_keys: &["vars", "env"],
        powershell_keys: &[],
        dir_key: Some("dir"),
        has_job_directory: false,
        root_forms: &["{{.ROOT_DIR}}", "{{.TASKFILE_DIR}}"],
        one_shell: false,
        courses: &[],
    },
];

/// The command files of every format in the project at `root`.
pub(super) fn read_command_lists(root: &Path) -> Vec<CommandFile> {
    let mut found = Vec::new();
    for format in FORMATS {
        let mut found_task_file = false;
        let mut files: Vec<String> = format.files.iter().map(ToString::to_string).collect();
        for dir in format.dirs {
            files.extend(yaml_files(root, dir));
        }
        for file in files {
            if format.task_map_key.is_some() && found_task_file {
                // Task reads only the first file that exists.
                break;
            }
            let Some(content) = read_project_file(root, &root.join(&file)) else {
                continue;
            };
            found_task_file = format.task_map_key.is_some();
            let templates = Templates::new(root, &file);
            let commands = format
                .try_commands(&content, &templates)
                .unwrap_or_default();
            if !commands.is_empty() {
                found.push(CommandFile {
                    file,
                    commands,
                    own_shell: true,
                });
            }
        }
    }
    found
}

/// The commands of a Lefthook config, or `None` when it is not valid YAML.
/// The `root` of a command is the directory in which it runs.
pub(in crate::scripts) fn lefthook_commands(content: &str) -> Option<Vec<LocatedCommand>> {
    const LEFTHOOK: CommandListFormat = CommandListFormat {
        files: &[],
        dirs: &[],
        command_keys: &["run"],
        data_keys: &["env"],
        name_keys: &["commands", "scripts"],
        task_map_key: None,
        variable_keys: &[],
        powershell_keys: &[],
        dir_key: Some("root"),
        has_job_directory: false,
        root_forms: &[],
        one_shell: false,
        courses: &[],
    };
    LEFTHOOK.try_commands(content, &Templates::default())
}

/// Every string value (not key) of a YAML text, or `None` when it is not valid.
pub(in crate::scripts) fn yaml_strings(content: &str) -> Option<Vec<String>> {
    fn read(node: YamlNode<'_>, depth: usize, strings: &mut CommandList) {
        if depth > MAX_NESTING || strings.is_full() {
            return;
        }
        if let Some(text) = node.as_str() {
            strings.push(None, text.to_string());
        } else if let Some(items) = node.as_sequence() {
            for item in items {
                read(item, depth + 1, strings);
            }
        } else if let Some(mapping) = node.as_mapping() {
            for value in mapping.values() {
                read(value, depth + 1, strings);
            }
        }
    }
    let documents = yaml::parse_documents(content.trim_start_matches('\u{FEFF}')).ok()?;
    let mut strings = CommandList::default();
    for document in &documents {
        read(document.root(), 0, &mut strings);
    }
    let commands = strings.into_commands().into_iter();
    Some(commands.map(|command| command.text).collect())
}

/// The YAML files directly in `dir`, sorted by name.
fn yaml_files(root: &Path, dir: &str) -> Vec<String> {
    let mut files: Vec<String> = read_project_dir(root, &root.join(dir))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|ext| ext == "yml" || ext == "yaml")
        })
        .map(|name| format!("{dir}/{name}"))
        .collect();
    files.sort();
    files
}

impl CommandListFormat {
    fn try_commands(
        &self,
        content: &str,
        templates: &Templates<'_>,
    ) -> Option<Vec<LocatedCommand>> {
        let documents = yaml::parse_documents(content.trim_start_matches('\u{FEFF}')).ok()?;
        let mut commands = CommandList::default();
        for document in &documents {
            let mut reader = CommandReader {
                format: self,
                variables: self.template_variables(document.root()),
                powershell: false,
                job: None,
                templates,
                root: document.root(),
                commands: &mut commands,
            };
            reader.read_node(document.root(), None, 0);
        }
        Some(commands.into_commands())
    }

    /// The top-level variables of a task file that hold plain text.
    fn template_variables(&self, root: YamlNode<'_>) -> Variables {
        let mut variables = Variables::default();
        if self.task_map_key.is_some()
            && let Some(vars) = root.get("vars").and_then(YamlNode::as_mapping)
        {
            for (name, value) in vars.iter() {
                if let (Some(name), Some(value)) = (name.as_str(), value.scalar_text()) {
                    variables.set(name, value);
                }
            }
        }
        variables
    }
}

/// The values of a mapping. None for another node.
fn mapping_values(node: YamlNode<'_>) -> impl Iterator<Item = YamlNode<'_>> {
    let mapping = node.as_mapping().into_iter();
    mapping.flat_map(|mapping| mapping.values())
}

/// Add a command to a script, unless the script becomes too long.
fn push_line(script: &mut String, command: &str) {
    if script.len() + command.len() < MAX_SCRIPT_BYTES {
        script.push_str(command);
        script.push('\n');
    }
}

struct CommandReader<'a> {
    format: &'a CommandListFormat,
    variables: Variables,
    /// Whether the commands of the current key run in PowerShell.
    powershell: bool,
    /// The job that holds the current node, when it sets a directory.
    job: Option<JobDirectory>,
    templates: &'a Templates<'a>,
    /// The top of the file.
    root: YamlNode<'a>,
    commands: &'a mut CommandList,
}

/// Whether a template puts the value of `name` in its steps: as a full value
/// (`- ${{ parameters.steps }}`), or through a loop over it. The argument of a
/// function such as `convertToJson` becomes text.
fn inserts_value(content: &str, name: &str) -> bool {
    let expressions: Vec<&str> = content
        .lines()
        .map(without_shell_comment)
        .flat_map(|line| line.split("${{").skip(1))
        .filter_map(|text| Some(text.split_once("}}")?.0.trim()))
        .collect();
    let mut names = vec![
        PARAMETERS_KEY.to_string(),
        format!("{PARAMETERS_KEY}.{name}"),
        format!("{PARAMETERS_KEY}['{name}']"),
    ];
    // A loop variable can be the list of another loop.
    for _ in 0..MAX_TEMPLATE_LOOPS {
        if expressions
            .iter()
            .any(|text| names.iter().any(|name| name == text))
        {
            return true;
        }
        let loops = expressions.iter().filter_map(|text| {
            let (variable, list) = text.strip_prefix("each ")?.split_once(" in ")?;
            Some((variable.trim(), list.trim()))
        });
        let inner: Vec<String> = loops
            .filter(|(_, list)| names.iter().any(|name| name == list))
            .flat_map(|(variable, _)| [variable.to_string(), format!("{variable}.value")])
            .collect();
        if inner.is_empty() {
            return false;
        }
        names = inner;
    }
    false
}

/// The template files that one pipeline file names.
#[derive(Default)]
struct Templates<'a> {
    /// The project root and the directory of the pipeline file.
    location: Option<(&'a Path, &'a Path)>,
    /// The content of each template. `None` for one that Fallow cannot read.
    contents: RefCell<FxHashMap<String, Option<Rc<str>>>>,
    checks: RefCell<usize>,
}

impl<'a> Templates<'a> {
    fn new(root: &'a Path, file: &'a str) -> Self {
        let dir = Path::new(file).parent().unwrap_or_else(|| Path::new(""));
        Self {
            location: Some((root, dir)),
            ..Self::default()
        }
    }

    /// Whether the file `template` runs no part of its parameter `name`, so the
    /// argument is data. `false` when Fallow cannot read the file, such as one of
    /// another repository.
    fn ignores_parameter(&self, template: &str, name: &str) -> bool {
        if self.checks.replace_with(|count| *count + 1) >= MAX_ARGUMENT_CHECKS {
            return false;
        }
        let mut contents = self.contents.borrow_mut();
        let content = contents
            .entry(template.to_string())
            .or_insert_with(|| self.read(template));
        content
            .as_deref()
            .is_some_and(|content| !inserts_value(content, name))
    }

    fn read(&self, template: &str) -> Option<Rc<str>> {
        let (root, dir) = self.location?;
        let file = template.strip_suffix("@self").unwrap_or(template);
        if file.contains('@') {
            return None;
        }
        let path = match file.strip_prefix('/') {
            Some(file) => root.join(file),
            None => root.join(dir).join(file),
        };
        read_project_file(root, &path).map(Into::into)
    }
}

impl CommandReader<'_> {
    /// Find the commands in and below `node`.
    fn read_node(&mut self, node: YamlNode<'_>, dir: Option<&str>, depth: usize) {
        if depth > MAX_NESTING || self.commands.is_full() {
            return;
        }
        let depth = depth + 1;
        if let Some(items) = node.as_sequence() {
            for item in items {
                self.read_node(item, dir, depth);
            }
            return;
        }
        if self.format.has_job_directory && self.job.is_none() {
            let jobs = JobDirectory::of_job(node);
            if !jobs.is_empty() {
                for job in jobs {
                    let dir = job.path().to_string();
                    self.job = Some(job);
                    self.read_mapping(node, Some(&dir), depth);
                }
                self.job = None;
                return;
            }
        }
        self.read_mapping(node, dir, depth);
    }

    /// Find the commands in and below `node`, which is not a list.
    fn read_mapping(&mut self, node: YamlNode<'_>, dir: Option<&str>, depth: usize) {
        let Some(mapping) = node.as_mapping() else {
            return;
        };
        // A directory next to a command also applies to the items of its list.
        let holds_command = self
            .format
            .command_keys
            .iter()
            .any(|key| mapping.contains_key(key));
        let own_dir = self
            .format
            .dir_key
            .filter(|_| holds_command)
            .and_then(|key| mapping.get(key)?.as_str());
        let job_dir = own_dir.and_then(|dir| self.job.as_ref()?.step_path(dir));
        let dir = job_dir.as_deref().or(own_dir).or(dir);
        let template = mapping.get(TEMPLATE_KEY).and_then(YamlNode::as_str);
        let has_phases = !self.format.courses.is_empty() && holds_command;
        if has_phases {
            self.read_phases(node, dir);
        }
        for (key, value) in mapping.iter() {
            match (key.as_str().unwrap_or_default(), template) {
                (key, _) if has_phases && self.format.command_keys.contains(&key) => {}
                (PARAMETERS_KEY, Some(template)) => {
                    self.read_arguments(template, value, dir, depth);
                }
                (key, _) => self.read_entry(key, value, dir, depth),
            }
        }
    }

    /// Read the command keys of each course of a job as one script.
    fn read_phases(&mut self, job: YamlNode<'_>, dir: Option<&str>) {
        for course in self.format.courses {
            self.read_course(job, course, dir);
        }
    }

    fn read_course(&mut self, job: YamlNode<'_>, course: &[&str], dir: Option<&str>) {
        let mut script = String::new();
        for key in course {
            let Some(value) = job.get(key).or_else(|| self.root.get(key)) else {
                continue;
            };
            let items = value.as_sequence().into_iter().flatten();
            for text in value
                .as_str()
                .into_iter()
                .chain(items.filter_map(YamlNode::as_str))
            {
                push_line(&mut script, text);
            }
        }
        // A command in an unknown directory names an unknown file.
        let _ = self.push_text(&script, dir);
    }

    /// Read the arguments of a template. A list can hold steps when the template
    /// reads it. Any other value is data.
    fn read_arguments(
        &mut self,
        template: &str,
        arguments: YamlNode<'_>,
        dir: Option<&str>,
        depth: usize,
    ) {
        let named = arguments.as_mapping().into_iter();
        for (name, value) in named.flat_map(|named| named.iter()) {
            let name = name.as_str().unwrap_or_default();
            if value.as_sequence().is_some() && !self.templates.ignores_parameter(template, name) {
                self.read_node(value, dir, depth);
            }
        }
    }

    /// Read one entry of a mapping. The format decides what its key means.
    fn read_entry(&mut self, key: &str, value: YamlNode<'_>, dir: Option<&str>, depth: usize) {
        let format = self.format;
        if format.command_keys.contains(&key) {
            self.powershell = format.powershell_keys.contains(&key);
            self.read_commands(value, dir, depth);
            self.powershell = false;
        } else if format.data_keys.contains(&key) {
            // No command.
        } else if format.variable_keys.contains(&key) {
            for variable in mapping_values(value) {
                if let Some(command) = variable.get("sh") {
                    self.read_commands(command, dir, depth);
                }
            }
        } else if format.task_map_key == Some(key) {
            for task in mapping_values(value) {
                self.read_task(task, dir, depth);
            }
        } else if key == PARAMETERS_KEY {
            self.read_parameters(value, dir, depth);
        } else if format.name_keys.contains(&key) && value.as_mapping().is_some() {
            for value in mapping_values(value) {
                self.read_node(value, dir, depth);
            }
        } else {
            self.read_node(value, dir, depth);
        }
    }

    /// Read a task with its own variables, which hide the ones of the file.
    fn read_task(&mut self, task: YamlNode<'_>, dir: Option<&str>, depth: usize) {
        let mut saved = Vec::new();
        for (name, value) in task
            .get("vars")
            .and_then(YamlNode::as_mapping)
            .into_iter()
            .flat_map(|vars| vars.iter())
        {
            let Some(name) = name.as_str() else { continue };
            saved.push((name, self.variables.save(name)));
            match value.scalar_text() {
                Some(text) => self.variables.set_expanded(name, text, template_reference),
                None => self.variables.restore(name, None),
            }
        }
        self.read_commands(task, dir, depth);
        for (name, value) in saved.into_iter().rev() {
            self.variables.restore(name, value);
        }
    }

    /// Read the parameters of a template: the values by name, or the
    /// declarations with a `type` and a `default`. A list can hold steps. Any
    /// other value is data.
    fn read_parameters(&mut self, value: YamlNode<'_>, dir: Option<&str>, depth: usize) {
        let named = mapping_values(value);
        for declaration in named.chain(value.as_sequence().into_iter().flatten()) {
            if declaration.as_sequence().is_some() {
                self.read_node(declaration, dir, depth);
            }
            let kind = declaration.get("type").and_then(YamlNode::as_str);
            if kind.is_some_and(|kind| STEP_PARAMETER_TYPES.contains(&kind))
                && let Some(default) = declaration.get("default")
            {
                self.read_node(default, dir, depth);
            }
        }
    }

    /// Read the value of a command key.
    fn read_commands(&mut self, value: YamlNode<'_>, dir: Option<&str>, depth: usize) {
        if depth > MAX_NESTING || self.commands.is_full() {
            return;
        }
        if let Some(text) = value.as_str() {
            // A command in an unknown directory names an unknown file.
            let _ = self.push_text(text, dir);
        } else if let Some(items) = value.as_sequence() {
            let mut script = String::new();
            for item in items {
                match item.as_str().filter(|_| self.format.one_shell) {
                    Some(text) => push_line(&mut script, text),
                    None => self.read_commands(item, dir, depth + 1),
                }
            }
            if !script.is_empty() {
                let _ = self.push_text(&script, dir);
            }
        } else {
            self.read_node(value, dir, depth);
        }
    }

    /// Add the commands in `text`. `None` when a variable makes it too long.
    fn push_text(&mut self, text: &str, dir: Option<&str>) -> Option<()> {
        let dir = match dir {
            Some(dir) => Some(self.resolve_text(&dir.replace('\\', "/"))?),
            None => None,
        };
        let lines: Option<Vec<String>> = text
            .lines()
            .map(|line| self.resolve_text(&self.with_forward_slashes(line)))
            .collect();
        self.commands.push(dir.as_deref(), lines?.join("\n"));
        Some(())
    }

    /// `command` with `/` in the paths of a Windows command. In a format with
    /// PowerShell commands, a `.\` word of another command is also such a path,
    /// because the default shell depends on the system.
    fn with_forward_slashes(&self, command: &str) -> String {
        if self.powershell {
            return command.replace('\\', "/");
        }
        if self.format.powershell_keys.is_empty() || !command.contains(".\\") {
            return command.to_string();
        }
        let words: Vec<String> = command
            .split(' ')
            .map(|word| {
                if word.starts_with(".\\") || word.starts_with("..\\") {
                    word.replace('\\', "/")
                } else {
                    word.to_string()
                }
            })
            .collect();
        words.join(" ")
    }

    /// `text` with each spelling of the project root as [`ROOT_ANCHOR`], and
    /// with the known template variables of a task file. `None` when they make
    /// the text too long.
    fn resolve_text(&mut self, text: &str) -> Option<String> {
        let mut text = text.to_string();
        for form in self.format.root_forms {
            if text.contains(form) {
                text = text.replace(form, ROOT_ANCHOR);
            }
        }
        if self.format.task_map_key.is_some() {
            return self.variables.expand(&text, template_reference);
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(file: &str, content: &str) -> Vec<(Option<String>, String)> {
        FORMATS
            .iter()
            .find(|format| format.files.contains(&file))
            .expect("known file")
            .try_commands(content, &Templates::default())
            .unwrap_or_default()
            .into_iter()
            .map(|command| (command.dir, command.text))
            .collect()
    }

    #[test]
    fn a_directory_applies_only_to_the_commands_next_to_it() {
        let config = "jobs:\n  a:\n    working_directory: ~/repo\n    environment:\n      command: node data.js\n    steps:\n      - run: node a.js\n      - run:\n          working_directory: ~/project/web\n          command: node b.js\n";
        assert_eq!(
            commands(".circleci/config.yml", config),
            [
                (Some(String::new()), "node a.js".to_string()),
                (
                    Some("$CI_PROJECT_DIR/web".to_string()),
                    "node b.js".to_string()
                ),
            ]
        );
    }

    /// The directory and the checkout path of a job, the directory of its step,
    /// and the directories in which the step can run.
    const JOBS: &[(&str, &str, &str, &[&str])] = &[
        ("~/project/app", "~/project", "", &["app"]),
        ("~/repo/app", "..", "", &["app"]),
        ("/home/circleci/project/app", "~/project", "", &["app"]),
        ("~/project/app", "~/project", "lib", &["app/lib"]),
        ("~/project/app", "~/project", "~/project/web", &["web"]),
        ("~/project/app", "", "", &["app", ""]),
        (
            "~/project/app",
            "",
            "~/project/web",
            &["web", "$CI_PROJECT_DIR/web"],
        ),
        ("~/repo", "", "", &[""]),
        ("~/repo", "src", "src", &[""]),
        ("~/repo", "src", "", &[""]),
        ("C:\\repo\\app", "C:\\repo", "", &["app"]),
        ("~/project", "", "web", &["web"]),
        ("~/repo", "", "~/repo/web", &["web"]),
        ("~/projects", "", "", &[""]),
        ("~/project/<< parameters.app >>", "", "", &[""]),
    ];

    #[test]
    fn the_checkout_of_a_job_decides_where_its_steps_run() {
        for (working, checkout, step, expected) in JOBS {
            let checkout = match *checkout {
                "" => "checkout".to_string(),
                path => format!("checkout: {{path: {path}}}"),
            };
            let step = match *step {
                "" => String::new(),
                dir => format!("working_directory: {dir}, "),
            };
            let config = format!(
                "jobs:\n  a:\n    working_directory: {working}\n    steps:\n      - {checkout}\n      - run: {{{step}command: node a.js}}\n"
            );
            let dirs: Vec<String> = commands(".circleci/config.yml", &config)
                .into_iter()
                .map(|(dir, _)| dir.unwrap_or_default())
                .collect();
            assert_eq!(dirs, *expected, "{config}");
        }
    }

    #[test]
    fn a_task_file_resolves_its_plain_variables() {
        let config = "vars:\n  RUN: npx tsx\n  REV:\n    sh: node rev.js\ntasks:\n  a: '{{.RUN}} a.ts {{.CLI_ARGS}}'\n  b:\n    dir: web\n    cmds:\n      - task: a\n      - cmd: node {{.TASKFILE_DIR}}/b.js\n      - defer: node c.js\n";
        assert_eq!(
            commands("Taskfile.yml", config),
            [
                (None, "node rev.js".to_string()),
                (None, "npx tsx a.ts ${CLI_ARGS}".to_string()),
                (
                    Some("web".to_string()),
                    "node $CI_PROJECT_DIR/b.js".to_string()
                ),
                (Some("web".to_string()), "node c.js".to_string()),
            ]
        );
    }
}
