//! Picks the baseline files of a CLI command and records where each path
//! came from. The precedence rules live in `fallow_engine::baseline`, which
//! the typed runners of `fallow_engine::programmatic` share.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fallow_config::BaselinesConfig;
use fallow_engine::baseline::BaselineKind;
pub use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineRequest, EffectiveBaseline, configured_baseline, effective_baseline,
};

pub use fallow_output::BaselineSource;

/// The source of each baseline that this run loads, by [`BaselineKind`].
///
/// The CLI runs one command per process. The dispatch records each source
/// when it picks the baseline, and the envelope builders read it back for
/// `baseline_staleness.source`, so the source does not pass through every
/// options struct between the two.
static LOADED_SOURCES: Mutex<[Option<BaselineSource>; 3]> = Mutex::new([None; 3]);

const fn source_slot(kind: BaselineKind) -> usize {
    match kind {
        BaselineKind::DeadCode => 0,
        BaselineKind::Health => 1,
        BaselineKind::Duplication => 2,
    }
}

/// Record the source of the baseline of `kind` that this run loads.
pub fn record_source(kind: BaselineKind, source: BaselineSource) {
    let mut sources = LOADED_SOURCES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    sources[source_slot(kind)] = Some(source);
}

/// The source that [`record_source`] recorded for `kind`, if any.
pub fn recorded_source(kind: BaselineKind) -> Option<BaselineSource> {
    LOADED_SOURCES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)[source_slot(kind)]
}

/// The baseline files of a bare run. A section that does not run reads no
/// config key, so a missing file of a skipped analysis is no error. Its flag
/// passes through for the notes of the combined run.
#[derive(Default)]
pub struct BareRunBaselines {
    pub dead_code: Option<PathBuf>,
    pub health: Option<PathBuf>,
    pub duplication: Option<PathBuf>,
}

impl BareRunBaselines {
    /// The baselines that the growth gate judges: those of the analyses that
    /// run.
    pub fn growth_targets(
        &self,
        analyses: crate::combined::BareAnalyses,
    ) -> Vec<crate::baseline_growth::GrowthTarget<'_>> {
        crate::baseline_growth::targets(&[
            (
                self.dead_code.as_deref().filter(|_| analyses.run_check),
                BaselineKind::DeadCode,
            ),
            (
                self.duplication
                    .as_deref()
                    .filter(|_| analyses.run_duplication),
                BaselineKind::Duplication,
            ),
            (
                self.health.as_deref().filter(|_| analyses.run_health),
                BaselineKind::Health,
            ),
        ])
    }
}

impl crate::DispatchContext<'_> {
    /// A CI job supplies one file. Use only its sections that the run selected.
    pub(crate) fn ci_baselines(
        &self,
        analyses: crate::combined::BareAnalyses,
    ) -> Result<BareRunBaselines, std::process::ExitCode> {
        let Some(path) = std::env::var_os("FALLOW_CI_BASELINE")
            .filter(|value| !value.is_empty() && crate::exit_codes::ci_gates_active())
            .map(PathBuf::from)
        else {
            return Ok(BareRunBaselines::default());
        };
        let invalid = |message: String| crate::error::emit_input_error(&message, self.output);
        let shown = fallow_output::display_path(&path);
        let text = fallow_engine::saved_file::read_saved_file(self.root, &path)
            .map_err(|error| invalid(format!("cannot read baseline {shown}: {error}")))?;
        let file = fallow_engine::baseline::BaselineFile::parse(&text).map_err(|error| {
            let error = fallow_engine::baseline::BaselineFile::with_migration_path(
                &error,
                &path,
                self.root,
                self.cli.config.as_deref(),
            );
            invalid(format!("failed to parse baseline {shown}: {error}"))
        })?;
        let selected = BareRunBaselines {
            dead_code: (analyses.run_check && file.dead_code.is_some()).then(|| path.clone()),
            health: (analyses.run_health && file.health.is_some()).then(|| path.clone()),
            duplication: (analyses.run_duplication && file.duplication.is_some()).then_some(path),
        };
        if selected.dead_code.is_none()
            && selected.health.is_none()
            && selected.duplication.is_none()
        {
            return Err(invalid(format!(
                "baseline {shown} has no section for the selected analyses."
            )));
        }
        Ok(selected)
    }

    pub(crate) fn bare_run_baselines(
        &self,
        pending: &crate::cli_production::PendingRun,
        analyses: crate::combined::BareAnalyses,
    ) -> Result<BareRunBaselines, std::process::ExitCode> {
        let cli = self.cli;
        let ci = self.ci_baselines(analyses)?;
        let [dead_code, health, duplication] = self.effective_baselines(
            pending,
            [
                BaselineRequest {
                    kind: BaselineKind::DeadCode,
                    flag_name: "--baseline",
                    flag: cli.baseline.as_deref().or(ci.dead_code.as_deref()),
                    skip_config: cli.save_baseline.is_some() || !analyses.run_check,
                },
                BaselineRequest {
                    kind: BaselineKind::Health,
                    flag_name: "--health-baseline",
                    flag: ci.health.as_deref(),
                    skip_config: !analyses.run_health,
                },
                BaselineRequest {
                    kind: BaselineKind::Duplication,
                    flag_name: "--duplication-baseline",
                    flag: ci.duplication.as_deref(),
                    skip_config: !analyses.run_duplication,
                },
            ],
        )?;
        let path = |baseline: Option<EffectiveBaseline>| baseline.map(|baseline| baseline.path);
        Ok(BareRunBaselines {
            dead_code: path(dead_code),
            health: path(health),
            duplication: path(duplication),
        })
    }
}

impl crate::DispatchContext<'_> {
    /// The baseline of a command whose one baseline flag is `--baseline` and
    /// whose `--save-baseline` saves that same baseline.
    pub(crate) fn command_baseline(
        &self,
        pending: &crate::cli_production::PendingRun,
        kind: BaselineKind,
    ) -> Result<Option<PathBuf>, std::process::ExitCode> {
        let [baseline] = self.effective_baselines(
            pending,
            [BaselineRequest {
                kind,
                flag_name: "--baseline",
                flag: self.cli.baseline.as_deref(),
                skip_config: self.cli.save_baseline.is_some(),
            }],
        )?;
        Ok(baseline.map(|baseline| baseline.path))
    }

    /// Run `command` with the baseline of `kind` under the baseline growth
    /// gate of `owner`.
    pub(crate) fn gated_command_run(
        &self,
        pending: &crate::cli_production::PendingRun,
        kind: BaselineKind,
        owner: crate::baseline_growth::GrowthOwner,
        command: impl FnOnce(
            &fallow_engine::resolved_run::ResolvedRun,
            Option<&Path>,
        ) -> std::process::ExitCode,
    ) -> std::process::ExitCode {
        let baseline = match self.command_baseline(pending, kind) {
            Ok(baseline) => baseline,
            Err(code) => return code,
        };
        let targets = crate::baseline_growth::targets(&[(baseline.as_deref(), kind)]);
        crate::baseline_growth::run_gated(&self.growth_ctx(owner), &targets, || {
            self.with_run(pending, |run| command(run, baseline.as_deref()))
        })
    }

    /// The baseline of each request for this run. A config that does not
    /// load gives no config baseline here; the run reports that error.
    fn effective_baselines<const N: usize>(
        &self,
        pending: &crate::cli_production::PendingRun,
        requests: [BaselineRequest<'_>; N],
    ) -> Result<[Option<EffectiveBaseline>; N], std::process::ExitCode> {
        let no_keys = BaselinesConfig::default();
        let keys = BaselineConfigKeys {
            baselines: pending
                .config()
                .map_or(&no_keys, |config| &config.baselines),
        };
        let mut resolved: [Option<EffectiveBaseline>; N] = std::array::from_fn(|_| None);
        for (slot, request) in resolved.iter_mut().zip(requests) {
            *slot = effective_baseline(self.root, request, self.cli.no_baseline, keys)
                .map_err(|message| crate::error::emit_input_error(&message, self.output))?;
            if let Some(baseline) = slot {
                record_source(request.kind, baseline.source);
            }
        }
        Ok(resolved)
    }
}
