//! Liveblocks plugin.
//!
//! `liveblocks.config.ts` declares the types of a Liveblocks project with
//! `declare global { interface Liveblocks {} }`. TypeScript reads the file
//! through the tsconfig, so no source file imports it.

use super::Plugin;

const ENABLERS: &[&str] = &["@liveblocks/"];

/// In a monorepo, a shared package often declares the Liveblocks packages and
/// each app holds a config file, so the pattern matches in each directory. A
/// JavaScript file has no global types, so it counts only when a file imports it.
const CONFIG_FILES: &[&str] = &["**/liveblocks.config.{ts,tsx,mts,cts}"];

pub struct LiveblocksPlugin;

impl Plugin for LiveblocksPlugin {
    fn name(&self) -> &'static str {
        "liveblocks"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn project_root_always_used(&self) -> &'static [&'static str] {
        CONFIG_FILES
    }

    /// Liveblocks loads no export of the config file. A config file can export
    /// the hooks of `createRoomContext()` for other files, so an unused hook
    /// stays reportable.
    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        CONFIG_FILES
            .iter()
            .map(|pattern| (*pattern, &[][..]))
            .collect()
    }
}
