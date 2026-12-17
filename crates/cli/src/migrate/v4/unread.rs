//! Global options that stop working in v4. Both CLI versions use this list
//! when rewriting scripts, including options before the command name.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Security,
    Duplication,
    Info,
    EntryWeight,
    AffectedTests,
    InspectFile,
    InspectSymbol,
    ImpactClosure,
}

impl Target {
    pub fn from_command(command: &str, has: impl Fn(&str) -> bool) -> Option<Self> {
        match command {
            "security" => Some(Self::Security),
            "duplication" | "dupes" => Some(Self::Duplication),
            "list" if has("--boundaries") || has("--workspaces") => None,
            "list" | "project info" if has("--entry-weight") => Some(Self::EntryWeight),
            "list" | "project info" if has("--affected-tests") => Some(Self::AffectedTests),
            "list" | "project info" => Some(Self::Info),
            "inspect" if has("--symbol") => Some(Self::InspectSymbol),
            "inspect" if has("--file") => Some(Self::InspectFile),
            "dead-code" | "check" if has("--impact-closure") => Some(Self::ImpactClosure),
            _ => None,
        }
    }

    /// The caller must leave a growth gate intact for a manual split.
    pub fn rejects(self, option: &str) -> bool {
        use Target::{
            AffectedTests, Duplication, EntryWeight, ImpactClosure, Info, InspectFile,
            InspectSymbol, Security,
        };
        match option {
            "--type-aware" | "--no-type-aware" | "--type-aware-require" => self != InspectSymbol,
            "--type-aware-project" => matches!(self, InspectFile | ImpactClosure),
            "--baseline-mode" | "--full-tables" => self != Duplication,
            "--tolerance" => matches!(self, Security | Info | AffectedTests | ImpactClosure),
            "--changed-since" => matches!(self, Info | InspectFile | InspectSymbol | ImpactClosure),
            "--workspace" => matches!(self, Info | EntryWeight | ImpactClosure),
            "--production" | "--no-production" => self == AffectedTests,
            "--diff-file"
            | "--diff-stdin"
            | "--changed-workspaces"
            | "--no-package-baselines"
            | "--group-by"
            | "--explain"
            | "--explain-skipped"
            | "--fail-on-parse-error"
            | "--fail-on-stale-baseline"
            | "--include-entry-exports"
            | "--show-cascade" => !matches!(self, Security | Duplication),
            "--performance" => matches!(
                self,
                Info | EntryWeight | AffectedTests | InspectFile | InspectSymbol
            ),
            "--fail-on-regression" | "--regression-baseline" | "--save-regression-baseline" => {
                matches!(self, Info | AffectedTests | ImpactClosure)
            }
            "--report-path-prefix" => matches!(self, Info | EntryWeight | AffectedTests),
            "--summary"
            | "--lean"
            | "--baseline"
            | "--no-baseline"
            | "--save-baseline"
            | "--sarif-file"
            | "--fail-on-findings"
            | "--no-findings-gate"
            | "--ci"
            | "--baseline-base"
            | "--fail-on-baseline-growth" => self == ImpactClosure,
            _ => false,
        }
    }
}

pub fn canonical(name: &str) -> &str {
    match name {
        "--base" => "--changed-since",
        "--annotations-path-prefix" => "--report-path-prefix",
        "-w" => "--workspace",
        "--fail-on-issues" => "--fail-on-findings",
        _ => name,
    }
}
