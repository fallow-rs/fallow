//! `CSpell` plugin.
//!
//! Detects `CSpell` projects and marks config files as always used. Credits
//! the shared settings in `import` and the modules in `reporters`.

use super::config_modules::{config_dir, credit_module, named_modules};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["cspell"];

const CONFIG_PATTERNS: &[&str] = &[
    "cspell.{json,jsonc,yaml,yml}",
    ".cspell.{json,jsonc,yaml,yml}",
    "cspell.config.{json,jsonc,yaml,yml}",
    ".cspell.config.{json,jsonc,yaml,yml}",
    "cspell.config.{js,cjs,mjs,ts,mts,cts}",
    ".cspell.config.{js,cjs,mjs,ts,mts,cts}",
    "{cSpell,.cSpell}.json",
    ".vscode/{cspell,cSpell,.cspell}.json",
    ".config/cspell.{json,jsonc,yaml,yml}",
    ".config/.cspell.{json,jsonc}",
    ".config/{cSpell,.cSpell}.json",
    ".config/cspell.config.{json,jsonc,yaml,yml}",
    ".config/.cspell.config.{json,jsonc,yaml,yml}",
    ".config/cspell.config.{js,cjs,mjs,ts,mts,cts}",
    ".config/.cspell.config.{js,cjs,mjs,ts,mts,cts}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["cspell"];

/// The name of the reporter that is part of `CSpell`.
const DEFAULT_REPORTER: &str = "default";

define_plugin! {
    struct CspellPlugin => "cspell",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        for name in named_modules(ast, &["import", "reporters"]) {
            if name != DEFAULT_REPORTER {
                credit_module(&mut result, config_dir(ast, root), &name);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn always_used_matches(path: &str) -> bool {
        CONFIG_PATTERNS.iter().any(|pattern| {
            globset::Glob::new(pattern)
                .expect("valid glob")
                .compile_matcher()
                .is_match(path)
        })
    }

    #[test]
    fn every_cspell_config_location_is_always_used() {
        for path in [
            "cspell.yaml",
            "cspell.yml",
            ".cspell.json",
            "cspell.config.ts",
            "cspell.config.mts",
            "cspell.config.cts",
            "cspell.config.json",
            ".cspell.config.js",
            ".cspell.config.ts",
            ".cspell.config.yaml",
            ".config/cSpell.json",
            ".vscode/cspell.json",
        ] {
            assert!(always_used_matches(path), "{path} should be always used");
        }
    }
}
