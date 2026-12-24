//! The binaries that a command runs, for the `unlisted-binary` check.

use super::{ScriptCatalog, parse_script_with_catalog, shell};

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

/// The binary names that the commands of one script body run, after
/// environment, package-manager and wrapper prefixes. It leaves out a command
/// that a package manager downloads (`npx`), a shell builtin (`:`, `shift`),
/// and a script of `script_names` that a wrapper calls by its name.
#[must_use]
pub fn called_binaries(script: &str, script_names: &ScriptCatalog) -> Vec<String> {
    let mut binaries = Vec::new();
    for segment in shell::split_shell_operators(script) {
        if shell::downloads_its_command(segment) || shell::runs_posix_builtin(segment) {
            continue;
        }
        for command in parse_script_with_catalog(segment, script_names) {
            if !command.binary.is_empty() && !binaries.contains(&command.binary) {
                binaries.push(command.binary);
            }
        }
    }
    binaries
}

/// [`called_binaries`] of a package without scripts.
#[cfg(test)]
pub(super) fn script_binaries(script: &str) -> Vec<String> {
    called_binaries(script, &ScriptCatalog::default())
}
