//! Settings that a command can change for one analysis session.

use std::path::PathBuf;

use fallow_config::{
    AnalysisSnapshot, DuplicatesConfig, PartialRulesConfig, ResolvedConfig, RulePackDef,
    RulesConfig, SecurityConfig, TypeAwareConfig,
};

/// A command can select detectors and facts without changing the file walk
/// or the run settings that identify the project.
///
/// ```compile_fail,E0560
/// use fallow_engine::resolved_run::SessionAdjustments;
/// let _ = SessionAdjustments { production: true, ..Default::default() };
/// ```
#[derive(Default)]
pub struct SessionAdjustments {
    /// Rule severities after the command applies its filters.
    pub rules: Option<RulesConfig>,
    /// Security settings after CLI rule selection materializes them.
    pub security: Option<SecurityConfig>,
    /// Per-override rule maps after CLI rule selection narrows them.
    pub override_rules: Option<Vec<PartialRulesConfig>>,
    /// Type-aware settings for the command.
    pub type_aware: Option<TypeAwareConfig>,
    /// Enable default rules for a type-aware request without issue filters.
    pub apply_type_aware_defaults: bool,
    /// Detector options for a duplication request.
    pub duplicates: Option<DuplicatesConfig>,
    /// Rule packs and their source paths for a rule pack test.
    pub rule_packs: Option<(Vec<RulePackDef>, Vec<PathBuf>)>,
    /// The side of a comparison.
    pub analysis_snapshot: Option<AnalysisSnapshot>,
    /// Collect shared-state facts with their own cache identity.
    pub shared_state: bool,
    /// Collect feature flag facts.
    pub feature_flags_requested: bool,
    /// Collect security facts for mutation analysis.
    pub security_facts_requested: bool,
    /// Collect call facts for shallow directory analysis.
    pub call_facts_requested: bool,
    /// Include cascading findings.
    pub show_cascade: bool,
    /// Fail the command on a parse error.
    pub fail_on_parse_error: bool,
    /// Suppress progress messages for an internal analysis.
    pub quiet: bool,
    /// Use human output for the visualization session.
    pub human_output: bool,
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

    /// Copy the effective security rules, security config, and override rules.
    #[must_use]
    pub fn for_security(config: &ResolvedConfig) -> Self {
        Self {
            rules: Some(config.rules.clone()),
            security: Some(config.security.clone()),
            override_rules: Some(
                config
                    .overrides
                    .iter()
                    .map(|entry| entry.rules.clone())
                    .collect(),
            ),
            ..Self::default()
        }
    }

    pub(super) fn apply(self, config: &mut ResolvedConfig) {
        if let Some(rules) = self.rules {
            config.rules = rules;
        }
        if let Some(security) = self.security {
            config.security = security;
        }
        if let Some(override_rules) = self.override_rules {
            for (entry, rules) in config.overrides.iter_mut().zip(override_rules) {
                entry.rules = rules;
            }
        }
        if let Some(section) = self.type_aware {
            config.type_aware = section;
            if self.apply_type_aware_defaults {
                config.apply_type_aware_rule_defaults(false);
            }
        }
        if let Some(duplicates) = self.duplicates {
            config.duplicates = duplicates;
        }
        if let Some((packs, sources)) = self.rule_packs {
            config.rule_packs = packs;
            config.rule_pack_sources = sources;
            config.production_excluded_files = fallow_config::ProductionExcludedFiles::default();
        }
        if let Some(snapshot) = self.analysis_snapshot {
            config.analysis_snapshot = snapshot;
        }
        if self.shared_state {
            config.request_shared_state();
        }
        config.feature_flags_requested |= self.feature_flags_requested;
        config.security_facts_requested |= self.security_facts_requested;
        config.call_facts_requested |= self.call_facts_requested;
        config.show_cascade |= self.show_cascade;
        config.fail_on_parse_error |= self.fail_on_parse_error;
        config.quiet |= self.quiet;
        if self.human_output {
            config.output = fallow_config::OutputFormat::Human;
        }
    }
}
