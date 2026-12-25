use fallow_engine::programmatic::{SessionDeadCode, run_dead_code};
use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig, RulePackRule, Severity};
use fallow_output::{RulePackTestOutput, RulePackTestRule};
use fallow_types::output_dead_code::PolicyViolationFinding;

use super::{RulePackContext, TestArgs};
use crate::report::sink::outln;
use fallow_engine::resolved_run::ResolvedRun;

pub fn run(args: &TestArgs, ctx: &RulePackContext<'_>) -> ExitCode {
    let run = match ctx.run() {
        Ok(run) => run,
        Err(code) => return code,
    };
    let mut config = match load_test_config(args, ctx, &run) {
        Ok(config) => config,
        Err(code) => return code,
    };

    let forced_severity = enable_policy_violations(&mut config);
    if forced_severity {
        errln!("note: rules.policy-violation is off; forcing warn for this test run");
    }

    let (summaries, findings) = match analyze_rule_pack(&run, &config, ctx.output) {
        Ok(result) => result,
        Err(code) => return code,
    };

    if matches!(ctx.output, OutputFormat::Json) {
        return emit_json(
            &config,
            forced_severity,
            &summaries,
            &findings,
            ctx.json_style,
        );
    }

    emit_human(&summaries, &findings, ctx.root, forced_severity)
}

fn enable_policy_violations(config: &mut ResolvedConfig) -> bool {
    if config.rules.policy_violation != Severity::Off {
        return false;
    }
    config.rules.policy_violation = Severity::Warn;
    true
}

fn analyze_rule_pack(
    run: &ResolvedRun,
    config: &ResolvedConfig,
    output: OutputFormat,
) -> Result<(Vec<RuleSummary>, Vec<PolicyViolationFinding>), ExitCode> {
    let session = crate::cli_production::dead_code_runnable(run, output)?.open_session_adjusted(
        fallow_engine::resolved_run::SessionAdjustments {
            rules: Some(config.rules.clone()),
            rule_packs: Some((config.rule_packs.clone(), config.rule_pack_sources.clone())),
            ..Default::default()
        },
    );
    let analysis = run_dead_code(SessionDeadCode::findings(&session))
        .map_err(|error| crate::error::emit_input_error(error.message(), output))?;
    let mut findings = analysis.results.policy_violations;
    for finding in &mut findings {
        if let Ok(relative) = finding.violation.path.strip_prefix(&config.root) {
            finding.violation.path = relative.to_path_buf();
        }
    }
    let summaries = build_rule_summaries(config, &findings);
    Ok((summaries, findings))
}

fn load_test_config(
    args: &TestArgs,
    ctx: &RulePackContext<'_>,
    run: &ResolvedRun,
) -> Result<ResolvedConfig, ExitCode> {
    let mut config = crate::cli_production::dead_code_runnable(run, ctx.output)?
        .config()
        .clone();

    if let Some(pack) = &args.pack {
        let pack_path = pack_arg_to_config_path(ctx.root, pack);
        let pack_ref = fallow_config::RulePackRef::Path(pack_path.clone());
        let loaded = match fallow_config::load_rule_packs(ctx.root, std::slice::from_ref(&pack_ref))
        {
            Ok(packs) => packs,
            Err(errors) => {
                let message = errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n  - ");
                return Err(crate::error::emit_input_error(
                    &format!("invalid rule pack:\n  - {message}"),
                    ctx.output,
                ));
            }
        };
        config.rule_packs = loaded;
        config.rule_pack_sources = vec![std::path::PathBuf::from(pack_path)];
    } else if config.rule_packs.is_empty() {
        return Err(crate::error::emit_input_error(
            "no rule packs configured; pass a pack path or run: fallow config rule-pack init",
            ctx.output,
        ));
    }

    Ok(config)
}

#[derive(Debug)]
struct RuleSummary {
    pack: String,
    rule_id: String,
    kind: &'static str,
    severity: Severity,
    findings: usize,
}

fn build_rule_summaries(
    config: &ResolvedConfig,
    findings: &[PolicyViolationFinding],
) -> Vec<RuleSummary> {
    config
        .rule_packs
        .iter()
        .flat_map(|pack| {
            pack.rules.iter().map(|rule| RuleSummary {
                pack: pack.name.clone(),
                rule_id: rule.id.clone(),
                kind: rule.kind.as_str(),
                severity: effective_severity(rule, config.rules.policy_violation),
                findings: findings
                    .iter()
                    .filter(|finding| {
                        finding.violation.pack == pack.name && finding.violation.rule_id == rule.id
                    })
                    .count(),
            })
        })
        .collect()
}

fn emit_json(
    config: &ResolvedConfig,
    forced_severity: bool,
    summaries: &[RuleSummary],
    findings: &[PolicyViolationFinding],
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    crate::report::emit_kind_json(
        &build_json_output(config, forced_severity, summaries, findings),
        "rule-pack-test",
        json_style,
        crate::exit_codes::EXIT_OK,
    )
}

fn build_json_output<'a>(
    config: &ResolvedConfig,
    forced_severity: bool,
    summaries: &[RuleSummary],
    findings: &'a [PolicyViolationFinding],
) -> RulePackTestOutput<'a> {
    RulePackTestOutput {
        packs: config
            .rule_packs
            .iter()
            .map(|pack| pack.name.clone())
            .collect(),
        forced_severity,
        rules: summaries
            .iter()
            .map(|summary| RulePackTestRule {
                pack: summary.pack.clone(),
                rule_id: summary.rule_id.clone(),
                kind: summary.kind,
                severity: summary.severity.to_string(),
                findings: summary.findings,
            })
            .collect(),
        findings,
    }
}

/// Benchmark hook for the production rule-pack analysis and JSON rendering
/// pipeline. This is not a supported API.
pub fn benchmark_rule_pack_test_json(
    root: &std::path::Path,
    threads: usize,
) -> Result<(usize, usize), ExitCode> {
    let config_path = None;
    let ctx = RulePackContext {
        root,
        config_path: &config_path,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::Compact,
        threads: Some(threads),
        resolve: None,
    };
    let run = ctx.run()?;
    let mut config = load_test_config(&TestArgs { pack: None }, &ctx, &run)?;
    let forced_severity = enable_policy_violations(&mut config);
    let (summaries, findings) = analyze_rule_pack(&run, &config, ctx.output)?;
    let output = build_json_output(&config, forced_severity, &summaries, &findings);
    let rendered = fallow_output::render_model(&output, "rule-pack-test")
        .and_then(|value| ctx.json_style.serialize_report(value))
        .map_err(|error| {
            crate::error::emit_input_error(
                &format!("failed to serialize rule-pack-test output: {error}"),
                ctx.output,
            )
        })?;
    Ok((findings.len(), rendered.len()))
}

fn emit_human(
    summaries: &[RuleSummary],
    findings: &[PolicyViolationFinding],
    root: &std::path::Path,
    forced_severity: bool,
) -> ExitCode {
    if forced_severity {
        outln!("rules.policy-violation is off; testing with warn severity");
    }

    for summary in summaries.iter().filter(|summary| summary.findings > 0) {
        crate::report::sink::textln!(
            "{}  {}/{}  {} finding{}",
            summary.severity,
            summary.pack,
            summary.rule_id,
            summary.findings,
            crate::report::plural(summary.findings)
        );
        for finding in findings.iter().filter(|finding| {
            finding.violation.pack == summary.pack && finding.violation.rule_id == summary.rule_id
        }) {
            crate::report::sink::textln!(
                "  {}:{}:{}  matched \"{}\"",
                fallow_types::path_util::display_relative(root, &finding.violation.path),
                finding.violation.line,
                finding.violation.col,
                finding.violation.matched
            );
        }
    }

    let empty = summaries
        .iter()
        .filter(|summary| summary.findings == 0)
        .collect::<Vec<_>>();
    if !empty.is_empty() {
        outln!("no findings:");
        for summary in empty {
            crate::report::sink::textln!(
                "  {}  {}/{}  {}",
                summary.severity,
                summary.pack,
                summary.rule_id,
                summary.kind
            );
        }
    }

    ExitCode::SUCCESS
}

fn effective_severity(rule: &RulePackRule, default_severity: Severity) -> Severity {
    rule.severity.unwrap_or(default_severity)
}

fn pack_arg_to_config_path(root: &std::path::Path, pack: &std::path::Path) -> String {
    let path = if pack.is_absolute() {
        pack.strip_prefix(root).unwrap_or(pack)
    } else {
        pack
    };
    path.to_string_lossy().replace('\\', "/")
}
