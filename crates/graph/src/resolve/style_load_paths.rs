//! The load paths that a bundler config gives to Sass, such as
//! `css.preprocessorOptions.scss.loadPaths` of Vite.

use std::cmp::Reverse;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportInfo, ImportedName, StyleImport};
use rustc_hash::FxHashMap;

use super::fallbacks::{
    extract_package_name_from_node_modules_path, lookup_scss_path, normalize_path_lexically,
};
use super::path_info::is_bare_specifier;
use super::style_context::{
    StyleLookup, is_project_stylesheet, is_style_file, stylesheet_candidates, uses_sass_lookup,
};
use super::types::{ResolveContext, ResolveResult, ResolvedImport, ResolvedModule};
use super::url_suffix::installed_package_dir;
use crate::read_trace::TracedPath;

/// The Sass syntax that a load path option applies to. A bundler has separate
/// options for the two syntaxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SassSyntax {
    /// The `.scss` syntax.
    Scss,
    /// The indented `.sass` syntax.
    Sass,
}

impl SassSyntax {
    fn is_syntax_of(self, file: &Path) -> bool {
        let extension = match self {
            Self::Scss => "scss",
            Self::Sass => "sass",
        };
        file.extension().is_some_and(|found| found == extension)
    }
}

/// The load paths that one bundler config gives to one Sass syntax.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StyleLoadPaths {
    /// The directory of the config file.
    pub config_dir: PathBuf,
    /// The syntax whose options set the load paths.
    pub syntax: SassSyntax,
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
/// file goes first, with the options of its own syntax before the others. A file
/// of one syntax can load a file of the other syntax, and the options of the entry
/// file stay active. So the options of both apply. The other configs follow,
/// because an application can compile the stylesheets of another package.
fn configs_for<'c>(ctx: &ResolveContext<'c>, from_file: &Path) -> Vec<&'c StyleLoadPaths> {
    let mut configs: Vec<_> = ctx.style_load_paths.iter().collect();
    configs.sort_by_key(|config| {
        let depth = from_file
            .starts_with(&config.config_dir)
            .then(|| config.config_dir.components().count());
        Reverse((depth, config.syntax.is_syntax_of(from_file)))
    });
    configs
}

/// The directories that a Sass import reads after its other lookups.
fn load_dirs<'c>(ctx: &ResolveContext<'c>, from_file: &Path) -> Vec<&'c Path> {
    configs_for(ctx, from_file)
        .into_iter()
        .flat_map(|config| config.dirs.iter().map(PathBuf::as_path))
        .filter(|dir| dir.starts_with(ctx.root))
        .collect()
}

/// Look up a Sass import in the load paths of the bundler configs. They go last,
/// so the lookup runs only when `target`, the result of the other lookups, is no
/// stylesheet and no package of the project.
pub(super) fn try_config_load_paths(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
    target: &ResolveResult,
) -> Option<ResolveResult> {
    if ctx.style_load_paths.is_empty()
        || !uses_sass_lookup(style, from_file)
        || specifier.contains(':')
        || specifier.starts_with('/')
        || !is_missing(ctx, from_file, target)
    {
        return None;
    }
    load_dirs(ctx, from_file)
        .into_iter()
        .find_map(|dir| find_in_load_path(ctx, dir, specifier))
}

/// Whether the other lookups found nothing that the import can load.
fn is_missing(ctx: &ResolveContext<'_>, from_file: &Path, target: &ResolveResult) -> bool {
    match target {
        ResolveResult::Unresolvable(_) => true,
        // The main resolver can select the component that holds the style block.
        ResolveResult::InternalModule(_) => !is_project_stylesheet(ctx, target),
        ResolveResult::NpmPackage(package) => {
            !ctx.package_manifests
                .declares_dependency(from_file, package)
                && installed_package_dir(from_file, package).is_none()
        }
        _ => false,
    }
}

fn find_in_load_path(
    ctx: &ResolveContext<'_>,
    dir: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    let target = normalize_path_lexically(&dir.join(specifier));
    if !target.starts_with(ctx.root) {
        return None;
    }
    let candidates = stylesheet_candidates(&target, StyleLookup::Sass);
    if let Some(file_id) = candidates
        .iter()
        .find_map(|candidate| lookup_scss_path(candidate, ctx))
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
/// When a config has unknown load paths, a bare name also uses each stylesheet of
/// the project whose path ends with it. A name without a match then gives no
/// finding, because the file can exist. This applies to a stylesheet below that
/// config, and to one without a config with load paths above it, such as a file
/// of a shared package.
pub(super) fn apply_config_load_paths(resolved: &mut [ResolvedModule], ctx: &ResolveContext<'_>) {
    if ctx.style_load_paths.is_empty() {
        return;
    }
    let mut stylesheets: Option<StylesheetsByName<'_>> = None;
    for module in resolved {
        let mut added = Vec::new();
        for import in &mut module.resolved_imports {
            let Some(name) = load_path_name(&import.info, &module.path) else {
                continue;
            };
            let mut targets =
                load_path_targets(ctx, &mut stylesheets, &module.path, name, &import.target)
                    .into_iter();
            let Some(first) = targets.next() else {
                continue;
            };
            import.target = first;
            added.extend(targets.map(|target| ResolvedImport {
                info: ImportInfo::new(
                    import.info.source.clone(),
                    ImportedName::Namespace,
                    String::new(),
                ),
                target,
            }));
        }
        module.resolved_imports.extend(added);
    }
}

/// The name that a Sass import looks up in the load paths. `None` for an import
/// that does not read them.
fn load_path_name<'i>(info: &'i ImportInfo, from_file: &Path) -> Option<&'i str> {
    if info.style == StyleImport::CssFromSass || !uses_sass_lookup(info.style, from_file) {
        return None;
    }
    // The extractor writes the bare name `theme` as `./theme`.
    let source = info.source.as_str();
    let name = source.strip_prefix("./").unwrap_or(source);
    (is_bare_specifier(name) && !name.contains(':')).then_some(name)
}

/// Each target that the load paths give for `name`. Empty when the import keeps
/// `target`, the result of the other lookups.
fn load_path_targets<'p>(
    ctx: &ResolveContext<'p>,
    stylesheets: &mut Option<StylesheetsByName<'p>>,
    from_file: &Path,
    name: &str,
    target: &ResolveResult,
) -> Vec<ResolveResult> {
    let mut files = match target {
        ResolveResult::InternalModule(target) => {
            let files = load_path_files(ctx, from_file, name);
            if files.first() != Some(target) {
                return Vec::new();
            }
            files
        }
        ResolveResult::Unresolvable(_) => Vec::new(),
        _ => return Vec::new(),
    };
    let configs = configs_for(ctx, from_file);
    if configs
        .iter()
        .any(|config| config.can_load_unknown_files(ctx.root))
    {
        let by_name = stylesheets.get_or_insert_with(|| StylesheetsByName::new(ctx));
        for file_id in by_name.ending_with(name) {
            if !files.contains(&file_id) {
                files.push(file_id);
            }
        }
        // An internal target is always in `files`, so an empty list means that
        // the import is unresolved.
        if files.is_empty() && can_be_unknown(&configs, ctx, from_file) {
            return vec![ResolveResult::ExternalFile(PathBuf::from(name))];
        }
    }
    files
        .into_iter()
        .map(ResolveResult::InternalModule)
        .collect()
}

/// Whether a name without a file in the project can be a file of an unknown load
/// path.
fn can_be_unknown(configs: &[&StyleLoadPaths], ctx: &ResolveContext<'_>, from_file: &Path) -> bool {
    let mut above = configs
        .iter()
        .filter(|config| from_file.starts_with(&config.config_dir))
        .peekable();
    above.peek().is_none() || above.any(|config| config.can_load_unknown_files(ctx.root))
}

/// Each project file that a load path gives for `name`, in lookup order.
fn load_path_files(ctx: &ResolveContext<'_>, from_file: &Path, name: &str) -> Vec<FileId> {
    let mut files = Vec::new();
    for dir in load_dirs(ctx, from_file) {
        if let Some(ResolveResult::InternalModule(file_id)) = find_in_load_path(ctx, dir, name)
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
    fn ending_with(&self, name: &str) -> Vec<FileId> {
        stylesheet_candidates(Path::new(name), StyleLookup::Sass)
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
