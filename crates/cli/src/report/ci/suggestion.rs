use std::path::{Path, PathBuf};

use fallow_engine::fix_plan::{FixSelection, PlanRequest, plan_at};
use fallow_output::{CiFinding, CiProvider as Provider};
use fallow_types::output_dead_code::description_carries_caveat;

#[must_use]
pub fn suggestion_block(provider: Provider, finding: &CiFinding) -> Option<String> {
    let mut block = fix_intent(finding)
        .map(fix_intent_block)
        .unwrap_or_default();
    if finding.rule_id.contains("unused-file") {
        block.push_str(&unused_file_hint());
        return Some(block);
    }
    if finding.line == 0 {
        return (!block.is_empty()).then_some(block);
    }

    let root = std::env::var_os("FALLOW_ROOT").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let Some(source) = read_finding_source(&root, Path::new(&finding.path)) else {
        return (!block.is_empty()).then_some(block);
    };
    if let Some(suggestion) = suggestion_or_withheld_hint(
        provider,
        finding,
        Path::new(&finding.path),
        &source,
        u32::try_from(finding.line).unwrap_or(u32::MAX),
    ) {
        block.push_str(&suggestion);
    }
    (!block.is_empty()).then_some(block)
}

/// The text of the finding file, when `path` is a relative path without
/// `..` that resolves to a regular file inside `root`.
fn read_finding_source(root: &Path, path: &Path) -> Option<String> {
    let plain_relative = path.components().all(|component| {
        matches!(
            component,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    });
    if !plain_relative {
        return None;
    }
    fallow_io::read_guard::read_to_string_inside(
        root,
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()
}

/// The edit block for this finding's line, or the note that says why it was
/// withheld.
///
/// The gate is asked here, on the block this finding would actually have
/// produced, rather than up front on the caveat alone. A dependency finding
/// carries a caveat on every incomplete run and never had a suggestion block;
/// announcing a withheld one-click fix there would invent a fix that never
/// existed, which is the same overclaiming in the other direction.
#[must_use]
fn suggestion_or_withheld_hint(
    provider: Provider,
    finding: &CiFinding,
    path: &Path,
    source: &str,
    line: u32,
) -> Option<String> {
    let suggestion =
        suggestion_block_for_finding_line(provider, &finding.rule_id, path, source, line)?;
    Some(if description_carries_caveat(&finding.description) {
        withheld_suggestion_hint()
    } else {
        suggestion
    })
}

#[must_use]
pub fn fix_intent(finding: &CiFinding) -> Option<&'static str> {
    match finding.rule_id.as_str() {
        "fallow/unused-file" => Some("Delete the file, or import it from an entry point."),
        "fallow/unused-export" => Some("Remove the export, or keep it when it is public API."),
        "fallow/code-duplication" => Some("Move the repeated code into one shared function."),
        "fallow/high-crap-score" => Some(
            "Add tests for the risky branches. When full coverage cannot clear the score, make the function easier to read.",
        ),
        "fallow/high-complexity" => Some(
            "Make the function easier to read. Do not move code to a helper only to pass the threshold.",
        ),
        "fallow/unresolved-import" => Some("Fix the import path, or install the missing package."),
        "fallow/long-file" => Some("Move groups of related exports to their own modules."),
        _ => None,
    }
}

fn fix_intent_block(intent: &str) -> String {
    format!("\n\n**Fix:** {intent}")
}

/// The `suggestion` block for the finding of `rule_id` on the 1-based `line`
/// of the file at `path` with the text `source`.
///
/// The export and member rules parse the file. They give a block only when
/// the parser confirms that the edit of the one line changes exactly the
/// statement or the member of the finding.
#[must_use]
pub fn suggestion_block_for_finding_line(
    provider: Provider,
    rule_id: &str,
    path: &Path,
    source: &str,
    line: u32,
) -> Option<String> {
    // Review providers replace one line and supply its terminator. Normalize
    // CRLF for the plan only. A lone CR makes the line number ambiguous.
    if source.lines().any(|line| line.contains('\r')) {
        return None;
    }
    let read = |_: &Path| Ok(source.replace("\r\n", "\n").into_bytes());
    let results = fallow_types::results::AnalysisResults::default();
    let request = PlanRequest::document(
        Path::new(""),
        &results,
        &read,
        FixSelection::Suggestion(rule_id),
    );
    let plan = plan_at(&request, path, line.checked_sub(1)?..line);
    let fixed = &plan.files.first()?.edits.first()?.replacement;
    Some(match provider {
        Provider::Github => format!("\n\n```suggestion\n{fixed}\n```"),
        Provider::Gitlab => format!("\n\n```suggestion:-0+0\n{fixed}\n```"),
    })
}

/// Text hint for `unused-file` findings. Neither GitHub nor GitLab supports
/// file-scope deletion suggestions through the review-comment API.
///
/// It names no command because there is none: `delete-file` ships
/// `auto_fixable: false` on every run, and `fallow fix` has no file-deletion
/// path at all. The previous text pointed at `fallow fix --files`, a flag that
/// has never existed and which the CLI rejects with `unexpected argument`.
#[must_use]
fn unused_file_hint() -> String {
    "\n\n> No automatic fix: `fallow fix` never deletes files. Delete it by hand once you have \
     confirmed nothing loads it at runtime, or keep it and add `// fallow-ignore-file \
     unused-file` at the top."
        .to_owned()
}

/// Replacement for the suggestion block on a finding whose run flagged its own
/// evidence as incomplete.
///
/// A `suggestion` block is a MUTATION SURFACE, not prose: on GitHub it is one
/// click from a commit on the contributor's branch, and on GitLab it is one
/// click from an applied change. Every other mutation surface asks
/// `MutationEvidence::may_auto_apply_mutation` before offering the write, and
/// this one never did: it dispatched on `rule_id` alone, so a caveated
/// unused-export and a caveated enum member both shipped a committable edit
/// with only a parenthetical several lines up saying the evidence was
/// incomplete. A caveat inside a sentence is a disclosure; withholding the
/// block is the gate.
///
/// The finding itself is untouched: same comment, same location, same
/// description carrying its own caveat text. Only the one-click edit is gone,
/// and this says why and what restores it.
#[must_use]
fn withheld_suggestion_hint() -> String {
    "\n\n> No one-click fix offered: this run did not fully analyze every file, so a reference \
     that would credit this finding may never have been seen. Resolve the files named in \
     `workspace_diagnostics[]` and re-run, or apply the change by hand."
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The suggestion for the member on line 2 of a file `src/dead.ts`.
    fn member_suggestion(provider: Provider, rule_id: &str, source: &str) -> Option<String> {
        super::suggestion_block_for_finding_line(
            provider,
            rule_id,
            Path::new("src/dead.ts"),
            source,
            2,
        )
    }

    /// The suggestion for a file `src/dead.ts` whose whole text is `line`.
    fn suggestion_block_for_finding_line(
        provider: Provider,
        rule_id: &str,
        line: &str,
    ) -> Option<String> {
        super::suggestion_block_for_finding_line(
            provider,
            rule_id,
            Path::new("src/dead.ts"),
            line,
            1,
        )
    }

    #[test]
    fn renders_github_suggestion() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-export",
                "export const value = 1;"
            )
            .as_deref(),
            Some("\n\n```suggestion\nconst value = 1;\n```")
        );
    }

    #[test]
    fn renders_gitlab_suggestion() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Gitlab,
                "fallow/unused-export",
                "export default thing;"
            ),
            None,
            "an edit to `thing;` changes what the module does"
        );
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Gitlab,
                "fallow/unused-export",
                "export default function thing() {}"
            )
            .as_deref(),
            Some("\n\n```suggestion:-0+0\nfunction thing() {}\n```")
        );
    }

    #[test]
    fn renders_unused_type_export_suggestion() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-type",
                "export type Legacy = { id: string };"
            )
            .as_deref(),
            Some("\n\n```suggestion\ntype Legacy = { id: string };\n```")
        );
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Gitlab,
                "fallow/unused-type",
                "export interface Legacy { id: string }"
            )
            .as_deref(),
            Some("\n\n```suggestion:-0+0\ninterface Legacy { id: string }\n```")
        );
    }

    #[test]
    fn fix_intent_names_common_review_actions() {
        let finding = CiFinding {
            rule_id: "fallow/code-duplication".to_owned(),
            description: "clone".to_owned(),
            severity: "minor".to_owned(),
            path: "src/a.ts".to_owned(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "abc".to_owned(),
            legacy_fingerprint: None,
            audit: None,
        };

        assert_eq!(
            fix_intent(&finding),
            Some("Move the repeated code into one shared function.")
        );
    }

    #[test]
    fn fix_intent_of_a_complexity_finding_does_not_ask_for_a_split() {
        let finding = |rule_id: &str| CiFinding {
            rule_id: rule_id.to_owned(),
            description: "complex".to_owned(),
            severity: "major".to_owned(),
            path: "src/a.ts".to_owned(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "abc".to_owned(),
            legacy_fingerprint: None,
            audit: None,
        };

        let crap = fix_intent(&finding("fallow/high-crap-score")).expect("a fix line");
        assert!(crap.starts_with("Add tests"), "{crap}");
        assert!(
            crap.contains("full coverage cannot clear"),
            "the line must cover a score that tests alone cannot clear: {crap}"
        );
        assert!(!crap.to_lowercase().contains("split"), "{crap}");
        let complexity = fix_intent(&finding("fallow/high-complexity")).expect("a fix line");
        assert!(complexity.contains("easier to read"), "{complexity}");
        assert!(!complexity.to_lowercase().contains("split"), "{complexity}");
    }

    #[test]
    fn unused_type_suggestion_is_conservative() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-type",
                "  export type Indented = string;"
            ),
            None
        );
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-type",
                "type Local = string;"
            ),
            None
        );
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-type",
                "const used = 1; export type Legacy = string;"
            ),
            None
        );
    }

    #[test]
    fn renders_unused_import_delete_suggestion() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-import",
                "import { unused } from './module';"
            )
            .as_deref(),
            Some("\n\n```suggestion\n\n```")
        );
    }

    #[test]
    fn skips_side_effect_imports() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-import",
                "import './setup';"
            ),
            None
        );
    }

    #[test]
    fn skips_mixed_import_bindings() {
        assert_eq!(
            suggestion_block_for_finding_line(
                Provider::Github,
                "fallow/unused-import",
                "import { used, unused } from './module';"
            ),
            None
        );
    }

    #[test]
    fn renders_unused_enum_member_delete_suggestion() {
        assert_eq!(
            member_suggestion(
                Provider::Github,
                "fallow/unused-enum-member",
                "enum E {\n  Deprecated,\n  Kept = 2,\n}\n"
            )
            .as_deref(),
            Some("\n\n```suggestion\n\n```")
        );
        assert_eq!(
            member_suggestion(
                Provider::Gitlab,
                "fallow/unused-enum-member",
                "enum E {\n  Deprecated,\n  Kept = 2,\n}\n"
            )
            .as_deref(),
            Some("\n\n```suggestion:-0+0\n\n```")
        );
    }

    #[test]
    fn store_members_never_offer_unverified_line_deletions() {
        for provider in [Provider::Github, Provider::Gitlab] {
            assert!(
                suggestion_block_for_finding_line(
                    provider,
                    "fallow/unused-store-member",
                    "  reset: () => set({ count: 0 }),"
                )
                .is_none()
            );
        }
    }

    #[test]
    fn renders_unused_class_member_delete_suggestion() {
        assert_eq!(
            member_suggestion(
                Provider::Github,
                "fallow/unused-class-member",
                "class Widget {\n  legacyMethod() { return null; }\n}\n"
            )
            .as_deref(),
            Some("\n\n```suggestion\n\n```")
        );
    }

    fn finding(rule_id: &str, description: &str) -> CiFinding {
        CiFinding {
            rule_id: rule_id.to_owned(),
            description: description.to_owned(),
            severity: "major".to_owned(),
            path: "src/dead.ts".to_owned(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "abc".to_owned(),
            legacy_fingerprint: None,
            audit: None,
        }
    }

    #[test]
    fn unused_file_hint_uses_text_not_suggestion_block() {
        let body = suggestion_block(
            Provider::Github,
            &finding("fallow/unused-file", "File is not reachable"),
        )
        .expect("hint");
        assert!(!body.contains("```suggestion"), "must not be a code block");
        assert!(body.contains("`fallow fix` never deletes files"));
        assert!(body.contains("fallow-ignore-file unused-file"));
    }

    /// The blocker: a `suggestion` block is one click from a commit, so it is a
    /// mutation surface and answers to the same gate every other one does. A
    /// caveated finding keeps its comment and its caveat text and loses only
    /// the committable edit.
    #[test]
    fn a_caveated_finding_gets_no_committable_suggestion() {
        for (rule, source, line) in [
            (
                "fallow/unused-class-member",
                "class Widget {\n  legacyMethod() { return null; }\n}\n",
                2,
            ),
            (
                "fallow/unused-enum-member",
                "enum E {\n  Deprecated,\n  Kept = 2,\n}\n",
                2,
            ),
            ("fallow/unused-export", "export const value = 1;\n", 1),
        ] {
            for provider in [Provider::Github, Provider::Gitlab] {
                let body = suggestion_or_withheld_hint(
                    provider,
                    &finding(
                        rule,
                        "Something is never referenced (caveat: incomplete import graph)",
                    ),
                    Path::new("src/dead.ts"),
                    source,
                    line,
                )
                .expect("a finding that had a block still renders something");
                assert!(
                    !body.contains("```suggestion"),
                    "{rule}: a caveated finding must ship no one-click edit: {body}"
                );
                assert!(
                    body.contains("No one-click fix offered"),
                    "{rule}: and must say why: {body}"
                );
            }
        }
    }

    /// The other half: the gate must not withhold the suggestion from a run
    /// that read every file it discovered.
    #[test]
    fn an_uncaveated_finding_keeps_its_suggestion() {
        assert_eq!(
            suggestion_or_withheld_hint(
                Provider::Github,
                &finding(
                    "fallow/unused-class-member",
                    "Class member 'Widget.legacyMethod' is never referenced"
                ),
                Path::new("src/dead.ts"),
                "class Widget {\n  legacyMethod() { return null; }\n}\n",
                2,
            )
            .as_deref(),
            Some("\n\n```suggestion\n\n```"),
            "a clean run keeps exactly the behavior it had"
        );
    }

    /// A caveat on a finding that never had a block must not announce a
    /// withheld fix. A dependency finding carries a caveat on every incomplete
    /// run, and there was never a one-click removal for it.
    #[test]
    fn a_caveat_alone_does_not_invent_a_withheld_fix() {
        assert_eq!(
            suggestion_or_withheld_hint(
                Provider::Github,
                &finding(
                    "fallow/unused-dependency",
                    "Dependency 'lodash' is never imported (caveat: incomplete import graph)"
                ),
                Path::new("package.json"),
                "{\n  \"lodash\": \"^4.17.21\",\n}\n",
                2,
            ),
            None
        );
    }

    /// A survived mutant names a test gap, not an edit of the line, so its
    /// review comment never offers a one-click change. The source line here
    /// gives a block for an unused export, which shows that the rule id alone
    /// withholds it.
    #[test]
    fn a_survived_mutant_gets_no_suggestion_block() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("age.ts");
        std::fs::write(&source, "export const isAdult = (age) => age >= 18;\n").expect("write");
        let finding = |rule_id: &str| CiFinding {
            rule_id: rule_id.to_owned(),
            description: "Changing >= to > in isAdult made no test fail. Mutant 9f3c2a1b."
                .to_owned(),
            severity: "minor".to_owned(),
            path: source.to_string_lossy().into_owned(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "abc".to_owned(),
            legacy_fingerprint: None,
            audit: None,
        };
        let survived = finding(crate::report::mutation_evidence::MUTATION_SURVIVED_RULE);
        for provider in [Provider::Github, Provider::Gitlab] {
            assert!(
                suggestion_block(provider, &finding("fallow/unused-export")).is_some(),
                "the control finding reads the line"
            );
            assert_eq!(suggestion_block(provider, &survived), None);
        }
        assert_eq!(fix_intent(&survived), None);
    }

    /// A finding path that leaves the root gives no suggestion block, so no
    /// line of an outside file goes into a review comment.
    #[test]
    fn suggestion_block_skips_a_finding_path_outside_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let outside = dir.path().join("other.ts");
        std::fs::write(&outside, "export const otherValue = 1;\n").expect("write");
        let finding = CiFinding {
            rule_id: "fallow/unused-export".to_owned(),
            description: "Export 'otherValue' is never imported".to_owned(),
            severity: "minor".to_owned(),
            path: outside.to_string_lossy().into_owned(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "abc".to_owned(),
            legacy_fingerprint: None,
            audit: None,
        };
        for provider in [Provider::Github, Provider::Gitlab] {
            let block = suggestion_block(provider, &finding).unwrap_or_default();
            assert!(!block.contains("otherValue"), "{block}");
            assert!(!block.contains("```suggestion"), "{block}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn finding_source_refuses_a_link_out_of_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        let outside = dir.path().join("other.ts");
        std::fs::write(&outside, "export const otherValue = 1;\n").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("src/linked.ts")).expect("link");
        std::fs::write(root.join("src/own.ts"), "export const own = 1;\n").expect("write");

        assert_eq!(read_finding_source(&root, Path::new("src/linked.ts")), None);
        assert_eq!(read_finding_source(&root, Path::new("../other.ts")), None);
        assert_eq!(read_finding_source(&root, &outside), None);
        assert!(read_finding_source(&root, Path::new("./src/own.ts")).is_some());
    }
}

#[cfg(test)]
#[path = "suggestion_syntax_tests.rs"]
mod syntax_tests;
