//! The directories that a dynamic import glob can start at.
//!
//! A `./` or `../` glob starts at the importing file. Vite also accepts an
//! `import.meta.glob` entry that starts at the project root (`/src/*.ts`) or
//! at a path alias (`@/pages/*.ts`).

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use super::application_root::application_roots;
use super::fallbacks::{alias_match_remainder, applicable_path_aliases, normalize_path_lexically};
use super::package_credit::nearest_tsconfig_alias_targets;
use super::types::ResolveContext;

/// A file name that stands for the glob part of a specifier, so that the
/// tsconfig `paths` lookup reads only the literal directory.
const GLOB_PLACEHOLDER: &str = "__fallow_glob__";

/// A glob without leading `./`, `../` or `/`, and the directory it is
/// relative to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GlobStart {
    pub dir: PathBuf,
    pub glob: String,
}

/// Whether `glob` starts at the importing file. A `**` exclude does too: the
/// extractor gives it the base of its positive entries when that base is
/// another directory.
pub(super) fn starts_at_importer(glob: &str) -> bool {
    ["./", "../", "**"]
        .iter()
        .any(|start| glob.starts_with(start))
}

/// The starts of a root or alias glob of the importer `file_path`, the most
/// likely one first. Empty for an alias that the project does not declare.
///
/// `pattern_root` is the project root in the form of the candidate paths,
/// which are canonical when the configured root is not.
pub(super) fn project_glob_starts(
    ctx: &ResolveContext<'_>,
    file_path: &Path,
    pattern_root: &Path,
    glob: &str,
) -> Vec<GlobStart> {
    let (dirs, rest) = if glob.starts_with('/') {
        (root_dirs(ctx, file_path), glob)
    } else if let Some((literal_dir, rest)) = split_literal_dir(glob) {
        (alias_dirs(ctx, file_path, literal_dir), rest)
    } else {
        return Vec::new();
    };
    let mut starts: Vec<GlobStart> = Vec::new();
    for dir in dirs {
        let Some(dir) = candidate_form(ctx, pattern_root, &dir) else {
            continue;
        };
        if starts.iter().all(|start| start.dir != dir) {
            starts.push(GlobStart {
                dir,
                glob: rest.trim_start_matches('/').to_string(),
            });
        }
    }
    starts
}

/// The directories that `/` can name. The root of the repository goes last,
/// because the bundler can also run from there.
fn root_dirs(ctx: &ResolveContext<'_>, file_path: &Path) -> Vec<PathBuf> {
    let source_dir = file_path.parent().unwrap_or(ctx.root);
    application_roots(ctx, source_dir)
        .dirs
        .into_iter()
        .map(Cow::into_owned)
        .chain([ctx.root.to_path_buf()])
        .collect()
}

/// The directories that the path aliases of the project give for
/// `literal_dir`, which ends with `/`.
fn alias_dirs(ctx: &ResolveContext<'_>, file_path: &Path, literal_dir: &str) -> Vec<PathBuf> {
    let probe = format!("{literal_dir}{GLOB_PLACEHOLDER}");
    let tsconfig_dirs = nearest_tsconfig_alias_targets(ctx, file_path, &probe)
        .into_iter()
        .filter(|target| {
            target
                .file_name()
                .is_some_and(|name| name == GLOB_PLACEHOLDER)
        })
        .filter_map(|target| target.parent().map(Path::to_path_buf));
    let plugin_dirs = applicable_path_aliases(ctx, file_path, literal_dir)
        .into_iter()
        .filter_map(|(prefix, replacement)| {
            let remainder = alias_match_remainder(literal_dir, prefix)?;
            let dir = ctx.root.join(replacement);
            Some(dir.join(remainder.trim_start_matches('/')))
        });
    tsconfig_dirs.chain(plugin_dirs).collect()
}

/// `dir` below the root that the candidate paths start with, or `None` for a
/// directory outside the project.
fn candidate_form(ctx: &ResolveContext<'_>, pattern_root: &Path, dir: &Path) -> Option<PathBuf> {
    let dir = normalize_path_lexically(dir);
    if let Some(relative) = fallow_types::strip_path_prefix(&dir, ctx.root) {
        return Some(pattern_root.join(relative));
    }
    dir.starts_with(pattern_root).then_some(dir)
}

/// Split `glob` after the last `/` that comes before its first glob
/// character.
fn split_literal_dir(glob: &str) -> Option<(&str, &str)> {
    let literal_end = glob.find(['*', '?', '[', '{', '(']).unwrap_or(glob.len());
    let dir_end = glob[..literal_end].rfind('/')? + 1;
    Some(glob.split_at(dir_end))
}
