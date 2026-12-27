//! Markdown sources must be known before the walk can select files.

use std::path::Path;

use fallow_config::{
    MarkdownRule, ResolvedConfig, WorkspaceInfo, compile_path_glob, try_compile_matcher,
};

use super::{PluginActivationInput, PluginRegistry, workspace_activation_deps};
use crate::plugins::PluginContext;

impl PluginRegistry {
    /// Collect package-relative declarations before file discovery.
    pub fn configure_markdown_sources(
        &self,
        config: &mut ResolvedConfig,
        workspaces: &[WorkspaceInfo],
    ) {
        let project_root = &config.root;
        let mut rules = Vec::new();
        let root_deps = std::cell::LazyCell::new(|| {
            fallow_config::load_dir_package_json(project_root)
                .map(|pkg| pkg.all_dependency_names())
                .unwrap_or_default()
        });
        for root in std::iter::once(project_root).chain(workspaces.iter().map(|ws| &ws.root)) {
            let ctx = PluginContext { root, project_root };
            // Only a plugin with declarations needs an activation check before the walk.
            let activation = std::cell::LazyCell::new(|| {
                let pkg = fallow_config::load_dir_package_json(root).unwrap_or_default();
                let hoisted: &[String] = if root == project_root {
                    &[]
                } else {
                    &root_deps
                };
                let (deps, scripts) = workspace_activation_deps(
                    &pkg,
                    (root, project_root),
                    hoisted,
                    config.production(),
                );
                (pkg, deps, scripts)
            });
            for plugin in &self.plugins {
                let sources = plugin.markdown_sources(&ctx);
                if sources.is_empty() {
                    continue;
                }
                let (pkg, deps, scripts) = &*activation;
                let input = PluginActivationInput {
                    pkg,
                    root,
                    discovered_files: &[],
                    all_deps: deps,
                    script_packages: scripts,
                    candidate_index: None,
                };
                if input.enables(plugin.as_ref()) {
                    rules.extend(
                        sources
                            .iter()
                            .filter_map(|source| compile_rule(root, source, plugin.name())),
                    );
                }
            }
        }
        if !rules.is_empty() || !config.markdown_sources.is_empty() {
            config.set_markdown_sources(rules);
        }
    }
}

fn compile_rule(
    root: &Path,
    source: &crate::plugins::MarkdownSource,
    plugin: &'static str,
) -> Option<MarkdownRule> {
    let matcher = compile_path_glob(&source.glob)
        .ok()
        .and_then(|glob| try_compile_matcher(&glob).ok());
    let Some(matcher) = matcher else {
        tracing::warn!(plugin, pattern = %source.glob, "Invalid Markdown source glob");
        return None;
    };
    Some(MarkdownRule {
        root: root.to_owned(),
        matcher,
        dialect: source.dialect,
        plugin,
    })
}
