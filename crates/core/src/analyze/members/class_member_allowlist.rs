//! The `usedClassMembers` rules that keep a class member.

use std::sync::atomic::{AtomicBool, Ordering};

use fallow_config::{PathMatcher, ScopedUsedClassMemberRule, UsedClassMemberRule};
use rustc_hash::{FxHashMap, FxHashSet};

use super::ancestor_heritage::{AncestorHeritage, rule_matches_class_heritage};
use super::heritage::unmatched_scoped_pattern_message;

/// The `usedClassMembers` rules of the config and of the plugins, indexed by
/// member name.
#[derive(Default)]
pub(super) struct ClassMemberAllowlist<'a> {
    global: FxHashSet<&'a str>,
    pub(super) global_patterns: Vec<MemberPattern<'a>>,
    scoped: FxHashMap<&'a str, Vec<&'a ScopedUsedClassMemberRule>>,
    scoped_patterns: Vec<ScopedMemberPattern<'a>>,
}

pub(super) struct MemberPattern<'a> {
    raw: &'a str,
    matcher: PathMatcher,
    pub(super) matched: AtomicBool,
}

struct ScopedMemberPattern<'a> {
    raw: &'a str,
    matcher: PathMatcher,
    rule: &'a ScopedUsedClassMemberRule,
    matched: AtomicBool,
}

impl<'a> ClassMemberAllowlist<'a> {
    pub(super) fn from_rules(rules: &'a [UsedClassMemberRule]) -> Self {
        let mut allowlist = Self::default();
        for rule in rules {
            match rule {
                UsedClassMemberRule::Name(name) => {
                    allowlist.insert_global(name);
                }
                UsedClassMemberRule::Scoped(rule) => {
                    for member in &rule.members {
                        allowlist.insert_scoped(member, rule);
                    }
                }
            }
        }
        allowlist
    }

    fn insert_global(&mut self, member: &'a str) {
        if let Some(pattern) = compile_member_pattern(member) {
            self.global_patterns.push(MemberPattern {
                raw: member,
                matcher: pattern,
                matched: AtomicBool::new(false),
            });
        } else {
            self.global.insert(member);
        }
    }

    fn insert_scoped(&mut self, member: &'a str, rule: &'a ScopedUsedClassMemberRule) {
        if let Some(pattern) = compile_member_pattern(member) {
            self.scoped_patterns.push(ScopedMemberPattern {
                raw: member,
                matcher: pattern,
                rule,
                matched: AtomicBool::new(false),
            });
        } else {
            self.scoped.entry(member).or_default().push(rule);
        }
    }

    pub(super) fn matches(
        &self,
        member_name: &str,
        super_class: Option<&str>,
        implemented_interfaces: &[String],
        ancestors: Option<&AncestorHeritage>,
    ) -> bool {
        self.global.contains(member_name)
            || self
                .global_patterns
                .iter()
                .any(|pattern| pattern.matches(member_name))
            || self.scoped.get(member_name).is_some_and(|rules| {
                rules.iter().any(|rule| {
                    rule_matches_class_heritage(
                        rule,
                        super_class,
                        implemented_interfaces,
                        ancestors,
                    )
                })
            })
            || self.scoped_patterns.iter().any(|pattern| {
                pattern.matches(member_name, super_class, implemented_interfaces, ancestors)
            })
    }

    pub(super) fn warn_unmatched_patterns(&self) {
        for pattern in self
            .global_patterns
            .iter()
            .filter(|pattern| !pattern.matched.load(Ordering::Relaxed))
        {
            tracing::warn!(
                "usedClassMembers glob pattern '{}' did not match any class member",
                pattern.raw
            );
        }

        for pattern in self
            .scoped_patterns
            .iter()
            .filter(|pattern| !pattern.matched.load(Ordering::Relaxed))
        {
            tracing::warn!(
                "{}",
                unmatched_scoped_pattern_message(pattern.raw, pattern.rule)
            );
        }
    }
}

impl MemberPattern<'_> {
    fn matches(&self, member_name: &str) -> bool {
        let matches = self.matcher.is_match(member_name);
        if matches {
            self.matched.store(true, Ordering::Relaxed);
        }
        matches
    }
}

impl ScopedMemberPattern<'_> {
    fn matches(
        &self,
        member_name: &str,
        super_class: Option<&str>,
        implemented_interfaces: &[String],
        ancestors: Option<&AncestorHeritage>,
    ) -> bool {
        let matches = self.matcher.is_match(member_name)
            && rule_matches_class_heritage(
                self.rule,
                super_class,
                implemented_interfaces,
                ancestors,
            );
        if matches {
            self.matched.store(true, Ordering::Relaxed);
        }
        matches
    }
}

fn compile_member_pattern(member: &str) -> Option<PathMatcher> {
    if !member.contains('*') && !member.contains('?') {
        return None;
    }

    globset::Glob::new(member)
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
}

/// Match member names that a removed exemption might have hidden in the base.
/// A finding lacks class ancestry. Only a rule absent from the head config
/// can explain a missing finding on the same base sources.
pub fn removed_member_exemptions<'a>(
    base: &'a [UsedClassMemberRule],
    head: &[UsedClassMemberRule],
) -> impl Fn(&str) -> bool + use<'a> {
    let mut removed = ClassMemberAllowlist::default();
    for rule in base.iter().filter(|rule| !head.contains(rule)) {
        match rule {
            UsedClassMemberRule::Name(name) => removed.insert_global(name),
            UsedClassMemberRule::Scoped(rule) => {
                for member in &rule.members {
                    removed.insert_global(member);
                }
            }
        }
    }
    move |name| removed.matches(name, None, &[], None)
}
