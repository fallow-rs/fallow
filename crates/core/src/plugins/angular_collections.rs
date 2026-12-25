//! Angular CLI collections of a published package.
//!
//! A package names its collection files in `package.json`: `schematics`,
//! `ng-update.migrations` and `builders`. The Angular CLI loads the `factory`
//! or `implementation` module of each entry at run time, so no source file
//! imports these modules.
//!
//! Such a package is often a tool without an Angular application. This plugin
//! is separate from the `angular` plugin, which makes `src/app/` files entry
//! points and credits packages such as `rxjs` and `tslib`.

use std::path::Path;

use fallow_config::PackageJson;
use serde_json::Value;

use super::config_modules::read_named_config;
use super::config_parser::normalize_config_path_buf;
use super::nx::resolve_collection;
use super::{Plugin, PluginResult};

const DEVKIT_PACKAGES: &[&str] = &["@angular-devkit/architect", "@angular-devkit/schematics"];

pub struct AngularCollectionsPlugin;

impl Plugin for AngularCollectionsPlugin {
    fn name(&self) -> &'static str {
        "angular-collections"
    }

    fn enablers(&self) -> &'static [&'static str] {
        DEVKIT_PACKAGES
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        DEVKIT_PACKAGES
    }

    fn is_enabled_with_package_json(&self, pkg: &PackageJson, _root: &Path) -> bool {
        collection_paths(pkg).next().is_some()
    }

    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let manifest = root.join("package.json");
        for raw_path in collection_paths(pkg) {
            let Some(relative) = normalize_config_path_buf(raw_path, &manifest, root) else {
                continue;
            };
            let collection = read_named_config(&root.join(&relative), root, |ast| {
                let mut collection = PluginResult::default();
                resolve_collection(ast, root, &mut collection);
                collection
            });
            if let Some(collection) = collection {
                result
                    .always_used_files
                    .push(relative.to_string_lossy().replace('\\', "/"));
                result.entry_patterns.extend(collection.entry_patterns);
                result
                    .always_used_files
                    .extend(collection.always_used_files);
            }
        }
        result
    }
}

/// The collection files that `package.json` names. Other tools use the same
/// field names with other values, so only a path to a `.json` file counts.
fn collection_paths(pkg: &PackageJson) -> impl Iterator<Item = &str> {
    let migrations = pkg
        .inline_tool_config("ng-update")
        .and_then(|value| value.get("migrations"));
    [
        pkg.inline_tool_config("schematics"),
        migrations,
        pkg.inline_tool_config("builders"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .filter(|path| {
        Path::new(path)
            .extension()
            .is_some_and(|extension| extension == "json")
    })
}
