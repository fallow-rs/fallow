//! Rewrite the tokens of suppression comments in source files to v4 report
//! codes.
//!
//! The rewrite changes only the token bytes, so the comment style, the reason
//! and the rest of the file stay. Each token that the rewrite cannot change
//! safely becomes a note with its file and line.

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat};

use super::files::{Edit, Plan};
use super::suppression_tokens::{TokenRewrite, suppression_token};

/// The text that each line suppression comment starts with.
const MARKER: &str = "fallow-ignore-";

/// Add an edit for each analyzed source file with a v3 suppression token.
///
/// # Errors
///
/// Returns an error when a source file cannot be read safely.
pub(super) fn add_edits(plan: &mut Plan, settings: &FallowConfig) -> Result<(), String> {
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let resolved = settings.clone().resolve(
        plan.root.clone(),
        OutputFormat::Human,
        threads,
        true,
        true,
        None,
    );
    let mut files = fallow_engine::source::analysis_source_files(&resolved);
    files.sort();
    for path in files {
        let mut edit = Edit::read(&plan.root, &path)?;
        if !edit.before.contains(MARKER) {
            continue;
        }
        let (after, notes) = rewrite(&path, &edit.before);
        let display = edit.path.to_string_lossy().replace('\\', "/");
        plan.notes
            .extend(notes.into_iter().map(|note| format!("{display}:{note}")));
        if after != edit.before {
            edit.after = after;
            plan.add(edit)?;
        }
    }
    Ok(())
}

/// Rewrite the suppression tokens of one file. Each note starts with the
/// 1-based line of its comment.
fn rewrite(path: &Path, source: &str) -> (String, Vec<String>) {
    let mut replacements = Vec::new();
    let mut notes = Vec::new();
    for offset in fallow_engine::source::suppression_target_offsets(path, source) {
        let line = source[..offset].matches('\n').count() + 1;
        for (start, token) in tokens(source, offset) {
            match suppression_token(token) {
                TokenRewrite::Keep => {}
                TokenRewrite::Replace(code) => replacements.push((start, token.len(), code)),
                TokenRewrite::Boundary(code) => {
                    notes.push(format!(
                        "{line}: v3 applies {token} to the boundary-violation, boundary-coverage \
                         and boundary-call-violation rules. v4 applies {code} only to its own \
                         rule. Add the other boundary codes that this comment needs."
                    ));
                    if code != token {
                        replacements.push((start, token.len(), code));
                    }
                }
                TokenRewrite::Unknown => notes.push(format!(
                    "{line}: {token} is not a rule code. v4 reports it as a stale suppression."
                )),
            }
        }
    }
    let mut text = source.to_owned();
    for (start, len, code) in replacements.into_iter().rev() {
        text.replace_range(start..start + len, &code);
    }
    (text, notes)
}

/// The target tokens after `offset`, with their byte offsets. The list ends
/// at the end of the line, the end of the comment, or a `--` reason.
fn tokens(source: &str, offset: usize) -> Vec<(usize, &str)> {
    let rest = &source[offset..];
    let mut end = rest.find('\n').unwrap_or(rest.len());
    for close in ["*/", "-->"] {
        if let Some(at) = rest[..end].find(close) {
            end = at;
        }
    }
    let mut tokens = Vec::new();
    let mut start = None;
    for (index, ch) in rest[..end].char_indices().chain([(end, ' ')]) {
        let separator = ch == ',' || ch.is_whitespace();
        match (start, separator) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                let token = &rest[from..index];
                if token == "--" {
                    break;
                }
                // A decorative `*` run of a JSDoc comment is not a token.
                if !token.bytes().all(|byte| byte == b'*') {
                    tokens.push((offset + from, token));
                }
                start = None;
            }
            _ => {}
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> (String, Vec<String>) {
        rewrite(Path::new("src/a.ts"), source)
    }

    #[test]
    fn tokens_become_report_codes_in_each_comment_form() {
        let source = "\
// fallow-ignore-file coverage-gaps -- tested in e2e
/* fallow-ignore-next-line unused-export, unused-dev-deps */
export const a = 1;
/** fallow-ignore-next-line weakened-tests **/
export const b = 2;
const text = \"// fallow-ignore-next-line coverage-gaps\";
";
        let (out, notes) = run(source);
        assert_eq!(
            out,
            "\
// fallow-ignore-file coverage-gap -- tested in e2e
/* fallow-ignore-next-line unused-export, unused-dev-dependency */
export const a = 1;
/** fallow-ignore-next-line weakened-test **/
export const b = 2;
const text = \"// fallow-ignore-next-line coverage-gaps\";
"
        );
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_reason_keeps_its_words() {
        let (out, _) =
            run("// fallow-ignore-next-line coverage-gaps -- coverage-gaps are fine\nx;\n");
        assert_eq!(
            out,
            "// fallow-ignore-next-line coverage-gap -- coverage-gaps are fine\nx;\n"
        );
    }

    #[test]
    fn boundary_and_unknown_tokens_become_notes() {
        let source =
            "x;\n// fallow-ignore-next-line boundary-calls, unused-exprt\nimport a from './a';\n";
        let (out, notes) = run(source);
        assert_eq!(
            out,
            "x;\n// fallow-ignore-next-line boundary-call-violation, unused-exprt\nimport a from './a';\n"
        );
        assert_eq!(notes.len(), 2);
        assert!(
            notes[0].starts_with("2: v3 applies boundary-calls"),
            "{notes:?}"
        );
        assert!(
            notes[1].starts_with("2: unused-exprt is not a rule code"),
            "{notes:?}"
        );
    }

    #[test]
    fn markup_comments_change() {
        let (out, _) = rewrite(
            Path::new("page.html"),
            "<!-- fallow-ignore-file coverage-gaps -->\n",
        );
        assert_eq!(out, "<!-- fallow-ignore-file coverage-gap -->\n");
    }
}
