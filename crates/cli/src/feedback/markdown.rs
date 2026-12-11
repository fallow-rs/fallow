//! Markdown handling for the feedback message.
//!
//! The first line of the message becomes the issue title, and the message
//! becomes the `### Summary` section of the issue body. A message in Markdown
//! can start with a heading and can hold headings of its own. A heading
//! marker in the title shows as a literal `#` on GitHub. A `#` or `##`
//! heading in the body shows larger than the `###` sections of the report.

/// The deepest heading level of Markdown.
const MAX_LEVEL: usize = 6;
/// The level of the highest heading in the message, one level below the
/// `###` sections of the report.
const TOP_MESSAGE_LEVEL: usize = 4;

/// The message split into the title text and the summary text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Message {
    pub(super) title: String,
    pub(super) summary: String,
}

/// Split `message` into the title text and the summary text.
///
/// The title is the first line without its Markdown markers. When the first
/// line is a heading, the summary leaves it out. The headings of the summary
/// move down, so that the highest one is a `####` heading. Lines in fenced
/// code blocks do not change.
pub(super) fn split_message(message: &str) -> Message {
    let lines = setext_to_atx(message);
    let Some(first) = lines.first() else {
        return Message {
            title: String::new(),
            summary: String::new(),
        };
    };
    let (title, rest) = match atx_heading(first) {
        Some((_, text)) if !text.is_empty() => (text.to_owned(), &lines[1..]),
        _ => (strip_line_markers(first).to_owned(), lines.as_slice()),
    };
    let rest: Vec<&str> = rest
        .iter()
        .map(String::as_str)
        .skip_while(|line| line.trim().is_empty())
        .collect();
    let summary = if rest.is_empty() {
        title.clone()
    } else {
        demote_headings(&rest)
    };
    Message { title, summary }
}

/// Cut `text` to at most `max` characters at a word boundary, and add `...`.
/// A text without a space before the limit is cut at the limit.
pub(super) fn truncate_words(text: &str, max: usize) -> String {
    let Some((limit, _)) = text.char_indices().nth(max) else {
        return text.to_owned();
    };
    let head = &text[..limit];
    let next_is_space = text[limit..].starts_with(char::is_whitespace);
    let cut = if next_is_space {
        head
    } else {
        head.rfind(char::is_whitespace)
            .map_or(head, |space| &head[..space])
    };
    let cut = cut.trim_end_matches(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | ':'));
    let cut = if cut.is_empty() { head } else { cut };
    format!("{cut}...")
}

/// Leading block markers that do not belong in a title: blockquote markers
/// and list bullets.
fn strip_line_markers(line: &str) -> &str {
    let mut text = line.trim();
    loop {
        let next = text
            .strip_prefix('>')
            .or_else(|| {
                ["- ", "* ", "+ "]
                    .iter()
                    .find_map(|marker| text.strip_prefix(marker))
            })
            .map(str::trim_start);
        match next {
            Some(rest) if !rest.is_empty() => text = rest,
            _ => return text,
        }
    }
}

/// The level and the text of an ATX heading such as `## Text ##`.
fn atx_heading(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let level = rest.len() - rest.trim_start_matches('#').len();
    if level == 0 || level > MAX_LEVEL {
        return None;
    }
    let after = &rest[level..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let text = after.trim();
    let without_close = text.trim_end_matches('#');
    let text = if without_close.is_empty() {
        without_close
    } else if without_close.ends_with([' ', '\t']) {
        without_close.trim_end()
    } else {
        text
    };
    Some((level, text))
}

/// Tracks fenced code blocks, line by line.
#[derive(Default)]
struct Fences {
    open: Option<(char, usize)>,
}

impl Fences {
    /// Feed one line. Returns true when the line is a fence line or a line
    /// inside a fenced code block.
    fn is_code(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start_matches(' ');
        let fence = if line.len() - trimmed.len() > 3 {
            None
        } else {
            ['`', '~'].into_iter().find_map(|ch| {
                let len = trimmed.len() - trimmed.trim_start_matches(ch).len();
                (len >= 3).then_some((ch, len))
            })
        };
        match (self.open, fence) {
            (Some((open_ch, open_len)), Some((ch, len)))
                if ch == open_ch && len >= open_len && trimmed[len..].trim().is_empty() =>
            {
                self.open = None;
                true
            }
            (Some(_), _) => true,
            (None, Some((ch, len))) => {
                self.open = Some((ch, len));
                true
            }
            (None, None) => false,
        }
    }
}

/// The level of a setext underline: `===` is level 1, `---` is level 2.
fn setext_level(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    if line.len() - line.trim_start_matches(' ').len() > 3 || trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().all(|ch| ch == '=') {
        Some(1)
    } else if trimmed.chars().all(|ch| ch == '-') {
        Some(2)
    } else {
        None
    }
}

/// A line that can start a paragraph, and so can be the text of a setext
/// heading. List items, blockquotes, headings and indented code cannot.
fn starts_paragraph(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    line.len() - trimmed.len() <= 3
        && !trimmed.is_empty()
        && atx_heading(line).is_none()
        && !trimmed.starts_with('>')
        && !["- ", "* ", "+ "]
            .iter()
            .any(|marker| trimmed.starts_with(marker))
        && setext_level(line).is_none()
}

/// The lines of `text`, with each setext heading written as an ATX heading,
/// so that one rule can move every heading down.
fn setext_to_atx(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut fences = Fences::default();
    // The index in `out` of the first line of the open paragraph.
    let mut paragraph: Option<usize> = None;
    for line in text.lines() {
        if fences.is_code(line) {
            paragraph = None;
            out.push(line.to_owned());
            continue;
        }
        if let (Some(start), Some(level)) = (paragraph, setext_level(line)) {
            let heading = out
                .drain(start..)
                .map(|part| part.trim().to_owned())
                .collect::<Vec<_>>()
                .join(" ");
            out.push(format!("{} {heading}", "#".repeat(level)));
            paragraph = None;
            continue;
        }
        if line.trim().is_empty() || atx_heading(line).is_some() {
            paragraph = None;
        } else if paragraph.is_none() && starts_paragraph(line) {
            paragraph = Some(out.len());
        }
        out.push(line.to_owned());
    }
    out
}

/// Move every heading outside code down, so that the highest one is a
/// `####` heading. The levels keep their order, and stop at `######`.
fn demote_headings(lines: &[&str]) -> String {
    let mut fences = Fences::default();
    let code: Vec<bool> = lines.iter().map(|line| fences.is_code(line)).collect();
    let top = lines
        .iter()
        .zip(&code)
        .filter(|&(_, &is_code)| !is_code)
        .filter_map(|(line, _)| atx_heading(line).map(|(level, _)| level))
        .min();
    let shift = top.map_or(0, |level| TOP_MESSAGE_LEVEL.saturating_sub(level));
    let mut out = String::new();
    for (line, is_code) in lines.iter().zip(code) {
        match atx_heading(line).filter(|_| !is_code && shift > 0) {
            Some((level, text)) => {
                let level = (level + shift).min(MAX_LEVEL);
                out.push_str(&"#".repeat(level));
                if !text.is_empty() {
                    out.push(' ');
                    out.push_str(text);
                }
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(message: &str) -> (String, String) {
        let Message { title, summary } = split_message(message);
        (title, summary)
    }

    #[test]
    fn a_plain_message_keeps_its_text() {
        assert_eq!(
            split("audit flags a used export\nmore detail"),
            (
                "audit flags a used export".to_owned(),
                "audit flags a used export\nmore detail".to_owned()
            )
        );
    }

    #[test]
    fn a_heading_line_is_the_title_and_leaves_the_summary() {
        let (title, summary) = split("## Title text ##\n\nBody.\n\n# Part\n\n### Detail");
        assert_eq!(title, "Title text");
        assert_eq!(summary, "Body.\n\n#### Part\n\n###### Detail");
    }

    #[test]
    fn a_heading_alone_stays_as_the_summary_text() {
        assert_eq!(
            split("# Only a title"),
            ("Only a title".to_owned(), "Only a title".to_owned())
        );
    }

    #[test]
    fn headings_keep_their_order_and_stop_at_level_six() {
        let (_, summary) = split("text\n## A\n### B\n##### C");
        assert_eq!(summary, "text\n#### A\n##### B\n###### C");
        let (_, low) = split("text\n#### A\n###### B");
        assert_eq!(low, "text\n#### A\n###### B");
    }

    #[test]
    fn code_lines_do_not_change() {
        let message =
            "text\n## A\n```sh\n# comment\n## two\n```\n~~~~\n# x\n```\n~~~~\n    # indented";
        let (_, summary) = split(message);
        assert_eq!(
            summary,
            "text\n#### A\n```sh\n# comment\n## two\n```\n~~~~\n# x\n```\n~~~~\n    # indented"
        );
    }

    #[test]
    fn hash_words_are_not_headings() {
        let (title, summary) = split("#123 fails\n#hashtag\n## A");
        assert_eq!(title, "#123 fails");
        assert_eq!(summary, "#123 fails\n#hashtag\n#### A");
    }

    #[test]
    fn setext_headings_become_demoted_atx_headings() {
        let (title, summary) = split("Title\n=====\n\nBody line one\nline two\n---\n\n- item\n---");
        assert_eq!(title, "Title");
        assert_eq!(summary, "#### Body line one line two\n\n- item\n---");
    }

    #[test]
    fn list_and_quote_markers_leave_the_title() {
        assert_eq!(split("> - a quoted item").0, "a quoted item");
        assert_eq!(split("* starred").0, "starred");
        assert_eq!(split("-").0, "-");
        assert_eq!(split("#\ntext"), ("#".to_owned(), "####\ntext".to_owned()));
    }

    #[test]
    fn titles_are_cut_at_a_word_boundary() {
        assert_eq!(truncate_words("short", 10), "short");
        assert_eq!(truncate_words("one two three", 9), "one two...");
        assert_eq!(truncate_words("one two three", 7), "one two...");
        assert_eq!(truncate_words("one two: three", 9), "one two...");
        assert_eq!(truncate_words("abcdefghij", 4), "abcd...");
        assert_eq!(truncate_words("ééé ééé", 5), "ééé...");
    }
}
