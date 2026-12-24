//! The directory in which each command of a script with a `cd` runs.
//!
//! `cd app && node build.js` runs `app/build.js`. Fallow follows a `cd` only in
//! a plain list: commands that `&&` joins, and nothing else. There, a command
//! runs only when each `cd` before it succeeded, so its directory is certain.
//!
//! Any other form in the script (`;`, a pipe, a group, a subshell, `||`, `&`, a
//! substitution, a nested command with a `cd`, `cd "$DIR"`) makes the paths of
//! the whole script resolve as if it had no `cd`. Fallow does not simulate a
//! shell: a wrong directory reports a used file as unused, and the start
//! directory does not.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::workspace_selection::{join_dir, relative_dir};
use super::{ParsedScript, RunLocation, ScriptCatalog, rebase_location_slice, shell};
use crate::discover::project_read;

/// Words that change the directory of a shell, or that run text which can.
const DIRECTORY_CHANGERS: &[&str] = &["cd", "chdir", "pushd", "popd", "eval", "source"];

/// Words that start, continue or end a compound command or a group.
const COMPOUND_WORDS: &[&str] = &[
    "if", "then", "elif", "else", "fi", "for", "while", "until", "select", "do", "done", "case",
    "esac", "function", "time", "{", "}", "!",
];

/// Characters of a subshell, a function, a substitution or a second line.
const NOT_PLAIN: &[char] = &['(', ')', '`', '\n', '\r'];

/// Characters that make a `cd` target a dynamic or an escaped word. `%` is
/// the variable form of `cmd.exe`.
const DYNAMIC_TARGET: &[char] = &['$', '*', '?', '[', '{', '\\', '%'];

/// A command of a plain list and the directory in which it runs.
#[derive(Debug, PartialEq, Eq)]
pub struct LocatedCommand<'a> {
    pub text: &'a str,
    /// The directory relative to the one in which the script starts. Empty
    /// for that directory.
    pub dir: String,
}

/// The commands of `script`, which starts in `package_dir`, when it is a plain
/// list with a `cd` that Fallow follows. No `cd` leaves `package_dir`.
pub(super) fn locate_in_package<'a>(
    script: &'a str,
    package_dir: &Path,
) -> Option<Vec<LocatedCommand<'a>>> {
    let root = project_read::canonicalize_cached(package_dir)?;
    locate(script, &|dir| {
        join_dir("", dir).is_some_and(|dir| is_real_dir(&root, &dir))
    })
}

/// Whether `dir` is a directory below the canonical `root`, with no symbolic
/// link on the way. After `cd link`, a `..` in a file argument leads out of the
/// target of the link, and a `..` in the next `cd` does not.
fn is_real_dir(root: &Path, dir: &str) -> bool {
    let path = root.join(dir);
    project_read::is_probed_dir(&path)
        && project_read::canonicalize_cached(&path).is_some_and(|real| real == path)
}

/// Whether `text` holds a word that changes the directory of a shell, also in
/// a nested command.
pub fn mentions_directory_change(text: &str) -> bool {
    directory_changers(text).next().is_some()
}

fn directory_changers(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '_' | '-' | '.' | '/'))
        .filter(|word| DIRECTORY_CHANGERS.contains(word))
}

/// The commands of `script` when it is a plain list with a `cd`, and each `cd`
/// enters a directory for which `is_dir` is true. `is_dir` gets the directory
/// relative to the start of the script.
fn locate<'a>(script: &'a str, is_dir: &dyn Fn(&str) -> bool) -> Option<Vec<LocatedCommand<'a>>> {
    let changers = directory_changers(script).count();
    if changers == 0 || script.contains(NOT_PLAIN) {
        return None;
    }
    let texts: Vec<&str> = shell::split_shell_operators(script);
    if texts.join("&&") != script {
        return None;
    }
    let mut dir = String::new();
    let mut followed = 0;
    let mut commands = Vec::with_capacity(texts.len());
    for text in texts {
        let words = shell::split_words(text);
        let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
        if is_compound(&tokens) || is_sourced(&tokens) {
            return None;
        }
        commands.push(LocatedCommand {
            text,
            dir: dir.clone(),
        });
        if tokens.first() == Some(&"cd") {
            dir = enter(&dir, &cd_target(text, &words)?)
                .filter(|dir| dir.is_empty() || is_dir(dir))?;
            followed += 1;
        }
    }
    // Another mention can be a `cd` that Fallow does not read as one.
    (followed == changers).then_some(commands)
}

fn is_compound(tokens: &[&str]) -> bool {
    tokens
        .first()
        .is_some_and(|first| COMPOUND_WORDS.contains(first))
        || tokens.iter().any(|token| matches!(*token, "{" | "}"))
}

/// Whether the command is `. script.sh`, which runs a file in the same shell.
fn is_sourced(tokens: &[&str]) -> bool {
    tokens
        .iter()
        .find(|token| !token.contains('=') && !matches!(**token, "command" | "builtin"))
        == Some(&".")
}

/// The directory after `cd <target>` in `dir`, relative to the start of the
/// script. A `..` after a name is refused, because the shell checks that name
/// too.
fn enter(dir: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    let mut has_name = false;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." if has_name => return None,
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            part => {
                has_name = part != "..";
                parts.push(part);
            }
        }
    }
    Some(parts.join("/"))
}

/// The target of the command `cd <target>`. `None` for a target that is not
/// one literal relative directory, and for an option.
fn cd_target(text: &str, words: &[shell::ShellWord<'_>]) -> Option<String> {
    let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
    let word = words.get(1)?;
    let raw = &text[word.start..word.end];
    let rest = tokens.get(2..)?;
    let ends_command = if rest.is_empty() {
        // `split_words` stops at a word that it cannot read.
        text[word.end..].trim().is_empty()
    } else {
        shell::redirection_tokens(rest).is_some()
    };
    let target = word.value.as_ref();
    let is_literal = !target.is_empty()
        && !raw.contains(DYNAMIC_TARGET)
        && !target.starts_with(['/', '~', '-', '>', '<', '#']);
    (ends_command && is_literal).then(|| target.to_string())
}

impl RunLocation {
    /// The catalog for a quoted command that runs at this location, as in
    /// `pnpm -C lib exec sh -c "npm run gen"`. A selection of more than one
    /// directory keeps `catalog`.
    pub(super) fn inner_catalog<'c>(&self, catalog: &'c ScriptCatalog) -> Cow<'c, ScriptCatalog> {
        match self.base_dirs(catalog).as_deref() {
            Some([dir]) => catalog.in_dir(dir),
            _ => Cow::Borrowed(catalog),
        }
    }
}

/// Parse commands that run in `dir` with `parse`, which gets the catalog of
/// that directory and adds paths relative to it.
pub(super) fn parse_in_dir(
    dir: &str,
    catalog: &ScriptCatalog,
    out: &mut ParsedScript,
    parse: impl FnOnce(&mut ParsedScript),
) {
    let start = out.commands.len();
    let extra_start = out.extra_bin_paths.len();
    parse(out);
    if !dir.is_empty() {
        let location = RunLocation::Directory(dir.to_string());
        rebase_location_slice(out, start, extra_start, &location, catalog);
    }
}

/// The current directory of a catalog, and the package whose scripts it holds.
///
/// A package manager runs a script in the directory of its package, also when
/// the command that calls it runs in a subdirectory. So the two directories
/// are separate: [`ScriptCatalog::base_dir`] is the one of the commands, and
/// [`ScriptCatalog::scripts_dir`] leads from there to the package.
impl ScriptCatalog {
    /// Call `read` with each command of `script` and the catalog of its
    /// directory. `false`, without a call, when `script` is not a plain list
    /// with a `cd` that Fallow follows.
    pub fn read_plain_list(
        &self,
        script: &str,
        mut read: impl FnMut(&LocatedCommand<'_>, &Self),
    ) -> bool {
        let Some(commands) = self.locate(script) else {
            return false;
        };
        let mut catalogs: FxHashMap<&str, Cow<'_, Self>> = FxHashMap::default();
        for command in &commands {
            let catalog = catalogs
                .entry(&command.dir)
                .or_insert_with(|| self.in_dir(&command.dir));
            read(command, catalog);
        }
        true
    }

    fn locate<'a>(&self, script: &'a str) -> Option<Vec<LocatedCommand<'a>>> {
        if self.ignores_cd {
            return None;
        }
        let root = self.workspaces.as_deref()?.shell_helpers().project_root()?;
        locate(script, &|dir| {
            join_dir(&self.base_dir, dir).is_some_and(|dir| is_real_dir(root, &dir))
        })
    }

    /// The catalog for the parts of `script`, which is not a plain list. When
    /// it can change its directory, no nested command follows a `cd`.
    #[must_use]
    pub fn within(&self, script: &str) -> Cow<'_, Self> {
        if self.ignores_cd || !mentions_directory_change(script) {
            return Cow::Borrowed(self);
        }
        Cow::Owned(self.clone().without_cd())
    }

    /// This catalog for commands whose paths resolve as if they had no `cd`.
    #[must_use]
    pub(super) fn without_cd(self) -> Self {
        Self {
            ignores_cd: true,
            ..self
        }
    }

    /// The catalog for the commands that run in `dir`, relative to the
    /// commands of this catalog. It holds the scripts of the nearest package
    /// at or above that directory, as the package managers select it.
    #[must_use]
    pub fn in_dir(&self, dir: &str) -> Cow<'_, Self> {
        let base_dir = match dir {
            "" | "." => None,
            dir => join_dir(&self.base_dir, dir),
        };
        let Some(base_dir) = base_dir else {
            return Cow::Borrowed(self);
        };
        let own = self.package_of_scripts();
        let (catalog, package) = match self.nearest_manifest_dir(&base_dir) {
            Some(package) if own.as_deref() != Some(&package) => {
                (self.catalog_of_dir(&package), package)
            }
            _ => (self.clone(), own.unwrap_or_default()),
        };
        Cow::Owned(Self {
            scripts_dir: steps_between(&base_dir, &package),
            base_dir,
            ..catalog
        })
    }

    /// The catalog for the body of a script of this catalog, which runs in the
    /// directory of its package. [`Self::scripts_dir`] leads to it.
    #[must_use]
    pub fn at_scripts(&self) -> Cow<'_, Self> {
        if self.scripts_dir.is_empty() {
            return Cow::Borrowed(self);
        }
        Cow::Owned(Self {
            base_dir: self.package_of_scripts().unwrap_or_default(),
            scripts_dir: String::new(),
            ..self.clone()
        })
    }

    /// The directory of the package whose scripts this catalog holds, relative
    /// to the directory of the commands. Empty when both are the same.
    #[must_use]
    pub fn scripts_dir(&self) -> &str {
        &self.scripts_dir
    }

    /// The directory of the package whose scripts this catalog holds, relative
    /// to the project root.
    pub(super) fn package_of_scripts(&self) -> Option<String> {
        join_dir(&self.base_dir, &self.scripts_dir)
    }

    /// Whether the package whose scripts this catalog holds is the root package
    /// or a workspace package.
    pub(super) fn is_in_workspace(&self) -> bool {
        self.workspaces
            .as_deref()
            .zip(self.package_of_scripts())
            .is_some_and(|(workspaces, dir)| workspaces.find_dir(&dir).is_some())
    }

    /// The nearest directory at or above `dir` with a `package.json`.
    fn nearest_manifest_dir(&self, dir: &str) -> Option<String> {
        let workspaces = self.workspaces.as_deref()?;
        let root = workspaces.shell_helpers().project_root();
        let mut dir = PathBuf::from(dir);
        loop {
            let name = dir.to_string_lossy();
            let has_manifest = workspaces.find_dir(&name).is_some()
                || root.is_some_and(|root| {
                    project_read::is_probed_file(&root.join(&dir).join("package.json"))
                });
            if has_manifest {
                return Some(name.into_owned());
            }
            if !dir.pop() {
                return None;
            }
        }
    }

    /// The catalog of the package in `dir`, relative to the project root. It
    /// can be a package that is not in the workspace.
    fn catalog_of_dir(&self, dir: &str) -> Self {
        let workspaces = self.workspaces.as_deref();
        if let Some(package) = workspaces.and_then(|workspaces| workspaces.find_dir(dir)) {
            return self.package_catalog(package);
        }
        let scripts = workspaces
            .and_then(|workspaces| workspaces.shell_helpers().project_root())
            .and_then(|root| project_read::package_json(root, &root.join(dir)))
            .and_then(|package| package.scripts)
            .unwrap_or_default();
        Self {
            workspaces: self.workspaces.as_ref().map(Arc::clone),
            base_dir: dir.to_string(),
            ignores_cd: self.ignores_cd,
            expansion_budget: self.expansion_budget.clone(),
            ..Self::from_scripts(&scripts)
        }
    }
}

/// [`relative_dir`] with an empty path for the same directory.
fn steps_between(from: &str, to: &str) -> String {
    let steps = relative_dir(from, to);
    if steps == "." { String::new() } else { steps }
}

#[cfg(test)]
#[path = "working_dir_tests.rs"]
mod tests;
