//! GitHub summary for the audit command.

use super::*;

/// The duplication findings of the summary table: the clone regions when the
/// audit graded them, so the row counts the same unit as its introduced and
/// inherited columns, else the clone groups.
fn duplication_findings(env: &Value, summary: &Value) -> String {
    env.get("duplication")
        .and_then(|duplication| duplication.get("clone_regions"))
        .and_then(Value::as_array)
        .map_or_else(
            || num(summary, "duplication_clone_groups"),
            |regions| regions.len().to_string(),
        )
}

#[must_use]
pub(super) fn render_audit_summary(env: &Value) -> String {
    let verdict = str_or(env, "verdict", "pass");
    let summary = env.get("summary").cloned().unwrap_or(Value::Null);
    let attribution = env.get("attribution").cloned().unwrap_or(Value::Null);
    let dead_code = env.get("dead_code").cloned().unwrap_or(Value::Null);
    let mut dead_rows = audit_dead_code_rows(&dead_code);
    dead_rows.sort_by(|a, b| {
        audit_priority(env, a.severity, a.status)
            .cmp(&audit_priority(env, b.severity, b.status))
            .then_with(|| a.location.cmp(&b.location))
            .then_with(|| a.kind.cmp(b.kind))
            .then_with(|| a.item.cmp(&b.item))
    });

    let styling_count = arr(&env["complexity"], "styling_findings")
        .count()
        .to_string();
    let mut rows = [
        audit_category_row(
            "Dead code",
            &summary,
            "dead_code_skipped",
            &num(&summary, "dead_code_findings"),
            &attribution,
            "dead_code",
        ),
        audit_category_row(
            "Complexity",
            &summary,
            "complexity_skipped",
            &num(&summary, "complexity_findings"),
            &attribution,
            "complexity",
        ),
        audit_category_row(
            "Duplication",
            &summary,
            "duplication_skipped",
            &duplication_findings(env, &summary),
            &attribution,
            "duplication",
        ),
        audit_category_row(
            "Styling",
            &summary,
            "complexity_skipped",
            &styling_count,
            &attribution,
            "styling",
        ),
    ]
    .join("\n");

    let comments = invalid_comment_sections(env, &mut rows);

    let mut out = format!(
        "## Fallow audit report\n\n> {}, {}\n\n| Category | Findings | Introduced | Inherited |\n|:---------|---------:|-----------:|----------:|\n{rows}\n\n",
        audit_verdict_label(verdict),
        plural_n(u(env, "changed_files_count") as usize, "changed file"),
    );
    out.push_str(&audit_worsened_note(env, &attribution));
    if !dead_rows.is_empty() {
        let rows = dead_rows
            .iter()
            .take(10)
            .map(|row| {
                format!(
                    "| {} | {} | {} | {} | {} |",
                    row.kind, row.location, row.item, row.status, row.severity,
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let tail = if dead_rows.len() > 10 {
            format!(
                "\n\n> {} more dead-code findings in the full audit report",
                dead_rows.len() - 10
            )
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "### Dead Code\n\n| Type | Location | Item | Status | Rule severity |\n|:-----|:---------|:-----|:-------|:--------------|\n{rows}{tail}\n\n"
        );
    }
    out.push_str(&audit_complexity_section(env));
    out.push_str(&audit_duplication_section(env));
    out.push_str(&comments);
    out.push_str(&audit_styling_section(env));
    out.push_str(&audit_diff_risk_section(env));
    out.push_str(&audit_approved_changes_section(env));
    out.push_str(match s(&attribution, "gate") {
        "all" => "*Audit gate: all. Every finding in changed files affects the verdict.*",
        "new-only" if worsened_gates(env) => {
            "*Audit gate: new-only, worsened: error. Inherited findings that got worse fail the verdict like introduced findings. Other inherited findings do not fail the verdict.*"
        }
        "new-only" => {
            "*Audit gate: new-only. Inherited findings are reported but do not fail the verdict.*"
        }
        _ => "*Audit gate: unknown. New-versus-inherited attribution is unavailable.*",
    });
    out
}

fn audit_approved_changes_section(env: &Value) -> String {
    let approved: Vec<fallow_output::ApprovedRuleChange> = env
        .get("diff_risk")
        .and_then(|section| section.get("approved_changes"))
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let md = fallow_output::build_approved_rule_changes_markdown(&approved);
    if md.is_empty() {
        String::new()
    } else {
        format!("{md}\n")
    }
}

fn invalid_comment_sections(env: &Value, rows: &mut String) -> String {
    let mut comments = String::new();
    for (name, section, key, prefix) in [
        (
            "Invalid suppression markers",
            "duplication",
            "range_marker_problems",
            "invalid_suppression_marker",
        ),
        (
            "Invalid threshold overrides",
            "complexity",
            "threshold_findings",
            "invalid_threshold_override",
        ),
    ] {
        let total = u(&env["summary"], &format!("{prefix}_findings"));
        if total == 0 {
            continue;
        }
        let _ = write!(
            rows,
            "\n| {name} | {total} | {} | {} |",
            u(&env["attribution"], &format!("{prefix}_introduced")),
            u(&env["attribution"], &format!("{prefix}_inherited"))
        );
        let findings = sorted_audit_findings(env, &env[section], key);
        if findings.is_empty() {
            continue;
        }
        let _ = writeln!(
            comments,
            "### {name}\n\n| Location | Problem | Status | Rule severity |\n|:---------|:--------|:-------|:--------------|"
        );
        for row in findings {
            let _ = writeln!(
                comments,
                "| {} | {} | {} | {} |",
                path_line(row),
                code_cell(row, "problem"),
                introduced_label(row),
                audit_rule_severity(row)
            );
        }
        comments.push('\n');
    }
    comments
}
