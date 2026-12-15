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

/// Add an edit for each analyzed source file and for `pnpm-workspace.yaml`
/// when they have a v3 suppression token.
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
    add_workspace_edit(plan)
}

/// Rewrite the suppression tokens of one file. Each note starts with the
/// 1-based line of its comment.
fn rewrite(path: &Path, source: &str) -> (String, Vec<String>) {
    let mut replacements = Vec::new();
    let mut notes = Vec::new();
    for offset in fallow_engine::source::suppression_target_offsets(path, source) {
        marker_edits(source, offset, &mut replacements, &mut notes);
    }
    (apply(source, replacements), notes)
}

/// A token replacement: byte offset, old length, new text.
type Replacement = (usize, usize, String);

/// The replacements and notes for the marker whose targets start at `offset`.
fn marker_edits(
    source: &str,
    offset: usize,
    replacements: &mut Vec<Replacement>,
    notes: &mut Vec<String>,
) {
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

fn apply(source: &str, mut replacements: Vec<Replacement>) -> String {
    replacements.sort_by_key(|(start, _, _)| *start);
    let mut text = source.to_owned();
    for (start, len, code) in replacements.into_iter().rev() {
        text.replace_range(start..start + len, &code);
    }
    text
}

/// The pnpm workspace file. Its `#` comments can suppress an unused catalog
/// entry.
const PNPM_WORKSPACE: &str = "pnpm-workspace.yaml";

/// Add an edit for the `#` suppression comments of `pnpm-workspace.yaml`.
///
/// A line that starts with `#` can be text inside a multi-line string. The
/// rewrite changes a line only when the YAML value of the file stays the
/// same without the content of that line.
fn add_workspace_edit(plan: &mut Plan) -> Result<(), String> {
    let path = plan.root.join(PNPM_WORKSPACE);
    if !path.is_file() {
        return Ok(());
    }
    let mut edit = Edit::read(&plan.root, &path)?;
    let Ok(original) = fallow_config::yaml::parse(&edit.before) else {
        return Ok(());
    };
    let mut replacements = Vec::new();
    let mut notes = Vec::new();
    let mut line_start = 0;
    for line in edit.before.split_inclusive('\n') {
        let start = line_start;
        line_start += line.len();
        let Some(hash) = line
            .find('#')
            .filter(|hash| line[..*hash].trim().is_empty())
        else {
            continue;
        };
        let comment = line[hash + 1..].trim_end_matches(['\n', '\r']);
        let lead = comment.len() - comment.trim_start().len();
        let Some(marker) = ["fallow-ignore-next-line", "fallow-ignore-file"]
            .into_iter()
            .find(|marker| comment[lead..].starts_with(marker))
        else {
            continue;
        };
        let comment_start = start + hash + 1;
        let blank = format!(
            "{}{}{}",
            &edit.before[..comment_start],
            " ".repeat(comment.len()),
            &edit.before[comment_start + comment.len()..]
        );
        if fallow_config::yaml::parse(&blank).ok() != Some(original.clone()) {
            continue;
        }
        let offset = comment_start + lead + marker.len();
        marker_edits(&edit.before, offset, &mut replacements, &mut notes);
    }
    plan.notes.extend(
        notes
            .into_iter()
            .map(|note| format!("{PNPM_WORKSPACE}:{note}")),
    );
    let after = apply(&edit.before, replacements);
    if after != edit.before {
        edit.after = after;
        plan.add(edit)?;
    }
    Ok(())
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

    #[test]
    fn workspace_comments_change_and_string_text_stays() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let source = "catalog:\n  # fallow-ignore-next-line unused-catalog-entries -- reserved\n  a: ^1.0.0\n  # fallow-ignore-next-line catalog\n  b: ^1.0.0\n  c: \"hello\n    # fallow-ignore-next-line unused-catalog-entries\"\n  # fallow-ignore-next-line unused-catalog-entri\n  d: ^1.0.0\n";
        std::fs::write(root.join(PNPM_WORKSPACE), source).unwrap();
        let mut plan = Plan::new(&root);
        add_workspace_edit(&mut plan).unwrap();
        let diff = &plan.changes()[0].diff;
        assert!(
            diff.contains("+  # fallow-ignore-next-line unused-catalog-entry -- reserved"),
            "{diff}"
        );
        assert!(
            diff.contains("+  # fallow-ignore-next-line unused-catalog-entry\n"),
            "{diff}"
        );
        assert!(!diff.contains("+    # fallow"), "{diff}");
        assert!(
            plan.notes
                .iter()
                .any(|note| note.starts_with("pnpm-workspace.yaml:8: unused-catalog-entri")),
            "{:?}",
            plan.notes
        );
    }
}
