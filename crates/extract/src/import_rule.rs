//! The paths of an `@import` rule in a stylesheet.

use std::ops::Range;

use fallow_types::extract::StyleImport;

/// One path of an `@import` rule.
#[derive(Debug, PartialEq, Eq)]
pub struct ImportPath<'s> {
    /// The path in the source, without quotes and outer spaces. Not empty.
    pub range: Range<usize>,
    /// The rule has `url(...)`.
    pub is_url: bool,
    /// A media query or a `supports()` condition follows the path.
    pub has_condition: bool,
    /// No space goes before the path, as in `@import"a"`.
    pub is_compact: bool,
    /// The options of Less, such as `optional, css`.
    options: &'s str,
}

impl ImportPath<'_> {
    pub fn has_option(&self, name: &str) -> bool {
        self.options
            .split(',')
            .any(|option| option.trim().eq_ignore_ascii_case(name))
    }
}

/// Read the paths of the rule whose `@import` ends at `start`. A rule of CSS and
/// Less has one path. Sass also has lists, and paths without quotes in the
/// indented syntax.
pub fn import_paths(source: &str, start: usize, syntax: StyleImport) -> Vec<ImportPath<'_>> {
    let is_sass = syntax == StyleImport::Sass;
    let options = (syntax == StyleImport::Less)
        .then(|| read_options(source, start))
        .flatten();
    let (options, start) = options.map_or(("", start), |(options, end)| (options, end));
    let mut paths = Vec::new();
    let mut at = start;
    loop {
        let path_start = skip_spaces(source, at);
        // `@importurl(...)` and `@import-x` are other rules.
        let can_be_word = path_start > start || !paths.is_empty();
        let Some((range, end)) = read_string(source, path_start).or_else(|| {
            can_be_word.then(|| {
                read_url(source, path_start)
                    .or_else(|| is_sass.then(|| read_word(source, path_start))?)
            })?
        }) else {
            return paths;
        };
        let rest = source[end..].trim_start_matches([' ', '\t']);
        let next = rest.chars().next();
        let range = trim(source, range);
        if !range.is_empty() {
            paths.push(ImportPath {
                range,
                is_url: source[path_start..].starts_with("url("),
                has_condition: next
                    .is_some_and(|next| !matches!(next, ',' | ';' | '}' | '\n' | '\r')),
                is_compact: options.is_empty() && !can_be_word,
                options,
            });
        }
        if !is_sass || next != Some(',') {
            return paths;
        }
        at = source.len() - rest.len() + 1;
    }
}

/// The options and the end of the `(...)` at `start`.
fn read_options(source: &str, start: usize) -> Option<(&str, usize)> {
    let contents = source[skip_spaces(source, start)..].strip_prefix('(')?;
    let (options, rest) = contents.split_once(')')?;
    Some((options, source.len() - rest.len()))
}

/// The contents and the end of the string at `start`.
fn read_string(source: &str, start: usize) -> Option<(Range<usize>, usize)> {
    let quote = source[start..].chars().next()?;
    if !matches!(quote, '"' | '\'') {
        return None;
    }
    let contents = start + 1;
    let end = contents + source[contents..].find(quote)?;
    Some((contents..end, end + 1))
}

/// The path and the end of the `url(...)` at `start`.
fn read_url(source: &str, start: usize) -> Option<(Range<usize>, usize)> {
    let contents = start + source[start..].strip_prefix("url(").map(|_| "url(".len())?;
    let contents = skip_spaces(source, contents);
    let string = read_string(source, contents);
    let after = string.as_ref().map_or(contents, |(_, end)| *end);
    let end = after + source[after..].find(')')?;
    Some((string.map_or(contents..end, |(range, _)| range), end + 1))
}

/// The path without quotes at `start`.
fn read_word(source: &str, start: usize) -> Option<(Range<usize>, usize)> {
    let is_end =
        |c: char| c.is_whitespace() || matches!(c, ',' | ';' | '{' | '}' | '(' | '"' | '\'');
    let len = source[start..].find(is_end).unwrap_or(source.len() - start);
    (len > 0).then_some((start..start + len, start + len))
}

fn skip_spaces(source: &str, start: usize) -> usize {
    source.len() - source[start..].trim_start().len()
}

fn trim(source: &str, range: Range<usize>) -> Range<usize> {
    let text = &source[range.clone()];
    let start = range.start + (text.len() - text.trim_start().len());
    start..start + text.trim().len()
}

#[cfg(test)]
mod tests {
    use fallow_types::extract::StyleImport::{Css, Sass};

    use super::import_paths;

    #[test]
    fn import_rules_give_each_path_and_its_form() {
        for (rule, syntax, expected) in [
            (r#"@import "a""#, Css, &[("a", false, false)][..]),
            (r#"@import"a" screen;"#, Css, &[("a", false, true)]),
            (
                "@import url( ' a b.css ' ) print;",
                Css,
                &[("a b.css", true, true)],
            ),
            ("@import url(a.css);", Css, &[("a.css", true, false)]),
            (r#"@import "a", "b";"#, Css, &[("a", false, false)]),
            (
                "@import\n  \"a\",\n  url(b),'c' supports(display: grid);",
                Sass,
                &[("a", false, false), ("b", true, false), ("c", false, true)],
            ),
            (
                "@import a, b/c\n.x",
                Sass,
                &[("a", false, false), ("b/c", false, false)],
            ),
            ("@import a;", Css, &[]),
            ("@importurl(a);", Sass, &[]),
            (r#"@import "";"#, Sass, &[]),
            (r#"@import "a"#, Sass, &[]),
        ] {
            let paths = import_paths(rule, "@import".len(), syntax);
            let paths: Vec<_> = paths
                .iter()
                .map(|path| (&rule[path.range.clone()], path.is_url, path.has_condition))
                .collect();
            assert_eq!(paths, expected, "{rule}");
        }
    }
}
