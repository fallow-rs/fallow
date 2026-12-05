//! Babel transpiler plugin.
//!
//! Detects Babel projects and marks config files as always used.
//! Parses babel config to extract presets, plugins, and imports as referenced dependencies.
//! Supports Babel short name resolution for presets/plugins and JSON config files.

use super::config_parser;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@babel/core"];

const CONFIG_PATTERNS: &[&str] = &[
    "babel.config.{js,cjs,mjs,ts,cts}",
    ".babelrc",
    ".babelrc.{js,cjs,mjs,json}",
];

const ALWAYS_USED: &[&str] = &[
    "babel.config.{js,cjs,mjs,ts,cts}",
    ".babelrc",
    ".babelrc.{js,cjs,mjs,json}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["@babel/core", "@babel/cli", "@babel/runtime"];

define_plugin! {
    struct BabelPlugin => "babel",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "babel",
    resolve_config(config_path, source, _root) {
        let mut result = PluginResult::default();

        let is_json = config_path.extension().is_some_and(|ext| ext == "json")
            || config_path
                .file_name()
                .is_some_and(|name| name == ".babelrc");
        let (parse_source, parse_path_buf) = if is_json {
            (config_parser::wrap_json_as_expression(source), config_path.with_extension("js"))
        } else {
            (source.to_string(), config_path.to_path_buf())
        };
        let parse_path: &std::path::Path = &parse_path_buf;

        let imports = config_parser::extract_imports(&parse_source, parse_path);
        for imp in &imports {
            let dep = crate::resolve::extract_package_name(imp);
            result.referenced_dependencies.push(dep);
        }

        let presets =
            config_parser::extract_config_shallow_strings(&parse_source, parse_path, "presets");
        for preset in &presets {
            result
                .referenced_dependencies
                .extend(resolve_babel_preset_name(preset));
        }

        let plugins =
            config_parser::extract_config_shallow_strings(&parse_source, parse_path, "plugins");
        for plugin in &plugins {
            result
                .referenced_dependencies
                .extend(resolve_babel_plugin_name(plugin));
        }

        if let Some(extends) =
            config_parser::extract_config_string(&parse_source, parse_path, &["extends"])
        {
            let dep = crate::resolve::extract_package_name(&extends);
            result.referenced_dependencies.push(dep);
        }

        result
    }
}

/// The kind of a Babel config entry. Babel normalizes preset and plugin names
/// with the same rules and a different infix.
#[derive(Clone, Copy)]
enum BabelEntryKind {
    Preset,
    Plugin,
}

impl BabelEntryKind {
    const fn infix(self) -> &'static str {
        match self {
            Self::Preset => "preset",
            Self::Plugin => "plugin",
        }
    }
}

/// Resolve a Babel preset name to the npm package that Babel loads.
///
/// Returns `None` for a relative or absolute path.
pub(super) fn resolve_babel_preset_name(name: &str) -> Option<String> {
    standardize_babel_name(BabelEntryKind::Preset, name)
}

/// Resolve a Babel plugin name to the npm package that Babel loads.
///
/// Returns `None` for a relative or absolute path.
pub(super) fn resolve_babel_plugin_name(name: &str) -> Option<String> {
    standardize_babel_name(BabelEntryKind::Plugin, name)
}

/// Apply the name normalization of Babel (`standardizeName` in
/// `@babel/core`), then keep only the package part of the result.
///
/// For a plugin (a preset uses `preset` in place of `plugin`):
/// - `"foo"` becomes `"babel-plugin-foo"`.
/// - `"@babel/foo"` becomes `"@babel/plugin-foo"`.
/// - `"@scope/foo"` becomes `"@scope/babel-plugin-foo"`, unless the name
///   already contains `babel-plugin`.
/// - `"@scope"` becomes `"@scope/babel-plugin"`.
/// - A name with a subpath, such as `"foo/bar"` or `"@scope/foo/bar"`, stays
///   as it is.
/// - `"module:<name>"` loads `<name>` with no change.
fn standardize_babel_name(kind: BabelEntryKind, name: &str) -> Option<String> {
    if let Some(exact) = name.strip_prefix("module:") {
        return package_of(exact);
    }
    if is_path(name) {
        return None;
    }

    let infix = kind.infix();
    let full = if let Some(scoped) = name.strip_prefix('@') {
        match scoped.split_once('/') {
            None if scoped == "babel" => name.to_string(),
            None => format!("{name}/babel-{infix}"),
            Some((_, tail)) if tail.contains('/') => name.to_string(),
            Some(("babel", tail)) if tail.starts_with(&format!("{infix}-")) => name.to_string(),
            Some(("babel", tail)) => format!("@babel/{infix}-{tail}"),
            Some((_, tail)) if names_babel_kind(tail, infix) => name.to_string(),
            Some((scope, tail)) => format!("@{scope}/babel-{infix}-{tail}"),
        }
    } else if name.contains('/') || name.starts_with(&format!("babel-{infix}-")) {
        name.to_string()
    } else {
        format!("babel-{infix}-{name}")
    };
    package_of(&full)
}

/// Whether a scoped package tail already names a Babel preset or plugin, as in
/// `babel-plugin`, `babel-plugin-foo` or `foo-babel-plugin`.
fn names_babel_kind(tail: &str, infix: &str) -> bool {
    let marker = format!("babel-{infix}");
    tail.match_indices(&marker).any(|(index, _)| {
        let rest = &tail[index + marker.len()..];
        rest.is_empty() || rest.starts_with('-')
    })
}

/// Whether a Babel entry names a file path instead of a package.
fn is_path(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.as_bytes().get(1) == Some(&b':')
}

/// The npm package of a specifier. A URL or another protocol gives `None`,
/// because a package name never contains `:`.
fn package_of(specifier: &str) -> Option<String> {
    if specifier.is_empty() || is_path(specifier) || specifier.contains(':') {
        return None;
    }
    Some(crate::resolve::extract_package_name(specifier))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_short_name() {
        assert_eq!(
            resolve_babel_preset_name("env").as_deref(),
            Some("babel-preset-env")
        );
    }

    #[test]
    fn preset_babel_scoped_short() {
        assert_eq!(
            resolve_babel_preset_name("@babel/env").as_deref(),
            Some("@babel/preset-env")
        );
    }

    #[test]
    fn preset_already_full() {
        assert_eq!(
            resolve_babel_preset_name("@babel/preset-env").as_deref(),
            Some("@babel/preset-env")
        );
    }

    #[test]
    fn preset_module_prefix() {
        assert_eq!(
            resolve_babel_preset_name("module:metro-react-native-babel-preset").as_deref(),
            Some("metro-react-native-babel-preset")
        );
    }

    #[test]
    fn plugin_module_prefix() {
        assert_eq!(
            resolve_babel_plugin_name("module:react-native-dotenv").as_deref(),
            Some("react-native-dotenv")
        );
    }

    #[test]
    fn plugin_short_name() {
        assert_eq!(
            resolve_babel_plugin_name("transform-runtime").as_deref(),
            Some("babel-plugin-transform-runtime")
        );
    }

    #[test]
    fn plugin_babel_scoped_short() {
        assert_eq!(
            resolve_babel_plugin_name("@babel/transform-runtime").as_deref(),
            Some("@babel/plugin-transform-runtime")
        );
    }

    #[test]
    fn plugin_already_full() {
        assert_eq!(
            resolve_babel_plugin_name("@babel/plugin-transform-runtime").as_deref(),
            Some("@babel/plugin-transform-runtime")
        );
    }

    /// Expected values come from `standardizeName` in `@babel/core`, followed by
    /// the package part of the result.
    #[test]
    fn names_follow_babel_normalization() {
        let cases: &[(&str, Option<&str>, Option<&str>)] = &[
            // (name, as a preset, as a plugin)
            ("env", Some("babel-preset-env"), Some("babel-plugin-env")),
            (
                "babel-preset-x",
                Some("babel-preset-x"),
                Some("babel-plugin-babel-preset-x"),
            ),
            (
                "@babel/env",
                Some("@babel/preset-env"),
                Some("@babel/plugin-env"),
            ),
            ("@babel/foo/bar", Some("@babel/foo"), Some("@babel/foo")),
            (
                "@emotion",
                Some("@emotion/babel-preset"),
                Some("@emotion/babel-plugin"),
            ),
            (
                "@scope/foo",
                Some("@scope/babel-preset-foo"),
                Some("@scope/babel-plugin-foo"),
            ),
            (
                "@scope/babel-plugin-foo",
                Some("@scope/babel-preset-babel-plugin-foo"),
                Some("@scope/babel-plugin-foo"),
            ),
            (
                "@scope/foo-babel-preset",
                Some("@scope/foo-babel-preset"),
                Some("@scope/babel-plugin-foo-babel-preset"),
            ),
            ("@nx/react/babel", Some("@nx/react"), Some("@nx/react")),
            ("foo/bar", Some("foo"), Some("foo")),
            (
                "module:@scope/pkg/sub",
                Some("@scope/pkg"),
                Some("@scope/pkg"),
            ),
            ("module:foo/lib/x", Some("foo"), Some("foo")),
            ("./local", None, None),
            ("../local", None, None),
            ("/abs/plugin.js", None, None),
            ("module:./local", None, None),
            ("module:", None, None),
            ("module:file:///x/y", None, None),
            ("C:\\babel\\plugin.js", None, None),
            ("C:/babel/plugin.js", None, None),
            ("@babel", Some("@babel"), Some("@babel")),
            (
                "@babel/preset-env",
                Some("@babel/preset-env"),
                Some("@babel/plugin-preset-env"),
            ),
            (
                "@babel/plugin-foo/bar",
                Some("@babel/plugin-foo"),
                Some("@babel/plugin-foo"),
            ),
            (
                "@scope/babel-pluginx",
                Some("@scope/babel-preset-babel-pluginx"),
                Some("@scope/babel-plugin-babel-pluginx"),
            ),
            (
                "@scope/babel-plugin",
                Some("@scope/babel-preset-babel-plugin"),
                Some("@scope/babel-plugin"),
            ),
            (
                "@scope/babel-plugin/sub",
                Some("@scope/babel-plugin"),
                Some("@scope/babel-plugin"),
            ),
            (
                "foo-babel-plugin",
                Some("babel-preset-foo-babel-plugin"),
                Some("babel-plugin-foo-babel-plugin"),
            ),
        ];
        for &(name, preset, plugin) in cases {
            assert_eq!(
                resolve_babel_preset_name(name).as_deref(),
                preset,
                "preset {name}"
            );
            assert_eq!(
                resolve_babel_plugin_name(name).as_deref(),
                plugin,
                "plugin {name}"
            );
        }
    }

    #[test]
    fn resolve_config_presets_and_plugins() {
        let source = r#"
            module.exports = {
                presets: ["@babel/env", ["@babel/react", { runtime: "automatic" }]],
                plugins: ["@babel/transform-runtime"]
            };
        "#;
        let plugin = BabelPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("babel.config.js"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@babel/preset-env".to_string()));
        assert!(deps.contains(&"@babel/preset-react".to_string()));
        assert!(deps.contains(&"@babel/plugin-transform-runtime".to_string()));
    }

    #[test]
    fn resolve_config_json_babelrc() {
        let source = r#"{"presets": ["@babel/env"], "plugins": ["@babel/transform-runtime"]}"#;
        let plugin = BabelPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new(".babelrc"),
            source,
            std::path::Path::new("/project"),
        );

        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@babel/preset-env".to_string()));
        assert!(deps.contains(&"@babel/plugin-transform-runtime".to_string()));
    }

    #[test]
    fn resolve_config_extends() {
        let source = r#"module.exports = { extends: "./base.config.js" };"#;
        let plugin = BabelPlugin;
        let result = plugin.resolve_config(
            std::path::Path::new("babel.config.js"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(!result.referenced_dependencies.is_empty());
    }
}
