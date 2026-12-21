//! Rewrite the tokens of suppression comments to v4 report codes.
//!
//! The rewrite changes only the token bytes, so the comment style, the reason
//! and the rest of the file stay. Each token that the rewrite cannot change
//! safely becomes a note with its file and line.

use super::support;
use std::ops::Range;
use std::path::Path;

use support::{FallowConfig, OutputFormat};

use super::files::{Edit, Plan};
use super::rule_codes::BOUNDARY_CODES;
use super::suppression_tokens::{TokenRewrite, suppression_token};

/// The text that each line suppression comment starts with.
const MARKER: &str = "fallow-ignore-";

/// A token replacement: byte offset, old length, new text.
type Replacement = (usize, usize, String);

/// The edits of the suppression comments of one file.
#[derive(Default)]
struct Rewrite {
    replacements: Vec<Replacement>,
    /// Notes that start with the 1-based line of their comment.
    notes: Vec<String>,
    /// Count a comment once even if several of its tokens change.
    changed_comments: usize,
    /// The number of comments that now name more boundary codes.
    boundary_comments: usize,
}

/// Add an edit for each analyzed source file and each `pnpm-workspace.yaml`
/// of an analyzed catalog when they have a v3 suppression token.
///
/// # Errors
///
/// Returns an error when a file cannot be read safely.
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
    let files = support::source::suppression_files(&resolved);
    let mut sources = files.sources;
    sources.sort();
    let mut boundary_comments = 0;
    for path in sources {
        let Some(edit) = plan.read_optional(&path)? else {
            continue;
        };
        if !edit.before().contains(MARKER) {
            continue;
        }
        let rewrite = rewrite_source(&path, edit.before());
        boundary_comments += add_rewrite(plan, edit, rewrite)?;
    }
    let mut workspaces = files.pnpm_workspaces;
    workspaces.sort();
    for path in workspaces {
        let Some(edit) = plan.read_optional(&path)? else {
            continue;
        };
        if edit.before().contains(MARKER) {
            let rewrite = rewrite_workspace(edit.before());
            boundary_comments += add_rewrite(plan, edit, rewrite)?;
        }
    }
    if boundary_comments > 0 {
        plan.notes.push(format!(
            "{boundary_comments} boundary suppression comments now name each boundary code \
             that the comment suppressed in v3. v4 reports a code that a comment does not \
             need as a stale suppression."
        ));
    }
    Ok(())
}

/// Add the notes and the edit of one file. Return its boundary comment count.
fn add_rewrite(plan: &mut Plan, mut edit: Edit, rewrite: Rewrite) -> Result<usize, String> {
    let display = edit.path.to_string_lossy().replace('\\', "/");
    plan.notes.extend(
        rewrite
            .notes
            .into_iter()
            .map(|note| format!("{display}:{note}")),
    );
    let after = apply(edit.before(), rewrite.replacements);
    if after != edit.before() {
        let count = rewrite.changed_comments;
        let noun = if count == 1 { "comment" } else { "comments" };
        plan.notes
            .push(format!("{display}: {count} suppression {noun} to update."));
        edit.after = after;
        plan.add(edit)?;
    }
    Ok(rewrite.boundary_comments)
}

/// Rewrite the suppression comments of one source file.
fn rewrite_source(path: &Path, source: &str) -> Rewrite {
    let mut rewrite = Rewrite::default();
    for marker in support::source::suppression_markers(path, source) {
        if let Some(targets) = marker.targets {
            rewrite.marker(source, targets, marker.line);
            continue;
        }
        let end = source[marker.offset..]
            .find(['\n', '\r'])
            .map_or(source.len(), |at| marker.offset + at);
        let changes = tokens(source, marker.offset..end)
            .iter()
            .any(|(_, token)| suppression_token(token) != TokenRewrite::Keep);
        if changes {
            rewrite.notes.push(format!(
                "{}: this marker is not in a comment that a parser confirms, so the \
                 migration does not change it. Check its tokens by hand.",
                marker.line
            ));
        }
    }
    rewrite
}

/// A `#` marker comment of `pnpm-workspace.yaml`: its line, the byte range of
/// the comment text, and the byte range of the targets.
struct YamlMarker {
    line: u32,
    comment: Range<usize>,
    targets: Range<usize>,
}

/// Rewrite the `#` suppression comments of `pnpm-workspace.yaml`.
///
/// A line that starts with `#` can be text inside a multi-line string. The
/// rewrite changes a line only when the YAML value of the file stays the
/// same without the comment text of that line.
fn rewrite_workspace(source: &str) -> Rewrite {
    let mut rewrite = Rewrite::default();
    let Ok(original) = support::yaml::parse(source) else {
        return rewrite;
    };
    let candidates = yaml_markers(source);
    let unchanged_without = |markers: &[&YamlMarker]| {
        let mut text = source.to_owned();
        for marker in markers {
            text.replace_range(marker.comment.clone(), &" ".repeat(marker.comment.len()));
        }
        support::yaml::parse(&text).as_ref() == Ok(&original)
    };
    // One parse confirms every comment in the common case.
    let all: Vec<&YamlMarker> = candidates.iter().collect();
    let all_comments = unchanged_without(&all);
    for candidate in &candidates {
        if all_comments || unchanged_without(&[candidate]) {
            rewrite.marker(source, candidate.targets.clone(), candidate.line);
        }
    }
    rewrite
}

fn yaml_markers(source: &str) -> Vec<YamlMarker> {
    let mut markers = Vec::new();
    let mut line_start = 0;
    for (line, text) in (1..).zip(source.split_inclusive('\n')) {
        let start = line_start;
        line_start += text.len();
        let Some(hash) = text
            .find('#')
            .filter(|hash| text[..*hash].trim().is_empty())
        else {
            continue;
        };
        let comment = text[hash + 1..].trim_end_matches(['\n', '\r']);
        let lead = comment.len() - comment.trim_start().len();
        let Some(marker) = ["fallow-ignore-next-line", "fallow-ignore-file"]
            .into_iter()
            .find(|marker| comment[lead..].starts_with(marker))
        else {
            continue;
        };
        let comment_start = start + hash + 1;
        markers.push(YamlMarker {
            line,
            comment: comment_start..comment_start + comment.len(),
            targets: comment_start + lead + marker.len()..comment_start + comment.len(),
        });
    }
    markers
}

impl Rewrite {
    /// Add the replacements and notes for one marker with the given target
    /// text.
    fn marker(&mut self, source: &str, targets: Range<usize>, line: u32) {
        let before = self.replacements.len();
        let file_level = source[..targets.start]
            .trim_end()
            .ends_with("fallow-ignore-file");
        let mut boundary = Vec::new();
        for (start, token) in tokens(source, targets.clone()) {
            match suppression_token(token) {
                TokenRewrite::Keep => {}
                TokenRewrite::Replace(code) => self.replacements.push((start, token.len(), code)),
                TokenRewrite::Boundary(code) => boundary.push((start, token, code)),
                TokenRewrite::Unknown => self.notes.push(unknown_note(line, token)),
            }
        }
        let separator = if source[targets].contains(',') {
            ", "
        } else {
            " "
        };
        self.expand_boundary(file_level, separator, &boundary);
        if self.replacements.len() > before {
            self.changed_comments += 1;
        }
    }

    /// v3 applies a boundary token to all three boundary rules. Name each
    /// rule that the comment can suppress, so that v4 suppresses the same
    /// findings. A next-line comment never reaches a file-level coverage
    /// finding.
    fn expand_boundary(
        &mut self,
        file_level: bool,
        separator: &str,
        boundary: &[(usize, &str, String)],
    ) {
        let Some(last) = boundary.len().checked_sub(1) else {
            return;
        };
        let wanted: &[&str] = if file_level {
            &BOUNDARY_CODES
        } else {
            &[BOUNDARY_CODES[0], BOUNDARY_CODES[2]]
        };
        let missing: Vec<&str> = wanted
            .iter()
            .copied()
            .filter(|code| boundary.iter().all(|(_, _, have)| have != code))
            .collect();
        for (index, (start, token, code)) in boundary.iter().enumerate() {
            let mut text = code.clone();
            if index == last {
                for code in &missing {
                    text.push_str(separator);
                    text.push_str(code);
                }
            }
            if text != *token {
                self.replacements.push((*start, token.len(), text));
            }
        }
        if !missing.is_empty() {
            self.boundary_comments += 1;
        }
    }
}

fn unknown_note(line: u32, token: &str) -> String {
    let hint = support::closest_known_kind_name(token)
        .map(|name| match suppression_token(name) {
            TokenRewrite::Replace(code) | TokenRewrite::Boundary(code) => code,
            TokenRewrite::Keep | TokenRewrite::Unknown => name.to_owned(),
        })
        .map(|code| format!(" Did you mean {code}?"))
        .unwrap_or_default();
    format!(
        "{line}: {token} is not a rule code.{hint} Correct or remove it. v4 reports an \
         unknown token as a stale suppression."
    )
}

fn apply(source: &str, mut replacements: Vec<Replacement>) -> String {
    replacements.sort_by_key(|(start, _, _)| *start);
    let mut text = source.to_owned();
    for (start, len, code) in replacements.into_iter().rev() {
        text.replace_range(start..start + len, &code);
    }
    text
}

/// The target tokens in `range`, with their byte offsets. The list ends at a
/// `--` reason.
fn tokens(source: &str, range: Range<usize>) -> Vec<(usize, &str)> {
    let text = &source[range.clone()];
    let mut tokens = Vec::new();
    let mut start = None;
    for (index, ch) in text.char_indices().chain([(text.len(), ' ')]) {
        let separator = ch == ',' || ch.is_whitespace();
        match (start, separator) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                let token = &text[from..index];
                if token == "--" {
                    break;
                }
                tokens.push((range.start + from, token));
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

    fn run(path: &str, source: &str) -> (String, Vec<String>) {
        let rewrite = rewrite_source(Path::new(path), source);
        (apply(source, rewrite.replacements), rewrite.notes)
    }

    #[test]
    fn tokens_become_report_codes_in_each_comment_form() {
        let source = "\
// fallow-ignore-file coverage-gaps -- tested in e2e
/* fallow-ignore-next-line unused-export, unused-dev-deps */
export const a = 1;
/** fallow-ignore-next-line weakened-tests **/
export const b = 2;
foo(); // fallow-ignore-next-line circular-dependencies
const text = \"// fallow-ignore-next-line coverage-gaps\";
const view = <pre>
// fallow-ignore-file coverage-gaps
</pre>;
";
        let (out, notes) = run("src/a.tsx", source);
        assert_eq!(
            out,
            "\
// fallow-ignore-file coverage-gaps -- tested in e2e
/* fallow-ignore-next-line unused-export, unused-dev-dependency */
export const a = 1;
/** fallow-ignore-next-line weakened-test **/
export const b = 2;
foo(); // fallow-ignore-next-line circular-dependency
const text = \"// fallow-ignore-next-line coverage-gaps\";
const view = <pre>
// fallow-ignore-file coverage-gaps
</pre>;
"
        );
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_reason_and_code_after_a_lone_carriage_return_stay() {
        let source = "// fallow-ignore-next-line coverage-gaps -- coverage-gaps are fine\nx;\n\
             // fallow-ignore-file unused-file\rconsole.log( coverage-gaps );\n";
        let (out, _) = run("src/a.ts", source);
        assert_eq!(
            out,
            "// fallow-ignore-next-line coverage-gaps -- coverage-gaps are fine\nx;\n\
             // fallow-ignore-file unused-file\rconsole.log( coverage-gaps );\n"
        );
    }

    #[test]
    fn boundary_tokens_name_each_rule_they_suppressed() {
        let source = "// fallow-ignore-file boundary-violation\n\
            // fallow-ignore-next-line boundary-calls, unused-exprt\n\
            import a from './a';\n";
        let rewrite = rewrite_source(Path::new("src/a.ts"), source);
        assert_eq!(rewrite.boundary_comments, 2);
        assert_eq!(
            apply(source, rewrite.replacements),
            "// fallow-ignore-file boundary-violation boundary-coverage boundary-call-violation\n\
             // fallow-ignore-next-line boundary-call-violation, boundary-violation, unused-exprt\n\
             import a from './a';\n"
        );
        assert_eq!(rewrite.notes.len(), 1, "{:?}", rewrite.notes);
        assert!(
            rewrite.notes[0]
                .starts_with("2: unused-exprt is not a rule code. Did you mean unused-export?"),
            "{:?}",
            rewrite.notes
        );
    }

    #[test]
    fn markup_comments_change_and_attribute_text_stays() {
        let source = "<!-- fallow-ignore-file security-sink -->\n\
            <div title=\"\n// fallow-ignore-file security-sink\n\"></div>\n";
        let (out, notes) = run("page.vue", source);
        assert_eq!(
            out,
            "<!-- fallow-ignore-file security-sinks -->\n\
             <div title=\"\n// fallow-ignore-file security-sink\n\"></div>\n"
        );
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("3: this marker is not in a comment"),
            "{notes:?}"
        );
    }

    #[test]
    fn workspace_comments_change_and_string_text_stays() {
        let source = "catalog:\n  # fallow-ignore-next-line unused-catalog-entries -- reserved\n  a: ^1.0.0\n  # fallow-ignore-next-line catalog\n  b: ^1.0.0\n  c: \"hello\n    # fallow-ignore-next-line unused-catalog-entries\"\n  # fallow-ignore-next-line unused-catalog-entri\n  d: ^1.0.0\n";
        let rewrite = rewrite_workspace(source);
        assert_eq!(
            apply(source, rewrite.replacements),
            "catalog:\n  # fallow-ignore-next-line unused-catalog-entry -- reserved\n  a: ^1.0.0\n  # fallow-ignore-next-line unused-catalog-entry\n  b: ^1.0.0\n  c: \"hello\n    # fallow-ignore-next-line unused-catalog-entries\"\n  # fallow-ignore-next-line unused-catalog-entri\n  d: ^1.0.0\n"
        );
        assert!(
            rewrite
                .notes
                .iter()
                .any(|note| note.starts_with("8: unused-catalog-entri")),
            "{:?}",
            rewrite.notes
        );
    }

    #[test]
    fn policy_tokens_keep_their_scope() {
        let (out, notes) = run(
            "src/a.ts",
            "// fallow-ignore-next-line policy-violations:pack/rule, policy-violations:oops\nx;\n",
        );
        assert_eq!(
            out,
            "// fallow-ignore-next-line policy-violation:pack/rule, policy-violations:oops\nx;\n"
        );
        assert_eq!(notes.len(), 1, "{notes:?}");
    }
}
