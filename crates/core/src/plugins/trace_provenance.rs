//! What the plugin run knows about files, dependencies and exports beyond
//! the module graph, collected once per analysis for the trace output.

use std::path::{Path, PathBuf};

use fallow_types::extract::ExportName;
use fallow_types::trace::{PluginExportCredit, ToolingCredit, TraceProvenance};

use super::{
    AggregatedPluginResult, CONFIG_ONLY_EXPORT_NAMES, PathRuleIndex, PluginToolingEvidence,
    PluginUsedExportRule, federation_trace_provenance, module_specifiers,
    push_tooling_trace_credits,
};
use crate::discover::DiscoveredFile;
use crate::extract::ModuleInfo;

/// Which plugin export credits the trace provenance records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportCredits {
    /// Record no export credit. A run without a retained module graph gives
    /// no trace, so it skips the match of each rule against each module.
    Skip,
    /// Record the plugin `used_exports` credits and, when
    /// `include_entry_exports` is on, the config-file export credits, the
    /// same as in the unused-export analysis.
    Collect { include_entry_exports: bool },
}

impl ExportCredits {
    /// The credits of a run: a trace needs the retained module graph.
    #[must_use]
    pub(crate) fn for_run(retain_graph: bool, config: &fallow_config::ResolvedConfig) -> Self {
        if retain_graph {
            Self::Collect {
                include_entry_exports: config.include_entry_exports()
                    || config.workspace_settings.any_include_entry_exports(),
            }
        } else {
            Self::Skip
        }
    }
}

/// Collect the trace provenance of one analysis, with the seeds of the
/// peer-dependency closures.
#[must_use]
pub fn build_trace_provenance(
    config: &fallow_config::ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[fallow_config::WorkspaceInfo],
    modules: &[ModuleInfo],
    plugin_result: &AggregatedPluginResult,
    export_credits: ExportCredits,
) -> TraceProvenance {
    let root = config.root.as_path();
    let mut provenance =
        federation_trace_provenance(root, files, &plugin_result.federation_sources, modules);
    push_tooling_trace_credits(&mut provenance, config, workspaces, plugin_result);
    push_workspace_link_trace_credits(&mut provenance, config, workspaces);
    push_virtual_module_trace_credits(&mut provenance, root, files, modules, plugin_result);
    push_config_export_provenance(&mut provenance, root, files, modules, plugin_result);
    if let ExportCredits::Collect {
        include_entry_exports,
    } = export_credits
    {
        push_plugin_export_credits(
            &mut provenance,
            root,
            files,
            modules,
            plugin_result,
            include_entry_exports,
        );
    }
    provenance.with_peer_seeds(crate::analyze::peer_closure_seeds(plugin_result))
}

impl crate::DeadCodeBackendPrelude<'_> {
    /// Which configs name which files and dependency names, for the trace
    /// output (issue #2796).
    #[must_use]
    pub fn trace_provenance(&self, modules: &[ModuleInfo], retain_graph: bool) -> TraceProvenance {
        build_trace_provenance(
            self.config,
            self.discovery.files(),
            self.discovery.workspaces(),
            modules,
            &self.plugin_result,
            ExportCredits::for_run(retain_graph, self.config),
        )
    }

    /// Record automatic JSX runtime credits after import resolution, using the
    /// same production exclusion set as the unused-dependency report
    /// (issue #5738).
    pub fn push_jsx_runtime_trace_credits(
        &self,
        provenance: &mut TraceProvenance,
        modules: &[ModuleInfo],
        entry_points: &crate::DeadCodeEntryPoints,
        resolved: &[crate::resolve::ResolvedModule],
    ) {
        let excluded = crate::production_scope::excluded_file_ids(
            &entry_points.inner.entry_points,
            self.discovery.files(),
            resolved,
        );
        crate::analyze::push_jsx_runtime_trace_credits(
            provenance,
            &self.config.root,
            self.discovery.files(),
            self.discovery.workspaces(),
            modules.iter().filter(|m| !excluded.contains(&m.file_id)),
            &self.plugin_result,
        );
    }
}

impl crate::AnalysisSession<'_> {
    /// Record automatic JSX runtime credits from the modules that the
    /// unused-dependency report credits, without the production-excluded
    /// files (issue #5738).
    pub(crate) fn push_jsx_runtime_trace_credits(
        &self,
        provenance: &mut TraceProvenance,
        core: &crate::OwnedAnalysisCore,
        plugin_result: &AggregatedPluginResult,
    ) {
        crate::analyze::push_jsx_runtime_trace_credits(
            provenance,
            &self.config.root,
            self.files(),
            self.workspaces(),
            core.modules
                .iter()
                .filter(|m| !core.excluded.contains(&m.file_id)),
            plugin_result,
        );
    }
}

/// Record, for each package behind a virtual module of a plugin, the first
/// file in path order that imports one of its modules, and the first such
/// specifier of that file. The analysis
/// credits the package for the same import, through the same
/// [`VirtualModuleProviderRule::matches`].
///
/// [`VirtualModuleProviderRule::matches`]: super::VirtualModuleProviderRule::matches
fn push_virtual_module_trace_credits(
    provenance: &mut TraceProvenance,
    root: &Path,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    plugin_result: &AggregatedPluginResult,
) {
    if plugin_result.virtual_module_providers.is_empty() {
        return;
    }
    let mut paths: Vec<(&Path, &ModuleInfo)> = modules
        .iter()
        .filter_map(|module| {
            let file = files.get(module.file_id.0 as usize)?;
            Some((file.path.as_path(), module))
        })
        .collect();
    paths.sort_unstable_by_key(|(path, _)| *path);
    // The first credit of a package wins, so the path order decides.
    for (path, module) in paths {
        for specifier in module_specifiers(module) {
            for rule in &plugin_result.virtual_module_providers {
                if !rule.matches(root, path, specifier) {
                    continue;
                }
                provenance.push_tooling_credit(
                    rule.package.clone(),
                    ToolingCredit {
                        reason: "virtual-module-import".to_owned(),
                        plugin: Some(rule.plugin.clone()),
                        config: Some(path.strip_prefix(root).unwrap_or(path).to_path_buf()),
                        reference: Some(specifier.to_owned()),
                    },
                );
            }
        }
    }
}

/// Record each export that a plugin rule marks as used.
///
/// The rules are the plugin `used_exports` rules and, under
/// `includeEntryExports`, the config-file export credits. A rule matches the
/// export names that it lists, or every export for `*`.
fn push_plugin_export_credits(
    provenance: &mut TraceProvenance,
    root: &Path,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    plugin_result: &AggregatedPluginResult,
    include_entry_exports: bool,
) {
    let config_credits: &[PluginUsedExportRule] = if include_entry_exports {
        &plugin_result.config_export_credits
    } else {
        &[]
    };
    let rules: PathRuleIndex<&PluginUsedExportRule> = PathRuleIndex::build(
        plugin_result
            .used_exports
            .iter()
            .chain(config_credits)
            .map(|rule| (&rule.rule.path, rule)),
        "plugin export credit pattern",
    );
    if rules.is_empty() {
        return;
    }
    for module in modules {
        let Some(file) = files.get(module.file_id.0 as usize) else {
            continue;
        };
        let relative = file.path.strip_prefix(root).unwrap_or(&file.path);
        let relative_str = relative.to_string_lossy().replace('\\', "/");
        let mut credits = Vec::new();
        for rule in rules.matching(&relative_str) {
            for name in export_names(module) {
                if rule.rule.exports.iter().any(|e| e == "*" || e == name) {
                    credits.push((
                        name.to_owned(),
                        PluginExportCredit {
                            plugin: rule.plugin_name.clone(),
                            pattern: rule.rule.path.pattern.clone(),
                        },
                    ));
                }
            }
        }
        if !credits.is_empty() {
            provenance.push_export_credits(relative.to_path_buf(), credits);
        }
    }
}

/// The names that a module exports: its own exports and its named
/// re-exports. The graph gives a named re-export its own export, so a plugin
/// rule credits it in the analysis too.
fn export_names(module: &ModuleInfo) -> impl Iterator<Item = &str> {
    let own = module.exports.iter().map(|export| match &export.name {
        ExportName::Named(name) => name.as_str(),
        ExportName::Default => "default",
    });
    let re_exported = module
        .re_exports
        .iter()
        .map(|re_export| re_export.exported_name.as_str())
        .filter(|name| *name != "*");
    own.chain(re_exported)
}

/// Record each export that a plugin `used_exports` rule names for its file
/// and that is in [`CONFIG_ONLY_EXPORT_NAMES`]. Only modules that declare such
/// a name pay for the glob match.
fn push_config_export_provenance(
    provenance: &mut TraceProvenance,
    root: &Path,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    plugin_result: &AggregatedPluginResult,
) {
    let rules: PathRuleIndex<Vec<&str>> = PathRuleIndex::build(
        plugin_result.used_exports.iter().filter_map(|rule| {
            let names: Vec<&str> = rule
                .rule
                .exports
                .iter()
                .map(String::as_str)
                .filter(|name| CONFIG_ONLY_EXPORT_NAMES.contains(name))
                .collect();
            (!names.is_empty()).then_some((&rule.rule.path, names))
        }),
        "used_exports pattern",
    );
    if rules.is_empty() {
        return;
    }
    for module in modules {
        let config_names: Vec<String> = module
            .exports
            .iter()
            .filter_map(|export| match &export.name {
                ExportName::Named(name)
                    if !export.is_type_only()
                        && CONFIG_ONLY_EXPORT_NAMES.contains(&name.as_str()) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        if config_names.is_empty() {
            continue;
        }
        let Some(file) = files.get(module.file_id.0 as usize) else {
            continue;
        };
        let relative = file.path.strip_prefix(root).unwrap_or(&file.path);
        let relative_str = relative.to_string_lossy().replace('\\', "/");
        let matching = rules.matching(&relative_str);
        for name in config_names {
            if matching.iter().any(|names| names.contains(&name.as_str())) {
                provenance.push_config_export(relative.to_path_buf(), name);
            }
        }
    }
}

/// Record the credit of each plugin tooling dependency whose plugin found
/// its own config, or whose package a script, CI workflow or git hook runs.
///
/// The unused-dependency check never credits plugin tooling in
/// `optionalDependencies`, so a name that the manifests list only there gets
/// no credit.
pub(super) fn push_plugin_evidence_trace_credits(
    provenance: &mut TraceProvenance,
    root: &Path,
    manifests: &[(PathBuf, serde_json::Value)],
    plugin_result: &AggregatedPluginResult,
) {
    let names_in = |sections: &[&str]| -> rustc_hash::FxHashSet<&str> {
        let names = manifests.iter().flat_map(|(_, manifest)| {
            sections
                .iter()
                .filter_map(|section| manifest.get(*section)?.as_object())
        });
        names
            .flat_map(|deps| deps.keys().map(String::as_str))
            .collect()
    };
    let declared = names_in(&["dependencies", "devDependencies"]);
    let optional = names_in(&["optionalDependencies"]);
    let only_optional = |name: &str| optional.contains(name) && !declared.contains(name);
    for entry in &plugin_result.plugin_tooling {
        let Some(evidence) = entry.evidence(&plugin_result.script_used_packages) else {
            for dependency in entry
                .dependencies
                .iter()
                .filter(|d| declared.contains(d.as_str()))
            {
                provenance.push_uncredited_tooling(dependency.clone(), entry.plugin.clone());
            }
            continue;
        };
        let credit = match evidence {
            PluginToolingEvidence::OwnConfig(config) => ToolingCredit {
                reason: "plugin-config".to_owned(),
                plugin: Some(entry.plugin.clone()),
                config: Some(config.strip_prefix(root).unwrap_or(config).to_path_buf()),
                reference: None,
            },
            PluginToolingEvidence::Reference(name) => ToolingCredit {
                reason: "plugin-reference".to_owned(),
                plugin: Some(entry.plugin.clone()),
                config: None,
                reference: Some(name.to_owned()),
            },
        };
        for dependency in &entry.dependencies {
            if only_optional(dependency) {
                continue;
            }
            provenance.push_tooling_credit(dependency.clone(), credit.clone());
        }
    }
}

/// Record the credit of each name that a config or a package.json of an
/// active plugin names. The unused-dependency check credits these names
/// through the plugin-referenced set and the per-manifest set, so the trace
/// names the plugin and the file (issue #6228).
///
/// A name that a package-scoped reference credits gets the credit only when
/// that manifest declares it, because the check credits it only there. A
/// package that a config needs gives the same credit to each package that
/// also provides the need, with the needed package as the reference.
pub(super) fn push_config_reference_trace_credits(
    provenance: &mut TraceProvenance,
    root: &Path,
    manifests: &[(PathBuf, serde_json::Value)],
    plugin_result: &AggregatedPluginResult,
) {
    let relative = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_path_buf();
    let declares = |manifest: &Path, name: &str| {
        manifests.iter().any(|(path, value)| {
            path == manifest
                && ["dependencies", "devDependencies", "optionalDependencies"]
                    .iter()
                    .any(|section| super::manifest_lists(value, section, name))
        })
    };
    for reference in &plugin_result.dependency_references {
        if reference
            .manifest
            .as_deref()
            .is_some_and(|manifest| !declares(manifest, &reference.name))
        {
            continue;
        }
        provenance.push_tooling_credit(
            reference.name.clone(),
            ToolingCredit {
                reason: "config-reference".to_owned(),
                plugin: Some(reference.plugin.clone()),
                config: reference.config.as_deref().map(relative),
                reference: None,
            },
        );
    }
    for requirement in &plugin_result.required_dependencies {
        let needed = std::iter::once((requirement.package_name.as_str(), None));
        let providers = requirement
            .provided_by
            .iter()
            .map(|provider| (*provider, Some(requirement.package_name.clone())));
        for (name, reference) in needed.chain(providers) {
            provenance.push_tooling_credit(
                name.to_owned(),
                ToolingCredit {
                    reason: "config-reference".to_owned(),
                    plugin: None,
                    config: Some(relative(&requirement.config_path)),
                    reference,
                },
            );
        }
    }
    // A name that the analysis adds to the plugin-referenced set without a
    // file keeps a credit without detail.
    for name in &plugin_result.referenced_dependencies {
        provenance.push_tooling_credit(
            name.clone(),
            ToolingCredit {
                reason: "config-reference".to_owned(),
                plugin: None,
                config: None,
                reference: None,
            },
        );
    }
}

/// Record the credit of each platform binary package, such as
/// `@esbuild/darwin-arm64`, that a manifest lists in `optionalDependencies`.
/// The unused-dependency check never reports these names there, because the
/// package manager installs only the binary that matches the host.
pub(super) fn push_platform_binary_trace_credits(
    provenance: &mut TraceProvenance,
    root: &Path,
    manifests: &[(PathBuf, serde_json::Value)],
) {
    for (path, manifest) in manifests {
        let Some(names) = manifest
            .get("optionalDependencies")
            .and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        for name in names.keys() {
            if crate::analyze::unused_deps::platform::is_platform_binary_package(name) {
                provenance.push_tooling_credit(
                    name.clone(),
                    ToolingCredit {
                        reason: "platform-binary".to_owned(),
                        plugin: None,
                        config: Some(path.strip_prefix(root).unwrap_or(path).to_path_buf()),
                        reference: None,
                    },
                );
            }
        }
    }
}

/// Record the credit of each root `link:` or `file:` dependency that is the
/// only declaration of a workspace. The unused-dependency check never
/// reports it, because the entry is how the repository declares the
/// workspace.
fn push_workspace_link_trace_credits(
    provenance: &mut TraceProvenance,
    config: &fallow_config::ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
) {
    let mut names: Vec<String> = fallow_config::link_only_workspace_dependencies(
        &config.root,
        &config.ignore_patterns,
        workspaces,
        &config.workspace_patterns,
    )
    .into_iter()
    .collect();
    names.sort_unstable();
    for name in names {
        provenance.push_tooling_credit(
            name,
            ToolingCredit {
                reason: "workspace-link".to_owned(),
                plugin: None,
                config: Some(PathBuf::from("package.json")),
                reference: None,
            },
        );
    }
}
