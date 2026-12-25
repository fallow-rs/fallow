//! `auto` release tool plugin.
//!
//! `auto` loads its plugins by a short name, so `.autorc` names
//! `first-time-contributor` for the `@auto-it/first-time-contributor` package.
//! The plugin credits the packages and the local modules that the config names.

use std::path::Path;

use fallow_config::PackageJson;
use fallow_config::yaml::YamlNode;

use super::config_parser::{
    ParsedConfigAst, find_config_object, find_property, lexical_normalize, resolve_sibling_module,
};
use super::{Plugin, PluginResult};
use crate::discover::project_read::{config_project_root, is_probed_file, read_project_file};

const ENABLERS: &[&str] = &["auto", "@auto-it/"];

const CONFIG_PATTERNS: &[&str] = &[
    ".autorc",
    ".autorc.{json,yaml,yml,ts,js,cjs}",
    "auto.config.{ts,js,cjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["auto"];

/// The config files in the search order of `auto`. It reads one of them, and
/// only when `package.json` in the same directory has no `auto` key.
const CONFIG_FILES: &[&str] = &[
    ".autorc",
    ".autorc.json",
    ".autorc.yaml",
    ".autorc.yml",
    ".autorc.ts",
    ".autorc.js",
    ".autorc.cjs",
    "auto.config.js",
    "auto.config.cjs",
    "auto.config.ts",
];

/// The key of the config in `package.json`.
const MANIFEST_KEY: &str = "auto";

const MANIFEST: &str = "package.json";

/// The prefixes that `auto` puts before a plugin name, in its order.
const PLUGIN_PREFIXES: &[&str] = &["auto-plugin-", "@auto-canary/", "@auto-it/"];

/// The plugin that `auto` uses when no config has a `plugins` list.
const DEFAULT_PLUGIN: &str = "@auto-it/npm";

pub struct AutoPlugin;

impl Plugin for AutoPlugin {
    fn name(&self) -> &'static str {
        "auto"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn package_json_config_key(&self) -> Option<&'static str> {
        Some(MANIFEST_KEY)
    }

    /// A run without a config uses the default plugin. A config in this
    /// directory or above it decides otherwise.
    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let project_root = config_project_root(root);
        let has_config = |dir: &Path| {
            CONFIG_FILES
                .iter()
                .any(|name| is_probed_file(&dir.join(name)))
                || AutoConfig::read_file(&dir.join(MANIFEST), &project_root).is_some()
        };
        if runs_auto(pkg)
            && !root
                .ancestors()
                .take_while(|dir| dir.starts_with(&project_root))
                .any(has_config)
        {
            result
                .referenced_dependencies
                .push(DEFAULT_PLUGIN.to_string());
        }
        result
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let config_path = root.join(ast.path);
        let dir = config_path.parent().unwrap_or(root);
        let project_root = config_project_root(root);
        let position = CONFIG_FILES
            .iter()
            .position(|name| config_path.ends_with(name));
        let config = match position {
            // The registry does not read the `auto` key of a manifest next to
            // a config file, and the key comes first.
            Some(position) => match AutoConfig::read_file(&dir.join(MANIFEST), &project_root) {
                Some(config) => config,
                None if CONFIG_FILES[..position]
                    .iter()
                    .any(|name| is_probed_file(&dir.join(name))) =>
                {
                    return result;
                }
                None => {
                    super::add_import_referenced_dependencies(&mut result, ast);
                    AutoConfig::read(ast)
                }
            },
            None => AutoConfig::read(ast),
        };
        config.credit(&mut result, dir, &project_root);
        result
    }
}

/// Whether a package script has the `auto` command.
fn runs_auto(pkg: &PackageJson) -> bool {
    pkg.scripts.iter().flatten().any(|(_, script)| {
        script
            .split(|c: char| c.is_whitespace() || matches!(c, '&' | '|' | ';' | '(' | ')'))
            .any(|word| word == "auto")
    })
}

#[derive(Default)]
struct AutoConfig {
    /// `None` when the config has no `plugins` list.
    plugins: Option<Vec<String>>,
    extends: Option<String>,
}

impl AutoConfig {
    fn read(ast: &ParsedConfigAst<'_, '_>) -> Self {
        let extension = ast
            .path
            .extension()
            .and_then(|extension| extension.to_str());
        match extension {
            Some("ts" | "js" | "cjs") => {
                let plugins = ast.shallow_strings("plugins");
                let has_list = !plugins.is_empty()
                    || ast
                        .literal()
                        .and_then(find_config_object)
                        .is_some_and(|config| find_property(config, "plugins").is_some());
                Self {
                    plugins: has_list.then_some(plugins),
                    extends: ast.string(&["extends"]),
                }
            }
            // `.autorc` holds YAML or JSON, and YAML reads JSON too.
            _ => fallow_config::yaml::parse(ast.source)
                .map(|document| Self::from_node(document.root()))
                .unwrap_or_default(),
        }
    }

    /// The config in a JSON file, or in the `auto` key of a `package.json`.
    fn read_file(path: &Path, project_root: &Path) -> Option<Self> {
        let source = read_project_file(project_root, path)?;
        let document = fallow_config::yaml::parse(&source).ok()?;
        let config = if path.ends_with(MANIFEST) {
            document.root().get(MANIFEST_KEY)?
        } else {
            document.root()
        };
        config.as_mapping()?;
        Some(Self::from_node(config))
    }

    fn from_node(config: YamlNode<'_>) -> Self {
        let plugins = config
            .get("plugins")
            .and_then(|plugins| plugins.as_sequence());
        Self {
            plugins: plugins.map(|plugins| {
                plugins
                    .filter_map(|plugin| match plugin.as_sequence() {
                        Some(mut tuple) => tuple.next()?.as_str(),
                        None => plugin.as_str(),
                    })
                    .map(str::to_string)
                    .collect()
            }),
            extends: config
                .get("extends")
                .and_then(|base| base.as_str())
                .map(str::to_string),
        }
    }

    fn credit(&self, result: &mut PluginResult, dir: &Path, project_root: &Path) {
        let base = self
            .extends
            .as_deref()
            .and_then(|base| credit_extended_config(result, base, dir, project_root))
            .unwrap_or_default();
        if self.plugins.is_none() && base.plugins.is_none() {
            result
                .referenced_dependencies
                .push(DEFAULT_PLUGIN.to_string());
        }
        for name in self.plugins.iter().flatten() {
            credit_plugin(result, name, &[dir], project_root);
        }
        // A plugin of the extended config can also be next to that config.
        let base_file = dir.join(self.extends.as_deref().unwrap_or_default());
        let base_dir = base_file.parent().unwrap_or(dir);
        for name in base.plugins.iter().flatten() {
            credit_plugin(result, name, &[dir, base_dir], project_root);
        }
    }
}

/// `auto` accepts Windows separators and drive letters in a local path.
fn local_path(name: &str) -> Option<String> {
    let drive = name.as_bytes().get(1) == Some(&b':');
    (name.starts_with(['.', '/']) || drive).then(|| name.replace('\\', "/"))
}

/// Credit the local module `name` of the first directory in `dirs` that has it,
/// when the module is inside the project.
fn credit_module(result: &mut PluginResult, name: &str, dirs: &[&Path], project_root: &Path) {
    let module = dirs
        .iter()
        .filter(|dir| lexical_normalize(&dir.join(name)).starts_with(project_root))
        .find_map(|dir| resolve_sibling_module(&dir.join(MANIFEST), name));
    if let Some((path, _)) = module {
        result.setup_files.push(lexical_normalize(&path));
    }
}

fn credit_plugin(result: &mut PluginResult, name: &str, dirs: &[&Path], project_root: &Path) {
    if let Some(path) = local_path(name) {
        credit_module(result, &path, dirs, project_root);
        return;
    }
    result.referenced_dependencies.extend(
        PLUGIN_PREFIXES
            .iter()
            .map(|prefix| crate::resolve::extract_package_name(&format!("{prefix}{name}"))),
    );
    if name.starts_with("auto-plugin-")
        || name.contains("/auto-plugin-")
        || name.starts_with("@auto-it")
    {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(name));
    }
}

/// `extends` names a URL, a local file, or a package. A package name can be
/// short, as in `auto-config-<name>`. Returns the config of a local JSON file.
fn credit_extended_config(
    result: &mut PluginResult,
    base: &str,
    dir: &Path,
    project_root: &Path,
) -> Option<AutoConfig> {
    let is_script = [".js", ".mjs"].iter().any(|suffix| base.ends_with(suffix));
    if base.starts_with("http") || is_script {
        return None;
    }
    if let Some(path) = local_path(base) {
        let file = lexical_normalize(&dir.join(&path));
        if file
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            return file
                .starts_with(project_root)
                .then(|| AutoConfig::read_file(&file, project_root))?;
        }
        credit_module(result, &path, &[dir], project_root);
        return None;
    }
    // `auto` also tries a name without `./` as a file, after the packages.
    if Path::new(base)
        .extension()
        .is_some_and(|extension| extension == "json")
        && let Some(config) = AutoConfig::read_file(&dir.join(base), project_root)
    {
        return Some(config);
    }
    for package in [
        crate::resolve::extract_package_name(base),
        format!("{base}/auto-config"),
        format!("auto-config-{base}"),
    ] {
        result.referenced_dependencies.push(package);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(files: &[(&str, &str)], config: &str) -> (tempfile::TempDir, PluginResult) {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, source) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, source).expect("write file");
        }
        let source = files
            .iter()
            .find_map(|(path, source)| (*path == config).then_some(*source))
            .expect("config source");
        let result = AutoPlugin.resolve_fixture(&dir.path().join(config), source, dir.path());
        (dir, result)
    }

    fn credits(result: &PluginResult, package: &str) -> bool {
        result
            .referenced_dependencies
            .iter()
            .any(|name| name == package)
    }

    #[test]
    fn plugin_names_credit_their_packages_in_each_config_format() {
        for (file, source) in [
            (
                ".autorc",
                r#"{ "plugins": [["npm", { "setRcToken": false }], "first-time-contributor"] }"#,
            ),
            (
                ".autorc.yml",
                "plugins:\n  - - npm\n    - setRcToken: false\n  - first-time-contributor\n",
            ),
            (
                "auto.config.ts",
                "export default () => ({ plugins: [['npm', {}], 'first-time-contributor'] })",
            ),
        ] {
            let (_dir, result) = resolve(&[(file, source)], file);
            for package in ["@auto-it/npm", "@auto-it/first-time-contributor"] {
                assert!(credits(&result, package), "{file} must credit {package}");
            }
            assert!(!credits(&result, "@auto-it/setRcToken"), "{file}");
        }
    }

    /// `auto` reads one config, in a fixed order with the manifest first.
    #[test]
    fn a_config_that_auto_does_not_read_gives_no_credit() {
        let first = r#"{ "plugins": ["first-time-contributor"] }"#;
        let stale = "module.exports = { plugins: ['released'] };";
        let (_dir, result) = resolve(
            &[(".autorc", first), ("auto.config.cjs", stale)],
            "auto.config.cjs",
        );
        assert!(!credits(&result, "@auto-it/released"));

        let manifest = format!("{{\n\t\"name\": \"app\",\n\t\"auto\": {first}\n}}\n");
        let (_dir, result) = resolve(
            &[("package.json", &manifest), ("auto.config.cjs", stale)],
            "auto.config.cjs",
        );
        assert!(credits(&result, "@auto-it/first-time-contributor"));
        assert!(!credits(&result, "@auto-it/released"));
    }

    #[test]
    fn an_extended_config_adds_its_plugins() {
        let (_dir, result) = resolve(
            &[
                (".autorc", r#"{ "extends": "release.json" }"#),
                (
                    "release.json",
                    r#"{ "plugins": ["released", ".\\tools\\notes.cjs", "../outside.cjs"] }"#,
                ),
                ("tools/notes.cjs", "module.exports = class {};"),
            ],
            ".autorc",
        );
        assert!(credits(&result, "@auto-it/released"));
        assert!(!credits(&result, DEFAULT_PLUGIN));
        assert_eq!(result.setup_files.len(), 1);
        assert!(result.setup_files[0].ends_with("tools/notes.cjs"));

        let (_dir, result) = resolve(&[(".autorc", r#"{ "extends": "@acme" }"#)], ".autorc");
        assert!(credits(&result, "@acme/auto-config"));
    }

    #[test]
    fn a_config_without_a_plugin_list_uses_the_npm_plugin() {
        for (file, source, uses_npm) in [
            (".autorc", "{}", true),
            (".autorc", r#"{ "plugins": [] }"#, false),
            (".autorc.json", r#"{ "plugins": [] }"#, false),
            (
                "auto.config.cjs",
                "module.exports = { plugins: [] };",
                false,
            ),
        ] {
            let (_dir, result) = resolve(&[(file, source)], file);
            assert_eq!(
                credits(&result, DEFAULT_PLUGIN),
                uses_npm,
                "{file}: {source}"
            );
        }

        let (dir, _) = resolve(&[("notes.txt", "")], "notes.txt");
        for (script, uses_npm) in [
            ("yarn build && auto shipit", true),
            ("auto-changelog", false),
        ] {
            let manifest = format!(r#"{{ "scripts": {{ "release": "{script}" }} }}"#);
            let manifest = PackageJson::parse(&manifest).expect("manifest");
            let result = AutoPlugin.resolve_package_json(&manifest, dir.path());
            assert_eq!(credits(&result, DEFAULT_PLUGIN), uses_npm, "{script}");
        }
    }
}
