//! `fallow mutation export --export-format html`: one HTML page of the export
//! document.
//!
//! The export document is the only input, so the page and the JSON cannot
//! disagree. The page has no script: `<details>` elements and checkboxes with
//! CSS `:has()` rules do the work. Its content security policy blocks every
//! request. File names, code and test names come from the project, so each of
//! them goes through [`escape`] and stands only in text content, never in an
//! attribute, a style or a URL. The page holds short code excerpts, not the
//! full source of the document.

use std::fmt::Write as _;

use fallow_types::display_text::display_text;
use serde_json::Value;

use super::export::LineIndex;

const CSS: &str = include_str!("mutation_export_html.css");
/// The number of files with an open mutant that the page expands at first.
const MAX_EXPANDED_FILES: usize = 20;
/// The limits of a code excerpt. A minified file has one very long line.
const MAX_CONTEXT_CHARS: usize = 160;
const MAX_CHANGED_CHARS: usize = 1000;
const MAX_CHANGED_LINES: usize = 12;
/// The number of killing tests that a mutant names.
const MAX_NAMED_TESTS: usize = 3;

/// A status of the report schema.
struct Status {
    /// The value of `status` in the document, and the suffix of the CSS
    /// class and of the filter id in the style sheet.
    name: &'static str,
    label: &'static str,
    /// Whether the page shows the mutants of this status at first.
    open: bool,
}

const STATUSES: [Status; 8] = [
    status("Survived", "Survived", true),
    status("NoCoverage", "No coverage", true),
    status("Killed", "Killed", false),
    status("Timeout", "Timeout", false),
    status("CompileError", "Compile error", false),
    status("RuntimeError", "Runtime error", false),
    status("Pending", "Pending", false),
    status("Ignored", "Ignored", false),
];

const fn status(name: &'static str, label: &'static str, open: bool) -> Status {
    Status { name, label, open }
}

/// The mutant count of each entry of [`STATUSES`].
#[derive(Clone, Copy, Default)]
struct Counts([usize; STATUSES.len()]);

impl Counts {
    fn of(mutants: &[Value]) -> Self {
        let mut counts = Self::default();
        for mutant in mutants {
            if let Some(index) = status_index(mutant) {
                counts.0[index] += 1;
            }
        }
        counts
    }

    fn get(&self, name: &str) -> usize {
        STATUSES
            .iter()
            .position(|status| status.name == name)
            .map_or(0, |index| self.0[index])
    }

    fn total(&self) -> usize {
        self.0.iter().sum()
    }

    fn detected(&self) -> usize {
        self.get("Killed") + self.get("Timeout")
    }

    /// The mutants in the score of Fallow: the detected and the survived.
    fn tested(&self) -> usize {
        self.detected() + self.get("Survived")
    }

    fn has_open_mutant(&self) -> bool {
        STATUSES
            .iter()
            .zip(self.0)
            .any(|(status, count)| status.open && count > 0)
    }
}

fn status_index(mutant: &Value) -> Option<usize> {
    let name = mutant["status"].as_str()?;
    STATUSES.iter().position(|status| status.name == name)
}

/// Renders the export `document` as a complete HTML page. The same document
/// gives the same bytes.
pub fn render(document: &Value) -> String {
    let files: Vec<(&String, &[Value], &str)> = document["files"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(path, file)| {
            let mutants = file["mutants"].as_array().map_or(&[][..], Vec::as_slice);
            (path, mutants, file["source"].as_str().unwrap_or_default())
        })
        .collect();
    let mut counts = Counts::default();
    for (_, mutants, _) in &files {
        for (sum, count) in counts.0.iter_mut().zip(Counts::of(mutants).0) {
            *sum += count;
        }
    }

    let mut out = String::new();
    let _ = write!(
        out,
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>Mutation report</title>
<style>{CSS}</style>
</head>
<body>
<header>
<p class="wordmark">fallow</p>
<h1>Mutation report</h1>
<p class="muted">{mutants} in {files}. Exported with fallow {version}.</p>
</header>
<main id="report">
"#,
        mutants = plural(counts.total(), "mutant"),
        files = plural(files.len(), "file"),
        version = escape(
            document["framework"]["version"]
                .as_str()
                .unwrap_or_default()
        ),
    );
    push_completion(&mut out, &document["config"]["completion"]);
    push_scores(&mut out, &counts);
    push_filters(&mut out, &counts);
    out.push_str("<section aria-labelledby=\"files\">\n<h2 id=\"files\">Files</h2>\n");
    if files.is_empty() {
        out.push_str("<p>The report has no mutants.</p>\n");
    } else {
        out.push_str("<p class=\"muted\">Run <code>fallow mutation inspect &lt;mutant id&gt; [--report &lt;file&gt;]</code> to see each covering test of a mutant.</p>\n");
    }
    let mut expanded = 0;
    for (path, mutants, source) in files {
        let file_counts = Counts::of(mutants);
        let open = expanded < MAX_EXPANDED_FILES && file_counts.has_open_mutant();
        expanded += usize::from(open);
        push_file(&mut out, path, mutants, source, &file_counts, open);
    }
    out.push_str("</section>\n</main>\n</body>\n</html>");
    out
}

/// The caveat of a partial run, before the scores that it applies to.
fn push_completion(out: &mut String, completion: &Value) {
    let (title, text) = match completion["status"].as_str() {
        Some("complete") => return,
        Some("partial") => (
            "Partial run",
            "A survived mutant or a mutant with no coverage is not proof of a test gap, and the scores can differ from the scores of a complete run.",
        ),
        _ => (
            "Unknown completion",
            "The report does not say whether the run is complete.",
        ),
    };
    let _ = write!(
        out,
        "<section class=\"notice\" aria-labelledby=\"completion\">\n<h2 id=\"completion\">{title}</h2>\n<p>{text}</p>\n"
    );
    let reasons: Vec<String> = completion["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|reason| format!("<code>{}</code>", escape(reason)))
        .collect();
    if !reasons.is_empty() {
        let _ = writeln!(out, "<p>Reasons: {}.</p>", reasons.join(", "));
    }
    out.push_str("</section>\n");
}

fn push_scores(out: &mut String, counts: &Counts) {
    let detected = counts.detected();
    out.push_str("<section aria-labelledby=\"scores\">\n<h2 id=\"scores\">Scores</h2>\n<dl>\n");
    for (name, total, formula) in [
        (
            "Score of tested mutants",
            counts.tested(),
            "(killed + timeout) / (killed + timeout + survived). This is the score of <code>fallow mutation</code>.",
        ),
        (
            "Score with uncovered mutants",
            counts.tested() + counts.get("NoCoverage"),
            "(killed + timeout) / (killed + timeout + survived + no coverage). Other viewers of this report format show it as the total score.",
        ),
    ] {
        let _ = write!(
            out,
            "<div>\n<dt>{name}</dt>\n<dd class=\"score\">{score}</dd>\n<dd>{detected} of {mutants} detected</dd>\n<dd class=\"muted\">{formula}</dd>\n</div>\n",
            score = percent(detected, total),
            mutants = plural(total, "mutant"),
        );
    }
    out.push_str("</dl>\n<p class=\"muted\">Mutants with the status compile error, runtime error, pending or ignored count in neither score.</p>\n</section>\n");
}

fn push_filters(out: &mut String, counts: &Counts) {
    out.push_str("<fieldset>\n<legend>Mutants to show</legend>\n");
    for (Status { name, label, open }, count) in STATUSES.iter().zip(counts.0) {
        let state = match (count, open) {
            (0, _) => " disabled",
            (_, true) => " checked",
            (_, false) => "",
        };
        let _ = writeln!(
            out,
            "<label><input type=\"checkbox\" id=\"show-{name}\" autocomplete=\"off\"{state}> <span>{label}</span> <b>{count}</b></label>"
        );
    }
    out.push_str("</fieldset>\n");
}

fn push_file(
    out: &mut String,
    path: &str,
    mutants: &[Value],
    source: &str,
    counts: &Counts,
    open: bool,
) {
    let _ = write!(
        out,
        "<details class=\"file{classes}\"{open}>\n<summary><code>{path}</code> <span>{score}</span> <span>{survived} survived</span> <span>{uncovered} no coverage</span> <span>{total}</span></summary>\n",
        classes = STATUSES
            .iter()
            .zip(counts.0)
            .filter(|(_, count)| *count > 0)
            .map(|(status, _)| format!(" has-{}", status.name))
            .collect::<Vec<_>>()
            .concat(),
        open = if open { " open" } else { "" },
        path = escape(path),
        score = percent(counts.detected(), counts.tested()),
        survived = counts.get("Survived"),
        uncovered = counts.get("NoCoverage"),
        total = plural(counts.total(), "mutant"),
    );
    let _ = writeln!(
        out,
        "<p class=\"breakdown\">{}</p>\n<p class=\"empty\">No mutant of this file has a selected status.</p>\n<ol>",
        STATUSES
            .iter()
            .zip(counts.0)
            .filter(|(_, count)| *count > 0)
            .map(|(status, count)| format!("{}: {count}", status.label))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let lines = LineIndex::new(source);
    for mutant in mutants {
        push_mutant(out, mutant, source, &lines);
    }
    out.push_str("</ol>\n</details>\n");
}

fn push_mutant(out: &mut String, mutant: &Value, source: &str, lines: &LineIndex) {
    let Some(Status { name, label, .. }) = status_index(mutant).map(|index| &STATUSES[index])
    else {
        return;
    };
    let text = |key: &str| escape(mutant[key].as_str().unwrap_or_default());
    let start = &mutant["location"]["start"];
    let _ = writeln!(
        out,
        "<li class=\"s-{name}\">\n<p><b class=\"status\">{label}</b> <span>Line {line}, column {column}</span> <span>{operator}</span>{fixed} <code class=\"muted\">{id}</code></p>",
        line = start["line"],
        column = start["column"],
        operator = text("mutatorName"),
        fixed = if mutant["static"] == true {
            " <span>static</span>"
        } else {
            ""
        },
        id = text("id"),
    );
    if mutant["statusReason"].is_string() {
        let _ = writeln!(out, "<p>{}</p>", text("statusReason"));
    }
    let span = (
        lines.offset(source, start),
        lines.offset(source, &mutant["location"]["end"]),
    );
    push_change(out, source, lines, span, mutant["replacement"].as_str());
    push_tests(out, mutant);
    out.push_str("</li>\n");
}

/// The lines of the mutated code before and after the change.
fn push_change(
    out: &mut String,
    source: &str,
    lines: &LineIndex,
    (start, end): (usize, usize),
    replacement: Option<&str>,
) {
    let end = end.max(start);
    let (before, after) = lines.context(source, start, end);
    let context = (last_chars(before), first_chars(after, MAX_CONTEXT_CHARS));
    out.push_str("<pre>");
    push_side(out, ("del", "Original", '-'), &source[start..end], context);
    if let Some(replacement) = replacement {
        push_side(out, ("ins", "Mutated", '+'), replacement, context);
    }
    out.push_str("</pre>\n");
    if replacement.is_none() {
        out.push_str("<p>The report has no text for the mutated code.</p>\n");
    }
}

/// One side of a change: `changed` between the code of its first and last
/// line. A cut in the text shows as an ellipsis.
fn push_side(
    out: &mut String,
    (tag, name, sign): (&str, &str, char),
    changed: &str,
    ((before_cut, before), (after, after_cut)): ((bool, &str), (&str, bool)),
) {
    let (shown, chars_cut) = first_chars(changed, MAX_CHANGED_CHARS);
    let index = LineIndex::new(shown);
    let mut lines: Vec<&str> = index.lines(shown).take(MAX_CHANGED_LINES + 1).collect();
    let lines_cut = lines.len() > MAX_CHANGED_LINES;
    lines.truncate(MAX_CHANGED_LINES);
    let ellipsis = |cut: bool| if cut { "\u{2026}" } else { "" };
    let last = lines.len() - 1;
    let _ = write!(out, "<{tag}><span class=\"sr\">{name}: </span>");
    for (index, line) in lines.into_iter().enumerate() {
        let _ = write!(
            out,
            "<span class=\"line\"><span class=\"sign\" aria-hidden=\"true\">{sign}</span>"
        );
        if index == 0 {
            let _ = write!(out, "{}{}", ellipsis(before_cut), escape(before));
        }
        let _ = write!(out, "<b>{}</b>", escape(line));
        if index == last {
            let _ = write!(
                out,
                "{}{}{}",
                ellipsis(chars_cut || lines_cut),
                escape(after),
                ellipsis(after_cut)
            );
        }
        out.push_str("</span>");
    }
    let _ = write!(out, "</{tag}>");
}

/// The tests of a mutant: the first killing tests by name, else the number
/// of the covering tests.
fn push_tests(out: &mut String, mutant: &Value) {
    let ids = |key: &str| -> Vec<&str> {
        mutant[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    };
    let killing = ids("killedBy");
    if !killing.is_empty() {
        let names: Vec<String> = killing
            .iter()
            .take(MAX_NAMED_TESTS)
            .map(|id| format!("<code>{}</code>", escape(id)))
            .collect();
        let more = killing.len() - names.len();
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        let _ = writeln!(out, "<p>Killed by {}{more}.</p>", names.join(", "));
    }
    let covering = ids("coveredBy").len();
    if covering > 0 {
        let _ = writeln!(out, "<p>Covered by {}.</p>", plural(covering, "test"));
    }
}

/// The first `limit` characters of `text`, and whether the rest is cut.
fn first_chars(text: &str, limit: usize) -> (&str, bool) {
    text.char_indices()
        .nth(limit)
        .map_or((text, false), |(index, _)| (&text[..index], true))
}

/// The last characters of `text` up to the context limit, and whether the
/// start is cut.
fn last_chars(text: &str) -> (bool, &str) {
    text.char_indices()
        .rev()
        .nth(MAX_CONTEXT_CHARS - 1)
        .filter(|(index, _)| *index > 0)
        .map_or((false, text), |(index, _)| (true, &text[index..]))
}

/// The score in percent, in the form of the human report.
fn percent(detected: usize, total: usize) -> String {
    if total == 0 {
        return "Not scored".to_owned();
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a mutant count is far below 2^52"
    )]
    let score = detected as f64 / total as f64 * 100.0;
    format!("{score:.1}%")
}

fn plural(count: usize, noun: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{suffix}")
}

/// A project string for HTML text content. A control or bidirectional
/// override character becomes a visible escape.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in display_text(text).chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(character),
        }
    }
    out
}

#[cfg(test)]
#[path = "mutation_export_html_tests.rs"]
mod tests;
