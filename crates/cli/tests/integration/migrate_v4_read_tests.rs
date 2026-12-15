use std::fs;
use std::path::Path;

use crate::common::run_fallow_raw_in_dir;

const COMPLEX: &str = "export function score(a: number, b: number, c: string): number {
  let total = 0;
  if (a > 1) { total += 1; } else if (a > 2) { total += 2; } else if (a > 3) { total += 3; }
  if (b > 1 && a < 5) { total += 4; } else if (b > 2 || a > 9) { total += 5; }
  if (c === 'x') { total += 6; } else if (c === 'y') { total += 7; } else if (c === 'z') { total += 8; }
  for (let i = 0; i < a; i++) { if (i % 2 === 0) { total += i; } else if (i % 3 === 0) { total -= i; } }
  while (total > 100) { if (total % 2) { total -= 3; } else { total -= 5; } }
  switch (c) { case 'a': total += 1; break; case 'b': total += 2; break; case 'c': total += 3; break; default: total += 4; }
  return total > 50 ? (total > 75 ? 3 : 2) : (total > 25 ? 1 : 0);
}
";

const CLONE: &str = "  const values = [];
  for (let index = 0; index < input.length; index++) {
    const item = input[index];
    if (item.enabled && item.count > 0) {
      values.push({ id: item.id, total: item.count * 2, label: item.name.trim() });
    }
  }
  values.sort((left, right) => left.total - right.total);
  return values.map((value) => value.label).join(', ');
";

fn project(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"read-v4","version":"1.0.0","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { score } from './complex';\nimport { first } from './one';\nimport { second } from './two';\nconsole.log(score(1, 2, 'x'), first([]), second([]));\n",
    )
    .unwrap();
    fs::write(root.join("src/complex.ts"), COMPLEX).unwrap();
    fs::write(
        root.join("src/one.ts"),
        format!(
            "export function first(input: any[]): string {{\n{CLONE}}}\nexport const unused = 1;\n"
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/two.ts"),
        format!("// fallow-ignore-next-line unused-export\nexport function second(input: any[]): string {{\n{CLONE}}}\n"),
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"baselines":{"deadCode":"base/dead.json","health":"base/health.json","dupes":"base/dupes.json"},"duplicates":{"minTokens":20,"minLines":3}}"#,
    )
    .unwrap();
    fs::write(
        root.join("plain.json"),
        r#"{"duplicates":{"minTokens":20,"minLines":3}}"#,
    )
    .unwrap();
}

fn fallow(root: &Path, args: &[&str]) -> (i32, serde_json::Value) {
    let mut all = vec!["--root", root.to_str().unwrap(), "--quiet"];
    all.extend_from_slice(args);
    let output = run_fallow_raw_in_dir(root, &all);
    let mut value: serde_json::Value =
        serde_json::from_str(&output.stdout).unwrap_or(serde_json::Value::Null);
    strip(&mut value);
    (output.code, value)
}

/// Remove the members that change on each run.
fn strip(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(fields) => {
            for key in [
                "elapsed_ms",
                "timestamp",
                "analysis_run_id",
                "duration_ms",
                "timings",
            ] {
                fields.remove(key);
            }
            fields.values_mut().for_each(strip);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
        _ => {}
    }
}

/// The reports of each baseline. The runs read the baselines from flags and
/// a config without v4 names, so only the baseline files differ.
fn reports(root: &Path) -> Vec<(i32, serde_json::Value)> {
    let plain = ["--config", "plain.json", "--format", "json"];
    let runs: [&[&str]; 5] = [
        &["dead-code", "--baseline", "base/dead.json"],
        &["health", "--baseline", "base/health.json"],
        &[
            "health",
            "--baseline-mode",
            "identity",
            "--baseline",
            "base/health.json",
        ],
        &["dupes", "--baseline", "base/dupes.json"],
        &[
            "dead-code",
            "--fail-on-regression",
            "--regression-baseline",
            "counts.json",
        ],
    ];
    runs.iter()
        .map(|run| {
            let mut args = run.to_vec();
            args.extend_from_slice(&plain);
            fallow(root, &args)
        })
        .collect()
}

#[test]
fn migrated_baselines_give_the_same_v3_reports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    fs::create_dir(root.join("base")).unwrap();
    for args in [
        &["dead-code", "--save-baseline", "base/dead.json"][..],
        &[
            "health",
            "--baseline-mode",
            "identity",
            "--save-baseline",
            "base/health.json",
        ],
        &["dupes", "--save-baseline", "base/dupes.json"],
        &["dead-code", "--save-regression-baseline", "counts.json"],
    ] {
        let mut all = args.to_vec();
        all.extend(["--config", "plain.json"]);
        fallow(root, &all);
    }
    // Make each baseline match fewer findings than the run reports.
    fs::write(root.join("src/three.ts"), "export const added = 2;\n").unwrap();
    let before = reports(root);
    let (_, saved) = fallow(
        root,
        &["dead-code", "--config", "plain.json", "--format", "json"],
    );
    assert!(
        saved["summary"]["stale_suppressions"].as_u64() > Some(0),
        "the fixture has a stale suppression: {saved}"
    );

    let (code, _) = fallow(
        root,
        &[
            "migrate",
            "v4",
            "--write",
            "--regression-baseline",
            "counts.json",
        ],
    );
    assert_eq!(code, 0);
    let dupes: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("base/dupes.json")).unwrap()).unwrap();
    assert_eq!(dupes["version"], 4);
    let counts: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("counts.json")).unwrap()).unwrap();
    assert_eq!(counts["schema_version"], 3);

    let after = reports(root);
    for (index, (old, new)) in before.iter().zip(&after).enumerate() {
        assert_eq!(old, new, "run {index}");
    }
}
