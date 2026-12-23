//! The Sass and Less load paths of a Vite config.

use std::path::{Path, PathBuf};

use fallow_graph::resolve::{StyleLanguage, StyleLoadPaths};

use super::PluginResult;
use super::config_parser::{self, ParsedConfigAst};
use crate::discover::package_major::package_major;
use crate::discover::project_read::config_project_root;

/// The load path options that one stylesheet language reads.
#[derive(Clone, Copy, Debug)]
struct LoadPathOptions {
    keys: &'static [&'static str],
    /// The legacy Sass API reads the working directory before the option, and
    /// also without it.
    reads_working_dir: bool,
}

const LESS: LoadPathOptions = LoadPathOptions {
    keys: &["paths"],
    // The resolver adds the working directory of Less.
    reads_working_dir: false,
};
const MODERN_SASS: LoadPathOptions = LoadPathOptions {
    keys: &["loadPaths"],
    reads_working_dir: false,
};
const LEGACY_SASS: LoadPathOptions = LoadPathOptions {
    keys: &["includePaths"],
    reads_working_dir: true,
};
const MODERN_AND_LEGACY_SASS: LoadPathOptions = LoadPathOptions {
    keys: &["loadPaths", "includePaths"],
    reads_working_dir: true,
};

/// Record the load paths of `css.preprocessorOptions` in the Vite config object
/// at `prefix`. The prefix is empty for `vite.config.*`, and `["vite"]` for the
/// `vite` block of another config.
pub(super) fn add_style_load_paths(
    result: &mut PluginResult,
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
    prefix: &[&str],
) {
    let config_dir = ast.path.parent().unwrap_or(root);
    let project_root = config_project_root(root);
    let vite_major = package_major("vite", config_dir, &project_root);
    let has_options = ast.source.contains("preprocessorOptions");
    for (block, language) in [
        ("scss", StyleLanguage::Scss),
        ("sass", StyleLanguage::Sass),
        ("less", StyleLanguage::Less),
    ] {
        let option = |key| {
            let mut path = prefix.to_vec();
            path.extend(["css", "preprocessorOptions", block, key]);
            path
        };
        let options = if language == StyleLanguage::Less {
            LESS
        } else {
            let api = match ast.string(&option("api")) {
                Some(api) => SassApi::Named(api),
                None if ast.sets_option(&option("api")) => SassApi::Unknown,
                None => SassApi::Default,
            };
            sass_options(vite_major, &api)
        };
        let mut paths: Vec<String> = Vec::new();
        if options.reads_working_dir {
            paths.push(".".to_owned());
        }
        let mut has_unknown_dirs = false;
        if has_options {
            for key in options.keys {
                let list = ast.path_list(&option(key));
                has_unknown_dirs |= list.has_unknown || is_set_elsewhere(ast, prefix, key);
                paths.extend(list.paths);
            }
            // An importer can load a file from any directory.
            has_unknown_dirs |= language != StyleLanguage::Less
                && ["importers", "importer"].iter().any(|key| {
                    let list = ast.path_list(&option(key));
                    list.has_unknown || !list.paths.is_empty()
                });
        }
        let mut dirs: Vec<PathBuf> = Vec::new();
        for path in paths {
            // Vite reads a relative path from the working directory of the
            // build: the package, or the project root of a task runner.
            for base in [config_dir, root, project_root.as_path()] {
                let dir = config_parser::lexical_normalize(&base.join(&path));
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        if has_unknown_dirs || !dirs.is_empty() {
            result.style_load_paths.push(StyleLoadPaths {
                config_dir: config_dir.to_path_buf(),
                language,
                dirs,
                has_unknown_dirs,
            });
        }
    }
}

/// Whether the source sets `key` in a place that Fallow does not read, for
/// example in one of two objects that a config function returns.
fn is_set_elsewhere(ast: &ParsedConfigAst<'_, '_>, prefix: &[&str], key: &str) -> bool {
    let is_read = ["scss", "sass", "less"].iter().any(|block| {
        let mut path = prefix.to_vec();
        path.extend(["css", "preprocessorOptions", block, key]);
        ast.sets_option(&path)
    });
    !is_read && ast.source.contains(&format!("{key}:"))
}

/// The `api` option of a Sass block.
#[derive(Debug, PartialEq, Eq)]
enum SassApi {
    /// The config does not set the option.
    Default,
    Named(String),
    /// Fallow cannot read the value.
    Unknown,
}

/// The load path options that Vite passes on to the Sass API that it uses.
/// Sass ignores the option of the other API. Vite 7 has only the modern API,
/// Vite 6 uses it by default, and Vite 5 uses the legacy API by default. Vite
/// 5.4 is the first version that reads `api: "modern"`.
fn sass_options(vite_major: Option<u64>, api: &SassApi) -> LoadPathOptions {
    match (vite_major, api) {
        (Some(7..), _) | (Some(6), SassApi::Default) => MODERN_SASS,
        (_, SassApi::Named(name)) if name == "legacy" => LEGACY_SASS,
        (Some(6) | None, SassApi::Named(name)) if name.starts_with("modern") => MODERN_SASS,
        (Some(..=5), SassApi::Default) => LEGACY_SASS,
        _ => MODERN_AND_LEGACY_SASS,
    }
}
