//! One row per analysis subcommand: the JSON kinds it writes and the surfaces
//! that must know about it.
//!
//! A new analysis command must reach the root `FallowOutput` schema, `fallow
//! report --from`, the MCP server, the GitHub Action, the GitLab CI template
//! and the drift harness. Each of those
//! surfaces has a test that reads
//! [`COMMAND_ENVELOPES`](crate::command_surfaces::COMMAND_ENVELOPES), so a
//! command that is added to the CLI without a row, or a row without a
//! surface, fails a test instead of shipping a silent gap. Every other
//! visible subcommand is listed in
//! [`COMMANDS_WITHOUT_ANALYSIS_ENVELOPE`](crate::command_surfaces::COMMANDS_WITHOUT_ANALYSIS_ENVELOPE)
//! with the reason it has no row.

/// How `fallow report --from` treats a saved envelope of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportFrom {
    /// `fallow report --from` renders the saved envelope, flat and grouped.
    Renders,
    /// `fallow report --from` refuses the saved envelope, for this reason.
    Refused(&'static str),
}

/// How the GitHub Action and the GitLab CI template treat a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiIntegration {
    /// The `command` input of the Action and `FALLOW_COMMAND` of the GitLab
    /// template accept the command, and the job summary routes its envelope.
    Routed,
    /// The CI integrations do not run the command, for this reason.
    Omitted(&'static str),
}

/// The machine contract of one analysis subcommand.
#[derive(Debug, Clone, Copy)]
pub struct CommandEnvelope {
    /// The subcommand, as `fallow <command>` spells it.
    pub command: &'static str,
    /// The root `kind` of `fallow <command> --format json`.
    pub kind: &'static str,
    /// The root `kind` with `--group-by`, when grouping writes another kind.
    pub grouped_kind: Option<&'static str>,
    /// How `fallow report --from` treats a saved envelope.
    pub report_from: ReportFrom,
    /// The MCP tool whose CLI analogue is this command.
    pub mcp_tool: Option<&'static str>,
    /// Why no MCP tool exists. `Some` exactly when `mcp_tool` is `None`.
    pub mcp_omission: Option<&'static str>,
    /// Whether the drift harness compares the verdict of the JSON and human
    /// runs (invariant I7).
    pub verdict: bool,
    /// How the GitHub Action and the GitLab CI template treat the command.
    pub ci: CiIntegration,
}

/// Every analysis subcommand with its JSON kinds and surfaces.
pub const COMMAND_ENVELOPES: &[CommandEnvelope] = &[
    CommandEnvelope {
        command: "fix",
        kind: "fix",
        grouped_kind: None,
        report_from: ReportFrom::Renders,
        mcp_tool: None,
        mcp_omission: Some("A fix uses a separate approval plan."),
        verdict: false,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "dead-code",
        kind: "dead-code",
        grouped_kind: Some("dead-code-grouped"),
        report_from: ReportFrom::Renders,
        mcp_tool: Some("analyze"),
        mcp_omission: None,
        verdict: true,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "architecture",
        kind: "architecture",
        grouped_kind: Some("architecture-grouped"),
        report_from: ReportFrom::Renders,
        mcp_tool: Some("analyze"),
        mcp_omission: None,
        verdict: true,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "duplication",
        kind: "duplication",
        grouped_kind: None,
        report_from: ReportFrom::Renders,
        mcp_tool: Some("analyze"),
        mcp_omission: None,
        verdict: true,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "health",
        kind: "health",
        grouped_kind: None,
        report_from: ReportFrom::Renders,
        mcp_tool: Some("analyze"),
        mcp_omission: None,
        verdict: true,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "security",
        kind: "security",
        grouped_kind: None,
        report_from: ReportFrom::Renders,
        mcp_tool: Some("security"),
        mcp_omission: None,
        verdict: true,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "audit",
        kind: "audit",
        grouped_kind: None,
        report_from: ReportFrom::Renders,
        mcp_tool: Some("audit"),
        mcp_omission: None,
        verdict: true,
        ci: CiIntegration::Routed,
    },
    CommandEnvelope {
        command: "flags",
        kind: "feature-flags",
        grouped_kind: None,
        report_from: ReportFrom::Refused(
            "feature flags are an inventory with no CI annotation or review surface",
        ),
        mcp_tool: Some("analyze"),
        mcp_omission: None,
        verdict: false,
        ci: CiIntegration::Omitted("feature flags are an inventory with no CI gate or annotation"),
    },
    CommandEnvelope {
        command: "similar-code",
        kind: "similar-code",
        grouped_kind: None,
        report_from: ReportFrom::Refused(
            "similar-code candidates are unverified and never feed a CI surface",
        ),
        mcp_tool: Some("similar_code"),
        mcp_omission: None,
        verdict: false,
        ci: CiIntegration::Omitted(
            "similar-code candidates are unverified and never feed a CI surface",
        ),
    },
    CommandEnvelope {
        command: "mutation",
        kind: "mutation",
        grouped_kind: None,
        report_from: ReportFrom::Refused(
            "a mutation report is a side input: pass it with fallow report --from <results> --mutation-report <file>",
        ),
        mcp_tool: Some("mutation"),
        mcp_omission: None,
        verdict: false,
        ci: CiIntegration::Omitted(
            "the CI integrations run mutation testing through the mutation input and render it through report --mutation-report, not through the command input",
        ),
    },
];

/// Visible subcommands that write no analysis report, with the reason.
pub const COMMANDS_WITHOUT_ANALYSIS_ENVELOPE: &[(&str, &str)] = &[
    (
        "guard",
        "per-file rule lookup before an edit; it reports rules, not findings",
    ),
    ("watch", "interactive loop that prints human output only"),
    (
        "list",
        "project inspection; writes `list-boundaries` or `list-workspaces`",
    ),
    ("inspect", "evidence bundle for one target"),
    ("trace", "call-chain and import-path trace for one symbol"),
    (
        "decision-surface",
        "advisory review signals of a change, not findings",
    ),
    ("workspaces", "workspace discovery diagnostics"),
    ("explain", "static rule documentation"),
    ("suppressions", "inventory of suppression markers"),
    ("impact", "local impact digest of fallow itself"),
    ("viz", "writes an HTML map"),
    ("doctor", "project readiness checks"),
    ("init", "writes a config file"),
    ("agent", "wires fallow into agent tools"),
    ("cache", "maintains audit base-snapshot caches"),
    (
        "baselines",
        "maintains committed baseline files; writes a `baselines-prune` envelope",
    ),
    ("recommend", "config recommendation for an agent"),
    ("migrate", "config migration"),
    ("config", "resolved config"),
    ("plugin-check", "external plugin dry run"),
    ("rule-pack", "rule-pack management"),
    ("type-aware", "semantic companion status"),
    ("ci", "builds PR and MR feedback from a saved envelope"),
    ("ci-template", "CI template output"),
    ("report", "renders a saved envelope"),
    ("hooks", "Git and agent hook management"),
    ("coverage", "runtime coverage setup and analysis"),
    ("license", "license management"),
    ("cloud", "Fallow Cloud login and logout"),
    ("telemetry", "telemetry settings"),
    ("feedback", "files a feedback report as a GitHub issue"),
    ("schema", "capability manifest"),
];

/// The row of `command`, when it is an analysis subcommand.
#[must_use]
pub fn command_envelope(command: &str) -> Option<&'static CommandEnvelope> {
    COMMAND_ENVELOPES.iter().find(|row| row.command == command)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn rows_name_each_command_and_kind_once() {
        let commands: BTreeSet<&str> = COMMAND_ENVELOPES.iter().map(|row| row.command).collect();
        assert_eq!(commands.len(), COMMAND_ENVELOPES.len());
        let kinds: Vec<&str> = COMMAND_ENVELOPES
            .iter()
            .flat_map(|row| std::iter::once(row.kind).chain(row.grouped_kind))
            .collect();
        let unique: BTreeSet<&str> = kinds.iter().copied().collect();
        assert_eq!(unique.len(), kinds.len(), "a kind is in two rows");
        for (command, _) in COMMANDS_WITHOUT_ANALYSIS_ENVELOPE {
            assert!(
                command_envelope(command).is_none(),
                "{command} is in both lists"
            );
        }
    }

    #[test]
    fn every_row_has_an_mcp_tool_or_a_reason() {
        for row in COMMAND_ENVELOPES {
            assert_eq!(
                row.mcp_tool.is_some(),
                row.mcp_omission.is_none(),
                "{}: set exactly one of mcp_tool and mcp_omission",
                row.command
            );
            if let Some(tool) = row.mcp_tool {
                let info = crate::mcp_manifest::MCP_TOOLS
                    .iter()
                    .find(|info| info.name == tool)
                    .unwrap_or_else(|| panic!("{}: no MCP tool `{tool}`", row.command));
                let expected = if tool == "analyze" {
                    assert!(matches!(
                        row.command,
                        "dead-code" | "architecture" | "duplication" | "health" | "flags"
                    ));
                    "fallow --format ".to_owned()
                } else {
                    format!("fallow {} ", row.command)
                };
                assert!(
                    info.cli_command
                        .is_some_and(|cli| cli.starts_with(expected.as_str())),
                    "{}: MCP tool `{tool}` names another CLI analogue: {:?}",
                    row.command,
                    info.cli_command
                );
            }
        }
    }

    #[test]
    fn the_mutation_row_points_to_the_mutation_report_side_input() {
        let Some(row) = command_envelope("mutation") else {
            panic!("mutation has a row");
        };
        let ReportFrom::Refused(report_reason) = row.report_from else {
            panic!("report --from refuses a mutation report as the primary input");
        };
        assert!(
            report_reason.contains("--mutation-report"),
            "{report_reason}"
        );
        let CiIntegration::Omitted(ci_reason) = row.ci else {
            panic!("the command input of the CI integrations does not run mutation");
        };
        assert!(
            ci_reason.contains("report --mutation-report"),
            "{ci_reason}"
        );
    }
}
