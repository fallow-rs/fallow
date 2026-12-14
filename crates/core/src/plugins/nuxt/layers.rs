//! The local and outside layers that a Nuxt app reaches through `extends`.

use std::path::{Path, PathBuf};

use super::{
    NUXT_CONFIG_FILES, auto_registered_layer_dirs, config_parser, default_nuxt_src_dir,
    extract_nuxt_src_dir, has_layer_config, is_local_path, local_layer_dirs, project_read,
};

/// The absolute roots of every local layer that `root` uses: each local
/// `extends` entry of its `nuxt.config`, followed through the layers' own
/// `extends`, plus each `layers/<name>` directory. Mirrors the layers that
/// `resolve_config` models, so the auto-import sources and the entry patterns
/// cover the same directories.
pub(super) fn local_layer_roots(root: &Path) -> Vec<PathBuf> {
    let mut layers: Vec<String> = auto_registered_layer_dirs(root);
    let mut pending: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for file in NUXT_CONFIG_FILES {
            let config_path = dir.join(file);
            let Some(source) = project_read::read_project_file(root, &config_path) else {
                continue;
            };
            let local = config_parser::with_config_ast(&source, &config_path, |ast| {
                let src_dir =
                    extract_nuxt_src_dir(ast, root).unwrap_or_else(|| default_nuxt_src_dir(root));
                let entries: Vec<String> = ast
                    .string_array(&["extends"])
                    .into_iter()
                    .filter(|entry| is_local_path(entry))
                    .collect();
                local_layer_dirs(&entries, &config_path, root, &src_dir)
            })
            .unwrap_or_default();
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
        .filter(|path| path.is_dir())
        .collect()
}

/// The absolute roots of the layers that `root` or one of its local layers
/// names by a relative path outside `root`, such as `extends: ['../ui']` in a
/// monorepo app. Only the auto-import sources and their scope read them.
pub fn outside_layer_roots(root: &Path) -> Vec<PathBuf> {
    outside_layer_roots_from(root, &local_layer_roots(root))
}

/// The layers outside `root` that `root` reaches by a relative path (see
/// [`outside_layer_roots`]), and the package names that the `extends` lists of
/// `root` and of its local layers name, such as `@acme/ui` for a layer that a
/// workspace package holds. Remote sources such as `github:` entries give a
/// name that matches no workspace, so they have no effect. One walk of the
/// local layers serves both lists.
pub fn extended_layers(root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let local = local_layer_roots(root);
    (
        outside_layer_roots_from(root, &local),
        package_layer_names_from(root, &local),
    )
}

fn outside_layer_roots_from(root: &Path, local_layers: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut pending: Vec<PathBuf> = std::iter::once(root.to_path_buf())
        .chain(local_layers.iter().cloned())
        .collect();
    let mut seen: Vec<PathBuf> = pending.clone();
    while let Some(dir) = pending.pop() {
        for file in NUXT_CONFIG_FILES {
            let config_path = dir.join(file);
            let Some(source) = project_read::read_project_file(root, &config_path) else {
                continue;
            };
            let entries =
                config_parser::extract_config_string_array(&source, &config_path, &["extends"]);
            for entry in entries {
                if !(entry.starts_with("./") || entry.starts_with("../")) {
                    continue;
                }
                let layer = config_parser::lexical_normalize(&dir.join(&entry));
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
fn package_layer_names_from(root: &Path, local_layers: &[PathBuf]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let config_dirs = std::iter::once(root.to_path_buf()).chain(local_layers.iter().cloned());
    for path in config_dirs.flat_map(|dir| NUXT_CONFIG_FILES.iter().map(move |name| dir.join(name)))
    {
        let Some(source) = project_read::read_project_file(root, &path) else {
            continue;
        };
        for entry in config_parser::extract_config_string_array(&source, &path, &["extends"]) {
            if is_local_path(&entry) {
                continue;
            }
            let name = crate::resolve::extract_package_name(&entry);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}
