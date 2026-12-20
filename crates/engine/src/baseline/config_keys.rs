//! Picks the baseline file of one analysis from a flag or from the config.
//!
//! Precedence: a baseline flag, then `--no-baseline`, then the `baselines`
//! section.
//!
//! The CLI and the typed runners of `fallow_engine::programmatic` share these rules, so both
//! load the same file for the same config.

use std::path::{Path, PathBuf};

use fallow_config::BaselinesConfig;
use fallow_output::BaselineSource;
use fallow_types::path_util::is_absolute_path_any_platform;

use super::BaselineKind;

/// One baseline that a command can load.
#[derive(Clone, Copy)]
pub struct BaselineRequest<'a> {
    /// The analysis of the baseline.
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
    /// The top-level `baselines` section.
    pub baselines: &'a BaselinesConfig,
}

/// The baseline file of one analysis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveBaseline {
    /// The file, resolved against the project root when a config key names it.
    pub path: PathBuf,
    /// Where the path came from, for `baseline_staleness.source`.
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

/// The config key that names the baseline of `kind`, for example
/// `baselines.dead_code`, or `None` when no key of `keys` names one.
#[must_use]
pub fn configured_baseline_key(
    kind: BaselineKind,
    keys: BaselineConfigKeys<'_>,
) -> Option<&'static str> {
    config_value(kind, keys).map(|(_, key, _)| key)
}

fn config_value(
    kind: BaselineKind,
    keys: BaselineConfigKeys<'_>,
) -> Option<(&str, &'static str, BaselineSource)> {
    let (value, key) = match kind {
        BaselineKind::DeadCode => (keys.baselines.dead_code.as_deref(), "baselines.dead_code"),
        BaselineKind::Health => (keys.baselines.health.as_deref(), "baselines.health"),
        BaselineKind::Duplication => (
            keys.baselines.duplication.as_deref(),
            "baselines.duplication",
        ),
    };
    value.map(|value| (value, key, BaselineSource::Config))
}

fn resolve_against_root(root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if is_absolute_path_any_platform(&path) {
        path
    } else {
        root.join(path)
    }
}

fn missing_file_message(kind: BaselineKind, key: &str, value: &str) -> String {
    format!(
        "{key} names {value}, which does not exist. Save it with `fallow {} --save-baseline {value}`, or pass --no-baseline for this run.",
        kind.as_str()
    )
}

#[cfg(test)]
#[path = "config_keys_tests.rs"]
mod tests;
