//! Complexity and graph rows of the audit section in the GitHub summary.

use super::*;

const SHOWN_FUNCTIONS: usize = 15;

/// The complex functions of the audit in display order.
///
/// Two findings of one function can have another status and rule severity. The
/// row has the status that matters most to the gate, and the severity of the
/// finding with that status. A new finding goes before an equal worsened one.
fn ranked_audit_functions(env: &Value, complexity: &Value) -> Vec<Value> {
    let priority =
        |it: &Value| audit_priority(env, audit_rule_severity(it), complexity_status_label(it));
    let mut findings = sorted_audit_findings(env, complexity, "findings");
    findings.sort_by_key(|it| {
        let (severity, status) = priority(it);
        (status, severity, complexity_status_label(it) != "new")
    });
    let grown: Vec<Value> = findings
        .iter()
        .copied()
        .filter(|it| crate::report::github::audit_growth(it).is_some())
        .cloned()
        .collect();
    let mut functions = fallow_output::json_function_rows(findings);
    functions.sort_by_key(priority);
    for function in functions.iter_mut().take(SHOWN_FUNCTIONS) {
        copy_growth(function, &grown);
    }
    functions
}

/// Copy the growth fields of another finding of the same function to its row.
fn copy_growth(function: &mut Value, grown: &[Value]) {
    if crate::report::github::audit_growth(function).is_some() {
        return;
    }
    let Some(source) = grown.iter().find(|it| {
        ["path", "name", "line", "col"]
            .into_iter()
            .all(|key| it.get(key) == function.get(key))
    }) else {
        return;
    };
    let Some(target) = function.as_object_mut() else {
        return;
    };
    for key in ["worsened_metrics", "anchor", "tolerance", "anchor_source"] {
        if let Some(value) = source.get(key) {
            target.insert(key.to_owned(), value.clone());
        }
    }
}

pub(super) fn audit_complexity_section(env: &Value) -> String {
    let complexity = env.get("complexity").cloned().unwrap_or(Value::Null);
    let functions = ranked_audit_functions(env, &complexity);
    if functions.is_empty() {
        return String::new();
    }
    let budgets = functions
        .iter()
        .take(SHOWN_FUNCTIONS)
        .any(|it| it.get("anchor_source").is_some());
    let rows = functions
        .iter()
        .take(SHOWN_FUNCTIONS)
        .map(|it| {
            format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {}{} |",
                path_line_cell(it),
                code_cell(it, "name"),
                complexity_status_label(it),
                audit_rule_severity(it),
                markdown_table_text(str_or(it, "severity", "moderate")),
                metric_cell(it, "cyclomatic", &["cyclomatic", "both", "all"]),
                metric_cell(it, "cognitive", &["cognitive", "both", "all"]),
                markdown_table_text(str_or(it, "coverage_tier", "-")),
                crap_cell(it),
                if budgets {
                    format!(
                        " | {}",
                        crate::report::github::audit_growth(it).unwrap_or_default()
                    )
                } else {
                    String::new()
                },
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let tail = if functions.len() > SHOWN_FUNCTIONS {
        format!(
            "\n\n> {} more complex functions in the full audit report",
            functions.len() - SHOWN_FUNCTIONS,
        )
    } else {
        String::new()
    };
    let (heading, divider) = if budgets {
        (" Growth |", ":-------|")
    } else {
        ("", "")
    };
    format!(
        "### Complexity\n\n| File | Function | Status | Rule severity | Complexity band | Cyclomatic | Cognitive | Coverage | CRAP |{heading}\n|:-----|:---------|:-------|:--------------|:----------------|:-----------|:----------|:---------|:-----|{divider}\n{rows}{tail}\n\nA bold value exceeds its threshold.{}\n\n",
        audit_coverage_model_note(&complexity),
    )
}

/// Unlisted dependencies, duplicate exports,
/// circular dependencies, re-export cycles.
pub(super) fn audit_rows_graph(dead_code: &Value, rows: &mut Vec<AuditRow>) {
    for it in arr(dead_code, "unlisted_dependencies") {
        rows.push(audit_row(
            "Unlisted dependency",
            first_import_site(it),
            code_cell(it, "package_name"),
            it,
        ));
    }
    for it in arr(dead_code, "unlisted_binaries") {
        let site = arr(it, "used_in").next().map_or_else(String::new, |site| {
            markdown_table_code_span(&format!(
                "{}:{}",
                display_summary_path(s(site, "path")),
                num(site, "line"),
            ))
        });
        rows.push(audit_row(
            "Unlisted binary",
            site,
            code_cell(it, "binary_name"),
            it,
        ));
    }
    for it in arr(dead_code, "duplicate_exports") {
        let location = arr(it, "locations")
            .take(3)
            .map(|loc| {
                markdown_table_code_span(&format!(
                    "{}:{}",
                    display_summary_path(s(loc, "path")),
                    num(loc, "line")
                ))
            })
            .collect::<Vec<_>>()
            .join(", ");
        rows.push(audit_row(
            "Duplicate export",
            location,
            code_cell(it, "export_name"),
            it,
        ));
    }
    for it in arr(dead_code, "circular_dependencies") {
        let location = arr(it, "files")
            .filter_map(Value::as_str)
            .map(|file| markdown_table_code_span(&display_summary_path(file)))
            .collect::<Vec<_>>()
            .join(" -> ");
        rows.push(audit_row(
            "Circular dependency",
            location,
            "cycle".to_owned(),
            it,
        ));
    }
    for it in arr(dead_code, "re_export_cycles") {
        let location = arr(it, "files")
            .filter_map(Value::as_str)
            .map(|file| markdown_table_code_span(&display_summary_path(file)))
            .collect::<Vec<_>>()
            .join(" <-> ");
        rows.push(audit_row(
            "Re-export cycle",
            location,
            markdown_table_text(str_or(it, "kind", "cycle")),
            it,
        ));
    }
    for it in arr(dead_code, "package_cycles") {
        let location = arr(it, "packages")
            .filter_map(Value::as_str)
            .map(markdown_table_code_span)
            .collect::<Vec<_>>()
            .join(" -> ");
        let detail = if it.get("group_truncated").and_then(Value::as_bool) == Some(true) {
            format!(
                "cycle ({})",
                fallow_types::results::PackageCycle::GROUP_TRUNCATED_NOTE
            )
        } else {
            "cycle".to_owned()
        };
        rows.push(audit_row("Package cycle", location, detail, it));
    }
}

/// RSC/Next.js kinds, including unused server
/// actions between misplaced directives and route collisions.
pub(super) fn audit_rows_frameworks(dead_code: &Value, rows: &mut Vec<AuditRow>) {
    for it in arr(dead_code, "invalid_client_exports") {
        rows.push(audit_row(
            "Invalid client export",
            rel_path_line_cell(it, "path"),
            format!(
                "{} in {}",
                code_cell(it, "export_name"),
                markdown_table_code_span(&format!("\"{}\"", s(it, "directive")))
            ),
            it,
        ));
    }
    for it in arr(dead_code, "mixed_client_server_barrels") {
        rows.push(audit_row(
            "Mixed client/server barrel",
            rel_path_line_cell(it, "path"),
            format!(
                "{} + {}",
                path_cell(it, "client_origin"),
                path_cell(it, "server_origin")
            ),
            it,
        ));
    }
    for it in arr(dead_code, "misplaced_directives") {
        rows.push(audit_row(
            "Misplaced directive",
            rel_path_line_cell(it, "path"),
            markdown_table_code_span(&format!("\"{}\"", s(it, "directive"))),
            it,
        ));
    }
    for it in arr(dead_code, "unused_server_actions") {
        rows.push(audit_row(
            "Unused server action",
            path_line(it),
            code_cell(it, "action_name"),
            it,
        ));
    }
    for it in arr(dead_code, "route_collisions") {
        rows.push(audit_row(
            "Route collision",
            path_cell(it, "path"),
            code_cell(it, "url"),
            it,
        ));
    }
    for it in arr(dead_code, "dynamic_segment_name_conflicts") {
        rows.push(audit_row(
            "Dynamic segment conflict",
            path_cell(it, "path"),
            markdown_table_code_span(&plain_join(it, "conflicting_segments", ", ")),
            it,
        ));
    }
}

/// The instance that a clone row of the audit points at: the first instance
/// that holds an added line, the new copy, or else the first instance.
pub(super) fn clone_row_anchor<'a>(instances: &[&'a Value]) -> Option<&'a Value> {
    instances
        .iter()
        .find(|instance| instance.get("added").and_then(Value::as_bool) == Some(true))
        .or_else(|| instances.first())
        .copied()
}

std::thread_local! {
    static ACTIVE_SUMMARY_PATH_PREFIX: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
}

/// Scope a normalized `--report-path-prefix` for all visible summary path
/// labels rendered within `f`.
pub(super) fn with_summary_path_prefix<R>(prefix: &str, f: impl FnOnce() -> R) -> R {
    struct Guard(String);
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE_SUMMARY_PATH_PREFIX.with(|cell| {
                *cell.borrow_mut() = std::mem::take(&mut self.0);
            });
        }
    }

    let normalized = prefix.replace('\\', "/");
    let trimmed = normalized.trim_matches('/').to_owned();
    let previous =
        ACTIVE_SUMMARY_PATH_PREFIX.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), trimmed));
    let _guard = Guard(previous);
    f()
}

/// Normalize a report path for GitHub summary output: strip roots and UNC
/// authorities from absolute paths before keeping at most three trailing
/// segments, normalize relative separators to `/`, and prepend `prefix` once
/// to project-relative paths.
pub(super) fn display_summary_path_with_prefix(path: &str, prefix: &str) -> String {
    let Some(remainder) = strip_absolute_prefix(path) else {
        let normalized = path.replace('\\', "/");
        let trimmed_prefix = prefix.trim_matches('/');
        if normalized.is_empty() || trimmed_prefix.is_empty() {
            return normalized;
        }
        return fallow_output::apply_path_prefix(trimmed_prefix, &normalized);
    };
    let segments: Vec<&str> = remainder
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() > 3 {
        segments[segments.len() - 3..].join("/")
    } else {
        segments.join("/")
    }
}

/// Normalize a report path using the active scoped summary path prefix.
pub(super) fn display_summary_path(path: &str) -> String {
    ACTIVE_SUMMARY_PATH_PREFIX.with(|cell| display_summary_path_with_prefix(path, &cell.borrow()))
}

fn strip_unc_authority(after: &str) -> &str {
    let rest = after.trim_start_matches(['/', '\\']);
    let after_server = rest
        .find(['/', '\\'])
        .map_or("", |i| rest[i..].trim_start_matches(['/', '\\']));
    after_server
        .find(['/', '\\'])
        .map_or("", |i| after_server[i..].trim_start_matches(['/', '\\']))
}

fn strip_absolute_prefix(path: &str) -> Option<&str> {
    let has_drive = |p: &str| {
        let b = p.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };
    if let Some(verbatim) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
    {
        if let Some(unc) = verbatim
            .strip_prefix("UNC\\")
            .or_else(|| verbatim.strip_prefix("UNC/"))
            .or_else(|| verbatim.strip_prefix("unc\\"))
            .or_else(|| verbatim.strip_prefix("unc/"))
        {
            return Some(strip_unc_authority(unc));
        }
        return Some(if has_drive(verbatim) {
            &verbatim[2..]
        } else {
            verbatim
        });
    }
    if let Some(unc) = path
        .strip_prefix(r"\\")
        .or_else(|| path.strip_prefix("//"))
        .filter(|rest| !rest.starts_with(['/', '\\']))
    {
        return Some(strip_unc_authority(unc));
    }
    if has_drive(path) {
        return Some(&path[2..]);
    }
    (path.starts_with('/') || path.starts_with('\\')).then_some(path)
}
