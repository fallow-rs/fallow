//! The `tailwind.config.*` files that nothing loads.
//!
//! Tailwind 3 finds the file by its name. Tailwind 4 loads it only when a
//! stylesheet names it with `@config`. A project that moved to Tailwind 4 can
//! keep the old file, so the name alone does not show that the file is in use.
//!
//! A reader that Fallow does not know keeps the file in use. Therefore a source
//! file or a tool config that contains the path of the file counts as a reader,
//! also when no entry point reaches it.

use std::path::{Path, PathBuf};

use fallow_config::{PackageJson, ResolvedConfig};
use fallow_extract::css::extract_css_config_sources;
use fallow_io::path_guard::lexically_normalized;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use super::package_major::{package_major_is_at_least, range_starts_at};
use crate::discover::DiscoveredFile;
use crate::discover::project_read::read_project_file;

/// The name of the file without its extension.
const STEM: &str = "tailwind.config";

const EXTENSIONS: &[&str] = &["js", "cjs", "mjs", "ts", "cts", "mts"];

/// The first major that does not find the file by its name.
const FIRST_EXPLICIT_MAJOR: u64 = 4;

/// The Nuxt module that finds the file by its name for each layer.
const NUXT_MODULE: &str = "@nuxtjs/tailwindcss";

/// The editor settings with an option for the path of the file. Git often
/// ignores this file.
const EDITOR_SETTINGS: &str = ".vscode/settings.json";

/// Stylesheets that are not in the source files.
const OTHER_STYLES: &[&str] = &["pcss", "postcss", "sss"];

/// The Tailwind config files of the project that nothing loads.
pub fn unloaded_configs(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    root_pkg: Option<&PackageJson>,
    workspace_pkgs: &[(fallow_config::WorkspaceInfo, PackageJson)],
) -> FxHashSet<PathBuf> {
    let root = config.root.as_path();
    let mut open: Vec<&Path> = files
        .iter()
        .map(|file| file.path.as_path())
        .filter(|path| is_tailwind_config(path))
        .collect();
    if open.is_empty() || settings_name_the_file(config) {
        return FxHashSet::default();
    }
    let manifests = || {
        root_pkg
            .into_iter()
            .chain(workspace_pkgs.iter().map(|(_, pkg)| pkg))
    };
    if manifests().any(loads_by_name) {
        return FxHashSet::default();
    }
    open.retain(|path| {
        path.parent().is_some_and(|dir| {
            package_major_is_at_least("tailwindcss", dir, root, FIRST_EXPLICIT_MAJOR)
        })
    });

    // Most projects name the file in a stylesheet, so those files go first.
    let (styles, others): (Vec<&Path>, Vec<&Path>) = files
        .iter()
        .map(|file| file.path.as_path())
        .partition(|path| style_reader(path).is_some());
    drop_named(&mut open, &styles, root);
    if !open.is_empty() {
        let package_dirs = workspace_pkgs.iter().map(|(ws, _)| ws.root.as_path());
        let readers = other_readers(root, package_dirs);
        drop_named(&mut open, &readers, root);
    }
    let unread: FxHashSet<&Path> = open.iter().copied().collect();
    let others: Vec<&Path> = others
        .into_iter()
        .filter(|path| !unread.contains(path))
        .collect();
    drop_named(&mut open, &others, root);
    // A config that is in use can load another one, for example as a preset.
    let mut in_use: Vec<&Path> = Vec::new();
    loop {
        in_use.clear();
        in_use.extend(unread.iter().filter(|path| !open.contains(path)));
        let before = open.len();
        drop_named(&mut open, &in_use, root);
        if open.len() == before {
            return open.into_iter().map(Path::to_path_buf).collect();
        }
    }
}

pub fn is_tailwind_config(path: &Path) -> bool {
    path.file_stem().is_some_and(|stem| stem == STEM)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| EXTENSIONS.contains(&ext))
}

/// The Fallow config names the file, as an entry or in a plugin definition.
fn settings_name_the_file(config: &ResolvedConfig) -> bool {
    config
        .entry_patterns
        .iter()
        .chain(&config.dynamically_loaded)
        .any(|pattern| pattern.contains(STEM))
        || config.external_plugins.iter().any(|plugin| {
            serde_json::to_string(plugin).is_ok_and(|definition| definition.contains(STEM))
        })
}

/// The package declares a tool that finds the file by its name: the Nuxt
/// module, or an older Tailwind under another name.
fn loads_by_name(pkg: &PackageJson) -> bool {
    [
        &pkg.dependencies,
        &pkg.dev_dependencies,
        &pkg.peer_dependencies,
        &pkg.optional_dependencies,
    ]
    .into_iter()
    .flatten()
    .flatten()
    .any(|(name, range)| {
        name == NUXT_MODULE
            || (range.starts_with("npm:tailwindcss")
                && !range_starts_at(range, FIRST_EXPLICIT_MAJOR))
    })
}

/// The files outside the source files that can name a config: manifests, tool
/// configs in each folder, and stylesheets of other languages.
fn other_readers<'a>(root: &'a Path, package_dirs: impl Iterator<Item = &'a Path>) -> Vec<PathBuf> {
    let sources = fallow_config::IgnoreFileSources {
        git_ignore: true,
        git_exclude: true,
        git_global: true,
    };
    let walk = fallow_config::checked_walk_builder(
        root,
        sources,
        fallow_config::WalkKind::Serial,
        |entry| {
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            let name = entry.file_name().to_string_lossy();
            let allowed =
                !is_dir || entry.depth() == 0 || (!name.starts_with('.') && name != "node_modules");
            if is_dir && allowed {
                crate::discover::project_read::record_traced_walk_dir(entry.path());
            }
            allowed
        },
    );
    std::iter::once(root)
        .chain(package_dirs)
        .map(|dir| dir.join(EDITOR_SETTINGS))
        .chain(
            walk.build()
                .flatten()
                .map(ignore::DirEntry::into_path)
                .filter(|path| is_other_reader(path)),
        )
        .collect()
}

fn is_other_reader(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let extension = path.extension().and_then(|ext| ext.to_str());
    matches!(name, "package.json" | "components.json")
        || is_project_config(name)
        || name.starts_with(".prettierrc")
        || name.starts_with(".eslintrc")
        || name.starts_with(".oxfmtrc")
        || name.starts_with(".oxlintrc")
        || extension.is_some_and(|ext| OTHER_STYLES.contains(&ext))
        // Production mode leaves these files out of the source files.
        || (name.contains(".config.")
            && !name.starts_with(STEM)
            && extension.is_some_and(|ext| EXTENSIONS.contains(&ext)))
}

/// A `tsconfig` or `jsconfig` file.
fn is_project_config(name: &str) -> bool {
    (name.starts_with("tsconfig") || name.starts_with("jsconfig"))
        && Path::new(name).extension().is_some_and(|ext| ext == "json")
}

/// Whether a change of `source`, the text of the file `path`, can change which
/// config files are in use.
pub fn can_name_a_config(path: &Path, source: &str) -> bool {
    !mentions(path, source).is_empty()
}

/// The folders from the one that holds `path` up to `root`.
fn dirs_up_to<'a>(path: &'a Path, root: &'a Path) -> impl Iterator<Item = &'a Path> {
    path.ancestors()
        .skip(1)
        .take_while(move |dir| dir.starts_with(root))
}

/// Remove each candidate that one of `readers` names.
fn drop_named<P: AsRef<Path> + Sync>(candidates: &mut Vec<&Path>, readers: &[P], root: &Path) {
    if candidates.is_empty() {
        return;
    }
    let named: FxHashSet<usize> = readers
        .par_iter()
        .flat_map_iter(|reader| {
            let reader = reader.as_ref();
            let mentions =
                read_project_file(root, reader).map_or_default(|text| mentions(reader, &text));
            if mentions.is_empty() {
                return Vec::new();
            }
            candidates
                .iter()
                .enumerate()
                .filter(|(_, candidate)| {
                    mentions
                        .iter()
                        .any(|mention| mention.names(candidate, reader, root))
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>()
        })
        .collect();
    let mut index = 0;
    candidates.retain(|_| {
        index += 1;
        !named.contains(&(index - 1))
    });
}

/// One place where a file names a Tailwind config.
#[derive(Debug, PartialEq, Eq)]
struct Mention {
    folder: Folder,
    extension: PathExtension,
}

/// The extension of a mentioned path.
#[derive(Debug, PartialEq, Eq)]
enum PathExtension {
    /// The path has no extension, or a glob.
    Any,
    Named(String),
}

/// The folder of a mentioned path.
#[derive(Debug, PartialEq, Eq)]
enum Folder {
    /// Relative to the folder of the file that has the path.
    Here(String),
    /// Relative to that folder or to a folder above it, because a tool can
    /// start in each of them.
    HereOrAbove(String),
    /// Behind an alias, a package or an expression. This is the part after that
    /// unknown start.
    Unknown(PathBuf),
}

impl Mention {
    fn names(&self, candidate: &Path, reader: &Path, root: &Path) -> bool {
        let Some(dir) = candidate.parent() else {
            return false;
        };
        let is_folder = match &self.folder {
            Folder::Here(folder) => reader
                .parent()
                .is_some_and(|base| lexically_normalized(&base.join(folder)) == dir),
            Folder::HereOrAbove(folder) => {
                dirs_up_to(reader, root).any(|base| lexically_normalized(&base.join(folder)) == dir)
            }
            Folder::Unknown(suffix) => dir.ends_with(suffix),
        };
        // A script can import `x.ts` as `x.js`, but a file with the exact name
        // goes first.
        is_folder
            && match &self.extension {
                PathExtension::Any => true,
                PathExtension::Named(extension) => {
                    let named = candidate.with_extension(extension);
                    named == candidate || !crate::discover::project_read::is_probed_file(&named)
                }
            }
    }
}

impl Folder {
    /// `text` is the part of the path in front of the file name.
    fn of_path(text: &str, reader: Reader) -> Self {
        // A JSON file escapes the separator of Windows.
        let text = text.replace("\\\\", "/").replace('\\', "/");
        match reader {
            // Code can join a bare file name to a folder that is not in the text.
            Reader::Code if text.is_empty() => return Self::Unknown(PathBuf::new()),
            Reader::Stylesheet if text.starts_with('.') => return Self::Here(text),
            // Sass and Less inline partials before Tailwind runs, so a relative
            // `@config` path resolves against the entry stylesheet, not the partial.
            Reader::PreprocessedStylesheet => {}
            _ if text.is_empty() || text.starts_with('.') => return Self::HereOrAbove(text),
            _ => {}
        }
        let segments: Vec<&str> = text.trim_end_matches('/').split('/').collect();
        let unknown = if text.starts_with('@') && segments[0].len() > 1 {
            2
        } else {
            1
        };
        let after_parents = segments
            .iter()
            .rposition(|segment| matches!(*segment, "." | ".."))
            .map_or(0, |index| index + 1);
        Self::Unknown(segments.iter().skip(unknown.max(after_parents)).collect())
    }
}

/// The kind of a file that names a config.
#[derive(Clone, Copy)]
enum Reader {
    Stylesheet,
    PreprocessedStylesheet,
    Code,
    Tool,
}

/// The places where `text`, the content of the file `reader`, names a config.
fn mentions(reader: &Path, text: &str) -> Vec<Mention> {
    if let Some((kind, has_line_comments)) = style_reader(reader) {
        if !text.contains("@config") {
            return Vec::new();
        }
        return extract_css_config_sources(text, has_line_comments)
            .into_iter()
            .flat_map(|raw| {
                if raw.contains("#{") || raw.contains("@{") {
                    vec![Mention {
                        folder: Folder::Unknown(PathBuf::new()),
                        extension: PathExtension::Any,
                    }]
                } else {
                    path_mentions(&format!("'{raw}'"), kind)
                }
            })
            .collect();
    }
    let name = reader.file_name().and_then(|name| name.to_str());
    if name.is_some_and(is_project_config) {
        return path_mentions(alias_section(text), Reader::Tool);
    }
    let kind = if crate::discover::has_source_extension(reader) {
        Reader::Code
    } else {
        Reader::Tool
    };
    path_mentions(text, kind)
}

/// The `paths` object of a `tsconfig` text. An import can name the config by an
/// alias from this object. The other options only select files for the compiler.
fn alias_section(text: &str) -> &str {
    let Some(start) = text.find("\"paths\"") else {
        return "";
    };
    let rest = &text[start..];
    &rest[..rest.find('}').unwrap_or(rest.len())]
}

fn path_mentions(text: &str, reader: Reader) -> Vec<Mention> {
    text.match_indices(STEM)
        .filter_map(|(at, _)| {
            let extension = config_extension(&text[at + STEM.len()..])?;
            let before = &text[..at];
            let start = before
                .rfind(|c: char| !(c.is_alphanumeric() || "_-./@~$#\\".contains(c)))
                .map_or(0, |index| {
                    index + before[index..].chars().next().map_or(1, char::len_utf8)
                });
            let folder = &before[start..];
            (folder.is_empty() || folder.ends_with(['/', '\\'])).then(|| Mention {
                folder: Folder::of_path(folder, reader),
                extension,
            })
        })
        .collect()
}

/// The extension of a path, from the text after the file stem. `None` means that
/// the text is no mention, such as `tailwind.config.css`. A path without an
/// extension ends at a quote. The browser build of Tailwind has a
/// `tailwind.config = {}` setting.
fn config_extension(rest: &str) -> Option<PathExtension> {
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let Some(extension) = rest.strip_prefix('.') else {
        return rest
            .starts_with(['"', '\'', '`', '\\'])
            .then_some(PathExtension::Any);
    };
    let word = extension
        .find(|c: char| !is_name(c))
        .map_or(extension, |end| &extension[..end]);
    // A glob, such as `tailwind.config.{js,ts}`.
    if word.is_empty() {
        return Some(PathExtension::Any);
    }
    EXTENSIONS
        .contains(&word)
        .then(|| PathExtension::Named(word.to_owned()))
}

/// The stylesheet reader kind and whether its syntax has `//` comments.
fn style_reader(path: &Path) -> Option<(Reader, bool)> {
    match path.extension()?.to_str()? {
        "css" => Some((Reader::Stylesheet, false)),
        "scss" | "sass" | "less" => Some((Reader::PreprocessedStylesheet, true)),
        // These languages have the quotes of CSS and `//` comments.
        ext if OTHER_STYLES.contains(&ext) => Some((Reader::Stylesheet, true)),
        _ => None,
    }
}
