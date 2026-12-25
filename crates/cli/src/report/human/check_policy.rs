//! Human-readable rendering for policy violations (`rulePacks` and `bannedDependencies`).

use std::path::Path;

use crate::report::colorize::Colorize;

use super::{
    MAX_FLAT_ITEMS, build_section_header, format_display_path, policy_violations_level,
    push_section_footer_with_count, truncation_hint,
};

/// Build the policy-violation section. The header level reflects the effective
/// per-finding severities (error when any finding is error), because rule-level
/// `severity` overrides the `policy-violation` master.
pub(super) fn build_policy_violations_section(
    lines: &mut Vec<String>,
    items: &[fallow_types::output_dead_code::PolicyViolationFinding],
    root: &Path,
    total_findings: usize,
) {
    if items.is_empty() {
        return;
    }
    let level = policy_violations_level(items);
    let title = "Policy violations";
    lines.push(build_section_header(title, items.len(), level));

    let shown = items.len().min(MAX_FLAT_ITEMS);
    for entry in &items[..shown] {
        let v = &entry.violation;
        let path = format_display_path(&v.path, root);
        let detail = if v.kind == fallow_types::results::PolicyRuleKind::Custom {
            match &v.message {
                Some(message) => format!("reported by `{}/{}`: {message}", v.pack, v.rule_id),
                None => format!("reported by `{}/{}`", v.pack, v.rule_id),
            }
        } else {
            match &v.message {
                Some(message) => format!("banned by `{}/{}`: {message}", v.pack, v.rule_id),
                None => format!("banned by `{}/{}`", v.pack, v.rule_id),
            }
        };
        lines.push(format!(
            "  {}:{} {} {}",
            path,
            v.line,
            v.matched,
            detail.dimmed(),
        ));
    }
    if items.len() > MAX_FLAT_ITEMS {
        let remaining = items.len() - MAX_FLAT_ITEMS;
        lines.push(format!(
            "  {}",
            truncation_hint(remaining, total_findings).dimmed()
        ));
    }
    let has_manifest = items.iter().any(|entry| {
        entry
            .violation
            .path
            .file_name()
            .and_then(|name| name.to_str())
            == Some("package.json")
    });
    let has_source = items.iter().any(|entry| {
        entry
            .violation
            .path
            .file_name()
            .and_then(|name| name.to_str())
            != Some("package.json")
    });
    if has_source {
        lines.push(format!(
            "  {}",
            "suppress: // fallow-ignore-next-line policy-violation:<pack>/<rule-id> (or policy-violation for every policy rule)"
                .dimmed()
        ));
    }
    if has_manifest {
        lines.push(format!(
            "  {}",
            "scope: package.json cannot use inline comments; use allowWorkspaces, exclude, or sections under bannedDependencies"
                .dimmed()
        ));
    }
    push_section_footer_with_count(lines, title, items.len());
    lines.push(String::new());
}
