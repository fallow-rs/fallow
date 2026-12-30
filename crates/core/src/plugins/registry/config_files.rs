//! Group config readers by file and keep the original merge order.

use std::path::{Path, PathBuf};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::working_dir::{resolve_from_working_directory, resolves_from_working_directory};
use super::{ConfigBase, ConfigMatchers, Plugin, PluginResult, config_scope, project_read};
use crate::plugins::PluginContext;
use crate::plugins::config_parser::{ParsedConfigAst, read_forms};

pub(super) fn matching_files<'a>(
    plugins: &[(&'a dyn Plugin, ConfigMatchers)],
    files: &'a [(PathBuf, String)],
) -> Vec<(&'a Path, &'a dyn Plugin)> {
    if files.is_empty() {
        return Vec::new();
    }
    plugins
        .par_iter()
        .flat_map(|(plugin, matchers)| {
            // One worker compiles the matchers before the files fan out.
            let matchers: &[fallow_config::PathMatcher] = matchers;
            files.par_iter().filter_map(move |(path, relative)| {
                matchers
                    .iter()
                    .any(|matcher| matcher.is_match(relative.as_str()))
                    .then_some((path.as_path(), *plugin))
            })
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) enum ConfigMode<'a> {
    Discovered {
        /// The index of the first file from the filesystem fallback.
        first_fallback: usize,
        /// The manifest of the directory that the run starts from.
        pkg: &'a fallow_config::PackageJson,
    },
    Script {
        production_mode: bool,
        emit_overrides: &'a [crate::scripts::TscEmitOverride],
    },
}

impl PluginContext<'_> {
    /// The registry and the plugins that select files before discovery share this reader.
    pub(in crate::plugins) fn with_config_file<T: Send>(
        &self,
        path: &Path,
        read: impl FnMut(&ParsedConfigAst<'_, '_>) -> T + Send,
    ) -> Option<T> {
        let source = project_read::read_project_file(self.project_root, path)?;
        let relative = path.strip_prefix(self.project_root).unwrap_or(path);
        let _span = tracing::warn_span!("config", path = %relative.display()).entered();
        Some(project_read::with_project_root(self.project_root, || {
            ParsedConfigAst::with(&source, path, read)
        }))
    }
}

/// Each worker owns the arena for one file. Only the results cross threads.
/// The indices put them back in plugin order, then file order.
pub(super) fn resolve_files(
    files: &[(&Path, &dyn Plugin)],
    root: &Path,
    project_root: &Path,
    mode: ConfigMode<'_>,
) -> Vec<Option<PluginResult>> {
    let mut by_path = FxHashMap::<_, Vec<usize>>::default();
    for (index, &(path, _)) in files.iter().enumerate() {
        by_path.entry(path).or_default().push(index);
    }
    let ctx = PluginContext { root, project_root };
    let trace = crate::trace_context::TraceContext::current();
    let resolved: Vec<_> = by_path
        .into_par_iter()
        .filter_map(|(path, indices)| {
            trace.run(|| {
                ctx.with_config_file(path, |ast| {
                    indices
                        .iter()
                        .map(|&index| {
                            let plugin = files[index].1;
                            let result = mode.resolve(plugin, ast, index, root, project_root);
                            (index, result)
                        })
                        .collect::<Vec<_>>()
                })
            })
        })
        .collect();
    let mut results: Vec<_> = std::iter::repeat_with(|| None).take(files.len()).collect();
    for (index, result) in resolved.into_iter().flatten() {
        results[index] = Some(result);
    }
    results
}

impl ConfigMode<'_> {
    fn resolve(
        self,
        plugin: &dyn Plugin,
        ast: &ParsedConfigAst<'_, '_>,
        index: usize,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        read_forms(
            || self.resolve_form(plugin, ast, index, root, project_root),
            PluginResult::add_original,
        )
    }

    fn resolve_form(
        self,
        plugin: &dyn Plugin,
        ast: &ParsedConfigAst<'_, '_>,
        index: usize,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        let mut result = match self {
            Self::Script {
                production_mode,
                emit_overrides,
            } => {
                let emit_override = emit_overrides.get(index).copied().unwrap_or_default();
                let mut result = if production_mode && plugin.resolves_root_script_config() {
                    plugin.resolve_config_in_project(ast, root, project_root)
                } else {
                    plugin.resolve_script_config_with_emit(ast, root, project_root, emit_override)
                };
                if plugin.config_base() == ConfigBase::WorkingDirectory {
                    result = result.relative_to_working_directory();
                }
                config_scope::credit_script_config_package(plugin, &mut result, root, project_root);
                result
            }
            Self::Discovered { pkg, .. }
                if resolves_from_working_directory(plugin, ast.path, root, pkg) =>
            {
                resolve_from_working_directory(plugin, ast, root, project_root)
            }
            Self::Discovered { first_fallback, .. }
                if index >= first_fallback && root == project_root =>
            {
                plugin.resolve_config(ast, root)
            }
            Self::Discovered { .. } => plugin.resolve_config_in_project(ast, root, project_root),
        };
        config_scope::scope_config_dependencies(plugin, &mut result, ast.path, project_root);
        result
    }
}
