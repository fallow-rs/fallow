//! Compare the findings and the exit code of one command before and after the
//! v4 migration.
//!
//! The comparison reads two JSON reports of the same project and runs no
//! process. A difference is explained only when the two reports hold the
//! evidence for a change that `docs/backwards-compatibility.md` documents.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use super::verify_changes::{self, Excess};
use super::verify_report::Report;

/// The outcome of one run of a command.
pub(super) struct CommandRun<'a> {
    /// The JSON report on stdout.
    pub report: &'a Value,
    /// The exit code of the process.
    pub exit_code: i32,
    /// The arguments of the command. A report does not record each option.
    pub args: &'a [&'a str],
}

/// The identity of a finding. It has no line and no column, because an edit
/// above a finding moves the finding and does not change it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FindingKey {
    /// The v4 rule code.
    pub rule: String,
    /// The path from the project root, with forward slashes.
    pub path: String,
    /// The export, member, package, function or other subject of the finding.
    pub symbol: String,
}

/// Findings that only one of the two versions reports.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct FindingDifference {
    pub key: FindingKey,
    /// The number of findings with this key that the other version does not have.
    pub count: usize,
    /// The heading anchor of the change in `docs/backwards-compatibility.md`.
    /// `None` when no documented change accounts for the difference.
    pub explained_by: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VerifyVerdict {
    /// The findings and the exit codes are the same.
    Equal,
    /// The exit codes are the same, and a documented change accounts for each
    /// different finding.
    Explained,
    /// The exit codes differ, or a finding differs without an explanation.
    Different,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct CommandComparison {
    pub verdict: VerifyVerdict,
    pub v3_exit_code: i32,
    pub v4_exit_code: i32,
    /// The number of findings that both versions report.
    pub matched: usize,
    pub only_v3: Vec<FindingDifference>,
    pub only_v4: Vec<FindingDifference>,
}

/// Compare the v3 run of a command with the v4 run of its migrated form.
///
/// # Errors
/// A report that is an error document, that has no finding list, or that covers
/// other analyses than its counterpart cannot support a verdict.
pub(super) fn compare_command(
    root: &Path,
    v3: &CommandRun<'_>,
    v4: &CommandRun<'_>,
) -> Result<CommandComparison, String> {
    let old = Report::read_v3(root, v3.report).map_err(|error| format!("v3 report: {error}"))?;
    let new = Report::read_v4(root, v4.report).map_err(|error| format!("v4 report: {error}"))?;
    if [v3, v4].iter().any(|run| has_option(run.args, "--top")) {
        return Err("The option `--top` leaves findings out of the report.".to_owned());
    }
    if old.analyses() != new.analyses() {
        return Err(format!(
            "The reports cover different analyses (v3: {}, v4: {}).",
            old.analyses().join(", "),
            new.analyses().join(", ")
        ));
    }

    let mut matched = 0;
    let mut only_v3 = Vec::new();
    let mut only_v4 = Vec::new();
    let keys: BTreeSet<&FindingKey> = old.findings.keys().chain(new.findings.keys()).collect();
    for key in keys {
        let before = rows(&old.findings, key);
        let after = rows(&new.findings, key);
        matched += before.len().min(after.len());
        let (side, rows) = match before.len().cmp(&after.len()) {
            Ordering::Greater => (&mut only_v3, before),
            Ordering::Less => (&mut only_v4, after),
            Ordering::Equal => continue,
        };
        side.push(Excess {
            key,
            rows,
            count: before.len().abs_diff(after.len()),
        });
    }

    let evidence = verify_changes::Evidence {
        v3: &old,
        v4: &new,
        root,
        v3_args: v3.args,
        v4_args: v4.args,
        only_v3: &only_v3,
        only_v4: &only_v4,
    };
    let only_v3 = differences(&only_v3, |excess| evidence.explain_only_v3(excess));
    let only_v4 = differences(&only_v4, |excess| evidence.explain_only_v4(excess));
    Ok(CommandComparison {
        verdict: verdict(v3.exit_code == v4.exit_code, &only_v3, &only_v4),
        v3_exit_code: v3.exit_code,
        v4_exit_code: v4.exit_code,
        matched,
        only_v3,
        only_v4,
    })
}

/// Whether the arguments have this option, with or without a value.
pub(super) fn has_option(args: &[&str], name: &str) -> bool {
    args.iter().any(|arg| {
        arg.strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
    })
}

fn rows<'a, 'r>(
    findings: &'a BTreeMap<FindingKey, Vec<&'r Value>>,
    key: &FindingKey,
) -> &'a [&'r Value] {
    findings.get(key).map_or(&[], Vec::as_slice)
}

fn differences(
    excess: &[Excess<'_>],
    explain: impl Fn(&Excess<'_>) -> Option<&'static str>,
) -> Vec<FindingDifference> {
    excess
        .iter()
        .map(|item| FindingDifference {
            key: item.key.clone(),
            count: item.count,
            explained_by: explain(item).map(str::to_owned),
        })
        .collect()
}

fn verdict(
    same_exit_code: bool,
    only_v3: &[FindingDifference],
    only_v4: &[FindingDifference],
) -> VerifyVerdict {
    let mut all = only_v3.iter().chain(only_v4).peekable();
    if !same_exit_code {
        VerifyVerdict::Different
    } else if all.peek().is_none() {
        VerifyVerdict::Equal
    } else if all.all(|difference| difference.explained_by.is_some()) {
        VerifyVerdict::Explained
    } else {
        VerifyVerdict::Different
    }
}

/// Accept only a 3.59 release in the output of `fallow --version`, and return
/// the version. The npm launcher prints more lines after the first one.
/// Earlier releases write other reports, and later ones are not version 3.
///
/// # Errors
/// Names the version that is not a 3.59 release.
pub(super) fn check_v3_version(output: &str) -> Result<&str, String> {
    let line = output.trim().lines().next().unwrap_or_default().trim();
    let version = line.strip_prefix("fallow ").unwrap_or(line);
    let is_number = |part: &str| {
        part == "0"
            || (!part.is_empty()
                && !part.starts_with('0')
                && part.bytes().all(|byte| byte.is_ascii_digit()))
    };
    if version.strip_prefix("3.59.").is_some_and(is_number) {
        Ok(version)
    } else {
        Err(format!(
            "The comparison needs Fallow 3.59.x, but the version is `{version}`."
        ))
    }
}
