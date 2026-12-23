//! Angular devkit plugin.
//!
//! A package names its schematics, its `ng update` migrations and its builders
//! in JSON collections. The Angular CLI loads the files of a collection at
//! runtime, so no source file imports them. The plugin makes each named file an
//! entry point. A package that uses `@nx/devkit` has the same collections for
//! its migrations.
//!
//! The plugin finds a collection by its usual file name, because a library in
//! an Angular workspace is often not a declared package workspace. A file with
//! one of these names and other content gives no entry point.

use super::{Plugin, PluginResult, nx};

const COLLECTIONS: &[&str] = &[
    "**/collection.json",
    "**/migration.json",
    "**/migrations.json",
    "**/migration-collection.json",
    "**/builders.json",
];

define_plugin!(
    struct AngularDevkitPlugin => "angular-devkit",
    enablers: &[
        "@angular-devkit/",
        "@schematics/angular",
        "@angular/cli",
        "ng-packagr",
        "@nx/devkit",
    ],
    config_patterns: COLLECTIONS,
    always_used: COLLECTIONS,
    resolve_config(ast, root) {
        ast.query(|ast| {
            let mut result = PluginResult::default();
            nx::resolve_collection(ast, root, &mut result);
            result
        })
        .unwrap_or_default()
    },
);
