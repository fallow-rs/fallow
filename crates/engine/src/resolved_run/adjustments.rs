//! Settings that a command can change for one analysis session.

use fallow_config::ResolvedConfigFlags;
use std::path::PathBuf;

use fallow_config::{
    AnalysisSnapshot, DuplicationConfig, ResolvedConfig, RulePackDef, RulesConfig, TypeAwareConfig,
};

fallow_types::flag_set! {
    /// Flags for [`SessionAdjustments`].
    pub struct SessionAdjustmentsFlags {
        /// Enable default rules for a type-aware request without issue filters.
        APPLY_TYPE_AWARE_DEFAULTS,
        /// Collect shared-state facts with their own cache identity.
        SHARED_STATE,
        /// Collect feature flag facts.
        FEATURE_FLAGS_REQUESTED,
        /// Collect security facts for mutation analysis.
        SECURITY_FACTS_REQUESTED,
        /// Use the default test files of `mutation.runner` when the analysis
        /// finds no test file.
        DEFAULT_TEST_FILES,
        /// Collect call facts for shallow directory analysis.
        CALL_FACTS_REQUESTED,
        /// Include cascading findings.
        SHOW_CASCADE,
        /// Fail the command on a parse error.
        FAIL_ON_PARSE_ERROR,
        /// Suppress progress messages for an internal analysis.
        QUIET,
        /// Use human output for the visualization session.
        HUMAN_OUTPUT,
        /// Mark this session as a single-run CLI pass backed by a fresh walk.
        FRESH_DISCOVERY,
    }
}

/// A command can select detectors and facts without changing the file walk
/// or the run settings that identify the project.
///
/// ```compile_fail,E0560
/// use crate::resolved_run::SessionAdjustments;
/// let _ = SessionAdjustments { production: true, ..Default::default() };
/// ```
#[derive(Default)]
pub struct SessionAdjustments {
    /// Rule severities after the command applies its filters.
    pub rules: Option<RulesConfig>,
    /// Type-aware settings for the command.
    pub type_aware: Option<TypeAwareConfig>,
    /// Rule defaults and extra facts to collect for this session.
    pub flags: SessionAdjustmentsFlags,
    /// Detector options for a duplication request.
    pub duplication: Option<DuplicationConfig>,
    /// Rule packs and their source paths for a rule pack test.
    pub rule_packs: Option<(Vec<RulePackDef>, Vec<PathBuf>)>,
    /// The runner config file of a mutation run. It wins over the
    /// `mutation.runnerConfig` config key.
    pub runner_config: Option<String>,
    /// The side of a comparison.
    pub analysis_snapshot: Option<AnalysisSnapshot>,
}

impl SessionAdjustments {
    /// Replace only the rule severities.
    #[must_use]
    pub fn with_rules(rules: RulesConfig) -> Self {
        Self {
            rules: Some(rules),
            ..Self::default()
        }
    }

    pub(super) fn apply(self, config: &mut ResolvedConfig) {
        if let Some(rules) = self.rules {
            config.rules = rules;
        }
        if let Some(section) = self.type_aware {
            config.type_aware = section;
            if self
                .flags
                .contains(SessionAdjustmentsFlags::APPLY_TYPE_AWARE_DEFAULTS)
            {
                config.apply_type_aware_rule_defaults(false);
            }
        }
        if let Some(duplication) = self.duplication {
            config.duplication = duplication;
        }
        if let Some((packs, sources)) = self.rule_packs {
            config.rule_packs = packs;
            config.rule_pack_sources = sources;
            config.production_excluded_files = fallow_config::ProductionExcludedFiles::default();
        }
        if self.runner_config.is_some() {
            config.mutation.runner_config = self.runner_config;
        }
        if let Some(snapshot) = self.analysis_snapshot {
            config.analysis_snapshot = snapshot;
        }
        if self.flags.contains(SessionAdjustmentsFlags::SHARED_STATE) {
            config.request_shared_state();
        }
        config
            .runtime
            .insert(fallow_types::flag_set!(ResolvedConfigFlags {
                FEATURE_FLAGS_REQUESTED: self
                    .flags
                    .contains(SessionAdjustmentsFlags::FEATURE_FLAGS_REQUESTED),
                SECURITY_FACTS_REQUESTED: self
                    .flags
                    .contains(SessionAdjustmentsFlags::SECURITY_FACTS_REQUESTED),
                DEFAULT_TEST_FILES: self
                    .flags
                    .contains(SessionAdjustmentsFlags::DEFAULT_TEST_FILES),
                CALL_FACTS_REQUESTED: self
                    .flags
                    .contains(SessionAdjustmentsFlags::CALL_FACTS_REQUESTED),
                SHOW_CASCADE: self.flags.contains(SessionAdjustmentsFlags::SHOW_CASCADE),
                FAIL_ON_PARSE_ERROR: self
                    .flags
                    .contains(SessionAdjustmentsFlags::FAIL_ON_PARSE_ERROR),
                QUIET: self.flags.contains(SessionAdjustmentsFlags::QUIET),
                FRESH_DISCOVERY: self
                    .flags
                    .contains(SessionAdjustmentsFlags::FRESH_DISCOVERY),
            }));
        if self.flags.contains(SessionAdjustmentsFlags::HUMAN_OUTPUT) {
            config.output = fallow_config::OutputFormat::Human;
        }
    }
}
