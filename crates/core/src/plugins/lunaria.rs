//! Lunaria plugin.
//!
//! `lunaria build` loads `lunaria.config.*` from the working directory, or the
//! file that `--config` names. No module needs to import the config. The
//! command copies the text of each `dashboard.customCss` file into the
//! translation dashboard.

use std::path::Path;

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["@lunariajs/core"];

const CONFIG_PATTERNS: &[&str] = &["lunaria.config.{mjs,js,ts,mts,cjs,cts}"];

const SCRIPT_CONFIG_BINARIES: &[&str] = &["lunaria"];

/// Built-in plugin for the Lunaria translation dashboard.
pub struct LunariaPlugin;

impl Plugin for LunariaPlugin {
    fn name(&self) -> &'static str {
        "lunaria"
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
        ENABLERS
    }

    fn script_config_binaries(&self) -> &'static [&'static str] {
        SCRIPT_CONFIG_BINARIES
    }

    fn config_base(&self) -> super::registry::ConfigBase {
        super::registry::ConfigBase::WorkingDirectory
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        // Lunaria searches only its working directory, so it does not load a
        // config below the package directory.
        if ast.path.parent() == Some(root) {
            read_config(ast, root)
        } else {
            PluginResult::default()
        }
    }

    /// A script runs in the package directory `root`, also when `--config`
    /// names a file in another directory.
    fn resolve_script_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
        _project_root: &Path,
    ) -> PluginResult {
        read_config(ast, root)
    }
}

/// Read a config that Lunaria loads with the working directory `cwd`. Lunaria
/// resolves the custom CSS from that directory. It accepts only a relative path
/// to a `.css` file.
fn read_config(ast: &config_parser::ParsedConfigAst<'_, '_>, cwd: &Path) -> PluginResult {
    let mut result = PluginResult::default();
    crate::plugins::add_import_referenced_dependencies(&mut result, ast);
    result.setup_files.extend(
        ast.string_array(&["dashboard", "customCss"])
            .iter()
            .filter(|file| {
                config_parser::is_relative_specifier(file)
                    && Path::new(file)
                        .extension()
                        .is_some_and(|extension| extension == "css")
            })
            .map(|file| config_parser::lexical_normalize(&cwd.join(file))),
    );
    result
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn custom_css_starts_at_the_working_directory() {
        let source = "export default { dashboard: { customCss: ['./a.css', 'b.css'] } };";
        let root = Path::new("/project");
        let found = LunariaPlugin.resolve_fixture(&root.join("lunaria.config.ts"), source, root);
        assert_eq!(found.setup_files, [PathBuf::from("/project/a.css")]);

        let config = root.join("i18n/lunaria.config.ts");
        let not_loaded = LunariaPlugin.resolve_fixture(&config, source, root);
        assert!(not_loaded.setup_files.is_empty());
        let named = config_parser::ParsedConfigAst::with(source, &config, |ast| {
            LunariaPlugin.resolve_script_config(ast, root, root)
        });
        assert_eq!(named.setup_files, [PathBuf::from("/project/a.css")]);
    }
}
