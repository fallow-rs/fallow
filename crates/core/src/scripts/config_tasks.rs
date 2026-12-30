//! Commands that a tool config runs: the Nx `run-commands` targets of
//! `project.json`, the `run.tasks` of a Vite+ config, the command fields of a
//! Vercel config, the commands of a nodemon config, the apps of a PM2 config and
//! the commands of the `wireit` key of `package.json`.

#![expect(
    clippy::disallowed_types,
    reason = "joins the std HashMap of package.json scripts"
)]

#[path = "nodemon_commands.rs"]
mod nodemon_commands;
#[path = "pm2_commands.rs"]
mod pm2_commands;
#[path = "vercel_commands.rs"]
mod vercel_commands;

use std::collections::HashMap;
use std::path::Path;

/// The config commands of the package in `dir`. The key of a command is the
/// tool, a NUL character and the name of the target, task or field. No
/// `package.json` script has such a name, so no script is replaced.
/// `project_root` is the package directory relative to the project root.
/// Production mode keeps only the tasks with a production script name, and
/// the Vercel commands of a deployment.
#[must_use]
pub fn config_task_scripts(
    config: &fallow_config::ResolvedConfig,
    dir: &Path,
    project_root: &str,
    package: Option<&fallow_config::PackageJson>,
) -> HashMap<String, String> {
    let production = config.production();
    let nx_targets: HashMap<String, String> =
        crate::discover::project_read::read_project_file(dir, &dir.join("project.json"))
            .map_or_default(|source| {
                super::nx_targets::run_commands_scripts(&source, project_root)
                    .into_iter()
                    .collect()
            });
    let vp_tasks = super::vite_plus::task_commands(dir);
    let is_kept = |(name, _): &(String, String)| !production || super::is_production_script(name);
    let prefixed = |prefix: &'static str| {
        move |(name, command): (String, String)| (format!("{prefix}\0{name}"), command)
    };
    let seed = package
        .and_then(|pkg| pkg.inline_tool_config("prisma"))
        .and_then(|settings| settings.get("seed"))
        .and_then(serde_json::Value::as_str);
    let commands = nx_targets
        .into_iter()
        .filter(is_kept)
        .map(prefixed("nx"))
        .chain(seed.map(|command| ("prisma\0seed".to_owned(), command.to_owned())))
        .chain(
            wireit_commands(package)
                .into_iter()
                .filter(is_kept)
                .map(prefixed("wireit")),
        )
        .chain(vp_tasks.into_iter().filter(is_kept).map(prefixed("vp")))
        .chain(
            vercel_commands::config_commands(config, dir)
                .into_iter()
                .map(prefixed("vercel")),
        )
        .chain(
            nodemon_commands::config_commands(config, dir, package)
                .into_iter()
                .map(prefixed("nodemon")),
        )
        .chain(
            pm2_commands::config_commands(config, dir)
                .into_iter()
                .map(prefixed("pm2")),
        );
    let mut scripts = HashMap::new();
    for (mut name, command) in commands {
        // A config can give more than one command for a name.
        while scripts.get(&name).is_some_and(|other| *other != command) {
            name.push('\0');
        }
        scripts.insert(name, command);
    }
    scripts
}

/// The commands of the `wireit` key, each with the name of its entry.
fn wireit_commands(package: Option<&fallow_config::PackageJson>) -> HashMap<String, String> {
    package
        .into_iter()
        .flat_map(fallow_config::PackageJson::wireit_commands)
        .map(|(name, command)| (name.to_owned(), command.to_owned()))
        .collect()
}

/// Whether `ignorePatterns` excludes the config at `path`.
fn is_ignored(config: &fallow_config::ResolvedConfig, path: &Path) -> bool {
    path.strip_prefix(&config.root)
        .is_ok_and(|relative| config.ignore_patterns.is_match(relative))
}
