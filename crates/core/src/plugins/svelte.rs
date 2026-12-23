//! Svelte plugin.
//!
//! Marks `svelte.config.*` as used in each project with Svelte. The Vite plugin
//! of Svelte, `svelte-check` and the editor tools load this file by name, also
//! in a project without `SvelteKit`.

use super::Plugin;

const ENABLERS: &[&str] = &[
    "svelte",
    "svelte-check",
    "@sveltejs/vite-plugin-svelte",
    "@astrojs/svelte",
];

const ALWAYS_USED: &[&str] = &["svelte.config.{js,cjs,mjs,ts,mts}"];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] =
    &[("svelte.config.{js,cjs,mjs,ts,mts}", &["default"])];

define_plugin! {
    struct SveltePlugin => "svelte",
    enablers: ENABLERS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: ALWAYS_USED,
}
