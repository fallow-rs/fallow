//! Project-local shell helpers that a script command runs.
//!
//! `bash scripts/build.sh` and `./scripts/release.sh` run the commands of a
//! file. Fallow reads such a file without running it and analyzes each of its
//! commands like a command of the caller: the commands credit the packages
//! that they invoke and seed the files that they run as entries.
//!
//! A helper path resolves in the directory where the command runs: the
//! package directory for a package script, or the `working-directory` of a CI
//! step. The helper must stay inside the project root after symlinks resolve,
//! and must not be in `node_modules`. A helper that runs another helper is
//! followed up to [`MAX_SCRIPT_INDIRECTION_DEPTH`] levels, and a helper on the
//! current path is not read again. One analysis reads at most
//! [`MAX_HELPER_FILES`] helpers of at most [`MAX_HELPER_BYTES`] each, and reads
//! each helper once. The hooks of each package are an analysis of their own.
//!
//! The commands of a helper run in the directory of the caller. A `cd` to a
//! literal relative directory or to the helper directory
//! (`cd "$(dirname "$0")/.."`) moves that directory. After any other
//! directory change, the remaining commands of the helper credit packages
//! only, because their paths are relative to an unknown directory.

use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;

use super::workspace_selection::{join_dir, relative_dir};
use super::{
    MAX_SCRIPT_INDIRECTION_DEPTH, ParsedScript, ScriptAnalysis, ScriptCommand,
    ScriptCommandContext, accumulate_parsed_commands, bin_paths, could_be_file_path,
    parse_script_with_context, rebase_path, shell,
};

/// Shells whose first file argument is a script file (`bash scripts/a.sh`).
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];

/// Extensions of a helper that runs as its own command (`./scripts/a.sh`).
const HELPER_EXTENSIONS: &[&str] = &[".sh", ".bash"];

/// Commands that change the working directory of the following commands.
const DIRECTORY_CHANGERS: &[&str] = &["cd", "pushd", "popd"];

/// The forms of the helper directory in a `cd` argument, with quotes removed.
const HELPER_DIR_FORMS: &[&str] = &[
    "$(dirname $0)",
    "$(dirname -- $0)",
    "$(dirname ${BASH_SOURCE[0]})",
    "${0%/*}",
];

/// The forms of the repository root in a `cd` argument, with quotes removed.
const REPOSITORY_ROOT_FORMS: &[&str] = &[
    "$(git rev-parse --show-toplevel)",
    ROOT_ANCHOR,
    "${CI_PROJECT_DIR}",
];

/// The variable that the readers of command files write for the project root.
pub(super) const ROOT_ANCHOR: &str = "$CI_PROJECT_DIR";

/// The forms of the current directory in a `cd` argument, with quotes removed.
const CURRENT_DIR_FORMS: &[&str] = &["$PWD", "${PWD}", "$(pwd)"];

/// The most helper files that one analysis reads.
const MAX_HELPER_FILES: usize = 256;

/// The most helper analyses of one analysis, cache hits included.
const MAX_HELPER_EXPANSIONS: usize = 4096;

/// The largest helper file that Fallow reads.
const MAX_HELPER_BYTES: u64 = 1024 * 1024;

/// The bytes that the shebang check of a helper reads.
const SHEBANG_BYTES: u64 = 256;

/// The directory in which the commands of a script catalog run, as the base
/// of the helper paths that they name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum HelperBase {
    /// The directory of the catalog package.
    #[default]
    Package,
    /// A directory relative to the project root (a CI `working-directory`).
    Directory(String),
    /// A directory that Fallow cannot resolve. No helper is followed.
    Unknown,
}

type CommandLines = Arc<[String]>;

/// The command lines of the helper files of one analysis, read once and
/// shared by every command source.
#[derive(Debug, Default)]
pub(super) struct ShellHelperFiles {
    project_root: Option<PathBuf>,
    lines: Mutex<FxHashMap<PathBuf, Option<CommandLines>>>,
    reads: AtomicUsize,
    expansions: AtomicUsize,
}

impl ShellHelperFiles {
    pub(super) fn new(project_root: &Path) -> Self {
        Self {
            project_root: project_root.canonicalize().ok(),
            ..Self::default()
        }
    }

    /// The canonical project root, when it is known.
    pub(super) fn project_root(&self) -> Option<&Path> {
        self.project_root.as_deref()
    }

    /// Count one helper analysis. `false` once the analysis budget is spent.
    fn take_expansion(&self) -> bool {
        self.expansions.fetch_add(1, Ordering::Relaxed) < MAX_HELPER_EXPANSIONS
    }

    fn command_lines(&self, path: &Path) -> Option<CommandLines> {
        if let Some(cached) = self.lines.lock().ok()?.get(path) {
            return cached.clone();
        }
        let lines = if self.reads.fetch_add(1, Ordering::Relaxed) < MAX_HELPER_FILES {
            read_command_lines(path)
        } else {
            None
        };
        self.lines
            .lock()
            .ok()?
            .insert(path.to_path_buf(), lines.clone());
        lines
    }
}

fn read_command_lines(path: &Path) -> Option<CommandLines> {
    let Ok(bytes) = fallow_io::read_guard::read_regular_up_to(path, MAX_HELPER_BYTES) else {
        crate::discover::project_read::record_traced_missing(path);
        return None;
    };
    crate::discover::project_read::record_traced_file_bytes(path, &bytes);
    Some(script_file_commands(&String::from_utf8_lossy(&bytes)).into())
}

/// Analyze each of `commands` and the project-local shell helpers it runs
/// into `result`. The commands share one [`HelperRoots`]. A command with more
/// than one line is a shell script, except for a catalog that ignores each `cd`.
pub(super) fn accumulate_commands<'a>(
    commands: impl IntoIterator<Item = &'a String>,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
    context: &ScriptCommandContext<'_>,
    result: &mut ScriptAnalysis,
) {
    let roots = helper_roots(root, context);
    for command in commands {
        if is_script_text(command, context.scripts) {
            accumulate_script_text(command, root, bin_map, context, roots.as_ref(), result);
        } else {
            accumulate_command_and_helpers(command, root, bin_map, context, roots.as_ref(), result);
        }
    }
}

/// Whether the analysis follows each `cd` of `text`: a text with more than one
/// line, or one that enters a directory by its path from the project root.
pub(super) fn is_script_text(text: &str, scripts: &super::ScriptCatalog) -> bool {
    let enters_root = || text.contains("cd ") && text.contains(ROOT_ANCHOR);
    !scripts.ignores_cd && (text.trim_end().contains('\n') || enters_root())
}

/// Analyze the lines of a shell script that a config file holds. One shell
/// runs them, so a `cd` moves the lines after it.
fn accumulate_script_text(
    text: &str,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
    context: &ScriptCommandContext<'_>,
    roots: Option<&HelperRoots>,
    result: &mut ScriptAnalysis,
) {
    let lines = script_file_commands(text);
    let Some(roots) = roots else {
        for line in &lines {
            accumulate_command_and_helpers(line, root, bin_map, context, None, result);
        }
        return;
    };
    let local_files = ShellHelperFiles::default();
    let files = helper_files(context, &local_files);
    let mut walk = HelperWalk::new(root, bin_map, context, files, roots);
    // `$0` of the script is the name of the shell, so its directory is the
    // directory of the script.
    let script = roots.base.join("sh");
    walk.accumulate_lines(&lines, &script, &roots.base, result);
}

/// The helper files that the analysis of `context` shares, or `local` when it
/// has none.
fn helper_files<'a>(
    context: &ScriptCommandContext<'a>,
    local: &'a ShellHelperFiles,
) -> &'a ShellHelperFiles {
    let project = || context.scripts.workspaces.as_deref();
    context
        .scripts
        .expansion_budget
        .helper_files()
        .or_else(|| project().map(|workspaces| workspaces.shell_helpers()))
        .unwrap_or(local)
}

/// Analyze `command` into `result`, then read and analyze the project-local
/// shell helpers that it runs.
fn accumulate_command_and_helpers(
    command: &str,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
    context: &ScriptCommandContext<'_>,
    roots: Option<&HelperRoots>,
    result: &mut ScriptAnalysis,
) {
    let mut parsed = parse_script_with_context(command, root, bin_map, context);
    anchor_bin_paths(&mut parsed, context.scripts);
    let local_files = ShellHelperFiles::default();
    let files = helper_files(context, &local_files);
    let walk = roots.map(|roots| HelperWalk::new(root, bin_map, context, files, roots));
    let helpers: Vec<HelperCall> = match &walk {
        Some(walk) if !changes_directory(command) => walk.helper_calls(&parsed, &walk.base),
        _ => Vec::new(),
    };
    accumulate_parsed_commands(command, root, bin_map, parsed, context.ignored, result);
    if let Some(mut walk) = walk {
        for call in helpers {
            walk.accumulate_helper(&call.helper, &call.cwd, result);
        }
    }
}

/// Make each `../node_modules/.bin/<name>` path of a command file relative to
/// the project root, where the lookup of the package starts. The path is
/// relative to the directory in which the commands of `scripts` start.
fn anchor_bin_paths(parsed: &mut ParsedScript, scripts: &super::ScriptCatalog) {
    let HelperBase::Directory(dir) = &scripts.helper_base else {
        return;
    };
    let anchor = |path: String| {
        let project_path = path.starts_with("../").then(|| join_dir(dir, &path));
        project_path.flatten().unwrap_or(path)
    };
    for cmd in &mut parsed.commands {
        cmd.map_bin_paths(|paths| paths.into_iter().map(anchor).collect());
    }
    for path in &mut parsed.extra_bin_paths {
        *path = anchor(std::mem::take(path));
    }
}

/// A shell helper that a command runs, and the directory in which it runs.
/// Both paths are canonical.
struct HelperCall {
    helper: PathBuf,
    cwd: PathBuf,
}

/// The state of the helper walk of one top-level command.
struct HelperWalk<'a, 'c> {
    root: &'a Path,
    bin_map: &'a FxHashMap<String, String>,
    context: &'a ScriptCommandContext<'c>,
    files: &'a ShellHelperFiles,
    /// The canonical project root. No helper outside it is read.
    project_root: PathBuf,
    /// The canonical directory of the top-level command. Result paths are
    /// relative to it.
    base: PathBuf,
    /// The [`has_known_parent`] result for `base` and its path in the project.
    has_known_parent: bool,
    /// The helpers on the current path.
    stack: Vec<PathBuf>,
    /// The smallest depth at which this walk analyzed each helper and
    /// directory. A helper that several commands run is analyzed once.
    visited: FxHashMap<(PathBuf, PathBuf), usize>,
}

/// The canonical project root and the canonical directory of the commands
/// of one script analysis. The commands of one analysis share them, so the
/// analysis resolves them once and not once for each command.
struct HelperRoots {
    project_root: PathBuf,
    base: PathBuf,
    /// The [`has_known_parent`] result for `base` and its path in the project.
    has_known_parent: bool,
}

/// The [`HelperRoots`] of the commands that `context` analyzes in `root`.
/// `None` when the helper walk does not apply: the directory of the commands
/// is unknown, or it does not resolve inside the project root.
fn helper_roots(root: &Path, context: &ScriptCommandContext<'_>) -> Option<HelperRoots> {
    let project_root = context
        .scripts
        .workspaces
        .as_deref()
        .and_then(|workspaces| workspaces.shell_helpers().project_root.clone())
        .or_else(|| crate::discover::project_read::canonicalize_cached(root))?;
    let dir = match &context.scripts.helper_base {
        HelperBase::Package => context.scripts.base_dir.as_str(),
        HelperBase::Directory(dir) => dir.as_str(),
        HelperBase::Unknown => return None,
    };
    let path = project_root.join(dir);
    let base = canonical_inside(&project_root, &path)?;
    Some(HelperRoots {
        has_known_parent: has_known_parent(&path, &base),
        project_root,
        base,
    })
}

/// Whether the parent of `path` is also the parent of `real`, its canonical
/// path. A symbolic link can have another parent than its target.
pub(super) fn has_known_parent(path: &Path, real: &Path) -> bool {
    real == path || path.parent() == real.parent()
}

impl<'a, 'c> HelperWalk<'a, 'c> {
    fn new(
        root: &'a Path,
        bin_map: &'a FxHashMap<String, String>,
        context: &'a ScriptCommandContext<'c>,
        files: &'a ShellHelperFiles,
        roots: &HelperRoots,
    ) -> Self {
        Self {
            root,
            bin_map,
            context,
            files,
            project_root: roots.project_root.clone(),
            base: roots.base.clone(),
            has_known_parent: roots.has_known_parent,
            stack: Vec::new(),
            visited: FxHashMap::default(),
        }
    }

    /// Analyze the commands of `helper`, which runs in `cwd`.
    fn accumulate_helper(&mut self, helper: &Path, cwd: &Path, result: &mut ScriptAnalysis) {
        let depth = self.stack.len();
        if depth >= MAX_SCRIPT_INDIRECTION_DEPTH || self.stack.iter().any(|open| open == helper) {
            return;
        }
        let key = (helper.to_path_buf(), cwd.to_path_buf());
        if self.visited.get(&key).is_some_and(|&seen| seen <= depth) {
            return;
        }
        self.visited.insert(key, depth);
        if !self.files.take_expansion() {
            return;
        }
        let Some(lines) = self.files.command_lines(helper) else {
            return;
        };
        self.stack.push(helper.to_path_buf());
        self.accumulate_lines(&lines, helper, cwd, result);
        self.stack.pop();
    }

    /// Analyze the command lines of `script`, which starts in `cwd`.
    fn accumulate_lines(
        &mut self,
        lines: &[String],
        script: &Path,
        cwd: &Path,
        result: &mut ScriptAnalysis,
    ) {
        let mut cwd = Some(cwd.to_path_buf());
        // The directory of the caller of each open subshell: a `cd` in a
        // subshell does not move the commands after it.
        let mut outer_dirs: Vec<Option<PathBuf>> = Vec::new();
        let mut state = shell::ShellState::default();
        for line in lines {
            for segment in shell::split_shell_commands(line, &mut state) {
                for _ in 0..segment.closed {
                    if let Some(outer) = outer_dirs.pop() {
                        cwd = outer;
                    }
                }
                outer_dirs.extend(std::iter::repeat_n(cwd.clone(), segment.opened));
                let segment = segment.text.trim();
                if segment.is_empty() {
                    continue;
                }
                if let Some(change) = self.directory_change(cwd.as_deref(), script, segment) {
                    cwd = change;
                    continue;
                }
                self.accumulate_segment(segment, cwd.as_deref(), result);
            }
        }
    }

    /// Analyze one command segment of a helper that runs in `cwd`, or in an
    /// unknown directory for `None`.
    fn accumulate_segment(
        &mut self,
        segment: &str,
        cwd: Option<&Path>,
        result: &mut ScriptAnalysis,
    ) {
        let known = cwd.and_then(|cwd| Some((cwd, self.path_from_base(cwd)?)));
        // The catalog holds the scripts of the base directory. In another
        // directory, a called script can be a different one.
        let in_other_dir = cwd != Some(self.base.as_path());
        let other_scripts = in_other_dir.then(|| {
            let scripts = self.context.scripts;
            let scripts = match &known {
                Some((cwd, path)) if !cwd.starts_with(&self.base) => scripts.in_dir(path),
                _ => Cow::Borrowed(scripts),
            };
            scripts.into_owned().without_cd()
        });
        let context = ScriptCommandContext {
            scripts: other_scripts.as_ref().unwrap_or(self.context.scripts),
            ..*self.context
        };
        let depth = cwd
            .and_then(|cwd| cwd.strip_prefix(&self.project_root).ok())
            .map_or(0, |dir| dir.components().count());
        let segment = super::ci::rewrite_anchors(segment, depth, None);
        let segment = rewrite_root_variable_paths(&segment, &self.project_root, depth);
        let segment = segment.as_ref();
        let mut parsed = parse_script_with_context(segment, self.root, self.bin_map, &context);
        let Some((cwd, prefix)) = known else {
            let mut packages_only = ScriptAnalysis::default();
            accumulate_parsed_commands(
                segment,
                self.root,
                self.bin_map,
                parsed,
                self.context.ignored,
                &mut packages_only,
            );
            result.used_packages.extend(packages_only.used_packages);
            return;
        };
        let helpers = self.helper_calls(&parsed, cwd);
        if !prefix.is_empty() {
            for cmd in &mut parsed.commands {
                cmd.map_paths(|paths| {
                    paths
                        .iter()
                        .map(|path| rebase_path(&prefix, path))
                        .collect()
                });
                cmd.map_bin_paths(|paths| {
                    paths
                        .iter()
                        .map(|path| bin_paths::rebase_bin_path(&prefix, path))
                        .collect()
                });
            }
            for path in &mut parsed.extra_bin_paths {
                *path = bin_paths::rebase_bin_path(&prefix, path);
            }
            anchor_bin_paths(&mut parsed, self.context.scripts);
        }
        accumulate_parsed_commands(
            segment,
            self.root,
            self.bin_map,
            parsed,
            self.context.ignored,
            result,
        );
        for call in helpers {
            self.accumulate_helper(&call.helper, &call.cwd, result);
        }
    }

    /// The path from the directory of the top-level command to `cwd`. Empty for
    /// the same directory. `None` for a directory above a base with two parents:
    /// a `..` in a result path leads to the directory of a symbolic link, and not
    /// to the parent of its target.
    fn path_from_base(&self, cwd: &Path) -> Option<String> {
        let text = |path: &Path| path.to_string_lossy().replace('\\', "/");
        if let Ok(below) = cwd.strip_prefix(&self.base) {
            return Some(text(below));
        }
        let base = self.base.strip_prefix(&self.project_root).ok()?;
        let cwd = cwd.strip_prefix(&self.project_root).ok()?;
        self.has_known_parent
            .then(|| relative_dir(&text(base), &text(cwd)))
    }

    /// The working directory after `segment`: `None` when `segment` does not
    /// change it, `Some(None)` when the new directory is unknown.
    #[expect(
        clippy::option_option,
        reason = "not a directory change, an unknown directory, or a known one"
    )]
    fn directory_change(
        &self,
        cwd: Option<&Path>,
        helper: &Path,
        segment: &str,
    ) -> Option<Option<PathBuf>> {
        let first = segment.split_whitespace().next()?;
        if first != "cd" {
            return DIRECTORY_CHANGERS
                .contains(&first.trim_start_matches('('))
                .then_some(None);
        }
        // A redirection after the target (`cd app 2>/dev/null`) is not part
        // of it.
        let words: Vec<&str> = segment["cd".len()..].split_whitespace().collect();
        let target_words = (0..words.len())
            .find(|&idx| shell::redirection_tokens(&words[idx..]).is_some())
            .unwrap_or(words.len());
        let target: String = words[..target_words]
            .join(" ")
            .chars()
            .filter(|ch| !matches!(ch, '"' | '\''))
            .collect();
        Some(cwd.and_then(|cwd| self.cd_target(cwd, helper, &target)))
    }

    /// The canonical directory that `cd <target>` enters from `cwd`, when it
    /// is a literal relative directory, the helper directory or the
    /// repository root.
    fn cd_target(&self, cwd: &Path, helper: &Path, target: &str) -> Option<PathBuf> {
        let after = |forms: &[&str]| {
            let rest = forms.iter().find_map(|form| target.strip_prefix(form))?;
            Some(rest.trim_start_matches('/'))
        };
        let (start, rest) = if let Some(rest) = after(HELPER_DIR_FORMS) {
            (helper.parent()?, rest)
        } else if let Some(rest) = after(REPOSITORY_ROOT_FORMS) {
            (self.project_root.as_path(), rest)
        } else if let Some(rest) = CURRENT_DIR_FORMS
            .iter()
            .find_map(|form| target.strip_prefix(form))
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        {
            (cwd, rest.trim_start_matches('/'))
        } else {
            (cwd, target)
        };
        if target.is_empty()
            || rest.starts_with(['-', '~', '/'])
            || rest.contains(['$', '`', '*', '?', '[', ' '])
        {
            return None;
        }
        let dir = canonical_inside(&self.project_root, &start.join(rest))?;
        crate::discover::project_read::is_probed_dir(&dir).then_some(dir)
    }

    /// The project-local shell helpers that the commands of `parsed` run. The
    /// paths of the commands are relative to `base`.
    fn helper_calls(&self, parsed: &ParsedScript, base: &Path) -> Vec<HelperCall> {
        parsed
            .commands
            .iter()
            .flat_map(|cmd| {
                let files = cmd.file_args.len() / cmd.run_dirs.len().max(1);
                let run_dirs = cmd.run_dirs.iter().enumerate();
                run_dirs.map(move |(idx, dir)| (cmd, dir, cmd.file_args.get(idx * files)))
            })
            .filter_map(|(cmd, dir, first_file)| {
                // A helper with a run directory outside the project resolves
                // in the directory of its caller.
                let cwd = canonical_inside(&self.project_root, &base.join(dir))
                    .unwrap_or_else(|| base.to_path_buf());
                let helper = self.helper_file(cmd, first_file, base, &cwd)?;
                Some(HelperCall { helper, cwd })
            })
            .collect()
    }

    /// Return the project-local shell helper that `cmd` runs in `cwd`, as a
    /// canonical path. `first_file` is the first file argument for that
    /// directory, relative to `base`. The command name is relative to `cwd`.
    fn helper_file(
        &self,
        cmd: &ScriptCommand,
        first_file: Option<&String>,
        base: &Path,
        cwd: &Path,
    ) -> Option<PathBuf> {
        let (candidate, direct) = if SHELLS.contains(&cmd.binary.as_str()) {
            (base.join(first_file?), false)
        } else if cmd.binary.contains('/') && could_be_file_path(&cmd.binary) {
            (cwd.join(&cmd.binary), true)
        } else {
            return None;
        };
        let path = canonical_inside(&self.project_root, &candidate)?;
        let in_dependency = path
            .strip_prefix(&self.project_root)
            .ok()?
            .components()
            .any(|part| part.as_os_str() == "node_modules");
        if in_dependency || !crate::discover::project_read::is_probed_file(&path) {
            return None;
        }
        (!direct || is_shell_helper(&path)).then_some(path)
    }
}

fn trace_outside_project_target(project_root: &Path, path: &Path) {
    if !crate::discover::project_read::has_active_trace() {
        return;
    }
    if !crate::discover::project_read::is_inside_scope(project_root, path) {
        crate::discover::project_read::poison_active_traces(project_root);
        return;
    }
    let scope_base = fallow_config::project_scope_base(project_root);
    let Some(canonical) = crate::discover::project_read::canonicalize_cached(path) else {
        crate::discover::project_read::record_traced_missing(path);
        return;
    };
    if !canonical.starts_with(&scope_base) {
        crate::discover::project_read::poison_active_traces(project_root);
        return;
    }
    crate::discover::project_read::record_traced_canonical_path(path);
    match canonical.symlink_metadata() {
        Ok(meta) if meta.is_dir() => crate::discover::project_read::record_traced_dir(&canonical),
        Ok(meta) if meta.is_file() => crate::discover::project_read::record_traced_file(&canonical),
        _ => crate::discover::project_read::poison_active_traces(project_root),
    }
}

/// Replace any shell variable (`$VAR` or `${VAR}`) that prefixes a path whose
/// suffix exists under `project_root` with the relative path to `project_root`
/// from `depth` directories below it.
fn rewrite_root_variable_paths<'a>(
    segment: &'a str,
    project_root: &Path,
    depth: usize,
) -> Cow<'a, str> {
    if !segment.contains('$') {
        return Cow::Borrowed(segment);
    }
    let up = if depth == 0 {
        ".".to_string()
    } else {
        vec![".."; depth].join("/")
    };
    let mut out = String::with_capacity(segment.len());
    let mut changed = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0;
    while let Some(ch) = segment[index..].chars().next() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '$' if !in_single => {
                let opens_quote = in_double && out.ends_with('"');
                if let Some(prefix) =
                    root_variable_prefix(&segment[index..], opens_quote, project_root)
                {
                    if prefix.quoted {
                        out.pop();
                        in_double = false;
                    }
                    out.push_str(&up);
                    index += prefix.len;
                    changed = true;
                    continue;
                }
            }
            _ => {}
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(segment)
    }
}

/// A shell variable in front of a path that exists under the project root.
struct RootVariablePrefix {
    /// The bytes before the slash of the path.
    len: usize,
    /// Whether the quotes hold only the variable, as in `"$ROOT"/path`.
    quoted: bool,
}

/// Read the variable at the start of `text`. `opens_quote` tells whether a
/// double quote opens directly before it.
fn root_variable_prefix(
    text: &str,
    opens_quote: bool,
    project_root: &Path,
) -> Option<RootVariablePrefix> {
    let var_len = shell_variable_len(text)?;
    let after_var = &text[var_len..];
    let quoted = opens_quote && after_var.starts_with("\"/");
    let len = var_len + usize::from(quoted);
    let path = text[len..].strip_prefix('/')?;
    let path_end = path.find(ends_shell_path).unwrap_or(path.len());
    let rel_path = &path[..path_end];
    (is_safe_root_relative_suffix(rel_path)
        && canonical_inside(project_root, &project_root.join(rel_path)).is_some())
    .then_some(RootVariablePrefix { len, quoted })
}

fn ends_shell_path(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | ';' | '&' | '|' | '(' | ')' | '<' | '>' | '`'
        )
}

/// Length in bytes of a leading `$VAR` or `${VAR}` shell variable reference.
fn shell_variable_len(text: &str) -> Option<usize> {
    if let Some(rest) = text.strip_prefix("${") {
        let close = rest.find('}')?;
        let name = &rest[..close];
        return is_shell_var_name(name).then_some(2 + close + 1);
    }
    let rest = text.strip_prefix('$')?;
    let name_len = rest
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or(rest.len());
    is_shell_var_name(&rest[..name_len]).then_some(1 + name_len)
}

fn is_shell_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_safe_root_relative_suffix(rel_path: &str) -> bool {
    !rel_path.is_empty()
        && !rel_path.starts_with('/')
        && !rel_path.contains(['$', '*', '?', '['])
        && !Path::new(rel_path)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// The canonical form of `path` when it resolves inside the canonical
/// `project_root`.
///
/// The step-by-step check applies to a path with a `..` step: each step
/// must stay inside the root, so a path that leaves the root and comes back
/// through `..` is refused, and the answer does not depend on entries
/// outside the root. A path without a `..` step gets only the check of where
/// it ends, which keeps the common case at one resolve. A link target that
/// leaves the root and comes back, with no `..` in the path text, is thus
/// checked only where it ends. No file outside the root is read in that
/// case.
fn canonical_inside(project_root: &Path, path: &Path) -> Option<PathBuf> {
    // Most candidates of a command do not exist. One `lstat` call rules them
    // out, where a resolve walks each component.
    if path
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        crate::discover::project_read::record_traced_missing(path);
        return None;
    }
    crate::discover::project_read::record_traced_symlink_chain(project_root, path);
    let steps_up = path
        .components()
        .any(|component| component == std::path::Component::ParentDir);
    if steps_up && !fallow_io::read_guard::is_inside_canonical_root(project_root, path) {
        trace_outside_project_target(project_root, path);
        return None;
    }
    let Some(canonical) = crate::discover::project_read::canonicalize_cached(path) else {
        crate::discover::project_read::record_traced_missing(path);
        return None;
    };
    if canonical.starts_with(project_root) {
        crate::discover::project_read::record_traced_canonical_path(path);
        Some(canonical)
    } else {
        trace_outside_project_target(project_root, path);
        None
    }
}

/// Whether a file that runs as its own command is a shell script: it has a
/// shell extension or a shell shebang (`#!/usr/bin/env bash`).
fn is_shell_helper(path: &Path) -> bool {
    let name = path.to_string_lossy();
    if HELPER_EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
        return true;
    }
    let mut head = Vec::new();
    let read = fallow_io::read_guard::open_regular_file(path)
        .and_then(|(file, _)| file.take(SHEBANG_BYTES).read_to_end(&mut head))
        .is_ok();
    if read {
        crate::discover::project_read::record_traced_file(path);
    }
    let head = String::from_utf8_lossy(&head);
    read && head.lines().next().is_some_and(|first| {
        first.starts_with("#!")
            && first
                .split_whitespace()
                .last()
                .and_then(|interpreter| interpreter.rsplit('/').next())
                .is_some_and(|interpreter| SHELLS.contains(&interpreter))
    })
}

/// Whether a command segment of `command` changes the working directory.
/// A change in a subshell (`(cd app)`) ends with the subshell, so it counts
/// only when a command follows it in the same subshell (`(cd app && build)`).
fn changes_directory(command: &str) -> bool {
    let mut depth = 0usize;
    // The depth of the outermost open subshell that changed its directory.
    let mut changed_at: Option<usize> = None;
    shell::split_shell_commands(command, &mut shell::ShellState::default())
        .into_iter()
        .any(|segment| {
            depth = depth.saturating_sub(segment.closed) + segment.opened;
            if changed_at.is_some_and(|changed| depth < changed) {
                changed_at = None;
            }
            let Some(first) = segment.text.split_whitespace().next() else {
                return false;
            };
            if DIRECTORY_CHANGERS.contains(&first) {
                if depth == 0 {
                    return true;
                }
                changed_at = Some(changed_at.map_or(depth, |changed| changed.min(depth)));
                return false;
            }
            changed_at.is_some()
        })
}

/// `line`, one line of shell text, without its comment.
#[must_use]
pub fn without_shell_comment(line: &str) -> &str {
    &line[..ShellContext::default().read(line)]
}

/// Split a shell script into command lines. Comments, the shebang, blank
/// lines, `.` sourcing lines and here-document bodies are skipped, and a line
/// that ends with `\` continues on the next one. A quoted string that spans
/// lines stays in one command, so its inner lines are not read as commands.
#[must_use]
pub fn script_file_commands(content: &str) -> Vec<String> {
    let lines: Vec<&str> = content.lines().collect();
    split_command_lines(&lines, true)
}

/// Split `lines` into commands. With `join_quotes`, a line that ends inside
/// a quoted string continues on the next line. A line in an open `$(...)` or
/// backtick body stays a command of its own. When a string stays open up to
/// the end of the script, the quote is not a real multi-line string, so the
/// lines from its command on are split again without this join.
fn split_command_lines(lines: &[&str], join_quotes: bool) -> Vec<String> {
    let mut commands = Vec::new();
    let mut pending = String::new();
    let mut pending_start = 0;
    let mut context = ShellContext::default();
    let mut heredoc_end: Option<String> = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if let Some(end) = &heredoc_end {
            if trimmed == end {
                heredoc_end = None;
            }
            continue;
        }
        if pending.is_empty() {
            let sources_only =
                trimmed.starts_with(". ") && shell::split_shell_operators(trimmed).len() == 1;
            if trimmed.is_empty() || trimmed.starts_with('#') || sources_only {
                continue;
            }
            pending_start = index;
        }
        let continued = trimmed.strip_suffix('\\');
        let text = continued.unwrap_or(trimmed);
        let end = context.read(text);
        pending.push_str(text[..end].trim_end());
        // A comment does not continue on the next line.
        if continued.is_some() && end == text.len() {
            pending.push(' ');
            continue;
        }
        if join_quotes && context.in_string() {
            pending.push(' ');
            continue;
        }
        heredoc_end = heredoc_delimiter(&pending);
        commands.push(std::mem::take(&mut pending));
    }
    if !pending.trim().is_empty() {
        if join_quotes && context.in_string() {
            commands.extend(split_command_lines(&lines[pending_start..], false));
        } else {
            commands.push(pending);
        }
    }
    commands
}

/// One open quoting or substitution context of a shell script.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    /// `'...'`: no escapes, no substitutions.
    Single,
    /// `$'...'`: a `\` escapes the next byte.
    AnsiC,
    /// `"..."`: a `\` escapes the next byte, and `$(` opens a substitution.
    Double,
    /// `$(...)` with the number of plain `(` open in its body.
    Substitution(usize),
    /// `` `...` ``.
    Backtick,
}

/// The open contexts at the end of the shell text read so far. The state
/// carries from one line to the next, so the scan of a script is linear.
#[derive(Default)]
struct ShellContext {
    open: Vec<Context>,
}

impl ShellContext {
    /// Read one more line of shell text, and return where its comment starts,
    /// or its length. A quote after a `\` or in a comment (`# don't`) does not
    /// open a string.
    fn read(&mut self, text: &str) -> usize {
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let byte = bytes[i];
            match self.open.last().copied() {
                Some(Context::Single) => {
                    if byte == b'\'' {
                        self.open.pop();
                    }
                }
                Some(Context::AnsiC) => match byte {
                    b'\\' => i += 1,
                    b'\'' => {
                        self.open.pop();
                    }
                    _ => {}
                },
                Some(Context::Double) => match byte {
                    b'\\' => i += 1,
                    b'"' => {
                        self.open.pop();
                    }
                    b'`' => self.open.push(Context::Backtick),
                    b'$' if bytes.get(i + 1) == Some(&b'(') => {
                        self.open.push(Context::Substitution(0));
                        i += 1;
                    }
                    _ => {}
                },
                code => {
                    if byte == b'#' && starts_word(bytes, i) {
                        return i;
                    }
                    self.read_code(bytes, &mut i, code);
                }
            }
            i += 1;
        }
        bytes.len()
    }

    /// Read the byte at `i` outside a string: at the top level, in a
    /// substitution body, or in a backtick body.
    fn read_code(&mut self, bytes: &[u8], i: &mut usize, code: Option<Context>) {
        match bytes[*i] {
            b'\\' => *i += 1,
            b'\'' => self.open.push(Context::Single),
            b'"' => self.open.push(Context::Double),
            b'`' if code == Some(Context::Backtick) => {
                self.open.pop();
            }
            b'`' => self.open.push(Context::Backtick),
            b'$' if bytes.get(*i + 1) == Some(&b'\'') => {
                self.open.push(Context::AnsiC);
                *i += 1;
            }
            b'$' if bytes.get(*i + 1) == Some(&b'(') => {
                self.open.push(Context::Substitution(0));
                *i += 1;
            }
            b'(' => {
                if let Some(Context::Substitution(depth)) = self.open.last_mut() {
                    *depth += 1;
                }
            }
            b')' => match self.open.last_mut() {
                Some(Context::Substitution(0)) => {
                    self.open.pop();
                }
                Some(Context::Substitution(depth)) => *depth -= 1,
                _ => {}
            },
            _ => {}
        }
    }

    /// Whether the text read so far ends inside a quoted string.
    fn in_string(&self) -> bool {
        matches!(
            self.open.last(),
            Some(Context::Single | Context::AnsiC | Context::Double)
        )
    }
}

/// Whether the byte at `i` starts a shell word, so a `#` there opens a
/// comment. An escaped space (`Issue\ #1`) does not end the word before it.
fn starts_word(bytes: &[u8], i: usize) -> bool {
    let Some((&before, start)) = bytes[..i].split_last() else {
        return true;
    };
    let escapes = start
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count();
    escapes % 2 == 0 && (before.is_ascii_whitespace() || b";&|()".contains(&before))
}

/// The end word of a here-document that `line` opens (`cat <<'EOF'`). A
/// `<<` in quotes or in arithmetic (`$((1 << 3))`) does not open one.
#[must_use]
pub fn heredoc_delimiter(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    let (mut single, mut double, mut arithmetic) = (false, false, 0_usize);
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        match bytes[i] {
            b'\\' if !single => i += 2,
            b'\'' if !double => {
                single = !single;
                i += 1;
            }
            b'"' if !single => {
                double = !double;
                i += 1;
            }
            _ if single || double => i += 1,
            _ if rest.starts_with(b"$((") || rest.starts_with(b"((") => {
                arithmetic += 1;
                i += if rest.starts_with(b"$") { 3 } else { 2 };
            }
            _ if arithmetic > 0 && rest.starts_with(b"))") => {
                arithmetic -= 1;
                i += 2;
            }
            _ if arithmetic > 0 => i += 1,
            // A here-string (`<<< "$value"`) has no body.
            _ if rest.starts_with(b"<<<") => i += 3,
            _ if rest.starts_with(b"<<") => return delimiter_word(&line[i + 2..]),
            _ => i += 1,
        }
    }
    None
}

/// The word after `<<`: `EOF`, `-EOF`, `'EOF'`, `"EOF"` or `\EOF`.
fn delimiter_word(rest: &str) -> Option<String> {
    let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
    let word: String = rest
        .trim_start_matches(['\\', '\'', '"'])
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect();
    (!word.is_empty()).then_some(word)
}

#[cfg(test)]
#[path = "shell_helpers_tests.rs"]
mod tests;
