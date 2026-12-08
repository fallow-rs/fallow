//! npm semver range matching for workspace dependency resolution.
//!
//! Package managers link a dependency to a local workspace member when the
//! workspace version satisfies the declared semver range. Non-matching ranges
//! and dist-tags resolve from the external registry instead.

use std::cmp::Ordering;

/// Whether `spec` is an unconstrained wildcard range (`*`, `x`, `X`, `*.*`,
/// `*.*.*`, or empty) that links any sibling workspace version in npm, yarn,
/// and bun.
pub(super) fn is_wildcard_range(spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return true;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    (1..=3).contains(&parts.len()) && parts.iter().all(|part| matches!(*part, "*" | "x" | "X"))
}

/// Whether `version` satisfies the npm semver `range`.
///
/// Supports OR branches (`||`), hyphen ranges (`A - B`), space-separated AND
/// comparators, caret (`^`), tilde (`~`), X-ranges, comparison operators, and
/// prerelease precedence. Invalid versions, invalid ranges, and dist-tags
/// (such as `latest` or `next`) return `false`.
pub(super) fn npm_semver_range_matches(version: &str, range: &str) -> bool {
    let Some(parsed_version) = parse_semver(version) else {
        return false;
    };
    range
        .split("||")
        .any(|branch| comparator_set_matches(&parsed_version, branch.trim()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer<'a> {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseIdent<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PrereleaseIdent<'a> {
    Numeric(u64),
    AlphaNumeric(&'a str),
}

impl Ord for PrereleaseIdent<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(
                || match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => self.prerelease.cmp(&other.prerelease),
                },
            )
    }
}

impl PartialOrd for SemVer<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl SemVer<'_> {
    fn tuple(&self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }

    fn exclusive_upper(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            prerelease: vec![PrereleaseIdent::Numeric(0)],
        }
    }
}

fn parse_u64_digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn parse_prerelease(pre: &str) -> Option<Vec<PrereleaseIdent<'_>>> {
    if pre.is_empty() {
        return None;
    }
    let mut idents = Vec::new();
    for segment in pre.split('.') {
        if segment.is_empty() {
            return None;
        }
        if let Some(num) = parse_u64_digits(segment) {
            idents.push(PrereleaseIdent::Numeric(num));
        } else if segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            idents.push(PrereleaseIdent::AlphaNumeric(segment));
        } else {
            return None;
        }
    }
    Some(idents)
}

fn strip_version_prefix(input: &str) -> &str {
    let mut s = input.trim();
    loop {
        if let Some(rest) = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .or_else(|| s.strip_prefix('='))
        {
            s = rest.trim_start();
        } else {
            return s;
        }
    }
}

fn parse_semver(input: &str) -> Option<SemVer<'_>> {
    let s = strip_version_prefix(input);
    let without_build = s.split_once('+').map_or(s, |(before, _)| before);
    let (core, pre_str) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parse_u64_digits(parts.next()?)?;
    let minor = parse_u64_digits(parts.next()?)?;
    let patch = parse_u64_digits(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let prerelease = match pre_str {
        Some(pre) => parse_prerelease(pre)?,
        None => Vec::new(),
    };
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

#[derive(Debug, Clone)]
struct PartialVersion<'a> {
    major: Option<u64>,
    minor: Option<u64>,
    patch: Option<u64>,
    prerelease: Vec<PrereleaseIdent<'a>>,
}

fn is_x_part(s: &str) -> bool {
    matches!(s, "*" | "x" | "X")
}

fn parse_partial(input: &str) -> Option<PartialVersion<'_>> {
    let s = strip_version_prefix(input);
    if s.is_empty() {
        return None;
    }
    let without_build = s.split_once('+').map_or(s, |(before, _)| before);
    let (core, pre_str) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let major = if is_x_part(parts[0]) {
        None
    } else {
        Some(parse_u64_digits(parts[0])?)
    };
    let minor = match parts.get(1).copied() {
        None => None,
        Some(p) if is_x_part(p) => None,
        Some(p) => {
            major?;
            Some(parse_u64_digits(p)?)
        }
    };
    let patch = match parts.get(2).copied() {
        None => None,
        Some(p) if is_x_part(p) => None,
        Some(p) => {
            minor?;
            Some(parse_u64_digits(p)?)
        }
    };
    let prerelease = match pre_str {
        Some(pre) => {
            if major.is_none() || minor.is_none() || patch.is_none() {
                return None;
            }
            parse_prerelease(pre)?
        }
        None => Vec::new(),
    };
    Some(PartialVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

#[derive(Debug, Clone, Copy)]
enum BoundOp {
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
}

#[derive(Debug, Clone)]
struct Bound<'a> {
    op: BoundOp,
    version: SemVer<'a>,
    explicit_prerelease: bool,
}

impl Bound<'_> {
    fn satisfied_by(&self, v: &SemVer<'_>) -> bool {
        match self.op {
            BoundOp::Eq => v == &self.version,
            BoundOp::Ge => v >= &self.version,
            BoundOp::Gt => v > &self.version,
            BoundOp::Le => v <= &self.version,
            BoundOp::Lt => v < &self.version,
        }
    }
}

fn comparator_set_matches(version: &SemVer<'_>, branch: &str) -> bool {
    if is_wildcard_range(branch) {
        return true;
    }
    let Some(bounds) = parse_comparator_set(branch) else {
        return false;
    };
    if bounds.is_empty() {
        return false;
    }
    if !bounds.iter().all(|bound| bound.satisfied_by(version)) {
        return false;
    }
    if !version.prerelease.is_empty() {
        let target_tuple = version.tuple();
        return bounds
            .iter()
            .any(|bound| bound.explicit_prerelease && bound.version.tuple() == target_tuple);
    }
    true
}

fn parse_comparator_set(branch: &str) -> Option<Vec<Bound<'_>>> {
    if let Some((lhs, rhs)) = branch.split_once(" - ") {
        let low = parse_partial(lhs)?;
        let high = parse_partial(rhs)?;
        let mut bounds = Vec::with_capacity(2);
        if let Some(major) = low.major {
            let explicit_prerelease = !low.prerelease.is_empty();
            bounds.push(Bound {
                op: BoundOp::Ge,
                version: SemVer {
                    major,
                    minor: low.minor.unwrap_or(0),
                    patch: low.patch.unwrap_or(0),
                    prerelease: low.prerelease,
                },
                explicit_prerelease,
            });
        }
        match (high.major, high.minor, high.patch) {
            (Some(major), Some(minor), Some(patch)) => {
                let explicit_prerelease = !high.prerelease.is_empty();
                bounds.push(Bound {
                    op: BoundOp::Le,
                    version: SemVer {
                        major,
                        minor,
                        patch,
                        prerelease: high.prerelease,
                    },
                    explicit_prerelease,
                });
            }
            (Some(major), Some(minor), None) => {
                bounds.push(Bound {
                    op: BoundOp::Lt,
                    version: SemVer::exclusive_upper(major, minor.checked_add(1)?, 0),
                    explicit_prerelease: false,
                });
            }
            (Some(major), None, None) => {
                bounds.push(Bound {
                    op: BoundOp::Lt,
                    version: SemVer::exclusive_upper(major.checked_add(1)?, 0, 0),
                    explicit_prerelease: false,
                });
            }
            _ => {}
        }
        return Some(bounds);
    }

    let tokens = tokenize_comparators(branch)?;
    let mut bounds = Vec::new();
    for (op, raw_version) in tokens {
        expand_comparator(op, raw_version, &mut bounds)?;
    }
    Some(bounds)
}

#[derive(Debug, Clone, Copy)]
enum RawOp {
    None,
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
    Caret,
    Tilde,
}

fn split_operator(token: &str) -> (RawOp, &str) {
    if let Some(rest) = token.strip_prefix(">=") {
        (RawOp::Ge, rest)
    } else if let Some(rest) = token.strip_prefix("<=") {
        (RawOp::Le, rest)
    } else if let Some(rest) = token.strip_prefix("~>") {
        (RawOp::Tilde, rest)
    } else if let Some(rest) = token.strip_prefix('>') {
        (RawOp::Gt, rest)
    } else if let Some(rest) = token.strip_prefix('<') {
        (RawOp::Lt, rest)
    } else if let Some(rest) = token.strip_prefix('^') {
        (RawOp::Caret, rest)
    } else if let Some(rest) = token.strip_prefix('~') {
        (RawOp::Tilde, rest)
    } else if let Some(rest) = token.strip_prefix('=') {
        (RawOp::Eq, rest)
    } else {
        (RawOp::None, token)
    }
}

fn tokenize_comparators(branch: &str) -> Option<Vec<(RawOp, &str)>> {
    let mut raw_tokens = branch.split_whitespace();
    let mut result = Vec::new();
    while let Some(token) = raw_tokens.next() {
        let (op, rest) = split_operator(token);
        let version_str = if rest.is_empty() {
            raw_tokens.next()?
        } else {
            rest
        };
        result.push((op, version_str));
    }
    Some(result)
}

fn expand_comparator<'a>(
    op: RawOp,
    raw_version: &'a str,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let partial = parse_partial(raw_version)?;
    let explicit_prerelease = !partial.prerelease.is_empty();

    match op {
        RawOp::Caret => expand_caret(partial, explicit_prerelease, bounds),
        RawOp::Tilde => expand_tilde(partial, explicit_prerelease, bounds),
        RawOp::None | RawOp::Eq => expand_plain(partial, explicit_prerelease, bounds),
        RawOp::Ge => {
            expand_ge(partial, explicit_prerelease, bounds);
            Some(())
        }
        RawOp::Lt => expand_lt(partial, explicit_prerelease, bounds),
        RawOp::Le => expand_le(partial, explicit_prerelease, bounds),
        RawOp::Gt => expand_gt(partial, explicit_prerelease, bounds),
    }
}

fn expand_ge<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) {
    let Some(major) = partial.major else {
        bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer::exclusive_upper(0, 0, 0),
            explicit_prerelease: false,
        });
        return;
    };
    bounds.push(Bound {
        op: BoundOp::Ge,
        version: SemVer {
            major,
            minor: partial.minor.unwrap_or(0),
            patch: partial.patch.unwrap_or(0),
            prerelease: partial.prerelease,
        },
        explicit_prerelease,
    });
}

fn expand_lt<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let major = partial.major?;
    let version = match (partial.minor, partial.patch) {
        (Some(minor), Some(patch)) => SemVer {
            major,
            minor,
            patch,
            prerelease: partial.prerelease,
        },
        (Some(minor), None) => SemVer::exclusive_upper(major, minor, 0),
        (None, _) => SemVer::exclusive_upper(major, 0, 0),
    };
    bounds.push(Bound {
        op: BoundOp::Lt,
        version,
        explicit_prerelease,
    });
    Some(())
}

fn expand_le<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let Some(major) = partial.major else {
        bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer::exclusive_upper(0, 0, 0),
            explicit_prerelease: false,
        });
        return Some(());
    };
    match (partial.minor, partial.patch) {
        (Some(minor), Some(patch)) => bounds.push(Bound {
            op: BoundOp::Le,
            version: SemVer {
                major,
                minor,
                patch,
                prerelease: partial.prerelease,
            },
            explicit_prerelease,
        }),
        (Some(minor), None) => bounds.push(Bound {
            op: BoundOp::Lt,
            version: SemVer::exclusive_upper(major, minor.checked_add(1)?, 0),
            explicit_prerelease: false,
        }),
        (None, _) => bounds.push(Bound {
            op: BoundOp::Lt,
            version: SemVer::exclusive_upper(major.checked_add(1)?, 0, 0),
            explicit_prerelease: false,
        }),
    }
    Some(())
}

fn expand_gt<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let major = partial.major?;
    match (partial.minor, partial.patch) {
        (Some(minor), Some(patch)) => bounds.push(Bound {
            op: BoundOp::Gt,
            version: SemVer {
                major,
                minor,
                patch,
                prerelease: partial.prerelease,
            },
            explicit_prerelease,
        }),
        (Some(minor), None) => bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer {
                major,
                minor: minor.checked_add(1)?,
                patch: 0,
                prerelease: Vec::new(),
            },
            explicit_prerelease: false,
        }),
        (None, _) => bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer {
                major: major.checked_add(1)?,
                minor: 0,
                patch: 0,
                prerelease: Vec::new(),
            },
            explicit_prerelease: false,
        }),
    }
    Some(())
}

fn expand_plain<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let Some(major) = partial.major else {
        bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer::exclusive_upper(0, 0, 0),
            explicit_prerelease: false,
        });
        return Some(());
    };
    match (partial.minor, partial.patch) {
        (Some(minor), Some(patch)) => {
            bounds.push(Bound {
                op: BoundOp::Eq,
                version: SemVer {
                    major,
                    minor,
                    patch,
                    prerelease: partial.prerelease,
                },
                explicit_prerelease,
            });
        }
        (Some(minor), None) => {
            bounds.push(Bound {
                op: BoundOp::Ge,
                version: SemVer {
                    major,
                    minor,
                    patch: 0,
                    prerelease: Vec::new(),
                },
                explicit_prerelease: false,
            });
            bounds.push(Bound {
                op: BoundOp::Lt,
                version: SemVer::exclusive_upper(major, minor.checked_add(1)?, 0),
                explicit_prerelease: false,
            });
        }
        (None, _) => {
            bounds.push(Bound {
                op: BoundOp::Ge,
                version: SemVer {
                    major,
                    minor: 0,
                    patch: 0,
                    prerelease: Vec::new(),
                },
                explicit_prerelease: false,
            });
            bounds.push(Bound {
                op: BoundOp::Lt,
                version: SemVer::exclusive_upper(major.checked_add(1)?, 0, 0),
                explicit_prerelease: false,
            });
        }
    }
    Some(())
}

fn expand_caret<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let Some(major) = partial.major else {
        bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer::exclusive_upper(0, 0, 0),
            explicit_prerelease: false,
        });
        return Some(());
    };
    let lower = SemVer {
        major,
        minor: partial.minor.unwrap_or(0),
        patch: partial.patch.unwrap_or(0),
        prerelease: partial.prerelease,
    };
    let upper = match (major, partial.minor, partial.patch) {
        (0, Some(0), Some(patch)) => SemVer::exclusive_upper(0, 0, patch.checked_add(1)?),
        (0, Some(minor), _) => SemVer::exclusive_upper(0, minor.checked_add(1)?, 0),
        (major, _, _) => SemVer::exclusive_upper(major.checked_add(1)?, 0, 0),
    };
    bounds.push(Bound {
        op: BoundOp::Ge,
        version: lower,
        explicit_prerelease,
    });
    bounds.push(Bound {
        op: BoundOp::Lt,
        version: upper,
        explicit_prerelease: false,
    });
    Some(())
}

fn expand_tilde<'a>(
    partial: PartialVersion<'a>,
    explicit_prerelease: bool,
    bounds: &mut Vec<Bound<'a>>,
) -> Option<()> {
    let Some(major) = partial.major else {
        bounds.push(Bound {
            op: BoundOp::Ge,
            version: SemVer::exclusive_upper(0, 0, 0),
            explicit_prerelease: false,
        });
        return Some(());
    };
    let lower = SemVer {
        major,
        minor: partial.minor.unwrap_or(0),
        patch: partial.patch.unwrap_or(0),
        prerelease: partial.prerelease,
    };
    let upper = match partial.minor {
        Some(minor) => SemVer::exclusive_upper(major, minor.checked_add(1)?, 0),
        None => SemVer::exclusive_upper(major.checked_add(1)?, 0, 0),
    };
    bounds.push(Bound {
        op: BoundOp::Ge,
        version: lower,
        explicit_prerelease,
    });
    bounds.push(Bound {
        op: BoundOp::Lt,
        version: upper,
        explicit_prerelease: false,
    });
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{is_wildcard_range, npm_semver_range_matches};

    #[test]
    fn wildcard_ranges_match_expected_shapes() {
        for spec in ["", "*", "x", "X", "*.*", "*.*.*", "x.x", "x.x.x", " * "] {
            assert!(is_wildcard_range(spec), "{spec}");
        }
        for spec in ["^1.0.0", "1.x", "1.*", "latest", "catalog:", "workspace:*"] {
            assert!(!is_wildcard_range(spec), "{spec}");
        }
    }

    #[test]
    fn caret_and_tilde_ranges_follow_npm_semantics() {
        assert!(npm_semver_range_matches("1.0.0", "^1.0.0"));
        assert!(npm_semver_range_matches("1.9.9", "^1.0.0"));
        assert!(!npm_semver_range_matches("0.1.0", "^9.0.0"));
        assert!(!npm_semver_range_matches("0.0.0", "^9.0.0"));
        assert!(!npm_semver_range_matches("2.0.0", "^1.0.0"));

        assert!(npm_semver_range_matches("0.2.5", "^0.2.3"));
        assert!(!npm_semver_range_matches("0.3.0", "^0.2.3"));
        assert!(npm_semver_range_matches("0.0.3", "^0.0.3"));
        assert!(!npm_semver_range_matches("0.0.4", "^0.0.3"));
        assert!(npm_semver_range_matches("0.0.5", "^0.0"));
        assert!(!npm_semver_range_matches("0.1.0", "^0.0"));

        assert!(npm_semver_range_matches("1.2.9", "~1.2.3"));
        assert!(!npm_semver_range_matches("1.3.0", "~1.2.3"));
        assert!(npm_semver_range_matches("1.5.0", "~1"));
        assert!(!npm_semver_range_matches("2.0.0", "~1"));
    }

    #[test]
    fn compound_x_and_hyphen_ranges_match() {
        assert!(npm_semver_range_matches("1.5.0", ">=1.0.0 <2.0.0"));
        assert!(npm_semver_range_matches("1.5.0", ">= 1.0.0 < 2.0.0"));
        assert!(!npm_semver_range_matches("2.0.0", ">=1.0.0 <2.0.0"));

        assert!(npm_semver_range_matches("2.1.0", "^1.0.0 || ^2.0.0"));
        assert!(!npm_semver_range_matches("3.0.0", "^1.0.0 || ^2.0.0"));

        assert!(npm_semver_range_matches("1.2.3", "1.x"));
        assert!(npm_semver_range_matches("1.2.3", "1.2.x"));
        assert!(!npm_semver_range_matches("2.0.0", "1.x"));

        assert!(npm_semver_range_matches("1.5.0", "1.0.0 - 2.0.0"));
        assert!(npm_semver_range_matches("2.3.9", "1.2.3 - 2.3"));
        assert!(!npm_semver_range_matches("2.4.0", "1.2.3 - 2.3"));
    }

    #[test]
    fn prerelease_and_non_semver_ranges_follow_npm_rules() {
        assert!(npm_semver_range_matches("1.0.0-alpha.2", "^1.0.0-alpha.1"));
        assert!(!npm_semver_range_matches("1.2.0-alpha.1", "^1.0.0"));
        assert!(!npm_semver_range_matches("2.0.0-alpha.0", "^1.0.0"));
        assert!(!npm_semver_range_matches(
            "0.0.0-semantically-released",
            "^9.0.0"
        ));
        assert!(npm_semver_range_matches("v1.0.0+build.1", "1.0.0"));

        assert!(!npm_semver_range_matches("1.0.0", "latest"));
        assert!(!npm_semver_range_matches("1.0.0", "next"));
        assert!(!npm_semver_range_matches("not-a-version", "^1.0.0"));
    }

    #[test]
    fn node_semver_edge_case_table() {
        for (version, range, expected) in [
            ("0.0.0", "~0", true),
            ("0.9.9", "~0", true),
            ("1.0.0", "~0", false),
            ("0.0.0", "^0.0.x", true),
            ("0.0.9", "^0.0.x", true),
            ("0.1.0", "^0.0.x", false),
            ("1.2.0", "<=1.2", true),
            ("1.2.9", "<=1.2", true),
            ("1.3.0", "<=1.2", false),
            ("1.9.9", ">1.x", false),
            ("2.0.0", ">1.x", true),
            ("1.2.3", "1.2.3 - 2.3.4-beta", true),
            ("2.3.4-alpha", "1.2.3 - 2.3.4-beta", true),
            ("2.3.4-beta", "1.2.3 - 2.3.4-beta", true),
            ("2.3.4", "1.2.3 - 2.3.4-beta", false),
            ("1.2.3-beta.3", "^1.2.3-beta.2 || ^2.0.0-0", true),
            ("2.0.0-alpha.1", "^1.2.3-beta.2 || ^2.0.0-0", true),
            ("1.2.3-beta.1", "^1.2.3-beta.2 || ^2.0.0-0", false),
            ("0.1.0", "* - 2.0.0", true),
            ("2.0.0", "* - 2.0.0", true),
            ("2.0.1", "* - 2.0.0", false),
            ("1.0.0", "1.0.0 - *", true),
            ("99.0.0", "1.0.0 - *", true),
            ("0.9.9", "1.0.0 - *", false),
            ("1.0.0", "1.x - 2.x", true),
            ("2.9.9", "1.x - 2.x", true),
            ("3.0.0", "1.x - 2.x", false),
        ] {
            assert_eq!(
                npm_semver_range_matches(version, range),
                expected,
                "version={version} range={range}"
            );
        }
    }
}
