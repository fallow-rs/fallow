//! The directory in which each command of a script with a `cd` runs.
//!
//! `cd app && node build.js` runs `app/build.js`. Fallow follows a `cd` only in
//! a plain list: commands that `&&` joins, and nothing else. There, a command
//! runs only when each `cd` before it succeeded, so its directory is certain.
//!
//! A quoted command (`concurrently "cd app && node a.js"`, `sh -c "cd app"`) runs
//! in a shell of its own. Its `cd` moves only the commands in the same quotes, so
//! the quoted command is a script of its own here.
//!
//! Any other form in the script (`;`, a pipe, a group, a subshell, `||`, `&`, a
//! substitution, `eval`, `cd "$DIR"`) makes the paths of the whole script resolve
//! as if it had no `cd`. Fallow does not simulate a
//! shell: a wrong directory reports a used file as unused, and the start
//! directory does not.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::shell_helpers::{HelperBase, has_known_parent};
use super::workspace_selection::{PackageSelector, WorkspacePackage, join_dir, relative_dir};
use super::{
    ParsedScript, RunLocation, ScriptAnalysis, ScriptCatalog, inline_commands, invoked_command,
    rebase_location_slice, shell,
};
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
    locate(
        script,
        &ScriptCatalog::default(),
        &|dir| match join_dir("", dir) {
            Some(dir) if is_real_dir(&root, &dir) => Target::Project,
            _ => Target::Unknown,
        },
    )
}

/// The directory of each command of `script`, which starts in `start`, when
/// it is a plain list with a `cd` that Fallow follows. The directories are
/// relative to the project root `root`.
pub fn followed_dirs(script: &str, root: &Path, start: &str) -> Option<Vec<String>> {
    let root = project_read::canonicalize_cached(root)?;
    let commands = locate(
        script,
        &ScriptCatalog::default(),
        &|dir| match join_dir(start, dir) {
            Some(dir) if is_real_dir(&root, &dir) => Target::Project,
            _ => Target::Unknown,
        },
    )?;
    commands
        .iter()
        .map(|command| join_dir(start, &command.dir))
        .collect()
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

/// How many words of [`directory_changers`] the quoted commands of a command
/// hold. A child shell runs each of them, so they do not move the caller.
fn child_shell_changers(tokens: &[&str], catalog: &ScriptCatalog) -> usize {
    let Some(invoked) = invoked_command(tokens, 0, catalog) else {
        return 0;
    };
    let (binary, args) = (tokens[invoked.index], &tokens[invoked.index + 1..]);
    inline_commands(binary, args, catalog).map_or(0, |inline| {
        let changers = |command: &&str| directory_changers(command).count();
        inline.commands.iter().map(changers).sum()
    })
}

/// Whether the shell that runs `script` can change its own directory.
fn changes_own_directory(script: &str, catalog: &ScriptCatalog) -> bool {
    let changers = directory_changers(script).count();
    if changers == 0 {
        return false;
    }
    let in_child_shells: usize = shell::split_shell_operators(script)
        .into_iter()
        .map(|text| {
            let words = shell::split_words(text);
            let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            child_shell_changers(&tokens, catalog)
        })
        .sum();
    changers != in_child_shells
}

/// The directory that a `cd` enters.
#[derive(PartialEq, Eq)]
enum Target {
    Project,
    /// A directory outside the project. No later `cd` leads back. The value is
    /// a short path from the start of the script to a directory outside.
    Outside(String),
    /// The script then resolves as if it had no `cd`.
    Unknown,
}

/// The commands of `script` when it is a plain list with a `cd`, and `target`
/// knows the directory that each `cd` enters. `target` gets the directory
/// relative to the start of the script.
fn locate<'a>(
    script: &'a str,
    catalog: &ScriptCatalog,
    target: &dyn Fn(&str) -> Target,
) -> Option<Vec<LocatedCommand<'a>>> {
    let changers = directory_changers(script).count();
    if changers == 0 || script.contains(NOT_PLAIN) {
        return None;
    }
    let texts: Vec<&str> = shell::split_shell_operators(script);
    if texts.join("&&") != script {
        return None;
    }
    let mut dir = String::new();
    let mut is_outside = false;
    let mut followed = 0;
    let mut in_child_shells = 0;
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
            let entered = enter(&dir, &cd_target(text, &words)?)?;
            // Outside the project, each command has the same short path. The
            // length of a `cd ..` chain would else count for each command.
            if !is_outside {
                match target(&entered) {
                    Target::Unknown if !entered.is_empty() => return None,
                    Target::Outside(path) => {
                        is_outside = true;
                        dir = path;
                    }
                    Target::Project | Target::Unknown => dir = entered,
                }
            }
            followed += 1;
        } else {
            in_child_shells += child_shell_changers(&tokens, catalog);
        }
    }
    // Another mention can be a `cd` that Fallow does not read as one.
    (followed > 0 && followed + in_child_shells == changers).then_some(commands)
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

/// Join a path argument to the directory a command runs in
/// (`packages/web` and `./src/a.ts` give `packages/web/src/a.ts`).
#[must_use]
pub fn rebase_path(dir: &str, path: &str) -> String {
    let dir = dir.trim_end_matches('/');
    let path = path.trim_start_matches("./");
    match dir.trim_start_matches("./") {
        "" | "." => path.to_string(),
        _ => format!("{dir}/{path}"),
    }
}

impl ScriptAnalysis {
    /// The analysis of commands that run in `dir`, with each path relative to
    /// the directory in which `dir` starts.
    #[must_use]
    pub fn rebased(mut self, dir: &str) -> Self {
        if dir.is_empty() {
            return self;
        }
        let paths = [
            &mut self.config_files,
            &mut self.entry_files,
            &mut self.test_entry_files,
            &mut self.module_entry_files,
        ];
        let configs = self.binary_config_files.iter_mut();
        for path in paths
            .into_iter()
            .flatten()
            .chain(configs.map(|config| &mut config.path))
        {
            *path = rebase_path(dir, path);
        }
        self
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
        // After a `cd` out of the project, a path of a command file names no
        // project file, also when a file below the start directory has that path.
        let start = match &self.helper_base {
            HelperBase::Directory(start) => Some(root.join(start)),
            HelperBase::Package | HelperBase::Unknown => None,
        };
        // `cd ..` from a symbolic link enters the parent of its target.
        let can_climb = start.as_deref().is_none_or(|start| {
            project_read::canonicalize_cached(start)
                .is_none_or(|real| has_known_parent(start, &real))
        });
        locate(script, self, &|dir| match join_dir(&self.base_dir, dir) {
            _ if !can_climb && dir.split('/').next() == Some("..") => Target::Unknown,
            Some(dir) if is_real_dir(root, &dir) => Target::Project,
            None if start.is_some() => {
                let depth = Path::new(&self.base_dir).components().count();
                Target::Outside(vec![".."; depth + 1].join("/"))
            }
            _ => Target::Unknown,
        })
    }

    /// The catalog for the parts of `script`, which is not a plain list. When
    /// its shell can change its directory, no quoted command follows a `cd`.
    #[must_use]
    pub fn within(&self, script: &str) -> Cow<'_, Self> {
        if self.ignores_cd || !changes_own_directory(script, self) {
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
            helper_base: HelperBase::Package,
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

    /// The workspace packages that `selectors` select for a command in the
    /// directory of this catalog. Empty without workspace packages.
    pub(super) fn selected_packages(
        &self,
        selectors: &[PackageSelector],
    ) -> Vec<&WorkspacePackage> {
        self.workspaces.as_deref().map_or_default(|workspaces| {
            let package_dir = self.package_of_scripts().unwrap_or_default();
            workspaces.select(selectors, &self.base_dir, &package_dir)
        })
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
