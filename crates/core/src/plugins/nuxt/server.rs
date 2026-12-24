//! Server modules that a Nuxt config registers by path.

use super::config_parser;

/// The handlers and the Nitro plugins of the config. Nitro loads the default
/// export of each one.
pub(super) fn handler_modules(ast: &config_parser::ParsedConfigAst<'_, '_>) -> Vec<String> {
    let mut modules = Vec::new();
    for handlers in [
        &["serverHandlers"][..],
        &["devServerHandlers"],
        &["nitro", "handlers"],
        &["nitro", "devHandlers"],
    ] {
        modules.extend(ast.array_object_strings(handlers, "handler"));
    }
    modules.extend(ast.string_array(&["nitro", "plugins"]));
    modules.extend(ast.string_or_array(&["nitro", "errorHandler"]));
    modules
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::plugins::Plugin;

    #[test]
    fn registered_server_modules_are_default_export_entries() {
        let result = super::super::NuxtPlugin.resolve_fixture(
            Path::new("/project/nuxt.config.ts"),
            r#"export default defineNuxtConfig({
                serverHandlers: [{ route: "/ws", handler: "~~/handlers/ws.ts" }],
                nitro: { plugins: ["~~/nitro/startup"], errorHandler: "./nitro/error.ts",
                    imports: { dirs: ["./server/services"] } },
            });"#,
            Path::new("/project"),
        );
        assert!(
            result.entry_patterns.iter().any(|rule| {
                rule.pattern == "server/services/*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}"
            })
        );
        for pattern in [
            "handlers/ws.ts",
            "nitro/startup.{ts,js,mts,cts,mjs,cjs}",
            "nitro/error.ts",
        ] {
            assert!(
                result
                    .entry_patterns
                    .iter()
                    .any(|rule| rule.pattern == pattern),
                "{pattern}"
            );
            assert!(
                result.used_exports.iter().any(|rule| {
                    rule.path.pattern == pattern
                        && rule.exports.iter().any(|name| name == "default")
                }),
                "{pattern}"
            );
        }
    }
}
