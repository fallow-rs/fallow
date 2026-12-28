use std::ops::Range;
use std::path::{Path, PathBuf};

use fallow_config::OutputFormat;
use fallow_types::output_dead_code::{
    MutationEvidence, ReachabilityCaveat, UnusedClassMemberFinding,
};
use fallow_types::semantic::{
    SemanticCandidateDecision, SemanticCandidateDecisionKind, SemanticEditGuard,
};
use rustc_hash::FxHashMap;

use super::content_hash;
use super::excluded_importers::Scan;
use super::plan::{CapturedHashes, FixPlan, SkipReason, skip_generated_source};
use super::{QueueOutcome, SourceEdit, read_source_snapshot};

pub(super) struct ClassMemberFixInput<'a, 'reader> {
    pub(super) root: &'a Path,
    pub(super) excluded: &'a Scan,
    pub(super) findings: &'a [UnusedClassMemberFinding],
    pub(super) hashes: &'a CapturedHashes,
    pub(super) plan: &'a mut FixPlan<'reader>,
    pub(super) output: OutputFormat,
    pub(super) dry_run: bool,
    pub(super) fixes: &'a mut Vec<serde_json::Value>,
}

struct PlannedMember<'a> {
    finding: &'a UnusedClassMemberFinding,
    decision: &'a SemanticCandidateDecision,
    range: Range<usize>,
}

pub(super) fn candidate(finding: &UnusedClassMemberFinding) -> bool {
    finding.member.kind == fallow_types::extract::MemberKind::ClassMethod
        && finding.semantic.as_ref().is_some_and(|decision| {
            decision.closed_world_eligible && decision.edit_blockers.is_empty()
        })
}

/// Apply only API-approved, exact-span class-member fixes.
///
/// Eligibility is asked in two independent parts and both must hold. The
/// sidecar's `closed_world_eligible` says the type-aware pass found no
/// reference in the program it could see;
/// [`MutationEvidence::may_auto_apply_mutation`] says this run actually read
/// that program. They are not the same question: the sidecar's world is the
/// set of files the run parsed, so a member whose only call site sits in a
/// file the size guard skipped is absent from the closed world for exactly the
/// reason it is absent from the syntactic verdict. Reading only the first flag
/// is what let a caveated removal through here while `auto_fixable` on the
/// same finding already said `false`.
pub(super) fn apply_class_member_fixes(input: ClassMemberFixInput<'_, '_>) {
    let ClassMemberFixInput {
        excluded,
        root,
        findings,
        hashes,
        plan,
        output,
        dry_run,
        fixes,
    } = input;
    let mut by_file: FxHashMap<PathBuf, Vec<&UnusedClassMemberFinding>> = FxHashMap::default();
    for finding in findings {
        if !candidate(finding) {
            continue;
        }
        if !finding.may_auto_apply_mutation() {
            push_withheld_class_member_entry(root, finding, fixes);
            continue;
        }
        if excluded.withhold_member(root, "remove_class_member", &finding.member, fixes) {
            continue;
        }
        by_file
            .entry(finding.member.path.clone())
            .or_default()
            .push(finding);
    }

    for (path, findings) in super::in_path_order(by_file) {
        apply_file(ClassMemberFileInput {
            root,
            path: &path,
            findings: &findings,
            hashes,
            plan,
            output,
            dry_run,
            fixes,
        });
    }
}

/// Emit the skip entry for a class member the gate withheld. Mirrors the
/// `remove_enum_member` entry: the shared `skip_reason` a caller already
/// branches on, plus the caveat tokens, so nothing has to parse prose.
///
/// Only a member the sidecar had already approved reaches this, so the stream
/// stays quiet on the ordinary case of a class member that was never
/// auto-fixable to begin with.
fn push_withheld_class_member_entry(
    root: &Path,
    finding: &UnusedClassMemberFinding,
    fixes: &mut Vec<serde_json::Value>,
) {
    let relative = finding
        .member
        .path
        .strip_prefix(root)
        .unwrap_or(&finding.member.path);
    let tokens: Vec<&str> = finding
        .reachability_caveats
        .iter()
        .map(|caveat| ReachabilityCaveat::token(*caveat))
        .collect();
    fixes.push(serde_json::json!({
        "type": "remove_class_member",
        "path": relative.to_string_lossy().replace('\\', "/"),
        "line": finding.member.line,
        "parent": finding.member.parent_name,
        "name": finding.member.member_name,
        "applied": false,
        "skipped": true,
        "skip_reason": SkipReason::LowConfidenceIncompleteAnalysis.as_wire_str(),
        "help": SkipReason::LowConfidenceIncompleteAnalysis.help(),
        "reachability_caveats": tokens,
    }));
}

struct ClassMemberFileInput<'a, 'reader> {
    root: &'a Path,
    path: &'a Path,
    findings: &'a [&'a UnusedClassMemberFinding],
    hashes: &'a CapturedHashes,
    plan: &'a mut FixPlan<'reader>,
    output: OutputFormat,
    dry_run: bool,
    fixes: &'a mut Vec<serde_json::Value>,
}

fn apply_file(input: ClassMemberFileInput<'_, '_>) {
    let ClassMemberFileInput {
        root,
        path,
        findings,
        hashes,
        plan,
        output,
        dry_run,
        fixes,
    } = input;
    let Some((content, metadata)) = read_source_snapshot(root, path, hashes, plan) else {
        return;
    };
    if skip_generated_source(root, path, &content, plan) {
        return;
    }
    let bom_offset = usize::from(metadata.had_bom) * '\u{FEFF}'.len_utf8();
    let Some(mut planned) = plan_members(&content, findings, bom_offset) else {
        plan.skip(path.to_path_buf(), SkipReason::ContentChanged);
        return;
    };
    planned.sort_by_key(|member| member.range.start);
    let ranges: Vec<Range<usize>> = planned.iter().map(|member| member.range.clone()).collect();
    let boundary_edits = boundary_edits(&content, &ranges);

    let relative = path.strip_prefix(root).unwrap_or(path);
    for (member, boundary) in planned.iter().zip(boundary_edits).rev() {
        let edit = SourceEdit {
            start: boundary.range.start,
            end: boundary.range.end,
            replacement: boundary.replacement,
        };
        if plan.sources_mut().queue(path, vec![edit]) != QueueOutcome::Queued {
            continue;
        }
        record_fix(
            (output, dry_run),
            (&mut *plan, path),
            relative,
            member.finding,
            member.decision,
            fixes,
        );
    }
}

fn plan_members<'a>(
    content: &str,
    findings: &'a [&'a UnusedClassMemberFinding],
    bom_offset: usize,
) -> Option<Vec<PlannedMember<'a>>> {
    let mut planned: Vec<PlannedMember<'a>> = Vec::new();
    for finding in findings {
        let decision = finding.semantic.as_ref()?;
        if decision.decision != SemanticCandidateDecisionKind::ConfirmedNoStaticReferences
            || !decision.closed_world_eligible
            || !decision.edit_blockers.is_empty()
            || decision.subject.line != finding.member.line
            || decision.subject.col != finding.member.col
            || decision.subject.local_name != finding.member.member_name
            || decision.subject.owner.as_deref() != Some(finding.member.parent_name.as_str())
        {
            return None;
        }
        let guard = decision.edit_guard.as_ref()?;
        let exact = adjusted_guard_range(guard, bom_offset, content.len())?;
        if !content.is_char_boundary(exact.start)
            || !content.is_char_boundary(exact.end)
            || content_hash(&content.as_bytes()[exact.clone()]) != guard.declaration_sha256
        {
            return None;
        }
        let range = expand_declaration_range(content, exact);
        if planned
            .iter()
            .any(|existing| ranges_overlap(&existing.range, &range))
        {
            return None;
        }
        planned.push(PlannedMember {
            finding,
            decision,
            range,
        });
    }
    Some(planned)
}

fn adjusted_guard_range(
    guard: &SemanticEditGuard,
    bom_offset: usize,
    content_len: usize,
) -> Option<Range<usize>> {
    let start = guard.start.checked_sub(bom_offset)?;
    let end = guard.end.checked_sub(bom_offset)?;
    (start < end && end <= content_len).then_some(start..end)
}

fn expand_declaration_range(content: &str, exact: Range<usize>) -> Range<usize> {
    let bytes = content.as_bytes();
    let line_start = bytes[..exact.start]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    let prefix_is_indent = bytes[line_start..exact.start]
        .iter()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'));
    let line_end = bytes[exact.end..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map(|offset| exact.end + offset);
    let suffix_end = line_end.unwrap_or(bytes.len());
    let suffix_is_whitespace = bytes[exact.end..suffix_end]
        .iter()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'));
    if prefix_is_indent && suffix_is_whitespace {
        let end = line_end.map_or(suffix_end, |index| index + 1);
        return line_start..consume_one_blank_line(bytes, end);
    }
    exact
}

fn consume_one_blank_line(bytes: &[u8], start: usize) -> usize {
    let Some(next_newline) = bytes[start..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map(|offset| start + offset)
    else {
        return start;
    };
    if bytes[start..next_newline]
        .iter()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'))
    {
        next_newline + 1
    } else {
        start
    }
}

fn ranges_overlap(left: &Range<usize>, right: &Range<usize>) -> bool {
    left.start < right.end && right.start < left.end
}

fn record_fix(
    (output, dry_run): (OutputFormat, bool),
    (plan, path): (&mut FixPlan<'_>, &Path),
    relative: &Path,
    finding: &UnusedClassMemberFinding,
    decision: &SemanticCandidateDecision,
    fixes: &mut Vec<serde_json::Value>,
) {
    if !matches!(output, OutputFormat::Json) {
        let action = if dry_run { "Would remove" } else { "Removed" };
        let text = format!(
            "{action} class member from {}:{} `{}.{}`: {}",
            relative.to_string_lossy().replace('\\', "/"),
            finding.member.line,
            finding.member.parent_name,
            finding.member.member_name,
            decision.explanation,
        );
        plan.preview(path, finding.member.line as usize, text);
    }
    let mut record = serde_json::json!({
        "type": "remove_class_member",
        "path": relative.to_string_lossy().replace('\\', "/"),
        "line": finding.member.line,
        "parent": finding.member.parent_name,
        "name": finding.member.member_name,
        "semantic_decision": "confirmed-no-static-references",
        "closed_world_eligible": true,
        "explanation": decision.explanation,
    });
    if !dry_run {
        record["applied"] = serde_json::Value::Bool(true);
    }
    fixes.push(record);
}

pub(super) mod boundary {
    //! Statement boundaries around a removed class member.
    //!
    //! A class field with no `;` ends at a line break only when the next token
    //! cannot continue its initializer or type (automatic semicolon insertion).
    //! When the removed member was that next token, the following kept member can
    //! join the field: `value = 1` followed by `[key]() {}` reads as
    //! `value = 1[key]() {}`. An empty `;` class element is always valid, so the
    //! fixer puts one in front of such a member.

    use std::ops::Range;

    /// Replacement for one removed member range.
    pub(super) struct BoundaryEdit {
        pub(super) range: Range<usize>,
        pub(super) replacement: String,
    }

    /// Compute the edit for each removed range. `ranges` must be sorted by start
    /// and must not overlap. The result has the same order and length.
    pub(super) fn boundary_edits(content: &str, ranges: &[Range<usize>]) -> Vec<BoundaryEdit> {
        let bytes = content.as_bytes();
        let mut edits = Vec::with_capacity(ranges.len());
        let mut run_start: Option<usize> = None;
        for (index, range) in ranges.iter().enumerate() {
            let boundary_start = *run_start.get_or_insert(range.start);
            let next_token = next_token_start(bytes, range.end);
            let followed_by_removed = ranges
                .get(index + 1)
                .is_some_and(|next| next_token.is_none_or(|token| next.start <= token));
            if followed_by_removed {
                edits.push(plain_removal(range));
                continue;
            }
            run_start = None;
            let needs_semicolon = next_token.is_some_and(|token| {
                starts_a_continuation(&content[token..])
                    && !previous_token_ends_element(bytes, boundary_start)
            });
            if !needs_semicolon {
                edits.push(plain_removal(range));
                continue;
            }
            let token = next_token.unwrap_or(range.end);
            edits.push(semicolon_edit(content, range, token));
        }
        edits
    }

    fn plain_removal(range: &Range<usize>) -> BoundaryEdit {
        BoundaryEdit {
            range: range.clone(),
            replacement: String::new(),
        }
    }

    fn semicolon_edit(content: &str, range: &Range<usize>, token: usize) -> BoundaryEdit {
        let bytes = content.as_bytes();
        let whole_lines = range.start == 0 || bytes[range.start - 1] == b'\n';
        if !whole_lines {
            return BoundaryEdit {
                range: range.clone(),
                replacement: ";".to_string(),
            };
        }
        let indent_len = bytes[range.start..range.end]
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        let indent = &content[range.start..range.start + indent_len];
        if bytes[range.end..token].iter().all(u8::is_ascii_whitespace) {
            // `;` goes directly in front of the kept member, in the place of its
            // own indentation.
            return BoundaryEdit {
                range: range.start..token,
                replacement: format!("{indent};"),
            };
        }
        let line_ending = if content[..range.end].ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        BoundaryEdit {
            range: range.clone(),
            replacement: format!("{indent};{line_ending}"),
        }
    }

    /// Offset of the first byte after `from` that is not whitespace or a comment.
    pub(in crate::fix_plan) fn next_token_start(bytes: &[u8], from: usize) -> Option<usize> {
        let mut index = from;
        while index < bytes.len() {
            match bytes[index] {
                byte if byte.is_ascii_whitespace() => index += 1,
                b'/' if bytes.get(index + 1) == Some(&b'/') => {
                    index = bytes[index..]
                        .iter()
                        .position(|byte| *byte == b'\n')
                        .map_or(bytes.len(), |offset| index + offset + 1);
                }
                b'/' if bytes.get(index + 1) == Some(&b'*') => {
                    let close = bytes[index + 2..]
                        .windows(2)
                        .position(|pair| pair == b"*/")?;
                    index += 2 + close + 2;
                }
                _ => return Some(index),
            }
        }
        None
    }

    /// True when the text at the next kept token can continue an expression or a
    /// type on the line before it. Other tokens (an identifier other than `in`
    /// and `instanceof`, `#`, a quote, a digit, `@`, `}`, `;`) cannot, so the
    /// line break still ends the field.
    pub(in crate::fix_plan) fn starts_a_continuation(rest: &str) -> bool {
        let Some(first) = rest.bytes().next() else {
            return false;
        };
        if matches!(
            first,
            b'[' | b'('
                | b'`'
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'<'
                | b'?'
                | b'!'
                | b'='
                | b','
                | b'/'
        ) {
            return true;
        }
        let word_len = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'))
            .count();
        // TypeScript does not continue an expression with `as` or `satisfies`
        // after a line break, so only the operator keywords count.
        matches!(&rest[..word_len], "in" | "instanceof")
    }

    /// True when the last token before `start` is `;` or the `{` that opens the
    /// class body. A `}` can end a method body or an initializer such as
    /// `function () {}`, so it does not count. The scan does not read comments,
    /// strings or regular expressions, so a last line with `//` in it or a last
    /// token `*/` gives `false`. The fixer then adds a `;`, which is always
    /// valid in a class body.
    fn previous_token_ends_element(bytes: &[u8], start: usize) -> bool {
        let text = &bytes[..start];
        let Some(last) = text.iter().rposition(|byte| !byte.is_ascii_whitespace()) else {
            return false;
        };
        let line_start = text[..last]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        let line = &text[line_start..=last];
        if line.ends_with(b"*/") || line.windows(2).any(|pair| pair == b"//") {
            return false;
        }
        matches!(text[last], b';' | b'{')
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn apply(content: &str, ranges: &[Range<usize>]) -> String {
            let mut text = content.to_string();
            for edit in boundary_edits(content, ranges).into_iter().rev() {
                text.replace_range(edit.range, &edit.replacement);
            }
            text
        }

        fn line_range(content: &str, line: &str) -> Range<usize> {
            let start = content.find(line).unwrap();
            start..start + line.len()
        }

        #[test]
        fn puts_one_semicolon_after_a_run_of_removed_members() {
            let content = "class A {\n  v = 1\n  a() {}\n\n\n  b() {}\n  [k]() {}\n}\n";
            let ranges = [
                line_range(content, "  a() {}\n"),
                line_range(content, "  b() {}\n"),
            ];
            assert_eq!(
                apply(content, &ranges),
                "class A {\n  v = 1\n\n\n  ;[k]() {}\n}\n"
            );
        }

        #[test]
        fn keeps_a_comment_before_the_next_member() {
            let content = "class A {\n  v = 1\n  a() {}\n  // note\n  [k]() {}\n}\n";
            let ranges = [line_range(content, "  a() {}\n")];
            assert_eq!(
                apply(content, &ranges),
                "class A {\n  v = 1\n  ;\n  // note\n  [k]() {}\n}\n"
            );
        }

        #[test]
        fn treats_only_an_operator_keyword_as_a_continuation() {
            assert!(starts_a_continuation("in(): void {}"));
            assert!(starts_a_continuation("instanceof(): void {}"));
            assert!(!starts_a_continuation("inner(): void {}"));
            assert!(!starts_a_continuation("as(): void {}"));
            assert!(!starts_a_continuation("satisfies(): void {}"));
            assert!(!starts_a_continuation("#secret = 1"));
            assert!(!starts_a_continuation("}"));
        }

        /// The scan does not read comments, strings or regular expressions. A
        /// last token that could be the end of a comment gives `false`, so the
        /// fixer adds a `;`, which is always valid.
        #[test]
        fn treats_a_possible_comment_end_as_an_open_field() {
            let ends = |before: &str| previous_token_ends_element(before.as_bytes(), before.len());
            assert!(!ends("class A {\n  v = 1 // see {\n"));
            assert!(!ends("class A {\n  v = 1 /* x; */\n"));
            assert!(!ends("class A {\n  v = 1; // note\n"));
            assert!(!ends("class A {\n  v = \"a;//\"\n"));
            assert!(!ends("class A {\n  /** doc */ v = /a*/\n"));
            assert!(!ends("class A {\n  v = `{//`\n"));
            assert!(!ends("class A {\n  v = 1 /* x; /* y */\n"));
            assert!(!ends("class A {\n  v = 1\n"));
            assert!(!ends("class A {\n  m() {}\n"));
            assert!(ends("class A {\n  v = 1;\n"));
            assert!(ends("class A {\n"));
        }

        #[test]
        fn keeps_crlf_line_endings() {
            let content = "class A {\r\n  v = 1\r\n  a() {}\r\n  /* c */ [k]() {}\r\n}\r\n";
            let ranges = [line_range(content, "  a() {}\r\n")];
            assert_eq!(
                apply(content, &ranges),
                "class A {\r\n  v = 1\r\n  ;\r\n  /* c */ [k]() {}\r\n}\r\n"
            );
        }
    }
}
use boundary::boundary_edits;
#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::extract::MemberKind;
    use fallow_types::results::UnusedMember;
    use fallow_types::semantic::{
        SemanticCandidateDecision, SemanticCompleteness, SemanticNamespace, SemanticSymbol,
    };

    fn eligible_finding(path: PathBuf, source: &str) -> UnusedClassMemberFinding {
        let start = source.find("execute").unwrap();
        let end = source[start..].find('}').unwrap() + start + 1;
        let mut finding = UnusedClassMemberFinding::with_actions(UnusedMember {
            path,
            parent_name: "Worker".to_string(),
            member_name: "execute".to_string(),
            kind: MemberKind::ClassMethod,
            line: 2,
            col: 2,
        });
        finding.set_semantic_decision(SemanticCandidateDecision {
            query_id: 0,
            subject: SemanticSymbol {
                path: PathBuf::from("src/worker.ts"),
                namespace: SemanticNamespace::Value,
                declaration_kind: "class_method".to_string(),
                exported_name: "execute".to_string(),
                local_name: "execute".to_string(),
                owner: Some("Worker".to_string()),
                line: 2,
                col: 2,
            },
            decision: SemanticCandidateDecisionKind::ConfirmedNoStaticReferences,
            status: SemanticCompleteness::Complete,
            owning_projects: vec!["tsconfig.json".to_string()],
            evidence: Vec::new(),
            contract: None,
            framework_contract: None,
            closed_world_eligible: true,
            edit_guard: Some(SemanticEditGuard {
                start,
                end,
                declaration_sha256: content_hash(&source.as_bytes()[start..end]),
            }),
            edit_blockers: Vec::new(),
            reason_code: None,
            explanation: "Guarded fix is available.".to_string(),
            actions: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            omissions: Vec::new(),
        });
        finding
    }

    #[test]
    fn expands_a_standalone_member_to_its_whole_source_line() {
        let source = "class Worker {\n  execute(): void {}\n  keep(): void {}\n}\n";
        let start = source.find("execute").unwrap();
        let end = source[start..].find('}').unwrap() + start + 1;
        let range = expand_declaration_range(source, start..end);

        assert_eq!(&source[range], "  execute(): void {}\n");
    }

    #[test]
    fn keeps_an_inline_member_removal_bounded_to_the_declaration() {
        let source = "class Worker { execute(): void {} keep(): void {} }\n";
        let start = source.find("execute").unwrap();
        let end = source[start..].find('}').unwrap() + start + 1;
        let range = expand_declaration_range(source, start..end);

        assert_eq!(&source[range], "execute(): void {}");
    }

    #[test]
    fn applies_an_eligible_guarded_member_and_preserves_the_used_sibling() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("src/worker.ts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let source = "class Worker {\n  execute(): void {}\n\n  keep(): void {}\n}\n";
        std::fs::write(&path, source).unwrap();
        let finding = eligible_finding(path.clone(), source);
        let mut hashes = CapturedHashes::default();
        hashes.insert(path.clone(), xxhash_rust::xxh3::xxh3_64(source.as_bytes()));
        let mut plan = FixPlan::for_root(directory.path()).unwrap();
        let mut fixes = Vec::new();

        apply_class_member_fixes(ClassMemberFixInput {
            excluded: &Scan::default(),
            root: directory.path(),
            findings: &[finding],
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: false,
            fixes: &mut fixes,
        });
        let outcome = plan.commit();

        assert!(outcome.failed.is_empty());
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "class Worker {\n  keep(): void {}\n}\n"
        );
        assert_eq!(
            fixes[0]["semantic_decision"],
            "confirmed-no-static-references"
        );
        assert_eq!(fixes[0]["applied"], true);
    }

    fn apply_one_member_fix(source: &str) -> String {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("src/worker.ts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, source).unwrap();
        let finding = eligible_finding(path.clone(), source);
        let mut hashes = CapturedHashes::default();
        hashes.insert(path.clone(), xxhash_rust::xxh3::xxh3_64(source.as_bytes()));
        let mut plan = FixPlan::for_root(directory.path()).unwrap();
        let mut fixes = Vec::new();
        apply_class_member_fixes(ClassMemberFixInput {
            excluded: &Scan::default(),
            root: directory.path(),
            findings: &[finding],
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: false,
            fixes: &mut fixes,
        });
        assert!(plan.commit().failed.is_empty());
        std::fs::read_to_string(path).unwrap()
    }

    fn parses_as_typescript(text: &str) -> bool {
        let allocator = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, text, oxc_span::SourceType::ts()).parse();
        !parsed.fatal_error && !parsed.diagnostics.has_errors()
    }

    /// A field with no `;` ends at the next line only because the next token
    /// cannot continue its expression. When the removed method was that next
    /// token, a following member that starts with `[`, `*` or `(` joins the
    /// field and changes or breaks the class.
    #[test]
    fn keeps_a_statement_boundary_after_a_field_without_a_semicolon() {
        for (source, expected) in [
            (
                "class Worker {\n  value = 1\n  execute(): void {}\n  [Symbol.iterator](): void {}\n}\n",
                "class Worker {\n  value = 1\n  ;[Symbol.iterator](): void {}\n}\n",
            ),
            (
                "class Worker {\n  value = 1\n  execute(): void {}\n\n  *items(): Generator<number> {}\n}\n",
                "class Worker {\n  value = 1\n  ;*items(): Generator<number> {}\n}\n",
            ),
            (
                "class Worker {\n  value: number\n  execute(): void {}\n  ['key']: string\n}\n",
                "class Worker {\n  value: number\n  ;['key']: string\n}\n",
            ),
            (
                "class Worker { value = 1\n  execute(): void {} ['key'] = 2 }\n",
                "class Worker { value = 1\n  ; ['key'] = 2 }\n",
            ),
        ] {
            assert!(parses_as_typescript(source), "{source:?}");
            let fixed = apply_one_member_fix(source);
            assert_eq!(fixed, expected);
            assert!(parses_as_typescript(&fixed), "{fixed:?}");
        }
    }

    #[test]
    fn adds_no_semicolon_when_the_boundary_is_already_explicit() {
        for (source, expected) in [
            (
                "class Worker {\n  value = 1;\n  execute(): void {}\n  [Symbol.iterator](): void {}\n}\n",
                "class Worker {\n  value = 1;\n  [Symbol.iterator](): void {}\n}\n",
            ),
            (
                "class Worker {\n  execute(): void {}\n  [Symbol.iterator](): void {}\n}\n",
                "class Worker {\n  [Symbol.iterator](): void {}\n}\n",
            ),
            (
                "class Worker {\n  value = 1\n  execute(): void {}\n  keep(): void {}\n}\n",
                "class Worker {\n  value = 1\n  keep(): void {}\n}\n",
            ),
        ] {
            assert_eq!(apply_one_member_fix(source), expected);
        }
    }

    #[test]
    fn class_member_fixes_follow_path_order() {
        let directory = tempfile::tempdir().unwrap();
        let source = "class Worker {\n  execute(): void {}\n\n  keep(): void {}\n}\n";
        let mut hashes = CapturedHashes::default();
        let findings: Vec<UnusedClassMemberFinding> = ["h", "c", "f", "a", "g", "b", "e", "d"]
            .iter()
            .map(|name| {
                let path = directory.path().join(format!("{name}.ts"));
                std::fs::write(&path, source).unwrap();
                hashes.insert(path.clone(), xxhash_rust::xxh3::xxh3_64(source.as_bytes()));
                eligible_finding(path, source)
            })
            .collect();
        let mut plan = FixPlan::for_root(directory.path()).unwrap();
        let mut fixes = Vec::new();

        apply_class_member_fixes(ClassMemberFixInput {
            excluded: &Scan::default(),
            root: directory.path(),
            findings: &findings,
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: true,
            fixes: &mut fixes,
        });

        let paths: Vec<&str> = fixes
            .iter()
            .map(|fix| fix["path"].as_str().unwrap())
            .collect();
        assert_eq!(
            paths,
            [
                "a.ts", "b.ts", "c.ts", "d.ts", "e.ts", "f.ts", "g.ts", "h.ts"
            ]
        );
    }

    #[test]
    fn refuses_an_eligible_guarded_class_property() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("src/worker.ts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let source = "class Worker {\n  execute = 1;\n  keep = 2;\n}\n";
        std::fs::write(&path, source).unwrap();
        let start = source.find("execute").unwrap();
        let end = source[start..].find(';').unwrap() + start + 1;
        let mut finding = eligible_finding(path.clone(), source);
        finding.member.kind = MemberKind::ClassProperty;
        let decision = finding.semantic.as_mut().unwrap();
        decision.subject.declaration_kind = "class_property".to_string();
        decision.edit_guard = Some(SemanticEditGuard {
            start,
            end,
            declaration_sha256: content_hash(&source.as_bytes()[start..end]),
        });
        let mut hashes = CapturedHashes::default();
        hashes.insert(path.clone(), xxhash_rust::xxh3::xxh3_64(source.as_bytes()));
        let mut plan = FixPlan::for_root(directory.path()).unwrap();
        let mut fixes = Vec::new();

        apply_class_member_fixes(ClassMemberFixInput {
            excluded: &Scan::default(),
            root: directory.path(),
            findings: &[finding],
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: false,
            fixes: &mut fixes,
        });
        let outcome = plan.commit();

        assert!(outcome.failed.is_empty());
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "class Worker {\n  execute = 1;\n  keep = 2;\n}\n"
        );
        assert!(fixes.is_empty());
    }

    #[test]
    fn refuses_a_stale_semantic_declaration_guard() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("src/worker.ts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let analyzed = "class Worker {\n  execute(): void {}\n}\n";
        let changed = "class Worker {\n  execute(value: string): void {}\n}\n";
        std::fs::write(&path, changed).unwrap();
        let finding = eligible_finding(path.clone(), analyzed);
        let mut hashes = CapturedHashes::default();
        hashes.insert(path.clone(), xxhash_rust::xxh3::xxh3_64(changed.as_bytes()));
        let mut plan = FixPlan::for_root(directory.path()).unwrap();
        let mut fixes = Vec::new();

        apply_class_member_fixes(ClassMemberFixInput {
            excluded: &Scan::default(),
            root: directory.path(),
            findings: &[finding],
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: false,
            fixes: &mut fixes,
        });

        assert_eq!(plan.skipped().len(), 1);
        assert_eq!(plan.skipped()[0].reason, SkipReason::ContentChanged);
        assert!(fixes.is_empty());
        assert_eq!(std::fs::read_to_string(path).unwrap(), changed);
    }

    #[test]
    fn refuses_a_class_member_with_an_edit_blocker() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("src/worker.ts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let source = "class Worker {\n  /** Registered by host. */\n  execute(): void {}\n}\n";
        std::fs::write(&path, source).unwrap();
        let mut finding = eligible_finding(path.clone(), source);
        finding.member.line = 3;
        let decision = finding.semantic.as_mut().unwrap();
        decision.subject.line = 3;
        decision.edit_blockers = vec![fallow_types::semantic::SemanticEditBlocker::AttachedComment];
        let mut hashes = CapturedHashes::default();
        hashes.insert(path.clone(), xxhash_rust::xxh3::xxh3_64(source.as_bytes()));
        let mut plan = FixPlan::for_root(directory.path()).unwrap();
        let mut fixes = Vec::new();

        apply_class_member_fixes(ClassMemberFixInput {
            excluded: &Scan::default(),
            root: directory.path(),
            findings: &[finding],
            hashes: &hashes,
            plan: &mut plan,
            output: OutputFormat::Json,
            dry_run: false,
            fixes: &mut fixes,
        });
        let outcome = plan.commit();

        assert!(outcome.failed.is_empty());
        assert!(fixes.is_empty());
        assert_eq!(std::fs::read_to_string(path).unwrap(), source);
    }
}
