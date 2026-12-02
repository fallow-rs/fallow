use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The `baselines` config section: the baseline file of each analysis, read
/// by every command that accepts that baseline.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BaselinesConfig {
    /// Path to the dead-code baseline file (made by `fallow dead-code --save-baseline <path>`). `fallow dead-code`, `fallow architecture`, the bare `fallow` run, `fallow audit` and `fallow baselines prune` read it when no baseline flag is given. A flag (`--baseline`, or `--dead-code-baseline` on `fallow audit`) overrides it, and `--no-baseline` turns it off for one run. The path resolves against the project root. A file that does not exist is an error, except on a run that saves this baseline. Older fallow versions reject this key as unknown, so pair it with `minimumVersion` set to the release that added it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<String>,

    /// Path to the health baseline file (made by `fallow health --save-baseline <path>`). `fallow health`, the bare `fallow` run, `fallow audit` and `fallow baselines prune` read it when no baseline flag is given. A flag (`--baseline` on `fallow health`, `--health-baseline` on the bare run and on `fallow audit`) overrides it, and `--no-baseline` turns it off for one run. The path resolves against the project root. A file that does not exist is an error, except on a run that saves this baseline. Older fallow versions reject this key as unknown, so pair it with `minimumVersion` set to the release that added it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,

    /// Path to the duplication baseline file (made by `fallow dupes --save-baseline <path>`). `fallow dupes`, the bare `fallow` run, `fallow audit` and `fallow baselines prune` read it when no baseline flag is given. A flag (`--baseline` on `fallow dupes`, `--dupes-baseline` on the bare run and on `fallow audit`) overrides it, and `--no-baseline` turns it off for one run. The path resolves against the project root. A file that does not exist is an error, except on a run that saves this baseline. Older fallow versions reject this key as unknown, so pair it with `minimumVersion` set to the release that added it.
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
