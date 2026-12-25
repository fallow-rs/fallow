//! `fallow guard` subcommand: report architecture rules before editing files.

use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::programmatic;
use fallow_types::guard::{GuardFileReport, GuardPolicyRule, GuardReport};
#[cfg(test)]
use serde_json::Value;

use crate::error::emit_input_error;
use crate::report::sink::{outln, textln};

/// Options for the `fallow guard` subcommand.
pub struct GuardOptions<'a> {
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Resolves the run of the command line.
    pub resolve: crate::cli_production::ResolveRun<'a>,
    pub files: &'a [String],
}

/// Run the `fallow guard` subcommand.
pub fn run_guard(opts: &GuardOptions<'_>) -> ExitCode {
    let run = match (opts.resolve)() {
        Ok(run) => run,
        Err(code) => return code,
    };
    let config = match crate::cli_production::dead_code_runnable(&run, opts.output) {
        Ok(dead_code) => dead_code.config(),
        Err(code) => return code,
    };

    let report = match programmatic::guard::run_guard(&programmatic::GuardOptions {
        config,
        files: opts.files,
    }) {
        Ok(report) => report,
        Err(error) => return emit_input_error(&error.message, opts.output),
    };

    emit_guard_report(&report, opts.output, opts.json_style)
}

fn emit_guard_report(
    report: &GuardReport,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    match output {
        OutputFormat::Json => emit_json(report, json_style),
        OutputFormat::Human => {
            emit_human(report);
            ExitCode::SUCCESS
        }
        _ => emit_input_error("guard supports --format json or human", output),
    }
}

fn emit_json(report: &GuardReport, json_style: crate::json_style::JsonStyle) -> ExitCode {
    match render_guard_json(report, json_style) {
        Ok(json) => {
            outln!("{json}");
            ExitCode::SUCCESS
        }
        Err(err) => crate::error::emit_input_error_with_style(
            &format!("failed to serialize guard output: {err}"),
            OutputFormat::Json,
            json_style,
        ),
    }
}

fn render_guard_json(
    report: &GuardReport,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, serde_json::Error> {
    json_style.serialize_report(programmatic::serialize_guard_programmatic_json(report)?)
}

fn emit_human(report: &GuardReport) {
    for (index, file) in report.files.iter().enumerate() {
        if index > 0 {
            outln!();
        }
        emit_human_file(file);
    }
}

fn emit_human_file(file: &GuardFileReport) {
    let zone = file.zone.as_ref().map_or("none", |zone| zone.name.as_str());
    textln!("{} (zone: {zone})", file.path);
    if !file.exists {
        outln!("  exists: false");
    }

    for note in &file.notes {
        textln!("  note: {note}");
    }

    textln!(
        "  may import zones: {}   type-only: {}",
        zone_list(file),
        list_or_none(&file.boundary.allowed_type_only_zones)
    );
    if file.boundary.forbidden_calls.is_empty() {
        outln!("  forbidden calls in zone: none");
    } else {
        textln!(
            "  forbidden calls in zone: {}",
            file.boundary.forbidden_calls.join(", ")
        );
    }

    if file.policy_rules.is_empty() {
        outln!("  policy rules: none");
    } else {
        let is_manifest = std::path::Path::new(&file.path)
            .file_name()
            .and_then(|name| name.to_str())
            == Some("package.json");
        outln!("  policy rules:");
        for rule in &file.policy_rules {
            emit_policy_rule(rule, is_manifest);
        }
    }

    outln!(
        "  severities: boundary-violation={}  boundary-coverage={}  boundary-call-violation={}  policy-violation={}",
        file.severities.boundary_violation,
        file.severities.boundary_coverage,
        file.severities.boundary_call_violation,
        file.severities.policy_violation
    );
}

fn zone_list(file: &GuardFileReport) -> String {
    if file.boundary.allowed_zones.is_empty() {
        return "none".to_string();
    }
    let current_zone = file.zone.as_ref().map(|zone| zone.name.as_str());
    file.boundary
        .allowed_zones
        .iter()
        .map(|zone| {
            if Some(zone.as_str()) == current_zone {
                format!("{zone} (same zone)")
            } else {
                zone.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_string()
    } else {
        items.join(", ")
    }
}

fn emit_policy_rule(rule: &GuardPolicyRule, is_manifest: bool) {
    let patterns = list_or_none(&rule.patterns);
    let name_filter = if !rule.allowed_names.is_empty() {
        format!(" (allowed names: {})", rule.allowed_names.join(", "))
    } else if !rule.denied_names.is_empty() {
        format!(" (denied names: {})", rule.denied_names.join(", "))
    } else {
        String::new()
    };
    let exact_suffix = if rule.match_subpaths == Some(false) {
        " [exact]"
    } else {
        ""
    };
    textln!(
        "    {}  {}/{}  {}: {}{}{}",
        rule.severity,
        rule.pack,
        rule.rule_id,
        rule.kind,
        patterns,
        name_filter,
        exact_suffix
    );
    if let Some(message) = &rule.message {
        textln!("           {message}");
    }
    if !rule.allowed_files.is_empty() {
        textln!(
            "           allowed producers: {}",
            rule.allowed_files.join(", ")
        );
        let kinds = if rule.proof_kinds.is_empty() {
            "all, including dynamic labels".to_owned()
        } else {
            rule.proof_kinds.join(", ")
        };
        textln!("           proof kinds: {kinds}");
    }
    if is_manifest && rule.kind == "banned-dependency" {
        outln!(
            "           scope: package.json has no inline comments; use allowWorkspaces, exclude, or sections in config"
        );
    } else {
        textln!(
            "           suppress: // fallow-ignore-next-line {} -- <reason>",
            rule.suppress_token
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_json_respects_explicit_style() {
        let report = GuardReport { files: vec![] };
        let compact = render_guard_json(&report, crate::json_style::JsonStyle::Compact)
            .expect("compact guard JSON should serialize");
        let pretty = render_guard_json(&report, crate::json_style::JsonStyle::Pretty)
            .expect("pretty guard JSON should serialize");

        assert!(
            !compact.contains('\n'),
            "compact JSON must stay on one line"
        );
        assert!(pretty.contains("\n  \""), "pretty JSON must be indented");
        assert_eq!(
            serde_json::from_str::<Value>(&compact).unwrap(),
            serde_json::from_str::<Value>(&pretty).unwrap(),
        );
    }
}
