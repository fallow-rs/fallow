use serde::{Deserialize, Serialize};

/// Baseline file paths for each analysis, used by every command that accepts a
/// baseline.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = super::v4_names::baselines_schema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BaselinesConfig {
    /// Path to the dead-code baseline file created by
    /// `fallow dead-code --save-baseline <path>`, resolved relative to the
    /// project root. Used by `fallow dead-code`, `fallow architecture`, bare
    /// `fallow`, `fallow audit`, and `fallow baselines prune` if no baseline
    /// flag is passed.
    ///
    /// Pass `--baseline` (or `--dead-code-baseline` on `fallow audit`) to
    /// override it, or `--no-baseline` to disable it for that run. A missing
    /// file fails the run unless you are saving this baseline. Older fallow
    /// versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<String>,

    /// Path to the health baseline file created by
    /// `fallow health --save-baseline <path>`, resolved relative to the
    /// project root. Used by `fallow health`, bare `fallow`, `fallow audit`,
    /// and `fallow baselines prune` if no baseline flag is passed.
    ///
    /// Pass `--baseline` on `fallow health` (or `--health-baseline` on bare
    /// `fallow` and `fallow audit`) to override it, or `--no-baseline` to
    /// disable it for that run. A missing file fails the run unless you are
    /// saving this baseline. Older fallow versions reject this key as unknown,
    /// so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,

    /// Path to the duplication baseline file created by
    /// `fallow dupes --save-baseline <path>`, resolved relative to the project
    /// root. Used by `fallow dupes`, bare `fallow`, `fallow audit`, and
    /// `fallow baselines prune` if no baseline flag is passed.
    ///
    /// Pass `--baseline` on `fallow dupes` (or `--dupes-baseline` on bare
    /// `fallow` and `fallow audit`) to override it, or `--no-baseline` to
    /// disable it for that run. A missing file fails the run unless you are
    /// saving this baseline. Older fallow versions reject this key as unknown,
    /// so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dupes: Option<String>,
}

impl BaselinesConfig {
    /// True when no key is set, so serialization can omit the section.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.dead_code.is_none() && self.health.is_none() && self.dupes.is_none()
    }
}
