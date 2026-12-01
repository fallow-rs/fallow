//! Auto-import scopes across a Nuxt app and the layers it extends.

use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::plugins;
use fallow_config::ResolvedConfig;

/// Make the auto-imports of a Nuxt app and of each layer it extends visible to
/// each other, for the rules of every plugin.
///
/// Each plugin run scopes its rules to its own root, and a local layer inside
/// that root is covered by it. A layer outside the root is a root of its own:
/// one that the app names by a relative path (`extends: ['../ui']`), or a
/// workspace that it names by its package name (`extends: ['@acme/ui']`).
///
/// Nuxt merges an app and its layers into one namespace. A rule of a root is
/// therefore visible to the layers the root reaches down through `extends`
/// (a layer layout renders a component that the app overrides) and to the
/// apps that reach the root (the app uses the components and stores of the
/// layer). The scope follows one direction per path: it never goes up from a
/// layer to a second app that extends the same layer, because the two apps
/// do not share names. See issue #2752.
pub fn share_auto_imports_across_layers(
    result: &mut plugins::AggregatedPluginResult,
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
) {
    if result.auto_imports.is_empty() || !result.active_plugins.iter().any(|name| name == "nuxt") {
        return;
    }
    let links = layer_links(config, workspaces);
    if links.is_empty() {
        return;
    }
    let mut related: rustc_hash::FxHashMap<PathBuf, Vec<PathBuf>> =
        rustc_hash::FxHashMap::default();
    for rule in &mut result.auto_imports {
        let declared = rule.scope.clone();
        for root in &declared {
            let roots = related.entry(root.clone()).or_insert_with(|| {
                let mut roots = reachable_roots(root, &links, |(app, layer)| (app, layer));
                roots.extend(reachable_roots(root, &links, |(app, layer)| (layer, app)));
                roots
            });
            for extra in roots.iter() {
                if !rule.scope.contains(extra) {
                    rule.scope.push(extra.clone());
                }
            }
        }
    }
}

/// The roots that `start` reaches through `links`, following each link from
/// the first root that `direction` returns to the second. `start` itself is
/// not part of the result.
fn reachable_roots<'a>(
    start: &Path,
    links: &'a [(PathBuf, PathBuf)],
    direction: impl Fn(&'a (PathBuf, PathBuf)) -> (&'a PathBuf, &'a PathBuf),
) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut pending: Vec<&Path> = vec![start];
    while let Some(current) = pending.pop() {
        for link in links {
            let (from, to) = direction(link);
            if from.as_path() == current && to.as_path() != start && !found.contains(to) {
                found.push(to.clone());
                pending.push(to.as_path());
            }
        }
    }
    found
}

/// The `(app root, layer root)` pairs of every Nuxt layer outside the app
/// root: a relative `extends` path outside the root, and a workspace named by
/// its package name.
fn layer_links(
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<(PathBuf, PathBuf)> {
    let roots_by_name: rustc_hash::FxHashMap<&str, &Path> = workspaces
        .iter()
        .map(|ws| (ws.name.as_str(), ws.root.as_path()))
        .collect();
    let app_roots: Vec<&Path> = std::iter::once(config.root.as_path())
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .collect();
    // Each app root reads its own configs, so the reads run in parallel. The
    // links keep the order of the app roots.
    let trace = crate::trace_context::TraceContext::current();
    let layers: Vec<(Vec<PathBuf>, Vec<String>)> = app_roots
        .par_iter()
        .map(|app| trace.run(|| plugins::nuxt::extended_layers(app)))
        .collect();
    let mut links: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (app, (outside_layers, package_layer_names)) in app_roots.into_iter().zip(layers) {
        let package_layers = package_layer_names.into_iter().filter_map(|name| {
            roots_by_name
                .get(name.as_str())
                .map(|root| root.to_path_buf())
        });
        for layer in outside_layers.into_iter().chain(package_layers) {
            let link = (app.to_path_buf(), layer);
            if link.0 != link.1 && !links.contains(&link) {
                links.push(link);
            }
        }
    }
    links
}
