//! Angular devkit plugin.
//!
//! A package names its schematics, its `ng update` migrations and its builders
//! in JSON collections. The Angular CLI loads the files of a collection at
//! runtime, so no source file imports them. The plugin makes each named file an
//! entry point. A package that uses `@nx/devkit` has the same collections for
//! its migrations.
//!
//! A collection counts only when a `package.json` names it. The plugin follows
//! the manifest of the root and of each workspace package. A library in an
//! Angular or Nx workspace is often not a package workspace, so the plugin also
//! follows the manifest of each project in `angular.json` and beside each
//! `project.json`.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;
use fallow_graph::resolve::OUTPUT_DIRS;
use serde_json::Value;

use super::{Plugin, PluginResult, config_parser, nx};
use crate::discover::project_read::read_project_file;

const ENABLERS: &[&str] = &[
    "@angular-devkit/",
    "@schematics/angular",
    "@angular/cli",
    "ng-packagr",
    "@nx/devkit",
];

const PROJECT_CONFIGS: &[&str] = &["angular.json", ".angular.json", "**/project.json"];

/// The manifest fields that name a collection of migrations, as a path or in
/// the `migrations` key of an object.
const MIGRATION_FIELDS: &[&str] = &["ng-update", "nx-migrations"];

pub struct AngularDevkitPlugin;

impl Plugin for AngularDevkitPlugin {
    fn name(&self) -> &'static str {
        "angular-devkit"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    /// A workspace package can leave the devkit dependency to the root
    /// manifest. A collection field is then the evidence.
    fn is_enabled_with_package_json(&self, _pkg: &PackageJson, root: &Path) -> bool {
        !named_collections(root, root).is_empty()
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        PROJECT_CONFIGS
    }

    fn always_used(&self) -> &'static [&'static str] {
        PROJECT_CONFIGS
    }

    fn resolve_package_json(&self, _pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        credit_manifest(root, root, &mut result);
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        let Some(config_dir) = ast.path.parent() else {
            return result;
        };
        if ast
            .path
            .file_name()
            .is_some_and(|name| name == "project.json")
        {
            credit_manifest(config_dir, root, &mut result);
            return result;
        }
        let projects = ast
            .query(|ast| ast.object_nested_strings(&["projects"], &["root"]))
            .unwrap_or_default();
        for project in projects {
            let dir = config_parser::lexical_normalize(&config_dir.join(project));
            credit_manifest(&dir, root, &mut result);
        }
        result
    }
}

/// Make the files of each collection that the `package.json` in `dir` names
/// entry points.
fn credit_manifest(dir: &Path, root: &Path, result: &mut PluginResult) {
    for named in named_collections(dir, root) {
        nx::resolve_collection_file(&source_collection(named, dir), root, result);
    }
}

/// The collection files that the `package.json` in `dir` names.
fn named_collections(dir: &Path, root: &Path) -> Vec<PathBuf> {
    let Some(manifest) = read_project_file(root, &dir.join("package.json"))
        .and_then(|source| serde_json::from_str::<Value>(&source).ok())
    else {
        return Vec::new();
    };
    let collections = nx::COLLECTION_KEYS.iter().map(|key| manifest.get(*key));
    let migrations = MIGRATION_FIELDS.iter().map(|key| {
        let field = manifest.get(*key)?;
        field.get("migrations").or(Some(field))
    });
    let mut paths: Vec<PathBuf> = collections
        .chain(migrations)
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| Path::new(path).extension().is_some_and(|ext| ext == "json"))
        .map(|path| config_parser::lexical_normalize(&dir.join(path)))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

/// The source file of `named` when it is in a build output directory. A
/// published manifest can name `./dist/schematics/collection.json` for the
/// source `schematics/collection.json` or `src/schematics/collection.json`.
/// Nx looks for the source in the same order. The source comes before the
/// output, so the result does not change after a build.
fn source_collection(named: PathBuf, package_dir: &Path) -> PathBuf {
    let below_output = named.strip_prefix(package_dir).ok().and_then(|relative| {
        let mut components = relative.components();
        let first = components.next()?.as_os_str().to_str()?;
        OUTPUT_DIRS
            .contains(&first)
            .then(|| components.as_path().to_path_buf())
    });
    below_output
        .into_iter()
        .flat_map(|below| {
            [
                package_dir.join(&below),
                package_dir.join("src").join(&below),
            ]
        })
        .find(|source| source.is_file())
        .unwrap_or(named)
}
