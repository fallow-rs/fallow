//! Behavior tests for the first and last token of a reported clone.

use super::*;
use crate::discover::FileId;

/// Twelve CSS rules. Rule 5 ends with `last5` instead of `display: block;`.
fn css_rules(last5: &str) -> String {
    use std::fmt::Write as _;
    let mut css = String::new();
    for i in 0..12 {
        let last = if i == 5 { last5 } else { "display: block;" };
        let _ = write!(
            css,
            ".c{i} {{\n  margin: {i}px;\n  padding: 4px 8px;\n  color: #333;\n  {last}\n}}\n"
        );
    }
    css
}

fn line_ranges(dir: &std::path::Path, files: &[(&str, String)]) -> Vec<Vec<String>> {
    let discovered: Vec<DiscoveredFile> = files
        .iter()
        .enumerate()
        .map(|(index, (name, content))| {
            let path = dir.join(name);
            std::fs::write(&path, content).expect("write fixture file");
            DiscoveredFile {
                id: FileId(u32::try_from(index).expect("small index")),
                path,
                size_bytes: content.len() as u64,
            }
        })
        .collect();
    let report = find_duplication(dir, &discovered, &DuplicationConfig::default());
    let mut groups: Vec<Vec<String>> = report
        .clone_groups
        .iter()
        .map(|group| {
            let mut instances: Vec<String> = group
                .instances
                .iter()
                .map(|instance| {
                    let file = instance.file.strip_prefix(dir).unwrap_or(&instance.file);
                    format!(
                        "{}:{}-{}",
                        file.to_string_lossy(),
                        instance.start_line,
                        instance.end_line
                    )
                })
                .collect();
            instances.sort();
            instances
        })
        .collect();
    groups.sort();
    groups
}

fn repeated_objects(next: &str) -> Vec<Vec<String>> {
    let dir = tempfile::tempdir().expect("temp dir");
    let object = r#"  {
    kind: "posted", rate: 12, codes: ["a", "b", "c", "d"],
    limit: { low: 1, high: 200, step: 5 },
    label: "first", retry: { count: 3, delay: 500 },
    target: { host: "local", port: 8080, path: "/v1" },
    notify: ["mail", "chat", "phone"], active: true,
    owner: { name: "ops", team: "billing", region: "eu" },
  },
"#;
    let list = format!("export const list = [\n{object}{object}  {next},\n];\n");
    line_ranges(dir.path(), &[("list.js", list)])
}

#[test]
fn two_equal_objects_in_a_row_are_a_clone() {
    assert_eq!(
        repeated_objects(r#"{ kind: "other" }"#),
        [["list.js:10-17", "list.js:2-9"]]
    );
}

#[test]
fn two_equal_objects_before_null_do_not_change() {
    assert_eq!(repeated_objects("null"), [["list.js:10-17", "list.js:2-9"]]);
}

#[test]
fn consecutive_statement_blocks_have_one_group_when_the_next_block_starts_the_same() {
    let dir = tempfile::tempdir().expect("temp dir");
    let prefix = "send(first, 1, true);\nsend(second, 2, true);\nsend(third, 3, true);\n";
    let block = format!(
        "{prefix}send(fourth, 4, true);\nsend(fifth, 5, true);\nsend(sixth, 6, true);\nsend(last, 7, true);\n"
    );
    let source = format!("setup();\n{block}{block}{prefix}done();\n");
    let groups = line_ranges(dir.path(), &[("a.js", source)]);
    assert_eq!(groups, [["a.js:2-8", "a.js:9-15"]]);
}

#[test]
fn css_clone_does_not_start_on_the_semicolon_of_a_different_declaration() {
    let dir = tempfile::tempdir().expect("temp dir");
    let groups = line_ranges(
        dir.path(),
        &[
            ("a.css", css_rules("text-wrap: balance;")),
            ("b.css", css_rules("max-width: 30ch;")),
        ],
    );

    assert_eq!(
        groups,
        vec![
            vec!["a.css:1-34".to_string(), "b.css:1-34".to_string()],
            vec!["a.css:36-72".to_string(), "b.css:36-72".to_string()],
        ]
    );
}

/// The same function after a variable whose type annotation differs.
fn typed_variable_then_function(annotation: &str) -> String {
    format!(
        "let value: {annotation};
export function total(items: number[]): number {{
  let sum = 0;
  for (const item of items) {{
    if (item > 10) {{
      sum += item * 2;
    }} else {{
      sum -= item;
    }}
  }}
  return sum;
}}
"
    )
}

#[test]
fn clone_does_not_start_on_a_variable_with_a_different_type_annotation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let groups = line_ranges(
        dir.path(),
        &[
            ("a.ts", typed_variable_then_function("Alpha<One>")),
            ("b.ts", typed_variable_then_function("Beta<Two>")),
        ],
    );

    assert_eq!(
        groups,
        vec![vec!["a.ts:2-12".to_string(), "b.ts:2-12".to_string()]]
    );
}

#[test]
fn functions_differing_only_in_regex_literal_are_not_clones() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&src_dir).expect("create src dir");

    let make_fn = |regex: &str| {
        format!(
            "export function validate(input: string): string {{\n\
             \tconst trimmed = input.trim();\n\
             \tif (!{regex}.test(trimmed)) {{\n\
             \t\treturn \"\";\n\
             \t}}\n\
             \treturn trimmed.toLowerCase();\n\
             }}\n"
        )
    };

    let write_pair = |prefix: &str, left: &str, right: &str| -> Vec<DiscoveredFile> {
        [
            (0, format!("{prefix}-a.ts"), left),
            (1, format!("{prefix}-b.ts"), right),
        ]
        .into_iter()
        .map(|(id, name, content)| {
            let path = src_dir.join(name);
            std::fs::write(&path, content).expect("write fixture");
            DiscoveredFile {
                id: FileId(id),
                path,
                size_bytes: content.len() as u64,
            }
        })
        .collect()
    };

    let diff_pattern = write_pair("pattern", &make_fn("/^[a-z]+$/"), &make_fn("/^[0-9]+$/"));
    let diff_flags = write_pair("flags", &make_fn("/^foo/g"), &make_fn("/^foo/i"));
    let same_reordered_flags = write_pair("same", &make_fn("/^foo/gi"), &make_fn("/^foo/ig"));

    for mode in [
        DetectionMode::Exact,
        DetectionMode::Structural,
        DetectionMode::Loose,
    ] {
        let config = DuplicationConfig {
            mode,
            min_tokens: 20,
            min_lines: 4,
            ..DuplicationConfig::default()
        };

        let pattern_report = find_duplication(dir.path(), &diff_pattern, &config);
        assert!(
            pattern_report.clone_groups.is_empty(),
            "mode {mode:?} must not match functions with different regex patterns"
        );

        let flags_report = find_duplication(dir.path(), &diff_flags, &config);
        assert!(
            flags_report.clone_groups.is_empty(),
            "mode {mode:?} must not match functions with different regex flags"
        );

        let same_report = find_duplication(dir.path(), &same_reordered_flags, &config);
        assert_eq!(
            same_report.clone_groups.len(),
            1,
            "mode {mode:?} must still match functions with equivalent regex pattern and flags"
        );
    }

    // Clone fingerprints use strict token hashes, so clones containing different
    // regex literals receive distinct `dup:` fingerprints.
    let fp_a = find_duplication(
        dir.path(),
        &write_pair("fp-a", &make_fn("/^[a-z]+$/"), &make_fn("/^[a-z]+$/")),
        &DuplicationConfig {
            min_tokens: 20,
            min_lines: 4,
            ..DuplicationConfig::default()
        },
    );
    let fp_b = find_duplication(
        dir.path(),
        &write_pair("fp-b", &make_fn("/^[0-9]+$/"), &make_fn("/^[0-9]+$/")),
        &DuplicationConfig {
            min_tokens: 20,
            min_lines: 4,
            ..DuplicationConfig::default()
        },
    );
    assert_eq!(fp_a.clone_groups.len(), 1);
    assert_eq!(fp_b.clone_groups.len(), 1);
    assert_ne!(
        clone_fingerprint(&fp_a.clone_groups[0].instances),
        clone_fingerprint(&fp_b.clone_groups[0].instances),
        "clone groups with different regex literals must have distinct fingerprints"
    );
}

#[test]
fn copied_function_includes_closing_brace_and_last_line() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = "\
export function total(items) {
  let sum = 0;
  for (const item of items) {
    const price = item.price * item.quantity;
    const discount = price * item.rate;
    sum += price - discount;
    log(item.name, price, discount);
  }
  return round(sum, 2);
}
";
    let discovered: Vec<DiscoveredFile> = ["a.js", "b.js"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let path = dir.path().join(name);
            std::fs::write(&path, source).expect("write fixture file");
            DiscoveredFile {
                id: FileId(u32::try_from(index).expect("small index")),
                path,
                size_bytes: source.len() as u64,
            }
        })
        .collect();
    let config = DuplicationConfig {
        min_lines: 10,
        ..DuplicationConfig::default()
    };
    let report = find_duplication(dir.path(), &discovered, &config);
    assert_eq!(report.clone_groups.len(), 1);
    let group = &report.clone_groups[0];
    assert_eq!(group.line_count, 10);
    for instance in &group.instances {
        assert_eq!(instance.start_line, 1);
        assert_eq!(instance.end_line, 10);
        assert!(
            instance.fragment.trim_end().ends_with('}'),
            "expected closing brace in fragment: {:?}",
            instance.fragment
        );
    }
}

#[test]
fn clone_inside_function_body_does_not_include_enclosing_closing_brace() {
    let dir = tempfile::tempdir().expect("temp dir");
    let make_file = |header: &str| {
        format!(
            "\
{header}
  let sum = 0;
  for (const item of items) {{
    const price = item.price * item.quantity;
    const discount = price * item.rate;
    sum += price - discount;
    log(item.name, price, discount);
  }}
  return round(sum, 2);
}}
"
        )
    };
    let groups = line_ranges(
        dir.path(),
        &[
            ("a.js", make_file("export function first(items) {")),
            (
                "b.js",
                make_file("export async function second(items, extra) {"),
            ),
        ],
    );
    assert_eq!(
        groups,
        vec![vec!["a.js:2-9".to_string(), "b.js:2-9".to_string()]]
    );
}

#[test]
fn asymmetric_trailing_statement_does_not_extend_only_one_instance() {
    let dir = tempfile::tempdir().expect("temp dir");
    let short = "\
export function total(items) {
  let sum = 0;
  for (const item of items) {
    const price = item.price * item.quantity;
    const discount = price * item.rate;
    sum += price - discount;
    log(item.name, price, discount);
  }
  return round(sum, 2);
}
";
    let long = "\
export function total(items) {
  let sum = 0;
  for (const item of items) {
    const price = item.price * item.quantity;
    const discount = price * item.rate;
    sum += price - discount;
    log(item.name, price, discount);
  }
  return round(sum, 2);
  console.log(sum);
}
";
    let groups = line_ranges(
        dir.path(),
        &[("a.js", short.to_owned()), ("b.js", long.to_owned())],
    );
    assert_eq!(
        groups,
        vec![vec!["a.js:1-9".to_string(), "b.js:1-9".to_string()]]
    );
}

#[test]
fn nested_copied_functions_include_all_closing_braces() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = "\
export function outer(items) {
  return function inner(multiplier) {
    let sum = 0;
    for (const item of items) {
      const price = item.price * item.quantity * multiplier;
      const discount = price * item.rate;
      sum += price - discount;
      log(item.name, price, discount);
    }
    return round(sum, 2);
  };
}
";
    let groups = line_ranges(
        dir.path(),
        &[("a.js", source.to_owned()), ("b.js", source.to_owned())],
    );
    assert_eq!(
        groups,
        vec![vec!["a.js:1-12".to_string(), "b.js:1-12".to_string()]]
    );
}

#[test]
fn adjacent_functions_sharing_brace_line_are_kept_as_separate_instances() {
    let dir = tempfile::tempdir().expect("temp dir");
    let object_methods = "\
export const handlers = {
  a(item) {
    let sum = 0;
    for (const part of item.parts) {
      const price = part.price * part.quantity;
      const discount = price * part.rate;
      sum += price - discount;
      log(part.name, price, discount);
    }
    return round(sum, 2);
  }, b(item) {
    let sum = 0;
    for (const part of item.parts) {
      const price = part.price * part.quantity;
      const discount = price * part.rate;
      sum += price - discount;
      log(part.name, price, discount);
    }
    return round(sum, 2);
  },
};
";
    let method_groups = line_ranges(dir.path(), &[("methods.js", object_methods.to_owned())]);
    assert_eq!(
        method_groups,
        vec![vec![
            "methods.js:11-20".to_string(),
            "methods.js:2-11".to_string()
        ]]
    );

    let arrow_array = "\
export const handlers = [
  (item) => {
    let sum = 0;
    for (const part of item.parts) {
      const price = part.price * part.quantity;
      const discount = price * part.rate;
      sum += price - discount;
      log(part.name, price, discount);
    }
    return round(sum, 2);
  }, (item) => {
    let sum = 0;
    for (const part of item.parts) {
      const price = part.price * part.quantity;
      const discount = price * part.rate;
      sum += price - discount;
      log(part.name, price, discount);
    }
    return round(sum, 2);
  },
];
";
    let arrow_groups = line_ranges(dir.path(), &[("arrows.js", arrow_array.to_owned())]);
    assert_eq!(
        arrow_groups,
        vec![vec![
            "arrows.js:11-20".to_string(),
            "arrows.js:2-11".to_string()
        ]]
    );
}

#[test]
fn pre_extension_baseline_suppresses_extended_function_clone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = "\
export function total(items) {
  let sum = 0;
  for (const item of items) {
    const price = item.price * item.quantity;
    const discount = price * item.rate;
    sum += price - discount;
    log(item.name, price, discount);
  }
  return round(sum, 2);
}
";
    // Pre-extension token range ends at the closing `)` of `round(sum, 2)` on
    // line 9, before `;` and the closing `}` on line 10.
    let pre_extension_fragment = source.strip_suffix(";\n}\n").expect("closing brace line");
    let pre_extension_instances = ["a.js", "b.js"]
        .into_iter()
        .map(|name| super::types::CloneInstance {
            file: dir.path().join(name),
            start_line: 1,
            end_line: 9,
            start_col: 0,
            end_col: 23,
            fragment: pre_extension_fragment.to_owned(),
            is_symlink: false,
            added: None,
            token_end: None,
        })
        .collect::<Vec<_>>();
    let saved_key = format!("{}:2", clone_fingerprint(&pre_extension_instances));

    let discovered: Vec<DiscoveredFile> = ["a.js", "b.js"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let path = dir.path().join(name);
            std::fs::write(&path, source).expect("write fixture file");
            DiscoveredFile {
                id: FileId(u32::try_from(index).expect("small index")),
                path,
                size_bytes: source.len() as u64,
            }
        })
        .collect();
    let config = DuplicationConfig {
        min_lines: 10,
        ..DuplicationConfig::default()
    };
    let report = find_duplication(dir.path(), &discovered, &config);
    assert_eq!(report.clone_groups.len(), 1);
    assert_eq!(report.clone_groups[0].instances[0].end_line, 10);
    assert_eq!(
        report.clone_groups[0].instances[0].identity_fragment(),
        pre_extension_fragment
    );

    let baseline = crate::baseline::DuplicationBaselineData {
        settings: crate::baseline::BaselineSettings::duplication(&config, false),
        normalized_clone_fingerprints: vec![saved_key],
    };
    let filtered = crate::baseline::filter_new_clone_groups(report, &baseline, dir.path());
    assert!(filtered.clone_groups.is_empty());
}
