//! Vue CLI plugin.
//!
//! `vue-cli-service` loads each plugin that `dependencies`, `devDependencies`
//! or `optionalDependencies` lists, and each local file of `vuePlugins.service`,
//! so no source file and no config has to name them. With
//! `vuePlugins.resolveFrom` it reads another `package.json` in place of this
//! one, and this plugin does not follow it.

use std::path::Path;
use std::sync::LazyLock;

use fallow_config::PackageJson;
use regex::Regex;
use serde_json::Value;

use super::module_request::push_local_module;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@vue/cli-service"];

/// `pluginRE` of `@vue/cli-shared-utils`, where `\w` is ASCII.
#[expect(
    clippy::expect_used,
    reason = "the static plugin name pattern is hard-coded and covered by plugin tests"
)]
static PLUGIN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(@vue/|vue-|@(?-u:[\w-])+\.?(?-u:[\w-])+/vue-)cli-plugin-").expect("valid regex")
});

pub struct VueCliPlugin;

impl Plugin for VueCliPlugin {
    fn name(&self) -> &'static str {
        "vue-cli"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn package_json_referenced_dependencies(&self, pkg: &PackageJson, _root: &Path) -> Vec<String> {
        if reads_another_manifest(pkg) {
            return Vec::new();
        }
        let mut plugins = pkg.production_dependency_names();
        plugins.extend(pkg.dev_dependency_names());
        // `read-pkg`, which the service uses, adds these to `dependencies`.
        plugins.extend(pkg.optional_dependency_names());
        plugins.retain(|name| PLUGIN_NAME.is_match(name));
        plugins.sort_unstable();
        plugins.dedup();
        plugins
    }

    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        if reads_another_manifest(pkg) {
            return result;
        }
        let services = vue_plugins_option(pkg, "service").and_then(Value::as_array);
        for file in services.into_iter().flatten().filter_map(Value::as_str) {
            // The service loads `./<file>` from the package directory.
            push_local_module(&mut result, root, &format!("./{file}"));
        }
        result
    }
}

fn vue_plugins_option<'a>(pkg: &'a PackageJson, key: &str) -> Option<&'a Value> {
    pkg.inline_tool_config("vuePlugins")?.get(key)
}

/// The service takes nothing from a manifest with `vuePlugins.resolveFrom`.
fn reads_another_manifest(pkg: &PackageJson) -> bool {
    vue_plugins_option(pkg, "resolveFrom")
        .and_then(Value::as_str)
        .is_some_and(|dir| !dir.is_empty())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_config::PackageJson;

    use super::super::registry::PluginRegistry;

    fn credited(pkg: serde_json::Value) -> Vec<String> {
        let pkg: PackageJson = serde_json::from_value(pkg).unwrap();
        let root = Path::new("/project");
        let result = PluginRegistry::default()
            .try_run(&pkg, root, &[])
            .expect("plugin run");
        let mut names: Vec<String> = result
            .package_referenced_dependencies
            .into_iter()
            .filter(|(manifest, _)| *manifest == root.join("package.json"))
            .map(|(_, name)| name)
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn credits_only_the_packages_that_vue_cli_service_loads() {
        let names = credited(serde_json::json!({
            "dependencies": {
                "@vue/cli-plugin-pwa": "5",
                "vue-cli-plugin-vuetify": "2",
                "@vue/cli-shared-utils": "5"
            },
            "devDependencies": {
                "@vue/cli-service": "5",
                "@vue/cli-plugin-eslint": "5",
                "@acme/vue-cli-plugin-i18n": "1",
                "@acme.io/vue-cli-plugin-docs": "1",
                "@acme/cli-plugin-other": "1",
                "my-vue-cli-plugin-other": "1",
                "vue-cli-plugin": "1"
            },
            "peerDependencies": { "vue-cli-plugin-peer": "1" },
            "optionalDependencies": { "vue-cli-plugin-optional": "1" }
        }));

        assert_eq!(
            names,
            [
                "@acme.io/vue-cli-plugin-docs",
                "@acme/vue-cli-plugin-i18n",
                "@vue/cli-plugin-eslint",
                "@vue/cli-plugin-pwa",
                "vue-cli-plugin-optional",
                "vue-cli-plugin-vuetify",
            ]
        );
    }

    #[test]
    fn credits_no_package_without_vue_cli_service() {
        let names = credited(serde_json::json!({
            "devDependencies": { "@vue/cli-plugin-eslint": "5" }
        }));

        assert!(names.is_empty(), "got {names:?}");
    }

    #[test]
    fn takes_nothing_from_a_manifest_that_resolve_from_redirects() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("env.js"), "").expect("write");
        let pkg: PackageJson = serde_json::from_value(serde_json::json!({
            "devDependencies": { "@vue/cli-service": "5", "@vue/cli-plugin-pwa": "5" },
            "vuePlugins": { "resolveFrom": "../..", "service": ["env.js"] }
        }))
        .unwrap();

        let result = PluginRegistry::default()
            .try_run(&pkg, root, &[])
            .expect("plugin run");

        let credits = &result.package_referenced_dependencies;
        assert!(credits.is_empty(), "got {credits:?}");
        let files = &result.setup_files;
        assert!(files.is_empty(), "got {files:?}");
    }

    #[test]
    fn keeps_the_local_service_plugins_of_the_manifest() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("build/pwa")).expect("create dirs");
        std::fs::write(root.join("build/env.js"), "").expect("write");
        std::fs::write(root.join("build/pwa/index.js"), "").expect("write");
        let pkg: PackageJson = serde_json::from_value(serde_json::json!({
            "devDependencies": { "@vue/cli-service": "5" },
            "vuePlugins": { "resolveFrom": "", "service": ["build/env", "./build/pwa", 1] }
        }))
        .unwrap();

        let result = PluginRegistry::default()
            .try_run(&pkg, root, &[])
            .expect("plugin run");
        let files: Vec<_> = result.setup_files.iter().map(|(path, _)| path).collect();

        assert_eq!(
            files,
            [&root.join("build/env.js"), &root.join("build/pwa/index.js")]
        );
    }
}
