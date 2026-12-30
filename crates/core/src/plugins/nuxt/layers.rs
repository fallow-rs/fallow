//! The local and outside layers that a Nuxt app reaches through `extends`.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::config_dirs::{AppDirs, LayerHost};
use super::config_parser::read_forms;
use super::{
    AUTO_LAYERS_DIR, LAYER_CONFIG_FILES, NUXT_CONFIG_FILES, auto_registered_layer_dirs,
    config_parser, default_nuxt_src_dir, extract_nuxt_src_dir, is_local_path, local_layer_dirs,
    project_read,
};
use crate::plugins::registry::push_missing;

/// Whether `dir` holds a Nuxt config inside the read scope of `root`: that makes it a layer.
pub(super) fn has_layer_config(root: &Path, dir: &Path) -> bool {
    LAYER_CONFIG_FILES
        .iter()
        .any(|file| project_read::is_probed_project_file(root, &dir.join(file)))
}

/// Keep the facts from a file for the duration of a layer walk. The local,
/// outside and package searches can all reach the same file.
struct LayerFile {
    entries: Vec<String>,
    configured_src_dir: Option<PathBuf>,
    compatibility_version: Option<f64>,
    local_layer_aliases: bool,
    settings: Option<super::AutoImportSettings>,
}

#[derive(Default)]
struct LayerFiles {
    files: FxHashMap<PathBuf, Option<LayerFile>>,
    read_settings: bool,
}

impl LayerFiles {
    fn read(&mut self, root: &Path, path: &Path) -> Option<&LayerFile> {
        let read_settings = self.read_settings;
        self.files
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                let source = project_read::read_project_file(root, path)?;
                Some(config_parser::ParsedConfigAst::with(&source, path, |ast| {
                    LayerFile {
                        entries: ast.string_array(&["extends"]),
                        configured_src_dir: extract_nuxt_src_dir(ast, root),
                        compatibility_version: ast.number(&["future", "compatibilityVersion"]),
                        local_layer_aliases: ast
                            .boolean(&["experimental", "localLayerAliases"])
                            .unwrap_or(true),
                        settings: read_settings.then(|| super::classify_config(ast)),
                    }
                }))
            })
            .as_ref()
    }
}

/// The value of `future.compatibilityVersion` in the Nuxt config of `root`.
pub(super) fn compatibility_version(root: &Path) -> Option<f64> {
    read_forms(
        || {
            let mut files = LayerFiles::default();
            NUXT_CONFIG_FILES
                .iter()
                .find_map(|file| files.read(root, &root.join(file))?.compatibility_version)
        },
        |version, original| *version = original.or(*version),
    )
}

/// The source directory of the Nuxt project in `root`: the `srcDir` of its
/// config, or the default of Nuxt.
pub(in crate::plugins) fn project_src_dir(root: &Path) -> PathBuf {
    let src_dir = read_forms(
        || {
            let mut files = LayerFiles::default();
            NUXT_CONFIG_FILES
                .iter()
                .find_map(|file| {
                    Some(
                        files
                            .read(root, &root.join(file))?
                            .configured_src_dir
                            .clone(),
                    )
                })
                .flatten()
        },
        |src_dir, original| *src_dir = original.or_else(|| src_dir.take()),
    );
    root.join(src_dir.unwrap_or_else(|| default_nuxt_src_dir(root)))
}

/// Visit settings in root and layer order, independent of discovery order.
pub(super) fn visit_settings(root: &Path, mut visit: impl FnMut(&super::AutoImportSettings)) {
    let (local, mut files) = read_forms(
        || {
            let mut files = LayerFiles {
                read_settings: true,
                ..LayerFiles::default()
            };
            (local_layer_roots(root, &mut files), files)
        },
        // The original form of a config decides its settings, but it does not
        // reach each layer.
        |(local, files), (original, original_files)| {
            push_missing(local, original);
            files.files.extend(original_files.files);
        },
    );
    for dir in std::iter::once(root.to_path_buf()).chain(local) {
        for file in NUXT_CONFIG_FILES {
            if let Some(settings) = files
                .read(root, &dir.join(file))
                .and_then(|f| f.settings.as_ref())
            {
                visit(settings);
            }
        }
    }
}

/// The app that uses the layer in `layer_dir`, or `None` when the config in
/// `layer_dir` is an app of its own. The app is a directory between `root` and
/// the layer. When a layer uses another layer, the outermost app counts,
/// because Nuxt merges every layer into that app.
pub(super) fn layer_host(root: &Path, layer_dir: &Path) -> Option<LayerHost> {
    let mut ancestors: Vec<&Path> = layer_dir
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .collect();
    ancestors.reverse();
    ancestors.into_iter().find_map(|host| {
        if !has_layer_config(root, host) {
            return None;
        }
        let mut files = LayerFiles::default();
        // Nuxt registers each directory in `layers/`, so the layers of the app
        // need no search.
        let uses_layer = layer_dir.parent() == Some(&host.join(AUTO_LAYERS_DIR))
            || local_layer_roots(host, &mut files)
                .iter()
                .any(|dir| dir == layer_dir);
        if !uses_layer {
            return None;
        }
        let app_dir = host.strip_prefix(root).ok()?.to_path_buf();
        NUXT_CONFIG_FILES.iter().find_map(|file| {
            let config = files.read(host, &host.join(file))?;
            let src_dir = config
                .configured_src_dir
                .clone()
                .unwrap_or_else(|| default_nuxt_src_dir(host));
            Some(LayerHost {
                dirs: AppDirs {
                    src_dir: app_dir.join(src_dir),
                    app_dir: app_dir.clone(),
                },
                local_layer_aliases: config.local_layer_aliases,
            })
        })
    })
}

pub(super) fn all_layer_roots(root: &Path) -> Vec<PathBuf> {
    read_forms(
        || {
            let mut files = LayerFiles::default();
            let mut local = local_layer_roots(root, &mut files);
            let outside = outside_layer_roots_from(root, &local, &mut files);
            local.extend(outside);
            local
        },
        push_missing,
    )
}

/// The absolute roots of every local layer that `root` uses: each local
/// `extends` entry of its `nuxt.config`, followed through the layers' own
/// `extends`, plus each `layers/<name>` directory. Mirrors the layers that
/// `resolve_config` models, so the auto-import sources and the entry patterns
/// cover the same directories.
fn local_layer_roots(root: &Path, files: &mut LayerFiles) -> Vec<PathBuf> {
    let mut layers: Vec<String> = auto_registered_layer_dirs(root);
    let mut pending: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for file in NUXT_CONFIG_FILES {
            let config_path = dir.join(file);
            let Some(config) = files.read(root, &config_path) else {
                continue;
            };
            let entries: Vec<_> = config
                .entries
                .iter()
                .filter(|entry| is_local_path(entry))
                .cloned()
                .collect();
            let src_dir = config
                .configured_src_dir
                .clone()
                .unwrap_or_else(|| default_nuxt_src_dir(root));
            let local = local_layer_dirs(&entries, &config_path, root, &src_dir);
            for layer in local {
                if !layers.contains(&layer) {
                    pending.push(root.join(&layer));
                    layers.push(layer);
                }
            }
        }
    }
    layers
        .into_iter()
        .map(|layer| config_parser::lexical_normalize(&root.join(layer)))
        .filter(|path| crate::discover::project_read::is_probed_dir_if_cached(path))
        .collect()
}

/// The layers outside `root` that `root` reaches by a relative path,
/// and the package names that the `extends` lists of
/// `root` and of its local layers name, such as `@acme/ui` for a layer that a
/// workspace package holds. Remote sources such as `github:` entries give a
/// name that matches no workspace, so they have no effect. One walk of the
/// local layers serves both lists.
pub fn extended_layers(root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    read_forms(
        || {
            let mut files = LayerFiles::default();
            let local = local_layer_roots(root, &mut files);
            (
                outside_layer_roots_from(root, &local, &mut files),
                package_layer_names_from(root, &local, &mut files),
            )
        },
        |(roots, names), (original_roots, original_names)| {
            push_missing(roots, original_roots);
            push_missing(names, original_names);
        },
    )
}

fn outside_layer_roots_from(
    root: &Path,
    local_layers: &[PathBuf],
    files: &mut LayerFiles,
) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut pending: Vec<PathBuf> = std::iter::once(root.to_path_buf())
        .chain(local_layers.iter().cloned())
        .collect();
    let mut seen: Vec<PathBuf> = pending.clone();
    while let Some(dir) = pending.pop() {
        for file in NUXT_CONFIG_FILES {
            let config_path = dir.join(file);
            let Some(config) = files.read(root, &config_path) else {
                continue;
            };
            for entry in &config.entries {
                if !(entry.starts_with("./") || entry.starts_with("../")) {
                    continue;
                }
                let layer = config_parser::lexical_normalize(&dir.join(entry));
                if seen.contains(&layer) || !has_layer_config(root, &layer) {
                    continue;
                }
                seen.push(layer.clone());
                pending.push(layer.clone());
                if !layer.starts_with(root) {
                    found.push(layer);
                }
            }
        }
    }
    found
}

/// The package names that the `extends` lists of `root` and of its local
/// layers name, such as `@acme/ui` for a layer that a workspace package holds.
/// Remote sources such as `github:` entries give a name that matches no
/// workspace, so they have no effect.
fn package_layer_names_from(
    root: &Path,
    local_layers: &[PathBuf],
    files: &mut LayerFiles,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let config_dirs = std::iter::once(root.to_path_buf()).chain(local_layers.iter().cloned());
    for path in config_dirs.flat_map(|dir| NUXT_CONFIG_FILES.iter().map(move |name| dir.join(name)))
    {
        let Some(config) = files.read(root, &path) else {
            continue;
        };
        for entry in &config.entries {
            if is_local_path(entry) {
                continue;
            }
            let name = crate::resolve::extract_package_name(entry);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}
