use std::path::Path;

use super::super::export_list::{ExportListIndex, ListRewrite};
use super::super::snapshots::{PostEditInput, SourceEdit, SourceSnapshots, UnusedExportNames};
use super::super::{EncodingMetadata, QueueOutcome};
use super::Comments;

/// The text of `source` after the removal of `removed`, through the queue and
/// the post-edit check of `fallow fix`.
fn remove(file: &str, source: &str, removed: &[&str]) -> String {
    let path = Path::new(file);
    let mut snapshots = SourceSnapshots::default();
    snapshots.insert(
        path,
        source.to_owned(),
        EncodingMetadata {
            line_ending: if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            },
            had_bom: false,
        },
    );
    for text in removed {
        let start = source.find(text).expect("the text is in the source");
        let edit = SourceEdit {
            start,
            end: start + text.len(),
            replacement: String::new(),
        };
        assert_eq!(snapshots.queue(path, vec![edit]), QueueOutcome::Queued);
    }
    let mut unused = UnusedExportNames::default();
    let names = ["a", "b", "x", "E", "T"].map(str::to_owned);
    unused
        .values
        .insert(path.to_owned(), names.into_iter().collect());
    let dropped = snapshots.check_edits(&PostEditInput {
        unused_exports: &unused,
        re_exports: &[],
        imports: &[],
    });
    assert!(dropped.is_empty(), "{source}\n{dropped:?}");
    let (_, _, after) = snapshots
        .into_rewrites()
        .pop()
        .expect("the file has an edit");
    String::from_utf8(after).expect("the text is UTF-8")
}

#[test]
fn a_directive_goes_with_the_statement_or_the_member_that_it_applies_to() {
    let kept = "const y = 1;\nexport { y };\n";
    for directive in [
        "// @ts-expect-error no types\n",
        "// @ts-ignore\n\n",
        "/* @ts-ignore */\n",
        "/*\n * reason\n * @ts-expect-error\n */\n",
        "// eslint-disable-next-line no-undef -- reason\n",
        "/* eslint-disable-next-line no-undef */\n// @ts-ignore\n",
        "// oxlint-disable-next-line no-undef\n",
        "// biome-ignore lint/style/useConst: reason\n",
        "// fallow-ignore-next-line complexity\n",
        "// prettier-ignore\n",
    ] {
        let source = format!("const z = 1;\n{directive}export {{ a }};\n{kept}");
        let source = source.replace("const z", "const a");
        let after = remove("a.ts", &source, &["export { a };\n"]);
        assert_eq!(after.replace("\n\n", "\n"), format!("const a = 1;\n{kept}"));
    }
    assert_eq!(
        remove(
            "a.ts",
            "export enum K {\n  A = 1,\n  // eslint-disable-next-line x\n  B = 2,\n  C = 3,\n}\n",
            &["  B = 2,\n"],
        ),
        "export enum K {\n  A = 1,\n  C = 3,\n}\n"
    );
    assert_eq!(
        remove(
            "a.ts",
            "export const y = 1;\n// @ts-ignore\nexport { x } from \"./x\";",
            &["\nexport { x } from \"./x\";"],
        ),
        "export const y = 1;\n"
    );
    assert_eq!(
        remove(
            "a.vue",
            "<script lang=\"ts\">\r\nconst a = [1]\r\n// @ts-ignore\r\nexport { a }\r\n(() => a)()\r\n</script>\r\n",
            &["export { a }\r\n"],
        ),
        "<script lang=\"ts\">\r\nconst a = [1]\r\n;(() => a)()\r\n</script>\r\n"
    );
}

#[test]
fn a_regular_expression_is_not_the_end_of_a_comment() {
    let head = "const a = 1;\n/* eslint-disable-next-line no-console */\n";
    for code in [
        "export const init = console.log(\"loaded\") || /.*/\n",
        "const r = [`\n// @ts-ignore`]\n",
    ] {
        let source = format!("{head}{code}export {{ a }};\nexport const y = 1;\n");
        assert_eq!(
            remove("a.ts", &source, &["export { a };\n"]),
            format!("{head}{code}export const y = 1;\n")
        );
    }
}

#[test]
fn a_directive_goes_when_it_stands_after_code_or_another_edit_follows() {
    assert_eq!(
        remove(
            "a.ts",
            "export const y = 0; // @ts-expect-error\nexport { x };\nconst z = 1;\n",
            &["export { x };\n"],
        ),
        "export const y = 0;\nconst z = 1;\n"
    );
    // These comments apply to the code on their own line.
    let source = "export const y = 0; // prettier-ignore\nexport { x };\n";
    assert_eq!(
        remove("a.ts", source, &["export { x };\n"]),
        "export const y = 0; // prettier-ignore\n"
    );
    assert_eq!(
        remove(
            "a.ts",
            "type T = string;\n// @ts-expect-error\nexport{ T };\nexport const b = 1;\nexport const y = b;\n",
            &["export{ T };\n", "export "],
        ),
        "type T = string;\nconst b = 1;\nexport const y = b;\n"
    );
}

#[test]
fn a_comment_that_does_not_apply_to_the_removed_code_stays() {
    for comment in [
        "// The names of the icons.\n",
        "/* eslint-disable no-undef */\n",
        "// biome-ignore-all lint: generated\n",
        "// @ts-nocheck\n",
        "/* c8 ignore next 3 */\n",
        "// eslint-disable-next-line no-undef\n\n",
        "// @ts-ignore\nconst q = 1;\n",
    ] {
        let source = format!("const a = 1;\n{comment}export {{ a }};\nexport const y = 1;\n");
        assert_eq!(
            remove("a.ts", &source, &["export { a };\n"]),
            format!("const a = 1;\n{comment}export const y = 1;\n")
        );
    }
    // The removal of the keyword keeps the declaration, so the comment still
    // applies to it.
    assert_eq!(
        remove(
            "a.ts",
            "// @ts-ignore\nexport const a: string = 1;\nexport const y = 1;\n",
            &["export "],
        ),
        "// @ts-ignore\nconst a: string = 1;\nexport const y = 1;\n"
    );
}

#[test]
fn only_the_name_of_a_directive_decides_what_it_applies_to() {
    // The words `next-line` are in the reason. The comment applies to `y`.
    let source = "export const y = 0; // biome-ignore lint/x: see next-line rule\nexport { x };\n";
    assert_eq!(
        remove("a.ts", source, &["export { x };\n"]),
        "export const y = 0; // biome-ignore lint/x: see next-line rule\n"
    );
    for directive in [
        "/* @ts-ignore see /* here */\n",
        "/**\n * Reason.\n * fallow-ignore-next-line complexity\n */\n",
        "/*! fallow-override-threshold-next-line maxCognitive=40 */\n",
    ] {
        let source = format!("const a = 1;\n{directive}export {{ a }};\nexport const y = 1;\n");
        assert_eq!(
            remove("a.ts", &source, &["export { a };\n"]),
            "const a = 1;\nexport const y = 1;\n"
        );
    }
    assert_eq!(
        remove(
            "a.ts",
            "const a = 1;\n/* @ts-ignore */ // reason\nexport { a };\nexport const y = 1;\n",
            &["export { a };\n"],
        ),
        "const a = 1;\n// reason\nexport const y = 1;\n"
    );
}

#[test]
fn a_directive_stays_above_a_declaration_that_loses_its_keywords() {
    for keywords in ["export  ", "export\t", "export  default "] {
        let source = format!("// @ts-ignore\n{keywords}class x {{}}\nexport const y = 1;\n");
        let path = Path::new("a.ts");
        let mut edits = vec![SourceEdit {
            start: 14,
            end: 14 + keywords.len(),
            replacement: String::new(),
        }];
        super::remove_orphaned_directives(path, &source, &mut edits);
        assert_eq!(edits.len(), 1, "{keywords:?}");
    }
}

#[test]
fn a_directive_goes_from_the_text_of_another_edit() {
    let source = "export { a, c }; // @ts-expect-error\nexport { b };\n";
    let edit = |text: &str, replacement: &str| {
        let start = source.find(text).expect("the text is in the source");
        SourceEdit {
            start,
            end: start + text.len(),
            replacement: replacement.to_owned(),
        }
    };
    let mut edits = vec![
        edit(
            "export { a, c }; // @ts-expect-error\n",
            "export { c }; // @ts-expect-error\n",
        ),
        edit("export { b };\n", ""),
    ];
    super::remove_orphaned_directives(Path::new("a.ts"), source, &mut edits);
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0].replacement, "export { c };\n");
}

/// The text of the export list statement on line `line` after the removal of
/// `names`, or `None` when the statement stays as it is.
fn rewrite_list(source: &str, line: usize, names: &[&str]) -> Option<String> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut index = ExportListIndex::new(Path::new("a.ts"), source);
    let statement = index.statement_for_line(&lines, line)?;
    match index.rewrite(statement, names)?.rewrite {
        ListRewrite::Replace(lines) => Some(lines.join("\n")),
        ListRewrite::DeleteStatement => Some(String::new()),
    }
}

#[test]
fn an_export_list_reads_only_its_comments_as_directives() {
    for (list, after) in [
        (
            "export {\n  foo, // note: // @ts-ignore\n  bar,\n  baz,\n};",
            "export {\n  foo, // note: // @ts-ignore\n  baz,\n};",
        ),
        (
            "export {\n  foo as \"// @ts-ignore\",\n  bar,\n  baz,\n};",
            "export {\n  foo as \"// @ts-ignore\",\n  baz,\n};",
        ),
        (
            "export {\n  foo,\n  // @ts-ignore\n  bar,\n  baz,\n};",
            "export {\n  foo,\n  baz,\n};",
        ),
        (
            "export { // @ts-ignore\n  bar,\n  baz,\n};",
            "export {\n  baz,\n};",
        ),
    ] {
        assert_eq!(rewrite_list(list, 0, &["bar"]).as_deref(), Some(after));
    }
}

#[test]
fn an_export_list_below_ts_expect_error_is_not_rewritten() {
    for head in [
        "// @ts-expect-error\n",
        "/* @ts-expect-error */\n",
        "const y = 1; // @ts-expect-error\n",
    ] {
        let source = format!("{head}export {{ a, b }};\n");
        assert_eq!(rewrite_list(&source, 1, &["a"]), None, "{head}");
        assert_eq!(rewrite_list(&source, 1, &["a", "b"]).as_deref(), Some(""));
    }
    for head in [
        "// @ts-ignore\n",
        "const y = \"// @ts-expect-error\";\n",
        "// see: // @ts-expect-error\n",
    ] {
        let source = format!("{head}export {{ a, b }};\n");
        assert_eq!(
            rewrite_list(&source, 1, &["a"]).as_deref(),
            Some("export { b };"),
            "{head}"
        );
    }
    let comments = Comments::parse(
        Path::new("a.ts"),
        "// @ts-expect-error\n\n// more\nf();\n\nf();\n// @ts-expect-error\nf();\n",
    );
    let mut lines: Vec<usize> = comments
        .lines_that_expect_an_error(
            "// @ts-expect-error\n\n// more\nf();\n\nf();\n// @ts-expect-error\nf();\n",
        )
        .into_iter()
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [3, 7]);
}
