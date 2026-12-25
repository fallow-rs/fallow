//! Commands that a tool config runs: the Nx `run-commands` targets of
//! `project.json`, the `run.tasks` of a Vite+ config and the command fields of
//! a Vercel config.

#![expect(
    clippy::disallowed_types,
    reason = "joins the std HashMap of package.json scripts"
)]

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
) -> HashMap<String, String> {
    let production = config.production();
    let nx_targets: HashMap<String, String> =
        crate::discover::project_read::read_project_file(dir, &dir.join("project.json"))
            .map(|source| {
                super::nx_targets::run_commands_scripts(&source, project_root)
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
    let vp_tasks: HashMap<String, String> =
        super::vite_plus::task_commands(dir).into_iter().collect();
    let keep = |tasks: HashMap<String, String>| {
        if production {
            super::filter_production_scripts(&tasks)
        } else {
            tasks
        }
    };
    let prefixed = |prefix: &'static str| {
        move |(name, command): (String, String)| (format!("{prefix}\0{name}"), command)
    };
    keep(nx_targets)
        .into_iter()
        .map(prefixed("nx"))
        .chain(keep(vp_tasks).into_iter().map(prefixed("vp")))
        .chain(
            vercel_commands::config_commands(config, dir)
                .into_iter()
                .map(prefixed("vercel")),
        )
        .collect()
}
