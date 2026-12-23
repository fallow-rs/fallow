//! The load paths that a bundler config gives to Sass and Less, such as
//! `css.preprocessorOptions.scss.loadPaths` of Vite.

use std::cmp::Reverse;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportInfo, ImportedName, StyleImport};
use rustc_hash::FxHashMap;

use super::fallbacks::{
    extract_package_name_from_node_modules_path, lookup_stylesheet_path, normalize_path_lexically,
};
use super::style_context::{
    StyleLookup, is_style_file, package_path, style_lookup, stylesheet_candidates,
};
use super::types::{ResolveContext, ResolveResult, ResolvedImport, ResolvedModule};
use crate::read_trace::TracedPath;

/// The stylesheet language that a load path option applies to. A bundler has
/// separate options for the two syntaxes of Sass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StyleLanguage {
    /// Sass with the `.scss` syntax.
    Scss,
    /// Sass with the indented `.sass` syntax.
    Sass,
    /// Less.
    Less,
}

impl StyleLanguage {
    /// Whether an import with this lookup reads the options of the language. A
    /// file of one Sass syntax can load a file of the other syntax, and the
    /// options of the entry file stay active. So the options of both apply.
    fn applies_to(self, lookup: StyleLookup) -> bool {
        match self {
            Self::Scss | Self::Sass => lookup == StyleLookup::Sass,
            Self::Less => lookup == StyleLookup::Less,
        }
    }

    fn is_syntax_of(self, file: &Path) -> bool {
        let extension = match self {
            Self::Scss => "scss",
            Self::Sass => "sass",
            Self::Less => "less",
        };
        file.extension().is_some_and(|found| found == extension)
    }
}

/// The load paths that one bundler config gives to one stylesheet language.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StyleLoadPaths {
    /// The directory of the config file.
    pub config_dir: PathBuf,
    /// The language that reads the load paths.
    pub language: StyleLanguage,
    /// The absolute directories in lookup order.
    pub dirs: Vec<PathBuf>,
    /// Whether the config can add directories that Fallow does not know.
    pub has_unknown_dirs: bool,
}

impl StyleLoadPaths {
    /// Fallow does not read a directory outside the project, so such a load path
    /// is unknown too.
    fn can_load_unknown_files(&self, root: &Path) -> bool {
        self.has_unknown_dirs || self.dirs.iter().any(|dir| !dir.starts_with(root))
    }
}

/// The configs that apply to an import of `from_file`. The nearest config above the
/// file goes first, with the options of its own syntax before the others. The
/// other configs follow, because an application can compile the stylesheets of
/// another package.
fn configs_for<'c>(
    ctx: &ResolveContext<'c>,
    from_file: &Path,
    lookup: StyleLookup,
) -> Vec<&'c StyleLoadPaths> {
    let mut configs: Vec<_> = ctx
        .style_load_paths
        .iter()
        .filter(|config| config.language.applies_to(lookup))
        .collect();
    configs.sort_by_key(|config| {
        let depth = from_file
            .starts_with(&config.config_dir)
            .then(|| config.config_dir.components().count());
        Reverse((depth, config.language.is_syntax_of(from_file)))
    });
    configs
}

/// The directories that a Sass or Less import reads after its other lookups.
///
/// Less also reads the working directory of the build, without an option. The
/// directory of the package and the root of the project stand for it.
fn load_dirs<'c>(ctx: &ResolveContext<'c>, from_file: &Path, lookup: StyleLookup) -> Vec<&'c Path> {
    let mut dirs: Vec<&Path> = configs_for(ctx, from_file, lookup)
        .into_iter()
        .flat_map(|config| config.dirs.iter().map(PathBuf::as_path))
        .collect();
    if lookup == StyleLookup::Less {
        let package = ctx.package_manifests.nearest(from_file);
        dirs.extend(package.map(|manifest| manifest.root.as_path()));
        dirs.push(ctx.root);
    }
    dirs.retain(|dir| dir.starts_with(ctx.root));
    dirs
}

/// Look up a Sass or Less import in the load paths of the bundler configs.
pub(super) fn try_config_load_paths(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    if specifier.contains(':') || specifier.starts_with('/') {
        return None;
    }
    let lookup = style_lookup(style, from_file);
    load_dirs(ctx, from_file, lookup)
        .into_iter()
        .find_map(|dir| find_in_load_path(ctx, dir, specifier, lookup))
}

/// The files that a load path gives for `target`, in lookup order. Less adds
/// only its own extension.
fn load_path_candidates(target: &Path, lookup: StyleLookup) -> Vec<PathBuf> {
    let mut candidates = stylesheet_candidates(target, lookup);
    if lookup == StyleLookup::Less && !is_style_file(target) {
        candidates.retain(|path| StyleLanguage::Less.is_syntax_of(path));
    }
    candidates
}

fn find_in_load_path(
    ctx: &ResolveContext<'_>,
    dir: &Path,
    specifier: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    let target = normalize_path_lexically(&dir.join(specifier));
    if !target.starts_with(ctx.root) {
        return None;
    }
    let candidates = load_path_candidates(&target, lookup);
    if let Some(file_id) = candidates
        .iter()
        .find_map(|candidate| lookup_stylesheet_path(candidate, ctx))
    {
        return Some(ResolveResult::InternalModule(file_id));
    }
    // The file index has no file of `node_modules` and no ignored file.
    let file = candidates.into_iter().find(|path| path.traced_is_file())?;
    Some(match extract_package_name_from_node_modules_path(&file) {
        Some(package) => ResolveResult::NpmPackage(package),
        None => ResolveResult::ExternalFile(file),
    })
}

/// Add the other files that an import can load through the load paths.
///
/// Two applications can compile one stylesheet with different load paths, and a
/// condition or `unshift` in a config can change the order. So each file with
/// the name is in use.
///
/// A bare name without a file uses each stylesheet of the project whose path ends
/// with it when the config has unknown load paths. A name without a match then
/// gives no finding when the config is above the stylesheet, because the file
/// can exist.
pub(super) fn apply_config_load_paths(resolved: &mut [ResolvedModule], ctx: &ResolveContext<'_>) {
    if ctx.style_load_paths.is_empty() {
        return;
    }
    let mut stylesheets: Option<StylesheetsByName<'_>> = None;
    for module in resolved {
        let mut added = Vec::new();
        for import in &mut module.resolved_imports {
            let lookup = style_lookup(import.info.style, &module.path);
            if !lookup.reads_load_paths() {
                continue;
            }
            let Some(name) = package_path(import.info.style, &import.info.source)
                .filter(|name| !name.contains(':') && !name.starts_with('.'))
            else {
                continue;
            };
            let files = match import.target {
                ResolveResult::InternalModule(target) => {
                    let files = load_path_files(ctx, &module.path, name, lookup);
                    if files.first() != Some(&target) {
                        continue;
                    }
                    files
                }
                ResolveResult::Unresolvable(_) => {
                    let mut configs = configs_for(ctx, &module.path, lookup);
                    configs.retain(|config| config.can_load_unknown_files(ctx.root));
                    if configs.is_empty() {
                        continue;
                    }
                    let files = stylesheets
                        .get_or_insert_with(|| StylesheetsByName::new(ctx))
                        .ending_with(name, lookup);
                    let is_below_config = configs
                        .iter()
                        .any(|config| module.path.starts_with(&config.config_dir));
                    if files.is_empty() && is_below_config {
                        import.target = ResolveResult::ExternalFile(PathBuf::from(name));
                    }
                    files
                }
                _ => continue,
            };
            let Some((first, others)) = files.split_first() else {
                continue;
            };
            import.target = ResolveResult::InternalModule(*first);
            added.extend(others.iter().map(|file_id| ResolvedImport {
                info: ImportInfo::new(
                    import.info.source.clone(),
                    ImportedName::Namespace,
                    String::new(),
                ),
                target: ResolveResult::InternalModule(*file_id),
            }));
        }
        module.resolved_imports.extend(added);
    }
}

/// Each project file that a load path gives for `name`, in lookup order.
fn load_path_files(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    name: &str,
    lookup: StyleLookup,
) -> Vec<FileId> {
    let mut files = Vec::new();
    for dir in load_dirs(ctx, from_file, lookup) {
        if let Some(ResolveResult::InternalModule(file_id)) =
            find_in_load_path(ctx, dir, name, lookup)
            && !files.contains(&file_id)
        {
            files.push(file_id);
        }
    }
    files
}

/// The stylesheets of the project by file name, so that a lookup does not read
/// each stylesheet.
struct StylesheetsByName<'p>(FxHashMap<&'p OsStr, Vec<(&'p Path, FileId)>>);

impl<'p> StylesheetsByName<'p> {
    fn new(ctx: &ResolveContext<'p>) -> Self {
        let mut by_name: FxHashMap<&OsStr, Vec<(&Path, FileId)>> = FxHashMap::default();
        for (path, file_id) in ctx.raw_path_to_id {
            if let Some(name) = path.file_name().filter(|_| is_style_file(path)) {
                by_name.entry(name).or_default().push((path, *file_id));
            }
        }
        for files in by_name.values_mut() {
            files.sort_unstable_by_key(|(path, _)| *path);
        }
        Self(by_name)
    }

    /// The files whose path ends with `name`, by full path segments.
    fn ending_with(&self, name: &str, lookup: StyleLookup) -> Vec<FileId> {
        load_path_candidates(Path::new(name), lookup)
            .iter()
            .flat_map(|candidate| {
                let files = candidate.file_name().and_then(|name| self.0.get(name));
                files
                    .into_iter()
                    .flatten()
                    .filter(move |(path, _)| path.ends_with(candidate))
                    .map(|(_, file_id)| *file_id)
            })
            .collect()
    }
}
