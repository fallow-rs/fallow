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
                metadata: None,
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
        vec![vec!["a.ts:2-11".to_string(), "b.ts:2-11".to_string()]]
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
                metadata: None,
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
        DetectionMode::Weak,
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
