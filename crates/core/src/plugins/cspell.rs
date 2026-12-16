//! `CSpell` plugin.
//!
//! Detects `CSpell` projects and marks config files as always used.

use super::Plugin;

const ENABLERS: &[&str] = &["cspell"];

const ALWAYS_USED: &[&str] = &[
    "cspell.{json,jsonc,yaml,yml}",
    ".cspell.{json,jsonc,yaml,yml}",
    "cspell.config.{json,jsonc,yaml,yml,js,cjs,mjs,ts,cts,mts}",
    ".cspell.config.{json,jsonc,yaml,yml,js,cjs,mjs,ts,cts,mts}",
];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[
    ("cspell.config.{js,cjs,mjs,ts,cts,mts}", &["default"]),
    (".cspell.config.{js,cjs,mjs,ts,cts,mts}", &["default"]),
];

const TOOLING_DEPENDENCIES: &[&str] = &["cspell"];

define_plugin! {
    struct CspellPlugin => "cspell",
    enablers: ENABLERS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn always_used_matches(path: &str) -> bool {
        ALWAYS_USED.iter().any(|pattern| {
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
        ] {
            assert!(always_used_matches(path), "{path} should be always used");
        }
    }
}
