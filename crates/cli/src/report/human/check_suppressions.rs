//! Human report sections for stale suppressions and missing suppression reasons.

use super::*;
use fallow_types::results::StaleSuppression;

/// Partition suppression findings by `missing_reason` and emit separate
/// sections for stale suppressions and missing suppression reasons.
pub(super) fn build_suppression_sections(
    lines: &mut Vec<String>,
    items: &[StaleSuppression],
    rules: &RulesConfig,
    root: &Path,
    total_findings: usize,
) {
    let stale: Vec<&StaleSuppression> = items.iter().filter(|s| !s.missing_reason).collect();
    let missing_reason: Vec<&StaleSuppression> =
        items.iter().filter(|s| s.missing_reason).collect();

    render_suppression_section(
        lines,
        &stale,
        "Stale suppressions",
        severity_to_level(rules.stale_suppressions),
        root,
        total_findings,
    );
    render_suppression_section(
        lines,
        &missing_reason,
        "Missing suppression reasons",
        severity_to_level(rules.require_suppression_reason),
        root,
        total_findings,
    );
}

fn render_suppression_section(
    lines: &mut Vec<String>,
    items: &[&StaleSuppression],
    title: &str,
    level: Level,
    root: &Path,
    total_findings: usize,
) {
    if items.is_empty() {
        return;
    }
    lines.push(build_section_header(title, items.len(), level));

    let shown = items.len().min(MAX_FLAT_ITEMS);
    for s in &items[..shown] {
        let path_str = format_display_path(&s.path, root);
        lines.push(format!(
            "  {}:{}:{} {} {}",
            path_str,
            s.line,
            s.col,
            s.description().bold(),
            format!("({})", s.explanation()).dimmed(),
        ));
    }
    if items.len() > MAX_FLAT_ITEMS {
        let remaining = items.len() - MAX_FLAT_ITEMS;
        lines.push(format!(
            "  {}",
            truncation_hint(remaining, total_findings).dimmed()
        ));
    }
    push_section_footer_with_count(lines, title, items.len());
    lines.push(String::new());
}
