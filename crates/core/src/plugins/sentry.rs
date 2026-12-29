//! Sentry error tracking plugin.
//!
//! Detects Sentry projects and marks client/server/edge config files as always used.
//! For TanStack Start, the `sentryTanstackStart()` Vite plugin of
//! `@sentry/tanstackstart-react` loads the first existing
//! `instrument.server.{ts,mts,js,mjs}` from the project root, else from `src/`,
//! when the server starts. That one file is a runtime entry point.

use std::path::Path;

use fallow_config::PackageJson;

use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &[
    "@sentry/nextjs",
    "@sentry/react",
    "@sentry/node",
    "@sentry/browser",
    "@sentry/tanstackstart-react",
];

const ALWAYS_USED: &[&str] = &[
    "sentry.client.config.{ts,js,mjs}",
    "sentry.server.config.{ts,js,mjs}",
    "sentry.edge.config.{ts,js,mjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@sentry/nextjs",
    "@sentry/react",
    "@sentry/node",
    "@sentry/browser",
    "@sentry/cli",
    "@sentry/webpack-plugin",
    "@sentry/vite-plugin",
];

const TANSTACK_START_SDK: &str = "@sentry/tanstackstart-react";

/// The lookup order of `findServerInstrumentationFile` in the SDK: each
/// directory in turn, each file name in turn. The SDK loads the first match.
const SERVER_INSTRUMENTATION_DIRS: &[&str] = &["", "src/"];
const SERVER_INSTRUMENTATION_FILES: &[&str] = &[
    "instrument.server.ts",
    "instrument.server.mts",
    "instrument.server.js",
    "instrument.server.mjs",
];

/// The server instrumentation file that the TanStack Start SDK loads, relative
/// to `root`.
fn server_instrumentation_file(root: &Path) -> Option<String> {
    SERVER_INSTRUMENTATION_DIRS.iter().find_map(|dir| {
        SERVER_INSTRUMENTATION_FILES.iter().find_map(|file| {
            let relative = format!("{dir}{file}");
            let candidate = root.join(&relative);
            (crate::discover::project_read::is_probed_file_if_cached(&candidate)
                && crate::discover::project_read::is_inside_scope(root, &candidate))
            .then_some(relative)
        })
    })
}

pub struct SentryPlugin;

impl Plugin for SentryPlugin {
    fn name(&self) -> &'static str {
        "sentry"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        if pkg.has_dependency(TANSTACK_START_SDK)
            && let Some(file) = server_instrumentation_file(root)
        {
            result
                .entry_patterns
                .push(PathRule::new(globset::escape(&file)));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, "export {};").expect("write");
    }

    fn entries(raw: &str, root: &Path) -> Vec<String> {
        let pkg = PackageJson::parse(raw).expect("package.json");
        SentryPlugin
            .resolve_package_json(&pkg, root)
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.clone())
            .collect()
    }

    const TANSTACK: &str = r#"{"dependencies":{"@sentry/tanstackstart-react":"11"}}"#;

    #[test]
    fn root_file_wins_over_src_and_extension_order_holds() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(&dir.path().join("instrument.server.mjs"));
        write(&dir.path().join("instrument.server.mts"));
        write(&dir.path().join("src/instrument.server.ts"));
        assert_eq!(entries(TANSTACK, dir.path()), ["instrument.server.mts"]);
    }

    #[test]
    fn src_file_is_the_fallback() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(&dir.path().join("src/instrument.server.js"));
        assert_eq!(entries(TANSTACK, dir.path()), ["src/instrument.server.js"]);
    }

    #[test]
    fn other_sentry_sdks_add_no_server_instrumentation_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(&dir.path().join("instrument.server.ts"));
        let raw = r#"{"dependencies":{"@sentry/nextjs":"11"}}"#;
        assert!(entries(raw, dir.path()).is_empty());
    }
}
