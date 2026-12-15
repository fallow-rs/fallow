//! Markdown handling for the feedback message.
//!
//! The first line of the message becomes the issue title, and the message
//! becomes the `### Summary` section of the issue body. A message in Markdown
//! can start with a heading and can hold headings of its own. A heading
//! marker in the title shows as a literal `#` on GitHub. A `#` or `##`
//! heading in the body shows larger than the `###` sections of the report.
//!
//! The rewrite changes only the `#` marker of an ATX heading. It keeps the
//! rest of each line, so the text and the block structure do not change.
//! When the scan is not sure that a line is a heading, the line stays as it
//! is.

/// The deepest heading level of Markdown.
const MAX_LEVEL: usize = 6;
/// The level of the highest heading in the message, one level below the
/// `###` sections of the report.
const TOP_MESSAGE_LEVEL: usize = 4;
/// HTML blocks that end at their closing tag, not at a blank line.
const RAW_HTML_TAGS: [&str; 4] = ["pre", "script", "style", "textarea"];

/// The message split into the title text and the summary text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Message {
    pub(super) title: String,
    pub(super) summary: String,
}

/// Split `message` into the title text and the summary text.
///
/// The title is the first line without its Markdown markers, cut to at most
/// `max_title` characters at a word boundary. When the first line is a
/// heading and the title holds all of its text, the summary leaves it out.
/// The headings of the summary move down, so that the highest one is a
/// `####` heading.
pub(super) fn split_message(message: &str, max_title: usize) -> Message {
    let lines: Vec<&str> = message.lines().collect();
    let first = lines.first().copied().unwrap_or_default();
    let (full_title, heading_lines) = match atx_heading(first) {
        Some(heading) if !heading.text.is_empty() => (heading.text, 1),
        _ if lines.get(1).is_some_and(|next| is_setext_underline(next))
            && is_plain_paragraph_line(first) =>
        {
            (first.trim(), 2)
        }
        _ => (title_text(first), 0),
    };
    let title = truncate_words(full_title, max_title);
    let skip = if title == full_title {
        heading_lines
    } else {
        0
    };
    let rest: Vec<&str> = lines[skip..]
        .iter()
        .copied()
        .skip_while(|line| line.trim().is_empty())
        .collect();
    let summary = if rest.is_empty() {
        full_title.to_owned()
    } else {
        demote_headings(&rest)
    };
    Message { title, summary }
}

/// The closing fence for a fenced code block that `text` opens at the top
/// level and does not close. A block in a list item or a quote ends with
/// its container, so it needs no closing fence.
pub(super) fn open_fence(text: &str) -> Option<String> {
    let mut scan = Scanner::default();
    for line in text.lines() {
        scan.line(line);
    }
    match scan.state {
        State::Fence {
            ch,
            len,
            nested: false,
        } => Some(ch.to_string().repeat(len)),
        _ => None,
    }
}

/// Cut `text` to at most `max` characters at a word boundary, and add `...`.
/// A text without a space before the limit is cut at the limit.
fn truncate_words(text: &str, max: usize) -> String {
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

/// The first line without its leading quote, list and heading markers. An
/// indented code line keeps its text.
fn title_text(line: &str) -> &str {
    let mut text = line.trim();
    if leading_spaces(line) > 3 {
        return text;
    }
    loop {
        let next = text
            .strip_prefix('>')
            .map(str::trim_start)
            .or_else(|| list_marker_len(text).map(|len| text[len..].trim_start()))
            .or_else(|| atx_heading(text).map(|heading| heading.text));
        match next {
            Some(rest) if !rest.is_empty() && rest != text => text = rest,
            _ => return text,
        }
    }
}

/// An ATX heading such as `## Text ##`.
struct Heading<'a> {
    level: usize,
    /// The byte offset of the first `#`.
    start: usize,
    /// The text without the markers.
    text: &'a str,
}

fn leading_spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn atx_heading(line: &str) -> Option<Heading<'_>> {
    let start = leading_spaces(line);
    if start > 3 {
        return None;
    }
    let rest = &line[start..];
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
    Some(Heading { level, start, text })
}

/// The length of a list marker such as `- `, `* `, `+ `, `1. ` or `1) `.
fn list_marker_len(text: &str) -> Option<usize> {
    let digits = text.len()
        - text
            .trim_start_matches(|ch: char| ch.is_ascii_digit())
            .len();
    let marker = match digits {
        0 if text.starts_with(['-', '*', '+']) => 1,
        1..=9 if text[digits..].starts_with(['.', ')']) => digits + 1,
        _ => return None,
    };
    text[marker..]
        .starts_with([' ', '\t'])
        .then_some(marker + 1)
}

/// The byte length of the quote and list markers that open `line`. A run of
/// more than 3 spaces before a marker stops the scan, because such a line is
/// code or a continuation, not a new container.
fn container_prefix_len(line: &str) -> usize {
    let mut end = 0;
    loop {
        let rest = &line[end..];
        let spaces = leading_spaces(rest);
        if spaces > 3 {
            return end;
        }
        let marker = &rest[spaces..];
        if let Some(after) = marker.strip_prefix('>') {
            end += spaces + 1 + usize::from(after.starts_with(' '));
        } else if let Some(len) = list_marker_len(marker) {
            end += spaces + len;
        } else {
            return end;
        }
    }
}

fn is_setext_underline(line: &str) -> bool {
    let trimmed = line.trim();
    leading_spaces(line) <= 3
        && !trimmed.is_empty()
        && (trimmed.chars().all(|ch| ch == '=') || trimmed.chars().all(|ch| ch == '-'))
}

/// A line that can only start a paragraph, so that a setext underline below
/// it makes a heading.
fn is_plain_paragraph_line(line: &str) -> bool {
    leading_spaces(line) <= 3
        && !line.trim().is_empty()
        && !line.contains('|')
        && container_prefix_len(line) == 0
        && atx_heading(line).is_none()
        && fence_opener(line.trim_start()).is_none()
        && html_start(line.trim_start()).is_none()
        && !is_setext_underline(line)
}

/// The fence character and length of a fence opener. A backtick fence with
/// a backtick in its info string is not a fence.
fn fence_opener(text: &str) -> Option<(char, usize)> {
    ['`', '~'].into_iter().find_map(|ch| {
        let len = text.len() - text.trim_start_matches(ch).len();
        (len >= 3 && !(ch == '`' && text[len..].contains('`'))).then_some((ch, len))
    })
}

fn is_fence_closer(text: &str, ch: char, len: usize) -> bool {
    let run = text.len() - text.trim_start_matches(ch).len();
    run >= len && text[run..].trim_matches([' ', '\t']).is_empty()
}

/// Where an HTML block ends.
#[derive(Clone, Copy)]
enum HtmlEnd {
    /// At the closing tag, such as `</pre>`.
    Tag(&'static str),
    BlankLine,
}

/// The end of the HTML block that `text` starts.
fn html_start(text: &str) -> Option<HtmlEnd> {
    let rest = text.strip_prefix('<')?;
    if !rest.starts_with(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '/' | '!' | '?')) {
        return None;
    }
    let name = rest
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    Some(
        RAW_HTML_TAGS
            .into_iter()
            .find(|tag| *tag == name)
            .map_or(HtmlEnd::BlankLine, HtmlEnd::Tag),
    )
}

fn contains_closing_tag(line: &str, tag: &str) -> bool {
    line.to_ascii_lowercase().contains(&format!("</{tag}>"))
}

#[derive(Default)]
enum State {
    #[default]
    Text,
    Fence {
        ch: char,
        len: usize,
        /// The fence opened inside a quote or a list item.
        nested: bool,
    },
    Html(HtmlEnd),
}

/// Tracks code fences and HTML blocks, line by line. It errs on the side of
/// code: a line that might be code does not count as a heading.
#[derive(Default)]
struct Scanner {
    state: State,
}

impl Scanner {
    /// Feed one line. Returns the container prefix length and the heading
    /// of the line when the line is a heading outside code and HTML.
    fn line<'a>(&mut self, line: &'a str) -> Option<(usize, Heading<'a>)> {
        let prefix = container_prefix_len(line);
        let body = &line[prefix..];
        match self.state {
            State::Fence { ch, len, nested } => {
                let closer = if nested { body } else { line };
                if is_fence_closer(closer.trim_start_matches(' '), ch, len) {
                    self.state = State::Text;
                }
                None
            }
            State::Html(end) => {
                let ends = match end {
                    HtmlEnd::Tag(tag) => contains_closing_tag(line, tag),
                    HtmlEnd::BlankLine => line.trim().is_empty(),
                };
                if ends {
                    self.state = State::Text;
                }
                None
            }
            State::Text => {
                let text = body.trim_start_matches(' ');
                if let Some((ch, len)) = fence_opener(text) {
                    let nested = prefix > 0 || leading_spaces(body) > 3;
                    self.state = State::Fence { ch, len, nested };
                    return None;
                }
                if let Some(end) = html_start(text) {
                    let closed =
                        matches!(end, HtmlEnd::Tag(tag) if contains_closing_tag(line, tag));
                    if !closed {
                        self.state = State::Html(end);
                    }
                    return None;
                }
                atx_heading(body).map(|heading| (prefix, heading))
            }
        }
    }
}

/// Move every heading outside code down, so that the highest one is a
/// `####` heading. The levels keep their order, and stop at `######`. Only
/// the `#` marker changes; the rest of the line stays as it is.
fn demote_headings(lines: &[&str]) -> String {
    let mut scan = Scanner::default();
    let headings: Vec<Option<(usize, Heading<'_>)>> =
        lines.iter().map(|line| scan.line(line)).collect();
    let top = headings
        .iter()
        .flatten()
        .map(|(_, heading)| heading.level)
        .min();
    let shift = top.map_or(0, |level| TOP_MESSAGE_LEVEL.saturating_sub(level));
    let mut out = String::new();
    for (line, heading) in lines.iter().zip(&headings) {
        match heading.as_ref().filter(|_| shift > 0) {
            Some((prefix, heading)) => {
                let marker = prefix + heading.start;
                let level = (heading.level + shift).min(MAX_LEVEL);
                out.push_str(&line[..marker]);
                out.push_str(&"#".repeat(level));
                out.push_str(&line[marker + heading.level..]);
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
        let Message { title, summary } = split_message(message, 80);
        (title, summary)
    }

    fn summary(message: &str) -> String {
        split(message).1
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
    fn a_cut_heading_stays_in_the_summary() {
        let heading = format!("# {}offline only", "word ".repeat(16));
        let (title, summary) = split(&format!("{heading}\n\nSteps."));
        assert!(title.ends_with("word..."), "{title}");
        assert_eq!(summary, format!("###{heading}\n\nSteps."));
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
        assert_eq!(
            summary("text\n## A\n### B\n##### C"),
            "text\n#### A\n##### B\n###### C"
        );
        assert_eq!(summary("text\n#### A\n###### B"), "text\n#### A\n###### B");
    }

    #[test]
    fn code_lines_do_not_change() {
        let message =
            "text\n## A\n```sh\n# comment\n## two\n```\n~~~~\n# x\n```\n~~~~\n    # indented";
        assert_eq!(
            summary(message),
            "text\n#### A\n```sh\n# comment\n## two\n```\n~~~~\n# x\n```\n~~~~\n    # indented"
        );
    }

    #[test]
    fn an_indented_code_first_line_is_not_a_heading() {
        assert_eq!(
            split("    # shell comment\n    exit 1"),
            (
                "# shell comment".to_owned(),
                "    # shell comment\n    exit 1".to_owned()
            )
        );
    }

    #[test]
    fn fences_in_containers_hide_their_lines() {
        assert_eq!(
            summary("# Report\n\n- ```sh\n  # shell comment\n  ```\n\n## Actual"),
            "- ```sh\n  # shell comment\n  ```\n\n#### Actual"
        );
        assert_eq!(
            summary("# Report\n\n> ```\n> # quoted code\n> ```\n\n## Actual"),
            "> ```\n> # quoted code\n> ```\n\n#### Actual"
        );
    }

    #[test]
    fn fence_rules_follow_commonmark() {
        assert_eq!(
            summary("# Report\n\n```use `x` here\n## Actual"),
            "```use `x` here\n#### Actual"
        );
        assert_eq!(
            summary("# Report\n\n```txt\n```\u{a0}\n# data\n```\n\n## Actual"),
            "```txt\n```\u{a0}\n# data\n```\n\n#### Actual"
        );
    }

    #[test]
    fn headings_in_containers_keep_their_prefix() {
        assert_eq!(
            summary("# Report\n\n- item\n  ## Details\n  body"),
            "- item\n  #### Details\n  body"
        );
        assert_eq!(
            split("> ## Failure\n\n> ### Details"),
            (
                "Failure".to_owned(),
                "> #### Failure\n\n> ##### Details".to_owned()
            )
        );
    }

    #[test]
    fn html_blocks_do_not_change() {
        assert_eq!(
            summary("# Report\n\n<pre>\n# literal\n</pre>\n\n## Actual"),
            "<pre>\n# literal\n</pre>\n\n#### Actual"
        );
        assert_eq!(
            summary("# Report\n\n<details>\n# raw\n\n## Actual"),
            "<details>\n# raw\n\n#### Actual"
        );
    }

    #[test]
    fn other_blocks_do_not_change() {
        let message = "Build failed\n- install deps\n---\nLogs follow.";
        assert_eq!(
            split(message),
            ("Build failed".to_owned(), message.to_owned())
        );
        let table = "# Report\n\n| key | value |\n| --- | --- |\n| a | b |\n---\nDone";
        assert_eq!(
            summary(table),
            "| key | value |\n| --- | --- |\n| a | b |\n---\nDone"
        );
        assert_eq!(summary("# Report\n\nVersion #\n==="), "Version #\n===");
    }

    #[test]
    fn a_setext_first_line_is_the_title() {
        assert_eq!(
            split("Title\n=====\n\nBody."),
            ("Title".to_owned(), "Body.".to_owned())
        );
    }

    #[test]
    fn hash_words_are_not_headings() {
        let (title, summary) = split("#123 fails\n#hashtag\n## A");
        assert_eq!(title, "#123 fails");
        assert_eq!(summary, "#123 fails\n#hashtag\n#### A");
    }

    #[test]
    fn list_and_quote_markers_leave_the_title() {
        assert_eq!(split("> - a quoted item").0, "a quoted item");
        assert_eq!(split("* starred").0, "starred");
        assert_eq!(split("1. first step").0, "first step");
        assert_eq!(split("-").0, "-");
        assert_eq!(split("#\ntext"), ("#".to_owned(), "####\ntext".to_owned()));
    }

    #[test]
    fn open_fence_finds_top_level_fences_only() {
        assert_eq!(open_fence("a\n```text\nb"), Some("```".to_owned()));
        assert_eq!(open_fence("````text\n```\nb"), Some("````".to_owned()));
        assert_eq!(open_fence("~~~sh\n# c"), Some("~~~".to_owned()));
        assert_eq!(open_fence("```text\nb\n```\n"), None);
        assert_eq!(open_fence("- ```sh\n  x"), None);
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
