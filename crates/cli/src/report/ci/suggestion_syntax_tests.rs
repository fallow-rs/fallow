use super::*;

const EXPORT: &str = "fallow/unused-export";
const ENUM_MEMBER: &str = "fallow/unused-enum-member";
const CLASS_MEMBER: &str = "fallow/unused-class-member";
const DELETE_GITHUB: &str = "\n\n```suggestion\n\n```";

/// The suggestion for the finding of `rule_id` on the 1-based `line` of a
/// file `src/dead.ts` with `source`.
fn suggest(provider: Provider, rule_id: &str, source: &str, line: u32) -> Option<String> {
    suggestion_block_for_issue_line(provider, rule_id, Path::new("src/dead.ts"), source, line)
}

#[test]
fn no_suggestion_for_a_re_export() {
    for provider in [Provider::Github, Provider::Gitlab] {
        assert_eq!(
            suggest(provider, EXPORT, "export { a } from './x';\n", 1),
            None
        );
    }
}

#[test]
fn no_suggestion_for_a_method_over_several_lines() {
    let source = "class C {\n  legacy() {\n    return null;\n  }\n}\n";
    assert_eq!(suggest(Provider::Github, CLASS_MEMBER, source, 2), None);
    let one_line = "class C {\n  legacy() { return null; }\n}\n";
    assert_eq!(
        suggest(Provider::Github, CLASS_MEMBER, one_line, 2).as_deref(),
        Some(DELETE_GITHUB)
    );
}

#[test]
fn no_suggestion_for_a_default_export_without_a_name() {
    for source in ["export default function () {}\n", "export default thing;\n"] {
        assert_eq!(
            suggest(Provider::Github, EXPORT, source, 1),
            None,
            "{source}"
        );
    }
}

#[test]
fn no_suggestion_for_a_line_with_two_enum_members() {
    let source = "enum E {\n  A, B,\n  C\n}\n";
    assert_eq!(suggest(Provider::Github, ENUM_MEMBER, source, 2), None);
    assert_eq!(
        suggest(Provider::Github, ENUM_MEMBER, source, 3).as_deref(),
        Some(DELETE_GITHUB)
    );
}

#[test]
fn no_suggestion_for_a_line_with_two_exports() {
    for source in [
        "export const a = 1; export const b = 2;\n",
        "export const a = 1, b = 2;\n",
        "export const a = 1;\nconst = ;\n",
    ] {
        assert_eq!(
            suggest(Provider::Github, EXPORT, source, 1),
            None,
            "{source}"
        );
    }
}

#[test]
fn no_suggestion_when_the_deletion_joins_two_class_members() {
    for source in [
        "class C {\n  count = 0\n  legacy() {}\n  [Symbol.iterator]() {}\n}\n",
        "class C {\n  a = 1\n  legacy() {}\n  [b] = 2\n}\n",
    ] {
        assert_eq!(
            suggest(Provider::Github, CLASS_MEMBER, source, 3),
            None,
            "{source}"
        );
    }
    let with_semicolons = "class C {\n  count = 0;\n  legacy() {}\n  [Symbol.iterator]() {}\n}\n";
    assert_eq!(
        suggest(Provider::Github, CLASS_MEMBER, with_semicolons, 3).as_deref(),
        Some(DELETE_GITHUB)
    );
}

#[test]
fn no_suggestion_when_the_deletion_shifts_an_enum_value() {
    let source = "enum E {\n  A,\n  Deprecated,\n  Kept,\n}\n";
    assert_eq!(suggest(Provider::Github, ENUM_MEMBER, source, 3), None);
    let explicit = "enum E {\n  A,\n  Deprecated,\n  Kept = 5,\n}\n";
    assert_eq!(
        suggest(Provider::Github, ENUM_MEMBER, explicit, 3).as_deref(),
        Some(DELETE_GITHUB)
    );
}

#[test]
fn no_suggestion_for_one_declaration_of_an_overloaded_name() {
    let source = "export function f(a: string): void;\nexport function f(a: any) {}\n";
    assert_eq!(suggest(Provider::Github, EXPORT, source, 1), None);
}

#[test]
fn no_suggestion_for_an_overloaded_method() {
    let source = "class C {\n  m(a: string): void;\n  m(a: number): void;\n  m(a: any) {}\n}\n";
    assert_eq!(suggest(Provider::Github, CLASS_MEMBER, source, 4), None);
}

#[test]
fn a_crlf_file_gets_the_same_member_suggestion() {
    let source = "class C {\r\n  count = 0;\r\n  legacy() {}\r\n}\r\n";
    assert_eq!(
        suggest(Provider::Github, CLASS_MEMBER, source, 3).as_deref(),
        Some(DELETE_GITHUB)
    );
}

#[test]
fn no_suggestion_when_removing_the_last_export_of_a_module() {
    let only_export = "export const unused = 1;\nconst helper = \"a\";\nconsole.log(helper);\n";
    for provider in [Provider::Github, Provider::Gitlab] {
        assert_eq!(
            suggest(provider, EXPORT, only_export, 1),
            None,
            "removing the last export of a module must not emit a suggestion block"
        );
    }

    let with_other_export = "export const unused = 1;\nexport const used = 2;\n";
    assert_eq!(
        suggest(Provider::Github, EXPORT, with_other_export, 1).as_deref(),
        Some("\n\n```suggestion\nconst unused = 1;\n```")
    );

    let with_import = "import { x } from './x';\nexport const unused = x;\n";
    assert_eq!(
        suggest(Provider::Github, EXPORT, with_import, 2).as_deref(),
        Some("\n\n```suggestion\nconst unused = x;\n```")
    );

    let with_empty_export = "export const unused = 1;\nexport {};\n";
    assert_eq!(
        suggest(Provider::Github, EXPORT, with_empty_export, 1).as_deref(),
        Some("\n\n```suggestion\nconst unused = 1;\n```")
    );
}

#[test]
fn last_export_review_comment_keeps_fix_intent_without_suggestion_block() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    let source = "export const unused = 1;\nconst helper = \"a\";\nconsole.log(helper);\n";
    let issue = fallow_output::CiIssue {
        rule_id: EXPORT.to_owned(),
        description: "Export `unused` is never imported by other modules".to_owned(),
        severity: "error".to_owned(),
        path: "src/a.ts".to_owned(),
        line: 1,
        end_line: None,
        other_locations: Vec::new(),
        fingerprint: "abc".to_owned(),
        legacy_fingerprint: None,
        audit: None,
    };
    for provider in [Provider::Github, Provider::Gitlab] {
        let mut body = super::fix_intent(&issue)
            .map(|intent| format!("\n\n**Fix:** {intent}"))
            .unwrap_or_default();
        if let Some(suggestion) =
            super::suggestion_or_withheld_hint(provider, &issue, Path::new("src/a.ts"), source, 1)
        {
            body.push_str(&suggestion);
        }
        assert!(body.contains("**Fix:**"), "{body}");
        assert!(!body.contains("```suggestion"), "{body}");
    }
}
