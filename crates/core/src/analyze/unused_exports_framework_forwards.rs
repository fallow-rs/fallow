//! Exports that a framework reads through a file that forwards them.
//!
//! A thin Next.js route file with `export { GET } from '@/modules/a/route'`
//! gives the framework an export of another module. The framework sets the
//! name, so that export cannot get another one, the same as an export of the
//! route file itself (issue #8065).

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::ResolvedConfig;

use super::{ExportEntry, compile_plugin_matchers, matchers_for_module};
use crate::graph::{EffectiveExportResolution, ExportNamespace, ModuleGraph};

/// Drop each entry whose binding a file forwards under the same name to a
/// framework that reads this name from the file. A barrel between the two
/// exports the same binding, so its entry goes too.
pub(super) fn drop_framework_forwards(
    export_locations: &mut FxHashMap<String, Vec<ExportEntry>>,
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    plugin_result: Option<&crate::plugins::AggregatedPluginResult>,
) {
    let Some(plugins) = plugin_result else {
        return;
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
        return;
    }

    let plugin_matchers = compile_plugin_matchers(plugin_result);
    for module in graph.modules() {
        if module.re_exports.is_empty() || !module.is_reachable() {
            continue;
        }
        let (_, matching) = matchers_for_module(&module.path, &config.root, &[], &plugin_matchers);
        for name in matching.into_iter().flatten().copied() {
            if !framework_names.contains(name) {
                continue;
            }
            let binding_of =
                |file_id, namespace| match graph.resolve_export(file_id, name, namespace) {
                    EffectiveExportResolution::Unique(binding) => Some(binding),
                    _ => None,
                };
            let forwarded: Vec<_> = [ExportNamespace::Type, ExportNamespace::Value]
                .into_iter()
                .filter_map(|namespace| binding_of(module.file_id, namespace))
                .filter(|binding| binding.origin_file() != module.file_id)
                .collect();
            if let Some(entries) = export_locations.get_mut(name) {
                entries.retain(|entry| {
                    !entry.namespaces().iter().any(|&namespace| {
                        binding_of(entry.file_id, namespace)
                            .is_some_and(|binding| forwarded.contains(&binding))
                    })
                });
            }
        }
    }
}
