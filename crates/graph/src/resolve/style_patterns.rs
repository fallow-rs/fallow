//! The files that a stylesheet import with a variable can load, such as
//! `@import "@{theme}/vars"` of Less.

use std::path::{Path, PathBuf};

use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::DynamicImportPattern;
use rustc_hash::FxHashSet;

use super::application_root::application_roots;
use super::dynamic_imports::{GlobMatcherCache, resolve_dynamic_patterns};
use super::style_context::is_style_file;
use super::types::ResolveContext;

/// The files that the import patterns of a module are matched against.
#[derive(Clone, Copy)]
pub(super) struct PatternScope<'a> {
    pub glob_cache: &'a GlobMatcherCache,
    pub root: &'a Path,
    pub canonical_paths: &'a [PathBuf],
    pub files: &'a [DiscoveredFile],
}

impl PatternScope<'_> {
    fn matches(
        &self,
        from_dir: &Path,
        patterns: &[DynamicImportPattern],
    ) -> Vec<(DynamicImportPattern, Vec<FileId>)> {
        resolve_dynamic_patterns(
            self.glob_cache,
            self.root,
            from_dir,
            patterns,
            self.canonical_paths,
            self.files,
        )
    }
}

/// Resolve the import patterns of the module `from_file` in `from_dir`. The rules
/// of a stylesheet differ from the rules of a script:
///
/// - A leading `/` names the root of the application.
/// - Less loads a `.css` file only when no `.less` file has the same name.
pub(super) fn resolve_import_patterns(
    ctx: &ResolveContext<'_>,
    scope: PatternScope<'_>,
    from_file: &Path,
    from_dir: &Path,
    patterns: &[DynamicImportPattern],
) -> Vec<(DynamicImportPattern, Vec<FileId>)> {
    let mut rows = scope.matches(from_dir, patterns);
    if !is_style_file(from_file) {
        return rows;
    }
    for (pattern, targets) in &mut rows {
        if let Some(relative) = pattern.prefix.strip_prefix('/') {
            *targets = match_from_application_root(ctx, scope, from_file, pattern, relative);
        }
        if from_file.extension().is_some_and(|ext| ext == "less") {
            remove_shadowed_css(scope.files, targets);
        }
    }
    rows
}

fn match_from_application_root(
    ctx: &ResolveContext<'_>,
    scope: PatternScope<'_>,
    from_file: &Path,
    pattern: &DynamicImportPattern,
    relative: &str,
) -> Vec<FileId> {
    let pattern = DynamicImportPattern {
        prefix: relative.to_owned(),
        ..pattern.clone()
    };
    application_roots(ctx, from_file.parent().unwrap_or(ctx.root))
        .dirs
        .iter()
        .find_map(|dir| {
            // The candidate paths are canonical when the scope has them.
            let canonical = (!scope.canonical_paths.is_empty())
                .then(|| ctx.canonicalize_cache.get(dir))
                .flatten();
            let dir = canonical.as_deref().unwrap_or(dir);
            let (_, targets) = scope.matches(dir, std::slice::from_ref(&pattern)).pop()?;
            (!targets.is_empty()).then_some(targets)
        })
        .unwrap_or_default()
}

fn remove_shadowed_css(files: &[DiscoveredFile], targets: &mut Vec<FileId>) {
    let path = |file_id: FileId| files[file_id.0 as usize].path.as_path();
    let less: FxHashSet<PathBuf> = targets
        .iter()
        .map(|file_id| path(*file_id))
        .filter(|path| path.extension().is_some_and(|ext| ext == "less"))
        .map(|path| path.with_extension("css"))
        .collect();
    targets.retain(|file_id| !less.contains(path(*file_id)));
}
