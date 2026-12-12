//! Browserslist plugin.
//!
//! A Browserslist query can load a shareable config package with
//! `extends <package>`. The package has no import in the project, so the
//! plugin credits each package that an `extends` query names.
//!
//! The plugin reads the `browserslist` key of `package.json`, a
//! `.browserslistrc` file, and a `browserslist` file. The key holds a query
//! string, an array of queries, or an object that maps an environment to a
//! query string or an array. A config file holds one or more queries on each
//! line, `#` comments, and `[environment]` section headers.

use std::path::Path;

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["browserslist"];

const CONFIG_PATTERNS: &[&str] = &[".browserslistrc", "browserslist"];

/// The name prefix that Browserslist requires for an unscoped shareable config.
const CONFIG_PREFIX: &str = "browserslist-config-";

/// The package name that Browserslist requires below a scope, as in
/// `@scope/browserslist-config` or `@scope/browserslist-config-name`.
const SCOPED_CONFIG_NAME: &str = "browserslist-config";

pub struct BrowserslistPlugin;

impl Plugin for BrowserslistPlugin {
    fn name(&self) -> &'static str {
        "browserslist"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    /// Browserslist is a transitive dependency of most build tools, so a
    /// project seldom declares it. A declared shareable config package also
    /// activates the plugin.
    fn is_enabled_with_deps(&self, deps: &[String], _root: &Path) -> bool {
        deps.iter()
            .any(|dep| dep == "browserslist" || is_shareable_config_name(dep))
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some("browserslist")
    }

    fn resolve_config(&self, config_path: &Path, source: &str, _root: &Path) -> PluginResult {
        let queries = if config_path.extension().is_some_and(|ext| ext == "json") {
            json_queries(source)
        } else {
            text_queries(source)
        };
        let mut result = PluginResult::default();
        for query in &queries {
            for name in extended_configs(query) {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(name));
            }
        }
        result
    }
}

/// Whether `name` follows the naming rule of Browserslist for a shareable
/// config package.
fn is_shareable_config_name(name: &str) -> bool {
    if name.starts_with(CONFIG_PREFIX) {
        return true;
    }
    let Some(scoped) = name.strip_prefix('@') else {
        return false;
    };
    scoped.split_once('/').is_some_and(|(_, package)| {
        package == SCOPED_CONFIG_NAME
            || package
                .strip_prefix(SCOPED_CONFIG_NAME)
                .is_some_and(|rest| rest.starts_with('-'))
    })
}

/// The query strings of the `browserslist` key of `package.json`.
fn json_queries(source: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(source) else {
        return Vec::new();
    };
    let mut queries = Vec::new();
    match &value {
        serde_json::Value::Object(environments) => {
            for environment in environments.values() {
                push_json_queries(environment, &mut queries);
            }
        }
        other => push_json_queries(other, &mut queries),
    }
    queries
}

fn push_json_queries(value: &serde_json::Value, queries: &mut Vec<String>) {
    match value {
        serde_json::Value::String(query) => queries.push(query.clone()),
        serde_json::Value::Array(items) => queries.extend(
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string),
        ),
        _ => {}
    }
}

/// The query lines of a `.browserslistrc` or `browserslist` file, without
/// comments and section headers.
fn text_queries(source: &str) -> Vec<String> {
    source
        .lines()
        .map(|line| line.split_once('#').map_or(line, |(query, _)| query).trim())
        .filter(|line| !line.is_empty() && !line.starts_with('['))
        .map(str::to_string)
        .collect()
}

/// The package names of the `extends` queries in `query`. Browserslist
/// separates the queries of one string with `,`, `or` and `and`.
fn extended_configs(query: &str) -> Vec<&str> {
    query
        .split(',')
        .flat_map(split_on_combiners)
        .filter_map(|part| {
            let (keyword, name) = part.trim().split_once(char::is_whitespace)?;
            if !keyword.eq_ignore_ascii_case("extends") {
                return None;
            }
            let name = name.trim();
            (!name.is_empty() && !name.contains(char::is_whitespace)).then_some(name)
        })
        .collect()
}

/// Split `query` on the ` or ` and ` and ` combiners, case-insensitive.
fn split_on_combiners(query: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut words = query.split_whitespace().peekable();
    let mut offset = 0;
    while let Some(word) = words.next() {
        let word_start = offset + query[offset..].find(word).unwrap_or(0);
        offset = word_start + word.len();
        if (word.eq_ignore_ascii_case("or") || word.eq_ignore_ascii_case("and"))
            && words.peek().is_some()
            && word_start > start
        {
            parts.push(&query[start..word_start]);
            start = offset;
        }
    }
    parts.push(&query[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deps(plugin: &BrowserslistPlugin, path: &str, source: &str) -> Vec<String> {
        plugin
            .resolve_config(Path::new(path), source, Path::new("/project"))
            .referenced_dependencies
    }

    #[test]
    fn package_json_array_credits_extended_config() {
        let found = deps(
            &BrowserslistPlugin,
            "/project/browserslist.config.json",
            r#"["extends @acme/browserslist-config", "> 1%"]"#,
        );
        assert_eq!(found, vec!["@acme/browserslist-config".to_string()]);
    }

    #[test]
    fn package_json_string_and_environments_credit_extended_configs() {
        let plugin = BrowserslistPlugin;
        assert_eq!(
            deps(
                &plugin,
                "/project/browserslist.config.json",
                r#""last 2 versions, extends browserslist-config-acme""#,
            ),
            vec!["browserslist-config-acme".to_string()]
        );
        assert_eq!(
            deps(
                &plugin,
                "/project/browserslist.config.json",
                r#"{"production": ["extends browserslist-config-prod"], "development": "Extends @acme/browserslist-config-dev"}"#,
            ),
            vec![
                "browserslist-config-prod".to_string(),
                "@acme/browserslist-config-dev".to_string()
            ]
        );
    }

    #[test]
    fn config_file_skips_comments_and_sections() {
        let source = "# extends browserslist-config-commented\n[production]\nextends browserslist-config-acme # shared\n> 1% or extends @acme/browserslist-config/legacy\nnot dead\n";
        assert_eq!(
            deps(&BrowserslistPlugin, "/project/.browserslistrc", source),
            vec![
                "browserslist-config-acme".to_string(),
                "@acme/browserslist-config".to_string()
            ]
        );
    }

    #[test]
    fn queries_without_extends_credit_nothing() {
        let plugin = BrowserslistPlugin;
        assert!(deps(&plugin, "/project/browserslist", "defaults\nnot dead\n").is_empty());
        assert!(deps(&plugin, "/project/browserslist.config.json", "{not json").is_empty());
        assert!(deps(&plugin, "/project/browserslist.config.json", "42").is_empty());
    }

    #[test]
    fn shareable_config_names_activate_the_plugin() {
        let plugin = BrowserslistPlugin;
        let root = Path::new("/project");
        for name in [
            "browserslist",
            "browserslist-config-acme",
            "@acme/browserslist-config",
            "@acme/browserslist-config-web",
        ] {
            assert!(
                plugin.is_enabled_with_deps(&[name.to_string()], root),
                "{name} must activate the plugin"
            );
        }
        for name in ["left-pad", "@acme/browserslist-configs", "browserslist-useragent"] {
            assert!(
                !plugin.is_enabled_with_deps(&[name.to_string()], root),
                "{name} must not activate the plugin"
            );
        }
    }
}
