//! Compiled matchers of plugin path rules.

use std::sync::{Arc, OnceLock};

use regex::Regex;
use rustc_hash::FxHashMap;

use super::{PathRule, entry_rule_glob};

/// The compiled excludes of a path rule. Plugins such as Jasmine give the
/// same exclude list to each of their include rules, so rules with the same
/// lists share one compiled copy.
#[derive(Debug)]
struct CompiledExcludes {
    globs: Vec<fallow_config::PathMatcher>,
    regexes: Vec<Regex>,
    segment_regexes: Vec<Regex>,
    required_globs: Vec<fallow_config::PathMatcher>,
}

/// The exclude and required-glob lists of a path rule.
type ExcludeKey = (Vec<String>, Vec<String>, Vec<String>, Vec<String>);

/// Compiled exclude lists, by their text. One cache serves the rules of one
/// compile pass, so each distinct exclude list compiles once.
#[derive(Default)]
pub struct ExcludeCache {
    compiled: FxHashMap<ExcludeKey, Arc<CompiledExcludes>>,
}

impl ExcludeCache {
    fn excludes_of(&mut self, rule: &PathRule, rule_kind: &str) -> Arc<CompiledExcludes> {
        let key = (
            rule.exclude_globs.clone(),
            rule.exclude_regexes.clone(),
            rule.exclude_segment_regexes.clone(),
            rule.required_globs.clone(),
        );
        if let Some(compiled) = self.compiled.get(&key) {
            return Arc::clone(compiled);
        }
        let compiled = Arc::new(CompiledExcludes {
            globs: compile_excluded_globs(&rule.exclude_globs, rule_kind, &rule.pattern),
            regexes: compile_excluded_regexes(&rule.exclude_regexes, rule_kind, &rule.pattern),
            segment_regexes: compile_excluded_segment_regexes(
                &rule.exclude_segment_regexes,
                rule_kind,
                &rule.pattern,
            ),
            required_globs: compile_excluded_globs(&rule.required_globs, rule_kind, &rule.pattern),
        });
        self.compiled.insert(key, Arc::clone(&compiled));
        compiled
    }

    pub(crate) fn rule_excludes_of(&mut self, rule: &PathRule, rule_kind: &str) -> RuleExcludes {
        RuleExcludes(self.excludes_of(rule, rule_kind))
    }

    pub(crate) fn empty_rule_excludes(&mut self) -> RuleExcludes {
        let key: ExcludeKey = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let compiled = self.compiled.entry(key).or_insert_with(|| {
            Arc::new(CompiledExcludes {
                globs: Vec::new(),
                regexes: Vec::new(),
                segment_regexes: Vec::new(),
                required_globs: Vec::new(),
            })
        });
        RuleExcludes(Arc::clone(compiled))
    }
}

/// A compiled path rule matcher shared by entry-point and used-export matching.
///
/// Every glob accepts an empty alternative, such as `{,m}js`, because the
/// rewrite of an extglob `?(m)` group gives one.
///
/// The regex of the include glob compiles on the first match. A large
/// monorepo gives thousands of rules, and most of them never see a candidate
/// path: the entry point index tests a rule only for a file below the
/// literal directory of the rule.
#[derive(Debug, Clone)]
pub struct CompiledPathRule {
    include: LazyIncludeMatcher,
    excludes: Arc<CompiledExcludes>,
}

/// An include glob and its regex, compiled on the first match.
///
/// Only a glob for which [`fallow_config::always_compiles`] holds compiles
/// late. Any other glob compiles when the rule is built, so a glob whose
/// regex does not compile still gives a warning and no rule.
#[derive(Debug, Clone)]
struct LazyIncludeMatcher {
    glob: globset::Glob,
    matcher: OnceLock<Option<fallow_config::PathMatcher>>,
}

impl LazyIncludeMatcher {
    fn is_match(&self, path: &str) -> bool {
        self.matcher
            .get_or_init(|| fallow_config::try_compile_matcher(&self.glob).ok())
            .as_ref()
            .is_some_and(|matcher| matcher.is_match(path))
    }
}

impl CompiledPathRule {
    pub fn for_entry_rule(rule: &PathRule, rule_kind: &str) -> Option<Self> {
        Self::for_entry_rule_cached(rule, rule_kind, &mut ExcludeCache::default())
    }

    /// [`Self::for_entry_rule`] with the excludes from `cache`.
    pub fn for_entry_rule_cached(
        rule: &PathRule,
        rule_kind: &str,
        cache: &mut ExcludeCache,
    ) -> Option<Self> {
        let glob = match entry_rule_glob(&rule.pattern) {
            Ok(glob) => glob,
            Err(err) => {
                tracing::warn!("invalid {rule_kind} '{}': {err}", rule.pattern);
                return None;
            }
        };
        Self::for_entry_glob_cached(rule, glob, rule_kind, cache)
    }

    /// [`Self::for_entry_rule_cached`] for a caller that already parsed the
    /// pattern of `rule` with `entry_rule_glob`.
    pub fn for_entry_glob_cached(
        rule: &PathRule,
        glob: globset::Glob,
        rule_kind: &str,
        cache: &mut ExcludeCache,
    ) -> Option<Self> {
        let matcher = OnceLock::new();
        if !fallow_config::always_compiles(&glob) {
            match fallow_config::try_compile_matcher(&glob) {
                Ok(compiled) => {
                    let _ = matcher.set(Some(compiled));
                }
                Err(err) => {
                    tracing::warn!("invalid {rule_kind} '{}': {err}", rule.pattern);
                    return None;
                }
            }
        }
        Some(Self {
            include: LazyIncludeMatcher { glob, matcher },
            excludes: cache.excludes_of(rule, rule_kind),
        })
    }

    pub fn for_used_export_rule(rule: &PathRule, rule_kind: &str) -> Option<Self> {
        Self::for_entry_rule(rule, rule_kind)
    }

    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        self.include.is_match(path) && !self.excludes.is_excluded(path)
    }

    /// The excludes of the rule, for a caller that matches the include glob
    /// itself, for example in a glob set. The include glob and its regex are
    /// dropped: a large monorepo has thousands of rules.
    #[must_use]
    pub fn into_excludes(self) -> RuleExcludes {
        RuleExcludes(self.excludes)
    }
}

/// The excludes of a path rule whose include glob a glob index matches.
#[derive(Debug, Clone)]
pub struct RuleExcludes(Arc<CompiledExcludes>);

impl RuleExcludes {
    /// Whether an exclude of the rule matches `path`.
    #[must_use]
    pub fn is_excluded(&self, path: &str) -> bool {
        self.0.is_excluded(path)
    }
}

impl CompiledExcludes {
    fn is_excluded(&self, path: &str) -> bool {
        self.globs.iter().any(|glob| glob.is_match(path))
            || self.regexes.iter().any(|regex| regex.is_match(path))
            || matches_segment_regex(path, &self.segment_regexes)
            || !self.required_globs.iter().all(|glob| glob.is_match(path))
    }
}

fn compile_excluded_globs(
    patterns: &[String],
    rule_kind: &str,
    rule_pattern: &str,
) -> Vec<fallow_config::PathMatcher> {
    patterns
        .iter()
        .filter_map(|pattern| {
            match globset::GlobBuilder::new(pattern)
                .literal_separator(true)
                .empty_alternates(true)
                .build()
                .map_err(|err| err.to_string())
                .and_then(|glob| {
                    fallow_config::try_compile_matcher(&glob).map_err(|err| err.to_string())
                }) {
                Ok(matcher) => Some(matcher),
                Err(err) => {
                    tracing::warn!(
                        "skipping invalid excluded glob '{}' for {} '{}': {err}",
                        pattern,
                        rule_kind,
                        rule_pattern
                    );
                    None
                }
            }
        })
        .collect()
}

fn compile_excluded_regexes(
    patterns: &[String],
    rule_kind: &str,
    rule_pattern: &str,
) -> Vec<Regex> {
    patterns
        .iter()
        .filter_map(
            |pattern| match fallow_config::compile_config_regex(pattern) {
                Ok(regex) => Some(regex),
                Err(err) => {
                    tracing::warn!(
                        "skipping invalid excluded regex '{}' for {} '{}': {err}",
                        pattern,
                        rule_kind,
                        rule_pattern
                    );
                    None
                }
            },
        )
        .collect()
}

fn compile_excluded_segment_regexes(
    patterns: &[String],
    rule_kind: &str,
    rule_pattern: &str,
) -> Vec<Regex> {
    patterns
        .iter()
        .filter_map(
            |pattern| match fallow_config::compile_config_regex(pattern) {
                Ok(regex) => Some(regex),
                Err(err) => {
                    tracing::warn!(
                        "skipping invalid excluded segment regex '{}' for {} '{}': {err}",
                        pattern,
                        rule_kind,
                        rule_pattern
                    );
                    None
                }
            },
        )
        .collect()
}

/// Whether a segment of `path` matches one of `regexes`. The path can use the
/// native separator: on Windows a caller can pass `src\pages\x.tsx`.
pub(super) fn matches_segment_regex(path: &str, regexes: &[Regex]) -> bool {
    path.split(std::path::is_separator)
        .any(|segment| regexes.iter().any(|regex| regex.is_match(segment)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str) -> PathRule {
        PathRule::new(pattern.to_string())
    }

    #[test]
    fn a_rule_matches_its_glob_on_the_first_use() {
        let compiled = CompiledPathRule::for_entry_rule(&rule("src/**/*.ts"), "entry pattern")
            .expect("the glob parses");
        assert!(compiled.matches("src/a/b.ts"));
        assert!(!compiled.matches("lib/b.ts"));
    }

    /// The regex of a glob with 130 nested brace groups does not compile, so
    /// the build of the rule gives no rule, as callers expect.
    #[test]
    fn a_rule_whose_regex_does_not_compile_is_no_rule() {
        let pattern = format!("{}b{}", "a{".repeat(130), "}".repeat(130));
        assert!(CompiledPathRule::for_entry_rule(&rule(&pattern), "entry pattern").is_none());
    }

    /// A deep glob whose regex compiles is compiled when the rule is built,
    /// and it matches like any other rule.
    #[test]
    fn a_deep_glob_that_compiles_matches() {
        let pattern = format!("{}b{}", "a{".repeat(40), "}".repeat(40));
        let compiled = CompiledPathRule::for_entry_rule(&rule(&pattern), "entry pattern")
            .expect("the regex compiles");
        assert!(compiled.matches(&format!("{}b", "a".repeat(40))));
    }
}
