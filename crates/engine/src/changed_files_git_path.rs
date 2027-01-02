//! Absolute paths from the output of a `git rev-parse` path query.

use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Run `command` in the resolved form of `cwd` and return that directory.
///
/// Git prints some paths relative to the resolved directory in which it runs.
/// [`absolute_git_path`] joins them to the returned directory, so a symlink in
/// `cwd` that changes while Git runs cannot give a path in another repository.
///
/// The command keeps `cwd` when it does not resolve. It also keeps `cwd` when
/// the resolved form is a Windows verbatim path, such as a network share,
/// because a process cannot start in every verbatim directory.
pub fn run_in_resolved_dir(command: &mut Command, cwd: &Path) -> PathBuf {
    let Ok(dir) = dunce::canonicalize(cwd) else {
        return cwd.to_path_buf();
    };
    let verbatim = matches!(
        dir.components().next(),
        Some(Component::Prefix(prefix)) if prefix.kind().is_verbatim()
    );
    if !verbatim {
        command.current_dir(&dir);
    }
    dir
}

/// The absolute form of a path that `git rev-parse` printed in `dir`, the
/// directory that [`run_in_resolved_dir`] returned.
///
/// A path with a root stays as Git printed it. Do not pass
/// `--path-format=absolute` instead: Git before 2.31 prints that option back
/// as a line of output.
pub fn absolute_git_path(dir: &Path, printed: &str) -> PathBuf {
    let path = Path::new(printed);
    if path.has_root() {
        return path.to_path_buf();
    }
    fallow_io::path_guard::lexically_normalized(&dir.join(path))
}
