//! Picks the baseline file of one analysis from a flag or from the config.
//!
//! Precedence: a baseline flag, then `--no-baseline`, then the `baselines`
//! section. `fallow audit` and `fallow baselines prune` also read the older
//! `audit.*Baseline` keys after `baselines`. Other commands never read those
//! keys, so a config that sets only them keeps its meaning there.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fallow_config::{AuditConfig, BaselinesConfig};
use fallow_engine::baseline::BaselineKind;

/// One baseline that a command can load.
#[derive(Clone, Copy)]
pub struct BaselineRequest<'a> {
    pub kind: BaselineKind,
    /// The flag of this baseline, for example `--baseline`.
    pub flag_name: &'static str,
    /// The path of the flag, when the command line gave one.
    pub flag: Option<&'a Path>,
    /// True when the run reads no config key for this baseline: the run
    /// saves this baseline, so a filtered result would replace the file, or
    /// the run skips its analysis.
    pub skip_config: bool,
}

/// The config sections that can name a baseline file.
#[derive(Clone, Copy)]
pub struct BaselineConfigKeys<'a> {
    pub baselines: &'a BaselinesConfig,
    /// The `audit` section, only for the commands that read
    /// `audit.*Baseline`.
    pub audit: Option<&'a AuditConfig>,
}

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
        BaselineKind::Dupes => 2,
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

/// The baseline file of one analysis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveBaseline {
    pub path: PathBuf,
    pub source: BaselineSource,
}

/// The baseline that `request` loads, or `None`.
///
/// # Errors
///
/// Returns a message when `--no-baseline` comes with the flag of `request`,
/// and when a config key names a file that does not exist on a run that
/// does not save this baseline.
pub fn effective_baseline(
    root: &Path,
    request: BaselineRequest<'_>,
    no_baseline: bool,
    keys: BaselineConfigKeys<'_>,
) -> Result<Option<EffectiveBaseline>, String> {
    if let Some(flag) = request.flag {
        if no_baseline {
            return Err(format!(
                "--no-baseline and {} cannot be used together. Remove one of them.",
                request.flag_name
            ));
        }
        return Ok(Some(EffectiveBaseline {
            path: flag.to_path_buf(),
            source: BaselineSource::Flag,
        }));
    }
    if no_baseline || request.skip_config {
        return Ok(None);
    }
    let Some((value, key, source)) = config_value(request.kind, keys) else {
        return Ok(None);
    };
    let path = resolve_against_root(root, value);
    if !path.exists() {
        return Err(missing_file_message(request.kind, key, value));
    }
    Ok(Some(EffectiveBaseline { path, source }))
}

/// The file that the config names for `kind`, resolved against `root`. It
/// does not check that the file exists.
#[must_use]
pub fn configured_baseline(
    root: &Path,
    kind: BaselineKind,
    keys: BaselineConfigKeys<'_>,
) -> Option<PathBuf> {
    config_value(kind, keys).map(|(value, _, _)| resolve_against_root(root, value))
}

fn config_value(
    kind: BaselineKind,
    keys: BaselineConfigKeys<'_>,
) -> Option<(&str, &'static str, BaselineSource)> {
    let (value, key) = match kind {
        BaselineKind::DeadCode => (keys.baselines.dead_code.as_deref(), "baselines.deadCode"),
        BaselineKind::Health => (keys.baselines.health.as_deref(), "baselines.health"),
        BaselineKind::Dupes => (keys.baselines.dupes.as_deref(), "baselines.dupes"),
    };
    if let Some(value) = value {
        return Some((value, key, BaselineSource::Config));
    }
    let audit = keys.audit?;
    let (value, key) = match kind {
        BaselineKind::DeadCode => (
            audit.dead_code_baseline.as_deref(),
            "audit.deadCodeBaseline",
        ),
        BaselineKind::Health => (audit.health_baseline.as_deref(), "audit.healthBaseline"),
        BaselineKind::Dupes => (audit.dupes_baseline.as_deref(), "audit.dupesBaseline"),
    };
    value.map(|value| (value, key, BaselineSource::AuditConfig))
}

fn resolve_against_root(root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if crate::path_util::is_absolute_path_any_platform(&path) {
        path
    } else {
        root.join(path)
    }
}

fn missing_file_message(kind: BaselineKind, key: &str, value: &str) -> String {
    let command = match kind {
        BaselineKind::DeadCode => "dead-code",
        BaselineKind::Health => "health",
        BaselineKind::Dupes => "dupes",
    };
    format!(
        "{key} names {value}, which does not exist. Save it with `fallow {command} --save-baseline {value}`, or pass --no-baseline for this run."
    )
}

/// A warning when `baselines` and `audit.*Baseline` name different files for
/// one analysis. `baselines` wins.
#[must_use]
pub fn conflicting_audit_keys(baselines: &BaselinesConfig, audit: &AuditConfig) -> Vec<String> {
    [
        (
            baselines.dead_code.as_deref(),
            audit.dead_code_baseline.as_deref(),
            "deadCode",
            "deadCodeBaseline",
        ),
        (
            baselines.health.as_deref(),
            audit.health_baseline.as_deref(),
            "health",
            "healthBaseline",
        ),
        (
            baselines.dupes.as_deref(),
            audit.dupes_baseline.as_deref(),
            "dupes",
            "dupesBaseline",
        ),
    ]
    .into_iter()
    .filter_map(|(new, old, new_key, old_key)| match (new, old) {
        (Some(new), Some(old)) if new != old => Some(format!(
            "baselines.{new_key} ({new}) and audit.{old_key} ({old}) name different files. fallow uses baselines.{new_key}. Remove audit.{old_key}."
        )),
        _ => None,
    })
    .collect()
}

/// The baseline files of a bare run. A section that does not run reads no
/// config key, so a missing file of a skipped analysis is no error. Its flag
/// passes through for the notes of the combined run.
pub struct BareRunBaselines {
    pub dead_code: Option<PathBuf>,
    pub health: Option<PathBuf>,
    pub dupes: Option<PathBuf>,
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
                self.dupes.as_deref().filter(|_| analyses.run_dupes),
                BaselineKind::Dupes,
            ),
            (
                self.health.as_deref().filter(|_| analyses.run_health),
                BaselineKind::Health,
            ),
        ])
    }
}

impl crate::DispatchContext<'_> {
    pub(crate) fn bare_run_baselines(
        &self,
        pending: &crate::cli_production::PendingRun,
        analyses: crate::combined::BareAnalyses,
    ) -> Result<BareRunBaselines, std::process::ExitCode> {
        let cli = self.cli;
        let [dead_code, health, dupes] = self.effective_baselines(
            pending,
            [
                BaselineRequest {
                    kind: BaselineKind::DeadCode,
                    flag_name: "--baseline",
                    flag: cli.baseline.as_deref(),
                    skip_config: cli.save_baseline.is_some() || !analyses.run_check,
                },
                BaselineRequest {
                    kind: BaselineKind::Health,
                    flag_name: "--health-baseline",
                    flag: cli.health_baseline.as_deref(),
                    skip_config: !analyses.run_health,
                },
                BaselineRequest {
                    kind: BaselineKind::Dupes,
                    flag_name: "--dupes-baseline",
                    flag: cli.dupes_baseline.as_deref(),
                    skip_config: !analyses.run_dupes,
                },
            ],
        )?;
        let path = |baseline: Option<EffectiveBaseline>| baseline.map(|baseline| baseline.path);
        Ok(BareRunBaselines {
            dead_code: path(dead_code),
            health: path(health),
            dupes: path(dupes),
        })
    }
}

#[cfg(test)]
#[path = "config_baselines_tests.rs"]
mod tests;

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
            audit: None,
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
