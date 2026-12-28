//! The GitHub path filter of a workflow event.
//!
//! The rules come from the "Workflow syntax" page of the GitHub documentation
//! (`on.<push|pull_request|pull_request_target>.<paths|paths-ignore>` and
//! "Filter pattern cheat sheet"):
//!
//! - `*` matches zero or more characters, but not `/`;
//! - `**` matches zero or more of any character;
//! - `?` matches zero or one of the preceding character;
//! - `+` matches one or more of the preceding character;
//! - `[]` matches one alphanumeric character of a list or a range;
//! - `!` at the start of a pattern negates the patterns before it.
//!
//! These are not the rules of a shell glob: `?` is a quantifier, and `{a,b}`
//! has no special meaning.

use regex::Regex;

/// One compiled pattern.
#[derive(Debug)]
struct Pattern {
    regex: Regex,
    negated: bool,
}

/// How the patterns select a changed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FilterKind {
    /// `paths`: the last pattern that matches decides.
    Include,
    /// `paths-ignore`: a file that a pattern matches is not selected.
    Ignore,
}

/// A path filter of one or more events of a workflow.
#[derive(Debug)]
pub(super) struct PathFilter {
    kind: FilterKind,
    patterns: Vec<Pattern>,
}

impl PathFilter {
    /// Compile `patterns`. Returns the first pattern that the documented
    /// rules do not define.
    pub(super) fn new(kind: FilterKind, patterns: &[String]) -> Result<Self, String> {
        let patterns = patterns
            .iter()
            .map(|source| {
                let (body, negated) = source
                    .strip_prefix('!')
                    .map_or((source.as_str(), false), |body| (body, true));
                // The documentation defines `!` for `paths` only.
                if negated && kind == FilterKind::Ignore {
                    return Err(source.clone());
                }
                let regex = pattern_regex(body).ok_or_else(|| source.clone())?;
                Ok(Pattern { regex, negated })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { kind, patterns })
    }

    /// Whether a change of `path` starts the workflow. `path` is relative to
    /// the repository root and has `/` separators.
    pub(super) fn selects(&self, path: &str) -> bool {
        let last_match = self
            .patterns
            .iter()
            .rposition(|pattern| pattern.regex.is_match(path));
        match self.kind {
            FilterKind::Include => last_match.is_some_and(|index| !self.patterns[index].negated),
            FilterKind::Ignore => last_match.is_none(),
        }
    }

    /// Whether one positive pattern matches both paths. Such files belong
    /// together, so an import between them says nothing about the filter. In
    /// a `paths-ignore` filter, all selected files belong together.
    pub(super) fn shares_pattern(&self, first: &str, second: &str) -> bool {
        self.kind == FilterKind::Ignore
            || self.patterns.iter().any(|pattern| {
                !pattern.negated && pattern.regex.is_match(first) && pattern.regex.is_match(second)
            })
    }

    /// Whether a `!` pattern or a `paths-ignore` pattern matches `path`, so
    /// the workflow excludes the file on purpose.
    pub(super) fn excludes(&self, path: &str) -> bool {
        self.patterns.iter().any(|pattern| {
            (pattern.negated || self.kind == FilterKind::Ignore) && pattern.regex.is_match(path)
        })
    }
}

/// Translate a pattern without its leading `!` to an anchored regex. `None`
/// for a form that the documentation does not define.
fn pattern_regex(pattern: &str) -> Option<Regex> {
    if pattern.is_empty() {
        return None;
    }
    let mut out = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0;
    // Whether the last token is one character, so a quantifier can follow.
    let mut single = false;
    while let Some(&current) = chars.get(index) {
        index += 1;
        match current {
            '*' if chars.get(index) == Some(&'*') => {
                index += 1;
                // The documentation lists `docs/README.md` as a match of
                // `docs/**/*.md`, so `**/` also matches no directory.
                let starts_segment = index == 2 || chars[index - 3] == '/';
                if starts_segment && chars.get(index) == Some(&'/') {
                    index += 1;
                    out.push_str("(?:.*/)?");
                } else {
                    out.push_str(".*");
                }
                single = false;
            }
            '*' => {
                out.push_str("[^/]*");
                single = false;
            }
            '?' | '+' if single => {
                out.push(current);
                single = false;
            }
            '?' | '+' => return None,
            '[' => {
                let length = chars[index..].iter().position(|&item| item == ']')?;
                out.push_str(&class_regex(&chars[index..index + length])?);
                index += length + 1;
                single = true;
            }
            '\\' => {
                let &escaped = chars.get(index)?;
                index += 1;
                out.push_str(&regex::escape(escaped.encode_utf8(&mut [0; 4])));
                single = true;
            }
            _ => {
                out.push_str(&regex::escape(current.encode_utf8(&mut [0; 4])));
                single = true;
            }
        }
    }
    out.push('$');
    regex::RegexBuilder::new(&out)
        .dot_matches_new_line(true)
        .build()
        .ok()
}

/// The regex of a `[]` list. The documentation defines alphanumeric
/// characters and the ranges inside `a-z`, `A-Z` and `0-9` only.
fn class_regex(items: &[char]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let mut out = String::from("[");
    let mut index = 0;
    while let Some(&first) = items.get(index) {
        if !first.is_ascii_alphanumeric() {
            return None;
        }
        out.push(first);
        index += 1;
        if items.get(index) == Some(&'-') {
            let &last = items.get(index + 1)?;
            let same_kind = (first.is_ascii_digit() && last.is_ascii_digit())
                || (first.is_ascii_lowercase() && last.is_ascii_lowercase())
                || (first.is_ascii_uppercase() && last.is_ascii_uppercase());
            if !same_kind || last < first {
                return None;
            }
            out.push('-');
            out.push(last);
            index += 2;
        }
    }
    out.push(']');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{FilterKind, PathFilter};

    fn selects(kind: FilterKind, patterns: &[&str], path: &str) -> bool {
        let patterns: Vec<String> = patterns.iter().map(|&text| text.to_owned()).collect();
        PathFilter::new(kind, &patterns)
            .expect("the patterns are valid")
            .selects(path)
    }

    /// The rows of "Patterns to match file paths" in the GitHub
    /// documentation, and one path that each pattern does not match.
    #[test]
    fn patterns_follow_the_github_documentation() {
        let rows: &[(&[&str], &[&str], &[&str])] = &[
            (&["*"], &["README.md", "server.rb"], &["docs/README.md"]),
            (
                &["*.jsx?"],
                &["page.js", "page.jsx"],
                &["page.jsxx", "a/page.js"],
            ),
            (&["**"], &["all/the/files.md"], &[]),
            (&["*.js"], &["app.js", "index.js"], &["js/index.js"]),
            (
                &["**.js"],
                &["index.js", "js/index.js", "src/js/app.js"],
                &["index.jsx"],
            ),
            (
                &["docs/*"],
                &["docs/README.md", "docs/file.txt"],
                &["docs/a/b.md"],
            ),
            (
                &["docs/**"],
                &["docs/README.md", "docs/mona/octocat.txt"],
                &["docs", "docsx/a"],
            ),
            (
                &["docs/**/*.md"],
                &[
                    "docs/README.md",
                    "docs/mona/hello-world.md",
                    "docs/a/markdown/file.md",
                ],
                &["docs/a.txt"],
            ),
            (
                &["**/docs/**"],
                &[
                    "docs/hello.md",
                    "dir/docs/my-file.txt",
                    "space/docs/plan/space.doc",
                ],
                &["my-docs/a.md"],
            ),
            (
                &["**/README.md"],
                &["README.md", "js/README.md"],
                &["js/xREADME.md"],
            ),
            (
                &["**/*src/**"],
                &["a/src/app.js", "my-src/code/js/app.js"],
                &["a/srcs/app.js"],
            ),
            (
                &["**/*-post.md"],
                &["my-post.md", "path/their-post.md"],
                &["post.md"],
            ),
            (
                &["**/migrate-*.sql"],
                &[
                    "migrate-10909.sql",
                    "db/migrate-v1.0.sql",
                    "db/sept/migrate-v1.sql",
                ],
                &["db/migrate-v1/a.sql"],
            ),
            (
                &["*.md", "!README.md"],
                &["hello.md"],
                &["README.md", "docs/hello.md"],
            ),
            (
                &["*.md", "!README.md", "README*"],
                &["hello.md", "README.md", "README.doc"],
                &["docs/README.md"],
            ),
            (
                &["v[12].[0-9]+/a.ts"],
                &["v1.10/a.ts", "v2.0/a.ts"],
                &["v3.0/a.ts", "v1x0/a.ts"],
            ),
            // A brace list has no special meaning.
            (&["*.{js,ts}"], &["a.{js,ts}"], &["a.js"]),
            (
                &[r"app/\[id\]/*"],
                &["app/[id]/page.ts"],
                &["app/i/page.ts"],
            ),
        ];
        for (patterns, matches, misses) in rows {
            for path in *matches {
                assert!(
                    selects(FilterKind::Include, patterns, path),
                    "{patterns:?} must select {path}"
                );
            }
            for path in *misses {
                assert!(
                    !selects(FilterKind::Include, patterns, path),
                    "{patterns:?} must not select {path}"
                );
            }
        }
    }

    #[test]
    fn paths_ignore_selects_the_files_that_no_pattern_matches() {
        assert!(!selects(
            FilterKind::Ignore,
            &["docs/**", "*.md"],
            "docs/a.ts"
        ));
        assert!(selects(
            FilterKind::Ignore,
            &["docs/**", "*.md"],
            "src/a.md"
        ));
    }

    #[test]
    fn undocumented_patterns_have_no_meaning() {
        for (kind, pattern) in [
            (FilterKind::Include, "+a"),
            (FilterKind::Include, "a*?"),
            (FilterKind::Include, "a[b"),
            (FilterKind::Include, "app/[...slug]/*"),
            (FilterKind::Include, "a[z-a]"),
            (FilterKind::Include, "a[]"),
            (FilterKind::Include, ""),
            (FilterKind::Ignore, "!docs/a.md"),
        ] {
            assert_eq!(
                PathFilter::new(kind, &[pattern.to_owned()])
                    .err()
                    .as_deref(),
                Some(pattern)
            );
        }
    }
}
