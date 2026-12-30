//! Entry points of a project that authors a Nuxt module.

use std::path::Path;

use super::{
    COMPONENT_ENTRY_GLOB, PluginResult, SCRIPT_ENTRY_GLOB, add_default_used_export,
    prefix_with_src_dir,
};

/// Add entry patterns for the Nuxt module authoring convention.
///
/// Nuxt modules use `src/runtime/` for components, composables, plugins, and
/// utils that are programmatically registered via `@nuxt/kit` APIs. We detect
/// two common layouts in the package at `module_dir`, a path relative to `root`:
///   - `src/runtime/{components,composables,plugins,utils,locale}/`
///   - `runtime/{components,composables,plugins,utils,locale}/` (less common)
pub(super) fn add_module_runtime_patterns(
    result: &mut PluginResult,
    root: &Path,
    module_dir: &Path,
) {
    let package = root.join(module_dir);
    let runtime_dir =
        if crate::discover::project_read::is_probed_dir_if_cached(&package.join("src/runtime")) {
            "src/runtime"
        } else if crate::discover::project_read::is_probed_dir_if_cached(&package.join("runtime")) {
            "runtime"
        } else {
            return;
        };
    let runtime_dir = prefix_with_src_dir(module_dir, runtime_dir);

    let components = format!("{runtime_dir}/components/**/*.{{{COMPONENT_ENTRY_GLOB}}}");
    add_default_used_export(result, &components);
    result.push_entry_pattern(components);

    let composables = format!("{runtime_dir}/composables/*.{{{SCRIPT_ENTRY_GLOB}}}");
    result.push_entry_pattern(composables);

    let utils = format!("{runtime_dir}/utils/*.{{{SCRIPT_ENTRY_GLOB}}}");
    result.push_entry_pattern(utils);

    let plugins = format!("{runtime_dir}/plugins/*.{{{SCRIPT_ENTRY_GLOB}}}");
    add_default_used_export(result, &plugins);
    result.push_entry_pattern(plugins);

    let locale_dir = root.join(&runtime_dir).join("locale");
    if crate::discover::project_read::is_probed_dir_if_cached(&locale_dir) {
        let locale = format!("{runtime_dir}/locale/*.{{{SCRIPT_ENTRY_GLOB}}}");
        result.push_entry_pattern(locale);
    }

    let types_dir = root.join(&runtime_dir).join("types");
    if crate::discover::project_read::is_probed_dir_if_cached(&types_dir) {
        let types = format!("{runtime_dir}/types/*.{{{SCRIPT_ENTRY_GLOB}}}");
        result.push_entry_pattern(types);
    }

    let vue_dir = root.join(&runtime_dir).join("vue");
    if crate::discover::project_read::is_probed_dir_if_cached(&vue_dir) {
        let vue_components = format!("{runtime_dir}/vue/**/*.{{{COMPONENT_ENTRY_GLOB}}}");
        add_default_used_export(result, &vue_components);
        result.push_entry_pattern(vue_components);
    }
}
