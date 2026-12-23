//! The paths of an `@import` rule in a stylesheet.

use std::ops::Range;

/// One path of an `@import` rule.
#[derive(Debug, PartialEq, Eq)]
pub struct ImportPath {
    /// The path in the source, without quotes and outer spaces. Not empty.
    pub range: Range<usize>,
    /// The rule has `url(...)`.
    pub is_url: bool,
    /// A media query or a `supports()` condition follows the path.
    pub has_condition: bool,
}

/// Read the paths of the rule whose `@import` ends at `start`. A rule of CSS and
/// Less has one path. Sass also has lists, and paths without quotes in the
/// indented syntax.
pub fn import_paths(source: &str, start: usize, is_sass: bool) -> Vec<ImportPath> {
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
            });
        }
        if !is_sass || next != Some(',') {
            return paths;
        }
        at = source.len() - rest.len() + 1;
    }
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
    use super::import_paths;

    #[test]
    fn import_rules_give_each_path_and_its_form() {
        for (rule, is_sass, expected) in [
            (r#"@import "a""#, false, &[("a", false, false)][..]),
            (r#"@import"a" screen;"#, false, &[("a", false, true)]),
            (
                "@import url( ' a b.css ' ) print;",
                false,
                &[("a b.css", true, true)],
            ),
            ("@import url(a.css);", false, &[("a.css", true, false)]),
            (r#"@import "a", "b";"#, false, &[("a", false, false)]),
            (
                "@import\n  \"a\",\n  url(b),'c' supports(display: grid);",
                true,
                &[("a", false, false), ("b", true, false), ("c", false, true)],
            ),
            (
                "@import a, b/c\n.x",
                true,
                &[("a", false, false), ("b/c", false, false)],
            ),
            ("@import a;", false, &[]),
            ("@importurl(a);", true, &[]),
            (r#"@import "";"#, true, &[]),
            (r#"@import "a"#, true, &[]),
        ] {
            let paths = import_paths(rule, "@import".len(), is_sass);
            let paths: Vec<_> = paths
                .iter()
                .map(|path| (&rule[path.range.clone()], path.is_url, path.has_condition))
                .collect();
            assert_eq!(paths, expected, "{rule}");
        }
    }
}
