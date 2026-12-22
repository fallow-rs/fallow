//! One reader for unified diff text.
//!
//! The reader owns the header grammar, the path decoding and the hunk state.
//! It reads a file header only outside a hunk, so an added source line such
//! as `++count;` (which arrives as `+++count;`) stays an added line. It
//! decodes the C-quoted paths of git (`"b/src/caf\303\251.ts"`) and removes
//! the tab that git writes after a path with a space.

use std::borrow::Cow;

/// The header of one file section of a unified diff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffFileHeader<'a> {
    /// Base path, from the `--- a/<path>` line.
    pub old_path: Option<Cow<'a, str>>,
    /// Head path, from the `+++ b/<path>` line. A diff without prefixes
    /// (`--no-prefix`) and a diff with the `diff.mnemonicPrefix` prefixes give
    /// the same path. A section with rename lines takes it from the
    /// `rename to` line.
    pub new_path: Option<Cow<'a, str>>,
    /// Base path of a rename. Set only when the section has a `rename from`
    /// line and a `rename to` line.
    pub renamed_from: Option<Cow<'a, str>>,
    /// The section has a `--- /dev/null` line.
    pub is_new: bool,
    /// The section has a `+++ /dev/null` line.
    pub is_deleted: bool,
}

/// One item of a unified diff, in text order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffEvent<'a> {
    /// The header of a file section. It comes before the hunks of the file.
    File(DiffFileHeader<'a>),
    /// A `@@ -a,b +c,d @@` line. A side without a length has length 1.
    Hunk {
        /// First base line of the hunk (`a`).
        old_start: u64,
        /// Number of base lines in the hunk (`b`).
        old_len: u64,
        /// First head line of the hunk (`c`).
        new_start: u64,
        /// Number of head lines in the hunk (`d`).
        new_len: u64,
    },
    /// An added line, without its `+`.
    Added(&'a str),
    /// A removed line, without its `-`.
    Removed(&'a str),
    /// An unchanged line, without its leading space.
    Context(&'a str),
    /// A `\ No newline at end of file` line.
    NoNewline,
}

/// Read `diff` as a sequence of [`DiffEvent`]s.
#[must_use]
pub fn unified_diff_events(diff: &str) -> UnifiedDiffEvents<'_> {
    UnifiedDiffEvents {
        lines: diff.lines(),
        pending: None,
        queued: None,
        in_hunk: false,
        old_left: 0,
        new_left: 0,
        saw_section: false,
        unreadable: false,
    }
}

/// The iterator of [`unified_diff_events`].
#[derive(Debug)]
pub struct UnifiedDiffEvents<'a> {
    lines: std::str::Lines<'a>,
    /// The header lines of the current section, until its first hunk.
    pending: Option<SectionLines<'a>>,
    /// The hunk that follows a `File` event of the same `@@` line.
    queued: Option<DiffEvent<'a>>,
    /// A `@@` line came after the last header line.
    in_hunk: bool,
    /// Base lines that the current hunk still expects.
    old_left: u64,
    /// Head lines that the current hunk still expects.
    new_left: u64,
    /// The text has a file section or a submodule line.
    saw_section: bool,
    /// The text has a file header or a hunk header that does not parse.
    unreadable: bool,
}

/// The header lines of one file section, as the diff writes them. The two
/// sides together show if the diff writes path prefixes, so the paths get
/// their final form only when the section is complete.
#[derive(Debug, Default)]
struct SectionLines<'a> {
    /// The text after `diff --git `.
    git_paths: Option<&'a str>,
    /// The `---` line.
    old: Option<HeaderSide<'a>>,
    /// The `+++` line.
    new: Option<HeaderSide<'a>>,
    /// The paths of the `rename from` and `rename to` lines.
    rename: NamePair<'a>,
    /// The paths of the `copy from` and `copy to` lines.
    copy: NamePair<'a>,
}

/// The two paths of a rename or a copy. Git writes them without a prefix.
#[derive(Debug, Default)]
struct NamePair<'a> {
    from: Option<Cow<'a, str>>,
    to: Option<Cow<'a, str>>,
}

impl<'a> NamePair<'a> {
    fn both(self) -> Option<(Cow<'a, str>, Cow<'a, str>)> {
        self.from.zip(self.to)
    }
}

impl<'a> Iterator for UnifiedDiffEvents<'a> {
    type Item = DiffEvent<'a>;

    fn next(&mut self) -> Option<DiffEvent<'a>> {
        if let Some(event) = self.queued.take() {
            return Some(event);
        }
        loop {
            let Some(line) = self.lines.next() else {
                // `take` clears `pending`, so the next call returns `None`.
                return self.finish_section(false).map(DiffEvent::File);
            };
            if self.in_hunk
                && let Some(event) = self.hunk_line(line)
            {
                return Some(event);
            }
            if let Some(event) = self.header_line(line) {
                return Some(event);
            }
        }
    }
}

impl<'a> UnifiedDiffEvents<'a> {
    /// Classify a line inside a hunk. `None` when the line is not hunk
    /// content. The counters decide only if a `--- ` or `+++ ` line is a
    /// header: a hunk that counts too few lines stays open.
    fn hunk_line(&mut self, line: &'a str) -> Option<DiffEvent<'a>> {
        match line.as_bytes().first() {
            Some(b'+') => {
                if self.new_left == 0 && line.starts_with("+++ ") {
                    return None;
                }
                self.new_left = self.new_left.saturating_sub(1);
                Some(DiffEvent::Added(&line[1..]))
            }
            Some(b'-') => {
                if self.old_left == 0 && line.starts_with("--- ") {
                    return None;
                }
                self.old_left = self.old_left.saturating_sub(1);
                Some(DiffEvent::Removed(&line[1..]))
            }
            Some(b' ') | None => {
                self.old_left = self.old_left.saturating_sub(1);
                self.new_left = self.new_left.saturating_sub(1);
                Some(DiffEvent::Context(line.get(1..).unwrap_or("")))
            }
            Some(b'\\') => Some(DiffEvent::NoNewline),
            Some(_) => None,
        }
    }

    /// Whether the text names at least one file section and each file header
    /// and hunk header parses. Read it after the last event. An empty diff
    /// has no section, so the caller checks for empty text first.
    #[must_use]
    pub fn is_readable(&self) -> bool {
        self.saw_section && !self.unreadable
    }

    /// Close the current section and give it its paths. `has_hunk` is true
    /// when a `@@` line closes it: its lines then need a head path.
    fn finish_section(&mut self, has_hunk: bool) -> Option<DiffFileHeader<'a>> {
        let section = self.pending.take()?;
        let needs_head_path = has_hunk || section.new.is_some();
        let header = section.into_header();
        if needs_head_path && header.new_path.is_none() && !header.is_deleted {
            self.unreadable = true;
        }
        Some(header)
    }

    fn section(&mut self) -> &mut SectionLines<'a> {
        self.saw_section = true;
        self.pending.get_or_insert_with(SectionLines::default)
    }

    /// Store the path of a rename or copy line. Such a line is part of an
    /// open section. Elsewhere it is text of a commit message.
    fn set_name(
        &mut self,
        slot: impl for<'s> FnOnce(&'s mut SectionLines<'a>) -> &'s mut Option<Cow<'a, str>>,
        text: &'a str,
    ) {
        if let Some(section) = self.pending.as_mut() {
            *slot(section) = decode_git_path(text);
        }
    }

    fn header_line(&mut self, line: &'a str) -> Option<DiffEvent<'a>> {
        if let Some(paths) = line.strip_prefix("diff --git ") {
            self.in_hunk = false;
            let previous = self.finish_section(false);
            self.section().git_paths = Some(paths);
            return previous.map(DiffEvent::File);
        }
        if let Some(rest) = line.strip_prefix("rename from ") {
            self.set_name(|section| &mut section.rename.from, rest);
            return None;
        }
        if let Some(rest) = line.strip_prefix("rename to ") {
            self.set_name(|section| &mut section.rename.to, rest);
            return None;
        }
        if let Some(rest) = line.strip_prefix("copy from ") {
            self.set_name(|section| &mut section.copy.from, rest);
            return None;
        }
        if let Some(rest) = line.strip_prefix("copy to ") {
            self.set_name(|section| &mut section.copy.to, rest);
            return None;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            self.in_hunk = false;
            self.section().old = Some(header_side(rest));
            return None;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            self.in_hunk = false;
            self.section().new = Some(header_side(rest));
            return None;
        }
        if line.starts_with("@@") {
            let Some((old_start, old_len, new_start, new_len)) =
                line.strip_prefix("@@ ").and_then(parse_hunk_header)
            else {
                // A combined diff (`@@@`) of a merge, or a damaged hunk line.
                // Before the first section, the line is text of a message.
                self.unreadable |= self.in_hunk || self.pending.is_some();
                return None;
            };
            self.in_hunk = true;
            self.old_left = old_len;
            self.new_left = new_len;
            let hunk = DiffEvent::Hunk {
                old_start,
                old_len,
                new_start,
                new_len,
            };
            // `finish_section` clears `pending`: each section gives one
            // `File` event.
            return Some(match self.finish_section(true) {
                Some(header) => {
                    self.queued = Some(hunk);
                    DiffEvent::File(header)
                }
                None => hunk,
            });
        }
        // `diff.submodule=log` writes this line and no file section.
        self.saw_section |= line.starts_with("Submodule ");
        line.starts_with('\\').then_some(DiffEvent::NoNewline)
    }
}

/// The prefixes that git writes before a path: `a/` and `b/` by default, and
/// with `diff.mnemonicPrefix` one of `i/` (index), `w/` (work tree), `c/`
/// (commit) and `o/` (object). `1/` and `2/` come from `--no-index`.
const PATH_PREFIXES: [&str; 8] = ["a/", "b/", "i/", "w/", "c/", "o/", "1/", "2/"];

/// Split `path` into one of the [`PATH_PREFIXES`] and the rest.
fn split_path_prefix(path: &str) -> Option<(&str, &str)> {
    let split = path.split_at_checked(2)?;
    PATH_PREFIXES.contains(&split.0).then_some(split)
}

/// How the paths of one file section are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathStyle {
    /// Without a prefix (`--no-prefix`).
    Bare,
    /// With one of the [`PATH_PREFIXES`] on each side.
    Prefixed,
}

impl PathStyle {
    /// Compare the two sides of a file that keeps its name. Equal text has
    /// no prefix. Text that differs only in its git prefix has one. `None`
    /// for all other text.
    fn of_sides(old: &str, new: &str) -> Option<Self> {
        if old == new {
            return Some(Self::Bare);
        }
        let ((old_prefix, old_path), (new_prefix, new_path)) =
            (split_path_prefix(old)?, split_path_prefix(new)?);
        (old_prefix != new_prefix && old_path == new_path).then_some(Self::Prefixed)
    }
}

impl<'a> SectionLines<'a> {
    /// The path style, from the `diff --git` line or else from the `---` and
    /// `+++` lines. `None` when neither shows it.
    fn path_style(&self) -> Option<PathStyle> {
        let from_git_line = self.git_paths.and_then(|paths| {
            let (old, new) = split_git_paths(paths)?;
            PathStyle::of_sides(&old, &new)
        });
        from_git_line.or_else(|| match (&self.old, &self.new) {
            (Some(HeaderSide::Path(old)), Some(HeaderSide::Path(new))) => {
                PathStyle::of_sides(old, new)
            }
            _ => None,
        })
    }

    fn into_header(self) -> DiffFileHeader<'a> {
        let style = self.path_style();
        // Without a `diff --git` line, two paths show that both are bare
        // names, as `diff -u old.ts new.ts` writes them.
        let accept_bare = self.git_paths.is_none()
            && matches!(
                (&self.old, &self.new),
                (Some(HeaderSide::Path(_) | HeaderSide::DevNull), Some(_))
            );
        let is_new = matches!(self.old, Some(HeaderSide::DevNull));
        let is_deleted = matches!(self.new, Some(HeaderSide::DevNull));
        let names_old = matches!(self.old, Some(HeaderSide::Path(_)));
        let names_new = matches!(self.new, Some(HeaderSide::Path(_)));
        // The rename and copy lines hold the exact paths, so they decide over
        // the `---` and `+++` lines. A pure copy has no `+++` line and stays
        // without a head path.
        let copy = self.copy.both().filter(|_| names_new);
        let (old_path, new_path, renamed_from) = match (self.rename.both(), copy) {
            (Some((from, to)), _) => (names_old.then(|| from.clone()), Some(to), Some(from)),
            (None, Some((from, to))) => (names_old.then_some(from), Some(to), None),
            (None, None) => (
                self.old
                    .and_then(|side| side.into_path(style, "a/", accept_bare)),
                self.new
                    .and_then(|side| side.into_path(style, "b/", accept_bare)),
                None,
            ),
        };
        DiffFileHeader {
            old_path,
            new_path,
            renamed_from,
            is_new,
            is_deleted,
        }
    }
}

/// Split the text after `diff --git ` into its two paths. Only a file that
/// keeps its name splits: its two sides have the same length. `None` for a
/// rename, whose own lines hold the paths.
fn split_git_paths(paths: &str) -> Option<(Cow<'_, str>, Cow<'_, str>)> {
    let middle = paths.len() / 2;
    if paths.as_bytes().get(middle) != Some(&b' ') {
        return None;
    }
    let (old, new) = (&paths[..middle], &paths[middle + 1..]);
    Some((decode_git_path(old)?, decode_git_path(new)?))
}

/// One side of a `---` or `+++` line.
#[derive(Debug)]
enum HeaderSide<'a> {
    DevNull,
    /// The decoded text, with the prefix that the diff writes.
    Path(Cow<'a, str>),
    /// A quoted path that does not decode.
    Undecodable,
}

impl<'a> HeaderSide<'a> {
    /// The project path of this side. `default_prefix` is the prefix that
    /// this side has when the section does not show its style. `None` when
    /// the text names no path inside the project.
    fn into_path(
        self,
        style: Option<PathStyle>,
        default_prefix: &str,
        accept_bare: bool,
    ) -> Option<Cow<'a, str>> {
        let Self::Path(text) = self else {
            return None;
        };
        let skip = match style {
            Some(PathStyle::Bare) => 0,
            Some(PathStyle::Prefixed) => split_path_prefix(&text)?.0.len(),
            None if text.starts_with(default_prefix) => default_prefix.len(),
            None if accept_bare => 0,
            None => return None,
        };
        project_path(text, skip)
    }
}

/// `text` without its first `skip` bytes and without a leading `./`. `None`
/// for an empty path, an absolute path, and a path with a `..` part: such a
/// path never equals the path of a project file.
fn project_path(text: Cow<'_, str>, skip: usize) -> Option<Cow<'_, str>> {
    let path = match text {
        Cow::Borrowed(text) => Cow::Borrowed(text[skip..].trim_start_matches("./")),
        Cow::Owned(text) => Cow::Owned(text[skip..].trim_start_matches("./").to_owned()),
    };
    let outside =
        path.is_empty() || path.starts_with('/') || path.split('/').any(|part| part == "..");
    (!outside).then_some(path)
}

/// Decode the text of a `---` or `+++` line. A quoted path ends at its
/// closing quote. An unquoted path ends at the first tab, which git writes
/// after a path with a space.
fn header_side(rest: &str) -> HeaderSide<'_> {
    if rest.starts_with('"') {
        return unquote_git_path(rest).map_or(HeaderSide::Undecodable, |path| {
            HeaderSide::Path(Cow::Owned(path))
        });
    }
    let text = rest.split_once('\t').map_or(rest, |(path, _)| path);
    if text == "/dev/null" {
        return HeaderSide::DevNull;
    }
    HeaderSide::Path(Cow::Borrowed(text))
}

/// Decode the path of a `rename from` or `rename to` line. `None` for a
/// quoted path that does not decode.
fn decode_git_path(text: &str) -> Option<Cow<'_, str>> {
    if text.starts_with('"') {
        return unquote_git_path(text).map(Cow::Owned);
    }
    Some(Cow::Borrowed(text))
}

/// Decode a path in the C quoting of git, from the opening quote to the
/// closing quote. Text after the closing quote is ignored. `None` for a path
/// with no closing quote or with an unknown escape.
fn unquote_git_path(quoted: &str) -> Option<String> {
    let mut chars = quoted.strip_prefix('"')?.bytes();
    let mut bytes = Vec::with_capacity(quoted.len());
    loop {
        match chars.next()? {
            b'"' => return Some(String::from_utf8_lossy(&bytes).into_owned()),
            b'\\' => {
                let byte = match chars.next()? {
                    b'\\' => b'\\',
                    b'"' => b'"',
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    first @ b'0'..=b'3' => {
                        let mut value = first - b'0';
                        for _ in 0..2 {
                            let digit = chars.next()?;
                            if !(b'0'..=b'7').contains(&digit) {
                                return None;
                            }
                            value = value * 8 + (digit - b'0');
                        }
                        value
                    }
                    _ => return None,
                };
                bytes.push(byte);
            }
            byte => bytes.push(byte),
        }
    }
}

/// Parse `-a[,b] +c[,d]` from the first two words of the text after `@@ `.
fn parse_hunk_header(rest: &str) -> Option<(u64, u64, u64, u64)> {
    let mut words = rest.split_whitespace();
    let (old_start, old_len) = parse_hunk_range(words.next()?.strip_prefix('-')?)?;
    let (new_start, new_len) = parse_hunk_range(words.next()?.strip_prefix('+')?)?;
    Some((old_start, old_len, new_start, new_len))
}

/// Parse `start,len`, or `start` with length 1.
fn parse_hunk_range(range: &str) -> Option<(u64, u64)> {
    match range.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((range.parse().ok()?, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(diff: &str) -> Vec<DiffEvent<'_>> {
        unified_diff_events(diff).collect()
    }

    fn headers(diff: &str) -> Vec<DiffFileHeader<'_>> {
        unified_diff_events(diff)
            .filter_map(|event| match event {
                DiffEvent::File(header) => Some(header),
                _ => None,
            })
            .collect()
    }

    fn header(old: Option<&str>, new: Option<&str>) -> DiffFileHeader<'static> {
        DiffFileHeader {
            old_path: old.map(|path| Cow::Owned(path.to_owned())),
            new_path: new.map(|path| Cow::Owned(path.to_owned())),
            ..DiffFileHeader::default()
        }
    }

    #[test]
    fn plus_plus_line_in_a_hunk_is_an_added_line() {
        let diff = "diff --git a/src/a.js b/src/a.js\n--- a/src/a.js\n+++ b/src/a.js\n@@ -1,0 +2,2 @@ let count = 0;\n+++count;\n+--count;\n";
        assert_eq!(
            events(diff),
            vec![
                DiffEvent::File(header(Some("src/a.js"), Some("src/a.js"))),
                DiffEvent::Hunk {
                    old_start: 1,
                    old_len: 0,
                    new_start: 2,
                    new_len: 2
                },
                DiffEvent::Added("++count;"),
                DiffEvent::Added("--count;"),
            ]
        );
    }

    #[test]
    fn minus_minus_line_in_a_hunk_is_a_removed_line() {
        let diff = "diff --git a/a.js b/a.js\n--- a/a.js\n+++ b/a.js\n@@ -1,2 +0,0 @@\n---count;\n--- a/other.js\n";
        let all = events(diff);
        assert_eq!(
            all.iter()
                .filter(|event| matches!(event, DiffEvent::File(_)))
                .count(),
            1
        );
        assert_eq!(
            &all[2..],
            &[
                DiffEvent::Removed("--count;"),
                DiffEvent::Removed("-- a/other.js")
            ]
        );
    }

    #[test]
    fn header_shaped_added_line_does_not_start_a_file() {
        let diff = "diff --git a/a.js b/a.js\n--- a/a.js\n+++ b/a.js\n@@ -0,0 +1,2 @@\n+++ b/other.js\n+x\n";
        let all = events(diff);
        assert_eq!(
            all.iter()
                .filter(|event| matches!(event, DiffEvent::File(_)))
                .count(),
            1
        );
        assert_eq!(
            &all[2..],
            &[DiffEvent::Added("++ b/other.js"), DiffEvent::Added("x")]
        );
    }

    #[test]
    fn quoted_path_is_decoded() {
        let diff =
            "--- \"a/src/caf\\303\\251.ts\"\n+++ \"b/src/caf\\303\\251.ts\"\n@@ -1,0 +2 @@\n+x2\n";
        assert_eq!(
            headers(diff),
            vec![header(Some("src/café.ts"), Some("src/café.ts"))]
        );
        let quote = headers("+++ \"b/src/q\\\"uote.ts\"\n");
        assert_eq!(quote[0].new_path.as_deref(), Some("src/q\"uote.ts"));
        let tab = headers("+++ \"b/src/tab\\tname.ts\"\n");
        assert_eq!(tab[0].new_path.as_deref(), Some("src/tab\tname.ts"));
    }

    #[test]
    fn tab_after_a_path_is_not_part_of_the_path() {
        let space = headers("+++ b/src/my file.ts\t\n");
        assert_eq!(space[0].new_path.as_deref(), Some("src/my file.ts"));
        let quoted = headers("--- \"a/src/del \\303\\251.ts\"\t\n");
        assert_eq!(quoted[0].old_path.as_deref(), Some("src/del é.ts"));
    }

    #[test]
    fn rename_lines_set_the_old_and_new_path() {
        let diff = "diff --git a/src/old name.ts b/src/new name.ts\nsimilarity index 82%\nrename from src/old name.ts\nrename to src/new name.ts\n--- a/src/old name.ts\t\n+++ b/src/new name.ts\t\n@@ -6,0 +7 @@ six\n+seven\n";
        let found = headers(diff);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].renamed_from.as_deref(), Some("src/old name.ts"));
        assert_eq!(found[0].new_path.as_deref(), Some("src/new name.ts"));

        let pure =
            "diff --git a/x.ts b/y.ts\nsimilarity index 100%\nrename from x.ts\nrename to y.ts\n";
        let found = headers(pure);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].renamed_from.as_deref(), Some("x.ts"));
        assert_eq!(found[0].new_path.as_deref(), Some("y.ts"));

        let quoted =
            "diff --git a b\nrename from \"src/caf\\303\\251.ts\"\nrename to src/cafe.ts\n";
        let found = headers(quoted);
        assert_eq!(found[0].renamed_from.as_deref(), Some("src/café.ts"));
        assert_eq!(found[0].new_path.as_deref(), Some("src/cafe.ts"));
    }

    #[test]
    fn new_and_deleted_files_set_their_flags() {
        let added =
            headers("diff --git a/n.ts b/n.ts\n--- /dev/null\n+++ b/n.ts\n@@ -0,0 +1 @@\n+n\n");
        assert!(added[0].is_new);
        assert!(!added[0].is_deleted);
        assert_eq!(added[0].new_path.as_deref(), Some("n.ts"));

        let deleted =
            headers("diff --git a/d.ts b/d.ts\n--- a/d.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n-d\n");
        assert!(deleted[0].is_deleted);
        assert!(!deleted[0].is_new);
        assert_eq!(deleted[0].old_path.as_deref(), Some("d.ts"));
        assert_eq!(deleted[0].new_path, None);
    }

    #[test]
    fn no_newline_marker_after_the_last_hunk_line_is_one_event() {
        let diff = "diff --git a/src/my file.ts b/src/my file.ts\n--- a/src/my file.ts\t\n+++ b/src/my file.ts\t\n@@ -1,0 +2 @@ y\n+y2\n\\ No newline at end of file\n";
        let all = events(diff);
        assert_eq!(all.last(), Some(&DiffEvent::NoNewline));
        assert_eq!(
            all.iter()
                .filter(|event| **event == DiffEvent::NoNewline)
                .count(),
            1
        );
    }

    #[test]
    fn second_file_without_a_git_header_starts_after_a_complete_hunk() {
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-c\n+d\n";
        let paths: Vec<_> = headers(diff)
            .into_iter()
            .map(|header| header.new_path.map(Cow::into_owned))
            .collect();
        assert_eq!(paths, vec![Some("x".to_owned()), Some("y".to_owned())]);
    }

    #[test]
    fn hunk_header_that_counts_too_few_lines_keeps_the_hunk_open() {
        let diff = "--- a/x\n+++ b/x\n@@ -0,0 +1 @@\n+a\n+b\n+c\n";
        let added = events(diff)
            .into_iter()
            .filter(|event| matches!(event, DiffEvent::Added(_)))
            .count();
        assert_eq!(added, 3);
    }

    #[test]
    fn hunk_header_with_section_text_is_parsed() {
        let all = events("--- a/x\n+++ b/x\n@@ -6,0 +7 @@ six\n+seven\n");
        assert_eq!(
            all[1],
            DiffEvent::Hunk {
                old_start: 6,
                old_len: 0,
                new_start: 7,
                new_len: 1
            }
        );
    }

    /// The old path, the new path and the rename source of the only section.
    fn paths(diff: &str) -> (Option<String>, Option<String>, Option<String>) {
        let mut found = headers(diff);
        assert_eq!(found.len(), 1, "{diff}");
        let header = found.remove(0);
        let own = |path: Option<Cow<'_, str>>| path.map(Cow::into_owned);
        (
            own(header.old_path),
            own(header.new_path),
            own(header.renamed_from),
        )
    }

    fn readable(diff: &str) -> bool {
        let mut events = unified_diff_events(diff);
        events.by_ref().for_each(drop);
        events.is_readable()
    }

    #[test]
    fn every_git_prefix_style_gives_the_same_path() {
        for (old, new) in [
            ("a/", "b/"),
            ("", ""),
            ("i/", "w/"),
            ("c/", "w/"),
            ("c/", "i/"),
            ("o/", "w/"),
            ("1/", "2/"),
            ("b/", "a/"),
        ] {
            // The folder `b` has the name of a git prefix.
            for path in ["src/a.ts", "b/a.ts", "w/a.ts"] {
                let edit = format!(
                    "diff --git {old}{path} {new}{path}\n--- {old}{path}\n+++ {new}{path}\n@@ -0,0 +1 @@\n+x\n"
                );
                let path = Some(path.to_owned());
                assert_eq!(paths(&edit), (path.clone(), path.clone(), None), "{edit}");
                assert!(readable(&edit), "{edit}");
                let added = edit.replace(&format!("--- {old}"), "--- /dev/null\n#");
                assert_eq!(paths(&added), (None, path.clone(), None), "{added}");
                let deleted = edit.replace(&format!("+++ {new}"), "+++ /dev/null\n#");
                assert_eq!(paths(&deleted), (path, None, None), "{deleted}");
                assert!(readable(&deleted), "{deleted}");
            }
        }
    }

    #[test]
    fn rename_and_copy_lines_decide_over_the_prefixed_paths() {
        for (old, new) in [("a/", "b/"), ("", ""), ("c/", "w/"), ("left/", "right/")] {
            let rename = format!(
                "diff --git {old}a/x.ts {new}b/y.ts\nrename from a/x.ts\nrename to b/y.ts\n--- {old}a/x.ts\n+++ {new}b/y.ts\n@@ -0,0 +1 @@\n+x\n"
            );
            let (from, to) = (Some("a/x.ts".to_owned()), Some("b/y.ts".to_owned()));
            assert_eq!(paths(&rename), (from.clone(), to.clone(), from.clone()));
            let copy = rename.replace("rename", "copy");
            assert_eq!(paths(&copy), (from, to, None), "{copy}");
            assert!(readable(&copy));
        }
    }

    #[test]
    fn a_diff_without_a_git_line_accepts_bare_paths() {
        let path = Some("src/a.ts".to_owned());
        for (old, new) in [
            (
                "src/a.ts\t2026-01-01 00:00:00",
                "src/a.ts\t2026-01-02 00:00:00",
            ),
            ("./src/a.ts", "./src/a.ts"),
            ("a/src/a.ts", "b/src/a.ts"),
            ("i/src/a.ts", "w/src/a.ts"),
        ] {
            let diff = format!("--- {old}\n+++ {new}\n@@ -0,0 +1 @@\n+x\n");
            assert_eq!(paths(&diff), (path.clone(), path.clone(), None), "{diff}");
            assert!(readable(&diff), "{diff}");
        }
    }

    #[test]
    fn text_that_misses_changed_lines_is_not_readable() {
        let hunk = "@@ -0,0 +1 @@\n+x\n";
        for diff in [
            "garbage".to_owned(),
            "src/a.ts\nsrc/b.ts\n".to_owned(),
            hunk.to_owned(),
            "+++ garbage\n".to_owned(),
            format!("--- \"a/x\n+++ \"b/x\n{hunk}"),
            format!("--- /repo/a.ts\n+++ /repo/a.ts\n{hunk}"),
            format!("--- ../a.ts\n+++ ../a.ts\n{hunk}"),
            format!("diff --git left/a.ts right/a.ts\n--- left/a.ts\n+++ right/a.ts\n{hunk}"),
            format!("diff --git a/a.ts b/a.ts\n{hunk}"),
            "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ damaged @@\n+x\n".to_owned(),
            "diff --cc a.ts\n--- a/a.ts\n+++ b/a.ts\n@@@ -1 -1 +1 @@@\n++x\n".to_owned(),
        ] {
            assert!(!readable(&diff), "{diff}");
        }
    }

    #[test]
    fn a_section_without_a_hunk_is_readable() {
        for diff in [
            "diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ\n",
            "diff --git a/x.sh b/x.sh\nold mode 100644\nnew mode 100755\n",
            "diff --git a/x.ts b/y.ts\nrename from x.ts\nrename to y.ts\n",
            "diff --git a/x.ts b/y.ts\ncopy from x.ts\ncopy to y.ts\n",
            "diff --git a/x.ts b/x.ts\nnew file mode 100644\nindex 0000000..e69de29\n",
            "Submodule libs/x 1234567..89abcde:\n  > a commit\n",
        ] {
            assert!(readable(diff), "{diff}");
        }
    }
}
