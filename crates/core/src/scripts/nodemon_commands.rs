//! The commands of a nodemon config, `nodemon.json` or the `nodemonConfig` key
//! of `package.json`. nodemon runs them in the directory of the config.

use std::path::Path;

use fallow_config::{PackageJson, ResolvedConfig};
use serde_json::Value;

use super::super::shell::{split_shell_operators, split_words};
use super::is_ignored;
use crate::discover::project_read::{is_probed_file, is_project_file, read_project_file};

const CONFIG_FILE: &str = "nodemon.json";

/// The commands of the nodemon config in `dir`, each with the name of its
/// field. nodemon runs in development only, so production mode has none.
pub(super) fn config_commands(
    config: &ResolvedConfig,
    dir: &Path,
    package: Option<&PackageJson>,
) -> Vec<(String, String)> {
    if config.production() {
        return Vec::new();
    }
    let start = NodemonStart::new(package, |file| is_project_file(dir, &dir.join(file)));
    let path = dir.join(CONFIG_FILE);
    // nodemon reads `nodemonConfig` only when there is no `nodemon.json`.
    if !is_probed_file(&path) {
        return package
            .and_then(|package| package.inline_tool_config("nodemonConfig"))
            .map(|settings| commands(settings, &start))
            .unwrap_or_default();
    }
    read_project_file(dir, &path)
        .filter(|_| !is_ignored(config, &path))
        .and_then(|source| serde_json::from_str(source.trim_start_matches('\u{FEFF}')).ok())
        .map(|settings: Value| commands(&settings, &start))
        .unwrap_or_default()
}

/// The commands of `settings`. nodemon takes the script from its command line
/// or from `main`, never from a `script` key in the config.
fn commands(settings: &Value, start: &NodemonStart<'_>) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let started = start.started();
    // nodemon selects `exec`, else the `execMap` program of the extension that
    // it starts, else `node`. An empty `exec` counts as no `exec`.
    let exec = settings
        .get("exec")
        .filter(|exec| !exec.is_null() && exec.as_str() != Some(""));
    for script in &started {
        let (name, program) = match (exec, script) {
            (_, Started::OwnProgram | Started::OtherConfig) | (None, Started::StartScript) => {
                continue;
            }
            (Some(exec), _) => ("exec".to_owned(), Some(exec)),
            (None, Started::File(extension)) => settings
                .get("execMap")
                .and_then(|programs| programs.get(extension))
                .map_or_else(
                    || ("node".to_owned(), None),
                    |mapped| (format!("execMap.{extension}"), Some(mapped)),
                ),
        };
        if let Some(command) = start_command(program, settings)
            && !found.iter().any(|(known, _)| *known == name)
        {
            found.push((name, command));
        }
    }
    let loads_config = started
        .iter()
        .any(|script| !matches!(script, Started::OtherConfig));
    let events = settings
        .get("events")
        .filter(|_| loads_config)
        .and_then(Value::as_object);
    for (name, command) in events.into_iter().flatten() {
        if let Some(command) = command.as_str() {
            found.push((format!("events.{name}"), command.to_owned()));
        }
    }
    found
}

/// The program with its arguments. A program in a list replaces `execArgs`, and
/// only `node` gets `nodeArgs`. nodemon fails for `execArgs` as a string.
fn start_command(program: Option<&Value>, settings: &Value) -> Option<String> {
    let list = |key: &str| settings.get(key).and_then(words).unwrap_or_default();
    let exec_args = match settings.get("execArgs") {
        None => String::new(),
        Some(args) => words(args).filter(|_| args.is_array())?,
    };
    let (program, args) = match program {
        None => ("node".to_owned(), exec_args),
        Some(Value::Array(items)) => {
            let (program, args) = items.split_first()?;
            (
                program.as_str()?.to_owned(),
                words(&Value::Array(args.to_vec()))?,
            )
        }
        Some(program) => (program.as_str()?.to_owned(), exec_args),
    };
    let node_args = if program == "node" {
        list("nodeArgs")
    } else {
        String::new()
    };
    let command = without_tokens(&format!("{program} {args} {node_args}"));
    // `node` without an argument names no file and no package.
    (command != "node").then_some(command)
}

/// The nodemon options with a value.
const VALUE_OPTIONS: &[&str] = &[
    "--polling-interval",
    "-P",
    "--watch",
    "-w",
    "--ignore",
    "-i",
    "--delay",
    "-d",
    "--ext",
    "-e",
    "--signal",
    "-s",
];

/// What one `nodemon` command starts.
#[derive(Clone)]
enum Started {
    /// A file with this extension. The extension is empty for a file without
    /// one, and when there is no file.
    File(String),
    /// The `start` script of `package.json`, in place of the `execMap`.
    StartScript,
    /// The program of an `--exec` option.
    OwnProgram,
    /// Another config or directory, so this config has no effect.
    OtherConfig,
}

/// The `nodemon` commands of a package.
struct NodemonStart<'a> {
    package: Option<&'a PackageJson>,
    is_file: Box<dyn Fn(&str) -> bool + 'a>,
}

impl<'a> NodemonStart<'a> {
    fn new(package: Option<&'a PackageJson>, is_file: impl Fn(&str) -> bool + 'a) -> Self {
        Self {
            package,
            is_file: Box::new(is_file),
        }
    }

    /// What each `nodemon` command starts. A package without a `nodemon` script
    /// counts as one command without a file, because a person can run it.
    fn started(&self) -> Vec<Started> {
        let scripts = self.package.and_then(|package| package.scripts.as_ref());
        let mut started = Vec::new();
        for script in scripts.into_iter().flat_map(|scripts| scripts.values()) {
            self.read_script(script, &mut started);
        }
        if started.is_empty() {
            started.push(self.without_file());
        }
        started
    }

    fn read_script(&self, script: &str, started: &mut Vec<Started>) {
        if !script.contains("nodemon") {
            return;
        }
        for segment in split_shell_operators(script) {
            let words = split_words(segment);
            let words: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            let is_nodemon = |word: &&str| word.rsplit('/').next() == Some("nodemon");
            if let Some(at) = words.iter().position(is_nodemon) {
                started.push(self.read_command(&words[at + 1..]));
                continue;
            }
            // `concurrently "nodemon app.js"` holds a command in one word.
            for word in words
                .iter()
                .filter(|word| word.contains(char::is_whitespace) && word.len() < script.len())
            {
                self.read_script(word, started);
            }
        }
    }

    /// Read the arguments of one `nodemon` command. The first file in them is
    /// the script. nodemon reads its options before and after that file, up to
    /// `--`.
    fn read_command(&self, words: &[&str]) -> Started {
        let mut file = None;
        let mut reads_options = true;
        let mut has_program = false;
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            if reads_options {
                match word {
                    "--" => {
                        reads_options = false;
                        continue;
                    }
                    "--exec" | "-x" => {
                        has_program = true;
                        words.next();
                        continue;
                    }
                    "--cwd" => return Started::OtherConfig,
                    "--config" => {
                        if words.next().map(|name| name.trim_start_matches("./"))
                            != Some(CONFIG_FILE)
                        {
                            return Started::OtherConfig;
                        }
                        continue;
                    }
                    _ if VALUE_OPTIONS.contains(&word) => {
                        words.next();
                        continue;
                    }
                    _ => {}
                }
            }
            if file.is_none() && !word.starts_with('-') {
                file = self.file_extension(word);
            }
        }
        if has_program {
            Started::OwnProgram
        } else {
            file.map_or_else(|| self.without_file(), Started::File)
        }
    }

    /// The extension of the script that `word` names, or `None` when it names
    /// no script. nodemon adds `.js` to a name without an extension.
    fn file_extension(&self, word: &str) -> Option<String> {
        if word == "." {
            return Some(String::new());
        }
        let extension = extension_of(word);
        if !extension.is_empty() {
            return Some(extension);
        }
        if (self.is_file)(word) {
            return Some(extension);
        }
        (self.is_file)(&format!("{word}.js")).then(|| "js".to_owned())
    }

    /// What nodemon starts without a file: `main`, else `index.js`, else the
    /// `start` script.
    fn without_file(&self) -> Started {
        if let Some(main) = self.package.and_then(|package| package.main.as_deref()) {
            return Started::File(extension_of(main));
        }
        if (self.is_file)("index.js") {
            return Started::File("js".to_owned());
        }
        let start = self
            .package
            .and_then(|package| package.scripts.as_ref()?.get("start"));
        if start.is_some_and(|start| !start.split(' ').any(|word| word == "nodemon")) {
            return Started::StartScript;
        }
        Started::File(String::new())
    }
}

/// The extension of the last part of a path, or an empty text.
fn extension_of(file: &str) -> String {
    Path::new(file)
        .extension()
        .and_then(|text| text.to_str())
        .unwrap_or_default()
        .to_owned()
}

/// The command without the `{{filename}}` and `{{pwd}}` tokens of nodemon. The
/// command line of nodemon names the file.
fn without_tokens(command: &str) -> String {
    command
        .replace("{{filename}}", "")
        .replace("{{pwd}}", ".")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A command as a string or as a list of words.
fn words(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let items: Option<Vec<&str>> = items.iter().map(Value::as_str).collect();
            items.map(|items| items.join(" "))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(settings: &str, package: &str) -> Vec<(String, String)> {
        let settings: Value = serde_json::from_str(settings).expect("valid JSON");
        let package: PackageJson = serde_json::from_str(package).expect("valid JSON");
        let start = NodemonStart::new(Some(&package), |file| file == "server.js");
        commands(&settings, &start)
    }

    fn pair(name: &str, command: &str) -> (String, String) {
        (name.to_owned(), command.to_owned())
    }

    #[test]
    fn reads_the_program_and_the_event_commands() {
        for (settings, expected) in [
            (r#"{ "exec": "ts-node ./app.ts" }"#, "ts-node ./app.ts"),
            (r#"{ "exec": "tsc && node {{filename}}" }"#, "tsc && node"),
            (
                r#"{ "exec": "node", "execArgs": ["-r", "a"], "nodeArgs": ["-r", "./b.js"] }"#,
                "node -r a -r ./b.js",
            ),
            (
                r#"{ "exec": ["tsx", "app.ts"], "execArgs": ["x"] }"#,
                "tsx app.ts",
            ),
        ] {
            assert_eq!(
                found(settings, "{}"),
                [pair("exec", expected)],
                "{settings}"
            );
        }
        assert_eq!(
            found(r#"{ "events": { "restart": "node notify.js" } }"#, "{}"),
            [pair("events.restart", "node notify.js")]
        );
        // nodemon ignores `script` in the config.
        assert!(found(r#"{ "script": "dead.js", "watch": ["src"] }"#, "{}").is_empty());
    }

    #[test]
    fn exec_map_counts_for_the_extension_that_nodemon_starts() {
        let map = r#"{ "execMap": { "ts": "ts-node --files", "py": "python" } }"#;
        let expected = [pair("execMap.ts", "ts-node --files")];
        let script = r#"{ "main": "index.js", "scripts": { "dev": "nodemon src/app.ts" } }"#;
        assert_eq!(found(map, script), expected);
        assert_eq!(found(map, r#"{ "main": "app.ts" }"#), expected);
        for command in [
            "nodemon -- app.ts",
            "nodemon --config ./nodemon.json app.ts",
            "concurrently \\\"nodemon app.ts\\\" \\\"tsc -w\\\"",
        ] {
            let package = format!(r#"{{ "scripts": {{ "dev": "{command}" }} }}"#);
            assert_eq!(found(map, &package), expected, "{command}");
        }
        for package in [
            r#"{ "main": "index.js" }"#,
            r#"{ "scripts": { "dev": "nodemon app.js test.ts" } }"#,
            r#"{ "scripts": { "dev": "nodemon --watch a.ts app.js && tsc x.ts" } }"#,
            r#"{ "scripts": { "dev": "nodemon --exec node src/app.ts" } }"#,
            r#"{ "scripts": { "dev": "nodemon src/app.ts --exec node" } }"#,
            r#"{ "scripts": { "dev": "nodemon src/app.ts --config other.json" } }"#,
            r#"{ "scripts": { "dev": "nodemon --watch \"src/a b.ts\" app.js" } }"#,
            r#"{ "scripts": { "dev": "nodemon server" } }"#,
        ] {
            assert!(found(map, package).is_empty(), "{package}");
        }
    }

    #[test]
    fn only_node_gets_the_node_arguments() {
        let main = r#"{ "main": "app.ts" }"#;
        assert_eq!(
            found(
                r#"{ "execMap": { "ts": "tsx" }, "nodeArgs": ["-r", "./dead.js"] }"#,
                main
            ),
            [pair("execMap.ts", "tsx")]
        );
        assert_eq!(
            found(
                r#"{ "exec": ["node", "--trace-warnings"], "nodeArgs": ["-r", "./a.js"] }"#,
                main
            ),
            [pair("exec", "node --trace-warnings -r ./a.js")]
        );
        assert_eq!(
            found(r#"{ "execArgs": ["-r", "./a.js"] }"#, main),
            [pair("node", "node -r ./a.js")]
        );
    }

    #[test]
    fn a_missing_file_gives_no_js_extension() {
        let map = r#"{ "execMap": { "js": "tsx" } }"#;
        for package in [
            "{}",
            r#"{ "main": "index" }"#,
            r#"{ "scripts": { "start": "node real.js", "dev": "nodemon" } }"#,
            r#"{ "scripts": { "dev": "nodemon ." } }"#,
        ] {
            assert!(found(map, package).is_empty(), "{package}");
        }
        let server = r#"{ "scripts": { "dev": "nodemon server" } }"#;
        assert_eq!(found(map, server), [pair("execMap.js", "tsx")]);
    }

    #[test]
    fn a_command_with_another_config_does_not_run_the_events() {
        let events = r#"{ "exec": "tsx a.ts", "events": { "restart": "node notify.js" } }"#;
        let run = |command: &str| {
            let package = format!(r#"{{ "scripts": {{ "dev": "{command}" }} }}"#);
            found(events, &package)
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };
        assert_eq!(run("nodemon a.ts"), ["exec", "events.restart"]);
        assert_eq!(run("nodemon -x node a.ts"), ["events.restart"]);
        assert!(run("nodemon --config other.json").is_empty());
    }

    #[test]
    fn an_empty_exec_and_wrong_arguments_give_no_program() {
        let main = r#"{ "main": "app.ts" }"#;
        for exec in [r#""""#, "null"] {
            let settings = format!(r#"{{ "exec": {exec}, "execMap": {{ "ts": "tsx" }} }}"#);
            assert_eq!(found(&settings, main), [pair("execMap.ts", "tsx")]);
        }
        let settings = r#"{ "exec": "ts-node", "execArgs": "./dead.ts" }"#;
        assert!(found(settings, main).is_empty());
    }
}
