//! The `--only-rules` and `--skip-rules` options and v4 rule helpers for
//! `fallow security`.

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::audit_cache::AuditMaterializedContextFingerprint;
use fallow_types::security_rules::{
    SECURITY_SINK_CODES, SECURITY_SINKS_GROUP, SERVER_LEAK_CODES, SERVER_LEAKS_GROUP,
    all_v4_security_rule_names, canonical_security_rule_code, is_security_opt_in_code,
};
use rustc_hash::FxHashSet;

use crate::security::SecurityOptions;

/// Value parser for `fallow security --only-rules` and `--skip-rules`.
///
/// Accepts every individual security rule code, the `security-sinks` and
/// `server-leaks` groups, and the empty value (which selects or skips no rule).
#[derive(Clone, Copy, Debug)]
pub struct SecurityRuleNameParser;

impl SecurityRuleNameParser {
    fn accepted() -> clap::builder::PossibleValuesParser {
        let names = all_v4_security_rule_names().map(clap::builder::PossibleValue::new);
        clap::builder::PossibleValuesParser::new(
            names.chain([clap::builder::PossibleValue::new("").hide(true)]),
        )
    }
}

impl clap::builder::TypedValueParser for SecurityRuleNameParser {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<String, clap::Error> {
        Self::accepted().parse_ref(cmd, arg, value)
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(
            all_v4_security_rule_names().map(clap::builder::PossibleValue::new),
        ))
    }
}

/// Apply `--only-rules` or `--skip-rules` to a `fallow security` config after
/// `enable_security_rules` has promoted default severities.
pub fn apply_security_rule_selection(
    config: &mut ResolvedConfig,
    only_rules: Option<&[String]>,
    skip_rules: Option<&[String]>,
) {
    if only_rules.is_none() && skip_rules.is_none() {
        return;
    }
    materialize_v4_security_codes(config);

    if let Some(only) = only_rules {
        let kept = expand_selection(only, false);
        let explicit: FxHashSet<&'static str> = only
            .iter()
            .filter_map(|name| canonical_security_rule_code(name))
            .collect();
        for &code in SECURITY_SINK_CODES.iter().chain(SERVER_LEAK_CODES.iter()) {
            if kept.contains(code) {
                if explicit.contains(code) && !config.rules.security_codes.contains_key(code) {
                    config
                        .rules
                        .security_codes
                        .insert(code.to_owned(), Severity::Warn);
                }
            } else {
                config
                    .rules
                    .security_codes
                    .insert(code.to_owned(), Severity::Off);
                for entry in &mut config.overrides {
                    entry
                        .rules
                        .security_codes
                        .insert(code.to_owned(), Severity::Off);
                }
            }
        }
    } else if let Some(skip) = skip_rules {
        let skipped = expand_selection(skip, true);
        for &code in &skipped {
            config
                .rules
                .security_codes
                .insert(code.to_owned(), Severity::Off);
            for entry in &mut config.overrides {
                entry
                    .rules
                    .security_codes
                    .insert(code.to_owned(), Severity::Off);
            }
        }
    }
}

fn expand_selection(names: &[String], include_opt_in_in_group: bool) -> FxHashSet<&'static str> {
    let mut selected = FxHashSet::default();
    for raw in names {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        match name {
            SECURITY_SINKS_GROUP => {
                for &code in SECURITY_SINK_CODES {
                    if include_opt_in_in_group || !is_security_opt_in_code(code) {
                        selected.insert(code);
                    }
                }
            }
            SERVER_LEAKS_GROUP => {
                for &code in SERVER_LEAK_CODES {
                    selected.insert(code);
                }
            }
            other => {
                if let Some(code) = canonical_security_rule_code(other) {
                    selected.insert(code);
                }
            }
        }
    }
    selected
}

fn materialize_v4_security_codes(config: &mut ResolvedConfig) {
    if config.rules.security_v4 {
        return;
    }
    let categories = config.security.categories.as_ref();
    let include: Option<FxHashSet<&str>> = categories
        .and_then(|c| c.include.as_ref())
        .map(|list| list.iter().map(String::as_str).collect());
    let exclude: FxHashSet<&str> = categories
        .and_then(|c| c.exclude.as_ref())
        .map(|list| list.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let sink_admitted = |code: &str| -> bool {
        if exclude.contains(code) {
            return false;
        }
        if let Some(ref inc) = include {
            inc.contains(code)
        } else {
            !is_security_opt_in_code(code)
        }
    };

    for &code in SECURITY_SINK_CODES {
        if sink_admitted(code) {
            config
                .rules
                .security_codes
                .insert(code.to_owned(), config.rules.security_sink);
        } else if include.is_some() || exclude.contains(code) || !is_security_opt_in_code(code) {
            config
                .rules
                .security_codes
                .insert(code.to_owned(), Severity::Off);
        }
    }
    for &code in SERVER_LEAK_CODES {
        config
            .rules
            .security_codes
            .insert(code.to_owned(), config.rules.security_client_server_leak);
    }
    for entry in &mut config.overrides {
        if let Some(sink_sev) = entry.rules.security_sink {
            for &code in SECURITY_SINK_CODES {
                if sink_sev == Severity::Off || sink_admitted(code) {
                    entry.rules.security_codes.insert(code.to_owned(), sink_sev);
                }
            }
            entry.rules.security_sink = None;
        }
        if let Some(leak_sev) = entry.rules.security_client_server_leak {
            for &code in SERVER_LEAK_CODES {
                entry.rules.security_codes.insert(code.to_owned(), leak_sev);
            }
            entry.rules.security_client_server_leak = None;
        }
    }
    config.security.categories = None;
    config.rules.security_v4 = true;
}

/// Summary `(leak, sink)` severities for `SecurityOutput.config.rules`.
pub fn summary_rule_severities(config: &ResolvedConfig) -> (Severity, Severity) {
    if !config.rules.security_v4 {
        return (
            config.rules.security_client_server_leak,
            config.rules.security_sink,
        );
    }
    let leak = max_severity(
        SERVER_LEAK_CODES
            .iter()
            .map(|&code| config.rules.security_code_severity(code)),
    );
    let sink = max_severity(
        SECURITY_SINK_CODES
            .iter()
            .map(|&code| config.rules.security_code_severity(code)),
    );
    (leak, sink)
}

fn max_severity(iter: impl IntoIterator<Item = Severity>) -> Severity {
    let mut best = Severity::Off;
    for sev in iter {
        match (best, sev) {
            (_, Severity::Error) => return Severity::Error,
            (Severity::Off, Severity::Warn) => best = Severity::Warn,
            _ => {}
        }
    }
    best
}

/// Build `SecurityOutputConfig` for JSON output.
pub fn build_security_output_config(
    config: &ResolvedConfig,
    configured_leak: Severity,
    effective_leak: Severity,
    configured_sink: Severity,
    effective_sink: Severity,
) -> crate::security::SecurityOutputConfig {
    let categories = config.security.categories.as_ref();
    crate::security::SecurityOutputConfig {
        rules: crate::security::SecurityOutputRulesConfig {
            security_client_server_leak: crate::security::SecurityRuleSeverityConfig {
                configured: configured_leak,
                effective: effective_leak,
            },
            security_sink: crate::security::SecurityRuleSeverityConfig {
                configured: configured_sink,
                effective: effective_sink,
            },
        },
        categories_include: categories.and_then(|categories| categories.include.clone()),
        categories_exclude: categories.and_then(|categories| categories.exclude.clone()),
    }
}

/// Cache key payload for the `--gate newly-reachable` base snapshot.
pub fn base_snapshot_cache_payload(
    cache_version: u8,
    opts: &SecurityOptions<'_>,
    config: &ResolvedConfig,
    base_sha: &str,
    materialized_context: &AuditMaterializedContextFingerprint,
) -> serde_json::Value {
    serde_json::json!({
        "cache_version": cache_version,
        "cli_version": env!("CARGO_PKG_VERSION"),
        "base_sha": base_sha,
        "materialized_context": materialized_context,
        "config_hash": format!("{:016x}", config.cache_config_hash),
        "security_client_server_leak": format!("{:?}", config.rules.security_client_server_leak),
        "security_sink": format!("{:?}", config.rules.security_sink),
        "security_v4": config.rules.security_v4,
        "security_codes": &config.rules.security_codes,
        "only_rules": opts.only_rules,
        "skip_rules": opts.skip_rules,
        "workspace": opts.workspace,
        "changed_workspaces": opts.changed_workspaces,
    })
}
