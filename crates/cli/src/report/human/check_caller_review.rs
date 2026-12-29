//! Human sections for findings that list the inspected callers.

use super::*;
use crate::report::Level;
use crate::report::human::DetailLines;
use fallow_types::results::ConstantParameterFinding;
use std::fmt::Write as _;

/// The most callers that one constant parameter line names.
const MAX_LISTED_CALLERS: usize = 3;

pub(super) fn push_caller_review_sections(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
) {
    let props = &results.absent_component_props;
    push_caller_review_section(
        lines,
        root,
        (
            "Absent optional component props",
            caller_review_level(props.iter().map(|finding| finding.effective_severity)),
        ),
        props,
        |finding| finding.prop.path.as_path(),
        |finding| format_absent_component_prop(finding, root),
    );
    push_constant_parameter_section(lines, results, root);
    let keys = &results.unused_return_keys;
    push_caller_review_section(
        lines,
        root,
        (
            "Unused return keys",
            caller_review_level(keys.iter().map(|finding| finding.effective_severity)),
        ),
        keys,
        |finding| finding.key.path.as_path(),
        |finding| {
            DetailLines(vec![format!(
                ":{} {}().{}",
                finding.key.line, finding.key.function_name, finding.key.key_name
            )])
        },
    );
}

pub(super) fn collect_caller_rules(
    rules: &mut FxHashSet<String>,
    results: &AnalysisResults,
    root: &Path,
    resolver: &OwnershipResolver,
) {
    for p in &results.constant_parameters {
        insert_matching_rule(rules, &p.parameter.path, root, resolver);
    }
    for p in &results.unused_return_keys {
        insert_matching_rule(rules, &p.key.path, root, resolver);
    }
}

/// Append a non-empty section in which each finding takes more than one line.
fn push_caller_review_section<T>(
    lines: &mut Vec<String>,
    root: &Path,
    (title, level): (&str, Level),
    items: &[T],
    get_path: impl Fn(&T) -> &Path,
    format_detail: impl Fn(&T) -> DetailLines,
) {
    if items.is_empty() {
        return;
    }
    lines.push(build_section_header(title, items.len(), level));
    build_grouped_by_file(GroupedByFileInput {
        lines,
        items,
        root,
        get_path,
        format_detail: &format_detail,
        max_files: MAX_FLAT_ITEMS,
        max_items_per_file: MAX_ITEMS_PER_FILE,
    });
    push_section_footer_with_count(lines, title, items.len());
    lines.push(String::new());
}

fn format_absent_component_prop(finding: &AbsentComponentPropFinding, root: &Path) -> DetailLines {
    let prop = &finding.prop;
    let callers = prop
        .inspected_call_sites
        .iter()
        .map(|site| format!("{}:{}", format_display_path(&site.path, root), site.line))
        .collect::<Vec<_>>()
        .join(", ");
    let default = if prop.has_default {
        "present"
    } else {
        "absent"
    };
    DetailLines(vec![
        format!(
            ":{} {}.{} (default: {default})",
            prop.line, prop.component_name, prop.prop_name
        ),
        prop.explanation.clone(),
        format!("Inspected callers: {callers}"),
    ])
}

fn caller_review_level(severities: impl Iterator<Item = Option<EffectiveSeverity>>) -> Level {
    let mut severities = severities;
    if severities.any(|severity| severity == Some(EffectiveSeverity::Error)) {
        Level::Error
    } else {
        Level::Warn
    }
}

/// Constant parameters, most condition reads first: a constant that a
/// condition tests points at a branch that cannot run.
fn push_constant_parameter_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
) {
    let mut items: Vec<ConstantParameterFinding> = results.constant_parameters.clone();
    items.sort_by(|a, b| {
        b.parameter
            .condition_reads
            .cmp(&a.parameter.condition_reads)
            .then(
                b.parameter
                    .call_site_count
                    .cmp(&a.parameter.call_site_count),
            )
            .then(a.parameter.path.cmp(&b.parameter.path))
            .then(a.parameter.line.cmp(&b.parameter.line))
    });
    push_caller_review_section(
        lines,
        root,
        (
            "Constant parameters",
            caller_review_level(items.iter().map(|finding| finding.effective_severity)),
        ),
        &items,
        |finding| finding.parameter.path.as_path(),
        |finding| format_constant_parameter(finding, root),
    );
}

fn format_constant_parameter(finding: &ConstantParameterFinding, root: &Path) -> DetailLines {
    let parameter = &finding.parameter;
    let reads = match parameter.condition_reads {
        0 => String::new(),
        1 => ", 1 condition read".to_string(),
        count => format!(", {count} condition reads"),
    };
    let mut callers = parameter
        .inspected_call_sites
        .iter()
        .take(MAX_LISTED_CALLERS)
        .map(|site| format!("{}:{}", format_display_path(&site.path, root), site.line))
        .collect::<Vec<_>>()
        .join(", ");
    let listed = parameter.inspected_call_sites.len().min(MAX_LISTED_CALLERS);
    let more = (parameter.call_site_count as usize).saturating_sub(listed);
    if more > 0 {
        let _ = write!(callers, " (+{more} more)");
    }
    DetailLines(vec![
        format!(
            ":{} {}({}): {} ({} calls{reads})",
            parameter.line,
            parameter.function_name,
            parameter.label(),
            parameter.summary(),
            parameter.call_site_count,
        ),
        format!("Callers: {callers}"),
    ])
}
