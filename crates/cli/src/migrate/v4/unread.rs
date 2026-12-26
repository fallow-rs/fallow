//! Global options that stop working in v4. Both CLI versions use this list
//! when rewriting scripts, including options before the command name.

#[path = "unread_scope.rs"]
mod scope;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Scope(scope::Options),
    WithoutReader(scope::Options),
    Security,
    Duplication,
    Info,
    EntryWeight,
    AffectedTests,
    InspectFile,
    InspectSymbol,
    ImpactClosure,
}

/// How `--ci` maps to output flags on a command without a findings gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiFormat {
    /// The command accepts `--format sarif`.
    Sarif,
    /// The command emitted JSON under `--ci` in version 3.
    Json,
    /// The command does not accept `--format sarif`; preserve `--quiet` only.
    QuietOnly,
}

/// How to migrate an option whose behavior changes on this report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Migration {
    /// Version 4 applies an option that version 3 ignored.
    Applied,
    /// Version 3 accepted the option without using it.
    Remove,
    /// Version 3 already refused this option.
    Unavailable,
    /// Removing an invalid option could silently change the intended scope or gate.
    Manual(&'static str),
    /// Preserve the quiet output of a version 3 trace.
    QuietTrace,
    /// Replace `--ci` with its output flags on a command that has no findings gate.
    CiOutput(CiFormat),
    /// A version 3 growth gate needs its own invocation.
    SplitGate,
}

/// These views replace the ordinary audit selection.
pub(super) fn audit_view(arg: &str) -> bool {
    matches!(
        arg.split('=').next(),
        Some(
            "--brief"
                | "--walkthrough"
                | "--walkthrough-guide"
                | "--walkthrough-file"
                | "--decisions"
        )
    )
}

impl Target {
    pub fn from_command(command: &str, has: impl Fn(&str) -> bool) -> Option<Self> {
        // Replacement hints can supply a mode as part of the command path.
        let (command, mode) = command.split_once(" --").unwrap_or((command, ""));
        let has = |flag: &str| flag.strip_prefix("--") == Some(mode) || has(flag);
        match command {
            "security" => Some(Self::Security),
            "duplication" | "dupes" if !has("--trace") => Some(Self::Duplication),
            "list" if has("--boundaries") || has("--workspaces") => {
                scope::Options::from_command(command, has).map(Self::Scope)
            }
            "list" | "project info" if has("--entry-weight") => Some(Self::EntryWeight),
            "list" | "project info" if has("--affected-tests") => Some(Self::AffectedTests),
            "list" | "project info" => Some(Self::Info),
            "inspect" if has("--symbol") => Some(Self::InspectSymbol),
            "inspect" if has("--file") => Some(Self::InspectFile),
            "dead-code" | "check" if has("--impact-closure") => Some(Self::ImpactClosure),
            _ => scope::Options::from_command(command, has).map(Self::Scope),
        }
    }

    /// Only a literal selection can prove that the migrated invocation has no
    /// semantic pass. The brief and walkthrough always run every analysis.
    pub fn with_selection(self, command: &str, args: &[&str]) -> Self {
        use super::support::RunCommand;
        let Self::Scope(report) = self else {
            return self;
        };
        let kind = match command {
            "fallow" | "baselines prune" | "config baselines prune" => RunCommand::Combined,
            "audit" if !args.iter().any(|arg| audit_view(arg)) => RunCommand::Audit,
            _ => return self,
        };
        if super::analysis_selection::Selection::parse(args)
            .is_some_and(|s| !s.reads_type_aware(kind))
        {
            return Self::WithoutReader(report);
        }
        self
    }

    /// Whether this target is an audit review brief or walkthrough view, which
    /// runs every sub-analysis and rejects analysis selectors and weakening gates.
    pub fn is_audit_brief(self) -> bool {
        matches!(
            self,
            Self::Scope(scope::Options {
                report: scope::Report::AuditBrief | scope::Report::AuditWalkthrough,
                ..
            }) | Self::WithoutReader(scope::Options {
                report: scope::Report::AuditBrief | scope::Report::AuditWalkthrough,
                ..
            })
        )
    }

    /// Classify a canonical option before making any edits to the invocation.
    pub fn classify(self, option: &str, growth_gate: bool) -> Option<Migration> {
        use Migration::{Manual, QuietTrace, SplitGate};
        use Target::{AffectedTests, ImpactClosure};
        match (self, option) {
            (
                Self::WithoutReader(scope::Options {
                    report: scope::Report::Analysis,
                    ..
                }),
                "--type-aware-project",
            ) => None,
            (
                Self::WithoutReader(_),
                "--type-aware"
                | "--no-type-aware"
                | "--type-aware-project"
                | "--type-aware-require"
                | "--type-aware-run-external-code",
            ) => Some(Migration::Remove),
            (Self::Scope(report) | Self::WithoutReader(report), _) => report.classify(option),
            (
                Self::InspectFile,
                "--type-aware"
                | "--no-type-aware"
                | "--type-aware-project"
                | "--type-aware-require"
                | "--type-aware-run-external-code",
            ) => Some(Migration::Applied),
            (ImpactClosure, "--baseline" | "--baseline-base" | "--changed-since")
                if growth_gate =>
            {
                Some(SplitGate)
            }
            (ImpactClosure, "--fail-on-baseline-growth") => Some(SplitGate),
            (ImpactClosure, "--ci") => Some(QuietTrace),
            (ImpactClosure, "--baseline-base") => Some(Manual(
                "This command was already invalid in version 3. --baseline-base requires --fail-on-baseline-growth. Run the gate in a separate `fallow dead-code` command.",
            )),
            (AffectedTests, "--changed-workspaces") => Some(Manual(
                "Version 3 already rejected --changed-workspaces with --affected-tests. Select a package with --workspace <NAME>.",
            )),
            _ => self.ordinary_option(option),
        }
    }

    fn ordinary_option(self, option: &str) -> Option<Migration> {
        use Migration::{Remove, Unavailable};
        use Target::{
            AffectedTests, Duplication, EntryWeight, ImpactClosure, Info, InspectFile,
            InspectSymbol, Security,
        };
        match (self, option) {
            (
                Duplication,
                "--type-aware"
                | "--no-type-aware"
                | "--type-aware-require"
                | "--type-aware-run-external-code",
            ) => Some(Remove),
            (Duplication, _) => None,
            (
                ImpactClosure,
                "--lean"
                | "--full-tables"
                | "--baseline"
                | "--save-baseline"
                | "--no-baseline"
                | "--sarif-file"
                | "--fail-on-findings"
                | "--no-findings-gate"
                | "--type-aware-project",
            )
            | (Info | EntryWeight | AffectedTests, "--report-path-prefix")
            | (Info | EntryWeight | ImpactClosure, "--workspace")
            | (Info | InspectFile | InspectSymbol | ImpactClosure, "--changed-since")
            | (
                Info | AffectedTests | ImpactClosure,
                "--fail-on-regression" | "--regression-baseline" | "--save-regression-baseline",
            )
            | (Security | Info | AffectedTests | ImpactClosure, "--tolerance")
            | (AffectedTests, "--production" | "--no-production")
            | (Info | EntryWeight | AffectedTests | InspectFile | InspectSymbol, "--performance")
            | (_, "--baseline-mode") => Some(Remove),
            (
                _,
                "--lean"
                | "--full-tables"
                | "--baseline"
                | "--save-baseline"
                | "--no-baseline"
                | "--fail-on-baseline-growth"
                | "--baseline-base"
                | "--group",
            )
            | (
                Info | EntryWeight | AffectedTests | InspectFile | InspectSymbol,
                "--ci" | "--fail-on-findings" | "--no-findings-gate" | "--sarif-file"
                | "--output-file",
            )
            | (Info | AffectedTests | ImpactClosure, "--report-only")
            | (InspectFile | InspectSymbol | ImpactClosure, "--report-path-prefix")
            | (Security | Info | EntryWeight | AffectedTests, "--type-aware-project")
            | (
                Security | InspectFile | InspectSymbol,
                "--fail-on-regression" | "--regression-baseline" | "--save-regression-baseline",
            )
            | (InspectFile | InspectSymbol, "--tolerance")
            | (
                Security,
                "--production"
                | "--no-production"
                | "--performance"
                | "--group-by"
                | "--explain-skipped"
                | "--no-package-baselines"
                | "--fail-on-parse-error"
                | "--fail-on-stale-baseline"
                | "--include-entry-exports"
                | "--show-cascade",
            ) => Some(Unavailable),
            (
                _,
                "--type-aware"
                | "--no-type-aware"
                | "--type-aware-require"
                | "--type-aware-run-external-code",
            ) => (!matches!(self, InspectFile | InspectSymbol)).then_some(Remove),
            (_, "--json-file") => (self != Security).then_some(Unavailable),
            (
                _,
                "--diff-file"
                | "--diff-stdin"
                | "--changed-workspaces"
                | "--no-package-baselines"
                | "--group-by"
                | "--explain"
                | "--explain-skipped"
                | "--summary"
                | "--fail-on-parse-error"
                | "--fail-on-stale-baseline"
                | "--include-entry-exports"
                | "--show-cascade",
            ) => (self != Security).then_some(Remove),
            _ => None,
        }
    }
}

/// The first bare selector that needs architecture to keep the version 3 reports.
pub fn architecture_change<'a>(args: &[&'a str]) -> Option<(&'a str, &'a str)> {
    super::analysis_selection::Selection::parse(args)?.architecture_change()
}

pub(super) const ARCHITECTURE_NOTICE: &str = "Added architecture to keep the version 3 reports. The selector alone cannot identify the intended version. If this list was written for version 4, keep the original list.";

pub fn canonical(name: &str) -> &str {
    match name {
        "--base" => "--changed-since",
        "--annotations-path-prefix" => "--report-path-prefix",
        "-w" => "--workspace",
        "--fail-on-issues" => "--fail-on-findings",
        "--only" => "--only-analyses",
        "--skip" => "--skip-analyses",
        _ => name,
    }
}
