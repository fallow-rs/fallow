//! Icon sets that the `icon` and `unocss` options of a Nuxt config name.

use crate::plugins::PluginResult;
use crate::plugins::config_parser::ParsedConfigAst;
use crate::plugins::unocss;

/// Credit the icon packages that the config names.
///
/// `@nuxt/icon` loads `@iconify-json/<set>` for each `<set>:<name>` entry of
/// `icon.clientBundle.icons`, and for each set name in
/// `icon.serverBundle.collections`. `@unocss/nuxt` adds the icon preset when
/// the `unocss.icons` option is on.
pub(super) fn credit_icon_sets(result: &mut PluginResult, ast: &ParsedConfigAst<'_, '_>) {
    let icons = ast.string_array(&["icon", "clientBundle", "icons"]);
    let icon_sets = icons
        .iter()
        .filter_map(|icon| Some(icon.split_once(':')?.0));
    let collections = ast.string_array(&["icon", "serverBundle", "collections"]);
    result.referenced_dependencies.extend(
        icon_sets
            .chain(collections.iter().map(String::as_str))
            .map(|set| format!("@iconify-json/{set}")),
    );
    unocss::credit_icon_collection(result, ast);
    if ast.truthy_bool_or_object(&["unocss", "icons"]) {
        result
            .referenced_dependencies
            .push(unocss::ICON_COLLECTION_PACKAGE.to_string());
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::plugins::Plugin;
    use crate::plugins::nuxt::NuxtPlugin;

    fn icon_packages(source: &str) -> Vec<String> {
        let mut packages = NuxtPlugin
            .resolve_fixture(
                Path::new("/project/nuxt.config.ts"),
                source,
                Path::new("/project"),
            )
            .referenced_dependencies;
        packages.retain(|name| name.starts_with("@iconify"));
        packages.sort_unstable();
        packages.dedup();
        packages
    }

    #[test]
    fn icon_options_credit_the_sets_that_they_name() {
        assert_eq!(
            icon_packages(
                "export default defineNuxtConfig({
                    icon: {
                        clientBundle: { icons: ['logos:bun', 'vscode-icons:default-folder', 'x'] },
                        serverBundle: { collections: ['mdi'] }
                    },
                    unocss: { icons: true }
                })"
            ),
            [
                "@iconify-json/logos",
                "@iconify-json/mdi",
                "@iconify-json/vscode-icons",
                "@iconify/json",
            ]
        );
        assert!(
            icon_packages("export default defineNuxtConfig({ unocss: { icons: false } })")
                .is_empty()
        );
    }
}
