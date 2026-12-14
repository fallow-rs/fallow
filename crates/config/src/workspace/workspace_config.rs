//! The `workspaces` config section.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Monorepo workspace settings.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceConfig {
    /// Extra workspace package globs in addition to those declared in the root
    /// `package.json` or workspace manifest. Also accepts the alias `packages`.
    #[serde(default, alias = "packages")]
    pub patterns: Vec<String>,
    /// Map of workspace roots to Git refs for per-workspace changed-file
    /// scoping. Keys are workspace paths relative to the project root, as
    /// printed by `fallow list --workspaces`.
    ///
    /// Applies to `check`, `dead-code`, `dupes`, and editor diagnostics;
    /// `health`, `security`, and `audit` ignore it. A global `--changed-since`
    /// flag takes precedence, and unlisted workspaces and root files stay in
    /// full scope.
    ///
    /// If a key matches no workspace or Git cannot resolve a ref, fallow logs
    /// a warning and analyzes every package in full scope.
    #[serde(
        default,
        rename = "changedSince",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub changed_since: BTreeMap<String, String>,
    /// Per-workspace overrides keyed by workspace root (as printed by
    /// `fallow list --workspaces`) or a path glob such as `packages/*`. A
    /// single `*` matches within one path segment.
    ///
    /// Each entry can set `ignoreDependencies`, `includeEntryExports` and
    /// `ignorePluginEntries`. A workspace inherits the global
    /// `ignoreDependencies` plus the lists from every matching key. For `includeEntryExports`, an exact workspace root
    /// takes precedence over a glob, a glob with more literal segments takes
    /// precedence over a shorter glob, and unmatched workspaces use the global
    /// value. The root package always uses the global settings.
    ///
    /// Fallow logs a warning for any key that matches no workspace. Pair with
    /// `minimumVersion` if older fallow versions may read this config file:
    /// a version without `workspaces.settings` ignores it, and a version
    /// without one of its fields refuses the config.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, WorkspaceSettings>,
    /// Keys under `workspaces` that fallow does not know. Config load warns
    /// about each one, so that a misspelled key does not do nothing in silence.
    #[serde(flatten, default, skip_serializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub unknown_keys: BTreeMap<String, serde_json::Value>,
}

/// Settings for one entry in `workspaces.settings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceSettings {
    /// Package names or globs ignored by `unused-dependencies` and
    /// `unlisted-dependencies` in the matched workspaces, in addition to the
    /// global `ignoreDependencies`. Uses the same syntax as the global
    /// `ignoreDependencies`.
    ///
    /// An unused dependency is matched against the workspace of its
    /// `package.json`; an unlisted dependency is matched against the deepest
    /// workspace containing the importing file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_dependencies: Vec<String>,
    /// Override the global `includeEntryExports` setting for files in the
    /// matched workspaces. Each file belongs to its deepest enclosing
    /// workspace.
    ///
    /// The `--include-entry-exports` CLI flag enables the check in every
    /// workspace and takes precedence over this setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_entry_exports: Option<bool>,
    /// Built-in plugin entry and fixture patterns that do not make files
    /// entry points in the matched workspaces. A file that only such a
    /// pattern kept used can then be reported as unused, for example a
    /// leftover helper in `__tests__/` or `fixtures/`.
    ///
    /// Name a pattern by its full text or by its folder part:
    /// `**/__tests__/**` names the Vitest pattern
    /// `**/__tests__/**/*.{js,jsx,ts,tsx,mjs,cjs,mts,cts}`, and
    /// `**/fixtures/**` names the fixture pattern of Vitest, Jest and
    /// Playwright. `*` names every built-in entry and fixture pattern. Other
    /// patterns still apply, so a test file in `__tests__/` that the test
    /// file pattern matches stays an entry point. A pattern from a plugin
    /// config file, such as a Vitest `test.include`, also stays.
    ///
    /// Plugin config files, plugin setup files, `entry`, `supportEntry` and
    /// `package.json` entry points stay entry points. A file that an import
    /// reaches stays used. A workspace collects the items of every matching
    /// key. An item does not accept a leading `!`. Fallow logs a warning for
    /// an item that removes no plugin entry point.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_plugin_entries: Vec<String>,
}
