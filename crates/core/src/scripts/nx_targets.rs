//! Commands of Nx `run-commands` targets.
//!
//! An Nx project can run a command through a target in `project.json`, or in
//! `nx.targets` of `package.json`, instead of a `package.json` script. Fallow
//! reads those commands as scripts, so a `--config` file, an entry file, or a
//! binary in them is credited the same way.

use std::collections::BTreeMap;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::shell;

/// Executors that run a shell command. Other executors name a package, not a
/// command.
const RUN_COMMANDS_EXECUTORS: &[&str] = &[
    "nx:run-commands",
    "@nx/workspace:run-commands",
    "@nrwl/workspace:run-commands",
];

/// Longest chain of targets that call each other.
const MAX_INLINE_DEPTH: usize = 4;

/// Most bytes of target text that one `project.json` may inline. Targets that
/// each call many others grow with every level, and a repository that fallow
/// reads is not trusted, so the growth needs a hard bound.
const INLINE_BYTE_BUDGET: usize = 256 * 1024;

/// The commands that run from one directory, keyed by target name. A
/// configuration that sets its own command adds `target:configuration`.
pub type Commands = FxHashMap<String, String>;

/// The commands that the `run-commands` targets of a `project.json` run from
/// the project directory.
///
/// `project_root` is the project directory relative to the workspace root, or
/// empty for a root project.
#[must_use]
pub fn run_commands_scripts(project_json: &str, project_root: &str) -> Commands {
    target_commands(project_json, &["targets"], project_root, |_| true)
        .remove(&normalize_dir(project_root))
        .unwrap_or_default()
}

/// The commands of the targets at `targets_path`, grouped by the directory
/// that they run from, relative to the workspace root.
///
/// Nx runs a command from `cwd`, which is the workspace root when unset. A
/// `cwd` outside the workspace gives no command. `keep` selects the targets by
/// name.
#[must_use]
pub fn target_commands(
    source: &str,
    targets_path: &[&str],
    project_root: &str,
    keep: impl Fn(&str) -> bool,
) -> BTreeMap<String, Commands> {
    let mut groups: BTreeMap<String, Commands> = BTreeMap::new();
    // Nx reads `project.json` as JSONC, so comments and trailing commas are
    // valid there.
    let source = source.trim_start_matches('\u{FEFF}');
    let Ok(project) = fallow_config::jsonc::parse_to_value::<Value>(source) else {
        return groups;
    };
    let Some(targets) = targets_path
        .iter()
        .try_fold(&project, |value, key| value.get(key))
        .and_then(Value::as_object)
    else {
        return groups;
    };

    let project = NxProject {
        root: project_root,
        name: project.get("name").and_then(Value::as_str),
    };
    for (name, target) in targets {
        if !keep(name) || !is_run_commands(target) {
            continue;
        }
        let configurations = target.get("configurations").and_then(Value::as_object);
        let overridden = configurations
            .into_iter()
            .flatten()
            .filter(|(_, overrides)| {
                ["command", "commands", "cwd"]
                    .iter()
                    .any(|key| overrides.get(key).is_some())
            })
            .map(|(configuration, overrides)| (format!("{name}:{configuration}"), Some(overrides)));
        for (name, overrides) in std::iter::once((name.clone(), None)).chain(overridden) {
            let options = TargetOptions { target, overrides };
            if let Some((cwd, command)) = target_command(options, project) {
                groups.entry(cwd).or_default().insert(name, command);
            }
        }
    }

    let mut budget = INLINE_BYTE_BUDGET;
    for commands in groups.values_mut() {
        inline_group(commands, &mut budget);
    }
    groups
}

/// Inline the calls between the targets that run from one directory.
fn inline_group(commands: &mut Commands, budget: &mut usize) {
    let targets = commands.clone();
    let mut names: Vec<String> = commands.keys().cloned().collect();
    names.sort();
    for name in names {
        let command = inline_targets(&targets[&name], &targets, MAX_INLINE_DEPTH, budget);
        commands.insert(name, command);
    }
}

/// A target with a `command` and no `executor` runs `nx:run-commands`.
fn is_run_commands(target: &Value) -> bool {
    match target.get("executor") {
        Some(executor) => executor
            .as_str()
            .is_some_and(|executor| RUN_COMMANDS_EXECUTORS.contains(&executor)),
        None => target.get("command").is_some_and(Value::is_string),
    }
}

/// The options of a target with the values of one configuration on top.
#[derive(Clone, Copy)]
struct TargetOptions<'a> {
    target: &'a Value,
    overrides: Option<&'a Value>,
}

impl<'a> TargetOptions<'a> {
    fn get(self, key: &str) -> Option<&'a Value> {
        // The `command` of a target replaces the `command` of its options.
        let shorthand = || self.target.get(key).filter(|_| key == "command");
        self.overrides
            .and_then(|overrides| overrides.get(key))
            .or_else(shorthand)
            .or_else(|| self.target.get("options")?.get(key))
    }
}

/// The targets of a `project.json` that name an executor or a command. Nx
/// uses such a target instead of a `package.json` target with the same name
/// and another command.
#[must_use]
pub fn defined_targets(project_json: &str) -> FxHashSet<String> {
    let source = project_json.trim_start_matches('\u{FEFF}');
    let Ok(project) = fallow_config::jsonc::parse_to_value::<Value>(source) else {
        return FxHashSet::default();
    };
    let targets = project.get("targets").and_then(Value::as_object);
    targets
        .into_iter()
        .flatten()
        .filter(|(_, target)| target.get("executor").is_some() || target.get("command").is_some())
        .map(|(name, _)| name.clone())
        .collect()
}

/// The project values that Nx puts in place of its tokens.
#[derive(Clone, Copy)]
struct NxProject<'a> {
    root: &'a str,
    name: Option<&'a str>,
}

impl NxProject<'_> {
    /// Replace the tokens of an option value as Nx does. Nx removes a leading
    /// `{workspaceRoot}/` and rejects the token in another position. The other
    /// tokens become plain text, so a path stays relative to the directory
    /// that the command runs from.
    fn resolve_tokens(self, value: &str) -> Option<String> {
        let value = value
            .strip_prefix("{workspaceRoot}")
            .map_or(value, |rest| rest.strip_prefix('/').unwrap_or(rest));
        if value.contains("{workspaceRoot}") {
            return None;
        }
        let root = if self.root.is_empty() { "." } else { self.root };
        let value = value.replace("{projectRoot}", root);
        if value.contains("{projectName}") {
            return Some(value.replace("{projectName}", self.name?));
        }
        Some(value)
    }
}

/// One target (or configuration) as the directory that it runs from and a
/// single command line, or `None` when it has no command. Nx ignores
/// `commands` when there is a `command`.
fn target_command(options: TargetOptions<'_>, project: NxProject<'_>) -> Option<(String, String)> {
    let cwd = options
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let cwd = working_directory(&project.resolve_tokens(cwd)?)?;
    let command = match options.get("command") {
        Some(Value::String(command)) => Some(command.clone()),
        Some(Value::Array(words)) => words
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<&str>>>()
            .map(|words| words.join(" ")),
        _ => None,
    };
    let commands = match (command, options.get("commands")) {
        (Some(command), _) if !command.is_empty() => vec![command],
        (_, Some(Value::Array(commands))) => commands.iter().filter_map(command_text).collect(),
        _ => Vec::new(),
    };
    let commands: Vec<String> = commands
        .iter()
        .filter_map(|command| project.resolve_tokens(command))
        .collect();
    (!commands.is_empty()).then(|| (cwd, commands.join(" && ")))
}

/// The directory that `cwd` names, relative to the workspace root. `None` for
/// a directory outside the workspace, and for a value with an unknown token.
fn working_directory(cwd: &str) -> Option<String> {
    if cwd.starts_with('/') {
        return None;
    }
    let cwd = normalize_dir(cwd);
    (!cwd.contains(['{', '$']) && !cwd.split('/').any(|part| part == "..")).then_some(cwd)
}

fn command_text(command: &Value) -> Option<String> {
    match command {
        Value::String(text) => Some(text.clone()),
        Value::Object(object) => object.get("command")?.as_str().map(str::to_string),
        _ => None,
    }
}

/// A directory path without empty or `.` parts. A `..` part stays, so a path
/// that leaves the directory never equals the directory.
fn normalize_dir(path: &str) -> String {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Replace each `nx <target>` call to a target of the same project with the
/// command of that target and the arguments of the call.
fn inline_targets(
    command: &str,
    targets: &FxHashMap<String, String>,
    depth: usize,
    budget: &mut usize,
) -> String {
    if depth == 0 {
        return command.to_string();
    }
    shell::split_shell_operators(command)
        .into_iter()
        .map(|segment| inline_segment(segment, targets, depth, budget))
        .collect::<Vec<_>>()
        .join(" && ")
}

fn inline_segment(
    segment: &str,
    targets: &FxHashMap<String, String>,
    depth: usize,
    budget: &mut usize,
) -> String {
    let words = shell::split_words(segment);
    let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
    let Some(first) = shell::skip_initial_wrappers(&tokens, 0) else {
        return segment.trim().to_string();
    };
    let nx_at = match tokens.get(first) {
        Some(&"nx") => first,
        Some(&"npx" | &"pnpx" | &"bunx") if tokens.get(first + 1) == Some(&"nx") => first + 1,
        _ => return segment.trim().to_string(),
    };
    let Some(target) = tokens
        .get(nx_at + 1)
        .filter(|name| targets.contains_key(**name))
    else {
        return segment.trim().to_string();
    };

    let mut rest_at = nx_at + 2;
    if tokens.get(rest_at) == Some(&"--") {
        rest_at += 1;
    }
    let head = &segment[..words[first].start];
    let runner = &segment[words[first].start..words[nx_at].start];
    let tail = words.get(rest_at).map_or("", |word| &segment[word.start..]);
    let body = &targets[*target];
    if body.len() > *budget {
        return segment.trim().to_string();
    }
    *budget -= body.len();
    let inlined = inline_targets(body, targets, depth - 1, budget);
    format!("{head}{runner}{inlined} {tail}").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripts(json: &str, root: &str) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> =
            run_commands_scripts(json, root).into_iter().collect();
        found.sort();
        found
    }

    #[test]
    fn reads_a_command_and_a_commands_array() {
        let json = r#"{"targets":{
            "test":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"jest --config=jest.config.mjs"}},
            "build":{"executor":"@nx/workspace:run-commands","options":{"cwd":"packages/app","commands":["rimraf dist",{"command":"tsc -p tsconfig.build.json"}]}}
        }}"#;
        assert_eq!(
            scripts(json, "packages/app"),
            vec![
                (
                    "build".to_string(),
                    "rimraf dist && tsc -p tsconfig.build.json".to_string()
                ),
                (
                    "test".to_string(),
                    "jest --config=jest.config.mjs".to_string()
                ),
            ]
        );
    }

    #[test]
    fn skips_other_executors_and_foreign_working_directories() {
        let json = r#"{"targets":{
            "build":{"executor":"@nx/vite:build","options":{"command":"vite build"}},
            "lint":{"executor":"nx:run-commands","options":{"command":"eslint ."}},
            "other":{"executor":"nx:run-commands","options":{"cwd":"packages/other","command":"tsx scripts/x.ts"}}
        }}"#;
        assert!(scripts(json, "packages/app").is_empty());
    }

    #[test]
    fn a_target_without_cwd_runs_from_the_workspace_root() {
        let json = r#"{"targets":{"lint":{"executor":"nx:run-commands","options":{"command":"eslint ."}}}}"#;
        assert_eq!(
            scripts(json, ""),
            vec![("lint".to_string(), "eslint .".to_string())]
        );
    }

    /// Nx puts the path from the workspace root in place of `{projectRoot}`,
    /// whatever the `cwd` is. It rejects `{workspaceRoot}` inside a value.
    #[test]
    fn expands_tokens_as_plain_text() {
        let json = r#"{"name":"app","targets":{
            "gen":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"tsx gen/{projectName}.ts {projectRoot}/schema.json"}},
            "late":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"tsx {workspaceRoot}/tools/gen.ts"}}
        }}"#;
        assert_eq!(
            scripts(json, "packages/app"),
            vec![(
                "gen".to_string(),
                "tsx gen/app.ts packages/app/schema.json".to_string()
            )]
        );
        assert_eq!(
            scripts(json, ""),
            vec![(
                "gen".to_string(),
                "tsx gen/app.ts ./schema.json".to_string()
            )]
        );
    }

    #[test]
    fn groups_the_commands_by_working_directory() {
        let json = r#"{"nx":{"targets":{
            "lint":{"executor":"nx:run-commands","options":{"command":"eslint {projectRoot}"}},
            "seed":{"command":"node {projectRoot}/seed.js","options":{"cwd":"tools"}},
            "words":{"executor":"nx:run-commands","options":{"command":["node","{projectRoot}/a.js"]},"configurations":{"ci":{"cwd":"ci"},"fast":{"parallel":true}}},
            "moved":{"executor":"nx:run-commands","options":{"cwd":"tools","command":"node m.js","commands":["node dead.js"]},"configurations":{"root":{"cwd":"{workspaceRoot}"}}},
            "late":{"executor":"nx:run-commands","options":{"command":"node {workspaceRoot}/b.js"}},
            "replaced":{"command":"node old.js"},
            "own":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"jest"}},
            "outside":{"executor":"nx:run-commands","options":{"cwd":"../x","command":"tsc"}},
            "script":{"options":{"command":"ignored"}}
        }}}"#;
        let groups = target_commands(json, &["nx", "targets"], "packages/app", |name| {
            name != "replaced"
        });
        let mut found: Vec<(&str, &str, &str)> = groups
            .iter()
            .flat_map(|(cwd, commands)| {
                commands
                    .iter()
                    .map(move |(name, command)| (cwd.as_str(), name.as_str(), command.as_str()))
            })
            .collect();
        found.sort_unstable();
        assert_eq!(
            found,
            [
                ("", "lint", "eslint packages/app"),
                ("", "moved:root", "node m.js"),
                ("", "words", "node packages/app/a.js"),
                ("ci", "words:ci", "node packages/app/a.js"),
                ("packages/app", "own", "jest"),
                ("tools", "moved", "node m.js"),
                ("tools", "seed", "node packages/app/seed.js"),
            ]
        );
    }

    #[test]
    fn a_configuration_can_replace_the_command() {
        let json = r#"{"targets":{"test":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"jest"},
            "configurations":{"ci":{"command":"jest --config jest.ci.config.ts --ci"}}}}}"#;
        let found = scripts(json, "packages/app");
        assert!(found.contains(&("test".to_string(), "jest".to_string())));
        assert!(found.contains(&(
            "test:ci".to_string(),
            "jest --config jest.ci.config.ts --ci".to_string()
        )));
    }

    #[test]
    fn inlines_a_call_to_another_target_of_the_same_project() {
        let json = r#"{"targets":{
            "jest":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"jest"}},
            "ts-node":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"ts-node"}},
            "integration":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","commands":["NODE_ENV=test NODE_OPTIONS=\"--max-old-space-size=6144\" nx jest --config ./jest-integration.config.ts --logHeapUsage"]}},
            "migrate":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"npx nx ts-node -- src/database/run.ts && echo done"}}
        }}"#;
        let found = scripts(json, "packages/app");
        assert!(found.contains(&(
            "integration".to_string(),
            "NODE_ENV=test NODE_OPTIONS=\"--max-old-space-size=6144\" jest --config ./jest-integration.config.ts --logHeapUsage".to_string()
        )));
        assert!(found.contains(&(
            "migrate".to_string(),
            "npx ts-node src/database/run.ts && echo done".to_string()
        )));
    }

    #[test]
    fn a_target_that_calls_itself_does_not_loop() {
        let json = r#"{"targets":{"a":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"nx b"}},
            "b":{"executor":"nx:run-commands","options":{"cwd":"{projectRoot}","command":"nx a"}}}}"#;
        let _ = scripts(json, "packages/app");
    }

    #[test]
    fn a_fan_out_of_target_calls_stays_bounded() {
        let fan = |next: &str| vec![format!("nx {next}"); 60].join(" && ");
        let json = format!(
            r#"{{"targets":{{
                "a":{{"executor":"nx:run-commands","options":{{"cwd":"{{projectRoot}}","command":"{}"}}}},
                "b":{{"executor":"nx:run-commands","options":{{"cwd":"{{projectRoot}}","command":"{}"}}}},
                "c":{{"executor":"nx:run-commands","options":{{"cwd":"{{projectRoot}}","command":"{}"}}}},
                "d":{{"executor":"nx:run-commands","options":{{"cwd":"{{projectRoot}}","command":"{}"}}}},
                "e":{{"executor":"nx:run-commands","options":{{"cwd":"{{projectRoot}}","command":"tsx x.ts"}}}}
            }}}}"#,
            fan("b"),
            fan("c"),
            fan("d"),
            fan("e"),
        );
        let found = run_commands_scripts(&json, "packages/app");
        let total: usize = found.values().map(String::len).sum();
        assert!(
            total < 4 * 1024 * 1024,
            "inlined commands must stay bounded, got {total} bytes"
        );
    }

    #[test]
    fn a_parent_directory_is_not_the_project_root() {
        let json = r#"{"targets":{"up":{"executor":"nx:run-commands","options":{"cwd":"..","command":"tsx x.ts"}}}}"#;
        assert!(scripts(json, "").is_empty(), "`..` leaves the root project");
        assert!(scripts(json, "packages/app").is_empty());
    }

    #[test]
    fn a_root_project_may_name_the_workspace_root_as_its_cwd() {
        let json = r#"{"targets":{"seed":{"executor":"nx:run-commands","options":{"cwd":"{workspaceRoot}","command":"tsx seed.ts"}}}}"#;
        assert_eq!(
            scripts(json, ""),
            vec![("seed".to_string(), "tsx seed.ts".to_string())]
        );
        assert!(scripts(json, "packages/app").is_empty());
    }

    #[test]
    fn run_script_targets_are_not_commands() {
        let json = r#"{"targets":{"s":{"executor":"nx:run-script","options":{"script":"build"}}}}"#;
        assert!(scripts(json, "").is_empty());
    }

    #[test]
    fn reads_a_project_json_with_comments() {
        let json = "\u{FEFF}{\n  // Generates the fixtures\n  \"targets\": {\n    /* block */\n    \"generate\": {\n      \"executor\": \"nx:run-commands\",\n      \"options\": { \"command\": \"node scripts/generate.js\", \"cwd\": \"{projectRoot}\" },\n    },\n  },\n}";
        assert_eq!(
            scripts(json, "packages/app"),
            vec![(
                "generate".to_string(),
                "node scripts/generate.js".to_string()
            )]
        );
    }

    #[test]
    fn malformed_json_gives_no_scripts() {
        assert!(scripts("{ not json", "packages/app").is_empty());
    }
}
