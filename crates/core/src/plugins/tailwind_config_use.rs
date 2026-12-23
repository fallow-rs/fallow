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
use fallow_extract::css::{CssDirective, extract_css_import_sources};
use fallow_io::path_guard::lexically_normalized;
use fallow_types::extract::StyleImport;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::discover::DiscoveredFile;
use crate::discover::package_major::package_major;
use crate::discover::project_read::read_project_file;

/// The name of the file without its extension.
const STEM: &str = "tailwind.config";

const EXTENSIONS: &[&str] = &["js", "cjs", "mjs", "ts", "cts", "mts"];

/// The first major that does not find the file by its name.
const FIRST_EXPLICIT_MAJOR: u64 = 4;

/// The Nuxt module that finds the file by its name for each layer.
const NUXT_MODULE: &str = "@nuxtjs/tailwindcss";

/// Tool configs with an option for the path of the file. Discovery does not
/// collect them.
const TOOL_CONFIGS: &[&str] = &[
    "package.json",
    "components.json",
    ".vscode/settings.json",
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.json5",
    ".prettierrc.yaml",
    ".prettierrc.yml",
    ".prettierrc.toml",
    ".prettierrc.js",
    ".prettierrc.cjs",
    ".prettierrc.mjs",
    ".prettierrc.ts",
    ".prettierrc.cts",
    ".prettierrc.mts",
    ".eslintrc",
    ".eslintrc.json",
    ".eslintrc.yaml",
    ".eslintrc.yml",
    ".eslintrc.js",
    ".eslintrc.cjs",
];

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
        path.parent()
            .and_then(|dir| package_major("tailwindcss", dir, root))
            .is_some_and(|major| major >= FIRST_EXPLICIT_MAJOR)
    });

    let package_dirs = workspace_pkgs.iter().map(|(ws, _)| ws.root.as_path());
    let tool_configs = tool_configs(root, &open, package_dirs);
    drop_named(&mut open, &tool_configs, root);
    // Most projects name the file in a stylesheet, so those files go first.
    let (styles, others): (Vec<&Path>, Vec<&Path>) = files
        .iter()
        .map(|file| file.path.as_path())
        .partition(|path| style_syntax(path).is_some());
    drop_named(&mut open, &styles, root);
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

fn is_tailwind_config(path: &Path) -> bool {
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
            || range
                .strip_prefix("npm:tailwindcss@")
                .is_some_and(|range| !names_explicit_major(range))
    })
}

fn names_explicit_major(range: &str) -> bool {
    let digits = range.trim_start_matches(|c: char| !c.is_ascii_digit());
    digits
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|major| major.parse::<u64>().ok())
        .is_some_and(|major| major >= FIRST_EXPLICIT_MAJOR)
}

/// The tool config paths of each package, and of each folder between a
/// candidate and the project root.
fn tool_configs<'a>(
    root: &'a Path,
    candidates: &[&'a Path],
    package_dirs: impl Iterator<Item = &'a Path>,
) -> Vec<PathBuf> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let dirs: FxHashSet<&Path> = candidates
        .iter()
        .flat_map(|path| dirs_up_to(path, root))
        .chain(package_dirs)
        .collect();
    dirs.into_iter()
        .flat_map(|dir| TOOL_CONFIGS.iter().map(|name| dir.join(name)))
        .collect()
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
            let mentions = read_project_file(root, reader)
                .map(|text| mentions(reader, &text))
                .unwrap_or_default();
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
enum Mention {
    /// A path whose folder is relative to the file, or to a folder above it.
    Relative(String),
    /// A path behind an alias, a package or an expression. The folder is the
    /// part after that unknown start.
    Suffix(PathBuf),
}

impl Mention {
    fn names(&self, candidate: &Path, reader: &Path, root: &Path) -> bool {
        let Some(dir) = candidate.parent() else {
            return false;
        };
        match self {
            Self::Relative(folder) => {
                dirs_up_to(reader, root).any(|base| lexically_normalized(&base.join(folder)) == dir)
            }
            Self::Suffix(suffix) => dir.ends_with(suffix),
        }
    }

    /// `folder` is the text of the path in front of the file name.
    fn of_folder(folder: &str, is_code: bool) -> Self {
        // Code can join a bare file name to a folder that is not in the text.
        if folder.is_empty() && is_code {
            return Self::Suffix(PathBuf::new());
        }
        if folder.is_empty() || folder.starts_with('.') {
            return Self::Relative(folder.to_owned());
        }
        let segments: Vec<&str> = folder.trim_end_matches('/').split('/').collect();
        let unknown = if folder.starts_with('@') && segments[0].len() > 1 {
            2
        } else {
            1
        };
        let after_parents = segments
            .iter()
            .rposition(|segment| matches!(*segment, "." | ".."))
            .map_or(0, |index| index + 1);
        Self::Suffix(segments.iter().skip(unknown.max(after_parents)).collect())
    }
}

/// The places where `text`, the content of the file `reader`, names a config.
fn mentions(reader: &Path, text: &str) -> Vec<Mention> {
    if let Some(syntax) = style_syntax(reader) {
        if !text.contains("@config") {
            return Vec::new();
        }
        return extract_css_import_sources(text, syntax)
            .iter()
            .filter(|source| source.directive == CssDirective::Config)
            .flat_map(|source| {
                if source.raw.contains("#{") || source.raw.contains("@{") {
                    vec![Mention::Suffix(PathBuf::new())]
                } else {
                    path_mentions(&source.raw, false)
                }
            })
            .collect();
    }
    path_mentions(text, crate::discover::has_source_extension(reader))
}

fn path_mentions(text: &str, is_code: bool) -> Vec<Mention> {
    text.match_indices(STEM)
        .filter(|(at, _)| is_config_extension(&text[at + STEM.len()..]))
        .filter_map(|(at, _)| {
            let before = &text[..at];
            let start = before
                .rfind(|c: char| !(c.is_alphanumeric() || "_-./@~$#".contains(c)))
                .map_or(0, |index| {
                    index + before[index..].chars().next().map_or(1, char::len_utf8)
                });
            let folder = &before[start..];
            (folder.is_empty() || folder.ends_with('/'))
                .then(|| Mention::of_folder(folder, is_code))
        })
        .collect()
}

/// `rest` follows the file stem. The name of another file, such as
/// `tailwind.config.css`, is no mention. A path without an extension ends at a
/// quote. The browser build of Tailwind has a `tailwind.config = {}` setting.
fn is_config_extension(rest: &str) -> bool {
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let Some(extension) = rest.strip_prefix('.') else {
        return rest.starts_with(['"', '\'', '`']);
    };
    let word = extension
        .find(|c: char| !is_name(c))
        .map_or(extension, |end| &extension[..end]);
    word.is_empty() || EXTENSIONS.contains(&word)
}

fn style_syntax(path: &Path) -> Option<StyleImport> {
    match path.extension()?.to_str()? {
        "css" => Some(StyleImport::Css),
        "scss" | "sass" => Some(StyleImport::Sass),
        "less" => Some(StyleImport::Less),
        _ => None,
    }
}
