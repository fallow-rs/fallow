//! Translation of a regular-expression `testMatch` or `testIgnore` into globs.
//!
//! Playwright tests a regular expression against the absolute file path. The
//! translation covers a regular expression that matches inside one path
//! segment: literal characters, escaped punctuation, `.` for any character,
//! groups of literal alternatives such as `(spec|test)`, a `?` after a
//! character or a group, alternatives at the top level, an optional leading
//! `.*`, and an optional trailing `$`. Any other regular expression has no
//! translation.

/// The most file names that one regular expression can expand to. A larger
/// expansion has no translation.
const MAX_NAMES: usize = 64;

/// One literal name that a regular expression matches in a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RegexName {
    /// The name as a glob fragment without a `/`. A `.` of the regular
    /// expression becomes `{?,/}`, because it also matches a `/`.
    pub(super) glob: String,
    /// Whether the regular expression ends with `$`. The name is then the
    /// end of the file name.
    pub(super) at_end: bool,
}

impl RegexName {
    /// The globs, relative to a directory, of the files that the name
    /// matches. A name at the end matches the end of the file name. Any
    /// other name matches a part of the file name or of a directory name.
    pub(super) fn relative_globs(&self, case_insensitive: bool) -> Vec<String> {
        let glob = if case_insensitive {
            super::case_insensitive_glob(&self.glob)
        } else {
            self.glob.clone()
        };
        if self.at_end {
            vec![format!("**/*{glob}")]
        } else {
            vec![format!("**/*{glob}*"), format!("**/*{glob}*/**")]
        }
    }

    /// Whether the name can match inside a directory name, such as the name
    /// of `testDir` or of a parent directory.
    pub(super) fn matches_in_name(&self, name: &str) -> bool {
        !self.at_end
            && globset::GlobBuilder::new(&format!("*{}*", self.glob))
                .case_insensitive(true)
                .build()
                .is_ok_and(|glob| glob.compile_matcher().is_match(name))
    }
}

/// The names that a regular expression matches, or `None` when the
/// expression has no translation.
pub(super) fn translate(pattern: &str) -> Option<Vec<RegexName>> {
    let mut names = Vec::new();
    for alternative in split_top_level(pattern)? {
        let alternative = alternative.strip_prefix(".*").unwrap_or(alternative);
        if alternative.starts_with('^') {
            return None;
        }
        let (body, at_end) = match alternative.strip_suffix('$') {
            Some(body) if !body.ends_with('\\') => (body, true),
            _ => (alternative, false),
        };
        for glob in expand(body)? {
            if glob.is_empty() {
                return None;
            }
            names.push(RegexName { glob, at_end });
            if names.len() > MAX_NAMES {
                return None;
            }
        }
    }
    Some(names)
}

/// The alternatives of the top level of a regular expression.
fn split_top_level(pattern: &str) -> Option<Vec<&str>> {
    let mut alternatives = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut escaped = false;
    for (index, ch) in pattern.char_indices() {
        match ch {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            '|' if depth == 0 => {
                alternatives.push(&pattern[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    (depth == 0 && !escaped).then(|| {
        alternatives.push(&pattern[start..]);
        alternatives
    })
}

/// The glob fragments that a sequence of tokens expands to.
fn expand(body: &str) -> Option<Vec<String>> {
    let mut results = vec![String::new()];
    let chars: Vec<char> = body.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let (mut choices, next) = token(&chars, index)?;
        index = next;
        if chars.get(index) == Some(&'?') {
            choices.push(String::new());
            index += 1;
        }
        let mut expanded = Vec::with_capacity(results.len() * choices.len());
        for result in &results {
            for choice in &choices {
                expanded.push(format!("{result}{choice}"));
            }
        }
        if expanded.len() > MAX_NAMES {
            return None;
        }
        results = expanded;
    }
    Some(results)
}

/// The choices of one token at `index`, and the index after it.
fn token(chars: &[char], index: usize) -> Option<(Vec<String>, usize)> {
    match chars[index] {
        '\\' => {
            let escaped = *chars.get(index + 1)?;
            matches!(escaped, '.' | '-' | '_' | '@').then(|| (vec![escaped.to_string()], index + 2))
        }
        // `.` matches any character, also the `/` of a path. `.*` or `.+`
        // inside the expression can match across path segments.
        '.' => (!matches!(chars.get(index + 1), Some('*' | '+')))
            .then(|| (vec!["{?,/}".to_string()], index + 1)),
        '(' => group(chars, index),
        ch if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '@') => {
            Some((vec![ch.to_string()], index + 1))
        }
        _ => None,
    }
}

/// The literal alternatives of a group such as `(spec|test)` or `(?:a|b)`.
fn group(chars: &[char], index: usize) -> Option<(Vec<String>, usize)> {
    let close = index + chars[index..].iter().position(|ch| *ch == ')')?;
    let inner: String = chars[index + 1..close].iter().collect();
    let inner = inner.strip_prefix("?:").unwrap_or(&inner);
    if inner.contains(['(', '?']) {
        return None;
    }
    let mut choices = Vec::new();
    for alternative in inner.split('|') {
        choices.extend(expand(alternative)?);
    }
    Some((choices, close + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(pattern: &str) -> Vec<(String, bool)> {
        translate(pattern)
            .unwrap_or_else(|| panic!("{pattern} has a translation"))
            .into_iter()
            .map(|name| (name.glob, name.at_end))
            .collect()
    }

    fn owned(names: &[(&str, bool)]) -> Vec<(String, bool)> {
        names
            .iter()
            .map(|(glob, at_end)| ((*glob).to_string(), *at_end))
            .collect()
    }

    #[test]
    fn literal_names_translate() {
        assert_eq!(
            names(r"auth\.setup\.ts"),
            owned(&[("auth.setup.ts", false)])
        );
        assert_eq!(names(r".*\.spec\.ts"), owned(&[(".spec.ts", false)]));
        assert_eq!(names(r"\.spec\.ts$"), owned(&[(".spec.ts", true)]));
        assert_eq!(
            names(r"global.setup\.ts"),
            owned(&[("global{?,/}setup.ts", false)])
        );
    }

    #[test]
    fn groups_optional_parts_and_alternatives_expand() {
        assert_eq!(
            names(r"\.(spec|test)\.tsx?$"),
            owned(&[
                (".spec.tsx", true),
                (".spec.ts", true),
                (".test.tsx", true),
                (".test.ts", true),
            ])
        );
        assert_eq!(
            names(r"a\.ts$|b(?:-x)?\.ts"),
            owned(&[("a.ts", true), ("b-x.ts", false), ("b.ts", false)])
        );
    }

    #[test]
    fn other_regular_expressions_have_no_translation() {
        for pattern in [
            r"^e2e/.*\.ts$",
            r"e2e/a\.ts",
            r"a.*b\.ts",
            r"[ab]\.spec\.ts",
            r"\d+\.spec\.ts",
            r"(a(b))\.ts",
            r"a{2}\.ts",
            r"a+\.ts",
            r"",
            r"x?",
            r"(a|b|c|d)(a|b|c|d)(a|b|c|d)(a|b|c|d)",
        ] {
            assert_eq!(translate(pattern), None, "{pattern}");
        }
    }

    #[test]
    fn relative_globs_match_the_files_that_the_expression_matches() {
        let matches = |pattern: &str, path: &str| {
            translate(pattern).unwrap().iter().any(|name| {
                name.relative_globs(false).iter().any(|glob| {
                    crate::plugins::entry_rule_glob(glob)
                        .unwrap()
                        .compile_matcher()
                        .is_match(path)
                })
            })
        };
        assert!(matches(r".*\.spec\.ts", "e2e/home.spec.ts"));
        assert!(matches(r".*\.spec\.ts", "e2e/home.spec.tsx"));
        assert!(!matches(r".*\.spec\.ts", "e2e/hydration.ts"));
        assert!(matches(r"\.spec\.ts$", "a/b/home.spec.ts"));
        assert!(!matches(r"\.spec\.ts$", "a/b/home.spec.tsx"));
        assert!(matches(r"auth\.setup\.ts", "auth.setup.ts"));
        assert!(matches(r"setup", "setup/helpers.ts"));
        assert!(matches(r"global.setup\.ts$", "global/setup.ts"));
        assert!(matches(r"global.setup\.ts$", "global-setup.ts"));
        assert!(!matches(r"global.setup\.ts$", "globalsetup.ts"));
    }

    #[test]
    fn a_name_without_end_anchor_can_match_a_directory_name() {
        let name = &translate("e2e").unwrap()[0];
        assert!(name.matches_in_name("my-e2e-tests"));
        assert!(!name.matches_in_name("src"));
        let at_end = &translate(r"\.ts$").unwrap()[0];
        assert!(!at_end.matches_in_name("x.ts"));
    }
}
