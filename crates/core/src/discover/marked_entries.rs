//! Entry points that a plugin rule selects by the source of a file.

use std::path::Path;

use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
use fallow_types::extract::ModuleInfo;

use crate::plugins::AggregatedPluginResult;

/// The files that a [`crate::plugins::MarkedFileRule`] of a plugin selects by a call or a
/// template comment, as support entries.
pub fn discover_marked_entry_points(
    plugin_result: &AggregatedPluginResult,
    root: &Path,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
) -> Vec<EntryPoint> {
    let rules = &plugin_result.marked_files;
    if rules.is_empty() {
        return Vec::new();
    }
    let entry = |file: &DiscoveredFile, name: &str| EntryPoint {
        path: file.path.clone(),
        source: EntryPointSource::Plugin {
            name: name.to_string(),
        },
    };
    let calls = modules.iter().filter_map(|module| {
        let file = files.get(module.file_id.0 as usize)?;
        let (_, name) = rules
            .iter()
            .find(|(rule, _)| rule.selects_call(&file.path, module))?;
        Some(entry(file, name))
    });
    let templates = files.iter().filter_map(|file| {
        let (_, name) = rules
            .iter()
            .find(|(rule, _)| rule.selects_template(root, &file.path))?;
        Some(entry(file, name))
    });
    calls.chain(templates).collect()
}
