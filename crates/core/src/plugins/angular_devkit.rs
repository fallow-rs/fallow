//! Angular devkit plugin.
//!
//! A package names its schematics, its `ng update` migrations and its builders
//! in JSON collections. The Angular CLI loads the files of a collection at
//! runtime, so no source file imports them. The plugin makes each named file an
//! entry point. A package that uses `@nx/devkit` has the same collections for
//! its migrations.
//!
//! A collection counts only when a `package.json` names it. For the root and
//! each workspace package, the plugin follows the fields of the manifest. A
//! library in an Angular workspace is often not a declared package workspace,
//! so the plugin also finds a collection by its usual file name, and then looks
//! for the manifest above it.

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

const COLLECTIONS: &[&str] = &[
    "**/collection.json",
    "**/migration.json",
    "**/migrations.json",
    "**/migration-collection.json",
    "**/builders.json",
];

/// The manifest fields whose `migrations` value names a collection.
const MIGRATION_FIELDS: &[&str] = &["ng-update", "nx-migrations"];

pub struct AngularDevkitPlugin;

impl Plugin for AngularDevkitPlugin {
    fn name(&self) -> &'static str {
        "angular-devkit"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        COLLECTIONS
    }

    fn always_used(&self) -> &'static [&'static str] {
        COLLECTIONS
    }

    fn resolve_package_json(&self, _pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        for path in named_collections(root, root) {
            if !config_parser::is_inside_root(&path, root) {
                continue;
            }
            let Some(source) = read_project_file(root, &path) else {
                continue;
            };
            config_parser::ParsedConfigAst::with(&source, &path, |ast| {
                ast.query(|ast| nx::resolve_collection(ast, root, &mut result));
            });
        }
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        if !is_named_collection(ast.path, root) {
            return PluginResult::default();
        }
        ast.query(|ast| {
            let mut result = PluginResult::default();
            nx::resolve_collection(ast, root, &mut result);
            result
        })
        .unwrap_or_default()
    }
}

/// The collection files that the `package.json` in `dir` names, with the source
/// files of a build output.
fn named_collections(dir: &Path, root: &Path) -> Vec<PathBuf> {
    let Some(manifest) = read_project_file(root, &dir.join("package.json"))
        .and_then(|source| serde_json::from_str::<Value>(&source).ok())
    else {
        return Vec::new();
    };
    let collections = nx::COLLECTION_KEYS.iter().map(|key| manifest.get(*key));
    let migrations = MIGRATION_FIELDS
        .iter()
        .map(|key| manifest.get(*key)?.get("migrations"));
    collections
        .chain(migrations)
        .flatten()
        .filter_map(Value::as_str)
        .map(|path| config_parser::lexical_normalize(&dir.join(path)))
        .flat_map(|path| with_source_files(path, dir))
        .collect()
}

/// Whether a `package.json` in a directory above `collection` names it. The
/// walk does not stop at the first manifest, because a schematics directory
/// often has its own `package.json` with only a module type.
fn is_named_collection(collection: &Path, root: &Path) -> bool {
    collection
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .any(|dir| {
            named_collections(dir, root)
                .iter()
                .any(|named| named == collection)
        })
}

/// `named`, and its source file when it is in a build output directory. A
/// published manifest can name `./dist/schematics/collection.json` for the
/// source `schematics/collection.json` or `src/schematics/collection.json`.
fn with_source_files(named: PathBuf, package_dir: &Path) -> Vec<PathBuf> {
    let below_output = named.strip_prefix(package_dir).ok().and_then(|relative| {
        let mut components = relative.components();
        let first = components.next()?.as_os_str().to_str()?;
        OUTPUT_DIRS
            .contains(&first)
            .then(|| components.as_path().to_path_buf())
    });
    let mut paths = vec![named];
    if let Some(below) = below_output {
        paths.push(package_dir.join(&below));
        paths.push(package_dir.join("src").join(below));
    }
    paths
}
