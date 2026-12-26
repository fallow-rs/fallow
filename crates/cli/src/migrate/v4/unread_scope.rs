//! Reports that reject only a subset of the shared analysis options covered
//! by this migration. Other options follow their own migration rules.

use super::{CiFormat, Migration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Analysis,
    SymbolTrace,
    SymbolImpact,
    CloneTrace,
    AppliedProduction,
    Health,
    Audit,
    AuditBrief,
    AuditWalkthrough,
    Decisions,
    Fix,
    Flags,
    Watch,
    Production,
    Suppressions,
    Resolved,
    Prune,
    Render,
    Coverage,
    SetupCoverage,
    CloudComparison,
    Mutation,
    VerifyTests,
    MutationArtifact,
    BlindSpots,
    Survivors,
    Similar,
    Invalid,
    NoDiff,
    Other,
}

// The migration runs on both versions. Old spellings and the corresponding
// v4 paths must select the same report before any command name is rewritten.
const REPORTS: &[(Report, &[&str])] = &[
    (
        Report::Analysis,
        &["fallow", "dead-code", "check", "architecture"],
    ),
    (Report::Health, &["health"]),
    (Report::Audit, &["audit"]),
    (Report::AuditBrief, &["review"]),
    (Report::Decisions, &["decision-surface"]),
    (Report::Fix, &["fix"]),
    (Report::Flags, &["flags"]),
    (Report::Watch, &["watch"]),
    (
        Report::Production,
        &[
            "viz",
            "workspaces",
            "project workspaces",
            "project boundaries",
            "coverage upload-inventory",
            "coverage upload-static-findings",
        ],
    ),
    (
        Report::Suppressions,
        &["suppressions", "project suppressions"],
    ),
    (
        Report::Prune,
        &[
            "baselines",
            "baselines prune",
            "config baselines",
            "config baselines prune",
        ],
    ),
    (
        Report::AppliedProduction,
        &[
            "trace",
            "trace error",
            "trace-error",
            "config plugins",
            "plugin-check",
            "config rule-pack test",
            "rule-pack test",
        ],
    ),
    (Report::Render, &["report"]),
    (Report::Coverage, &["coverage analyze"]),
    (Report::SetupCoverage, &["coverage setup"]),
    (
        Report::CloudComparison,
        &["coverage review-packet", "coverage deployment-changes"],
    ),
    (Report::Mutation, &["mutation", "mutation test-run"]),
    (Report::VerifyTests, &["mutation verify-tests"]),
    (
        Report::MutationArtifact,
        &[
            "mutation inspect",
            "mutation tasks",
            "mutation claims",
            "mutation laws",
            "mutation export",
        ],
    ),
    (Report::BlindSpots, &["security blind-spots"]),
    (Report::Survivors, &["security survivors"]),
    (Report::Similar, &["similar-code"]),
    (
        Report::Invalid,
        &["doctor", "schema rules", "config cache status"],
    ),
    (
        Report::NoDiff,
        &[
            "project impact statusline",
            "impact statusline",
            "ci-template",
            "setup ci-template",
            "migrate",
            "migrate v4",
            "schema",
            "config-schema",
            "plugin-schema",
            "rule-pack-schema",
            "feedback",
            "telemetry",
        ],
    ),
    (
        Report::Other,
        &[
            "list",
            "guard",
            "explain",
            "init",
            "config",
            "config show",
            "setup-hooks",
            "hooks",
            "agent",
            "type-aware",
            "recommend",
            "rule-pack",
            "audit-cache",
            "impact",
            "project impact",
            "ci",
            "cloud",
            "license",
        ],
    ),
];

/// Commands with the same analysis options can have different gate rules.
/// In particular, version 3 accepted the gate on `workspaces` but rejected
/// it on `list --workspaces` and its alias `project workspaces`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub report: Report,
    findings_gate: Option<Migration>,
    parse_error_gate: Option<Migration>,
    stale_baseline_gate: Option<Migration>,
    findings_option: Option<Migration>,
    ci_option: Option<Migration>,
    bare: bool,
}

impl Options {
    pub fn from_command(command: &str, has: impl Fn(&str) -> bool) -> Option<Self> {
        let report = Report::from_command(command, &has)?;
        let findings_gate = match command {
            "workspaces" | "trace-error" | "trace error" | "decision-surface" => {
                Some(Migration::Remove)
            }
            "audit" if has("--decisions") => Some(Migration::Remove),
            "project boundaries" | "project workspaces" => Some(Migration::Unavailable),
            "list" if has("--boundaries") && !has("--workspaces") => Some(Migration::Unavailable),
            "list" if has("--workspaces") => Some(Migration::Manual(
                "Version 3 already rejected --no-findings-gate on list --workspaces. Check the intended gate before changing the command.",
            )),
            _ if matches!(
                report,
                Report::Fix
                    | Report::Watch
                    | Report::Suppressions
                    | Report::Prune
                    | Report::Render
                    | Report::Mutation
                    | Report::VerifyTests
                    | Report::MutationArtifact
            ) =>
            {
                Some(Migration::Remove)
            }
            _ if accepted_without_gate(command) => Some(Migration::Remove),
            _ => None,
        };
        let (parse_error_gate, stale_baseline_gate, findings_option, ci_option) =
            gate_migrations(command, report);
        Some(Self {
            report,
            findings_gate,
            parse_error_gate,
            stale_baseline_gate,
            findings_option,
            ci_option,
            bare: command == "fallow",
        })
    }

    pub fn classify(self, option: &str) -> Option<Migration> {
        match option {
            "--no-findings-gate" => return self.findings_gate,
            "--fail-on-parse-error" => return self.parse_error_gate,
            "--fail-on-stale-baseline" => return self.stale_baseline_gate,
            "--fail-on-findings" => return self.findings_option,
            "--ci" => return self.ci_option,
            _ => {}
        }
        if self.bare {
            match option {
                "--dupes-baseline" => {
                    return Some(Migration::Manual(
                        "Version 4 removes --dupes-baseline on bare fallow. Set `baselines.duplication` in the config for combined runs, or use `fallow duplication --baseline <PATH>`.",
                    ));
                }
                "--duplication-baseline" => {
                    return Some(Migration::Manual(
                        "Version 4 does not accept --duplication-baseline on bare fallow. Set `baselines.duplication` in the config for combined runs, or use `fallow duplication --baseline <PATH>`.",
                    ));
                }
                "--health-baseline" => {
                    return Some(Migration::Manual(
                        "Version 4 removes --health-baseline on bare fallow. Set `baselines.health` in the config for combined runs, or use `fallow health --baseline <PATH>`.",
                    ));
                }
                _ => {}
            }
        }
        self.report.classify(option)
    }
}

fn gate_migrations(
    command: &str,
    report: Report,
) -> (
    Option<Migration>,
    Option<Migration>,
    Option<Migration>,
    Option<Migration>,
) {
    let reads_parse_error = matches!(
        command,
        "fallow"
            | "dead-code"
            | "check"
            | "architecture"
            | "health"
            | "audit"
            | "review"
            | "decision-surface"
    );
    let reads_stale_baseline = reads_parse_error || matches!(command, "duplication" | "dupes");
    let accepted_findings_without_gate = matches!(
        command,
        "workspaces" | "project workspaces" | "trace-error" | "trace error"
    ) || matches!(
        report,
        Report::Fix
            | Report::Watch
            | Report::Suppressions
            | Report::Prune
            | Report::Mutation
            | Report::VerifyTests
            | Report::MutationArtifact
    ) || accepted_without_gate(command);
    let parse_error_gate = if reads_parse_error {
        None
    } else if matches!(
        command,
        "duplication" | "dupes" | "fix" | "doctor" | "security blind-spots" | "security survivors"
    ) {
        Some(Migration::Unavailable)
    } else {
        Some(Migration::Remove)
    };
    let stale_baseline_gate = if reads_stale_baseline {
        None
    } else if matches!(
        command,
        "doctor" | "security blind-spots" | "security survivors"
    ) {
        Some(Migration::Unavailable)
    } else {
        Some(Migration::Remove)
    };
    let findings_option = if reads_stale_baseline {
        None
    } else if accepted_findings_without_gate || report == Report::Render {
        Some(Migration::Remove)
    } else {
        Some(Migration::Unavailable)
    };
    let ci_format = if matches!(report, Report::Watch | Report::Mutation) {
        CiFormat::Sarif
    } else if matches!(command, "recommend" | "setup recommend") {
        CiFormat::Json
    } else {
        CiFormat::QuietOnly
    };
    let ci_option = if reads_stale_baseline || command == "report" {
        None
    } else if accepted_findings_without_gate {
        Some(Migration::CiOutput(ci_format))
    } else {
        Some(Migration::Unavailable)
    };
    (
        parse_error_gate,
        stale_baseline_gate,
        findings_option,
        ci_option,
    )
}

fn accepted_without_gate(command: &str) -> bool {
    if matches!(command, "impact statusline" | "project impact statusline") {
        return false;
    }
    let path = command
        .strip_prefix("project ")
        .or_else(|| command.strip_prefix("setup "))
        .or_else(|| command.strip_prefix("config "))
        .unwrap_or(command);
    matches!(
        path.split_whitespace().next(),
        Some(
            "impact"
                | "rule-pack"
                | "agent"
                | "type-aware"
                | "telemetry"
                | "recommend"
                | "feedback"
                | "guard"
                | "viz"
        )
    )
}

impl Report {
    pub fn from_command(command: &str, has: impl Fn(&str) -> bool) -> Option<Self> {
        match command {
            "audit" | "review" => Some(Self::audit_view(command, has)),
            "dead-code" | "check" if has("--trace-file") || has("--trace-dependency") => {
                Some(Self::Production)
            }
            "dead-code" | "check" if has("--trace") => Some(Self::SymbolTrace),
            "dead-code" | "check" if has("--symbol-impact") => Some(Self::SymbolImpact),
            "duplication" | "dupes" if has("--trace") => Some(Self::CloneTrace),
            "trace" if has("--dependency") => Some(Self::Production),
            "list" if has("--workspaces") || has("--boundaries") => Some(Self::Production),
            "config" | "config show" if has("--resolved") => Some(Self::Resolved),
            _ => Self::from_path(command),
        }
    }

    /// `review` is the old name of `audit --brief`.
    fn audit_view(command: &str, has: impl Fn(&str) -> bool) -> Self {
        if has("--decisions") {
            Self::Decisions
        } else if ["--walkthrough", "--walkthrough-guide", "--walkthrough-file"]
            .into_iter()
            .any(&has)
        {
            Self::AuditWalkthrough
        } else if command == "review" || has("--brief") {
            Self::AuditBrief
        } else {
            Self::Audit
        }
    }

    fn from_path(command: &str) -> Option<Self> {
        if let Some((report, _)) = REPORTS.iter().find(|(_, names)| names.contains(&command)) {
            return Some(*report);
        }
        if command.starts_with("setup ci-template ") {
            return Some(Self::NoDiff);
        }
        match command.split_once(' ')?.0 {
            "similar-code" => Some(Self::Invalid),
            "schema" | "telemetry" | "ci-template" => Some(Self::NoDiff),
            "setup" | "config" | "rule-pack" | "impact" | "coverage" | "hooks" | "cloud"
            | "license" | "ci" => Some(Self::Other),
            "project" if command.starts_with("project impact ") => Some(Self::Other),
            _ => None,
        }
    }

    pub fn classify(self, option: &str) -> Option<Migration> {
        if matches!(
            (self, option),
            (
                Self::AppliedProduction | Self::Mutation | Self::VerifyTests,
                "--production" | "--no-production"
            ) | (Self::Coverage, "--no-production")
        ) {
            return Some(Migration::Applied);
        }
        if self.reads_in_v3(option)? {
            return None;
        }
        Some(if !self.rejected_in_v3(option) {
            Migration::Remove
        } else if matches!(option, "--explain" | "--type-aware" | "--no-type-aware") {
            Migration::Unavailable
        } else {
            Migration::Manual(
                "Version 3 already rejected this scope or gate. Check the intended analysis before changing the command.",
            )
        })
    }

    const fn is_audit_mode(self) -> bool {
        matches!(
            self,
            Self::Audit | Self::AuditBrief | Self::AuditWalkthrough | Self::Decisions
        )
    }

    fn reads_in_v3(self, option: &str) -> Option<bool> {
        use Report::{
            Analysis, Audit, AuditBrief, BlindSpots, CloneTrace, CloudComparison, Coverage, Fix,
            Flags, Health, Mutation, Production, Prune, Render, Resolved, SetupCoverage, Similar,
            Suppressions, SymbolImpact, SymbolTrace, VerifyTests, Watch,
        };
        Some(match option {
            "--production" | "--no-production" => {
                self.is_audit_mode()
                    || matches!(
                        self,
                        Analysis
                            | SymbolTrace
                            | SymbolImpact
                            | CloneTrace
                            | Health
                            | Fix
                            | Flags
                            | Watch
                            | Production
                            | Suppressions
                            | Resolved
                            | Prune
                    )
                    || (self == Coverage && option == "--production")
            }
            "--changed-since" => {
                self.is_audit_mode()
                    || matches!(
                        self,
                        Analysis
                            | CloneTrace
                            | Health
                            | Fix
                            | Flags
                            | Suppressions
                            | Resolved
                            | CloudComparison
                            | Mutation
                            | VerifyTests
                            | BlindSpots
                            | Similar
                    )
            }
            "--diff-file" => {
                self.is_audit_mode()
                    || matches!(
                        self,
                        Analysis | Health | Fix | Watch | Render | Mutation | BlindSpots | Similar
                    )
            }
            "--workspace" | "--changed-workspaces" => {
                self.is_audit_mode()
                    || matches!(
                        self,
                        Analysis | Health | Fix | Flags | Suppressions | BlindSpots | Similar
                    )
                    || (self == Render && option == "--workspace")
            }
            "--explain" => matches!(
                self,
                Analysis
                    | SymbolTrace
                    | SymbolImpact
                    | Health
                    | Audit
                    | AuditBrief
                    | Flags
                    | Watch
                    | Coverage
                    | SetupCoverage
            ),
            "--no-package-baselines" => matches!(self, Analysis | CloneTrace | Fix | Resolved),
            "--type-aware"
            | "--no-type-aware"
            | "--type-aware-require"
            | "--type-aware-run-external-code" => {
                self.is_audit_mode()
                    || matches!(
                        self,
                        Analysis
                            | SymbolTrace
                            | Health
                            | Fix
                            | Watch
                            | Suppressions
                            | Resolved
                            | Prune
                    )
                    || (self == SymbolImpact && option != "--no-type-aware")
            }
            _ => return self.reads_audit_option(option),
        })
    }

    /// The options of `fallow audit` that only some of its views read.
    fn reads_audit_option(self, option: &str) -> Option<bool> {
        let ignored = match option {
            "--only-analyses"
            | "--skip-analyses"
            | "--fail-on-weakening"
            | "--no-fail-on-weakening" => {
                matches!(self, Self::AuditBrief | Self::AuditWalkthrough)
            }
            "--mutation-report" => self == Self::Audit,
            _ => false,
        };
        ignored.then_some(false)
    }

    fn rejected_in_v3(self, option: &str) -> bool {
        use Report::{
            BlindSpots, Invalid, Mutation, MutationArtifact, NoDiff, Prune, Similar, Survivors,
            VerifyTests,
        };
        match self {
            Self::SymbolImpact => option == "--no-type-aware",
            Invalid => true,
            NoDiff => option == "--diff-file",
            Prune => matches!(
                option,
                "--changed-since" | "--workspace" | "--changed-workspaces" | "--diff-file"
            ),
            Mutation | MutationArtifact | VerifyTests => {
                matches!(option, "--workspace" | "--changed-workspaces")
                    || (self == VerifyTests && option == "--diff-file")
            }
            BlindSpots | Survivors => {
                matches!(
                    option,
                    "--production" | "--no-production" | "--no-package-baselines" | "--explain"
                )
            }
            Similar => option != "--explain",
            _ => false,
        }
    }
}
