//! Strapi v5 plugin.
//!
//! Detects Strapi projects and marks the framework-loaded convention
//! directories as entry points. Strapi loads these files by path at boot, so no
//! application module imports them.

use super::Plugin;

const ENABLERS: &[&str] = &["@strapi/strapi"];

const ENTRY_PATTERNS: &[&str] = &[
    "config/*.{ts,js}",
    "config/env/*/*.{ts,js}",
    "src/index.{ts,js}",
    "src/api/*/{routes,controllers,services,content-types,policies,middlewares}/**/*.{ts,js}",
    "src/extensions/**/*.{ts,js}",
    "src/middlewares/**/*.{ts,js}",
    "src/policies/**/*.{ts,js}",
    "src/admin/app.{tsx,ts,jsx,js}",
    "src/admin/vite.config.{ts,js}",
    "database/migrations/**/*.{ts,js}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@strapi/strapi",
    "@strapi/plugin-users-permissions",
    "@strapi/plugin-cloud",
    "better-sqlite3",
    "mysql2",
    "pg",
];

define_plugin! {
    struct StrapiPlugin => "strapi",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
}
