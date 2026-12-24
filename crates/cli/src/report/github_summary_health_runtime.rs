//! The `health` step summary of a run with runtime coverage rows.

use super::*;

pub(super) fn has_runtime_rows(runtime: &Value) -> bool {
    ["findings", "hot_paths"]
        .iter()
        .any(|key| arr(runtime, key).next().is_some())
}

pub(super) fn render_health_with_runtime(env: &Value, complex: usize) -> String {
    let runtime = env.get("runtime_coverage").cloned().unwrap_or(Value::Null);
    let prod_findings: Vec<&Value> = arr(&runtime, "findings").collect();
    let hot_paths: Vec<&Value> = arr(&runtime, "hot_paths").collect();
    let prod = prod_findings.len();
    let hot = hot_paths.len();
    let mut out = String::from("## Fallow health report\n\n");
    if complex == 0 && prod == 0 {
        let above = remaining_functions_above(env);
        let failed = gate_failed_on_unlisted_finding(env);
        let headline = if failed && above > 0 {
            format!(
                "{above} function{} exceed{} thresholds",
                if above == 1 { "" } else { "s" },
                if above == 1 { "s" } else { "" },
            )
        } else if failed || arr(env, "threshold_findings").next().is_some() {
            "No complexity or runtime coverage findings".to_owned()
        } else {
            "No failing health findings".to_owned()
        };
        let _ = write!(out, "> [!NOTE]\n> **{headline}**\n\n");
    } else {
        let _ = write!(
            out,
            "> [!WARNING]\n> **{}**\n\n",
            prod_phrase(complex, prod),
        );
    }
    if complex > 0 {
        let findings: Vec<&Value> = arr(env, "findings").collect();
        let _ = write!(
            out,
            "### Complexity\n\n{COMPLEXITY_TABLE_HEADER}{}",
            complexity_rows(&findings, 25),
        );
        if complex > 25 {
            let _ = write!(
                out,
                "\n\n> {} more complexity findings - run `fallow health` locally for the full list",
                complex - 25,
            );
        }
    }
    if prod > 0 {
        if complex > 0 {
            out.push_str("\n\n");
        }
        out.push_str("### Runtime Coverage\n\n| File | Function | Verdict | Invocations | Confidence |\n|:-----|:---------|:--------|------------:|:-----------|\n");
        out.push_str(
            &prod_findings
                .iter()
                .take(25)
                .map(|finding| runtime_finding_row(finding))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if prod > 25 {
            let _ = write!(
                out,
                "\n\n> {} more runtime coverage findings - run `fallow health` locally for the full list",
                prod - 25,
            );
        }
    }
    if hot > 0 {
        if complex > 0 || prod > 0 {
            out.push_str("\n\n");
        }
        out.push_str("### Hot Paths\n\n| File | Function | Invocations | Percentile |\n|:-----|:---------|------------:|-----------:|\n");
        out.push_str(
            &hot_paths
                .iter()
                .take(10)
                .map(|path| {
                    format!(
                        "| {} | {} | {} | {} |",
                        path_line_cell(path),
                        code_cell(path, "function"),
                        num(path, "invocations"),
                        num(path, "percentile"),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if hot > 10 {
            let _ = write!(out, "\n\n> {} more hot paths in the full report", hot - 10);
        }
    }
    out.push_str(&health_runtime_footer(env, complex, prod, hot, &runtime));
    out
}
