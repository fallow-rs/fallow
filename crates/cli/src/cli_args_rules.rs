//! The rule lists of `dead-code` and `architecture`. Version 4 keeps these
//! options and removes the boolean issue-type flags.

/// `--only-rules` and `--skip-rules` of `fallow dead-code`.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct DeadCodeRules {
    /// Report only these rules. A name is a report code (the `rule` of a
    /// finding, for example `unused-export`) or a group: `unused-deps`,
    /// `misplaced-deps`, `suppressions`. Comma-separated or repeated. An
    /// empty list reports nothing. Version 4 removes the issue-type flags
    /// below; use this option instead. Architecture rules belong to
    /// `fallow architecture --only-rules`.
    #[arg(
        long,
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = crate::rule_selection::RuleCommand::DeadCode.parser(),
        help_heading = "Rule selection"
    )]
    pub only_rules: Option<Vec<String>>,

    /// Report every dead-code rule except these. Takes the same names as
    /// `--only-rules`. An opt-in rule keeps its configured severity.
    #[arg(
        long,
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = crate::rule_selection::RuleCommand::DeadCode.parser(),
        conflicts_with = "only_rules",
        help_heading = "Rule selection"
    )]
    pub skip_rules: Option<Vec<String>>,
}

/// `--only-rules` and `--skip-rules` of `fallow architecture`.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct ArchitectureRules {
    /// Report only these rules. A name is a report code (for example
    /// `circular-dependency`, `policy-violation`) or a group: `cycles`,
    /// `boundaries`. Comma-separated or repeated. An empty list reports
    /// nothing. Version 4 removes `--cycles`, `--boundaries` and
    /// `--policy`; use this option instead.
    #[arg(
        long,
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = crate::rule_selection::RuleCommand::Architecture.parser(),
        help_heading = "Rule selection"
    )]
    pub only_rules: Option<Vec<String>>,

    /// Report every architecture rule except these. Takes the same names
    /// as `--only-rules`.
    #[arg(
        long,
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = crate::rule_selection::RuleCommand::Architecture.parser(),
        conflicts_with = "only_rules",
        help_heading = "Rule selection"
    )]
    pub skip_rules: Option<Vec<String>>,
}

/// `--only-rules` and `--skip-rules` of `fallow security`.
#[derive(clap::Args, Clone, Debug, Default)]
pub struct SecurityRules {
    /// Report only these security rules. A name is a rule code (for example
    /// `sql-injection`, `client-server-leak`, `hardcoded-secret`) or a group:
    /// `security-sinks`, `server-leaks`. Comma-separated or repeated. An empty
    /// list reports nothing. `security-sinks` does not enable opt-in rules.
    #[arg(
        long,
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = crate::security_rule_selection::SecurityRuleNameParser,
        help_heading = "Rule selection"
    )]
    pub only_rules: Option<Vec<String>>,

    /// Report every security rule except these. Takes the same names as
    /// `--only-rules`.
    #[arg(
        long,
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = crate::security_rule_selection::SecurityRuleNameParser,
        conflicts_with = "only_rules",
        help_heading = "Rule selection"
    )]
    pub skip_rules: Option<Vec<String>>,
}
