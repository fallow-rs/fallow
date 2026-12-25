//! Svelte plugin.
//!
//! `@sveltejs/vite-plugin-svelte` and `svelte-check` load `svelte.config.*` by
//! name, so no source file imports it. The `SvelteKit` plugin reads the `kit`
//! options of the same file.

use std::path::Path;

use super::config_parser::ParsedConfigAst;
use super::{Plugin, PluginResult};

/// Each tool that loads the config has `svelte` as a peer dependency.
const ENABLERS: &[&str] = &["svelte"];

/// `@sveltejs/vite-plugin-svelte` reads `.cjs` up to version 5 and the
/// TypeScript names from version 6.
const CONFIG_PATTERNS: &[&str] = &["svelte.config.{js,mjs,cjs,ts,mts}"];

pub struct SveltePlugin;

impl Plugin for SveltePlugin {
    fn name(&self) -> &'static str {
        "svelte"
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

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, _root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        result
    }
}
