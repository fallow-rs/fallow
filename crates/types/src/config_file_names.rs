//! The config file names that discovery reads, and the near-miss names that
//! a run reports because discovery does not read them.

use std::path::Path;

/// Static JSON and TOML config file names, in discovery priority order.
pub const STATIC_CONFIG_FILE_NAMES: &[&str] = &[
    ".fallowrc.json",
    ".fallowrc.jsonc",
    "fallow.toml",
    ".fallow.toml",
];

/// Executable JavaScript and TypeScript code config file names, in discovery
/// priority order (after [`STATIC_CONFIG_FILE_NAMES`]).
pub const CODE_CONFIG_FILE_NAMES: &[&str] = &[
    "fallow.config.ts",
    "fallow.config.mts",
    "fallow.config.js",
    "fallow.config.mjs",
];

/// Config file names the loader accepts, in discovery priority order.
///
/// Public because surfaces outside config loading have to react to the same
/// set: the language server registers a file watcher per name, so a name added
/// here reaches the editor without a second list to keep in step.
pub const CONFIG_FILE_NAMES: &[&str] = &[
    ".fallowrc.json",
    ".fallowrc.jsonc",
    "fallow.toml",
    ".fallow.toml",
    "fallow.config.ts",
    "fallow.config.mts",
    "fallow.config.js",
    "fallow.config.mjs",
];

/// File names that look like a fallow config but that the loader does not
/// read. Discovery skips them, so a run reports a notice when the project
/// root has one of them and no name of [`CONFIG_FILE_NAMES`]. The language
/// server watches them too, so the notice stays current in the editor.
///
/// An explicit config path can still name `fallow.json`, `fallow.jsonc`,
/// `fallow.config.json`, `fallow.config.jsonc`, `.fallow.json` or
/// `.fallow.jsonc`: the loader picks the format from the extension.
pub const UNRECOGNIZED_CONFIG_FILE_NAMES: &[&str] = &[
    "fallow.json",
    "fallow.jsonc",
    "fallow.yaml",
    "fallow.yml",
    "fallow.config.json",
    "fallow.config.jsonc",
    "fallow.config.toml",
    ".fallowrc",
    ".fallowrc.yaml",
    ".fallowrc.yml",
    ".fallowrc.toml",
    ".fallow.json",
    ".fallow.jsonc",
];

/// Whether `name` is an executable code config file name.
#[must_use]
pub fn is_code_config_file_name(name: &str) -> bool {
    CODE_CONFIG_FILE_NAMES.contains(&name)
}

/// Whether `path` has a JavaScript or TypeScript code config extension
/// (`.ts`, `.mts`, `.js`, or `.mjs`).
#[must_use]
pub fn is_code_config_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("ts" | "mts" | "js" | "mjs")
    )
}

/// Whether `name` is a config file name of either list. A surface that
/// reacts to a config change, such as the language server, uses this one
/// check, so a created near-miss file also refreshes its notice.
#[must_use]
pub fn config_file_name(name: &str) -> bool {
    CONFIG_FILE_NAMES.contains(&name) || UNRECOGNIZED_CONFIG_FILE_NAMES.contains(&name)
}
