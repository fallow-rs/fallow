//! Opt-in type-aware analysis settings: the `typeAware` config section.

use serde::{Deserialize, Serialize};

/// Completeness policy for opt-in type-aware analysis.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TypeAwareRequire {
    /// Keep conservative findings and report type-aware analysis gaps without failing the gate (default).
    #[default]
    BestEffort,
    /// Fail the gate if any requested type-aware query is incomplete.
    Complete,
}

impl TypeAwareRequire {
    /// The policy of a `FALLOW_TYPE_AWARE_REQUIRE` value: `best-effort` or `complete`, without case and outer spaces. `None` for another value.
    #[must_use]
    pub fn from_env_value(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "best-effort" => Some(Self::BestEffort),
            "complete" => Some(Self::Complete),
            _ => None,
        }
    }
}

impl From<TypeAwareRequire> for fallow_types::semantic::SemanticCompletenessRequirement {
    fn from(value: TypeAwareRequire) -> Self {
        match value {
            TypeAwareRequire::BestEffort => Self::BestEffort,
            TypeAwareRequire::Complete => Self::Complete,
        }
    }
}

/// The effect of an unresolved import on the queries that it can affect.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TypeAwareUnresolvedTypes {
    /// Record the gap in `input_gaps` and keep the query status (default).
    #[default]
    Warn,
    /// Give each affected query the status `partial` with the reason `unresolved-types`. With `require: "complete"`, the gate fails.
    Incomplete,
}

/// Shared opt-in configuration for type-aware analysis.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TypeAwareConfig {
    /// Enable opt-in type-aware analysis (default: `false`).
    #[serde(default)]
    pub enabled: bool,
    /// TypeScript config file (`tsconfig`) paths, resolved relative to the project root.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// Whether incomplete type-aware analysis only warns (`best-effort`, default) or fails the gate (`complete`).
    #[serde(default, skip_serializing_if = "is_default_type_aware_require")]
    pub require: TypeAwareRequire,
    /// Whether the merged file sets `typeAware.require`, even to its default.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[doc(hidden)]
    pub require_explicit: bool,

    /// Whether an unresolved import only warns (`warn`, default) or makes each query that it can affect incomplete (`incomplete`).
    ///
    /// An import does not resolve when a dependency is not installed, or when a workspace package has no build output. The type checker can then miss a use or a type. Set `incomplete` together with `require: "complete"` to fail the gate on such a gap.
    #[serde(
        default,
        skip_serializing_if = "is_default_type_aware_unresolved_types"
    )]
    pub unresolved_types: TypeAwareUnresolvedTypes,

    /// Project-root-relative source files or globs that select the public API entry points of the type-coupling scope (default: `[]`).
    ///
    /// Use this (for example, `["src/api/index.ts"]`) for an application with no `exports`, `main`, `module` or `types` field. When the list is set, the coupling query uses only these files and does not read `package.json`. A pattern that selects no file is reported as an unresolved entry point. The runtime `entry` setting does not select an API entry point. A single `*` matches within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api_entry_points: Vec<String>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if callbacks receive field values by reference"
)]
fn is_default_type_aware_require(value: &TypeAwareRequire) -> bool {
    matches!(value, TypeAwareRequire::BestEffort)
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if callbacks receive field values by reference"
)]
fn is_default_type_aware_unresolved_types(value: &TypeAwareUnresolvedTypes) -> bool {
    matches!(value, TypeAwareUnresolvedTypes::Warn)
}

impl TypeAwareConfig {
    /// True when the section equals its default (disabled, no projects, best-effort, unresolved types only warn, no API entry points), so serialization can omit it.
    #[must_use]
    pub fn is_default(&self) -> bool {
        !self.enabled
            && self.projects.is_empty()
            && self.require == TypeAwareRequire::BestEffort
            && self.unresolved_types == TypeAwareUnresolvedTypes::Warn
            && self.api_entry_points.is_empty()
    }
}
