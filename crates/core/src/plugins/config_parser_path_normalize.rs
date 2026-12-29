//! Normalize a path value of a config file to a path relative to the project
//! root.

use std::path::{Path, PathBuf};

use super::{lexical_normalize, path_to_config_string};

/// How a config reader reads a path value with a leading `/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeadingSlash {
    /// Relative to the project root, as Vite reads `/src`.
    RootRelative,
    /// A filesystem path, as webpack and Node read `/src`.
    Filesystem,
}

/// Normalize a config-relative path to a project-root-relative path.
///
/// Handles values extracted from config files such as `"./src"`, `"src/lib"`,
/// `"/src"`, or absolute filesystem paths under `root`. An absolute path under
/// `root` is read as absolute. Any other leading `/` is read as relative to
/// `root`, the same as Vite: this includes the root itself and, when
/// `<root>/<root>` is a directory, every leading-`/` value. Use [`normalize_filesystem_config_path_buf`] for a reader whose tool
/// reads a leading `/` as a filesystem path.
#[must_use]
pub fn normalize_config_path_buf(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<PathBuf> {
    normalize_path_value(raw.as_ref(), config_path, root, LeadingSlash::RootRelative)
}

/// Normalize a config path value for a reader whose tool reads a leading `/`
/// as a filesystem path, such as webpack. A leading-`/` path outside `root`
/// resolves to `None` (issue #2806).
#[must_use]
pub fn normalize_filesystem_config_path_buf(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<PathBuf> {
    normalize_path_value(raw.as_ref(), config_path, root, LeadingSlash::Filesystem)
}

fn normalize_path_value(
    raw: &Path,
    config_path: &Path,
    root: &Path,
    leading_slash: LeadingSlash,
) -> Option<PathBuf> {
    resolve_path_value(raw, config_path, root, leading_slash)
        .filter(|relative| !relative.as_os_str().is_empty())
}

/// A config path value relative to `root`. The root itself gives an empty path.
fn resolve_path_value(
    raw: &Path,
    config_path: &Path,
    root: &Path,
    leading_slash: LeadingSlash,
) -> Option<PathBuf> {
    if raw.as_os_str().is_empty() {
        return None;
    }

    let raw_string = path_to_config_string(raw);
    let raw_path = Path::new(&raw_string);
    let root_relative_slash =
        leading_slash == LeadingSlash::RootRelative && raw_string.starts_with('/');
    let absolute = raw_path
        .is_absolute()
        .then(|| lexical_normalize(raw_path))
        .filter(|absolute| absolute.starts_with(root))
        .filter(|absolute| !(root_relative_slash && (absolute == root || root_in_root(root))));
    let candidate = if let Some(absolute) = absolute {
        absolute
    } else if let Some(stripped) = raw_string.strip_prefix('/') {
        match leading_slash {
            LeadingSlash::RootRelative => lexical_normalize(&root.join(stripped)),
            LeadingSlash::Filesystem => return None,
        }
    } else if raw_path.is_absolute() {
        return None;
    } else {
        let base = config_path.parent().unwrap_or(root);
        lexical_normalize(&base.join(raw_path))
    };

    candidate.strip_prefix(root).ok().map(Path::to_path_buf)
}

/// Normalize the target of a path alias, as [`normalize_config_path`] does.
///
/// An alias can name the project root, as in `"@": path.resolve(__dirname)`.
/// The root gives an empty string, which the resolver reads as the root.
#[must_use]
pub fn normalize_alias_target(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    resolve_path_value(raw.as_ref(), config_path, root, LeadingSlash::RootRelative)
        .map(|path| path_to_config_string(&path))
}

/// [`normalize_alias_target`] for a tool that reads a leading `/` as a
/// filesystem path, such as webpack.
#[must_use]
pub fn normalize_filesystem_alias_target(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    resolve_path_value(raw.as_ref(), config_path, root, LeadingSlash::Filesystem)
        .map(|path| path_to_config_string(&path))
}

/// Vite's `rootInRoot` rule: when `<root>/<root>` is a directory, Vite reads
/// every leading-`/` value as relative to the root, also one that starts with
/// the root path.
fn root_in_root(root: &Path) -> bool {
    let root_string = path_to_config_string(root);
    let Some(stripped) = root_string.strip_prefix('/') else {
        return false;
    };
    !stripped.is_empty() && crate::discover::project_read::is_probed_dir(&root.join(stripped))
}

/// [`normalize_filesystem_config_path_buf`] as a project-root-relative
/// forward-slash string.
#[must_use]
pub fn normalize_filesystem_config_path(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    normalize_filesystem_config_path_buf(raw, config_path, root)
        .map(|path| path_to_config_string(&path))
}

/// Normalize a config-relative path to a project-root-relative forward-slash string.
#[must_use]
pub fn normalize_config_path(
    raw: impl AsRef<Path>,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    normalize_config_path_buf(raw, config_path, root).map(|path| path_to_config_string(&path))
}

/// `pattern`, which is relative to `dir`, as a pattern relative to `root`.
#[must_use]
pub fn pattern_from_root(dir: &Path, root: &Path, pattern: &str) -> String {
    let pattern = pattern.trim_start_matches("./");
    match dir.strip_prefix(root) {
        Ok(prefix) if !prefix.as_os_str().is_empty() => format!(
            "{}/{pattern}",
            globset::escape(&path_to_config_string(prefix))
        ),
        _ => pattern.to_owned(),
    }
}
