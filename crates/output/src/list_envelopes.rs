//! List command output envelopes.

use crate::root_envelopes::serialize_named_json_output;
use serde::Serialize;

/// Sections selected by `fallow project info --format json`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ProjectInfoOutput"))]
pub struct ListOutput<Boundaries, Diagnostic> {
    /// Active plugins; present for `--plugins`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<ListPluginOutput>"))]
    pub plugins: Option<Vec<ListPluginOutput>>,
    /// Number of analyzable files; present for `--files`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "usize"))]
    pub file_count: Option<usize>,
    /// Analyzable file paths relative to the root; present for `--files`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<String>"))]
    pub files: Option<Vec<String>>,
    /// Number of entry points; present for `--entry-points`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "usize"))]
    pub entry_point_count: Option<usize>,
    /// Detected entry points; present for `--entry-points`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<ListEntryPointOutput>"))]
    pub entry_points: Option<Vec<ListEntryPointOutput>>,
    /// Boundary listing when the selection includes boundaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Boundaries"))]
    pub boundaries: Option<Boundaries>,
    /// Startup import weight per runtime entry point; present for
    /// `--entry-weight`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "crate::EntryWeightListing"))]
    pub entry_weight: Option<crate::EntryWeightListing>,
    /// Advisory test selection for a diff; present for `--affected-tests`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "crate::AffectedTestsListing"))]
    pub affected_tests: Option<crate::AffectedTestsListing>,
    /// The runtime imports that a GitHub Actions path filter misses; present
    /// for `--workflow-paths`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "crate::WorkflowPathsListing"))]
    pub workflow_paths: Option<crate::WorkflowPathsListing>,
    /// Number of workspace packages in the default report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "usize"))]
    pub workspace_count: Option<usize>,
    /// Workspace packages in the default report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<WorkspaceInfo>"))]
    pub workspaces: Option<Vec<WorkspaceInfo>>,
    /// Workspace discovery diagnostics in the default report. Also
    /// carries the plugin stage's `plugin-config-unreadable` and
    /// `plugin-effect-not-modeled` entries when that stage ran (for
    /// `--plugins` or `--entry-points`) and recorded one, so it is present on
    /// such a listing even without the workspace section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Vec<Diagnostic>"))]
    pub workspace_diagnostics: Option<Vec<Diagnostic>>,
}

/// One active plugin in `fallow project info --plugins --format json`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListPluginOutput {
    /// Plugin name, e.g. `nextjs`.
    pub name: String,
}

/// One entry point in `fallow project info --entry-points --format json`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListEntryPointOutput {
    /// File path relative to the analysed root.
    pub path: String,
    /// What declared the entry point, e.g. a plugin or config pattern.
    pub source: String,
    /// The package.json script key that runs the file, e.g. `build`, when
    /// `source` is `package.json script`. Absent for every other source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub script: Option<String>,
}

/// Envelope emitted by `fallow project boundaries --format json`. Surfaces
/// the architecture boundary zones, rules, and the user's pre-expansion
/// `autoDiscover` logical groups so consumers can render grouping intent that
/// expansion would otherwise flatten out of `zones[]`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow project boundaries --format json")
)]
pub struct ListBoundariesOutput<Status, Rule> {
    /// Boundary zones, rules, and pre-expansion logical groups.
    pub boundaries: BoundariesListing<Status, Rule>,
}

/// `fallow project workspaces --format json` envelope.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow project workspaces --format json")
)]
pub struct WorkspacesOutput<Diagnostic> {
    /// Number of workspace package entries in `workspaces`.
    pub workspace_count: usize,
    /// Workspace packages discovered from package manager and tsconfig workspace
    /// declarations. Paths are project-root-relative and use forward slashes.
    pub workspaces: Vec<WorkspaceInfo>,
    /// Workspace discovery diagnostics produced while reading workspace
    /// declarations. Paths are project-root-relative and use forward slashes,
    /// like `workspaces[].path` and like the `workspace_diagnostics[]` array on
    /// the analysis envelopes. Present for compatibility with the current wire
    /// contract, even when empty.
    pub workspace_diagnostics: Vec<Diagnostic>,
}

/// One workspace package emitted by `fallow project workspaces --format json`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkspaceInfo {
    /// Package name from the workspace package.json. This is the value accepted
    /// by `--workspace <name>`.
    pub name: String,
    /// Project-root-relative path to the workspace directory, normalized to
    /// forward slashes for cross-platform JSON consumers.
    pub path: String,
    /// Whether another workspace of the project lists this package as a
    /// dependency.
    pub is_internal_dependency: bool,
}

/// `boundaries` block carried by [`ListBoundariesOutput`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BoundariesListing<Status, Rule> {
    /// Whether the project configures architecture boundaries at all.
    pub configured: bool,
    /// Number of entries in `zones`.
    pub zone_count: usize,
    /// Boundary zones after preset and `autoDiscover` expansion.
    pub zones: Vec<BoundariesListZone>,
    /// Number of entries in `rules`.
    pub rule_count: usize,
    /// Import rules operating on expanded zone names.
    pub rules: Vec<BoundariesListRule>,
    /// Number of entries in `logical_groups`.
    pub logical_group_count: usize,
    /// Pre-expansion `autoDiscover` logical groups.
    pub logical_groups: Vec<BoundariesListLogicalGroup<Status, Rule>>,
}

/// A boundary zone after preset and `autoDiscover` expansion. Each entry
/// classifies files into a single zone via glob patterns.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BoundariesListZone {
    /// Zone name referenced by rules.
    pub name: String,
    /// Glob patterns that classify files into the zone.
    pub patterns: Vec<String>,
    /// Project-relative folder that `patterns` are relative to (`root` in the
    /// boundary config), without a trailing slash. Omitted when the zone has
    /// no root and the patterns are relative to the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Number of analyzable files the zone matched.
    pub file_count: usize,
    /// Globs of the public entry files of the zone (`publicFiles` in the
    /// boundary config), after the `autoDiscover` expansion. Omitted when
    /// empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub public_files: Vec<String>,
}

/// A boundary import rule, expanded to operate on concrete child zone
/// names after `autoDiscover` flattening. The user's pre-expansion rule
/// (keyed on the logical parent name, if any) is preserved on the
/// corresponding [`BoundariesListLogicalGroup::authored_rule`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BoundariesListRule {
    /// Zone the rule constrains imports from.
    pub from: String,
    /// Zone names the `from` zone may import.
    pub allow: Vec<String>,
}

/// A pre-expansion `autoDiscover` logical group surfaced for observability.
/// Captured during expansion so consumers can see the user-authored parent
/// name and grouping intent after expansion would otherwise flatten it out of
/// [`BoundariesListing::zones`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BoundariesListLogicalGroup<Status, Rule> {
    /// User-authored parent zone name.
    pub name: String,
    /// Child zone names produced by discovery.
    pub children: Vec<String>,
    /// Authored `autoDiscover` paths.
    pub auto_discover: Vec<String>,
    /// Discovery outcome (ok / empty / invalid path).
    pub status: Status,
    /// Index of the authored entry in the pre-expansion `zones[]` config.
    pub source_zone_index: usize,
    /// Files matched across the group's zones.
    pub file_count: usize,
    /// User's pre-expansion rule keyed on the parent name, when authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored_rule: Option<Rule>,
    /// Zone that keeps the parent's own patterns when the parent kept any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_zone: Option<String>,
    /// `zones[]` indices of duplicate parents merged into this group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_from: Option<Vec<usize>>,
    /// Authored parent `root`, when one was declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_zone_root: Option<String>,
    /// Per-child indices into the pre-expansion `zones[]` config.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_source_indices: Vec<usize>,
}

/// Serialize `fallow project boundaries --format json`.
///
/// # Errors
///
/// Returns a serde error when the list output cannot be converted to JSON.
pub fn serialize_list_boundaries_json_output<T: Serialize>(
    output: T,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "list-boundaries")
}

/// Serialize `fallow project workspaces --format json`.
///
/// # Errors
///
/// Returns a serde error when the list output cannot be converted to JSON.
pub fn serialize_list_workspaces_json_output<T: Serialize>(
    output: T,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "list-workspaces")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_boundaries_json_output_uses_output_owned_root_contract() {
        let value = serialize_list_boundaries_json_output(json!({"boundaries": {}}))
            .expect("list boundaries output should serialize");

        assert_eq!(value["kind"], "list-boundaries");
    }

    #[test]
    fn list_workspaces_json_output_uses_output_owned_root_contract() {
        let value =
            serialize_list_workspaces_json_output(json!({"workspace_count": 0, "workspaces": []}))
                .expect("list workspaces output should serialize");

        assert_eq!(value["kind"], "list-workspaces");
    }
}
