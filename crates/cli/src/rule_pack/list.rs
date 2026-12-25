use std::path::Path;
use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig, RulePackRule, RulePackRuleKind, Severity};
use fallow_output::{RulePackListEntry, RulePackListOutput, RulePackListRule};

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
    let packs = config
        .rule_packs
        .iter()
        .enumerate()
        .map(|(index, pack)| RulePackListEntry {
            name: pack.name.clone(),
            source: config
                .rule_pack_sources
                .get(index)
                .map(|path| path_to_string(path)),
            description: pack.description.clone(),
            rules: pack
                .rules
                .iter()
                .map(|rule| list_rule(rule, config.rules.policy_violation))
                .collect(),
        })
        .collect();
    crate::report::emit_kind_json(
        &RulePackListOutput { packs },
        "rule-pack-list",
        json_style,
        crate::exit_codes::EXIT_OK,
    )
}

fn list_rule(rule: &RulePackRule, policy_violation: Severity) -> RulePackListRule {
    let producer = rule.kind.is_proof_producer();
    let (unique_kinds, strict_provenance) = if rule.kind == RulePackRuleKind::ProofProducer {
        (
            Some(rule.checks_unique_kinds()),
            Some(rule.strict_provenance),
        )
    } else if producer {
        (rule.unique_kinds, rule.strict_provenance.then_some(true))
    } else {
        (None, None)
    };
    RulePackListRule {
        id: rule.id.clone(),
        kind: rule.kind.as_str(),
        severity: effective_severity(rule, policy_violation).to_string(),
        patterns: rule_patterns(rule),
        files: rule.files.clone(),
        exclude: rule.exclude.clone(),
        message: rule.message.clone(),
        allow_names: rule.allow_names.clone(),
        deny_names: rule.deny_names.clone(),
        match_subpaths: (!rule.match_subpaths).then_some(false),
        allowed_files: producer.then(|| rule.allowed_files.clone()),
        proof_kinds: producer.then(|| rule.proof_kinds.clone()),
        unique_kinds,
        strict_provenance,
    }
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
        crate::report::sink::textln!(
            "{} ({source}): {} rule{}",
            pack.name,
            pack.rules.len(),
            crate::report::plural(pack.rules.len())
        );
        if let Some(description) = &pack.description {
            crate::report::sink::textln!("  {description}");
        }
        for rule in &pack.rules {
            let severity = effective_severity(rule, config.rules.policy_violation);
            let patterns = rule_patterns(rule);
            let pattern_text = if patterns.is_empty() {
                String::from("<none>")
            } else {
                patterns.join(", ")
            };
            let name_filter = if !rule.allow_names.is_empty() {
                format!(" (allowed names: {})", rule.allow_names.join(", "))
            } else if !rule.deny_names.is_empty() {
                format!(" (denied names: {})", rule.deny_names.join(", "))
            } else {
                String::new()
            };
            let exact_suffix = if rule.match_subpaths { "" } else { " [exact]" };
            crate::report::sink::textln!(
                "  - {} [{}] {}: {}{}{}",
                rule.id,
                severity,
                rule.kind.as_str(),
                pattern_text,
                name_filter,
                exact_suffix
            );
            if let Some(message) = &rule.message {
                crate::report::sink::textln!("    {message}");
            }
            if rule.kind.is_proof_producer() {
                crate::report::sink::textln!(
                    "    Allowed producers: {}",
                    rule.allowed_files.join(", ")
                );
                crate::report::sink::textln!(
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
