//! The typed runners do not read the `baselines` config section yet.

use super::ProgrammaticResult;
use crate::ProgrammaticError;

/// Error code of the typed runners when the `baselines` config section names
/// a baseline for an analysis of the run. `fallow` CLI commands apply that
/// baseline, so a typed run would report findings that the CLI hides. Callers
/// that can run the CLI instead, such as the MCP tools, fall back on it.
pub const CONFIG_BASELINE_UNSUPPORTED: &str = "FALLOW_CONFIG_BASELINE_UNSUPPORTED";

/// The analyses of a typed run that would read a `baselines` key.
#[derive(Clone, Copy)]
pub(super) struct BaselineReaders {
    pub dead_code: bool,
    pub health: bool,
    pub dupes: bool,
}

/// Fail with [`CONFIG_BASELINE_UNSUPPORTED`] when `baselines` names a
/// baseline for an analysis in `readers`.
///
/// # Errors
///
/// Returns [`CONFIG_BASELINE_UNSUPPORTED`] with the key as the context.
pub(super) fn reject_config_baselines(
    baselines: &fallow_config::BaselinesConfig,
    readers: BaselineReaders,
) -> ProgrammaticResult<()> {
    let keys = [
        (
            "baselines.deadCode",
            baselines.dead_code.is_some(),
            readers.dead_code,
        ),
        (
            "baselines.health",
            baselines.health.is_some(),
            readers.health,
        ),
        ("baselines.dupes", baselines.dupes.is_some(), readers.dupes),
    ];
    let Some((key, _, _)) = keys.iter().find(|(_, set, reads)| *set && *reads) else {
        return Ok(());
    };
    Err(ProgrammaticError::new(
        format!(
            "the programmatic API does not yet apply the `{key}` config key; run the `fallow` CLI, which applies it"
        ),
        2,
    )
    .with_code(CONFIG_BASELINE_UNSUPPORTED)
    .with_context(*key))
}
