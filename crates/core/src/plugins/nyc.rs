//! nyc plugin.
//!
//! Detects nyc (Istanbul coverage) projects and marks config files as always used.

use super::Plugin;

const ENABLERS: &[&str] = &["nyc"];

const ALWAYS_USED: &[&str] = &[
    ".nycrc",
    ".nycrc.{json,yml,yaml}",
    "nyc.config.{js,cjs,mjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["nyc"];

define_plugin! {
    struct NycPlugin => "nyc",
    enablers: ENABLERS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nyc_config_script_files_are_always_used() {
        assert!(ALWAYS_USED.contains(&"nyc.config.{js,cjs,mjs}"));
    }
}
