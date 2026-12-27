use crate::common::{CommandOutput, parse_json, run_fallow_in_root};
use tempfile::tempdir;

fn run_gapped_functions(format: &str) -> CommandOutput {
    let dir = tempdir().expect("temp dir");
    let shared_prefix = "export function calculate(input: number): number {\n  const doubled = input * 2;\n  const normalized = doubled + input;\n";
    let shared_suffix = "\n  const bounded = Math.max(adjusted, 0);\n  const rounded = Math.round(bounded);\n  const weighted = rounded * normalized;\n  const clamped = Math.min(weighted, 1000);\n  const staged = clamped + doubled;\n  const balanced = staged - input;\n  const projected = balanced * 2;\n  const limited = Math.min(projected, 2000);\n  const restored = limited + normalized;\n  const checked = Math.max(restored, doubled);\n  const combined = checked + bounded;\n  const smoothed = Math.round(combined / 2);\n  const finalized = smoothed + staged;\n  return finalized + normalized;\n}\n";
    let first = format!("{shared_prefix}  const adjusted = normalized + 2;{shared_suffix}");
    let second = format!(
        "{shared_prefix}  const offset = normalized > 10 ? 3 : 2;\n  const adjusted = normalized + offset;{shared_suffix}"
    );
    std::fs::write(dir.path().join("a.ts"), first).expect("write first");
    std::fs::write(dir.path().join("b.ts"), second).expect("write second");

    run_fallow_in_root(
        "duplication",
        dir.path(),
        &[
            "--near",
            "--min-tokens",
            "130",
            "--threshold",
            "0",
            "--min-lines",
            "3",
            "--format",
            format,
            "--quiet",
            "--no-cache",
        ],
    )
}

#[test]
fn duplication_near_reports_gapped_function_similarity() {
    let output = run_gapped_functions("json");
    let json = parse_json(&output);

    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(json["findings"], serde_json::json!([]));
    assert_eq!(json["summary"]["by_rule"], serde_json::json!({}));
    assert_eq!(json["stats"]["clone_groups"], 0);
    assert_eq!(json["stats"]["duplication_percentage"], 0.0);
    assert!(json["near_clone_groups"].as_array().is_some_and(|groups| {
        groups
            .iter()
            .any(|group| group["similarity"].as_f64().is_some())
    }));
}

#[test]
fn markdown_lists_a_near_match() {
    let output = run_gapped_functions("markdown");
    assert_eq!(output.code, 0, "{}", output.stderr);
    let md = output.stdout;
    assert!(md.starts_with("## Fallow: 1 near match found\n"), "{md}");
    assert!(md.contains("### Near matches\n"), "{md}");
    assert!(md.contains("`a.ts:1-"), "{md}");
    assert!(md.contains("`b.ts:1-"), "{md}");
}
