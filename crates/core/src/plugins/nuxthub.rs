//! NuxtHub plugin.
//!
//! The Nuxt module `@nuxthub/core` generates the packages `@nuxthub/db`,
//! `@nuxthub/kv` and `@nuxthub/blob` in `node_modules`, and gives each one a
//! `hub:` alias (issue #7211). No manifest has to list them. The Nuxt plugin
//! reads the `hub` options and adds the database schema files.

use super::{Plugin, ProvidedDependencyRule};

const ENABLERS: &[&str] = &["@nuxthub/core"];

/// The generated modules. Another package of the `@nuxthub` scope is a real
/// dependency.
const GENERATED_MODULES: &[&str] = &[
    "@nuxthub/db",
    "@nuxthub/kv",
    "@nuxthub/blob",
    "hub:db",
    "hub:db:schema",
    "hub:kv",
    "hub:blob",
];

const GENERATED_SUBPATHS: &[&str] = &["@nuxthub/db/", "@nuxthub/kv/", "@nuxthub/blob/"];

define_plugin! {
    struct NuxtHubPlugin => "nuxthub",
    enablers: ENABLERS,
    provided_dependencies: vec![ProvidedDependencyRule::new(
        "**/*",
        GENERATED_MODULES.iter().copied(),
        GENERATED_SUBPATHS.iter().copied(),
    )],
}
