use super::*;

fn apply(content: &str, edit: &SourceEdit) -> String {
    let mut result = content.to_owned();
    result.replace_range(edit.start..edit.end, &edit.replacement);
    result
}

fn apply_all(content: &str, edits: &[SourceEdit]) -> String {
    let mut sorted = edits.to_vec();
    sorted.sort_by_key(|edit| edit.start);
    let mut result = content.to_owned();
    for edit in sorted.iter().rev() {
        result.replace_range(edit.start..edit.end, &edit.replacement);
    }
    result
}

/// The split, change and join method that the fixers used before the
/// snapshot: split on the line ending, replace or remove the elements
/// `first..=last`, join, and keep a last line ending.
fn split_and_join(
    content: &str,
    line_ending: &str,
    first: usize,
    last: usize,
    replacement: Option<&[String]>,
) -> String {
    let mut lines: Vec<String> = content.split(line_ending).map(str::to_owned).collect();
    let new_lines: Vec<String> = replacement.map(<[String]>::to_vec).unwrap_or_default();
    lines.splice(first..=last, new_lines);
    let mut result = lines.join(line_ending);
    if content.ends_with(line_ending) && !result.ends_with(line_ending) {
        result.push_str(line_ending);
    }
    result
}

fn keep_line_ending(content: &str, line_ending: &str, mut result: String) -> String {
    if content.ends_with(line_ending) && !result.ends_with(line_ending) {
        result.push_str(line_ending);
    }
    result
}

fn snapshots_with(path: &Path, content: &str) -> SourceSnapshots {
    let mut snapshots = SourceSnapshots::default();
    snapshots.insert(
        path,
        content.to_owned(),
        EncodingMetadata {
            line_ending: "\n",
            had_bom: false,
        },
    );
    snapshots
}

fn deletion(start: usize, end: usize) -> SourceEdit {
    SourceEdit {
        start,
        end,
        replacement: String::new(),
    }
}

#[test]
fn line_edit_equals_the_split_and_join_method() {
    let texts = [
        ("a\nb\nc\nd\n", "\n"),
        ("a\nb\nc\nd", "\n"),
        ("a\r\nb\r\nc\r\nd\r\n", "\r\n"),
        ("a\r\nb\r\nc\r\nd", "\r\n"),
    ];
    let one = vec!["X".to_owned()];
    let two = vec!["X".to_owned(), "Y".to_owned()];
    let replacements: [Option<&[String]>; 4] = [None, Some(&[]), Some(&one), Some(&two)];
    for (content, line_ending) in texts {
        let count = content.split(line_ending).count();
        let ranges = [
            (0, 0),
            (1, 2),
            (count - 1, count - 1),
            (count - 2, count - 1),
            (0, count - 1),
            (1, 3),
        ];
        for (first, last) in ranges {
            for replacement in replacements {
                let edit = line_edit(content, line_ending, first, last, replacement);
                let actual = keep_line_ending(content, line_ending, apply(content, &edit));
                let expected = split_and_join(content, line_ending, first, last, replacement);
                assert_eq!(
                    actual, expected,
                    "{content:?} lines {first}..={last} with {replacement:?}"
                );
            }
        }
    }
}

#[test]
fn line_deletions_join_neighbour_lines() {
    let content = "a\nb\nc\nd\n";
    let edits = line_deletions(content, "\n", &[3, 4, 3]);
    assert_eq!(
        edits.len(),
        1,
        "the last two lines give one edit: {edits:?}"
    );
    assert_eq!(apply_all(content, &edits), "a\nb\nc");

    let edits = line_deletions(content, "\n", &[0, 2, 3]);
    assert_eq!(edits.len(), 2);
    assert_eq!(apply_all(content, &edits), "b\n");

    assert!(line_deletions(content, "\n", &[]).is_empty());
}

#[test]
fn queue_accepts_separate_edits() {
    let path = Path::new("/project/a.ts");
    let mut snapshots = snapshots_with(path, "export const a = 1;\nexport const b = 2;\n");
    assert_eq!(
        snapshots.queue(path, vec![deletion(0, 7)]),
        QueueOutcome::Queued
    );
    assert_eq!(
        snapshots.queue(path, vec![deletion(20, 27)]),
        QueueOutcome::Queued
    );
    assert_eq!(
        snapshots.queue(path, vec![deletion(7, 8)]),
        QueueOutcome::Queued,
        "an edit that only touches a queued edit does not overlap it"
    );
    let rewrites = snapshots.into_rewrites();
    assert_eq!(rewrites.len(), 1);
    assert_eq!(rewrites[0].2, b"onst a = 1;\nconst b = 2;\n");
}

#[test]
fn queue_reports_a_covered_edit() {
    let path = Path::new("/project/a.ts");
    let mut snapshots = snapshots_with(path, "export enum E {\n  A,\n}\n");
    assert_eq!(
        snapshots.queue(path, vec![deletion(0, 23)]),
        QueueOutcome::Queued
    );
    assert_eq!(
        snapshots.queue(path, vec![deletion(0, 23)]),
        QueueOutcome::Covered
    );
    assert_eq!(
        snapshots.queue(path, vec![deletion(15, 20), deletion(0, 7)]),
        QueueOutcome::Covered
    );
}

#[test]
fn queue_refuses_an_overlap_with_a_queued_edit() {
    let path = Path::new("/project/a.ts");
    let content = "export const a = 1;\n";
    let mut snapshots = snapshots_with(path, content);
    let replacement = SourceEdit {
        start: 0,
        end: 19,
        replacement: "const a = 2;".to_owned(),
    };
    assert_eq!(
        snapshots.queue(path, vec![replacement]),
        QueueOutcome::Queued
    );
    assert_eq!(
        snapshots.queue(path, vec![deletion(19, 20), deletion(0, 7)]),
        QueueOutcome::Conflict,
        "an edit inside a queued replacement is a conflict"
    );
    assert_eq!(
        snapshots.queue(Path::new("/project/other.ts"), vec![deletion(0, 1)]),
        QueueOutcome::Conflict,
        "a path with no snapshot"
    );
    assert_eq!(
        snapshots.queue(path, vec![deletion(19, 19)]),
        QueueOutcome::Conflict,
        "an empty range is not valid"
    );
    let rewrites = snapshots.into_rewrites();
    assert_eq!(
        rewrites[0].2, b"const a = 2;\n",
        "the queue keeps only the first edit"
    );
}

#[test]
fn overlapping_whole_file_and_source_edits_fail_the_plan() {
    let path = Path::new("module.ts");
    let content = "export const a = 1;\n";
    let mut plan = FixPlan::new(
        &|_: &Path| unreachable!(),
        ConfigHost {
            seed: |_| unreachable!(),
            diff: |_, _, _| unreachable!(),
        },
    );
    *plan.sources_mut() = snapshots_with(path, content);
    assert_eq!(
        plan.sources_mut().queue(path, vec![deletion(0, 7)]),
        QueueOutcome::Queued
    );
    plan.stage_existing(
        path.to_owned(),
        content.as_bytes(),
        b"export const b = 2;\n".to_vec(),
    );
    let output = plan.finish();
    assert!(output.had_error);
    assert!(output.files.is_empty());
    assert!(!output.previews.is_empty());
}

#[test]
fn overlap_hidden_by_a_shared_line_ending_rejects_the_entire_group() {
    let path = Path::new("module.ts");
    let content = "const a = 1;\n\nconst b = 2;\n";
    let mut snapshots = snapshots_with(path, content);
    let group = vec![
        deletion(0, content.len()),
        line_edit(content, "\n", 1, 1, None),
        line_edit(content, "\n", 2, 2, Some(&["const b = 3;".to_owned()])),
    ];
    assert_eq!(snapshots.queue(path, group), QueueOutcome::Conflict);
    assert!(snapshots.into_rewrites().is_empty());
}

#[test]
fn queue_refuses_an_overlap_inside_one_group() {
    let path = Path::new("/project/a.ts");
    let content = "export { a, b };\n";
    let mut snapshots = snapshots_with(path, content);
    let group = vec![
        deletion(0, 7),
        SourceEdit {
            start: 0,
            end: 16,
            replacement: "export { b };".to_owned(),
        },
    ];
    assert_eq!(snapshots.queue(path, group), QueueOutcome::Conflict);
    assert!(snapshots.into_rewrites().is_empty());

    let mut snapshots = snapshots_with(path, content);
    assert_eq!(
        snapshots.queue(path, vec![deletion(0, 7), deletion(0, 7)]),
        QueueOutcome::Queued
    );
    let rewrites = snapshots.into_rewrites();
    assert_eq!(
        rewrites[0].2, b"{ a, b };\n",
        "the equal edit applies one time"
    );
}

#[test]
fn into_rewrites_keeps_the_encoding() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bom.ts");
    std::fs::write(
        &file,
        "\u{FEFF}export const a = 1;\r\nexport const b = 2;\r\n",
    )
    .unwrap();
    let mut plan = FixPlan::for_root(dir.path()).unwrap();
    let (content, meta) =
        read_source_snapshot(dir.path(), &file, &CapturedHashes::default(), &mut plan).unwrap();
    assert!(meta.had_bom);
    assert_eq!(meta.line_ending, "\r\n");
    let edits = line_deletions(&content, meta.line_ending, &[1]);
    assert_eq!(plan.sources_mut().queue(&file, edits), QueueOutcome::Queued);
    let outcome = plan.commit();
    assert!(outcome.failed.is_empty());
    assert_eq!(
        std::fs::read(&file).unwrap(),
        "\u{FEFF}export const a = 1;\r\n".as_bytes()
    );

    let all = dir.path().join("all.ts");
    std::fs::write(&all, "export enum E {\n  A,\n}\n").unwrap();
    let mut plan = FixPlan::for_root(dir.path()).unwrap();
    let (content, meta) =
        read_source_snapshot(dir.path(), &all, &CapturedHashes::default(), &mut plan).unwrap();
    let edits = line_deletions(&content, meta.line_ending, &[0, 1, 2]);
    assert_eq!(plan.sources_mut().queue(&all, edits), QueueOutcome::Queued);
    assert!(plan.commit().failed.is_empty());
    assert_eq!(std::fs::read_to_string(&all).unwrap(), "\n");
}

#[test]
fn read_source_snapshot_returns_the_analysed_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.ts");
    let source = "export const x = 1;\n";
    std::fs::write(&file, source).unwrap();
    let mut hashes = CapturedHashes::default();
    hashes.insert(file.clone(), xxhash_rust::xxh3::xxh3_64(source.as_bytes()));

    let mut plan = FixPlan::for_root(dir.path()).unwrap();
    let (content, _) = read_source_snapshot(dir.path(), &file, &hashes, &mut plan).unwrap();
    assert_eq!(
        plan.sources_mut().queue(&file, vec![deletion(0, 7)]),
        QueueOutcome::Queued
    );
    let (again, _) = read_source_snapshot(dir.path(), &file, &hashes, &mut plan).unwrap();
    assert_eq!(again, content, "a later read returns the analysed text");
    assert!(plan.skipped().is_empty());

    let mut stale = CapturedHashes::default();
    stale.insert(file.clone(), 0xDEAD_BEEF);
    let mut plan = FixPlan::for_root(dir.path()).unwrap();
    assert!(read_source_snapshot(dir.path(), &file, &stale, &mut plan).is_none());
    assert_eq!(plan.skipped().len(), 1);
    assert_eq!(plan.skipped()[0].reason, SkipReason::ContentChanged);
}

#[test]
fn queue_joins_deletions_that_share_a_line_ending() {
    let path = Path::new("/project/a.ts");
    let content = "enum A {\n  a,\n}\nenum B {\n  b,\n}";
    let mut snapshots = snapshots_with(path, content);
    let first = line_deletions(content, "\n", &[0, 1, 2]);
    let second = line_deletions(content, "\n", &[3, 4, 5]);
    assert_eq!(snapshots.queue(path, first), QueueOutcome::Queued);
    assert_eq!(snapshots.queue(path, second), QueueOutcome::Queued);
    let rewrites = snapshots.into_rewrites();
    assert_eq!(rewrites[0].2, b"");

    let mut snapshots = snapshots_with(path, content);
    assert_eq!(
        snapshots.queue(path, vec![deletion(0, 12), deletion(10, 20)]),
        QueueOutcome::Conflict,
        "deletions that share more than a line ending still conflict"
    );
}

mod post_edit_check {
    use super::*;

    fn replace(content: &str, old: &str, new: &str) -> SourceEdit {
        let start = content.find(old).expect("the old text is in the content");
        SourceEdit {
            start,
            end: start + old.len(),
            replacement: new.to_owned(),
        }
    }

    fn check(snapshots: &mut SourceSnapshots) -> Vec<DroppedEdit> {
        let unused = super::snapshots::UnusedExportNames::default();
        snapshots.check_edits(&PostEditInput {
            unused_exports: &unused,
            re_exports: &[],
            imports: &[],
        })
    }

    #[test]
    fn keeps_each_group_that_passes_and_drops_the_one_that_fails() {
        let path = Path::new("/project/src/a.ts");
        let content = "const a = 1;\nconst b = 2;\nconst c = 3;\nconsole.log(a, c);\n";
        let mut snapshots = snapshots_with(path, content);
        for old in ["const a = 1;\n", "const b = 2;\n", "const c = 3;\n"] {
            let deletion = replace(content, old, "");
            assert_eq!(snapshots.queue(path, vec![deletion]), QueueOutcome::Queued);
        }
        let dropped = check(&mut snapshots);
        let lines: Vec<&[usize]> = dropped.iter().map(|edit| edit.lines.as_slice()).collect();
        assert_eq!(lines, [&[1][..], &[3][..]]);
        let rewrites = snapshots.into_rewrites();
        assert_eq!(
            String::from_utf8(rewrites[0].2.clone()).unwrap(),
            "const a = 1;\nconst c = 3;\nconsole.log(a, c);\n"
        );
    }

    #[test]
    fn drops_each_failing_group_when_many_groups_fail() {
        let path = Path::new("/project/src/a.ts");
        let count = 200;
        let declarations: Vec<String> = (0..count)
            .map(|number| format!("const v{number} = {number};\n"))
            .collect();
        let declarations = declarations.concat();
        let names: Vec<String> = (0..count).map(|number| format!("v{number}")).collect();
        let content = format!(
            "{declarations}console.log({});\nconst spare = 1;\n",
            names.join(", ")
        );
        let mut snapshots = snapshots_with(path, &content);
        for number in 0..count {
            let deletion = replace(&content, &format!("const v{number} = {number};\n"), "");
            assert_eq!(snapshots.queue(path, vec![deletion]), QueueOutcome::Queued);
        }
        let spare = replace(&content, "const spare = 1;\n", "");
        assert_eq!(snapshots.queue(path, vec![spare]), QueueOutcome::Queued);
        let dropped = check(&mut snapshots);
        assert!(
            dropped.len() >= count,
            "each failing group goes: {}",
            dropped.len()
        );
        let rewrites = snapshots.into_rewrites();
        let after = rewrites
            .first()
            .map(|(_, _, bytes)| String::from_utf8(bytes.clone()).unwrap());
        assert!(after.is_none_or(|text| text.contains("const v0 = 0;")));
    }

    #[test]
    fn drops_a_passing_group_that_shares_a_line_with_a_dropped_group() {
        let path = Path::new("/project/src/a.ts");
        let content = "class K { a = 1; b() {} }\nnew K();\n";
        let mut snapshots = snapshots_with(path, content);
        let fine = replace(content, "a = 1; ", "");
        let broken = replace(content, "b() {}", "b( {}");
        assert_eq!(snapshots.queue(path, vec![fine]), QueueOutcome::Queued);
        assert_eq!(snapshots.queue(path, vec![broken]), QueueOutcome::Queued);
        let dropped = check(&mut snapshots);
        assert_eq!(dropped.len(), 2, "{dropped:?}");
        assert!(snapshots.into_rewrites().is_empty());
    }

    #[test]
    fn drops_each_edit_of_a_file_that_does_not_parse_before_the_edit() {
        let path = Path::new("/project/src/a.ts");
        let content = "export const a = ;\nexport const b = 1;\n";
        let mut snapshots = snapshots_with(path, content);
        let deletion = replace(content, "export ", "");
        assert_eq!(snapshots.queue(path, vec![deletion]), QueueOutcome::Queued);
        let dropped = check(&mut snapshots);
        assert_eq!(dropped.len(), 1);
        assert_eq!(
            dropped[0].violation,
            crate::post_edit::PostEditViolation::DoesNotParse
        );
        assert!(snapshots.into_rewrites().is_empty());
    }

    #[test]
    fn drops_the_removal_of_an_export_that_is_not_an_unused_finding() {
        let path = Path::new("/project/src/a.ts");
        let content = "export const a = 1;\n";
        let mut snapshots = snapshots_with(path, content);
        let deletion = replace(content, "export ", "");
        assert_eq!(snapshots.queue(path, vec![deletion]), QueueOutcome::Queued);
        let dropped = check(&mut snapshots);
        assert_eq!(
            dropped[0].violation,
            crate::post_edit::PostEditViolation::ExportInUse {
                name: "a".to_owned()
            }
        );
    }

    /// The removal of the only import turns the importer into a script and
    /// makes its `declare` global, so the check drops that edit. The export
    /// that the kept import names must then stay too.
    #[test]
    fn drops_the_removal_of_an_export_that_a_kept_import_names() {
        let (source, importer) = (
            Path::new("/project/src/a.ts"),
            Path::new("/project/src/b.ts"),
        );
        let (exported, imported) = (
            "export type A = 1;\n",
            "import type { A } from './a';\ndeclare const g: number;\n",
        );
        let mut snapshots = snapshots_with(source, exported);
        snapshots.insert(
            importer,
            imported.to_owned(),
            EncodingMetadata {
                line_ending: "\n",
                had_bom: false,
            },
        );
        let unexport = replace(exported, "export ", "");
        let unimport = replace(imported, "import type { A } from './a';\n", "");
        assert_eq!(
            snapshots.queue(source, vec![unexport]),
            QueueOutcome::Queued
        );
        assert_eq!(
            snapshots.queue(importer, vec![unimport]),
            QueueOutcome::Queued
        );
        let mut unused = super::snapshots::UnusedExportNames::default();
        unused
            .types
            .entry(source.to_path_buf())
            .or_default()
            .insert("A".to_owned());
        let dropped = snapshots.check_edits(&PostEditInput {
            unused_exports: &unused,
            re_exports: &[],
            imports: &[crate::module_graph::NamedImport {
                path: importer.to_path_buf(),
                source_path: source.to_path_buf(),
                imported_name: "A".to_owned(),
                local_name: "A".to_owned(),
                target: crate::module_graph::ImportTarget::Value,
            }],
        });
        assert_eq!(dropped.len(), 2, "{dropped:?}");
        assert!(snapshots.into_rewrites().is_empty());
    }
}

#[test]
fn replay_adjacent_deletions_with_bom_and_crlf() {
    let path = Path::new("example.ts");
    let raw = "\u{feff}a\r\nb\r\n";
    let (source, meta) = classify_source(raw).unwrap();
    let mut snapshots = SourceSnapshots::default();
    snapshots.insert(path, source.clone(), meta);
    for line in 0..2 {
        let edit = line_edit(&source, meta.line_ending, line, line, None);
        assert_eq!(snapshots.queue(path, vec![edit]), QueueOutcome::Queued);
    }
    let file = snapshots.into_files().pop().unwrap();
    assert_eq!(file.before, raw.as_bytes());
    assert_eq!(file.after, "\u{feff}\r\n".as_bytes());
    assert_eq!(apply_all(raw, &file.edits).as_bytes(), file.after);
}
