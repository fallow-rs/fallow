//! Credits for the compiler package of a stylesheet language.
//!
//! Vite, webpack and the Angular CLI load `less`, `stylus` or `sugarss` when
//! the project has a stylesheet in that language. No source file imports the
//! package, so the stylesheets of the module graph are the evidence of use.

use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::discover::FileId;
use crate::{extract, graph};

/// Each compiler package, with the file extensions that need it. The `lang`
/// attribute of a `<style>` block has the same values.
const PREPROCESSORS: &[(&str, &[&str])] = &[
    ("less", &["less"]),
    ("stylus", &["styl", "stylus"]),
    ("sugarss", &["sss"]),
];

/// Credit each declared compiler package to the reachable modules that need it.
///
/// The use is recorded as a build-time use, so a devDependency stays valid. The
/// graph cache does not hold these credits: each run applies them to a built or
/// a loaded graph.
pub fn credit_style_preprocessors(
    graph: &mut graph::ModuleGraph,
    modules: &[extract::ModuleInfo],
    declared_packages: &FxHashSet<String>,
    excluded: &FxHashSet<FileId>,
) {
    let declared: Vec<_> = PREPROCESSORS
        .iter()
        .filter(|(package, _)| declared_packages.contains(*package))
        .collect();
    if declared.is_empty() {
        return;
    }

    let credits: Vec<(&str, FileId)> = modules
        .par_iter()
        .filter(|module| !excluded.contains(&module.file_id))
        .flat_map_iter(|module| {
            let file_id = module.file_id;
            let languages = graph
                .module(file_id)
                .filter(|node| node.is_reachable())
                .map(|node| style_languages(&node.path, module))
                .unwrap_or_default();
            declared
                .iter()
                .filter(move |(_, extensions)| {
                    languages
                        .iter()
                        .any(|language| extensions.contains(&language.as_str()))
                })
                .map(move |(package, _)| (*package, file_id))
        })
        .collect();

    for (package, file_id) in credits {
        for usage in [&mut graph.package_usage, &mut graph.asset_package_usage] {
            usage.entry(package.to_owned()).or_default().push(file_id);
        }
    }
}

/// The languages of the module itself, of the stylesheets that it imports and
/// of its `<style lang>` blocks, in lower case. An import counts by its
/// specifier, because the graph has no module for a Stylus or SugarSS file.
fn style_languages(path: &Path, module: &extract::ModuleInfo) -> FxHashSet<String> {
    let imports = module.imports.iter().map(|import| import.source.as_str());
    let dynamic_imports = module
        .dynamic_imports
        .iter()
        .map(|import| import.source.as_str());
    let mut languages: FxHashSet<String> = imports
        .chain(dynamic_imports)
        .map(|source| Path::new(source.split('?').next().unwrap_or(source)))
        .chain(std::iter::once(path))
        .filter_map(|file| file.extension()?.to_str())
        .map(str::to_ascii_lowercase)
        .collect();
    if has_style_blocks(path)
        && let Ok(source) = std::fs::read_to_string(path)
    {
        languages.extend(
            extract::extract_sfc_styles(&source)
                .into_iter()
                .filter_map(|style| style.lang)
                .map(|lang| lang.to_ascii_lowercase()),
        );
    }
    languages
}

fn has_style_blocks(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "vue" || ext == "svelte" || ext == "astro")
}
