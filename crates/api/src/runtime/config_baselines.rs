//! The baseline files that a typed run applies.
//!
//! The typed runners pick each file with the rules of the CLI (see
//! `fallow_engine::baseline::effective_baseline`): an explicit baseline, then
//! `AnalysisOptions::no_baseline`, then the `baselines` section, and for audit
//! the `audit.*Baseline` keys after that. The entry point of a run records the
//! files on its [`ProgrammaticAnalysisContext`], and each analysis reads its
//! file from there. A base pass of audit has its own context, so it loads no
//! baseline, as `fallow audit` does.

use std::path::Path;

use fallow_config::FallowConfig;
use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineKind, BaselineRequest, EffectiveBaseline, effective_baseline,
};

use super::ProgrammaticResult;
use crate::ProgrammaticError;
use crate::analysis_context::ProgrammaticAnalysisContext;

/// Error code of a typed run when a config key names a baseline file that
/// does not exist. `fallow` CLI commands fail on the same file.
pub const CONFIG_BASELINE_MISSING: &str = "FALLOW_CONFIG_BASELINE_MISSING";

/// The analyses of a typed run that read a baseline.
#[derive(Clone, Copy)]
pub(super) struct BaselineReaders {
    pub dead_code: bool,
    pub health: bool,
    pub dupes: bool,
}

/// The baseline file of each analysis of one run.
#[derive(Debug, Default)]
pub struct RunBaselines {
    dead_code: Option<EffectiveBaseline>,
    health: Option<EffectiveBaseline>,
    dupes: Option<EffectiveBaseline>,
}

impl RunBaselines {
    /// The file of `kind`, if the run applies one.
    pub const fn get(&self, kind: BaselineKind) -> Option<&EffectiveBaseline> {
        match kind {
            BaselineKind::DeadCode => self.dead_code.as_ref(),
            BaselineKind::Health => self.health.as_ref(),
            BaselineKind::Dupes => self.dupes.as_ref(),
        }
    }
}

/// The inputs of [`load_run_baselines`].
#[derive(Clone, Copy)]
pub(super) struct BaselineLoad<'a> {
    /// The analyses of the run.
    pub readers: BaselineReaders,
    /// The dead-code baseline that the caller named, which wins over the
    /// config key.
    pub explicit_dead_code: Option<&'a Path>,
    /// True for audit, which also reads the `audit.*Baseline` keys.
    pub audit_keys: bool,
}

/// Pick the baseline files of a run from `config` and record them on
/// `resolved`.
///
/// # Errors
///
/// Returns [`CONFIG_BASELINE_MISSING`], with the config key as the context,
/// when a key names a file that does not exist.
pub(super) fn load_run_baselines(
    resolved: &ProgrammaticAnalysisContext,
    config: &FallowConfig,
    load: BaselineLoad<'_>,
) -> ProgrammaticResult<()> {
    let keys = BaselineConfigKeys {
        baselines: &config.baselines,
        audit: load.audit_keys.then_some(&config.audit),
    };
    let pick = |kind: BaselineKind, reads: bool, flag: Option<&Path>| {
        let request = BaselineRequest {
            kind,
            flag_name: "baseline",
            flag,
            skip_config: !reads,
        };
        let no_baseline = resolved.no_baseline && flag.is_none();
        effective_baseline(resolved.root(), request, no_baseline, keys)
            .map_err(|message| missing_file_error(message, kind, keys))
    };
    let baselines = RunBaselines {
        dead_code: pick(
            BaselineKind::DeadCode,
            load.readers.dead_code,
            load.explicit_dead_code,
        )?,
        health: pick(BaselineKind::Health, load.readers.health, None)?,
        dupes: pick(BaselineKind::Dupes, load.readers.dupes, None)?,
    };
    // The entry point of a run records the files once. A second record for
    // the same context keeps the first.
    let _ = resolved.baselines.set(baselines);
    Ok(())
}

fn missing_file_error(
    message: String,
    kind: BaselineKind,
    keys: BaselineConfigKeys<'_>,
) -> ProgrammaticError {
    let key = fallow_engine::baseline::configured_baseline_key(kind, keys).unwrap_or("baselines");
    ProgrammaticError::new(message, 2)
        .with_code(CONFIG_BASELINE_MISSING)
        .with_context(key)
}
