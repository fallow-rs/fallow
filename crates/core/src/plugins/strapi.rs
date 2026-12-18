//! Strapi v5 plugin.
//!
//! Detects Strapi projects and marks the framework-loaded convention
//! directories as entry points. Strapi loads these files by path at boot, so no
//! application module imports them.

use std::path::Path;

use fallow_config::PackageJson;

use super::Plugin;

const ENABLERS: &[&str] = &["@strapi/strapi"];

/// Strapi reads only the top level of each convention directory, so nested
/// helper files stay reportable. Strapi builds TypeScript to `dist` and loads
/// the same layout from there.
const ENTRY_PATTERNS: &[&str] = &[
    "config/*.{ts,js}",
    "config/env/*/*.{ts,js}",
    "src/index.{ts,js}",
    "src/api/*/index.{ts,js}",
    "src/api/*/{config,routes,controllers,services,policies,middlewares}/*.{ts,js}",
    "src/api/*/content-types/*/*.{ts,js}",
    "src/extensions/**/strapi-server.{ts,js}",
    "src/middlewares/*.{ts,js}",
    "src/policies/*.{ts,js}",
    "src/plugins/*/strapi-{server,admin}.{ts,js}",
    "src/admin/app.{tsx,ts,jsx,js,mjs}",
    "src/admin/vite.config.{ts,js}",
    "database/migrations/*.{ts,js}",
];

/// Strapi reads the default export of each file that it loads by path.
const DEFAULT_EXPORTS: &[&str] = &["default"];

/// `@strapi/strapi` lists the admin panel packages as peer dependencies, so a
/// Strapi project declares them without an import. The database clients are
/// loaded by name from `config/database`.
const TOOLING_DEPENDENCIES: &[&str] = &[
    "@strapi/strapi",
    "react",
    "react-dom",
    "react-router-dom",
    "styled-components",
    "better-sqlite3",
    "mysql2",
    "pg",
];

/// Strapi loads each plugin declared in `package.json` and each upload or
/// email provider that `config/plugins` names, without an import.
const OFFICIAL_PREFIXES: &[&str] = &["@strapi/plugin-", "@strapi/provider-", "@strapi-community/"];

/// Community plugin and provider names, also under a scope.
const COMMUNITY_NAME_PREFIXES: &[&str] = &["strapi-plugin-", "strapi-provider-"];

pub struct StrapiPlugin;

impl Plugin for StrapiPlugin {
    fn name(&self) -> &'static str {
        "strapi"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        ENTRY_PATTERNS
            .iter()
            .map(|pattern| (*pattern, DEFAULT_EXPORTS))
            .collect()
    }

    fn package_json_referenced_dependencies(&self, pkg: &PackageJson, _root: &Path) -> Vec<String> {
        let mut deps: Vec<String> = pkg
            .all_dependency_names()
            .into_iter()
            .filter(|dep| is_strapi_extension(dep))
            .collect();
        deps.sort();
        deps.dedup();
        deps
    }
}

fn is_strapi_extension(dep: &str) -> bool {
    if OFFICIAL_PREFIXES
        .iter()
        .any(|prefix| dep.starts_with(prefix))
    {
        return true;
    }
    let name = dep.rsplit_once('/').map_or(dep, |(_, name)| name);
    COMMUNITY_NAME_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_strapi_plugins_and_providers_from_package_json() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "dependencies": {
                    "@strapi/strapi": "5.0.0",
                    "@strapi/plugin-seo": "2.0.0",
                    "@strapi/provider-upload-aws-s3": "5.0.0",
                    "@_sh/strapi-plugin-ckeditor": "6.0.0",
                    "strapi-provider-email-resend": "1.0.0",
                    "lodash": "4.0.0"
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            StrapiPlugin.package_json_referenced_dependencies(&pkg, Path::new("/project")),
            vec![
                "@_sh/strapi-plugin-ckeditor",
                "@strapi/plugin-seo",
                "@strapi/provider-upload-aws-s3",
                "strapi-provider-email-resend",
            ]
        );
    }
}
