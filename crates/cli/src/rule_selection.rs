//! The `--only-rules` and `--skip-rules` options of `dead-code` and
//! `architecture`.
//!
//! A name is a report code (the `rule` value of a finding, for example
//! `unused-export`) or a rule group. Version 4 keeps these names and removes
//! the boolean issue-type flags. `dead-code` takes no architecture rule, as in
//! version 4, so a rule list on `dead-code` also drops the architecture
//! findings that a plain v3 `dead-code` run reports.

use fallow_types::issue_meta::ISSUE_KIND_META;
use fallow_types::results::AnalysisResults;

use crate::check::IssueFilters;

/// The rule groups and their report codes.
pub(crate) const GROUPS: &[(&str, &[&str])] = &[
    (
        "unused-deps",
        &[
            "unused-dependency",
            "unused-dev-dependency",
            "unused-optional-dependency",
        ],
    ),
    (
        "misplaced-deps",
        &[
            "type-only-dependency",
            "test-only-dependency",
            "dev-dependency-in-production",
        ],
    ),
    (
        "cycles",
        &["circular-dependency", "re-export-cycle", "package-cycle"],
    ),
    (
        "boundaries",
        &[
            "boundary-violation",
            "boundary-coverage",
            "boundary-call-violation",
        ],
    ),
    (
        "suppressions",
        &["stale-suppression", "missing-suppression-reason"],
    ),
];

/// Dead-code report codes without a boolean issue-type flag.
const UNFLAGGED_DEAD_CODE: &[&str] = &[
    "invalid-client-export",
    "mixed-client-server-barrel",
    "misplaced-directive",
    "route-collision",
    "dynamic-segment-name-conflict",
    "prop-drilling",
    "thin-wrapper",
    "duplicate-prop-shape",
];

/// The command that a rule list belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleCommand {
    DeadCode,
    Architecture,
}

impl RuleCommand {
    fn takes_code(self, code: &str) -> bool {
        let meta = ISSUE_KIND_META.iter().find(|meta| meta.code == code);
        let architecture = meta.is_some_and(|meta| meta.architecture_flag().is_some());
        match self {
            Self::DeadCode => {
                UNFLAGGED_DEAD_CODE.contains(&code)
                    || meta.is_some_and(|meta| meta.filter_flag.is_some()) && !architecture
            }
            Self::Architecture => architecture,
        }
    }

    /// Every report code that the command takes, in registry order.
    pub fn codes(self) -> Vec<&'static str> {
        ISSUE_KIND_META
            .iter()
            .map(|meta| meta.code)
            .filter(|code| self.takes_code(code))
            .collect()
    }

    /// Every name that the command takes: report codes, then groups.
    pub fn names(self) -> Vec<&'static str> {
        let mut names = self.codes();
        names.extend(
            GROUPS
                .iter()
                .filter(|(_, codes)| codes.iter().all(|code| self.takes_code(code)))
                .map(|(group, _)| *group),
        );
        names
    }

    /// The clap parser for a rule list.
    pub const fn parser(self) -> RuleNameParser {
        RuleNameParser(self)
    }

    /// The names that the parser accepts. An empty value is valid: an empty
    /// `--only-rules` keeps no rule, an empty `--skip-rules` skips none.
    fn accepted(self) -> clap::builder::PossibleValuesParser {
        let names = self
            .names()
            .into_iter()
            .map(clap::builder::PossibleValue::new);
        clap::builder::PossibleValuesParser::new(
            names.chain([clap::builder::PossibleValue::new("").hide(true)]),
        )
    }
}

/// The issue filters of a `dead-code` call with `--only-rules` or
/// `--skip-rules`. `flags` builds the filters of the boolean flags.
pub fn check_filters(
    command: &crate::cli_args::Command,
    flags: impl Fn(&crate::cli_args::Command) -> IssueFilters,
) -> Result<Option<IssueFilters>, String> {
    let crate::cli_args::Command::Check { rules, .. } = command else {
        return Ok(None);
    };
    let flag_filters = flags(command);
    let passed: Vec<&str> = fallow_types::issue_meta::DEAD_CODE_FILTER_FLAGS
        .iter()
        .copied()
        .filter(|flag| {
            let mut enabled = flag_filters.clone();
            enabled.enable_cli_filter_flag(flag) && enabled == flag_filters
        })
        .collect();
    rule_filters(
        RuleCommand::DeadCode,
        rules.only_rules.as_deref(),
        rules.skip_rules.as_deref(),
        &passed,
    )
}

/// The value parser of `--only-rules` and `--skip-rules`. An architecture
/// rule on `dead-code` gets an error that names `fallow architecture`.
#[derive(Clone, Copy, Debug)]
pub struct RuleNameParser(RuleCommand);

impl clap::builder::TypedValueParser for RuleNameParser {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<String, clap::Error> {
        let text = value.to_str().unwrap_or_default();
        if self.0 == RuleCommand::DeadCode && RuleCommand::Architecture.names().contains(&text) {
            let option = arg.map_or_else(|| "--only-rules".to_owned(), ToString::to_string);
            let option = option
                .split(' ')
                .next()
                .unwrap_or("--only-rules")
                .to_owned();
            return Err(clap::Error::raw(
                clap::error::ErrorKind::InvalidValue,
                format!(
                    "{text} is an architecture rule. Use `fallow architecture {option} {text}`.\n"
                ),
            )
            .with_cmd(cmd));
        }
        self.0.accepted().parse_ref(cmd, arg, value)
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(
            self.0
                .names()
                .into_iter()
                .map(clap::builder::PossibleValue::new),
        ))
    }
}

/// Whether a rule list keeps the findings of one dead-code baseline field.
/// `None` when the run has no rule list or the field belongs to one filter
/// with one report code, which the filter flags decide.
pub fn category_kept(selection: &RuleSelection, category: &str) -> Option<bool> {
    let (RuleSelection::Only(list) | RuleSelection::Skip(list)) = selection else {
        return None;
    };
    let codes: &[&str] = match category {
        "unused_dependencies" => &["unused-dependency"],
        "unused_dev_dependencies" => &["unused-dev-dependency"],
        "unused_optional_dependencies" => &["unused-optional-dependency"],
        "type_only_dependencies" => &["type-only-dependency"],
        "test_only_dependencies" => &["test-only-dependency"],
        "dev_dependencies_in_production" => &["dev-dependency-in-production"],
        "boundary_violations" => &["boundary-violation"],
        "boundary_coverage_violations" => &["boundary-coverage"],
        "boundary_call_violations" => &["boundary-call-violation"],
        // One field holds both codes, so the run must keep both.
        "stale_suppressions" => &["stale-suppression", "missing-suppression-reason"],
        _ => return None,
    };
    Some(codes.iter().all(|code| list.kept.contains(code)))
}

/// Keep the `requested-rule-off` notes of an `--only-rules` run that name a
/// rule of the list, and name `--only-rules` as the request.
pub fn narrow_requested_rule_off(
    selection: &RuleSelection,
    diagnostics: &mut Vec<fallow_types::workspace::WorkspaceDiagnostic>,
) {
    use fallow_types::workspace::WorkspaceDiagnosticKind;
    let RuleSelection::Only(list) = selection else {
        return;
    };
    diagnostics.retain_mut(|diagnostic| {
        let WorkspaceDiagnosticKind::RequestedRuleOff { rule, flag } = &mut diagnostic.kind else {
            return true;
        };
        let listed = ISSUE_KIND_META.iter().any(|meta| {
            (meta.config_key == Some(rule.as_str()) || meta.aliases.contains(&rule.as_str()))
                && list.kept.contains(&meta.code)
        });
        if listed {
            diagnostic.message = diagnostic
                .message
                .replace(&format!("so {flag} did"), "so --only-rules did");
            "--only-rules".clone_into(flag);
        }
        listed
    });
}

/// The rule list of a run and the report codes that the run keeps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleList {
    /// The names as the user gave them, for the replay of the run.
    pub names: Vec<String>,
    /// The report codes that the run keeps.
    pub kept: Vec<&'static str>,
}

/// How the user selected the rules of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RuleSelection {
    /// No selection, or the boolean issue-type flags.
    #[default]
    Flags,
    /// `--only-rules`: the same findings as the matching boolean flags, at the
    /// level of single report codes. An opt-in rule in the list is turned on.
    Only(RuleList),
    /// `--skip-rules`: every rule of the command except the list. An opt-in
    /// rule keeps its configured severity.
    Skip(RuleList),
}

fn expand(name: &str) -> Vec<&'static str> {
    if let Some((_, codes)) = GROUPS.iter().find(|(group, _)| *group == name) {
        return codes.to_vec();
    }
    ISSUE_KIND_META
        .iter()
        .map(|meta| meta.code)
        .filter(|code| *code == name)
        .collect()
}

/// The names of a rule list. Clap gives `[""]` for `--only-rules=`.
fn names(list: &[String]) -> Vec<String> {
    list.iter()
        .filter(|name| !name.is_empty())
        .cloned()
        .collect()
}

/// The issue filters of `--only-rules` or `--skip-rules`. Clap checks the
/// names and makes the two options exclusive. `flags` lists the boolean
/// selector flags of the same call. `None` means neither option.
pub fn rule_filters(
    command: RuleCommand,
    only: Option<&[String]>,
    skip: Option<&[String]>,
    flags: &[&str],
) -> Result<Option<IssueFilters>, String> {
    let (list, is_only) = match (only, skip) {
        (Some(list), _) => (list, true),
        (None, Some(list)) => (list, false),
        (None, None) => return Ok(None),
    };
    if let Some(flag) = flags.first() {
        let option = if is_only {
            "--only-rules"
        } else {
            "--skip-rules"
        };
        return Err(format!(
            "{option} cannot be used with {flag}. Use {option} alone; `fallow {} --help` lists the rule names.",
            match command {
                RuleCommand::DeadCode => "dead-code",
                RuleCommand::Architecture => "architecture",
            }
        ));
    }
    let names = names(list);
    if command == RuleCommand::DeadCode
        && let Some(name) = names
            .iter()
            .find(|name| RuleCommand::Architecture.names().contains(&name.as_str()))
    {
        let option = if is_only {
            "--only-rules"
        } else {
            "--skip-rules"
        };
        return Err(format!(
            "{name} is an architecture rule. Use `fallow architecture {option} {name}`."
        ));
    }
    let listed: Vec<&'static str> = names.iter().flat_map(|name| expand(name)).collect();
    let kept: Vec<&'static str> = if is_only {
        command
            .codes()
            .into_iter()
            .filter(|code| listed.contains(code))
            .collect()
    } else {
        command
            .codes()
            .into_iter()
            .filter(|code| !listed.contains(code))
            .collect()
    };
    let mut filters = IssueFilters::default();
    for code in &kept {
        enable_code(&mut filters, code);
    }
    let list = RuleList { names, kept };
    filters.rule_selection = if is_only {
        RuleSelection::Only(list)
    } else {
        RuleSelection::Skip(list)
    };
    Ok(Some(filters))
}

fn enable_code(filters: &mut IssueFilters, code: &str) {
    match code {
        "invalid-client-export" => filters.invalid_client_exports = true,
        "mixed-client-server-barrel" => filters.mixed_client_server_barrels = true,
        "misplaced-directive" => filters.misplaced_directives = true,
        "route-collision" => filters.route_collisions = true,
        "dynamic-segment-name-conflict" => filters.dynamic_segment_name_conflicts = true,
        // No filter flag covers these rules. `clear_codes_not_kept` drops them.
        "prop-drilling" | "thin-wrapper" | "duplicate-prop-shape" => {}
        _ => {
            let flag = ISSUE_KIND_META
                .iter()
                .find(|meta| meta.code == code)
                .and_then(|meta| meta.filter_flag)
                .unwrap_or_else(|| panic!("rule {code} has no dead-code filter"));
            assert!(
                filters.enable_cli_filter_flag(flag),
                "rule {code} uses unregistered dead-code filter flag {flag}"
            );
        }
    }
}

/// Remove the findings of the report codes that a filter family covers but
/// the run does not keep. A family with one code needs no step here.
pub fn clear_codes_not_kept(kept: &[&str], results: &mut AnalysisResults) {
    let keeps = |code: &str| kept.contains(&code);
    if !keeps("unused-dependency") {
        results.unused_dependencies.clear();
    }
    if !keeps("unused-dev-dependency") {
        results.unused_dev_dependencies.clear();
    }
    if !keeps("unused-optional-dependency") {
        results.unused_optional_dependencies.clear();
    }
    if !keeps("type-only-dependency") {
        results.type_only_dependencies.clear();
    }
    if !keeps("test-only-dependency") {
        results.test_only_dependencies.clear();
    }
    if !keeps("dev-dependency-in-production") {
        results.dev_dependencies_in_production.clear();
    }
    if !keeps("boundary-violation") {
        results.boundary_violations.clear();
    }
    if !keeps("boundary-coverage") {
        results.boundary_coverage_violations.clear();
    }
    if !keeps("boundary-call-violation") {
        results.boundary_call_violations.clear();
    }
    let stale = keeps("stale-suppression");
    let missing_reason = keeps("missing-suppression-reason");
    results.stale_suppressions.retain(|item| {
        if item.missing_reason {
            missing_reason
        } else {
            stale
        }
    });
    if !stale {
        results.suppressed_semantic_groups.clear();
    }
    if !keeps("prop-drilling") {
        results.prop_drilling_chains.clear();
    }
    if !keeps("thin-wrapper") {
        results.thin_wrappers.clear();
    }
    if !keeps("duplicate-prop-shape") {
        results.duplicate_prop_shapes.clear();
    }
}

/// The command-line tokens that repeat a rule list.
pub fn replay_tokens(selection: &RuleSelection) -> Vec<String> {
    let (option, list) = match selection {
        RuleSelection::Flags => return Vec::new(),
        RuleSelection::Only(list) => ("--only-rules", list),
        RuleSelection::Skip(list) => ("--skip-rules", list),
    };
    if list.names.is_empty() {
        return vec![format!("{option}=")];
    }
    vec![option.to_owned(), list.names.join(",")]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn kept(filters: &IssueFilters) -> Vec<&'static str> {
        match &filters.rule_selection {
            RuleSelection::Only(list) | RuleSelection::Skip(list) => list.kept.clone(),
            RuleSelection::Flags => Vec::new(),
        }
    }

    #[test]
    fn every_group_code_is_a_report_code_of_one_command() {
        for (group, codes) in GROUPS {
            let dead_code = codes
                .iter()
                .all(|code| RuleCommand::DeadCode.takes_code(code));
            let architecture = codes
                .iter()
                .all(|code| RuleCommand::Architecture.takes_code(code));
            assert!(dead_code != architecture, "{group}");
        }
        for code in UNFLAGGED_DEAD_CODE {
            assert!(
                ISSUE_KIND_META.iter().any(|meta| meta.code == *code),
                "{code}"
            );
        }
    }

    #[test]
    fn the_commands_split_the_names() {
        let dead_code = RuleCommand::DeadCode.names();
        let architecture = RuleCommand::Architecture.names();
        assert!(dead_code.contains(&"unused-export") && dead_code.contains(&"misplaced-deps"));
        assert!(!dead_code.contains(&"circular-dependency") && !dead_code.contains(&"cycles"));
        assert_eq!(
            architecture,
            [
                "circular-dependency",
                "re-export-cycle",
                "package-cycle",
                "boundary-violation",
                "boundary-coverage",
                "boundary-call-violation",
                "policy-violation",
                "cycles",
                "boundaries",
            ]
            .into_iter()
            .filter(|name| architecture.contains(name))
            .collect::<Vec<_>>()
        );
        assert_eq!(architecture.len(), 9);
    }

    #[test]
    fn only_rules_turns_on_the_family_and_keeps_the_codes() {
        let filters = rule_filters(
            RuleCommand::DeadCode,
            Some(&list(&["unused-dev-dependency", "unused-export"])),
            None,
            &[],
        )
        .unwrap()
        .unwrap();
        assert!(filters.unused_deps && filters.unused_exports && !filters.unused_files);
        assert_eq!(kept(&filters), ["unused-export", "unused-dev-dependency"]);
    }

    #[test]
    fn skip_rules_keeps_every_other_dead_code_rule_but_no_architecture_rule() {
        let filters = rule_filters(
            RuleCommand::DeadCode,
            None,
            Some(&list(&["unused-deps"])),
            &[],
        )
        .unwrap()
        .unwrap();
        let kept = kept(&filters);
        assert!(kept.contains(&"type-only-dependency") && kept.contains(&"route-collision"));
        assert!(!kept.contains(&"unused-dependency") && !kept.contains(&"circular-dependency"));
        assert!(filters.unused_deps && !filters.circular_deps && filters.route_collisions);
    }

    #[test]
    fn an_empty_only_list_keeps_nothing() {
        let filters = rule_filters(RuleCommand::DeadCode, Some(&list(&[""])), None, &[])
            .unwrap()
            .unwrap();
        assert!(kept(&filters).is_empty());
        assert!(filters.any_active());
        assert_eq!(replay_tokens(&filters.rule_selection), ["--only-rules="]);
    }

    #[test]
    fn a_boolean_flag_conflicts_with_a_rule_list() {
        let error = rule_filters(
            RuleCommand::DeadCode,
            Some(&list(&["unused-export"])),
            None,
            &["--unused-deps"],
        )
        .unwrap_err();
        assert!(
            error.starts_with("--only-rules cannot be used with --unused-deps."),
            "{error}"
        );
        assert_eq!(
            rule_filters(RuleCommand::DeadCode, None, None, &["--unused-deps"]).unwrap(),
            None
        );
    }

    #[test]
    fn dead_code_points_an_architecture_rule_at_the_architecture_command() {
        let error =
            rule_filters(RuleCommand::DeadCode, Some(&list(&["cycles"])), None, &[]).unwrap_err();
        assert_eq!(
            error,
            "cycles is an architecture rule. Use `fallow architecture --only-rules cycles`."
        );
    }

    #[test]
    fn replay_repeats_the_names_as_given() {
        let filters = rule_filters(
            RuleCommand::Architecture,
            Some(&list(&["cycles", "policy-violation"])),
            None,
            &[],
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            replay_tokens(&filters.rule_selection),
            ["--only-rules", "cycles,policy-violation"]
        );
    }
}
