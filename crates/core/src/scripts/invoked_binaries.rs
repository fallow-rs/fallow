//! The binaries that a command runs, for the `unlisted-binary` check.

use super::{ScriptCatalog, mentions_directory_change, parse_script_with_catalog, shell};

impl ScriptCatalog {
    /// A catalog with the script names of one package and without their
    /// bodies. A call of a script then adds no command, so a binary belongs
    /// only to the script that names it.
    #[must_use]
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a String>) -> Self {
        let mut catalog = Self::default();
        catalog
            .declared_mut()
            .names
            .extend(names.into_iter().cloned());
        catalog
    }
}

/// Arguments with which a package manager runs a command in another package.
const PACKAGE_SELECTORS: &[&str] = &[
    "--filter",
    "-F",
    "--dir",
    "-C",
    "--cwd",
    "--prefix",
    "--workspace",
    "-w",
    "workspace",
    "--recursive",
    "-r",
    "--workspaces",
    "-ws",
    "workspaces",
];

/// The script names that a command can call.
#[derive(Debug, Default)]
pub struct CallableScripts {
    /// The scripts of the package that owns the command.
    pub package: ScriptCatalog,
    /// The scripts of all packages of the project.
    pub project: ScriptCatalog,
}

impl CallableScripts {
    /// The scripts for the commands of `script`. A command that a `cd` or a
    /// package selection moves to another package calls the scripts of that
    /// package. This check does not resolve the package, so the scripts of each
    /// package count.
    fn of_script(&self, script: &str) -> &ScriptCatalog {
        let selects_package = || {
            script.split_whitespace().any(|word| {
                let name = word.split_once('=').map_or(word, |(name, _)| name);
                PACKAGE_SELECTORS.contains(&name)
            })
        };
        if mentions_directory_change(script) || selects_package() {
            &self.project
        } else {
            &self.package
        }
    }
}

/// The binary names that the commands of one script body run, after
/// environment, package-manager and wrapper prefixes. It leaves out a command
/// that a package manager downloads (`npx`), a shell builtin (`:`, `shift`),
/// and a script of `scripts` that a wrapper calls by its name.
#[must_use]
pub fn called_binaries(script: &str, scripts: &CallableScripts) -> Vec<String> {
    let catalog = scripts.of_script(script);
    let mut binaries = Vec::new();
    for segment in shell::split_shell_operators(script) {
        if shell::downloads_its_command(segment) || shell::runs_posix_builtin(segment) {
            continue;
        }
        for command in parse_script_with_catalog(segment, catalog) {
            if !command.binary.is_empty() && !binaries.contains(&command.binary) {
                binaries.push(command.binary);
            }
        }
    }
    binaries
}

/// [`called_binaries`] of a project without scripts.
#[cfg(test)]
pub(super) fn script_binaries(script: &str) -> Vec<String> {
    called_binaries(script, &CallableScripts::default())
}
