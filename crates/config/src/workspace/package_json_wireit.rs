//! The `wireit` key of a `package.json`.

use std::borrow::Cow;

use serde_json::Value;

use super::{PackageJson, StdHashMap};

impl PackageJson {
    /// The command that wireit runs for one entry of the `wireit` object.
    ///
    /// `script` is the `scripts` entry with the same name. An entry without one
    /// runs as a dependency of another entry. wireit stops with an error for an
    /// entry whose script does not call wireit, so that command never runs. An
    /// entry with only `dependencies` or `files` has no command.
    #[must_use]
    pub fn wireit_command<'a>(entry: &'a Value, script: Option<&str>) -> Option<&'a str> {
        // The forms that wireit accepts. The last one is `../node_modules/.bin/wireit`,
        // with `\` and `.cmd` on Windows.
        let runs = |script: &str| {
            let path = script.trim_end_matches(".cmd").replace('\\', "/");
            matches!(script, "wireit" | "yarn run -TB wireit")
                || (path.starts_with("../")
                    && path.trim_start_matches("../") == "node_modules/.bin/wireit")
        };
        if script.is_some_and(|script| !runs(script)) {
            return None;
        }
        entry.get("command")?.as_str()
    }

    /// The name and the command of each `wireit` entry that runs one.
    pub fn wireit_commands(&self) -> impl Iterator<Item = (&str, &str)> {
        self.inline_tool_config("wireit")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, entry)| {
                let script = self.scripts.as_ref().and_then(|scripts| scripts.get(name));
                Some((
                    name.as_str(),
                    Self::wireit_command(entry, script.map(String::as_str))?,
                ))
            })
    }

    /// The `scripts`, where a script that calls wireit has the command that
    /// wireit runs for it. A `wireit` entry without a script is also in the map.
    #[must_use]
    pub fn run_commands(&self) -> Option<Cow<'_, StdHashMap<String, String>>> {
        let mut commands = self.wireit_commands().peekable();
        if commands.peek().is_none() {
            return self.scripts.as_ref().map(Cow::Borrowed);
        }
        let mut scripts = self.scripts.clone().unwrap_or_default();
        scripts.extend(commands.map(|(name, command)| (name.to_owned(), command.to_owned())));
        Some(Cow::Owned(scripts))
    }
}
