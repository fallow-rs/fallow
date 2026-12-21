//! The production flags and the config file steps of a config load without
//! a resolved run. Tests and benchmarks (feature `testing`) use them; a run
//! of a surface decides the production mode in [`crate::resolved_run`].

use std::path::Path;

use fallow_config::{EnvSnapshot, FallowConfig, ProductionAnalysis, ResolvedConfig};
use fallow_types::sourced::{Given, Origin};

#[cfg(test)]
use super::ProductionModes;
use super::{ConfigFile, ResolveOptions, resolve_with_env_from};
#[cfg(test)]
use crate::EngineResult;
use crate::resolved_run::steps::flatten_production;
#[cfg(test)]
use crate::resolved_run::steps::validate_config;
use crate::resolved_run::{PerAnalysis, ProductionInputs, decide_production};

/// The production flags of a config load without a resolved run: the global
/// `--production` override and one override per analysis
/// (`--production-dead-code`, `--production-health`, `--production-duplication`).
///
/// The precedence is the precedence of the resolver without environment
/// variables: the flag of the analysis, then the global override, then the
/// config. A run of a surface decides the production mode in
/// [`crate::resolved_run`]; these flags serve the test and benchmark loads of
/// [`ConfigFile::for_analysis`] that have no run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProductionFlags {
    /// The global override. The CLI sets `Some(true)` for `--production` and
    /// `None` without it. The programmatic API can also pass `Some(false)`.
    pub global: Option<bool>,
    /// Override for the dead-code analysis.
    pub dead_code: Option<bool>,
    /// Override for the health analysis.
    pub health: Option<bool>,
    /// Override for the duplication analysis.
    pub duplication: Option<bool>,
}

impl ProductionFlags {
    /// The flags of a CLI run, where `--production` can only switch the mode
    /// on.
    #[must_use]
    #[cfg(test)]
    pub(crate) const fn from_cli(
        production: bool,
        dead_code: Option<bool>,
        health: Option<bool>,
        duplication: Option<bool>,
    ) -> Self {
        Self {
            global: if production { Some(true) } else { None },
            dead_code,
            health,
            duplication,
        }
    }

    /// The override flag of one analysis, without the global override.
    #[must_use]
    const fn own(self, analysis: ProductionAnalysis) -> Option<bool> {
        match analysis {
            ProductionAnalysis::DeadCode => self.dead_code,
            ProductionAnalysis::Health => self.health,
            ProductionAnalysis::Duplication => self.duplication,
        }
    }

    /// The production override of one analysis: its own flag, else the global
    /// override. `None` means that the config decides.
    #[must_use]
    pub(crate) const fn override_for(self, analysis: ProductionAnalysis) -> Option<bool> {
        match self.own(analysis) {
            Some(value) => Some(value),
            None => self.global,
        }
    }

    /// The production mode of one analysis as far as the flags decide, before
    /// the config is loaded. A missing flag reads as `false`.
    #[must_use]
    pub const fn mode(self, analysis: ProductionAnalysis) -> bool {
        match self.override_for(analysis) {
            Some(value) => value,
            None => false,
        }
    }

    /// The production mode of each analysis as far as the flags decide.
    #[must_use]
    #[cfg(test)]
    pub(crate) const fn modes(self) -> ProductionModes {
        ProductionModes {
            dead_code: self.mode(ProductionAnalysis::DeadCode),
            health: self.mode(ProductionAnalysis::Health),
            duplication: self.mode(ProductionAnalysis::Duplication),
        }
    }

    /// The effective production mode of one analysis: the flags first, then
    /// the `production` setting of the config.
    #[must_use]
    pub(crate) fn effective(
        self,
        analysis: ProductionAnalysis,
        config: &fallow_config::ProductionConfig,
    ) -> bool {
        *decide_production(
            &self.as_inputs(),
            config,
            &fallow_config::ProductionSources::default(),
            None,
        )
        .get(analysis)
        .value()
    }

    /// The effective production mode of each analysis.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn effective_modes(
        self,
        config: &fallow_config::ProductionConfig,
    ) -> ProductionModes {
        let decided = decide_production(
            &self.as_inputs(),
            config,
            &fallow_config::ProductionSources::default(),
            None,
        );
        ProductionModes {
            dead_code: decided.dead_code.into_value(),
            health: decided.health.into_value(),
            duplication: decided.duplication.into_value(),
        }
    }

    /// The override of each analysis from `self`, else from `fallback`. The
    /// parity tests use it to put the flags before the environment
    /// variables. The config decides only when neither source sets a
    /// value. `fallback` has the rank of the environment variables in
    /// `decide_production`.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_fallback(self, fallback: Self) -> Self {
        use fallow_types::sourced::{Layer, Sourced};

        let inputs = ProductionInputs {
            global_env: fallback.global,
            own_env: PerAnalysis {
                dead_code: fallback.dead_code,
                health: fallback.health,
                duplication: fallback.duplication,
            },
            ..self.as_inputs()
        };
        let decided = decide_production(
            &inputs,
            &fallow_config::ProductionConfig::default(),
            &fallow_config::ProductionSources::default(),
            None,
        );
        let given = |decision: &Sourced<bool>| {
            (decision.source().layer() != Layer::Default).then_some(*decision.value())
        };
        Self {
            global: None,
            dead_code: given(&decided.dead_code),
            health: given(&decided.health),
            duplication: given(&decided.duplication),
        }
    }

    /// The flags as caller-given production inputs, without environment
    /// variables.
    fn as_inputs(self) -> ProductionInputs {
        let given = |value: Option<bool>, name| {
            value.map(|value| Given {
                value,
                origin: Origin::ApiOption(name),
            })
        };
        ProductionInputs {
            global_flag: given(self.global, "ProductionFlags.global"),
            own_flag: PerAnalysis {
                dead_code: given(self.dead_code, "ProductionFlags.dead_code"),
                health: given(self.health, "ProductionFlags.health"),
                duplication: given(self.duplication, "ProductionFlags.duplication"),
            },
            global_env: None,
            own_env: PerAnalysis::default(),
        }
    }
}

impl ConfigFile {
    /// Flatten the `production` setting of the config for one analysis: the
    /// flags decide first, then the config. A project without a config file
    /// gets the mode of the flags.
    #[must_use]
    pub fn for_analysis(mut self, analysis: ProductionAnalysis, flags: ProductionFlags) -> Self {
        let from_file = self.path.is_some();
        let on = if from_file {
            flags.effective(analysis, &self.config.production)
        } else {
            flags.mode(analysis)
        };
        flatten_production(&mut self.config, from_file, on);
        self
    }

    /// Validate the external plugins, the boundaries and the rule packs of
    /// the config.
    ///
    /// # Errors
    ///
    /// Returns an error that names the first invalid part and lists each of
    /// its problems.
    #[cfg(test)]
    pub(crate) fn validate(&self, root: &Path) -> EngineResult<()> {
        validate_config(root, &self.config)
    }

    /// Resolve the config for `root`, then apply the environment variables
    /// that every host honors.
    #[must_use]
    pub fn resolve(self, root: &Path, options: ResolveOptions) -> ResolvedConfig {
        resolve_with_env(self.config, root, options)
    }
}

fn resolve_with_env(config: FallowConfig, root: &Path, options: ResolveOptions) -> ResolvedConfig {
    resolve_with_env_from(config, root, options, &EnvSnapshot::capture())
}
