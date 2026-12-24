//! Step summary of `fallow security`.

use fallow_output::left_out_matches_line;

use super::*;

#[must_use]
pub(super) fn render_security_summary(env: &Value) -> String {
    let findings: Vec<&Value> = arr(env, "security_findings").collect();
    let gate = env.get("gate").filter(|gate| !gate.is_null());
    let count = gate.map_or_else(
        || {
            env.get("summary")
                .and_then(|summary| summary.get("security_findings"))
                .and_then(Value::as_u64)
                .unwrap_or(findings.len() as u64) as usize
        },
        |gate| u(gate, "new_count") as usize,
    );
    let mut out = String::from("## Fallow security report\n\n");
    let left_out = env
        .get("matches_without_source_evidence")
        .or_else(|| env.get("summary")?.get("matches_without_source_evidence"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    if count > 0 {
        let _ = write!(
            out,
            "> [!WARNING]\n> **{} matched**",
            plural_n(count, "security candidate"),
        );
    } else if left_out > 0 {
        out.push_str("> [!NOTE]\n> **No security candidate with source evidence**");
    } else {
        out.push_str("> [!NOTE]\n> **No security candidates matched**");
    }
    if let Some(line) = left_out_matches_line(left_out, "`--candidates`") {
        let _ = write!(out, "\n\n{line}");
    }
    if let Some(gate) = gate {
        let _ = write!(
            out,
            "\n\nSecurity gate: `{}`, verdict: `{}`, matching candidates: **{}**.",
            s(gate, "mode"),
            s(gate, "verdict"),
            num(gate, "new_count"),
        );
    }
    if !findings.is_empty() {
        let rows = findings
            .iter()
            .take(15)
            .map(|finding| {
                format!(
                    "| {} | {} | {} | {} |",
                    path_line(finding),
                    markdown_table_text(s(finding, "kind")),
                    markdown_table_text(str_or(finding, "severity", "unknown")),
                    markdown_table_code_span(
                        finding
                            .get("candidate")
                            .and_then(|candidate| candidate.get("sink"))
                            .and_then(|sink| sink.get("callee"))
                            .and_then(Value::as_str)
                            .unwrap_or("-")
                    ),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let _ = write!(
            out,
            "\n\n| Location | Kind | Severity | Sink |\n|:---------|:-----|:---------|:-----|\n{rows}"
        );
        if findings.len() > 15 {
            let _ = write!(
                out,
                "\n\n> {} more candidates in the full report",
                findings.len() - 15,
            );
        }
    }
    out.push_str("\n\nTreat these as candidates for verification, not confirmed vulnerabilities.");
    out
}
