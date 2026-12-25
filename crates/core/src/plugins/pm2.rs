//! PM2 plugin.
//!
//! Detects PM2 projects and marks config files as always used. The script
//! analysis reads the command of each app, as it reads a `package.json` script.

use super::Plugin;

const ENABLERS: &[&str] = &["pm2"];

const ALWAYS_USED: &[&str] = &["ecosystem.config.{js,cjs,mjs}", "pm2.config.{js,cjs,mjs}"];

const TOOLING_DEPENDENCIES: &[&str] = &["pm2"];

/// A project can declare `pm2` in one workspace package and start PM2 from
/// the project root, for example with `pm2-runtime start ecosystem.config.cjs`
/// in a container entry script (issue #6323).
pub struct Pm2Plugin;

impl Plugin for Pm2Plugin {
    fn name(&self) -> &'static str {
        "pm2"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn project_root_always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }
}
