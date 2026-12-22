use std::path::Path;
use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig, RulePackRule, RulePackRuleKind, Severity};
use serde_json::json;

use super::RulePackContext;
use crate::report::sink::outln;

pub fn run(ctx: &RulePackContext<'_>) -> ExitCode {
    let run = match ctx.run() {
        Ok(run) => run,
        Err(code) => return code,
    };
    let config = match crate::cli_production::dead_code_runnable(&run, ctx.output) {
        Ok(dead_code) => dead_code.config(),
        Err(code) => return code,
    };

    if matches!(ctx.output, OutputFormat::Json) {
        return emit_json(config, ctx.json_style);
    }

    emit_human(config)
}

fn emit_json(config: &ResolvedConfig, json_style: crate::json_style::JsonStyle) -> ExitCode {
    super::emit_json(
        json!({
            "kind": "rule-pack-list",
            "packs": config.rule_packs.iter().enumerate().map(|(index, pack)| {
                json!({
                    "name": pack.name,
                    "source": config.rule_pack_sources.get(index).map(|path| path_to_string(path)),
                    "description": pack.description,
                    "rules": pack.rules.iter().map(|rule| {
                        let mut output = json!({
                            "id": rule.id,
                            "kind": rule.kind.as_str(),
                            "severity": effective_severity(rule, config.rules.policy_violation).to_string(),
                            "patterns": rule_patterns(rule),
                            "files": rule.files,
                            "exclude": rule.exclude,
                            "message": rule.message,
                        });
                        if !rule.allow_names.is_empty() {
                            output["allowNames"] = json!(rule.allow_names);
                        }
                        if rule.kind.is_proof_producer() {
                            output["allowedFiles"] = json!(rule.allowed_files);
                            output["proofKinds"] = json!(rule.proof_kinds);
                            if rule.kind == RulePackRuleKind::ProofProducer {
                                output["uniqueKinds"] = json!(rule.checks_unique_kinds());
                                output["strictProvenance"] = json!(rule.strict_provenance);
                            } else {
                                if let Some(unique_kinds) = rule.unique_kinds {
                                    output["uniqueKinds"] = json!(unique_kinds);
                                }
                                if rule.strict_provenance {
                                    output["strictProvenance"] = json!(true);
                                }
                            }
                        }
                        output
                    }).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>(),
        }),
        "rule-pack-list",
        json_style,
    )
}

fn emit_human(config: &ResolvedConfig) -> ExitCode {
    if config.rule_packs.is_empty() {
        outln!("No rule packs configured.");
        outln!("Next: fallow config rule-pack init");
        return ExitCode::SUCCESS;
    }

    for (index, pack) in config.rule_packs.iter().enumerate() {
        let source = config
            .rule_pack_sources
            .get(index)
            .map_or_else(|| "<unknown>".to_string(), |path| path_to_string(path));
        outln!(
            "{} ({source}): {} rule{}",
            pack.name,
            pack.rules.len(),
            crate::report::plural(pack.rules.len())
        );
        if let Some(description) = &pack.description {
            outln!("  {description}");
        }
        for rule in &pack.rules {
            let severity = effective_severity(rule, config.rules.policy_violation);
            let patterns = rule_patterns(rule);
            let pattern_text = if patterns.is_empty() {
                String::from("<none>")
            } else {
                patterns.join(", ")
            };
            let allowed_names = if rule.allow_names.is_empty() {
                String::new()
            } else {
                format!(" (allowed names: {})", rule.allow_names.join(", "))
            };
            outln!(
                "  - {} [{}] {}: {}{}",
                rule.id,
                severity,
                rule.kind.as_str(),
                pattern_text,
                allowed_names
            );
            if let Some(message) = &rule.message {
                outln!("    {message}");
            }
            if rule.kind.is_proof_producer() {
                outln!("    Allowed producers: {}", rule.allowed_files.join(", "));
                outln!(
                    "    Proof kinds: {}",
                    if rule.proof_kinds.is_empty() {
                        "all, including dynamic labels".to_owned()
                    } else {
                        rule.proof_kinds.join(", ")
                    }
                );
            }
        }
    }

    ExitCode::SUCCESS
}

fn effective_severity(rule: &RulePackRule, default_severity: Severity) -> Severity {
    rule.severity.unwrap_or(default_severity)
}

fn rule_patterns(rule: &RulePackRule) -> Vec<String> {
    match rule.kind {
        RulePackRuleKind::BannedCall => rule.callees.clone(),
        RulePackRuleKind::BannedImport => rule.specifiers.clone(),
        RulePackRuleKind::BannedEffect => rule
            .effects
            .iter()
            .map(|effect| effect.as_str().to_string())
            .collect(),
        RulePackRuleKind::BannedExport => rule.exports.clone(),
        RulePackRuleKind::GdpProofProducer | RulePackRuleKind::ProofProducer => rule
            .proof_factories()
            .iter()
            .map(fallow_config::RulePackSymbol::label)
            .collect(),
    }
}

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
