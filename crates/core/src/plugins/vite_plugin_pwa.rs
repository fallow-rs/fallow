//! vite-plugin-pwa plugin.
//!
//! With `strategies: "injectManifest"`, vite-plugin-pwa builds the service
//! worker from the file `<srcDir>/<filename>`, so no source file imports it.
//! The plugin reads the `VitePWA(...)` call in the Vite config and makes that
//! file an entry point. The defaults are `srcDir: "public"` and
//! `filename: "sw.js"`. The plugin reads `srcDir` relative to the Vite root,
//! the same as vite-plugin-pwa.

use std::path::Path;

use fallow_config::EntryPointRole;
use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind};

use super::config_parser::vite_plugin_call::read_each_vite_plugin_call;
use super::{PathRule, Plugin, PluginResult, config_parser};

const PACKAGE: &str = "vite-plugin-pwa";

/// The export of `PACKAGE` that makes the Vite plugin.
const EXPORT: &str = "VitePWA";

const ENABLERS: &[&str] = &[PACKAGE];

const CONFIG_PATTERNS: &[&str] = &[
    "vite.config.{ts,js,mts,mjs,cts,cjs}",
    "vite.config.*.{ts,js,mts,mjs,cts,cjs}",
];

/// The strategy that builds the service worker from a source file.
const INJECT_MANIFEST: &str = "injectManifest";

/// The options that stop vite-plugin-pwa from building the source worker.
/// `disable` skips the build, and `selfDestroying` writes a worker of its own.
const SKIP_BUILD_OPTIONS: &[&str] = &["disable", "selfDestroying"];

const DEFAULT_SRC_DIR: &str = "public";

const DEFAULT_FILENAME: &str = "sw.js";

pub struct VitePluginPwaPlugin;

impl Plugin for VitePluginPwaPlugin {
    fn name(&self) -> &'static str {
        PACKAGE
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_point_role(&self) -> EntryPointRole {
        EntryPointRole::Runtime
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn resolve_config(&self, config_path: &Path, source: &str, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let workers =
            read_each_vite_plugin_call(source, config_path, PACKAGE, EXPORT, |config, options| {
                service_worker(config, options?)
            })
            .unwrap_or_default();
        let config_dir = config_path.parent().unwrap_or(root);
        for segments in workers {
            // vite-plugin-pwa resolves the worker with
            // `path.resolve(root, srcDir, filename)`.
            let worker = segments
                .iter()
                .fold(config_dir.to_path_buf(), |path, segment| {
                    path.join(segment.replace('\\', "/"))
                });
            let worker = config_parser::lexical_normalize(&worker);
            let rule = if let Ok(relative) = worker.strip_prefix(root) {
                PathRule::new(globset::escape(&config_parser::path_to_config_string(
                    relative,
                )))
            } else if let Some(parent_relative) = config_parser::parent_relative_path(&worker, root)
            {
                let mut rule = PathRule::new(globset::escape(&parent_relative));
                rule.parent_relative = true;
                rule
            } else {
                continue;
            };
            if !result.entry_patterns.contains(&rule) {
                result.entry_patterns.push(rule);
            }
        }
        result
    }
}

/// The path segments of the source worker of one `VitePWA(...)` call: the
/// Vite `root` when the config sets it, then `srcDir` and `filename`. Returns
/// `None` when the call builds no source worker or when an option that
/// decides the path is not static.
fn service_worker(
    config: &ObjectExpression<'_>,
    options: &ObjectExpression<'_>,
) -> Option<Vec<String>> {
    // A spread can replace any option, so the options are unknown.
    if options
        .properties
        .iter()
        .any(|property| matches!(property, ObjectPropertyKind::SpreadProperty(_)))
    {
        return None;
    }
    let strategies = config_parser::find_property(options, "strategies")?;
    if config_parser::expression_to_string(&strategies.value)? != INJECT_MANIFEST {
        return None;
    }
    for key in SKIP_BUILD_OPTIONS {
        if let Some(property) = config_parser::find_property(options, key)
            && !matches!(&property.value, Expression::BooleanLiteral(value) if !value.value)
        {
            return None;
        }
    }
    let filename = string_option(options, "filename", DEFAULT_FILENAME)?;
    if filename.is_empty() {
        return None;
    }
    let mut segments = Vec::with_capacity(3);
    if let Some(vite_root) = config_parser::find_property(config, "root") {
        segments.push(config_parser::expression_to_string(&vite_root.value)?);
    }
    segments.push(string_option(options, "srcDir", DEFAULT_SRC_DIR)?);
    segments.push(filename);
    Some(segments)
}

/// The static string of an option, or `default` when the call does not set
/// the option. An option that is not a static string gives `None`.
fn string_option(options: &ObjectExpression<'_>, key: &str, default: &str) -> Option<String> {
    config_parser::find_property(options, key).map_or_else(
        || Some(default.to_string()),
        |property| config_parser::expression_to_string(&property.value),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_rules(source: &str) -> Vec<(String, bool)> {
        VitePluginPwaPlugin
            .resolve_config(
                Path::new("/project/packages/web/vite.config.ts"),
                source,
                Path::new("/project/packages/web"),
            )
            .entry_patterns
            .iter()
            .map(|rule| (rule.pattern.clone(), rule.parent_relative))
            .collect()
    }

    fn entry_patterns(source: &str) -> Vec<String> {
        entry_rules(source)
            .into_iter()
            .map(|(pattern, _)| pattern)
            .collect()
    }

    fn pwa_config(options: &str) -> String {
        format!(
            r#"
            import {{ VitePWA }} from "vite-plugin-pwa";
            export default {{ plugins: [VitePWA({options})] }};
        "#
        )
    }

    #[test]
    fn inject_manifest_reads_src_dir_and_filename() {
        let source =
            pwa_config(r#"{ strategies: "injectManifest", srcDir: "src", filename: "sw.ts" }"#);
        assert_eq!(entry_patterns(&source), vec!["src/sw.ts"]);
    }

    #[test]
    fn inject_manifest_without_options_uses_the_defaults() {
        let source = pwa_config(r#"{ strategies: "injectManifest" }"#);
        assert_eq!(entry_patterns(&source), vec!["public/sw.js"]);
    }

    #[test]
    fn src_dir_follows_the_vite_root_option() {
        let source = r#"
            import { VitePWA } from "vite-plugin-pwa";
            export default {
                root: "client",
                plugins: [VitePWA({ strategies: "injectManifest", srcDir: "./", filename: "sw.ts" })],
            };
        "#;
        assert_eq!(entry_patterns(source), vec!["client/sw.ts"]);
    }

    #[test]
    fn paths_outside_the_package_are_parent_relative() {
        let sibling_root = r#"
            import { VitePWA } from "vite-plugin-pwa";
            export default {
                root: "../shared",
                plugins: [VitePWA({ strategies: "injectManifest", srcDir: "workers", filename: "sw.ts" })],
            };
        "#;
        let expected = vec![("../shared/workers/sw.ts".to_string(), true)];
        assert_eq!(entry_rules(sibling_root), expected);
        for src_dir in ["./../shared/workers", r"..\\shared\\workers"] {
            let source = pwa_config(&format!(
                r#"{{ strategies: "injectManifest", srcDir: "{src_dir}", filename: "sw.ts" }}"#
            ));
            assert_eq!(entry_rules(&source), expected, "srcDir {src_dir}");
        }
    }

    #[test]
    fn absolute_src_dir_and_filename_replace_the_earlier_segments() {
        let absolute_filename = pwa_config(
            r#"{ strategies: "injectManifest", srcDir: "workers", filename: "/project/packages/web/shared/sw.ts" }"#,
        );
        assert_eq!(entry_patterns(&absolute_filename), vec!["shared/sw.ts"]);

        let outside = pwa_config(
            r#"{ strategies: "injectManifest", srcDir: "/external/workers", filename: "sw.ts" }"#,
        );
        assert_eq!(
            entry_patterns(&outside),
            vec!["../../../external/workers/sw.ts"]
        );
    }

    #[test]
    fn a_conditional_plugin_and_a_satisfies_options_object_are_read() {
        let source = r#"
            import { VitePWA } from "vite-plugin-pwa";
            export default {
                plugins: [
                    process.env.NODE_ENV === "production" &&
                        VitePWA({ strategies: "injectManifest", filename: "a.ts" } satisfies object),
                    isProd ? VitePWA({ strategies: "injectManifest", filename: "b.ts" }) : null,
                ],
            };
        "#;
        assert_eq!(entry_patterns(source), vec!["public/a.ts", "public/b.ts"]);
    }

    #[test]
    fn options_that_build_no_source_worker_give_no_entries() {
        for options in [
            r#"{ srcDir: "src", filename: "sw.ts" }"#,
            r#"{ strategies: "generateSW", filename: "sw.ts" }"#,
            r#"{ strategies: ["injectManifest"], filename: "sw.ts" }"#,
            r#"{ strategies: "injectManifest", disable: true }"#,
            r#"{ strategies: "injectManifest", disable: isDev }"#,
            r#"{ strategies: "injectManifest", selfDestroying: true }"#,
            r#"{ strategies: "injectManifest", filename: name }"#,
            r#"{ strategies: "injectManifest", filename: "" }"#,
            r#"{ strategies: "injectManifest", filename: "old.ts", ...{ filename: "new.ts" } }"#,
            "options",
        ] {
            assert!(entry_patterns(&pwa_config(options)).is_empty(), "{options}");
        }
        let enabled = pwa_config(r#"{ strategies: "injectManifest", disable: false }"#);
        assert_eq!(entry_patterns(&enabled), vec!["public/sw.js"]);
    }

    #[test]
    fn a_computed_root_and_a_local_function_give_no_entries() {
        let computed_root = r#"
            import { VitePWA } from "vite-plugin-pwa";
            export default {
                root: process.env.APP_ROOT,
                plugins: [VitePWA({ strategies: "injectManifest" })],
            };
        "#;
        assert!(entry_patterns(computed_root).is_empty());

        let local_function = r#"
            function VitePWA(options) { return options; }
            export default { plugins: [VitePWA({ strategies: "injectManifest" })] };
        "#;
        assert!(entry_patterns(local_function).is_empty());
    }
}
