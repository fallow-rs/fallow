//! Exports that a framework reads through a file that forwards them.
//!
//! A thin Next.js route file with `export { GET } from '@/modules/a/route'`
//! gives the framework an export of another module. The framework sets the
//! name, so that export cannot get another one, the same as an export of the
//! route file itself (issue #8065).

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::ResolvedConfig;

use super::{ExportEntry, compile_plugin_matchers, matchers_for_module};
use crate::graph::{
    EffectiveExportBinding, EffectiveExportResolution, ExportNamespace, ModuleGraph,
};

/// The bindings that a file forwards to a framework under the name that the
/// framework reads, by that name.
#[derive(Default)]
pub(super) struct FrameworkForwards(FxHashMap<String, FxHashSet<EffectiveExportBinding>>);

impl FrameworkForwards {
    /// Collect the forwarded bindings of each name that has a group in
    /// `export_locations`.
    pub(super) fn collect(
        export_locations: &FxHashMap<String, Vec<ExportEntry>>,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
        plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
    ) -> Self {
        let mut forwards = Self::default();
        let Some(plugins) = plugin_result else {
            return forwards;
        };
        // Few projects have a group with a framework name. Only such a project
        // pays for the plugin rules.
        let framework_names: FxHashSet<&str> = plugins
            .used_exports
            .iter()
            .flat_map(|rule| rule.rule.exports.iter().map(String::as_str))
            .filter(|name| {
                export_locations
                    .get(*name)
                    .is_some_and(|entries| entries.len() > 1)
            })
            .collect();
        if framework_names.is_empty() {
            return forwards;
        }

        let plugin_matchers = compile_plugin_matchers(plugin_result);
        for module in graph.modules() {
            if module.re_exports.is_empty() || !module.is_reachable() {
                continue;
            }
            let (_, matching) =
                matchers_for_module(&module.path, &config.root, &[], &plugin_matchers);
            for name in matching.into_iter().flatten().copied() {
                if !framework_names.contains(name) {
                    continue;
                }
                let bindings = [ExportNamespace::Type, ExportNamespace::Value]
                    .into_iter()
                    .filter_map(|namespace| unique_binding(graph, module.file_id, name, namespace))
                    .filter(|binding| binding.origin_file() != module.file_id);
                for binding in bindings {
                    forwards
                        .0
                        .entry(name.to_owned())
                        .or_default()
                        .insert(binding);
                }
            }
        }
        forwards
    }

    /// Drop each entry of the group `name` whose binding is forwarded. A
    /// barrel exports the same binding, so its entry goes too.
    ///
    /// Call this after the steps that remove an entry because of another entry
    /// in the group. A manual mock or an overlay of a forwarded module is a
    /// duplicate of nothing, but only the entry of that module shows it.
    pub(super) fn drop_from(
        &self,
        name: &str,
        mut entries: Vec<ExportEntry>,
        graph: &ModuleGraph,
    ) -> Vec<ExportEntry> {
        if let Some(forwarded) = self.0.get(name) {
            entries.retain(|entry| {
                !entry.namespaces().iter().any(|&namespace| {
                    unique_binding(graph, entry.file_id, name, namespace)
                        .is_some_and(|binding| forwarded.contains(&binding))
                })
            });
        }
        entries
    }
}

fn unique_binding(
    graph: &ModuleGraph,
    file_id: crate::discover::FileId,
    name: &str,
    namespace: ExportNamespace,
) -> Option<EffectiveExportBinding> {
    match graph.resolve_export(file_id, name, namespace) {
        EffectiveExportResolution::Unique(binding) => Some(binding),
        _ => None,
    }
}
