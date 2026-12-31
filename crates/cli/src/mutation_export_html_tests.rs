use serde_json::{Value, json};

use super::render;

const HOSTILE: &str =
    "</style></title><script>alert(1)</script><img src=x onerror='a()'>\"&\u{202e}";

fn mutant(status: &str, line: usize, columns: (usize, usize), replacement: &str) -> Value {
    json!({
        "id": format!("{status}-{line}"), "mutatorName": "arithmetic", "status": status,
        "location": {
            "start": { "line": line, "column": columns.0 },
            "end": { "line": line, "column": columns.1 },
        },
        "replacement": replacement,
    })
}

fn document(source: &str, mutants: &[Value], completion: &Value) -> Value {
    json!({
        "files": { "src/a.ts": { "source": source, "mutants": mutants } },
        "framework": { "name": "fallow", "version": "1.0.0" },
        "config": { "completion": completion },
    })
}

fn complete() -> Value {
    json!({ "status": "complete", "reasons": [] })
}

#[test]
fn both_scores_use_their_documented_formula() {
    let mutants: Vec<Value> = [
        "Killed",
        "Timeout",
        "Survived",
        "NoCoverage",
        "CompileError",
        "RuntimeError",
        "Pending",
        "Ignored",
    ]
    .iter()
    .map(|status| mutant(status, 1, (3, 4), "-"))
    .collect();
    let html = render(&document("a + b", &mutants, &complete()));
    assert!(html.contains("<dd class=\"score\">66.7%</dd>\n<dd>2 of 3 mutants detected</dd>"));
    assert!(html.contains("<dd class=\"score\">50.0%</dd>\n<dd>2 of 4 mutants detected</dd>"));
    assert_eq!(html.matches("<li class=\"s-").count(), 8);
    assert!(!html.contains("class=\"notice\""));
}

#[test]
fn a_report_with_no_scored_mutant_has_no_score() {
    let html = render(&document(
        "a + b",
        &[mutant("Pending", 1, (3, 4), "-")],
        &complete(),
    ));
    assert_eq!(
        html.matches("<dd class=\"score\">Not scored</dd>").count(),
        2
    );
}

#[test]
fn a_partial_run_shows_its_reasons_before_the_scores() {
    let completion = json!({ "status": "partial", "reasons": ["time-budget", "<b>"] });
    let html = render(&document("a", &[], &completion));
    let notice = html.find("Partial run</h2>").expect("the caveat");
    assert!(notice < html.find("Score of tested mutants").expect("the scores"));
    assert!(html.contains("<code>time-budget</code>, <code>&lt;b&gt;</code>"));
}

#[test]
fn project_text_never_becomes_markup() {
    let source = format!("{HOSTILE} + b");
    let width = HOSTILE.encode_utf16().count();
    let mut hostile = mutant("Killed", 1, (1, width + 1), HOSTILE);
    for key in ["id", "mutatorName", "statusReason"] {
        hostile[key] = json!(HOSTILE);
    }
    hostile["killedBy"] = json!([HOSTILE]);
    let mut document = document(
        &source,
        &[],
        &json!({ "status": "partial", "reasons": [HOSTILE] }),
    );
    document["files"] = json!({ HOSTILE: { "source": source, "mutants": [hostile] } });
    document["framework"]["version"] = json!(HOSTILE);
    let html = render(&document);
    for markup in ["<script", "<img", "'a()'", "\u{202e}"] {
        assert!(!html.contains(markup), "{markup}");
    }
    assert_eq!(html.matches("</style>").count(), 1);
    assert_eq!(html.matches("&lt;script&gt;alert(1)").count(), 9);
}

#[test]
fn a_change_shows_whole_lines_after_wide_characters() {
    let source = "x\r\n/* \u{e9}\u{1f600} */ a + b;\r\ny";
    let html = render(&document(
        source,
        &[mutant("Survived", 2, (13, 14), "-\n-")],
        &complete(),
    ));
    let sign = |sign| {
        format!("<span class=\"line\"><span class=\"sign\" aria-hidden=\"true\">{sign}</span>")
    };
    assert!(html.contains(&format!(
        "{}/* \u{e9}\u{1f600} */ a <b>+</b> b;</span></del>",
        sign('-')
    )));
    assert!(html.contains(&format!(
        "{plus}/* \u{e9}\u{1f600} */ a <b>-</b></span>{plus}<b>-</b> b;</span></ins>",
        plus = sign('+')
    )));
}

#[test]
fn an_excerpt_breaks_lines_as_the_locations_do() {
    for line_break in ["\r", "\n", "\r\n", "\u{2028}", "\u{2029}"] {
        let source = format!("before{line_break}a + b;{line_break}after");
        let mut change = mutant("Survived", 2, (3, 4), "-");
        let html = render(&document(&source, &[change.clone()], &complete()));
        assert!(
            html.contains("</span>a <b>+</b> b;</span></del>"),
            "{line_break:?}"
        );

        change["location"]["end"] = json!({ "line": 3, "column": 1 });
        let html = render(&document(&source, &[change], &complete()));
        assert!(
            html.contains("a <b>+ b;</b></span><span class=\"line\"><span class=\"sign\" aria-hidden=\"true\">-</span><b></b>after</span></del>"),
            "{line_break:?}"
        );
    }
}

#[test]
fn a_minified_line_and_a_long_replacement_are_cut() {
    let source = format!("{}+{}", "a".repeat(100_000), "b".repeat(100_000));
    let long = "c\n".repeat(50_000);
    let html = render(&document(
        &source,
        &[mutant("Survived", 1, (100_001, 100_002), &long)],
        &complete(),
    ));
    assert!(html.contains(&format!(
        "\u{2026}{}<b>+</b>{}\u{2026}",
        "a".repeat(160),
        "b".repeat(160)
    )));
    assert!(html.len() < 20_000, "{}", html.len());
}
