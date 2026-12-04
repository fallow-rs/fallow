//! Opt-in type-aware analysis settings: the `typeAware` config section.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Completeness policy for opt-in type-aware analysis.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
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

/// Shared opt-in configuration for type-aware analysis.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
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
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if callbacks receive field values by reference"
)]
fn is_default_type_aware_require(value: &TypeAwareRequire) -> bool {
    matches!(value, TypeAwareRequire::BestEffort)
}

impl TypeAwareConfig {
    /// True when the section equals its default (disabled, no projects, best-effort), so serialization can omit it.
    #[must_use]
    pub fn is_default(&self) -> bool {
        !self.enabled && self.projects.is_empty() && self.require == TypeAwareRequire::BestEffort
    }
}
